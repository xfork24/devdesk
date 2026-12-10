//! Integration tests for N-9: kernel platform tool `entities.create` (`builtin-tool-entities-create:1`).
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
use std::{collections::BTreeMap, sync::Arc};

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

struct SampleEntityReader {
    specs: BTreeMap<String, ports::DomainEntityTypeSpec>,
}

impl SampleEntityReader {
    fn new() -> Self {
        let mut specs = BTreeMap::new();
        specs.insert(
            "sample.parent:1".into(),
            ports::DomainEntityTypeSpec {
                package_digest: "sample-digest-v1".into(),
                schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["title"],
                    "properties": {
                        "title": { "type": "string", "minLength": 1 }
                    }
                }),
                relations: BTreeMap::new(),
                indexes: Vec::new(),
                artifact_fields: Vec::new(),
            },
        );
        let mut child_relations = BTreeMap::new();
        child_relations.insert(
            "parent".into(),
            DomainRelation {
                target: "sample.parent:1".into(),
                min_items: 1,
                max_items: 1,
            },
        );
        specs.insert(
            "sample.child:1".into(),
            ports::DomainEntityTypeSpec {
                package_digest: "sample-digest-v1".into(),
                schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["title", "order"],
                    "properties": {
                        "title": { "type": "string", "minLength": 1 },
                        "order": { "type": "integer", "minimum": 1 }
                    }
                }),
                relations: child_relations,
                indexes: Vec::new(),
                artifact_fields: Vec::new(),
            },
        );
        Self { specs }
    }
}

impl ports::DomainReader for SampleEntityReader {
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

fn setup_engine() -> (tempfile::TempDir, Engine, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let project_id = id();
    let store = Arc::new(SqliteStore::open_project(dir.path(), &project_id).unwrap());
    let mut engine = Engine::new(
        store,
        Arc::new(FileArtifacts::new(dir.path().into())),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(NativeTools::new(dir.path()).unwrap()));
    engine.domain_reader = Some(Arc::new(SampleEntityReader::new()));
    engine.bootstrap().unwrap();

    engine
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({ "title": "Entities Create Test" }),
            },
        )
        .unwrap();

    let spec = make_record(
        "spec",
        "sample-spec-object",
        Scope::global(),
        "Object spec",
        1,
        json!({
            "schema_version": 3,
            "body": "# Sample object delivery specification\n",
            "checks": [{
                "key": "created-list",
                "name": "Created list present",
                "instructions": "Result must list created entities.",
                "evidence_required": true
            }]
        }),
        BTreeMap::new(),
    );
    let mut delivery_refs = BTreeMap::new();
    delivery_refs.insert("spec_refs".into(), json!(["sample-spec-object:1"]));
    let delivery = make_record(
        "delivery_type",
        "sample-delivery-object",
        Scope::global(),
        "Object delivery",
        1,
        json!({
            "body": "json",
            "format": "json",
            "content_schema": { "type": "object" }
        }),
        delivery_refs,
    );
    engine.adopt_domain_sources(&[spec, delivery]).unwrap();

    let parent_id = id();
    engine
        .write_domain_entity(
            "sample-digest-v1",
            &BTreeMap::new(),
            &Command {
                command_id: id(),
                target: Some(parent_id.clone()),
                expected_revision: Some(0),
                payload: json!({
                    "type_ref": "sample.parent:1",
                    "data": { "title": "Parent Initiative" },
                    "relations": {}
                }),
            },
            &InvocationContext::human(Some(project_id.clone())),
        )
        .unwrap();

    (dir, engine, project_id, parent_id)
}

fn install_workflow(engine: &Engine, identity: &str, items: Value) -> String {
    let wf = make_record(
        "workflow",
        identity,
        Scope::global(),
        "Create Child Entities",
        1,
        json!({
            "schema_version": 6,
            "inputs": {
                "parent": { "delivery_ref": "sample-delivery-object:1", "required": true }
            },
            "stages": [{ "key": "plan", "name": "Plan" }],
            "steps": [{
                "key": "create",
                "name": "Batch Create Children",
                "stage": "plan",
                "executor": {
                    "type": "tool",
                    "tool_ref": "builtin-tool-entities-create:1",
                    "arguments": {
                        "items": { "type": "constant", "value": items }
                    }
                },
                "outputs": {
                    "result": { "delivery_ref": "sample-delivery-object:1" }
                }
            }],
            "outputs": {
                "created": { "step": "create", "port": "result" }
            },
            "completion": { "op": "outcome", "step": "create", "outcome": "succeeded" }
        }),
        BTreeMap::new(),
    );
    let wf_ref = wf.id.clone();
    engine.adopt_domain_sources(&[wf]).unwrap();
    wf_ref
}

fn start_and_drive(engine: &Engine, parent_id: &str, wf_ref: &str) -> Value {
    let binding = DomainWorkflowBinding {
        digest: "sample-digest-v1".into(),
        owner_type: "sample.parent:1".into(),
        input: "parent".into(),
        outputs: BTreeMap::new(),
    };
    let started = engine
        .start_domain_workflow(
            &Command {
                command_id: id(),
                target: Some(parent_id.into()),
                expected_revision: Some(1),
                payload: json!({
                    "workflow_ref": wf_ref,
                    "orchestration": { "mode": "rust" },
                    "inputs": {}
                }),
            },
            &binding,
        )
        .unwrap();
    let root_id = started["id"].as_str().unwrap().to_owned();
    for _ in 0..12 {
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
            result.unwrap();
        }
        engine.drive_platform_tools().unwrap();
        let inst = engine
            .store
            .snapshot()
            .unwrap()
            .configuration(&root_id)
            .unwrap()
            .data
            .clone();
        if matches!(
            inst["status"].as_str(),
            Some("completed" | "failed" | "cancelled")
        ) {
            return inst;
        }
    }
    engine
        .store
        .snapshot()
        .unwrap()
        .configuration(&root_id)
        .unwrap()
        .data
        .clone()
}

