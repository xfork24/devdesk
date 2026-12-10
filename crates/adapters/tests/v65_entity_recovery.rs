//! Integration test for v65 project DB: domain_entity-owned workflows,
//! entities.create, host restart recovery, cancel, rework, and concurrent entity commits.
#[path = "../../../tests/support/control.rs"]
mod control_fixture;
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
#[path = "../../../tests/support/workflow_intents.rs"]
mod workflow_intents;

use devdesk_adapters::{FileArtifacts, SqliteStore, integrations::NativeTools};
use devdesk_core::{
    Command, DomainRelation, DomainWorkflowBinding, Engine, EntityQuery, InvocationContext, ports,
};
use devdesk_domain::{ConfigurationRecord, Result, Scope, err};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, sync::Arc};

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn make_record(
    kind: &str,
    identity: &str,
    scope: Scope,
    name: &str,
    version: u64,
    data: Value,
    refs: BTreeMap<String, Value>,
) -> ConfigurationRecord {
    let content_hash = devdesk_domain::content_digest(&refs, &data);
    ConfigurationRecord {
        id: format!("{identity}:{version}"),
        r#type: kind.into(),
        definition_id: identity.into(),
        scope,
        name: name.into(),
        version,
        revision: 1,
        supersedes: None,
        created_at: 0,
        data,
        refs,
        content_hash,
        immutable: true,
    }
}

struct RecoveryEntityReader {
    specs: BTreeMap<String, ports::DomainEntityTypeSpec>,
}

impl RecoveryEntityReader {
    fn new() -> Self {
        let mut specs = BTreeMap::new();
        specs.insert(
            "software-development.feature:1".into(),
            ports::DomainEntityTypeSpec {
                package_digest: "recovery-digest-v1".into(),
                schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["title"],
                    "properties": {
                        "title": { "type": "string", "minLength": 1 },
                        "initial_requirement": { "type": "string" }
                    }
                }),
                relations: BTreeMap::new(),
                indexes: Vec::new(),
                artifact_fields: Vec::new(),
            },
        );
        let mut task_relations = BTreeMap::new();
        task_relations.insert(
            "feature".into(),
            DomainRelation {
                target: "software-development.feature:1".into(),
                min_items: 1,
                max_items: 1,
            },
        );
        specs.insert(
            "software-development.task:1".into(),
            ports::DomainEntityTypeSpec {
                package_digest: "recovery-digest-v1".into(),
                schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["title"],
                    "properties": {
                        "title": { "type": "string", "minLength": 1 },
                        "order": { "type": "integer", "minimum": 1 }
                    }
                }),
                relations: task_relations,
                indexes: Vec::new(),
                artifact_fields: Vec::new(),
            },
        );
        Self { specs }
    }
}

impl ports::DomainReader for RecoveryEntityReader {
    fn read(&self, _project: &str, handler: &str, _input: Value) -> Result<Value> {
        Err(err("not_found", format!("unexpected handler {handler}")))
    }

    fn entity_type(
        &self,
        _project: &str,
        type_ref: &str,
    ) -> Result<Option<ports::DomainEntityTypeSpec>> {
        Ok(self.specs.get(type_ref).cloned())
    }
}

fn open_engine(root: &Path, project_id: &str) -> Engine {
    let store = Arc::new(SqliteStore::open_project(root, project_id).unwrap());
    let mut engine = Engine::new(
        store,
        Arc::new(FileArtifacts::new(root.into())),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(NativeTools::new(root).unwrap()));
    engine.domain_reader = Some(Arc::new(RecoveryEntityReader::new()));
    engine.bootstrap().unwrap();
    runtime::bind_default_permissions(&engine);
    engine
}

fn seed_workflow(engine: &Engine, project_id: &str, wf_identity: &str, document: Value) -> String {
    let scope = Scope::project(project_id);
    let delivery_id = format!("recovery.delivery-{wf_identity}:1");
    let spec_id = format!("recovery.spec-{wf_identity}:1");
    let wf_id = format!("{wf_identity}:1");
    let spec = make_record(
        "spec",
        &format!("recovery.spec-{wf_identity}"),
        scope.clone(),
        "Recovery Spec",
        1,
        json!({
            "schema_version": 3,
            "body": "Recovery test spec",
            "checks": [{
                "key": "recovery-check",
                "name": "Recovery output valid",
                "instructions": "Result must be a valid JSON object.",
                "evidence_required": false
            }]
        }),
        BTreeMap::new(),
    );
    let delivery = make_record(
        "delivery_type",
        &format!("recovery.delivery-{wf_identity}"),
        scope.clone(),
        "Recovery Delivery",
        1,
        json!({"format": "json", "content_schema": {"type": "object"}}),
        BTreeMap::from([("spec_refs".into(), json!([spec_id]))]),
    );
    let wf = make_record(
        "workflow",
        wf_identity,
        scope,
        "Recovery Workflow",
        1,
        document,
        BTreeMap::new(),
    );
    engine
        .store
        .seed_fixture_state(None, &mut |state| {
            state.governance.push(spec.clone());
            state.governance.push(delivery.clone());
            state.governance.push(wf.clone());
            Ok(Value::Null)
        })
        .unwrap();
    let _ = delivery_id;
    wf_id
}

