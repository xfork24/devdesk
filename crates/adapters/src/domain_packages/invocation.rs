use super::*;

impl DomainPackages {
    pub fn service_catalog(&self, project: &str) -> Result<(String, u64, Vec<Value>)> {
        let (package, epoch) = self
            .bound_package(project)?
            .ok_or_else(|| err("domain_inactive", "项目没有领域包"))?;
        Ok((
            package.digest.clone(),
            epoch,
            package.manifest.services.clone(),
        ))
    }
    pub fn validate_service(schema: &Value, input: &Value) -> Result<()> {
        validate_exchange(Some(schema), input)
    }
    /// Whether `validate_service` can work with this schema.
    pub fn usable_schema(schema: &Value) -> bool {
        exchange_validator(schema).is_ok()
    }
    pub fn service_step(
        &self,
        project: &str,
        digest: &str,
        name: &str,
        input: Value,
    ) -> Result<Value> {
        let (package, epoch) = self
            .bound_package(project)?
            .ok_or_else(|| err("domain_inactive", "项目没有领域包"))?;
        // Old requests keep their immutable handler, including after an upgrade.
        let package = if package.digest == digest {
            package
        } else {
            self.earlier_package(&package.manifest.id, digest)?
        };
        Self::run_handler(&package, name, input, None, epoch)
    }

    /// The package a request was accepted with, after its domain moved on. A digest names one
    /// content for good, so a request that takes many steps unpacks it once. The registry is
    /// still asked every time: a package that was uninstalled runs no more.
    pub(super) fn earlier_package(&self, domain: &str, digest: &str) -> Result<Arc<Package>> {
        let unavailable = || err("service_revision_unavailable", "原服务包不可用");
        if !self.registered(domain, digest)? {
            return Err(unavailable());
        }
        let kept = |list: &VecDeque<Arc<Package>>| {
            list.iter()
                .find(|p| p.digest == digest && p.manifest.id == domain)
                .cloned()
        };
        if let Some(package) = kept(&*self.earlier.lock().map_err(storage)?) {
            return Ok(package);
        }
        // Unpacked outside the lock, so that one package does not hold up another.
        let archive = self
            .release_source(domain, digest)
            .map_err(|_| unavailable())?;
        let package = Arc::new(Package::read(&archive, Some(&self.root))?);
        let mut list = self.earlier.lock().map_err(storage)?;
        if kept(&list).is_none() {
            list.truncate(EARLIER_PACKAGES - 1);
            list.push_front(package.clone());
        }
        Ok(package)
    }

    pub fn contribution_projection(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
        id: &str,
    ) -> Result<String> {
        let (slot, clock_epoch) = self.resolve_slot(domain_id, epoch)?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        entry
            .package
            .contributions
            .iter()
            .find(|item| item.id == id && item.projection)
            .map(|item| item.query.clone())
            .ok_or_else(|| err("method_not_found", "领域查询贡献未注册"))
    }

    /// Runs a handler of the targeted enabled package. `store` is the project a handler
    /// with the `domain.entities` input reads; without one such a handler is refused.
    pub fn invoke(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
        name: &str,
        input: Value,
        store: Option<EntitySource<'_>>,
    ) -> Result<Value> {
        let inferred_domain = if domain_id.is_none() {
            if let Some(project) = store.and_then(|s| s.project_id()) {
                self.project_domain(&project)?.filter(|id| !id.is_empty())
            } else {
                None
            }
        } else {
            None
        };
        let (slot, clock_epoch) =
            self.resolve_slot(domain_id.or(inferred_domain.as_deref()), epoch)?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        Self::run_handler(&entry.package, name, input, store, entry.epoch)
    }

    pub(super) fn run_handler(
        package: &Package,
        name: &str,
        input: Value,
        store: Option<EntitySource<'_>>,
        epoch: u64,
    ) -> Result<Value> {
        let runtime = package
            .runtime()
            .ok_or_else(|| err("method_not_found", "领域没有运行端"))?;
        let handler = runtime
            .handlers
            .get(name)
            .ok_or_else(|| err("method_not_found", "领域操作未注册"))?;
        Self::run(package, name, handler, input, store, epoch)
    }

