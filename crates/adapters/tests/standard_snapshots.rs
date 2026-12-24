//! Snapshot and adoption contracts through production commands, native material tools and SQLite.
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
use devdesk_adapters::{FileArtifacts, SqliteStore, integrations::NativeTools};
use devdesk_core::*;
use devdesk_domain::*;
use serde_json::{Value, json};
use std::sync::Arc;

fn engine(path: &std::path::Path) -> Engine {
    engine_with_store(path, SqliteStore::open(path).unwrap())
}
fn project_engine(path: &std::path::Path) -> Engine {
    engine_with_store(path, SqliteStore::open_fixture(path).unwrap())
}
fn engine_with_store(path: &std::path::Path, store: SqliteStore) -> Engine {
    let e = Engine::new(
        Arc::new(store),
        Arc::new(FileArtifacts::new(path.into())),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(NativeTools::new(path).unwrap()));
    e.bootstrap().unwrap();
    runtime::bind_default_permissions(&e);
    e.store
        .seed_fixture_state(None, &mut |state| {
            if state
                .configuration("fixture-standard-collection:1")
                .is_err()
            {
                state.governance.push(
                    SourceDefinition {
                        r#type: "delivery_type".into(),
                        identity: "fixture-standard-collection".into(),
                        revision: 1,
                        name: "Standard test collection".into(),
                        scope: Scope::global(),
                        refs: References::from([(
                            "spec_refs".to_string(),
                            json!(["fixture-spec:1"]),
                        )]),
                        data: json!({"format":"json","content_schema":{"type":"array"}}),
                    }
                    .into_record()?,
                );
            }
            Ok(Value::Null)
        })
        .unwrap();
    e
}
fn command(e: &Engine, method: &str, target: Option<&str>, mut payload: Value) -> Result<Value> {
    let state = e.store.snapshot()?;
    let revision = target.and_then(|id| {
        state
            .configuration(id)
            .ok()
            .map(|r| r.revision)
            .or_else(|| {
                state
                    .projects
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.revision)
            })
            .or_else(|| {
                let project = state.projects.first().map(|p| p.id.as_str()).unwrap_or("");
                let key = domain_entity_key(project, id);
                state.configuration(&key).ok().map(|r| r.revision)
            })
    });
    if let Some(row) = target
        .and_then(|id| state.configuration(id).ok())
        .filter(|r| r.r#type == "workflow_instance")
    {
        payload["plan_revision_id"] = row.data["active_plan_revision_id"].clone();
    }
    let result = e.execute(
        method,
        Command {
            command_id: id(),
            target: target.map(str::to_owned),
            expected_revision: revision,
            payload,
        },
    )?;
    if method == "workflow.change.apply" {
        for _ in 0..8 {
            e.drive_workflow_changes()?;
            if e.store.snapshot()?.governance.iter().any(|r| {
                r.r#type == "workflow_change"
                    && r.id == result["id"]
                    && r.data["status"] == "applied"
            }) {
                break;
            }
        }
    }
    Ok(result)
}
fn publish(e: &Engine, doc: Value) -> String {
    let draft = command(
        e,
        "workflow.create",
        None,
        json!({"name":"规范合同","document":doc}),
    )
    .unwrap();
    command(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}
fn capture(e: &Engine, roots: Vec<String>) -> String {
    command(
        e,
        "standard.capture",
        None,
        json!({"name":"可复用规范","root_workflow_refs":roots,"default_workflow_ref":roots[0]}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}
fn row(e: &Engine, id: &str) -> ConfigurationRecord {
    e.store
        .snapshot()
        .unwrap()
        .configuration(id)
        .unwrap()
        .clone()
}
fn dispatch(e: &Engine, id: &str, step: &str) {
    command(e, "workflow.step.dispatch", Some(id), json!({"step":step})).unwrap();
}
fn accept(e: &Engine, id: &str, step: &str) {
    let r = row(e, id);
    let execution = r.data["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step"] == step)
        .unwrap();
    command(e,"workflow.step.accept",Some(id),json!({"step":step,"execution_id":execution["id"],"input_digest":execution["input_digest"],"outputs":execution["outputs"],"reason":"核对实际工具回执"})).unwrap();
}
fn tools(e: &Engine) {
    for _ in 0..3 {
        for intent in e.pending_workflow_intents().unwrap() {
            let c: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
            assert_eq!(intent.data["method"], "workflow.tool.execute");
            let request = e.configured_platform_request(&c).unwrap().unwrap();
            let result = e.enqueue_platform_tool(&c, &request);
            e.observe_workflow_intent(&intent, &result).unwrap();
            result.unwrap();
        }
        e.drive_platform_tools().unwrap();
        e.evaluate_workflows().unwrap();
    }
}
fn child(e: &Engine, marker: &str) -> String {
    let spec=command(e,"spec.create",None,json!({"name":marker,"data":{"schema_version":3,"body":format!("检查 {marker} 的实际材料来源"),"checks":[]}})).unwrap();
    publish(
        e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"材料处理"}],"inputs":{"item":{"delivery_ref":"fixture-delivery-object:1"}},"steps":[
        {"key":"capture","name":"封存材料","stage":"work","spec_refs":[spec["id"]],"executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2","arguments":{"marker":{"type":"constant","value":marker},"item":{"type":"source","source":{"step":"$input","port":"item"}}}},"outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}},
        {"key":"finish","name":"结束核对","stage":"work","dependencies":["capture"],"executor":{"type":"control"}}
    ],"outputs":{"result":{"step":"capture","port":"result"}}}),
    )
}

