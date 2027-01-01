//! What a manager is offered, how it learns of new messages inside its turn, and what
//! happens when a turn moves nothing or a worker's reply is defective. The manager and the
//! workers are scripts: they only use what the platform hands them.
use super::provider_waits::with_clock_behind;
use super::*;
use ports::ConversationObservation as O;
use std::sync::Mutex;

/// One move of the scripted manager.
pub(super) enum Move {
    Call(String, Value),
    /// Stay in the turn without a move until the test releases it.
    Hold,
    End,
}
pub(super) fn call(entry: &Value, fill: Value) -> Move {
    let mut arguments = entry["arguments"].clone();
    for (path, value) in fill.as_object().unwrap() {
        let mut target = &mut arguments;
        let mut keys = path.split('.').peekable();
        while let Some(key) = keys.next() {
            if keys.peek().is_none() {
                target[key] = value.clone();
                break;
            }
            target = &mut target[key];
        }
    }
    Move::Call(entry["operation"].as_str().unwrap().to_owned(), arguments)
}

#[derive(Clone)]
pub(super) struct Turn {
    id: Id,
    external: String,
    input: Value,
    pub(super) replies: Vec<ToolReceipt>,
    holding: bool,
}
impl Turn {
    pub(super) fn holding(&self) -> bool {
        self.holding
    }
}
type Decide = Box<dyn Fn(&Turn) -> Move + Send + Sync>;
type Work = Box<dyn Fn(usize, &Value) -> String + Send + Sync>;

pub(super) struct Script {
    decide: Decide,
    work: Work,
    pub(super) turns: Mutex<BTreeMap<Id, Turn>>,
    frames: Mutex<BTreeMap<Id, Vec<O>>>,
    log: Mutex<Vec<Value>>,
    pub(super) worked: Mutex<Vec<Value>>,
    serial: std::sync::atomic::AtomicU64,
}
impl Script {
    pub(super) fn new(
        decide: impl Fn(&Turn) -> Move + Send + Sync + 'static,
        work: impl Fn(usize, &Value) -> String + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            decide: Box::new(decide),
            work: Box::new(work),
            turns: Default::default(),
            frames: Default::default(),
            log: Default::default(),
            worked: Default::default(),
            serial: Default::default(),
        })
    }
    /// The same provider in a copy of the run: its held turns go on under another script.
    pub(super) fn copied(
        &self,
        decide: impl Fn(&Turn) -> Move + Send + Sync + 'static,
        work: impl Fn(usize, &Value) -> String + Send + Sync + 'static,
    ) -> Arc<Self> {
        let next = Self::new(decide, work);
        *next.turns.lock().unwrap() = self.turns.lock().unwrap().clone();
        *next.frames.lock().unwrap() = self.frames.lock().unwrap().clone();
        *next.worked.lock().unwrap() = self.worked.lock().unwrap().clone();
        next.serial.store(
            self.serial.load(std::sync::atomic::Ordering::SeqCst),
            std::sync::atomic::Ordering::SeqCst,
        );
        next
    }
    fn advance(&self, session: &str) {
        let mut turns = self.turns.lock().unwrap();
        let turn = turns.get_mut(session).unwrap();
        let next = (self.decide)(turn);
        turn.holding = matches!(next, Move::Hold);
        let frame = match next {
            Move::Hold => return,
            Move::End => O::Terminal {
                turn: turn.id.clone(),
                outcome: ports::ProviderTerminal::Completed,
                reason: "fixture".into(),
                quiescent: true,
            },
            Move::Call(method, arguments) => {
                let n = self
                    .serial
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                O::ToolCall {
                    turn: turn.id.clone(),
                    request: json!(n),
                    thread: turn.external.clone(),
                    external_turn: format!("external-{}", turn.id),
                    call: format!("call-{n}"),
                    tool: format!("devdesk_{}", method.replace('.', "_")),
                    arguments,
                    workspace_dir: String::new(),
                }
            }
        };
        self.frames
            .lock()
            .unwrap()
            .entry(session.to_owned())
            .or_default()
            .push(frame);
    }
    pub(super) fn release(&self) {
        let held = self
            .turns
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, turn)| turn.holding)
            .map(|(session, _)| session.clone())
            .collect::<Vec<_>>();
        for session in held {
            self.advance(&session);
        }
    }
    pub(super) fn wakeups(&self) -> Vec<Value> {
        self.log.lock().unwrap().clone()
    }
}
fn message(turn: &str, text: String) -> O {
    O::Message {
        turn: turn.into(),
        key: id(),
        content: text,
        kind: ConversationEventKind::Assistant,
        mode: MessageMode::Full,
        item: id(),
    }
}
impl ports::Harness for Script {
    fn identity(&self) -> String {
        "fixture:manager-actions:v1".into()
    }
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        runtime::IdleHarness.open_session(r)
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        let session = r.session.id.clone();
        let mut frames = vec![
            O::Admitted {
                turn: r.turn.id.clone(),
                message: Some(id()),
                external_turn: Some(format!("external-{}", r.turn.id)),
            },
            O::Consumed {
                turn: r.turn.id.clone(),
                message: None,
            },
        ];
        if let Some(task) = &r.configured_task {
            let mut worked = self.worked.lock().unwrap();
            let task = json!({"task":task.task,"input":r.turn.input});
            frames.push(message(&r.turn.id, (self.work)(worked.len(), &task)));
            frames.push(O::Terminal {
                turn: r.turn.id.clone(),
                outcome: ports::ProviderTerminal::Completed,
                reason: "fixture".into(),
                quiescent: true,
            });
            worked.push(task);
            self.frames.lock().unwrap().insert(session, frames);
            return Ok(());
        }
        let input: Value = serde_json::from_str(&r.turn.input).unwrap();
        self.log.lock().unwrap().push(input.clone());
        self.frames.lock().unwrap().insert(session.clone(), frames);
        self.turns.lock().unwrap().insert(
            session.clone(),
            Turn {
                id: r.turn.id.clone(),
                external: r.session.external_session.clone().unwrap_or_default(),
                input,
                replies: vec![],
                holding: false,
            },
        );
        self.advance(&session);
        Ok(())
    }
    fn poll_session(&self, session: &Session) -> Result<Vec<O>> {
        Ok(self
            .frames
            .lock()
            .unwrap()
            .remove(&session.id)
            .unwrap_or_default())
    }
    fn answer_tool_call(&self, s: &Session, _: &Value, r: &ToolReceipt) -> Result<()> {
        self.turns
            .lock()
            .unwrap()
            .get_mut(&s.id)
            .unwrap()
            .replies
            .push(r.clone());
        self.advance(&s.id);
        Ok(())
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
    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
}

