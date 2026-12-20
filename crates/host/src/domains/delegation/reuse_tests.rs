//! A finished delegation is reused by a new root through the real ledger, real workflow roots
//! of a real project store and the operator's own review RPC. The remote head and the receiver
//! are the Host's external evidence; they are scripted here and checked on their own elsewhere
//! (`handoff::reuse`, `tests/published_head.rs`). What this holds fixed is the kernel contract:
//! what is written, in which transaction, and what a replay or a second root may not do.
use super::*;
use crate::workspace::RequestOrigin;
use devdesk_core::PlatformToolRequest;

const OLD: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const COMMIT: &str = "2c748e9a2c748e9a2c748e9a2c748e9a2c748e9a";
const KEY: &str = "pile-daily-report";
const ENTRY: &str = "sdk.domain-package.v2";

fn workspace() -> (tempfile::TempDir, Arc<Workspace>) {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    (root, w)
}

fn project(w: &Workspace, title: &str) -> String {
    w.dispatch(
        "project.create",
        json!({"project_id":null,"command_id":devdesk_core::id(),"target":null,"payload":{"title":title}}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn workflow(w: &Workspace) -> Value {
    let draft = w.dispatch("workflow.create", json!({"command_id":devdesk_core::id(),"payload":{
        "name":"Reuse root","document":{"schema_version":6,"stages":[{"key":"work","name":"Work"}],
        "steps":[{"key":"confirm","name":"Confirm","stage":"work","executor":{"type":"control"},"confirmation":"human"}]}}})).unwrap();
    w.dispatch(
        "workflow.publish",
        json!({"command_id":devdesk_core::id(),"target":draft["id"],
        "expected_revision":draft["revision"],"payload":{}}),
    )
    .unwrap()
}

fn start(w: &Workspace, project: &str, workflow: &Value) -> Value {
    w.dispatch(
        "workflow.start",
        json!({"project_id":project,"command_id":devdesk_core::id(),
        "target":project,"expected_revision":1,"payload":{"orchestration":{"mode":"manual"},
        "workflow_ref":workflow["id"],"role_agent_bindings":{}}}),
    )
    .unwrap()
}

fn status(w: &Workspace, project: &str, root: &Value) -> Value {
    w.dispatch(
        "query.workflow_instance",
        json!({"project_id":project,"id":root["id"],"view":"status"}),
    )
    .unwrap()
}

fn basis(confirmation: &str) -> Value {
    json!({"confirmation_id":confirmation,"output_id":format!("out-{confirmation}"),"digest":"d".repeat(64),
        "authorization_digest":"e".repeat(64),
        "contract":{"service":"pile.report","business_id":"daily","baseline_commit":"0".repeat(40),
            "facts":[confirmation]},
        "public_blueprint":{"domain":KEY,"revision":1,"items":[]}})
}

/// What the software side's report carried when it was signed off in the first root.
fn finished_delivery(project: &str, old_root: &str) -> (Value, Value) {
    let report = json!({"status":"completed","root":"child-root",
        "outputs":{"result":{"execution_id":"e","output_id":"o","input_digest":"i"}},
        "package":{"commit":COMMIT,"archive_sha256":"c".repeat(64),"archive":{"sha256":"c".repeat(64)},
            "request_revision":2}});
    let ticket = json!({"id":OLD,"source":project,"root":old_root,"status":"accepted","execution":"x",
        "request":{"destination":"engineering","entry":ENTRY,"request_key":KEY,"revision":2,"data":{"materials":[]}},
        "report_digest":configuration_hash(&report),"report":report,"target_root":"child-root",
        "source_basis":basis("old"),"deadline":now() + 86_400_000,"events":[{"status":"accepted","at":0}]});
    let index = json!({"pending":[],"remaining":63,
        "latest_by_key":{KEY:{"id":OLD,"revision":2,"entry":ENTRY}}});
    (ticket, index)
}

fn request(project: &str, w: &Workspace, root: &Value, digest: &str) -> PlatformToolRequest {
    let run = status(w, project, root);
    PlatformToolRequest {
        definition_ref: None,
        execution_id: run["runtime"]["steps"][0]["id"].as_str().unwrap().into(),
        instance_id: root["id"].as_str().unwrap().into(),
        owner_id: run["runtime"]["owner_id"].as_str().unwrap().into(),
        project_id: project.into(),
        definition: serde_json::from_value(json!({"qualified_name":"workflow.delegation.offer",
            "implementation":"platform","input_schema":{"type":"object"},"output_schema":{"type":"object"},
            "capabilities":[]}))
        .unwrap(),
        arguments: json!({"destination":"engineering","entry":ENTRY,"request_key":KEY,"revision":2,
            "data":{"materials":[],"reuse_of":{"delegation_id":OLD,"report_digest":digest}}}),
        runtime: None,
        permissions: None,
        caller: None,
    }
}

/// The first root ends cancelled, as an operator would end a root whose own plan was defective.
fn cancel(w: &Arc<Workspace>, project: &str, root: &Value) {
    let runtime = status(w, project, root)["runtime"].clone();
    w.dispatch(
        "workflow.cancel",
        json!({"project_id":project,"command_id":devdesk_core::id(),"target":root["id"],
            "expected_revision":root["revision"],"payload":{
            "plan_revision_id":runtime["active_plan_revision_id"],
            "control_version":runtime["control_version"],"reason":"plan defect"}}),
    )
    .unwrap();
    for _ in 0..20 {
        w.tick_fixture(|| false).unwrap();
        if status(w, project, root)["runtime"]["status"] == "cancelled" {
            return;
        }
    }
    panic!("the cancelled root never settled");
}

struct Scene {
    _root: tempfile::TempDir,
    w: Arc<Workspace>,
    project: String,
    engine: Arc<Engine>,
    workflow: Value,
}

/// A project whose first root ended cancelled after its delegation was signed off.
fn scene() -> Scene {
    let (root, w) = workspace();
    let project = project(&w, "source");
    let workflow = workflow(&w);
    let old = start(&w, &project, &workflow);
    let engine = w.project_engine(Some(&project)).unwrap();
    let (ticket, index) = finished_delivery(&project, old["id"].as_str().unwrap());
    for (key, value) in [
        (format!("out:{OLD}"), ticket),
        (format!("root:{}", old["id"].as_str().unwrap()), index),
    ] {
        engine
            .store
            .extension_state_put(ledger::NAMESPACE, &key, Some(0), &value)
            .unwrap();
    }
    cancel(&w, &project, &old);
    Scene {
        _root: root,
        w,
        project,
        engine,
        workflow,
    }
}

fn digest(scene: &Scene) -> String {
    ledger::item(&scene.engine, &format!("out:{OLD}"))
        .unwrap()
        .value["report_digest"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn reuse(
    scene: &Scene,
    request: &PlatformToolRequest,
    basis: Value,
    checked: &std::cell::Cell<u32>,
) -> Result<Value> {
    ledger::reuse_offer_from_idle_step(
        &scene.engine,
        request,
        |_| {
            Ok(Some(ledger::OfferBasis {
                value: basis.clone(),
                guards: vec![],
            }))
        },
        |old, _| {
            checked.set(checked.get() + 1);
            Ok(json!({"commit":old["report"]["package"]["commit"],
                "archive_sha256":old["report"]["package"]["archive_sha256"],
                "published":{"contains":true,"relation":"identical"}}))
        },
    )
}

#[test]
fn a_new_root_takes_over_a_finished_delivery_and_signs_it_off_itself() {
    let scene = scene();
    let digest = digest(&scene);
    let new = start(&scene.w, &scene.project, &scene.workflow);
    let new_id = new["id"].as_str().unwrap();
    let request = request(&scene.project, &scene.w, &new, &digest);
    let before = ledger::item(&scene.engine, &format!("out:{OLD}")).unwrap();
    let checked = std::cell::Cell::new(0);

    let receipt = reuse(&scene, &request, basis("new"), &checked).unwrap();
    let id = receipt["delegation_id"].as_str().unwrap().to_owned();
    assert_eq!(receipt["status"], "reported");
    assert_eq!(receipt["reused_from"], OLD);
    assert_eq!(checked.get(), 1);

    // The new ticket is the old report under the new root's own signature.
    let ticket = ledger::item(&scene.engine, &format!("out:{id}"))
        .unwrap()
        .value;
    assert_eq!(ticket["status"], "reported");
    assert_eq!(ticket["root"], new_id);
    assert_eq!(ticket["report_digest"], before.value["report_digest"]);
    assert_eq!(ticket["source_basis"]["confirmation_id"], "new");
    assert_eq!(ticket["reuse"]["original_basis"]["confirmation_id"], "old");
    assert_eq!(ticket["reuse"]["evidence"]["published"]["contains"], true);
    let index = ledger::item(&scene.engine, &format!("root:{new_id}"))
        .unwrap()
        .value;
    assert_eq!(index["pending"], json!([id]));
    assert_eq!(index["latest_by_key"][KEY]["id"], id.as_str());

    // The old ticket only gained a claim; what it signed is untouched.
    let after = ledger::item(&scene.engine, &format!("out:{OLD}")).unwrap();
    assert_eq!(after.value["reuse_claim"]["root"], new_id);
    assert_eq!(after.revision, before.revision + 1);
    for field in [
        "request",
        "report",
        "report_digest",
        "source_basis",
        "status",
    ] {
        assert_eq!(after.value[field], before.value[field], "{field}");
    }

    // The operator signs it off through the ordinary review RPC; completion no longer waits.
    let row = ledger::item(&scene.engine, &format!("out:{id}")).unwrap();
    let signed = dispatch(
        &scene.w,
        "workflow.delegation.review",
        &json!({"project_id":scene.project,"expected_revision":row.revision,"delegation_id":id,
            "report_digest":digest}),
        RequestOrigin::Fixture,
    )
    .unwrap();
    assert_eq!(signed["status"], "accepted");
    ledger::require_settled(&scene.engine, new_id).unwrap();

    // A reused ticket has no receiver; the outbox only clears its job.
    advance(&scene.w, &scene.engine, &id).unwrap();
    assert!(
        ledger::get(&scene.engine, &format!("job:{id}"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn replaying_the_same_reuse_has_no_second_effect_and_never_asks_the_remote_again() {
    let scene = scene();
    let digest = digest(&scene);
    let new = start(&scene.w, &scene.project, &scene.workflow);
    let request = request(&scene.project, &scene.w, &new, &digest);
    let checked = std::cell::Cell::new(0);
    let first = reuse(&scene, &request, basis("new"), &checked).unwrap();
    let revisions = |scene: &Scene| {
        [
            format!("out:{OLD}"),
            format!("out:{}", first["delegation_id"].as_str().unwrap()),
            format!("root:{}", new["id"].as_str().unwrap()),
        ]
        .map(|key| ledger::item(&scene.engine, &key).unwrap().revision)
    };
    let committed = revisions(&scene);
    // Same call again, even with a verifier that would now refuse: the receipt is replayed.
    let again = ledger::reuse_offer_from_idle_step(
        &scene.engine,
        &request,
        |_| panic!("a replay never re-authorizes"),
        |_, _| panic!("a replay never re-verifies"),
    )
    .unwrap();
    assert_eq!(again, first);
    assert_eq!(revisions(&scene), committed);
}

#[test]
fn a_refused_reuse_leaves_the_ledger_exactly_as_it_was() {
    let scene = scene();
    let digest = digest(&scene);
    let new = start(&scene.w, &scene.project, &scene.workflow);
    let good = request(&scene.project, &scene.w, &new, &digest);
    let before = ledger::list(&scene.engine, "").unwrap();
    let checked = std::cell::Cell::new(0);

    let mut other_contract = basis("new");
    other_contract["contract"]["service"] = json!("another.service");
    let mut wrong_digest = good.clone();
    wrong_digest.arguments["data"]["reuse_of"]["report_digest"] = json!("f".repeat(64));
    let mut other_key = good.clone();
    other_key.arguments["request_key"] = json!("another-business");
    let mut plain = good.clone();
    plain.arguments["data"] = json!({"materials":[]});

    for (request, basis, needle) in [
        (&good, other_contract, "已签的契约"),
        (&wrong_digest, basis("new"), "回报摘要"),
        (&other_key, basis("new"), "不是同一项业务"),
    ] {
        let error = reuse(&scene, request, basis, &checked).unwrap_err();
        assert_eq!(error.code, "reuse_refused");
        assert!(error.message.contains(needle), "{}", error.message);
    }
    // The platform's remote check disagreeing refuses just as well.
    let error = ledger::reuse_offer_from_idle_step(
        &scene.engine,
        &good,
        |_| {
            Ok(Some(ledger::OfferBasis {
                value: basis("new"),
                guards: vec![],
            }))
        },
        |old, _| {
            Ok(json!({"commit":old["report"]["package"]["commit"],
            "archive_sha256":old["report"]["package"]["archive_sha256"],
            "published":{"contains":false,"relation":"diverged"}}))
        },
    )
    .unwrap_err();
    assert!(
        error.message.contains("远端主干上找不到"),
        "{}",
        error.message
    );
    // A plain offer cannot smuggle a reuse in, and a malformed reuse is not a plain offer.
    assert!(ledger::offer(&scene.engine, &good, |_| Ok(None)).is_err());
    assert_eq!(ledger::list(&scene.engine, "").unwrap(), before);
    // A request without reuse_of is not a reuse.
    assert!(
        ledger::reuse_offer_from_idle_step(
            &scene.engine,
            &plain,
            |_| Ok(None),
            |_, _| Ok(json!({}))
        )
        .is_err()
    );
}

#[test]
fn a_second_root_may_take_the_delivery_only_after_the_first_taker_has_ended() {
    let scene = scene();
    let digest = digest(&scene);
    let first = start(&scene.w, &scene.project, &scene.workflow);
    let checked = std::cell::Cell::new(0);
    reuse(
        &scene,
        &request(&scene.project, &scene.w, &first, &digest),
        basis("new"),
        &checked,
    )
    .unwrap();
    cancel(&scene.w, &scene.project, &first);

    let second = start(&scene.w, &scene.project, &scene.workflow);
    let receipt = reuse(
        &scene,
        &request(&scene.project, &scene.w, &second, &digest),
        basis("second"),
        &checked,
    )
    .unwrap();
    assert_eq!(receipt["status"], "reported");
    let old = ledger::item(&scene.engine, &format!("out:{OLD}"))
        .unwrap()
        .value;
    assert_eq!(old["reuse_claim"]["root"], second["id"]);
    assert_eq!(old["reuse_history"][0]["root"], first["id"]);
}
