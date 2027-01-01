//! Every change that can let a workflow go on wakes the scheduler by itself. The one-second
//! fallback is lifted here, so a change that only it would find never arrives.
use super::*;
use crate::active_frontend_performance::{command, seed_feature_entity, start_feature_workflow};
use devdesk_core::{Command, concurrency::ResourceKey, workflow_delegation};
use std::time::{Duration, Instant};

struct Scene {
    w: Arc<Workspace>,
    project: String,
    // Last, so that the Host is gone before its directory.
    dir: tempfile::TempDir,
}

fn open(dir: &Path) -> Arc<Workspace> {
    let w = Workspace::open_with_adapters(dir, crate::test_runtime::adapters()).unwrap();
    w.wake_only_by_commits();
    w
}

fn control(key: &str, after: &[&str]) -> Value {
    json!({"key":key,"name":key,"stage":"work","dependencies":after,"executor":{"type":"control"}})
}

fn gate(key: &str, after: &[&str]) -> Value {
    let mut step = control(key, after);
    step["confirmation"] = json!("human");
    step
}

impl Scene {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let w = open(dir.path());
        let project = w
            .dispatch(
                "project.create",
                json!({"command_id":devdesk_core::id(),"payload":{"title":"Waking"}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        crate::test_runtime::bind_default_permissions(&w.project_engine(Some(&project)).unwrap());
        Self { w, project, dir }
    }
    fn engine(&self) -> Arc<Engine> {
        self.w.project_engine(Some(&self.project)).unwrap()
    }
    fn workflow(&self, steps: Value) -> String {
        let engine = self.engine();
        let document = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":steps,
            "inputs":{"feature":{"delivery_ref":"fixture-delivery-object:1","required":false}}});
        let draft = json!({"name":"Waking","document":document});
        let draft = command(&engine, "workflow.create", None, draft);
        let published = command(&engine, "workflow.publish", draft["id"].as_str(), json!({}));
        published["id"].as_str().unwrap().to_owned()
    }
    fn start(&self, steps: Value) -> String {
        let [root] = self.start_all(steps);
        root
    }
    /// Independent roots, each for work of its own.
    fn start_all<const N: usize>(&self, steps: Value) -> [String; N] {
        let (engine, workflow) = (self.engine(), self.workflow(steps));
        let project = Some(self.project.as_str());
        let defaults = engine.configuration_defaults(project).unwrap();
        command(
            &engine,
            "project.configuration.update",
            project,
            json!({"workflow_ref":workflow,"role_agent_bindings":defaults["role_agent_bindings"],
                "orchestration":{"mode":"manual"}}),
        );
        std::array::from_fn(|n| {
            let title = format!("Work {n}");
            let work = seed_feature_entity(&engine, &self.project, "waking", &title, None);
            let root = start_feature_workflow(&engine, work["id"].as_str().unwrap(), "waking");
            let root = root["id"].as_str().unwrap().to_owned();
            self.command(
                "workflow.driver.select",
                &root,
                json!({"mode":"rust","expected_driver_epoch":0}),
            );
            root
        })
    }
    fn row(&self, root: &str) -> Value {
        self.engine()
            .store
            .read_resources(&[ResourceKey::new("governance", root)])
            .unwrap()
            .remove(0)
            .value
            .unwrap()
    }
    fn step(&self, root: &str, key: &str) -> Value {
        self.row(root)["data"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|step| step["step"] == key)
            .cloned()
            .unwrap_or_default()
    }
    fn is(&self, root: &str, key: &str, status: &str) -> bool {
        self.step(root, key)["status"] == status
    }
    fn ended(&self, root: &str, status: &str) -> bool {
        self.row(root)["data"]["status"] == status
    }
    /// An operator's command. The scheduler has to hear of it at once.
    fn command(&self, method: &str, root: &str, mut payload: Value) -> Value {
        let row = self.row(root);
        payload["plan_revision_id"] = row["data"]["active_plan_revision_id"].clone();
        payload["control_version"] = row["data"]["control_version"].clone();
        payload["reason"] = json!("the operator decided");
        self.signalled();
        let result = self
            .engine()
            .execute(
                method,
                Command {
                    command_id: devdesk_core::id(),
                    target: Some(root.into()),
                    expected_revision: row["revision"].as_u64(),
                    payload,
                },
            )
            .unwrap();
        assert!(self.signalled(), "{method} is silent");
        result
    }
    /// Whether the scheduler was called since this was asked last.
    fn signalled(&self) -> bool {
        let notify = self.w.scheduler_notify();
        let waiting = std::pin::pin!(notify.notified());
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        waiting.poll(&mut context).is_ready()
    }
    fn confirm(&self, root: &str, key: &str) {
        let step = self.step(root, key);
        self.command(
            "workflow.step.confirm",
            root,
            json!({"step":key,"execution_id":step["id"],"input_digest":step["input_digest"],
                "outputs":step["outputs"]}),
        );
    }
    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !done() {
            assert!(
                Instant::now() < deadline,
                "nothing woke the scheduler: {what}; {}",
                self.standing()
            );
            self.w.tick_fixture(|| false).unwrap();
        }
    }
    fn standing(&self) -> Value {
        let state = self.engine().store.snapshot().unwrap();
        let runs = state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_instance");
        runs.map(|r| {
            let steps = r.data["steps"].as_array().unwrap().iter();
            json!({"run":r.id,"status":r.data["status"],"steps":steps
                .map(|s| json!([s["step"], s["status"], s["failure"]]))
                .collect::<Vec<_>>()})
        })
        .collect()
    }
    /// Ticks until the scheduler has judged everything that is committed.
    fn settle(&self) {
        let engine = self.engine();
        let mut quiet = 0;
        while quiet < 4 {
            let before = engine.store.work_generation();
            self.w.tick_fixture(|| false).unwrap();
            quiet = if engine.store.work_generation() == before {
                quiet + 1
            } else {
                0
            };
        }
    }
    /// How often each step was dispatched and accepted, over every root.
    fn assert_each_step_ran_once(&self) {
        let mut seen = BTreeMap::<(String, String), u32>::new();
        for row in self.engine().store.snapshot().unwrap().governance.iter() {
            if row.r#type == "workflow_decision"
                && let Some(execution) = row.data["execution_id"].as_str()
            {
                *seen
                    .entry((execution.into(), row.name.clone()))
                    .or_default() += 1;
            }
        }
        assert!(!seen.is_empty());
        for (decision, count) in seen {
            assert_eq!(count, 1, "{decision:?}");
        }
    }
}