    /// Inputs of extension groups are resolved from the handler's input; `domain.entities`
    /// is read from the store of the project the handler runs in.
    pub(super) fn run(
        package: &Package,
        name: &str,
        handler: &Handler,
        input: Value,
        store: Option<EntitySource<'_>>,
        epoch: u64,
    ) -> Result<Value> {
        validate_exchange(handler.input_schema.as_ref(), &input)?;
        let core = match handler.core.as_deref() {
            Some("domain.entities") => {
                let selection = handler
                    .entities
                    .as_ref()
                    .ok_or_else(|| invalid("领域对象输入声明缺失"))?;
                let Some((store, project)) = store
                    .and_then(|store| store.project_id().map(|project| (store.as_ref(), project)))
                else {
                    return Err(err(
                        "invalid_params",
                        "这个处理器读取项目中的领域对象，需要指定项目",
                    ));
                };
                devdesk_core::handler_entities_for(
                    store,
                    &project,
                    selection,
                    &input,
                    (&package.digest, epoch),
                )?
            }
            Some(input_name) => {
                let selection = if devdesk_core::core_input_requires_selection(input_name) {
                    Some(
                        handler
                            .core_selection
                            .as_ref()
                            .ok_or_else(|| invalid("扩展输入选择声明缺失"))?,
                    )
                } else {
                    None
                };
                devdesk_core::provide_core_input(input_name, &input, selection)?
            }
            None => Value::Null,
        };
        let runtime = package
            .runtime()
            .ok_or_else(|| invalid("领域运行入口缺失"))?;
        let result = worker::invoke(package, runtime, name, input, core)?;
        validate_exchange(handler.output_schema.as_ref(), &result)?;
        Ok(result)
    }

