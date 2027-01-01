//! Every state a step can be in has an exit: the platform moves it, its manager has a call
//! that works, or a named person is told. The matrix is executor by status by failure by
//! retry budget by driver, and every call the list offers is really submitted.
//!
//! The states come from real executions. Only the outcome is overwritten, because most
//! failures cannot be provoked by a fixture.
use super::manager_actions::{
    ANALYST, Move, Script, Turn, agent_step, call, drive, managed_with, offered, records,
};
use super::*;

/// The executors of a step. A tool is there twice: one that may run again, one that may not.
/// `signed` is an agent whose result a person signs.
const EXECUTORS: &[&str] = &["agent", "signed", "tool", "writer", "workflow", "control"];

/// Failure codes by what the platform does about them, not by who reports them.
const CODES: &[&str] = &[
    "execution_failed",
    "agent_failed",
    "provider_unavailable",
    "timeout",
    "execution_wall_timeout",
    "result_unknown",
    "configuration_required",
    "authentication_required",
    "permission_denied",
    "provider_balance",
    "invalid_params",
    "output_invalid",
    "blocked",
    "domain_handler_rejected",
    "domain_evidence_rejected",
    "needs_manager",
    "agent_blocked",
    "agent_interrupted_retryable",
    "agent_output_repair_interrupted",
    "upstream_defect",
    "child_execution_failed",
    "stale_target",
];
const KINDS: &[&str] = &["technical", "business", "cancelled", "unknown"];
const EFFECTS: &[&str] = &["not_applied", "applied", "unknown"];

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Cell {
    executor: String,
    status: String,
    /// `None` for a state without a failure.
    failure: Option<(String, String, String)>,
    /// The step has no technical retry left.
    spent: bool,
    /// It ended before this Host started, so another version may have judged it.
    earlier: bool,
    /// What the domain says about the step, `REFUSED` or `HELD`.
    domain: Option<&'static str>,
}

/// The evidence under a signature is not good enough, and nobody names the step at fault.
const REFUSED: &str = "构建凭据不合格";
/// A prerequisite outside the run is missing.
const HELD: &str = "等待流程外的前置条件";
struct Domain;
impl ports::DomainReader for Domain {
    fn read(&self, _: &str, _: &str, _: Value) -> Result<Value> {
        Err(err("unsupported", "this fixture has no handler"))
    }
    fn confirmation_block_reason(
        &self,
        _: &Engine,
        resources: &extension_runtime::WorkflowResources,
    ) -> Option<String> {
        (resources.execution.reason == REFUSED).then(|| REFUSED.to_owned())
    }
    fn step_external_block_reason(
        &self,
        _: &Engine,
        resources: &extension_runtime::WorkflowResources,
    ) -> Option<String> {
        (resources.execution.reason == HELD).then(|| HELD.to_owned())
    }
}
impl Cell {
    fn line(&self) -> String {
        let failure = self.failure.as_ref().map_or_else(
            || "-".into(),
            |(code, kind, effect)| format!("{kind}/{effect} {code}"),
        );
        format!(
            "{} {} {failure}{}{}{}",
            self.executor,
            self.status,
            if self.spent { " 额度已用完" } else { "" },
            if self.earlier { " 换版前结束" } else { "" },
            self.domain
                .map_or_else(String::new, |reason| format!(" 领域：{reason}"))
        )
    }
    /// The same step once it is done.
    fn settled(&self) -> Self {
        Self {
            status: "completed".into(),
            failure: None,
            earlier: false,
            domain: None,
            ..self.clone()
        }
    }
}

fn cells(executor: &str) -> Vec<Cell> {
    let mut all = vec![];
    for spent in [false, true] {
        let cell = |status: &str, failure: Option<(&str, &str, &str)>| Cell {
            executor: executor.into(),
            status: status.into(),
            failure: failure.map(|(a, b, c)| (a.into(), b.into(), c.into())),
            spent,
            earlier: false,
            domain: None,
        };
        for status in [
            "queued",
            "running",
            "waiting_input",
            "waiting_confirmation",
            "awaiting_acceptance",
            "completed",
            "cancelled",
            "skipped",
            "needs_reconciliation",
        ] {
            // Only an agent asks for input, and only a signed step waits for a signature.
            let possible = match status {
                "waiting_input" => executor == "agent",
                "waiting_confirmation" => executor == "signed",
                "awaiting_acceptance" => executor != "signed",
                _ => true,
            };
            if possible {
                all.push(cell(status, None));
            }
        }
        // It asked for something the platform already holds, not for a person's answer.
        if executor == "agent" {
            let wanted = ("platform_material_needed", "technical", "not_applied");
            all.push(cell("waiting_input", Some(wanted)));
        }
        // It fails as any other agent does.
        let codes = if executor == "signed" { &[] } else { CODES };
        for code in codes {
            // Only a step that has children reports theirs.
            if *code == "child_execution_failed" && executor != "workflow" {
                continue;
            }
            for kind in KINDS {
                for effect in EFFECTS {
                    // An unknown effect is never settled as a failure: the step waits to be
                    // reconciled. The reverse holds as well.
                    let status = if *effect == "unknown" {
                        "needs_reconciliation"
                    } else {
                        "failed"
                    };
                    all.push(cell(status, Some((code, kind, effect))));
                    if *effect != "unknown" {
                        all.push(cell("cancelled", Some((code, kind, effect))));
                    }
                }
            }
        }
    }
    // A refusal that the same arguments would meet again, unless the program has changed.
    if matches!(executor, "tool" | "writer") {
        for code in ["blocked", "output_invalid", "domain_handler_rejected"] {
            all.push(Cell {
                executor: executor.into(),
                status: "failed".into(),
                failure: Some((code.into(), "technical".into(), "not_applied".into())),
                spent: false,
                earlier: true,
                domain: None,
            });
        }
    }
    // The domain of the project has a say of its own, whatever the step did.
    let domain = |status: &str, failure: Option<&str>, domain: &'static str| Cell {
        executor: executor.into(),
        status: status.into(),
        failure: failure.map(|code| (code.into(), "technical".into(), "not_applied".into())),
        spent: false,
        earlier: false,
        domain: Some(domain),
    };
    if executor == "signed" {
        all.push(domain("waiting_confirmation", None, REFUSED));
    } else {
        all.push(domain("queued", None, HELD));
        all.push(domain("failed", Some("execution_failed"), HELD));
    }
    all
}

