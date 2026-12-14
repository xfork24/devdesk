//! Storage codecs contain references and actual choices, never expanded source definitions.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
const SOURCE_TEXT: &str = "\u{1e}devdesk-source-text:";
const SNAPSHOT_PERMISSIONS: &str = "snapshot-permissions:";

pub(super) struct ResetSources<'a> {
    state: &'a ProjectState,
    records: BTreeMap<&'a str, &'a ConfigurationRecord>,
    tasks: BTreeMap<&'a str, &'a ConfigurationRecord>,
}

impl<'a> ResetSources<'a> {
    pub(super) fn new(state: &'a ProjectState) -> Self {
        let mut records = BTreeMap::new();
        let mut tasks = BTreeMap::new();
        for row in &state.governance {
            records.entry(row.id.as_str()).or_insert(row);
            if matches!(
                row.r#type.as_str(),
                "configured_execution_task" | "archived_configured_execution_task"
            ) {
                tasks.entry(row.definition_id.as_str()).or_insert(row);
            }
        }
        Self {
            state,
            records,
            tasks,
        }
    }

    pub(super) fn restore(
        &self,
        value: &Value,
        memo: &mut BTreeMap<String, Value>,
    ) -> Result<Value> {
        restore_value(self.state, value, memo, Some(self))
    }
}

/// Plain rows and existing literal envelopes do not depend on the source catalog.
pub(super) fn uses_source_codec(value: &Value) -> bool {
    match value {
        Value::String(text) => text
            .strip_prefix(SOURCE_TEXT)
            .is_some_and(|encoded| !encoded.starts_with("{\"literal\":")),
        Value::Array(items) => items.iter().any(uses_source_codec),
        Value::Object(items) => match value["$source"].as_str() {
            Some("literal") => false,
            Some(_) => true,
            None => items
                .iter()
                .any(|(key, item)| !factual_field(key) && uses_source_codec(item)),
        },
        _ => false,
    }
}

/// Match the traversal used by restore_value. Descriptors with implicit
/// resolution remain unknown until the index can prove their whole closure.
pub(super) fn collect_dependencies(value: &Value, references: &mut BTreeSet<String>) -> bool {
    if payload_store::is_external_reference(value) {
        return false;
    }
    if let Some(encoded) = value
        .as_str()
        .and_then(|text| text.strip_prefix(SOURCE_TEXT))
    {
        return serde_json::from_str::<Value>(encoded).is_ok_and(|value| {
            value["literal"].is_string() || collect_dependencies(&value, references)
        });
    }
    let mut exact = |value: &Value| {
        value.as_str().is_some_and(|reference| {
            if reference.is_empty() {
                return false;
            }
            references.insert(reference.to_owned());
            true
        })
    };
    match value {
        Value::Object(fields) => match value["$source"].as_str() {
            Some("literal") => true,
            Some("source" | "source_definition" | "tool_definition" | "skill_package") => {
                exact(&value["ref"])
            }
            Some("bound_tool") => exact(&value["tool_ref"]) && exact(&value["binding_ref"]),
            Some("agent_execution") => {
                exact(&value["agent_ref"])
                    && collect_dependencies(&value["integration_lock"], references)
            }
            Some(_) => false,
            None => fields
                .iter()
                .all(|(key, item)| factual_field(key) || collect_dependencies(item, references)),
        },
        Value::Array(items) => items
            .iter()
            .all(|item| collect_dependencies(item, references)),
        _ => true,
    }
}

/// Preserve literal protocol data without introducing references to removed sources.
pub(super) fn seal_reset_evidence(value: &mut Value) {
    if let Some(text) = value.as_str().filter(|text| text.starts_with(SOURCE_TEXT)) {
        *value = json!(format!("{SOURCE_TEXT}{}", json!({"literal":text})));
    } else if value.get("$source").is_some() {
        *value = json!({"$source":"literal","value":value.take()});
    } else {
        match value {
            Value::Object(items) => {
                for (_, item) in items.iter_mut().filter(|(key, _)| !factual_field(key)) {
                    seal_reset_evidence(item);
                }
            }
            Value::Array(items) => items.iter_mut().for_each(seal_reset_evidence),
            _ => {}
        }
    }
}

pub(super) fn begin_snapshot(memo: &mut BTreeMap<String, Value>) {
    // Permission compilation checks the current backend assets as well as the
    // pinned sources. Reuse duplicate selections only within one store load.
    memo.retain(|key, _| !key.starts_with(SNAPSHOT_PERMISSIONS));
}

