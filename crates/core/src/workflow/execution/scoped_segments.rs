//! Operator leases reserve exact executions. Only the named peer can propose
//! their priority. A message never carries a command or a Human signature.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Planner {
    session_id: Id,
    expires_at: u64,
    max_operations: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Schedule {
    revision: u64,
    order: Vec<Id>,
    reason: String,
}

fn slot(engine: &Engine, root: &WorkflowHeaderFacts, node: &str) -> Result<ResourceSnapshot> {
    let id = format!(
        "segment-slot:{}",
        configuration_hash(&(&root.record.id, node))
    );
    one(engine.store.as_ref(), "governance", &id)
}

fn holder(
    commit: &mut WorkflowCommit<'_>,
    root: &WorkflowHeaderFacts,
    node: &str,
) -> Result<Option<Id>> {
    let row = slot(commit.engine, root, node)?;
    commit.witness([version(&row)])?;
    let Some(id) = row
        .value
        .as_ref()
        .and_then(|r| r["data"]["segment_id"].as_str())
    else {
        return Ok(None);
    };
    let lease = one(commit.engine.store.as_ref(), "governance", id)?;
    let record = restored(commit.engine, &lease)?;
    commit.witness([version(&lease)])?;
    require(
        record.r#type == "workflow_segment"
            && record.definition_id == root.record.id
            && record.data["scope"].is_object(),
        "调度租约与工作不符",
    )?;
    Ok((record.data["status"] != "completed").then(|| id.to_owned()))
}

// A prepared change carries even an *absent* slot in its activation read set.
// This covers a competing allocation between preview and activation.
pub(crate) fn guard_scope_change(
    commit: &mut WorkflowCommit<'_>,
    root: &WorkflowHeaderFacts,
    preview: &crate::workflow_change_preview::NativePreview,
) -> Result<()> {
    for e in &root.instance.steps {
        if (preview.footprint.get("runtime_change").is_some()
            && e.status == StepExecutionStatus::Queued)
            || preview.affected.contains(&e.step)
            || preview.budget_updates.contains(&e.step)
            || preview.aggregation_updates.contains(&e.step)
            || preview.bypassed.contains(&e.step)
            || preview.waivers.iter().any(|(id, _)| id == &e.node_id)
        {
            require(
                holder(commit, root, &e.node_id)?.is_none(),
                "变更涉及已委托节点，请先核对并收回对应子图",
            )?;
        }
    }
    Ok(())
}

pub(crate) fn guard_scope_action(
    commit: &mut WorkflowCommit<'_>,
    root: &WorkflowHeaderFacts,
) -> Result<()> {
    if !matches!(
        commit.method,
        "workflow.step.dispatch"
            | "workflow.step.accept"
            | "workflow.step.retry"
            | "workflow.step.rework"
            | "workflow.step.input"
    ) {
        return Ok(());
    }
    let p = &commit.command.payload;
    let Some(key) = p["execution_id"]
        .as_str()
        .or_else(|| p["step"].as_str())
        .or_else(|| p["node_id"].as_str())
    else {
        return Ok(());
    };
    let e = root
        .instance
        .steps
        .iter()
        .find(|s| s.id == key || s.step == key || s.node_id == key)
        .ok_or_else(|| err("not_found", "原步骤不存在"))?;
    if let Some(id) = holder(commit, root, &e.node_id)? {
        require(
            matches!(commit.context.actor(), WorkflowActor::Segment{authorization_id} if authorization_id==&id),
            "此节点已交给独立调度者，请先按原租约接管",
        )?;
    }
    Ok(())
}

fn frozen(root: &WorkflowHeaderFacts, nodes: &BTreeSet<Id>) -> BTreeMap<Id, Value> {
    root.instance
        .steps
        .iter()
        .filter(|e| nodes.contains(&e.node_id))
        .map(|e| {
            (
                e.step.clone(),
                json!({"node_id":e.node_id,"execution_id":e.id,"contract":e.contract_digest}),
            )
        })
        .collect()
}

