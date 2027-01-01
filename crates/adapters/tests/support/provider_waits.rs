//! Provider quota and throttle refusals: who waits, for how long, and what a wait costs.
//! The provider is scripted with the typed events the Harness adapters produce, and time
//! is a clock the test moves. No model, network or real waiting is involved.
use super::*;
use ports::ConversationObservation as O;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;

/// What the scripted provider does with one turn. Turns beyond the script succeed.
#[derive(Clone)]
enum Turn {
    /// A status event carrying the typed error, then a failed terminal.
    Refused(Value),
    /// The input is refused before the provider admits it.
    Rejected(Value),
    /// A tool runs first, then the provider refuses to go on.
    Interrupted(Value),
    /// The provider refuses to go on with a turn that was already running.
    CutOff(Value),
    /// The call to the provider broke off before anything was done.
    Broken(&'static str),
    /// The turn runs until the test calls `finish`.
    Running,
    Finished,
}

#[derive(Default)]
struct Provider {
    manager: NativeManager,
    script: Mutex<VecDeque<Turn>>,
    /// How many of the next sessions cannot be opened.
    closed: Mutex<usize>,
    pending: Mutex<BTreeMap<Id, (Id, Option<Turn>)>>,
    running: Mutex<BTreeMap<Id, Id>>,
    /// The account of the last request.
    scope: Mutex<Option<ProviderScope>>,
    stopped: Mutex<Vec<ports::WorkerStop>>,
    /// Every request that reached the provider, with the step it was for.
    sent: Mutex<Vec<Option<Value>>>,
}

impl Provider {
    fn refuse(&self, turns: impl IntoIterator<Item = Turn>) {
        self.script.lock().unwrap().extend(turns);
    }
    /// Lets every running turn complete.
    fn finish(&self) {
        let running = std::mem::take(&mut *self.running.lock().unwrap());
        let mut pending = self.pending.lock().unwrap();
        for (session, turn) in running {
            pending.insert(session, (turn, Some(Turn::Finished)));
        }
    }
    /// Breaks every running turn off with this refusal.
    fn interrupt(&self, mut error: Value) {
        if let Some(scope) = self.scope.lock().unwrap().clone() {
            error["provider_limit"]["scope"] = json!(scope);
        }
        let running = std::mem::take(&mut *self.running.lock().unwrap());
        let mut pending = self.pending.lock().unwrap();
        for (session, turn) in running {
            pending.insert(session, (turn, Some(Turn::CutOff(error.clone()))));
        }
    }
    fn requests(&self) -> usize {
        self.sent.lock().unwrap().len()
    }
}

fn admitted(turn: &str) -> Vec<O> {
    vec![
        O::Admitted {
            turn: turn.into(),
            message: Some(id()),
            external_turn: Some(id()),
        },
        O::Consumed {
            turn: turn.into(),
            message: None,
        },
    ]
}
fn message(turn: &str, kind: ConversationEventKind, content: &Value) -> O {
    O::Message {
        turn: turn.into(),
        key: id(),
        content: content.to_string(),
        kind,
        mode: MessageMode::Full,
        item: id(),
    }
}
fn end(turn: &str, outcome: ports::ProviderTerminal) -> O {
    O::Terminal {
        turn: turn.into(),
        outcome,
        reason: "fixture".into(),
        quiescent: true,
    }
}

impl ports::Harness for Provider {
    fn identity(&self) -> String {
        "fixture:provider-limits:v1".into()
    }
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        let mut closed = self.closed.lock().unwrap();
        if *closed > 0 {
            *closed -= 1;
            return Err(err("harness_start_failed", "容器没有启动").technical_not_applied());
        }
        runtime::IdleHarness.open_session(r)
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        // The refusal names the account of this very session, as the adapters do.
        let scope = ProviderScope::of(r.session.runtime_binding.as_ref().unwrap());
        *self.scope.lock().unwrap() = Some(scope.clone());
        let task = r.configured_task.as_ref().map(|task| task.task.clone());
        let worker = task.is_some();
        self.sent.lock().unwrap().push(task);
        let mut scripted = self.script.lock().unwrap().pop_front();
        if let Some(Turn::Refused(e) | Turn::Rejected(e) | Turn::Interrupted(e)) = &mut scripted {
            e["provider_limit"]["scope"] = json!(scope);
        }
        if !worker && scripted.is_none() {
            return self.manager.dispatch_turn(r);
        }
        self.pending
            .lock()
            .unwrap()
            .insert(r.session.id.clone(), (r.turn.id.clone(), scripted));
        Ok(())
    }
    fn poll_session(&self, session: &Session) -> Result<Vec<O>> {
        use ConversationEventKind::{Assistant, Status, Tool};
        if self.running.lock().unwrap().contains_key(&session.id) {
            return Ok(vec![]);
        }
        let Some((turn, scripted)) = self.pending.lock().unwrap().remove(&session.id) else {
            return self.manager.poll_session(session);
        };
        let mut frames = match scripted {
            Some(Turn::Finished | Turn::CutOff(_)) => vec![],
            _ => admitted(&turn),
        };
        match scripted {
            Some(Turn::Rejected(error)) => return Err(serde_json::from_value(error).unwrap()),
            Some(Turn::Running) => {
                let mut running = self.running.lock().unwrap();
                running.insert(session.id.clone(), turn);
            }
            Some(Turn::Refused(error)) => {
                frames.push(message(&turn, Status, &error));
                frames.push(end(&turn, ports::ProviderTerminal::Failed));
            }
            Some(Turn::Broken(reason)) => frames.push(O::Terminal {
                turn,
                outcome: ports::ProviderTerminal::Failed,
                reason: reason.into(),
                quiescent: true,
            }),
            Some(Turn::Interrupted(error) | Turn::CutOff(error)) => {
                frames.push(message(&turn, Tool, &json!({"command":"write"})));
                frames.push(message(&turn, Status, &error));
                frames.push(end(&turn, ports::ProviderTerminal::Failed));
            }
            None | Some(Turn::Finished) => {
                let reply = json!({"status":"completed","summary":"完成","outputs":{"report":{"done":true}}});
                frames.push(message(&turn, Assistant, &reply));
                frames.push(end(&turn, ports::ProviderTerminal::Completed));
            }
        }
        Ok(frames)
    }
    fn answer_tool_call(&self, s: &Session, v: &Value, r: &ToolReceipt) -> Result<()> {
        self.manager.answer_tool_call(s, v, r)
    }
    fn stop_session(&self, s: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        self.pending.lock().unwrap().remove(&s.id);
        self.running.lock().unwrap().remove(&s.id);
        let receipt = self.manager.stop_session(s, e)?;
        self.stopped.lock().unwrap().push(receipt.clone());
        Ok(receipt)
    }
    fn inspect_worker_stop(
        &self,
        s: &Session,
        e: &RuntimeExecution,
    ) -> Result<Option<ports::WorkerStop>> {
        self.manager.inspect_worker_stop(s, e)
    }
    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
}

