use devdesk_domain::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
fn proposal() -> Value {
    json!({"reason":"先整理资料再形成结论","nodes":[
        {"key":"draft","dependencies":[],"role_ref":"author:1","task":"整理资料"},
        {"key":"report","dependencies":["draft"],"role_ref":"author:1","task":"总结"}
    ],"result":"report"})
}
fn compose(value: Value) -> Result<WorkflowDefinition> {
    serde_json::from_value::<AgentPlanProposal>(value)
        .unwrap()
        .compose(
            "planner:1",
            &BTreeMap::from([("author:1".into(), "writer:1".into())]),
            "text:1",
        )
}
#[test]
fn goal_graph_is_closed_and_bounded() {
    let graph = compose(proposal()).unwrap();
    assert_eq!(graph.outputs["result"].step, "report");
    assert!(
        matches!(&graph.steps[1].inputs["draft"],InputBinding::Source{source} if source.port=="result")
    );
    for (path, value) in [
        ("/nodes/0/dependencies", json!(["report"])),
        ("/nodes/1/dependencies", json!([])),
        ("/nodes/1/dependencies", json!(["missing"])),
        ("/nodes/1/role_ref", json!("external:2")),
        ("/nodes/0/task", Value::Null),
        ("/nodes/0/key", json!("report")),
        ("/result", json!("draft")),
        ("/nodes", json!(vec![proposal()["nodes"][0].clone(); 9])),
    ] {
        let mut p = proposal();
        *p.pointer_mut(path).unwrap() = value;
        assert!(compose(p).is_err(), "{path}");
    }
    for field in [
        "tool_refs",
        "confirmation",
        "access",
        "condition",
        "budget",
        "executor",
    ] {
        let mut p = proposal();
        p["nodes"][0][field] = json!({});
        assert!(serde_json::from_value::<AgentPlanProposal>(p).is_err());
    }
}
