//! Generic work definitions. Business identifiers never select an executor.
use crate::governance::{record, reference, update_record};
use crate::*;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfiguredWorkflowPlan {
    pub workflow_revision_id: Id,
    #[serde(default)]
    pub standard_ref: Option<Id>,
    #[serde(default)]
    pub work_configuration_ref: Option<Id>,
    #[serde(default)]
    pub harness_permission_ref: Option<Id>,
    #[serde(default)]
    pub base_workflow_ref: Option<Id>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub document_override: bool,
    pub document: WorkflowDefinition,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub role_runtime_bindings: BTreeMap<Id, AgentRuntimeBinding>,
    pub roles: BTreeMap<Id, Value>,
    pub definitions: BTreeMap<Id, ConfigurationRecord>,
    pub permission_locks: BTreeMap<Id, VersionedPermissionLock>,
    pub execution_selection: ExecutionPermissionSelection,
    pub tool_bindings: BTreeMap<Id, BoundTool>,
    pub integration_locks: BTreeMap<Id, IntegrationLock>,
    pub specification_view: Vec<Value>,
}

impl ConfiguredWorkflowPlan {
    pub fn can_refresh_delivery_step(&self, step: &StepDefinition) -> bool {
        match &step.executor {
            StepExecutor::Agent { .. } => {
                let candidate = crate::delivery_evidence_step(
                    &self.document,
                    crate::EvidencePurpose::CandidateCheck,
                );
                let key = format!("{}:{}", self.workflow_revision_id, step.key);
                crate::delivery_evidence_step(
                    &self.document,
                    crate::EvidencePurpose::CandidateAdvisory,
                ) == Some(step.key.as_str())
                    && step.confirmation == ConfirmationPolicy::Automatic
                    && step.access.workspace_input.is_none()
                    && step.access.writable_paths.is_empty()
                    && self.permission_locks.get(&key).is_some_and(|lock| {
                        lock.sandbox.profile.policy.filesystem == FilesystemPermission::ReadOnly
                    })
                    && step.access.tool_refs.iter().all(|id| {
                        self.definitions.get(id).is_some_and(|tool| {
                            tool.r#type == "tool"
                                && (tool.data["implementation"] == "harness.native"
                                    || (tool.data["implementation"] == "platform"
                                        && crate::handler_registry::stored_definition_semantics(
                                            &tool.data,
                                        )
                                        .is_some_and(|handler| handler.read_only_agent_call))
                                    || crate::platform_tools::inspection_only_tool(&tool.data))
                        })
                    })
                    && step.inputs.values().any(|binding| {
                        matches!(binding, InputBinding::Source { source }
                            if candidate == Some(source.step.as_str()))
                    })
            }
            StepExecutor::Workflow { .. } => false,
            _ => true,
        }
    }
}

