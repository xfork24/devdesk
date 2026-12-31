use super::*;

#[test]
fn unowned_result_requires_acceptance_before_the_manager_can_sleep() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let harness = Arc::new(NativeManager {
        delegate_children_before_waiting: true,
        segment_wait: true,
        ..Default::default()
    });
    e.harness = harness.clone();
    let root = start(&e, document());
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    let before = runtime(&e, &root);
    let first = &before["runtime"]["steps"][0];
    assert_eq!(first["status"], "awaiting_acceptance");
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    for _ in 0..24 {
        drive_manager_cycle(&e, true, false);
        if !harness.deliveries.lock().unwrap().is_empty() {
            break;
        }
    }
    let deliveries = harness.deliveries.lock().unwrap();
    let steps = &deliveries.values().next().unwrap()["pending_dispatch"][0]["steps"];
    assert_eq!(steps.as_array().unwrap().len(), 1);
    assert_eq!(steps[0]["execution_id"], first["id"]);
    assert_eq!(steps[0]["action"], "accept");
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "awaiting_acceptance"
    );
}

#[test]
fn delegated_completion_must_fit_the_finite_operation_budget() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    let steps: Vec<_> = (0..32).map(|n| json!({"key":format!("step{n}"),"name":format!("步骤{n}"),"stage":"work","executor":{"type":"control"}})).collect();
    doc["steps"] = json!(steps);
    let root = start(&e, doc);
    let keys: Vec<_> = (0..32).map(|n| format!("step{n}")).collect();
    let error = cmd(
        &e,
        "workflow.segment.dispatch",
        Some(&root),
        json!({"steps":keys,"complete_instance":true,"reason":"32 次派发和接纳后已无收尾预算"}),
    )
    .unwrap_err();
    assert!(error.message.contains("操作预算"));
    // The existing 64-operation dispatch/accept-only grant remains valid.
    cmd(
        &e,
        "workflow.segment.dispatch",
        Some(&root),
        json!({"steps":keys,"reason":"保留旧委托语义"}),
    )
    .unwrap();
}

#[test]
fn overlapping_delegations_share_one_exact_human_request() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    let root = start(&e, doc);
    for _ in 0..2 {
        cmd(&e,"workflow.segment.dispatch",Some(&root),json!({"steps":["one","two"],"include_human":true,
            "prepare_human_requests":true,"complete_instance":true,"reason":"重复授权仍只准备一个确切签核"})).unwrap();
    }
    for _ in 0..16 {
        e.tick(1).unwrap();
    }
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_pending_decision" && r.definition_id == root)
            .count(),
        1
    );
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_confirmation")
    );
    assert_ne!(runtime(&e, &root)["runtime"]["status"], "completed");
}

#[test]
fn delegated_completion_can_resume_after_an_accepted_prefix() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(&e, document());
    let resume = || {
        cmd(
            &e,
            "workflow.segment.dispatch",
            Some(&root),
            json!({"steps":["two"],"complete_instance":true,"reason":"只执行余下步骤并收尾"}),
        )
    };
    assert!(resume().is_err());
    cmd(
        &e,
        "workflow.segment.dispatch",
        Some(&root),
        json!({"steps":["one"],"reason":"先完成首步"}),
    )
    .unwrap();
    for _ in 0..8 {
        e.tick(1).unwrap();
    }
    let before = runtime(&e, &root);
    let first = &before["runtime"]["steps"][0];
    assert_eq!(first["status"], "completed");
    let receipt = resume().unwrap();
    let state = e.store.snapshot().unwrap();
    let grant = &state
        .configuration(receipt["id"].as_str().unwrap())
        .unwrap()
        .data;
    assert_eq!(grant["node_ids"].as_array().unwrap().len(), 1);
    assert_eq!(
        grant["prior_executions"][first["node_id"].as_str().unwrap()],
        first["id"]
    );
    for _ in 0..12 {
        e.tick(1).unwrap();
    }
    let after = runtime(&e, &root);
    assert_eq!(after["runtime"]["steps"][0], *first);
    assert_eq!(after["runtime"]["status"], "completed");
}

