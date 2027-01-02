//! Logical step sessions span separately authorized executions. The current
//! StepExecution and immutable history rows form the ledger. No mutable pointer
//! can redirect an old Harness turn or transfer its grant to a new execution.
use crate::{
    concurrency::{ReadSet, ResourceSnapshot},
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::{WorkflowResources, version},
    *,
};
#[path = "step_inputs.rs"]
mod step_inputs;

pub(crate) const ROUND_PREFIX: &str = "step-round:";

pub(crate) fn same_responsibility(
    before: &WorkflowDefinition,
    a: &StepDefinition,
    after: &WorkflowDefinition,
    b: &StepDefinition,
) -> bool {
    fn identity(source: &str) -> &str {
        parse_source_reference(source).map_or(source, |(name, _)| name)
    }
    a.node_id == b.node_id
        && before.role(a).map(identity) == after.role(b).map(identity)
        && a.responsible_role_ref.as_deref().map(identity)
            == b.responsible_role_ref.as_deref().map(identity)
        && match (&a.executor, &b.executor) {
            (StepExecutor::Agent { .. }, StepExecutor::Agent { .. })
            | (StepExecutor::Control, StepExecutor::Control) => true,
            (StepExecutor::Tool { tool_ref: l, .. }, StepExecutor::Tool { tool_ref: r, .. })
            | (
                StepExecutor::Workflow {
                    workflow_ref: l, ..
                },
                StepExecutor::Workflow {
                    workflow_ref: r, ..
                },
            ) => identity(l) == identity(r),
            _ => false,
        }
}

pub(crate) fn link_successor(old: &StepExecution, next: &mut StepExecution, continues: bool) {
    next.session_round = None;
    next.previous_execution_id = if old.started.is_some() {
        Some(old.id.clone())
    } else {
        old.previous_execution_id.clone()
    };
    next.step_session_id = if continues
        && next.workflow_instance_id == old.workflow_instance_id
        && next.node_id == old.node_id
    {
        old.step_session_id.clone()
    } else {
        None
    };
}

fn index(engine: &Engine, project: &str, execution: &StepExecution) -> Result<ResourceSnapshot> {
    let id = execution
        .step_session_id
        .as_deref()
        .ok_or_else(|| err("storage", "步骤会话身份缺失"))?;
    one(
        engine.store.as_ref(),
        "workflow_session_rounds",
        &json!([
            project,
            execution.workflow_instance_id,
            execution.node_id,
            id
        ])
        .to_string(),
    )
}

/// The Harness sessions of every round of `execution`'s step, newest first.
pub(crate) fn harness_sessions(
    engine: &Engine,
    project: &str,
    execution: &StepExecution,
    reads: &mut ReadSet,
) -> Result<Vec<Id>> {
    let mut sessions: Vec<Id> = execution.session_id.iter().cloned().collect();
    if execution.step_session_id.is_some() {
        let rows = index(engine, project, execution)?;
        *reads = reads.merge([version(&rows)])?;
        for row in rows
            .value
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .rev()
        {
            if let Some(id) = row["session_id"].as_str()
                && !sessions.iter().any(|known| known == id)
            {
                sessions.push(id.to_owned());
            }
        }
    }
    Ok(sessions)
}

fn ordered(rows: &ResourceSnapshot) -> Result<&[Value]> {
    let rounds = rows
        .value
        .as_ref()
        .and_then(Value::as_array)
        .ok_or_else(|| err("storage", "步骤历史索引缺失"))?;
    for (i, item) in rounds.iter().enumerate() {
        require(
            item["round"] == i + 1 && item["id"].is_string(),
            "步骤历史缺失或轮号冲突，请核对归档",
        )?;
    }
    Ok(rounds)
}

/// The round a new one follows. A plan change can restore the result of an earlier round
/// after a later one failed; the session still goes on from its last round.
fn latest_round(rounds: &[Value], previous: Option<&str>) -> Result<Id> {
    previous
        .filter(|id| rounds.iter().any(|round| round["id"] == *id))
        .and(rounds.last())
        .and_then(|round| round["id"].as_str())
        .map(str::to_owned)
        .ok_or_else(|| err("blocked", "上轮步骤证据缺失，不能继续原会话"))
}

pub(crate) fn begin_round(
    commit: &mut WorkflowCommit<'_>,
    resources: &WorkflowResources,
    next: &mut StepExecution,
) -> Result<()> {
    require(
        next.session_round.is_none()
            && next.workflow_instance_id == resources.record.id
            && next.node_id == resources.execution.node_id
            && next.started.is_some(),
        "步骤轮次已派发或执行身份无效",
    )?;
    if next.step_session_id.is_some() {
        let rows = index(commit.engine, &resources.instance.project_id, next)?;
        commit.witness([version(&rows)])?;
        let rounds = ordered(&rows)?;
        next.previous_execution_id =
            Some(latest_round(rounds, next.previous_execution_id.as_deref())?);
        next.session_round = Some(rounds.len() as u64 + 1);
        // A tool round or a failed Harness opening has no rendered Agent task.
        // Freeze the same public history before any execution can start.
        let prior = rounds
            .iter()
            .map(|row| summary(row, next, false))
            .collect::<Vec<_>>();
        next.runtime_context["step_session"] = json!({"id":next.step_session_id,"round":next.session_round,
            "previous_execution_id":next.previous_execution_id,"prior_rounds":prior});
    } else {
        next.step_session_id = Some(format!(
            "step-session:{}",
            configuration_hash(&(
                &resources.instance.project_id,
                &next.workflow_instance_id,
                &next.node_id,
                &next.id
            ))
        ));
        next.session_round = Some(1);
    }
    Ok(())
}