impl Engine {
    pub fn project_configuration_status(&self) -> Result<Value> {
        let state = self.store.configuration_snapshot()?.state.as_ref().clone();
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "配置检查需要明确项目"))?;
        let result = (|| {
            let configuration = crate::standards::project_configuration(&state, &project)
                .ok_or_else(|| err("configuration_required", "请选择 Workflow 并配置角色 Agent"))?;
            let selected = crate::standards::work_selection_state(
                &state,
                &configuration.data,
                &configuration.scope,
            )?;
            if configuration.data["workflow_ref"].is_null()
                && configuration.data["orchestration"]["mode"] == "agent-auto"
            {
                let controller = crate::controller_definitions::controller_definition(
                    &state,
                    &project,
                    &project,
                    None,
                    false,
                    &json!({}),
                    self.project_orchestrator_role(&project)?.as_deref(),
                )?;
                let agent = state.resolve_agent_with_runtime(
                    &controller.agent_revision_id,
                    controller.role_runtime_binding.as_ref(),
                )?;
                return crate::auto_planning::require_planner(
                    &state,
                    &agent,
                    Some(&controller.policy),
                );
            }
            let workflow = reference(
                &selected,
                configuration.data["workflow_ref"].as_str().unwrap_or(""),
                "workflow",
                &configuration.scope,
            )?;
            let bindings: BTreeMap<Id, Id> =
                serde_json::from_value(configuration.data["role_agent_bindings"].clone())
                    .map_err(|e| err("invalid_configuration", e.to_string()))?;
            let plan = self.compile_configured_workflow(
                &selected,
                workflow,
                &configuration.scope,
                Some(&bindings),
            )?;
            let mut provided = BTreeMap::new();
            self.fill_provided_inputs(&project, &plan, configuration, &mut provided)?;
            for (name, value) in provided {
                let port = &plan.document.inputs[&name];
                self.enforce_delivery_value(
                    &selected,
                    &plan.definitions[&port.delivery_ref],
                    &value,
                )?;
            }
            if let Some(id) = configuration.data["standard_ref"].as_str() {
                let entry = configuration.data["base_workflow_ref"]
                    .as_str()
                    .unwrap_or(&plan.workflow_revision_id);
                standard_entry(&state, id, entry, &configuration.scope)?;
            }
            Ok::<_, Error>(())
        })();
        Ok(match result {
            Ok(()) => json!({"ready":true,"issues":[]}),
            Err(error) => json!({"ready":false,"issues":[error.message]}),
        })
    }

    pub fn compile_configured_workflow(
        &self,
        state: &ProjectState,
        workflow: &ConfigurationRecord,
        scope: &Scope,
        bindings: Option<&BTreeMap<Id, Id>>,
    ) -> Result<ConfiguredWorkflowPlan> {
        let _span = self.store.observe_query("workflow.compile");
        compile_workflow_sources(
            self.tool_executor.as_deref(),
            state,
            workflow,
            scope,
            bindings,
        )
    }

    pub(crate) fn configured_workflow_command(
        &self,
        method: &str,
        command: &Command,
        state: &mut ProjectState,
        authority: Option<&InvocationContext>,
    ) -> Result<Option<Value>> {
        let p = &command.payload;
        let document = p.get("document");
        let selected = [
            command.target.as_deref(),
            p["base_revision_id"].as_str(),
            p["template_ref"].as_str(),
            p["workflow_ref"].as_str(),
        ]
        .into_iter()
        .flatten()
        .find_map(|id| state.configuration(id).ok())
        .cloned();
        let family = method.split('.').next().unwrap_or("");
        if family == "spec"
            && ["create", "revise"].contains(&method.split('.').nth(1).unwrap_or(""))
        {
            let old = if method.ends_with("revise") {
                Some(
                    selected
                        .clone()
                        .ok_or_else(|| err("not_found", "定义不存在"))?,
                )
            } else {
                None
            };
            if let Some(old) = &old {
                require(
                    old.r#type == family && command.expected_revision == Some(old.revision),
                    "配置修订冲突",
                )?;
            }
            let scope: Scope = old
                .as_ref()
                .map(|r| Ok(r.scope.clone()))
                .unwrap_or_else(|| {
                    serde_json::from_value(p.get("scope").cloned().unwrap_or_else(|| {
                        json!(
                            self.store
                                .project_id()
                                .as_deref()
                                .map(Scope::project)
                                .unwrap_or_else(Scope::global)
                        )
                    }))
                    .map_err(|e| err("invalid_params", e.to_string()))
                })?;
            self.check_configured_workflow_scope(&scope)?;
            serde_json::from_value::<ConfiguredSpecification>(p["data"].clone())
                .map_err(|e| err("invalid_configuration", e.to_string()))?
                .validate()?;
            let row = record(
                family,
                old.as_ref()
                    .map(|r| r.definition_id.clone())
                    .unwrap_or_else(id),
                scope,
                text(p, "name")?,
                old.as_ref().map_or(1, |r| r.version + 1),
                old.map(|r| r.id),
                p["data"].clone(),
                true,
            );
            let result = json!(row);
            state.governance.push(row);
            return Ok(Some(result));
        }
        // A draft or workflow counts as current when its document parses as the
        // workflow domain object — shape decides, never a version number.
        let parses =
            |value: &Value| serde_json::from_value::<WorkflowDefinition>(value.clone()).is_ok();
        let is_current = document.as_ref().is_some_and(|doc| parses(doc))
            || (method == "project.configuration.update"
                && (p["standard_ref"].is_string()
                    || p["orchestration"]["mode"] == "agent-auto"
                    || (p.get("orchestration").is_none()
                        && p["workflow_ref"].is_null()
                        && p["orchestrator_role_ref"].is_string())))
            || selected
                .as_ref()
                .is_some_and(|r| parses(&r.data) || parses(&r.data["document"]));
        if !is_current {
            if let Some(document) = document
                && matches!(method, "workflow.create" | "workflow.draft.create")
            {
                serde_json::from_value::<WorkflowDefinition>(document.clone())
                    .map_err(|e| err("invalid_workflow", e.to_string()))?;
            }
            return Ok(None);
        }
        match method {
            "project.configuration.update" => {
                let project = command
                    .target
                    .as_deref()
                    .and_then(|id| state.projects.iter().find(|p| p.id == id))
                    .ok_or_else(|| err("not_found", "Project 不存在"))?
                    .clone();
                let scope = Scope::project(project.id.clone());
                let old = crate::standards::project_configuration(state, &project.id).cloned();
                if let Some(expected) = p.get("source_configuration_id") {
                    if !expected.is_null() && !expected.is_string() {
                        return Err(err("invalid_params", "项目配置 ID 无效"));
                    }
                    if old.as_ref().map(|row| row.id.as_str()) != expected.as_str() {
                        return Err(err("revision_conflict", "项目配置已更新，请刷新后保存"));
                    }
                } else {
                    require(
                        command.expected_revision == Some(project.revision),
                        "项目修订冲突",
                    )?;
                }
                let orchestration = match p
                    .get("orchestration")
                    .or_else(|| old.as_ref()?.data.get("orchestration"))
                {
                    Some(selection) => selection.clone(),
                    None => self.release_orchestration(Some(&project.id))?,
                };
                crate::workflow_driving::validate_selection(state, &orchestration, &scope)?;
                let source_context = p["harness_permission_ref"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| selected_harness_profile(state).map(|r| r.id.clone()))
                    .ok_or_else(|| err("permission_unconfigured", "项目需要Harness Profile"))?;
                let project_standard = if let Some(base) = p["standard_ref"].as_str() {
                    let _candidate = self.project_standard_preview(state.clone(), &json!({"project_id":project.id,"standard_ref":base,"standard_overrides":p.get("standard_overrides").cloned().unwrap_or(json!([])),"harness_permission_ref":source_context}))?;
                    Some(crate::project_standards::materialize_project_standard(
                        state,
                        &project.id,
                        base,
                        p.get("standard_overrides").unwrap_or(&json!([])),
                    )?)
                } else {
                    None
                };
                let workflow = if let Some(standard) = &project_standard {
                    if let Some(workflow) = p["workflow_ref"].as_str() {
                        require(
                            workflow == standard.entry
                                || standard.provenance["source_rewrites"][workflow]
                                    == standard.entry,
                            "项目入口由 Standard 指定，不能独立选择其他 Workflow",
                        )?;
                    }
                    Some(
                        standard
                            .sources
                            .iter()
                            .find(|source| source.id == standard.entry)
                            .cloned()
                            .map_or_else(|| state.configuration(&standard.entry).cloned(), Ok)?,
                    )
                } else {
                    require(
                        p.get("standard_overrides")
                            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
                        "覆盖规范必须选择基础 Standard",
                    )?;
                    if orchestration["mode"] == "agent-auto" && p["workflow_ref"].is_null() {
                        None
                    } else {
                        Some(
                            selected
                                .ok_or_else(|| err("configuration_required", "请选择 Standard"))?,
                        )
                    }
                };
                let bindings: BTreeMap<Id, Id> =
                    serde_json::from_value(p["role_agent_bindings"].clone())
                        .map_err(|e| err("invalid_params", e.to_string()))?;
                let runtime_bindings =
                    crate::standards::role_runtime_bindings(&p["role_runtime_bindings"])?;
                for (role_ref, runtime_binding) in &runtime_bindings {
                    let role = crate::configuration::role_record(state, role_ref)?;
                    if let Some(harness_ref) = &runtime_binding.harness_ref {
                        reference(state, harness_ref, "harness", &scope)?;
                    }
                    if let Some(model_ref) = &runtime_binding.model_ref {
                        reference(state, model_ref, "model", &scope)?;
                    }
                    if let Some(agent_ref) = bindings.get(&role.id) {
                        let agent = reference(state, agent_ref, "agent", &scope)?;
                        let composition =
                            state.resolve_agent_with_runtime(&agent.id, Some(runtime_binding))?;
                        crate::governance::validate_composition(state, &composition, &scope)?;
                    }
                }
                let manager_turn_timeout_minutes = match p.get("manager_turn_timeout_minutes") {
                    Some(value) => value
                        .as_u64()
                        .filter(|minutes| (1..=60).contains(minutes))
                        .ok_or_else(|| {
                            err("invalid_params", "主管单轮协调超时须为 1 到 60 分钟的整数")
                        })?,
                    None => old
                        .as_ref()
                        .and_then(|row| row.data["manager_turn_timeout_minutes"].as_u64())
                        .unwrap_or(crate::workflow_driving::DEFAULT_MANAGER_TURN_TIMEOUT_MINUTES),
                };
                let legacy_role = p.get("orchestrator_role_ref").map_or_else(
                    || {
                        old.as_ref()
                            .and_then(|r| r.data["orchestrator_role_ref"].as_str())
                    },
                    Value::as_str,
                );
                let context_ref = if let Some(standard) = &project_standard {
                    crate::project_standards::project_standard_permissions(
                        state,
                        &project.id,
                        &source_context,
                        &standard.rewrites,
                    )?
                } else {
                    source_context.clone()
                };
                reference(state, &context_ref, "permission_profile", &scope)?;
                for (field, kind) in [
                    ("harness_permission_ref", PermissionTargetKind::Harness),
                    ("sandbox_permission_ref", PermissionTargetKind::Sandbox),
                ] {
                    if let Some(id) = p[field].as_str() {
                        let profile = reference(state, id, "permission_profile", &scope)?
                            .permission_profile()?;
                        require(profile.target_kind == kind, "项目 Profile 类型不匹配")?;
                    }
                }
                if let Some(id) = p["sandbox_ref"].as_str() {
                    reference(state, id, "sandbox", &scope)?;
                }
                let manager = legacy_role
                    .map(|role| {
                        let domain = self.project_orchestrator_role(&project.id)?;
                        crate::configuration::team_manager_role_with_domain(
                            state,
                            role,
                            domain.as_deref().map(|id| (project.id.as_str(), id)),
                        )
                    })
                    .transpose()?;
                // Validate this selection before committing it; the compiler uses the same context at execution.
                let selected_state = crate::standards::selection_state(
                    state,
                    &json!({
                        "harness_permission_ref":p["harness_permission_ref"],"sandbox_ref":p["sandbox_ref"],"sandbox_permission_ref":p["sandbox_permission_ref"],
                        "workflow_sources":project_standard.as_ref().map(|resolved| &resolved.sources)
                    }),
                );
                if agent_driver(&orchestration["mode"]) || p["orchestrator_role_ref"].is_string() {
                    let mut validated = std::collections::BTreeSet::new();
                    let entries = project_standard
                        .as_ref()
                        .map(|standard| standard.snapshot.root_workflow_refs.as_slice())
                        .unwrap_or_else(|| {
                            workflow
                                .as_ref()
                                .map_or(&[], |row| std::slice::from_ref(&row.id))
                        });
                    let roles = entries
                        .iter()
                        .map(|workflow_ref| {
                            crate::configuration::workflow_orchestration_role(
                                state,
                                selected_state.configuration(workflow_ref)?,
                                legacy_role,
                            )
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let planner = manager.filter(|_| workflow.is_none());
                    require(
                        workflow.is_some() || planner.is_some(),
                        "无入口流程时需要明确规划角色",
                    )?;
                    for role in roles.into_iter().chain(planner) {
                        if !validated.insert(&role.id) {
                            continue;
                        }
                        let agent = bindings.get(&role.id).ok_or_else(|| {
                            err("configuration_required", "编排 Role 未绑定 Agent")
                        })?;
                        let composition = state.resolve_agent_with_runtime(
                            &reference(state, agent, "agent", &scope)?.id,
                            runtime_bindings.get(&role.id),
                        )?;
                        require(composition.role == role.definition_id, "编排身份不匹配")?;
                        require(
                            driver_supports(
                                state.configuration(&composition.harness_ref)?.data["provider"]
                                    .as_str()
                                    .unwrap_or(""),
                                "orchestration",
                            ),
                            "此 Harness 尚不支持编排原生工具桥",
                        )?;
                        let policy = profile_control_policy(&selected_state, &context_ref, None)?;
                        policy.validate()?;
                        if orchestration["mode"] == "agent-auto" {
                            crate::auto_planning::require_planner(
                                state,
                                &composition,
                                Some(&policy),
                            )?;
                        }
                        require(
                            composition.tools.iter().any(|id| {
                                state.configuration(id).is_ok_and(|r| {
                                    crate::handler_registry::stored_definition_categories(&r.data)
                                        .contains(&ToolCategory::Control)
                                })
                            }),
                            "编排能力缺少控制工具",
                        )?;
                    }
                }
                if let Some(workflow) = &workflow {
                    compile_workflow_sources_with_runtime(
                        self.tool_executor.as_deref(),
                        &selected_state,
                        workflow,
                        &scope,
                        Some(&bindings),
                        (!runtime_bindings.is_empty()).then_some(&runtime_bindings),
                        resolve_scoped_permission_lock,
                    )?;
                }
                let standard_ref = project_standard
                    .as_ref()
                    .map(|standard| &standard.standard.id);
                let mut extension_configurations: BTreeMap<String, Value> =
                    match p.get("extension_configurations").filter(|v| !v.is_null()) {
                        Some(value) => serde_json::from_value(value.clone()).map_err(|e| {
                            err(
                                "invalid_params",
                                format!("extension_configurations 无效：{e}"),
                            )
                        })?,
                        None => BTreeMap::new(),
                    };
                let mut config_data = json!({"orchestration":orchestration,"manager_turn_timeout_minutes":manager_turn_timeout_minutes,"schema_version":4,"workflow_ref":workflow.as_ref().map(|w|&w.id),"role_agent_bindings":bindings,"standard_ref":standard_ref,
                    "base_workflow_ref":project_standard.as_ref().map(|standard| &standard.base_entry),
                    "standard_provenance":project_standard.as_ref().map(|standard|standard.selection_provenance()),
                    "orchestrator_role_ref":legacy_role,"harness_permission_ref":p["harness_permission_ref"],"sandbox_ref":permission_selection(&selected_state)?.sandbox_ref,"sandbox_permission_ref":p["sandbox_permission_ref"]});
                for ext in crate::registered_engine_extensions() {
                    for &(slot_key, provider_source) in ext.provided_configuration_slots() {
                        let mut value = extension_configurations
                            .get(slot_key)
                            .filter(|v| !v.is_null())
                            .or_else(|| p.get(slot_key).filter(|v| !v.is_null()))
                            .cloned()
                            .unwrap_or(Value::Null);
                        if let Some(resolved) =
                            ext.resolve_provided_input(self, provider_source, p)?
                        {
                            value = resolved;
                        }
                        if !value.is_null() {
                            ext.authorize_project_selection(
                                provider_source,
                                &mut value,
                                command,
                                authority,
                            )?;
                            ext.validate_provided_input(provider_source, &value)?;
                            extension_configurations.insert(slot_key.to_owned(), value.clone());
                        }
                        config_data[slot_key] = value;
                    }
                }
                if !extension_configurations.is_empty() {
                    config_data["extension_configurations"] = json!(extension_configurations);
                }
                if !runtime_bindings.is_empty() {
                    config_data["role_runtime_bindings"] = json!(runtime_bindings);
                }
                let row = record(
                    "project_configuration",
                    project.id.clone(),
                    scope,
                    project.title,
                    old.as_ref().map_or(1, |r| r.version + 1),
                    old.as_ref().map(|r| r.id.clone()),
                    config_data,
                    true,
                );
                let result = json!(row);
                state.governance.push(row);
                state
                    .projects
                    .iter_mut()
                    .find(|p| p.id == project.id)
                    .unwrap()
                    .revision += 1;
                Ok(Some(result))
            }
            "workflow.create" | "workflow.draft.create" => {
                let scope: Scope =
                    serde_json::from_value(p.get("scope").cloned().unwrap_or_else(|| {
                        json!(
                            self.store
                                .project_id()
                                .as_deref()
                                .map(Scope::project)
                                .unwrap_or_else(|| selected
                                    .as_ref()
                                    .map(|r| r.scope.clone())
                                    .unwrap_or_else(Scope::global))
                        )
                    }))
                    .map_err(|e| err("invalid_params", e.to_string()))?;
                self.check_configured_workflow_scope(&scope)?;
                if let Some(source) = &selected {
                    require(source.scope.visible_from(&scope), "流程来源不可见")?;
                    if method == "workflow.draft.create" {
                        require(!crate::configuration::retired(state, source), "流程已删除")?;
                    }
                }
                let doc = document
                    .cloned()
                    .or_else(|| selected.as_ref().map(|r| r.data.clone()))
                    .ok_or_else(|| err("invalid_params", "缺少流程正文"))?;
                // Decoding into the domain object is the acceptance gate; business
                // rules validate inside publish below.
                serde_json::from_value::<WorkflowDefinition>(doc.clone())
                    .map_err(|e| err("invalid_workflow", e.to_string()))?;
                let identity = if method == "workflow.draft.create" {
                    selected
                        .as_ref()
                        .filter(|r| r.scope == scope)
                        .map(|r| r.definition_id.clone())
                        .unwrap_or_else(id)
                } else {
                    id()
                };
                let name = opt(p, "name")
                    .or_else(|| selected.as_ref().map(|r| r.name.clone()))
                    .ok_or_else(|| err("invalid_params", "缺少名称"))?;
                let row = record(
                    "workflow_draft",
                    identity,
                    scope,
                    name,
                    1,
                    None,
                    json!({"document":doc,"base_revision_id":selected.as_ref().map(|r|&r.id)}),
                    false,
                );
                let result = json!(row);
                state.governance.push(row);
                Ok(Some(result))
            }
            "workflow.draft.update" => {
                let old = selected.unwrap();
                self.check_configured_workflow_scope(&old.scope)?;
                require(
                    old.r#type == "workflow_draft"
                        && !old.is_deleted_workflow_draft()
                        && old.data["published_revision_id"].is_null()
                        && command.expected_revision == Some(old.revision),
                    "草稿修订冲突",
                )?;
                let doc = document.cloned().unwrap_or(old.data["document"].clone());
                serde_json::from_value::<WorkflowDefinition>(doc.clone())
                    .map_err(|e| err("invalid_workflow", e.to_string()))?;
                let row = state
                    .governance
                    .iter_mut()
                    .find(|r| r.id == old.id)
                    .unwrap();
                if let Some(name) = p["name"].as_str() {
                    row.name = name.into();
                }
                let mut data = old.data.clone();
                data["document"] = doc;
                update_record(row, data);
                Ok(Some(json!(row)))
            }
            "workflow.publish" => {
                let old = selected.unwrap();
                self.check_configured_workflow_scope(&old.scope)?;
                require(
                    old.r#type == "workflow_draft"
                        && !old.is_deleted_workflow_draft()
                        && old.data["published_revision_id"].is_null()
                        && command.expected_revision == Some(old.revision),
                    "草稿修订冲突",
                )?;
                if let Some(base) = old.data["base_revision_id"]
                    .as_str()
                    .and_then(|id| state.configuration(id).ok())
                    .filter(|base| base.definition_id == old.definition_id)
                {
                    require(
                        !crate::configuration::retired(state, base),
                        "原流程已删除，请复制为新流程后发布",
                    )?;
                }
                let mut candidate = old.clone();
                let typed: WorkflowDefinition =
                    serde_json::from_value(old.data["document"].clone())
                        .map_err(|e| err("invalid_workflow", e.to_string()))?;
                if let Some(role) = &typed.orchestrator_role_ref {
                    crate::configuration::declared_workflow_role(state, role, &old.scope)?;
                }
                candidate.data = json!(typed);
                self.compile_configured_workflow(state, &candidate, &old.scope, None)?;
                require(
                    !state.governance.iter().any(|r| {
                        r.r#type == "workflow"
                            && r.definition_id == old.definition_id
                            && old.data["base_revision_id"]
                                .as_str()
                                .is_some_and(|base| r.id != base)
                            && old.data["base_revision_id"]
                                .as_str()
                                .and_then(|base| state.configuration(base).ok())
                                .is_some_and(|base| r.version > base.version)
                    }),
                    "流程已有新修订，请重新建立草稿",
                )?;
                let version = state
                    .governance
                    .iter()
                    .filter(|r| r.r#type == "workflow" && r.definition_id == old.definition_id)
                    .map(|r| r.version)
                    .max()
                    .unwrap_or(0)
                    + 1;
                let row = record(
                    "workflow",
                    old.definition_id.clone(),
                    old.scope.clone(),
                    old.name.clone(),
                    version,
                    old.data["base_revision_id"].as_str().map(str::to_owned),
                    candidate.data,
                    true,
                );
                let mut data = old.data.clone();
                data["published_revision_id"] = json!(row.id);
                update_record(
                    state
                        .governance
                        .iter_mut()
                        .find(|r| r.id == old.id)
                        .unwrap(),
                    data,
                );
                let result = json!(row);
                state.governance.push(row);
                Ok(Some(result))
            }
            _ => Ok(None),
        }
    }

    fn check_configured_workflow_scope(&self, scope: &Scope) -> Result<()> {
        if scope.is_global() {
            require(
                self.store.project_id().is_none(),
                "全局定义必须在全局目录维护",
            )
        } else {
            require(
                self.store.project_id().as_deref() == scope.project_id(),
                "配置项目范围不匹配",
            )
        }
    }

    pub(crate) fn configured_workflow_query(
        &self,
        method: &str,
        params: &Value,
    ) -> Option<Result<Value>> {
        if ![
            "query.workflow_requirements",
            "query.workflow_validation",
            "query.workflow_preview",
            "query.workflow_task_preview",
        ]
        .contains(&method)
        {
            return None;
        }
        let state = match self
            .store
            .configuration_snapshot()
            .map(|catalog| catalog.state.as_ref().clone())
        {
            Ok(state) => state,
            Err(error) => return Some(Err(error)),
        };
        let mut row = if let Some(document) = params.get("document") {
            record(
                "workflow",
                "preview".into(),
                Scope::global(),
                "任务预览".into(),
                1,
                None,
                document.clone(),
                true,
            )
        } else {
            {
                let row = params["id"]
                    .as_str()
                    .and_then(|id| state.configuration(id).ok())?;
                row.clone()
            }
        };
        if row.r#type == "workflow_draft" {
            row.data = row.data["document"].clone();
        }
        if serde_json::from_value::<WorkflowDefinition>(row.data.clone()).is_err() {
            return None;
        }
        Some((|| {
            let scope = params["project_id"]
                .as_str()
                .map(Scope::project)
                .unwrap_or_else(|| {
                    self.store
                        .project_id()
                        .as_deref()
                        .map(Scope::project)
                        .unwrap_or_else(|| row.scope.clone())
                });
            let bindings: Option<BTreeMap<Id, Id>> = params
                .get("role_agent_bindings")
                .map(|v| {
                    serde_json::from_value(v.clone())
                        .map_err(|e| err("invalid_params", e.to_string()))
                })
                .transpose()?;
            let mut plan =
                self.compile_configured_workflow(&state, &row, &scope, bindings.as_ref())?;
            if method == "query.workflow_task_preview" {
                let key = text(params, "step")?;
                let step = plan
                    .document
                    .steps
                    .iter()
                    .find(|s| s.key == key)
                    .ok_or_else(|| err("not_found", "步骤不存在"))?;
                require(
                    matches!(step.executor, StepExecutor::Agent { .. }),
                    "此步骤不调用 Agent",
                )?;
                let mut step = step.clone();
                let mut selected_agent = None;
                if let Some(agent) = params["preview_agent_ref"].as_str() {
                    let agent = reference(&state, agent, "agent", &scope)?;
                    let role = crate::configuration::role_record(
                        &state,
                        plan.document.role(&step).unwrap(),
                    )?;
                    let composition = state.resolve_agent_with_runtime(
                        &agent.id,
                        plan.role_runtime_bindings.get(&role.id),
                    )?;
                    require(
                        crate::configuration::role_record(
                            &state,
                            composition.role_ref.as_deref().unwrap_or(""),
                        )?
                        .definition_id
                            == role.definition_id,
                        "预览 Agent 不属于此步骤的 Role",
                    )?;
                    require(
                        step.required_skill_refs
                            .iter()
                            .all(|id| composition.skills.contains(id)),
                        "预览 Agent 缺少所需 Skill",
                    )?;
                    for id in std::iter::once(&agent.id)
                        .chain(composition.role_ref.iter())
                        .chain(composition.skills.iter())
                        .chain(composition.tools.iter())
                    {
                        if let Ok(definition) = state.configuration(id) {
                            plan.definitions.insert(id.clone(), definition.clone());
                        }
                    }
                    if bindings.is_none() {
                        let selection = step_permission_selection(&state, &step)?;
                        let permission_lock = resolve_scoped_permission_lock(
                            &state,
                            &composition.harness_ref,
                            &selection,
                        )?;
                        let mut integration_lock = crate::integrations::freeze_integrations(
                            &state,
                            &composition,
                            scope.project_id(),
                        )?;
                        if let Some(reader) = workflow_outputs_read_tool(&state, &scope)
                            && permission_lock_allows_tool(&permission_lock, reader)
                            && !integration_lock
                                .platform_tools
                                .iter()
                                .any(|t| t.data["qualified_name"] == "workflow.outputs.read")
                        {
                            integration_lock.platform_tools.push(reader.clone());
                            plan.definitions.insert(reader.id.clone(), reader.clone());
                        }
                        let (write, read) = profile_pair_workspace_access(
                            &permission_lock.harness.profile,
                            &permission_lock.sandbox.profile,
                        );
                        step.access.writable_paths = write;
                        step.access.read_only_paths = read;
                        step.access.tool_refs =
                            effective_step_tool_refs(&permission_lock, Some(&integration_lock));
                    }
                    selected_agent = Some(agent.id.clone());
                }
                let execution = StepExecution {
                    time_budget: None,
                    plan_revision_id: String::new(),
                    node_id: step.node_id.clone(),
                    contract_digest: configuration_hash(&step),
                    id: "preview".into(),
                    workflow_instance_id: "preview".into(),
                    workflow_revision_id: row.id.clone(),
                    path: format!("/{}", step.key),
                    step: step.key.clone(),
                    round: 1,
                    sequence: 1,
                    failure: None,
                    retry_of: None,
                    provider_wait: None,
                    status: StepExecutionStatus::Queued,
                    input_digest: String::new(),
                    rework_workspace: None,
                    rework: None,
                    budget_wait_started: None,
                    budget_waited_ms: 0,
                    inputs: step
                        .inputs
                        .iter()
                        .map(|(key, binding)| {
                            (
                                key.clone(),
                                match binding {
                                    InputBinding::Constant { value } => value.clone(),
                                    InputBinding::Material { material_ref } => {
                                        json!({"unresolved_material":material_ref})
                                    }
                                    InputBinding::Source { source } => {
                                        json!({"unresolved_source":source})
                                    }
                                },
                            )
                        })
                        .collect(),
                    runtime_context: json!({"technical_recovery":true,"repair_protocol":1,"repair_history":[],"review_human_input":true}),
                    outputs: BTreeMap::new(),
                    agent_revision_id: selected_agent,
                    step_session_id: None,
                    session_round: None,
                    previous_execution_id: None,
                    session_id: None,
                    turn_id: None,
                    tool_call_id: None,
                    started: None,
                    finished: None,
                    reason: String::new(),
                };
                let instance = ConfiguredWorkflowInstance {
                    active_plan_revision_id: "preview".into(),
                    control_version: 1,
                    schema_version: 6,
                    owner_id: "preview".into(),
                    workflow_ref: row.id.clone(),
                    project_id: scope.project_id().unwrap_or("").into(),
                    user_request: Value::Null,
                    human_governance: plan
                        .document
                        .steps
                        .iter()
                        .any(|s| s.confirmation == ConfirmationPolicy::Human),
                    plan: Arc::new(plan),
                    role_agent_bindings: BTreeMap::new(),
                    inputs: BTreeMap::new(),
                    input_origins: BTreeMap::new(),
                    steps: vec![execution.clone()],
                    status: StepExecutionStatus::Queued,
                    paused: false,
                    parent_execution_id: None,
                    root_instance_id: "preview".into(),
                    cancel_requested: false,
                    approval_grant: None,
                };
                let rendered =
                    crate::configured_runtime::task_input(&instance, &step, &execution, None)?;
                let content: Value = serde_json::from_str(&rendered)
                    .map_err(|e| err("serialization", e.to_string()))?;
                return Ok(
                    json!({"configured":true,"task":content,"rendered_input":rendered,"diagnostics":["预览使用与实际派发相同的任务组装器；未执行的输入显示明确来源，运行时替换为确切值。"]}),
                );
            }
            if let Some(id) = params["standard_ref"].as_str() {
                standard_entry(&state, id, &row.id, &scope)?;
            }
            Ok(
                json!({"valid":true,"schema_version":6,"roles":plan.roles.values().collect::<Vec<_>>(),"specification_view":plan.specification_view,
                "document":plan.document,"definition_hashes":plan.definitions.iter().map(|(id,r)|(id,&r.content_hash)).collect::<BTreeMap<_,_>>()}),
            )
        })())
    }
}

/// Resolve an immutable source graph; schema checks run at publication, not on restart.
pub fn compile_workflow_sources(
    validator: Option<&dyn ports::ToolExecutor>,
    state: &ProjectState,
    workflow: &ConfigurationRecord,
    scope: &Scope,
    bindings: Option<&BTreeMap<Id, Id>>,
) -> Result<ConfiguredWorkflowPlan> {
    let selection = state
        .governance
        .iter()
        .filter(|row| {
            row.r#type == "project_configuration"
                && (row.version == u64::MAX || scope.project_id() == Some(&row.definition_id))
        })
        .max_by_key(|row| row.version);
    let runtime = crate::standards::role_runtime_bindings(
        selection.map_or(&Value::Null, |row| &row.data["role_runtime_bindings"]),
    )?;
    compile_workflow_sources_with_runtime(
        validator,
        state,
        workflow,
        scope,
        bindings,
        Some(&runtime),
        resolve_scoped_permission_lock,
    )
}

type StepLockResolver =
    fn(&ProjectState, &str, &ExecutionPermissionSelection) -> Result<VersionedPermissionLock>;

/// Resolve an immutable source graph with optional per-role `(harness_ref, model_ref)` runtime overrides.
pub(crate) fn compile_workflow_sources_with_runtime(
    validator: Option<&dyn ports::ToolExecutor>,
    state: &ProjectState,
    workflow: &ConfigurationRecord,
    scope: &Scope,
    bindings: Option<&BTreeMap<Id, Id>>,
    runtime_bindings: Option<&BTreeMap<Id, AgentRuntimeBinding>>,
    resolve_step: StepLockResolver,
) -> Result<ConfiguredWorkflowPlan> {
    // Recursive visitor threading one accumulator per recursion level; the
    // parameter list is the explicit traversal contract.
    #[allow(clippy::too_many_arguments)]
    fn visit(
        validator: Option<&dyn ports::ToolExecutor>,
        state: &ProjectState,
        workflow: &ConfigurationRecord,
        scope: &Scope,
        bindings: Option<&BTreeMap<Id, Id>>,
        runtime_bindings: Option<&BTreeMap<Id, AgentRuntimeBinding>>,
        resolve_step: StepLockResolver,
        stack: &mut Vec<Id>,
        count: &mut usize,
        plan: &mut ConfiguredWorkflowPlan,
        path: &str,
    ) -> Result<()> {
        require(!stack.contains(&workflow.id), "子流程引用存在环")?;
        stack.push(workflow.id.clone());
        let mut doc = state.resolve_workflow_source(workflow)?;
        doc.assign_node_ids(&workflow.id);
        doc.validate()?;
        *count += doc.steps.len();
        plan.definitions
            .insert(workflow.id.clone(), workflow.clone());
        if let Some(role) = &doc.orchestrator_role_ref {
            let role = crate::configuration::role_record(state, role)?;
            require(
                crate::configuration::visible(state, role, scope.project_id())
                    && !crate::configuration::retired(state, role),
                "编排 Role 不适用于当前范围",
            )?;
            plan.definitions.insert(role.id.clone(), role.clone());
        }
        for step in &doc.steps {
            for (selected, kind) in [
                (&step.harness_permission_ref, PermissionTargetKind::Harness),
                (&step.sandbox_permission_ref, PermissionTargetKind::Sandbox),
            ] {
                if let Some(id) = selected {
                    let profile =
                        reference(state, id, "permission_profile", scope)?.permission_profile()?;
                    require(profile.target_kind == kind, "步骤 Profile 类型不匹配")?;
                }
            }
            let location = format!("{path}/{}", step.key);
            if let Some(role) = &step.responsible_role_ref {
                let record = crate::configuration::declared_workflow_role(state, role, scope)?;
                plan.definitions.insert(record.id.clone(), record.clone());
            }
            if let Some(role) = doc.role(step) {
                let record = crate::configuration::role_record(state, role)?;
                require(
                    crate::configuration::visible(state, record, scope.project_id())
                        && !crate::configuration::retired(state, record),
                    "Role 不适用于当前范围",
                )?;
                plan.roles.insert(record.id.clone(),json!({"role_ref":record.id,"role_id":record.id,"name":record.name,"role":record}));
                plan.definitions.insert(record.id.clone(), record.clone());
                if let Some(bindings) = bindings {
                    let agent = bindings.get(&record.id).ok_or_else(|| {
                        err(
                            "configuration_required",
                            format!("Role {} 未绑定 Agent", record.name),
                        )
                    })?;
                    let agent = reference(state, agent, "agent", scope)?;
                    let composition = state.resolve_agent_with_runtime(
                        &agent.id,
                        runtime_bindings.and_then(|map| map.get(&record.id)),
                    )?;
                    let selected = crate::configuration::role_record(
                        state,
                        composition.role_ref.as_deref().unwrap_or(""),
                    )?;
                    require(
                        selected.definition_id == record.definition_id,
                        "Agent 必须属于指定 Role 身份",
                    )?;
                    crate::governance::validate_composition(state, &composition, scope)?;
                    let selection = step_permission_selection(state, step)?;
                    let permission_lock =
                        resolve_step(state, &composition.harness_ref, &selection)?;
                    let mut integration_lock = crate::integrations::freeze_integrations(
                        state,
                        &composition,
                        scope.project_id(),
                    )?;
                    if let Some(existing) = plan.integration_locks.get(&agent.id) {
                        for tool in &existing.platform_tools {
                            if !integration_lock
                                .platform_tools
                                .iter()
                                .any(|t| t.id == tool.id)
                            {
                                integration_lock.platform_tools.push(tool.clone());
                            }
                        }
                    }
                    if let Some(reader) = workflow_outputs_read_tool(state, scope)
                        && permission_lock_allows_tool(&permission_lock, reader)
                        && !integration_lock
                            .platform_tools
                            .iter()
                            .any(|t| t.data["qualified_name"] == "workflow.outputs.read")
                    {
                        integration_lock.platform_tools.push(reader.clone());
                        plan.definitions.insert(reader.id.clone(), reader.clone());
                    }
                    plan.permission_locks
                        .insert(format!("{}:{}", workflow.id, step.key), permission_lock);
                    for skill in &step.required_skill_refs {
                        require(
                            composition.skills.contains(skill),
                            format!(
                                "{}{location}: Agent {} 缺少必需 Skill {skill}",
                                workflow.id, agent.id
                            ),
                        ).map_err(|error| error.with_context("missing_required_skill",
                            json!({"workflow":workflow.id,"step":step.key,"agent":agent.id,"skill":skill})))?;
                    }
                    require(
                        step.access.tool_refs.iter().all(|id| {
                            composition.tools.contains(id)
                                || integration_lock.platform_tools.iter().any(|t| &t.id == id)
                        }),
                        format!("{location}: Step Tool 不属于 Agent 能力集合"),
                    )?;
                    plan.integration_locks
                        .insert(agent.id.clone(), integration_lock);
                    for id in std::iter::once(&agent.id)
                        .chain(composition.role_ref.iter())
                        .chain(composition.capability_ref.iter())
                        .chain(std::iter::once(&composition.model_ref))
                        .chain(std::iter::once(&composition.harness_ref))
                        .chain(composition.skills.iter())
                        .chain(composition.tools.iter())
                        .chain(composition.spec_refs.iter())
                    {
                        if let Ok(definition) = state.configuration(id) {
                            plan.definitions.insert(id.clone(), definition.clone());
                        }
                    }
                    for tool in &composition.tools {
                        let definition = reference(state, tool, "tool", scope)?;
                        // An adopted tool the kernel runs itself: a platform tool or a domain tool.
                        if !matches!(
                            definition.data["implementation"].as_str(),
                            Some("platform" | "domain")
                        ) {
                            continue;
                        }
                        let definition: ToolDefinition = definition.decode()?;
                        if let Some(validator) = validator {
                            validator.validate_schema(&definition.input_schema)?;
                            validator.validate_schema(&definition.output_schema)?;
                        }
                        if let Some(runtime) = definition.runtime.clone() {
                            let harness = reference(state, &runtime.harness_ref, "harness", scope)?;
                            plan.definitions.insert(harness.id.clone(), harness.clone());
                            plan.permission_locks.insert(
                                tool.clone(),
                                resolve_permission_lock(
                                    state,
                                    &runtime.harness_ref,
                                    &ExecutionPermissionSelection {
                                        sandbox_ref: tool_sandbox(state, &definition, &runtime)?,
                                        harness: PermissionSelection::FollowTarget,
                                        sandbox: PermissionSelection::FollowTarget,
                                    },
                                )?,
                            );
                        } else {
                            require(
                                !crate::handler_registry::definition_semantics(&definition)
                                    .is_some_and(|s| s.requires_runtime_lease),
                                "测试工具必须选择冻结运行环境",
                            )?;
                        }
                    }
                }
            }
            for skill in &step.required_skill_refs {
                let definition = reference(state, skill, "skill", scope)?;
                plan.definitions
                    .insert(definition.id.clone(), definition.clone());
            }
            for (name, port, is_output) in step
                .outputs
                .iter()
                .map(|(n, p)| (n, p, true))
                .chain(doc.inputs.iter().map(|(n, p)| (n, p, false)))
            {
                let output = reference(state, &port.delivery_ref, "delivery_type", scope)?;
                let definition: DeliveryTypeDefinition = output.decode()?;
                state.validate_delivery_specs(&output.refs, &definition, scope)?;
                if !is_output
                    && let Some(group) = &port.provided_by
                    && extensions::input_provider(group, name).is_none()
                {
                    return Err(err(
                        "invalid_configuration",
                        format!("扩展组 {group} 不提供工作流输入 {name}"),
                    ));
                }
                if is_output {
                    match (&definition.producer, &step.executor) {
                        (Some(DeliveryProducer::Agent), StepExecutor::Agent { .. })
                        | (Some(DeliveryProducer::Workflow), StepExecutor::Workflow { .. })
                        // A non-foreach child workflow step forwards the child's declared output;
                        // the child's actual producing step is verified recursively below.
                        | (_, StepExecutor::Workflow { foreach: None, .. })
                        | (None, _) => {}
                        (
                            Some(DeliveryProducer::Platform { tools }),
                            StepExecutor::Tool { tool_ref, .. },
                        ) => {
                            let tool: ToolDefinition =
                                reference(state, tool_ref, "tool", scope)?.decode()?;
                            require(
                                tool.kernel_executed() && tools.contains(&tool.qualified_name),
                                "Delivery 必须由声明的平台工具产生",
                            )?;
                        }
                        _ => {
                            return Err(err(
                                "invalid_configuration",
                                format!(
                                    "{location}: Delivery {} 生产者与步骤执行方式不匹配",
                                    port.delivery_ref
                                ),
                            ));
                        }
                    }
                }
                if let Some(schema) = &definition.content_schema
                    && let Some(validator) = validator
                {
                    validator.validate_schema(schema)?;
                }
                require(!name.is_empty(), "端口名称不能为空")?;
                plan.definitions.insert(output.id.clone(), output.clone());
                for spec in &reference_list(&output.refs, "spec_refs")? {
                    let spec = reference(state, spec, "spec", scope)?;
                    plan.definitions.insert(spec.id.clone(), spec.clone());
                }
            }
            for spec in &step.spec_refs {
                let definition = reference(state, spec, "spec", scope)?;
                require(
                    definition.data["body"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty()),
                    "Spec 正文不能为空",
                )?;
                if definition.decode::<ConfiguredSpecification>().is_ok() {
                    let spec: ConfiguredSpecification = definition.decode()?;
                    spec.validate()?;
                }
                plan.definitions
                    .insert(definition.id.clone(), definition.clone());
            }
            if step.outputs.values().any(|p| p.content_checks) {
                let mut keys = std::collections::BTreeSet::new();
                for id in &step.spec_refs {
                    let spec: ConfiguredSpecification = plan.definitions[id].decode()?;
                    spec.validate()?;
                    for check in spec.checks {
                        require(
                            keys.insert(check.key),
                            "同一步骤的检查标识重复，请调整 Spec",
                        )?;
                    }
                }
                require(!keys.is_empty(), "内容判断输出需要 Spec 检查项")?;
            }
            let delivery_specs: BTreeMap<_, _> = step
                .outputs
                .iter()
                .map(|(name, port)| {
                    let refs = plan
                        .definitions
                        .get(&port.delivery_ref)
                        .and_then(|r| reference_list(&r.refs, "spec_refs").ok())
                        .unwrap_or_default();
                    (name.clone(), refs)
                })
                .collect();
            plan.specification_view.push(json!({"path":location,"step":step.key,"role_ref":doc.role(step).and_then(|id|crate::configuration::role_record(state,id).ok()).map(|role|&role.definition_id),
                    "spec_refs":step.spec_refs,"delivery_spec_refs":delivery_specs,"outputs":step.outputs,"completion":step.completion,"tags":step.tags}));
            match &step.executor {
                StepExecutor::Tool { tool_ref, .. } => {
                    let tool = reference(state, tool_ref, "tool", scope)?;
                    // A tool step the kernel executes itself names a platform handler or,
                    // for a domain tool, a handler of the active package.
                    let kernel_executed = matches!(
                        tool.data["implementation"].as_str(),
                        Some("platform" | "domain")
                    );
                    require(
                        tool.data["integration_ref"].is_string() || kernel_executed,
                        "工具 Step 需要可调用工具，原生工具组不能独立调用",
                    )?;
                    plan.definitions.insert(tool.id.clone(), tool.clone());
                    if kernel_executed {
                        let definition: ToolDefinition = tool.decode()?;
                        require(
                            !crate::definition_categories(&definition)
                                .contains(&ToolCategory::Internal),
                            "内部工具只由内核或扩展调用，不能作为工作流步骤",
                        )?;
                        if definition.implementation == "platform" {
                            require(
                                crate::handler_registry::handler_known(definition.handler_id()),
                                "平台工具处理器不受支持",
                            )?;
                        } else {
                            require(
                                definition
                                    .handler
                                    .as_deref()
                                    .is_some_and(|h| !h.trim().is_empty()),
                                "领域工具缺少处理器",
                            )?;
                        }
                        if let Some(validator) = validator {
                            validator.validate_schema(&definition.input_schema)?;
                            validator.validate_schema(&definition.output_schema)?;
                        }
                        if let Some(runtime) = definition.runtime.clone() {
                            let harness = reference(state, &runtime.harness_ref, "harness", scope)?;
                            plan.definitions.insert(harness.id.clone(), harness.clone());
                            let lock = resolve_permission_lock(
                                state,
                                &runtime.harness_ref,
                                &ExecutionPermissionSelection {
                                    sandbox_ref: tool_sandbox(state, &definition, &runtime)?,
                                    harness: PermissionSelection::FollowTarget,
                                    sandbox: PermissionSelection::FollowTarget,
                                },
                            )?;
                            plan.permission_locks.insert(tool.id.clone(), lock);
                        }
                        require(
                            !crate::handler_registry::definition_semantics(&definition)
                                .is_some_and(|s| s.requires_runtime_lease)
                                || tool.data["runtime"].is_object(),
                            "测试工具必须选择冻结运行环境",
                        )?;
                    }
                    if tool.data["integration_ref"].is_string() {
                        let definition: ExternalTool = tool.decode()?;
                        definition.validate()?;
                        let integration =
                            reference(state, &definition.integration_ref, "integration", scope)?;
                        plan.definitions
                            .insert(integration.id.clone(), integration.clone());
                        if bindings.is_some() {
                            let project = scope.project_id().ok_or_else(|| {
                                err("project_required", "工具 Step 需要明确项目绑定")
                            })?;
                            let configuration = state
                                .governance
                                .iter()
                                .filter(|r| {
                                    r.r#type == "integration_project_configuration"
                                        && r.scope.project_id() == Some(project)
                                })
                                .max_by_key(|r| r.version)
                                .ok_or_else(|| {
                                    err("integration_binding_required", "请配置项目接入绑定")
                                })?;
                            let binding_id = configuration.data[&integration.id]
                                .as_str()
                                .ok_or_else(|| {
                                    err("integration_binding_required", "工具缺少项目接入绑定")
                                })?;
                            let binding =
                                reference(state, binding_id, "integration_binding", scope)?;
                            let bound: IntegrationBinding = binding.decode()?;
                            require(
                                bound.integration_ref == integration.id
                                    && bound.allowed_tools.contains(&tool.id),
                                "接入绑定未授权此工具",
                            )?;
                            let selection = ExecutionPermissionSelection {
                                sandbox_ref: bound.sandbox_ref.clone(),
                                harness: PermissionSelection::FollowTarget,
                                sandbox: PermissionSelection::FollowTarget,
                            };
                            plan.permission_locks.insert(
                                tool.id.clone(),
                                resolve_permission_lock(state, &bound.harness_ref, &selection)?,
                            );
                            plan.tool_bindings.insert(
                                tool.id.clone(),
                                BoundTool {
                                    revision_id: tool.id.clone(),
                                    content_hash: tool.content_hash.clone(),
                                    definition,
                                    integration: integration.decode()?,
                                    integration_hash: integration.content_hash.clone(),
                                    binding_ref: binding.id.clone(),
                                    binding: bound,
                                    binding_hash: binding.content_hash.clone(),
                                },
                            );
                            plan.definitions.insert(binding.id.clone(), binding.clone());
                        }
                    }
                }
                StepExecutor::Workflow {
                    workflow_ref,
                    foreach,
                    ..
                } => {
                    let child = reference(state, workflow_ref, "workflow", scope)?;
                    let child_doc: WorkflowDefinition = child.decode()?;
                    for (name, port) in &child_doc.inputs {
                        if port.required {
                            require(
                                step.inputs.contains_key(name)
                                    || foreach.as_ref().is_some_and(|c| c.item_input == *name),
                                format!("{location}: 子流程缺少输入 {name}"),
                            )?;
                        }
                        if let Some(InputBinding::Source { source }) = step.inputs.get(name) {
                            let source_port = doc.source(source, &doc.ancestors(step))?;
                            require(
                                source_port.delivery_ref == port.delivery_ref,
                                "子流程输入类型修订不匹配",
                            )?;
                        }
                    }
                    for (name, port) in &step.outputs {
                        let source = child_doc.outputs.get(name).ok_or_else(|| {
                            err(
                                "invalid_workflow",
                                format!("{location}: 子流程未声明输出 {name}"),
                            )
                        })?;
                        let keys = child_doc.steps.iter().map(|s| s.key.as_str()).collect();
                        let child_type = child_doc.source(source, &keys)?;
                        require(
                            foreach.is_some() || child_type.delivery_ref == port.delivery_ref,
                            "子流程输出类型修订不匹配",
                        )?;
                    }
                    visit(
                        validator,
                        state,
                        child,
                        scope,
                        bindings,
                        runtime_bindings,
                        resolve_step,
                        stack,
                        count,
                        plan,
                        &location,
                    )?;
                }
                _ => {}
            }
        }
        stack.pop();
        Ok(())
    }
    let mut document = state.resolve_workflow_source(workflow)?;
    document.assign_node_ids(&workflow.id);
    let mut plan = ConfiguredWorkflowPlan {
        workflow_revision_id: workflow.id.clone(),
        document_override: false,
        standard_ref: None,
        work_configuration_ref: None,
        harness_permission_ref: selected_harness_profile(state).map(|r| r.id.clone()),
        base_workflow_ref: Some(workflow.id.clone()),
        document,
        role_runtime_bindings: runtime_bindings.cloned().unwrap_or_default(),
        roles: BTreeMap::new(),
        definitions: BTreeMap::new(),
        permission_locks: BTreeMap::new(),
        execution_selection: permission_selection(state)?,
        tool_bindings: BTreeMap::new(),
        integration_locks: BTreeMap::new(),
        specification_view: vec![],
    };
    visit(
        validator,
        state,
        workflow,
        scope,
        bindings,
        runtime_bindings,
        resolve_step,
        &mut vec![],
        &mut 0,
        &mut plan,
        "",
    )?;
    let step_roles: Vec<Option<Id>> = plan
        .document
        .steps
        .iter()
        .map(|step| plan.document.role(step).map(str::to_owned))
        .collect();
    for (step, role) in plan.document.steps.iter_mut().zip(step_roles) {
        if let Some(lock) = plan
            .permission_locks
            .get(&format!("{}:{}", workflow.id, step.key))
        {
            let (write, read) =
                profile_pair_workspace_access(&lock.harness.profile, &lock.sandbox.profile);
            step.access.writable_paths = write;
            step.access.read_only_paths = read;
            let integration = role
                .as_deref()
                .and_then(|role_id| bindings.and_then(|b| b.get(role_id)))
                .and_then(|agent_id| plan.integration_locks.get(agent_id));
            step.access.tool_refs = effective_step_tool_refs(lock, integration);
        }
    }
    for lock in plan.permission_locks.values() {
        for reference in [
            &lock.harness.profile.id,
            &lock.sandbox.profile.id,
            &lock.harness.binding.target.revision_id,
            &lock.sandbox.binding.target.revision_id,
        ] {
            plan.definitions
                .insert(reference.clone(), state.configuration(reference)?.clone());
        }
    }
    Ok(plan)
}

/// The tests of a project run where its Agents work, so that both have the same toolchain.
fn tool_sandbox(
    state: &ProjectState,
    definition: &ToolDefinition,
    runtime: &PlatformToolRuntime,
) -> Result<Id> {
    if crate::handler_registry::definition_semantics(definition)
        .is_some_and(|semantics| semantics.runs_project_tests())
    {
        return Ok(permission_selection(state)?.sandbox_ref);
    }
    Ok(runtime.sandbox_ref.clone())
}

pub(crate) fn workflow_outputs_read_tool<'a>(
    state: &'a ProjectState,
    scope: &Scope,
) -> Option<&'a ConfigurationRecord> {
    state
        .governance
        .iter()
        .filter(|r| {
            r.r#type == "tool"
                && r.data["implementation"] == "platform"
                && r.data["qualified_name"] == "workflow.outputs.read"
                && crate::configuration::visible(state, r, scope.project_id())
                && !crate::configuration::retired(state, r)
                && crate::integrations::enabled(state, r).is_ok()
        })
        .max_by_key(|r| r.version)
}