pub(super) struct Clock(AtomicU64);
impl Clock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    pub(super) fn advance(&self, by: u64) {
        self.0.fetch_add(by, Ordering::SeqCst);
    }
    fn set(&self, at: u64) {
        assert!(at >= self.now(), "time does not go back");
        self.0.store(at, Ordering::SeqCst);
    }
}
impl ports::ApplicationEnvironment for Clock {
    fn allocate_id(&self) -> String {
        uuid::Uuid::new_v4().to_string()
    }
    fn unix_millis(&self) -> u64 {
        self.now()
    }
    fn monotonic_clock(&self) -> Option<(String, u64)> {
        Some(("provider-fixture".into(), self.now()))
    }
}
pub(super) fn with_clock(work: impl FnOnce(&Clock)) {
    with_clock_behind(0, work);
}
/// `behind` starts the test clock that far in the past: the store's own scheduling hints
/// read the machine's clock, so a deadline set in the test is already due for them.
pub(super) fn with_clock_behind(behind: u64, work: impl FnOnce(&Clock)) {
    let start = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        - behind;
    let clock = Arc::new(Clock(AtomicU64::new(start)));
    with_application_environment(clock.clone(), || work(&clock));
}

fn limit(kind: ProviderLimitKind, resets_at: Option<u64>) -> ProviderLimit {
    ProviderLimit {
        kind,
        scope: ProviderScope {
            provider: "fixture".into(),
            account: "shared".into(),
            model: "model".into(),
        },
        effect: ProviderLimitEffect::None,
        code: Some("1308".into()),
        resets_at,
        retry_after_ms: None,
    }
}
fn quota(resets_at: Option<u64>) -> Value {
    json!(limit(ProviderLimitKind::Quota, resets_at).error("额度已用完（HTTP 429）"))
}

fn controller(e: &Engine, id: &str) -> Value {
    e.store
        .snapshot()
        .unwrap()
        .configuration(id)
        .unwrap()
        .data
        .clone()
}
fn drive(e: &Engine, cycles: usize) {
    for _ in 0..cycles {
        drive_manager_cycle(e, true, false);
        e.evaluate_workflows().unwrap();
    }
}
fn due(e: &Engine) -> Vec<SchedulingStage> {
    e.scheduling_hints()
        .unwrap()
        .stages
        .into_iter()
        .filter(|stage| {
            matches!(
                stage,
                SchedulingStage::Controllers
                    | SchedulingStage::Workflows
                    | SchedulingStage::Conversations
            )
        })
        .collect()
}

/// A root whose manager the scripted provider runs.
fn managed(path: &std::path::Path, provider: &Arc<Provider>) -> (Engine, Id, Id) {
    let mut e = engine(path);
    e.harness = provider.clone();
    let root = start(&e, document());
    let open = cmd(
        &e,
        "orchestration.open",
        Some(&root),
        json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")}),
    )
    .unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    (e, root, open["id"].as_str().unwrap().into())
}

/// The ledger of a step whose Agent called `handler` before it was cut off.
fn called(e: &Engine, execution: &str, handler: &str, status: &str) {
    let project = e.store.snapshot().unwrap().projects[0].id.clone();
    let mut row = devdesk_core::extension_runtime::record(
        "platform_call",
        execution.into(),
        Scope::project(project),
        handler.into(),
        1,
        None,
        json!({"handler":handler,"status":status,"remote_effect":"applied"}),
        false,
    );
    row.id = format!("platform-call-{handler}");
    e.store
        .seed_fixture_state(None, &mut |state| {
            state.governance.push(row.clone());
            Ok(Value::Null)
        })
        .unwrap();
}