// Only conclusions and references cross a step boundary. The existing
// input port and exact field grants still decide which bodies can be read.
fn directory(instance: &ConfiguredWorkflowInstance, reader: Option<&StepDefinition>) -> Vec<Value> {
    instance
        .steps
        .iter()
        .map(|entry| {
            let definition = instance
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.node_id == entry.node_id);
            let mut value = json!({"step":entry.step,"execution_id":entry.id,"status":entry.status,
            "stage":definition.map(|d|&d.stage),"name":definition.map(|d|&d.name),
            "session_round":entry.session_round,"outputs":entry.outputs});
            let mut available = Vec::new();
            if let Some(step) = reader {
                for (port, binding) in &step.inputs {
                    if step.access.workspace_input_internal
                        && step.access.workspace_input.as_ref() == Some(port)
                    {
                        continue;
                    }
                    if let InputBinding::Source { source } = binding
                        && source.step == entry.step
                        && let Some(output) = entry.outputs.get(&source.port)
                    {
                        available
                            .push(json!({"input":port,"ids":[output],"pointer":source.pointer}));
                    }
                }
            }
            if !available.is_empty() {
                value["read_inputs"] = json!(available);
            }
            if let Some(failure) = &entry.failure {
                value["failure_code"] = json!(failure.code);
            }
            value
        })
        .collect()
}

fn readable(row: &Value, current: &StepExecution) -> bool {
    row["agent"] == json!(current.agent_revision_id)
        && row["plan_revision_id"] == current.plan_revision_id
        && row["contract_digest"] == current.contract_digest
        && row["input_digest"] == current.input_digest
}
fn summary(row: &Value, current: &StepExecution, can_read: bool) -> Value {
    let mut item = json!({"execution_id":row["id"],"round":row["round"],"status":row["status"],
        "input_digest":row["input_digest"],"outputs":row["outputs"]});
    if row["failure"].is_object() {
        item["failure"] = row["failure"].clone();
    } else {
        item["conclusion"] = row["reason"].clone();
    }
    for key in ["feedback", "calls"] {
        if row[key].as_array().is_some_and(|v| !v.is_empty()) {
            item[key] = row[key].clone();
        }
    }
    if readable(row, current) {
        if row["supplements"].as_array().is_some_and(|v| !v.is_empty()) {
            item["supplements"] = row["supplements"].clone();
        }
        if can_read && let Some(id) = row["id"].as_str() {
            item["read_id"] = json!(format!("{ROUND_PREFIX}{id}"));
        }
    } else {
        // A new assignment receives only work facts. The old Actor's prompts,
        // tool responses and private material are never part of its grant.
        item.as_object_mut().unwrap().remove("conclusion");
        if let Some(calls) = item["calls"].as_array_mut() {
            for call in calls {
                call.as_object_mut().unwrap().remove("message");
            }
        }
    }
    item
}

// Keep unresolved issues and actual writes inline even in long sessions.
// Only an authorized reader can move repeatable reads and large supplemental
// messages into the paged original. Never drop facts without a read handle.
fn prior_rounds(rows: &[Value], current: &StepExecution, can_read: bool) -> Vec<Value> {
    let mut prior = rows
        .iter()
        .map(|row| summary(row, current, can_read))
        .collect::<Vec<_>>();
    let mut remaining = 96 * 1024usize;
    for item in prior.iter_mut().rev() {
        let size = item.to_string().len();
        if size > remaining && item["read_id"].is_string() {
            if let Some(messages) = item.as_object_mut().unwrap().remove("supplements") {
                item["supplements_in_original"] = json!(messages.as_array().map(Vec::len));
            }
            if let Some(calls) = item["calls"].as_array_mut() {
                let count = calls.len();
                calls.retain(|call| {
                    call["status"] != "succeeded"
                        || !call["tool"]
                            .as_str()
                            .and_then(crate::handler_semantics)
                            .is_some_and(|handler| handler.read_only_agent_call)
                });
                let omitted = count - calls.len();
                if omitted > 0 {
                    item["reads_in_original"] = json!(omitted);
                }
            }
        }
        remaining = remaining.saturating_sub(size);
    }
    prior
}

