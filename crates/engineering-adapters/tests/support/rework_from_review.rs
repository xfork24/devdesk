//! What a rejected code review sends back, on a real Git worktree: only the implementation, or
//! the tests first. Each version is judged by what its source actually contains.
use super::*;
use std::path::{Path, PathBuf};

fn git(path: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@localhost",
        ])
        .args([
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-C",
        ])
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// Every line of the sealed case file names a behavior. A case passes when the source under
/// test has that line in `feature.txt`.
struct SourceTests {
    repository: PathBuf,
    requests: Mutex<Vec<engineering::TestRequest>>,
}
use devdesk_engineering::ports as engineering;

impl engineering::Tests for SourceTests {
    fn poll_test(&self, request: &engineering::TestRequest) -> Result<Option<Value>> {
        self.requests.lock().unwrap().push(request.clone());
        let recipe = request.recipe.as_ref().unwrap();
        let show = |revision: &str, path: &str| {
            git(&self.repository, &["show", &format!("{revision}:{path}")])
        };
        let source = match &request.baseline {
            Some(baseline) if !baseline.sealed => baseline.revision.as_str(),
            _ => request.candidate.as_str(),
        };
        let feature = show(source, "feature.txt");
        let cases = show(&request.candidate, &recipe.files[0]);
        let total = cases.lines().count();
        let failed = cases
            .lines()
            .filter(|case| !feature.lines().any(|line| line == *case))
            .count();
        let red = request.expect_assertion_failure;
        let mut result = json!(TestResult {
            operation_id: request.operation_id.clone(),
            status: if (failed > 0) == red {
                TestOutcome::Succeeded
            } else {
                TestOutcome::Failed
            },
            candidate: request.candidate.clone(),
            environment: request.environment.clone(),
            origin: Origin::External,
            assertion_failed: failed > 0,
            expected_failure: red && failed > 0,
            failure_type: match (red, failed > 0) {
                (true, false) => Some("unexpected_pass".into()),
                (false, true) => Some("assertion".into()),
                _ => None,
            },
        });
        if let Some(baseline) = &request.baseline {
            result["baseline"] = baseline.receipt();
        }
        result["writer_revoked"] = json!(true);
        result["exit_code"] = json!(i32::from(failed > 0));
        result["recipe"] = json!(recipe);
        result["counts"] = json!({"tests":total,"passed":total - failed,"failed":failed});
        Ok(Some(result))
    }
    fn cleanup_test(&self, _: &engineering::TestRequest) -> Result<()> {
        Ok(())
    }
}

/// The manager's conversation stays open between calls, so each call can follow from the reply
/// before it. Everybody else answers from the script of `agents`.
#[derive(Default)]
struct Team {
    agents: Arc<RecordingAgent>,
    turn: Mutex<Option<(Session, Id)>>,
    events: Mutex<Vec<ports::ConversationObservation>>,
    replies: Mutex<Vec<ToolReceipt>>,
    /// What the reviewer reads before it answers, and what it got.
    checks: Mutex<Vec<Value>>,
    checked: Mutex<Vec<ToolReceipt>>,
    /// The commands the workers ran: session, key and record.
    commands: Mutex<Vec<(Id, String, Value)>>,
}

fn is_manager(session: &Session) -> bool {
    let binding = session.runtime_binding.as_ref();
    binding.is_some_and(|binding| binding.work_type == WorkType::Orchestration)
}