pub(crate) fn permission_lock_allows_tool(
    lock: &VersionedPermissionLock,
    tool: &ConfigurationRecord,
) -> bool {
    let qualified_name = tool.data["qualified_name"].as_str().unwrap_or("");
    if lock
        .harness
        .profile
        .policy
        .tool_refs
        .as_ref()
        .is_some_and(|refs| !refs.iter().any(|id| id == &tool.id))
    {
        return false;
    }
    [&lock.harness.profile.policy, &lock.sandbox.profile.policy]
        .into_iter()
        .all(|policy| match &policy.tools {
            None | Some(ToolPermission::AllAvailable) => true,
            Some(ToolPermission::Restricted { allow, deny }) => {
                !deny.iter().any(|id| id == &tool.id || id == qualified_name)
                    && (allow.is_empty()
                        || allow
                            .iter()
                            .any(|id| id == &tool.id || id == qualified_name))
            }
        })
}

pub(crate) fn effective_step_tool_refs(
    lock: &VersionedPermissionLock,
    integration: Option<&IntegrationLock>,
) -> Vec<Id> {
    if let Some(refs) = &lock.harness.profile.policy.tool_refs {
        return refs.clone();
    }
    let Some(integration) = integration else {
        return Vec::new();
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut refs = Vec::new();
    for tool in integration
        .platform_tools
        .iter()
        .chain(&integration.domain_tools)
    {
        if permission_lock_allows_tool(lock, tool) && seen.insert(tool.id.clone()) {
            refs.push(tool.id.clone());
        }
    }
    refs
}
