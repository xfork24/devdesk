//! A root whose delegations are all signed off may re-plan its join step in place: the
//! blocked call takes one more argument reference, everything finished before it stays, and
//! the amended step and what follows it run again. The ledger, root store and plan-change
//! path are the production ones; only the tool call itself is the generic capture tool.
use super::*;
use devdesk_core::workflow_delegation::NAMESPACE;

const TICKET: &str = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";

fn doc(title: &Value) -> Value {
    json!({"schema_version":6,"stages":[{"key":"work","name":"工作"}],
        "inputs":{"title":{"delivery_ref":title["id"]}},
        "steps":[
          {"key":"define","name":"定义","stage":"work","executor":{"type":"control"}},
          {"key":"build","name":"构建","stage":"work","dependencies":["define"],"tags":["delegation-join"],
           "executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
             "arguments":{"material":{"type":"constant","value":{"data":"frozen"}}}}},
          {"key":"finish","name":"收口","stage":"work","dependencies":["build"],"executor":{"type":"control"}}]})
}

fn run_tool(e: &Engine, root: &str, key: &str) {
    cmd(e, "workflow.step.dispatch", Some(root), json!({"step":key})).unwrap();
    let intent = e
        .pending_workflow_intents()
        .unwrap()
        .into_iter()
        .find(|r| r.data["method"] == "workflow.tool.execute")
        .unwrap();
    let command: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
    let prepared = e.prepare_configured_platform(&command).unwrap().unwrap();
    let result = e.enqueue_prepared_platform_tool(&command, prepared.request(), &prepared);
    e.observe_workflow_intent(&intent, &result).unwrap();
    result.unwrap();
    e.drive_platform_tools().unwrap();
    e.evaluate_workflows().unwrap();
}

/// The delegation the root issued, in the state the test needs.
fn ledger(e: &Engine, root: &str, status: &str, execution: &str) -> Value {
    let ticket = json!({"id":TICKET,"source":"p","root":root,"status":status,"execution":execution,
        "request":{"destination":"engineering","entry":"sdk.domain-package.v2","request_key":"k","revision":1,
            "data":{}},"events":[]});
    let pending = if status == "accepted" {
        json!([])
    } else {
        json!([TICKET])
    };
    let index = json!({"pending":pending,"remaining":63,
        "latest_by_key":{"k":{"id":TICKET,"revision":1,"entry":"sdk.domain-package.v2"}}});
    for (key, value) in [
        (format!("out:{TICKET}"), &ticket),
        (format!("root:{root}"), &index),
    ] {
        let current = e.store.extension_state_get(NAMESPACE, &key).unwrap();
        e.store
            .extension_state_put(
                NAMESPACE,
                &key,
                current.map(|r| r.revision).or(Some(0)),
                value,
            )
            .unwrap();
    }
    ticket
}

fn settle(e: &Engine, root: &str, status: &str) {
    let run = runtime(e, root);
    let define = run["runtime"]["steps"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    ledger(e, root, status, &define);
}

fn amended(before: &Value, binding: Value) -> Value {
    let mut build = before["runtime"]["plan"]["document"]["steps"][1].clone();
    build["executor"]["arguments"]["title"] = binding;
    json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],
        "reason":"构建缺少必填的标题参数，只补参数引用","operations":[{"type":"upsert_step","step":build}]})
}

fn preview(e: &Engine, root: &str, changes: &Value) -> Result<Value> {
    e.query(
        "workflow.change.preview",
        &json!({"id":root,"changeset":changes}),
        4,
    )
}

struct Scene {
    _dir: tempfile::TempDir,
    e: Engine,
    root: String,
    before: Value,
}

