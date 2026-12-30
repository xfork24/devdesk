use super::*;

impl Workspace {
    pub(super) fn role_experience_project<'a>(
        &self,
        params: &'a Value,
        selection: &Value,
        domain_epoch: Option<u64>,
    ) -> Result<Option<&'a str>> {
        if params["scope"] == "global" {
            require(params["project_id"].is_null(), "全局经验不能同时指定项目")?;
            let role = devdesk_core::read_models::identifier(selection, "role_id")?;
            let (catalog, _, _) = self.configuration_bundle(domain_epoch)?;
            require(
                catalog.records("role").any(|record| {
                    record.definition_id == role
                        && !catalog.is_archived(record)
                        && record.scope.is_global()
                }),
                "当前工作台没有此 Role",
            )?;
            return Ok(None);
        }
        let project = params["project_id"]
            .as_str()
            .ok_or_else(|| err("project_required", "角色经验查询需要当前项目"))?;
        self.require_listed_project(project)?;
        require(
            self.global.project(project)?.is_some(),
            "经验查询需要已登记项目",
        )?;
        Ok(Some(project))
    }

    pub(super) fn experience_scope(
        &self,
        params: &Value,
        query: &Value,
        domain_epoch: Option<u64>,
    ) -> Result<String> {
        if params["scope"] == "global" {
            require(params["project_id"].is_null(), "全局讨论不能同时指定项目")?;
            let instance = devdesk_core::read_models::identifier(query, "agent_instance_id")?;
            let sources = experience::discussion_catalog(
                Path::new(&self.global.root()),
                self.project_visibility(domain_epoch)?.as_ref(),
            )?;
            let origin = sources
                .iter()
                .find(|r| r.id == instance && r.r#type == "agent_instance")
                .ok_or_else(|| err("not_found", "此工作台没有该 Agent 实例"))?;
            return Ok(origin
                .scope
                .project_id()
                .unwrap_or(GLOBAL_DISCUSSION_NAMESPACE)
                .to_owned());
        }
        let pid = params["project_id"]
            .as_str()
            .ok_or_else(|| err("project_required", "经验查询需要当前项目"))?
            .to_owned();
        require(
            query
                .get("source_project_id")
                .is_none_or(|source| source == &pid),
            "项目会话只允许查看本项目经验",
        )?;
        if self.global.project(&pid)?.is_none() {
            return Err(err("not_found", "经验查询需要已登记项目"));
        }
        Ok(pid)
    }

    pub(super) fn restore_experience(
        &self,
        params: &Value,
        e: &Engine,
        domain_epoch: Option<u64>,
        origin: RequestOrigin<'_>,
    ) -> Result<Value> {
        let p = &params["payload"];
        let read_pid = self.experience_scope(params, p, domain_epoch)?;
        let pid = if params["scope"] == "global" {
            GLOBAL_DISCUSSION_NAMESPACE.to_owned()
        } else {
            read_pid.clone()
        };
        require(p["snapshot_id"].is_string(), "恢复需要选择具体快照")?;
        let detail = experience::query(Path::new(&self.global.root()), &read_pid, p)?;
        let command: Command = serde_json::from_value(params.clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        if detail["entry"]["work_owner"]["kind"] == "entity" {
            require(
                detail["entry"]["work_owner"]["project"] == pid
                    && command.target.as_deref() == detail["entry"]["work_owner"]["id"].as_str(),
                "对象经验只能恢复到原项目和对象",
            )?;
        }
        let snapid = e.import_experience(
            &command,
            &pid,
            &detail,
            &origin.context((pid != GLOBAL_DISCUSSION_NAMESPACE).then(|| pid.clone()))?,
        )?;
        let mut opened = command;
        opened.command_id = format!("{}:restore-session", opened.command_id);
        opened.payload = json!({"agent_instance_id":p["agent_instance_id"],"snapshot_id":snapid,"work_type":"discussion","force_new":true});
        // Use session.open's own idempotency key; the import is independently idempotent.
        self.open_conversation(e, opened, origin)
    }

    /// `draining`: only what a running turn waits for is carried out.
    pub(super) fn tick_workflow_engine(
        &self,
        e: &Engine,
        draining: bool,
        should_stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        if should_stop() {
            return Ok(());
        }
        // Engine::tick owns evaluation. These two Host passes only deliver the
        // durable intents around it; re-evaluating here restores the same history
        // twice more while a native worker is waiting for its next poll.
        let mut deferred = vec![];
        for intent in e.pending_workflow_intents()? {
            if should_stop() {
                return Ok(());
            }
            let method = intent.data["method"]
                .as_str()
                .ok_or_else(|| err("storage", "流程意图缺少动作"))?;
            let command: Command = serde_json::from_value(intent.data["command"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
            if draining && !drain::awaited_by_a_turn(&intent.data) {
                continue;
            }
            if !e.workflow_intent_drivable(&intent)? {
                continue;
            }
            if should_stop() {
                return Ok(());
            }
            let result = match method {
                "workflow.tool.execute" => self.execute_configured_tool(e, command),
                "session.open" => e.open_prepared_session(&self.session_resources(), command),
                _ => e.execute(method, command),
            };
            let ready = if method == "workflow.tool.execute" {
                result
                    .as_ref()
                    .ok()
                    .and_then(|value| value["id"].as_str())
                    .map(str::to_owned)
            } else {
                None
            };
            // Persist the dispatched result even if shutdown was requested during the call.
            e.observe_workflow_intent(&intent, &result).map_err(|error| error.with_context("Workspace::tick_workflow_engine", json!({"project_id":e.store.project_id(),"intent_id":intent.id,"method":method,"command_id":intent.data["command"]["command_id"],"target":intent.data["command"]["target"],"execution_id":intent.data["execution_authority"]["execution_id"],"workflow_instances":intent.data["execution_authority"]["instances"]})))?;
            if let Err(error) = &result
                && error.retryable_conflict()
                && e.workflow_intent_drivable(&intent)?
            {
                deferred.push(error.clone().with_context("Workspace::tick_workflow_engine",json!({"project_id":e.store.project_id(),"intent_id":intent.id,"method":method,"command_id":intent.data["command"]["command_id"],"execution_id":intent.data["execution_authority"]["execution_id"],"workflow_instances":intent.data["execution_authority"]["instances"]})));
            }
            if should_stop() {
                return Ok(());
            }
            if let Some(id) = ready
                && e.store.native_platform_tool_prepared(&id)?
            {
                e.drive_ready_native_platform_tool(&id)?;
            }
        }
        if should_stop() {
            return Ok(());
        }
        if deferred.is_empty() {
            Ok(())
        } else {
            let first = deferred[0].clone();
            Err(first.with_context("deferred workflow intents", json!({"conflicts":deferred})))
        }
    }
    pub(super) fn governance_dispatch(
        &self,
        method: &str,
        params: &Value,
        domain_epoch: Option<u64>,
        origin: RequestOrigin<'_>,
    ) -> Option<Result<Value>> {
        // Both public names must bind the same reviewer and project before
        // returning the preview. A generic query only returns the raw plan hash.
        let method = match method {
            "query.workflow_change_preview" => "workflow.change.preview",
            other => other,
        };
        if method.starts_with("configuration.transfer.") {
            return Some((|| {
                let project = self.project_engine(params["project_id"].as_str())?;
                let command: Command = serde_json::from_value(params.clone())
                    .map_err(|e| err("invalid_params", e.to_string()))?;
                match method {
                    "configuration.transfer.stage" => {
                        self.sync_configuration(&project)?;
                        self.configuration
                            .stage_configuration_transfer(&project, command)
                    }
                    "configuration.transfer.apply" => self
                        .configuration
                        .configuration_transfer_command(&project, &command, true),
                    "configuration.transfer.cancel" => self
                        .configuration
                        .configuration_transfer_command(&project, &command, false),
                    _ => Err(err("method_not_found", "未知跨库配置操作")),
                }
            })());
        }
        let command = method == "configuration.change.apply"
            || method == "standard.capture"
            || method == "standard.archive"
            || method == "work.configuration.update"
            || method == "configuration.retire"
            || (method.starts_with("workflow.")
                && ![
                    "workflow.inspect",
                    "workflow.change.preview",
                    "workflow.rework.preview",
                    "workflow.execution.inspect",
                    "workflow.outputs.read",
                    "workflow.events.read",
                ]
                .contains(&method))
            || method.starts_with("model.")
            || method.starts_with("model_provider.")
            || method.starts_with("model_catalog.")
            || method.starts_with("tool.")
            || method.starts_with("harness.")
            || method.starts_with("sandbox.")
            || method.starts_with("role.")
            || method.starts_with("capability.")
            || method.starts_with("delivery_type.")
            || method.starts_with("agent.instance.")
            || (["skill.create", "skill.revise", "spec.create", "spec.revise"].contains(&method)
                && params["payload"].get("data").is_some())
            || (["agent.create", "agent.revise"].contains(&method)
                && params["payload"].get("data").is_some());
        let query = [
            "configuration.change.preview",
            "query.configuration_graph",
            "query.spec_lint",
            "workflow.inspect",
            "workflow.change.preview",
            "workflow.rework.preview",
            "workflow.execution.inspect",
            "workflow.outputs.read",
            "workflow.events.read",
            "standard.capture.preview",
            "query.standard",
            "query.standard_diff",
            "query.standard_usage",
            "query.work_standard_diff",
            "query.work_standard_choices",
            "query.work_configuration",
            "query.standard_catalog",
            "query.project_standard_preview",
            "query.workflow_task_preview",
            "query.workflow_requirements",
            "query.specification_audit",
            "query.capabilities",
            "query.configuration_references",
            "query.configurations",
            "query.workflows",
            "query.workflow",
            "query.workflow_draft",
            "query.workflow_validation",
            "query.workflow_preview",
            "query.workflow_version_diff",
            "query.agent_instances",
            "query.roles",
            "query.agent_revision",
        ]
        .contains(&method);
        if !command && !query {
            return None;
        }
        Some((|| {
            let target = params["target"].as_str().or_else(|| params["id"].as_str());
            let retirement = matches!(method, "role.delete" | "configuration.retire");
            let (catalog, catalog_clock) =
                if matches!(method, "query.standard_usage" | "query.standard_diff") {
                    let (catalog, clock, _) = self.configuration_bundle(domain_epoch)?;
                    (catalog, clock)
                } else {
                    (self.global.configuration_snapshot()?, String::new())
                };
            let global = catalog.state.as_ref();
            let target_global = if let Some(id) = target {
                catalog.record(id).is_some()
                    || self
                        .global
                        .read_resources(&[concurrency::ResourceKey::new("governance", id)])?[0]
                        .value
                        .is_some()
                    || match domain_epoch {
                        Some(epoch) => self
                            .domain_packages()?
                            .domain_sources_at(None, epoch)?
                            .iter()
                            .any(|source| source.id == id),
                        None => false,
                    }
            } else {
                false
            };
            if [
                "query.work_standard_diff",
                "query.work_standard_choices",
                "query.standard_diff",
            ]
            .contains(&method)
            {
                let mut states = Vec::new();
                let needs_project = method != "query.standard_diff"
                    || [
                        ("before_ref", "before_project_id"),
                        ("after_ref", "after_project_id"),
                    ]
                    .into_iter()
                    .any(|(reference, project)| {
                        params[project].is_string()
                            || params[reference]
                                .as_str()
                                .is_some_and(|id| global.configuration(id).is_err())
                    });
                if needs_project {
                    let visibility = self.project_visibility(domain_epoch)?;
                    let mut offset = 0;
                    loop {
                        crate::check_read_cancelled()?;
                        let (projects, total) = self.global.projects(offset, 100)?;
                        for project in projects.iter().filter(|project| {
                            visibility
                                .as_ref()
                                .is_none_or(|scope| scope.includes(&project.id))
                        }) {
                            crate::check_read_cancelled()?;
                            if self.global.removed_project_missing(&project.id)? {
                                continue;
                            }
                            let engine = self.project_engine(Some(&project.id))?;
                            let state = if method == "query.standard_diff" {
                                let local = engine.store.configuration_snapshot()?;
                                self.configuration_view(
                                    &catalog,
                                    &local,
                                    &project.id,
                                    &catalog_clock,
                                )?
                                .state
                                .as_ref()
                                .clone()
                            } else {
                                engine.store.standard_work_snapshot(None)?
                            };
                            states.push((project.clone(), state));
                        }
                        offset += projects.len();
                        if offset >= total || projects.is_empty() {
                            break;
                        }
                    }
                }
                if method == "query.work_standard_choices" {
                    let records = states
                        .iter()
                        .flat_map(|(project, state)| {
                            work_standard_choices(state).into_iter().map(|mut value| {
                                value["project_title"] = json!(project.title);
                                value
                            })
                        })
                        .collect::<Vec<_>>();
                    let offset = params["offset"].as_u64().unwrap_or(0) as usize;
                    let limit = params["limit"].as_u64().unwrap_or(100).clamp(1, 100) as usize;
                    return Ok(
                        json!({"total":records.len(),"offset":offset,"records":records.into_iter().skip(offset).take(limit).collect::<Vec<_>>()}),
                    );
                }
                if method == "query.work_standard_diff" {
                    let find = |key: &str, project_key: &str| -> Result<&ProjectState> {
                        let owner = params[key]
                            .as_str()
                            .ok_or_else(|| err("invalid_params", format!("缺少 {key}")))?;
                        states
                            .iter()
                            .find(|(project, state)| {
                                params[project_key]
                                    .as_str()
                                    .is_none_or(|id| project.id == id)
                                    && work_reference(state, owner).is_ok()
                            })
                            .map(|(_, state)| state)
                            .ok_or_else(|| err("not_found", "工作不在可访问的项目中"))
                    };
                    return compare_work_standards(
                        find("before_owner_id", "before_project_id")?,
                        find("after_owner_id", "after_project_id")?,
                        params,
                    );
                }
                let resolve =
                    |key: &str, project_key: &str, entry_key: &str| -> Result<StandardSnapshot> {
                        let reference = params[key]
                            .as_str()
                            .ok_or_else(|| err("invalid_params", format!("缺少 {key}")))?;
                        let (state, scope) = if let Some((project, state)) =
                            states.iter().find(|(project, state)| {
                                params[project_key].as_str() == Some(project.id.as_str())
                                    && state.configuration(reference).is_ok()
                            }) {
                            (state, Scope::project(project.id.clone()))
                        } else if params[project_key].is_string() {
                            return Err(err("not_found", "规范不在指定项目中"));
                        } else if global.configuration(reference).is_ok() {
                            (global, Scope::global())
                        } else {
                            let (project, state) = states
                                .iter()
                                .find(|(_, state)| state.configuration(reference).is_ok())
                                .ok_or_else(|| err("not_found", "规范不在可访问的项目中"))?;
                            (state, Scope::project(project.id.clone()))
                        };
                        let snapshot = standard_snapshot(state, reference, &scope)?;
                        if let Some(entry) = params[entry_key].as_str() {
                            standard_entry_snapshot(&snapshot, entry)
                        } else {
                            Ok(snapshot)
                        }
                    };
                let left = resolve("before_ref", "before_project_id", "before_workflow_ref")?;
                let right = resolve("after_ref", "after_project_id", "after_workflow_ref")?;
                return Ok(diff_standard_snapshots(&left, &right));
            }

            if method == "query.standard_usage"
                && let Some(reference) = params["id"].as_str()
            {
                let project = params["project_id"].as_str();
                let visibility = self.project_visibility(domain_epoch)?;
                let mut records = Vec::new();
                let mut read_usage = |engine: &Engine, project: &str| -> Result<()> {
                    let state = engine.store.standard_work_snapshot(Some(reference))?;
                    records.extend(state.governance.into_iter().filter(|r| {
                        [
                            "project_configuration",
                            "work_configuration",
                            "workflow_plan_revision",
                        ]
                        .contains(&r.r#type.as_str())
                            && r.data["standard_ref"] == reference
                            && r.scope.project_id() == Some(project)
                    }));
                    Ok(())
                };
                if let Some(id) = project {
                    require(
                        visibility.as_ref().is_none_or(|scope| scope.includes(id)),
                        "项目不在当前领域中",
                    )?;
                    let engine = self.project_engine(Some(id))?;
                    let local = engine.store.configuration_snapshot()?;
                    let view = self.configuration_view(&catalog, &local, id, &catalog_clock)?;
                    standard_snapshot(&view.state, reference, &Scope::project(id))?;
                    read_usage(&engine, id)?;
                } else {
                    standard_snapshot(global, reference, &Scope::global())?;
                    let mut offset = 0;
                    loop {
                        crate::check_read_cancelled()?;
                        let (projects, total) = self.global.projects(offset, 100)?;
                        for project in projects.iter().filter(|project| {
                            visibility
                                .as_ref()
                                .is_none_or(|scope| scope.includes(&project.id))
                        }) {
                            crate::check_read_cancelled()?;
                            if !self.global.removed_project_missing(&project.id)? {
                                let engine = self.project_engine(Some(&project.id))?;
                                read_usage(&engine, &project.id)?;
                            }
                        }
                        offset += projects.len();
                        if offset >= total || projects.is_empty() {
                            break;
                        }
                    }
                }
                let offset = params["offset"].as_u64().unwrap_or(0) as usize;
                let limit = params["limit"]
                    .as_u64()
                    .unwrap_or(100)
                    .clamp(1, if project.is_some() { 1000 } else { 100 })
                    as usize;
                return Ok(
                    json!({"total":records.len(),"offset":offset,"records":records.into_iter().skip(offset).take(limit).collect::<Vec<_>>()}),
                );
            }
            let explicit_scope = params
                .get("scope")
                .or_else(|| params["payload"].get("scope"));
            let local = !method.starts_with("role.")
                && ((params["project_id"].is_string()
                    && [
                        "configuration.change.apply",
                        "configuration.change.preview",
                        "workflow.rework.preview",
                        "query.configuration_graph",
                        "query.project_standard_preview",
                        "query.spec_lint",
                    ]
                    .contains(&method))
                    || (params["project_id"].is_string()
                        && (method.starts_with("query.workflow")
                            || method == "query.specification_audit"
                            || method.starts_with("query.standard")
                            || method.starts_with("query.work_")
                            || method == "standard.capture.preview"))
                    || explicit_scope
                        .and_then(|s| s.as_str())
                        .is_some_and(|s| s.starts_with("project:"))
                    || (!target_global && target.is_some())
                    || params["local"] == true);
            let engine = if local {
                let e = self.project_engine(params["project_id"].as_str())?;
                self.sync_configuration(&e)?;
                // Rebinding a project-only method to a newly activated Role
                // needs the same immutable source catalog as selection preview.
                // Staging sources does not change the saved project selection.
                if matches!(method, "capability.create" | "agent.create")
                    && let Some(epoch) = domain_epoch
                    && let Some(project) = params["project_id"].as_str()
                    && explicit_scope.and_then(Value::as_str) == Some(&format!("project:{project}"))
                    && let (_, Some(sources)) = self
                        .domain_packages()?
                        .configuration_scope(None, Some(epoch))?
                {
                    e.adopt_domain_sources(&sources.records)?;
                }
                e
            } else {
                self.configuration.clone()
            };
            if ["role.create", "role.revise"].contains(&method) {
                if let Some(scope) = params["payload"]["scope"].as_str()
                    && let Some(owner) = scope.strip_prefix("project:")
                {
                    require(self.global.project(owner)?.is_some(), "Role 所属项目不存在")?;
                }
                if let Some(value) = params["payload"]["data"].get("visibility") {
                    let visibility: DefinitionVisibility = serde_json::from_value(value.clone())
                        .map_err(|e| err("invalid_params", e.to_string()))?;
                    visibility.validate()?;
                    if let DefinitionVisibility::Projects { project_ids } = visibility {
                        for id in project_ids {
                            require(
                                self.global.project(&id)?.is_some(),
                                format!("项目不存在: {id}"),
                            )?;
                        }
                    }
                }
            }
            if method == "configuration.change.apply" && !local {
                let change: ConfigurationChangeSet =
                    serde_json::from_value(params["payload"]["changeset"].clone())
                        .map_err(|e| err("invalid_params", e.to_string()))?;
                if change
                    .operations
                    .iter()
                    .any(|op| matches!(op, ConfigurationOperation::Retire { .. }))
                {
                    self.visit_project_catalogs(|project, catalog| {
                        check_configuration_retirements(&change, &project.title, &catalog.state)
                    })?;
                }
            }
            if (retirement || (method == "workflow.delete" && !local))
                && let Some(target) = target
            {
                let catalog = engine.store.configuration_snapshot()?;
                let source = catalog.state.configuration(target)?;
                if retirement || source.r#type == "workflow" {
                    self.visit_project_catalogs(|project, catalog| {
                        let refs =
                            devdesk_core::project_configuration_references(&catalog.state, source);
                        require(
                            refs.is_empty(),
                            format!("项目 {} 仍引用此定义，请先换绑", project.title),
                        )
                    })?;
                }
            }
            if query {
                if local
                    && (method == "query.workflows"
                        || (method == "query.configurations"
                            && params["kind"].as_str().is_none_or(catalog_kind)))
                {
                    let view = engine.store.configuration_snapshot()?;
                    return super::configuration_read::local_directory(
                        &view,
                        &catalog,
                        method,
                        params,
                        engine.store.project_id().as_deref(),
                    );
                }
                if local && method == "query.configurations" {
                    // The catalog reader handles normal configuration kinds.
                    // This fallback preserves the legacy raw history response.
                    let directory = engine.store.snapshot()?;
                    let kind = params["kind"].as_str();
                    let mut records: Vec<_> = directory
                        .governance
                        .iter()
                        .filter(|r| kind == Some(r.r#type.as_str()))
                        .collect();
                    records.retain(|r| {
                        if params["include_archived"] != true
                            && !template_record_current(&directory, r)
                        {
                            return false;
                        }
                        if !devdesk_core::configuration_visible(
                            &directory,
                            r,
                            engine.store.project_id().as_deref(),
                        ) {
                            return false;
                        }
                        if params["include_deleted"] != true
                            && devdesk_core::configuration_retired(&directory, r)
                        {
                            return false;
                        }
                        if params["include_history"] != true
                            && directory.governance.iter().any(|n| {
                                n.r#type == r.r#type
                                    && n.definition_id == r.definition_id
                                    && n.version > r.version
                                    && (params["include_archived"] == true
                                        || template_record_current(&directory, n))
                            })
                        {
                            return false;
                        }

                        params
                            .get("scope")
                            .is_none_or(|scope| json!(r.scope) == *scope)
                    });
                    records.sort_by_key(|r| std::cmp::Reverse(r.created_at));
                    let offset = params["offset"].as_u64().unwrap_or(0) as usize;
                    let limit = params["limit"].as_u64().unwrap_or(50).clamp(1, 100) as usize;
                    return Ok(
                        json!({"records":records.iter().skip(offset).take(limit).collect::<Vec<_>>(),"total":records.len()}),
                    );
                }
                let mut result = engine.query(method, params, self.global.concurrency()?)?;
                if matches!(
                    method,
                    "configuration.change.preview" | "workflow.change.preview"
                ) && let Some(hash) = result["preview_hash"].as_str()
                {
                    let context = origin.context(engine.store.project_id())?;
                    let hash = json!(context.review_hash(hash));
                    if result["approval"].is_object() {
                        result["approval"]["arguments"]["preview_hash"] = hash.clone();
                    }
                    result["preview_hash"] = hash;
                }
                Ok(result)
            } else {
                let context = origin.context(engine.store.project_id())?;
                let c = serde_json::from_value(params.clone())
                    .map_err(|e| err("invalid_params", e.to_string()))?;
                if !local
                    && params["project_id"].is_string()
                    && let Some(epoch) = domain_epoch
                {
                    // The project pins its domain, but roles and other shared
                    // definitions are written through the global engine.
                    let sources = self.domain_packages()?.domain_sources_at(None, epoch)?;
                    return devdesk_core::with_ephemeral_domain_sources(sources, || {
                        engine.execute_in_context(method, c, &context)
                    });
                }
                engine.execute_in_context(method, c, &context)
            }
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::create;

    fn unbound_model(workspace: &Workspace) -> String {
        workspace
            .dispatch(
                "model.create",
                json!({"command_id":id(),"payload":{"name":"Unbound model","scope":"global",
                    "data":{"provider":"openai","model":"fixture-unbound-model",
                        "capabilities":["structured-output","tool-calling"],"parameters":{}}}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn catalog_operations_do_not_restore_project_history() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let project = create(&w, "Catalog reference checks");
        let source = w.dispatch("integration.create", json!({"command_id":id(),
            "payload":{"name":"Catalog integration","data":{"source":{"kind":"http_api","base_url":"https://example.test"}}}})).unwrap();
        let model = unbound_model(&w);
        let changeset = json!({"operations":[{"type":"retire","reference":model,
            "expected_revision":1,"reason":"fixture retirement"}]});
        let trace = performance::Trace::start();
        let reset = w
            .dispatch("query.template_reset_preview", json!({}))
            .unwrap();
        assert!(reset["catalog_fingerprint"].is_string());
        let refs = w
            .dispatch("query.configuration_references", json!({"id":model}))
            .unwrap();
        assert_eq!(refs["references"], json!([]));
        let preview = w
            .dispatch(
                "configuration.change.preview",
                json!({"changeset":changeset}),
            )
            .unwrap();
        let applied = w
            .dispatch(
                "configuration.change.apply",
                json!({"command_id":id(),
            "payload":{"changeset":changeset,"preview_hash":preview["preview_hash"]}}),
            )
            .unwrap();
        assert_eq!(applied["accepted"], true);
        w.dispatch("integration.delete", json!({"command_id":id(),"project_id":project,
            "target":source["id"],"expected_revision":source["revision"],"payload":{"reason":"fixture deletion"}})).unwrap();
        let report = trace.finish();
        for span in ["project.full_snapshot", "global.full_snapshot"] {
            assert!(report["spans"][span].is_null(), "{report}");
        }
        let catalog = w.global.configuration_snapshot().unwrap();
        assert!(catalog.is_retired(catalog.record(&model).unwrap()));
        let integrations = w.dispatch("query.integrations", json!({})).unwrap();
        assert!(
            integrations["records"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["id"] != source["id"])
        );
    }

    #[test]
    fn retiring_an_unbound_model_reads_only_configuration() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let project = create(&w, "Model retirement");
        let model = unbound_model(&w);
        let command = json!({"command_id":id(),"project_id":project,"target":model,"expected_revision":1,
            "payload":{"reason":"用户删除定义"}});

        let trace = performance::Trace::start();
        let result = w.dispatch("configuration.retire", command.clone()).unwrap();
        let report = trace.finish();
        assert!(
            report["spans"]["project.full_snapshot"].is_null(),
            "{report}"
        );
        assert!(
            report["spans"]["global.full_snapshot"].is_null(),
            "{report}"
        );
        assert_eq!(result, json!({"id":model,"retired":true}));
        assert_eq!(w.dispatch("configuration.retire", command).unwrap(), result);
        let catalog = w.global.configuration_snapshot().unwrap();
        assert!(catalog.is_retired(catalog.record(&model).unwrap()));
    }

    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn model_retirement_checks_other_projects_transitive_bindings() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        w.install_software_domain();
        let current = create(&w, "Current project");
        let other = create(&w, "Other project");
        let defaults = w
            .dispatch("query.configuration_defaults", json!({}))
            .unwrap();
        let details = w
            .project_engine(Some(&other))
            .unwrap()
            .store
            .project_metadata()
            .unwrap();
        w.dispatch("project.configuration.update", json!({"command_id":id(),"project_id":other,"target":other,
            "expected_revision":details.revision,"payload":{"workflow_ref":defaults["workflow_ref"],
                "role_agent_bindings":defaults["role_agent_bindings"],"orchestrator_role_ref":defaults["orchestrator_role_ref"]}})).unwrap();
        let model = defaults["model_ref"].as_str().unwrap();
        let catalog = w.global.configuration_snapshot().unwrap();
        let source = catalog.record(model).unwrap();
        let error = w.dispatch("configuration.retire", json!({"command_id":id(),"project_id":current,
            "target":model,"expected_revision":source.revision,"payload":{"reason":"用户删除定义"}})).unwrap_err();
        assert!(
            error.message.contains("项目 Other project 仍引用此定义"),
            "{error:?}"
        );
        let catalog = w.global.configuration_snapshot().unwrap();
        assert!(!catalog.is_retired(catalog.record(model).unwrap()));
    }
}

#[cfg(all(test, feature = "builtin-engineering"))]
mod role_discussion_instance_loading {
    use super::*;
    use crate::workspace::tests::{create, read_project};
    /// The discussion page lists Agent instances by agent definition, while
    /// instances pin the exact revision they were created with. Revising an
    /// agent must keep both the instance and its superseded revision visible
    /// to the local catalog query, otherwise selecting the Role shows no
    /// created Agent.
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn revising_an_agent_keeps_instances_and_pinned_revisions_queryable() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        w.install_software_domain();
        let pid = create(&w, "Role discussion");
        read_project(&w, &pid);
        let pinned = packaged_agent_id("analyst");
        let result = w
            .dispatch(
                "query.configuration_records",
                json!({"project_id":pid,"refs":[pinned]}),
            )
            .unwrap();
        let agent = &result["records"][0];
        let instance = w
            .dispatch(
                "agent.instance.create",
                json!({"command_id":id(),"project_id":pid,"payload":{
                    "name":"讨论身份","agent_revision_id":pinned,
                    "scope":format!("project:{pid}")}}),
            )
            .unwrap();
        let revised = w
            .dispatch(
                "agent.revise",
                json!({"command_id":id(),"project_id":pid,"target":pinned,
                    "expected_revision":agent["revision"],
                    "payload":{"name":agent["name"],"scope":agent["scope"],"role_ref":agent["role_ref"],"capability_ref":agent["capability_ref"],"data":agent["data"]}}),
            )
            .unwrap();
        assert_ne!(revised["id"], json!(pinned));
        let mut records = Vec::new();
        let mut offset = 0;
        loop {
            let page = w
                .dispatch(
                    "query.configurations",
                    json!({"local":true,"project_id":pid,"include_history":true,
                        "offset":offset,"limit":100}),
                )
                .unwrap();
            records.extend(page["records"].as_array().unwrap().iter().cloned());
            offset += page["records"].as_array().unwrap().len();
            if offset >= page["total"].as_u64().unwrap() as usize {
                break;
            }
        }
        let find = |id: &str| {
            records
                .iter()
                .find(|r| r["id"] == id)
                .unwrap_or_else(|| panic!("catalog 缺少 {id}"))
        };
        find(instance["id"].as_str().unwrap());
        // Both revisions stay queryable so instances pinned to the old one
        // still resolve their composition.
        find(&pinned);
        find(revised["id"].as_str().unwrap());
        assert_eq!(
            find(instance["id"].as_str().unwrap())["data"]["agent_revision_id"],
            json!(pinned)
        );
    }
}

#[cfg(all(test, feature = "builtin-engineering"))]
mod standard_comparison_tests {
    use super::*;
    use crate::workspace::tests::{create, read_project};
    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn cross_project_standard_comparison_ignores_default_entry_metadata() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        w.install_software_domain();
        let defaults = w
            .dispatch("query.configuration_defaults", json!({}))
            .unwrap();
        let base = w
            .dispatch("query.standard", json!({"id":defaults["standard_ref"]}))
            .unwrap();
        let alternative = base["root_workflow_refs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|workflow| **workflow != defaults["workflow_ref"])
            .expect("the standard must contain an alternative root workflow");
        let project = create(&w, "Default entry metadata");
        let mut previous = w.dispatch("standard.capture", json!({"project_id":project,"command_id":id(),"payload":{
            "name":"Project standard baseline","root_workflow_refs":base["root_workflow_refs"],"default_workflow_ref":defaults["workflow_ref"]
        }})).unwrap();
        for entry in [Value::Null, alternative.clone()] {
            let copy = w.dispatch("standard.capture", json!({"project_id":project,"command_id":id(),"target":previous["id"],"expected_revision":previous["revision"],"payload":{
                "name":"Same project standard","root_workflow_refs":base["root_workflow_refs"],"default_workflow_ref":entry
            }})).unwrap();
            previous = copy.clone();
            assert_ne!(copy["default_workflow_ref"], defaults["workflow_ref"]);
            let diff = w
                .dispatch(
                    "query.standard_diff",
                    json!({"before_ref":defaults["standard_ref"],"after_ref":copy["id"]}),
                )
                .unwrap();
            assert_eq!(diff["before_digest"], diff["after_digest"]);
            assert_eq!(diff["equal"], true);
            assert_eq!(diff["changes"], json!([]));
        }
    }
    #[test]
    fn comparisons_read_each_project_and_work_without_switching_the_active_project() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let draft=w.dispatch("workflow.create",json!({"command_id":id(),"payload":{"name":"Shared contract","document":{"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[{"key":"one","name":"Same normative step","stage":"work","executor":{"type":"control"}}]}}})).unwrap();
        let workflow=w.dispatch("workflow.publish",json!({"command_id":id(),"target":draft["id"],"expected_revision":draft["revision"],"payload":{}})).unwrap();
        let mut projects = Vec::new();
        let mut features = Vec::new();
        let mut standards = Vec::new();
        for title in ["Compare A", "Compare B"] {
            let project = create(&w, title);
            let standard = w
                .dispatch(
                    "standard.capture",
                    json!({"project_id":project,"command_id":id(),"payload":{
                        "name":"Project contract","scope":format!("project:{project}"),
                        "root_workflow_refs":[workflow["id"]]
                    }}),
                )
                .unwrap();
            let current = w.global.project(&project).unwrap().unwrap();
            let configuration=w.dispatch("project.configuration.update",json!({"command_id":id(),"project_id":project,"target":project,"expected_revision":current.revision,"payload":{"standard_ref":standard["id"],"orchestration":{"mode":"manual"},"workflow_ref":workflow["id"],"role_agent_bindings":{}}})).unwrap();
            assert_eq!(configuration["data"]["standard_ref"], standard["id"]);
            projects.push(project);
            standards.push(standard["id"].clone());
        }
        read_project(&w, &projects[1]);
        assert_ne!(standards[0], standards[1]);
        let snapshots = w
            .dispatch(
                "query.standard_diff",
                json!({"before_ref":standards[0],"after_ref":standards[1]}),
            )
            .unwrap();
        assert_eq!(snapshots["equal"], true);
        let configured = w
            .dispatch(
                "query.work_standard_diff",
                json!({"before_owner_id":projects[0],"after_owner_id":projects[1]}),
            )
            .unwrap();
        assert_eq!(configured["before"]["basis"], "configured");
        assert_eq!(configured["diff"]["equal"], true);
        for project in &projects {
            let rev = w
                .project_engine(Some(project))
                .unwrap()
                .store
                .project_metadata()
                .unwrap()
                .revision;
            w.dispatch("workflow.start",json!({"command_id":id(),"project_id":project,"target":project,"expected_revision":rev,"payload":{"orchestration":{"mode":"manual"},"workflow_ref":workflow["id"],"role_agent_bindings":{}}})).unwrap();
            features.push(project.clone());
        }
        let executed = w
            .dispatch(
                "query.work_standard_diff",
                json!({"before_owner_id":features[0],"after_owner_id":features[1]}),
            )
            .unwrap();
        assert_eq!(executed["before"]["basis"], "execution");
        assert_eq!(executed["entry_diff"]["equal"], true);
        assert_eq!(
            read_project(&w, &projects[1])["active_project_id"],
            projects[1]
        );
        let choices = w
            .dispatch("query.work_standard_choices", json!({"limit":100}))
            .unwrap();
        assert_eq!(choices["total"], 2);
        assert!(w.dispatch("query.work_standard_diff",json!({"before_owner_id":features[0],"after_owner_id":features[1],"before_plan_revision_id":executed["after"]["plan_revision_id"]})).is_err());
    }
}
