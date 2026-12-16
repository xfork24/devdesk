//! A controller commits the very same durable outbox and completion barrier as
//! a step. Only the host can resolve a logical service to a destination.
use super::*;
use crate::{text, workflow_commits::WorkflowCommit, workflow_resources::WorkflowResources};
use devdesk_domain::{StepExecutor, WorkflowController};

pub(crate) fn execute(
    engine: &Engine,
    controller: &WorkflowController,
    authority: ReadSet,
    command_id: String,
    fingerprint: String,
    args: &Value,
) -> Result<Value> {
    let root = controller
        .root_instance_id
        .as_deref()
        .ok_or_else(|| err("invalid_scope", "当前主管没有根流程"))?;
    let member = WorkflowHeaderFacts::read(engine, root)?;
    let workflow = &member.instance;
    require(
        workflow.root_instance_id == root
            && workflow.project_id == controller.project_id
            && workflow.owner_id == controller.owner_id
            && !workflow.cancel_requested
            && !workflow.paused
            && !matches!(
                workflow.status,
                StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
            ),
        "只能调度当前主管负责的活动工作流",
    )?;
    let authority = authority.merge([version(&member.header)])?;
    let action = text(args, "action")?;
    if matches!(action.as_str(), "answer" | "cancel") {
        let id = text(args, "delegation_id")?;
        let row = engine
            .store
            .read_resources(&[key(&format!("out:{id}"))])?
            .remove(0);
        let mut ticket = value(&row);
        require(
            ticket["service_origin"].is_object()
                && ticket["root"] == root
                && ticket["id"] == id
                && args["expected_revision"] == row.revision,
            "需要当前工作流的服务调用及其最新修订",
        )?;
        let actor = format!("controller:{command_id}");
        if action == "answer" {
            require(
                ticket["status"] == "waiting_input"
                    && ticket["question"]["allow_supervisor"] == true
                    && ticket["question"]["id"] == args["question_id"]
                    && ticket["plan_revision"] == workflow.active_plan_revision_id,
                "原问题已变化或未授权主管答复",
            )?;
            ticket["answer"] = json!({"question_id":args["question_id"],"input":text(args,"answer")?,
                "subject":actor,"evidence":text(args,"evidence")?,"intent":"supplement","materials":[]});
            ticket["status"] = json!("answer_pending");
        } else {
            require(
                matches!(
                    ticket["status"].as_str(),
                    Some(
                        "offered"
                            | "running"
                            | "blocked"
                            | "waiting_input"
                            | "answer_pending"
                            | "failed"
                            | "reported"
                    )
                ),
                "调用已结束或正在停止",
            )?;
            ticket["reason"] = json!(text(args, "reason")?);
            ticket["operator"] = json!(actor);
            ticket["status"] = json!("cancelling");
        }
        let job = engine
            .store
            .read_resources(&[key(&format!("job:{id}"))])?
            .remove(0);
        return Ok(engine
            .store
            .commit_changes(&PreparedChangeSet {
                command_id,
                fingerprint,
                read_set: authority.merge([version(&row), version(&job)])?,
                result: json!({"delegation_id":id,"status":ticket["status"]}),
                changes: vec![put(&row, ticket), put(&job, json!(id))],
                time: now() as i64,
            })?
            .result);
    }
    require(
        matches!(action.as_str(), "call" | "catalog"),
        "未知服务调度动作",
    )?;
    let parent = get(engine, &format!("parent:{}", workflow.owner_id))?;
    if parent.is_some() {
        if action == "catalog" {
            return Ok(
                json!({"items":[],"route":"parent","guidance":"在原步骤 needs_input 追问，不再发起独立服务"}),
            );
        }
        return Err(err("permission_denied", "受托工作请沿原委托追问"));
    }
    let reader = engine
        .domain_reader
        .as_ref()
        .ok_or_else(|| err("unsupported", "当前项目没有服务目录"))?;
    let binding = reader.workflow_service_catalog(&member, args)?;
    if action == "catalog" {
        return Ok(binding);
    }
    let step = workflow
        .steps
        .iter()
        .find(|s| s.id == args["execution_id"])
        .ok_or_else(|| err("invalid_scope", "需绑定原根流程的实际步骤 execution_id"))?;
    require(
        !step.node_id.is_empty()
            && workflow.plan.document.steps.iter().any(|definition| {
                definition.node_id == step.node_id
                    && matches!(definition.executor, StepExecutor::Agent { .. })
            })
            && matches!(
                step.status,
                StepExecutionStatus::Queued
                    | StepExecutionStatus::WaitingInput
                    | StepExecutionStatus::Failed
            ),
        "请在派发岗位前或原岗位待补充、待恢复时委托服务",
    )?;
    let number = |key: &str| {
        args[key]
            .as_u64()
            .ok_or_else(|| err("invalid_params", format!("缺少整数 {key}")))
    };
    let spec = Offer {
        destination: text(&binding, "destination")?,
        entry: text(args, "service")?,
        request_key: text(args, "request_key")?,
        revision: number("revision")?,
        data: json!({"service":args["service"],"version":number("version")?,"input":args["input"],
            "materials":binding["materials"]}),
        deadline: args
            .get("deadline")
            .map(|_| number("deadline"))
            .transpose()?,
        budget: args.get("budget").map(|_| number("budget")).transpose()?,
        target_host: None,
    };
    match prepare_intent(
        engine,
        &member,
        step,
        spec,
        Some(&binding["origin"]),
        |_| Ok(None),
    )? {
        PreparedOffer::Replay(v) => Ok(v),
        PreparedOffer::Commit(mut c) => {
            c.read_set = c.read_set.merge(authority.versions().iter().cloned())?;
            Ok(engine.store.commit_changes(&c)?.result)
        }
    }
}