pub(crate) fn refresh(
    commit: &mut WorkflowCommit<'_>,
    resources: &WorkflowResources,
    step: &StepDefinition,
    context: &mut Value,
) -> Result<()> {
    crate::workflow_delegation::attach_receipts(commit, resources, step, context)?;
    if resources.execution.step_session_id.is_some() {
        context["step_session"] = session_context(commit, resources, step)?;
    }
    if matches!(step.executor, StepExecutor::Agent { .. }) {
        context["step_inputs"] =
            step_inputs::guide(&resources.instance, step, &resources.execution)?;
    }
    // Answers given while the workflow runs. A step that starts or resumes later
    // reads them as they stand now, never the set an earlier round was given.
    let clarifications = match &commit.engine.domain_reader {
        Some(reader) => reader.step_context(commit.engine, &resources.instance.root_instance_id)?,
        None => None,
    };
    if let Some(fields) = context.as_object_mut() {
        fields.remove("clarifications");
        if let Some(current) = clarifications {
            fields.insert("clarifications".into(), current);
        }
    }
    if context["retry_instruction"].is_object() {
        let source = &context["retry_instruction"]["source_failure"];
        let mut correction = crate::workflow_recovery::correction_hint(step, source);
        correction["reuse"] = json!(reuse_guidance(
            context,
            resources.execution.rework.is_some()
        ));
        context["retry_instruction"]["correction"] = correction;
    }
    Ok(())
}

// Never synthesize read handles from prior ids or elevate a draft to an accepted output.
fn reuse_guidance(context: &Value, rework: bool) -> &'static str {
    if rework {
        "按返工指令核对原交付、评审依据与当前输入。沿用通过的部分，仅修正受影响项并验证相关依赖。"
    } else if context["retry_drafts"]
        .as_array()
        .is_some_and(|v| !v.is_empty())
    {
        "使用 retry_drafts 的原读取参数取得上轮草稿，保留与当前输入一致的部分。仅按失败定位修改并重新提交，不重复已完成操作。"
    } else if context["step_session"]["prior_rounds"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|r| r["read_id"].is_string()))
    {
        "从 step_session.prior_rounds 中有 read_id 的最近适用轮次读取原答复和回执，按失败原因补正，复用已验证内容。"
    } else {
        "优先使用当前授权的会话、工作区和回执。只补做缺失、已失效或受影响的工作，不推断未授权的历史内容。"
    }
}

#[test]
fn reuse_only_recommends_available_history() {
    let mut context = json!({"step_session":{"prior_rounds":[{"execution_id":"private"}]}});
    assert!(!reuse_guidance(&context, false).contains("read_id"));
    context["step_session"]["prior_rounds"][0]["read_id"] = json!("step-round:available");
    assert!(reuse_guidance(&context, false).contains("read_id"));
    context["retry_drafts"] = json!([{"id":"draft"}]);
    assert!(reuse_guidance(&context, false).contains("retry_drafts"));
    assert!(reuse_guidance(&context, true).contains("返工"));
}

fn session_context(
    commit: &mut WorkflowCommit<'_>,
    resources: &WorkflowResources,
    step: &StepDefinition,
) -> Result<Value> {
    let current = &resources.execution;
    let instance = &resources.instance;
    let can_read = step.access.tool_refs.iter().any(|id| {
        instance
            .plan
            .definitions
            .get(id)
            .is_some_and(|r| r.data["qualified_name"] == "workflow.outputs.read")
    });
    let mut prior = Vec::new();
    if current.session_round.is_some_and(|n| n > 1) {
        let rows = index(commit.engine, &instance.project_id, current)?;
        commit.witness([version(&rows)])?;
        let rounds = ordered(&rows)?;
        require(
            current.session_round == Some(rounds.len() as u64 + 1),
            "步骤历史在派发后发生变化",
        )?;
        prior = prior_rounds(rounds, current, can_read);
    }
    let mut result = json!({"id":current.step_session_id,"round":current.session_round,
        "previous_execution_id":current.previous_execution_id,
        "root_instance_id":instance.root_instance_id,"steps":directory(instance,can_read.then_some(step)),"prior_rounds":prior,
        "instructions":"Prior rounds are historical evidence. Before acting, check unresolved failures, feedback, counterexamples and actual effects. Reconcile unknown effects and reuse applied receipts. Only current authorization, input and decisions apply."});
    let ids = unresolved_rounds(&result["prior_rounds"]);
    if !ids.is_empty() {
        result["completion_check"] = json!({
            "execution_ids": ids,
            "instructions":"For status completed, include a top-level failure_resolutions object alongside status, summary and outputs. Use each listed execution_id as a key. Each value must contain exactly three non-empty strings: change, verification and result. A summary alone does not resolve failures. If still blocked, report the remaining issue without claiming completion."
        });
    }
    if can_read {
        result["history_read"] = json!({"tool":"workflow.outputs.read","arguments":{"ids":["<read_id>"],"offset":0,"max_bytes":65536},
            "instructions":"Use a prior_rounds read_id for that execution's transcript and receipts. Read entries marked supplements_in_original or reads_in_original before acting. Follow next_offset to the end. Drafts are unapproved."});
    }
    if can_read && crate::command_observations::available(instance, step) {
        result["command_observations"] = crate::command_observations::guidance();
    }
    if let Some(parent) = &instance.parent_execution_id {
        let owner = one(
            commit.engine.store.as_ref(),
            "workflow_execution_owner",
            parent,
        )?;
        commit.witness([version(&owner)])?;
        let id = text(owner.value.as_ref().unwrap_or(&Value::Null), "instance_id")?;
        let root = WorkflowHeaderFacts::read(commit.engine, &id)?;
        require(
            root.instance.project_id == instance.project_id
                && root.instance.root_instance_id == instance.root_instance_id,
            "父流程不属于当前工作范围",
        )?;
        let call = root.step(commit.engine, parent)?;
        commit.witness(call.reads.versions().iter().cloned())?;
        result["parent"] = json!({"instance_id":id,"execution_id":parent,"steps":directory(&root.instance,None),
            "rework_reason":call.execution.rework.as_ref().map(|r|&r.reason)});
    }
    Ok(result)
}

