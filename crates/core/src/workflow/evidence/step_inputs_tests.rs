use super::*;

const ERRORS: &str =
    include_str!("../../../../../tests/fixtures/replay/arch-utilities/tool-errors.json");

fn definition(id: &str, kind: &str, data: Value) -> Value {
    json!({"id":id,"type":kind,"definition_id":id.split(':').next(),"scope":"global","name":id,"version":1,
        "supersedes":null,"content_hash":"h","data":data,"immutable":true,"revision":1,"created_at":0})
}

fn tool(id: &str, name: &str) -> Value {
    definition(
        id,
        "tool",
        json!({"qualified_name":name,"implementation":"platform","input_schema":{"type":"object"},
            "output_schema":{"type":"object"},"capabilities":[]}),
    )
}

/// A review step that receives a report, a large appendix, two uploaded files
/// and a workspace snapshot.
fn review(tools: &[(&str, &str)]) -> (ConfiguredWorkflowInstance, StepDefinition, StepExecution) {
    let mut definitions = json!({
        "note:1":definition("note:1","delivery_type",json!({"body":"Note","format":"json"})),
    });
    for (id, name) in tools {
        definitions[*id] = tool(id, name);
    }
    let source = |step: &str, port: &str, pointer: &str| json!({"type":"source","source":{"step":step,"port":port,"pointer":pointer}});
    let done = |step: &str, output: &str| {
        let step: StepDefinition = serde_json::from_value(
            json!({"key":step,"name":step,"node_id":step,"stage":"do","executor":{"type":"agent"}}),
        )
        .unwrap();
        let mut done = crate::workflow_start::queued_execution(
            "root",
            "flow:1",
            &step,
            format!("run-{}", step.key),
            step.key.clone(),
        );
        done.status = StepExecutionStatus::Completed;
        done.outputs = BTreeMap::from([("result".to_owned(), output.to_owned())]);
        json!(done)
    };
    let step = json!({"key":"review","name":"Review","node_id":"review","stage":"do","executor":{"type":"agent"},
        "inputs":{"report":source("write","result",""),"appendix":source("collect","result","/table"),
            "uploads":source("$input","uploads",""),"files":source("snapshot","result","")},
        "access":{"workspace_input":"files","tool_refs":tools.iter().map(|t| t.0).collect::<Vec<_>>()},
        "outputs":{"result":{"delivery_ref":"note:1"}}});
    let instance: ConfiguredWorkflowInstance = serde_json::from_value(json!({
        "active_plan_revision_id":"plan","control_version":1,"schema_version":6,"owner_id":"owner","workflow_ref":"flow:1",
        "project_id":"project","root_instance_id":"root","role_agent_bindings":{},"inputs":{},"status":"running","paused":false,
        "plan":{"workflow_revision_id":"flow:1","roles":{},"definitions":definitions,"permission_locks":{},"tool_bindings":{},
            "execution_selection":{"sandbox_ref":"sandbox:1","harness":{"mode":"follow_target"},"sandbox":{"mode":"follow_target"}},
            "integration_locks":{},"specification_view":[],
            "document":{"schema_version":6,"inputs":{"uploads":{"delivery_ref":"note:1"}},"stages":[{"key":"do","name":"Do"}],
                "steps":[step]}},
        "steps":[done("write","out-report"),done("collect","out-appendix"),done("snapshot","out-files")]
    }))
    .unwrap();
    let step = instance.plan.document.steps[0].clone();
    let mut execution = crate::workflow_start::queued_execution(
        "root",
        "flow:1",
        &step,
        "run-review".into(),
        "review".into(),
    );
    execution.inputs = BTreeMap::from([
        ("report".to_owned(), json!({"text":"short"})),
        ("appendix".to_owned(), json!({"rows":"x".repeat(40 * 1024)})),
        (
            "uploads".to_owned(),
            json!({"items":[{"material_id":"file-1","sha256":"a","purpose":"source"},
                {"material_id":"file-2","sha256":"b","purpose":"holdout:one"}]}),
        ),
        (
            "files".to_owned(),
            json!({"workspace_id":"w","revision":"r"}),
        ),
    ]);
    (instance, step, execution)
}

fn all_tools() -> [(&'static str, &'static str); 2] {
    [
        ("read:1", "workflow.outputs.read"),
        ("material:1", "material.process"),
    ]
}