    pub fn read_for_project(
        &self,
        project: &str,
        name: &str,
        input: Value,
        store: EntitySource<'_>,
    ) -> Result<Value> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        Self::run_handler(&entry.package, name, input, Some(store), entry.epoch)
    }

    /// A page of the entities of `types` in `project`, which has to belong to an enabled
    /// package. The package decides which types exist; `list` reads the project.
    pub fn entities(
        &self,
        project: &str,
        epoch: u64,
        types: &[String],
        filter: Option<devdesk_core::EntityFilter>,
        list: impl FnOnce(&str, u64, Option<devdesk_core::EntityFilter>) -> Result<Value>,
    ) -> Result<Value> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let clock_epoch = self.read_clock()?.epoch;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let undeclared = types
            .iter()
            .filter(|kind| !entry.package.entity_types.contains_key(*kind))
            .cloned()
            .collect::<Vec<_>>();
        if !undeclared.is_empty() {
            return Err(err(
                "not_found",
                format!("活动包未声明领域对象类型 {}", undeclared.join("、")),
            ));
        }
        if let Some(filter) = &filter {
            for reference in types {
                let kind = &entry.package.entity_types[reference];
                if filter
                    .index
                    .as_ref()
                    .is_some_and(|index| !kind.indexes.contains(&index.field))
                    || filter
                        .relation
                        .as_ref()
                        .is_some_and(|key| !kind.relations.contains_key(key))
                {
                    return Err(err(
                        "invalid_params",
                        format!("{reference} 未声明查询使用的索引或关系"),
                    ));
                }
            }
        }
        list(&entry.package.digest, entry.epoch, filter)
    }

    /// Whether the package of `project` binds a handler to `hook` of the extension `group`.
    pub fn has_hook(&self, project: &str, group: &str, hook: &str) -> Result<bool> {
        let Some((package, _)) = self.bound_package(project)? else {
            return Ok(false);
        };
        Ok(package.hook(group, hook).is_some())
    }

    /// Extension tool definitions required by the package bound to `project` (zero ZIP reads).
    pub fn extension_sources_for_project(&self, project: &str) -> Result<Vec<ConfigurationRecord>> {
        let Some(domain) = self.project_domain(project)?.filter(|id| !id.is_empty()) else {
            return Ok(Vec::new());
        };
        let extensions = self.project_required_extensions(project, &domain)?;
        extension_sources(&extensions)
    }

    /// Extension tool definitions required by a specific enabled domain (or primary domain).
    pub fn extension_sources_for(
        &self,
        domain_id: Option<&str>,
    ) -> Result<Vec<ConfigurationRecord>> {
        let (_, primary, enabled) = self.enabled_snapshot()?;
        let target = domain_id.or(primary.as_deref());
        let required = target
            .and_then(|id| enabled.iter().find(|(k, _)| k == id))
            .map(|(_, entry)| entry.package.manifest.requires.extensions.clone())
            .unwrap_or_default();
        extension_sources(&required)
    }

    pub fn project_package_revision(&self, project: &str) -> Result<Option<(String, u64)>> {
        Ok(self
            .bound_package(project)?
            .map(|(p, epoch)| (p.digest.clone(), epoch)))
    }

    /// Whether the package of `project` declared that it requires the extension `group`.
    pub fn extension_enabled(&self, project: &str, group: &str) -> Result<bool> {
        Ok(self.bound_package(project)?.is_some_and(|(package, _)| {
            package
                .manifest
                .requires
                .extensions
                .iter()
                .any(|required| required == group)
        }))
    }

    /// Runs the handler bound to that hook; `None` when the package binds none.
    pub fn hook(
        &self,
        project: &str,
        group: &str,
        hook: &str,
        input: Value,
        store: EntitySource<'_>,
    ) -> Result<Option<Value>> {
        let Some((package, epoch)) = self.bound_package(project)? else {
            return Ok(None);
        };
        let Some((name, handler)) = package.hook(group, hook) else {
            return Ok(None);
        };
        Some(Self::run(
            &package,
            name,
            handler,
            input,
            Some(store),
            epoch,
        ))
        .transpose()
    }

    /// A UTF-8 file of `collection` in that group with its digest; `None` when none is published.
    pub fn resource(
        &self,
        project: &str,
        group: &str,
        collection: &str,
        key: &str,
    ) -> Result<Option<(String, String)>> {
        let Some((package, _)) = self.bound_package(project)? else {
            return Ok(None);
        };
        let Some(path) = package.resource(group, collection, key) else {
            return Ok(None);
        };
        let content = std::str::from_utf8(&package.files[path]).map_err(storage)?;
        Ok(Some((
            package.manifest.files[path].clone(),
            content.to_owned(),
        )))
    }

    /// The enabled package bound to `project`. Only reads that domain's slot so a switch on
    /// another domain never causes contention.
    pub(super) fn bound_package(&self, project: &str) -> Result<Option<(Arc<Package>, u64)>> {
        let Some(domain) = self.project_domain(project)? else {
            return Ok(None);
        };
        if domain.is_empty() {
            return Err(err("domain_inactive", "项目所属领域当前不可用"));
        }
        let Some(slot) = self.slot_if_present(&domain) else {
            return Err(err("domain_inactive", "项目所属领域当前不可用"));
        };
        let guard = slot
            .state
            .try_read()
            .map_err(|_| err("domain_busy", "领域正在切换，请重新读取"))?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        Ok(Some((entry.package.clone(), entry.epoch)))
    }

    /// Resolve declared roles and the exact package under the activation lease.
    pub fn with_goal<T>(
        &self,
        project: &str,
        domain_id: Option<&str>,
        epoch: u64,
        action: impl FnOnce(&str, &[ConfigurationRecord], &Value) -> Result<T>,
    ) -> Result<T> {
        let bound = self.require_project_domain(project)?;
        require(domain_id.is_none_or(|d| d == bound), "项目不属于指定领域")?;
        let (slot, clock_epoch) = self.resolve_slot(Some(&bound), epoch)?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let package = &entry.package;
        self.require_admission(&bound, Some(project), None)?;
        require(
            package.defaults["goal_entry"] == true,
            "此领域包未声明独立目标入口",
        )?;
        action(
            &package.digest,
            &package.execution_sources()?,
            &package.defaults,
        )
    }

    pub fn with_workflow<T>(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
        (reference, mode, project): (&str, Option<&str>, Option<&str>),
        start: impl FnOnce(WorkflowPackage<'_>) -> Result<T>,
    ) -> Result<T> {
        let resolved_domain = if let Some(project) = project {
            let bound = self.require_project_domain(project)?;
            if let Some(explicit) = domain_id {
                require(explicit == bound, "项目不属于指定领域")?;
            }
            Some(bound)
        } else {
            domain_id.map(str::to_owned)
        };
        let (slot, clock_epoch) = self.resolve_slot(resolved_domain.as_deref(), epoch)?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let package = entry.package.as_ref();
        self.require_admission(&package.manifest.id, project, None)?;
        if !package
            .sources
            .iter()
            .any(|row| row.r#type == "workflow" && row.id == reference)
        {
            return Err(err(
                "workflow_revision_unavailable",
                format!(
                    "当前领域包 {} v{} 缺少 Workflow {reference}",
                    package.manifest.id, package.manifest.version
                ),
            )
            .with_context(
                "domain_workflow_lookup",
                json!({"domain_id":package.manifest.id,"domain_version":package.manifest.version,
                "requested_workflow_ref":reference}),
            ));
        }
        // Projects may have a different authorized planner than the package preset.
        // The engine validates the effective composition and policy on every launch.
        if project.is_none()
            && mode == Some("agent-auto")
            && !package.agent_auto_workflows.contains(reference)
        {
            return Err(err(
                "configuration_required",
                "此 Workflow 缺少全自动规划所需的 Agent 或工具，请配置主管或明确选择其他调度模式",
            ));
        }
        if project.is_none()
            && mode == Some("agent-workflow")
            && !package.agent_workflows.contains(reference)
        {
            return Err(err(
                "configuration_required",
                "此 Workflow 未配置编排 Agent",
            ));
        }
        let entity_bindings = package
            .entity_types
            .keys()
            .filter_map(|owner_type| {
                package
                    .entity_workflow_binding(owner_type, reference)
                    .map(|binding| (owner_type.clone(), binding))
            })
            .collect();
        let sources = package.execution_sources()?;
        start(WorkflowPackage {
            digest: &package.digest,
            sources: &sources,
            role_agent_bindings: &package.role_agent_bindings,
            entity_bindings,
        })
    }

    pub fn with_sources<T>(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
        connection: Option<&Value>,
        action: impl FnOnce(&str, &str, &[ConfigurationRecord], &[String], Option<Value>) -> Result<T>,
    ) -> Result<T> {
        let (slot, clock_epoch) = self.resolve_slot(domain_id, epoch)?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let package = entry.package.as_ref();
        let plan = connection
            .map(|input| {
                let handler = package
                    .runtime()
                    .and_then(|runtime| runtime.project_connection.as_deref())
                    .ok_or_else(|| err("unsupported", "活动领域没有声明项目连接处理器"))?;
                Self::run_handler(package, handler, input.clone(), None, 0)
            })
            .transpose()?;
        let sources = package.execution_sources()?;
        action(
            &package.manifest.id,
            &package.digest,
            &sources,
            &package.manifest.requires.extensions,
            plan,
        )
    }
    pub fn asset(&self, domain_id: &str, epoch: u64, digest: &str, path: &str) -> Option<Vec<u8>> {
        if !path.starts_with("ui/web/")
            || !matches!(
                Path::new(path).extension().and_then(|e| e.to_str()),
                Some("js" | "mjs" | "css" | "png" | "jpg" | "webp")
            )
        {
            return None;
        }
        let slot = self.slot_if_present(domain_id)?;
        let guard = self.read_slot(&slot).ok()?;
        let entry = guard.as_ref()?;
        let clock_epoch = self.read_clock().ok()?.epoch;
        if (epoch != entry.epoch && epoch != clock_epoch) || entry.package.digest != digest {
            return None;
        }
        entry.package.files.get(path).cloned()
    }
}

/// The host extensions a package was written for.
pub fn required_extensions(manifest: &Value) -> Vec<String> {
    let names = manifest["requires"]["extensions"].as_array();
    let names = names.into_iter().flatten().filter_map(Value::as_str);
    names.map(str::to_owned).collect()
}

/// A content-pinned service entry for an execution node without a project directory.
/// Run through the same package validator and isolated worker as the local Host.
pub struct ServiceBundle {
    package: Package,
    contract: Value,
}

impl ServiceBundle {
    pub fn package_identity(&self) -> Value {
        self.package.summary()
    }
    pub fn inventory(&self) -> Result<Value> {
        devdesk_core::service_runtime::capability::inventory(
            &self.package.manifest.services,
            &self.contract,
        )
    }
    pub fn digest(&self) -> &str {
        &self.package.digest
    }

    pub fn trusted(&self, keys: &[signature::TrustedKey]) -> bool {
        self.package.signature_report(keys).status == "trusted"
    }
    pub fn open(bytes: &[u8], expected: &str, service: &str, version: u64) -> Result<Self> {
        if digest(bytes) != expected {
            return Err(invalid("发布摘要不一致"));
        }
        let missing = required_extensions(&Self::manifest(bytes)?);
        if !missing.is_empty() {
            return Err(invalid(format!(
                "当前运行池不提供请求的扩展：{}",
                missing.join("、")
            )));
        }
        let package = Package::read(bytes, None)?;
        let contract = package
            .manifest
            .services
            .iter()
            .find(|s| s["id"] == service && s["version"] == version && s["internal"] != true)
            .ok_or_else(|| invalid("未找到公开服务"))?
            .clone();
        if contract["handler"].as_str().is_none() {
            return Err(invalid("服务没有处理器"));
        }
        Ok(Self { package, contract })
    }
    /// What the package says about itself, unchecked. A package written for extensions that
    /// this process does not have can only be read this far.
    pub fn manifest(bytes: &[u8]) -> Result<Value> {
        use std::io::Read;
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|_| invalid("无效的领域 ZIP"))?;
        let mut file = zip
            .by_name("manifest.json")
            .map_err(|_| invalid("缺少领域清单"))?;
        let mut data = vec![];
        file.read_to_end(&mut data)
            .map_err(|_| invalid("ZIP 解压失败"))?;
        serde_json::from_slice(&data).map_err(|_| invalid("领域清单不是有效 JSON"))
    }
    pub fn contract(&self) -> &Value {
        &self.contract
    }
    /// Whether its handlers need a container. WebAssembly runs inside the Host.
    pub fn contained(&self) -> bool {
        let runtime = &self.package.manifest.runtime;
        runtime
            .as_ref()
            .is_some_and(|r| !r.entry.ends_with(".wasm"))
    }
    /// Checks data a service wants to keep under one of the package's entity types.
    pub fn validate_state(&self, type_ref: &str, data: &Value) -> Result<()> {
        let entity = self
            .package
            .entity_types
            .get(type_ref)
            .ok_or_else(|| err("not_found", "活动包未声明此领域对象类型"))?;
        validate_exchange(Some(&entity.schema), data)?;
        devdesk_core::index_entries(&entity.indexes, data)?;
        if entity.relations.values().any(|link| link.min_items > 0) {
            return Err(err("domain_contract", "服务状态不能满足对象声明的必需关系"));
        }
        Ok(())
    }
    pub fn advance(&self, request: &Value) -> Result<Value> {
        if request["digest"] != self.package.digest || request["contract"] != self.contract {
            return Err(invalid("请求与冻结服务不符"));
        }
        let input = devdesk_core::service_runtime::input(request, &Value::Null)?;
        DomainPackages::run_handler(
            &self.package,
            self.contract["handler"]
                .as_str()
                .ok_or_else(|| invalid("服务处理器缺失"))?,
            input,
            None,
            0,
        )
    }

    /// Resolve one private, direct dependency in this exact validated package.
    /// The caller cannot name a handler or another public service.
    pub fn internal_contract(&self, name: &str, version: u64) -> Result<&Value> {
        self.internal_contract_from(&self.contract, name, version)
    }
    pub fn internal_contract_from(
        &self,
        parent: &Value,
        name: &str,
        version: u64,
    ) -> Result<&Value> {
        if parent != &self.contract
            && !self
                .package
                .manifest
                .services
                .iter()
                .any(|s| s == parent && s["internal"] == true)
        {
            return Err(invalid("父服务与冻结制品不一致"));
        }
        let declared = parent["dependencies"].as_array().is_some_and(|deps| {
            deps.iter()
                .any(|d| d["service"] == name && d["version"] == version)
        });
        if !declared || parent["id"] == name {
            return Err(invalid("未声明的内部服务"));
        }
        self.package
            .manifest
            .services
            .iter()
            .find(|s| {
                s["internal"] == true
                    && s["id"] == name
                    && s["version"] == version
                    && s["handler"].is_string()
            })
            .ok_or_else(|| invalid("未找到已声明的内部处理器"))
    }

    pub fn advance_internal(&self, child: &Value) -> Result<Value> {
        self.advance_internal_from(&self.contract, child)
    }
    pub fn advance_internal_from(&self, parent: &Value, child: &Value) -> Result<Value> {
        let contract = self.internal_contract_from(
            parent,
            child["service"]
                .as_str()
                .ok_or_else(|| invalid("缺少内部服务"))?,
            child["version"]
                .as_u64()
                .ok_or_else(|| invalid("缺少内部服务版本"))?,
        )?;
        if child["digest"] != self.package.digest
            || child["contract"] != *contract
            || child["files"].as_array().is_none_or(|f| !f.is_empty())
            || child.get("worker_context").is_some()
        {
            return Err(invalid("内部调用不属于当前部署"));
        }
        let input = devdesk_core::service_runtime::input(child, &Value::Null)?;
        DomainPackages::run_handler(
            &self.package,
            contract["handler"]
                .as_str()
                .ok_or_else(|| invalid("服务处理器缺失"))?,
            input,
            None,
            0,
        )
    }
}
