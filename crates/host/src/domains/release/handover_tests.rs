//! The end of the shipped onboarding plan on a real project store: a signed H2,
//! a published release and its first order.
use super::super::dispatch::scene::{self, Scene};
use super::*;

const ROW: &str = "a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0";

fn digest(c: &str) -> String {
    c.repeat(64)
}

/// A plan frozen before the hand-over answered open items.
fn frozen() -> Vec<StepDefinition> {
    let mut steps = current();
    for step in &mut steps {
        step.tags.retain(|tag| tag != "release-handover:open-items");
    }
    steps
}

/// The plan of today: its hand-over answers the open items.
fn current() -> Vec<StepDefinition> {
    let workflow = crate::domains::release::shipped::onboarding();
    serde_json::from_value(workflow["data"]["steps"].clone()).unwrap()
}

fn answered(equal: bool) -> Value {
    json!([{"role":"requester","action":"confirm","equal_to_signed":equal}])
}

/// H2 is signed over `opinions`; the release then reached `state` with a first
/// order that gave `answers`.
fn released(steps: Vec<StepDefinition>, opinions: Value, state: &str, answers: Value) -> Scene {
    let mut scene = scene::open();
    scene.plan(steps);
    let root = scene.h.record.id.clone();
    let build = format!("build:{root}:run-build");
    let candidate = json!({"build_id":build,"requirements":"H1","signature":"trusted",
        "domain":"demo","title":"Demo","baseline":fingerprint(&scene.w, "demo", "Demo").unwrap(),
        "archive":{"sha256":digest("b")},"sample":{"sha256":digest("c")},
        "evidence":{"receipts":[],"open":[{"id":"B1","text":"一行一条记录"},{"id":"B2","text":"由申请人确认"}]},
        "plan":{"kind":"service","service":"demo.read","version":1,
            "first":{"input":{"day":"1"},"expected":{"count":1}}}});
    let state_put = |key: &str, value: &Value| {
        let store = &scene.engine.store;
        store.extension_state_put(NS, key, Some(0), value).unwrap();
    };
    state_put(&build, &candidate);
    state_put(
        &format!("job:{ROW}"),
        &json!({"root":root,"release_id":ROW,"state":state,
        "candidate":candidate,"project":"pilot","epoch":1,"approvals":["H1","H2","H3"],
        "installed_digest":digest("b"),"discovery":{"digest":digest("b"),"at":19},
        "first":{"root":"r","entity":"r","request_id":"r","service":"demo.read","version":1,
            "digest":digest("b"),"sha256":digest("d"),"result_sha256":digest("d"),"downloads":[],
            "received_at":16,"verified_at":18,"answers":answers}}),
    );
    let built = scene.deliver("build", &candidate);
    let report = json!({"passed":true,"build_id":build,"archive_sha256":digest("b"),
        "sample_sha256":digest("c"),"checks":["逐项核对"],"opinions":opinions});
    let accepted = scene.deliver("acceptance", &report);
    scene.record(
        "H2",
        "workflow_confirmation",
        "run-acceptance",
        &json!({"actor":{"kind":"human"},"input_digest":scene.template.input_digest,
            "outputs":{"result":accepted},"at":7}),
    );
    scene.record(
        "workflow-inputs:run-acceptance",
        "workflow_input_manifest",
        "run-acceptance",
        &json!({"execution_id":"run-acceptance","targets":[{"origin_ref":built,
            "value_digest":configuration_hash(&candidate),
            "binding":{"type":"source","source":{"step":"build","port":"result","pointer":""}}}]}),
    );
    scene.deliver("publish", &json!({"release_id":ROW}));
    scene
}

fn all_seen() -> Value {
    json!([{"id":"B1","verdict":"passed","evidence":"用例 1"},{"id":"B2","verdict":"passed","evidence":"用例 2"}])
}

fn one_left() -> Value {
    json!([{"id":"B1","verdict":"passed","evidence":"用例 1"},
        {"id":"B2","verdict":"not_reviewed","evidence":"缺正式申请人的确认记录",
            "defer":{"reason":"条款写明由申请人确认","first_order_check":"核对申请人的确认时间"}}])
}