#[test]
fn delegated_completion_keeps_the_whole_workflow_rule() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["completion"] = json!({"op":"equals","source":{"step":"$input","port":"assessment","pointer":"/approve"},"value":true});
    doc["inputs"] =
        json!({"assessment":{"delivery_ref":"fixture-delivery-object:1","required":false}});
    let root = start(&e, doc);
    let grant = cmd(
        &e,
        "workflow.segment.dispatch",
        Some(&root),
        json!({"steps":["one","two"],"complete_instance":true,"reason":"步骤完成不能替代整体规则"}),
    )
    .unwrap();
    for _ in 0..12 {
        e.tick(1).unwrap();
    }
    let view = runtime(&e, &root);
    assert!(
        view["runtime"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["status"] == "completed")
    );
    assert_ne!(view["runtime"]["status"], "completed");
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(grant["id"].as_str().unwrap())
            .unwrap()
            .data["status"],
        "stopped"
    );
}

#[test]
fn automated_delegation_does_not_wake_manager_for_ordinary_approval_or_completion() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let harness = Arc::new(NativeManager {
        segment: true,
        segment_wait: true,
        automated_segment: true,
        ..Default::default()
    });
    e.harness = harness;
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    let root = start(&e, doc);
    let controller=cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap()["id"].as_str().unwrap().to_owned();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    for _ in 0..50 {
        drive_manager(&e);
        let state = e.store.snapshot().unwrap();
        if state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_pending_decision")
            && state.turns.iter().all(|t| !t.status.active())
        {
            break;
        }
    }
    let state = e.store.snapshot().unwrap();
    let request = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_pending_decision")
        .unwrap()
        .clone();
    assert_eq!(
        state.turns.len(),
        1,
        "preparation must not require another manager turn"
    );
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_confirmation")
    );
    cmd(
        &e,
        "workflow.decision.resolve",
        Some(&request.id),
        json!({"approved":true,"reason":"真正人类批准确切原结果"}),
    )
    .unwrap();
    for _ in 0..60 {
        drive_manager(&e);
        if e.store
            .snapshot()
            .unwrap()
            .configuration(&controller)
            .unwrap()
            .data["status"]
            == "closed"
        {
            break;
        }
    }
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state.configuration(&root).unwrap().data["status"],
        "completed"
    );
    assert_eq!(
        state.configuration(&controller).unwrap().data["status"],
        "closed"
    );
    assert_eq!(
        state.turns.len(),
        1,
        "signature and completion must not create wait-only turns"
    );
    assert!(state.executions.iter().all(|e| e.writer_revoked));
}

#[test]
fn delegated_segment_resumes_the_exact_authorized_retry() {
    check_delegated_retry(false);
    check_delegated_retry(true);
}

