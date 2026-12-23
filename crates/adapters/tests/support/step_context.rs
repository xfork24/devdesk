//! What a step is told about the work around it, when it starts and again when
//! it resumes. The Agent is scripted; no model or container is involved.
use super::*;
use ports::ConversationObservation as O;
use std::sync::Mutex;

/// Asks one question on its first turn and completes on the next, keeping every
/// task it was given.
#[derive(Default)]
struct Asker {
    worker: NativeManager,
    tasks: Mutex<Vec<Value>>,
    pending: Mutex<BTreeMap<Id, Id>>,
}
impl ports::Harness for Asker {
    fn identity(&self) -> String {
        "fixture:asker:v1".into()
    }
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        runtime::IdleHarness.open_session(r)
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        let task = r.configured_task.as_ref().expect("a step turn");
        self.tasks.lock().unwrap().push(task.task.clone());
        self.pending
            .lock()
            .unwrap()
            .insert(r.session.id.clone(), r.turn.id.clone());
        Ok(())
    }
    fn poll_session(&self, session: &Session) -> Result<Vec<O>> {
        let Some(turn) = self.pending.lock().unwrap().remove(&session.id) else {
            return Ok(vec![]);
        };
        let reply = if self.tasks.lock().unwrap().len() == 1 {
            json!({"status":"needs_input","input_kind":"business_decision","summary":"Which unit applies?","outputs":{}})
        } else {
            json!({"status":"completed","summary":"done","outputs":{"report":{"done":true}}})
        };
        Ok(vec![
            O::Admitted {
                turn: turn.clone(),
                message: Some(id()),
                external_turn: Some(id()),
            },
            O::Consumed {
                turn: turn.clone(),
                message: None,
            },
            O::Message {
                turn: turn.clone(),
                key: id(),
                content: reply.to_string(),
                kind: ConversationEventKind::Assistant,
                mode: MessageMode::Full,
                item: id(),
            },
            O::Terminal {
                turn,
                outcome: ports::ProviderTerminal::Completed,
                reason: "fixture".into(),
                quiescent: true,
            },
        ])
    }
    fn stop_session(&self, s: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        self.worker.stop_session(s, e)
    }
    fn inspect_worker_stop(
        &self,
        s: &Session,
        e: &RuntimeExecution,
    ) -> Result<Option<ports::WorkerStop>> {
        self.worker.inspect_worker_stop(s, e)
    }
    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
}

/// The project's own services, with an answer that arrives while the step waits.
#[derive(Default)]
struct Clarified(Mutex<Vec<Value>>);
impl ports::DomainReader for Clarified {
    fn read(&self, _: &str, _: &str, _: Value) -> Result<Value> {
        Err(err("unsupported", "this fixture has no handler"))
    }
    fn step_context(&self, _: &Engine, root: &str) -> Result<Option<Value>> {
        let answers = self.0.lock().unwrap();
        Ok((!answers.is_empty()).then(|| json!({"root":root,"addenda":*answers})))
    }
}

#[test]
fn a_resumed_step_reads_the_clarifications_given_since_it_started() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let agent = Arc::new(Asker::default());
    let services = Arc::new(Clarified::default());
    e.harness = agent.clone();
    e.domain_reader = Some(services.clone());
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
            {"stage":"work","key":"write","name":"Write","executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},
             "task_instructions":"Write the report.","budget":{"timeout_seconds":600,"max_turns":4,"retry_limit":0},
             "inputs":{"brief":{"type":"constant","value":{"text":"short"}}},
             "outputs":{"report":{"delivery_ref":"fixture-delivery-object:1"}}}]}),
    );
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"write"}),
    )
    .unwrap();
    let drive = |until: &str| {
        for _ in 0..12 {
            drive_manager_cycle(&e, true, false);
            e.evaluate_workflows().unwrap();
            let step = runtime(&e, &root)["runtime"]["steps"][0].clone();
            if step["status"] == until {
                return;
            }
        }
        panic!("{}", runtime(&e, &root)["runtime"]["steps"][0]);
    };
    drive("waiting_input");
    let started = agent.tasks.lock().unwrap()[0]["runtime_context"].clone();
    assert!(started["clarifications"].is_null());
    let inputs = &started["step_inputs"]["inputs"];
    assert_eq!(
        inputs["brief"]["read"],
        json!({"method":"inline","at":"inputs.brief"})
    );

    services
        .0
        .lock()
        .unwrap()
        .push(json!({"version":1,"answer":"kilograms"}));
    cmd(
        &e,
        "workflow.step.input",
        Some(&root),
        json!({"step":"write","input":"See the clarification."}),
    )
    .unwrap();
    drive("awaiting_acceptance");
    let tasks = agent.tasks.lock().unwrap();
    assert_eq!(tasks.len(), 2);
    let resumed = &tasks[1]["runtime_context"];
    assert_eq!(resumed["clarifications"]["root"], json!(root));
    assert_eq!(
        resumed["clarifications"]["addenda"][0]["answer"],
        "kilograms"
    );
    // The guide belongs to this execution, so its references stay the same.
    assert_eq!(resumed["step_inputs"], started["step_inputs"]);
}