impl Team {
    fn open_turn(&self) -> Option<(Session, Id)> {
        self.turn.lock().unwrap().clone()
    }
    fn call(&self, method: &str, arguments: Value) {
        let (session, turn) = self.open_turn().unwrap();
        let call = self
            .agents
            .scripted_call(&session, &turn, method, arguments);
        self.events.lock().unwrap().push(call);
    }
    /// The next read of the reviewer, or its answer when there is none left.
    fn check(&self, session: &Session, turn: &str, opening: Vec<ports::ConversationObservation>) {
        use ports::ConversationObservation as Event;
        let mut checks = self.checks.lock().unwrap();
        let mut events = opening;
        if checks.is_empty() {
            let answer = self.agents.responses.lock().unwrap().remove(0);
            events.extend([
                Event::Message {
                    turn: turn.to_owned(),
                    key: id(),
                    content: answer.to_string(),
                    kind: ConversationEventKind::Assistant,
                    mode: MessageMode::Full,
                    item: id(),
                },
                Event::Terminal {
                    turn: turn.to_owned(),
                    outcome: ports::ProviderTerminal::Completed,
                    reason: "reviewer fixture".into(),
                    quiescent: true,
                },
            ]);
        } else {
            let arguments = checks.remove(0);
            events.push(self.agents.scripted_call(
                session,
                turn,
                "workflow.outputs.read",
                arguments,
            ));
        }
        let mut pending = self.agents.pending.lock().unwrap();
        pending.insert(session.id.clone(), events);
    }
    fn close(&self) {
        let (_, turn) = self.turn.lock().unwrap().take().unwrap();
        let end = ports::ConversationObservation::Terminal {
            turn,
            outcome: ports::ProviderTerminal::Completed,
            reason: "manager fixture".into(),
            quiescent: true,
        };
        self.events.lock().unwrap().push(end);
    }
}

impl ports::Harness for Team {
    fn identity(&self) -> String {
        self.agents.identity()
    }
    fn open_session(&self, request: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        self.agents.open_session(request)
    }
    fn dispatch_turn(&self, request: &ports::TurnDispatch) -> Result<()> {
        use ports::ConversationObservation as Event;
        let (turn, message) = (request.turn.id.clone(), Some("fixture-message".to_owned()));
        let opening = vec![
            Event::Admitted {
                turn: turn.clone(),
                message: message.clone(),
                external_turn: Some(format!("fixture-{turn}")),
            },
            Event::Consumed {
                turn: turn.clone(),
                message,
            },
        ];
        if !is_manager(&request.session) {
            let reviewer = request
                .configured_task
                .as_ref()
                .is_some_and(|task| task.task.to_string().contains("command_observations"));
            if reviewer && !self.checks.lock().unwrap().is_empty() {
                self.agents.calls.lock().unwrap().push(request.clone());
                self.check(&request.session, &turn, opening);
                return Ok(());
            }
            return self.agents.dispatch_turn(request);
        }
        self.events.lock().unwrap().extend(opening);
        *self.turn.lock().unwrap() = Some((request.session.clone(), turn));
        Ok(())
    }
    fn poll_session(&self, session: &Session) -> Result<Vec<ports::ConversationObservation>> {
        if is_manager(session) {
            return Ok(std::mem::take(&mut *self.events.lock().unwrap()));
        }
        self.agents.poll_session(session)
    }
    fn answer_tool_call(&self, session: &Session, _: &Value, receipt: &ToolReceipt) -> Result<()> {
        if is_manager(session) {
            self.replies.lock().unwrap().push(receipt.clone());
            return Ok(());
        }
        self.checked.lock().unwrap().push(receipt.clone());
        let turn = {
            let calls = self.agents.calls.lock().unwrap();
            let call = calls.iter().rev().find(|c| c.session.id == session.id);
            call.unwrap().turn.id.clone()
        };
        self.check(session, &turn, vec![]);
        Ok(())
    }
    fn command_observation(&self, _: &str, session: &str, key: &str) -> Result<Option<Value>> {
        let commands = self.commands.lock().unwrap();
        let found = commands.iter().find(|c| c.0 == session && c.1 == key);
        Ok(found.map(|c| c.2.clone()))
    }
    fn stop_session(
        &self,
        session: &Session,
        execution: &RuntimeExecution,
    ) -> Result<ports::WorkerStop> {
        self.agents.stop_session(session, execution)
    }
    fn cleanup_worker(&self, session: &Session, execution: &RuntimeExecution) -> Result<()> {
        self.agents.cleanup_worker(session, execution)
    }
}

struct Flow {
    _dir: tempfile::TempDir,
    engine: Engine,
    team: Arc<Team>,
    tests: Arc<SourceTests>,
    work: PathBuf,
    cases: String,
    run: Value,
}

