//! Driver-mode matrix for the two built-in domain packages.
//!
//! Installs the real software-development and domain-onboarding ZIPs, starts every
//! entry workflow that an entity type binds, once per orchestration mode, and checks
//! that the first unit of work reaches the executor that mode promises:
//! - `manual`: nothing is dispatched until a person dispatches the first ready step;
//! - `rust`: the Host dispatches the first ready step by itself;
//! - `agent-workflow`: an orchestrator session opens on the frozen plan and its dispatch runs the step;
//! - `agent-auto`: an orchestrator session opens in planning, adopts the package workflow
//!   as its plan and its dispatch runs the step.
//!
//! The harness is an offline fixture; no model or container is contacted.
//! Run through `tests/entrypoints/package_driver_modes.py`, which builds the ZIPs.
use super::*;
use devdesk_core::{id, ports};
use devdesk_domain::{Result, RuntimeExecution, Session, ToolReceipt};
use ports::ConversationObservation as Observation;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

const MODES: [&str; 4] = ["manual", "rust", "agent-workflow", "agent-auto"];

#[derive(Clone, Debug)]
struct Turn {
    turn: String,
    thread: String,
    input: Value,
}

#[derive(Default)]
struct Script {
    turns: Mutex<Vec<Turn>>,
    queue: Mutex<Vec<Observation>>,
    replies: Mutex<Vec<ToolReceipt>>,
}

impl ports::Harness for Script {
    fn identity(&self) -> String {
        "fixture:package-modes".into()
    }
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        ports::Harness::open_session(&crate::test_runtime::IdleHarness, r)
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        let turn = r.turn.id.clone();
        self.turns.lock().unwrap().push(Turn {
            turn: turn.clone(),
            thread: r.session.external_session.clone().unwrap(),
            input: serde_json::from_str(&r.turn.input).unwrap_or(Value::Null),
        });
        self.queue.lock().unwrap().extend([
            Observation::Admitted {
                turn: turn.clone(),
                message: Some("fixture".into()),
                external_turn: Some(format!("native-{turn}")),
            },
            Observation::Consumed {
                turn,
                message: Some("fixture".into()),
            },
        ]);
        Ok(())
    }
    fn poll_session(&self, _: &Session) -> Result<Vec<Observation>> {
        Ok(std::mem::take(&mut *self.queue.lock().unwrap()))
    }
    fn answer_tool_call(&self, _: &Session, _: &Value, r: &ToolReceipt) -> Result<()> {
        self.replies.lock().unwrap().push(r.clone());
        Ok(())
    }
    fn stop_session(&self, _: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        Ok(ports::WorkerStop {
            operation_id: e.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: true,
        })
    }
    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
    fn session_log(&self, _: &RuntimeExecution) -> Result<Option<String>> {
        Ok(None)
    }
}

/// One unit of work the Host handed to an executor.
#[derive(Clone, Debug)]
struct Dispatch {
    method: String,
    payload: Value,
}

impl Dispatch {
    fn work_type(&self) -> &str {
        self.payload["work_type"].as_str().unwrap_or_default()
    }
    fn is_step(&self) -> bool {
        (self.method == "session.open" && self.work_type() == "workflow")
            || self.method == "workflow.tool.execute"
    }
    fn is_orchestrator(&self) -> bool {
        self.method == "session.open" && self.work_type() == "orchestration"
    }
}

struct Run {
    app: App,
    actor: Arc<Script>,
    dispatched: Mutex<Vec<Dispatch>>,
    seen: Mutex<std::collections::BTreeSet<String>>,
    epoch: u64,
}

type Outcome<T> = std::result::Result<T, String>;

