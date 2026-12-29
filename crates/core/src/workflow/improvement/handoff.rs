//! Replay only argument construction and validation. A trial cannot invoke the
//! consumer, start a project workflow, or repeat an external effect.
use super::*;
const SNAPSHOT: &str = "improvement_handoff_snapshot";
const SCHEMA: &str = "schema_validation";
/// The platform's own improvement capability. A package may ship the same specialist for
/// several runtimes; an approval that names none gets the one on this capability's runtime.
const DEFAULT_IMPROVER: &str = "builtin-capability-agent-improvement";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    preset: String,
    selection_ref: Id,
    workflow_ref: Id,
    step: String,
    reviewer_ref: Id,
    max_tokens: u64,
    max_elapsed_ms: u64,
}

impl Engine {
    pub(super) fn handoff_approval(&self, project: &str, payload: &Value) -> Result<Value> {
        let a = Approval::deserialize(payload).map_err(|e| err("invalid_params", e.to_string()))?;
        let catalog = self.store.configuration_snapshot()?;
        let current = adoption::current(&catalog.state, project)?;
        let state = adoption::effective(&catalog.state, current, &a.workflow_ref)?;
        let base = state.configuration(&a.workflow_ref)?;
        let role = crate::configuration::workflow_orchestration_role(
            &state,
            base,
            current.data["orchestrator_role_ref"].as_str(),
        )?;
        let manager = text(&current.data["role_agent_bindings"], &role.id)?;
        let manager_record = state.configuration(&manager)?;
        require(
            agent_rsi(&manager_record.data, &manager_record.refs)? != AgentRsi::Disabled,
            "主管已关闭自我改进",
        )?;
        let group = receiver::package(base);
        let capability = |r: &ConfigurationRecord| {
            r.refs["capability_ref"]
                .as_str()
                .and_then(|id| state.configuration(id).ok())
        };
        let mut candidates: Vec<_> = catalog
            .records("agent")
            .filter(|r| {
                catalog.is_head(r)
                    && group.is_some()
                    && receiver::package(r) == group
                    && r.refs["role_ref"] == role.id
                    && configuration_visible(&state, r, Some(project))
                    && !configuration_retired(&state, r)
                    && capability(r)
                        .and_then(|cap| improvement_capability(&cap.data).ok().flatten())
                        .is_some_and(|c| c.targets.contains(&ImprovementAsset::Workflow))
            })
            .collect();
        if candidates.len() > 1
            && let Some(default) = catalog
                .records("capability")
                .find(|r| r.definition_id == DEFAULT_IMPROVER && catalog.is_head(r))
        {
            candidates.retain(|r| {
                capability(r).is_some_and(|cap| {
                    ["harness_ref", "model_ref"]
                        .iter()
                        .all(|field| cap.refs[*field] == default.refs[*field])
                })
            });
        }
        let proposer = candidates
            .first()
            .ok_or_else(|| err("configuration_required", "缺少同包同岗位的流程改进能力"))?
            .id
            .clone();
        require(
            candidates.len() == 1 && a.reviewer_ref != manager,
            "流程提案能力不唯一，或主管与评审相同",
        )?;
        require(
            a.preset == "handoff"
                && a.selection_ref == current.id
                && a.max_tokens > 0
                && a.max_elapsed_ms > 0
                && current.data["orchestration"]["mode"] == "agent_auto"
                && a.reviewer_ref != proposer
                && current.data["role_agent_bindings"]
                    .as_object()
                    .is_some_and(|r| r.values().any(|v| v == &a.reviewer_ref)),
            "交接授权须核对当前自动调度、主管、独立评审与预算",
        )?;
        Ok(
            json!({"enabled":true,"policy_id":format!("handoff-{}",&configuration_hash(&(&a.workflow_ref,&a.step))[..24]),
          "selection_ref":current.id,"baseline_ref":base.id,"failure_step":a.step,"failure_code":sampling::FAILURE,
          "structure":"@handoff","proposer_ref":proposer,"required_skill_refs":state.resolve_agent(&proposer)?.skills,
          "proposal_workflow_ref":"@kernel","feedback_workflow_ref":"@kernel","max_attempts":1,"verification_cases":[],
          "evaluation":{"reviewer_ref":a.reviewer_ref,"review_workflow_ref":"@kernel","repetitions":3,
            "max_tokens":a.max_tokens,"max_elapsed_ms":a.max_elapsed_ms}}),
        )
    }
}