pub(super) fn managed(
    path: &std::path::Path,
    script: &Arc<Script>,
    graph: Value,
) -> (Engine, Id, Id) {
    managed_by(
        path,
        script,
        graph,
        crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),
    )
}
/// The same run under another revision of the manager, for the tools only that one holds.
pub(super) fn managed_by(
    path: &std::path::Path,
    script: &Arc<Script>,
    graph: Value,
    agent: &str,
) -> (Engine, Id, Id) {
    managed_with(path, script, agent, |_| graph)
}
/// The same run, with a workflow that refers to records the test creates first.
pub(super) fn managed_with(
    path: &std::path::Path,
    script: &Arc<Script>,
    agent: &str,
    graph: impl FnOnce(&Engine) -> Value,
) -> (Engine, Id, Id) {
    let mut e = engine(path);
    e.harness = script.clone();
    let graph = graph(&e);
    // A plan that names its manager is run by the agent bound to that role.
    let (role, agent) = match graph["orchestrator_role_ref"].as_str() {
        Some(role) => {
            let defaults = e.configuration_defaults(None).unwrap();
            (json!(role), defaults["role_agent_bindings"][role].clone())
        }
        None => (
            json!("software-development.role-team-manager:2"),
            json!(agent),
        ),
    };
    let root = start(&e, graph);
    let open = cmd(
        &e,
        "orchestration.open",
        Some(&root),
        json!({"role_ref":role,"agent_ref":agent}),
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
pub(super) fn drive(e: &Engine, cycles: usize) {
    for _ in 0..cycles {
        drive_manager_cycle(e, true, false);
        e.evaluate_workflows().unwrap();
    }
}
/// Cycles share a short time slice each, so a loaded machine needs more of them.
pub(super) fn drive_until(e: &Engine, reached: impl Fn() -> bool) {
    for _ in 0..80 {
        if reached() {
            return;
        }
        drive(e, 1);
    }
}
pub(super) fn records(e: &Engine, kind: &str) -> Vec<ConfigurationRecord> {
    e.store
        .snapshot()
        .unwrap()
        .governance
        .into_iter()
        .filter(|row| row.r#type == kind)
        .collect()
}
pub(super) fn controller(e: &Engine, id: &str) -> Value {
    e.store
        .snapshot()
        .unwrap()
        .configuration(id)
        .unwrap()
        .data
        .clone()
}
/// The list as the manager last saw it: from its wake-up, or from an inspection since.
pub(super) fn offered(turn: &Turn) -> Value {
    turn.replies
        .iter()
        .rev()
        .filter_map(|reply| reply.structured_content.as_ref())
        .find(|value| value["possible_actions"].is_object())
        .unwrap_or(&turn.input)["possible_actions"]
        .clone()
}
pub(super) fn inspect(turn: &Turn) -> Move {
    Move::Call(
        "workflow.inspect".into(),
        offered(turn)["wait"]["arguments"]
            .as_object()
            .map(|a| json!({"instance_id":a["instance_id"]}))
            .unwrap(),
    )
}
fn last_was(turn: &Turn, key: &str) -> bool {
    turn.replies.last().is_some_and(|reply| {
        reply
            .structured_content
            .as_ref()
            .is_some_and(|value| !value[key].is_null())
    })
}

/// The declared input of every kernel tool, by its qualified name.
pub(super) fn tool_schemas() -> BTreeMap<String, Value> {
    let tools = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../kernel/core/tools");
    std::fs::read_dir(tools)
        .unwrap()
        .map(|file| std::fs::read_to_string(file.unwrap().path()).unwrap())
        .map(|text| serde_json::from_str::<Value>(&text).unwrap())
        .map(|tool| {
            let name = tool["data"]["qualified_name"].as_str().unwrap().to_owned();
            (name, tool["data"]["input_schema"].clone())
        })
        .collect()
}
/// An entry satisfies the declared schema of its tool: the fixed arguments and the fields
/// the manager is asked to write cover what is required, and nothing else is there. This
/// is what the recorded wrong calls got wrong.
pub(super) fn assert_callable(schemas: &BTreeMap<String, Value>, entry: &Value, root: &str) {
    let schema = &schemas[entry["operation"].as_str().unwrap()];
    let arguments = entry["arguments"].as_object().unwrap();
    let filled = entry["fill"].as_object();
    for required in schema["required"].as_array().into_iter().flatten() {
        let key = required.as_str().unwrap();
        assert!(
            arguments.contains_key(key)
                || filled.is_some_and(|fill| fill
                    .keys()
                    .any(|name| name.split('.').next() == Some(key))),
            "{key} is missing: {entry}"
        );
    }
    for key in arguments.keys() {
        assert!(schema["properties"][key].is_object(), "{key}: {entry}");
    }
    assert!(
        !arguments.contains_key("decision_ref"),
        "a signature is never made up: {entry}"
    );
    assert!(
        arguments["instance_id"] == root,
        "only this root's own steps: {entry}"
    );
}
fn assert_offers_are_callable(script: &Script, root: &str) {
    let schemas = tool_schemas();
    let mut checked = 0;
    for wakeup in script.wakeups() {
        let actions = &wakeup["possible_actions"];
        for entry in actions["available"]
            .as_array()
            .unwrap()
            .iter()
            .chain([&actions["wait"]])
        {
            assert_callable(&schemas, entry, root);
            checked += 1;
        }
    }
    assert!(checked > 1);
}

#[test]
fn a_manager_that_only_copies_the_list_finishes_the_workflow() {
    let directory = tempfile::tempdir().unwrap();
    let script = Script::new(
        |turn| {
            // Every command is followed by a fresh list, so nothing is guessed.
            if turn.replies.len() % 2 == 1 {
                return inspect(turn);
            }
            let actions = offered(turn);
            match actions["available"][0].clone() {
                Value::Null => call(&actions["wait"], json!({"summary":"等待人签署"})),
                entry => call(&entry, json!({"reason":"按清单处理"})),
            }
        },
        |_, _| unreachable!(),
    );
    let mut document = document();
    document["steps"][1]["confirmation"] = json!("human");
    let (e, root, _) = managed(directory.path(), &script, document);
    drive(&e, 40);
    let requests = records(&e, "workflow_pending_decision");
    assert_eq!(requests.len(), 1, "the approval was copied from the list");
    let request = &requests[0];
    assert_eq!(
        request.data["request"]["operation"],
        "workflow.step.confirm"
    );
    cmd(
        &e,
        "workflow.decision.resolve",
        Some(&request.id),
        json!({"expected_revision":request.revision,"approved":true,"reason":"同意"}),
    )
    .unwrap();
    drive(&e, 40);
    let calls = records(&e, "controller_tool_call");
    let failed = calls
        .iter()
        .filter(|row| row.data["status"] == "failed")
        .map(|row| (&row.data["method"], &row.data["error"]))
        .collect::<Vec<_>>();
    assert!(failed.is_empty(), "{failed:?}");
    assert_offers_are_callable(&script, &root);
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
}

#[test]
fn the_list_follows_the_managers_policy_and_separates_remarks_from_plan_changes() {
    let directory = tempfile::tempdir().unwrap();
    let script = Script::new(|_| Move::Hold, |_, _| unreachable!());
    let (e, _, _) = managed(directory.path(), &script, document());
    drive(&e, 6);
    let actions = script.wakeups()[0]["possible_actions"].clone();
    assert_eq!(
        actions["available"][0]["operation"],
        "workflow.step.dispatch"
    );
    assert_eq!(actions["available"][0]["step"], "one");
    assert_eq!(actions["later"][0]["waits_for"], json!(["one"]));
    let plan = &actions["not_a_plan_change"];
    assert!(
        plan["remarks"]
            .as_str()
            .unwrap()
            .contains("workflow.step.accept")
    );
    assert_eq!(plan["plan_change"]["operation"], "workflow.change.preview");
    assert!(
        actions["available"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["operation"] != "workflow.change.preview"),
        "a remark never sits next to a change preview"
    );
}

/// The team manager without the tool that hands a whole phase to the platform.
fn step_manager(e: &Engine) -> Id {
    let shipped = crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager");
    let state = e.store.snapshot().unwrap();
    let mut agent = state.configuration(shipped).unwrap().source();
    let mut capability = state
        .configuration(agent.refs["capability_ref"].as_str().unwrap())
        .unwrap()
        .source();
    let held = capability.refs["tools"].as_array().unwrap();
    let kept: Vec<_> = held
        .iter()
        .filter(|tool| !tool.as_str().unwrap().contains("segment-dispatch"))
        .cloned()
        .collect();
    assert_eq!(kept.len() + 1, held.len());
    capability.identity = "step-manager-capability".into();
    capability.refs.insert("tools".into(), json!(kept));
    let capability = capability.into_record().unwrap();
    agent.identity = "step-manager".into();
    agent
        .refs
        .insert("capability_ref".into(), json!(capability.id));
    let agent = agent.into_record().unwrap();
    e.store
        .seed_fixture_state(None, &mut |state| {
            state.governance.extend([capability.clone(), agent.clone()]);
            Ok(Value::Null)
        })
        .unwrap();
    agent.id
}

#[test]
fn a_manager_without_the_phase_tool_is_offered_the_steps_of_the_phase() {
    let phased = || {
        let mut document = document();
        document["stages"][0]["dispatch"] = json!({"primary":"one","reviews":["two"]});
        document["steps"][1] = agent_step(
            "two",
            "software-development.role-reviewer:2",
            json!({"dependencies":["one"]}),
        );
        document
    };
    let first = |script: &Script| script.wakeups()[0]["possible_actions"]["available"][0].clone();

    let directory = tempfile::tempdir().unwrap();
    let whole = Script::new(|_| Move::Hold, |_, _| unreachable!());
    let (e, _, _) = managed(directory.path(), &whole, phased());
    drive(&e, 6);
    assert_eq!(first(&whole)["operation"], "workflow.segment.dispatch");

    let directory = tempfile::tempdir().unwrap();
    let single = Script::new(|_| Move::Hold, |_, _| unreachable!());
    let mut e = engine(directory.path());
    e.harness = single.clone();
    let agent = step_manager(&e);
    let root = start(&e, phased());
    cmd(
        &e,
        "orchestration.open",
        Some(&root),
        json!({"role_ref":"software-development.role-team-manager:2","agent_ref":agent}),
    )
    .unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    drive(&e, 6);
    let offer = first(&single);
    assert_eq!(offer["operation"], "workflow.step.dispatch", "{offer}");
    assert_eq!(offer["step"], "one");
}

#[test]
fn a_message_reaches_the_running_turn_once() {
    let directory = tempfile::tempdir().unwrap();
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let open = released.clone();
    let script = Script::new(
        move |turn| {
            if !open.load(std::sync::atomic::Ordering::SeqCst) {
                return Move::Hold;
            }
            let actions = offered(turn);
            match turn.replies.len() {
                0 => inspect(turn),
                1 => {
                    let waiting =
                        &turn.replies[0].structured_content.as_ref().unwrap()["waiting_messages"];
                    Move::Call(
                        "workflow.controller.wait".into(),
                        waiting["arguments"].clone(),
                    )
                }
                2 => call(&actions["wait"], json!({"summary":"再次等待"})),
                _ => Move::Hold,
            }
        },
        |_, _| unreachable!(),
    );
    let (e, _, controller_id) = managed(directory.path(), &script, document());
    drive(&e, 6);
    let row = controller(&e, &controller_id);
    cmd(
        &e,
        "orchestration.input",
        Some(&controller_id),
        json!({"epoch":row["epoch"],"input":"先看新的样例"}),
    )
    .unwrap();
    released.store(true, std::sync::atomic::Ordering::SeqCst);
    script.release();
    drive_until(&e, || {
        let turns = script.turns.lock().unwrap();
        turns
            .values()
            .next()
            .is_some_and(|turn| turn.replies.len() == 3)
    });
    let turns = script.turns.lock().unwrap();
    let replies = &turns.values().next().unwrap().replies;
    let value = |n: usize| replies[n].structured_content.clone().unwrap_or_default();
    assert_eq!(value(0)["waiting_messages"]["count"], 1);
    assert_eq!(value(1)["status"], "messages");
    assert_eq!(value(1)["messages"][0]["input"], "先看新的样例");
    assert_eq!(value(1)["waiting_messages"]["count"], 0);
    assert_eq!(
        value(2)["status"],
        "pending_dispatch",
        "the second call is an ordinary wait again"
    );
    drop(turns);
    let inputs = records(&e, "controller_input");
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].data["consumed"], true);
    assert!(
        script
            .wakeups()
            .iter()
            .all(|input| input["user_messages"] == json!([])),
        "a message read inside the turn is not delivered again"
    );
}

#[test]
fn an_idle_turn_is_repeated_with_growing_pauses_and_ends_in_a_diagnosis() {
    with_clock_behind(200_000, |clock| {
        let directory = tempfile::tempdir().unwrap();
        let script = Script::new(|_| Move::End, |_, _| unreachable!());
        let (e, _, id) = managed(directory.path(), &script, document());
        drive(&e, 24);
        assert_eq!(
            script.wakeups().len(),
            2,
            "the first repetition is immediate"
        );
        assert_eq!(script.wakeups()[1]["unfinished_turn"]["unchanged_turns"], 1);
        clock.advance(29_000);
        drive(&e, 16);
        assert_eq!(script.wakeups().len(), 2);
        clock.advance(2_000);
        drive(&e, 16);
        assert_eq!(script.wakeups().len(), 3);
        clock.advance(121_000);
        drive(&e, 16);
        assert_eq!(script.wakeups().len(), 4);
        assert_eq!(
            script.wakeups()[3]["possible_actions"]["available"][0]["step"],
            "one",
            "every repetition carries a fresh list"
        );
        clock.advance(40_000);
        drive(&e, 16);
        assert_eq!(script.wakeups().len(), 4, "bounded");
        let stopped = controller(&e, &id);
        assert_eq!(stopped["run_state"], "needs_attention");
        let reason = stopped["reason"].as_str().unwrap();
        for part in [
            "连续 4 轮",
            "one 可用 workflow.step.dispatch",
            "没有提交任何操作",
        ] {
            assert!(reason.contains(part), "{part}: {reason}");
        }
        assert!(
            records(&e, "controller_interaction")
                .iter()
                .any(|row| row.data["interaction"]["background"] == reason)
        );
        cmd(
            &e,
            "orchestration.input",
            Some(&id),
            json!({"epoch":stopped["epoch"],"input":"继续"}),
        )
        .unwrap();
        drive(&e, 16);
        assert!(script.wakeups().len() > 4, "a message starts it again");
    });
}

/// The recorded manager would not accept what it had read, registered a wait each time and
/// was started again at once, for as long as the Host ran.
#[test]
fn waits_that_leave_offered_work_behind_are_bounded_too() {
    with_clock_behind(200_000, |clock| {
        let directory = tempfile::tempdir().unwrap();
        let script = Script::new(
            |turn| {
                if turn.replies.is_empty() {
                    call(
                        &offered(turn)["wait"],
                        json!({"summary":"产物不能交给下游"}),
                    )
                } else {
                    Move::End
                }
            },
            |_, _| unreachable!(),
        );
        let (e, _, id) = managed(directory.path(), &script, document());
        drive(&e, 24);
        assert_eq!(script.wakeups().len(), 2, "{}", controller(&e, &id));
        assert_eq!(script.wakeups()[1]["unfinished_turn"]["unchanged_turns"], 1);
        clock.advance(31_000);
        drive(&e, 16);
        assert_eq!(script.wakeups().len(), 3);
        clock.advance(121_000);
        drive(&e, 16);
        assert_eq!(script.wakeups().len(), 4);
        clock.advance(40_000);
        drive(&e, 16);
        assert_eq!(script.wakeups().len(), 4, "bounded");
        let stopped = controller(&e, &id);
        assert_eq!(stopped["run_state"], "needs_attention", "{stopped}");
        let reason = stopped["reason"].as_str().unwrap();
        for part in [
            "连续 4 轮",
            "产物不能交给下游",
            "one 可用 workflow.step.dispatch",
        ] {
            assert!(reason.contains(part), "{part}: {reason}");
        }
    });
}

#[test]
fn a_result_the_manager_will_not_accept_goes_back_to_its_author() {
    let directory = tempfile::tempdir().unwrap();
    let returned = std::sync::atomic::AtomicBool::new(false);
    let offered_on_review = Arc::new(Mutex::new(vec![]));
    let seen = offered_on_review.clone();
    let script = Script::new(
        move |turn| {
            if turn.replies.len() % 2 == 1 {
                return if last_was(turn, "status") {
                    Move::End
                } else {
                    inspect(turn)
                };
            }
            let actions = offered(turn);
            let offers = actions["available"].as_array().unwrap();
            for entry in offers.iter().filter(|entry| entry["step"] == "check") {
                seen.lock().unwrap().push(entry["kind"].clone());
            }
            if let Some(back) = offers.iter().find(|entry| entry["kind"] == "return_result")
                && !returned.swap(true, Ordering::SeqCst)
            {
                return call(back, json!({"reason":"反例：产物写入了封存答案"}));
            }
            match offers.first() {
                Some(entry) => call(entry, json!({"reason":"按清单处理"})),
                None => call(&actions["wait"], json!({"summary":"等待执行结果"})),
            }
        },
        |_, _| {
            json!({"status":"completed","summary":"完成","outputs":{"result":{"approve":true}}})
                .to_string()
        },
    );
    let graph = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
        agent_step("write", ANALYST, json!({})),
        agent_step("check", "software-development.role-tester:2", json!({"dependencies":["write"]}))],
        "rework_policies":{"again":{"entry_step":"write","allowed_targets":["producer_step"],"max_reworks":2}},
        "review_policies":{"check":{"review_step":"check","rework_policy":"again","allow_human_approval":true,
            "rejected_when":{"op":"equals","source":{"step":"check","port":"result","pointer":"/approve"},"value":false}}}});
    let (e, root, _) = managed(directory.path(), &script, graph);
    drive_until(&e, || {
        runtime(&e, &root)["runtime"]["status"] == "completed"
    });
    let steps = runtime(&e, &root)["runtime"]["steps"].clone();
    assert_eq!(steps[0]["round"], 2, "{steps}");
    assert_eq!(steps[1]["status"], "completed", "{steps}");
    let worked = script.worked.lock().unwrap();
    assert_eq!(worked.len(), 3, "written twice, reviewed once");
    assert!(
        worked[1]["input"]
            .as_str()
            .unwrap()
            .contains("产物写入了封存答案"),
        "the author reads what was wrong"
    );
    let kinds = offered_on_review.lock().unwrap();
    assert!(kinds.contains(&json!("accept")), "{kinds:?}");
    assert!(
        !kinds.contains(&json!("return_result")),
        "a verdict is not written again until it suits the manager"
    );
}

