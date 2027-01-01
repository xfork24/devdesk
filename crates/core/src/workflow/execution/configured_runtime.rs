//! Durable execution of configuration-owned steps using the existing native ports.
use crate::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const LEGACY_AGENT_TASK_RENDERER: &str = "agent-task/v6";
// Only for replay of tasks already sealed by the v6 renderer.
const LEGACY_JSON_ENVELOPE_FORMAT_RULE: &str = "STRICT OUTPUT FORMAT: Your final reply MUST be exactly one valid JSON object starting with '{' and ending with '}', with NO prose before or after it and NO markdown code fences (do not wrap in ```json). Put every required deliverable body as a properly escaped JSON string inside `outputs.<port>` (for example {\"status\":\"completed\",\"summary\":\"...\",\"outputs\":{\"result\":\"...\"}}); never place the deliverable outside JSON or write placeholders like 'see above'. Verify valid JSON syntax before sending.";
const JSON_ENVELOPE_FORMAT_RULE: &str = "STRICT OUTPUT FORMAT: Return exactly one valid JSON object with no surrounding prose or Markdown fences. Put each required deliverable directly in `outputs.<port>` using its frozen schema in `output_contract.properties.outputs.properties`. When that schema requires an object or array, submit that JSON value directly without encoding it as a string. When the schema requires a string, put the text in a JSON string with proper escaping. Include the actual deliverables and verify valid JSON syntax before sending.";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfiguredWorkflowInstance {
    pub active_plan_revision_id: Id,
    pub control_version: u64,
    pub schema_version: u64,
    pub owner_id: Id,
    pub workflow_ref: Id,
    pub project_id: Id,
    /// Frozen: every version of a run that keeps its plan shares it.
    pub plan: Arc<ConfiguredWorkflowPlan>,
    pub role_agent_bindings: BTreeMap<Id, Id>,
    pub inputs: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub input_origins: BTreeMap<String, WorkflowInputOrigin>,
    /// Original user request, frozen independently of typed Workflow input ports.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub user_request: Value,
    /// Remains enabled even if a later, human-approved plan removes a checkpoint.
    #[serde(default)]
    pub human_governance: bool,
    pub steps: Vec<StepExecution>,
    pub status: StepExecutionStatus,
    pub paused: bool,
    #[serde(default)]
    pub parent_execution_id: Option<Id>,
    pub root_instance_id: Id,
    #[serde(default)]
    pub cancel_requested: bool,
    /// Present only on the root of a run a person submitted as silent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_grant: Option<ApprovalGrant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowInputOrigin {
    pub output_id: Id,
    pub owner_id: Id,
    pub pointer: String,
}