#[test]
fn a_finished_step_and_an_approval_wake_their_workflow_and_no_step_runs_twice() {
    let scene = Scene::new();
    let steps = json!([
        control("first", &[]),
        gate("gate", &["first"]),
        control("last", &["gate"])
    ]);
    let roots: [String; 3] = scene.start_all(steps);
    // Wherever the last pass stopped, the next one is given every root.
    for _ in 0..4 {
        let engine = scene.engine();
        let drivers = engine.pending_runtime_records("workflow_driver", "rust");
        assert_eq!(drivers.unwrap().len(), roots.len());
    }
    for root in &roots {
        scene.until("the step after a finished one", || {
            scene.is(root, "gate", "waiting_confirmation")
        });
    }
    scene.settle();
    for root in &roots {
        scene.confirm(root, "gate");
        scene.until("the step after an approval", || {
            scene.ended(root, "completed")
        });
    }
    scene.assert_each_step_ran_once();
}

#[test]
fn a_pause_holds_a_workflow_and_resuming_or_cancelling_wakes_it() {
    let scene = Scene::new();
    let steps = json!([gate("gate", &[]), control("last", &["gate"])]);
    let [kept, dropped] = scene.start_all(steps);
    for root in [&kept, &dropped] {
        scene.until("the gate", || {
            scene.is(root, "gate", "waiting_confirmation")
        });
    }
    scene.confirm(&kept, "gate");
    scene.command("workflow.pause", &kept, json!({}));
    scene.settle();
    assert!(scene.is(&kept, "last", "queued"), "paused");
    scene.command("workflow.cancel", &dropped, json!({}));
    scene.until("a cancelled root", || scene.ended(&dropped, "cancelled"));
    scene.settle();
    assert!(scene.is(&kept, "last", "queued"), "still paused");
    scene.command("workflow.resume", &kept, json!({}));
    scene.until("a resumed root", || scene.ended(&kept, "completed"));
}