/// One root: a finished author, then the step under test with and without retries left,
/// each with a step that waits for it.
struct Bench {
    directory: tempfile::TempDir,
    script: Arc<Script>,
    root: String,
}
fn finished() -> String {
    json!({"status":"completed","summary":"完成","outputs":{"result":{"approve":true}}}).to_string()
}
fn subject(e: &Engine, executor: &str, key: &str, retries: u64) -> Value {
    let mut step = match executor {
        "agent" | "signed" => agent_step(key, "software-development.role-tester:2", json!({})),
        "tool" => {
            json!({"key":key,"name":key,"stage":"work",
            "executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
                "arguments":{"material":{"type":"source","source":{"step":"write","port":"result","pointer":""}}}},
            "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}})
        }
        "writer" => json!({"key":key,"name":key,"stage":"work",
            "executor":{"type":"tool","tool_ref":"builtin-tool-entities-create:1","arguments":{
                "type_ref":{"type":"constant","value":"fixture.work:1"},
                "items":{"type":"constant","value":[{"key":key,"title":key}]}}},
            "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}}),
        "workflow" => {
            let draft = cmd(
                e,
                "workflow.create",
                None,
                json!({"name":"part","document":{
                "schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
                    agent_step("part", "software-development.role-developer:2", json!({}))]}}),
            )
            .unwrap();
            let child = cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
            json!({"key":key,"name":key,"stage":"work",
                "executor":{"type":"workflow","workflow_ref":child["id"]}})
        }
        _ => json!({"key":key,"name":key,"stage":"work","executor":{"type":"control"}}),
    };
    if executor == "signed" {
        step["confirmation"] = json!("human");
    }
    step["dependencies"] = json!(["write"]);
    let turns = if retries == 0 { 1 } else { 4 };
    step["budget"] = json!({"timeout_seconds":600,"max_turns":turns,"retry_limit":retries});
    step
}
impl Bench {
    fn new(executor: &str) -> Self {
        Self::with(executor, false)
    }
    /// `handoff`: the plan names a manager, so the Rust driver may hand a step to it.
    fn with(executor: &str, handoff: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let script = Script::new(|_| Move::Hold, |_, _| finished());
        let (e, root, _) = managed_with(
            directory.path(),
            &script,
            crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),
            |e| {
                let control = |key: &str, after: &str| {
                    json!({"key":key,"name":key,"stage":"work",
                    "dependencies":[after],"executor":{"type":"control"}})
                };
                let mut graph = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
                    agent_step("write", ANALYST, json!({})),
                    subject(e, executor, "fresh", 2),
                    subject(e, executor, "spent", 0),
                    control("after_fresh", "fresh"),
                    control("after_spent", "spent")]});
                if handoff {
                    graph["orchestrator_role_ref"] =
                        e.configuration_defaults(None).unwrap()["orchestrator_role_ref"].clone();
                }
                graph
            },
        );
        let run = |key: &str, wanted: &[&str]| {
            cmd(
                &e,
                "workflow.step.dispatch",
                Some(&root),
                json!({"step":key}),
            )
            .unwrap();
            for _ in 0..40 {
                let steps = runtime(&e, &root)["runtime"]["steps"].clone();
                let step = steps
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|step| step["step"] == key)
                    .unwrap();
                if wanted.contains(&step["status"].as_str().unwrap()) {
                    return;
                }
                drive_work(&e, true, false);
                e.evaluate_workflows().unwrap();
            }
            let steps = runtime(&e, &root)["runtime"]["steps"].clone();
            let states = steps.as_array().unwrap().iter().map(|step| {
                json!([
                    step["step"],
                    step["status"],
                    step["reason"],
                    step["failure"]
                ])
            });
            panic!(
                "{executor} {key} never ran: {:?}",
                states.collect::<Vec<_>>()
            );
        };
        run("write", &["awaiting_acceptance"]);
        accept(&e, &root, "write");
        for key in ["fresh", "spent"] {
            run(
                key,
                if executor == "workflow" {
                    &["running"]
                } else {
                    // No domain runtime is there to write: that call ends in a refusal.
                    &[
                        "awaiting_acceptance",
                        "waiting_confirmation",
                        "completed",
                        "failed",
                    ]
                },
            );
        }
        for _ in 0..20 {
            if script
                .turns
                .lock()
                .unwrap()
                .values()
                .any(|turn| turn.holding())
            {
                break;
            }
            drive(&e, 1);
        }
        assert!(
            script.turns.lock().unwrap().values().any(Turn::holding),
            "{executor}: the manager has no turn"
        );
        drop(e);
        Self {
            directory,
            script,
            root,
        }
    }
    /// The same run after a person chose another driver.
    fn driven_by(&self, mode: &str) -> Self {
        let (directory, e) = self.copy();
        select_mode(&e, &self.root, mode);
        drop(e);
        Self {
            directory,
            script: self.script.clone(),
            root: self.root.clone(),
        }
    }
    /// A private copy of the prepared run.
    fn copy(&self) -> (tempfile::TempDir, Engine) {
        self.copy_with(self.script.clone())
    }
    fn copy_with(&self, script: Arc<Script>) -> (tempfile::TempDir, Engine) {
        let copy = tempfile::tempdir().unwrap();
        copy_tree(self.directory.path(), copy.path());
        let e = self.open(copy.path(), script);
        (copy, e)
    }
    fn open(&self, path: &std::path::Path, script: Arc<Script>) -> Engine {
        let mut e = Engine::new(
            Arc::new(SqliteStore::open_fixture(path).unwrap()),
            Arc::new(FileArtifacts::new(path.into())),
            runtime::adapters(),
        )
        .with_tool_executor(Arc::new(NativeTools::new(path).unwrap()));
        e.harness = script;
        e.domain_reader = Some(Arc::new(Domain));
        e
    }
}
fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&target).unwrap();
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

