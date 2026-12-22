//! The shipped onboarding workflow on a real project store: the plan's own tags
//! and dependencies decide which step waits for which list.
use super::*;
use crate::workspace::Workspace;
use devdesk_core::ConfiguredWorkflowInstance;

const ARCHIVE: &str = "7832540489cc89b60bb4a5f2db7dac0ea7e2e061adca471cc4c4be9ad7d59484";

struct Scene {
    _root: tempfile::TempDir,
    w: Arc<Workspace>,
    engine: Arc<Engine>,
    h: WorkflowHeaderFacts,
    template: StepExecution,
}

fn shipped(tagged: bool) -> Vec<StepDefinition> {
    let text = include_str!(
        "../../../../../plugins/domain-onboarding/catalog/workflow/onboarding-v16.json"
    );
    let workflow: Value = serde_json::from_str(text).unwrap();
    let mut steps: Vec<StepDefinition> =
        serde_json::from_value(workflow["data"]["steps"].clone()).unwrap();
    if !tagged {
        for step in &mut steps {
            step.tags.retain(|t| !t.starts_with(TAG));
        }
    }
    steps
}

fn scene() -> Scene {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let call = |method: &str, body: Value| w.dispatch(method, body).unwrap();
    let project = call(
        "project.create",
        json!({"project_id":null,"command_id":devdesk_core::id(),"target":null,"payload":{"title":"intake"}}),
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let draft = call(
        "workflow.create",
        json!({"command_id":devdesk_core::id(),"payload":{"name":"root","document":{
            "schema_version":6,"stages":[{"key":"work","name":"Work"}],
            "steps":[{"key":"confirm","name":"Confirm","stage":"work","executor":{"type":"control"},
                "confirmation":"human"}]}}}),
    );
    let workflow = call(
        "workflow.publish",
        json!({"command_id":devdesk_core::id(),"target":draft["id"],
            "expected_revision":draft["revision"],"payload":{}}),
    );
    let started = call(
        "workflow.start",
        json!({"project_id":project,"command_id":devdesk_core::id(),"target":project,
            "expected_revision":1,"payload":{"orchestration":{"mode":"manual"},
            "workflow_ref":workflow["id"],"role_agent_bindings":{}}}),
    );
    let engine = w.project_engine(Some(&project)).unwrap();
    let h = WorkflowHeaderFacts::read(&engine, started["id"].as_str().unwrap()).unwrap();
    let template = h.instance.steps[0].clone();
    let mut scene = Scene {
        _root: root,
        w,
        engine,
        h,
        template,
    };
    scene.plan(shipped(true));
    scene
}

impl Scene {
    fn edit(&mut self, change: impl FnOnce(&mut ConfiguredWorkflowInstance)) {
        let mut instance = (*self.h.instance).clone();
        change(&mut instance);
        self.h.instance = Arc::new(instance);
    }

    fn plan(&mut self, steps: Vec<StepDefinition>) {
        let template = self.template.clone();
        self.edit(|instance| {
            instance.steps = steps
                .iter()
                .map(|s| {
                    let mut run = template.clone();
                    run.id = format!("run-{}", s.key);
                    run.step.clone_from(&s.key);
                    run.status = StepExecutionStatus::Queued;
                    run
                })
                .collect();
            instance.plan.document.steps = steps;
        });
    }

    fn finish(&mut self, keys: &[&str]) {
        self.edit(|instance| {
            for step in &mut instance.steps {
                if keys.contains(&step.step.as_str()) {
                    step.status = StepExecutionStatus::Completed;
                }
            }
        });
    }

    fn resources(&self, key: &str) -> WorkflowResources {
        WorkflowResources {
            record: self.h.record.clone(),
            instance: self.h.instance.clone(),
            header: self.h.header.clone(),
            execution: self
                .h
                .instance
                .steps
                .iter()
                .find(|s| s.step == key)
                .unwrap()
                .clone(),
            step: self.h.header.clone(),
            reads: ReadSet::new(vec![]).unwrap(),
        }
    }

    fn held(&self, key: &str) -> Option<Held> {
        held(&self.w, &self.engine, &self.resources(key))
    }
}

const BEFORE_H2: [&str; 8] = [
    "prepare_repository",
    "interview",
    "outline",
    "review",
    "definition",
    "implement",
    "verify_delivery",
    "build",
];

#[test]
fn the_shipped_plan_holds_acceptance_and_handover_and_nothing_else() {
    let mut scene = scene();
    // Unfinished predecessors are a plain dependency, not missing evidence.
    assert!(scene.held("acceptance").is_none());
    assert!(scene.held("handover").is_none());
    scene.finish(&BEFORE_H2);
    scene.finish(&["acceptance", "release", "publish"]);
    scene.edit(|instance| {
        for step in &mut instance.steps {
            if step.step == "acceptance" {
                step.status = StepExecutionStatus::Queued;
            }
        }
    });
    let held = scene.held("acceptance").expect("no sealed build yet");
    assert!(held.reason.starts_with("[E8]"), "{}", held.reason);
    let handover = scene
        .held("handover")
        .expect("publish alone is not a hand-over");
    assert!(handover.reason.starts_with("[E9]"));
    assert!(handover.reason.contains("handover.released") && handover.reason.contains("解除："));
    for other in ["release", "implement", "build"] {
        assert!(scene.held(other).is_none(), "{other}");
    }
}

#[test]
fn a_plan_frozen_without_the_lists_keeps_its_behaviour() {
    let mut scene = scene();
    scene.plan(shipped(false));
    scene.finish(&BEFORE_H2);
    assert!(scene.held("acceptance").is_none());
}

#[test]
fn a_build_that_lost_its_signature_is_sent_back_and_core_is_told_which_hold_this_is() {
    let mut scene = scene();
    scene.finish(&BEFORE_H2);
    let key = format!("build:{}:run-build", scene.h.record.id);
    scene
        .engine
        .store
        .extension_state_put(
            NS,
            &key,
            Some(0),
            &json!({"build_id":key,"requirements":"H1","signature":"trusted",
                "archive":{"sha256":ARCHIVE},"plan":{"kind":"service"}}),
        )
        .unwrap();
    // Nobody signed the definition of this run, so the candidate rests on nothing.
    let resources = scene.resources("acceptance");
    let held = held(&scene.w, &scene.engine, &resources).unwrap();
    assert!(held.reason.contains("acceptance.build"), "{}", held.reason);
    assert_eq!(held.producer.as_deref(), Some("run-build"));
    assert_eq!(
        failed_trial_producer(&scene.w, &scene.engine, &resources).as_deref(),
        Some("run-build")
    );
    let details = step_external_block_details(&scene.w, &scene.engine, &resources).unwrap();
    assert_eq!(details["block"]["kind"], "dispatch_evidence");
    assert_eq!(
        details["block"]["human_required"], true,
        "the archive cannot be trusted either"
    );
    let reason = step_external_block_reason(&scene.w, &scene.engine, &resources).unwrap();
    assert_eq!(reason, held.reason);
}

fn found(gaps: &[&str], changed_at: u64) -> Result<Found> {
    let gaps = gaps
        .iter()
        .filter_map(|id| Gap::stated("acceptance", id, "缺".into()))
        .collect();
    Ok((
        Assessment {
            receipts: vec![],
            gaps,
        },
        changed_at,
        None,
    ))
}

#[test]
fn a_reported_gap_is_not_dispatched_again_until_the_evidence_moves() {
    let mut run = scene().template;
    assert!(decide(&run, Rule::E8, found(&[], 5)).is_none());
    run.status = StepExecutionStatus::Failed;
    run.finished = Some(10);
    run.failure = serde_json::from_value(json!({"code":"needs_manager","message":"缺凭据",
        "effect":"applied","kind":"business","source_ref":"turn"}))
    .unwrap();
    let held = decide(&run, Rule::E8, found(&[], 5)).expect("same evidence");
    assert!(held.reason.contains("没有变化"));
    assert_eq!(held.details()["block"]["human_required"], false);
    // Something new arrived after the report.
    assert!(decide(&run, Rule::E8, found(&[], 11)).is_none());
    // A lost session or a model limit says nothing about the evidence.
    run.failure.as_mut().unwrap().code = "session_lost".into();
    assert!(decide(&run, Rule::E8, found(&[], 5)).is_none());
    // An unreadable record is not an answer either.
    assert!(decide(&run, Rule::E8, Err(err("storage", "读不出"))).is_some());
}

#[test]
fn the_gap_decides_who_has_to_act() {
    let mut scene = scene();
    scene.finish(&BEFORE_H2);
    let build = scene
        .h
        .instance
        .steps
        .iter()
        .find(|s| s.step == "build")
        .unwrap()
        .clone();
    let judge = |gaps: &[&str], trust: Result<()>| {
        let (assessment, _, _) = found(gaps, 0).unwrap();
        attribute(&scene.h, assessment, trust, &build, 0)
    };
    // A missed policy is repaired by the implementing side, never by a new trial.
    assert_eq!(
        judge(&["acceptance.holdout"], Ok(())).2.as_deref(),
        Some("run-implement")
    );
    assert_eq!(
        judge(&["acceptance.page"], Ok(())).2.as_deref(),
        Some("run-build")
    );
    assert_eq!(judge(&[], Ok(())).2, None);
    // A revoked publisher key is found although the build itself was sound.
    let (assessment, _, producer) = judge(&[], Err(err("invalid_params", "签名信任已变化")));
    assert_eq!(assessment.gaps[0].id, TRUSTED);
    assert_eq!(producer, None);
    // The signature this candidate rests on is another one.
    assert!(standing("H1-new", &json!({"requirements":"H1"})).is_err());
    standing("H1", &json!({"requirements":"H1"})).unwrap();
}

#[test]
fn a_review_is_computed_once_per_archive_and_trust_store() {
    let scene = scene();
    let bytes = include_bytes!(
        "../../../../../tests/fixtures/domain-packages/software-development-current.zip"
    );
    let sha = MaterialRef::digest(bytes);
    let loads = std::cell::Cell::new(0);
    let review = || {
        super::super::review_cache::review(&scene.w, &sha, || {
            loads.set(loads.get() + 1);
            Ok(bytes.to_vec())
        })
        .unwrap()
    };
    let first = review();
    assert_eq!(review(), first);
    assert_eq!(loads.get(), 1);
    // Bytes of another archive never enter under this digest.
    assert!(
        super::super::review_cache::review(&scene.w, &"0".repeat(64), || Ok(bytes.to_vec()))
            .is_err()
    );
    // A changed trust store asks for a new review.
    std::fs::write(
        std::path::Path::new(&scene.w.global.root()).join("domain-release-trust.json"),
        r#"{"domains":{}}"#,
    )
    .unwrap();
    review();
    assert_eq!(loads.get(), 2);
}