/// A dispatched agent step that may not be retried even once.
fn worker(path: &std::path::Path, provider: &Arc<Provider>) -> (Engine, Id) {
    let mut e = engine(path);
    e.harness = provider.clone();
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
            {"stage":"work","key":"write","name":"Write","executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},
             "task_instructions":"Write the report.","budget":{"timeout_seconds":600,"max_turns":1,"retry_limit":0},
             "outputs":{"report":{"delivery_ref":"fixture-delivery-object:1"}}}]}),
    );
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"write"}),
    )
    .unwrap();
    (e, root)
}
fn step(e: &Engine, root: &str) -> Value {
    runtime(e, root)["runtime"]["steps"][0].clone()
}
fn wake_at(step: &Value) -> u64 {
    step["provider_wait"]["wake_at"].as_u64().unwrap()
}
fn retries(e: &Engine, root: &str) -> u64 {
    let header = extension_runtime::WorkflowHeaderFacts::read(e, root).unwrap();
    let resources = header.step(e, "write").unwrap();
    e.logical_retries(&resources).unwrap().1
}

/// DSH reports the refusal as a typed status event, and a provider can refuse the
/// input before admitting it. Neither leaves a reason that starts with the code.
#[test]
fn a_manager_waits_whichever_way_the_provider_reports_the_refusal() {
    for turn in [Turn::Refused as fn(Value) -> Turn, Turn::Rejected] {
        with_clock(|clock| {
            let directory = tempfile::tempdir().unwrap();
            let provider = Arc::new(Provider::default());
            let (e, root, manager) = managed(directory.path(), &provider);
            let reset = clock.now() + 5 * HOUR;
            provider.refuse([turn(quota(Some(reset)))]);
            drive(&e, 12);
            let held = controller(&e, &manager);
            assert_eq!(held["status"], "active", "a wait is not a failure: {held}");
            assert_eq!(held["run_state"], "rate_limited");
            assert!(held["resume_at"].as_u64().unwrap() >= reset);
            assert!(held["reason"].as_str().unwrap().contains("自动重试"));
            assert_eq!(e.provider_waits(&root).unwrap().len(), 1);
            // Nothing polls the provider or the store until the limit lifts.
            clock.advance(4 * HOUR);
            assert_eq!(due(&e), vec![]);
            drive(&e, 5);
            assert_eq!(provider.requests(), 1);
            assert!(!e.workflow_controller_requires_recovery(&root).unwrap());
            clock.set(held["resume_at"].as_u64().unwrap());
            assert_eq!(due(&e), vec![SchedulingStage::Controllers]);
            drive(&e, 1);
            let next = controller(&e, &manager);
            assert_eq!(next["epoch"], held["epoch"].as_u64().unwrap() + 1);
            assert_eq!(next["timeout_restarts"], 0);
            drive(&e, 6);
            assert!(provider.requests() > 1, "the woken manager works again");
            assert_eq!(e.provider_waits(&root).unwrap().len(), 0);
        });
    }
}

#[test]
fn a_step_waits_out_a_five_hour_window_across_a_host_restart_without_spending_a_retry() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root) = worker(directory.path(), &provider);
        // The window ends after midnight whatever the time is now.
        let reset = clock.now() + 25 * HOUR;
        provider.refuse([Turn::Refused(quota(Some(reset)))]);
        drive(&e, 6);
        let held = step(&e, &root);
        assert_eq!(held["status"], "running", "{held}");
        assert!(held["failure"].is_null());
        assert!(wake_at(&held) >= reset && wake_at(&held) < reset + MINUTE);
        assert_eq!(e.provider_waits(&root).unwrap()[0].wait.attempts, 1);
        assert_eq!(provider.requests(), 1);
        clock.advance(20 * HOUR);
        assert_eq!(due(&e), vec![]);
        drop(e);

        let mut e = engine(directory.path());
        e.harness = provider.clone();
        drive(&e, 4);
        assert_eq!(
            provider.requests(),
            1,
            "a restart does not wake anyone early"
        );
        clock.set(wake_at(&held));
        assert_eq!(due(&e), vec![SchedulingStage::Workflows]);
        drive(&e, 8);
        let done = step(&e, &root);
        assert_eq!(done["id"], held["id"], "the same execution goes on");
        assert_eq!(done["status"], "awaiting_acceptance", "{done}");
        assert_eq!(provider.requests(), 2);
        assert_eq!(retries(&e, &root), 0);
        let sent = provider.sent.lock().unwrap().clone();
        let input = |task: &Option<Value>| {
            let task = task.as_ref().unwrap();
            (task["task_instructions"].clone(), task["inputs"].clone())
        };
        assert_eq!(input(&sent[0]), input(&sent[1]));
    });
}

