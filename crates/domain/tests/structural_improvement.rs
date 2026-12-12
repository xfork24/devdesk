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
fn split_steps_preserve_the_template_prerequisites_even_through_an_intermediate() {
    let (mut doc, grant, mut proposal) = scenario();
    let mut review = doc.steps[0].clone();
    review.key = "review".into();
    review.node_id.clear();
    review.confirmation = ConfirmationPolicy::Human;
    let mut intake = doc.steps[0].clone();
    intake.key = "intake".into();
    intake.node_id.clear();
    intake.dependencies = vec![review.key.clone()];
    doc.steps[1].dependencies.push(review.key.clone());
    doc.steps.extend([review, intake]);
    doc.assign_node_ids("audit:1");
    let ops = &mut proposal["change"]["operations"];
    ops[1]["step"]["dependencies"] = json!(["verify", "review"]);
    let revision = |v: &Value| {
        let change = serde_json::from_value(v["change"].clone()).unwrap();
        StructuralGrant::runtime_revision(&doc, "audit:1", &change, 1)
    };
    // The final delivery still waits for review. Its split must wait too.
    assert!(revision(&proposal).is_err());
    assert!(preview(&doc, &grant, proposal.clone()).is_err());
    proposal["change"]["operations"][0]["step"]["dependencies"] = json!(["source", "intake"]);
    assert_eq!(revision(&proposal).unwrap()["added"], json!(["verify"]));
    let (next, _) = preview(&doc, &grant, proposal).unwrap();
    let split = next.steps.iter().find(|s| s.key == "verify").unwrap();
    assert!(next.ancestors(split).contains("review"));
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

#[test]
fn a_second_legitimate_delegation_with_different_inputs_preserves_the_first_split() {
    let (mut doc, mut grant, proposal) = scenario();
    let mut other = doc.steps[0].clone();
    other.key = "additional".into();
    other.node_id.clear();
    doc.steps.push(other);
    doc.assign_node_ids("audit:1");
    let expected = preview(&doc, &grant, proposal.clone()).unwrap();
    grant.editable_steps.insert("additional".into());
    grant.validate(&doc).unwrap();
    let result = preview(&doc, &grant, proposal).unwrap();
    assert_eq!(result, expected);
}

#[test]
fn a_delegated_reader_can_be_substituted_by_an_existing_role() {
    let (mut doc, mut grant, mut proposal) = scenario();
    doc.steps[0].executor = StepExecutor::Agent {
        role_ref: Some("source_reader:1".into()),
    };
    grant.alternative_roles.insert(
        "conclude".into(),
        ["source_reader:1".to_owned()].into_iter().collect(),
    );
    let mut next = doc.steps[1].clone();
    next.executor = doc.steps[0].executor.clone();
    proposal["change"]["operations"] = json!([{"type":"upsert_step","step":next}]);
    let result = preview(&doc, &grant, proposal).unwrap();
    assert_eq!(result.0.steps[1], next);
    assert_eq!(result.1["affected"], json!(["conclude", "sign"]));
}
#[test]
fn inserted_review_may_advance_recovery_and_preserve_the_limit() {
    let (mut doc, grant, mut proposal) = scenario();
    let policy =
        json!({"entry_step":"conclude","allowed_targets":["producer_step"],"max_reworks":2});
    doc.rework_policies.insert(
        "retry".into(),
        serde_json::from_value(policy.clone()).unwrap(),
    );
    let mut next = policy;
    next["entry_step"] = json!("verify");
    proposal["change"]["operations"].as_array_mut().unwrap().push(json!({"type":"set_review_policies","rework_policies":{"retry":next},"review_policies":{}}));
    let result = preview(&doc, &grant, proposal).unwrap();
    assert_eq!(json!(result.0.rework_policies["retry"]), next);
}
#[test]
fn optional_parallel_reader_can_be_removed() {
    let (mut doc, mut grant, mut proposal) = scenario();
    let mut optional = doc.steps[0].clone();
    optional.key = "optional".into();
    optional.node_id.clear();
    doc.steps.push(optional);
    doc.assign_node_ids("audit:1");
    grant.editable_steps.insert("optional".into());
    grant.optional_steps.insert("optional".into());
    proposal["change"]["operations"] =
        json!([{"type":"remove_step","node_id":doc.steps[3].node_id}]);
    let result = preview(&doc, &grant, proposal).unwrap();
    assert_eq!(result.0.steps.len(), 3);
    assert_eq!(result.1["removed"], json!(["optional"]));
}