fn check_delegated_retry(reconcile: bool) {
    use devdesk_core::concurrency::*;
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(NativeManager {
        segment: true,
        segment_wait: true,
        automated_segment: true,
        ..Default::default()
    });
    let root = start(&e, document());
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    let grant = (0..40)
        .find_map(|_| {
            drive_manager_cycle(&e, true, false);
            e.store
                .snapshot()
                .unwrap()
                .governance
                .into_iter()
                .find(|row| row.r#type == "workflow_segment" && row.definition_id == root)
        })
        .expect("original native grant");

    let failed = runtime(&e, &root)["runtime"]["steps"][0]["id"].clone();
    let key = ResourceKey::new("workflow_step", json!([root, failed]).to_string());
    let set_failure = |status: &str, code: &str, effect: &str, kind: &str, reason: &str| {
        let row = e
            .store
            .read_resources(std::slice::from_ref(&key))
            .unwrap()
            .remove(0);
        let mut step = row.value.unwrap();
        step["status"] = json!(status);
        step["reason"] = json!(reason);
        step["failure"] =
            json!({"code":code,"effect":effect,"kind":kind,"message":reason,"source_ref":failed});
        e.store
            .commit_changes(&PreparedChangeSet {
                command_id: id(),
                fingerprint: id(),
                read_set: ReadSet::new(vec![ResourceVersion {
                    resource: key.clone(),
                    revision: row.revision,
                }])
                .unwrap(),
                changes: vec![ResourceChange {
                    resource: key.clone(),
                    value: step,
                }],
                result: Value::Null,
                time: 1,
            })
            .unwrap();
    };
    if reconcile {
        set_failure(
            "needs_reconciliation",
            "result_unknown",
            "unknown",
            "unknown",
            "实际 Agent 轮次失败",
        );
    } else {
        set_failure(
            "failed",
            "output_invalid",
            "applied",
            "business",
            "实际 Agent 输出不是声明的 JSON 封套: incomplete",
        );
    }
    e.drive_workflow_segments().unwrap();
    let stopped = e.store.snapshot().unwrap();
    let stopped = stopped.configuration(&grant.id).unwrap();
    assert_eq!(stopped.data["status"], "stopped");
    assert_eq!(stopped.data["blocked_execution_id"], failed);
    assert_eq!(stopped.data["operations"], grant.data["operations"]);
    if reconcile {
        set_failure(
            "failed",
            "agent_failed_not_applied",
            "not_applied",
            "technical",
            "原 Agent 轮次已失败并停止",
        );
    }
    e.drive_workflow_segments().unwrap();
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(&grant.id)
            .unwrap()
            .revision,
        stopped.revision
    );

    let retry = cmd(
        &e,
        "workflow.step.retry",
        Some(&root),
        json!({
            "step":"one", "execution_id":failed, "reason":"Retry the exact rejected output",
        }),
    )
    .unwrap();
    let replacement = &retry["execution"]["id"];
    assert_ne!(replacement, &failed);
    assert_eq!(retry["step_revision"], 1);
    e.drive_workflow_segments().unwrap();
    let state = e.store.snapshot().unwrap();
    let active = state.configuration(&grant.id).unwrap();
    assert_eq!(active.data["status"], "active");
    assert!(active.data.get("blocked_execution_id").is_none());
    assert_eq!(
        active.data["operations"].as_u64().unwrap(),
        grant.data["operations"].as_u64().unwrap() + 1
    );
    assert_ne!(
        state.configuration(&root).unwrap().data["steps"][0]["status"],
        "queued"
    );
    assert_eq!(
        state.configuration(&root).unwrap().data["steps"][0]["id"],
        *replacement
    );
}

#[test]
fn delegated_preparation_preserves_human_gate_and_completes_after_signature_across_restart() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    let root = start(&e, doc);
    for flags in [
        json!({"steps":["one"],"include_human":true,"complete_instance":true}),
        json!({"steps":["one","two"],"prepare_human_requests":true}),
    ] {
        let mut flags = flags;
        flags["reason"] = json!("权限边界反例");
        assert!(cmd(&e, "workflow.segment.dispatch", Some(&root), flags).is_err());
    }
    let grant=cmd(&e,"workflow.segment.dispatch",Some(&root),json!({"steps":["one","two"],"include_human":true,
        "prepare_human_requests":true,"complete_instance":true,"reason":"显式授权准备材料与完整收尾"})).unwrap();
    for _ in 0..10 {
        e.tick(1).unwrap();
    }
    let state = e.store.snapshot().unwrap();
    let requests: Vec<_> = state
        .governance
        .iter()
        .filter(|r| r.r#type == "workflow_pending_decision" && r.definition_id == root)
        .collect();
    assert_eq!(requests.len(), 1);
    let request = requests[0].clone();
    assert_eq!(
        request.data["request"]["operation"],
        "workflow.step.confirm"
    );
    assert_eq!(request.data["actor"]["kind"], "segment");
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_confirmation")
    );
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][1]["status"],
        "queued"
    );
    drop(e);
    let e = engine(directory.path());
    for _ in 0..4 {
        e.tick(1).unwrap();
    }
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_pending_decision" && r.definition_id == root)
            .count(),
        1
    );
    cmd(
        &e,
        "workflow.decision.resolve",
        Some(&request.id),
        json!({"approved":true,"reason":"真实 Human 核对确切结果"}),
    )
    .unwrap();
    for _ in 0..16 {
        e.tick(1).unwrap();
    }
    let state = e.store.snapshot().unwrap();
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
    assert_eq!(
        state
            .configuration(grant["id"].as_str().unwrap())
            .unwrap()
            .data["status"],
        "completed"
    );
    let confirmed = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_confirmation")
        .unwrap();
    assert_eq!(confirmed.data["actor"]["kind"], "human");
    assert_eq!(
        confirmed.data["outputs"],
        request.data["request"]["arguments"]["outputs"]
    );
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_completion" && r.definition_id == root)
            .count(),
        1
    );
}

