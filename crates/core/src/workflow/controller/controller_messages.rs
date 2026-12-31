//! Messages that arrive while a manager's turn runs. Every tool result says how many wait;
//! `workflow.controller.wait` hands over their text inside the turn and consumes them in the
//! commit that records the call, so a message is delivered once and never lost with a reply
//! the provider did not receive.
use crate::{
    concurrency::{ResourceKey, ResourceSnapshot},
    platform_facts::{one, restored},
    workflow_commits::WorkflowCommit,
    workflow_resources::version,
    *,
};

/// Kept in the controller's checkpoint: the call that last handed messages over.
pub(crate) const HANDED_OVER: &str = "messages_call";

fn pending(engine: &Engine, controller_id: &str) -> Result<(ResourceSnapshot, Vec<Value>)> {
    let page = one(
        engine.store.as_ref(),
        "controller_pending_inputs",
        controller_id,
    )?;
    let rows = page
        .value
        .as_ref()
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| err("storage", "原用户输入页缺失"))?;
    Ok((page, rows))
}

/// What a tool result tells the running turn about its inbox.
pub(crate) fn waiting_notice(engine: &Engine, call: &ConfigurationRecord) -> Result<Value> {
    let (_, rows) = pending(engine, &call.definition_id)?;
    if rows.is_empty() {
        return Ok(json!({"count":0}));
    }
    let row = restored(
        engine,
        &one(engine.store.as_ref(), "governance", &call.definition_id)?,
    )?;
    let controller: WorkflowController = row.decode()?;
    if controller.workspace_only {
        return Ok(json!({"count":rows.len(),"read":"结束本轮后投递"}));
    }
    let plan = match controller.root_instance_id.as_deref() {
        Some(root) => json!(
            crate::workflow_commits::WorkflowHeaderFacts::read(engine, root)?
                .instance
                .active_plan_revision_id
        ),
        None => json!("planning"),
    };
    Ok(json!({"count":rows.len(),
        "read":"操作员有新消息。先调用 workflow.controller.wait 读取正文，再决定下一步。有未读消息时该工具只返回消息，不登记等待",
        "arguments":{"instance_id":controller.root_instance_id,"plan_revision_id":plan,
            "delivery_id":controller.delivery_id,"summary":"读取操作员新消息"}}))
}

/// Hands the waiting messages to the turn that called and consumes them with `commit`.
/// `None` when nothing waits.
pub(crate) fn hand_over(
    engine: &Engine,
    commit: &mut WorkflowCommit<'_>,
    controller_id: &str,
    controller: &mut WorkflowController,
    call: &ConfigurationRecord,
) -> Result<Option<Value>> {
    let (page, rows) = pending(engine, controller_id)?;
    commit.witness([version(&page)])?;
    if rows.is_empty() {
        return Ok(None);
    }
    let turn = text(&call.data, "turn_id")?;
    let mut messages = vec![];
    let mut inputs = vec![];
    for raw in rows {
        let input = consume(commit, controller_id, &raw, &turn)?;
        messages.push(message(&input));
        inputs.push(json!(input.id));
    }
    let previous = &controller.checkpoint[HANDED_OVER];
    let mut read = if previous["turn_id"] == turn {
        previous["inputs"].as_array().cloned().unwrap_or_default()
    } else {
        vec![]
    };
    read.extend(inputs.iter().cloned());
    if !controller.checkpoint.is_object() {
        controller.checkpoint = json!({});
    }
    controller.checkpoint[HANDED_OVER] = json!({"turn_id":turn,"epoch":controller.epoch,
        "call_id":call.id,"last":inputs,"inputs":read});
    crate::controller_progress::void_previews(controller, "预演之后收到操作员新消息");
    controller.run_state = "runnable".into();
    controller.wait_turn_id = None;
    controller.wait_deadline = None;
    Ok(Some(json!({"status":"messages","messages":messages,
        "guidance":"尚未登记等待。先按这些消息核对计划和待办：消息早于它的预演作废，需要时重新预演。处理完再登记等待。"})))
}

fn message(input: &ConfigurationRecord) -> Value {
    json!({"id":input.id,"input":input.data["input"],"source":input.data["message_source"],
        "received_at":input.created_at})
}

fn consume(
    commit: &mut WorkflowCommit<'_>,
    controller_id: &str,
    raw: &Value,
    turn: &str,
) -> Result<ConfigurationRecord> {
    let input = ConfigurationRecord::from_storage(raw.clone())?;
    require(
        input.r#type == "controller_input" && input.definition_id == controller_id,
        "用户输入跨经理",
    )?;
    let selected = ResourceSnapshot {
        resource: ResourceKey::new("governance", &input.id),
        revision: input.revision,
        value: Some(raw.clone()),
    };
    let mut data = input.data.clone();
    data["consumed"] = json!(true);
    data["consumed_turn_id"] = json!(turn);
    commit.replace_record(&selected, input.clone(), data)?;
    Ok(input)
}