#[test]
fn a_turn_that_leaves_only_other_peoples_work_becomes_a_registered_wait() {
    let directory = tempfile::tempdir().unwrap();
    let script = Script::new(
        |turn| {
            let actions = offered(turn);
            match actions["available"][0].clone() {
                Value::Null => Move::End,
                _ if last_was(turn, "execution") || last_was(turn, "request_ref") => inspect(turn),
                entry if turn.replies.len() < 12 => call(&entry, json!({"reason":"按清单处理"})),
                _ => Move::End,
            }
        },
        |_, _| unreachable!(),
    );
    let mut document = document();
    document["steps"][0]["confirmation"] = json!("human");
    let (e, _, id) = managed(directory.path(), &script, document);
    drive(&e, 40);
    let row = controller(&e, &id);
    assert_eq!(row["run_state"], "waiting", "{}", row["reason"]);
    let turns = script.wakeups().len();
    drive(&e, 20);
    assert_eq!(
        script.wakeups().len(),
        turns,
        "no polling while a person decides"
    );
    let deliveries = records(&e, "controller_event_delivery");
    for delivery in &deliveries {
        for item in delivery.data["items"].as_array().unwrap() {
            assert!(item["owner"].is_string() && item["idempotency_key"].is_string());
            assert!(item["basis_revision"].is_number());
        }
    }
}

