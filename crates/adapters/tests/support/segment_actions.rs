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
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":"software-development.agent-gpt-6-2-sol-team-manager:11"})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent"}),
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
    let controller=cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":"software-development.agent-gpt-6-2-sol-team-manager:11"})).unwrap()["id"].as_str().unwrap().to_owned();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent"}),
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
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":"software-development.agent-gpt-6-2-sol-team-manager:11"})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent"}),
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
    assert_eq!(
        current()["status"],
        "completed",
        "{}",
        runtime(&e, &root)["runtime"]["steps"][0]["reason"]
    );
}