#[test]
fn entities_create_batch_expands_owner_writes_origin_and_blocks_manual_overwrite() {
    let (_dir, engine, project_id, parent_id) = setup_engine();
    let wf_ref = install_workflow(
        &engine,
        "sample-wf-create-children",
        json!([
            {
                "key": "first",
                "type_ref": "sample.child:1",
                "data": { "title": "Child 1", "order": 1 },
                "relations": { "parent": ["$owner"] }
            },
            {
                "key": "second",
                "type_ref": "sample.child:1",
                "data": { "title": "Child 2", "order": 2 },
                "relations": { "parent": ["$owner"] }
            }
        ]),
    );

    let inst = start_and_drive(&engine, &parent_id, &wf_ref);
    assert_eq!(inst["status"], "completed", "workflow must succeed: {inst}");

    let page = engine
        .domain_entities(EntityQuery {
            types: vec!["sample.child:1".into()],
            after: None,
            limit: 10,
        })
        .unwrap();
    let records = page["records"].as_array().unwrap();
    assert_eq!(records.len(), 2, "both children must be persisted");

    for child in records {
        assert_eq!(child["type_ref"], "sample.child:1");
        assert_eq!(child["revision"], 1);
        assert_eq!(child["relations"]["parent"], json!([parent_id]));
        assert_eq!(child["origin"]["owner_id"], parent_id);
        assert_eq!(child["origin"]["root_id"], inst["root_instance_id"]);
        assert!(child["origin"]["execution_id"].as_str().is_some());
        assert!(child["origin"]["tool_call_id"].as_str().is_some());
        let child_id = child["id"].as_str().unwrap();
        let parsed = uuid::Uuid::parse_str(child_id).unwrap();
        assert_eq!(
            parsed.get_version_num(),
            5,
            "derived ID must be RFC 4122 v5"
        );
    }

    // Manual domain.entity.put must be refused for entities with workflow origin.
    let first_id = records[0]["id"].as_str().unwrap().to_owned();
    let mut child_rules = BTreeMap::new();
    child_rules.insert(
        "parent".into(),
        DomainRelation {
            target: "sample.parent:1".into(),
            min_items: 1,
            max_items: 1,
        },
    );
    let err = engine
        .write_domain_entity(
            "sample-digest-v1",
            &child_rules,
            &Command {
                command_id: id(),
                target: Some(first_id),
                expected_revision: Some(1),
                payload: json!({
                    "type_ref": "sample.child:1",
                    "data": { "title": "Tampered", "order": 99 },
                    "relations": { "parent": [parent_id] }
                }),
            },
            &InvocationContext::human(Some(project_id)),
        )
        .unwrap_err();
    assert_eq!(err.code, "blocked");
}

#[test]
fn entities_create_is_atomic_and_rejects_schema_relation_unknown_type_and_duplicate_key() {
    let cases = vec![
        (
            "unknown-type",
            json!([
                {
                    "key": "good",
                    "type_ref": "sample.child:1",
                    "data": { "title": "Valid", "order": 1 },
                    "relations": { "parent": ["$owner"] }
                },
                {
                    "key": "bad",
                    "type_ref": "sample.nonexistent:1",
                    "data": { "title": "Nope" }
                }
            ]),
        ),
        (
            "schema-violation",
            json!([
                {
                    "key": "good",
                    "type_ref": "sample.child:1",
                    "data": { "title": "Valid", "order": 1 },
                    "relations": { "parent": ["$owner"] }
                },
                {
                    "key": "bad",
                    "type_ref": "sample.child:1",
                    "data": { "title": "Missing Order" },
                    "relations": { "parent": ["$owner"] }
                }
            ]),
        ),
        (
            "missing-required-relation",
            json!([
                {
                    "key": "bad",
                    "type_ref": "sample.child:1",
                    "data": { "title": "No Parent", "order": 1 },
                    "relations": {}
                }
            ]),
        ),
        (
            "duplicate-key",
            json!([
                {
                    "key": "dup",
                    "type_ref": "sample.child:1",
                    "data": { "title": "First", "order": 1 },
                    "relations": { "parent": ["$owner"] }
                },
                {
                    "key": "dup",
                    "type_ref": "sample.child:1",
                    "data": { "title": "Second", "order": 2 },
                    "relations": { "parent": ["$owner"] }
                }
            ]),
        ),
    ];

    for (name, items) in cases {
        let (_dir, engine, _project_id, parent_id) = setup_engine();
        let wf_ref = install_workflow(&engine, &format!("sample-wf-{name}"), items);
        let inst = start_and_drive(&engine, &parent_id, &wf_ref);
        assert_eq!(
            inst["status"], "failed",
            "case {name} must fail rather than complete: {inst}"
        );
        let page = engine
            .domain_entities(EntityQuery {
                types: vec!["sample.child:1".into()],
                after: None,
                limit: 10,
            })
            .unwrap();
        assert_eq!(
            page["records"].as_array().unwrap().len(),
            0,
            "case {name} must commit zero entities on batch failure"
        );
    }
}