/// A Host that is stopped cuts the turn off. That says nothing about the step, so however often
/// it happens, the retries of the step are still there when it fails by itself.
#[test]
fn a_turn_cut_off_by_stopping_the_host_spends_no_retry() {
    let directory = tempfile::tempdir().unwrap();
    let provider = Arc::new(Provider::default());
    let (mut e, root) = worker(directory.path(), &provider);
    for _ in 0..3 {
        provider.refuse([Turn::Running]);
        drive(&e, 4);
        assert_eq!(step(&e, &root)["status"], "running");
        e.stop_owned_runtime().unwrap();
        provider.running.lock().unwrap().clear();
        drop(e);
        e = engine(directory.path());
        e.harness = provider.clone();
        drive(&e, 12);
        let stopped = step(&e, &root);
        assert_eq!(stopped["status"], "needs_reconciliation", "{stopped}");
        // The platform checks that the writer is gone, then does the step again.
        cmd(
            &e,
            "workflow.step.retry",
            Some(&root),
            json!({"step":"write","reason":"Host 已重新启动"}),
        )
        .unwrap();
        drive(&e, 4);
        let again = step(&e, &root);
        if again["status"] == "ready" || again["status"] == "pending" {
            cmd(
                &e,
                "workflow.step.dispatch",
                Some(&root),
                json!({"step":"write"}),
            )
            .unwrap();
        }
        assert_eq!(retries(&e, &root), 0);
    }
    drive(&e, 8);
    let done = step(&e, &root);
    assert_eq!(done["status"], "awaiting_acceptance", "{done}");
    assert_eq!(retries(&e, &root), 0);
}

#[test]
fn repeated_refusals_without_a_stated_reset_wait_longer_each_time() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root) = worker(directory.path(), &provider);
        provider.refuse(vec![Turn::Rejected(quota(None)); 4]);
        let mut delays = vec![];
        let mut execution = Value::Null;
        for refusal in 1..=4 {
            drive(&e, 6);
            let held = step(&e, &root);
            assert_eq!(held["status"], "running", "{held}");
            assert_eq!(held["provider_wait"]["attempts"], refusal);
            assert_eq!(provider.requests(), refusal);
            assert!(execution.is_null() || execution == held["id"]);
            execution = held["id"].clone();
            delays.push(wake_at(&held) - clock.now());
            // A step's own time limit does not run while it is held.
            clock.set(wake_at(&held));
        }
        assert!(
            delays.windows(2).all(|pair| pair[0] < pair[1]),
            "{delays:?}"
        );
        assert!(delays[3] <= 40 * MINUTE);
        drive(&e, 8);
        let done = step(&e, &root);
        assert_eq!(done["status"], "awaiting_acceptance", "{done}");
        assert_eq!(done["id"], execution);
        assert_eq!(retries(&e, &root), 0);
    });
}

#[test]
fn two_managers_on_one_account_send_one_probe_and_follow_one_after_the_other() {
    with_clock(|clock| {
        let provider = Arc::new(Provider::default());
        let directories = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        // One Host clones its adapters into every project engine.
        let shared = ports::ExecutionAdapters::new(provider.clone());
        let mut open = vec![];
        for directory in &directories {
            drop(managed(directory.path(), &provider));
            let e = Engine::new(
                Arc::new(SqliteStore::open_fixture(directory.path()).unwrap()),
                Arc::new(FileArtifacts::new(directory.path().into())),
                shared.clone(),
            );
            let state = e.store.snapshot().unwrap();
            let manager = state
                .governance
                .iter()
                .find(|row| row.r#type == "workflow_controller")
                .unwrap()
                .id
                .clone();
            open.push((e, manager));
        }
        let reset = clock.now() + HOUR;
        provider.refuse(vec![Turn::Refused(quota(Some(reset))); 3]);
        for (e, _) in &open {
            drive(e, 12);
        }
        assert_eq!(provider.requests(), 2);
        clock.set(reset + 5 * MINUTE);
        // The first to come probes and is refused again, which holds the other back too.
        for (e, _) in &open {
            drive(e, 6);
        }
        assert_eq!(provider.requests(), 3, "one probe for the account");
        let probed = controller(&open[0].0, &open[0].1);
        assert_eq!(probed["provider_wait"]["attempts"], 2);
        assert_eq!(
            controller(&open[1].0, &open[1].1)["provider_wait"]["attempts"],
            1
        );
        clock.set(probed["resume_at"].as_u64().unwrap());
        drive(&open[0].0, 1);
        drive(&open[1].0, 4);
        assert_eq!(
            controller(&open[1].0, &open[1].1)["run_state"],
            "rate_limited",
            "the second waits for the probe's answer"
        );
        drive(&open[0].0, 6);
        assert_eq!(
            open[0]
                .0
                .provider_waits(&root_of(&open[0].0))
                .unwrap()
                .len(),
            0
        );
        clock.advance(MINUTE);
        drive(&open[1].0, 6);
        assert_eq!(
            open[1]
                .0
                .provider_waits(&root_of(&open[1].0))
                .unwrap()
                .len(),
            0
        );
    });
}
fn root_of(e: &Engine) -> Id {
    e.store
        .snapshot()
        .unwrap()
        .governance
        .iter()
        .find(|row| row.r#type == "workflow_instance")
        .unwrap()
        .id
        .clone()
}

#[test]
fn a_pause_and_a_stop_win_over_the_wake_up() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root) = worker(directory.path(), &provider);
        provider.refuse([Turn::Refused(quota(Some(clock.now() + HOUR)))]);
        drive(&e, 6);
        cmd(&e, "workflow.pause", Some(&root), json!({"reason":"hold"})).unwrap();
        clock.set(wake_at(&step(&e, &root)) + HOUR);
        assert_eq!(due(&e), vec![]);
        drive(&e, 4);
        assert_eq!(provider.requests(), 1);
        assert_eq!(e.provider_waits(&root).unwrap().len(), 1);
        // Resuming the workflow lets the overdue wake-up happen; a stop still beats it.
        cmd(&e, "workflow.resume", Some(&root), json!({"reason":"go"})).unwrap();
        let held = step(&e, &root);
        cmd(
            &e,
            "workflow.execution.stop",
            Some(&root),
            json!({"execution_id":held["id"],"reason":"stop"}),
        )
        .unwrap();
        drive(&e, 4);
        let stopped = step(&e, &root);
        assert_eq!(stopped["status"], "cancelled", "{stopped}");
        assert!(stopped["provider_wait"].is_null());
        assert_eq!(provider.requests(), 1);
    });
}