#[test]
fn delegated_preparation_does_not_recreate_a_rejected_request() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    let root = start(&e, doc);
    cmd(
        &e,
        "workflow.segment.dispatch",
        Some(&root),
        json!({"steps":["one","two"],"include_human":true,
        "prepare_human_requests":true,"complete_instance":true,"reason":"拒绝不能重提或代签"}),
    )
    .unwrap();
    for _ in 0..8 {
        e.tick(1).unwrap();
    }
    let state = e.store.snapshot().unwrap();
    let request = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_pending_decision" && r.definition_id == root)
        .unwrap();
    cmd(
        &e,
        "workflow.decision.resolve",
        Some(&request.id),
        json!({"approved":false,"reason":"原始材料不满足要求"}),
    )
    .unwrap();
    for _ in 0..10 {
        e.tick(1).unwrap();
    }
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_pending_decision" && r.definition_id == root)
            .count(),
        1
    );
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_confirmation")
    );
    assert_ne!(runtime(&e, &root)["runtime"]["status"], "completed");
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][1]["status"],
        "queued"
    );
}

#[test]
fn delegated_preparation_cannot_offer_confirmation_for_failed_completion_checks() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    doc["steps"][0]["completion"] = json!({"op":"equals","source":{"step":"$input","port":"assessment","pointer":"/approve"},"value":true});
    doc["inputs"] =
        json!({"assessment":{"delivery_ref":"fixture-delivery-object:1","required":false}});
    let root = start(&e, doc);
    cmd(&e,"workflow.segment.dispatch",Some(&root),json!({"steps":["one","two"],"include_human":true,
        "prepare_human_requests":true,"complete_instance":true,"reason":"完成校验失败不能准备普通签核"})).unwrap();
    for _ in 0..8 {
        e.tick(1).unwrap();
    }
    let state = e.store.snapshot().unwrap();
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_pending_decision" && r.definition_id == root)
    );
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_completion" && r.definition_id == root)
    );
    assert!(
        state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_segment"
                && r.definition_id == root
                && r.data["status"] == "stopped")
    );
}

#[derive(Default)]
struct FactRequester {
    pending: std::sync::Mutex<BTreeMap<Id, (Id, Value)>>,
}
impl ports::Harness for FactRequester {
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        runtime::IdleHarness.open_session(r)
    }
    fn stop_session(&self, _: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        Ok(ports::WorkerStop {
            operation_id: e.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: false,
        })
    }
    fn inspect_worker_stop(
        &self,
        s: &Session,
        e: &RuntimeExecution,
    ) -> Result<Option<ports::WorkerStop>> {
        self.stop_session(s, e).map(Some)
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        let task = &r.configured_task.as_ref().unwrap().task;
        let output = if task["supplemental_input"].is_null() {
            json!({"status":"needs_input","input_kind":"human_fact","summary":"Which timezone?", "outputs":{}})
        } else {
            assert!(
                task["supplemental_input"]
                    .as_str()
                    .unwrap()
                    .contains("UTC+8")
            );
            json!({"status":"completed","summary":"Resolved","outputs":{"result":{"zone":"UTC+8"}}})
        };
        self.pending
            .lock()
            .unwrap()
            .insert(r.session.id.clone(), (r.turn.id.clone(), output));
        Ok(())
    }
    fn poll_session(&self, session: &Session) -> Result<Vec<ports::ConversationObservation>> {
        use ports::ConversationObservation as O;
        let Some((turn, body)) = self.pending.lock().unwrap().remove(&session.id) else {
            return Ok(vec![]);
        };
        Ok(vec![
            O::Admitted {
                turn: turn.clone(),
                message: None,
                external_turn: Some(format!("fixture-intake-{turn}")),
            },
            O::Consumed {
                turn: turn.clone(),
                message: None,
            },
            O::Message {
                turn: turn.clone(),
                key: format!("{turn}:reply"),
                kind: ConversationEventKind::Assistant,
                mode: MessageMode::Full,
                item: "reply".into(),
                content: body.to_string(),
            },
            O::Terminal {
                turn,
                outcome: ports::ProviderTerminal::Completed,
                reason: "answered".into(),
                quiescent: true,
            },
        ])
    }
}