/// A stop releases this one service barrier only once the host has reconciled
/// the child tree. A concurrent replacement must keep its own pending entry.
pub fn finish_service_stop(engine: &Engine, row: &ExtensionRecord, proof: Value) -> Result<()> {
    let mut ticket = row.value.clone();
    let id = text(&ticket, "id")?;
    let root = text(&ticket, "root")?;
    let rows = engine.store.read_resources(&[
        key(&row.key),
        key(&format!("root:{root}")),
        key(&format!("job:{id}")),
    ])?;
    require(
        ticket["service_origin"].is_object()
            && row.revision == rows[0].revision
            && value(&rows[0]) == ticket
            && proof["stopped"] == true,
        "原调用或停止凭证不匹配",
    )?;
    let mut gate = value(&rows[1]);
    gate["pending"]
        .as_array_mut()
        .ok_or_else(|| err("storage", "缺少委托等待"))?
        .retain(|v| v != &id);
    ticket["status"] = json!("cancelled");
    ticket["stop_receipt"] = proof;
    engine.store.commit_changes(&PreparedChangeSet {
        command_id: format!("service-stop:{id}"),
        fingerprint: configuration_hash(&ticket),
        read_set: ReadSet::new(rows.iter().map(version).collect())?,
        changes: vec![put(&rows[0], ticket), put(&rows[1], gate)],
        result: json!({"delegation_id":id,"status":"cancelled"}),
        time: now() as i64,
    })?;
    Ok(())
}

/// Check at dispatch, not just when constructing the first turn. This is
/// also the source for readiness, phase selection and the controller wait.
/// Witness the empty index too, fencing a concurrent service offer.
pub(crate) fn guard_dispatch(
    commit: &mut WorkflowCommit<'_>,
    resources: &WorkflowResources,
) -> Result<()> {
    if pending_for_step(commit, resources)? {
        return Err(err(
            "delegation_pending",
            "正在等待原服务返回或签收，完成后将自动派发",
        ));
    }
    Ok(())
}

// Keep the original execution current while its service is running. The
// signature/adoption guard is bound to that exact execution, even after a
// retry was requested. Never create a second offer from the retry path.
pub(crate) fn pending_for_step(
    commit: &mut WorkflowCommit<'_>,
    resources: &WorkflowResources,
) -> Result<bool> {
    let root = &resources.instance.root_instance_id;
    if resources.record.id != *root {
        return Ok(false);
    }
    let index = commit
        .engine
        .store
        .read_resources(&[key(&format!("root:{root}"))])?
        .remove(0);
    commit.witness([version(&index)])?;
    let data = value(&index);
    let pending = data["pending"].as_array();
    for item in data["latest_by_key"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
    {
        if item["node"] != resources.execution.node_id
            || item["member"] != resources.record.id
            || !pending.is_some_and(|ids| ids.contains(&item["id"]))
        {
            continue;
        }
        let id = text(item, "id")?;
        let receipt = commit
            .engine
            .store
            .read_resources(&[key(&format!("out:{id}"))])?
            .remove(0);
        commit.witness([version(&receipt)])?;
        let ticket = value(&receipt);
        require(
            ticket["root"] == *root
                && ticket["id"] == id
                && ticket["member"] == resources.record.id
                && ticket["node"] == resources.execution.node_id,
            "原委托与本次步骤不匹配",
        )?;
        if !matches!(ticket["status"].as_str(), Some("accepted" | "cancelled")) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Return only the adopted result of the same node, also on its successor
/// execution. Never pass pending work, raw prompts or the other project's state.
pub(crate) fn attach_service_results(
    commit: &mut WorkflowCommit<'_>,
    resources: &WorkflowResources,
    context: &mut Value,
) -> Result<()> {
    let root = &resources.instance.root_instance_id;
    if resources.record.id != *root {
        return Ok(());
    }
    let index = commit
        .engine
        .store
        .read_resources(&[key(&format!("root:{root}"))])?
        .remove(0);
    if let Some(object) = context.as_object_mut() {
        object.remove("service_results");
    }
    let mut results = vec![];
    let data = value(&index);
    for item in data["latest_by_key"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
    {
        if item["node"] != resources.execution.node_id || item["member"] != resources.record.id {
            continue;
        }
        let id = text(item, "id")?;
        let receipt = commit
            .engine
            .store
            .read_resources(&[key(&format!("out:{id}"))])?
            .remove(0);
        let ticket = value(&receipt);
        commit.witness([version(&index), version(&receipt)])?;
        if ticket["status"] == "cancelled" {
            continue;
        }
        require(
            ticket["status"] == "accepted"
                && ticket["root"] == *root
                && ticket["id"] == id
                && ticket["node"] == resources.execution.node_id
                && ticket["member"] == resources.record.id
                && ticket["report_digest"] == configuration_hash(&ticket["report"]),
            "请先核对并签收该步骤的服务委托，或查实取消",
        )?;
        results.push(
            json!({"delegation_id":id,"report_digest":ticket["report_digest"],
            "service":ticket["service_origin"]["service"],"result":ticket["report"]["result"],
            "files":ticket["report"]["files"]}),
        );
    }
    if !results.is_empty() {
        context["service_results"] = json!(results);
    }
    Ok(())
}