fn report(resolved: Option<Value>) -> Value {
    let mut out = json!({"summary":"已核对","passed":true,"checks":["一致"],"release_id":ROW,
        "execution_id":"r","sha256":digest("d")});
    if let Some(rows) = resolved {
        out["resolved"] = rows;
    }
    out
}

fn status(scene: &Scene) -> Value {
    controller_status(&scene.engine, &scene.h).unwrap().unwrap()
}

fn platform(scene: &Scene) -> Option<Value> {
    verdict(&scene.engine, &scene.resources("handover")).unwrap()
}

fn delivered(scene: &Scene, value: &Value) -> Result<()> {
    check_report(&scene.engine, &scene.resources("handover"), value)
}

#[test]
fn an_item_left_open_at_h2_blocks_the_hand_over_until_it_is_answered() {
    let mut scene = released(current(), one_left(), "handed_over", answered(true));
    let view = status(&scene);
    assert_eq!(
        view["acceptance"]["accepted_open"],
        json!([{"id":"B2","text":"由申请人确认","evidence":"缺正式申请人的确认记录",
            "first_order_check":"核对申请人的确认时间","checked_by":"handover"}])
    );
    assert!(platform(&scene).is_none(), "someone has to answer B2");
    let answer = |id: &str| json!({"id":id,"conclusion":"已由申请人确认","evidence":"首单回执"});
    let refused = delivered(&scene, &report(Some(json!([])))).unwrap_err();
    assert!(refused.message.starts_with("[E12]") && refused.message.contains("B2"));
    for wrong in [
        None,
        Some(json!([answer("B1"), answer("B2")])),
        Some(json!([answer("B2"), answer("B2")])),
        Some(json!([{"id":"B2","conclusion":"已确认","evidence":" "}])),
    ] {
        assert!(delivered(&scene, &report(wrong)).is_err());
    }
    let good = report(Some(json!([answer("B2")])));
    delivered(&scene, &good).unwrap();

    // The same comparison closes the workflow.
    scene.deliver("handover", &report(Some(json!([]))));
    assert!(reviewed(&scene.engine, &scene.h, &view).is_err());
    let mut scene = released(current(), one_left(), "handed_over", answered(true));
    scene.deliver("handover", &good);
    reviewed(&scene.engine, &scene.h, &view).unwrap();
}

#[test]
fn a_first_order_with_other_answers_is_not_handed_over() {
    let mut scene = released(current(), all_seen(), REVIEW, answered(false));
    let first = json!({"answers":answered(false)});
    assert_eq!(after_discovery(&scene.h, &first), REVIEW);
    let equal = json!({"answers":answered(true)});
    assert_eq!(after_discovery(&scene.h, &equal), "handed_over");

    let view = status(&scene);
    assert_eq!(
        view["first"]["differences"],
        json!([{"id":"first_answer:1","role":"requester","action":"confirm","given":true}])
    );
    assert!(view["guidance"].as_str().unwrap().contains("还没有交接"));
    assert_eq!(view["awaiting_update"], true);
    let closing = lifecycle::completion(&scene.engine, &scene.h).unwrap_err();
    assert!(closing.message.contains("待核对"), "{}", closing.message);
    // The step may start, and only an agent can say the answer was right.
    let (found, ..) = dispatch::handover(&scene.engine, &scene.h).unwrap();
    assert!(found.gaps.is_empty(), "{:?}", found.gaps.len());
    assert!(platform(&scene).is_none());
    assert!(!settled(&scene.engine, &scene.h).unwrap());
    let rows =
        json!([{"id":"first_answer:1","conclusion":"业务上正确","evidence":"结果与签署一致"}]);
    scene.deliver("handover", &report(Some(rows)));
    assert!(settled(&scene.engine, &scene.h).unwrap());
}

#[test]
fn a_first_order_without_open_items_needs_no_agent() {
    let scene = released(current(), all_seen(), "handed_over", answered(true));
    let given = platform(&scene).expect("nothing is left to judge");
    let result = &given["outputs"]["result"];
    assert_eq!(result["resolved"], json!([]));
    assert_eq!(result["execution_id"], "r");
    assert_eq!(result["checks"].as_array().unwrap().len(), 4, "{result}");
    delivered(&scene, result).unwrap();
    let mut closed = released(current(), all_seen(), "handed_over", answered(true));
    closed.deliver("handover", result);
    reviewed(&closed.engine, &closed.h, &status(&closed)).unwrap();

    // Before the evidence is there the platform says nothing either.
    let early = released(current(), all_seen(), "awaiting_discovery", answered(true));
    assert!(platform(&early).is_none());
    // Another step of the plan is never answered by the platform.
    let other = verdict(&scene.engine, &scene.resources("review")).unwrap();
    assert!(other.is_none());
}