impl ImprovementPolicy {
    pub(super) fn handoff_sampling(&self) -> bool {
        self.delegation
            .as_ref()
            .is_some_and(|d| d["handoff_sampling"] == true)
    }
    pub(super) fn consumer<'a>(
        &self,
        doc: &'a WorkflowDefinition,
    ) -> Result<(
        &'a StepDefinition,
        &'a str,
        &'a BTreeMap<String, InputBinding>,
    )> {
        let step = doc
            .steps
            .iter()
            .find(|s| s.key == self.failure_step)
            .ok_or_else(|| err("invalid_params", "交接步骤不存在"))?;
        let StepExecutor::Tool {
            tool_ref,
            arguments,
            ..
        } = &step.executor
        else {
            return Err(err("invalid_params", "交接目标必须是工具"));
        };
        require(
            devdesk_domain::amendable_tool(step)
                && arguments
                    .values()
                    .all(|b| !matches!(b, InputBinding::Material { .. })),
            "交接步骤不支持隔离契约验证",
        )?;
        Ok((step, tool_ref, arguments))
    }
}

#[derive(Serialize, Deserialize)]
struct Frozen {
    tool: Id,
    schema: Value,
    inputs: BTreeMap<String, Value>,
    upstream: BTreeMap<String, BTreeMap<String, Id>>,
    execution: StepExecution,
}

impl Frozen {
    fn measure(
        &self,
        engine: &Engine,
        scope: &Scope,
        bindings: &BTreeMap<String, InputBinding>,
    ) -> Result<(bool, String)> {
        let mut facts = WorkflowFacts::default();
        for binding in bindings.values() {
            if let InputBinding::Source { source } = binding {
                let value = if source.step == "$input" {
                    self.inputs
                        .get(&source.port)
                        .ok_or_else(|| err("input_unavailable", "交接输入缺失"))?
                        .clone()
                } else {
                    let id = self
                        .upstream
                        .get(&source.step)
                        .and_then(|ports| ports.get(&source.port))
                        .ok_or_else(|| err("input_unavailable", "上游产物缺失"))?;
                    let row = restored(engine, &one(engine.store.as_ref(), "governance", id)?)?;
                    require(
                        row.immutable
                            && row.r#type == "workflow_output"
                            && &row.scope == scope
                            && row.id == *id,
                        "原交接产物来源不符",
                    )?;
                    row.data["value"].clone()
                };
                facts
                    .values
                    .insert((source.step.clone(), source.port.clone()), value);
            }
        }
        let args =
            crate::configured_runtime::frozen_tool_arguments(&facts, bindings, &self.execution)?;
        let executor = engine
            .tool_executor
            .as_ref()
            .ok_or_else(|| err("unsupported", "缺少工具契约校验器"))?;
        executor.validate_schema(&self.schema)?;
        let passed = match executor.validate_arguments(&self.schema, &args) {
            Ok(()) => true,
            Err(e) if e.code == SCHEMA => false,
            Err(e) => return Err(e),
        };
        Ok((passed, configuration_hash(&args)))
    }
}

pub(super) fn observe(
    engine: &Engine,
    root: &WorkflowHeaderFacts,
    p: &ImprovementPolicy,
    failed: Option<&StepExecution>,
    commit: &mut WorkflowCommit<'_>,
) -> Result<Option<(Value, ImprovementVerificationCase)>> {
    let task = &root.instance;
    let doc = &task.plan.document;
    let (step, tool, bindings) = p.consumer(doc)?;
    let Some(execution) = failed.or_else(|| task.steps.iter().find(|s| s.step == step.key)) else {
        return Ok(None);
    };
    if execution.step != step.key
        || execution.plan_revision_id != task.active_plan_revision_id
        || execution.rework_workspace.is_some()
    {
        return Ok(None);
    }
    if failed.is_some() {
        if execution.status != StepExecutionStatus::Failed
            || !execution
                .failure
                .as_ref()
                .is_some_and(|f| f.code == SCHEMA && f.effect == ExecutionFailureEffect::NotApplied)
        {
            return Ok(None);
        }
    } else if execution.status != StepExecutionStatus::Completed || execution.failure.is_some() {
        return Ok(None);
    }
    let snapshot = engine.store.configuration_snapshot()?;
    let current = adoption::current(&snapshot.state, &task.project_id)?;
    if !adoption::unchanged_inputs(&snapshot.state, p, current)? {
        return Ok(None);
    }
    let state = adoption::effective(&snapshot.state, current, &p.baseline_ref)?;
    let base = state.resolve_workflow_source(state.configuration(&p.baseline_ref)?)?;
    let (_, original, expected) = p.consumer(&base)?;
    let Some(definition) = task.plan.definitions.get(tool) else {
        return Ok(None);
    };
    if original != tool
        || expected != bindings
        || definition.data != state.configuration(tool)?.data
    {
        return Ok(None);
    }
    let def: ToolDefinition = definition.decode()?;
    if !def.kernel_executed()
        || def.input_schema["properties"]
            .as_object()
            .is_none_or(|props| props.keys().all(|k| bindings.contains_key(k)))
    {
        return Ok(None);
    }
    let ancestors = doc.ancestors(step);
    let frozen = Frozen {
        tool: tool.into(),
        schema: def.input_schema,
        execution: execution.clone(),
        inputs: task.inputs.clone(),
        upstream: task
            .steps
            .iter()
            .filter(|s| {
                ancestors.contains(s.step.as_str()) && s.status == StepExecutionStatus::Completed
            })
            .map(|s| (s.step.clone(), s.outputs.clone()))
            .collect(),
    };
    let (passed, digest) = frozen.measure(engine, &root.record.scope, bindings)?;
    if passed != failed.is_none() {
        return Ok(None);
    }
    let key = configuration_hash(&(&p.policy_id, &execution.id, &digest));
    let mut row = record(
        SNAPSHOT,
        task.project_id.clone(),
        root.record.scope.clone(),
        "交接契约输入".into(),
        1,
        None,
        json!(frozen),
        true,
    );
    row.id = format!("{SNAPSHOT}:{key}");
    if one(engine.store.as_ref(), "governance", &row.id)?
        .value
        .is_some()
    {
        return Ok(None);
    }
    let case = ImprovementVerificationCase {
        key,
        inputs: BTreeMap::from([
            ("snapshot".into(), json!(row.id)),
            ("arguments_digest".into(), json!(digest)),
        ]),
        baseline_passes: Some(passed),
        class: None,
        checks: vec![ImprovementOutputCheck {
            step: step.key.clone(),
            port: "arguments".into(),
            pointer: String::new(),
            op: CheckOp::SchemaValid,
            equals: frozen.schema,
        }],
    };
    let origin = json!({"kind":"workflow_failure","workflow_ref":task.workflow_ref,"execution_id":execution.id,
       "instance_id":root.record.id,"plan_revision_id":execution.plan_revision_id,"step":step.key,"owner_id":task.owner_id,
       "work_configuration_ref":task.plan.work_configuration_ref,"input_digest":execution.input_digest,
       "manager":p.manager(),"failure":execution.failure,"arguments_digest":digest,"observed_at":now(),
       "contract":{"tool_ref":tool,"schema":case.checks[0].equals,"arguments":bindings,"dependencies":step.dependencies}});
    commit.insert_record(&row)?;
    Ok(Some((origin, case)))
}