fn tool(key: &str, after: &str, tool: &str, arguments: Value) -> Value {
    json!({"key":key,"name":key,"stage":"work","dependencies":[after],
        "executor":{"type":"tool","tool_ref":tool,"arguments":arguments},
        "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}})
}

fn from(step: &str, pointer: &str) -> Value {
    json!({"type":"source","source":{"step":step,"port":"result","pointer":pointer}})
}

/// The tests, the sealed implementation and the review of one task, as the shipped task
/// workflow orders them.
fn document(task: &str, cases: &str, role: &Value, report: &Value) -> Value {
    let agent = |key: &str, after: &str, inputs: Value, writes: Value| {
        let mut step = json!({"key":key,"name":key,"stage":"work","dependencies":[after],
            "executor":{"type":"agent","role_ref":role["id"]},"task_instructions":"完成本步骤",
            "inputs":inputs,"outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}});
        if !writes.is_null() {
            step["access"] = json!({"workspace_input":"workspace","writable_paths":writes,
                "tool_refs":[DEFAULT_NATIVE_TOOL_ID]});
        }
        step
    };
    let equals = |step: &str, pointer: &str, value: Value| json!({"op":"equals","source":{"step":step,"port":"result","pointer":pointer},"value":value});
    let mut current = tool(
        "workspace",
        "",
        "engineering-tool-workspace-current:2",
        json!({"owner_id":{"type":"constant","value":task}}),
    );
    current["dependencies"] = json!([]);
    let checkpoint = |key: &str, after: &str, base: &str, paths: Value| {
        tool(
            key,
            after,
            "engineering-tool-checkpoint:2",
            json!({"workspace":from(base, ""),"allowed_paths":{"type":"constant","value":paths},
                "include_diff":{"type":"constant","value":true}}),
        )
    };
    let run = |key: &str, after: &str, red: bool| {
        let mut step = tool(
            key,
            after,
            "builtin-tool-tests-run:2",
            json!({"workspace":from(after, ""),"recipe":from("tests", "/recipe"),
                "expect_assertion_failure":{"type":"constant","value":red}}),
        );
        step["completion"] = equals(key, "/status", json!("succeeded"));
        step
    };
    let mut review = agent(
        "review",
        "green",
        json!({"red":from("red", ""),"green":from("green", "")}),
        Value::Null,
    );
    review["completion"] = equals("review", "/approve", json!(true));
    review["outputs"]["result"]["delivery_ref"] = report["id"].clone();
    json!({"schema_version":6,"stages":[{"key":"work","name":"开发"}],
        "inputs":{"item":{"delivery_ref":"fixture-delivery-object:1","required":false}},
        "rework_policies":{"repair":{"entry_step":"implementation","allowed_targets":["producer_step"],"max_reworks":5}},
        "review_policies":{"review":{"review_step":"review","rework_policy":"repair","allow_human_approval":false,
            "rejected_when":equals("review", "/approve", json!(false)),
            "rework_from":[{"step":"tests","when":equals("review", "/tests_need_change", json!(true))}]}},
        "steps":[current,
            agent("tests", "workspace", json!({"workspace":from("workspace", "")}), json!([cases])),
            checkpoint("tests_snapshot", "tests", "workspace", json!(["."])),
            run("red", "tests_snapshot", true),
            agent("implementation", "red", json!({"workspace":from("tests_snapshot", "")}), json!(["feature.txt"])),
            checkpoint("implementation_snapshot", "implementation", "tests_snapshot", json!(["feature.txt"])),
            run("green", "implementation_snapshot", false),
            review]})
}

impl Flow {
    /// The task starts with the behavior `old` only.
    fn start() -> Self {
        Self::start_with(&[DEFAULT_NATIVE_TOOL_ID], |_| {})
    }
    fn start_with(tools: &[&str], change: impl Fn(&mut Value)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = engine(dir.path());
        let team = Arc::new(Team::default());
        engine.harness = team.clone();
        let (role, agent) = research_agent_with_tools(&engine, tools);
        let project =
            command(&engine, "project.create", None, json!({"title":"评审返工"})).unwrap();
        let project = project["id"].as_str().unwrap().to_owned();
        let repo = dir
            .path()
            .join("projects")
            .join(&project)
            .join("repository");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("feature.txt"), "old\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "baseline"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        let adapter = Arc::new(devdesk_engineering_adapters::CliGit::new(dir.path()).unwrap());
        let (feature, task) = (id(), id());
        let main = adapter
            .prepare_mainline(&project, "integration-main", &base, &id())
            .unwrap();
        let feature_work = adapter
            .prepare_worktree(&project, &feature, "features", &base, &id())
            .unwrap();
        let work = adapter
            .prepare_worktree(&project, &task, "tasks", &base, &id())
            .unwrap();
        seed_entity(
            &engine,
            &project,
            &feature,
            "software-development.feature:1",
            json!({"title":"特性"}),
            json!({}),
        );
        seed_entity(
            &engine,
            &project,
            &task,
            "software-development.task:1",
            json!({"title":"任务"}),
            json!({"feature":[feature]}),
        );
        engine
            .store
            .seed_fixture_state(None, &mut |state| {
                let row = state.projects.iter_mut().find(|p| p.id == project).unwrap();
                row.workspace_definition = Some(Workspace {
                    repository: "fixture/local".into(),
                    path: std::fs::canonicalize(&repo)
                        .unwrap()
                        .to_string_lossy()
                        .into(),
                    mainline: "integration-main".into(),
                });
                for owner in [&task, &project, &feature] {
                    push_extension_row(
                        state,
                        "revision",
                        &GitHead {
                            id: owner.clone(),
                            project_id: project.clone(),
                            revision: base.clone(),
                        },
                    )?;
                }
                for (receipt, kind) in [
                    (&main, WorkspaceSlotKind::Mainline),
                    (&feature_work, WorkspaceSlotKind::Primary),
                    (&work, WorkspaceSlotKind::Child),
                ] {
                    let worktree = RepositoryWorktree {
                        id: receipt.owner.clone(),
                        owner_id: receipt.owner.clone(),
                        project_id: project.clone(),
                        kind,
                        branch: receipt.branch.clone(),
                        path: receipt.path.clone(),
                        base: base.clone(),
                        operation_id: receipt.operation.clone(),
                    };
                    push_extension_row(state, "workspace", &worktree)?;
                    push_extension_row(
                        state,
                        "operation",
                        &RepositoryOperation {
                            id: receipt.operation.clone(),
                            project_id: project.clone(),
                            action: RepositoryAction::CreateWorktree {
                                owner: receipt.owner.clone(),
                                worktree_kind: kind,
                                base: base.clone(),
                                branch: None,
                            },
                            status: RepositoryOperationStatus::Completed,
                            receipt: Some(RepositoryReceipt::WorkspaceSlot { worktree }),
                            reason: String::new(),
                            revision: 1,
                        },
                    )?;
                }
                Ok(Value::Null)
            })
            .unwrap();
        devdesk_engineering::set_engine_git(&mut engine, adapter);
        let tests = Arc::new(SourceTests {
            repository: repo,
            requests: Mutex::default(),
        });
        devdesk_engineering::set_engine_tests(&mut engine, tests.clone());
        engine.domain_reader = Some(Arc::new(EnabledReader::default()));
        let cases = format!("tests/.devdesk/{task}/cases.txt");
        // A later report lists every item of the one before.
        let report = command(&engine, "delivery_type.create", None, json!({"name":"评审报告",
            "spec_refs":["fixture-spec:1"],"data":{"format":"json","content_schema":{"type":"object"},
                "coverage":[{"rows":"/criteria/*/id","covers":[{"from":"previous"}]}]}})).unwrap();
        let mut plan = document(&task, &cases, &role, &report);
        change(&mut plan);
        let workflow = publish(&engine, plan);
        let binding = DomainWorkflowBinding {
            digest: "fixture-digest".into(),
            owner_type: "software-development.task:1".into(),
            input: "item".into(),
            outputs: Default::default(),
        };
        let run = engine
            .start_domain_workflow(
                &Command {
                    command_id: id(),
                    target: Some(task),
                    expected_revision: Some(1),
                    payload: json!({"orchestration":{"mode":"manual"},"workflow_ref":workflow["id"],
                        "role_agent_bindings":{role["id"].as_str().unwrap():agent["id"]}}),
                },
                &binding,
            )
            .unwrap();
        let work = PathBuf::from(&work.path);
        std::fs::create_dir_all(work.join(&cases).parent().unwrap()).unwrap();
        Self {
            _dir: dir,
            engine,
            team,
            tests,
            work,
            cases,
            run: run["id"].clone(),
        }
    }

    fn replies(&self, results: impl IntoIterator<Item = Value>) {
        self.team
            .agents
            .responses
            .lock()
            .unwrap()
            .extend(results.into_iter().map(
            |result| json!({"status":"completed","summary":"已完成","outputs":{"result":result}}),
        ));
    }
    fn writes(&self, files: &[(&str, &str)]) {
        self.team.agents.writes.lock().unwrap().extend(
            files
                .iter()
                .map(|(path, body)| (self.work.join(path), (*body).to_owned())),
        );
    }
    /// The test author seals `cases`, and the developer then delivers `feature`.
    fn deliver(&self, cases: &str, feature: &str) {
        self.writes(&[(&self.cases.clone(), cases), ("feature.txt", feature)]);
        self.replies([self.design(), json!({"summary":"已实现"})]);
    }
    fn design(&self) -> Value {
        json!({"cases":[{"id":"case","acceptance":["AC-1"],"expected":"behavior","files":[self.cases]}],
            "interfaces":[],"recipe":{"runner":"node_test","files":[self.cases],"timeout_seconds":30}})
    }
    fn reject(&self, tests_need_change: bool) {
        self.replies([
            json!({"approve":false,"summary":"一处缺陷","tests_need_change":tests_need_change}),
        ]);
    }
    fn approve(&self) {
        self.replies([json!({"approve":true,"summary":"通过","tests_need_change":false})]);
    }
    fn drive(&self) {
        drive(&self.engine, 40);
    }
    fn step(&self, key: &str) -> Value {
        let current = instance(&self.engine, &self.run);
        let steps = current["steps"].as_array().unwrap();
        steps.iter().find(|s| s["step"] == key).unwrap().clone()
    }
    fn receipt(&self, key: &str) -> Value {
        let output = self.step(key)["outputs"]["result"]
            .as_str()
            .unwrap()
            .to_owned();
        let state = self.engine.store.snapshot().unwrap();
        state.configuration(&output).unwrap().data["value"].clone()
    }
    /// The manager takes over the scheduling and calls one tool at a time.
    fn open_manager(&mut self) {
        let root = self.run.as_str().unwrap().to_owned();
        open_autonomous_manager(&mut self.engine, &root);
        self.engine.harness = self.team.clone();
        self.until(|team| team.open_turn().is_some());
    }
    /// Hands the remaining steps back to the fixture, which dispatches them itself.
    fn close_manager(&self) {
        self.team.close();
        drive(&self.engine, 2);
        let root = self.run.as_str();
        command(
            &self.engine,
            "workflow.driver.select",
            root,
            json!({"mode":"manual"}),
        )
        .unwrap();
    }
    fn until(&self, done: impl Fn(&Team) -> bool) {
        for _ in 0..16 {
            if done(&self.team) {
                return;
            }
            self.engine.drive_controllers().unwrap();
            drive(&self.engine, 1);
        }
        assert!(done(&self.team), "主管没有得到轮次或答复");
    }
    fn ask(&self, method: &str, arguments: Value) -> std::result::Result<Value, Value> {
        let before = self.team.replies.lock().unwrap().len();
        self.team.call(method, arguments);
        self.until(|team| team.replies.lock().unwrap().len() > before);
        let reply = self.team.replies.lock().unwrap()[before].clone();
        if reply.success {
            Ok(reply.structured_content.unwrap())
        } else {
            Err(json!(reply.error))
        }
    }
    /// What the platform lets the manager do about `step`.
    fn offers(&self, step: &str) -> Vec<Value> {
        let view = self
            .ask("workflow.inspect", json!({"id":self.run}))
            .unwrap();
        let offers = view["possible_actions"]["available"].as_array().unwrap();
        offers
            .iter()
            .filter(|o| o["step"] == step)
            .cloned()
            .collect()
    }
    /// What the platform offers for the rejected review. Reading the same state twice in one
    /// turn returns no new list, so the caller keeps it.
    fn review_offer(&self) -> Value {
        let offers = self.offers("review");
        let offer = offers.iter().find(|o| o["kind"] == "review_rework");
        offer.unwrap_or_else(|| panic!("{offers:#?}")).clone()
    }
    fn preview(
        &self,
        offer: &Value,
        change: impl Fn(&mut Value),
    ) -> std::result::Result<Value, Value> {
        let mut arguments = offer["arguments"].clone();
        arguments["rework"]["assessment"] = json!("评审列出的缺陷");
        arguments["rework"]["acceptance_requirements"] = json!("列出的情形全部满足");
        change(&mut arguments["rework"]);
        self.ask("workflow.rework.preview", arguments)
    }
    fn rework(&self, offer: &Value) {
        let preview = self.preview(offer, |_| {}).unwrap();
        let mut arguments = preview["next"]["arguments"].clone();
        arguments["reason"] = json!("按评审原文修复");
        self.ask("workflow.step.rework", arguments).unwrap();
        self.close_manager();
    }
    fn red_runs(&self) -> usize {
        let requests = self.tests.requests.lock().unwrap();
        requests
            .iter()
            .filter(|r| r.expect_assertion_failure)
            .count()
    }
}

fn with_reason(arguments: &Value, reason: &str) -> Value {
    let mut arguments = arguments.clone();
    arguments["reason"] = json!(reason);
    arguments
}

#[test]
fn a_review_that_keeps_the_tests_sends_back_only_the_implementation() {
    let mut flow = Flow::start();
    flow.deliver("old\nnew\n", "old\nnew\n");
    flow.reject(false);
    flow.drive();
    let red = flow.receipt("red");
    assert_eq!(red["baseline"]["kind"], "task_start", "{red}");
    let kept: Vec<_> = ["tests", "tests_snapshot", "red"]
        .map(|key| flow.step(key))
        .into();
    flow.open_manager();
    // The report says the tests stay, so rewriting them is refused and names the right step.
    let design = flow.step("tests")["outputs"]["result"].clone();
    let offer = flow.review_offer();
    let refused = flow
        .preview(&offer, |rework| {
            rework["producer_output_id"] = design.clone()
        })
        .unwrap_err();
    assert_eq!(refused["code"], "invalid_params");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("implementation"),
        "{refused}"
    );
    flow.rework(&offer);
    flow.writes(&[("feature.txt", "old\nnew\nfixed\n")]);
    flow.replies([json!({"summary":"已修复"})]);
    flow.approve();
    flow.drive();
    assert_eq!(
        flow.step("review")["status"],
        "completed",
        "{}",
        flow.step("review")
    );
    for before in kept {
        assert_eq!(flow.step(before["step"].as_str().unwrap()), before);
    }
    for key in [
        "implementation",
        "implementation_snapshot",
        "green",
        "review",
    ] {
        assert_eq!(flow.step(key)["round"], 2, "{key}");
    }
    assert_eq!(flow.red_runs(), 1);
}

#[test]
fn a_review_that_needs_new_cases_starts_at_the_tests_and_proves_them_on_the_rejected_candidate() {
    let mut flow = Flow::start();
    flow.deliver("old\nnew\n", "old\nnew\n");
    flow.reject(true);
    flow.drive();
    let rejected = flow.receipt("implementation_snapshot")["revision"].clone();
    let workspace = flow.step("workspace");
    flow.open_manager();
    let work = flow.step("implementation")["outputs"]["result"].clone();
    let offer = flow.review_offer();
    let refused = flow
        .preview(&offer, |rework| rework["producer_output_id"] = work.clone())
        .unwrap_err();
    assert!(
        refused["message"].as_str().unwrap().contains("tests"),
        "{refused}"
    );
    flow.rework(&offer);
    flow.deliver("old\nnew\nmissing input\n", "old\nnew\nmissing input\n");
    flow.approve();
    flow.drive();
    let red = flow.receipt("red");
    assert_eq!(
        red["baseline"],
        json!({"kind":"previous_candidate","revision":rejected})
    );
    // The behavior of the first round is there already. Only the new case fails.
    assert_eq!(red["counts"], json!({"tests":3,"passed":2,"failed":1}));
    assert_eq!(red["expected_failure"], true);
    assert_eq!(flow.step("review")["status"], "completed");
    assert_eq!(flow.step("workspace"), workspace, "无关步骤不重跑");
    for key in ["tests", "red", "implementation", "green", "review"] {
        assert_eq!(flow.step(key)["round"], 2, "{key}");
    }
    assert_eq!(flow.red_runs(), 2);
}

/// The review found a case missing from the tests and nothing wrong with the work. The new case
/// passes on the rejected candidate, so the manager has it proved against the start instead.
#[test]
fn a_case_the_rejected_candidate_already_meets_is_proved_on_the_task_start() {
    let mut flow = Flow::start();
    flow.deliver("old\nnew\n", "old\nnew\nextra\n");
    flow.reject(true);
    flow.drive();
    let start = flow.receipt("workspace")["revision"].clone();
    let rejected = flow.receipt("implementation_snapshot")["revision"].clone();
    flow.open_manager();
    flow.rework(&flow.review_offer());
    flow.writes(&[(&flow.cases.clone(), "old\nnew\nextra\n")]);
    flow.replies([flow.design()]);
    flow.drive();
    let red = flow.receipt("red");
    assert_eq!(red["failure_type"], "unexpected_pass");
    assert_eq!(red["baseline"]["revision"], rejected);
    flow.open_manager();
    let offers = flow.offers("red");
    let offered: Vec<_> = offers
        .iter()
        .map(|o| o["operation"].as_str().unwrap())
        .collect();
    assert_eq!(
        offered,
        ["workflow.step.retry", "workflow.step.rework"],
        "{offers:#?}"
    );
    // The version never changes quietly, and a wrong wording does not use up the offer.
    let refused = flow
        .ask(
            "workflow.step.retry",
            with_reason(&offers[0]["arguments"], "再试一次"),
        )
        .unwrap_err();
    assert_eq!(refused["code"], "invalid_params", "{refused}");
    let message = refused["message"].as_str().unwrap();
    assert!(message.contains("repeat_on_start:"), "{message}");
    let why = "repeat_on_start: 评审只要求补用例，上一版实现已满足";
    flow.ask(
        "workflow.step.retry",
        with_reason(&offers[0]["arguments"], why),
    )
    .unwrap();
    flow.close_manager();
    flow.replies([json!({"summary":"实现无需改动"})]);
    flow.approve();
    flow.drive();
    let red = flow.receipt("red");
    assert_eq!(red["expected_failure"], true, "{red}");
    assert_eq!(
        red["baseline"],
        json!({"kind":"task_start","revision":start,"passes_on":rejected})
    );
    assert_eq!(flow.step("tests")["round"], 2, "用例没有重写第二遍");
    assert_eq!(flow.step("review")["status"], "completed");
}

/// The second review looks only at what changed. It has to answer for the whole earlier table.
#[test]
fn a_review_after_rework_answers_for_every_item_of_the_one_before() {
    let report = |approve: bool, items: &[&str]| {
        let criteria: Vec<_> = items.iter().map(|id| json!({"id":id})).collect();
        json!({"approve":approve,"summary":"评审","tests_need_change":false,"criteria":criteria})
    };
    let mut flow = Flow::start();
    flow.deliver("old\nnew\n", "old\nnew\n");
    flow.replies([report(false, &["AC-1", "AC-2"])]);
    flow.drive();
    flow.open_manager();
    flow.rework(&flow.review_offer());
    flow.writes(&[("feature.txt", "old\nnew\nfixed\n")]);
    flow.replies([json!({"summary":"已修复"}), report(true, &["AC-2"])]);
    flow.drive();
    let review = flow.step("review");
    assert_eq!(review["status"], "failed", "{review}");
    assert_eq!(review["failure"]["code"], "output_invalid", "{review}");
    assert!(
        review["failure"]["message"]
            .as_str()
            .unwrap()
            .contains("AC-1"),
        "{review}"
    );
}

/// A rebuilt child workflow links its Green to the one of the run it replaces. Its own start is
/// the delivered version, so a Red repeated before its first Green goes back to that start.
#[test]
fn a_repeated_red_does_not_look_for_candidates_in_the_run_it_replaces() {
    let mut flow = Flow::start();
    let root = flow.run.as_str().unwrap().to_owned();
    flow.engine
        .store
        .seed_fixture_state(None, &mut |state| {
            let row = state
                .governance
                .iter_mut()
                .find(|row| row.id == root)
                .unwrap();
            let steps = row.data["steps"].as_array_mut().unwrap();
            let green = steps
                .iter_mut()
                .find(|step| step["step"] == "green")
                .unwrap();
            green["previous_execution_id"] = json!("green-of-the-replaced-run");
            row.content_hash = content_digest(&row.refs, &row.data);
            row.revision += 1;
            Ok(Value::Null)
        })
        .unwrap();
    flow.writes(&[(&flow.cases.clone(), "old\n")]);
    flow.replies([flow.design()]);
    flow.drive();
    assert_eq!(flow.receipt("red")["failure_type"], "unexpected_pass");
    let start = flow.receipt("workspace")["revision"].clone();
    flow.open_manager();
    let offers = flow.offers("red");
    assert_eq!(offers.len(), 1, "{offers:#?}");
    flow.ask(
        "workflow.step.rework",
        with_reason(&offers[0]["arguments"], "补上新行为的断言"),
    )
    .unwrap();
    flow.close_manager();
    flow.deliver("old\nnew\n", "old\nnew\n");
    flow.approve();
    flow.drive();
    let red = flow.receipt("red");
    assert_eq!(
        red["baseline"],
        json!({"kind":"task_start","revision":start})
    );
    assert_eq!(red["expected_failure"], true, "{red}");
    assert_eq!(flow.step("review")["status"], "completed");
}

/// A report names the commands it rests on by the keys of the platform's own records. Those
/// belong to the author's session, which the reviewer has no access to.
#[test]
fn a_reviewer_reads_the_original_command_records_its_report_names_and_no_others() {
    const READ: &str = "builtin-tool-workflow-outputs-read:4";
    let mut flow = Flow::start_with(&[DEFAULT_NATIVE_TOOL_ID, READ], |plan| {
        let steps = plan["steps"].as_array_mut().unwrap();
        let review = steps.last_mut().unwrap();
        review["inputs"]["work"] = from("implementation", "");
        review["access"] = json!({"tool_refs":[READ]});
    });
    let [first, second, unnamed, lost] = ["1a", "2b", "3c", "4d"].map(|digits| digits.repeat(32));
    let record = |exit: i64, output: &str| json!({"item":{"command":"cargo test","cwd":"/work","exitCode":exit,"aggregatedOutput":output}});
    flow.writes(&[
        (&flow.cases.clone(), "old\nnew\n"),
        ("feature.txt", "old\nnew\n"),
    ]);
    flow.replies([
        flow.design(),
        json!({"summary":"已实现","commands":[first]}),
    ]);
    flow.reject(false);
    flow.drive();
    let session = |flow: &Flow| -> Id {
        let step = flow.step("implementation");
        step["session_id"].as_str().unwrap().to_owned()
    };
    let long = "original output 🙂\n".repeat(200);
    let before = session(&flow);
    flow.team.commands.lock().unwrap().extend([
        (before.clone(), first.clone(), record(0, &long)),
        (before, unnamed.clone(), record(0, "not in the report")),
    ]);
    flow.open_manager();
    flow.rework(&flow.review_offer());
    flow.writes(&[("feature.txt", "old\nnew\nfixed\n")]);
    // The evidence of the round before is still evidence of this one.
    flow.replies([json!({"summary":"已修复","commands":[first,second,lost]})]);
    flow.approve();
    let observation =
        |key: &str| json!({"ids":[format!("command-observation:{key}")],"max_bytes":1024});
    flow.team.checks.lock().unwrap().extend([
        observation(&first),
        observation(&unnamed),
        observation(&lost),
        observation("../first"),
    ]);
    flow.drive();
    let review = flow.step("review");
    assert_eq!(review["status"], "completed", "{review}");
    let checked = flow.team.checked.lock().unwrap();
    assert_eq!(checked.len(), 4, "{checked:?}");
    let page = &checked[0].structured_content.as_ref().unwrap()["outputs"][0];
    assert_eq!(page["step"], "implementation", "{page}");
    let whole = record(0, &long).to_string();
    let part = page["value_chunk"].as_str().unwrap();
    assert!(whole.starts_with(part) && part.len() < whole.len());
    assert_eq!(page["next_offset"], part.len());
    let refusals = checked[1..]
        .iter()
        .map(|reply| {
            assert!(!reply.success, "{reply:?}");
            json!(reply).to_string()
        })
        .collect::<Vec<_>>();
    assert!(refusals[0].contains("报告写明编号"), "{refusals:?}");
    assert!(refusals[1].contains("没有保存这个编号"), "{refusals:?}");
    assert!(refusals[2].contains("64 位"), "{refusals:?}");
    // Only the independent step is told about it.
    let calls = flow.team.agents.calls.lock().unwrap();
    for task in calls.iter().filter_map(|c| c.configured_task.as_ref()) {
        let task = &task.task;
        let told = task.to_string().contains("command_observations");
        let reads_only = task["authorization"]["writable_paths"] == json!([]);
        assert_eq!(told, reads_only, "{task}");
    }
}