pub(crate) fn compatible(root: &WorkflowHeaderFacts, data: &Value) -> bool {
    if data["plan_revision_id"] == root.instance.active_plan_revision_id {
        return true;
    }
    let Some(edges) = data["scope"]["bindings"].as_object() else {
        return false;
    };
    !edges.is_empty()
        && edges.iter().all(|(name, item)| {
            root.instance.steps.iter().any(|e| {
                e.step == *name
                    && item["node_id"] == e.node_id
                    && item["execution_id"] == e.id
                    && item["contract"] == e.contract_digest
            })
        })
}

// An outstanding planning turn can still incur work even if its business
// nodes are idle. Keep the old lease until its inbox and writer are quiet.
fn quiescent(commit: &mut WorkflowCommit<'_>, scope: &Value) -> Result<()> {
    let store = commit.engine.store.as_ref();
    let inbox = one(store, "governance", &text(scope, "channel_id")?)?;
    let row = restored(commit.engine, &inbox)?;
    let ledger: PeerChannel = serde_json::from_value(row.data["channel"].clone())
        .map_err(|e| err("storage", e.to_string()))?;
    for offer in ledger.messages.iter().filter(|m| {
        m.message.kind == PeerAction::Delegate
            && scope["session_id"] == m.sender
            && serde_json::from_str::<Value>(&m.message.text)
                .is_ok_and(|v| v == scope["invitation"])
    }) {
        require(
            !ledger.messages.iter().any(|m| {
                (m.id == offer.id || m.message.reply_to.as_ref() == Some(&offer.id))
                    && m.queued_for.is_some()
            }),
            "请先取消待投递的调度邀请",
        )?;
    }
    let recipient = text(&scope["recipient"], "session_id")?;
    let session = one(store, "session", &recipient)?;
    let workers = one(store, "session_live_workers", &recipient)?;
    let state = one(store, "session_input_state", &recipient)?;
    require(
        workers
            .value
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
            && state.value.as_ref().is_some_and(|s| s["active"] == false)
            && session
                .value
                .as_ref()
                .is_some_and(|s| s["lifecycle"] != "needs_reconciliation"),
        "原调度者未停止或待核对",
    )?;
    commit.witness([
        version(&inbox),
        version(&session),
        version(&workers),
        version(&state),
    ])
}

pub(super) fn guard_assignment(
    commit: &mut WorkflowCommit<'_>,
    step: &WorkflowResources,
) -> Result<()> {
    let p = &commit.command.payload;
    let planned = p.get("planner").is_some();
    if planned || p.get("handoff").is_some() {
        let e = &step.execution;
        require(
            matches!(
                e.status,
                StepExecutionStatus::Queued
                    | StepExecutionStatus::Completed
                    | StepExecutionStatus::Skipped
                    | StepExecutionStatus::AwaitingAcceptance
            ) || (!planned
                && e.status == StepExecutionStatus::Failed
                && e.failure
                    .as_ref()
                    .is_some_and(|f| f.effect != ExecutionFailureEffect::Unknown)),
            "接管或分配前必须先停止写者并核对原执行",
        )?;
        require(!commit.execution_active(step)?, "原写者还未停止")?;
    }
    Ok(())
}