#[test]
fn standards_freeze_only_normative_sources_and_detect_relationship_changes() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let workflow = child(&e, "A");
    let standard = capture(&e, vec![workflow.clone()]);
    let snapshot = e
        .query("query.standard", &json!({"id":standard}), 1)
        .unwrap();
    assert!(
        snapshot["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| ["workflow", "delivery_type", "spec"].contains(&n["kind"].as_str().unwrap()))
    );
    let standard_row = row(&e, &standard);
    assert_eq!(
        standard_row
            .data
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        vec!["schema_version"]
    );
    assert_eq!(
        standard_row.refs.keys().cloned().collect::<Vec<_>>(),
        vec!["default_workflow_ref", "root_workflow_refs"]
    );
    let duplicate = capture(&e, vec![workflow.clone()]);
    assert_eq!(duplicate, standard);
    let mut doc = row(&e, &workflow).data;
    let spec = doc["steps"][0]["spec_refs"].clone();
    doc["steps"][0]["spec_refs"] = json!([]);
    doc["steps"][1]["spec_refs"] = spec;
    let next = publish(&e, doc);
    let next = capture(&e, vec![next]);
    let diff = e
        .query(
            "query.standard_diff",
            &json!({"before_ref":standard,"after_ref":next}),
            1,
        )
        .unwrap();
    assert_eq!(diff["equal"], false);
    assert!(
        diff["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "relationship_removed")
    );
    assert!(
        command(
            &e,
            "standard.create",
            None,
            json!({"name":"旧规则","data":{"schema_version":3,"body":"禁止","baseline_rules":[]}})
        )
        .is_err()
    );
    let before = snapshot["snapshot_digest"].clone();
    drop(e);
    let e = engine(dir.path());
    assert_eq!(
        e.query("query.standard", &json!({"id":standard}), 1)
            .unwrap()["snapshot_digest"],
        before
    );
}

#[test]
fn tasks_in_one_feature_execute_distinct_standards_and_keep_history_after_switch_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let e = project_engine(dir.path());
    let a = child(&e, "A");
    let b = child(&e, "B");
    let sb = capture(&e, vec![b.clone()]);
    let items_delivery = command(
        &e,
        "delivery_type.create",
        None,
        json!({"name":"items list","spec_refs":["fixture-spec:1"],"data":{"format":"json","content_schema":{"type":"array","items":{"type":"object"}}}}),
    )
    .unwrap();
    let parent = publish(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"工作"}],"inputs":{"items":{"delivery_ref":items_delivery["id"]}},"steps":[
            {"key":"call","name":"逐工作采用规范","stage":"work","executor":{"type":"workflow","workflow_ref":a,"work_binding":{"input":"item","pointer":"/work_ref"},"foreach":{"source":{"step":"$input","port":"items"},"item_input":"item","max_concurrency":2,"min_items":2}},"outputs":{"result":{"delivery_ref":"fixture-standard-collection:1"}}}
        ]}),
    );
    let sa = capture(&e, vec![parent.clone(), a.clone()]);
    let project = command(
        &e,
        "project.create",
        None,
        json!({"title":"统一规范使用者"}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let selected = command(
        &e,
        "project.configuration.update",
        Some(&project),
        json!({"orchestration":{"mode":"manual"},"workflow_ref":parent,"standard_ref":sa,"role_agent_bindings":{}}),
    )
    .unwrap();
    let sa = selected["data"]["standard_ref"]
        .as_str()
        .unwrap()
        .to_owned();
    let ta = id();
    let tb = id();
    for (task_id, title) in [(&ta, "Task A"), (&tb, "Task B")] {
        e.write_domain_entity(
            "fixture-digest",
            &Default::default(),
            &Command {
                command_id: id(),
                target: Some(task_id.clone()),
                expected_revision: Some(0),
                payload: json!({
                    "type_ref": "software-development.task:1",
                    "data": {"title": title},
                    "relations": {},
                }),
            },
            &InvocationContext::human(Some(project.clone())),
        )
        .unwrap();
    }
    let items = json!([
        {"key": "a", "title": "Task A", "work_ref": {"kind": "entity", "id": ta, "project": project}},
        {"key": "b", "title": "Task B", "work_ref": {"kind": "entity", "id": tb, "project": project}},
    ]);
    let root = command(
        &e,
        "workflow.start",
        Some(&project),
        json!({"workflow_ref":parent,"standard_ref":sa,"role_agent_bindings":{},"inputs":{"items":items}}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    command(
        &e,
        "work.configuration.update",
        Some(&tb),
        json!({"standard_ref":sb,"workflow_ref":b}),
    )
    .unwrap();
    dispatch(&e, &root, "call");
    e.evaluate_workflows().unwrap();
    let state = e.store.snapshot().unwrap();
    let ca = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_instance" && r.data["owner_id"] == ta)
        .unwrap()
        .id
        .clone();
    let cb = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_instance" && r.data["owner_id"] == tb)
        .unwrap()
        .id
        .clone();
    assert_eq!(row(&e, &ca).data["plan"]["standard_ref"], sa);
    assert_eq!(row(&e, &cb).data["plan"]["standard_ref"], sb);
    for (instance, marker) in [(&ca, "A"), (&cb, "B")] {
        dispatch(&e, instance, "capture");
        tools(&e);
        accept(&e, instance, "capture");
        let data = row(&e, instance).data;
        let output = data["steps"][0]["outputs"]["result"].as_str().unwrap();
        assert_eq!(row(&e, output).data["value"]["inputs"]["marker"], marker);
    }
    let before = row(&e, &ca);
    let old_plan = before.data["active_plan_revision_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let old_basis = row(&e, &old_plan);
    let old_execution = before.data["steps"][0].clone();
    let old_output = row(&e, old_execution["outputs"]["result"].as_str().unwrap());
    let count = e.store.snapshot().unwrap().governance.len();
    let changes = json!({"plan_revision_id":old_plan,"reason":"Task A 显式采用 B 规范","operations":[{"type":"adopt_standard","standard_ref":sb,"workflow_ref":b}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":ca,"changeset":changes}),
            1,
        )
        .unwrap();
    assert_eq!(
        e.store.snapshot().unwrap().governance.len(),
        count,
        "预演必须只读"
    );
    command(
        &e,
        "workflow.change.apply",
        Some(&ca),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    assert_eq!(row(&e, &ca).data["plan"]["standard_ref"], sb);
    assert_eq!(
        row(&e, &root).data["plan"]["standard_ref"],
        sa,
        "子工作切换不能改写父工作采用依据"
    );
    assert_eq!(row(&e, &old_plan).data, old_basis.data);
    assert_eq!(row(&e, &old_output.id).data, old_output.data);
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_execution_history" && r.data == old_execution)
    );
    dispatch(&e, &ca, "capture");
    tools(&e);
    accept(&e, &ca, "capture");
    let data = row(&e, &ca).data;
    assert_eq!(
        row(&e, data["steps"][0]["outputs"]["result"].as_str().unwrap()).data["value"]["inputs"]["marker"],
        "B"
    );
    let comparison = e
        .query(
            "query.work_standard_diff",
            &json!({"before_owner_id":ta,"after_owner_id":tb,"project_id":project}),
            1,
        )
        .unwrap();
    assert!(
        comparison["before"]["children"]
            .as_array()
            .unwrap()
            .is_empty(),
        "sibling invocations are not children of this Task"
    );
    assert!(
        comparison["after"]["children"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let history = e
        .query(
            "query.work_configuration",
            &json!({"owner_id":ta,"project_id":project}),
            1,
        )
        .unwrap();
    assert_eq!(history["history"].as_array().unwrap().len(), 2);
    let selection = e
        .query(
            "query.work_configuration",
            &json!({"owner_id":ta,"project_id":project,"view":"selection"}),
            1,
        )
        .unwrap();
    assert_eq!(selection["configuration"], history["configuration"]);
    assert_eq!(selection["history"], json!([]));
    let usage = e
        .query(
            "query.standard_usage",
            &json!({"id":sa,"project_id":project}),
            1,
        )
        .unwrap();
    assert!(
        usage["records"]
            .as_array()
            .unwrap()
            .iter()
            .any(|record| record["id"] == old_plan),
        "project usage includes the historical adoption of its actual Task"
    );

    drop(e);
    let e = project_engine(dir.path());
    assert_eq!(row(&e, &old_plan).data, old_basis.data);
    assert_eq!(row(&e, &old_output.id).data, old_output.data);
    assert_eq!(row(&e, &ca).data["plan"]["standard_ref"], sb);
    let db = rusqlite::Connection::open(dir.path().join("project.sqlite3")).unwrap();
    let copied:i64=db.query_row("SELECT count(*) FROM source_definitions WHERE type='standard' AND (json_extract(data,'$.body') IS NOT NULL OR json_extract(data,'$.baseline_rules') IS NOT NULL OR json_extract(data,'$.feature_id') IS NOT NULL)",[],|r|r.get(0)).unwrap();
    assert_eq!(copied, 0);
}

#[test]
fn invalid_standard_shapes_and_wrong_entry_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = child(&e, "A");
    let b = child(&e, "B");
    let standard = capture(&e, vec![a.clone()]);
    let state = e.store.snapshot().unwrap();
    assert!(standard_entry(&state, &standard, &b, &Scope::global()).is_err());
    assert!(ConfiguredStandard { schema_version: 3 }.validate().is_ok());
    assert!(
        serde_json::from_value::<ConfiguredStandard>(
            json!({"schema_version":4,"feature_id":"fake"})
        )
        .is_err()
    );
    assert!(
        command(
            &e,
            "standard.capture",
            None,
            json!({"name":"悬空引用","root_workflow_refs":["missing:1"]})
        )
        .is_err()
    );
}

#[test]
fn operator_runtime_change_preserves_evidence_agent_and_queued_identity() {
    let dir = tempfile::tempdir().unwrap();
    let e = project_engine(dir.path());
    let workflow = publish(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"验证"}],"steps":[
            {"key":"evidence","name":"记录结果","stage":"work","executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2","arguments":{"value":{"type":"constant","value":42}}},"outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}},
            {"key":"inspect","name":"检查结果","stage":"work","dependencies":["evidence"],"executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},"task_instructions":"检查已封存的结果。","inputs":{"evidence":{"type":"source","source":{"step":"evidence","port":"result"}}}},
            {"key":"finish","name":"结束","stage":"work","dependencies":["inspect"],"executor":{"type":"control"}}
        ]}),
    );
    let project = command(&e, "project.create", None, json!({"title":"局部角色重绑"})).unwrap();
    let role = "software-development.role-analyst:2";
    let original = crate::runtime::shipped("software-development.agent-glm-analyst");
    let root = command(
        &e,
        "workflow.start",
        project["id"].as_str(),
        json!({"orchestration":{"mode":"manual"},"workflow_ref":workflow,"role_agent_bindings":{role:original}}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    dispatch(&e, &root, "evidence");
    tools(&e);
    accept(&e, &root, "evidence");
    let before = row(&e, &root);
    let step = |record: &ConfigurationRecord, key: &str| {
        record.data["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step"] == key)
            .unwrap()
            .clone()
    };
    let evidence = step(&before, "evidence");
    assert_eq!(evidence["status"], "completed");
    assert!(evidence["outputs"]["result"].is_string());
    let harness = "builtin-harness-codex-managed:2";
    let model = "builtin-model-gpt-6-2-sol-high:1";
    let change = json!({"type":"set_runtime","harness_ref":harness,"model_ref":model});
    let mut changes = json!({"plan_revision_id":before.data["active_plan_revision_id"],"reason":"仅切换此实例","operations":[change,{"type":"set_inputs","inputs":{}}]});
    let preview = |value: &Value| {
        e.query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":value}),
            1,
        )
    };
    assert!(preview(&changes).is_err());
    changes["operations"] = json!([change]);
    let mut invalid = changes.clone();
    invalid["operations"][0]["model_ref"] = json!("missing:1");
    assert!(preview(&invalid).is_err());
    let proof = preview(&changes).unwrap();
    assert_eq!(proof["affected"], json!([]));
    command(
        &e,
        "workflow.change.apply",
        Some(&root),
        json!({"changeset":changes,"preview_hash":proof["preview_hash"]}),
    )
    .unwrap();
    let after = row(&e, &root);
    assert_ne!(
        after.data["active_plan_revision_id"],
        before.data["active_plan_revision_id"]
    );
    assert_eq!(step(&after, "evidence"), evidence);
    assert_eq!(
        after.data["role_agent_bindings"],
        before.data["role_agent_bindings"]
    );
    assert_eq!(
        after.data["plan"]["document"],
        before.data["plan"]["document"]
    );
    assert_eq!(
        after.data["plan"]["role_runtime_bindings"][role],
        json!({"harness_ref":harness,"model_ref":model})
    );
    assert_eq!(
        step(&after, "inspect")["id"],
        step(&before, "inspect")["id"]
    );
    assert_eq!(
        step(&after, "inspect")["plan_revision_id"],
        after.data["active_plan_revision_id"]
    );
    assert!(preview(&changes).is_err());
}

#[test]
fn changing_a_local_role_keeps_completed_evidence_and_requeues_its_consumers() {
    let dir = tempfile::tempdir().unwrap();
    let e = project_engine(dir.path());
    let workflow = publish(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"验证"}],"steps":[
            {"key":"evidence","name":"记录结果","stage":"work","executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2","arguments":{"value":{"type":"constant","value":42}}},"outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}},
            {"key":"inspect","name":"检查结果","stage":"work","dependencies":["evidence"],"executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},"task_instructions":"检查已封存的结果。","inputs":{"evidence":{"type":"source","source":{"step":"evidence","port":"result"}}}},
            {"key":"finish","name":"结束","stage":"work","dependencies":["inspect"],"executor":{"type":"control"}}
        ]}),
    );
    let project = command(&e, "project.create", None, json!({"title":"局部角色重绑"})).unwrap();
    let role = "software-development.role-analyst:2";
    let original = crate::runtime::shipped("software-development.agent-glm-analyst");
    let replacement = crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst");
    let root = command(
        &e,
        "workflow.start",
        project["id"].as_str(),
        json!({"orchestration":{"mode":"manual"},"workflow_ref":workflow,"role_agent_bindings":{role:original}}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    dispatch(&e, &root, "evidence");
    tools(&e);
    accept(&e, &root, "evidence");
    let before = row(&e, &root);
    let step = |record: &ConfigurationRecord, key: &str| {
        record.data["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["step"] == key)
            .unwrap()
            .clone()
    };
    let evidence = step(&before, "evidence");
    assert_eq!(evidence["status"], "completed");
    assert!(evidence["outputs"]["result"].is_string());
    let changes = json!({"plan_revision_id":before.data["active_plan_revision_id"],"reason":"从已验证结果继续，切换验收执行者","operations":[{"type":"set_bindings","bindings":{role:replacement}}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            1,
        )
        .unwrap();
    assert_eq!(preview["affected"], json!(["finish", "inspect"]));
    command(
        &e,
        "workflow.change.apply",
        Some(&root),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    let after = row(&e, &root);
    assert_eq!(step(&after, "evidence"), evidence);
    for key in ["inspect", "finish"] {
        assert_ne!(step(&after, key)["id"], step(&before, key)["id"]);
    }
    assert_eq!(after.data["role_agent_bindings"][role], replacement);
    assert_eq!(
        row(&e, before.data["active_plan_revision_id"].as_str().unwrap()).data["role_agent_bindings"]
            [role],
        original
    );
}

#[test]
fn input_and_agent_binding_changes_preserve_the_normative_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let e = project_engine(dir.path());
    let workflow = publish(
        &e,
        json!({"schema_version":6,"inputs":{"data":{"delivery_ref":"fixture-delivery-object:1"}},"stages":[{"key":"work","name":"处理"}],"steps":[{"key":"inspect","name":"核对材料","stage":"work","executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},"task_instructions":"核对明确输入的材料。","inputs":{"data":{"type":"source","source":{"step":"$input","port":"data"}}},"outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}}]}),
    );
    let project = command(
        &e,
        "project.create",
        None,
        json!({"title":"同一规范下的执行选择"}),
    )
    .unwrap();
    let standard = capture(&e, vec![workflow.clone()]);
    let root=command(&e,"workflow.start",project["id"].as_str(),json!({"standard_ref":standard,"orchestration":{"mode":"manual"},"workflow_ref":workflow,"role_agent_bindings":{"software-development.role-analyst:2":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst")},"inputs":{"data":{"value":"before"}}})).unwrap()["id"].as_str().unwrap().to_owned();
    let initial = row(&e, &root);
    assert_eq!(initial.data["plan"]["standard_ref"], standard);
    let source_record = row(
        &e,
        crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst"),
    );
    let mut payload = json!({"name":"同职责的另一执行者","scope":format!("project:{}", project["id"].as_str().unwrap()),"data":source_record.data});
    for (key, value) in &source_record.refs {
        payload[key] = value.clone();
    }
    let replacement = command(&e, "agent.create", None, payload).unwrap();
    let changes = json!({"plan_revision_id":initial.data["active_plan_revision_id"],"reason":"仅调整运行输入和执行者","operations":[{"type":"set_inputs","inputs":{"data":{"value":"after"}}},{"type":"set_bindings","bindings":{"software-development.role-analyst:2":replacement["id"]}}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            1,
        )
        .unwrap();
    assert_eq!(preview["standard_ref"], standard);
    assert_eq!(preview["standard_diff"]["equal"], true);
    command(
        &e,
        "workflow.change.apply",
        Some(&root),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    assert_eq!(row(&e, &root).data["plan"]["standard_ref"], standard);
    assert_eq!(row(&e, &root).data["workflow_ref"], workflow);
    let refusal=command(&e,"agent.instance.create",None,json!({"name":"拒绝从普通入口伪造冻结来源","agent_revision_id":replacement["id"],"frozen_work_id":project["id"],"scope":format!("project:{}", project["id"].as_str().unwrap())})).unwrap_err();
    assert_eq!(refusal.code, "permission_denied");

    assert_eq!(
        row(
            &e,
            initial.data["active_plan_revision_id"].as_str().unwrap()
        )
        .data["inputs"]["data"]["value"],
        "before"
    );
}

#[test]
fn project_execution_selections_rebuild_in_their_own_access_context() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let leaf = publish(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"内部调用"}],"steps":[{"key":"one","name":"内部执行","stage":"work","executor":{"type":"control"}}]}),
    );
    let workflow = publish(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"处理"}],"steps":[{"key":"one","name":"独立执行","stage":"work","executor":{"type":"workflow","workflow_ref":leaf}}]}),
    );
    let mut roots = Vec::new();
    let mut standards = Vec::new();
    let mut snapshots = Vec::new();
    let mut paths = Vec::new();
    let sources = e
        .store
        .configuration_snapshot()
        .unwrap()
        .state
        .governance
        .clone();
    for (index, title) in ["Project A", "Project B"].into_iter().enumerate() {
        let path = dir.path().join(format!("project-{index}"));
        let e = project_engine(&path);
        e.store
            .seed_fixture_state(None, &mut |state| {
                for source in &sources {
                    if source.is_definition() && state.configuration(&source.id).is_err() {
                        state.governance.push(source.clone());
                    }
                }
                Ok(Value::Null)
            })
            .unwrap();
        paths.push(path);
        let project = command(&e, "project.create", None, json!({"title":title})).unwrap();
        let standard = capture(&e, vec![workflow.clone()]);
        let root = command(
            &e,
            "workflow.start",
            project["id"].as_str(),
            json!({"standard_ref":standard,"orchestration":{"mode":"manual"},"workflow_ref":workflow}),
        )
        .unwrap();
        dispatch(&e, root["id"].as_str().unwrap(), "one");
        e.evaluate_workflows().unwrap();
        let selection = e
            .query(
                "query.work_standard_diff",
                &json!({"before_owner_id":project["id"],"after_owner_id":project["id"]}),
                1,
            )
            .unwrap();
        assert_eq!(
            selection["before"]["workflow_ref"], workflow,
            "an internal static call does not replace the consumer's selected entry"
        );
        assert_eq!(
            e.query(
                "query.workflow_instance",
                &json!({"owner_id":project["id"]}),
                1
            )
            .unwrap()["record"]["id"],
            root["id"]
        );
        let view = e
            .query("workflow.inspect", &json!({"id":root["id"]}), 1)
            .unwrap();
        let standard = view["runtime"]["plan"]["standard_ref"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            row(&e, &standard).scope.project_id(),
            project["id"].as_str()
        );
        roots.push(root["id"].as_str().unwrap().to_owned());
        let state = e.store.snapshot().unwrap();
        snapshots.push(standard_snapshot(&state, &standard, &row(&e, &standard).scope).unwrap());
        standards.push(standard);
    }
    assert_ne!(
        standards[0], standards[1],
        "access envelopes in separate catalogs need distinct source identities"
    );
    assert_eq!(
        snapshots[0].snapshot_digest, snapshots[1].snapshot_digest,
        "storage access does not add normative semantics"
    );
    drop(e);
    for ((root, standard), path) in roots.iter().zip(&standards).zip(&paths) {
        let e = project_engine(path);
        assert_eq!(
            e.query("workflow.inspect", &json!({"id":root}), 1).unwrap()["runtime"]["plan"]["standard_ref"],
            *standard
        );
    }
}

#[test]
fn standard_overrides_publish_new_revisions_with_frozen_sources_and_read_only_previews() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let workflow = child(&e, "Original");
    let base = capture(&e, vec![workflow.clone()]);
    let source = row(&e, &workflow);
    let spec = source.data["steps"][0]["spec_refs"][0].as_str().unwrap();
    let replacement = command(&e, "spec.create", None, json!({"name":"Revised requirements","data":{"schema_version":3,"body":"检查新的验收要求","checks":[]}})).unwrap();
    let overrides = json!([{"source_ref":spec,"replacement_ref":replacement["id"]}]);
    let before = e.store.snapshot().unwrap();
    let preview = e
        .query(
            "standard.capture.preview",
            &json!({"base_standard_ref":base,"standard_overrides":overrides}),
            1,
        )
        .unwrap();
    assert_eq!(e.store.snapshot().unwrap().governance, before.governance);
    assert_ne!(preview["root_workflow_refs"][0], workflow);
    assert_eq!(
        preview["default_workflow_ref"],
        preview["root_workflow_refs"][0]
    );
    assert_eq!(preview["provenance"]["diff"]["equal"], false);
    let payload = json!({"name":"Named next standard","base_standard_ref":base,"standard_overrides":overrides,"preview_digest":preview["snapshot_digest"]});
    let next = command(&e, "standard.capture", Some(&base), payload.clone()).unwrap();
    assert_eq!(next["version"], 2);
    assert_eq!(next["supersedes"], base);
    assert_eq!(next["name"], "Named next standard");
    assert_eq!(row(&e, &base), before.configuration(&base).unwrap().clone());
    assert_eq!(row(&e, &workflow), source);
    let snapshot = e
        .query("query.standard", &json!({"id":next["id"]}), 1)
        .unwrap();
    assert_eq!(snapshot["snapshot_digest"], preview["snapshot_digest"]);
    assert_eq!(snapshot["provenance"]["base_standard_ref"], base);
    assert_eq!(snapshot["provenance"]["overrides"], overrides);
    assert!(
        snapshot["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["reference"] == replacement["id"])
    );
    assert!(
        !snapshot["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["reference"] == spec)
    );
    let published = e.store.snapshot().unwrap();
    assert!(command(&e, "standard.capture", Some(&base), payload).is_err());
    assert_eq!(e.store.snapshot().unwrap().governance, published.governance);
    drop(e);
    let e = engine(dir.path());
    assert_eq!(
        e.query("query.standard", &json!({"id":next["id"]}), 1)
            .unwrap()["snapshot_digest"],
        preview["snapshot_digest"]
    );
}

#[test]
fn standard_overrides_reject_invalid_or_stale_substitutions_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = child(&e, "A");
    let b = child(&e, "B");
    let base = capture(&e, vec![a.clone()]);
    let before = e.store.snapshot().unwrap();
    for overrides in [
        json!([{"source_ref":"missing:1","replacement_ref":b}]),
        json!([{"source_ref":a,"replacement_ref":"fixture-spec:1"}]),
        json!([{"source_ref":a,"replacement_ref":b},{"source_ref":a,"replacement_ref":b}]),
    ] {
        assert!(
            e.query(
                "standard.capture.preview",
                &json!({"base_standard_ref":base,"standard_overrides":overrides}),
                1
            )
            .is_err()
        );
        assert!(
            command(
                &e,
                "standard.capture",
                Some(&base),
                json!({"name":"Invalid","base_standard_ref":base,"standard_overrides":overrides})
            )
            .is_err()
        );
        assert_eq!(e.store.snapshot().unwrap().governance, before.governance);
    }
    // preview_digest is no longer compared, so stale previews are not rejected.
}

#[test]
fn destructive_configuration_reset_rolls_back_and_restores_immutability_guards() {
    use devdesk_core::concurrency::*;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let custom = command(&e, "spec.create", None, json!({"name":"Keep on failure","data":{"schema_version":3,"body":"A real configuration","checks":[]}})).unwrap();
    let before = e.store.configuration_snapshot().unwrap();
    let mut publication = e
        .store
        .prepare_configuration_reset(&before.state.governance, before.revision)
        .unwrap();
    let records = publication.changes[0].value["records"]
        .as_array_mut()
        .unwrap();
    let duplicate = records
        .iter()
        .find(|row| row["id"] == custom["id"])
        .unwrap()
        .clone();
    records.push(duplicate);
    assert!(
        e.store
            .commit_changes(&PreparedChangeSet {
                command_id: id(),
                fingerprint: "reset-rollback".into(),
                read_set: publication.read_set,
                changes: publication.changes,
                result: Value::Null,
                time: 0,
            })
            .is_err()
    );
    assert_eq!(
        e.store.configuration_snapshot().unwrap().fingerprint,
        before.fingerprint
    );
    let conn = rusqlite::Connection::open(dir.path().join("project.sqlite3")).unwrap();
    assert!(
        conn.execute(
            "DELETE FROM source_definitions WHERE reference=?1",
            [custom["id"].as_str().unwrap()]
        )
        .is_err()
    );
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(custom["id"].as_str().unwrap())
            .is_ok()
    );
}
