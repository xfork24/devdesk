//! Enabling a newer package version while work of the older one is running.
//! The successor carries none of the older revisions, so everything the running
//! work still resolves comes from what its project froze.
use super::*;
use crate::workspace::RequestOrigin;
use std::io::{Cursor, Read, Write};

const DOMAIN: &str = "software-development";
const PACKAGE: &[u8] = include_bytes!(
    "../../../../../tests/fixtures/domain-packages/software-development-current.zip"
);
const ENTITY: &str = "software-development.feature:1";
const SHIFT: u64 = 1000;

type Files = BTreeMap<String, Vec<u8>>;

fn shipped() -> Files {
    let mut archive = zip::ZipArchive::new(Cursor::new(PACKAGE)).unwrap();
    let mut files = Files::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        if file.is_dir() {
            continue;
        }
        let mut body = Vec::new();
        file.read_to_end(&mut body).unwrap();
        files.insert(file.name().unwrap().into_owned(), body);
    }
    files
}

/// The same package as a later version in which every revision number is new.
fn successor(mut files: Files) -> Files {
    let mut renamed = BTreeMap::new();
    for (name, body) in &mut files {
        if !name.starts_with("configurations/") || !name.ends_with(".json") {
            continue;
        }
        let mut row: Value = serde_json::from_slice(body).unwrap();
        let (Some(identity), Some(revision)) = (
            row["identity"].as_str().map(str::to_owned),
            row["revision"].as_u64(),
        ) else {
            continue;
        };
        renamed.insert(
            format!("{identity}:{revision}"),
            format!("{identity}:{}", revision + SHIFT),
        );
        row["revision"] = json!(revision + SHIFT);
        *body = serde_json::to_vec(&row).unwrap();
    }
    for (name, body) in &mut files {
        if !name.ends_with(".json") {
            continue;
        }
        let text = String::from_utf8(std::mem::take(body)).unwrap();
        *body = text
            .split('"')
            .map(|part| renamed.get(part).map_or(part, String::as_str))
            .collect::<Vec<_>>()
            .join("\"")
            .into_bytes();
    }
    files
}

fn pack(mut files: Files, version: &str) -> Vec<u8> {
    let mut manifest: Value = serde_json::from_slice(&files["manifest.json"]).unwrap();
    manifest["version"] = json!(version);
    for (name, digest) in manifest["files"].as_object_mut().unwrap() {
        *digest = json!(devdesk_domain::MaterialRef::digest(&files[name]));
    }
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec(&manifest).unwrap(),
    );
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in files {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&body).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