impl Run {
    fn workspace(&self) -> Arc<Workspace> {
        self.app.workspace().unwrap()
    }
    fn domain(&self, name: &str, data: Value) -> Outcome<Value> {
        dispatch(&self.app, name, data, workspace::RequestOrigin::Fixture)
            .map_err(|e| format!("{}: {}", e.code, e.message))
    }
    fn rpc(&self, project: &str, name: &str, mut data: Value) -> Outcome<Value> {
        data["project_id"] = json!(project);
        data["domain_epoch"] = json!(self.epoch);
        self.workspace()
            .dispatch_public_rpc(name, data)
            .map(|r| r.value)
            .map_err(|e| format!("{}: {}", e.code, e.message))
    }
    fn tick(&self, project: &str) {
        let engine = self.workspace().project_engine(Some(project)).unwrap();
        for intent in engine.pending_workflow_intents().unwrap() {
            let method = intent.data["method"].as_str().unwrap().to_owned();
            let mut command: Command =
                serde_json::from_value(intent.data["command"].clone()).unwrap();
            if self.seen.lock().unwrap().insert(intent.id.clone()) {
                self.dispatched.lock().unwrap().push(Dispatch {
                    method: method.clone(),
                    payload: command.payload.clone(),
                });
            }
            let result = match method.as_str() {
                "session.open" => {
                    command.payload.as_object_mut().unwrap().remove("binding");
                    engine.open_prepared_session(
                        &crate::test_runtime::ResourceFixture {
                            store: engine.store.as_ref(),
                        },
                        command,
                    )
                }
                // Tool steps are recorded, not run: the fixture has no repository or container.
                "workflow.tool.execute" => continue,
                _ => engine.execute(&method, command),
            };
            engine.observe_workflow_intent(&intent, &result).unwrap();
            if let Err(error) = result {
                panic!("{method} intent failed: {}: {}", error.code, error.message);
            }
        }
        engine.tick(1).unwrap();
    }
    fn ticks(&self, project: &str, rounds: usize) {
        for _ in 0..rounds {
            self.tick(project);
        }
    }
    /// The orchestrator sends a tool request; returns the Host's receipt.
    fn propose(&self, project: &str, turn: &Turn, name: &str, args: Value) -> ToolReceipt {
        let count = self.actor.replies.lock().unwrap().len();
        self.actor
            .queue
            .lock()
            .unwrap()
            .push(Observation::ToolCall {
                turn: turn.turn.clone(),
                thread: turn.thread.clone(),
                external_turn: format!("native-{}", turn.turn),
                request: json!(count + 1),
                call: format!("command-{count}"),
                tool: format!("devdesk_{}", name.replace('.', "_")),
                arguments: args,
                workspace_dir: String::new(),
            });
        for _ in 0..50 {
            self.tick(project);
            if let Some(reply) = self.actor.replies.lock().unwrap().get(count).cloned() {
                return reply;
            }
        }
        panic!("no reply to {name}")
    }
    fn mark(&self) -> usize {
        self.dispatched.lock().unwrap().len()
    }
    fn since(&self, mark: usize, keep: fn(&Dispatch) -> bool) -> Vec<Dispatch> {
        self.dispatched.lock().unwrap()[mark..]
            .iter()
            .filter(|d| keep(d))
            .cloned()
            .collect()
    }
}

struct Case {
    domain: &'static str,
    entity_type: &'static str,
    workflow: &'static str,
    data: Value,
}

/// The newest revision of a workflow family that an entity type binds.
fn newest_bound(types: &str, kind: &str, family: &str) -> &'static str {
    let types: Value = serde_json::from_str(types).unwrap();
    types[kind]["workflows"]
        .as_object()
        .unwrap()
        .keys()
        .filter_map(|reference| reference.rsplit_once(':'))
        .filter(|(identity, _)| *identity == family)
        .map(|(_, revision)| revision.parse::<u64>().unwrap())
        .max()
        .map(|revision| format!("{family}:{revision}").leak() as &str)
        .unwrap_or_else(|| panic!("{kind} binds no {family}"))
}