#[test]
fn every_input_names_its_own_way_of_being_read() {
    let (instance, step, execution) = review(&all_tools());
    let guide = guide(&instance, &step, &execution).unwrap();
    let inputs = &guide["inputs"];
    assert_eq!(
        inputs["report"]["read"],
        json!({"method":"inline","at":"inputs.report"})
    );
    assert_eq!(
        inputs["report"]["evidence_source_ref"],
        "execution-input:run-review:report"
    );
    assert_eq!(inputs["report"]["output_id"], "out-report");
    // The same call the rendered task asks for.
    let rendered: Value =
        serde_json::from_str(&render_source_task(&instance, &step, &execution, None).unwrap())
            .unwrap();
    assert_eq!(inputs["appendix"]["read"]["method"], "paged");
    assert_eq!(
        inputs["appendix"]["read"]["arguments"],
        rendered["inputs"]["appendix"]["arguments"]
    );
    assert_eq!(
        inputs["appendix"]["read"]["arguments"]["ids"],
        json!(["out-appendix"])
    );
    assert_eq!(inputs["appendix"]["read"]["arguments"]["pointer"], "/table");
    assert_eq!(
        inputs["uploads"]["materials"],
        json!({"method":"material_inspection","tool":"devdesk_material_process","material_ids":["file-1"]})
    );
    assert_eq!(inputs["uploads"]["sealed_material_ids"], json!(["file-2"]));
    assert_eq!(inputs["files"]["mounted_as_workspace"], true);
    assert!(inputs["report"]["mounted_as_workspace"].is_null());
}

#[test]
fn the_guide_never_names_a_tool_the_step_lacks() {
    let (instance, step, execution) = review(&[]);
    let guide = guide(&instance, &step, &execution).unwrap();
    assert_eq!(guide["inputs"]["appendix"]["read"]["method"], "inline");
    assert_eq!(
        guide["inputs"]["uploads"]["materials"]["method"],
        "unavailable"
    );
    assert!(!guide.to_string().contains("devdesk_"));
    for absent in ["output_id", "pointer", "material_id"] {
        assert!(guide["references"][absent].is_null(), "{absent}");
    }
}

#[test]
fn an_internal_workspace_is_files_and_not_an_input() {
    let (mut instance, mut step, execution) = review(&all_tools());
    step.access.workspace_input_internal = true;
    Arc::make_mut(&mut instance.plan).document.steps[0] = step.clone();
    let guide = guide(&instance, &step, &execution).unwrap();
    assert!(guide["inputs"]["files"].is_null());
    assert!(guide["workspace"].is_string());
}

/// The recorded refusals of the last run, and what the step now knows up front.
#[test]
fn recorded_read_refusals_are_answered_by_the_context() {
    let (instance, step, execution) = review(&all_tools());
    let guide = guide(&instance, &step, &execution).unwrap();
    let recorded: Vec<Value> = serde_json::from_str(ERRORS).unwrap();
    let count = |message: &str| {
        recorded
            .iter()
            .filter(|e| e["message"].as_str().is_some_and(|m| m.contains(message)))
            .count()
    };
    // Reading outside the declared inputs: the full list of readable ids is there.
    assert!(count("只能读取当前步骤显式输入") >= 7);
    let ids: BTreeSet<&str> = guide["inputs"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(|entry| entry["output_id"].as_str())
        .collect();
    assert_eq!(
        ids,
        BTreeSet::from(["out-appendix", "out-files", "out-report"])
    );
    assert!(
        guide["scope"]
            .as_str()
            .unwrap()
            .contains("everything this step may read")
    );
    // Crossing into another workflow or project.
    assert!(count("原查询跨流程根") >= 2);
    assert!(
        guide["scope"]
            .as_str()
            .unwrap()
            .contains("other workflows and other projects are refused")
    );
    // An id in the pointer field, and an id of the wrong kind in ids.
    assert!(count("pointer 只填 JSON 指针") == 1 && count("原平台事实缺失") == 2);
    assert!(
        guide["references"]["pointer"]
            .as_str()
            .unwrap()
            .contains("never holds an id")
    );
    assert!(
        guide["references"]["output_id"]
            .as_str()
            .unwrap()
            .contains("Never into pointer")
    );
    assert!(
        guide["references"]["material_id"]
            .as_str()
            .unwrap()
            .contains("not an output id")
    );
    // Opening files kept apart for acceptance.
    assert_eq!(count("独立留验材料不可作为普通分析输入"), 2);
    assert!(guide["sealed_materials"].is_string());
}

/// The published runtime context is a closed object: what a step is told must be declared.
#[test]
fn the_published_context_declares_what_a_step_is_told() {
    let schema: Value =
        serde_json::from_str(include_str!("../../../../../schemas/rpc.schema.json")).unwrap();
    let context = &schema["$defs"]["WorkflowRuntimeContext"];
    assert_eq!(context["additionalProperties"], false);
    for field in ["step_inputs", "clarifications"] {
        assert_eq!(context["properties"][field]["type"], "object", "{field}");
    }
}