impl Run {
    fn enable(&mut self, archive: &[u8]) {
        self.epoch = self
            .workspace()
            .domain_packages()
            .unwrap()
            .activate_for_test(archive)
            .unwrap()
            .1;
    }
    fn project(&self, title: &str, mode: &str) -> String {
        let project = self
            .domain(
                "domain.project.create",
                json!({"command_id":id(),"domain_id":DOMAIN,"epoch":self.epoch,"title":title}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        configure(self, &project, DOMAIN, mode).unwrap();
        project
    }
    /// Starts the package's default workflow on a new entity as the project is configured.
    fn begin(&self, project: &str) -> String {
        let entity = self
            .domain(
                "domain.entity.put",
                json!({"project_id":project,"domain_id":DOMAIN,"epoch":self.epoch,"entity_id":id(),
                    "type_ref":ENTITY,"expected_revision":0,
                    "command_id":id(),"data":{"title":"批量导出"},"relations":{}}),
            )
            .unwrap();
        self.domain(
            "domain.workflow.start",
            json!({"project_id":project,"domain_id":DOMAIN,"epoch":self.epoch,
                "entity_id":entity["id"],"expected_revision":entity["revision"],"command_id":id()}),
        )
        .unwrap()["execution_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    fn view(&self, project: &str, root: &str) -> Value {
        self.domain(
            "query.domain.workflow",
            json!({"project_id":project,"domain_id":DOMAIN,"epoch":self.epoch,"execution_id":root}),
        )
        .unwrap()
    }
    fn person(&self, project: &str, method: &str, target: &str, payload: Value) -> Value {
        let engine = self.workspace().project_engine(Some(project)).unwrap();
        let revision = engine
            .store
            .snapshot()
            .unwrap()
            .configuration(target)
            .unwrap()
            .revision;
        self.workspace()
            .dispatch_http_rpc(
                method,
                json!({"project_id":project,"domain_epoch":self.epoch,"command_id":id(),
                    "target":target,"expected_revision":revision,"payload":payload}),
                RequestOrigin::Fixture,
            )
            .unwrap()
            .value
    }
    /// A person dispatches the first ready step; returns the session it opened.
    fn dispatch_first(&self, project: &str, root: &str) -> Dispatch {
        let view = self.view(project, root);
        let mut payload = dispatch_args(&view, &first_queued(&view).unwrap());
        for key in ["instance_id", "expected_revision"] {
            payload.as_object_mut().unwrap().remove(key);
        }
        let mark = self.mark();
        self.person(project, "workflow.step.dispatch", root, payload);
        self.ticks(project, 8);
        self.since(mark, Dispatch::is_step).remove(0)
    }
    fn end_turn(&self, project: &str, outcome: ports::ProviderTerminal) {
        let turn = self
            .actor
            .turns
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .turn
            .clone();
        self.actor
            .queue
            .lock()
            .unwrap()
            .push(Observation::Terminal {
                turn,
                outcome,
                reason: "fixture ended the turn".into(),
                quiescent: true,
            });
        self.ticks(project, 8);
    }
}

fn first_failed(view: &Value) -> bool {
    view["runtime"]["steps"]
        .as_array()
        .is_some_and(|steps| steps.iter().any(|step| step["status"] == "failed"))
}

/// The Agent, its capability and its skills an open session runs with.
fn runs_with(run: &Run, project: &str, dispatch: &Dispatch) -> Vec<String> {
    let engine = run.workspace().project_engine(Some(project)).unwrap();
    let state = engine.store.configuration_snapshot().unwrap().state.clone();
    let agent = dispatch.payload["agent"]
        .as_str()
        .or_else(|| dispatch.payload["agent_ref"].as_str())
        .unwrap_or_else(|| panic!("no agent in {}", dispatch.payload));
    let composition = state.resolve_agent(agent).unwrap();
    let mut refs = vec![agent.to_owned()];
    refs.extend(composition.capability_ref);
    refs.extend(composition.skills);
    refs
}

#[test]
fn running_work_keeps_its_revisions_when_a_newer_package_is_enabled() {
    let directory = tempfile::tempdir().unwrap();
    let actor = Arc::new(Script::default());
    let mut run = Run {
        app: app(directory.path(), actor.clone()),
        actor,
        dispatched: Mutex::new(Vec::new()),
        seen: Mutex::new(Default::default()),
        epoch: 0,
    };
    run.enable(&pack(shipped(), "1.0.0"));
    // One instance whose steps a person dispatches, and one a manager drives.
    let by_hand = run.project("手工调度", "manual");
    let hand_root = run.begin(&by_hand);
    let managed = run.project("主管调度", "agent-workflow");
    let mark = run.mark();
    let managed_root = run.begin(&managed);
    run.ticks(&managed, 8);
    let manager = run.since(mark, Dispatch::is_orchestrator).remove(0);
    let old_plan = run.view(&by_hand, &hand_root)["runtime"]["plan"].clone();

    run.enable(&pack(successor(shipped()), "1.1.0"));
    let sources = run
        .workspace()
        .domain_packages()
        .unwrap()
        .domain_sources_at(Some(DOMAIN), run.epoch)
        .unwrap();
    let is_new = |reference: &str| sources.iter().any(|r| r.id == reference);

    // New work in the same project takes the new revisions, and adds them beside the old.
    configure(&run, &by_hand, DOMAIN, "manual").unwrap();
    let new_root = run.begin(&by_hand);
    let fresh = run.view(&by_hand, &new_root)["runtime"]["role_agent_bindings"].clone();
    let mut fresh = fresh
        .as_object()
        .unwrap()
        .iter()
        .flat_map(|(role, agent)| [role.as_str(), agent.as_str().unwrap()])
        .filter(|reference| reference.starts_with(DOMAIN))
        .peekable();
    assert!(fresh.peek().is_some() && fresh.all(is_new));

    // Dispatch: the running instance still opens its frozen Agent.
    assert_eq!(run.view(&by_hand, &hand_root)["runtime"]["plan"], old_plan);
    let first = run.dispatch_first(&by_hand, &hand_root);
    let frozen = runs_with(&run, &by_hand, &first);
    let owned: Vec<_> = frozen.iter().filter(|r| r.starts_with(DOMAIN)).collect();
    assert!(owned.len() >= 3, "agent, capability and skills: {frozen:?}");
    assert!(owned.iter().all(|r| !is_new(r)), "{owned:?}");

    // Retry: a failed step opens the same Agent again.
    // Ending without a result is a failure whose outcome is known, once the session
    // has used the turns it gets to complete its reply.
    let mut view = run.view(&by_hand, &hand_root);
    for _ in 0..30 {
        run.end_turn(&by_hand, ports::ProviderTerminal::Completed);
        view = run.view(&by_hand, &hand_root);
        if first_failed(&view) {
            break;
        }
    }
    let failed = view["runtime"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["status"] == "failed")
        .unwrap_or_else(|| {
            panic!(
                "no failed step: {:?}",
                view["runtime"]["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| (&s["step"], &s["status"], &s["reason"]))
                    .collect::<Vec<_>>()
            )
        });
    let mark = run.mark();
    run.person(
        &by_hand,
        "workflow.step.retry",
        &hand_root,
        json!({"execution_id":failed["id"]}),
    );
    run.ticks(&by_hand, 8);
    let mut again = run.since(mark, Dispatch::is_step);
    if again.is_empty() {
        again.push(run.dispatch_first(&by_hand, &hand_root));
    }
    assert_eq!(runs_with(&run, &by_hand, &again[0]), frozen);

    // Controller restart: the manager's successor is the same Agent, and it still drives the plan.
    let manager_of = |run: &Run| {
        let engine = run.workspace().project_engine(Some(&managed)).unwrap();
        let state = engine.store.snapshot().unwrap();
        let row = state
            .governance
            .iter()
            .filter(|r| {
                r.r#type == "workflow_controller" && r.data["root_instance_id"] == *managed_root
            })
            .max_by_key(|r| r.data["epoch"].as_u64())
            .unwrap();
        (row.id.clone(), row.data.clone())
    };
    let (controller, before) = manager_of(&run);
    run.person(
        &managed,
        "orchestration.takeover",
        &controller,
        json!({"epoch":before["epoch"]}),
    );
    run.ticks(&managed, 4);
    let (controller, paused) = manager_of(&run);
    let mark = run.mark();
    run.person(
        &managed,
        "orchestration.resume",
        &controller,
        json!({"epoch":paused["epoch"]}),
    );
    run.ticks(&managed, 8);
    let (_, after) = manager_of(&run);
    assert_eq!(after["status"], "active", "{after}");
    assert_eq!(after["agent_revision_id"], before["agent_revision_id"]);
    assert!(!is_new(after["agent_revision_id"].as_str().unwrap()));
    let successor = run.since(mark, Dispatch::is_orchestrator).remove(0);
    assert_eq!(
        runs_with(&run, &managed, &successor),
        runs_with(&run, &managed, &manager)
    );

    // A restarted Host reads the old plan and the old instance as they were.
    let Run {
        app: old,
        actor,
        dispatched,
        seen,
        epoch,
    } = run;
    drop(old);
    let run = Run {
        app: app(directory.path(), actor),
        actor: Arc::default(),
        dispatched,
        seen,
        epoch,
    };
    let view = run.view(&by_hand, &hand_root);
    assert_eq!(view["runtime"]["plan"], old_plan);
    assert!(!is_new(view["runtime"]["workflow_ref"].as_str().unwrap()));
    let state = run
        .workspace()
        .project_engine(Some(&by_hand))
        .unwrap()
        .store
        .configuration_snapshot()
        .unwrap()
        .state
        .clone();
    for reference in &frozen {
        assert!(state.configuration(reference).is_ok(), "{reference}");
    }
}
