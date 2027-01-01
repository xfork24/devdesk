use super::*;

mod model_entry;

pub(super) struct Package {
    pub(super) digest: String,
    pub(super) manifest: Manifest,
    pub(super) files: BTreeMap<String, Vec<u8>>,
    pub(super) contributions: Vec<Contribution>,
    pub(super) sources: Arc<[ConfigurationRecord]>,
    pub(super) automation_sources: Arc<BTreeSet<Id>>,
    pub(super) role_agent_bindings: BTreeMap<Id, Id>,
    pub(super) agent_workflows: BTreeSet<Id>,
    pub(super) agent_auto_workflows: BTreeSet<Id>,
    pub(super) defaults: Value,
    pub(super) entity_types: BTreeMap<String, EntityType>,
    pub(super) integration_templates: BTreeMap<String, devdesk_domain::IntegrationTemplate>,
    pub(super) verified_signature: signature::SignatureReport,
}

impl Package {
    pub(super) fn entity_workflow_binding(
        &self,
        owner_type: &str,
        workflow_ref: &str,
    ) -> Option<DomainWorkflowBinding> {
        let binding = self
            .entity_types
            .get(owner_type)?
            .workflows
            .get(workflow_ref)?;
        let outputs = binding
            .outputs
            .iter()
            .map(|(port, target)| {
                let entity = &self.entity_types[target];
                (
                    port.clone(),
                    DomainOutputBinding {
                        type_ref: target.clone(),
                        schema: entity.schema.clone(),
                        owner_relations: binding
                            .owner_relations
                            .get(port)
                            .cloned()
                            .unwrap_or_default(),
                        indexes: entity.indexes.clone(),
                    },
                )
            })
            .collect();
        Some(DomainWorkflowBinding {
            digest: self.digest.clone(),
            owner_type: owner_type.into(),
            input: binding.input.clone(),
            outputs,
        })
    }

    pub(super) fn execution_sources(&self) -> Result<Vec<ConfigurationRecord>> {
        let mut sources = self.sources.to_vec();
        sources.extend(extension_sources(&self.manifest.requires.extensions)?);
        Ok(sources)
    }

    pub(super) fn retains_active_contract(&self, previous: &Self) -> bool {
        self.manifest.id == previous.manifest.id
    }

