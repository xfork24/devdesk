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
fn a_running_plan_may_gain_as_many_steps_as_its_evidence_calls_for() {
    let (doc, _, proposal) = scenario();
    let mut change = proposal["change"].clone();
    let operations = change["operations"].as_array_mut().unwrap();
    let first = operations[0].clone();
    for number in 0..12 {
        let key = format!("verify_{number}");
        let mut added = first.clone();
        added["step"]["key"] = json!(key);
        added["step"]["name"] = json!(key);
        let conclude = &mut operations.iter_mut().rev().nth(1).unwrap()["step"];
        conclude["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!(key));
        operations.insert(0, added);
    }
    let change = serde_json::from_value(change).unwrap();
    let summary = StructuralGrant::runtime_revision(&doc, "audit:1", &change).unwrap();
    assert_eq!(summary["added"].as_array().unwrap().len(), 13);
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
        StructuralGrant::runtime_revision(&doc, "audit:1", &change)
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

/// The shape of the onboarding root's blocked step: a tool call that joins a delegation.
fn joined_tool() -> (WorkflowDefinition, Value) {
    let mut doc: WorkflowDefinition = serde_json::from_value(json!({"schema_version":6,
        "stages":[{"key":"build","name":"构建"}],
        "inputs":{"request":{"delivery_ref":"request:1"}},
        "steps":[
          {"stage":"build","key":"define","name":"define","task_instructions":"定义","executor":{"type":"agent","role_ref":"analyst:1"},
           "outputs":{"result":{"delivery_ref":"text:1"}}},
          {"stage":"build","key":"implement","name":"implement","task_instructions":"实现","dependencies":["define"],
           "executor":{"type":"agent","role_ref":"engineer:1"},"outputs":{"result":{"delivery_ref":"text:1"}}},
          {"stage":"build","key":"prepare","name":"prepare","dependencies":["implement"],
           "tags":["delegation-join"],
           "executor":{"type":"tool","tool_ref":"package.prepare:2","arguments":{
             "definition":{"type":"source","source":{"step":"define","port":"result"}},
             "implementation":{"type":"source","source":{"step":"implement","port":"result"}}}},
           "outputs":{"result":{"delivery_ref":"text:1"}}},
          {"stage":"build","key":"accept","name":"accept","task_instructions":"验收","dependencies":["prepare"],
           "executor":{"type":"agent","role_ref":"tester:1"},"confirmation":"human",
           "inputs":{"candidate":{"type":"source","source":{"step":"prepare","port":"result"}}},
           "outputs":{"result":{"delivery_ref":"text:1"}}}],
        "outputs":{"result":{"step":"accept","port":"result"}}}))
    .unwrap();
    doc.assign_node_ids("build:1");
    let prepare = serde_json::to_value(&doc.steps[2]).unwrap();
    (doc, prepare)
}

fn amend(doc: &WorkflowDefinition, step: Value) -> Result<Value> {
    let change: WorkflowChangeSet = serde_json::from_value(json!({"plan_revision_id":"build:1",
        "reason":"补充缺失的必填参数","operations":[{"type":"upsert_step","step":step}]}))
    .unwrap();
    StructuralGrant::runtime_revision(doc, "build:1", &change)
}

fn with_argument(prepare: &Value, name: &str, binding: Value) -> Value {
    let mut step = prepare.clone();
    step["executor"]["arguments"][name] = binding;
    step
}

#[test]
fn a_blocked_tool_step_may_take_one_more_reference_to_the_workflow_input() {
    let (doc, prepare) = joined_tool();
    let step = with_argument(
        &prepare,
        "title",
        json!({"type":"source","source":{"step":"$input","port":"request","pointer":"/title"}}),
    );
    let summary = amend(&doc, step).unwrap();
    assert_eq!(summary["changed"], json!(["prepare"]));
    // The invalidation reaches exactly the amended step and what consumes it.
    assert_eq!(summary["affected"], json!(["accept", "prepare"]));
    assert_eq!(summary["human_gates"], json!([doc.steps[3].node_id]));
}

#[test]
fn a_tool_step_may_also_reference_an_upstream_delivery_it_can_already_reach() {
    let (doc, prepare) = joined_tool();
    let step = with_argument(
        &prepare,
        "review",
        json!({"type":"source","source":{"step":"define","port":"result","pointer":"/title"}}),
    );
    amend(&doc, step).unwrap();
}

#[test]
fn a_tool_amendment_never_changes_identity_existing_references_or_reach() {
    let (doc, prepare) = joined_tool();
    let input = json!({"type":"source","source":{"step":"$input","port":"request"}});
    let mut cases: Vec<(&str, Value)> = vec![];
    // Identity and contract of the call.
    let mut retarget = prepare.clone();
    retarget["executor"]["tool_ref"] = json!("package.release:1");
    cases.push(("another tool", retarget));
    let mut remap = with_argument(&prepare, "title", input.clone());
    remap["executor"]["output_mapping"] = json!({"x":"y"});
    cases.push(("output mapping", remap));
    let mut retag = with_argument(&prepare, "title", input.clone());
    retag["tags"] = json!([]);
    cases.push(("dropped join tag", retag));
    let mut renode = with_argument(&prepare, "title", input.clone());
    renode["node_id"] = json!("forged");
    cases.push(("node identity", renode));
    let mut gated = with_argument(&prepare, "title", input.clone());
    gated["confirmation"] = json!("automatic");
    gated["completion"] = json!({"op":"exists","source":{"step":"define","port":"result"}});
    cases.push(("completion rule", gated));
    let mut access = with_argument(&prepare, "title", input.clone());
    access["access"] = json!({"writable_paths":["src"]});
    cases.push(("access", access));
    // The references themselves.
    let mut rebound = prepare.clone();
    rebound["executor"]["arguments"]["definition"] =
        json!({"type":"source","source":{"step":"$input","port":"request"}});
    cases.push(("rebinding an existing argument", rebound));
    let mut dropped = prepare.clone();
    dropped["executor"]["arguments"]
        .as_object_mut()
        .unwrap()
        .remove("implementation");
    cases.push(("removing an argument", dropped));
    cases.push((
        "a constant",
        with_argument(&prepare, "title", json!({"type":"constant","value":"x"})),
    ));
    cases.push((
        "a material",
        with_argument(
            &prepare,
            "title",
            json!({"type":"material","material_ref":"m"}),
        ),
    ));
    cases.push((
        "an undeclared input",
        with_argument(
            &prepare,
            "title",
            json!({"type":"source","source":{"step":"$input","port":"secret"}}),
        ),
    ));
    cases.push((
        "a downstream step",
        with_argument(
            &prepare,
            "title",
            json!({"type":"source","source":{"step":"accept","port":"result"}}),
        ),
    ));
    cases.push((
        "an unknown step",
        with_argument(
            &prepare,
            "title",
            json!({"type":"source","source":{"step":"ghost","port":"result"}}),
        ),
    ));
    for (name, step) in cases {
        assert!(amend(&doc, step).is_err(), "{name}");
    }
}

#[test]
fn a_tool_step_that_carries_a_human_decision_or_extra_rights_is_not_amendable() {
    let (mut doc, prepare) = joined_tool();
    let input = json!({"type":"source","source":{"step":"$input","port":"request"}});
    doc.steps[2].tags.push("required-decision:build".into());
    assert!(
        amend(
            &doc,
            with_argument(
                &serde_json::to_value(&doc.steps[2]).unwrap(),
                "title",
                input.clone()
            )
        )
        .is_err()
    );
    let (mut doc, _) = joined_tool();
    doc.steps[2].confirmation = ConfirmationPolicy::Human;
    assert!(
        amend(
            &doc,
            with_argument(
                &serde_json::to_value(&doc.steps[2]).unwrap(),
                "title",
                input.clone()
            )
        )
        .is_err()
    );
    // And a tool call is never duplicated as a "new" step.
    let (doc, prepare) = (joined_tool().0, prepare);
    let mut copy = prepare.clone();
    copy["key"] = json!("prepare_again");
    copy["name"] = json!("prepare_again");
    copy["node_id"] = json!(workflow_node_id("build", "step", "prepare_again"));
    let change: WorkflowChangeSet = serde_json::from_value(json!({"plan_revision_id":"build:1",
        "reason":"重复调用","operations":[{"type":"upsert_step","step":copy}]}))
    .unwrap();
    assert!(StructuralGrant::runtime_revision(&doc, "build:1", &change).is_err());
}

#[test]
fn redoing_a_middle_step_invalidates_it_and_its_consumers_but_never_upstream() {
    let (doc, _) = joined_tool();
    let mut implement = serde_json::to_value(&doc.steps[1]).unwrap();
    implement["task_instructions"] = json!("按设计重做实现，补齐缺失的发布前检查");
    let summary = amend(&doc, implement).unwrap();
    assert_eq!(summary["changed"], json!(["implement"]));
    // `define` finished correctly and is not the cause: it keeps its execution.
    assert_eq!(
        summary["affected"],
        json!(["accept", "implement", "prepare"])
    );
}

#[test]
fn a_change_starts_from_the_nearest_step_that_makes_something() {
    let (doc, _) = joined_tool();
    let prepare = doc.steps.iter().find(|s| s.key == "prepare").unwrap();
    assert!(!prepare.is_authored());
    assert_eq!(doc.authoring_step("prepare").unwrap().key, "implement");
    assert_eq!(doc.authoring_step("implement").unwrap().key, "implement");
    assert!(doc.authoring_step("absent").is_none());
}

#[test]
fn a_refused_revision_names_every_input_that_is_no_delivery() {
    let (doc, _, _) = scenario();
    let mut change = json!({"plan_revision_id":"audit:1","reason":"补充说明","operations":[]});
    for step in &doc.steps[..2] {
        change["operations"].as_array_mut().unwrap().push(json!({"type":"bind_input",
            "node_id":step.node_id,"input":"remark","binding":{"type":"constant","value":"private"}}));
    }
    let change: WorkflowChangeSet = serde_json::from_value(change).unwrap();
    let refused = match StructuralGrant::runtime_revision(&doc, "audit:1", &change) {
        Err(refused) => refused,
        Ok(_) => panic!("a constant is no delivery"),
    };
    assert_eq!(refused.code, "permission_denied");
    for part in [
        "步骤 source 的输入 remark（constant）",
        "步骤 conclude 的输入 remark（constant）",
        "type=source",
    ] {
        assert!(refused.message.contains(part), "{part}: {refused:?}");
    }
    assert!(!refused.message.contains("private"));
}

#[test]
fn an_approval_covers_a_removed_step_but_never_wider_access() {
    let (doc, _, _) = scenario();
    let without = |step: Value| -> (WorkflowDefinition, WorkflowChangeSet) {
        let change: WorkflowChangeSet =
            serde_json::from_value(json!({"plan_revision_id":"audit:1",
            "reason":"绕过","operations":[{"type":"upsert_step","step":step}]}))
            .unwrap();
        let mut after = doc.clone();
        for op in &change.operations {
            after.apply_graph_operation(op).unwrap();
        }
        (after, change)
    };
    let mut step = json!(doc.steps[1]);
    step["task_instructions"] = json!("换一种做法");
    let (after, change) = without(step.clone());
    let summary = StructuralGrant::signed_revision(&doc, &after, &change).unwrap();
    assert_eq!(summary["changed"], json!([doc.steps[1].key]));
    assert!(StructuralGrant::signed_revision(&doc, &doc, &change).is_err());

    step["access"]["tool_refs"] = json!(["builtin-tool-workflow-delegation-adopt:1"]);
    let (after, change) = without(step);
    let refused = StructuralGrant::signed_revision(&doc, &after, &change).unwrap_err();
    assert!(refused.message.contains("工具列表"), "{refused:?}");
}