fn cases() -> Vec<Case> {
    let software = |kind, family| {
        newest_bound(
            include_str!("../../../../plugins/software-development/entity-types/engineering.json"),
            kind,
            family,
        )
    };
    let onboarding = |kind, family| {
        newest_bound(
            include_str!(
                "../../../../plugins/domain-onboarding/configurations/entity-types/model.json"
            ),
            kind,
            family,
        )
    };
    let business = |title: &str| {
        json!({"title":title,"request":"把桩基施工日报接入为领域服务","materials":[],
            "acceptance":"给出可复核的结论"})
    };
    let repository = json!({"path":".","revision":"a".repeat(40)});
    vec![
        Case {
            domain: "software-development",
            entity_type: "software-development.feature:1",
            workflow: software(
                "software-development.feature:1",
                "software-development.workflow-feature-development",
            ),
            data: json!({"title":"导出日报为 Excel"}),
        },
        // software-development.workflow-task-development is bound to the task entity but
        // needs `design`, `requirements` and `feature` from the parent feature workflow; it
        // only runs as a child, so it has no standalone start to check here.
        Case {
            domain: "software-development",
            entity_type: "software-development.repository:1",
            workflow: software(
                "software-development.repository:1",
                "software-development.repository-preflight",
            ),
            data: repository.clone(),
        },
        Case {
            domain: "software-development",
            entity_type: "software-development.repository:1",
            workflow: software(
                "software-development.repository:1",
                "software-development.project-test-preflight",
            ),
            data: repository,
        },
        Case {
            domain: "domain-onboarding",
            entity_type: "domain-onboarding.onboarding:11",
            workflow: onboarding(
                "domain-onboarding.onboarding:11",
                "domain-onboarding.onboarding",
            ),
            data: json!({"title":"桩基日报","request":"把桩基施工日报接入为领域服务",
                "materials":[], "naming":{"package_title":"示例包","service_title":"日报"}}),
        },
        Case {
            domain: "domain-onboarding",
            entity_type: "domain-onboarding.clarification:1",
            workflow: onboarding(
                "domain-onboarding.clarification:1",
                "domain-onboarding.clarification",
            ),
            data: business("日报口径澄清"),
        },
        Case {
            domain: "domain-onboarding",
            entity_type: "domain-onboarding.model_review:1",
            workflow: onboarding(
                "domain-onboarding.model_review:1",
                "domain-onboarding.model_review",
            ),
            data: business("日报模型复核"),
        },
    ]
}

fn app(directory: &std::path::Path, actor: Arc<Script>) -> App {
    let mut adapters = crate::test_runtime::adapters();
    adapters.harness = actor;
    let w = Workspace::open_with_adapters(directory, adapters).unwrap();
    App {
        lifecycle: lifecycle::Lifecycle::new(true),
        workspace: RwLock::new(Some(w)),
        sessions: sessions::Sessions::new(
            4321,
            false,
            "fixture-token".repeat(3),
            "fixture".into(),
            "test",
            None,
        )
        .unwrap(),
        authority: "127.0.0.1:4321".into(),
        origin: "http://127.0.0.1:4321".into(),
        web_root: None,
        require_startup_credentials: false,
        domain_epoch: tokio::sync::watch::channel(0).0,
        event_admission: Default::default(),
        sandboxes: Default::default(),
        service_wake: Default::default(),
        stopping: AtomicBool::new(false),
        shutdown: tokio::sync::Notify::new(),
    }
}

fn install(run: &Run, archive: &[u8]) -> u64 {
    let archive = STANDARD.encode(archive);
    let review = run
        .domain("domain.review", json!({"archive":archive}))
        .unwrap();
    let install = run
        .domain(
            "domain.install",
            json!({"archive":archive,"approved_review_digest":review["review_digest"]}),
        )
        .unwrap();
    let before = run.domain("query.domain.active", json!({})).unwrap();
    run.domain(
        "domain.activate",
        json!({"digest":install["digest"],"epoch":before["epoch"]}),
    )
    .unwrap()["epoch"]
        .as_u64()
        .unwrap()
}