pub(super) fn agent_step(key: &str, role: &str, extra: Value) -> Value {
    let mut step = json!({"stage":"work","key":key,"name":key,
        "executor":{"type":"agent","role_ref":role},"task_instructions":"Do the work.",
        "budget":{"timeout_seconds":600,"max_turns":4,"retry_limit":2},
        "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}});
    for (name, value) in extra.as_object().unwrap() {
        step[name] = value.clone();
    }
    step
}
pub(super) const ANALYST: &str = "software-development.role-analyst:2";

/// The first step delivers nothing under the pointer the second one reads: no operation of
/// the manager starts the second step, and nothing that runs will ever fill the gap.
fn a_step_nobody_can_start() -> Value {
    json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
        agent_step("write", ANALYST, json!({})),
        agent_step("use", ANALYST, json!({"dependencies":["write"],
            "inputs":{"text":{"type":"source",
                "source":{"step":"write","port":"result","pointer":"/missing"}}}}))]})
}
fn waiting_manager(registers: bool) -> Arc<Script> {
    Script::new(
        move |turn| {
            if turn.replies.len() % 2 == 1 {
                return if last_was(turn, "status") {
                    Move::End
                } else {
                    inspect(turn)
                };
            }
            let actions = offered(turn);
            match actions["available"][0].clone() {
                Value::Null if registers => call(&actions["wait"], json!({"summary":"等待输入"})),
                Value::Null => Move::End,
                entry => call(&entry, json!({"reason":"按清单处理"})),
            }
        },
        |_, _| {
            json!({"status":"completed","summary":"完成","outputs":{"result":{"approve":true}}})
                .to_string()
        },
    )
}

