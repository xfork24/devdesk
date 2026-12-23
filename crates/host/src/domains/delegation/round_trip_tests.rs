//! One delegation that states no deadline, from the open ticket to its sign-off, between two
//! real project stores with a real workflow on each side. Every stage has its own validity
//! check, so a stage that takes a missing deadline for an expired one stops the chain here.
use super::reuse_tests::{project, start, status, workflow};
use super::*;
use crate::workspace::RequestOrigin;

const ID: &str = "e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5";
const ENTRY: &str = "demo.work";

/// The receiving side's work: one step that finishes by itself.
fn finishing_workflow(w: &Workspace) -> Value {
    let draft = w
        .dispatch(
            "workflow.create",
            json!({"command_id":devdesk_core::id(),"payload":{"name":"Work","document":{
                "schema_version":6,"stages":[{"key":"work","name":"Work"}],
                "steps":[{"key":"done","name":"Done","stage":"work","executor":{"type":"control"}}]}}}),
        )
        .unwrap();
    w.dispatch(
        "workflow.publish",
        json!({"command_id":devdesk_core::id(),"target":draft["id"],
            "expected_revision":draft["revision"],"payload":{}}),
    )
    .unwrap()
}

#[test]
fn a_delegation_without_a_deadline_goes_from_the_offer_to_its_sign_off() {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let (source, target) = (project(&w, "source"), project(&w, "target"));
    let asking = start(&w, &source, &workflow(&w));
    let asking_id = asking["id"].as_str().unwrap();
    let runtime = status(&w, &source, &asking)["runtime"].clone();
    let step = &runtime["steps"][0];
    let sender = w.project_engine(Some(&source)).unwrap();
    let receiver = w.project_engine(Some(&target)).unwrap();
    let put = |engine: &Engine, key: String, value: Value| {
        engine
            .store
            .extension_state_put(ledger::NAMESPACE, &key, Some(0), &value)
            .unwrap();
    };
    let sent = || ledger::item(&sender, &format!("out:{ID}")).unwrap();
    let received = || ledger::item(&receiver, &format!("in:{ID}")).unwrap();
    let drive = |expected: &str| {
        advance(&w, &sender, ID).unwrap();
        assert_eq!(sent().value["status"], expected, "{}", sent().value);
    };

    put(
        &receiver,
        format!("entry:{ENTRY}"),
        json!({"name":ENTRY,"type_ref":"demo.item:1","workflow_ref":"demo.flow:1",
            "sources":[source],"automatic":false,"result_ports":[],"trust":"internal"}),
    );
    let request = json!({"destination":target,"entry":ENTRY,"request_key":"demo","revision":1,
        "data":{},"deadline":null,"budget":null,"target_host":null});
    put(
        &sender,
        format!("out:{ID}"),
        json!({"id":ID,"source_host":"local","target_host":"local","source":source,"root":asking_id,
            "member":asking_id,"execution":step["id"],"node":step["node_id"],
            "plan_revision":runtime["active_plan_revision_id"],"owner":runtime["owner_id"],
            "parent":null,"chain":[source],"remaining":1,"deadline":null,
            "digest":configuration_hash(&request),"request":request,"status":"offered",
            "created_at":now(),"events":[{"status":"offered","at":now()}]}),
    );
    put(
        &sender,
        format!("root:{asking_id}"),
        json!({"pending":[ID],"remaining":1,
            "latest_by_key":{"demo":{"id":ID,"revision":1,"entry":ENTRY}}}),
    );
    put(&sender, format!("job:{ID}"), json!(ID));

    // Received, then admitted by the receiving side's operator.
    drive("received");
    let admitted = dispatch(
        &w,
        "workflow.delegation.accept",
        &json!({"project_id":target,"delegation_id":ID,"expected_revision":received().revision,
            "command_id":devdesk_core::id(),"reason":"take it on"}),
        RequestOrigin::Fixture,
    )
    .unwrap();
    assert_eq!(admitted["value"]["status"], "ready");

    // Starting the receiver's own configured work is covered elsewhere; its running root is here.
    let work = start_rust(&w, &target, &finishing_workflow(&w));
    ledger::update(
        &receiver,
        &received(),
        "running",
        json!({"target_root":work["id"]}),
    )
    .unwrap();
    drive("running");
    for _ in 0..20 {
        w.tick_fixture(|| false).unwrap();
        if status(&w, &target, &work)["runtime"]["status"] == "completed" {
            break;
        }
    }
    drive("reported");

    // The asking root signs it off and no longer waits; the receiver learns of it.
    assert!(ledger::require_settled(&sender, asking_id).is_err());
    let reported = sent();
    let signed = dispatch(
        &w,
        "workflow.delegation.review",
        &json!({"project_id":source,"expected_revision":reported.revision,"delegation_id":ID,
            "report_digest":reported.value["report_digest"]}),
        RequestOrigin::Fixture,
    )
    .unwrap();
    assert_eq!(signed["status"], "accepted");
    ledger::require_settled(&sender, asking_id).unwrap();
    drive("accepted");
    assert_eq!(received().value["status"], "accepted");
    assert!(sent().value["deadline"].is_null());
}

fn start_rust(w: &Workspace, project: &str, workflow: &Value) -> Value {
    w.dispatch(
        "workflow.start",
        json!({"project_id":project,"command_id":devdesk_core::id(),"target":project,
            "expected_revision":1,"payload":{"orchestration":{"mode":"rust"},
            "workflow_ref":workflow["id"],"role_agent_bindings":{}}}),
    )
    .unwrap()
}