#[test]
fn ordinary_input_wait_keeps_the_original_segment_without_answering() {
    let d = tempfile::tempdir().unwrap();
    let mut e = engine(d.path());
    e.harness = Arc::new(FactRequester::default());
    let mut doc = document();
    let step = &mut doc["steps"][0];
    step["executor"] = json!({"type":"agent","role_ref":"software-development.role-analyst:2"});
    step["task_instructions"] = json!("Ask which timezone to use.");
    step["outputs"] = json!({"result":{"delivery_ref":"fixture-delivery-object:1"}});
    let root = start(&e, doc);
    let grant = cmd(&e, "workflow.segment.dispatch", Some(&root),
        json!({"steps":["one","two"],"reason":"Run until an input is needed and resume after its receipt"})).unwrap();
    let current = || {
        e.store
            .snapshot()
            .unwrap()
            .configuration(grant["id"].as_str().unwrap())
            .unwrap()
            .data
            .clone()
    };
    for _ in 0..20 {
        drive_manager(&e);
    }
    let w = runtime(&e, &root);
    assert_eq!(
        w["runtime"]["steps"][0]["status"], "waiting_input",
        "{}",
        w["runtime"]["steps"][0]["reason"]
    );
    assert_eq!(w["runtime"]["steps"][1]["status"], "queued");
    let before = &w["runtime"]["steps"][0];
    assert_eq!(before["session_round"], 1);
    assert!(before["step_session_id"].is_string());
    assert!(w["runtime"]["steps"][1]["session_round"].is_null());
    assert_eq!(current()["status"], "active");
    assert_eq!(current()["operations"], 1);
    cmd(
        &e,
        "workflow.step.input",
        Some(&root),
        json!({"step":"one","input":"UTC+8"}),
    )
    .unwrap();
    for _ in 0..20 {
        drive_manager(&e);
    }
    let after = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(before["step_session_id"], after["step_session_id"]);
    assert_eq!(before["session_id"], after["session_id"]);
    assert_eq!(after["session_round"], 1);
    assert_eq!(after["sequence"], 2);
    assert_eq!(
        current()["status"],
        "completed",
        "{}",
        runtime(&e, &root)["runtime"]["steps"][0]["reason"]
    );
}

#[derive(Default)]
struct RoundWorker {
    messages: FactRequester,
    hold_calls: std::sync::atomic::AtomicBool,
    tasks: std::sync::Mutex<Vec<Value>>,
    pending: std::sync::Mutex<BTreeMap<Id, Vec<ports::ConversationObservation>>>,
    results: std::sync::Mutex<BTreeMap<Id, Vec<ports::ConversationObservation>>>,
}
fn round_tool(
    session: &Session,
    turn: &str,
    number: u64,
    arguments: Value,
) -> ports::ConversationObservation {
    ports::ConversationObservation::ToolCall {
        turn: turn.into(),
        request: json!(number),
        thread: session.external_session.clone().unwrap(),
        external_turn: format!("fixture-intake-{turn}"),
        call: format!("call-{number}"),
        tool: "devdesk_workflow_outputs_read".into(),
        arguments,
        workspace_dir: String::new(),
    }
}