/// Only an actual codec task marker selects runtime reconstruction facts.
/// User strings and literal escapes never become runtime references.
pub(super) fn task_descriptor(value: &Value) -> Result<Option<Value>> {
    let Some(encoded) = value.as_str().and_then(|s| s.strip_prefix(SOURCE_TEXT)) else {
        return Ok(None);
    };
    let value: Value = serde_json::from_str(encoded).map_err(storage)?;
    Ok((value["$source"] == "task").then_some(value))
}

pub(super) fn is_encoded_text(text: &str) -> bool {
    text.starts_with(SOURCE_TEXT)
}

pub(super) fn encode_workflow_input_intent(
    catalog: &ConfigurationCatalogSnapshot,
    record: &ConfigurationRecord,
) -> Result<Value> {
    require(
        record.r#type == "workflow_intent"
            && record.data["method"] == "conversation.send"
            && record.data["configured"] == true,
        "仅正式输入意图可使用显式任务源",
    )?;
    let input = record.data["command"]["payload"]["input"]
        .as_str()
        .ok_or_else(|| err("storage", "原正式输入正文缺失"))?;
    let task: Value = serde_json::from_str(input).map_err(storage)?;
    require(
        task["source"]["execution_id"] == record.definition_id
            && task["source"]["workflow_instance_id"].is_string()
            && task["source"]["plan_revision_id"].is_string()
            && task["agent"]["id"].is_string()
            && task["inputs"].is_object()
            && task["input_sources"].is_object(),
        "原输入缺少实际执行、计划或 Agent 来源",
    )?;
    let descriptor = json!({"$source":"task","task_digest":configuration_hash(&task),"renderer_version":task["renderer_version"],"source":task["source"],"inputs":task["inputs"],"input_sources":task["input_sources"],"agent_ref":task["agent"]["id"],"supplemental_input":task["supplemental_input"]});
    let mut row = record.clone();
    row.data["command"]["payload"]
        .as_object_mut()
        .unwrap()
        .remove("input");
    row = source_store::pack_record(&catalog.state, &row)?;
    row.data["command"]["payload"]["input"] = json!(format!("{SOURCE_TEXT}{descriptor}"));
    row.content_hash = content_digest(&row.refs, &row.data);
    Ok(row.to_storage())
}

pub(super) fn encode_task(
    catalog: &ConfigurationCatalogSnapshot,
    task: &ConfiguredAgentTask,
) -> Result<(Value, String)> {
    task.validate()?;
    require(
        task.task["source"]["execution_id"] == task.source["execution_id"]
            && task.task["agent"]["id"] == task.agent_revision_id,
        "显式任务源与实际 Agent 或执行不符",
    )?;
    let descriptor = json!({"$source":"task","task_digest":task.digest,"renderer_version":task.renderer_version,"source":task.task["source"],"inputs":task.task["inputs"],"input_sources":task.task["input_sources"],"agent_ref":task.agent_revision_id,"supplemental_input":task.task["supplemental_input"]});
    let encoded = format!("{SOURCE_TEXT}{descriptor}");
    let mut metadata = json!(task);
    metadata.as_object_mut().unwrap().remove("task");
    metadata.as_object_mut().unwrap().remove("rendered_input");
    let mut metadata = pack(&catalog.state, &metadata)?;
    metadata["task"] = descriptor;
    metadata["rendered_input"] = json!(encoded);
    Ok((metadata, encoded))
}

pub(super) fn factual_field(key: &str) -> bool {
    [
        "inputs",
        "outputs",
        "arguments",
        "structured_content",
        "content",
        "value",
        "error",
        "input_sources",
    ]
    .contains(&key)
}

pub(super) fn pack(state: &ProjectState, value: &Value) -> Result<Value> {
    if let Value::String(text) = value {
        if text.starts_with(SOURCE_TEXT) {
            return Ok(json!(format!("{SOURCE_TEXT}{}", json!({"literal":text}))));
        }
        if let Ok(parsed) = serde_json::from_str::<Value>(text) {
            let rendered = parsed.to_string();
            if rendered == *text {
                let encoded = pack(state, &parsed)?;
                if encoded != parsed && restore(state, &encoded)? == parsed {
                    return Ok(json!(format!("{SOURCE_TEXT}{}", encoded)));
                }
            }
        }
        return Ok(value.clone());
    }
    if value.is_object() {
        if let Some(encoded) = pack_reference(state, value)? {
            return Ok(encoded);
        }
        let mut object = serde_json::Map::new();
        for (key, item) in value.as_object().unwrap() {
            object.insert(
                key.clone(),
                if factual_field(key) {
                    item.clone()
                } else {
                    pack(state, item)?
                },
            );
        }
        return Ok(Value::Object(object));
    }
    if let Value::Array(items) = value {
        return items
            .iter()
            .map(|v| pack(state, v))
            .collect::<Result<Vec<_>>>()
            .map(Value::Array);
    }
    Ok(value.clone())
}