impl ConfiguredWorkflowInstance {
    pub fn input_origin(&self, source: &PortSource) -> Option<WorkflowInputOrigin> {
        if source.step == "$input" {
            let mut origin = self.input_origins.get(&source.port)?.clone();
            origin.pointer.push_str(&source.pointer);
            return Some(origin);
        }
        let output_id = self
            .steps
            .iter()
            .find(|step| step.step == source.step)?
            .outputs
            .get(&source.port)?
            .clone();
        Some(WorkflowInputOrigin {
            output_id,
            owner_id: self.owner_id.clone(),
            pointer: source.pointer.clone(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct ConfiguredToolRequest {
    pub authority: crate::tool_calls::WorkflowToolAuthority,
    pub provenance: crate::tool_calls::WorkflowToolProvenance,
    pub execution_id: Id,
    pub owner_id: Id,
    pub project_id: Id,
    pub tool: BoundTool,
    pub permissions: VersionedPermissionLock,
    pub arguments: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfiguredAgentRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_runtime_binding: Option<AgentRuntimeBinding>,
    pub integration_lock: IntegrationLock,
    pub access: StepAccess,
    pub permissions: VersionedPermissionLock,
}

pub(crate) fn checkpoint_workspace(execution: &StepExecution, value: &Value) -> Value {
    execution
        .rework_workspace
        .as_ref()
        .filter(|checkpoint| {
            ["workspace_id", "owner_id", "revision"].iter().all(|key| {
                value.get(key).is_some() && value.get(key) == checkpoint.previous_workspace.get(key)
            })
        })
        .map(|checkpoint| checkpoint.workspace.clone())
        .unwrap_or_else(|| value.clone())
}

pub(crate) fn frozen_tool_arguments(
    facts: &WorkflowFacts,
    bindings: &BTreeMap<String, InputBinding>,
    execution: &StepExecution,
) -> Result<Value> {
    let arguments = bindings
        .iter()
        .map(|(name, binding)| {
            let value = match binding {
                InputBinding::Constant { value } => value.clone(),
                InputBinding::Material { material_ref } => facts
                    .values
                    .get(&("$material".into(), material_ref.clone()))
                    .cloned()
                    .ok_or_else(|| err("missing_material", "工具材料不存在"))?,
                InputBinding::Source { source } => facts
                    .value(source)
                    .cloned()
                    .ok_or_else(|| err("input_unavailable", "工具参数来源不存在"))?,
            };
            Ok((
                name.clone(),
                if name == "workspace" {
                    checkpoint_workspace(execution, &value)
                } else {
                    value
                },
            ))
        })
        .collect::<Result<serde_json::Map<String, Value>>>()?;
    Ok(Value::Object(arguments))
}

pub(crate) fn material_inputs(
    step: &StepDefinition,
    facts: &WorkflowFacts,
) -> Result<BTreeMap<String, Value>> {
    step.inputs
        .iter()
        .map(|(name, binding)| {
            let value = match binding {
                InputBinding::Constant { value } => value.clone(),
                InputBinding::Material { material_ref } => facts
                    .values
                    .get(&("$material".into(), material_ref.clone()))
                    .cloned()
                    .ok_or_else(|| err("missing_material", "材料不存在"))?,
                InputBinding::Source { source } => facts
                    .value(source)
                    .cloned()
                    .ok_or_else(|| err("input_unavailable", format!("输入 {name} 尚未就绪")))?,
            };
            Ok((name.clone(), value))
        })
        .collect()
}

pub(crate) fn can_manually_retry_unpaged_input(execution: &StepExecution) -> bool {
    execution.status == StepExecutionStatus::Failed
        && execution.session_id.is_none()
        && execution.turn_id.is_none()
        && execution.tool_call_id.is_none()
        && execution.outputs.is_empty()
        && execution.failure.as_ref().is_some_and(|failure| {
            failure.code == "blocked"
                && failure.effect == ExecutionFailureEffect::NotApplied
                && failure.message == "大产物需要当前步骤授权的 workflow.outputs.read 完整读取能力"
        })
}

/// Handles are deterministic across restarts. The token is only a selector:
/// resolution rebuilds this map from the current execution, never a project-wide lookup.
pub(crate) fn material_choices(
    instance: &ConfiguredWorkflowInstance,
    step: &StepDefinition,
    execution: &StepExecution,
) -> BTreeMap<String, Value> {
    let mut choices = BTreeMap::new();
    let scope = configuration_hash(&(
        &instance.project_id,
        &execution.id,
        &execution.input_digest,
        &execution.contract_digest,
    ));
    for (key, value) in &execution.inputs {
        if step.inputs.contains_key(key)
            && !(step.access.workspace_input_internal
                && step.access.workspace_input.as_ref() == Some(key))
        {
            collect_choices(&instance.project_id, &scope, value, &mut choices);
        }
    }
    collect_choices(
        &instance.project_id,
        &scope,
        &instance.user_request,
        &mut choices,
    );
    choices
}

fn collect_choices(project: &str, scope: &str, value: &Value, out: &mut BTreeMap<String, Value>) {
    match value {
        Value::Object(obj) => {
            if value["kind"] == "holdout"
                || value["kind"] == "discussion"
                || value["purpose"]
                    .as_str()
                    .is_some_and(|p| p.starts_with("holdout:") || p.starts_with("discussion:"))
            {
                return;
            }
            if obj.contains_key("material_id")
                && let Ok(pin) = serde_json::from_value::<MaterialRef>(value.clone())
                && pin.project_id == project
            {
                let token = configuration_hash(&(scope, &pin));
                out.insert(format!("m_{}", &token[..20]), value.clone());
                return;
            }
            for child in obj.values() {
                collect_choices(project, scope, child, out);
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_choices(project, scope, child, out);
            }
        }
        _ => {}
    }
}

#[test]
fn public_pins_follow_execution_scope_not_names_or_nested_holdouts() {
    let mut pins = BTreeMap::new();
    let pin = json!({"project_id":"p","material_id":"a","sha256":"a".repeat(64),"name":"x.png",
        "media_type":"image/png","size":7,"purpose":"reference","revision":1});
    let mut second = pin.clone();
    second["material_id"] = json!("b");
    let input = json!({"delegation":{"samples":[pin,second,pin]},"private":{"kind":"holdout","material":pin}});
    collect_choices("p", "one", &input, &mut pins);
    assert_eq!(pins.len(), 2);
    let mut next = BTreeMap::new();
    collect_choices("other", "one", &input, &mut next);
    collect_choices("p", "one", &input["private"], &mut next);
    assert!(next.is_empty());
    collect_choices("p", "two", &input, &mut next);
    assert!(next.keys().all(|id| !pins.contains_key(id)));
}

pub fn task_input(
    instance: &ConfiguredWorkflowInstance,
    step: &StepDefinition,
    execution: &StepExecution,
    supplemental: Option<&str>,
) -> Result<String> {
    task_input_with_renderer(instance, step, execution, supplemental, AGENT_TASK_RENDERER)
}

fn delivery_requires_text(definition: &DeliveryTypeDefinition) -> bool {
    matches!(definition.format.as_str(), "markdown" | "text" | "diff")
}

pub(crate) fn task_input_with_renderer(
    instance: &ConfiguredWorkflowInstance,
    step: &StepDefinition,
    execution: &StepExecution,
    supplemental: Option<&str>,
    renderer: &str,
) -> Result<String> {
    let envelope_rule = match renderer {
        AGENT_TASK_RENDERER | "agent-task/v9" | "agent-task/v8" | "agent-task/v7" => {
            JSON_ENVELOPE_FORMAT_RULE
        }
        LEGACY_AGENT_TASK_RENDERER => LEGACY_JSON_ENVELOPE_FORMAT_RULE,
        _ => return Err(err("task_contract_mismatch", "未知冻结任务渲染版本")),
    };
    let definitions = &instance.plan.definitions;
    let checks = crate::spec_lint::step_content_checks(instance, step)?;
    let tool = |name: &str| {
        step.access
            .tool_refs
            .iter()
            .filter_map(|key| definitions.get(key))
            .find(|r| {
                r.r#type == "tool"
                    && r.data["qualified_name"] == name
                    && r.data["implementation"] == "platform"
            })
    };
    let lint = tool("spec.lint").filter(|_| renderer == AGENT_TASK_RENDERER);
    let mut submissions = BTreeMap::new();
    let port_schemas:BTreeMap<_,_>=step.outputs.iter().map(|(name,port)| {
        let definition:DeliveryTypeDefinition=definitions.get(&port.delivery_ref).ok_or_else(||err("configuration_required","交付类型不在配置闭包中"))?.decode()?;
        let mut constraints=vec![];
        let is_text=delivery_requires_text(&definition);
        if is_text {constraints.push(json!({"type":"string","description":"Text content encoded as a JSON string; do not wrap it in a title/body object."}));}
        if let Some(schema)=definition.content_schema {constraints.push(schema);}
        if port.content_checks {
            constraints.push(json!({"type":"object","required":["approve","summary","checks"],"properties":{"approve":{"type":"boolean"},"summary":{"type":"string"},"checks":{"type":"array","minItems":checks.len(),"maxItems":checks.len(),"items":{"type":"object","required":["key","passed","evidence"],"properties":{"key":{"enum":checks.iter().map(|check|&check.key).collect::<Vec<_>>()},"passed":{"type":"boolean"},"evidence":{"type":"string","minLength":1},"locations":{"type":"array","items":EvidenceLocation::json_schema()}},"additionalProperties":false}}}}));
        }
        let mut schema=match constraints.len(){0=>json!({}),1=>constraints.remove(0),_=>json!({"allOf":constraints})};
        if let Some(lint)=lint && !port.content_checks && is_text {
            let mut arguments=json!({"delivery_ref":port.delivery_ref,"value":"<正文>"});
            let segmented=lint.data["input_schema"]["properties"]["text_edit"].is_object();
            if segmented {arguments["port"]=json!(name);}
            let unique=step.outputs.values().filter(|p|p.delivery_ref==port.delivery_ref).count()==1;
            if unique||segmented {
                submissions.insert(name,json!({"tool":"spec.lint","arguments":arguments,"segmented":segmented,
                    "submit_as":{"spec_lint_digest":"<value_digest>"}}));
                schema=json!({"anyOf":[schema,{"type":"object","additionalProperties":false,"required":["spec_lint_digest"],
                    "properties":{"spec_lint_digest":{"type":"string","minLength":1}}}]});
            }
        }
        Ok((name.clone(),schema))
    }).collect::<Result<_>>()?;
    let outputs = step
        .outputs
        .iter()
        .map(|(name, port)| {
            let definition = definitions.get(&port.delivery_ref).ok_or_else(|| {
                err("configuration_required", "交付类型不在配置闭包中")
            })?;
            let report_contract = port.content_checks.then(|| {
                json!({
                    "required": ["approve", "summary", "checks"],
                    "check_fields": ["key", "passed", "evidence", "locations"],
                    "locations": {
                        "requirement": "Required for evidence_required or machine assertions. Use the smallest set of locations that establishes each conclusion.",
                        "source_ref": "Copy the exact input_sources.<input>.evidence_source_ref value into this source_ref field. Tool results and related receipts may inform your explanation, but only listed frozen inputs are valid locations.",
                        "value_digest": "Copy input_sources.<input>.value_digest from the same input as source_ref.",
                        "locator": "Copy an exact locator from input_sources.<input>.location_guidance, including nested_locators for fields inside objects. For a locator absent from these hints, verify the full JSON Pointer against the actual decoded frozen value before submitting. Use root_locator for whole-input checks and section locators for Markdown sections. Check other text ranges against line_count or character_count. Lines are 1-based inclusive. Characters are 0-based with exclusive end.",
                        "machine_assertions": "Cite only inputs the assertion evaluates. The checker runs the assertion on the whole frozen value of every input you cite, regardless of its locator. For a graph assertion, cite the input containing the graph and use separate semantic checks for related documents.",
                        "quote": EVIDENCE_QUOTE_INSTRUCTIONS
                    },
                    "approve": "true exactly when all declared checks pass"
                })
            });
            Ok((name.clone(), json!({
                "required": port.required,
                "schema": port_schemas[name],
                "content_checks": port.content_checks,
                "required_checks": port.content_checks.then_some(&checks),
                "check_report_contract": report_contract,
                "definition": definition
            })))
        })
        .collect::<Result<BTreeMap<_,_>>>()?;
    let review = step.outputs.values().any(|port| port.content_checks);
    let mut input_sources: BTreeMap<_, _> = step
        .inputs
        .iter()
        .filter(|(name, _)| {
            !step.access.workspace_input_internal
                || step.access.workspace_input.as_ref() != Some(*name)
        })
        .map(|(name, binding)| {
            let (binding, origin) = match binding {
                InputBinding::Source { source } => (
                    json!({"type":"source","source":source}),
                    instance.input_origin(source),
                ),
                InputBinding::Constant { .. } => (json!({"type":"constant"}), None),
                InputBinding::Material { material_ref } => {
                    (json!({"type":"material","material_ref":material_ref}), None)
                }
            };
            let value = execution.inputs.get(name);
            let value_digest = value.map(configuration_hash);
            let source_ref = format!("execution-input:{}:{}", execution.id, name);
            let mut source = json!({
                "binding": binding,
                "source_output_id": origin.as_ref().map(|origin| &origin.output_id),
                "evidence_source_ref": source_ref,
                "value_digest": value_digest,
            });
            if binding["source"]["step"] == "$input"
                && let Some(origin) = origin
            {
                source["source_owner_id"] = json!(origin.owner_id);
                source["source_pointer"] = json!(origin.pointer);
            }
            if let Some(runs) = execution.runtime_context["inputs"][name].get("runtime_executions")
            {
                source["runtime_executions"] = runs.clone();
            }
            if review && let Some((value, digest)) = value.zip(value_digest) {
                source["location_guidance"] = EvidenceTarget {
                    source_ref,
                    value_digest: digest,
                    value: value.clone(),
                }
                .location_guidance();
            }
            (name.clone(), source)
        })
        .collect();
    if let Some(checkpoint) = &execution.rework_workspace
        && let Some(name) = &step.access.workspace_input
        && execution.inputs.get(name) == Some(&checkpoint.workspace)
        && let Some(source) = input_sources.get_mut(name)
    {
        source["original_source_output_id"] = source["source_output_id"].clone();
        if source.get("source_owner_id").is_some() {
            source["source_owner_id"] = json!(instance.owner_id);
            source["source_pointer"] = json!("");
        }
        source["source_output_id"] = json!(checkpoint.output_id);
        source["rework_checkpoint"] = json!(checkpoint);
    }
    let mut rendered_inputs = execution.inputs.clone();
    if step.access.workspace_input_internal
        && let Some(name) = &step.access.workspace_input
    {
        rendered_inputs.remove(name);
    }
    let can_page_inputs = instance.plan.definitions.values().any(|record| {
        record.r#type == "tool"
            && record.data["qualified_name"] == "workflow.outputs.read"
            && step.access.tool_refs.contains(&record.id)
    });
    if step.access.delivery_input_references {
        for (name, binding) in &step.inputs {
            let Some(source) = input_sources.get(name) else {
                continue;
            };
            let delivery = match binding {
                InputBinding::Source { source } if source.step == "$input" => {
                    instance.plan.document.inputs.get(&source.port)
                }
                InputBinding::Source { source } => instance
                    .plan
                    .document
                    .steps
                    .iter()
                    .find(|producer| producer.key == source.step)
                    .and_then(|producer| producer.outputs.get(&source.port)),
                _ => None,
            }
            .and_then(|port| definitions.get(&port.delivery_ref));
            let markdown = delivery.is_some_and(|record| record.data["format"] == "markdown");
            let is_delivery = source["source_output_id"].is_string()
                || source["binding"]["material_ref"].is_string()
                || markdown;
            if !is_delivery {
                continue;
            }
            let Some(value) = execution.inputs.get(name) else {
                continue;
            };
            require(
                can_page_inputs,
                "显式交付文件输入需要当前步骤授权的 workflow.outputs.read",
            )?;
            let filename = format!("{name}.{}", if markdown { "md" } else { "json" });
            let bytes = serde_json::to_vec(value)
                .map_err(|error| err("serialization", error.to_string()))?
                .len();
            let id = &source["evidence_source_ref"];
            rendered_inputs.insert(name.clone(), json!({
                "file": filename,
                "name": delivery.map(|record| &record.name),
                "complete": false,
                "source_output_id": source["source_output_id"],
                "value_digest": source["value_digest"],
                "total_bytes": bytes,
                "read_tool": OUTPUT_READ_CALL_NAME,
                "arguments": {"ids":[id],"pointer":"","offset":0,"max_bytes":OUTPUT_READ_PAGE_BYTES},
                "instructions":"Read this exact frozen file through the supplied tool call. Follow next_offset until null and decode the complete JSON value. Use the corresponding input_sources evidence reference for review."
            }));
        }
    } else if can_page_inputs {
        for (name, value) in &execution.inputs {
            let Some(source) = input_sources.get(name) else {
                continue;
            };
            let Some(id) = source["source_output_id"].as_str() else {
                continue;
            };
            let bytes =
                serde_json::to_vec(value).map_err(|e| err("serialization", e.to_string()))?;
            if bytes.len() <= 32 * 1024 {
                continue;
            }
            let pointer = match &step.inputs[name] {
                _ if source.get("rework_checkpoint").is_some() => "",
                // Inherited provenance gives the reader a link. The frozen value
                // stays inline without granting reads at the producer's scope.
                InputBinding::Source { source } if source.step == "$input" => continue,
                InputBinding::Source { source } => source.pointer.as_str(),
                _ => "",
            };
            rendered_inputs.insert(name.clone(), json!({"complete":false,"source_output_id":id,"pointer":pointer,"value_digest":configuration_hash(value),"total_bytes":bytes.len(),"read_tool":OUTPUT_READ_CALL_NAME,"arguments":{"ids":[id],"pointer":pointer,"offset":0,"max_bytes":OUTPUT_READ_PAGE_BYTES},"instructions":"Read every chunk through next_offset before judging this input. The reference is not the content."}));
        }
    }
    let input_deliveries = step.inputs.values().filter_map(|binding| match binding {
        InputBinding::Source { source } if source.step == "$input" => {
            instance.plan.document.inputs.get(&source.port)
        }
        InputBinding::Source { source } => instance
            .plan
            .document
            .steps
            .iter()
            .find(|step| step.key == source.step)
            .and_then(|step| step.outputs.get(&source.port)),
        _ => None,
    });
    let document_specs: BTreeSet<_> = step
        .outputs
        .values()
        .chain(input_deliveries)
        .filter_map(|port| definitions.get(&port.delivery_ref))
        .filter_map(|r| reference_list(&r.refs, "spec_refs").ok())
        .flatten()
        .filter(|reference| !step.spec_refs.contains(reference))
        .collect();
    let mut input = json!({"renderer_version":renderer,"source":{"workflow_revision_id":instance.workflow_ref,"standard_ref":instance.plan.standard_ref,"work_configuration_ref":instance.plan.work_configuration_ref,"execution_id":execution.id,
        "workflow_instance_id":execution.workflow_instance_id,"plan_revision_id":execution.plan_revision_id,"node_id":execution.node_id,"contract_digest":execution.contract_digest,"path":execution.path,"step":step.key,"round":execution.round,"sequence":execution.sequence},
        "owner_id":instance.owner_id,"user_request":instance.user_request,
        "agent":execution.agent_revision_id.as_ref().and_then(|id|definitions.get(id)),
        "role":instance.plan.document.role(step).and_then(|id|instance.plan.roles.get(id).or_else(||instance.plan.roles.values().find(|role|role["role"]["id"]==id))),
        "stage":instance.plan.document.stages.iter().find(|s|s.key == step.stage),
        "task_instructions":step.task_instructions,"required_skills":step.required_skill_refs.iter().filter_map(|id|definitions.get(id)).collect::<Vec<_>>(),
        "specifications":step.spec_refs.iter().filter_map(|id|definitions.get(id)).collect::<Vec<_>>(),"document_specifications":document_specs.iter().filter_map(|id|definitions.get(id)).collect::<Vec<_>>(),"inputs":rendered_inputs,"input_sources":input_sources,
        "budget":step.budget,"authorization":{"workspace_input":if step.access.workspace_input_internal {None} else {step.access.workspace_input.as_ref()},"working_directory":step.access.working_directory,"writable_paths":step.access.writable_paths,"read_only_paths":step.access.read_only_paths,"tool_refs":step.access.tool_refs},"outputs":outputs,"completion":step.completion,"supplemental_input":supplemental,"rework":execution.rework,
        "output_contract":{"type":"object","required":["status","summary","outputs"],"additionalProperties":false,
            "description":"When status is completed, include every declared required output port. For needs_input or blocked, outputs may be empty.",
            "allOf":[{"if":{"properties":{"status":{"const":"completed"}}},"then":{"properties":{"outputs":{"required":step.outputs.iter().filter(|(_,port)|port.required).map(|(name,_)|name).collect::<Vec<_>>()}}}}],
            "properties":{"status":{"enum":["completed","needs_input","blocked"]},"summary":{"type":"string"},"outputs":{"type":"object","properties":port_schemas,"additionalProperties":false}},
            "instructions":format!("Use the supplied input values and provenance. Request missing information only when required by this step. Output keys must be declared ports. Values must match their declared delivery schemas. Platform receipts are references, never model-generated evidence. {envelope_rule}")}});
    if renderer == AGENT_TASK_RENDERER
        && let Some(record) = tool("material.process")
        && record.data["input_schema"]["properties"]["materials"]["items"]["properties"]["ref"]
            .is_object()
    {
        let choices = material_choices(instance, step, execution);
        if let Some((first, _)) = choices.first_key_value() {
            let operations = &record.data["input_schema"]["properties"]["operation"]["enum"];
            input["available_materials"] = json!({
                "items":choices.iter().map(|(key,pin)|json!({"ref":key,"name":pin["name"],"media_type":pin["media_type"]})).collect::<Vec<_>>(),
                "operations":operations,
                "example":{"operation":"inspect","materials":[{"ref":first}]},
                "instructions":"材料检查与识别优先只传 ref，不抄写编号或摘要。regions 只放在 recognize 参数顶层。不要把识别结果当作材料输入。"
            });
        }
    }
    if !submissions.is_empty() {
        input["output_contract"]["text_submissions"] = json!(submissions);
        let instructions = input["task_instructions"].as_str().unwrap_or_default();
        input["task_instructions"] = json!(format!(
            "长文与实现报告先按 output_contract.text_submissions 调用 spec.lint 保存正文。校验通过后直接将返回的 output_reference 对象放入对应端口，不再重写正文。保留 status、非空 summary 和全部必需端口。短文本也可以内联。\n{instructions}"
        ));
    }
    if let Some(id) = &execution.step_session_id {
        input["source"]["step_session_id"] = json!(id);
        input["source"]["session_round"] = json!(execution.session_round);
        input["source"]["previous_execution_id"] = json!(execution.previous_execution_id);
    }
    // Match the Host's non-blank summary requirement without changing
    // the bytes reconstructed for already frozen v6 and v7 turns.
    if matches!(
        renderer,
        AGENT_TASK_RENDERER | "agent-task/v9" | "agent-task/v8"
    ) {
        input["output_contract"]["properties"]["summary"] = json!({
            "type":"string", "minLength":1, "pattern":r"\S",
            "description":"Briefly state the actual outcome or outstanding issue. Always include a non-blank summary, even when an output field is empty."
        });
    }
    if let Some(rework) = &execution.rework {
        let mut previous_output_ids = Vec::new();
        let mut seen = BTreeSet::new();
        if let Some(id) = rework.assessment["producer_output_id"].as_str()
            && !id.is_empty()
            && seen.insert(id.to_owned())
        {
            previous_output_ids.push(id.to_owned());
        }
        for id in rework.outputs.values() {
            if !id.is_empty() && seen.insert(id.clone()) {
                previous_output_ids.push(id.clone());
            }
        }
        let review_report_output_id = rework.assessment["report_output_id"]
            .as_str()
            .filter(|id| !id.is_empty());
        let read_tool_call = instance
            .plan
            .definitions
            .values()
            .find(|record| {
                record.r#type == "tool"
                    && record.data["qualified_name"] == "workflow.outputs.read"
                    && step.access.tool_refs.contains(&record.id)
            })
            .and_then(|record| record.decode::<ToolDefinition>().ok())
            .map(|definition| definition.call_name());
        if !previous_output_ids.is_empty() || review_report_output_id.is_some() {
            input["rework_instructions"] = json!({
                "mandatory_read_before_edit": true,
                "read_tool": "workflow.outputs.read",
                "tool_call_name": read_tool_call.unwrap_or_else(|| "devdesk_workflow_outputs_read".into()),
                "workflow_instance_id": execution.workflow_instance_id,
                "previous_output_ids": previous_output_ids,
                "review_report_output_id": review_report_output_id,
                "instructions": "Before editing, call workflow.outputs.read with instance_id and ids for all previous_output_ids and the review_report_output_id when present. Read each referenced output in full with max_bytes 65536 and follow next_offset until null. A null review_report_output_id means there is no separate review report. In that case use the provided rework.assessment, reason and acceptance_requirements. Preserve accepted portions of the prior work. If a referenced output cannot be read, return needs_manager or blocked with the exact error."
            });
        }
    } else {
        input.as_object_mut().unwrap().remove("rework");
    }
    if instance.user_request.is_null() {
        input.as_object_mut().unwrap().remove("user_request");
    }
    {
        let facts = crate::PromptFacts {
            execution,
            authors_independent_check: false,
            check_authoring_guidance: None,
        };
        for ext in crate::registered_engine_extensions() {
            ext.contribute_prompt(crate::PromptSlot::StepInput, &facts, &mut input);
        }
    }
    if instance.human_governance {
        input["human_governance"] = json!({
            "instructions":"Use the user's original request and confirmed upstream documents as the business authority. Decide whether clarification is necessary using the required Specs. If necessary facts are missing, or scope, acceptance criteria or a key design must change, return needs_input with concrete questions and wait for the human's answer. Never invent a human answer, approval or waiver. Keep confirmed business decisions unchanged until the human decides. Spec review and human confirmation are separate requirements."
        });
    }
    if !execution.runtime_context.is_null() {
        input["runtime_context"] = execution.runtime_context.clone();
    }
    for ext in crate::registered_engine_extensions() {
        ext.compact_runtime_context_for_prompt(execution, &mut input);
    }
    if execution.runtime_context["review_human_input"] == true {
        input["input_review_instructions"] = json!(
            "Before requesting human input, inspect the available evidence and distinguish a missing platform artifact from a fact only a human can supply. Include the exact missing fact and why existing sources cannot provide it. A Team Manager will verify it before asking the human. If you receive technical guidance, follow it within the existing frozen scope."
        );
    }
    if execution.runtime_context["technical_recovery"] == true {
        let contract = &mut input["output_contract"];
        contract["properties"]["status"]["enum"] =
            json!(["completed", "needs_input", "needs_manager", "blocked"]);
        contract["properties"]["recovery"] = json!({
            "type":"object","additionalProperties":false,
            "required":["diagnosis","attempted_actions"],
            "properties":{"diagnosis":{"type":"string","minLength":1},
                "attempted_actions":{"type":"array","minItems":1,"maxItems":8,
                    "items":{"type":"string","minLength":1,"maxLength":512}}}
        });
        contract["allOf"].as_array_mut().unwrap().push(json!({
            "if":{"properties":{"status":{"const":"needs_manager"}}},
            "then":{"required":["recovery"]}
        }));
        contract["description"] = json!(
            "When completing, include all required output ports. For needs_input, needs_manager or blocked, outputs may be empty."
        );
        contract["instructions"] = json!(format!(
            "Use the supplied inputs and provenance. Diagnose technical problems and try safe repairs within the assigned permissions before escalating. If unresolved, return needs_manager with the diagnosis, actions actually attempted and a specific suggested next step in the summary. Use needs_input only for missing business information the human must decide. Preserve frozen requirements and approvals. Never manufacture platform evidence. {envelope_rule}"
        ));
        if execution.runtime_context["repair_protocol"] == 1 {
            contract["properties"]["input_kind"] =
                json!({"enum":["business_decision","human_fact","platform_material"]});
            contract["allOf"].as_array_mut().unwrap().push(json!({
                "if":{"properties":{"status":{"const":"needs_input"}}},
                "then":{"required":["input_kind"]}
            }));
            contract["properties"]["status"]["enum"]
                .as_array_mut()
                .unwrap()
                .push(json!("self_repair"));
            contract["properties"]["recovery"]["properties"]["proposed_action"] =
                json!({"type":"string","minLength":1});
            contract["allOf"].as_array_mut().unwrap().push(json!({
                "if":{"properties":{"status":{"const":"self_repair"}}},
                "then":{"required":["recovery"],"properties":{"recovery":{"required":["proposed_action"]}}}
            }));
            contract["instructions"] = json!(format!(
                "Read runtime_context.repair_history before acting. Investigate and diagnose the issue. When a distinct authorized repair is available, request self_repair with your evidence and concrete proposed_action before rerunning. The kernel admits actual repair turns within the frozen retry_limit and rejects repeated actions on the same frozen input. When no further authorized repair is available, return needs_manager with the diagnosis and actual attempted_actions. For needs_input set input_kind: business_decision for actual scope, acceptance or permission changes, human_fact for a necessary fact only the human has, or platform_material only for an existing platform output the manager can transfer by exact reference. A new file, photo, or fact that the user must supply is human_fact. Ask for it in the summary. Never use platform_material just because the missing information is a file. Preserve the frozen task and permissions. Attach platform fact references and never manufacture receipts. {envelope_rule}"
            ));
        }
        if execution.runtime_context.get("retry_instruction").is_some() {
            let instructions = contract["instructions"].as_str().unwrap_or_default();
            contract["instructions"] = json!(format!(
                "Apply runtime_context.retry_instruction for this attempt before resuming. {instructions}"
            ));
        }
    }
    if step.access.delivery_input_references {
        let instructions = input["task_instructions"].as_str().unwrap_or_default();
        input["task_instructions"] = json!(format!(
            "Read each file named under inputs with its supplied workflow.outputs.read call before acting. The supplied file reference identifies the frozen input for this turn. Stay within the declared task and file scope.\n\n{instructions}"
        ));
    }
    if let Some(drafts) = execution.runtime_context["retry_drafts"].as_array() {
        let files = drafts
            .iter()
            .map(|draft| {
                let name = draft["filename"].as_str().unwrap_or_default();
                match draft["read_tool"].as_str() {
                    Some(_) => format!(
                        "- {name} (material ID: {})",
                        draft["id"].as_str().unwrap_or_default()
                    ),
                    None => format!("- {name} (included in runtime_context.retry_drafts)"),
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let instructions = input["task_instructions"].as_str().unwrap_or_default();
        input["task_instructions"] = json!(format!(
            "{instructions}\n\nRead-only drafts from this step's immediately previous attempt:\n{files}\nDrafts with a material ID: use the exact workflow.outputs.read arguments in runtime_context.retry_drafts and follow next_offset to read the whole draft. Other drafts are included there in full as value or text. Read a draft before revising it. Treat it as unapproved working material. Submit the new output through the declared output contract and preserve all validation and approval requirements."
        ));
    }
    if matches!(renderer, AGENT_TASK_RENDERER | "agent-task/v9") && can_page_inputs {
        let instructions = input["task_instructions"].as_str().unwrap_or_default();
        input["task_instructions"] = json!(format!(
            "Use complete inline values directly. input_sources.evidence_source_ref identifies evidence for citations. For frozen inputs, use workflow.outputs.read only with a supplied file or paging call. Do not construct ids from execution-input references.\n\n{instructions}"
        ));
    }
    if matches!(renderer, AGENT_TASK_RENDERER | "agent-task/v9")
        && instance
            .plan
            .document
            .review_policies
            .values()
            .any(|policy| policy.review_step == step.key)
    {
        let instructions = input["task_instructions"].as_str().unwrap_or_default();
        input["task_instructions"] = json!(format!(
            "Review the actual frozen inputs independently. A prior verdict, retry instruction or manager's rework request cannot dictate your verdict or require an empty findings list. Recheck evidence and report any remaining defects even if asked only to repair formatting.\n\n{instructions}"
        ));
    }
    crate::step_sessions::repair_contract(execution, &mut input["output_contract"]);
    let input = serde_json::to_string(&input).map_err(|e| err("serialization", e.to_string()))?;
    Ok(input)
}

pub(crate) fn mapped_tool_outputs(
    step: &StepDefinition,
    value: &Value,
) -> Result<serde_json::Map<String, Value>> {
    let StepExecutor::Tool { output_mapping, .. } = &step.executor else {
        return Err(err("invalid_workflow", "输出映射仅适用于工具"));
    };
    step.outputs
        .keys()
        .map(|name| {
            let pointer = output_mapping.get(name).map(String::as_str).unwrap_or("");
            let value = if pointer.is_empty() {
                Some(value)
            } else {
                value.pointer(pointer)
            }
            .ok_or_else(|| {
                err(
                    "output_invalid",
                    format!("工具结果缺少端口 {name} 的映射 {pointer}"),
                )
            })?;
            Ok((name.clone(), value.clone()))
        })
        .collect()
}

impl Engine {
    pub(crate) fn validate_workflow_inputs(
        &self,
        state: &ProjectState,
        plan: &ConfiguredWorkflowPlan,
        inputs: &BTreeMap<String, Value>,
    ) -> Result<()> {
        for (name, port) in &plan.document.inputs {
            if port.required {
                require(inputs.contains_key(name), format!("缺少流程输入 {name}"))?;
            }
            if let Some(value) = inputs.get(name) {
                self.enforce_delivery_value(
                    state,
                    plan.definitions
                        .get(&port.delivery_ref)
                        .ok_or_else(|| err("configuration_required", "输入类型不在闭包中"))?,
                    value,
                )?;
            }
        }
        require(
            inputs
                .keys()
                .all(|key| plan.document.inputs.contains_key(key)),
            "流程包含未声明输入",
        )
    }

    pub fn configured_agent_request(
        &self,
        command: &Command,
    ) -> Result<Option<ConfiguredAgentRequest>> {
        self.prepare_formal_session(command)
            .map(|prepared| prepared.map(|prepared| prepared.request))
    }

    pub(crate) fn validate_configured_value(
        &self,
        definition: &DeliveryTypeDefinition,
        value: &Value,
    ) -> Result<()> {
        if delivery_requires_text(definition) {
            require(value.is_string(), "文本交付物需要字符串内容")?;
        }
        if definition.format == devdesk_domain::FILE_FORMAT {
            devdesk_domain::validate_file_content(value)?;
        }
        if let Some(schema) = &definition.content_schema {
            self.tool_executor
                .as_ref()
                .ok_or_else(|| err("unsupported", "缺少结构校验器"))?
                .validate_arguments(schema, value)?;
        }
        Ok(())
    }

    pub fn configured_tool_request(&self, command: &Command) -> Result<ConfiguredToolRequest> {
        use crate::{concurrency::*, workflow_resources::WorkflowResources};
        let (intent, _) = self
            .original_runtime_intent("workflow.tool.execute", command)?
            .ok_or_else(|| err("permission_denied", "工具缺少原执行意图"))?;
        let authority: crate::tool_calls::WorkflowToolAuthority =
            serde_json::from_value(intent.data["execution_authority"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        let instance = authority
            .instances
            .first()
            .ok_or_else(|| err("storage", "原流程身份缺失"))?;
        let resources =
            WorkflowResources::read(self.store.as_ref(), instance, &authority.execution_id)?;
        let live = self
            .store
            .workflow_tool_facts(&authority, &resources.instance.project_id)?;
        if live.suspended {
            return Err(err("workflow_tool_suspended", "原流程暂停，保留原请求"));
        }
        require(
            live.allowed
                && intent.definition_id == authority.execution_id
                && command.payload["execution_id"] == authority.execution_id,
            "工具原步骤资格已失效",
        )?;
        let step = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == resources.execution.step)
            .ok_or_else(|| err("storage", "原工具步骤缺失"))?;
        let StepExecutor::Tool { tool_ref, .. } = &step.executor else {
            return Err(err("invalid_workflow", "此步骤不调用工具"));
        };
        let arguments = command.payload["arguments"].clone();
        require(
            arguments.is_object()
                && command.payload["arguments_digest"] == configuration_hash(&arguments),
            "工具参数必须来自确切原派发意图",
        )?;
        let selected = self
            .store
            .read_resources(&[ResourceKey::new(
                "workflow_dispatch_source",
                json!([authority.execution_id, authority.plan_revision_id]).to_string(),
            )])?
            .remove(0);
        let dispatch = ConfigurationRecord::from_storage(
            selected
                .value
                .ok_or_else(|| err("permission_denied", "工具原派发缺失"))?,
        )?;
        let decision = self
            .store
            .read_resources(&[ResourceKey::new(
                "governance",
                text(&dispatch.data, "decision_id")?,
            )])?
            .remove(0);
        let decision = ConfigurationRecord::from_storage(
            decision
                .value
                .ok_or_else(|| err("permission_denied", "工具原派发决定缺失"))?,
        )?;
        let decided: WorkflowDecision = decision.decode()?;
        require(
            dispatch.r#type == "workflow_dispatch"
                && dispatch.immutable
                && decision.r#type == "workflow_decision"
                && decision.immutable
                && dispatch.scope == resources.record.scope
                && decision.scope == resources.record.scope
                && dispatch.definition_id == authority.execution_id
                && dispatch.data["decision_id"] == decision.id
                && decided.instance_id == resources.record.id
                && decided.execution_id.as_deref() == Some(authority.execution_id.as_str())
                && decided.plan_revision_id == authority.plan_revision_id
                && decided.root_instance_id == resources.instance.root_instance_id
                && decided.operation == "dispatch",
            "工具原决定或 Actor 归属不符",
        )?;
        Ok(ConfiguredToolRequest {
            provenance: crate::tool_calls::WorkflowToolProvenance {
                intent,
                dispatch,
                context: InvocationContext::workflow(
                    decided.actor,
                    Some(resources.instance.project_id.clone()),
                ),
                decision,
            },
            execution_id: authority.execution_id.clone(),
            authority,
            owner_id: resources.instance.owner_id.clone(),
            project_id: resources.instance.project_id.clone(),
            tool: resources
                .instance
                .plan
                .tool_bindings
                .get(tool_ref)
                .ok_or_else(|| err("integration_binding_required", "工具绑定未冻结"))?
                .clone(),
            permissions: resources
                .instance
                .plan
                .permission_locks
                .get(tool_ref)
                .ok_or_else(|| err("permission_unconfigured", "工具权限未冻结"))?
                .clone(),
            arguments,
        })
    }
    pub fn evaluate_configured_workflows(&self) -> Result<()> {
        self.evaluate_native_workflows()
    }

    pub(crate) fn configured_runtime_query(
        &self,
        method: &str,
        p: &Value,
    ) -> Option<Result<Value>> {
        match method {
            "query.workflow_instance" => Some(crate::workflow_control_reads::reread(|| {
                self.workflow_instance_detail(p)
            })),
            "query.execution_task" => {
                let turn = match crate::read_models::identifier(p, "turn_id") {
                    Ok(turn) => turn,
                    Err(error) => return Some(Err(error)),
                };
                if p["project_id"]
                    .as_str()
                    .is_some_and(|project| self.store.project_id().as_deref() != Some(project))
                {
                    return Some(Err(err("scope_violation", "冻结任务不属于当前项目")));
                }
                match self.store.execution_task_detail(&turn) {
                    Ok(Some(task)) => Some(Ok(task)),
                    Ok(None) => Some(Err(err("not_found", "未保留此轮的冻结任务记录"))),
                    Err(error) => Some(Err(error)),
                }
            }
            _ => None,
        }
    }
}