fn index(cell: &Cell) -> usize {
    if cell.spent { 2 } else { 1 }
}
/// Puts the step of this cell into its state. What it ran stays as it was.
fn place(e: &Engine, root: &str, original: &Value, cell: &Cell) {
    let mut value = original.clone();
    value["status"] = json!(cell.status);
    value["reason"] = json!(cell.domain.unwrap_or("穷举用例"));
    value["failure"] = Value::Null;
    if cell.earlier {
        value["finished"] = json!(1);
    }
    if matches!(cell.status.as_str(), "queued" | "running") {
        value["outputs"] = json!({});
        value["finished"] = Value::Null;
        value["tool_call_id"] = Value::Null;
    }
    if cell.status == "queued" {
        for key in ["session_id", "turn_id", "started"] {
            value[key] = Value::Null;
        }
    }
    if let Some((code, kind, effect)) = &cell.failure {
        value["outputs"] = json!({});
        let source = [&value["tool_call_id"], &value["turn_id"], &value["id"]]
            .into_iter()
            .find(|id| id.is_string())
            .unwrap()
            .clone();
        value["failure"] = json!({"code":code,"message":format!("穷举用例 {code}"),
            "source_ref":source,"kind":kind,"effect":effect});
    }
    // As the platform writes it: an absent field is left out, not null.
    let next = json!(serde_json::from_value::<StepExecution>(value).unwrap());
    let id = original["id"].clone();
    if step_snapshot(e, root, &id).value.unwrap() != next {
        set_execution(e, root, &id, |row| *row = next);
    }
}
fn step_snapshot(e: &Engine, root: &str, execution: &Value) -> concurrency::ResourceSnapshot {
    let id = json!([root, execution]).to_string();
    let key = concurrency::ResourceKey::new("workflow_step", id);
    e.store.read_resources(&[key]).unwrap().remove(0)
}
fn step_row(e: &Engine, root: &str, index: usize) -> Value {
    let execution = runtime(e, root)["runtime"]["steps"][index]["id"].clone();
    step_snapshot(e, root, &execution).value.unwrap()
}

/// Who moves a step on. `Err` names what is wrong with its state.
fn exit(view: &Value, step: &Value) -> std::result::Result<String, String> {
    let id = &step["id"];
    let about = |key: &str| {
        view[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| entry["execution_id"] == *id || entry["blocked_execution_id"] == *id)
            .collect::<Vec<_>>()
    };
    let offers = about("available");
    let required = offers
        .iter()
        .filter(|entry| entry["optional"] != true)
        .map(|entry| entry["kind"].as_str().unwrap())
        .collect::<Vec<_>>();
    if !required.is_empty() {
        return Ok(format!("主管 {}", required.join("+")));
    }
    let waits = about("waiting");
    if let Some(wait) = waits.iter().find(|wait| wait["mover"].is_string()) {
        return Ok(format!("等待 {}", wait["mover"].as_str().unwrap()));
    }
    // The run stops and says so once nothing else is left to do.
    let more = || {
        let offers = view["available"].as_array().unwrap();
        offers.iter().any(|entry| entry["optional"] != true)
    };
    if waits.iter().any(|wait| wait["stops_silent_run"] == true)
        && (view["stop"].is_string() || more())
    {
        return Ok("停下并说明".into());
    }
    let later = view["later"].as_array().into_iter().flatten();
    if later.clone().any(|entry| {
        entry["step"] == step["step"]
            && entry["instance_id"] == view["wait"]["arguments"]["instance_id"]
    }) {
        return Ok("排在前面的步骤之后".into());
    }
    // A parent that waits for its children is moved by whoever moves them.
    let root = &view["wait"]["arguments"]["instance_id"];
    let children = ["available", "waiting"].into_iter().any(|key| {
        let entries = view[key].as_array().unwrap().iter();
        entries.clone().any(|entry| {
            entry["instance_id"] != *root && (key == "available" || entry["mover"].is_string())
        })
    });
    if step["status"] == "running" && children {
        return Ok("等待 子流程".into());
    }
    match step["status"].as_str().unwrap() {
        "completed" | "skipped" => Ok("已了结".into()),
        _ if !waits.is_empty() => Err(format!(
            "没有写明由谁处理：{}",
            waits[0]["missing"].as_str().unwrap_or_default()
        )),
        _ => Err("清单里没有这个步骤".into()),
    }
}