pub(super) fn assign(
    commit: &mut WorkflowCommit<'_>,
    root: &WorkflowHeaderFacts,
    nodes: &BTreeSet<Id>,
    data: &mut Value,
) -> Result<Option<Value>> {
    let p = &commit.command.payload;
    if p.get("planner").is_none() && p.get("handoff").is_none() {
        for id in nodes {
            require(holder(commit, root, id)?.is_none(), "已有独立调度者")?;
        }
        return Ok(None);
    }
    crate::read_models::fields(
        p,
        &[
            "steps",
            "reason",
            "plan_revision_id",
            "control_version",
            "planner",
            "handoff",
        ],
    )?;
    let issuer = commit
        .context
        .operator_identity()
        .ok_or_else(|| err("permission_denied", "必须由实际操作员限定子图授权"))?;
    require(
        p["control_version"] == root.instance.control_version
            && p["plan_revision_id"] == root.instance.active_plan_revision_id
            && data["prepare_human_requests"] != true
            && data["complete_instance"] != true
            && data["include_human"] != true,
        "子图委托必须指定原控制版本，不得增加审批或整体完成权限",
    )?;
    let mut epoch = 1;
    let previous = &p["handoff"];
    let planned = p.get("planner").is_some();
    require(planned || previous.is_object(), "未选择接管租约")?;
    let new_id = planned
        .then(|| commit.object_id("workflow-segment"))
        .transpose()?;
    if !previous.is_null() {
        crate::read_models::fields(previous, &["id", "revision", "epoch"])?;
        let old = one(
            commit.engine.store.as_ref(),
            "governance",
            &text(previous, "id")?,
        )?;
        let segment = restored(commit.engine, &old)?;
        let mut prior = segment.data.clone();
        require(
            segment.r#type == "workflow_segment"
                && segment.definition_id == root.record.id
                && matches!(prior["status"].as_str(), Some("active" | "stopped"))
                && prior["scope"].is_object()
                && previous["revision"] == old.revision
                && previous["epoch"] == prior["scope"]["epoch"]
                && prior["node_ids"] == json!(nodes),
            "接管必须基于原子图完整节点、版本与代次",
        )?;
        quiescent(commit, &prior["scope"])?;
        epoch = prior["scope"]["epoch"].as_u64().unwrap_or_default() + 1;
        data["operations"] = prior["operations"].clone();
        data["max_operations"] = prior["max_operations"].clone();
        prior["status"] = json!("released");
        prior["handoff"] = json!({"successor":new_id,"operator":issuer,"at":now()});
        commit.replace_record(&old, segment, prior)?;
    }
    let bindings = frozen(root, nodes);
    for node in nodes {
        require(
            holder(commit, root, node)?.as_deref() == previous["id"].as_str(),
            "此节点已有其他租约",
        )?;
        let slot = slot(commit.engine, root, node)?;
        let next = json!({"segment_id":new_id,"node_id":node,"epoch":epoch});
        if slot.value.is_some() {
            commit.replace_record(&slot, restored(commit.engine, &slot)?, next)?;
        } else {
            let mut row = record(
                "workflow_segment_slot",
                root.record.id.clone(),
                root.record.scope.clone(),
                "子图调度权".into(),
                1,
                None,
                next,
                false,
            );
            row.id = slot.resource.id;
            commit.insert_record(&row)?;
        }
    }
    let Some(id) = new_id else {
        return Ok(Some(
            json!({"id":previous["id"],"status":"released","epoch":epoch,"steps":p["steps"]}),
        ));
    };
    let grant: Planner = serde_json::from_value(p["planner"].clone())
        .map_err(|e| err("invalid_params", e.to_string()))?;
    let (row, channel, basis) = commit
        .engine
        .schedule_channel(&root.instance.project_id, &grant.session_id)?;
    let peer = channel.peer(&grant.session_id)?;
    require(
        same_operator(&row.data["operator"], &json!(issuer))
            && grant.expires_at > now()
            && grant.expires_at <= channel.expires_at
            && grant.max_operations > data["operations"].as_u64().unwrap_or_default()
            && grant.max_operations <= data["max_operations"].as_u64().unwrap_or_default(),
        "不得超出原通信主体、有效期和操作预算",
    )?;
    commit.witness(basis)?;
    let invitation = json!({"segment_id":id,"instance_id":root.record.id,"epoch":epoch,"plan_revision_id":root.instance.active_plan_revision_id,
        "goal":text(p,"reason")?,"steps":bindings.keys().collect::<Vec<_>>(),"expires_at":grant.expires_at,
        "remaining":grant.max_operations-data["operations"].as_u64().unwrap_or_default(),
        "instructions":"Return result text as JSON with revision (starting at 1), reason and order (every step once). Choose priority only. Original dependencies and checks remain binding."});
    data["max_operations"] = json!(grant.max_operations);
    data["scope"] = json!({"epoch":epoch,"channel_id":row.id,"session_id":grant.session_id,"recipient":peer,
        "expires_at":grant.expires_at,"issuer":issuer,"predecessor":previous["id"],"invitation":invitation,
        "bindings":bindings,"cursor":channel.messages.len(),"versions":[],"actions":[]});
    Ok(None)
}