/// The refused turn had taken the operator's message. Its successor starts a new session and is
/// told again, once, whichever way the turn ended.
#[test]
fn a_message_of_a_turn_the_provider_refused_reaches_the_successor() {
    for refusal in [0, 1] {
        with_clock(|clock| {
            let directory = tempfile::tempdir().unwrap();
            let provider = Arc::new(Provider::default());
            let (e, _, manager) = managed(directory.path(), &provider);
            provider.refuse([match refusal {
                0 => Turn::Refused(quota(Some(clock.now() + HOUR))),
                _ => Turn::Broken("connection reset"),
            }]);
            cmd(
                &e,
                "orchestration.input",
                Some(&manager),
                json!({"epoch":1,"input":"先处理第二步"}),
            )
            .unwrap();
            let told = || {
                let state = e.store.snapshot().unwrap();
                state
                    .turns
                    .iter()
                    .map(|turn| {
                        serde_json::from_str::<Value>(&turn.input).unwrap()["user_messages"].clone()
                    })
                    .collect::<Vec<_>>()
            };
            drive(&e, 12);
            assert_eq!(told(), [json!(["先处理第二步"])]);
            clock.advance(2 * HOUR);
            drive(&e, 6);
            let told = told();
            assert_eq!(told[1], json!(["先处理第二步"]), "{told:?}");
            assert!(
                told[2..].iter().all(|words| words == &json!([])),
                "{told:?}"
            );
        });
    }
}

#[test]
fn a_waiting_manager_keeps_messages_and_yields_to_a_takeover() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, _, manager) = managed(directory.path(), &provider);
        provider.refuse([Turn::Refused(quota(Some(clock.now() + HOUR)))]);
        drive(&e, 12);
        let held = controller(&e, &manager);
        cmd(
            &e,
            "orchestration.input",
            Some(&manager),
            json!({"epoch":held["epoch"],"input":"先处理第二步"}),
        )
        .unwrap();
        drive(&e, 3);
        let still = controller(&e, &manager);
        assert_eq!(still["run_state"], "rate_limited");
        assert_eq!(still["resume_at"], held["resume_at"]);
        assert_eq!(provider.requests(), 1);
        cmd(
            &e,
            "orchestration.takeover",
            Some(&manager),
            json!({"epoch":held["epoch"],"reason":"by hand"}),
        )
        .unwrap();
        clock.set(held["resume_at"].as_u64().unwrap() + HOUR);
        drive(&e, 4);
        let taken = controller(&e, &manager);
        assert_eq!(taken["status"], "paused");
        assert!(taken["provider_wait"].is_null() && taken["resume_at"].is_null());
        assert_eq!(provider.requests(), 1);
    });
}

#[test]
fn a_planning_manager_waits_and_its_request_does_not_expire() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let mut e = engine(directory.path());
        e.harness = provider.clone();
        let planned = auto_plan::reserved(&e);
        let manager = planned["data"]["controller_id"].as_str().unwrap();
        let owner = planned["data"]["owner_id"].as_str().unwrap();
        let reset = clock.now() + 5 * HOUR;
        provider.refuse([Turn::Refused(quota(Some(reset)))]);
        drive(&e, 12);
        let held = controller(&e, manager);
        assert_eq!(held["run_state"], "rate_limited", "{held}");
        assert!(held["planning"]["expires_at"].as_u64().unwrap() > reset);
        assert!(e.planning_provider_wait(owner).unwrap().is_some());
        assert!(
            !e.planning_requires_recovery(owner, planned["id"].as_str().unwrap())
                .unwrap()
        );
        clock.set(held["resume_at"].as_u64().unwrap());
        assert_eq!(due(&e), vec![SchedulingStage::Controllers]);
        drive(&e, 1);
        let next = controller(&e, manager);
        assert_eq!(next["epoch"], held["epoch"].as_u64().unwrap() + 1);
        assert_eq!(
            next["planning"]["request_id"],
            held["planning"]["request_id"]
        );
        assert!(next["planning"]["expires_at"].as_u64().unwrap() > clock.now());
        assert!(e.planning_provider_wait(owner).unwrap().is_none());
    });
}