impl ports::Harness for RoundWorker {
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        self.messages.open_session(r)
    }
    fn stop_session(&self, session: &Session, run: &RuntimeExecution) -> Result<ports::WorkerStop> {
        self.messages.stop_session(session, run)
    }
    fn inspect_worker_stop(
        &self,
        session: &Session,
        run: &RuntimeExecution,
    ) -> Result<Option<ports::WorkerStop>> {
        self.messages.inspect_worker_stop(session, run)
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        let task = &r.configured_task.as_ref().unwrap().task;
        self.tasks.lock().unwrap().push(task.clone());
        let result = match task["source"]["session_round"].as_u64().unwrap() {
            1 => json!({"status":"blocked","summary":"Missing source reference","outputs":{}}),
            2 => json!({"status":"completed","outputs":{"result":{"ok":true}}}),
            3 => {
                let mut evidence = json!({});
                for row in task["runtime_context"]["step_session"]["prior_rounds"]
                    .as_array()
                    .unwrap()
                {
                    evidence[row["execution_id"].as_str().unwrap()] = json!({"change":"Corrected field","verification":"Read original receipt","result":"valid"});
                }
                json!({"status":"completed","summary":"Corrected report","failure_resolutions":evidence,"outputs":{"result":{"ok":true}}})
            }
            _ => panic!("unexpected extra execution"),
        };
        self.messages
            .pending
            .lock()
            .unwrap()
            .insert(r.session.id.clone(), (r.turn.id.clone(), result));
        let mut events = self.messages.poll_session(&r.session)?;
        let round = task["source"]["session_round"].as_u64().unwrap();
        if round <= 2 {
            let finish = events.split_off(2);
            self.results
                .lock()
                .unwrap()
                .insert(r.session.id.clone(), finish);
            let args = if round == 1 {
                json!({})
            } else {
                json!({"ids":[task["runtime_context"]["step_session"]["prior_rounds"][0]["read_id"]]})
            };
            events.push(round_tool(
                &r.session,
                &r.turn.id,
                if round == 1 { 1 } else { 3 },
                args,
            ));
        }
        self.pending
            .lock()
            .unwrap()
            .insert(r.session.id.clone(), events);
        Ok(())
    }
    fn poll_session(&self, session: &Session) -> Result<Vec<ports::ConversationObservation>> {
        if self.hold_calls.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(Vec::new());
        }
        Ok(self
            .pending
            .lock()
            .unwrap()
            .remove(&session.id)
            .unwrap_or_default())
    }
    fn answer_tool_call(
        &self,
        session: &Session,
        request: &Value,
        receipt: &ToolReceipt,
    ) -> Result<()> {
        let mut results = self.results.lock().unwrap();
        let next = match request.as_u64().unwrap() {
            1 => {
                assert_eq!(
                    receipt.error.as_ref().unwrap()["error"]["code"],
                    "schema_validation"
                );
                let ports::ConversationObservation::Message { turn, .. } = &results[&session.id][0]
                else {
                    panic!("expected report")
                };
                vec![round_tool(session, turn, 2, json!({}))]
            }
            2 => {
                assert_eq!(
                    receipt.error.as_ref().unwrap()["error"]["code"],
                    "duplicate_repair_action"
                );
                results.remove(&session.id).unwrap()
            }
            3 => {
                assert!(receipt.success, "{:?}", receipt.error);
                let output = &receipt.structured_content.as_ref().unwrap()["outputs"][0];
                let transcript: Value =
                    serde_json::from_str(output["value_chunk"].as_str().unwrap()).unwrap();
                assert!(
                    transcript["messages"]
                        .to_string()
                        .contains("Missing source reference")
                );
                results.remove(&session.id).unwrap()
            }
            _ => panic!("unexpected tool request"),
        };
        self.pending
            .lock()
            .unwrap()
            .insert(session.id.clone(), next);
        Ok(())
    }
}