fn drive_steps(engine: &Engine, rounds: usize) {
    for _ in 0..rounds {
        control_fixture::evaluate(engine).unwrap();
        for intent in engine.pending_workflow_intents().unwrap() {
            let method = intent.data["method"].as_str().unwrap();
            let c: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
            let original_fingerprint = devdesk_core::command_fingerprint(method, &c);
            let result = if method == "workflow.tool.execute" {
                let request = engine.configured_platform_request(&c).unwrap().unwrap();
                engine.enqueue_platform_tool(&c, &request)
            } else {
                workflow_intents::execute(engine, method, c, &original_fingerprint)
            };
            engine.observe_workflow_intent(&intent, &result).unwrap();
            let _ = result;
        }
        engine.drive_platform_tools().unwrap();
    }
}

#[test]
fn v65_domain_entity_workflow_survives_restart_rework_cancel_and_concurrent_commits() {
    let dir = tempfile::tempdir().unwrap();
    let project_id = id();
    let engine = open_engine(dir.path(), &project_id);

    // 1. Verify v65 schema invariants directly on SQLite: version=65, no features/tasks tables.
    let db_path = dir
        .path()
        .join("projects")
        .join(&project_id)
        .join("project.sqlite3");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        let version: u64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 65);
        let legacy: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name IN ('features','tasks')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            legacy, 0,
            "v65 DB must not contain legacy features/tasks tables"
        );
    }

    // Create project row so WorkOwnerFacts and workflow execution operate on this project.
    engine
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({ "title": "v65 Recovery Project" }),
            },
        )
        .unwrap();

    // 2. Write parent feature entity and verify optimistic concurrency (CAS) on concurrent commits.
    let feature_id = id();
    let created = engine
        .write_domain_entity(
            "recovery-digest-v1",
            &BTreeMap::new(),
            &Command {
                command_id: id(),
                target: Some(feature_id.clone()),
                expected_revision: Some(0),
                payload: json!({
                    "type_ref": "software-development.feature:1",
                    "data": {"title": "v65 Feature", "initial_requirement": "Initial req"},
                    "relations": {},
                }),
            },
            &InvocationContext::human(Some(project_id.clone())),
        )
        .unwrap();
    assert_eq!(created["revision"], 1);

    // Concurrent updates against revision 1: first wins (rev 2), second with stale rev 1 fails.
    let updated = engine
        .write_domain_entity(
            "recovery-digest-v1",
            &BTreeMap::new(),
            &Command {
                command_id: id(),
                target: Some(feature_id.clone()),
                expected_revision: Some(1),
                payload: json!({
                    "type_ref": "software-development.feature:1",
                    "data": {"title": "v65 Feature Updated", "initial_requirement": "Initial req"},
                    "relations": {},
                }),
            },
            &InvocationContext::human(Some(project_id.clone())),
        )
        .unwrap();
    assert_eq!(updated["revision"], 2);
    let conflict = engine
        .write_domain_entity(
            "recovery-digest-v1",
            &BTreeMap::new(),
            &Command {
                command_id: id(),
                target: Some(feature_id.clone()),
                expected_revision: Some(1),
                payload: json!({
                    "type_ref": "software-development.feature:1",
                    "data": {"title": "Stale Writer", "initial_requirement": "Stale"},
                    "relations": {},
                }),
            },
            &InvocationContext::human(Some(project_id.clone())),
        )
        .unwrap_err();
    assert_eq!(conflict.code, "revision_conflict", "{conflict}");

    // 3. Start a domain_entity-owned workflow that creates child entities via entities.create
    //    and then pauses at a second human-confirmed step so we can test restart + rework + cancel.
    let wf_id = seed_workflow(
        &engine,
        &project_id,
        "recovery.workflow-feature",
        json!({
            "schema_version": 6,
            "inputs": {
                "feature": {"delivery_ref": "recovery.delivery-recovery.workflow-feature:1", "required": true}
            },
            "stages": [{"key": "plan", "name": "Plan"}],
            "steps": [
                {
                    "key": "spawn_tasks",
                    "name": "Spawn child tasks",
                    "stage": "plan",
                    "dependencies": [],
                    "inputs": {},
                    "outputs": {"result": {"delivery_ref": "recovery.delivery-recovery.workflow-feature:1"}},
                    "executor": {
                        "type": "tool",
                        "tool_ref": "builtin-tool-entities-create:1",
                        "arguments": {
                            "type_ref": {"type": "constant", "value": "software-development.task:1"},
                            "relations": {"type": "constant", "value": {"feature": [feature_id]}},
                            "items": {
                                "type": "constant",
                                "value": [
                                    {"title": "Task One", "order": 1},
                                    {"title": "Task Two", "order": 2}
                                ]
                            }
                        }
                    }
                },
                {
                    "key": "gate_step",
                    "name": "Complete after review",
                    "stage": "plan",
                    "dependencies": ["spawn_tasks"],
                    "confirmation": "human",
                    "inputs": {},
                    "outputs": {"result": {"delivery_ref": "recovery.delivery-recovery.workflow-feature:1"}},
                    "executor": {
                        "type": "tool",
                        "tool_ref": "builtin-tool-entities-create:1",
                        "arguments": {
                            "type_ref": {"type": "constant", "value": "software-development.task:1"},
                            "relations": {"type": "constant", "value": {"feature": [feature_id]}},
                            "items": {
                                "type": "constant",
                                "value": [{"title": "Task Three", "order": 3}]
                            }
                        }
                    }
                }
            ]
        }),
    );

    let binding = DomainWorkflowBinding {
        digest: "recovery-digest-v1".into(),
        owner_type: "software-development.feature:1".into(),
        input: "feature".into(),
        outputs: BTreeMap::new(),
    };
    let run = engine
        .start_domain_workflow(
            &Command {
                command_id: id(),
                target: Some(feature_id.clone()),
                expected_revision: Some(2),
                payload: json!({
                    "workflow_ref": wf_id,
                    "orchestration": {"mode": "rust"},
                }),
            },
            &binding,
        )
        .unwrap();
    let instance_id = run["id"].as_str().unwrap().to_owned();

    // Drive until spawn_tasks completes and gate_step is waiting_confirmation.
    drive_steps(&engine, 8);
    let before_restart = engine
        .query("workflow.inspect", &json!({"id": instance_id}), 4)
        .unwrap();
    assert_eq!(
        before_restart["runtime"]["steps"][0]["status"], "completed",
        "{before_restart}"
    );

    // 4. Simulate host restart: drop engine & store, reopen from SQLite.
    drop(engine);
    let reopened = open_engine(dir.path(), &project_id);

    let tasks = reopened
        .domain_entities(EntityQuery {
            types: vec!["software-development.task:1".into()],
            after: None,
            limit: 10,
        })
        .unwrap();
    assert!(tasks["records"].as_array().unwrap().len() >= 2);

    let after_restart = reopened
        .query("workflow.inspect", &json!({"id": instance_id}), 4)
        .unwrap();
    assert_eq!(
        after_restart["runtime"]["steps"][0]["status"], "completed",
        "{after_restart}"
    );
    let first_round_output = after_restart["runtime"]["steps"][0]["outputs"]["result"].clone();
    assert!(first_round_output.is_string());

    // 5. Rework spawn_tasks after restart and verify prior history + new round survive.
    let reworked = reopened
        .execute(
            "workflow.step.rework",
            Command {
                command_id: id(),
                target: Some(instance_id.clone()),
                expected_revision: Some(after_restart["record"]["revision"].as_u64().unwrap()),
                payload: json!({
                    "step": "spawn_tasks",
                    "reason": "v65 post-restart rework verification",
                    "plan_revision_id": after_restart["runtime"]["active_plan_revision_id"],
                    "control_version": after_restart["runtime"]["control_version"],
                }),
            },
        )
        .unwrap();
    assert_eq!(reworked["accepted"], true, "{reworked}");
    assert_eq!(reworked["execution"]["round"], 2, "{reworked}");
    drive_steps(&reopened, 8);
    let after_rework = reopened
        .query("workflow.inspect", &json!({"id": instance_id}), 4)
        .unwrap();
    assert_eq!(
        after_rework["runtime"]["steps"][0]["round"], 2,
        "{after_rework}"
    );
    assert_eq!(
        after_rework["runtime"]["steps"][0]["status"], "completed",
        "{after_rework}"
    );
    // Prior round output record remains readable in frozen history.
    assert!(
        reopened
            .store
            .snapshot()
            .unwrap()
            .configuration(first_round_output.as_str().unwrap())
            .is_ok()
    );

    // 6. Cancel the running domain_entity-owned workflow cleanly and verify persistence across restart.
    reopened
        .execute(
            "workflow.cancel",
            Command {
                command_id: id(),
                target: Some(instance_id.clone()),
                expected_revision: Some(after_rework["record"]["revision"].as_u64().unwrap()),
                payload: json!({
                    "reason": "v65 cancel verification",
                    "plan_revision_id": after_rework["runtime"]["active_plan_revision_id"],
                    "control_version": after_rework["runtime"]["control_version"],
                }),
            },
        )
        .unwrap();
    drive_steps(&reopened, 4);
    drop(reopened);

    let final_engine = open_engine(dir.path(), &project_id);
    let final_view = final_engine
        .query("workflow.inspect", &json!({"id": instance_id}), 4)
        .unwrap();
    assert_eq!(final_view["runtime"]["status"], "cancelled", "{final_view}");
}
