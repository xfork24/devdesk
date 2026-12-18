//! Project standards are immutable effective graphs, with frozen consumers and durable provenance.
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
use devdesk_adapters::{FileArtifacts, SqliteStore, integrations::NativeTools};
use devdesk_core::*;
use devdesk_domain::*;
use serde_json::{Value, json};
use std::sync::Arc;

fn engine(path: &std::path::Path) -> Engine {
    engine_with_store(path, SqliteStore::open_fixture(path).unwrap())
}
fn global_engine(path: &std::path::Path) -> Engine {
    engine_with_store(path, SqliteStore::open(path).unwrap())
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
    e
}
fn cmd(e: &Engine, method: &str, target: Option<&str>, payload: Value) -> Result<Value> {
    let s = e.store.snapshot()?;
    let rev = target.and_then(|id| {
        s.configuration(id)
            .ok()
            .map(|r| r.revision)
            .or_else(|| s.projects.iter().find(|r| r.id == id).map(|r| r.revision))
    });
    e.execute(
        method,
        Command {
            command_id: id(),
            target: target.map(str::to_owned),
            expected_revision: rev,
            payload,
        },
    )
}
fn select(defaults: &Value, overrides: Value) -> Value {
    json!({"test_configuration":runtime::fixture_test_configuration(),"standard_ref":defaults["standard_ref"],"standard_overrides":overrides,
        "role_agent_bindings":defaults["role_agent_bindings"],"harness_permission_ref":defaults["harness_permission_ref"],
        "orchestrator_role_ref":defaults["orchestrator_role_ref"]})
}

fn source_hashes(state: ProjectState) -> std::collections::BTreeMap<Id, String> {
    state
        .governance
        .into_iter()
        .filter(|r| r.is_definition() || r.r#type == "standard_derivation")
        .map(|r| (r.id, r.content_hash))
        .collect()
}

#[test]
fn selecting_an_existing_standard_without_overrides_reuses_it_without_deriving_sources() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let project = cmd(
        &e,
        "project.create",
        None,
        json!({"title":"Reuse standard"}),
    )
    .unwrap();
    let pid = project["id"].as_str().unwrap();
    let defaults = e.configuration_defaults(Some(pid)).unwrap();
    let before = source_hashes(e.store.snapshot().unwrap());
    let preview = e.query("query.project_standard_preview", &json!({"project_id":pid,"standard_ref":defaults["standard_ref"],"harness_permission_ref":defaults["harness_permission_ref"]}), 4).unwrap();
    assert_eq!(preview["standard_ref"], defaults["standard_ref"]);
    assert_eq!(preview["default_workflow_ref"], defaults["workflow_ref"]);
    assert_eq!(preview["provenance"]["diff"]["equal"], true);
    assert_eq!(source_hashes(e.store.snapshot().unwrap()), before);
    for explicit_overrides in [false, true] {
        let mut selection = select(&defaults, json!([]));
        if !explicit_overrides {
            selection
                .as_object_mut()
                .unwrap()
                .remove("standard_overrides");
        }
        selection["standard_preview_hash"] = preview["preview_hash"].clone();
        let saved = cmd(&e, "project.configuration.update", Some(pid), selection).unwrap();
        assert_eq!(saved["data"]["standard_ref"], defaults["standard_ref"]);
        assert_eq!(saved["data"]["workflow_ref"], defaults["workflow_ref"]);
        assert_eq!(
            saved["data"]["harness_permission_ref"],
            defaults["harness_permission_ref"]
        );
        assert_eq!(source_hashes(e.store.snapshot().unwrap()), before);
    }
}