/// The project's own services, once they can answer the step themselves.
#[derive(Default)]
struct Settled(std::sync::atomic::AtomicBool);
impl ports::DomainReader for Settled {
    fn read(&self, _: &str, _: &str, _: Value) -> Result<Value> {
        Err(err("unsupported", "this fixture has no handler"))
    }
    fn step_verdict(
        &self,
        _: &Engine,
        _: &extension_runtime::WorkflowResources,
    ) -> Result<Option<Value>> {
        Ok(self
            .0
            .load(std::sync::atomic::Ordering::Relaxed)
            .then(|| json!({"summary":"decided","outputs":{"report":{"done":true}}})))
    }
}

/// Dispatches the one agent step of a new root and returns it with the number
/// of sessions the project has.
fn dispatched(settled: bool) -> (tempfile::TempDir, Engine, Id, usize) {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.domain_reader = Some(Arc::new(Settled(settled.into())));
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
            {"stage":"work","key":"write","name":"Write","executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},
             "task_instructions":"Write the report.","budget":{"timeout_seconds":600,"max_turns":4,"retry_limit":0},
             "outputs":{"report":{"delivery_ref":"fixture-delivery-object:1"}}}]}),
    );
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"write"}),
    )
    .unwrap();
    for _ in 0..4 {
        drive_manager_cycle(&e, true, false);
    }
    let sessions = e.store.snapshot().unwrap().sessions.len();
    (directory, e, root, sessions)
}

#[test]
fn a_step_the_platform_decided_ends_without_a_session() {
    let (_kept, e, root, sessions) = dispatched(true);
    assert_eq!(sessions, 0);
    let step = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(step["status"], "awaiting_acceptance", "{step}");
    assert!(step["session_id"].is_null() && step["turn_id"].is_null());
    let state = e.store.snapshot().unwrap();
    let output = state
        .configuration(step["outputs"]["report"].as_str().unwrap())
        .unwrap();
    assert_eq!(output.data["value"], json!({"done":true}));
    assert_eq!(output.data["provenance"]["kind"], "platform_verdict");
    accept(&e, &root, "write");
    let done = runtime(&e, &root);
    assert_eq!(done["runtime"]["steps"][0]["status"], "completed");
}

#[test]
fn a_step_the_platform_cannot_decide_opens_a_session() {
    let (_kept, _e, _root, sessions) = dispatched(false);
    assert_eq!(sessions, 1);
}

#[test]
fn a_verdict_refused_by_a_concurrent_change_is_given_again() {
    use devdesk_core::concurrency::{CommitOutcome, PreparedChangeSet};
    use std::sync::atomic::{AtomicBool, Ordering};
    /// Refuses the first admission of a verdict whose file is already sealed.
    struct Contended {
        inner: Arc<dyn ProjectStore>,
        armed: AtomicBool,
    }
    delegate_aux_store_ports!(Contended);
    impl ResourceCommitStore for Contended {
        fn root(&self) -> String {
            self.inner.root()
        }
        fn snapshot(&self) -> Result<ProjectState> {
            self.inner.snapshot()
        }
        delegated_resource_commit_store!();
        fn submit_changes(&self, changes: &PreparedChangeSet) -> Result<CommitOutcome> {
            if changes.command_id.starts_with("rust:")
                && changes
                    .changes
                    .iter()
                    .any(|c| c.resource.kind == "artifact")
                && self.armed.swap(false, Ordering::SeqCst)
            {
                return Err(err("revision_conflict", "changed at the same time"));
            }
            self.inner.submit_changes(changes)
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.domain_reader = Some(Arc::new(Settled(true.into())));
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
            {"stage":"work","key":"write","name":"Write","executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},
             "task_instructions":"Write the report.","budget":{"timeout_seconds":600,"max_turns":4,"retry_limit":0},
             "outputs":{"report":{"delivery_ref":"fixture-delivery-object:1"}}}]}),
    );
    let policy = rust_policy(&e, 16);
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy}),
    )
    .unwrap();
    let store = Arc::new(Contended {
        inner: e.store.clone(),
        armed: AtomicBool::new(true),
    });
    e.store = store.clone();
    for _ in 0..6 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    assert!(!store.armed.load(Ordering::SeqCst), "the conflict happened");
    let step = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(step["status"], "completed", "{step}");
}