#[test]
fn a_wait_nobody_will_end_is_looked_at_twice_and_then_reported() {
    for registers in [true, false] {
        with_clock_behind(400_000, |clock| {
            let directory = tempfile::tempdir().unwrap();
            let script = waiting_manager(registers);
            let (e, root, id) = managed(directory.path(), &script, a_step_nobody_can_start());
            drive_until(&e, || {
                controller(&e, &id)["wait_deadline"].is_number()
                    || controller(&e, &id)["run_state"] == "needs_attention"
            });
            let steps = runtime(&e, &root)["runtime"]["steps"].clone();
            assert_eq!(steps[0]["status"], "completed", "{steps}");
            assert_eq!(steps[1]["status"], "queued", "{steps}");
            let row = controller(&e, &id);
            assert_eq!(row["run_state"], "waiting", "{}", row["reason"]);
            let turns = script.wakeups().len();
            clock.advance(16_000);
            drive(&e, 12);
            assert_eq!(controller(&e, &id)["run_state"], "waiting");
            clock.advance(61_000);
            drive(&e, 12);
            clock.advance(100_000);
            drive(&e, 12);
            let stopped = controller(&e, &id);
            assert_eq!(stopped["run_state"], "needs_attention", "{stopped}");
            assert_eq!(script.wakeups().len(), turns, "looking again costs no turn");
            let reason = stopped["reason"].as_str().unwrap();
            assert!(
                reason.contains("没有任何人或平台任务") && reason.contains("use 在等"),
                "{reason}"
            );
            assert!(
                records(&e, "controller_interaction")
                    .iter()
                    .any(|row| row.data["interaction"]["background"] == reason),
                "the person in charge is told"
            );
        });
    }
}

#[test]
fn a_wait_for_a_person_who_was_asked_never_expires() {
    with_clock_behind(500_000, |clock| {
        let directory = tempfile::tempdir().unwrap();
        let script = waiting_manager(true);
        let mut document = document();
        document["steps"][0]["confirmation"] = json!("human");
        let (e, _, id) = managed(directory.path(), &script, document);
        drive_until(&e, || {
            !records(&e, "workflow_pending_decision").is_empty()
                && controller(&e, &id)["run_state"] == "waiting"
        });
        let row = controller(&e, &id);
        assert_eq!(row["run_state"], "waiting", "{}", row["reason"]);
        assert!(row["wait_deadline"].is_null(), "{row}");
        let turns = script.wakeups().len();
        // Longer than every pause of a wait that nobody ends, in steps a lease survives.
        for _ in 0..4 {
            clock.advance(100_000);
            drive(&e, 6);
        }
        assert_eq!(controller(&e, &id)["run_state"], "waiting");
        assert_eq!(script.wakeups().len(), turns);
    });
}

fn dispatched(
    path: &std::path::Path,
    script: &Arc<Script>,
    delivery: Option<Value>,
) -> (Engine, Id) {
    let mut e = engine(path);
    e.harness = script.clone();
    let mut step = agent_step("review", ANALYST, json!({}));
    if let Some(schema) = delivery {
        let kind = cmd(&e, "delivery_type.create", None, json!({"name":"report","spec_refs":["fixture-spec:1"],"data":{"format":"json","content_schema":schema}})).unwrap();
        step["outputs"]["result"]["delivery_ref"] = kind["id"].clone();
    }
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[step]}),
    );
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"review"}),
    )
    .unwrap();
    (e, root)
}
fn only_step(e: &Engine, root: &str) -> Value {
    runtime(e, root)["runtime"]["steps"][0].clone()
}
pub(super) fn corpus(name: &str) -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/replay/arch-utilities")
            .join(name),
    )
    .unwrap()
}

/// 4.1: the two format failures that cost a full review each.
#[test]
fn recorded_format_failures_are_settled_without_another_turn() {
    let schema: Value =
        serde_json::from_str(&corpus("replies/software-review-r1.schema.json")).unwrap();
    for (reply, delivery) in [
        ("replies/onboarding-review-r2.txt", None),
        ("replies/software-review-r1.txt", Some(schema)),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let text = corpus(reply);
        let script = Script::new(|_| Move::Hold, move |_, _| text.clone());
        let (e, root) = dispatched(directory.path(), &script, delivery);
        drive(&e, 8);
        let step = only_step(&e, &root);
        assert_eq!(
            step["status"], "awaiting_acceptance",
            "{reply}: {}",
            step["reason"]
        );
        assert_eq!(script.worked.lock().unwrap().len(), 1);
    }
}

#[test]
fn an_ambiguous_format_defect_is_patched_by_the_same_session() {
    let directory = tempfile::tempdir().unwrap();
    let script = Script::new(
        |_| Move::Hold,
        |turn, _| {
            match turn {
            0 => json!({"status":"completed","summary":"审完","outputs":{"result":{"approve":true,"text":"长正文"},"conclusion":"通过"}}).to_string(),
            _ => json!({"repairs":[{"path":"/outputs/result/conclusion","value":"通过"},{"path":"/outputs/conclusion","value":null}]}).to_string(),
        }
        },
    );
    let (e, root) = dispatched(directory.path(), &script, None);
    let first = only_step(&e, &root)["id"].clone();
    drive(&e, 12);
    let step = only_step(&e, &root);
    assert_eq!(step["status"], "awaiting_acceptance", "{}", step["reason"]);
    assert_eq!(step["id"], first, "the step was not run again");
    assert_eq!(step["round"], 1);
    let output = records(&e, "workflow_output").pop().unwrap();
    assert_eq!(
        output.data["value"],
        json!({"approve":true,"text":"长正文","conclusion":"通过"})
    );
    let worked = script.worked.lock().unwrap();
    assert_eq!(worked.len(), 2);
    let asked = worked[1]["input"].as_str().unwrap();
    assert!(
        asked.contains("/outputs/conclusion") && asked.contains("repairs"),
        "{asked}"
    );
    let sessions = e.store.snapshot().unwrap().sessions.len();
    assert_eq!(sessions, 1);
    assert_eq!(records(&e, "workflow_output_completion").len(), 1);
}

