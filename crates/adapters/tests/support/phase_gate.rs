//! Generic phase with two independently named results and a post-approval tool.
//! The reviewer is a scripted native Harness. The test exercises the Host's
//! dispatch, typed deliveries and human decisions, not model quality.
use super::*;
use ports::ConversationObservation as O;
use std::sync::Mutex;

#[derive(Default)]
struct PhaseHarness {
    pending: Mutex<BTreeMap<Id, Vec<O>>>,
    stopped: Mutex<Vec<ports::WorkerStop>>,
}

impl ports::Harness for PhaseHarness {
    fn identity(&self) -> String {
        "fixture:phase-review:v1".into()
    }
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        runtime::IdleHarness.open_session(r)
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        let turn = r.turn.id.clone();
        let request: Value = serde_json::from_str(&r.turn.input).unwrap();
        assert_eq!(request["inputs"]["draft"], json!({"count":6}));
        self.pending.lock().unwrap().insert(r.session.id.clone(),vec![
            O::Admitted{turn:turn.clone(),message:Some(id()),external_turn:Some(id())},
            O::Consumed{turn:turn.clone(),message:None},
            O::Message{turn:turn.clone(),key:id(),kind:ConversationEventKind::Assistant,mode:MessageMode::Full,item:id(),
                content:json!({"status":"completed","summary":"核对冻结的数量","outputs":{"finding":{"verified":6}}}).to_string()},
            O::Terminal{turn,outcome:ports::ProviderTerminal::Completed,reason:"fixture".into(),quiescent:true},
        ]);
        Ok(())
    }
    fn stop_session(&self, s: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        self.pending.lock().unwrap().remove(&s.id);
        let receipt = ports::WorkerStop {
            operation_id: e.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: false,
        };
        self.stopped.lock().unwrap().push(receipt.clone());
        Ok(receipt)
    }
    fn inspect_worker_stop(
        &self,
        _: &Session,
        e: &RuntimeExecution,
    ) -> Result<Option<ports::WorkerStop>> {
        Ok(self
            .stopped
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.operation_id == e.operation_id)
            .cloned())
    }
    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
    fn poll_session(&self, session: &Session) -> Result<Vec<O>> {
        Ok(self
            .pending
            .lock()
            .unwrap()
            .remove(&session.id)
            .unwrap_or_default())
    }
}
fn open_phase(path: &std::path::Path) -> Engine {
    let e = Engine::new(
        Arc::new(SqliteStore::open_fixture(path).unwrap()),
        Arc::new(FileArtifacts::new(path.into())),
        ports::ExecutionAdapters::new(Arc::new(PhaseHarness::default())),
    )
    .with_tool_executor(Arc::new(NativeTools::new(path).unwrap()));
    e.bootstrap().unwrap();
    runtime::retired_configuration::install(&e);
    runtime::bind_default_permissions(&e);
    e
}

fn drive_to_gate(e: &Engine, root: &str) -> Value {
    for _ in 0..20 {
        e.drive_rust_workflows().unwrap();
        drive_manager(e);
        e.evaluate_workflows().unwrap();
        let state = runtime(e, root);
        let steps = &state["runtime"]["steps"];
        assert_eq!(steps[2]["status"], "queued");
        if steps[1]["status"] == "waiting_confirmation" {
            let review = &steps[1];
            assert!(review["outputs"]["finding"].is_string());
            return json!({"step":"verify","execution_id":review["id"],"input_digest":review["input_digest"],"outputs":review["outputs"]});
        }
    }
    panic!(
        "phase did not reach approval: {}",
        runtime(e, root)["runtime"]["steps"]
    );
}

#[test]
fn phase_preserves_primary_and_requires_exact_review_before_effect_across_restarts() {
    exercise_phase(true);
}

#[test]
fn phase_does_not_repeat_an_uncertain_effect_without_a_receipt_after_restart() {
    exercise_phase(false);
}