/// Planning comes before the root exists, and nobody else can move the work at that point.
#[test]
fn a_planning_manager_that_ran_out_of_time_gets_successors_until_a_person_is_needed() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let mut e = engine(directory.path());
        e.harness = provider.clone();
        let planned = auto_plan::reserved(&e);
        let root = planned["id"].as_str().unwrap();
        let manager = planned["data"]["controller_id"].as_str().unwrap();
        let owner = planned["data"]["owner_id"].as_str().unwrap();
        let stopped = || e.stopped_manager_reason(owner, root).unwrap();
        let time_out = || {
            clock.advance(HOUR);
            drive(&e, 12);
        };
        provider.refuse([Turn::Running, Turn::Running, Turn::Running]);
        drive(&e, 12);
        assert_eq!(provider.requests(), 1);
        time_out();
        let next = controller(&e, manager);
        assert_eq!(next["status"], "active", "{next}");
        assert_eq!(
            (&next["epoch"], &next["timeout_restarts"]),
            (&json!(2), &json!(1))
        );
        assert!(next["planning"].is_object() && next["root_instance_id"].is_null());
        assert_eq!(provider.requests(), 2);
        assert_eq!(stopped(), None);

        // A completed turn is progress, so the next interruption is a new one.
        provider.finish();
        drive(&e, 12);
        assert_eq!(controller(&e, manager)["timeout_restarts"], 0);
        provider.refuse([Turn::Running]);
        cmd(
            &e,
            "orchestration.input",
            Some(manager),
            json!({"epoch":2,"input":"go on"}),
        )
        .unwrap();
        drive(&e, 12);
        assert_eq!(provider.requests(), 3);
        time_out();
        assert_eq!(controller(&e, manager)["epoch"], 3);
        // No successor gets anything done. Each one waits longer, and the third is the last.
        provider.refuse([Turn::Running, Turn::Running]);
        for epoch in [3, 4] {
            time_out();
            let waiting = controller(&e, manager);
            assert_eq!(waiting["run_state"], "timeout_recovery", "{waiting}");
            assert_eq!(waiting["epoch"], epoch);
            assert_eq!(stopped(), None);
            time_out();
            assert_eq!(controller(&e, manager)["epoch"], epoch + 1);
        }
        time_out();
        let ended = controller(&e, manager);
        assert_eq!(
            (&ended["status"], &ended["run_state"], &ended["epoch"]),
            (&json!("failed"), &json!("needs_attention"), &json!(5))
        );
        assert!(stopped().unwrap().contains("超时"));
    });
}

/// An outage of the provider is a plain failure: the step says what happened, nobody has to
/// find out first whether it did anything, and one retry goes on.
#[test]
fn a_broken_connection_is_named_and_one_retry_goes_on() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root) = worker(directory.path(), &provider);
        provider.refuse([Turn::Broken("provider_error：connection reset")]);
        drive(&e, 12);
        let failed = step(&e, &root);
        assert_eq!(failed["status"], "failed", "{failed}");
        assert_eq!(failed["failure"]["effect"], "not_applied");
        let reason = failed["reason"].as_str().unwrap();
        assert!(reason.contains("connection reset"), "{reason}");
        cmd(
            &e,
            "workflow.step.retry",
            Some(&root),
            json!({"execution_id":failed["id"],"reason":"连接已恢复"}),
        )
        .unwrap();
        let next = step(&e, &root);
        assert_ne!(next["id"], failed["id"]);
        assert_eq!(next["status"], "queued");
    });
}

#[test]
fn a_rejected_login_fails_clearly_and_can_be_retried() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root) = worker(directory.path(), &provider);
        let refused = limit(ProviderLimitKind::Auth, None).error("登录凭据被拒绝，请重新登录");
        provider.refuse([Turn::Rejected(json!(refused))]);
        drive(&e, 6);
        let failed = step(&e, &root);
        assert_eq!(failed["status"], "failed", "{failed}");
        assert_eq!(failed["failure"]["code"], "authentication_required");
        assert_eq!(failed["failure"]["effect"], "not_applied");
        assert_eq!(e.provider_waits(&root).unwrap().len(), 0);
        cmd(
            &e,
            "workflow.step.retry",
            Some(&root),
            json!({"execution_id":failed["id"],"reason":"已重新登录"}),
        )
        .unwrap();
        assert_ne!(step(&e, &root)["id"], failed["id"]);
    });
}

/// Runs the Host until the manager stopped and its stopped worker is gone.
fn until_stopped(e: &Engine, manager: &str) -> Value {
    for _ in 0..12 {
        drive(e, 1);
        let row = controller(e, manager);
        if row["status"] == "failed" {
            return row;
        }
    }
    panic!("{}", controller(e, manager));
}