#[test]
fn a_repeated_defect_fails_once_and_the_retry_starts_from_the_draft() {
    let directory = tempfile::tempdir().unwrap();
    let script = Script::new(
        |_| Move::Hold,
        |turn, _| {
            match turn {
            0 | 1 => "{\"status\":\"completed\",\"summary\":\"审完\",\"outputs\":{\"result\":{\"text\":\"长正文\" \"n\":1}}}".to_owned(),
            _ => json!({"status":"completed","summary":"审完","outputs":{"result":{"text":"长正文"}}}).to_string(),
        }
        },
    );
    let (e, root) = dispatched(directory.path(), &script, None);
    drive_until(&e, || only_step(&e, &root)["status"] == "failed");
    drive(&e, 6);
    let step = only_step(&e, &root);
    assert_eq!(step["status"], "failed");
    assert_eq!(step["failure"]["code"], "output_invalid");
    assert_eq!(
        script.worked.lock().unwrap().len(),
        2,
        "asked once, not in a loop"
    );
    let view = e.query("workflow.inspect", &json!({"id":root}), 1).unwrap();
    assert_eq!(view["steps"][0]["recovery"]["kind"], "agent_output_repair");
    cmd(
        &e,
        "workflow.step.retry",
        Some(&root),
        json!({"step":"review","reason":"会话已结束，按原稿重交"}),
    )
    .unwrap();
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"review"}),
    )
    .ok();
    drive(&e, 14);
    let worked = script.worked.lock().unwrap();
    let retried = worked.last().unwrap()["input"].as_str().unwrap().to_owned();
    assert!(retried.contains("retry_drafts") && retried.contains("长正文"));
}

/// A review passed, then another role stopped on a defect in the same work.
#[test]
fn a_contradicted_review_sends_its_producer_back_without_a_signature_or_a_new_verdict() {
    let directory = tempfile::tempdir().unwrap();
    let script = Script::new(
        |turn| {
            let actions = offered(turn);
            if turn.replies.len() % 2 == 1 {
                return inspect(turn);
            }
            let entries = actions["available"].as_array().unwrap();
            let entry = entries
                .iter()
                .find(|entry| entry["kind"] == "contradicted_review")
                .or_else(|| {
                    entries
                        .iter()
                        .find(|entry| entry["kind"] != "agent_diagnosis")
                });
            match entry {
                None => Move::End,
                Some(entry) if entry["kind"] == "contradicted_review" => {
                    let cite = &entry["evidence"]["execution_id"];
                    call(
                        entry,
                        json!({"reason":format!("反证 {cite}：空输入时少一行，预期两行，实际一行。保留其余内容")}),
                    )
                }
                Some(entry) => call(entry, json!({"reason":"按清单处理"})),
            }
        },
        |n, task| {
            let step = task["task"]["step"].as_str().unwrap_or_default().to_owned();
            let body = task.to_string();
            if step == "check" || (step.is_empty() && body.contains("Verify independently.")) {
                return if n < 4 {
                    json!({"status":"needs_manager","summary":"发现缺陷","recovery":{"diagnosis":"空输入时少一行","attempted_actions":["复算"]}}).to_string()
                } else {
                    json!({"status":"completed","summary":"通过","outputs":{"result":{"approve":true}}}).to_string()
                };
            }
            json!({"status":"completed","summary":"完成","outputs":{"result":{"approve":true}}})
                .to_string()
        },
    );
    let approve = |step: &str, value: bool| json!({"op":"equals","source":{"step":step,"port":"result","pointer":"/approve"},"value":value});
    let document = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
        agent_step("write", ANALYST, json!({})),
        agent_step("review", "software-development.role-reviewer:2", json!({"dependencies":["write"],"completion":approve("review", true)})),
        agent_step("check", "software-development.role-tester:2", json!({"dependencies":["review"],"task_instructions":"Verify independently."}))],
        "review_policies":{"review":{"review_step":"review","rejected_when":approve("review", false),"rework_policy":"repair","allow_human_approval":false}},
        "rework_policies":{"repair":{"entry_step":"write","allowed_targets":["producer_step"],"max_reworks":2}}});
    let (e, root, _) = managed(directory.path(), &script, document);
    let first = runtime(&e, &root)["runtime"]["steps"][0]["id"].clone();
    drive(&e, 120);
    let calls = records(&e, "controller_tool_call");
    let log = calls
        .iter()
        .map(|row| json!([row.data["method"], row.data["error"]["message"]]))
        .collect::<Vec<_>>();
    let rework = calls
        .iter()
        .find(|row| row.data["method"] == "workflow.step.rework")
        .unwrap_or_else(|| panic!("{log:?}"));
    assert_eq!(
        rework.data["status"], "succeeded",
        "{}",
        rework.data["error"]
    );
    assert!(rework.data["arguments"].get("decision_ref").is_none());
    let steps = runtime(&e, &root)["runtime"]["steps"].clone();
    assert_ne!(steps[0]["id"], first);
    assert_eq!(steps[0]["round"], 2);
    let evidence = &steps[0]["rework"]["assessment"]["contradicts_review"];
    assert_eq!(evidence["kind"], "independent_recheck");
    assert_eq!(evidence["accepted_review"]["step"], "review");
    assert_eq!(
        steps[0]["runtime_context"]["rework_scope"]["affected_checks"],
        json!(["review", "check"])
    );
    // The review ran again on the corrected work and stated its own verdict.
    assert_eq!(steps[1]["round"], 2, "{log:?}");
    assert_eq!(steps[1]["status"], "completed", "{log:?}");
    assert_offers_are_callable(&script, &root);
}

