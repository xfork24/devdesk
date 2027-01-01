use super::*;

impl Workspace {
    pub(super) fn dispatch_method(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
        origin: RequestOrigin<'_>,
    ) -> Result<Value> {
        if method == "query.agent_messages" {
            let engine = self.project_engine(params["project_id"].as_str())?;
            return engine
                .query_agent_messages(&params, &origin.context(engine.store.project_id())?);
        }
        if method == "query.ui_bootstrap" {
            return self.ui_bootstrap(&params, domain_epoch);
        }
        if method == "query.project_directory" {
            return self.project_directory(&params, domain_epoch);
        }
        if method == "query.work_configuration"
            && let Some(project) = params["project_id"].as_str()
        {
            return self
                .project_engine(Some(project))?
                .query(method, &params, 0);
        }
        if method == "query.workflow_improvement" && params["view"] == "source_projects" {
            let project = params["project_id"].as_str().unwrap_or_default();
            self.project_engine(Some(project))?;
            return self.source_projects(project, origin);
        }
        if matches!(
            method,
            "query.workflow_instance"
                | "query.workflow_driver"
                | "query.execution_task"
                | "query.workflow_contexts"
                | "query.workflow_materials"
                | "query.workflow_executions"
                | "query.workflow_improvement"
                | "query.workflow_record"
        ) {
            let engine = self.project_engine(params["project_id"].as_str())?;
            let _cache = feature_read_scope(Path::new(&engine.store.root()), method, &params);
            // Display reads use committed project facts. They never synchronize
            // sources, enter lifecycle gates, or inspect other projects' quota.
            if method == "query.workflow_instance" && params["view"] == "status" {
                let key = configuration_hash(&(
                    "workflow-status/v1",
                    engine.store.namespace(),
                    engine.store.root(),
                    &params,
                ));
                let key = self
                    .runtime_reads
                    .scoped_key(params["project_id"].as_str().unwrap(), &key)?;
                return self
                    .runtime_reads
                    .read(&key, || engine.query(method, &params, 0));
            }
            let mut result = engine.query(method, &params, 0)?;
            if method == "query.workflow_improvement"
                && matches!(
                    params["view"].as_str(),
                    Some("adoption_preview" | "rollback_preview")
                )
                && let Some(digest) = result["preview_digest"].as_str()
            {
                result["preview_digest"] = json!(
                    origin
                        .context(engine.store.project_id())?
                        .review_hash(digest)
                );
            }
            return Ok(result);
        }
        if let Some(result) = self.configuration_read(method, &params, domain_epoch) {
            return result;
        }

        if let Some(result) = self.template_dispatch(method, &params) {
            return result;
        }
        if template_definition_write(method) {
            if method == "skill.import_package" {
                let command: Command = serde_json::from_value(params.clone())
                    .map_err(|e| err("invalid_params", e.to_string()))?;
                let engine = self.integration_engine(method, &params)?;
                if let Some(value) = engine.replay_integration_operation(
                    method,
                    &command,
                    &origin.context(engine.store.project_id())?,
                )? {
                    return Ok(value);
                }
            } else if let Ok(command) = serde_json::from_value::<Command>(params.clone()) {
                let fingerprint = command_fingerprint(method, &command);
                if let Some(saved) = self.global.replay(&command.command_id, &fingerprint)? {
                    return Ok(saved);
                }
                if let Ok(engine) = self.project_engine(params["project_id"].as_str())
                    && let Some(saved) = engine.store.replay(&command.command_id, &fingerprint)?
                {
                    return Ok(saved);
                }
            }
            let state =
                self.global
                    .read_resources(&[devdesk_core::concurrency::ResourceKey::new(
                        "governance",
                        TEMPLATE_CATALOG_STATE,
                    )])?;
            let generation = state[0]
                .value
                .as_ref()
                .and_then(|row| row["data"]["generation"].as_u64())
                .unwrap_or(TEMPLATE_INITIAL_GENERATION);
            if (params.get("expected_catalog_generation").is_some()
                || generation > TEMPLATE_INITIAL_GENERATION)
                && params["expected_catalog_generation"].as_u64() != Some(generation)
            {
                return Err(err("catalog_changed", "模板目录已重置，请重新载入后再编辑"));
            }
        }
        let params_for_sources = params.clone();
        let mut result = self.dispatch_inner_as(method, params, domain_epoch, origin)?;
        if template_catalog_query(method) {
            let global = self.global.configuration_snapshot()?.state.clone();
            let local = if params_for_sources["local"] == true
                || params_for_sources["project_id"].is_string()
            {
                self.project_engine(params_for_sources["project_id"].as_str())
                    .ok()
                    .and_then(|e| {
                        e.store
                            .configuration_snapshot()
                            .ok()
                            .map(|catalog| catalog.state.clone())
                    })
            } else {
                None
            };
            let directory = local.as_ref().unwrap_or(&global);
            let sources=result["records"].as_array().map(|rows|rows.iter().filter_map(|row|{
                let r=directory.configuration(row["id"].as_str()?).ok().or_else(||global.configuration(row["id"].as_str()?).ok())?;
                let member=template_catalog_member(directory,r).or_else(||template_catalog_member(&global,r));
                let origin=if !template_record_current(directory,r){"archived"}else if member.is_some_and(|m|m.data["template_key"].is_string()){if member.unwrap().data["source_hash"]==template_source_hash(r) {"default"}else{"modified"}}else if member.is_some_and(|m|m.data["origin"]=="existing"){"existing"}else{"custom"};
                Some((r.id.clone(),json!({"origin":origin,"template_key":member.map(|m|&m.data["template_key"])})))
            }).collect::<serde_json::Map<String,Value>>()).unwrap_or_default();
            if let Some(object) = result.as_object_mut() {
                object.insert(
                    "catalog_generation".into(),
                    json!(template_catalog_generation(&global)),
                );
                object.insert("template_sources".into(), json!(sources));
            }
        }
        Ok(result)
    }
    #[cfg(test)]
    pub(super) fn dispatch_inner(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
    ) -> Result<Value> {
        self.dispatch_inner_as(method, params, domain_epoch, RequestOrigin::Fixture)
    }
    fn dispatch_inner_as(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
        origin: RequestOrigin<'_>,
    ) -> Result<Value> {
        if method == "query.discussion_agents" {
            let records = experience::discussion_catalog(
                Path::new(&self.global.root()),
                self.project_visibility(domain_epoch)?.as_ref(),
            )?;
            let offset = params["offset"].as_u64().unwrap_or(0) as usize;
            let limit = params["limit"].as_u64().unwrap_or(100).clamp(1, 100) as usize;
            let requested: Option<Vec<String>> = params
                .get("refs")
                .map(|v| serde_json::from_value(v.clone()))
                .transpose()
                .map_err(|e| err("invalid_params", e.to_string()))?;
            require(
                requested.as_ref().is_none_or(|refs| refs.len() <= 64),
                "一次最多读取 64 个确切修订",
            )?;
            let records: Vec<_> = records
                .into_iter()
                .filter(|r| requested.as_ref().is_none_or(|refs| refs.contains(&r.id)))
                .collect();
            let page = records
                .iter()
                .skip(offset)
                .take(limit)
                .map(|r| {
                    let mut row = if params["view"] == "index" {
                        configuration_selection_record(r)
                    } else {
                        json!(r)
                    };
                    if r.r#type == "agent_instance"
                        && let Some(project) = r
                            .scope
                            .project_id()
                            .and_then(|pid| self.global.project(pid).ok().flatten())
                    {
                        row["origin_project_name"] = json!(project.title);
                    }
                    row
                })
                .collect::<Vec<_>>();
            return Ok(json!({"records":page,"total":records.len()}));
        }

        if params["scope"] == "global"
            && [
                "session.open",
                "session.list",
                "session.read",
                "query.sessions",
                "query.session",
                "query.tool_calls",
                "conversation.send",
                "conversation.cancel",
                "conversation.confirm_rules",
                "query.discussion_rules",
                "conversation.delete_turn",
                "session.delete",
                "execution.retry_cleanup",
                "interaction.answer",
                "experience.restore",
            ]
            .contains(&method)
        {
            return self.global_conversation_dispatch(method, params, domain_epoch, origin);
        }
        if let Some(result) = self.model_provider_api(method, &params) {
            return result;
        }
        if method == "query.configuration_defaults" {
            return self
                .configuration
                .configuration_defaults(params["project_id"].as_str());
        }
        if method == "runtime.prepare_harness" {
            let id = params["id"]
                .as_str()
                .ok_or_else(|| err("invalid_params", "需要 Harness 修订"))?;
            let global = self.global.configuration_snapshot()?;
            let (engine, catalog) = if global.record(id).is_some() {
                (self.configuration.clone(), global)
            } else {
                let engine = self.project_engine(params["project_id"].as_str())?;
                let catalog = engine.store.configuration_snapshot()?;
                (engine, catalog)
            };
            let harness = catalog.state.configuration(id)?;
            require(harness.r#type == "harness", "需要 Harness 修订")?;
            return Ok(json!(self.materialize_harness(&engine, harness)?));
        }
        if method == "query.history" && params["scope"] == "global" {
            return self
                .configuration
                .query(method, &params, self.global.concurrency()?);
        }
        if let Some(result) = self.integration_dispatch(method, &params, origin) {
            return result;
        }
        if let Some(result) = self.governance_dispatch(method, &params, domain_epoch, origin) {
            return result;
        }
        if method == "runtime.preparation_status" {
            let mut status = self.runtime_preparation_status();
            status["intents"] = json!(self.global.runtime_preparation_records()?);
            return Ok(status);
        }
        if method == "runtime.preparation_cancel" {
            return self
                .global
                .cancel_runtime_preparation(params["recipe_digest"].as_str().unwrap_or(""));
        }
        if method == "runtime.preparation_reconcile" {
            let digest = params["recipe_digest"].as_str().unwrap_or("");
            let provider = self.global.preparation_provider(digest)?;
            return self.runtime_setup.run(&provider, |_| {
                self.global.reconcile_runtime_preparation(digest)
            });
        }
        if method == "runtime.prepare" {
            let provider = serde_json::from_value(params["provider"].clone())
                .map_err(|_| err("invalid_params", "需要 Harness provider"))?;
            if matches!(
                provider,
                HarnessProvider::Pi
                    | HarnessProvider::Opencode
                    | HarnessProvider::Mcode
                    | HarnessProvider::Zcode
                    | HarnessProvider::ClaudeCode
            ) {
                let harness = self.global.default_execution_harness(provider)?;
                return Ok(json!(
                    self.materialize_harness(&self.configuration, &harness)?
                ));
            }
            return Ok(json!(self.ensure_runtime(provider, None)?));
        }
        if let Some(result) = self.permission_resource_api_at(method, &params, None, None, origin) {
            return result;
        }
        if method == "runtime.discover_codex" {
            return Ok(json!(self.global.discover_codex()?));
        }
        if method == "runtime.discover_docker" {
            let provider: HarnessProvider = serde_json::from_value(params["provider"].clone())
                .map_err(|_| err("invalid_params", "需要 provider"))?;
            return Ok(json!(self.global.discover_docker_runtime(provider)?));
        }
        if method.starts_with("claude_code.auth.") {
            return self.claude_code_auth(method, &params);
        }
        if method == "codex.auth.preparation_status" {
            return Ok(self.runtime_preparation_status());
        }
        if method == "codex.auth.preparation_cancel" {
            self.runtime_setup.cancel_auth();
            return Ok(json!({"cancel_requested":true}));
        }
        if method == "codex.auth.status" && params["installation_id"].is_null() {
            return Ok(self.codex_auth.local_status());
        }
        if method.starts_with("codex.auth.") {
            let prepared;
            let installation = if let Some(id) = params["installation_id"].as_str() {
                id
            } else {
                prepared = self.ensure_codex_auth()?;
                &prepared.id
            };
            return match method {
                "codex.auth.status" => self.codex_auth.status(&self.global, installation),
                "codex.auth.models" => self.codex_auth.models(&self.global, installation),
                "codex.auth.start" => {
                    require(!self.runtime_setup.auth_cancelled(), "登录准备已取消")?;
                    let result = self.codex_auth.start_observed(
                        &self.global,
                        installation,
                        params["device"].as_bool().unwrap_or(false),
                        &|message| self.runtime_setup.auth_progress(message),
                    );
                    let result = if self.runtime_setup.auth_cancelled() {
                        if let Ok(value) = &result
                            && let Some(login) = value["loginId"].as_str()
                        {
                            self.codex_auth.cancel(&self.global, installation, login)?;
                        }
                        Err(err("cancelled", "登录已取消，所属认证请求已停止"))
                    } else {
                        result
                    };
                    self.runtime_setup.auth_login_result(&result);
                    result
                }
                "codex.auth.cancel" => self.codex_auth.cancel(
                    &self.global,
                    installation,
                    params["login_id"]
                        .as_str()
                        .ok_or_else(|| err("invalid_params", "需要 login_id"))?,
                ),
                _ => Err(err("method_not_found", "未知 Codex 认证命令")),
            };
        }
        if method == "query.runtime_installations" {
            let settings = devdesk_core::settings::read(self.global.as_ref())?;
            return Ok(json!({"installations":self.global.runtime_installations()?,
                "default_harness":settings.default_harness,"settings_versions":settings.versions}));
        }
        if method == "query.runtime_options" {
            let installations: Vec<_> = self
                .global
                .runtime_installations()?
                .into_iter()
                .map(|runtime| {
                    let supported = runtime.key.os == "linux"
                        && runtime.key.arch == std::env::consts::ARCH
                        && matches!(runtime.artifact, RuntimeArtifact::DockerImage { .. })
                        && permissions::validate_runtime_version(&runtime).is_ok();
                    let reason = if supported {
                        None
                    } else {
                        Some(if runtime.key.provider == HarnessProvider::Codex {
                            "本机 Codex 用于登录及模型目录；项目执行使用隔离的 Docker worker"
                        } else {
                            "此安装不是项目执行支持的 Docker worker"
                        })
                    };
                    let mut value = json!(runtime);
                    value["execution_supported"] = json!(supported);
                    value["usage_reason"] = json!(reason);
                    value
                })
                .collect();
            let vault = credentials::CredentialVault::new(Path::new(&self.global.root()))?;
            let providers:Vec<_>=self.model_provider_facts()?.into_iter().map(|(_,p)|{
                let reference=self.global.model_credential_reference(&p).ok().flatten();
                let status=vault.status_model_reference(&p,reference.as_deref()).ok();
                let auth_kind = status.as_ref().map_or(if p.requires_key { "api_key" } else { "none" }, |s| s.auth_kind);
                json!({"id":p.id,"label":p.label,"configured":status.as_ref().is_some_and(|s|s.configured),"available":status.as_ref().is_some_and(|s|s.available),"auth_kind":auth_kind})
            }).collect();
            let catalog = if let Ok(engine) = self.project_engine(params["project_id"].as_str()) {
                engine.store.configuration_snapshot()?
            } else {
                self.global.configuration_snapshot()?
            };
            let recipes: Vec<_> = catalog.records("harness").filter(|r| !devdesk_core::configuration_retired(&catalog.state, r))
                .filter_map(|r| devdesk_adapters::harness_execution_recipe(&catalog.state,r).ok().map(|d|json!({"reference":r.id,"name":r.name,"provider":d.provider,"version":d.version,"recipe_digest":d.recipe_digest(),"os":"linux","arch":std::env::consts::ARCH}))).collect();
            return Ok(
                json!({"default_harness":self.global.default_harness()?,"host_os":std::env::consts::OS,"host_arch":std::env::consts::ARCH,
                "installations":installations,"model_providers":providers,"recipes":recipes,"drivers":devdesk_core::driver_capabilities()}),
            );
        }
        if method == "runtime.integrity" {
            let id = params["id"]
                .as_str()
                .ok_or_else(|| err("invalid_params", "需要安装 ID"))?;
            return Ok(json!(self.global.runtime_integrity(id)?));
        }
        if method == "project.create" {
            let command: Command =
                serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?;
            return self.create_project(origin, command, |_project| {
                #[cfg(test)]
                if let Some(Ok(packages)) = self.domains.get()
                    && let Some(digest) = packages.active_digest_for_test()?
                {
                    packages.bind_project(_project, &digest)?;
                }
                Ok(())
            });
        }
        if ["agent.create", "agent.revise"].contains(&method) {
            let c =
                serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?;
            return self
                .configuration
                .execute_in_context(method, c, &origin.context(None)?);
        }
        if devdesk_core::rpc_contracts::contract(method).is_none()
            && !devdesk_core::extension_owns_rpc(method)
        {
            return Err(err("method_not_found", format!("未知方法 {method}")));
        }
        let expected = params["project_id"]
            .as_str()
            .or_else(|| params["payload"]["project_id"].as_str());
        let e = match self.project_engine(expected) {
            Ok(e) => e,
            Err(error)
                if error.code == "project_required"
                    && [
                        "query.workspace",
                        "query.history",
                        "query.events",
                        "query.runtimes",
                    ]
                    .contains(&method) =>
            {
                self.configuration.clone()
            }
            Err(error) => return Err(error),
        };
        let read_only =
            method.starts_with("query.") || matches!(method, "session.list" | "session.read");
        if !read_only
            && e.store
                .project_id()
                .is_some_and(|id| id != GLOBAL_DISCUSSION_NAMESPACE)
        {
            require(
                e.store.project_metadata()?.execution_mode == "live",
                "历史项目只读，请创建新项目",
            )?;
        }
        if e.store.project_id().is_some()
            && matches!(
                method,
                "project.configuration.update"
                    | "agent.channel.configure"
                    | "workflow.improvement.decide"
                    | "workflow.improvement.experience"
                    | "workflow.improvement.configure"
                    | "workflow.improvement.rollback"
                    | "workflow.improvement.release"
                    | "workflow.start"
                    | "session.open"
                    | "conversation.send"
            )
        {
            self.sync_configuration(&e)?;
        }
        if matches!(
            method,
            "session.read"
                | "query.session"
                | "conversation.send"
                | "session.delete"
                | "conversation.delete_turn"
                | "session.open"
        ) && let Some(sid) = match method {
            "session.read" | "query.session" => params["id"]
                .as_str()
                .or_else(|| params["session_id"].as_str()),
            "session.open" => params["payload"]["continue_from"]["session_id"].as_str(),
            _ => params["target"].as_str(),
        } {
            let principal = match origin {
                RequestOrigin::Client => None,
                _ => Some(origin.context(e.store.project_id())?),
            };
            e.require_peer_authority(sid, principal.as_ref())?;
        }
        if method == "conversation.send" {
            let command: Command = serde_json::from_value(params.clone())
                .map_err(|e| err("invalid_params", e.to_string()))?;
            if let Some(result) = self.send_permission_conversation(&e, command, origin)? {
                return Ok(result);
            }
            return Err(err("adapter_contract", "讨论输入未由原生入口处理"));
        }
        if method == "experience.restore" {
            return self.restore_experience(&params, &e, domain_epoch, origin);
        }
        if method == "session.open" {
            let command = serde_json::from_value(params)
                .map_err(|_| err("invalid_params", "无效 Session Command"))?;
            return self.open_conversation(&e, command, origin);
        }
        if ["session.list", "session.read"].contains(&method) {
            let _cache = feature_read_scope(Path::new(&e.store.root()), method, &params);
            let mut result = e.query(
                if method == "session.list" {
                    "query.sessions"
                } else {
                    "query.session"
                },
                &params,
                self.global.concurrency()?,
            )?;
            if method == "session.read"
                && let Some(sid) = params["id"].as_str()
            {
                result["permission_status"] = self.permission_session_status(&e, sid)?;
            }
            return Ok(result);
        }
        if let Some(result) = e.dispatch_extension_rpc(method, params.clone())? {
            return Ok(result);
        }
        let global_limit = self.global.concurrency()?;
        if method.starts_with("query.") {
            let _cache = feature_read_scope(Path::new(&e.store.root()), method, &params);
            let cursor = (method == "query.workspace" && e.store.project_id().is_some())
                .then(|| e.store.event_cursor())
                .transpose()?;
            let mut result = e.query(method, &params, global_limit)?;
            if method == "query.session"
                && let Some(sid) = params["id"].as_str()
            {
                result["permission_status"] = self.permission_session_status(&e, sid)?;
            }
            if method == "query.workspace" {
                result["event_cursor"] = json!(cursor);
                let active = result
                    .get("active_project")
                    .filter(|p| !p.is_null())
                    .map(|v| serde_json::from_value::<Project>(v.clone()))
                    .transpose()
                    .map_err(|e| err("storage", e.to_string()))?;
                let mut directory =
                    self.directory_with_current(&params, domain_epoch, active.as_ref())?;
                result["projects"] = directory["projects"].take();
                result["total_projects"] = directory["total_projects"].take();
                result["active_project_id"] = json!(e.store.project_id());
                result["execution_mode"] = result["active_project"]["execution_mode"]
                    .as_str()
                    .unwrap_or("live")
                    .into();
                if e.store.project_id().is_none() {
                    result["active_project"] = Value::Null;
                }
                result["project_data_root"] = if e.store.project_id().is_some() {
                    json!(e.store.root())
                } else {
                    Value::Null
                };
                result["project_database"] = if e.store.project_id().is_some() {
                    json!(PathBuf::from(e.store.root()).join("project.sqlite3"))
                } else {
                    Value::Null
                };
                result["global_database"] =
                    json!(PathBuf::from(self.global.root()).join("global.sqlite3"));
                result["data_root"] = json!(self.global.root());
                let settings = devdesk_core::settings::read(self.global.as_ref())?;
                result["global_concurrency"] = json!(settings.global_concurrency);
                result["default_project_concurrency"] = json!(settings.default_project_concurrency);
                result["default_harness"] = json!(settings.default_harness);
                result["settings_versions"] = json!(settings.versions);
                result["runtime_installations"] = json!(self.global.runtime_installations()?);
            }
            return Ok(result);
        }
        let c = serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?;
        if method == "project.configuration.update"
            && let Some(epoch) = domain_epoch
        {
            // The preview overlays the active package on the project directory.
            // A project created before an upgrade or reset may still lack those sources.
            let (_, sources) = self
                .domain_packages()?
                .configuration_scope(None, Some(epoch))?;
            if let Some(sources) = sources {
                e.adopt_domain_sources(&sources.records)?;
                crate::domains::permit_extension_sandboxes(&e)?;
            }
        }
        let context = origin
            .context(e.store.project_id())?
            .with_personal_preview();
        let mut result = e.execute_in_context(method, c, &context)?;
        if matches!(
            method,
            "workflow.improvement.decide" | "workflow.improvement.rollback"
        ) && let Some(digest) = result["preview_digest"].as_str()
        {
            result["preview_digest"] = json!(context.review_hash(digest));
        }
        self.global.publish_project(&e.store.project_metadata()?)?;
        Ok(result)
    }
}