/// What a person has to settle, without the ids and the made-up failure text.
fn person_class(view: &Value, step: &Value, cell: &Cell) -> Option<String> {
    let id = &step["id"];
    let wait = view["waiting"].as_array()?.iter().find(|wait| {
        wait["execution_id"] == *id
            && (wait["mover"] == "person" || wait["stops_silent_run"] == true)
    })?;
    let code = cell.failure.as_ref().map_or("", |(code, _, _)| code);
    let missing = wait["missing"].as_str().unwrap();
    let missing = missing
        .replace(&format!("穷举用例 {code}"), "…")
        .replace("穷举用例", "…");
    let missing = missing.split("。原回执为").next().unwrap();
    let earlier = if cell.earlier { "换版前 " } else { "" };
    Some(format!("{earlier}{}：{missing}", cell.status))
}

type Prepare = fn(&Engine, &str);
/// The matrix as the manager sees it. Returns the gaps, one line per state, and one state for
/// each kind of wait that only a person ends.
fn gaps(
    bench: &Bench,
    executor: &str,
    prepare: Prepare,
) -> (Vec<(Cell, String)>, BTreeMap<String, Cell>) {
    let (_copy, e) = bench.copy();
    prepare(&e, &bench.root);
    let originals = [1, 2].map(|index| step_row(&e, &bench.root, index));
    let (mut found, mut people) = (vec![], BTreeMap::new());
    for cell in cells(executor) {
        let original = &originals[index(&cell) - 1];
        place(&e, &bench.root, original, &cell);
        let view = e.manager_list(&bench.root).unwrap();
        let step = step_snapshot(&e, &bench.root, &original["id"])
            .value
            .unwrap();
        match exit(&view, &step) {
            Ok(exit) if !exit.starts_with("主管") => {
                if let Some(class) = person_class(&view, &step, &cell) {
                    people.entry(class).or_insert_with(|| cell.clone());
                }
            }
            // Whoever may accept a result has to be able to send it back.
            Ok(exit) if executor == "agent" && cell.status == "awaiting_acceptance" => {
                assert_eq!(exit, "主管 accept");
                let back = view["available"].as_array().unwrap().iter().any(|entry| {
                    entry["execution_id"] == step["id"] && entry["kind"] == "return_result"
                });
                if !back {
                    found.push((cell.clone(), "只能接纳，不能退回".into()));
                }
            }
            Ok(_) => {}
            Err(problem) => found.push((cell.clone(), problem)),
        }
        // The neighbour must not hide the state under test.
        place(&e, &bench.root, original, &cell.settled());
    }
    (found, people)
}

/// What the manager writes itself, in the place the offer names.
fn filled(entry: &Value, step: &Value, root: &str, source: &str) -> Value {
    let mut arguments = entry["arguments"].clone();
    for (path, hint) in entry["fill"].as_object().into_iter().flatten() {
        let hint = hint.as_str().unwrap_or_default();
        let value = match path.as_str() {
            "changeset" => continue,
            "interaction" => json!({"title":"处理受阻步骤","background":"穷举用例",
                "requested_action":"决定如何处理","completed_work":"已核对失败回执",
                "review_summary":"需要决定","materials":[],
                "evidence":[{"instance_id":root,"execution_id":step["id"],
                    "label":"失败回执","purpose":"受阻的执行"}]}),
            "input" if hint.contains("devdesk-repair:") => {
                json!(format!("devdesk-repair: 依据已签条款继续。{hint}"))
            }
            _ if hint.contains("request:<") => {
                json!(format!("依据 {source}：上游产物已经写明"))
            }
            _ => json!(format!("穷举用例的处理说明。{hint}")),
        };
        let pointer = format!("/{}", path.replace(['.', '['], "/").replace(']', ""));
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        arguments.pointer_mut(parent).unwrap()[key] = value;
    }
    arguments
}
/// A call that needs material nobody in this run has. Its refusal says nothing about states.
fn needs_material(entry: &Value) -> bool {
    matches!(entry["kind"].as_str(), Some("new_fact" | "material"))
}