pub(crate) fn read_round(
    engine: &Engine,
    resources: &WorkflowResources,
    id: &str,
    params: &Value,
    reads: &mut ReadSet,
) -> Result<Value> {
    let current = &resources.execution;
    let instance = &resources.instance;
    let execution = id
        .strip_prefix(ROUND_PREFIX)
        .ok_or_else(|| err("invalid_params", "缺少步骤轮次编号"))?;
    require(
        params["pointer"].as_str().unwrap_or("").is_empty()
            && params["ids"].as_array().is_some_and(|v| v.len() == 1)
            && params["instance_id"]
                .as_str()
                .is_none_or(|s| s == current.workflow_instance_id),
        "步骤历史按当前实例逐轮读取",
    )?;
    let rows = index(engine, &instance.project_id, current)?;
    *reads = reads.merge([version(&rows)])?;
    let row = ordered(&rows)?
        .iter()
        .find(|row| row["id"] == execution && readable(row, current))
        .ok_or_else(|| {
            err(
                "permission_denied",
                "只能展开当前步骤在同一授权和输入下的历史轮次",
            )
        })?;
    require(
        row["round"].as_u64() < current.session_round
            && current.runtime_context["step_session"]["prior_rounds"]
                .as_array()
                .is_some_and(|a| {
                    a.iter()
                        .any(|r| r["read_id"] == id && r["execution_id"] == execution)
                }),
        "原轮次不属于当前派发冻结的步骤历史",
    )?;
    let mut data = row.clone();
    if let Some(session) = row["session_id"].as_str() {
        let source = one(
            engine.store.as_ref(),
            "workflow_round_messages",
            &json!([
                instance.project_id,
                current.workflow_instance_id,
                execution,
                session
            ])
            .to_string(),
        )?;
        *reads = reads.merge([version(&source)])?;
        let messages = source
            .value
            .ok_or_else(|| err("not_found", "原轮次消息缺失"))?;
        require(
            row["turn_id"].is_null()
                || messages
                    .as_array()
                    .is_some_and(|m| m.iter().any(|v| v["turn_id"] == row["turn_id"])),
            "原轮次消息不可用，请核对归档",
        )?;
        data["messages"] = messages;
    }
    let bindings = data["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|msg| msg["session_id"].as_str().map(str::to_owned))
        .collect::<std::collections::BTreeSet<_>>();
    for call in data["calls"].as_array_mut().into_iter().flatten() {
        let source = one(engine.store.as_ref(), "governance", &text(call, "id")?)?;
        *reads = reads.merge([version(&source)])?;
        let record = restored(engine, &source)?;
        let request = &record.data["request"];
        require(
            record.r#type == "platform_call"
                && record.scope == resources.record.scope
                && request["caller"]["execution_id"] == execution
                && request["instance_id"] == current.workflow_instance_id
                && request["caller"]["session_id"]
                    .as_str()
                    .is_some_and(|s| bindings.contains(s)),
            "原工具回执不属于该轮次",
        )?;
        // Do not recursively expand earlier history or supplemental material reads.
        if record.name != "workflow.outputs.read" {
            call["receipt"] = record.data["receipt"].clone();
        }
    }
    let mut chunk = crate::orchestration::read_chunk(&data, params)?;
    chunk["id"] = json!(id);
    Ok(chunk)
}

// Older Hosts reported missing Docker images as generic validation blocks.
// Only the original pre-admission failure, after a negative reconciliation,
// can take the same bounded retry path as runtime_image_unavailable.
fn legacy_image_preflight(f: &WorkflowFailure, call: Option<&str>) -> bool {
    call.is_none()
        && f.code == "blocked"
        && f.kind == ExecutionFailureKind::Technical
        && f.effect == ExecutionFailureEffect::NotApplied
        && f.message
            == "所选运行时镜像不可用；固定安装不会自动替换（已核实本次执行未生效、未产生副作用，可直接重试）"
}

pub(crate) fn deterministic(code: &str, manual_retry: bool) -> bool {
    // These may reflect a temporary handler, model or service failure.
    // Real validation runs again under the frozen contract.
    if manual_retry
        && matches!(
            code,
            "blocked" | "output_invalid" | "domain_handler_rejected"
        )
    {
        return false;
    }
    matches!(
        code,
        "schema_validation"
            | "invalid_params"
            | "output_invalid"
            | "domain_handler_rejected"
            | "invalid_input"
            | "invalid_request"
            | "invalid_configuration"
            | "scope_violation"
            | "blocked"
    )
}

/// Validation feedback and wording of a retry are not evidence that a failed
/// operation has changed. A technical/transient rejection can be retried, and so
/// can a refusal by the Host that ran before this one: a wrong verdict of the
/// platform is corrected by a new program, never by new arguments.
pub(crate) fn guard_tool_retry(
    resources: &WorkflowResources,
    step: &StepDefinition,
    manual_retry: bool,
) -> Result<()> {
    let StepExecutor::Tool { tool_ref, .. } = &step.executor else {
        return Ok(());
    };
    let e = &resources.execution;
    // A failure settled by reconciling the original call names no end.
    let judged_anew =
        manual_retry || crate::controller_updates::before_this_host(e.finished.or(e.started));
    if let Some(failure) = &e.failure {
        let repeatable = resources
            .instance
            .plan
            .definitions
            .get(tool_ref)
            .and_then(|tool| crate::handler_registry::stored_definition_semantics(&tool.data))
            .is_some_and(|semantics| {
                semantics.read_only_agent_call || semantics.reports_external_verification_failure
            });
        if failure.effect == ExecutionFailureEffect::Applied && !repeatable {
            return Err(err(
                "operation_already_applied",
                format!("操作已生效，不会重复执行。原回执为 {}", failure.source_ref),
            ));
        }
        if failure.effect == ExecutionFailureEffect::NotApplied
            && deterministic(&failure.code, judged_anew)
            && !legacy_image_preflight(failure, e.tool_call_id.as_deref())
        {
            return Err(err(
                "duplicate_repair_action",
                format!(
                    "冻结工具参数已被拒绝，须先修正输入或依据：{}",
                    failure.message
                ),
            ));
        }
    }
    Ok(())
}

fn repeated_operation(
    rows: &[Value],
    basis: &str,
    read_only: bool,
    retry_execution: Option<&str>,
) -> Option<Error> {
    for prior in rows {
        let manual_retry = retry_execution.is_some_and(|id| prior["execution_id"] != id);
        let Some(original) = prior["call_id"].as_str() else {
            return Some(err(
                "needs_reconciliation",
                "原始工具意图缺少调用编号，请核对回执",
            ));
        };
        if !read_only {
            if prior["effect"] == "applied" || prior["status"] == "succeeded" {
                return Some(err(
                    "operation_already_applied",
                    format!(
                        "原操作已生效，仅补交结果。原回执 {original}，摘要 {}",
                        prior["receipt_digest"]
                    ),
                ));
            }
            if manual_retry
                && prior["status"] == "cancelled"
                && prior["retry_abandoned_by"].is_string()
            {
                // The original local grant was revoked by an explicit retry.
                // Keep checking earlier attempts for a successful write.
                continue;
            }
            if prior["effect"] != "not_applied"
                || !matches!(prior["status"].as_str(), Some("failed" | "cancelled"))
            {
                return Some(err(
                    "needs_reconciliation",
                    format!("原操作 {original} 仍在执行或结果未知，须先核对原回执"),
                ));
            }
        }
        let error = &prior["error"];
        let code = error["code"].as_str().unwrap_or("");
        let judged_anew =
            manual_retry || crate::controller_updates::before_this_host(prior["at"].as_u64());
        if (deterministic(code, judged_anew)
            || code == "dispatch_failed"
                && error["message"]["code"]
                    .as_str()
                    .is_some_and(|code| deterministic(code, judged_anew)))
            && (code == "schema_validation" || prior["basis"] == basis)
        {
            return Some(err(
                "duplicate_repair_action",
                format!(
                    "原工具请求 {original} 已拒绝，参数或事实未改变。请修正后再提交。{}",
                    error["message"]
                        .as_str()
                        .unwrap_or(code)
                        .chars()
                        .take(1024)
                        .collect::<String>()
                ),
            ));
        }
    }
    None
}

/// The request and its read-set are committed together before any external
/// dispatch. The predicate also sees requests still awaiting their first receipt.
pub(crate) fn guard_operation(
    engine: &Engine,
    resources: &WorkflowResources,
    request: &PlatformToolRequest,
    reads: &mut ReadSet,
    source: &mut Value,
    rejection: &mut Option<Error>,
) -> Result<()> {
    let e = &resources.execution;
    let Some(session) = e.step_session_id.as_deref() else {
        return Ok(());
    };
    let operation = if rejection
        .as_ref()
        .is_none_or(|error| error.code == "schema_validation")
        && let Some((digest, error)) =
            crate::workflow_lint::invalid_call(&resources.instance, e, request)
    {
        *rejection = Some(error);
        digest
    } else {
        configuration_hash(&(&request.definition_ref, &request.arguments))
    };
    let grants = one(engine.store.as_ref(), "workflow_material_inputs", &e.id)?;
    let materials: std::collections::BTreeSet<_> = grants
        .value
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|row| configuration_hash(&row["data"]["material"]))
        .collect();
    *reads = reads.merge([version(&grants)])?;
    let mut delegation = 0;
    if request.definition.qualified_name == "workflow.delegation.offer" {
        let key = concurrency::ResourceKey::extension_state(
            crate::workflow_delegation::NAMESPACE,
            &format!("root:{}", resources.instance.root_instance_id),
        );
        let state = one(engine.store.as_ref(), &key.kind, &key.id)?;
        delegation = state.revision;
        *reads = reads.merge([version(&state)])?;
    }
    let basis = configuration_hash(&(
        &e.input_digest,
        &e.contract_digest,
        &e.plan_revision_id,
        &materials,
        delegation,
    ));
    let history = one(
        engine.store.as_ref(),
        "workflow_operation_attempts",
        &json!([
            resources.instance.project_id,
            resources.record.id,
            session,
            operation
        ])
        .to_string(),
    )?;
    *reads = reads.merge([version(&history)])?;
    let attempts = history
        .value
        .as_ref()
        .and_then(Value::as_array)
        .ok_or_else(|| err("storage", "原工具操作记录不可核对"))?;
    let manual_retry = if let Some(previous) = &e.retry_of {
        let selected = one(
            engine.store.as_ref(),
            "workflow_reconciliation_latest",
            previous,
        )?;
        *reads = reads.merge([version(&selected)])?;
        selected.value.as_ref().is_some_and(|row| {
            let data = &row["data"];
            data["issuer"] == "kernel_reconciliation"
                && data["actor"]["kind"] == "human"
                && data["retry_requested"] == true
                && data["retry_execution_id"] == e.id
                && data["instance_id"] == resources.record.id
        })
    } else {
        false
    };
    source["step_session_id"] = json!(session);
    source["session_round"] = json!(e.session_round);
    source["operation_basis"] = json!(basis);
    if rejection
        .as_ref()
        .is_none_or(|error| error.code == "schema_validation")
        && let Some(duplicate) = repeated_operation(
            attempts,
            &basis,
            request.read_only_call(),
            manual_retry.then_some(e.id.as_str()),
        )
    {
        // A locally denied duplicate cannot itself become a future effect.
        source["suppressed_digest"] = json!(operation);
        *rejection = Some(duplicate);
    } else {
        source["operation_digest"] = json!(operation);
    }
    Ok(())
}