#[test]
fn project_override_rewrites_the_graph_and_permissions_without_changing_frozen_features() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let project = cmd(
        &e,
        "project.create",
        None,
        json!({"title":"Project standard"}),
    )
    .unwrap();
    let pid = project["id"].as_str().unwrap();
    let defaults = e.configuration_defaults(Some(pid)).unwrap();
    let base = defaults["standard_ref"].as_str().unwrap();
    let original = e.store.snapshot().unwrap();
    assert_eq!(
        standard_default_workflow(&original, base, &Scope::project(pid)).unwrap(),
        defaults["workflow_ref"]
    );
    let mut first = select(&defaults, json!([]));
    first["orchestration"] = json!({"mode":"agent"});
    let first = cmd(&e, "project.configuration.update", Some(pid), first).unwrap();
    assert_eq!(first["data"]["manager_turn_timeout_minutes"], 30);
    let old_standard = first["data"]["standard_ref"].as_str().unwrap();
    assert_eq!(old_standard, base);
    let fid = id();
    e.write_domain_entity(
        "fixture-digest",
        &Default::default(),
        &Command {
            command_id: id(),
            target: Some(fid.clone()),
            expected_revision: Some(0),
            payload: json!({
                "type_ref": "software-development.feature:1",
                "data": {"title": "Frozen", "initial_requirement": "保持原规范"},
                "relations": {},
            }),
        },
        &InvocationContext::human(Some(pid.into())),
    )
    .unwrap();
    let binding = DomainWorkflowBinding {
        digest: "fixture-digest".into(),
        owner_type: "software-development.feature:1".into(),
        input: "feature".into(),
        outputs: Default::default(),
    };
    e.start_domain_workflow(
        &Command {
            command_id: id(),
            target: Some(fid.clone()),
            expected_revision: Some(1),
            payload: json!({
                "standard_ref": old_standard,
                "workflow_ref": defaults["workflow_ref"],
                "role_agent_bindings": defaults["role_agent_bindings"],
            }),
        },
        &binding,
    )
    .unwrap();
    let old_root = e
        .store
        .snapshot()
        .unwrap()
        .governance
        .into_iter()
        .find(|r| r.r#type == "workflow_instance" && r.data["owner_id"] == fid)
        .unwrap();
    let old_spec = original
        .configuration("software-development.spec-stage-prd:6")
        .unwrap();
    let mut data = old_spec.data.clone();
    data["body"] = json!(format!(
        "{}\n项目新增检查要求。",
        data["body"].as_str().unwrap()
    ));
    let revised = cmd(
        &e,
        "spec.create",
        None,
        json!({"name":"Project PRD requirements","data":data}),
    )
    .unwrap();
    let overrides = json!([{"source_ref":old_spec.id,"replacement_ref":revised["id"]}]);
    let before_preview = e.store.snapshot().unwrap();
    let preview = e.query("query.project_standard_preview", &json!({"project_id":pid,"standard_ref":base,"standard_overrides":overrides,"harness_permission_ref":defaults["harness_permission_ref"]}), 4).unwrap();
    assert_eq!(
        before_preview.governance.len(),
        e.store.snapshot().unwrap().governance.len()
    );
    assert_ne!(preview["default_workflow_ref"], defaults["workflow_ref"]);
    assert_eq!(preview["provenance"]["diff"]["equal"], false);
    assert!(
        preview["snapshot"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["reference"] == revised["id"])
    );
    assert!(
        !preview["snapshot"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["reference"] == old_spec.id)
    );
    let mut selection = select(&defaults, overrides.clone());
    selection["standard_preview_hash"] = preview["preview_hash"].clone();
    selection["orchestration"] = json!({"mode":"agent"});
    selection["manager_turn_timeout_minutes"] = json!(61);
    let error = cmd(
        &e,
        "project.configuration.update",
        Some(pid),
        selection.clone(),
    )
    .unwrap_err();
    assert_eq!(error.code, "invalid_params");
    selection["manager_turn_timeout_minutes"] = json!(45);
    let saved = cmd(&e, "project.configuration.update", Some(pid), selection).unwrap();
    assert_eq!(saved["data"]["manager_turn_timeout_minutes"], 45);
    let effective = saved["data"]["standard_ref"].as_str().unwrap();
    let state = e.store.snapshot().unwrap();
    assert_eq!(effective, base);
    assert_eq!(saved["data"]["base_workflow_ref"], defaults["workflow_ref"]);
    assert!(saved["data"].get("workflow_sources").is_none());
    assert_eq!(
        saved["data"]["workflow_ref"],
        preview["default_workflow_ref"]
    );
    assert_eq!(source_hashes(state.clone()), source_hashes(before_preview));
    assert_eq!(
        state.configuration(base).unwrap(),
        original.configuration(base).unwrap()
    );
    assert_eq!(state.configuration(&old_spec.id).unwrap(), old_spec);
    assert_eq!(state.configuration(&old_root.id).unwrap(), &old_root);
    assert_eq!(old_root.data["plan"]["standard_ref"], old_standard);
    assert_eq!(
        saved["data"]["harness_permission_ref"],
        defaults["harness_permission_ref"]
    );
    let fresh_id = id();
    e.write_domain_entity(
        "fixture-digest",
        &Default::default(),
        &Command {
            command_id: id(),
            target: Some(fresh_id.clone()),
            expected_revision: Some(0),
            payload: json!({
                "type_ref": "software-development.feature:1",
                "data": {"title": "Uses override"},
                "relations": {},
            }),
        },
        &InvocationContext::human(Some(pid.into())),
    )
    .unwrap();
    let start = e
        .query(
            "query.work_configuration",
            &json!({"owner_id":fresh_id,"project_id":pid,"view":"start"}),
            4,
        )
        .unwrap();
    assert_eq!(start["configuration"]["id"], saved["id"]);
    e.start_domain_workflow(
        &Command {
            command_id: id(),
            target: Some(fresh_id.clone()),
            expected_revision: Some(1),
            payload: json!({
                "work_configuration_ref": saved["id"],
                "workflow_ref": saved["data"]["workflow_ref"],
                "orchestration": saved["data"]["orchestration"],
            }),
        },
        &binding,
    )
    .unwrap();
    let started = e.store.snapshot().unwrap();
    let fresh_root = started
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_instance" && r.data["owner_id"] == fresh_id)
        .unwrap();
    assert_eq!(fresh_root.data["plan"]["standard_ref"], effective);
    assert_eq!(
        fresh_root.data["workflow_ref"],
        saved["data"]["workflow_ref"]
    );
    for (root, expected_seconds) in [(&old_root.id, 1800), (&fresh_root.id, 2700)] {
        let controller = started
            .governance
            .iter()
            .find(|r| r.r#type == "workflow_controller" && r.data["root_instance_id"] == *root)
            .unwrap();
        assert_eq!(
            controller.data["policy"]["timeout_seconds"],
            expected_seconds
        );
    }
    let other_path = dir.path().join("other-project");
    let other_engine = engine(&other_path);
    let other = cmd(
        &other_engine,
        "project.create",
        None,
        json!({"title":"Another project"}),
    )
    .unwrap();
    let other_saved = cmd(
        &other_engine,
        "project.configuration.update",
        other["id"].as_str(),
        select(&defaults, json!([])),
    )
    .unwrap();
    assert_eq!(other_saved["data"]["standard_ref"], base);
    assert_eq!(
        other_saved["data"]["workflow_ref"],
        defaults["workflow_ref"]
    );
    drop(e);
    let e = engine(dir.path());
    let reloaded = e.store.snapshot().unwrap();
    let restored = reloaded
        .configuration(saved["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        restored.data["standard_provenance"]["base_standard_ref"],
        base
    );
    assert_eq!(restored.data["standard_provenance"]["overrides"], overrides);
    assert_eq!(
        restored.data["standard_provenance"]["snapshot_digest"],
        preview["snapshot"]["snapshot_digest"]
    );
    let mut restored_runtime = e
        .store
        .snapshot()
        .unwrap()
        .configuration(&old_root.id)
        .unwrap()
        .data
        .clone();
    let mut original_runtime = old_root.data.clone();
    // Startup marks the runtime dirty for evaluation; the entire frozen contract stays identical.
    restored_runtime.as_object_mut().unwrap().remove("dirty");
    original_runtime.as_object_mut().unwrap().remove("dirty");
    assert_eq!(
        configuration_hash(&restored_runtime),
        configuration_hash(&original_runtime)
    );
    let before_revert = e.store.snapshot().unwrap();
    let reverted = cmd(
        &e,
        "project.configuration.update",
        Some(pid),
        select(&defaults, json!([])),
    )
    .unwrap();
    assert_eq!(reverted["data"]["standard_ref"], base);
    assert_eq!(
        reverted["data"]["harness_permission_ref"],
        defaults["harness_permission_ref"]
    );
    let after_revert = e.store.snapshot().unwrap();
    assert_eq!(
        after_revert.configuration(effective).unwrap(),
        before_revert.configuration(effective).unwrap()
    );
    assert_eq!(
        after_revert.configuration(&old_root.id).unwrap(),
        before_revert.configuration(&old_root.id).unwrap()
    );
    assert_eq!(source_hashes(after_revert), source_hashes(before_revert));
}

#[test]
fn project_standard_rejects_stale_duplicate_and_wrong_type_overrides_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let project = cmd(
        &e,
        "project.create",
        None,
        json!({"title":"Invalid overrides"}),
    )
    .unwrap();
    let pid = project["id"].as_str().unwrap();
    let defaults = e.configuration_defaults(Some(pid)).unwrap();
    let before = e.store.snapshot().unwrap().governance.len();
    for overrides in [
        json!([{"source_ref":"software-development.spec-stage-prd:6","replacement_ref":defaults["workflow_ref"]}]),
        json!([{"source_ref":"not-in-snapshot:1","replacement_ref":"software-development.spec-stage-prd:6"}]),
        json!([{"source_ref":"software-development.spec-stage-prd:6","replacement_ref":"software-development.spec-design-document:4"},{"source_ref":"software-development.spec-stage-prd:6","replacement_ref":"software-development.spec-design-document:4"}]),
    ] {
        assert!(
            cmd(
                &e,
                "project.configuration.update",
                Some(pid),
                select(&defaults, overrides)
            )
            .is_err()
        );
        assert_eq!(before, e.store.snapshot().unwrap().governance.len());
    }
}

#[test]
fn standard_comparison_ignores_missing_and_different_default_entries() {
    let dir = tempfile::tempdir().unwrap();
    let e = global_engine(dir.path());
    let defaults = e.configuration_defaults(None).unwrap();
    let default_standard = defaults["standard_ref"].as_str().unwrap();
    let state = e.store.snapshot().unwrap();
    let definition_id = &state.configuration(default_standard).unwrap().definition_id;
    let latest = state
        .governance
        .iter()
        .filter(|row| row.r#type == "standard" && &row.definition_id == definition_id)
        .max_by_key(|row| row.version)
        .unwrap();
    let base = latest.id.as_str();
    let base_default = latest
        .refs
        .get("default_workflow_ref")
        .and_then(Value::as_str)
        .unwrap();
    let roots = reference_list(&latest.refs, "root_workflow_refs").unwrap();
    let alternative = roots
        .iter()
        .find(|workflow| workflow.as_str() != base_default)
        .expect("the standard must contain an alternative root workflow");
    let mut previous = base.to_owned();
    for entry in [Value::Null, json!(alternative)] {
        let after = cmd(
            &e,
            "standard.capture",
            Some(&previous),
            json!({"name":"Different default", "root_workflow_refs":roots, "default_workflow_ref":entry}),
        )
        .unwrap();
        previous = after["id"].as_str().unwrap().to_owned();
        assert_ne!(after["default_workflow_ref"], json!(base_default));
        for (before, after) in [
            (json!(base), after["id"].clone()),
            (after["id"].clone(), json!(base)),
        ] {
            let diff = e
                .query(
                    "query.standard_diff",
                    &json!({"before_ref":before,"after_ref":after}),
                    4,
                )
                .unwrap();
            assert_eq!(diff["before_digest"], diff["after_digest"]);
            assert_eq!(diff["equal"], true);
            assert_eq!(diff["changes"], json!([]));
        }
    }
}

#[test]
fn direct_project_launch_freezes_only_that_run_and_resolves_new_defaults_again() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"Direct launch smoke","document":{"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[{"key":"confirm","name":"Confirm","stage":"work","executor":{"type":"control"},"confirmation":"human"}]}}),
    )
    .unwrap();
    let workflow = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let id =
        cmd(&e, "project.create", None, json!({"title":"Direct owner"})).unwrap()["id"].clone();
    let pid = id.as_str().unwrap();
    let save = |timeout| {
        cmd(&e,"project.configuration.update",Some(pid),json!({
        "workflow_ref":workflow["id"],"manager_turn_timeout_minutes":timeout,
        "harness_permission_ref":"builtin-permission-harness-full-access:2",
        "sandbox_permission_ref":"builtin-permission-sandbox-full-access:2",
        "orchestration":{"mode":"rust"},"role_agent_bindings":{},
        "test_configuration":runtime::fixture_test_configuration()
    })).unwrap()
    };
    let initial = save(37);
    let run = cmd(&e, "workflow.start", Some(pid), json!({})).unwrap();
    let successor = save(42);
    let for_start = e
        .query(
            "query.work_configuration",
            &json!({"view":"start","project_id":pid,"owner_id":pid}),
            1,
        )
        .unwrap();
    assert_eq!(for_start["configuration"]["id"], successor["id"]);
    let selection = run["data"]["plan"]["work_configuration_ref"]
        .as_str()
        .unwrap();
    assert_eq!(
        selection,
        format!(
            "work-configuration.{pid}.execution.{}:1",
            run["id"].as_str().unwrap()
        )
    );
    let state = e.store.snapshot().unwrap();
    let frozen = &state.configuration(selection).unwrap().data;
    assert_eq!(frozen["execution_only"], true);
    assert_eq!(frozen["manager_turn_timeout_minutes"], 37);
    assert_eq!(frozen["source_configuration_ref"], initial["id"]);
}