/// Submits one offer as the manager's own tool call, with the preview's follow-up if there is
/// one. Returns what was refused.
fn submit(bench: &Bench, silent: bool, cell: &Cell, entry: &Value) -> Option<String> {
    let key = (entry["kind"].clone(), entry["execution_id"].clone());
    let moves: Arc<std::sync::Mutex<Vec<Move>>> = Default::default();
    let queue = moves.clone();
    let script = bench.script.copied(
        move |turn| {
            let mut queue = queue.lock().unwrap();
            if !queue.is_empty() {
                return queue.remove(0);
            }
            let next = turn
                .replies
                .last()
                .and_then(|reply| reply.structured_content.as_ref())
                .map_or(Value::Null, |value| value["next"].clone());
            let Some(operation) = next["operation"].as_str() else {
                return Move::Hold;
            };
            let mut arguments = next["arguments"].clone();
            for (path, hint) in next["fill"].as_object().into_iter().flatten() {
                arguments[path] = hint.clone();
            }
            Move::Call(operation.into(), arguments)
        },
        |_, _| finished(),
    );
    let (_copy, e) = bench.copy_with(script.clone());
    let root = &bench.root;
    if silent {
        silence(&e, root);
    }
    place(&e, root, &step_row(&e, root, index(cell)), cell);
    let view = e.manager_list(root).unwrap();
    let step = step_row(&e, root, index(cell));
    let entry = view["available"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| (entry["kind"].clone(), entry["execution_id"].clone()) == key)
        .unwrap_or_else(|| panic!("{}：副本里没有同一动作 {key:?}", cell.line()));
    let operation = entry["operation"].as_str().unwrap();
    // Any document of this run is a source an answer can name.
    let source = step_row(&e, root, 0)["outputs"]["result"].clone();
    let wanted = {
        let mut moves = moves.lock().unwrap();
        // A person is asked only about what the manager has read.
        if entry["kind"] == "human_input" {
            moves.push(Move::Call(
                "workflow.execution.inspect".into(),
                json!({"execution_id":step["id"]}),
            ));
        }
        moves.push(Move::Call(
            operation.into(),
            filled(entry, &step, root, source.as_str().unwrap()),
        ));
        moves.len()
    };
    script.release();
    let replies = || {
        let turns = script.turns.lock().unwrap();
        let idle = turns.values().any(Turn::holding);
        let replies = turns.values().flat_map(|turn| turn.replies.clone());
        (idle, replies.collect::<Vec<_>>())
    };
    for _ in 0..16 {
        drive(&e, 1);
        let (idle, replies) = replies();
        if idle && replies.len() >= wanted {
            break;
        }
    }
    let (_, replies) = replies();
    let now = step_row(&e, root, index(cell));
    match replies.last() {
        None => return Some(format!("{operation} 没有收到回复")),
        // The platform was faster: it moved the step between the list and the call.
        Some(last)
            if !last.success
                && now["status"] != step["status"]
                && json!(last.error).to_string().contains("revision_conflict") => {}
        Some(last) if !last.success => {
            return Some(format!(
                "{operation} 被拒：{}",
                last.error.clone().unwrap_or_else(|| json!(last.content))
            ));
        }
        Some(_) => {}
    }
    exit(&e.manager_list(root).unwrap(), &now)
        .err()
        .map(|problem| format!("{operation} 之后{}：{problem}", now["status"]))
}
fn silence(e: &Engine, root: &str) {
    use super::silent_approval::{grant, person};
    e.grant_approval(root, grant("r"), "grant", &person(e))
        .unwrap();
}
/// The same run as if its manager had also made the plan: the mode `agent-auto`.
fn planned_by_the_manager(e: &Engine, root: &str) {
    e.store
        .seed_fixture_state(None, &mut |state| {
            let driver = state
                .governance
                .iter_mut()
                .find(|row| row.r#type == "workflow_driver" && row.definition_id == root)
                .unwrap();
            driver.data["mode"] = json!("agent-auto");
            driver.revision += 1;
            driver.content_hash = content_digest(&driver.refs, &driver.data);
            Ok(Value::Null)
        })
        .unwrap();
}

#[test]
fn every_offered_call_is_accepted() {
    let mut all = vec![];
    for executor in EXECUTORS {
        let bench = Bench::new(executor);
        // What a silent run offers in the same words is the same call.
        let mut seen = BTreeSet::new();
        for silent in [false, true] {
            let (_copy, e) = bench.copy();
            if silent {
                silence(&e, &bench.root);
            }
            let originals = [1, 2].map(|index| step_row(&e, &bench.root, index));
            let (began, mut tried) = (std::time::Instant::now(), 0);
            for cell in cells(executor) {
                // This one has run already. Real dispatches are in `manager_actions`.
                if cell.status == "queued" {
                    continue;
                }
                let original = &originals[index(&cell) - 1];
                place(&e, &bench.root, original, &cell);
                let view = e.manager_list(&bench.root).unwrap();
                let id = original["id"].clone();
                let offers = view["available"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|entry| {
                        entry["execution_id"] == id || entry["blocked_execution_id"] == id
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                place(&e, &bench.root, original, &cell.settled());
                for entry in offers.iter().filter(|entry| !needs_material(entry)) {
                    let class = cell
                        .failure
                        .as_ref()
                        .map(|(_, kind, effect)| (kind == "technical", effect));
                    if !seen.insert(format!(
                        "{} {class:?} {} {} {:?} {} {}",
                        cell.status,
                        cell.spent,
                        cell.earlier,
                        cell.domain,
                        entry["kind"],
                        entry["why"]
                    )) {
                        continue;
                    }
                    tried += 1;
                    if let Some(problem) = submit(&bench, silent, &cell, entry) {
                        all.push(format!("{} {}：{problem}", cell.line(), entry["kind"]));
                    }
                }
            }
            eprintln!(
                "{executor} silent={silent}: 提交 {tried} 个，{:?}",
                began.elapsed()
            );
        }
    }
    assert!(
        all.is_empty(),
        "{} 个动作不能用：\n{}",
        all.len(),
        all.join("\n")
    );
}

/// Every gap on a line of its own, the codes that share it together.
fn report(title: &str, found: &[(Cell, String)]) -> String {
    let mut lines = BTreeMap::<String, BTreeSet<&str>>::new();
    for (cell, problem) in found {
        let code = cell.failure.as_ref().map_or("-", |(code, _, _)| code);
        let class = cell
            .failure
            .as_ref()
            .map_or_else(String::new, |(_, kind, effect)| format!(" {kind}/{effect}"));
        let spent = if cell.spent { " 额度已用完" } else { "" };
        let problem = problem.replace(code, "…");
        let domain = cell
            .domain
            .map_or_else(String::new, |reason| format!(" 领域：{reason}"));
        lines
            .entry(format!(
                "{} {}{class}{spent}{domain}：{problem}",
                cell.executor, cell.status
            ))
            .or_default()
            .insert(code);
    }
    let lines = lines
        .into_iter()
        .map(|(line, codes)| {
            format!(
                "{line} [{}]",
                codes.into_iter().collect::<Vec<_>>().join(" ")
            )
        })
        .collect::<Vec<_>>();
    format!(
        "{title}：{} 种状态，{} 类\n{}",
        found.len(),
        lines.len(),
        lines.join("\n")
    )
}

/// The waits of an interactive run that only a person ends. Whoever adds a state that lands
/// here has to say so, and `unreported` checks that the person in charge is told.
const PEOPLE: &[&str] = &[
    // The failure itself asks for somebody: sign in, pay, configure or permit.
    "failed：…",
    // The domain waits for something outside the run.
    "failed：等待流程外的前置条件",
    // No automatic retry is left.
    "failed：",
    "failed：技术重试额度已满",
    "cancelled：技术重试额度已满",
    // The same arguments would be refused again.
    "failed：冻结工具参数已被拒绝，须先修正输入或依据：…",
    "cancelled：冻结工具参数已被拒绝，须先修正输入或依据：…",
    // It took effect, so it is not done twice.
    "failed：操作已生效，不会重复执行",
    "cancelled：操作已生效，不会重复执行",
    // It may not take another turn, so only a person's answer continues it.
    "waiting_input：岗位还缺一份平台已有的材料，本步骤的对话次数已用完，由人答复后继续",
    // A silent run stops here: nobody is asked for the signature.
    "waiting_confirmation：平台不能为「fresh」形成验收意见，需要人决定",
    "waiting_confirmation：平台不能为「spent」形成验收意见，需要人决定",
];

fn exits_under_a_manager(executor: &str) {
    let bench = Bench::new(executor);
    let mut all = String::new();
    let runs: [(&str, Prepare); 3] = [
        ("交互流程", |_, _| ()),
        ("静默流程", silence),
        ("全自动流程", planned_by_the_manager),
    ];
    for (title, prepare) in runs {
        let (found, people) = gaps(&bench, executor, prepare);
        if !found.is_empty() {
            all += &report(title, &found);
            all += "\n";
        }
        for (class, cell) in &people {
            if !PEOPLE.contains(&class.as_str()) {
                all += &format!("{title} 未登记的人工事项 {class}（{}）\n", cell.line());
            }
            if title == "交互流程"
                && let Some(problem) = unreported(&bench, cell)
            {
                all += &format!("{class}：{problem}\n");
            }
        }
    }
    assert!(all.is_empty(), "没有出路\n{all}");
}
/// Nothing but this step is left to do.
fn finish_the_rest(e: &Engine, root: &str, cell: &Cell) {
    for other in [1, 2, 3, 4].into_iter().filter(|i| *i != index(cell)) {
        let id = step_row(e, root, other)["id"].clone();
        set_execution(e, root, &id, |row| row["status"] = json!("completed"));
    }
}
/// The manager has nothing left but to wait, and it does. That tells the person in charge.
fn unreported(bench: &Bench, cell: &Cell) -> Option<String> {
    let script = bench.script.copied(
        |turn| match turn.replies.last() {
            Some(reply) if reply.success => Move::End,
            Some(_) => Move::Hold,
            None => call(&offered(turn)["wait"], json!({"summary":"等待人处理"})),
        },
        |_, _| finished(),
    );
    let (_copy, e) = bench.copy_with(script.clone());
    finish_the_rest(&e, &bench.root, cell);
    place(
        &e,
        &bench.root,
        &step_row(&e, &bench.root, index(cell)),
        cell,
    );
    let id = step_row(&e, &bench.root, index(cell))["id"].clone();
    let told = || {
        records(&e, "controller_interaction")
            .iter()
            .any(|notice| notice.data["recovery_execution_id"] == id)
    };
    script.release();
    for _ in 0..16 {
        drive(&e, 1);
        if told() {
            return None;
        }
    }
    let turns = script.turns.lock().unwrap();
    let replies = turns.values().flat_map(|turn| &turn.replies);
    let refused = replies
        .filter(|reply| !reply.success)
        .map(|reply| json!(reply.error).to_string())
        .collect::<Vec<_>>();
    Some(format!("没有通知负责人 {}", refused.join("；")))
}
#[test]
fn every_state_of_an_agent_step_has_an_exit_under_a_manager() {
    exits_under_a_manager("agent");
}
#[test]
fn every_state_of_a_step_a_person_signs_has_an_exit_under_a_manager() {
    exits_under_a_manager("signed");
}
#[test]
fn every_state_of_a_tool_step_has_an_exit_under_a_manager() {
    exits_under_a_manager("tool");
}
#[test]
fn every_state_of_a_tool_step_that_writes_has_an_exit_under_a_manager() {
    exits_under_a_manager("writer");
}
#[test]
fn every_state_of_a_child_workflow_step_has_an_exit_under_a_manager() {
    exits_under_a_manager("workflow");
}
#[test]
fn every_state_of_a_control_step_has_an_exit_under_a_manager() {
    exits_under_a_manager("control");
}

/// How the platform treats a state, as far as a person or the driver can tell. States that
/// are treated alike are submitted once.
fn treatment(cell: &Cell, item: &Value) -> String {
    let code = cell.failure.as_ref().map(|(code, _, _)| code.as_str());
    let (kind, effect) = cell
        .failure
        .as_ref()
        .map_or(("", ""), |(_, kind, effect)| (kind, effect));
    let retry = &item["actions"]["retry"];
    let special = code.filter(|code| {
        retry["code"] == "duplicate_repair_action" || code.starts_with("agent_interrupted")
    });
    json!([
        cell.status,
        cell.status == "waiting_input" && cell.spent,
        kind == "technical",
        effect,
        special,
        cell.domain,
        retry["code"],
        item["waiting_for"],
        item["recovery"]["status"],
        item["recovery"]["kind"],
        item["recovery"]["operation"],
        item["recovery"]["human_retry"]
    ])
    .to_string()
}
fn select_mode(e: &Engine, root: &str, mode: &str) {
    cmd(
        e,
        "workflow.driver.select",
        Some(root),
        json!({"mode":mode}),
    )
    .unwrap();
    for _ in 0..3 {
        drive_work(e, true, false);
    }
}
fn waiting_item(e: &Engine, root: &str, id: &Value) -> Option<Value> {
    let view = e.workflow_driver_query(&json!({"id":root})).unwrap();
    let waiting = view["waiting"].as_array().unwrap();
    waiting
        .iter()
        .find(|item| item["execution_id"] == *id)
        .cloned()
}

/// The platform deals with this state, or a person has a command for it that works.
fn moved_without_manager(
    bench: &Bench,
    mode: &str,
    cell: &Cell,
) -> std::result::Result<String, String> {
    let (_copy, e) = bench.copy();
    let root = &bench.root;
    finish_the_rest(&e, root, cell);
    let original = step_row(&e, root, index(cell));
    place(&e, root, &original, cell);
    let id = &original["id"];
    let row = |id: &Value| step_snapshot(&e, root, id).value.unwrap();
    let placed = row(id);
    if mode == "rust" {
        // A tick is a short time slice, so a loaded machine needs more of them.
        for _ in 0..6 {
            e.drive_rust_workflows().unwrap();
            let driver = e.workflow_driver_query(&json!({"id":root})).unwrap()["driver"].clone();
            if driver["data"]["mode"] != "rust" {
                return Ok("移交主管".into());
            }
            let Some(now) = step_snapshot(&e, root, id).value else {
                return Ok("驱动 已重做".into());
            };
            if now["status"] != placed["status"] {
                return Ok(format!("驱动 {}", now["status"]));
            }
            let item = waiting_item(&e, root, id).unwrap_or_default();
            if item["recovery"]["status"] == "in_flight" {
                return Ok("驱动 正在核对原执行".into());
            }
        }
    }
    let key = placed["step"].as_str().unwrap();
    let signed = json!({"input_digest":placed["input_digest"],"outputs":placed["outputs"]});
    let write = runtime(&e, root)["runtime"]["steps"][0]["id"].clone();
    let calls: Vec<(&str, &str, &Value, Value)> = match cell.status.as_str() {
        "waiting_input" => vec![(
            "workflow.step.input",
            key,
            id,
            json!({"input":"补充的材料"}),
        )],
        "awaiting_acceptance" | "waiting_confirmation" => vec![
            ("workflow.step.accept", key, id, signed.clone()),
            ("workflow.step.confirm", key, id, signed),
        ],
        _ => vec![
            ("workflow.step.retry", key, id, json!({})),
            ("workflow.step.rework", "write", &write, json!({})),
        ],
    };
    let mut refused = vec![];
    for (method, step, execution, extra) in calls {
        let mut payload = json!({"step":step,"execution_id":execution,
            "expected_step_revision":step_snapshot(&e, root, execution).revision,
            "control_version":runtime(&e, root)["runtime"]["control_version"],
            "reason":"人处理受阻步骤，核对后继续"});
        for (name, value) in extra.as_object().unwrap() {
            payload[name] = value.clone();
        }
        match cmd(&e, method, Some(root), payload) {
            Ok(_) => return Ok(format!("人 {method}")),
            Err(error) => refused.push(format!("{method} {} {}", error.code, error.message)),
        }
    }
    Err(refused.join("；"))
}

fn exits_without_manager(mode: &str, handoff: bool) {
    let mut all = String::new();
    for executor in EXECUTORS {
        let managed = Bench::with(executor, handoff);
        let bench = managed.driven_by(mode);
        let (_copy, e) = managed.driven_by("manual").copy();
        let originals = [1, 2].map(|index| step_row(&e, &bench.root, index));
        let began = std::time::Instant::now();
        let mut seen = BTreeMap::<String, std::result::Result<String, String>>::new();
        let mut found = vec![];
        for cell in cells(executor) {
            // A queued step of every executor was dispatched when the bench was built. This one
            // has run already, so nobody can dispatch it a second time.
            if matches!(
                cell.status.as_str(),
                "completed" | "skipped" | "running" | "queued"
            ) {
                continue;
            }
            let original = &originals[index(&cell) - 1];
            place(&e, &bench.root, original, &cell);
            let item = waiting_item(&e, &bench.root, &original["id"]);
            place(&e, &bench.root, original, &cell.settled());
            if item.is_none() {
                found.push((cell.clone(), "待处理列表里没有这个步骤".into()));
                continue;
            }
            let item = item.unwrap_or_default();
            let recovery = &item["recovery"];
            // The page closes its retry button where the platform says it would be refused.
            let closed = recovery["human_retry"] == false
                || (recovery["status"] == "external_blocked" && recovery["human_retry"] != true);
            let outcome = seen
                .entry(treatment(&cell, &item))
                .or_insert_with(|| moved_without_manager(&bench, mode, &cell));
            // A plan with a manager leaves a person only what the plan reserves for one, and a
            // parent whose children the manager is handed.
            let reserved = cell.status == "waiting_confirmation"
                || cell
                    .failure
                    .as_ref()
                    .is_some_and(|failure| failure.0 == "child_execution_failed");
            match outcome {
                Ok(exit) if closed && exit == "人 workflow.step.retry" => {
                    found.push((cell.clone(), "页面上不能点击重试".into()));
                }
                // Going back further is an exit only for somebody who is told to do so. What the
                // domain waits for outside the run is its own exit, and the reason names it.
                Ok(exit)
                    if exit == "人 workflow.step.rework"
                        && cell.domain != Some(HELD)
                        && !recovery["guidance"]
                            .as_str()
                            .is_some_and(|guidance| guidance.contains("退回")) =>
                {
                    found.push((cell.clone(), "只能退回上游，却没有写明".into()));
                }
                Err(problem) => found.push((cell.clone(), problem.clone())),
                Ok(exit) if handoff && !reserved && exit.starts_with('人') => {
                    found.push((cell.clone(), format!("有主管可移交，却只等{exit}")));
                }
                Ok(_) => {}
            }
        }
        // An agent that was cut off is the platform's to restart where no manager can.
        if mode == "rust" && !handoff && executor == &"agent" {
            assert!(
                seen.values()
                    .flatten()
                    .any(|exit| exit == "驱动 正在核对原执行"),
                "{seen:?}"
            );
        }
        let mut exits = BTreeMap::<&str, usize>::new();
        for exit in seen.values().flatten() {
            *exits.entry(exit).or_default() += 1;
        }
        eprintln!(
            "{mode} 可移交={handoff} {executor}：{} 类，{exits:?}，{:?}",
            seen.len(),
            began.elapsed()
        );
        if !found.is_empty() {
            all += &report(&format!("{mode} 可移交={handoff}"), &found);
            all += "\n";
        }
    }
    assert!(all.is_empty(), "没有出路\n{all}");
}
#[test]
fn a_person_can_move_every_state_of_a_manual_run() {
    exits_without_manager("manual", false);
}
#[test]
fn the_rust_driver_moves_every_state_or_leaves_it_to_a_person() {
    exits_without_manager("rust", false);
}
#[test]
fn the_rust_driver_hands_every_stuck_state_to_the_manager() {
    exits_without_manager("rust", true);
}

#[test]
fn a_step_a_person_stopped_waits_for_that_person_and_is_not_restarted() {
    let bench = Bench::new("agent");
    let stop = |e: &Engine| {
        let execution = step_row(e, &bench.root, 1);
        let mut row = execution.clone();
        row["status"] = json!("waiting_input");
        row["outputs"] = json!({});
        set_execution(e, &bench.root, &execution["id"], |next| *next = row);
        let revision = step_snapshot(e, &bench.root, &execution["id"]).revision;
        cmd(
            e,
            "workflow.execution.stop",
            Some(&bench.root),
            json!({"step":"fresh","execution_id":execution["id"],"expected_step_revision":revision,
                "reason":"这一步先不做"}),
        )
        .unwrap();
        for _ in 0..4 {
            e.evaluate_workflows().unwrap();
        }
    };
    let (_copy, e) = bench.copy();
    stop(&e);
    let step = step_row(&e, &bench.root, 1);
    assert_eq!(step["status"], "cancelled", "{step}");
    let view = e.manager_list(&bench.root).unwrap();
    assert!(
        view["available"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["execution_id"] != step["id"]),
        "{view}"
    );
    let wait = view["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .find(|wait| wait["execution_id"] == step["id"])
        .unwrap();
    assert_eq!(wait["mover"], "person");
    assert!(wait["missing"].as_str().unwrap().contains("这一步先不做"));
    // The person restarts it, and the step is the manager's again.
    cmd(
        &e,
        "workflow.step.retry",
        Some(&bench.root),
        json!({"step":"fresh","execution_id":step["id"],
            "expected_step_revision":step_snapshot(&e, &bench.root, &step["id"]).revision,
            "reason":"现在继续"}),
    )
    .unwrap();
    assert_eq!(step_row(&e, &bench.root, 1)["status"], "queued");
}

/// The step only waits: its children have their own time limits.
#[test]
fn a_parent_that_waits_for_its_children_is_never_out_of_time() {
    let bench = Bench::new("workflow");
    let (_copy, e) = bench.copy();
    let id = step_row(&e, &bench.root, 1)["id"].clone();
    set_execution(&e, &bench.root, &id, |row| row["started"] = json!(1));
    for _ in 0..4 {
        e.evaluate_workflows().unwrap();
    }
    assert_eq!(step_row(&e, &bench.root, 1)["status"], "running");
}