// Re-read actual admissions even after a process restart. A plan is a priority
// over existing steps, never a new dependency, wait, executor or permission.
fn observe(
    engine: &Engine,
    root: &WorkflowHeaderFacts,
    segment: &ConfigurationRecord,
    guards: &mut Vec<ResourceVersion>,
) -> Result<Value> {
    let scope = &segment.data["scope"];
    let sid = text(scope, "session_id")?;
    let clock = one(engine.store.as_ref(), "segment_lease_active", &segment.id)?;
    require(clock.revision == 1, "子图调度租约已到期")?;
    guards.push(version(&clock));
    let (row, ledger, basis) = engine.schedule_channel(&root.instance.project_id, &sid)?;
    guards.extend(basis);
    let recipient = ledger.peer(&sid)?;
    require(
        row.id == scope["channel_id"]
            && json!(recipient) == scope["recipient"]
            && same_operator(&row.data["operator"], &scope["issuer"]),
        "调度参与者已变化",
    )?;
    let mut next = segment.data.clone();
    let cursor = scope["cursor"].as_u64().unwrap_or_default() as usize;
    if let Some(prior) = scope["versions"].as_array().and_then(|v| v.last()) {
        let last = ledger
            .messages
            .iter()
            .find(|m| m.id == prior["result_id"])
            .ok_or_else(|| err("blocked", "原调度回执缺失"))?;
        guards.extend(engine.peer_sources(&ledger, Some(last))?);
        for turn in prior["turns"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let marker = one(
                engine.store.as_ref(),
                "governance",
                &format!("discussion-turn-deleted:{turn}"),
            )?;
            require(marker.value.is_none(), "原规划轮次已撤回")?;
            guards.push(version(&marker));
        }
    }
    let Some(offer) = ledger.messages.iter().skip(cursor).find(|m| {
        m.sender == sid
            && m.message.kind == PeerAction::Delegate
            && serde_json::from_str::<Value>(&m.message.text)
                .is_ok_and(|v| v == scope["invitation"])
    }) else {
        if scope["versions"].as_array().is_none_or(|v| v.is_empty()) {
            return Err(err("resource_pending", "等待原调度邀请"));
        }
        return Ok(next);
    };
    require(offer.stopped.is_none(), "原调度邀请已取消")?;
    let reply = |kind| {
        ledger
            .messages
            .iter()
            .find(|m| m.message.kind == kind && m.message.reply_to.as_ref() == Some(&offer.id))
    };
    require(
        reply(PeerAction::Reject).is_none() && reply(PeerAction::Cancel).is_none(),
        "原邀请被拒绝或撤销",
    )?;
    let (Some(accepted), Some(result)) = (reply(PeerAction::Accept), reply(PeerAction::Result))
    else {
        return Err(err("resource_pending", "等待调度者接单和规划"));
    };
    require(
        accepted.sender == recipient.session_id
            && result.sender == recipient.session_id
            && offer.admitted_turn.as_ref() == Some(&accepted.turn_id)
            && accepted.admitted_turn.as_ref() == Some(&result.turn_id)
            && accepted.stopped.is_none()
            && result.stopped.is_none(),
        "缺少接单与规划轮次的对应依据",
    )?;
    let mut turns = vec![];
    for message in [offer, accepted, result] {
        let turn = one(engine.store.as_ref(), "turn", &message.turn_id)?;
        let marker = one(
            engine.store.as_ref(),
            "governance",
            &format!("discussion-turn-deleted:{}", message.turn_id),
        )?;
        let state = turn
            .value
            .as_ref()
            .ok_or_else(|| err("not_found", "调度轮次已删除"))?;
        require(
            marker.value.is_none()
                && state["session_id"] == message.sender
                && state["project_id"] == root.instance.project_id,
            "原规划轮次已变更",
        )?;
        if state["status"] != "completed" {
            require(
                !matches!(
                    state["status"].as_str(),
                    Some("failed" | "cancelled" | "needs_reconciliation")
                ),
                "调度轮次未正常结束",
            )?;
            return Err(err("resource_pending", "等待规划回执"));
        }
        guards.extend([version(&turn), version(&marker)]);
        turns.push(&message.turn_id);
    }
    guards.extend(engine.peer_sources(&ledger, Some(result))?);
    let plan: Schedule = serde_json::from_str(&result.message.text).map_err(|_| {
        err(
            "invalid_output",
            "子计划只允许 revision、order、reason，不得附加等待、签署或其他权限",
        )
    })?;
    let bindings = scope["bindings"]
        .as_object()
        .ok_or_else(|| err("storage", "缺少子图绑定"))?;
    let versions = next["scope"]["versions"]
        .as_array_mut()
        .ok_or_else(|| err("storage", "缺少调度历史"))?;
    require(
        plan.revision == versions.len() as u64 + 1
            && !plan.reason.trim().is_empty()
            && plan.order.len() == bindings.len()
            && plan.order.iter().collect::<BTreeSet<_>>() == bindings.keys().collect(),
        "子计划版本或范围不符，禁止添加节点、跨图等待或重复提交",
    )?;
    versions.push(json!({"revision":plan.revision,"order":plan.order,"reason_digest":configuration_hash(&plan.reason),
        "turns":turns,"invitation_id":offer.id,"accept_id":accepted.id,"result_id":result.id,"call_id":result.call_id,"digest":configuration_hash(&result.message)}));
    next["scope"]["cursor"] = json!(
        ledger
            .messages
            .iter()
            .position(|m| m.id == result.id)
            .unwrap()
            + 1
    );
    next["scope"]["order"] = json!(
        plan.order
            .iter()
            .map(|key| &bindings[key]["node_id"])
            .collect::<Vec<_>>()
    );
    Ok(next)
}