fn first_queued(view: &Value) -> Outcome<Value> {
    view["runtime"]["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["status"] == "queued")
        .cloned()
        .ok_or_else(|| format!("no queued step: {}", view["runtime"]))
}

fn dispatch_args(view: &Value, step: &Value) -> Value {
    json!({"instance_id":view["record"]["id"],
        "plan_revision_id":view["runtime"]["active_plan_revision_id"],
        "expected_revision":view["record"]["revision"],
        "control_version":view["runtime"]["control_version"],
        "step":step["step"],"execution_id":step["id"],
        "expected_step_revision":view["step_revisions"][step["id"].as_str().unwrap()]})
}

fn evidence(view: &Value, steps: &[Dispatch]) -> Value {
    json!({"status":view["runtime"]["status"],
        "steps":steps.iter().map(|d| json!({"method":d.method,
            "execution":d.payload["configured_execution_id"],"agent":d.payload["agent"]}))
            .collect::<Vec<_>>()})
}

/// Reads a workflow revision from the package source the ZIPs were built from.
fn workflow_definition(source: &Path, reference: &str) -> Value {
    let (identity, revision) = reference.rsplit_once(':').unwrap();
    for package in ["software-development", "domain-onboarding"] {
        let catalog = source.join("src/plugins").join(package).join("catalog");
        for kind in ["workflows", "workflow"] {
            let Ok(entries) = fs::read_dir(catalog.join(kind)) else {
                continue;
            };
            for entry in entries.flatten() {
                let row: Value = serde_json::from_slice(&fs::read(entry.path()).unwrap()).unwrap();
                if row["identity"] == identity
                    && row["revision"].as_u64().map(|r| r.to_string()).as_deref() == Some(revision)
                {
                    return row;
                }
            }
        }
    }
    panic!("workflow {reference} not found under {}", source.display())
}

/// The first step with no dependencies, looking inside phases.
fn first_step(workflow: &Value) -> Value {
    let mut steps = Vec::new();
    for step in workflow["data"]["steps"].as_array().unwrap() {
        if step["executor"]["type"] == "phase" {
            steps.extend(
                step["executor"]["operations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .cloned(),
            );
        } else {
            steps.push(step.clone());
        }
    }
    steps
        .into_iter()
        .find(|s| s["dependencies"].as_array().is_none_or(Vec::is_empty))
        .expect("workflow has a step without dependencies")
}

/// The plan an agent-auto planner submits. For a package's main workflow, whose planner
/// skill teaches a plan skeleton, it is that skeleton exactly as the skill shows it, so the
/// check also proves the Host accepts what the planner is taught. Otherwise it is the
/// package workflow's own first step, with its inputs, role, skills and permissions.
fn planner_plan(source: &Path, workflow: &Value) -> Value {
    let taught = match workflow["identity"].as_str() {
        Some("software-development.workflow-feature-development") => {
            taught_skeleton(source, "software-development", "workflow-orchestration-v")
        }
        Some("domain-onboarding.onboarding") => {
            taught_skeleton(source, "domain-onboarding", "skill.coordinator-v")
        }
        _ => None,
    };
    if let Some(skeleton) = taught {
        return skeleton;
    }
    let step = first_step(workflow);
    let outputs = step["outputs"].as_object().unwrap();
    let delivery = outputs.values().next().unwrap()["delivery_ref"].clone();
    let mut node = json!({"key":step["key"],"dependencies":[],"delivery_ref":delivery});
    let executor = &step["executor"];
    if executor["type"] == "tool" {
        node["tool_ref"] = executor["tool_ref"].clone();
        node["inputs"] = executor["arguments"].clone();
    } else {
        node["role_ref"] = executor["role_ref"].clone();
        node["task"] = json!("fixture task");
        node["inputs"] = step["inputs"].clone();
        for key in [
            "harness_permission_ref",
            "sandbox_permission_ref",
            "required_skill_refs",
        ] {
            if !step[key].is_null() {
                node[key] = step[key].clone();
            }
        }
    }
    let mut plan = json!({"reason":"fixture: adopt the package's first step","nodes":[node]});
    let declared = workflow["data"]["outputs"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    if declared.is_empty() || declared.contains_key("result") {
        plan["result"] = step["key"].clone();
    } else {
        plan["outputs"] = declared
            .keys()
            .map(|port| (port.clone(), step["key"].clone()))
            .collect();
    }
    plan
}

/// The dynamic-plan skeleton in the newest revision of a planner skill in the source.
/// Software-development keeps skill bodies in `.md` files, domain-onboarding in `data.body`.
fn taught_skeleton(source: &Path, package: &str, prefix: &str) -> Option<Value> {
    let catalog = source.join("src/plugins").join(package).join("catalog");
    let mut newest: Option<(u64, String)> = None;
    for directory in ["skills", "skill"] {
        let Ok(entries) = fs::read_dir(catalog.join(directory)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some((revision, extension)) = name
                .strip_prefix(prefix)
                .and_then(|rest| rest.split_once('.'))
            else {
                continue;
            };
            let Ok(revision) = revision.parse::<u64>() else {
                continue;
            };
            let raw = fs::read_to_string(entry.path()).ok()?;
            let text = match extension {
                "md" => raw,
                "json" => serde_json::from_str::<Value>(&raw).ok()?["data"]["body"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                _ => continue,
            };
            if text.contains("\"nodes\"") && newest.as_ref().is_none_or(|(r, _)| revision > *r) {
                newest = Some((revision, text));
            }
        }
    }
    let (_, text) = newest?;
    // `DEVDESK_TEST_SKELETON=2` checks the skill's second skeleton (the repair plan).
    let index = std::env::var("DEVDESK_TEST_SKELETON")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(1);
    let block = text
        .split("```json")
        .skip(1)
        .map(|b| b.split("```").next().unwrap_or_default())
        .filter(|b| b.contains("\"nodes\""))
        .nth(index.checked_sub(1)?)?;
    serde_json::from_str(&block.replace("<TASK>", "fixture task")).ok()
}

/// Saves the package defaults with `mode` as the project's configuration, as the project
/// settings page does before a start.
fn configure(run: &Run, project: &str, domain: &str, mode: &str) -> Outcome<()> {
    let defaults =
        run.domain("query.domain.active", json!({"domain_id":domain}))?["defaults"].clone();
    let revision =
        run.rpc(project, "query.workspace", json!({}))?["active_project"]["revision"].clone();
    let mut payload = defaults;
    payload["orchestration"] = json!({"mode":mode});
    run.rpc(
        project,
        "project.configuration.update",
        json!({"target":project,"command_id":id(),"expected_revision":revision,"payload":payload}),
    )?;
    Ok(())
}

/// Starts one case in one mode; `Err` names what that mode failed to do.
fn check(run: &Run, source: &Path, case: &Case, mode: &str) -> Outcome<Value> {
    let epoch = run.epoch;
    let project = run.domain(
        "domain.project.create",
        json!({"command_id":id(),"domain_id":case.domain,"epoch":epoch,
            "title":format!("{} {mode}", case.workflow)}),
    )?["id"]
        .as_str()
        .unwrap()
        .to_owned();
    configure(run, &project, case.domain, mode)?;
    let put = |type_ref: &str, data: &Value, relations: Value| {
        run.domain(
            "domain.entity.put",
            json!({"project_id":project,"domain_id":case.domain,"epoch":epoch,"entity_id":id(),
                "type_ref":type_ref,"expected_revision":0,"command_id":id(),"data":data,
                "relations":relations}),
        )
    };
    let relations = if case.entity_type == "software-development.task:1" {
        let feature = put(
            "software-development.feature:1",
            &json!({"title":"导出日报"}),
            json!({}),
        )?;
        json!({"feature":[feature["id"]]})
    } else {
        json!({})
    };
    let entity = put(case.entity_type, &case.data, relations)?;
    let turn_mark = run.actor.turns.lock().unwrap().len();
    let mark = run.mark();
    let start = run.domain(
        "domain.workflow.start",
        json!({"project_id":project,"domain_id":case.domain,"epoch":epoch,
            "entity_id":entity["id"],"expected_revision":entity["revision"],
            "workflow_ref":case.workflow,"mode":mode,"command_id":id()}),
    )?;
    let root = start["execution_id"].as_str().unwrap().to_owned();
    run.ticks(&project, 8);
    let read = |root: &str| {
        run.domain(
            "query.domain.workflow",
            json!({"project_id":project,"domain_id":case.domain,"epoch":epoch,
                "execution_id":root}),
        )
    };
    let orchestrators = run.since(mark, Dispatch::is_orchestrator);
    let early = run.since(mark, Dispatch::is_step);
    match mode {
        "manual" | "rust" if !orchestrators.is_empty() => {
            Err("opened an orchestrator session".into())
        }
        "manual" => {
            if !early.is_empty() {
                return Err(format!("dispatched without a person: {early:?}"));
            }
            let view = read(&root)?;
            let step = first_queued(&view)?;
            let mark = run.mark();
            let flat = dispatch_args(&view, &step);
            let mut payload = flat.clone();
            for key in ["instance_id", "expected_revision"] {
                payload.as_object_mut().unwrap().remove(key);
            }
            run.rpc(
                &project,
                "workflow.step.dispatch",
                json!({"target":flat["instance_id"],"expected_revision":flat["expected_revision"],
                    "command_id":id(),"payload":payload}),
            )?;
            run.ticks(&project, 8);
            let steps = run.since(mark, Dispatch::is_step);
            if steps.is_empty() {
                return Err(format!("dispatch of {} reached no executor", step["step"]));
            }
            Ok(evidence(&read(&root)?, &steps))
        }
        "rust" => {
            if early.is_empty() {
                return Err(format!("dispatched nothing: {}", read(&root)?["runtime"]));
            }
            Ok(evidence(&read(&root)?, &early))
        }
        _ => {
            if orchestrators.is_empty() {
                return Err(format!("opened no orchestrator; start returned {start}"));
            }
            if !early.is_empty() {
                return Err(format!("dispatched before the orchestrator: {early:?}"));
            }
            let turn = run.actor.turns.lock().unwrap()[turn_mark..]
                .last()
                .cloned()
                .ok_or("orchestrator session received no turn")?;
            let planning = turn.input["planning"].clone();
            let plans = planning["workflow_ref"].is_string();
            if plans != (mode == "agent-auto") {
                return Err(format!(
                    "planning request does not match the mode: {planning}"
                ));
            }
            if plans {
                let plan = planner_plan(source, &workflow_definition(source, case.workflow));
                let reply = run.propose(
                    &project,
                    &turn,
                    "workflow.start",
                    json!({"expected_revision":planning["expected_revision"],
                        "workflow_ref":planning["workflow_ref"],
                        "role_agent_bindings":planning["role_agent_bindings"],
                        "inputs":{"plan":plan}}),
                );
                if !reply.success {
                    return Err(format!("plan refused: {:?}", reply.error));
                }
                run.ticks(&project, 4);
            }
            let view = read(&root)?;
            let step = first_queued(&view)?;
            let mark = run.mark();
            let reply = run.propose(
                &project,
                &turn,
                "workflow.step.dispatch",
                dispatch_args(&view, &step),
            );
            if !reply.success {
                return Err(format!("orchestrator dispatch refused: {:?}", reply.error));
            }
            run.ticks(&project, 8);
            let steps = run.since(mark, Dispatch::is_step);
            if steps.is_empty() {
                return Err(format!("dispatch of {} reached no executor", step["step"]));
            }
            Ok(evidence(&read(&root)?, &steps))
        }
    }
}

#[test]
#[ignore = "requires package ZIPs built by tests/entrypoints/package_driver_modes.py"]
fn builtin_packages_run_in_every_driver_mode() {
    let source = PathBuf::from(std::env::var_os("DEVDESK_TEST_PACKAGES").unwrap());
    let directory = tempfile::tempdir().unwrap();
    let actor = Arc::new(Script::default());
    let mut run = Run {
        app: app(directory.path(), actor.clone()),
        actor,
        dispatched: Mutex::new(Vec::new()),
        seen: Mutex::new(Default::default()),
        epoch: 0,
    };
    for package in ["software-development", "domain-onboarding"] {
        let bytes = fs::read(source.join(format!("{package}.zip"))).unwrap();
        run.epoch = install(&run, &bytes);
    }
    let only = std::env::var("DEVDESK_TEST_MODE_CASE").ok();
    let mut report = BTreeMap::<String, BTreeMap<&str, Value>>::new();
    let mut failures = Vec::new();
    for case in cases() {
        if only.as_deref().is_some_and(|w| !case.workflow.contains(w)) {
            continue;
        }
        for mode in MODES {
            let outcome = check(&run, &source, &case, mode);
            eprintln!("{} {mode}: {outcome:?}", case.workflow);
            let entry = report.entry(case.workflow.into()).or_default();
            match outcome {
                Ok(evidence) => {
                    entry.insert(mode, evidence);
                }
                Err(error) => {
                    entry.insert(mode, json!({"error":error}));
                    failures.push(format!("{} {mode}: {error}", case.workflow));
                }
            }
        }
    }
    fs::write(
        source.join("driver-modes.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

mod upgrade;