/// A turn that breaks off, and a session that cannot be opened, are tried again by the
/// platform: later each time, and not for ever.
#[test]
fn a_manager_cut_off_by_its_provider_gets_a_successor() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root, manager) = managed(directory.path(), &provider);
        provider.refuse([Turn::Broken("connection reset")]);
        let owner = controller(&e, &root)["owner_id"]
            .as_str()
            .unwrap()
            .to_owned();
        for (round, wait) in [30_000, 2 * MINUTE, 10 * MINUTE].into_iter().enumerate() {
            let stopped = until_stopped(&e, &manager);
            assert_eq!(stopped["run_state"], "timeout_recovery", "{stopped}");
            assert_eq!(stopped["timeout_restarts"], round);
            assert_eq!(stopped["resume_at"], clock.now() + wait);
            assert_eq!(e.stopped_manager_reason(&owner, &root).unwrap(), None);
            // The second and later attempts fail before a turn exists.
            *provider.closed.lock().unwrap() = 1;
            clock.advance(wait - 1);
            drive(&e, 2);
            assert_eq!(controller(&e, &manager)["epoch"], stopped["epoch"]);
            clock.advance(1);
            e.drive_controllers().unwrap();
            let next = controller(&e, &manager);
            assert_eq!(
                next["epoch"],
                stopped["epoch"].as_u64().unwrap() + 1,
                "{next}"
            );
        }
        let stopped = until_stopped(&e, &manager);
        assert_eq!(stopped["run_state"], "needs_attention", "{stopped}");
        let reason = e.stopped_manager_reason(&owner, &root).unwrap().unwrap();
        assert!(reason.contains("容器没有启动"), "{reason}");
        clock.advance(HOUR);
        drive(&e, 4);
        assert_eq!(controller(&e, &manager)["epoch"], stopped["epoch"]);
    });
}

#[test]
fn progress_resets_the_successor_count() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, _, manager) = managed(directory.path(), &provider);
        provider.refuse([
            Turn::Broken("connection reset"),
            Turn::Broken("connection reset"),
        ]);
        for wait in [30_000, 2 * MINUTE] {
            until_stopped(&e, &manager);
            clock.advance(wait);
        }
        for _ in 0..12 {
            drive(&e, 1);
            if controller(&e, &manager)["timeout_restarts"] == 0 {
                break;
            }
        }
        let working = controller(&e, &manager);
        assert_eq!(working["status"], "active", "{working}");
        assert_eq!(working["timeout_restarts"], 0, "{working}");
    });
}

/// The usual way a quota ends: in the middle of a step. The Agent had only used its own
/// tools, so the Host waits and sends the same execution again; no retry is spent.
#[test]
fn a_step_cut_off_midway_resumes_by_itself_without_a_retry() {
    for kind in [ProviderLimitKind::Quota, ProviderLimitKind::Unreachable] {
        with_clock(|clock| {
            let directory = tempfile::tempdir().unwrap();
            let provider = Arc::new(Provider::default());
            let (e, root) = worker(directory.path(), &provider);
            let reset = (kind == ProviderLimitKind::Quota).then(|| clock.now() + HOUR);
            let mut late = limit(kind, reset);
            late.effect = ProviderLimitEffect::Unknown;
            provider.refuse([Turn::Interrupted(json!(late.error("模型服务中断")))]);
            drive(&e, 6);
            let held = step(&e, &root);
            assert_eq!(held["status"], "running", "{held}");
            assert_eq!(held["provider_wait"]["state"], "waiting");
            assert_eq!(e.provider_waits(&root).unwrap().len(), 1);
            clock.set(wake_at(&held));
            drive(&e, 6);
            let done = step(&e, &root);
            assert_eq!(done["id"], held["id"]);
            assert_eq!(done["provider_wait"]["resumes"], 1, "{done}");
            assert_eq!(provider.requests(), 2);
            assert!(retries(&e, &root) <= 1);
        });
    }
}

/// A call whose outcome only its receiver knows is never repeated by the Host alone.
#[test]
fn a_step_that_called_something_outside_is_reconciled_instead_of_resent() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root) = worker(directory.path(), &provider);
        let mut late = limit(ProviderLimitKind::Quota, Some(clock.now() + HOUR));
        late.effect = ProviderLimitEffect::Unknown;
        provider.refuse([Turn::Running]);
        drive(&e, 6);
        let id = step(&e, &root)["id"].as_str().unwrap().to_owned();
        called(&e, &id, "workflow.delegation.offer", "needs_reconciliation");
        provider.interrupt(json!(late.error("额度已用完")));
        drive(&e, 6);
        clock.advance(2 * HOUR);
        drive(&e, 4);
        let stopped = step(&e, &root);
        assert_eq!(stopped["status"], "needs_reconciliation", "{stopped}");
        assert_eq!(stopped["failure"]["code"], "rate_limited");
        assert_eq!(e.provider_waits(&root).unwrap().len(), 0);
        assert_eq!(provider.requests(), 1);
    });
}

/// Another model replaces the waiting one: the wait ends as a failure without effect,
/// and the refused request never counted against the retries.
#[test]
fn a_cancelled_wait_leaves_a_step_that_is_free_to_retry() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root) = worker(directory.path(), &provider);
        provider.refuse([Turn::Refused(quota(Some(clock.now() + HOUR)))]);
        drive(&e, 6);
        let held = step(&e, &root);
        let execution = held["id"].as_str().unwrap();
        let context = InvocationContext::human(e.store.project_id());
        e.cancel_step_provider_wait(&root, execution, &context, "改用其他模型")
            .unwrap();
        assert_eq!(
            e.cancel_step_provider_wait(&root, execution, &context, "again")
                .unwrap_err()
                .code,
            "blocked"
        );
        let freed = step(&e, &root);
        assert_eq!(freed["status"], "failed");
        assert_eq!(freed["failure"]["effect"], "not_applied");
        clock.advance(2 * HOUR);
        drive(&e, 4);
        assert_eq!(provider.requests(), 1, "the old wait does not wake up");
        cmd(
            &e,
            "workflow.step.retry",
            Some(&root),
            json!({"execution_id":execution,"reason":"其他模型"}),
        )
        .unwrap();
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":"write"}),
        )
        .unwrap();
        drive(&e, 6);
        let done = step(&e, &root);
        assert_eq!(done["status"], "awaiting_acceptance", "{done}");
        assert_eq!(retries(&e, &root), 0);
    });
}