pub(super) fn ready(
    engine: &Engine,
    root: &WorkflowHeaderFacts,
    selected: &ResourceSnapshot,
    segment: &ConfigurationRecord,
) -> Result<bool> {
    let mut guards = vec![version(selected), version(&root.header)];
    let data = match observe(engine, root, segment, &mut guards) {
        Ok(next) if next == segment.data => return Ok(true),
        Ok(next) => next,
        Err(e)
            if e.retryable_conflict()
                || matches!(e.code.as_str(), "resource_pending" | "storage_busy") =>
        {
            return Ok(false);
        }
        Err(e) if e.code == "storage" => return Err(e),
        Err(e) => {
            let mut data = segment.data.clone();
            data["status"] = json!("stopped");
            data["reason"] = json!(e.message);
            data
        }
    };
    let mut next = segment.clone();
    update_record(&mut next, data);
    let outcome = engine.store.commit_changes(&PreparedChangeSet {
        command_id: format!("segment-schedule:{}:{}", segment.id, selected.revision),
        fingerprint: configuration_hash(&next.data),
        read_set: ReadSet::default().merge(guards)?,
        changes: vec![ResourceChange {
            resource: selected.resource.clone(),
            value: engine.store.encode_runtime_record(&next)?,
        }],
        result: json!({"id":segment.id,"revision":next.revision}),
        time: now() as i64,
    });
    match outcome {
        Err(e) if e.retryable_conflict() => Ok(false),
        other => other.map(|_| false),
    }
}

pub(crate) fn authorize_scope(
    commit: &mut WorkflowCommit<'_>,
    root: &WorkflowHeaderFacts,
    segment: &ConfigurationRecord,
    data: &mut Value,
) -> Result<()> {
    if segment.data["scope"].is_null() {
        return Ok(());
    }
    let p = &commit.command.payload;
    let step = text(p, "step")?;
    require(
        p["execution_id"].is_string()
            && segment.data["scope"]["bindings"][&step]["execution_id"] == p["execution_id"],
        "派发或接纳必须绑定原委托步骤和执行",
    )?;
    let mut guards = vec![];
    require(
        commit.command.payload["scope_cursor"] == segment.data["scope"]["cursor"]
            && observe(commit.engine, root, segment, &mut guards)? == segment.data,
        "子计划已变化，请重新读取调度结果",
    )?;
    let scope = &segment.data["scope"];
    let version = scope["versions"]
        .as_array()
        .and_then(|v| v.last())
        .ok_or_else(|| err("blocked", "缺少受托人规划回执"))?;
    let actions = data["scope"]["actions"]
        .as_array_mut()
        .ok_or_else(|| err("storage", "缺少操作记录"))?;
    actions.push(json!({"command_id":commit.command.command_id,"execution_id":commit.command.payload["execution_id"],
        "method":commit.method,"result_id":version["result_id"],"revision":version["revision"],"plan_revision_id":root.instance.active_plan_revision_id}));
    commit.witness(guards)
}