    pub(super) fn read(bytes: &[u8], installed_root: Option<&Path>) -> Result<Self> {
        let mut zip =
            zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| invalid("无效的领域 ZIP"))?;
        let mut files = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for index in 0..zip.len() {
            let mut entry = zip
                .by_index(index)
                .map_err(|_| invalid("无法读取 ZIP 项"))?;
            let name = entry.name().map_err(storage)?.into_owned();
            let normalized = name.trim_end_matches('/');
            if !safe_path(normalized)
                || !seen.insert(normalized.to_owned())
                || entry
                    .unix_mode()
                    .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000 | 0o040000))
            {
                return Err(invalid("领域 ZIP 只允许普通文件和规范路径"));
            }
            if entry.is_dir() {
                continue;
            }
            let mut body = Vec::new();
            entry
                .read_to_end(&mut body)
                .map_err(|_| invalid("ZIP 解压失败"))?;
            if files.insert(name, body).is_some() {
                return Err(invalid("领域 ZIP 包含重复路径"));
            }
        }
        if files.keys().any(|name| {
            name.match_indices('/')
                .any(|(end, _)| files.contains_key(&name[..end]))
        }) {
            return Err(invalid("ZIP 文件与目录路径冲突"));
        }
        // Always verify embedded Ed25519 signature (if present) BEFORE stripping manifest.json
        // and domain.sig.json so any single-byte tamper is unconditionally rejected.
        let verified_signature = signature::verify_package_signature(&files, &[])?;
        files.remove(signature::SIGNATURE_FILE);
        let data = files
            .remove("manifest.json")
            .ok_or_else(|| invalid("缺少领域清单"))?;
        // The format and protocol are answered before any schema runs, so a package
        // written for another generation learns what this Host speaks.
        let declared: Value =
            serde_json::from_slice(&data).map_err(|_| invalid("领域清单不是有效 JSON"))?;
        let number =
            |value: &Value| u32::try_from(value.as_u64().unwrap_or(u64::MAX)).unwrap_or(u32::MAX);
        devdesk_core::domain_protocol::Capabilities::current().admit(
            number(&declared["format"]),
            number(&declared["domain_protocol"]),
        )?;
        // A kernel input is a name in the capability catalog; an input this Host does not
        // have is reported by name, not as a schema violation.
        for (handler, declared) in declared["runtime"]["handlers"]
            .as_object()
            .into_iter()
            .flatten()
        {
            if let Some(input) = declared.get("core").and_then(Value::as_str)
                && !devdesk_core::extensions::core_input_known(input)
            {
                return Err(err(
                    "handler_unsupported",
                    format!("处理器 {handler} 使用本 Host 没有的内核输入 {input}"),
                ));
            }
        }
        let manifest: Manifest = decode_contract(&MANIFEST_SCHEMA, &data)?;
        if !is_identifier(&manifest.id) || !is_identifier(&manifest.version) {
            return Err(invalid("领域包标识不受支持"));
        }
        // Skip manifest file SHA-256 hash verification; only concept integer versions are validated.
        super::service_upgrade::validate(&manifest)?;
        let prefix = format!("{}.", manifest.id);
        let mut keys = BTreeSet::new();
        for service in &manifest.services {
            require(
                service["id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with(&prefix))
                    && keys.insert((service["id"].as_str(), service["version"].as_u64()))
                    && service["min_files"].as_u64().unwrap_or(0)
                        <= service["max_files"].as_u64().unwrap_or(0),
                "服务需要唯一的本包名称、版本及有效的文件限额",
            )?;
            require(
                service["delegation_entry"].is_null() == service["delegation_kind"].is_null(),
                "受托服务须同时声明 delegation_entry 和 delegation_kind（委托类型由入口协议解释）",
            )?;
            require(
                (service["delegation_entry"].is_null() || service["internal"] == true)
                    && (service["handler"].is_string()
                        || (service["internal"] != true
                            && service["dependencies"].is_null()
                            && service["catalog"] != true)),
                "受托服务必须限定内部访问，声明内部调用需要执行处理器",
            )?;
            if let Some(handler) = service["handler"].as_str() {
                require(
                    manifest
                        .runtime
                        .as_ref()
                        .is_some_and(|r| r.handlers.contains_key(handler)),
                    "服务处理器未注册",
                )?;
            }
            if let Some(operations) = service["operations"].as_object() {
                for (name, op) in operations {
                    let target = op["target"].as_str().unwrap_or_default();
                    if op.get("project_entity").is_some() {
                        require(
                            target == "domain.entity.put"
                                && op["kind"] == "command"
                                && op["effect"].is_null()
                                && op["fixed"]["type_ref"]
                                    .as_str()
                                    .is_some_and(|id| id.starts_with(&prefix))
                                && op["fixed"].get("entity_id").is_none(),
                            "项目单例仅可用于固定本包对象类型的工作台写入",
                        )?;
                    }
                    if let Some(issue) =
                        super::manifest::state_binding_issue(&manifest.id, name, op)
                    {
                        return Err(invalid(issue));
                    }
                    require(
                        !target.starts_with("service.")
                            && manifest.requires.rpc.iter().any(|s| s == target),
                        "服务操作必须使用已声明的领域能力",
                    )?;
                }
            }
        }
        let mut entity_types: BTreeMap<String, EntityType> = BTreeMap::new();
        if let Some(path) = &manifest.entity_types {
            entity_types = decode_contract(
                &ENTITY_TYPES_SCHEMA,
                files
                    .get(path)
                    .ok_or_else(|| invalid("领域对象类型文件缺失"))?,
            )?;
            for (reference, entity) in &entity_types {
                require(
                    reference.starts_with(&prefix) && !entity.name.trim().is_empty(),
                    "领域对象类型需要本包命名空间和有效名称",
                )?;
                require(
                    entity.relations.iter().all(|(name, rule)| {
                        is_identifier(name)
                            && rule.min_items <= rule.max_items
                            && entity_types.contains_key(&rule.target)
                    }),
                    "领域对象关系引用了无效类型或基数",
                )?;
                require(
                    entity.indexes.iter().collect::<BTreeSet<_>>().len() == entity.indexes.len()
                        && entity
                            .indexes
                            .iter()
                            .all(|field| is_identifier(field) && field.len() <= 64),
                    "领域对象索引字段必须是不重复的有效字段名",
                )?;
                require(
                    entity.artifact_fields.iter().collect::<BTreeSet<_>>().len()
                        == entity.artifact_fields.len()
                        && entity
                            .artifact_fields
                            .iter()
                            .all(|field| is_identifier(field) && field.len() <= 64),
                    "领域对象文件字段必须是不重复的有效字段名",
                )?;
                jsonschema::options()
                    .offline()
                    .build(&entity.schema)
                    .map_err(|_| invalid("领域对象 Schema 不可用"))?;
            }
        }
        for service in &manifest.services {
            for (name, op) in service["operations"].as_object().into_iter().flatten() {
                if matches!(op["effect"].as_str(), Some("state_get" | "state_put")) {
                    let reference = op["fixed"]["type_ref"].as_str().unwrap_or_default();
                    if !entity_types.contains_key(reference) {
                        return Err(invalid(format!(
                            "/services/operations/{name}/fixed/type_ref 引用了实体文件中未声明的 {reference}"
                        )));
                    }
                }
            }
        }
        if let Some(runtime) = &manifest.runtime {
            // Name the cause: the Agent that wrote the package has to correct it.
            if !runtime.entry.starts_with("runtime/")
                || !(runtime.entry.ends_with(".mjs") || runtime.entry.ends_with(".wasm"))
            {
                return Err(invalid(format!(
                    "领域运行入口 {} 必须位于 runtime/ 下，且是 .mjs 或 .wasm 文件",
                    runtime.entry
                )));
            }
            if !files.contains_key(&runtime.entry) {
                return Err(invalid(format!("领域运行入口 {} 不在包内", runtime.entry)));
            }
            if runtime.handlers.is_empty() {
                return Err(invalid("领域运行入口没有声明任何处理器"));
            }
            if let Some(name) = runtime
                .handlers
                .keys()
                .find(|name| !is_identifier(name) || !name.starts_with(&prefix))
            {
                return Err(invalid(format!(
                    "领域处理器 {name} 必须是有效标识符，并以领域标识加点开头（{prefix}）；领域标识取自 domain.json 顶层 id（{}），不是业务标识",
                    manifest.id
                )));
            }
            // A handler with its own module (one directory per service) runs in
            // a worker of its own; only JavaScript runtimes can split.
            for (name, handler) in &runtime.handlers {
                let Some(entry) = &handler.entry else {
                    continue;
                };
                if runtime.entry.ends_with(".wasm") {
                    return Err(invalid(format!(
                        "领域处理器 {name} 声明了独立入口 {entry}，但 WASM 运行端只有一个入口"
                    )));
                }
                if !entry.starts_with("services/") || !entry.ends_with(".mjs") {
                    return Err(invalid(format!(
                        "领域处理器 {name} 的入口 {entry} 必须是 services/<服务>/ 下的 .mjs 文件"
                    )));
                }
                if !files.contains_key(entry) {
                    return Err(invalid(format!(
                        "领域处理器 {name} 的入口 {entry} 不在包内"
                    )));
                }
            }
        }
        if let Some(runtime) = &manifest.runtime {
            if let Some(handler) = &runtime.project_connection {
                require(
                    runtime.handlers.get(handler).is_some_and(|handler| {
                        handler.core.is_none()
                            && handler.input_schema.is_some()
                            && handler.output_schema.is_some()
                    }),
                    "领域项目接入需要声明输入输出的纯处理器",
                )?;
            }
            // Each kernel input has the one selection that describes it, and no other.
            for handler in runtime.handlers.values() {
                match (
                    handler.core.as_deref(),
                    &handler.core_selection,
                    &handler.entities,
                ) {
                    (Some("domain.entities"), None, Some(selection)) => {
                        selection.validate()?;
                        if selection
                            .types
                            .iter()
                            .any(|kind| !entity_types.contains_key(kind))
                        {
                            return Err(invalid("领域处理器读取的对象类型没有在本包声明"));
                        }
                        if let Some(scope) = &selection.scope {
                            for reference in &selection.types {
                                let kind = &entity_types[reference];
                                if scope
                                    .index
                                    .as_ref()
                                    .is_some_and(|field| !kind.indexes.contains(field))
                                    || scope.relation.as_ref().is_some_and(|field| {
                                        kind.relations.get(field).is_none_or(|rule| {
                                            scope
                                                .target_type
                                                .as_ref()
                                                .is_some_and(|target| *target != rule.target)
                                        })
                                    })
                                {
                                    return Err(invalid("领域处理器使用了未声明的索引或关系"));
                                }
                            }
                        }
                    }
                    (Some(input), Some(selection), None)
                        if input != "domain.entities"
                            && devdesk_core::core_input_requires_selection(input) =>
                    {
                        devdesk_core::validate_core_input_selection(input, selection)?
                    }
                    (Some(input), None, None)
                        if input != "domain.entities"
                            && devdesk_core::extensions::core_input_known(input)
                            && !devdesk_core::core_input_requires_selection(input) => {}
                    (None, None, None) => {}
                    (Some(input), _, _) if !devdesk_core::extensions::core_input_known(input) => {
                        return Err(invalid(format!("未知的内核输入：{input}")));
                    }
                    _ => {
                        return Err(invalid("内核输入需要与它对应的选择声明：快照或领域对象"));
                    }
                }
            }
            for schema in runtime
                .handlers
                .values()
                .flat_map(|h| [&h.input_schema, &h.output_schema])
                .flatten()
            {
                jsonschema::options()
                    .offline()
                    .build(schema)
                    .map_err(|_| invalid("领域处理器 Schema 不可用"))?;
            }
        }
        for (reference, extension) in &manifest.extensions {
            let group = devdesk_core::extensions::extension_group(reference)
                .ok_or_else(|| invalid("领域包声明了未知的扩展组"))?;
            for (name, handler) in &extension.handlers {
                let declared = group
                    .hook(name)
                    .ok_or_else(|| invalid("扩展组没有声明这个钩子"))?;
                require(
                    manifest
                        .runtime
                        .as_ref()
                        .and_then(|runtime| runtime.handlers.get(handler))
                        .is_some_and(|handler| {
                            handler.input_schema.is_some()
                                && handler.output_schema.is_some()
                                && handler.core.as_deref() == declared.core.as_deref()
                        }),
                    "领域钩子需要声明输入输出的处理器，并使用该钩子要求的内核输入",
                )?;
            }
            for (collection, entries) in &extension.resources {
                require(
                    group.resources.iter().any(|name| name == collection),
                    "扩展组没有声明这个资源集合",
                )?;
                for path in entries.values() {
                    require(
                        path.starts_with("runtime/")
                            && files.get(path).is_some_and(|body| {
                                !body.is_empty()
                                    && body.len() <= 64 * 1024
                                    && std::str::from_utf8(body).is_ok()
                            }),
                        "扩展资源需要 runtime/ 下的有界文本文件",
                    )?;
                }
            }
        }
        let mut contributions: Vec<Contribution> = vec![];
        if let Some(ui) = &manifest.ui {
            contributions = decode_contract(
                &CONTRIBUTIONS_SCHEMA,
                files
                    .get(&ui.contributions)
                    .ok_or_else(|| invalid("领域界面声明缺失"))?,
            )?;
            let mut ids = BTreeSet::new();
            for contribution in &contributions {
                if !is_identifier(&contribution.id)
                    || !contribution.id.starts_with(&prefix)
                    || !ids.insert(contribution.id.as_str())
                    || contribution.title.trim().is_empty()
                    || if contribution.projection {
                        !contribution.query.starts_with("query.")
                            || !is_identifier(&contribution.query)
                            || contribution.context != "project"
                    } else {
                        manifest
                            .runtime
                            .as_ref()
                            .is_none_or(|r| !r.handlers.contains_key(&contribution.query))
                    }
                {
                    return Err(invalid("领域界面引用了无效的贡献或处理器"));
                }
            }
            let mut targets = BTreeSet::new();
            for target in &ui.targets {
                require(
                    target
                        .bindings
                        .iter()
                        .filter(|binding| binding.home)
                        .count()
                        <= 1,
                    "领域呈现目标最多标记一个首页",
                )?;
                let mut bindings = BTreeSet::new();
                if !is_identifier(&target.renderer)
                    || !targets.insert(&target.renderer)
                    || target.sdk == 0
                    || target.styles.iter().any(|style| {
                        target.renderer != "web.react"
                            || !style.starts_with("ui/web/")
                            || !style.ends_with(".css")
                            || !files.contains_key(style)
                    })
                    || target.bindings.iter().any(|binding| {
                        !ids.contains(binding.contribution.as_str())
                            || !bindings.insert(&binding.contribution)
                            || !binding.entry.starts_with("ui/")
                            || !files.contains_key(&binding.entry)
                            || !is_identifier(&binding.export)
                    })
                {
                    return Err(invalid("领域呈现入口无效"));
                }
            }
        }
        // A service's standard page may hand a section to this package's own
        // component; that component must be one of its declared contributions.
        let declared: BTreeSet<&str> = contributions.iter().map(|c| c.id.as_str()).collect();
        for service in &manifest.services {
            for slot in service["ui"]["slots"].as_object().into_iter().flatten() {
                let id = slot.1["contribution"].as_str().unwrap_or_default();
                require(
                    declared.contains(id),
                    format!("服务页面区块 {} 指向未声明的界面贡献 {id}", slot.0),
                )?;
            }
        }
        if let Some(body) = files.get("configurations/manifest.json") {
            let value: Value =
                serde_json::from_slice(body).map_err(|_| invalid("领域配置包清单不是有效 JSON"))?;
            if !CONFIGURATION_MANIFEST_SCHEMA.is_valid(&value) {
                return Err(invalid("领域配置包清单不符合出厂资源使用的 Schema"));
            }
        }
        let (sources, defaults, configuration) =
            if files.contains_key("configurations/manifest.json") {
                let bundle = factory_bundle::read_bundle(|path| {
                    files
                        .get(&format!("configurations/{path}"))
                        .and_then(|body| std::str::from_utf8(body).ok())
                        .ok_or_else(|| invalid("领域源文件缺失或编码无效"))
                })?;
                check_extension_references(&bundle.entries, &manifest.requires.extensions)?;
                let provided = provided_sources(&manifest)?;
                model_entry::validate(
                    &bundle.defaults,
                    &bundle.entries,
                    &entity_types,
                    &provided,
                    &manifest,
                )?;
                let configuration = match devdesk_core::validate_domain_configuration(
                    &prefix, &bundle, &provided, None,
                ) {
                    Err(error) if error.code == "not_found" => {
                        let Some(root) =
                            installed_root.filter(|root| root.join("global.sqlite3").is_file())
                        else {
                            return Err(error);
                        };
                        let installed = GlobalStore::read_configuration(root)?;
                        devdesk_core::validate_domain_configuration(
                            &prefix,
                            &bundle,
                            &provided,
                            Some(&installed.state),
                        )?
                    }
                    result => result?,
                };
                (bundle.entries, bundle.defaults, configuration)
            } else {
                (vec![], json!({}), Default::default())
            };
        for workflow in sources.iter().filter(|source| source.r#type == "workflow") {
            let document: WorkflowDefinition = workflow.decode()?;
            for contract in document.operation_evidence.values() {
                require(
                    contract.verifier.starts_with(&prefix)
                        && manifest
                            .runtime
                            .as_ref()
                            .and_then(|runtime| runtime.handlers.get(&contract.verifier))
                            .is_some_and(|handler| handler.core.is_none()),
                    "工作流证据验证器必须由同一领域包注册",
                )?;
            }
        }
        check_tools(&prefix, &manifest, &sources)?;
        for (owner, entity) in &entity_types {
            for (reference, binding) in &entity.workflows {
                let workflow = sources
                    .iter()
                    .find(|row| row.r#type == "workflow" && row.id == *reference)
                    .ok_or_else(|| invalid("领域对象引用了未声明的工作流"))?;
                require(
                    workflow.data["inputs"].get(&binding.input).is_some()
                        && binding
                            .owner_relations
                            .keys()
                            .all(|port| binding.outputs.contains_key(port))
                        && binding.outputs.iter().all(|(name, target)| {
                            entity_types.get(target).is_some_and(|target| {
                                let links = binding
                                    .owner_relations
                                    .get(name)
                                    .map(Vec::as_slice)
                                    .unwrap_or_default();
                                links.iter().collect::<BTreeSet<_>>().len() == links.len()
                                    && links.iter().all(|link| target.relations.contains_key(link))
                                    && target.relations.iter().all(|(key, rule)| {
                                        if links.contains(key) {
                                            &rule.target == owner
                                                && rule.min_items <= 1
                                                && rule.max_items >= 1
                                        } else {
                                            rule.min_items == 0
                                        }
                                    })
                            }) && workflow.data["outputs"].get(name).is_some_and(|source| {
                                source["step"]
                                    .as_str()
                                    .is_some_and(|step| !step.starts_with('$'))
                                    && source["pointer"].as_str().is_none_or(str::is_empty)
                            })
                        }),
                    "领域对象工作流绑定引用了无效的输入或产物",
                )?;
            }
        }
        let mut integration_templates: BTreeMap<String, devdesk_domain::IntegrationTemplate> =
            BTreeMap::new();
        if let Some(path) = &manifest.integration_templates {
            integration_templates = decode_contract(
                &INTEGRATION_TEMPLATES_SCHEMA,
                files
                    .get(path)
                    .ok_or_else(|| invalid("领域集成模板文件缺失"))?,
            )?;
            for (template_id, template) in &integration_templates {
                require(
                    template_id.starts_with(&prefix),
                    "领域集成模板需要使用本包命名空间",
                )?;
                template.validate()?;
                for op in template.operations.values() {
                    jsonschema::options()
                        .offline()
                        .build(&op.input_schema)
                        .map_err(|_| invalid("集成模板输入 Schema 不可用"))?;
                    if let Some(output_schema) = &op.output_schema {
                        jsonschema::options()
                            .offline()
                            .build(output_schema)
                            .map_err(|_| invalid("集成模板输出 Schema 不可用"))?;
                    }
                }
            }
        }
        for service in &manifest.services {
            if service["internal"] != true
                && !devdesk_core::service_runtime::capability::declaration(service).is_null()
            {
                devdesk_core::service_runtime::capability::inventory(&manifest.services, service)?;
            }
        }
        let capabilities = devdesk_core::domain_protocol::Capabilities::current();
        capabilities.negotiate(&manifest.requires)?;
        gate_extensions(&manifest, &sources)?;
        let automation_sources = automation_sources(&sources, &entity_types, &defaults)?;
        Ok(Self {
            digest: digest(bytes),
            manifest,
            files,
            contributions,
            sources: sources.into(),
            automation_sources: Arc::new(automation_sources),
            role_agent_bindings: configuration.role_agent_bindings,
            agent_workflows: configuration.agent_workflows,
            agent_auto_workflows: configuration.agent_auto_workflows,
            defaults,
            entity_types,
            integration_templates,
            verified_signature,
        })
    }

    pub(super) fn signature_report(
        &self,
        trusted_keys: &[signature::TrustedKey],
    ) -> signature::SignatureReport {
        let mut report = self.verified_signature.clone();
        if report.status == "self_signed"
            && let Some(pk) = report.public_key.as_deref()
            && let Some(trusted) = trusted_keys
                .iter()
                .find(|k| k.public_key.trim() == pk.trim())
        {
            report.status = "trusted".into();
            report.key_id = Some(trusted.key_id.clone());
            report.publisher = Some(trusted.publisher.clone());
        }
        report
    }

    pub(super) fn permission_review(&self, trusted_keys: &[signature::TrustedKey]) -> Value {
        let sig = self.signature_report(trusted_keys);
        let mut risk_flags = BTreeSet::<&'static str>::new();
        match sig.status.as_str() {
            "unsigned" => {
                risk_flags.insert("unsigned_package");
            }
            "self_signed" => {
                risk_flags.insert("untrusted_signer");
            }
            _ => {}
        }
        if self
            .manifest
            .requires
            .extensions
            .iter()
            .any(|ext| devdesk_core::extension_is_privileged(ext))
        {
            risk_flags.insert("privileged_extension");
        }
        let mut templates = Vec::new();
        for (id, tpl) in &self.integration_templates {
            risk_flags.insert("external_network_integration");
            let ops: Vec<Value> = tpl
                .operations
                .iter()
                .map(|(name, op)| {
                    if op.effect != "read_only" {
                        risk_flags.insert("mutating_external_tool");
                    }
                    json!({
                        "name": name,
                        "effect": op.effect,
                        "has_reconcile": op.reconcile_operation.is_some(),
                    })
                })
                .collect();
            templates.push(json!({
                "id": id,
                "kind": tpl.kind,
                "default_base_url": tpl.default_base_url,
                "auth_slots": tpl.auth_slots,
                "operations": ops,
            }));
        }
        let entity_types: Vec<Value> = self
            .entity_types
            .iter()
            .map(|(type_ref, spec)| {
                json!({
                    "type_ref": type_ref,
                    "indexes": spec.indexes,
                    "artifact_fields": spec.artifact_fields,
                })
            })
            .collect();
        let hooks: Vec<String> = self
            .manifest
            .extensions
            .iter()
            .flat_map(|(ext, decl)| decl.handlers.keys().map(move |h| format!("{ext}:{h}")))
            .collect();
        let core_inputs: Vec<String> = self
            .manifest
            .runtime
            .as_ref()
            .map(|rt| {
                rt.handlers
                    .values()
                    .filter_map(|h| h.core.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect()
            })
            .unwrap_or_default();
        let ui_targets: Vec<Value> = self
            .manifest
            .ui
            .as_ref()
            .map(|ui| {
                ui.targets
                    .iter()
                    .map(|t| json!({"renderer": t.renderer}))
                    .collect()
            })
            .unwrap_or_default();
        let body = json!({
            "package": {
                "id": self.manifest.id,
                "version": self.manifest.version,
                "digest": self.digest,
                "domain_protocol": self.manifest.domain_protocol,
            },
            "signature": sig,
            "required_extensions": self.manifest.requires.extensions,
            "required_platform_handlers": self.manifest.requires.handlers,
            "required_rpc": self.manifest.requires.rpc,
            "required_core_inputs": core_inputs,
            "declared_hooks": hooks,
            "integration_templates": templates,
            "entity_types": entity_types,
            "ui_targets": ui_targets,
            "risk_flags": risk_flags.into_iter().collect::<Vec<_>>(),
        });
        let mut out = body;
        if !self.manifest.businesses.is_empty() {
            out["businesses"] = json!(self.manifest.businesses);
            out["service_permissions"]=json!(self.manifest.services.iter().map(|s|{let mut row=json!({
                "id":s["id"],"version":s["version"],"internal":s["internal"]==true,
                "modes":s["modes"],"materials":s["materials"],"dependencies":s["dependencies"],
                "min_files":s["min_files"],"max_files":s["max_files"],
                "operations":s["operations"].as_object().into_iter().flatten()
                    .map(|(id,op)|json!({"id":id,"kind":op["kind"],"target":op["target"]})).collect::<Vec<_>>()
            }); if s["ocr"].is_array() { row["ocr"] = s["ocr"].clone(); } row }).collect::<Vec<_>>());
        }
        let review_digest = digest(out.to_string().as_bytes());
        out["review_digest"] = json!(review_digest);
        out
    }

    /// The package's businesses with their page entry and the services a
    /// caller may use (not internal, with a handler): the shell offers the
    /// platform's standard page for each of them.
    pub(super) fn business_pages(&self) -> Value {
        let offered = |id: &Value, version: &Value| {
            self.manifest.services.iter().find(|s| {
                &s["id"] == id
                    && &s["version"] == version
                    && s["internal"] != true
                    && s["handler"].is_string()
            })
        };
        json!(
            self.manifest
                .businesses
                .iter()
                .map(|b| {
                    let services = b["services"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|r| offered(&r["id"], &r["version"]))
                        .map(|s| json!({"id":s["id"],"version":s["version"],"title":s["title"]}))
                        .collect::<Vec<_>>();
                    json!({"id":b["id"],"title":b["title"],"entry":b["entry"],"services":services})
                })
                .collect::<Vec<_>>()
        )
    }

    pub(super) fn summary(&self) -> Value {
        json!({"digest":self.digest,"id":self.manifest.id,"version":self.manifest.version})
    }

    pub(super) fn runtime(&self) -> Option<&Runtime> {
        self.manifest.runtime.as_ref()
    }

    /// The handler bound to `hook` of the extension `group`; `None` when none is bound.
    pub(super) fn hook(&self, group: &str, hook: &str) -> Option<(&String, &Handler)> {
        let name = self.manifest.extensions.get(group)?.handlers.get(hook)?;
        self.runtime()?.handlers.get_key_value(name)
    }

    pub(super) fn resource(&self, group: &str, collection: &str, key: &str) -> Option<&str> {
        self.manifest
            .extensions
            .get(group)?
            .resources
            .get(collection)?
            .get(key)
            .map(String::as_str)
    }
}

/// A tool of the package names one of its own handlers under its own namespace; a platform
/// tool it publishes names a handler this kernel has.
pub(super) fn check_tools(
    prefix: &str,
    manifest: &Manifest,
    sources: &[ConfigurationRecord],
) -> Result<()> {
    for source in sources.iter().filter(|source| source.r#type == "tool") {
        let Some(implementation) = source.data["implementation"].as_str() else {
            continue;
        };
        if implementation == "domain" {
            let tool: devdesk_domain::ToolDefinition = source.decode()?;
            require(
                tool.qualified_name.starts_with(prefix)
                    && tool.handler.as_deref().is_some_and(|handler| {
                        manifest
                            .runtime
                            .as_ref()
                            .is_some_and(|runtime| runtime.handlers.contains_key(handler))
                    }),
                "领域工具需要本包命名空间下的名称和本包注册的处理器",
            )?;
        } else if implementation == "platform" {
            let name = source.data["qualified_name"].as_str().unwrap_or_default();
            if !devdesk_core::handler_known(name) {
                return Err(err(
                    "handler_unsupported",
                    format!("领域包发布了本 Host 没有的平台处理器 {name} 上的工具"),
                ));
            }
        }
    }
    Ok(())
}

/// What the extensions provide to a package: the tools of the groups it requires, and with them
/// the other sources of the same extension, such as a sandbox those tools run in.
/// Internal tools are left out: only the kernel or the extension itself calls them.
pub(super) fn extension_sources(required: &[String]) -> Result<Vec<ConfigurationRecord>> {
    let mut provided = Vec::new();
    for bundle in devdesk_core::registered_extension_bundles() {
        let (tools, shared): (Vec<_>, Vec<_>) = bundle
            .entries
            .into_iter()
            .partition(|source| source.r#type == "tool");
        let before = provided.len();
        for source in tools {
            let in_required_group = devdesk_core::extensions::group_of_handler(
                source.data["qualified_name"].as_str().unwrap_or_default(),
            )
            .is_some_and(|group| group.is_required_by(required));
            if !in_required_group {
                continue;
            }
            let definition: devdesk_domain::ToolDefinition = source.decode()?;
            if devdesk_core::definition_categories(&definition)
                .contains(&devdesk_domain::ToolCategory::Internal)
            {
                continue;
            }
            provided.push(source);
        }
        if provided.len() > before {
            provided.extend(shared);
        }
    }
    Ok(provided)
}

/// The kernel's sources a package's configuration may reference: everything the kernel
/// publishes, and the extension tools of the groups the package requires.
pub(super) fn provided_sources(manifest: &Manifest) -> Result<Vec<ConfigurationRecord>> {
    crate::factory_bundle::initialize()?;
    let mut provided = devdesk_core::builtin_sources()?;
    provided.extend(extension_sources(&manifest.requires.extensions)?);
    Ok(provided)
}

/// A package may use an extension tool only through the group it belongs to. Naming the
/// group it did not require says more than the unresolved reference the check would find.
pub(super) fn check_extension_references(
    sources: &[ConfigurationRecord],
    required: &[String],
) -> Result<()> {
    let tools: Vec<ConfigurationRecord> = devdesk_core::registered_extension_bundles()
        .into_iter()
        .flat_map(|bundle| bundle.entries)
        .collect();
    for source in sources {
        for edge in configuration_edges(source)? {
            let Some(tool) = tools.iter().find(|tool| tool.id == edge.to) else {
                continue;
            };
            let handler = tool.data["qualified_name"].as_str().unwrap_or_default();
            if let Some(group) = devdesk_core::extensions::group_of_handler(handler)
                && !group.is_required_by(required)
            {
                return Err(err(
                    "extension_unavailable",
                    format!(
                        "领域源 {} 引用的 {} 由扩展组 {} 提供，领域包没有声明依赖",
                        source.definition_id,
                        edge.to,
                        group.reference()
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// A package reaches an extension group only by requiring it, whether through a hook it
/// binds, a kernel input it declares or a platform tool it publishes or names as a producer.
pub(super) fn gate_extensions(manifest: &Manifest, sources: &[ConfigurationRecord]) -> Result<()> {
    let declared = manifest
        .extensions
        .keys()
        .any(|reference| !manifest.requires.extensions.contains(reference));
    if declared {
        return Err(err(
            "extension_unavailable",
            "领域包在扩展组下绑定了钩子或资源，但没有在 requires.extensions 中声明依赖",
        ));
    }
    let group = |provided: Option<devdesk_core::ExtensionDescriptor>, what: &str| match provided {
        None => Ok(()),
        Some(group) => group
            .is_required_by(&manifest.requires.extensions)
            .then_some(())
            .ok_or_else(|| {
                err(
                    "extension_unavailable",
                    format!(
                        "{what}由扩展组 {} 提供，领域包没有声明依赖",
                        group.reference()
                    ),
                )
            }),
    };
    if let Some(runtime) = &manifest.runtime {
        for handler in runtime.handlers.values() {
            if let Some(core) = &handler.core {
                group(
                    devdesk_core::extensions::group_of_core_input(core.as_str()),
                    "这个内核输入 ",
                )?;
            }
        }
    }
    for source in sources {
        match source.r#type.as_str() {
            "tool" if source.data["implementation"] == "platform" => {
                let name = source.data["qualified_name"].as_str().unwrap_or_default();
                group(
                    devdesk_core::extensions::group_of_handler(name),
                    &format!("平台工具 {name} "),
                )?;
            }
            "delivery_type" => {
                for name in source.data["producer"]["tools"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    group(
                        devdesk_core::extensions::group_of_handler(name),
                        &format!("交付的来源工具 {name} "),
                    )?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

// Entity workflows own their private closure. Anything also reached by an
// ordinary source or a package default stays in the editable directory.
pub(super) fn automation_sources(
    sources: &[ConfigurationRecord],
    entity_types: &BTreeMap<String, EntityType>,
    defaults: &Value,
) -> Result<BTreeSet<Id>> {
    if entity_types
        .values()
        .all(|entity| entity.workflows.is_empty())
    {
        return Ok(BTreeSet::new());
    }
    let edges: BTreeMap<_, _> = sources
        .iter()
        .map(|source| configuration_edges(source).map(|edges| (source.id.as_str(), edges)))
        .collect::<Result<_>>()?;
    let descendants = |mut pending: Vec<Id>| {
        let mut visited = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if let Some(children) = edges.get(id.as_str())
                && visited.insert(id)
            {
                pending.extend(children.iter().map(|edge| edge.to.clone()));
            }
        }
        visited
    };
    let private = descendants(
        entity_types
            .values()
            .flat_map(|entity| entity.workflows.keys().cloned())
            .collect(),
    );
    let mut visible: Vec<_> = edges
        .keys()
        .copied()
        .filter(|id| !private.contains(*id))
        .map(str::to_owned)
        .collect();
    visible.extend(
        defaults
            .as_object()
            .into_iter()
            .flat_map(|values| values.values().filter_map(Value::as_str))
            .map(str::to_owned),
    );
    let visible = descendants(visible);
    Ok(private
        .into_iter()
        .filter(|id| !visible.contains(id))
        .collect())
}
/// Parses a packaged domain archive into the catalog sources (required extension tools
/// followed by the package's own configurations) and its declared defaults for tests.
#[cfg(any(test, feature = "test-fixtures"))]
pub fn package_catalog_sources(archive: &[u8]) -> Result<(Vec<ConfigurationRecord>, Value)> {
    let package = Package::read(archive, None)?;
    let mut records = extension_sources(&package.manifest.requires.extensions)?;
    records.extend(package.sources.iter().cloned());
    Ok((records, package.defaults))
}