fn unresolved(e: &StepExecution) -> Vec<&str> {
    unresolved_rounds(&e.runtime_context["step_session"]["prior_rounds"])
}

fn unresolved_rounds(prior: &Value) -> Vec<&str> {
    let mut ids = Vec::new();
    for row in prior.as_array().into_iter().flatten() {
        if row["status"] == "completed" {
            ids.clear();
        } else if row["failure"].is_object()
            && !not_its_doing(&row["failure"])
            && let Some(id) = row["execution_id"].as_str()
        {
            ids.push(id);
        }
    }
    ids
}

/// The model never saw that request, or the Host stopped in the middle of the turn, so the Agent
/// has nothing to correct or explain.
fn not_its_doing(failure: &Value) -> bool {
    failure["code"]
        .as_str()
        .is_some_and(crate::workflow_recovery::cut_off)
        || failure["effect"] == "not_applied"
            && matches!(
                failure["code"].as_str(),
                Some("rate_limited" | "authentication_required" | "provider_balance")
            )
}

/// A completion must explain what was fixed and actually rechecked for each
/// open failure. This is an Agent report, never an approval or a tool receipt.
pub(crate) fn repair_contract(e: &StepExecution, contract: &mut Value) {
    let ids = unresolved(e);
    if ids.is_empty() {
        return;
    }
    let shape = json!({"type":"object","required":["change","verification","result"],"additionalProperties":false,
        "properties":{"change":{"type":"string","pattern":r"\S"},
        "verification":{"type":"string","pattern":r"\S"},"result":{"type":"string","pattern":r"\S"}}});
    let fields = ids
        .iter()
        .map(|id| (id.to_string(), shape.clone()))
        .collect::<serde_json::Map<_, _>>();
    contract["properties"]["failure_resolutions"] = json!({"type":"object","properties":fields,"required":ids,"additionalProperties":false,
        "description":"For each unresolved execution give the concrete correction, recheck and observed result. If still blocked, use blocked or needs_manager and state the remaining issue."});
    contract["allOf"].as_array_mut().unwrap().push(json!({"if":{"properties":{"status":{"const":"completed"}}},"then":{"required":["failure_resolutions"]}}));
    let instructions = contract["instructions"].as_str().unwrap_or("");
    contract["instructions"] = json!(format!(
        "{instructions} For completed include failure_resolutions for every execution named in its required list."
    ));
}