fn pack_reference(state: &ProjectState, value: &Value) -> Result<Option<Value>> {
    if value.get("$source").is_some() {
        return Ok(Some(json!({"$source":"literal","value":value})));
    }
    if value.get("identity").is_some()
        && value.get("revision").is_some()
        && value.get("type").is_some()
        && let Ok(source) = serde_json::from_value::<SourceDefinition>(value.clone())
    {
        let reference = source_reference(&source.identity, source.revision)?;
        if state
            .configuration(&reference)
            .is_ok_and(|r| r.source() == source)
        {
            return Ok(Some(json!({"$source":"source_definition","ref":reference})));
        }
    }
    // Step shape is recognized structurally — a step-source fingerprint plus a live
    // workflow instance — never by a renderer string. Restore-equality remains the
    // correctness proof, so a forged shape simply fails to compress.
    if value["source"]["workflow_instance_id"].is_string()
        && value["inputs"].is_object()
        && value["input_sources"].is_object()
        && value["agent"]["id"].is_string()
        && value["source"]["workflow_instance_id"]
            .as_str()
            .is_some_and(|id| {
                state
                    .configuration(id)
                    .is_ok_and(|r| r.r#type == "workflow_instance")
            })
    {
        let selection = json!({"$source":"task","task_digest":configuration_hash(value),"renderer_version":value["renderer_version"],"source":value["source"],"inputs":value["inputs"],"input_sources":value["input_sources"],
                "agent_ref":value["agent"]["id"],"supplemental_input":value["supplemental_input"]});
        if restore(state, &selection).is_ok_and(|restored| restored == *value) {
            return Ok(Some(selection));
        }
        return Ok(Some(value.clone()));
    }
    if value.get("installation").is_some()
        && value.get("configuration_digest").is_some()
        && value["agent_configuration"].is_object()
    {
        return Ok(Some(
            json!({"$source":"runtime_binding","installation":value["installation"],"adapter_version":value["adapter_version"],
                "agent_configuration":pack(state,&value["agent_configuration"])?,"permissions":pack(state,&value["permissions"])?,
                "work_type":value["work_type"],"credential_ref":value["credential_ref"]}),
        ));
    }
    if value.get("agent_revision_id").is_some()
        && value.get("composition_hash").is_some()
        && value.get("model_revision_id").is_some()
    {
        let reference = json!({"$source":"agent_execution","agent_ref":value["agent_revision_id"],"instance_ref":value["agent_instance_id"],
            "integration_lock":pack(state,&value["integration_lock"])?,"context_protocol":value["context_protocol"]});
        if restore(state, &reference).is_ok_and(|restored| restored == *value) {
            return Ok(Some(reference));
        }
    }
    if value["binding_lock"].is_object()
        && value.get("enforcement").is_some()
        && value.get("scope").is_some()
    {
        let lock: VersionedPermissionLock =
            serde_json::from_value(value["binding_lock"].clone()).map_err(storage)?;
        return Ok(Some(
            json!({"$source":"execution_permissions","harness_choice":devdesk_core::frozen_views::permission_choice(&lock.harness),"sandbox_choice":devdesk_core::frozen_views::permission_choice(&lock.sandbox),"scope":value["scope"],
                "asset_digests":value["enforcement"]["asset_digests"]}),
        ));
    }
    if value.get("files").is_some()
        && value.get("requires_tools").is_some()
        && value.get("body").is_some()
        && let Some(package) = state
            .governance
            .iter()
            .find(|r| r.r#type == "skill_package" && r.data == *value)
    {
        return Ok(Some(json!({"$source":"skill_package","ref":package.id})));
    }
    if value.get("workflow_revision_id").is_some() && value.get("specification_view").is_some() {
        let plan: ConfiguredWorkflowPlan =
            serde_json::from_value(value.clone()).map_err(storage)?;
        if plan.document_override {
            return Ok(None);
        }
        let mut bindings = BTreeMap::new();
        let mut permissions = BTreeMap::new();
        let mut connections = BTreeMap::new();
        for (agent, lock) in &plan.integration_locks {
            let composition = state.resolve_agent(agent)?;
            bindings.insert(composition.role_ref.unwrap(), agent.clone());
            for tool in &lock.tools {
                connections.insert(tool.revision_id.clone(), tool.binding_ref.clone());
            }
        }
        for (key, lock) in &plan.permission_locks {
            permissions.insert(key.clone(),json!({"harness":devdesk_core::frozen_views::permission_choice(&lock.harness),"sandbox":devdesk_core::frozen_views::permission_choice(&lock.sandbox)}));
        }
        for (tool, bound) in &plan.tool_bindings {
            connections.insert(tool.clone(), bound.binding_ref.clone());
        }
        // The consumer owns this execution selection. A store may contain multiple
        // projects; the first catalog entry is unrelated to this particular plan.
        let project_id = plan
            .work_configuration_ref
            .as_deref()
            .and_then(|id| state.configuration(id).ok())
            .and_then(|r| r.scope.project_id())
            .or_else(|| {
                state
                    .governance
                    .iter()
                    .find(|r| r.r#type == "workflow_plan_revision" && r.data["plan"] == *value)
                    .and_then(|r| r.scope.project_id())
            })
            .or_else(|| {
                state
                    .configuration(&plan.workflow_revision_id)
                    .ok()
                    .and_then(|r| r.scope.project_id())
            })
            .or_else(|| (state.projects.len() == 1).then(|| state.projects[0].id.as_str()));
        let runtime_tools: Vec<_> = plan
            .definitions
            .values()
            .filter(|row| {
                !plan.role_runtime_bindings.is_empty()
                    && row.r#type == "tool"
                    && row.data["implementation"] == "harness.native"
            })
            .map(|row| &row.id)
            .collect();
        return Ok(Some(
            json!({"$source":"workflow_plan","role_runtime_bindings":plan.role_runtime_bindings,"runtime_tools":runtime_tools,"workflow_ref":plan.workflow_revision_id,"standard_ref":plan.standard_ref,"work_configuration_ref":plan.work_configuration_ref,"role_agent_bindings":bindings,
                "harness_permission_ref":plan.harness_permission_ref,"execution_selection":plan.execution_selection,"base_workflow_ref":plan.base_workflow_ref,"permission_bindings":permissions,"integration_bindings":connections,
                "sandbox_ref":plan.permission_locks.values().next().map(|lock|&lock.sandbox.binding.target.revision_id),"project_id":project_id}),
        ));
    }
    // Copies embedded in receipts/tasks are regenerated from their owning source.
    if value.get("definition_id").is_some()
        && value.get("content_hash").is_some()
        && let Some(id) = value["id"].as_str()
        && state
            .configuration(id)
            .is_ok_and(|r| source_store::is_source(r) && json!(r) == *value)
    {
        return Ok(Some(json!({"$source":"source","ref":id})));
    }
    if value.get("binding_revision_id").is_some()
        && value.get("profile_hash").is_some()
        && value.get("profile").is_some()
    {
        let bound: BoundPermission = serde_json::from_value(value.clone()).map_err(storage)?;
        return Ok(Some(
            json!({"$source":"bound_permission","choice":devdesk_core::frozen_views::permission_choice(&bound)}),
        ));
    }
    if value.get("integration_hash").is_some()
        && value.get("binding_ref").is_some()
        && value.get("definition").is_some()
    {
        let reference = json!({"$source":"bound_tool","tool_ref":value["revision_id"],"binding_ref":value["binding_ref"]});
        if restore(state, &reference).is_ok_and(|expected| expected == *value) {
            return Ok(Some(reference));
        }
    }
    Ok(None)
}

pub(super) fn restore(state: &ProjectState, value: &Value) -> Result<Value> {
    restore_with(state, value, &mut BTreeMap::new())
}
pub(super) fn restore_with(
    state: &ProjectState,
    value: &Value,
    memo: &mut BTreeMap<String, Value>,
) -> Result<Value> {
    restore_value(state, value, memo, None)
}

fn restore_value(
    state: &ProjectState,
    value: &Value,
    memo: &mut BTreeMap<String, Value>,
    index: Option<&ResetSources<'_>>,
) -> Result<Value> {
    if let Value::String(text) = value
        && let Some(encoded) = text.strip_prefix(SOURCE_TEXT)
    {
        let encoded: Value = serde_json::from_str(encoded).map_err(storage)?;
        if let Some(literal) = encoded["literal"].as_str() {
            return Ok(json!(literal));
        }
        return Ok(json!(
            restore_value(state, &encoded, memo, index)?.to_string()
        ));
    }
    if value["$source"].is_string() {
        return restore_reference(state, value, memo, index);
    }
    match value {
        Value::Object(items) => {
            let mut object = items
                .iter()
                .map(|(k, v)| {
                    Ok((
                        k.clone(),
                        if factual_field(k) {
                            v.clone()
                        } else {
                            restore_value(state, v, memo, index)?
                        },
                    ))
                })
                .collect::<Result<serde_json::Map<_, _>>>()?;
            if object.contains_key("epoch")
                && object.contains_key("harness_permission_ref")
                && object.contains_key("policy")
            {
                object.insert(
                    "policy_digest".into(),
                    json!(configuration_hash(
                        &serde_json::from_value::<WorkflowControlPolicy>(object["policy"].clone())
                            .map_err(storage)?
                    )),
                );
            }
            Ok(Value::Object(object))
        }
        Value::Array(items) => items
            .iter()
            .map(|v| restore_value(state, v, memo, index))
            .collect::<Result<Vec<_>>>()
            .map(Value::Array),
        _ => Ok(value.clone()),
    }
}

// Keep the large typed reconstruction frame off the generic JSON recursion path.
fn restore_reference(
    state: &ProjectState,
    value: &Value,
    memo: &mut BTreeMap<String, Value>,
    index: Option<&ResetSources<'_>>,
) -> Result<Value> {
    let _span = performance::Span::new("source.restore_reference");
    let lookup = |reference: &str| match index {
        Some(index) => index
            .records
            .get(reference)
            .copied()
            .ok_or_else(|| err("not_found", format!("配置不存在: {reference}"))),
        None => state.configuration(reference),
    };
    match value["$source"].as_str() {
        Some("tool_definition") => {
            let reference = value["ref"]
                .as_str()
                .ok_or_else(|| err("storage", "工具定义缺少确切源引用"))?;
            let source = lookup(reference)?;
            require(source.r#type == "tool", "工具定义引用类型无效")?;
            source
                .decode::<ToolDefinition>()
                .map(|definition| json!(definition))
        }
        Some("context_tool") => {
            let reference = value["ref"]
                .as_str()
                .ok_or_else(|| err("storage", "上下文工具缺少源引用"))?;
            let name = value["name"]
                .as_str()
                .ok_or_else(|| err("storage", "上下文工具缺少调用身份"))?;
            devdesk_core::context_tool_definition(state, reference, name, value["unbound"] == true)
                .map(|d| json!(d))
        }
        Some("literal") => Ok(value["value"].clone()),
        Some("source_definition") => {
            Ok(json!(lookup(value["ref"].as_str().unwrap_or(""))?.source()))
        }
        Some("task") => {
            // A delivered task is an immutable execution fact, including its actual
            // protocol contract. Re-rendering it with today's kernel rewrites history.
            // The user-message ledger already retains the exact body; authenticate
            // it against its sealed task record rather than comparing renderer labels.
            let cache = format!("delivered-task:{value}");
            if let Some(task) = memo.get(&cache) {
                return Ok(task.clone());
            }
            for event in &state.conversation_events {
                if event.kind != ConversationEventKind::User {
                    continue;
                }
                let record = match index {
                    Some(index) => index.tasks.get(event.turn_id.as_str()).copied(),
                    None => state.governance.iter().find(|r| {
                        matches!(
                            r.r#type.as_str(),
                            "configured_execution_task" | "archived_configured_execution_task"
                        ) && r.definition_id == event.turn_id
                    }),
                };
                let Some(record) = record else {
                    continue;
                };
                if value["task_digest"].is_string() && value["task_digest"] != record.data["digest"]
                {
                    continue;
                }
                let Ok(task) = serde_json::from_str::<Value>(&event.content) else {
                    continue;
                };
                if task["source"] == value["source"]
                    && task["inputs"] == value["inputs"]
                    && task["input_sources"] == value["input_sources"]
                    && task["agent"]["id"] == value["agent_ref"]
                    && task["supplemental_input"] == value["supplemental_input"]
                    && json!(configuration_hash(&task)) == record.data["digest"]
                {
                    memo.insert(cache, task.clone());
                    return Ok(task);
                }
            }
            let source = &value["source"];
            let plan_record = lookup(source["plan_revision_id"].as_str().unwrap_or(""))?;
            let plan = restore_value(state, &plan_record.data["plan"], memo, index)?;
            devdesk_core::frozen_views::restore_task(state, value, plan)
        }
        Some("runtime_binding") => {
            let configuration: AgentExecutionConfiguration = serde_json::from_value(restore_value(
                state,
                &value["agent_configuration"],
                memo,
                index,
            )?)
            .map_err(storage)?;
            let model: ModelDefinition = lookup(&configuration.model_revision_id)?.decode()?;
            let harness_record = lookup(&configuration.harness_revision_id)?.clone();
            let connection = state.resolve_model_connection(&model, &harness_record)?;
            let profile_digest = connection
                .as_ref()
                .map(|connection| {
                    let definition: HarnessDefinition = harness_record.decode()?;
                    let provider = HarnessProvider::from_name(&definition.provider)
                        .ok_or_else(|| err("invalid_configuration", "冻结 Harness 不受支持"))?;
                    model_providers::bound_profile_digest(
                        provider,
                        connection,
                        &model.model,
                        value["credential_ref"].as_str(),
                    )
                })
                .transpose()?;
            let permissions: Option<ExecutionPermissions> =
                serde_json::from_value(restore_value(state, &value["permissions"], memo, index)?)
                    .map_err(storage)?;
            let writable = permissions
                .as_ref()
                .map(|p| p.scope.writable_paths.clone())
                .unwrap_or_default();
            let readonly = permissions
                .as_ref()
                .map(|p| p.scope.read_only_paths.clone())
                .unwrap_or_default();
            let policy = if writable.is_empty() {
                ToolPolicy::ReadOnly
            } else if writable == ["."] {
                ToolPolicy::WorkspaceWrite
            } else {
                ToolPolicy::ScopedWrite
            };
            let mut binding = RuntimeBinding {
                model_connection: connection,
                model_profile_digest: profile_digest,
                agent_configuration: Some(configuration),
                permissions,
                installation: serde_json::from_value(value["installation"].clone())
                    .map_err(storage)?,
                adapter_version: value["adapter_version"].as_str().unwrap_or("").into(),
                model: model.model,
                model_parameters: Default::default(),
                tool_policy: policy,
                writable_paths: writable,
                read_only_paths: readonly,
                work_type: serde_json::from_value(value["work_type"].clone()).map_err(storage)?,
                configuration_digest: String::new(),
                credential_ref: value["credential_ref"].as_str().map(str::to_owned),
            };
            let agent = state
                .definitions
                .iter()
                .find(|a| {
                    a.id == binding
                        .agent_configuration
                        .as_ref()
                        .unwrap()
                        .agent_revision_id
                })
                .ok_or_else(|| err("storage", "Agent 源视图缺失"))?;
            binding.configuration_digest = runtime_digest(agent, &binding)?;
            Ok(json!(binding))
        }
        Some("agent_execution") => {
            let reference = value["agent_ref"].as_str().unwrap_or("");
            let agent = state.resolve_agent(reference)?;
            let model: ModelDefinition = lookup(&agent.model_ref)?.decode()?;
            let provider =
                state.model_provider_for_harness(lookup(&agent.harness_ref)?, &model.provider)?;
            let lock = restore_value(state, &value["integration_lock"], memo, index)?;
            Ok(json!(AgentExecutionConfiguration {
                context_protocol: value["context_protocol"].as_str().map(str::to_owned),
                agent_instance_id: value["instance_ref"].as_str().unwrap_or("").into(),
                agent_revision_id: reference.into(),
                composition_hash: lookup(reference)?.content_hash.clone(),
                model_revision_id: agent.model_ref,
                harness_revision_id: agent.harness_ref,
                model_provider: provider.id,
                model_parameters: model.parameters,
                tool_revisions: agent.tools,
                integration_lock: serde_json::from_value(lock).map_err(storage)?
            }))
        }
        Some("execution_permissions") => {
            let key = format!("{SNAPSHOT_PERMISSIONS}{value}");
            if let Some(compiled) = memo.get(&key) {
                performance::record("source.restore_permissions.hit", 0.0);
                return Ok(compiled.clone());
            }
            let _span = performance::Span::new("source.restore_permissions.compile");
            let lock = VersionedPermissionLock {
                harness: devdesk_core::frozen_views::restore_permission_choice(
                    state,
                    &value["harness_choice"],
                )?,
                sandbox: devdesk_core::frozen_views::restore_permission_choice(
                    state,
                    &value["sandbox_choice"],
                )?,
            };
            let scope = serde_json::from_value(value["scope"].clone()).map_err(storage)?;
            let compiled = json!(permission_profiles::restore_permission_profiles(
                state,
                &lock,
                scope,
                value.get("asset_digests"),
            )?);
            // Share the existing memo's entry bound and skip oversized grants.
            if memo.len() < 128 && key.len() + compiled.to_string().len() <= 64 * 1024 {
                memo.insert(key, compiled.clone());
            }
            Ok(compiled)
        }
        Some("skill_package") => Ok(lookup(value["ref"].as_str().unwrap_or(""))?.data.clone()),
        Some("source") => Ok(json!(lookup(value["ref"].as_str().unwrap_or(""))?)),
        Some("bound_permission") => Ok(json!(
            devdesk_core::frozen_views::restore_permission_choice(state, &value["choice"])?
        )),
        Some("bound_tool") => {
            let tool = lookup(value["tool_ref"].as_str().unwrap_or(""))?;
            let binding = lookup(value["binding_ref"].as_str().unwrap_or(""))?;
            let definition: ExternalTool = tool.decode()?;
            let integration = lookup(&definition.integration_ref)?;
            Ok(json!(BoundTool {
                revision_id: tool.id.clone(),
                content_hash: tool.content_hash.clone(),
                definition,
                integration: integration.decode()?,
                integration_hash: integration.content_hash.clone(),
                binding_ref: binding.id.clone(),
                binding: binding.decode()?,
                binding_hash: binding.content_hash.clone()
            }))
        }
        Some("workflow_plan") => devdesk_core::frozen_views::restore_plan(state, value, memo),
        Some(_) => Err(err("storage", "未知源视图类型")),
        None => Err(err("storage", "源视图标记缺失")),
    }
}

pub fn runtime_digest(agent: &Definition, b: &RuntimeBinding) -> Result<String> {
    let mut value = json!({"installation":b.installation,"adapter":b.adapter_version,"agent":agent,"agent_configuration":b.agent_configuration,
        "model":b.model,"model_connection":b.model_connection,"model_profile_digest":b.model_profile_digest,"policy":b.tool_policy,"writable_paths":b.writable_paths,"read_only_paths":b.read_only_paths,"work_type":b.work_type,
        "sandbox":"docker-worker/v1","credential_ref":b.credential_ref,"permissions":b.permissions});
    if !b.model_parameters.is_empty() {
        value["model_parameters"] = json!(b.model_parameters);
    }
    configuration_digest(&value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_permissions_share_compilation_only_within_the_same_snapshot() {
        let mut state = ProjectState::default();
        seed_factory_configuration(&mut state);
        let defaults = devdesk_core::current_template_defaults(&state).unwrap();
        let selection = ExecutionPermissionSelection {
            sandbox_ref: defaults["sandbox_ref"].as_str().unwrap().into(),
            harness: PermissionSelection::Profile {
                permission_revision_id: "builtin-permission-harness-full-access:2".into(),
            },
            sandbox: PermissionSelection::Profile {
                permission_revision_id: "builtin-permission-sandbox-full-access:2".into(),
            },
        };
        let lock = resolve_permission_lock(
            &state,
            defaults["harness_ref"].as_str().unwrap(),
            &selection,
        )
        .unwrap();
        let compile = |scope| {
            json!(
                permission_profiles::compile_permission_profiles(&state, &lock, Some(scope))
                    .unwrap()
            )
        };
        let scope = ExecutionScope {
            work_type: WorkType::Discussion,
            writable_paths: vec![],
            read_only_paths: vec![],
        };
        let expected = compile(scope.clone());
        let encoded = pack(&state, &expected).unwrap();
        let mut other_scope = scope;
        other_scope.work_type = WorkType::Workflow;
        other_scope.writable_paths = vec!["outputs".into()];
        let other = compile(other_scope);
        let other_encoded = pack(&state, &other).unwrap();
        let trace = performance::Trace::start();
        let mut memo = BTreeMap::new();
        for _ in 0..10 {
            assert_eq!(restore_with(&state, &encoded, &mut memo).unwrap(), expected);
        }
        assert_eq!(
            restore_with(&state, &other_encoded, &mut memo).unwrap(),
            other
        );
        assert_ne!(other["scope"], expected["scope"]);
        begin_snapshot(&mut memo);
        assert_eq!(restore_with(&state, &encoded, &mut memo).unwrap(), expected);
        let measurement = trace.finish();
        assert_eq!(
            measurement["spans"]["source.restore_permissions.compile"]["calls"],
            3
        );
        assert_eq!(
            measurement["spans"]["source.restore_permissions.hit"]["calls"],
            9
        );
    }
    #[test]
    fn delivered_task_contract_is_restored_from_authenticated_history_not_current_renderer() {
        let mut state = ProjectState::default();
        let task = json!({"renderer_version":"independent-renderer-label","source":{"workflow_instance_id":"historical-instance","execution_id":"execution"},"inputs":{},"input_sources":{},"agent":{"id":"agent:1"},"supplemental_input":null,"output_contract":{"historical":"exact protocol sent to worker"}});
        let digest = configuration_hash(&task);
        state.governance.push(ConfigurationRecord {
            id: "task-record".into(),
            r#type: "configured_execution_task".into(),
            definition_id: "turn".into(),
            scope: Scope::global(),
            name: "Historical task".into(),
            version: 1,
            supersedes: None,
            content_hash: String::new(),
            refs: References::new(),
            data: json!({"digest":digest}),
            immutable: true,
            revision: 1,
            created_at: 1,
        });
        state.conversation_events.push(ConversationEvent {
            id: "event".into(),
            session_id: "session".into(),
            turn_id: "turn".into(),
            sequence: 1,
            deduplication_key: "input".into(),
            kind: ConversationEventKind::User,
            content: task.to_string(),
            artifact_id: None,
            time: 1,
            mode: MessageMode::Full,
            provider_item: None,
        });
        let legacy = json!({"$source":"task","source":task["source"],"inputs":{},"input_sources":{},"agent_ref":"agent:1","supplemental_input":null});
        // No current plan/renderer exists for this historical task.
        assert_eq!(restore(&state, &legacy).unwrap(), task);
        let mut sealed = legacy;
        sealed["task_digest"] = json!(digest);
        assert_eq!(restore(&state, &sealed).unwrap(), task);
        state.conversation_events[0].content = task
            .to_string()
            .replace("exact protocol", "forged protocol");
        assert!(restore(&state, &sealed).is_err());
    }
    #[test]
    fn source_records_are_references_but_forged_and_factual_values_are_preserved() {
        let mut state = ProjectState::default();
        seed_factory_configuration(&mut state);
        let record = state
            .governance
            .iter()
            .find(|r| r.r#type == "model")
            .unwrap();
        let original = json!(record);
        let packed = pack(&state, &original).unwrap();
        assert_eq!(packed["$source"], "source");
        assert_eq!(restore(&state, &packed).unwrap(), original);
        let mut forged = original.clone();
        forged["data"]["model"] = json!("untrusted");
        assert_eq!(pack(&state, &forged).unwrap(), forged);
        let actual = json!({"arguments":{"$source":"source","ref":record.id},"inputs":{"nested":forged},"outputs":{"$source":"unrecognized-user-value"}});
        assert_eq!(
            restore(&state, &pack(&state, &actual).unwrap()).unwrap(),
            actual
        );
    }
    #[test]
    fn nested_material_metadata_round_trips_on_the_normal_worker_stack() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let state = ProjectState::default();
                let mut value = json!({"leaf":"actual metadata"});
                for _ in 0..48 {
                    value = json!({"metadata":[value]});
                }
                let original = json!({"record":value.to_string()});
                assert_eq!(
                    restore(&state, &pack(&state, &original).unwrap()).unwrap(),
                    original
                );
            })
            .unwrap()
            .join()
            .unwrap();
    }
    #[test]
    fn user_objects_cannot_be_confused_with_storage_references() {
        let state = ProjectState::default();
        for original in [
            json!({"$source":"source","ref":"user-data:1"}),
            json!({"metadata":{"$source":"custom-format","value":[1,2]}}),
        ] {
            let packed = pack(&state, &original).unwrap();
            assert_eq!(restore(&state, &packed).unwrap(), original);
        }
    }
    #[test]
    fn literal_reserved_text_is_escaped_without_changing_user_input() {
        let state = ProjectState::default();
        let original = json!(format!("{SOURCE_TEXT}{{\"$source\":\"user-text\"}}"));
        assert_eq!(
            restore(&state, &pack(&state, &original).unwrap()).unwrap(),
            original
        );
    }
}
