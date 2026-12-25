//! A request to sign one execution ends with that execution. Rework, a plan
//! change or cancellation must not leave an approval that nobody can answer.
use super::*;

fn decision_status(e: &Engine, request: &Value) -> Value {
    e.store
        .snapshot()
        .unwrap()
        .configuration(request["id"].as_str().unwrap())
        .unwrap()
        .data["status"]
        .clone()
}

fn waiting_gate(directory: &std::path::Path) -> (Engine, String, Value) {
    let e = engine(directory);
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    let root = start(&e, doc);
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    assert!(
        !e.store
            .workflow_management_summary(&root, 0)
            .unwrap()
            .has_history
    );
    let request = pending_business_gate(&e, &root);
    assert_eq!(decision_status(&e, &request), "pending");
    (e, root, request)
}

#[test]
fn rework_withdraws_the_unanswered_request_of_the_replaced_execution() {
    let directory = tempfile::tempdir().unwrap();
    let (e, root, request) = waiting_gate(directory.path());
    let original = runtime(&e, &root)["runtime"]["steps"][0]["id"].clone();
    cmd(
        &e,
        "workflow.step.rework",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    assert_ne!(runtime(&e, &root)["runtime"]["steps"][0]["id"], original);
    // The replaced result is worth a look, and it goes by the step's name.
    assert!(
        e.store
            .workflow_management_summary(&root, 0)
            .unwrap()
            .has_history
    );
    let history = e
        .query(
            "query.workflow_instance",
            &json!({"id":root,"view":"history"}),
            100,
        )
        .unwrap()["history"]
        .clone();
    let replaced = history
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["data"]["id"] == original)
        .unwrap();
    assert_eq!(
        replaced["data"]["step_name"],
        document()["steps"][0]["name"]
    );
    let state = e.store.snapshot().unwrap();
    let withdrawn = state
        .configuration(request["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(withdrawn.data["status"], "withdrawn");
    assert_eq!(withdrawn.data["resolution"]["execution_id"], original);
    assert!(withdrawn.data["decision_ref"].is_null());
    assert!(
        cmd(
            &e,
            "workflow.decision.resolve",
            request["id"].as_str(),
            json!({"approved":true,"reason":"已撤回的请求不能再签署"})
        )
        .is_err()
    );
}

#[test]
fn a_plan_change_withdraws_the_unanswered_request_of_the_replaced_execution() {
    let directory = tempfile::tempdir().unwrap();
    let (e, root, request) = waiting_gate(directory.path());
    let before = runtime(&e, &root);
    let mut step = before["runtime"]["plan"]["document"]["steps"][0].clone();
    step["executor"]["prompt"] = json!("按新要求重新整理");
    step["name"] = json!("重新整理");
    let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],
        "reason":"当前步骤的要求已经改变","operations":[{"type":"upsert_step","step":step}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            4,
        )
        .unwrap();
    cmd(
        &e,
        "workflow.change.apply",
        Some(&root),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    assert_eq!(decision_status(&e, &request), "withdrawn");
}

#[test]
fn cancellation_withdraws_the_unanswered_request() {
    let directory = tempfile::tempdir().unwrap();
    let (e, root, request) = waiting_gate(directory.path());
    cmd(&e, "workflow.cancel", Some(&root), json!({})).unwrap();
    for _ in 0..5 {
        e.evaluate_workflows().unwrap();
    }
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "cancelled");
    assert_eq!(decision_status(&e, &request), "withdrawn");
}