pub(crate) fn check_round_output(
    instance: &ConfiguredWorkflowInstance,
    e: &StepExecution,
    raw: &str,
    parsed: &mut crate::agent_output::AgentOutput,
) -> Result<()> {
    if parsed.value["status"] == "completed"
        && parsed.value["outputs"].get("failure_resolutions").is_some()
        && !unresolved(e).is_empty()
        && instance
            .plan
            .document
            .steps
            .iter()
            .any(|step| step.key == e.step && !step.outputs.contains_key("failure_resolutions"))
        && !parsed.close_outputs_before_resolutions(raw)
    {
        return Err(err(
            "output_invalid",
            "failure_resolutions 位于错误的 outputs.failure_resolutions。先闭合 outputs 对象，再把 failure_resolutions 与 status、summary、outputs 同级提交，保留已写的逐项修复说明。",
        ));
    }
    if parsed.value["outputs"]
        .as_object()
        .is_some_and(|ports| ports.len() > 1)
        && let Some(step) = instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == e.step)
        && step.outputs.len() == 1
        && let Some((port, contract)) = step.outputs.iter().next()
        && let Some(delivery) = instance.plan.definitions.get(&contract.delivery_ref)
    {
        parsed.settle_fields_beside_port(raw, port, &delivery.data["content_schema"]);
    }
    verify_resolutions(e, &parsed.value)
}