#[test]
fn paused_step_keeps_observed_tool_call_and_resumes_the_original_turn() {
    use std::sync::atomic::Ordering;
    let path = tempfile::tempdir().unwrap();
    let mut e = engine(path.path());
    let harness = Arc::new(RoundWorker::default());
    harness.hold_calls.store(true, Ordering::Relaxed);
    e.harness = harness.clone();
    let mut doc = document();
    let step = &mut doc["steps"][0];
    step["executor"] = json!({"type":"agent","role_ref":"software-development.role-analyst:2"});
    step["task_instructions"] = json!("Verify the source reference and submit the result.");
    step["outputs"] = json!({"result":{"delivery_ref":"fixture-delivery-object:1"}});
    let root = start(&e, doc);
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    for _ in 0..12 {
        drive_manager(&e);
        if !harness.pending.lock().unwrap().is_empty() {
            break;
        }
    }
    assert_eq!(harness.pending.lock().unwrap().len(), 1);
    let first = runtime(&e, &root)["runtime"]["steps"][0].clone();
    cmd(
        &e,
        "workflow.pause",
        Some(&root),
        json!({"reason":"pause during read"}),
    )
    .unwrap();
    harness.hold_calls.store(false, Ordering::Relaxed);
    for _ in 0..4 {
        drive_manager(&e);
    }
    assert!(harness.pending.lock().unwrap().is_empty());
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "running"
    );
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|g| g.r#type == "provider_poll_pending" && g.data["status"] == "prepared")
    );
    cmd(
        &e,
        "workflow.resume",
        Some(&root),
        json!({"reason":"continue read"}),
    )
    .unwrap();
    for _ in 0..12 {
        drive_manager(&e);
        if runtime(&e, &root)["runtime"]["steps"][0]["status"] != "running" {
            break;
        }
    }
    let after = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(after["id"], first["id"]);
    assert_eq!(after["session_id"], first["session_id"]);
    assert_eq!(harness.tasks.lock().unwrap().len(), 1);
    // RoundWorker's first round deliberately returns a business blocker.
    assert_eq!(after["status"], "failed", "{}", after["reason"]);
    assert!(after.to_string().contains("Missing source reference"));
}

