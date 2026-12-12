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
#[test]
fn mandatory_edges_and_approval_survive_refinement() {
    let mut graph = compose(proposal()).unwrap();
    graph.steps[0].confirmation = ConfirmationPolicy::Human;
    let p = json!({"reason":"按目标细化","nodes":[
        {"key":"draft","dependencies":[],"task":"识别矛盾"},
        {"key":"report","dependencies":["draft"]}
    ]});
    let refine = |v: Value| {
        serde_json::from_value::<AgentPlanProposal>(v)
            .unwrap()
            .refine(graph.clone())
    };
    let actual = refine(p.clone()).unwrap();
    assert_eq!(actual.steps[0].confirmation, ConfirmationPolicy::Human);
    assert!(
        actual.steps[0]
            .task_instructions
            .as_ref()
            .unwrap()
            .ends_with("识别矛盾")
    );
    for (path, value) in [
        ("/nodes", json!([p["nodes"][1]])),
        ("/nodes/0/task", Value::Null),
        ("/nodes/0/key", json!("other")),
        ("/nodes/1/dependencies", json!([])),
        ("/nodes/0/dependencies", json!(["report"])),
    ] {
        let mut altered = p.clone();
        *altered.pointer_mut(path).unwrap() = value;
        assert!(refine(altered).is_err(), "{path}");
    }
}