#[test]
fn a_plan_change_wakes_the_workflow_it_changes() {
    let scene = Scene::new();
    let root = scene.start(json!([gate("gate", &[]), control("last", &["gate"])]));
    scene.until("the gate", || {
        scene.is(&root, "gate", "waiting_confirmation")
    });
    scene.settle();
    let plan = scene.row(&root)["data"]["active_plan_revision_id"].clone();
    let changes = json!({"plan_revision_id":plan,"reason":"one more check","operations":[
        {"type":"upsert_step","step":control("added", &[])}]});
    let preview = scene
        .engine()
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            4,
        )
        .unwrap();
    scene.command(
        "workflow.change.apply",
        &root,
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    );
    scene.until("the added step", || scene.is(&root, "added", "completed"));
    assert!(scene.is(&root, "gate", "waiting_confirmation"));
    scene.confirm(&root, "gate");
    scene.until("the end", || scene.ended(&root, "completed"));
}

#[test]
fn a_finished_child_workflow_wakes_its_parent() {
    let scene = Scene::new();
    let child = scene.workflow(json!([control("one", &[]), control("two", &["one"])]));
    let root = scene.start(json!([
        {"key":"call","name":"Call","stage":"work","executor":{"type":"workflow","workflow_ref":child}},
        control("last", &["call"])
    ]));
    scene.until("the parent", || scene.ended(&root, "completed"));
    scene.assert_each_step_ran_once();
}

/// The ledger of a delegation is written past the commits of the workflow.
#[test]
fn a_settled_delegation_wakes_the_step_that_waits_for_it() {
    let scene = Scene::new();
    let mut waiting = control("signed", &["gate"]);
    waiting["tags"] = json!(["delegation-accepted"]);
    let root = scene.start(json!([gate("gate", &[]), waiting]));
    scene.until("the gate", || {
        scene.is(&root, "gate", "waiting_confirmation")
    });
    let engine = scene.engine();
    let ledger = |expected: u64, pending: Value| {
        engine
            .store
            .extension_state_put(
                workflow_delegation::NAMESPACE,
                &format!("root:{root}"),
                Some(expected),
                &json!({"pending":pending,"remaining":1,"latest_by_key":{}}),
            )
            .unwrap()
            .revision
    };
    let open = ledger(0, json!(["delegation"]));
    scene.confirm(&root, "gate");
    scene.settle();
    assert!(scene.is(&root, "signed", "queued"), "not signed off yet");
    scene.signalled();
    ledger(open, json!([]));
    assert!(scene.signalled(), "the ledger is silent");
    scene.until("the signed step", || scene.ended(&root, "completed"));
}

#[test]
fn the_first_read_after_a_restart_goes_on_with_what_was_decided_before_it() {
    let scene = Scene::new();
    let steps = json!([gate("gate", &[]), control("last", &["gate"])]);
    let [root, waiting] = scene.start_all(steps);
    for root in [&root, &waiting] {
        scene.until("the gate", || {
            scene.is(root, "gate", "waiting_confirmation")
        });
    }
    scene.settle();
    scene.confirm(&root, "gate");
    let Scene { w, project, dir } = scene;
    w.stop_owned_runtime().unwrap();
    drop(w);
    let scene = Scene {
        w: open(dir.path()),
        project,
        dir,
    };
    scene.engine();
    scene.until("the restarted Host", || scene.ended(&root, "completed"));
    // What ended, and is moved to the history, leaves the other roots awake.
    scene.engine().store.maintain_terminal_history().unwrap();
    scene.settle();
    scene.confirm(&waiting, "gate");
    scene.until("the root that waited", || {
        scene.ended(&waiting, "completed")
    });
    scene.assert_each_step_ran_once();
}