#[test]
fn a_plan_frozen_before_the_open_items_closes_as_it_did() {
    let mut scene = released(frozen(), one_left(), "handed_over", answered(false));
    let first = json!({"answers":answered(false)});
    assert_eq!(after_discovery(&scene.h, &first), "handed_over");
    assert!(platform(&scene).is_none(), "its agent reviews as before");
    assert!(!answering(&scene.resources("handover")));
    scene.deliver("handover", &report(None));
    reviewed(&scene.engine, &scene.h, &status(&scene)).unwrap();
}

#[test]
fn the_rollout_step_receives_the_h2_signature_and_the_live_baseline() {
    let scene = released(current(), one_left(), "approved", answered(true));
    let steps = &scene.h.instance.plan.document.steps;
    let release = steps.iter().find(|s| s.key == "release").unwrap();
    let told = |scene: &Scene| {
        opinion::step_facts(&scene.w, &scene.engine, &scene.h, release)
            .unwrap()
            .expect("the step that writes the rollout plan is told")
    };
    let facts = told(&scene);
    assert_eq!(facts["acceptance"]["decision_id"], "H2");
    assert_eq!(facts["acceptance"]["decided_by"], "human");
    assert_eq!(
        facts["acceptance"]["accepted_open"],
        status(&released(
            current(),
            one_left(),
            "handed_over",
            answered(true)
        ))["acceptance"]["accepted_open"],
        "one list for both steps"
    );
    let verdict = |facts: &Value, id: &str| {
        let rows = facts["checks"].as_array().unwrap();
        rows.iter().find(|r| r["id"] == id).unwrap()["verdict"].clone()
    };
    for id in [
        "release.acceptance",
        "release.baseline",
        "release.trust",
        "release.in_flight",
    ] {
        assert_eq!(verdict(&facts, id), "passed", "{id}: {facts}");
    }
    assert_eq!(facts["blocking"], json!([]));

    // Read live: a withdrawn signature shows at once.
    scene
        .engine
        .store
        .extension_state_put(NS, "withdraw:H2", Some(0), &json!({"reason":"撤回"}))
        .unwrap();
    assert_eq!(verdict(&told(&scene), "release.acceptance"), "failed");
}

#[test]
fn only_advice_of_the_implementing_side_may_stay_open() {
    let candidate = json!({"evidence":{"open":[{"id":"B1","text":"一行一条记录"},{"id":"D1","text":"研发产品意见待关注：补回归"}]}});
    let report = json!({"opinions":[
        {"id":"B1","verdict":"not_reviewed","evidence":"没有样本"},
        {"id":"D1","verdict":"not_reviewed","evidence":"没有回归回执"}]});
    let items = unreviewed(&current(), &candidate, &report);
    assert!(items[0]["closing"].is_null(), "{items:?}");
    assert_eq!(items[1]["closing"], ADVICE);
}

/// The rework of field-2: the reviewer of the hand-over lacked evidence, the
/// developer was asked again, and every new delegation was refused because the
/// signed base was no longer the running package.
#[test]
fn what_led_to_a_live_release_is_not_sent_back() {
    let why = |state: &str, step: &str| {
        let scene = released(current(), all_seen(), state, answered(true));
        rework_block_reason(&scene.engine, &scene.resources(step)).unwrap()
    };
    for state in ["awaiting_first", "handed_over", handover::REVIEW] {
        for step in ["build", "acceptance"] {
            let reason = why(state, step).expect("the package already runs");
            assert!(
                reason.contains("已经上线") && reason.contains("修改申请"),
                "{reason}"
            );
        }
        // The review itself may be repeated with more evidence.
        assert_eq!(why(state, "handover"), None);
    }
    // A release taken back leaves the base as it was signed.
    assert_eq!(why("rolled_back", "build"), None);
}
