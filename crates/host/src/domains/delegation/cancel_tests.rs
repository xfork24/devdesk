//! A cancelled delegation settles even when the receiving project has already
//! removed its record and the work it started (an operator purge). Before, the
//! sending side stayed in "cancelling" for ever because it required the
//! receiver's record.
use super::*;

const ID: &str = "c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1";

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

fn cancelling(id: &str, source: &str, destination: &str, target_root: Value) -> Value {
    json!({"id":id,"source":source,"root":"source-root","status":"cancelling","execution":"x",
        "request":{"destination":destination,"entry":"sdk.domain-package.v2","request_key":"demo","revision":1,"data":{}},
        "target_root":target_root,"target_owner":"receiver-owner","operator":"operator",
        "deadline":now() + 86_400_000,"events":[{"status":"cancelling","at":0}]})
}

fn scene(target_root: Value) -> (tempfile::TempDir, Arc<Workspace>, Arc<Engine>, String) {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let source = project(&w, "onboarding");
    let destination = project(&w, "engineering");
    // advance() guards tickets process-wide, including concurrent fixtures.
    let id = configuration_hash(&source);
    let engine = w.project_engine(Some(&source)).unwrap();
    engine
        .store
        .extension_state_put(
            ledger::NAMESPACE,
            &format!("out:{id}"),
            Some(0),
            &cancelling(&id, &source, &destination, target_root),
        )
        .unwrap();
    (root, w, engine, id)
}

#[test]
fn a_cancellation_settles_once_the_receiver_removed_its_record_and_its_work() {
    let (_root, w, engine, id) = scene(json!("a-root-the-receiver-purged"));
    advance(&w, &engine, &id).unwrap();
    let out = ledger::item(&engine, &format!("out:{id}")).unwrap();
    assert_eq!(out.value["status"], "cancelled");
    assert_eq!(out.value["delivery"], "receiver_removed");
}

#[test]
fn a_cancellation_of_work_that_was_never_started_settles_too() {
    let (_root, w, engine, id) = scene(Value::Null);
    advance(&w, &engine, &id).unwrap();
    let out = ledger::item(&engine, &format!("out:{id}")).unwrap();
    assert_eq!(out.value["status"], "cancelled");
}

/// A service that stops its delegation because a step keeps failing passes the
/// concrete reason on, so the delegating side can act on it; it is not reported
/// as a withdrawal from upstream.
#[test]
fn a_service_stop_carries_the_concrete_reason_to_the_delegating_side() {
    let (_root, w, engine, id) = scene(json!("a-root-the-receiver-purged"));
    let row = ledger::item(&engine, &format!("out:{id}")).unwrap();
    ledger::update(&engine, &row, "running", json!({})).unwrap();
    super::service::service_stop(
        &w,
        &engine,
        "source-root",
        &id,
        Some("签署依据或授权已失效"),
    )
    .unwrap();
    let out = ledger::item(&engine, &format!("out:{id}")).unwrap();
    assert!(
        out.value["reason"]
            .as_str()
            .unwrap()
            .contains("签署依据或授权已失效"),
        "{}",
        out.value["reason"]
    );
    assert!(!out.value["reason"].as_str().unwrap().contains("上游已撤销"));
}

#[test]
fn the_issuing_workflow_withdraws_only_its_own_stuck_ticket_once() {
    let ticket =
        |status: &str| json!({"id":ID,"source":"onboarding","root":"source-root","status":status});
    let allowed = |t: &Value, root: &str| withdraw_allowed(t, root, "onboarding", "exec-1");
    for status in ["offered", "received", "blocked", "waiting_input"] {
        assert!(allowed(&ticket(status), "source-root").unwrap(), "{status}");
    }
    for status in ["running", "reported", "accepted", "failed"] {
        assert!(allowed(&ticket(status), "source-root").is_err(), "{status}");
    }
    assert!(allowed(&ticket("blocked"), "another-root").is_err());
    assert!(withdraw_allowed(&ticket("blocked"), "source-root", "elsewhere", "exec-1").is_err());
    // The same call again sees its own withdrawal and changes nothing.
    let mut withdrawn = ticket("cancelling");
    withdrawn["withdrawn_by"] = json!({"execution_id":"exec-1"});
    assert!(!allowed(&withdrawn, "source-root").unwrap());
    assert!(withdraw_allowed(&withdrawn, "source-root", "onboarding", "exec-2").is_err());
}