pub(super) fn replay(
    engine: &Engine,
    request: &ConfigurationRecord,
    p: &ImprovementPolicy,
    case: &ImprovementVerificationCase,
    subject: &str,
    ordinal: usize,
) -> Result<(Value, ReadSet)> {
    let start = std::time::Instant::now();
    let snapshot = engine.store.configuration_snapshot()?;
    let workflow = snapshot.state.configuration(subject)?;
    let doc = snapshot.state.resolve_workflow_source(workflow)?;
    let (_, tool, bindings) = p.consumer(&doc)?;
    let key = case
        .inputs
        .get("snapshot")
        .and_then(Value::as_str)
        .ok_or_else(|| err("invalid_evidence", "交接材料缺失"))?;
    let row = one(engine.store.as_ref(), "governance", key)?;
    let snapshot_row = restored(engine, &row)?;
    require(
        snapshot_row.scope == request.scope
            && snapshot_row.r#type == SNAPSHOT
            && snapshot_row.immutable
            && key == format!("{SNAPSHOT}:{}", case.key),
        "交接材料未绑定请求",
    )?;
    let frozen: Frozen = snapshot_row.decode()?;
    require(
        frozen.tool == tool
            && frozen.execution.step == p.failure_step
            && case.checks.len() == 1
            && case.checks[0].op == CheckOp::SchemaValid
            && case.checks[0].equals == frozen.schema,
        "候选工具或验证契约发生变化",
    )?;
    let (passed, digest) = frozen.measure(engine, &request.scope, bindings)?;
    require(
        subject != p.baseline_ref || case.inputs.get("arguments_digest") == Some(&json!(digest)),
        "原交接参数摘要已变化",
    )?;
    let run_id = format!("handoff-trial:{}", id());
    let measurement = EvaluationSample {
        ordinal,
        case: case.key.clone(),
        run_id: run_id.clone(),
        subject: subject.into(),
        task_digest: configuration_hash(case),
        inputs_digest: configuration_hash(&snapshot_row.data),
        environment_digest: configuration_hash(&("handoff-contract/v1", tool, &frozen.schema)),
        passed,
        elapsed_ms: u64::try_from(start.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .max(1),
        interventions: 0,
        tokens: Some(0),
        cost_micros: None,
    };
    Ok((
        json!({"run_id":run_id,"case":case.key,"workflow_ref":subject,"passed":passed,"measurement":measurement,
        "evaluator":"devdesk.handoff_contract/v1","arguments_digest":digest,"tool_ref":tool}),
        ReadSet::new(vec![
            version(&row),
            ResourceVersion {
                resource: ResourceKey::new("catalog_clock", "configuration"),
                revision: snapshot.revision,
            },
        ])?,
    ))
}