fn verify_resolutions(e: &StepExecution, result: &Value) -> Result<()> {
    let ids = unresolved(e);
    if ids.is_empty()
        || result["status"] != "completed"
        || result["summary"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty())
    {
        return Ok(());
    }
    let resolutions = &result["failure_resolutions"];
    for id in &ids {
        let item = &resolutions[*id];
        if !item.as_object().is_some_and(|row| row.len() == 3)
            || !["change", "verification", "result"]
                .iter()
                .all(|field| item[*field].as_str().is_some_and(|s| !s.trim().is_empty()))
        {
            return Err(err(
                "output_invalid",
                format!(
                    "failure_resolutions.{id} 需要逐项提交 change、verification 和 result，仍受阻请说明阻塞原因"
                ),
            ));
        }
    }
    if resolutions
        .as_object()
        .is_none_or(|rows| rows.len() != ids.len())
    {
        return Err(err(
            "output_invalid",
            "failure_resolutions 包含当前会话以外的执行",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_proven_legacy_image_failure_is_retryable_without_changing_arguments() {
        assert!(!deterministic("runtime_image_unavailable", false));
        assert!(deterministic("blocked", false));
        assert!(deterministic("schema_validation", false));
        let mut failure = WorkflowFailure {
            code:"blocked".into(),
            message:"所选运行时镜像不可用；固定安装不会自动替换（已核实本次执行未生效、未产生副作用，可直接重试）".into(),
            source_ref:"intent".into(),
            kind:ExecutionFailureKind::Technical,
            effect:ExecutionFailureEffect::Unknown,
        };
        assert!(!legacy_image_preflight(&failure, None));
        failure.effect = ExecutionFailureEffect::NotApplied;
        assert!(legacy_image_preflight(&failure, None));
        assert!(!legacy_image_preflight(&failure, Some("call")));
        failure.message = "参数不符合约束".into();
        assert!(!legacy_image_preflight(&failure, None));
    }

    use super::*;
    fn current() -> StepExecution {
        let step:StepDefinition=serde_json::from_value(json!({"key":"work","name":"Work","node_id":"node","stage":"do","executor":{"type":"agent"}})).unwrap();
        let mut current = crate::workflow_start::queued_execution(
            "root",
            "workflow:1",
            &step,
            "current".into(),
            "/work".into(),
        );
        current.step_session_id = Some("session".into());
        current.agent_revision_id = Some("agent:1".into());
        current.input_digest = "input".into();
        current.plan_revision_id = "plan".into();
        current
    }

    #[test]
    fn step_session_keeps_early_feedback_beyond_the_repair_window_and_requires_each_result() {
        let mut e = current();
        let mut history = vec![];
        for round in 1..=20 {
            let row = json!({"id":format!("old-{round}"),"round":round,
                "agent":"agent:1","input_digest":"input","plan_revision_id":"plan","contract_digest":e.contract_digest,
                "status":"failed","failure":{"code":"output_invalid","effect":"applied","message":"missing field"},
                "feedback":[{"reason":format!("counterexample-{round}")}],"calls":[{"id":"call","effect":"applied"}]});
            history.push(row);
        }
        history[0]["supplements"] = json!(["a".repeat(50_000), "b".repeat(50_000)]);
        let history = prior_rounds(&history, &e, true);
        e.runtime_context = json!({"step_session":{"prior_rounds":history}});
        assert_eq!(history[0]["feedback"][0]["reason"], "counterexample-1");
        assert_eq!(history[0]["read_id"], "step-round:old-1");
        assert_eq!(history[0]["supplements_in_original"], 2);
        assert_eq!(history[0]["calls"][0]["effect"], "applied");
        assert!(history[0]["supplements"].is_null());
        let mut schema = json!({"allOf":[]});
        repair_contract(&e, &mut schema);
        assert_eq!(
            schema["properties"]["failure_resolutions"]["required"]
                .as_array()
                .unwrap()
                .len(),
            20
        );
        let mut result =
            json!({"status":"completed","summary":"submitted results","failure_resolutions":{}});
        for round in 2..=20 {
            result["failure_resolutions"][format!("old-{round}")] =
                json!({"change":"corrected","verification":"ran validation","result":"valid"});
        }
        assert!(
            verify_resolutions(&e, &result)
                .unwrap_err()
                .message
                .contains("old-1")
        );
        result["failure_resolutions"]["old-1"] =
            json!({"change":"field supplied","verification":"checked schema","result":"valid"});
        verify_resolutions(&e, &result).unwrap();
    }

    #[test]
    fn step_session_does_not_grant_old_dialogue_after_assignment_or_input_changes() {
        let e = current();
        let mut row = json!({"id":"old","round":1,"agent":"agent:1","input_digest":"input","plan_revision_id":"plan",
            "contract_digest":e.contract_digest,"supplements":["private message"],"calls":[{"id":"tool","message":"private detail"}]});
        assert!(readable(&row, &e));
        assert!(summary(&row, &e, false)["read_id"].is_null());
        for field in [
            "agent",
            "input_digest",
            "contract_digest",
            "plan_revision_id",
        ] {
            let original = row[field].take();
            row[field] = json!("changed");
            let view = summary(&row, &e, true);
            assert!(view["read_id"].is_null());
            assert!(!view.to_string().contains("private"));
            row[field] = original;
        }
        let mut queued = e.clone();
        queued.workflow_instance_id = "parallel".into();
        link_successor(&e, &mut queued, true);
        assert!(queued.step_session_id.is_none());
        let mut replacement = e.clone();
        link_successor(&e, &mut replacement, false);
        assert!(replacement.step_session_id.is_none());
    }

    #[test]
    fn a_round_after_a_restored_result_follows_the_last_round_of_the_session() {
        let rounds = [json!({"id":"accepted"}), json!({"id":"failed-later"})];
        let next = |previous: Option<&str>| latest_round(&rounds, previous);
        assert_eq!(next(Some("failed-later")).unwrap(), "failed-later");
        assert_eq!(next(Some("accepted")).unwrap(), "failed-later");
        assert_eq!(next(Some("unknown")).unwrap_err().code, "blocked");
        assert_eq!(next(None).unwrap_err().code, "blocked");
    }

    #[test]
    fn step_session_operation_guard_reconciles_effects_and_permits_actual_corrections() {
        let mut row = json!({"call_id":"original","effect":"not_applied","basis":"frozen","status":"failed",
            "error":{"code":"invalid_params","message":"missing required field"}});
        let check = |row: &Value, basis: &str, read_only: bool| {
            repeated_operation(std::slice::from_ref(row), basis, read_only, None).map(|e| e.code)
        };
        assert_eq!(
            check(&row, "frozen", false).as_deref(),
            Some("duplicate_repair_action")
        );
        assert_eq!(check(&row, "updated-material", false), None);
        row["error"]["code"] = json!("schema_validation");
        assert_eq!(
            check(&row, "updated-material", false).as_deref(),
            Some("duplicate_repair_action")
        );
        assert!(repeated_operation(&[row.clone()], "frozen", false, Some("retry")).is_some());
        for code in ["blocked", "output_invalid", "domain_handler_rejected"] {
            row["error"]["code"] = json!(code);
            assert!(check(&row, "frozen", false).is_some());
            assert!(repeated_operation(&[row.clone()], "frozen", false, Some("retry")).is_none());
        }
        row["error"]["code"] = json!("storage_busy");
        assert_eq!(check(&row, "frozen", false), None);
        row["effect"] = json!("unknown");
        assert_eq!(
            check(&row, "new", false).as_deref(),
            Some("needs_reconciliation")
        );
        let retired = json!({"call_id":"lost","effect":"unknown","status":"cancelled","retry_abandoned_by":"request"});
        assert!(check(&retired, "frozen", false).is_some());
        assert!(
            repeated_operation(
                std::slice::from_ref(&retired),
                "frozen",
                false,
                Some("retry")
            )
            .is_none()
        );
        row["effect"] = json!("applied");
        assert_eq!(
            repeated_operation(&[retired, row.clone()], "frozen", false, Some("retry"))
                .unwrap()
                .code,
            "operation_already_applied"
        );
        row["status"] = json!("succeeded");
        assert_eq!(
            check(&row, "new", false).as_deref(),
            Some("operation_already_applied")
        );
        assert_eq!(check(&row, "frozen", true), None);
    }
}