/// A plan that passed its review splits the work so that no task can finish. The role of the
/// child workflow says so, and only the step that wrote the plan can put it right.
#[test]
fn a_child_that_lacks_what_the_plan_left_out_sends_the_plan_back() {
    let directory = tempfile::tempdir().unwrap();
    let script = Script::new(
        |turn| {
            let actions = offered(turn);
            if turn.replies.len() % 2 == 1 {
                return inspect(turn);
            }
            let entries = actions["available"].as_array().unwrap();
            let entry = entries
                .iter()
                .find(|entry| entry["kind"] == "contradicted_review")
                .or_else(|| {
                    entries
                        .iter()
                        .find(|entry| entry["kind"] != "agent_diagnosis")
                });
            match entry {
                None => Move::End,
                Some(entry) if entry["kind"] == "contradicted_review" => {
                    let cite = &entry["evidence"]["execution_id"];
                    call(
                        entry,
                        json!({"reason":format!("反证 {cite}：任务范围里没有生产改动。合并为一个任务，测试保留")}),
                    )
                }
                Some(entry) => call(entry, json!({"reason":"按清单处理"})),
            }
        },
        |n, task| {
            if task.to_string().contains("Build the part.") && n < 4 {
                return json!({"status":"needs_manager","summary":"缺少上游产物","recovery":{"diagnosis":"任务范围里没有生产改动","attempted_actions":["核对工作区"]}}).to_string();
            }
            json!({"status":"completed","summary":"完成","outputs":{"result":{"approve":true}}})
                .to_string()
        },
    );
    let approve = |value: bool| json!({"op":"equals","source":{"step":"review","port":"result","pointer":"/approve"},"value":value});
    let (e, root, _) = managed_with(
        directory.path(),
        &script,
        crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),
        |e| {
            let draft = cmd(e, "workflow.create", None, json!({"name":"part","document":{
                "schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
                    agent_step("part", "software-development.role-developer:2", json!({"task_instructions":"Build the part."}))]}}))
            .unwrap();
            let child = cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
            json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
                agent_step("write", ANALYST, json!({})),
                agent_step("review", "software-development.role-reviewer:2", json!({"dependencies":["write"],"completion":approve(true)})),
                {"key":"build","name":"build","stage":"work","dependencies":["review"],
                    "executor":{"type":"workflow","workflow_ref":child["id"]}}],
                "review_policies":{"review":{"review_step":"review","rejected_when":approve(false),"rework_policy":"repair","allow_human_approval":false}},
                "rework_policies":{"repair":{"entry_step":"write","allowed_targets":["producer_step"],"max_reworks":2}}})
        },
    );
    drive(&e, 120);
    let calls = records(&e, "controller_tool_call");
    let log = calls
        .iter()
        .map(|row| json!([row.data["method"], row.data["error"]["message"]]))
        .collect::<Vec<_>>();
    let rework = calls
        .iter()
        .find(|row| row.data["method"] == "workflow.step.rework")
        .unwrap_or_else(|| panic!("{log:?}"));
    assert_eq!(
        rework.data["status"], "succeeded",
        "{}",
        rework.data["error"]
    );
    let steps = runtime(&e, &root)["runtime"]["steps"].clone();
    assert_eq!(steps[0]["round"], 2, "{log:?}");
    let evidence = &steps[0]["rework"]["assessment"]["contradicts_review"];
    assert_eq!(evidence["step"], "part");
    assert_eq!(evidence["child_of"], "build");
    // The corrected plan was reviewed again, and its child finished.
    assert_eq!(steps[1]["round"], 2, "{log:?}");
    assert_eq!(steps[2]["status"], "completed", "{log:?}");
}

/// The rejected review read what a tool sealed. Sealing the same files again changes nothing,
/// so the list names the step that wrote them, and the tool step is refused by name.
#[test]
fn a_rejected_review_goes_back_to_the_author_and_not_to_the_tool_that_sealed_the_work() {
    let directory = tempfile::tempdir().unwrap();
    let refused = Arc::new(Mutex::new(Value::Null));
    let seen = refused.clone();
    let words = || json!({"rework.assessment":"空输入时少一行","rework.acceptance_requirements":"空输入时输出表头"});
    let script = Script::new(
        move |turn| {
            let last = turn.replies.last();
            if let Some(content) = last.and_then(|reply| reply.structured_content.as_ref())
                && content["preview_hash"].is_string()
            {
                return call(&content["next"], json!({"reason":"空输入时少一行"}));
            }
            if let Some(error) = last.and_then(|reply| reply.error.clone())
                && seen.lock().unwrap().is_null()
            {
                *seen.lock().unwrap() = error;
            }
            let actions = offered(turn);
            if turn.replies.len() % 2 == 1 {
                return inspect(turn);
            }
            match review_entry(&actions) {
                Some(entry) if seen.lock().unwrap().is_null() => {
                    let sealed = latest(turn)["steps"][1]["execution"]["outputs"]["result"].clone();
                    if !sealed.is_string() {
                        return inspect(turn);
                    }
                    let mut entry = entry.clone();
                    entry["arguments"]["rework"]["producer_output_id"] = sealed;
                    call(&entry, words())
                }
                Some(entry) => call(entry, words()),
                None => match actions["available"].as_array().unwrap().first() {
                    Some(entry) => call(entry, json!({"reason":"按清单处理"})),
                    None => Move::End,
                },
            }
        },
        |n, _| {
            json!({"status":"completed","summary":"完成","outputs":{"result":{"approve":n > 2}}})
                .to_string()
        },
    );
    let approve = |value: bool| json!({"op":"equals","source":{"step":"review","port":"result","pointer":"/approve"},"value":value});
    let document = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
        agent_step("write", ANALYST, json!({})),
        {"key":"seal","name":"seal","stage":"work","dependencies":["write"],
            "executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
                "arguments":{"material":{"type":"constant","value":{"sealed":true}}}},
            "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}},
        agent_step("review", "software-development.role-reviewer:2",
            json!({"dependencies":["seal"],"completion":approve(true)}))],
        "review_policies":{"review":{"review_step":"review","rejected_when":approve(false),"rework_policy":"repair","allow_human_approval":false}},
        "rework_policies":{"repair":{"entry_step":"seal","allowed_targets":["producer_step"],"max_reworks":2}}});
    let (e, root, _) = managed(directory.path(), &script, document);
    let step = |n: usize| runtime(&e, &root)["runtime"]["steps"][n].clone();
    for _ in 0..80 {
        if step(2)["round"] == 2 && step(2)["status"] == "completed" {
            break;
        }
        drive(&e, 1);
        e.drive_platform_tools().unwrap();
    }
    let calls = records(&e, "controller_tool_call")
        .iter()
        .map(|row| json!([row.data["method"], row.data["status"], row.data["error"]]))
        .collect::<Vec<_>>();
    assert_eq!(step(2)["status"], "completed", "{calls:?}");
    assert_eq!(step(0)["round"], 2, "the author worked again: {calls:?}");
    assert_eq!(step(1)["round"], 2, "and its new work was sealed");
    let refusal = refused.lock().unwrap().clone();
    assert!(
        refusal["message"].as_str().unwrap().contains("write"),
        "{refusal}"
    );
}
/// The root as the manager last read it.
fn latest(turn: &Turn) -> Value {
    let read = turn
        .replies
        .iter()
        .rev()
        .filter_map(|reply| reply.structured_content.as_ref())
        .find(|value| value["possible_actions"].is_object())
        .unwrap_or(&turn.input);
    match &read["root"] {
        Value::Object(_) => read["root"].clone(),
        _ => read.clone(),
    }
}
fn review_entry(actions: &Value) -> Option<&Value> {
    actions["available"]
        .as_array()?
        .iter()
        .find(|entry| entry["kind"] == "review_rework")
}