#[test]
fn step_session_resumes_after_restart_with_two_failures_and_their_feedback() {
    let path = tempfile::tempdir().unwrap();
    let mut e = engine(path.path());
    let harness = Arc::new(RoundWorker::default());
    e.harness = harness.clone();
    let mut doc = document();
    let step = &mut doc["steps"][0];
    step["executor"] = json!({"type":"agent","role_ref":"software-development.role-analyst:2"});
    step["task_instructions"] = json!("Verify the source reference and submit the result.");
    step["outputs"] = json!({"result":{"delivery_ref":"fixture-delivery-object:1"}});
    // One turn per session: a defective reply ends the round instead of being corrected in it.
    step["budget"] = json!({"timeout_seconds":600,"max_turns":1,"retry_limit":5});
    let root = start(&e, doc);
    let mut logical = Value::Null;
    let mut sessions = BTreeSet::new();
    let mut executions = BTreeSet::new();
    for round in 1..=3 {
        if round > 1 {
            let reason = if round == 2 {
                "Read the source reference"
            } else {
                "Only correct the report summary"
            };
            let queued = cmd(
                &e,
                "workflow.step.retry",
                Some(&root),
                json!({"step":"one","reason":reason}),
            )
            .unwrap();
            assert!(queued["execution"]["session_round"].is_null());
            assert_eq!(queued["execution"]["step_session_id"], logical);
            assert!(queued["execution"]["session_id"].is_null());
        }
        let record = e
            .store
            .snapshot()
            .unwrap()
            .configuration(&root)
            .unwrap()
            .clone();
        let command = Command {
            command_id: id(),
            target: Some(root.clone()),
            expected_revision: Some(record.revision),
            payload: json!({"step":"one","execution_id":record.data["steps"][0]["id"],"plan_revision_id":record.data["active_plan_revision_id"]}),
        };
        let first = e
            .execute("workflow.step.dispatch", command.clone())
            .unwrap();
        assert_eq!(first, e.execute("workflow.step.dispatch", command).unwrap());
        for _ in 0..12 {
            drive_manager(&e);
            if runtime(&e, &root)["runtime"]["steps"][0]["status"] != "running" {
                break;
            }
        }
        let work = runtime(&e, &root)["runtime"].clone();
        let current = &work["steps"][0];
        if round == 1 {
            logical = current["step_session_id"].clone();
        }
        assert_eq!(current["step_session_id"], logical);
        assert_eq!(current["session_round"], round);
        assert_eq!(current["round"], 1);
        assert_eq!(current["sequence"], 1);
        assert_eq!(
            current["status"],
            if round < 3 {
                "failed"
            } else {
                "awaiting_acceptance"
            },
            "{}",
            current["reason"]
        );
        assert!(sessions.insert(current["session_id"].as_str().unwrap().to_string()));
        assert!(executions.insert(current["id"].as_str().unwrap().to_string()));
        if round == 2 {
            drop(e);
            e = engine(path.path());
            e.harness = harness.clone();
        }
    }
    let tasks = harness.tasks.lock().unwrap();
    assert_eq!(tasks.len(), 3);
    let prior = &tasks[2]["runtime_context"]["step_session"]["prior_rounds"];
    assert_eq!(prior.as_array().unwrap().len(), 2);
    let check = &tasks[2]["runtime_context"]["step_session"]["completion_check"];
    assert_eq!(
        check["execution_ids"],
        json!([prior[0]["execution_id"], prior[1]["execution_id"]])
    );
    assert_eq!(
        check["execution_ids"],
        tasks[2]["output_contract"]["properties"]["failure_resolutions"]["required"]
    );
    assert!(
        check["instructions"]
            .as_str()
            .unwrap()
            .contains("failure_resolutions")
    );
    assert!(
        tasks[0]["runtime_context"]["step_session"]
            .get("completion_check")
            .is_none()
    );
    assert_eq!(prior[0]["failure"]["message"], "Missing source reference");
    assert_eq!(prior[1]["failure"]["code"], "output_invalid");
    assert_eq!(prior[0]["calls"].as_array().unwrap().len(), 2);
    assert_eq!(prior[1]["calls"][0]["status"], "succeeded");
    assert_eq!(
        prior[0]["feedback"][0]["reason"],
        "Read the source reference"
    );
    assert_eq!(
        prior[1]["feedback"][0]["reason"],
        "Only correct the report summary"
    );
    let work = runtime(&e, &root)["runtime"].clone();
    let params =
        json!({"project_id":work["project_id"],"owner_id":work["owner_id"],"instance_id":root});
    let list = e.query("query.workflow_executions", &params, 4).unwrap();
    let rows: Vec<_> = list["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["step_session_id"] == logical)
        .collect();
    assert_eq!(rows.len(), 3);
    for row in rows {
        let mut target = params.clone();
        target["execution_id"] = row["id"].clone();
        let detail = e.query("query.workflow_executions", &target, 4).unwrap();
        let history = detail["record"]["step_history"].as_array().unwrap();
        assert_eq!(
            history.len() as u64,
            row["session_round"].as_u64().unwrap() - 1
        );
        for (idx, visible) in history.iter().enumerate() {
            assert_eq!(visible["execution_id"], prior[idx]["execution_id"]);
            assert_eq!(
                visible["failure"]["message"],
                prior[idx]["failure"]["message"]
            );
            assert_eq!(visible["feedback"], prior[idx]["feedback"]);
            assert!(visible.get("calls").is_none() && visible.get("read_id").is_none());
        }
    }
    let contexts = e.query("query.workflow_contexts", &params, 4).unwrap();
    let rounds = contexts["agents"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|agent| agent["entries"].as_array().unwrap())
        .filter(|r| r["step_session_id"] == logical)
        .map(|r| r["session_round"].as_u64().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(rounds, BTreeSet::from([1, 2, 3]));
    let messages = e
        .store
        .read_resources(&[concurrency::ResourceKey::new(
            "workflow_round_messages",
            json!([
                work["project_id"],
                root,
                tasks[0]["source"]["execution_id"],
                tasks[0]["runtime_context"]["binding"]["session_id"]
            ])
            .to_string(),
        )])
        .unwrap();
    assert!(
        messages[0]
            .value
            .as_ref()
            .unwrap()
            .to_string()
            .contains("Missing source reference")
    );
}
