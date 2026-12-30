//! The shipped onboarding workflow on a real project store: the plan's own tags
//! and dependencies decide which step waits for which list.
use super::scene::Scene;
use super::*;

const ARCHIVE: &str = "7832540489cc89b60bb4a5f2db7dac0ea7e2e061adca471cc4c4be9ad7d59484";

fn shipped(tagged: bool) -> Vec<StepDefinition> {
    let workflow = crate::domains::release::shipped::onboarding();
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
    let mut scene = scene::open();
    scene.plan(shipped(true));
    scene
}

fn hold(scene: &Scene, key: &str) -> Option<Held> {
    held(&scene.w, &scene.engine, &scene.resources(key))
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
    assert!(hold(&scene, "acceptance").is_none());
    assert!(hold(&scene, "handover").is_none());
    scene.finish(&BEFORE_H2);
    scene.finish(&["acceptance", "release", "publish"]);
    scene.edit(|instance| {
        for step in &mut instance.steps {
            if step.step == "acceptance" {
                step.status = StepExecutionStatus::Queued;
            }
        }
    });
    let held = hold(&scene, "acceptance").expect("no sealed build yet");
    assert!(held.reason.starts_with("[E8]"), "{}", held.reason);
    let handover = hold(&scene, "handover").expect("publish alone is not a hand-over");
    assert!(handover.reason.starts_with("[E9]"));
    assert!(handover.reason.contains("handover.released") && handover.reason.contains("解除："));
    for other in ["release", "implement", "build"] {
        assert!(hold(&scene, other).is_none(), "{other}");
    }
}

#[test]
fn a_plan_frozen_without_the_lists_keeps_its_behaviour() {
    let mut scene = scene();
    scene.plan(shipped(false));
    scene.finish(&BEFORE_H2);
    assert!(hold(&scene, "acceptance").is_none());
}

/// A sealed build whose definition nobody signed in this run.
fn unsigned_build(scene: &scene::Scene) {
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
}

#[test]
fn a_build_that_lost_its_signature_is_sent_back_and_core_is_told_which_hold_this_is() {
    let mut scene = scene();
    scene.finish(&BEFORE_H2);
    unsigned_build(&scene);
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

#[test]
fn missing_build_evidence_lets_the_manager_repeat_the_build() {
    let mut scene = scene();
    scene.finish(&BEFORE_H2);
    unsigned_build(&scene);
    // The examiner reported what it could not find, or its session ended before it could.
    for code in ["needs_manager", "provider_rejected"] {
        scene.edit(|instance| {
            let step = instance
                .steps
                .iter_mut()
                .find(|s| s.step == "acceptance")
                .unwrap();
            step.status = StepExecutionStatus::Failed;
            step.finished = Some(10);
            step.failure = serde_json::from_value(json!({"code":code,"message":"缺凭据",
                "effect":"applied","kind":"business","source_ref":"turn"}))
            .unwrap();
        });
        let resources = scene.resources("acceptance");
        assert_eq!(
            failed_trial_producer(&scene.w, &scene.engine, &resources).as_deref(),
            Some("run-build"),
            "{code}: the platform step is repeated and the delivery stays"
        );
    }
}

/// A sealed build of a package another domain delivered over the signed H1.
fn delegated_build() -> Scene {
    use devdesk_core::workflow_delegation as ledger;
    let mut scene = scene();
    // The review of the definition has its own tests.
    let mut steps = shipped(true);
    for step in &mut steps {
        step.tags.retain(|tag| tag != "decision-audit:findings");
    }
    scene.plan(steps);
    scene.finish(&BEFORE_H2);
    let definition = json!({"complete":true,"open":[]});
    let signed = scene.deliver("definition", &definition);
    scene.record(
        "H1",
        "workflow_confirmation",
        "run-definition",
        &json!({"actor":{"kind":"human"},"input_digest":scene.template.input_digest,
            "outputs":{"result":signed},"at":3}),
    );
    scene.record(
        "workflow-inputs:run-implement",
        "workflow_input_manifest",
        "run-implement",
        &json!({"execution_id":"run-implement","targets":[{"origin_ref":signed,
            "value_digest":configuration_hash(&definition),
            "binding":{"type":"source","source":{"step":"definition","port":"result","pointer":""}}}]}),
    );
    let (root, id) = (
        scene.h.record.id.clone(),
        configuration_hash(&json!("ticket")),
    );
    let report = json!({"package":{"request_revision":1}});
    let store = &scene.engine.store;
    let entry = json!({"id":id,"entry":super::super::super::handoff::SERVICE_ENTRY});
    for (key, value) in [
        (
            format!("root:{root}"),
            json!({"latest_by_key":{"build":entry}}),
        ),
        (
            format!("out:{id}"),
            json!({"id":id,"root":root,"execution":"run-implement","request":{"revision":1},
                "report_digest":configuration_hash(&report),"report":report}),
        ),
    ] {
        store
            .extension_state_put(ledger::NAMESPACE, &key, Some(0), &value)
            .unwrap();
    }
    let key = format!("build:{root}:run-build");
    let candidate = json!({"build_id":key,"requirements":"H1","signature":"trusted",
        "archive":{"sha256":ARCHIVE},"plan":{"kind":"service"},
        "implementation":{"route":"delegated","delegation_id":id}});
    store
        .extension_state_put(NS, &key, Some(0), &candidate)
        .unwrap();
    scene
}

/// The failure of the examiner fails the whole workflow. That state says
/// nothing about the build, so it must not take away the evidence the retry of
/// this very step needs.
#[test]
fn a_failed_or_paused_workflow_keeps_the_build_its_examiner_judges() {
    let mut scene = delegated_build();
    let build = |scene: &Scene| {
        hold(scene, "acceptance")
            .into_iter()
            .flat_map(|held| held.gaps)
            .find(|gap| gap.id == "acceptance.build")
            .map(|gap| gap.detail)
    };
    // The scene has no trial record, so the examiner's evidence stops there.
    let running = build(&scene);
    scene.edit(|instance| {
        instance.status = StepExecutionStatus::Failed;
        for step in &mut instance.steps {
            if step.step == "acceptance" {
                step.status = StepExecutionStatus::Failed;
            }
        }
    });
    assert_eq!(build(&scene), running, "after a technical failure");
    scene.edit(|instance| instance.paused = true);
    assert_eq!(build(&scene), running, "while a person holds it");
    scene.edit(|instance| instance.cancel_requested = true);
    assert_ne!(
        build(&scene),
        running,
        "a cancelled workflow has no use for it"
    );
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

#[cfg(feature = "builtin-engineering")]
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