#[test]
fn an_archived_execution_is_named_with_its_successor() {
    let directory = tempfile::tempdir().unwrap();
    let old = Arc::new(Mutex::new(Value::Null));
    let target = old.clone();
    let script = Script::new(
        move |turn| {
            let mut arguments = target.lock().unwrap().clone();
            if turn.replies.iter().any(|reply| {
                reply
                    .error
                    .as_ref()
                    .is_some_and(|error| error["code"] == "execution_archived")
            }) {
                return Move::Hold;
            }
            if arguments.is_null() {
                return match turn.replies.len() {
                    0 => call(&offered(turn)["wait"], json!({"summary":"等待步骤结果"})),
                    _ => Move::End,
                };
            }
            arguments["reason"] = json!("再试一次");
            Move::Call("workflow.step.retry".into(), arguments)
        },
        |_, _| json!({"status":"blocked","summary":"缺材料"}).to_string(),
    );
    let (e, root, _) = managed(
        directory.path(),
        &script,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[agent_step("review", ANALYST, json!({}))]}),
    );
    drive(&e, 6);
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"review"}),
    )
    .unwrap();
    drive_until(&e, || only_step(&e, &root)["status"] == "failed");
    drive(&e, 4);
    assert_eq!(
        only_step(&e, &root)["status"],
        "failed",
        "{}",
        only_step(&e, &root)
    );
    let view = runtime(&e, &root);
    let execution = only_step(&e, &root)["id"].clone();
    cmd(
        &e,
        "workflow.step.retry",
        Some(&root),
        json!({"step":"review","reason":"补齐"}),
    )
    .unwrap();
    let after = runtime(&e, &root);
    *old.lock().unwrap() = json!({"instance_id":root,"step":"review","execution_id":execution,
        "plan_revision_id":after["runtime"]["active_plan_revision_id"],
        "expected_revision":after["record"]["revision"],
        "control_version":after["runtime"]["control_version"],
        "expected_step_revision":view["steps"][0]["step_revision"]});
    let refusal = || {
        let turns = script.turns.lock().unwrap();
        turns
            .values()
            .flat_map(|turn| &turn.replies)
            .find_map(|reply| {
                reply
                    .error
                    .clone()
                    .filter(|e| e["code"] == "execution_archived")
            })
    };
    drive_until(&e, || refusal().is_some());
    let error = refusal().expect("the archived execution is refused by name");
    let current = only_step(&e, &root)["id"].as_str().unwrap().to_owned();
    assert!(error["message"].as_str().unwrap().contains(&current));
}

/// The receiver stopped: the issuing step runs again and carries the receiver's reason.
#[test]
fn a_stopped_delegation_wakes_its_manager_with_the_reason_and_a_corrected_request() {
    use devdesk_core::workflow_delegation::NAMESPACE;
    let directory = tempfile::tempdir().unwrap();
    let script = Script::new(
        |turn| {
            let actions = offered(turn);
            let entry = actions["available"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["step"] == "issue")
                .cloned();
            match (turn.replies.len() % 2, entry) {
                (1, _) if last_was(turn, "execution") => inspect(turn),
                (_, Some(entry)) => call(
                    &entry,
                    json!({"reason":"停因是用例预期与已签规则矛盾，按已签规则改预期后重发"}),
                ),
                (_, None) if last_was(turn, "cursor") => Move::End,
                (_, None) => call(&actions["wait"], json!({"summary":"等待受托方"})),
            }
        },
        |_, _| {
            json!({"status":"completed","summary":"已发出","outputs":{"result":{"sent":true}}})
                .to_string()
        },
    );
    let (e, root, _) = managed(
        directory.path(),
        &script,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
            agent_step("issue", ANALYST, json!({})),
            {"key":"join","name":"join","stage":"work","executor":{"type":"control"},
                "dependencies":["issue"],"tags":["delegation-join"]}]}),
    );
    let first = only_step(&e, &root)["id"].clone();
    let ticket = |status: &str, report: Value| {
        json!({"id":"ticket","root":root,"member":root,"execution":first,"status":status,
            "request":{"request_key":"build","revision":1,"entry":"receiver"},
            "report":report,"deadline":u64::MAX})
    };
    let row = e
        .store
        .extension_state_put(
            NAMESPACE,
            "out:ticket",
            Some(0),
            &ticket("running", Value::Null),
        )
        .unwrap();
    e.store
        .extension_state_put(
            NAMESPACE,
            &format!("root:{root}"),
            Some(0),
            &json!({"pending":["ticket"],"latest_by_key":{"build":{"id":"ticket","revision":1}}}),
        )
        .unwrap();
    let id = records(&e, "workflow_controller")[0].id.clone();
    drive_until(&e, || {
        controller(&e, &id)["run_state"] == "waiting"
            && only_step(&e, &root)["status"] == "completed"
    });
    // A manager who took the receipt of sending for the delivery never accepted it.
    let accept = script
        .wakeups()
        .into_iter()
        .flat_map(|wakeup| {
            wakeup["possible_actions"]["available"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .find(|entry| entry["kind"] == "accept" && entry["step"] == "issue")
        .expect("the receipt waits for acceptance");
    let why = accept["why"].as_str().unwrap();
    assert!(
        why.contains("发出回执") && why.contains("「join」"),
        "{why}"
    );
    e.store
        .extension_state_put(
            NAMESPACE,
            "out:ticket",
            Some(row.revision),
            &ticket(
                "failed",
                json!({"status":"failed","reason":"第 3 条用例预期与已签规则矛盾"}),
            ),
        )
        .unwrap();
    drive_until(&e, || only_step(&e, &root)["round"] == 2);
    assert_eq!(only_step(&e, &root)["round"], 2);
    let offer = script
        .wakeups()
        .into_iter()
        .flat_map(|wakeup| {
            wakeup["possible_actions"]["available"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .find(|entry| entry["kind"] == "delegation_stopped")
        .expect("the stop reaches the manager with its next move");
    assert_eq!(
        offer["corrected_request"]["previous_attempt"]["stopped_because"],
        "第 3 条用例预期与已签规则矛盾"
    );
}

#[test]
fn an_unread_message_stops_an_apply_that_rests_on_an_older_preview() {
    let directory = tempfile::tempdir().unwrap();
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let open = released.clone();
    let script = Script::new(
        move |turn| {
            if !open.load(std::sync::atomic::Ordering::SeqCst) || !turn.replies.is_empty() {
                return Move::Hold;
            }
            let mut arguments = offered(turn)["available"][0]["arguments"].clone();
            for key in ["step", "execution_id", "expected_step_revision"] {
                arguments.as_object_mut().unwrap().remove(key);
            }
            arguments["preview_hash"] = json!("preview");
            arguments["changeset"] = json!({"plan_revision_id":arguments["plan_revision_id"],"reason":"r","operations":[{"type":"remove_step","node_id":"node"}]});
            Move::Call("workflow.change.apply".into(), arguments)
        },
        |_, _| unreachable!(),
    );
    let (e, _, id) = managed(directory.path(), &script, document());
    drive_until(&e, || !script.wakeups().is_empty());
    drive(&e, 4);
    let row = controller(&e, &id);
    cmd(
        &e,
        "orchestration.input",
        Some(&id),
        json!({"epoch":row["epoch"],"input":"范围有变"}),
    )
    .unwrap();
    released.store(true, std::sync::atomic::Ordering::SeqCst);
    script.release();
    let refusal = || {
        let turns = script.turns.lock().unwrap();
        turns.values().next()?.replies.first()?.error.clone()
    };
    drive_until(&e, || refusal().is_some());
    let error = refusal().unwrap();
    assert_eq!(error["code"], "preview_outdated", "{error}");
    assert_eq!(error["waiting_messages"]["count"], 1);
}
