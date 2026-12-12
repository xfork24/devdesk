use devdesk_domain::*;
use serde_json::{Value, json};

fn scenario() -> (WorkflowDefinition, StructuralGrant, Value) {
    fn node(key: &str, dep: &str) -> Value {
        let mut step = json!({"stage":"audit","key":key,"name":key,"task_instructions":"核对资料",
           "executor":{"type":"agent","role_ref":"reader:1"},"outputs":{"report":{"delivery_ref":"text:1"}}});
        if !dep.is_empty() {
            step["dependencies"] = json!([dep]);
            step["inputs"] =
                json!({"record":{"type":"source","source":{"step":dep,"port":"report"}}});
        }
        step
    }
    let mut approve = node("sign", "conclude");
    approve["confirmation"] = json!("human");
    let mut doc: WorkflowDefinition = serde_json::from_value(json!({"schema_version":6,
        "stages":[{"key":"audit","name":"资料检查"}],
        "steps":[node("source",""),node("conclude","source"),approve],
        "outputs":{"report":{"step":"sign","port":"report"}}}))
    .unwrap();
    doc.assign_node_ids("audit:1");
    let grant =
        serde_json::from_value(json!({"editable_steps":["conclude"],"max_added_steps":1})).unwrap();
    let mut target = doc.steps[1].clone();
    target.dependencies = vec!["verify".into()];
    let proposal = json!({"evidence_digest":"frozen","expected_behavior":"核实后才能交付","impact":"摘要前增加核验",
    "change":{"plan_revision_id":"audit:1","reason":"原结论未核实来源","operations":[
       {"type":"upsert_step","step":node("verify","source")},
       {"type":"upsert_step","step":target},
       {"type":"bind_input","node_id":target.node_id,"input":"record",
          "binding":{"type":"source","source":{"step":"verify","port":"report"}}}
    ]}});
    (doc, grant, proposal)
}

fn preview(
    doc: &WorkflowDefinition,
    grant: &StructuralGrant,
    v: Value,
) -> Result<(WorkflowDefinition, Value)> {
    grant.preview(
        doc,
        "audit:1",
        "frozen",
        &serde_json::from_value(v).unwrap(),
    )
}
#[test]
fn t05_split_and_rebind_preserve_human_gate_and_impact() {
    let (doc, grant, proposal) = scenario();
    let (next, impact) = preview(&doc, &grant, proposal.clone()).unwrap();
    assert_eq!(impact["added"], json!(["verify"]));
    assert_eq!(impact["affected"], json!(["conclude", "sign", "verify"]));
    assert_eq!(impact["human_gates"], json!([doc.steps[2].node_id]));
    assert_eq!(impact["document_digest"], configuration_hash(&json!(next)));
    assert_eq!(impact, preview(&doc, &grant, proposal).unwrap().1);
    assert_eq!(next.steps[2], doc.steps[2]);
    assert!(next.ancestors(&next.steps[2]).contains("verify"));
    assert_eq!(next.steps[1].node_id, doc.steps[1].node_id);
}
#[test]
fn t06_structure_cannot_change_review_role_evidence_or_permissions() {
    let (doc, grant, mut p) = scenario();
    let ops = &mut p["change"]["operations"];
    let baseline = ops.clone();
    for op in [
        json!({"type":"remove_step","node_id":doc.steps[2].node_id}),
        json!({"type":"waive","node_id":doc.steps[2].node_id,"requirement":"confirmation"}),
        json!({"type":"set_inputs","inputs":{"source":"new"}}),
        json!({"type":"set_bindings","bindings":{"reader:1":"other:1"}}),
    ] {
        *ops = baseline.clone();
        ops.as_array_mut().unwrap().push(op);
        assert!(preview(&doc,&grant,json!({"evidence_digest":"frozen","expected_behavior":"签署","impact":"核验","change":{"plan_revision_id":"audit:1","reason":"改进","operations":ops}})).is_err());
    }
    *ops = baseline;
    for (path, value) in [
        ("/evidence_digest", json!("replaced")),
        ("/change/plan_revision_id", json!("audit:2")),
        (
            "/change/operations/0/step/dependencies",
            json!(["conclude"]),
        ),
        (
            "/change/operations/0/step/inputs/record",
            json!({"type":"constant","value":"fake"}),
        ),
        (
            "/change/operations/1/step/outputs/report/delivery_ref",
            json!("loose:1"),
        ),
        (
            "/change/operations/1/step/access/writable_paths",
            json!(["./"]),
        ),
        (
            "/change/operations/1/step/executor/role_ref",
            json!("admin:1"),
        ),
        (
            "/change/operations/1/step/allow_completion_override",
            json!(true),
        ),
    ] {
        let mut v = p.clone();
        if path.ends_with("writable_paths") {
            v["change"]["operations"][1]["step"]["access"]["writable_paths"] = value
        } else {
            *v.pointer_mut(path).unwrap() = value
        }
        assert!(preview(&doc, &grant, v).is_err(), "{path}");
    }
}