/// Messages a turn took over without its reply reaching the provider: the next wake-up
/// carries them again. The entry is spent either way.
pub(crate) fn undelivered(
    engine: &Engine,
    commit: &mut WorkflowCommit<'_>,
    controller: &mut WorkflowController,
) -> Result<Vec<Value>> {
    let handed = controller.checkpoint[HANDED_OVER].clone();
    let Some(call) = handed["call_id"].as_str() else {
        return Ok(vec![]);
    };
    if let Some(checkpoint) = controller.checkpoint.as_object_mut() {
        checkpoint.remove(HANDED_OVER);
    }
    let reply = one(
        engine.store.as_ref(),
        "governance",
        &format!("controller-tool-reply:{call}"),
    )?;
    commit.witness([version(&reply)])?;
    if reply
        .value
        .as_ref()
        .is_some_and(|row| row["data"]["status"] == "delivered")
    {
        return Ok(vec![]);
    }
    let mut messages = vec![];
    for id in handed["last"].as_array().into_iter().flatten() {
        let selected = one(
            engine.store.as_ref(),
            "governance",
            id.as_str()
                .ok_or_else(|| err("storage", "原输入引用无效"))?,
        )?;
        commit.witness([version(&selected)])?;
        messages.push(json!(restored(engine, &selected)?));
    }
    Ok(messages)
}

/// The inputs a `conversation.send` intent carried.
pub(crate) fn carried(intent: &Value) -> Vec<Value> {
    intent["data"]["command"]["payload"]["controller_input_refs"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// A session ends and a successor follows. What its last turn was told but did not work
/// through, because the provider refused it or it was stopped, goes back to the inbox: the
/// successor would find it only in the history and take it for answered.
pub(crate) fn redeliver(
    engine: &Engine,
    commit: &mut WorkflowCommit<'_>,
    controller: &mut WorkflowController,
    session: &str,
) -> Result<()> {
    let latest = one(engine.store.as_ref(), "session_latest_turn", session)?;
    commit.witness([version(&latest)])?;
    let Some(turn) = latest
        .value
        .as_ref()
        .filter(|turn| turn["status"] != "completed")
    else {
        return Ok(());
    };
    let source = one(engine.store.as_ref(), "controller_session_source", session)?;
    commit.witness([version(&source)])?;
    let Some(source) = source.value.as_ref().map(|row| &row["data"]) else {
        return Ok(());
    };
    let id = text(source, "controller_id")?;
    let sent = one(
        engine.store.as_ref(),
        "controller_latest_intent",
        &json!([id, source["epoch"], "conversation.send"]).to_string(),
    )?;
    commit.witness([version(&sent)])?;
    let mut told = sent.value.as_ref().map(carried).unwrap_or_default();
    if controller.checkpoint[HANDED_OVER]["turn_id"] == turn["id"] {
        let handed = controller
            .checkpoint
            .as_object_mut()
            .and_then(|checkpoint| checkpoint.remove(HANDED_OVER))
            .unwrap_or_default();
        told.extend(handed["inputs"].as_array().into_iter().flatten().cloned());
    }
    unread_again(engine, commit, &id, &told)
}

/// Puts inputs back in the inbox: nobody acted on them to the end.
pub(crate) fn unread_again(
    engine: &Engine,
    commit: &mut WorkflowCommit<'_>,
    controller_id: &str,
    inputs: &[Value],
) -> Result<()> {
    for id in inputs {
        let selected = one(
            engine.store.as_ref(),
            "governance",
            id.as_str()
                .ok_or_else(|| err("storage", "原输入引用无效"))?,
        )?;
        let input = restored(engine, &selected)?;
        require(
            input.r#type == "controller_input" && input.definition_id == controller_id,
            "原经理输入归属不符",
        )?;
        if input.data["consumed"] == true {
            let mut data = input.data.clone();
            data["consumed"] = json!(false);
            commit.replace_record(&selected, input, data)?;
        }
    }
    Ok(())
}

/// The operator inputs a turn may act on: those its wake-up carried and those it read since.
pub(crate) fn turn_inputs(payload: &Value, controller: &Value, turn: &str, epoch: u64) -> Vec<Id> {
    let handed = &controller["data"]["checkpoint"][HANDED_OVER];
    let read = (handed["turn_id"] == turn && handed["epoch"] == epoch)
        .then(|| handed["inputs"].as_array())
        .flatten();
    payload["controller_input_refs"]
        .as_array()
        .into_iter()
        .chain(read)
        .flatten()
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect()
}

#[test]
fn a_turn_acts_on_the_inputs_it_was_given_and_the_ones_it_read_itself() {
    let payload = json!({"controller_input_refs":["given"]});
    let controller = json!({"data":{"checkpoint":{"messages_call":{"turn_id":"turn","epoch":2,"inputs":["read"]}}}});
    assert_eq!(
        turn_inputs(&payload, &controller, "turn", 2),
        ["given", "read"]
    );
    for (turn, epoch) in [("another", 2), ("turn", 3)] {
        assert_eq!(turn_inputs(&payload, &controller, turn, epoch), ["given"]);
    }
}
