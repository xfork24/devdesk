use super::*;

pub(super) fn approval_flows(e: &Engine, role: &str) -> (Id, Id, Value) {
    let delivery = cmd(
        e,
        "delivery_type.create",
        None,
        json!({"name":"Feedback","spec_refs":["fixture-spec:1"],
        "data":{"format":"json","content_schema":{"type":"object"}}}),
    )
    .unwrap();
    let reviewer_role=cmd(e,"role.create",None,json!({"name":"Independent reviewer","data":{"instructions":"Inspect paired observations"}})).unwrap();
    let capability=cmd(e,"capability.create",None,json!({"name":"Reviewer capability","model_ref":"builtin-model-deepseek-flash:1",
        "harness_ref":"builtin-harness-dsh-multi-provider:2","skills":[],"tools":["builtin-tool-dsh-native:2"],"data":{}})).unwrap();
    let reviewer=cmd(e,"agent.create",None,json!({"name":"Reviewer","role_ref":reviewer_role["id"],"capability_ref":capability["id"],"data":{}})).unwrap();
    let agent_workflow = |step: &str, role: &str, input: &str, output: &str| {
        let draft=cmd(e,"workflow.create",None,json!({"name":step,"document":
            {"schema_version":6,"stages":[{"key":"work","name":"Review"}],
       "inputs":{input:{"delivery_ref":delivery["id"]}},
       "steps":[{"key":step,"stage":"work","name":step,"task_instructions":"Review evidence",
        "harness_permission_ref":(step=="review").then_some("builtin-permission-harness-confined-read:1"),
        "sandbox_permission_ref":(step=="review").then_some("builtin-permission-sandbox-read-only:1"),
        "inputs":{input:{"type":"source","source":{"step":"$input","port":input}}},
        "outputs":{output:{"delivery_ref":delivery["id"]}},
        "executor":{"type":"agent","role_ref":role}}]}})).unwrap();
        cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let proposal = agent_workflow("propose", role, "request", "candidate");
    let review = agent_workflow(
        "review",
        reviewer_role["id"].as_str().unwrap(),
        "feedback",
        "receipt",
    );
    let feedback = agent_workflow("acknowledge", role, "feedback", "receipt");
    let rule = json!({"reviewer_ref":reviewer["id"],"review_workflow_ref":review,"repetitions":3,"max_tokens":0,"max_elapsed_ms":240000});
    (proposal, feedback, rule)
}

pub(super) fn approval_cases() -> Vec<Value> {
    (0..5).map(|index|json!({"key":format!("task-{index}"),"inputs":{"scenario":{"id":index}},
        "class":match index {0=>"original",1|2=>"holdout",_=>"retained"},"baseline_passes":index!=0,
        "checks":[{"step":"capture","port":"receipt","pointer":if index==0{"/inputs/probe"}else{"/inputs/scenario/id"},
            "equals":if index==0{json!("devdesk-smoke")}else{json!(index)}}]})).collect()
}

pub(super) fn broken_handoff(e: &Engine) -> (Value, &'static str) {
    let mut doc = e
        .store
        .snapshot()
        .unwrap()
        .configuration("builtin-devdesk-workflow-smoke:1")
        .unwrap()
        .data
        .clone();
    doc["steps"][0]
        .as_object_mut()
        .unwrap()
        .remove("confirmation");
    let mut stable: WorkflowDefinition = serde_json::from_value(doc).unwrap();
    stable.assign_node_ids("builtin-devdesk-workflow-smoke:1");
    let mut doc = json!(stable);
    let path = "/steps/0/executor/arguments/probe/value";
    doc["inputs"] = json!({"scenario":{"delivery_ref":"fixture-delivery-object:1"}});
    doc["steps"][0]["outputs"]["receipt"]["delivery_ref"] = json!("fixture-delivery-object:1");
    doc["steps"][0]["executor"]["arguments"]["scenario"] =
        json!({"type":"source","source":{"step":"$input","port":"scenario"}});
    *doc.pointer_mut(path).unwrap() = json!("broken");
    (doc, path)
}