fn exercise_phase(committed: bool) {
    devdesk_engineering::register();
    let d = tempfile::tempdir().unwrap();
    let e = open_phase(d.path());
    let output = json!({"delivery_ref":"fixture-delivery-object:1"});
    let capture = |key: &str, count: u64| {
        json!({"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
        "arguments":{"material":{"type":"constant","value":{"count":count}}},"output_mapping":{key:"/inputs/material"}})
    };
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Count","dispatch":{"primary":"produce","reviews":["verify"]}}],"steps":[
            {"stage":"work","key":"produce","name":"Count","executor":capture("draft",6),"outputs":{"draft":output}},
            {"stage":"work","key":"verify","name":"Verify","dependencies":["produce"],"confirmation":"human",
             "executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},
             "task_instructions":"Read and verify the count.",
             "inputs":{"draft":{"type":"source","source":{"step":"produce","port":"draft"}}},"outputs":{"finding":output}},
            {"stage":"work","key":"deliver","name":"Deliver","dependencies":["verify"],"executor":capture("receipt",6),"outputs":{"receipt":output}}
        ]}),
    );
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":{"max_concurrency":2,"max_actions_per_tick":16,"lease_seconds":60,"max_retries":1,"retry_error_codes":["receipt_lost"]}}),
    )
    .unwrap();
    let first = drive_to_gate(&e, &root);
    let draft = runtime(&e, &root)["runtime"]["steps"][0]["outputs"]["draft"].clone();
    assert!(draft.is_string());
    assert!(
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":"deliver"})
        )
        .is_err()
    );
    assert!(cmd(&e, "workflow.step.accept", Some(&root), first.clone()).is_err());
    let mut forged = first.clone();
    forged["outputs"]["finding"] = draft.clone();
    assert!(cmd(&e, "workflow.step.confirm", Some(&root), forged).is_err());
    cmd(
        &e,
        "workflow.step.rework",
        Some(&root),
        json!({"step":"verify","reason":"复核原数量"}),
    )
    .unwrap();
    drop(e);
    let e = open_phase(d.path());
    let second = drive_to_gate(&e, &root);
    assert_ne!(first["outputs"], second["outputs"]);
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["outputs"]["draft"],
        draft
    );
    assert!(cmd(&e, "workflow.step.confirm", Some(&root), first).is_err());
    cmd(&e, "workflow.step.confirm", Some(&root), second.clone()).unwrap();
    drop(e);
    let e = open_phase(d.path());
    for _ in 0..12 {
        e.drive_rust_workflows().unwrap();
        if !e.pending_workflow_intents().unwrap().is_empty() {
            break;
        }
        e.evaluate_workflows().unwrap();
    }
    let intent = e
        .pending_workflow_intents()
        .unwrap()
        .into_iter()
        .find(|entry| entry.data["method"] == "workflow.tool.execute")
        .unwrap();
    let issued_id = runtime(&e, &root)["runtime"]["steps"][2]["id"].clone();
    assert!(issued_id.is_string());
    // Lose the transport reply on both sides of the durable enqueue boundary.
    // Only an exact command receipt may resolve the ambiguity on recovery.
    if committed {
        let c: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
        let prepared = e.prepare_configured_platform(&c).unwrap().unwrap();
        e.enqueue_prepared_platform_tool(&c, prepared.request(), &prepared)
            .unwrap();
    }
    let lost:Error = serde_json::from_value(json!({"code":"receipt_lost","message":"post-approval reply lost","execution_failure":{"kind":"technical","effect":"unknown"}})).unwrap();
    if !committed {
        e.observe_workflow_intent(&intent, &Err(lost.clone()))
            .unwrap();
        e.evaluate_workflows().unwrap();
        assert_eq!(
            runtime(&e, &root)["runtime"]["steps"][2]["failure"]["effect"],
            "unknown"
        );
    }
    drop(e);
    let e = open_phase(d.path());
    if committed {
        let recovered = e
            .pending_workflow_intents()
            .unwrap()
            .into_iter()
            .find(|r| r.id == intent.id)
            .unwrap();
        e.observe_workflow_intent(&recovered, &Err(lost)).unwrap();
    }
    for _ in 0..12 {
        if runtime(&e, &root)["runtime"]["status"] == "completed" {
            break;
        }
        e.drive_rust_workflows().unwrap();
        drive_manager(&e);
        e.evaluate_workflows().unwrap();
    }
    let state = runtime(&e, &root);
    let steps = &state["runtime"]["steps"];
    assert_eq!(steps[0]["outputs"]["draft"], draft);
    assert_eq!(steps[1]["outputs"], second["outputs"]);
    assert_eq!(steps[1]["id"], second["execution_id"]);
    let issued = &steps[2];
    assert_eq!(issued["id"], issued_id);
    assert_eq!(issued["sequence"], 1);
    assert!(e.pending_workflow_intents().unwrap().is_empty());
    if committed {
        assert_eq!(state["runtime"]["status"], "completed");
        assert!(issued["outputs"]["receipt"].is_string());
    } else {
        assert_ne!(state["runtime"]["status"], "completed");
        assert_eq!(issued["failure"]["effect"], "unknown");
        assert!(issued["outputs"]["receipt"].is_null());
        // A human retry requests reconciliation. No successor is dispatched.
        cmd(
            &e,
            "workflow.step.retry",
            Some(&root),
            json!({"step":"deliver","reason":"missing reply"}),
        )
        .unwrap();
        let waiting = runtime(&e, &root)["runtime"]["steps"][2].clone();
        assert_eq!(waiting["id"], issued_id);
        assert_eq!(waiting["sequence"], 1);
        assert!(
            waiting["runtime_context"]["reconciliation_request_id"].is_string(),
            "{waiting}"
        );
        assert!(e.pending_workflow_intents().unwrap().is_empty());
    }
}