fn scene() -> Scene {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let project = cmd(
        &e,
        "project.create",
        None,
        json!({"title":"同根重排","workspace":"/tmp/fixture"}),
    )
    .unwrap();
    let title = cmd(
        &e,
        "delivery_type.create",
        None,
        json!({"name":"title","spec_refs":["fixture-spec:1"],
        "data":{"format":"json","content_schema":{"type":"string"}}}),
    )
    .unwrap();
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"joined","document":doc(&title)}),
    )
    .unwrap();
    let workflow = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let root = cmd(
        &e,
        "workflow.start",
        project["id"].as_str(),
        json!({"orchestration":{"mode":"manual"},
        "workflow_ref":workflow["id"],"role_agent_bindings":{},"inputs":{"title":"桩基日报"}}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"define"}),
    )
    .unwrap();
    accept(&e, &root, "define");
    run_tool(&e, &root, "build");
    accept(&e, &root, "build");
    let before = runtime(&e, &root);
    Scene {
        _dir: dir,
        e,
        root,
        before,
    }
}

#[test]
fn a_join_with_an_unsigned_delegation_keeps_its_exact_definition() {
    let s = scene();
    settle(&s.e, &s.root, "reported");
    let changes = amended(
        &s.before,
        json!({"type":"source","source":{"step":"$input","port":"title"}}),
    );
    assert!(preview(&s.e, &s.root, &changes).is_err());
}

#[test]
fn a_signed_join_takes_one_more_reference_and_keeps_everything_finished() {
    let s = scene();
    let ticket = settle_and_read(&s);
    let changes = amended(
        &s.before,
        json!({"type":"source","source":{"step":"$input","port":"title"}}),
    );
    let preview = preview(&s.e, &s.root, &changes).unwrap();
    assert_eq!(preview["affected"], json!(["build", "finish"]));
    cmd(
        &s.e,
        "workflow.change.apply",
        Some(&s.root),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    let after = runtime(&s.e, &s.root);
    // The finished upstream step and the signed delegation are exactly as they were.
    assert_eq!(
        after["runtime"]["steps"][0],
        s.before["runtime"]["steps"][0]
    );
    assert_eq!(
        after["runtime"]["plan"]["document"]["steps"][1]["executor"]["arguments"]["title"],
        json!({"type":"source","source":{"step":"$input","port":"title","pointer":""}})
    );
    let signed = devdesk_core::workflow_delegation::item(&s.e, &format!("out:{TICKET}")).unwrap();
    assert_eq!(signed.value, ticket);
    // The amended step is no longer accepted and runs again under the new definition.
    let build = after["runtime"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["step"] == "build")
        .unwrap();
    assert_ne!(build["status"], "accepted");
    cmd(
        &s.e,
        "workflow.step.dispatch",
        Some(&s.root),
        json!({"step":"build"}),
    )
    .unwrap();
}

fn settle_and_read(s: &Scene) -> Value {
    settle(&s.e, &s.root, "accepted");
    devdesk_core::workflow_delegation::item(&s.e, &format!("out:{TICKET}"))
        .unwrap()
        .value
}

#[test]
fn a_signed_join_never_changes_what_it_is() {
    let s = scene();
    settle(&s.e, &s.root, "accepted");
    let step = |edit: &dyn Fn(&mut Value)| {
        let mut build = s.before["runtime"]["plan"]["document"]["steps"][1].clone();
        edit(&mut build);
        json!({"plan_revision_id":s.before["runtime"]["active_plan_revision_id"],
            "reason":"越权改变身份","operations":[{"type":"upsert_step","step":build}]})
    };
    let retarget = step(&|b| b["executor"]["tool_ref"] = json!("builtin-tool-package-prepare:2"));
    let untag = step(&|b| b["tags"] = json!([]));
    let rebind = step(&|b| {
        b["executor"]["arguments"]["material"] = json!({"type":"constant","value":{"data":"other"}})
    });
    let literal =
        step(&|b| b["executor"]["arguments"]["title"] = json!({"type":"constant","value":"x"}));
    for changes in [retarget, untag, rebind, literal] {
        assert!(preview(&s.e, &s.root, &changes).is_err(), "{changes}");
    }
}