/// The successor is checked against the current configuration. A manager it no longer
/// allows stops with the reason, and the other managers of the project carry on.
#[test]
fn a_manager_that_cannot_restart_does_not_stop_its_neighbour() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, _, broken) = managed(directory.path(), &provider);
        provider.refuse([Turn::Refused(quota(Some(clock.now() + HOUR)))]);
        drive(&e, 12);
        let held = controller(&e, &broken);
        e.store
            .seed_fixture_state(None, &mut |state| {
                let row = state
                    .governance
                    .iter_mut()
                    .find(|row| row.id == broken)
                    .unwrap();
                row.data["harness_permission_ref"] = json!("retired-permission:1");
                row.content_hash = content_digest(&row.refs, &row.data);
                row.revision += 1;
                Ok(Value::Null)
            })
            .unwrap();
        let second = start(&e, document());
        let neighbour = cmd(
            &e,
            "orchestration.open",
            Some(&second),
            json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")}),
        )
        .unwrap();
        clock.set(held["resume_at"].as_u64().unwrap());
        drive(&e, 6);
        let stopped = controller(&e, &broken);
        assert_eq!(stopped["status"], "failed", "{stopped}");
        assert!(
            stopped["reason"]
                .as_str()
                .unwrap()
                .contains("更正后请恢复经理")
        );
        assert!(provider.requests() > 1, "the neighbour works");

        // Opened by hand and without a driver, it still wakes up from a wait of its own.
        let neighbour = neighbour["id"].as_str().unwrap();
        provider.refuse([Turn::Refused(quota(Some(clock.now() + HOUR)))]);
        cmd(
            &e,
            "orchestration.input",
            Some(neighbour),
            json!({"epoch":controller(&e, neighbour)["epoch"],"input":"继续"}),
        )
        .unwrap();
        drive(&e, 8);
        let held = controller(&e, neighbour);
        assert_eq!(held["run_state"], "rate_limited", "{held}");
        clock.set(held["resume_at"].as_u64().unwrap());
        drive(&e, 6);
        let woken = controller(&e, neighbour);
        assert_ne!(woken["run_state"], "rate_limited", "{woken}");
        assert_eq!(woken["epoch"], held["epoch"].as_u64().unwrap() + 1);
    });
}

/// The sender sees why its delegation stands still, and gets the time back.
#[test]
fn a_delegation_shows_the_receivers_wait_and_its_deadline_stands_still() {
    use workflow_delegation::{NAMESPACE, hold_for_provider, item};
    with_clock(|clock| {
        let provider = Arc::new(Provider::default());
        let (sender, receiver) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let source = engine(sender.path());
        start(&source, document());
        let (target, root) = worker(receiver.path(), &provider);
        let deadline = clock.now() + 2 * HOUR;
        let id = "a".repeat(64);
        let ticket = json!({"id":id,"status":"running","root":"sender-root","deadline":deadline,
            "target_root":root,"target_owner":"owner","events":[]});
        let put = |e: &Engine, key: String, value: &Value| {
            e.store
                .extension_state_put(NAMESPACE, &key, None, value)
                .unwrap()
        };
        put(&source, format!("out:{id}"), &ticket);
        put(&target, format!("in:{id}"), &ticket);
        put(
            &target,
            "parent:owner".into(),
            &json!({"id":id,"deadline":deadline}),
        );
        let sync = || {
            let out = item(&source, &format!("out:{id}")).unwrap();
            hold_for_provider(&source, &target, &out).unwrap().value
        };
        assert_eq!(sync(), ticket, "nothing waits yet");
        provider.refuse([Turn::Refused(quota(Some(clock.now() + 5 * HOUR)))]);
        drive(&target, 6);
        let wake = wake_at(&step(&target, &root));
        // The Host may look only after the original deadline has passed.
        clock.advance(3 * HOUR);
        let held = sync();
        assert_eq!(held["status"], "running");
        assert_eq!(held["provider_wait"]["kind"], "quota");
        assert_eq!(held["provider_wait"]["wake_at"], wake);
        assert_eq!(held["deadline"], wake + 2 * HOUR);
        assert_eq!(
            item(&target, &format!("in:{id}")).unwrap().value["deadline"],
            wake + 2 * HOUR
        );
        assert_eq!(
            item(&target, "parent:owner").unwrap().value["deadline"],
            wake + 2 * HOUR
        );
        let revision = item(&source, &format!("out:{id}")).unwrap().revision;
        assert_eq!(sync(), held);
        assert_eq!(
            item(&source, &format!("out:{id}")).unwrap().revision,
            revision,
            "an unchanged wait writes nothing"
        );
        clock.set(wake);
        drive(&target, 1);
        let resumed = sync();
        assert!(resumed["provider_wait"].is_null());
        assert_eq!(resumed["deadline"], clock.now() + 2 * HOUR);
    });
}

#[path = "runtime_adoption.rs"]
pub(crate) mod runtime_adoption;
