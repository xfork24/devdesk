#[path = "../../../tests/support/defaults.rs"]
mod default_fixture;
use default_fixture::*;
#[path = "../../../tests/support/workflows.rs"]
mod workflow_fixture;
use devdesk_adapters::{FileArtifacts, SqliteStore};
use devdesk_core::*;
use devdesk_domain::*;
use serde_json::{Value, json};
use std::sync::Arc;

#[test]
fn project_configuration_uses_its_own_revision_guard_and_preserves_metadata_edits() {
    let directory = tempfile::tempdir().unwrap();
    let e = project_engine(directory.path());
    let project = command(&e, "project.create", None, json!({"title":"Original"})).unwrap();
    let id = project["id"].as_str().unwrap();
    let defaults = e.configuration_defaults(Some(id)).unwrap();
    let save = |source: Value| {
        e.execute("project.configuration.update", Command {
        command_id: devdesk_core::id(), target: Some(id.into()), expected_revision: Some(0),
        payload: json!({"source_configuration_id":source,"standard_ref":defaults["standard_ref"],
            "role_agent_bindings":defaults["role_agent_bindings"],"orchestration":{"mode":"manual"},
            "test_configuration":runtime::fixture_test_configuration()}),
    })
    };
    let first = save(Value::Null).unwrap();
    command(
        &e,
        "project.update",
        Some(id),
        json!({"title":"Renamed while editing settings"}),
    )
    .unwrap();
    let second = save(first["id"].clone()).unwrap();
    assert_ne!(first["id"], second["id"]);
    assert_eq!(
        e.store.project_metadata().unwrap().title,
        "Renamed while editing settings"
    );
    assert_eq!(
        save(first["id"].clone()).unwrap_err().code,
        "revision_conflict"
    );
    assert_eq!(save(Value::Null).unwrap_err().code, "revision_conflict");
}

#[test]
fn default_selections_follow_latest_published_identity_without_changing_saved_inputs() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut state = e
        .store
        .configuration_snapshot()
        .unwrap()
        .state
        .as_ref()
        .clone();
    let defaults = e.configuration_defaults(None).unwrap();
    let role = "software-development.role-developer:2";
    let original = state
        .configuration(defaults["role_agent_bindings"][role].as_str().unwrap())
        .unwrap()
        .clone();
    let mut newer = original.source();
    newer.revision += 1;
    let newer = newer.into_record().unwrap();
    state.governance.push(newer.clone());
    let mut draft = newer.clone();
    draft.version += 1;
    draft.id = format!("{}:{}", draft.definition_id, draft.version);
    draft.immutable = false;
    state.governance.push(draft);
    // A new Role definition does not rewrite the selected Workflow's role ports.
    let manager = defaults["orchestrator_role_ref"].as_str().unwrap();
    let mut role_revision = state.configuration(manager).unwrap().source();
    role_revision.revision += 1;
    let role_revision = role_revision.into_record().unwrap();
    state.governance.push(role_revision.clone());
    let spare_role = "builtin-devdesk-role-administrator:2";
    let mut spare = state.configuration(spare_role).unwrap().source();
    spare.revision += 1;
    let spare = spare.into_record().unwrap();
    state.governance.push(spare.clone());
    let resolved = resolve_configuration_defaults(&state, &defaults, None);
    assert_eq!(resolved["orchestrator_role_ref"], manager);
    assert!(resolved["role_agent_bindings"].get(manager).is_some());
    assert!(
        resolved["role_agent_bindings"]
            .get(&role_revision.id)
            .is_none()
    );
    assert!(resolved["role_agent_bindings"].get(spare_role).is_some());
    assert!(resolved["role_agent_bindings"].get(&spare.id).is_none());
    assert_eq!(resolved["role_agent_bindings"][role], newer.id);
    assert_eq!(defaults["role_agent_bindings"][role], original.id);
    assert_eq!(state.configuration(&original.id).unwrap(), &original);
}
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
fn engine(path: &std::path::Path) -> Engine {
    engine_with_store(path, SqliteStore::open(path).unwrap())
}
// Use the loaded fixture's published revisions, independent of the checkout's catalog.
fn fixture_analyst(e: &Engine) -> String {
    e.configuration_defaults(None).unwrap()["role_agent_bindings"][default_role_id("analyst")]
        .as_str()
        .unwrap()
        .to_owned()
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
    .with_tool_executor(Arc::new(
        devdesk_adapters::integrations::NativeTools::new(path).unwrap(),
    ));
    e.bootstrap().unwrap();
    runtime::bind_default_permissions(&e);
    e
}
fn command(e: &Engine, method: &str, target: Option<&str>, mut payload: Value) -> Result<Value> {
    if method.starts_with("workflow.") {
        for field in ["data", "document"] {
            if payload.get(field).is_some() {
                payload[field] = workflow_fixture::current(payload[field].clone());
            }
        }
    }
    if method == "project.configuration.update" && payload.get("agent_refs").is_some() {
        let mut bindings = e.configuration_defaults(target).unwrap()["role_agent_bindings"]
            .as_object()
            .unwrap()
            .clone();
        let state = e.store.snapshot().unwrap();
        for (role, agent) in payload["agent_refs"].as_object().unwrap() {
            let key = state
                .configuration(agent.as_str().unwrap())
                .ok()
                .and_then(|r| reference_value(&r.refs, "role_ref").as_str())
                .and_then(|id| state.configuration(id).ok())
                .map(|r| r.definition_id.clone())
                .unwrap_or_else(|| format!("software-development.role-{role}"));
            bindings.insert(key, agent.clone());
        }
        payload.as_object_mut().unwrap().remove("agent_refs");
        payload["role_agent_bindings"] = serde_json::to_value(bindings).unwrap();
    }
    if method == "permission.profile.create" && payload["data"].is_object() {
        let data = payload.as_object_mut().unwrap().remove("data").unwrap();
        payload["target_kind"] = data["target_kind"].clone();
        payload["policy"] = data["policy"].clone();
        payload.as_object_mut().unwrap().remove("scope");
        payload["identity"] = json!(id());
    }
    let revision = target.and_then(|id| {
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.revision)
            .or_else(|| {
                e.store
                    .snapshot()
                    .unwrap()
                    .projects
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.revision)
            })
    });
    let mut result = e.execute(
        method,
        Command {
            command_id: id(),
            target: target.map(str::to_owned),
            expected_revision: revision,
            payload,
        },
    )?;
    if method == "permission.profile.create" {
        result["id"] = json!(source_reference(
            result["identity"].as_str().unwrap(),
            result["revision"].as_u64().unwrap()
        )?);
    }
    Ok(result)
}
#[test]
fn current_defaults_exclude_experience_tools_and_reject_them_at_creation() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    assert!(
        !e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "tool" && r.data["implementation"] == "experience.lookup")
    );
    assert!(command(&e,"tool.create",None,json!({"name":"Unsupported","data":{"qualified_name":"experience.lookup","implementation":"experience.lookup","input_schema":{},"output_schema":{},"capabilities":[]}})).is_err());
}

#[test]
fn role_crud_has_no_derived_agent_or_skill_side_effects() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let before = e.store.snapshot().unwrap();
    let role=command(&e,"role.create",None,json!({"name":"Domain expert","data":{"instructions":"# Duty\nClarify inputs","visibility":{"kind":"global"}}})).unwrap();
    let after = e.store.snapshot().unwrap();
    assert_eq!(after.definitions.len(), before.definitions.len());
    assert_eq!(
        after
            .governance
            .iter()
            .filter(|r| r.is_definition())
            .count(),
        before
            .governance
            .iter()
            .filter(|r| r.is_definition())
            .count()
            + 1
    );
    command(&e, "role.delete", role["id"].as_str(), json!({})).unwrap();
    assert_eq!(
        e.store.snapshot().unwrap().definitions.len(),
        before.definitions.len()
    );
}
#[test]
fn agent_stores_only_sources_and_resolves_capability_without_copying() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let before = e.store.snapshot().unwrap();
    let old = before
        .governance
        .iter()
        .find(|r| r.r#type == "agent" && r.refs["role_ref"] == default_role_id("analyst"))
        .unwrap();
    let a = before.resolve_agent(&old.id).unwrap();
    let role_ref = a.role_ref.clone().unwrap();
    let cap=command(&e,"capability.create",None,json!({"name":"Native analysis","scope":"global","model_ref":a.model_ref,"harness_ref":a.harness_ref,"tools":a.tools,"skills":a.skills,"data":{}})).unwrap();
    let agent = command(
        &e,
        "agent.create",
        None,
        json!({"name":"Named analyst","scope":"global","role_ref":role_ref,"capability_ref":cap["id"],"data":{}}),
    )
    .unwrap();
    let resolved = e
        .store
        .snapshot()
        .unwrap()
        .resolve_agent(agent["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(resolved.model_ref, a.model_ref);
    assert_eq!(agent["capability_ref"], cap["id"]);
    assert!(command(&e,"agent.create",None,json!({"name":"Forged","scope":"global","role_ref":role_ref,"capability_ref":cap["id"],"model_ref":"other","data":{}})).is_err());
    assert!(
        command(
            &e,
            "configuration.retire",
            cap["id"].as_str(),
            json!({"reason":"remove"})
        )
        .is_err()
    );
}

#[test]
fn defaults_follow_published_revisions_without_discarding_history() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let initial = e.configuration_defaults(None).unwrap();
    for (method, id) in [
        ("model.revise", initial["model_ref"].as_str().unwrap()),
        ("harness.revise", initial["harness_ref"].as_str().unwrap()),
        (
            "agent.revise",
            initial["role_agent_bindings"]["software-development.role-analyst:2"]
                .as_str()
                .unwrap(),
        ),
    ] {
        let source = e
            .store
            .snapshot()
            .unwrap()
            .configuration(id)
            .unwrap()
            .clone();
        let mut payload = json!({"data":source.data});
        for (key, value) in &source.refs {
            payload[key] = value.clone();
        }
        let revision = command(&e, method, Some(id), payload).unwrap();
        let defaults = e.configuration_defaults(None).unwrap();
        let chosen = match method {
            "model.revise" => &defaults["model_ref"],
            "harness.revise" => &defaults["harness_ref"],
            _ => &defaults["role_agent_bindings"]["software-development.role-analyst:2"],
        };
        let state = e.store.snapshot().unwrap();
        let revised = state
            .configuration(revision["id"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            chosen,
            &json!(if revised.immutable {
                revised.id.as_str()
            } else {
                id
            })
        );
        assert!(e.store.snapshot().unwrap().configuration(id).is_ok());
    }
}

#[test]
fn source_store_rejects_arbitrary_revision_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let result = e.store.seed_fixture_state(None, &mut |s| {
        let mut source = s.configuration(DEFAULT_MODEL_ID)?.clone();
        source.id = "arbitrary-alias".into();
        source.version += 1;
        s.governance.push(source);
        Ok(Value::Null)
    });
    assert!(result.is_err());
}

#[test]
fn database_persists_sources_and_rebuilds_execution_views_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let before = e.store.snapshot().unwrap();
    let analyst = fixture_analyst(&e);
    let agent = before.resolve_agent(&analyst).unwrap();
    let conn = rusqlite::Connection::open(dir.path().join("project.sqlite3")).unwrap();
    let count:u64=conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('definitions','harnesses','sandboxes')",[],|r|r.get(0)).unwrap();
    assert_eq!(count, 0);
    let copied:u64=conn.query_row("SELECT COUNT(*) FROM source_definitions WHERE type='agent' AND (json_extract(refs,'$.model_ref') IS NOT NULL OR json_extract(data,'$.model_ref') IS NOT NULL OR json_extract(data,'$.permission_selection') IS NOT NULL)",[],|r|r.get(0)).unwrap();
    assert_eq!(copied, 0);
    drop(conn);
    drop(e);
    let e = engine(dir.path());
    let after = e.store.snapshot().unwrap();
    assert_eq!(
        after.resolve_agent(&analyst).unwrap().model_ref,
        agent.model_ref
    );
    assert_eq!(before.definitions.len(), after.definitions.len());
}

#[test]
fn configured_project_discussion_without_standard_captures_its_typed_agent() {
    let dir = tempfile::tempdir().unwrap();
    let e = project_engine(dir.path());
    let p = command(&e, "project.create", None, json!({"title":"Discussion"})).unwrap();
    let pid = p["id"].as_str().unwrap();
    runtime::configure_project(&e, pid);
    let analyst = fixture_analyst(&e);
    let (template, _) = runtime::queue_conversation_for_agent(&e, pid, &analyst, |_, _| Ok(()));
    let sid = id();
    e.store
        .seed_fixture_state(None, &mut |s| {
            let mut session = s
                .sessions
                .iter()
                .find(|r| r.id == template)
                .unwrap()
                .clone();
            session.id = sid.clone();
            assert_eq!(session.agent, analyst);
            s.sessions.push(session);
            Ok(Value::Null)
        })
        .unwrap();
    let turn = e
        .execute(
            "conversation.send",
            Command {
                command_id: id(),
                target: Some(sid.clone()),
                expected_revision: Some(1),
                payload: json!({"client_message_id":id(),"input":"Discuss PRD"}),
            },
        )
        .unwrap();
    let state = e.store.snapshot().unwrap();
    let t = state
        .turns
        .iter()
        .find(|t| Some(t.id.as_str()) == turn["id"].as_str())
        .unwrap();
    let snap = state
        .snapshots
        .iter()
        .find(|snap| Some(&snap.id) == t.input_snapshot.as_ref())
        .unwrap();
    assert_eq!(snap.capture.sessions, vec![sid]);
    assert_eq!(snap.runtime_bindings.len(), 1);
    assert_eq!(
        snap.runtime_bindings[0],
        state
            .sessions
            .iter()
            .find(|s| s.id == snap.capture.sessions[0])
            .unwrap()
            .runtime_binding
            .clone()
            .unwrap()
    );
}

#[test]
fn project_authorization_is_validated_before_selection_and_does_not_modify_agents() {
    let dir = tempfile::tempdir().unwrap();
    let e = project_engine(dir.path());
    let project = command(
        &e,
        "project.create",
        None,
        json!({"title":"Independent permission selection"}),
    )
    .unwrap();
    let project_id = project["id"].as_str().unwrap();
    let defaults = e.configuration_defaults(Some(project_id)).unwrap();
    let payload = json!({"workflow_ref":defaults["workflow_ref"],"role_agent_bindings":defaults["role_agent_bindings"],"harness_permission_ref":"missing:1"});
    assert!(
        command(
            &e,
            "project.configuration.update",
            Some(project_id),
            payload.clone()
        )
        .is_err()
    );
    let before = e.store.snapshot().unwrap();
    let mut context = selected_harness_profile(&before).unwrap().data.clone();
    context["policy"]["filesystem"] =
        json!({"mode":"scoped","rules":[{"path":"../outside","access":"read_write"}]});
    assert!(
        command(
            &e,
            "permission.profile.create",
            None,
            json!({"name":"Invalid source","data":context})
        )
        .is_err()
    );
    let context = command(&e, "permission.profile.create", None, {
        let source = selected_harness_profile(&before).unwrap();
        let mut payload =
            json!({"name":"Project authorization","scope":"global","data":source.data});
        for (key, value) in &source.refs {
            payload[key] = value.clone();
        }
        payload
    })
    .unwrap();
    let mut selected = payload;
    selected["harness_permission_ref"] = context["id"].clone();
    let saved = command(
        &e,
        "project.configuration.update",
        Some(project_id),
        selected,
    )
    .unwrap();
    assert_eq!(saved["data"]["harness_permission_ref"], context["id"]);
    assert!(saved["data"].get("specification_view").is_none());
    let integrations = command(
        &e,
        "integration.project.bind",
        None,
        json!({"project_id":project_id,"bindings":{}}),
    )
    .unwrap();
    assert_ne!(integrations["id"], saved["id"]);
    assert_eq!(integrations["version"], 1);
    assert_eq!(saved["version"], 1);

    let after = e.store.snapshot().unwrap();
    for agent in before.governance.iter().filter(|r| r.r#type == "agent") {
        assert_eq!(after.configuration(&agent.id).unwrap(), agent);
    }
}

#[test]
fn neither_work_nor_a_writable_child_step_can_enlarge_a_project_grant() {
    let dir = tempfile::tempdir().unwrap();
    let engine = project_engine(dir.path());
    let project = command(
        &engine,
        "project.create",
        None,
        json!({"title":"Bounded overrides"}),
    )
    .unwrap();
    let id = project["id"].as_str().unwrap();
    let defaults = engine.configuration_defaults(Some(id)).unwrap();
    assert_eq!(
        defaults["harness_permission_ref"],
        "builtin-permission-harness-full-access:2"
    );
    let mut selected = json!({
        "orchestration":{"mode":"manual"},
        "workflow_ref":defaults["workflow_ref"], "role_agent_bindings":defaults["role_agent_bindings"],
        "harness_permission_ref":defaults["harness_permission_ref"],
        "sandbox_permission_ref":"builtin-permission-sandbox-full-access:2"
    });
    command(
        &engine,
        "project.configuration.update",
        Some(id),
        selected.clone(),
    )
    .unwrap();
    selected["harness_permission_ref"] = json!("builtin-permission-harness-read-only:2");
    let error = command(&engine, "project.configuration.update", Some(id), selected).unwrap_err();
    assert_eq!(error.code, "permission_denied");
    assert!(
        error
            .message
            .contains("builtin-permission-harness-full-access:2")
    );
}

#[test]
fn delivery_reuses_the_same_pinned_spec_for_producers_and_consumers() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    assert!(
        command(
            &e,
            "delivery_type.create",
            None,
            json!({"name":"Dangling spec","spec_refs":["missing:1"],"data":{"format":"markdown"}})
        )
        .is_err()
    );
    let spec = command(&e, "spec.create", None, json!({"name":"Shared document norm","data":{"schema_version":3,"body":"One source of document requirements","checks":[{"key":"content","name":"Content","instructions":"Verify document content and exact source."}]}})).unwrap();
    let delivery = command(
        &e,
        "delivery_type.create",
        None,
        json!({"name":"Shared document","scope":"global","spec_refs":[spec["id"]],"data":{"format":"markdown"}}),
    )
    .unwrap();
    assert!(delivery["data"].get("body").is_none());
    command(
        &e,
        "spec.revise",
        spec["id"].as_str(),
        json!({"name":"Shared document norm v2","data":{"schema_version":3,"body":"An explicitly adopted future norm","checks":[]}}),
    )
    .unwrap();
    let draft = command(&e, "workflow.create", None, json!({"name":"Document flow","document":{"schema_version":6,"stages":[{"key":"work","name":"Work","default_role_ref":"software-development.role-analyst:2"}],"steps":[
        {"key":"produce","name":"Produce","stage":"work","executor":{"type":"agent"},"task_instructions":"Write the document","outputs":{"document":{"delivery_ref":delivery["id"]}}},
        {"key":"consume","name":"Consume","stage":"work","executor":{"type":"agent"},"task_instructions":"Read the document","dependencies":["produce"],"inputs":{"document":{"type":"source","source":{"step":"produce","port":"document"}}}}
    ]}})).unwrap();
    let workflow = command(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let analyst = fixture_analyst(&e);
    for step in ["produce", "consume"] {
        let preview = e
            .query(
                "query.workflow_task_preview",
                &json!({"id":workflow["id"],"step":step,"preview_agent_ref":analyst}),
                4,
            )
            .unwrap();
        assert_eq!(
            preview["task"]["document_specifications"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            preview["task"]["document_specifications"][0]["id"],
            spec["id"]
        );
        assert_eq!(
            preview["task"]["document_specifications"][0]["data"]["body"],
            spec["data"]["body"]
        );
        assert_eq!(preview["task"]["specifications"], json!([]));
    }
}

#[test]
fn prd_review_requires_a_located_verification_coverage_result() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let defaults = e.configuration_defaults(None).unwrap();
    let preview = e.query(
        "query.workflow_task_preview",
        &json!({
            "id": defaults["workflow_ref"],
            "step": "requirements_review",
            "preview_agent_ref": defaults["role_agent_bindings"]["software-development.role-reviewer:2"]
        }),
        4,
    ).unwrap();
    let task = &preview["task"];
    let expected: Vec<ContentCheckDefinition> =
        serde_json::from_value(task["outputs"]["result"]["required_checks"].clone()).unwrap();
    let coverage = "check-verification-coverage";
    assert!(
        expected
            .iter()
            .any(|check| check.key == coverage && check.evidence_required)
    );
    assert!(
        task["task_instructions"]
            .as_str()
            .unwrap()
            .contains("冻结 user_request")
    );

    let location = json!({
        "source_ref": "frozen-prd", "value_digest": configuration_hash(&json!("AC-7")),
        "locator": {"type":"lines","start":1,"end":1}
    });
    let mut checks = expected.iter().filter(|check| check.key != coverage).map(|check|
        json!({"key":check.key,"passed":true,"evidence":"PRD check passed","locations":[location]})
    ).collect::<Vec<_>>();
    let report = |approved, checks| -> ContentCheckReport {
        serde_json::from_value(
            json!({"approve":approved,"summary":"Independent PRD review","checks":checks}),
        )
        .unwrap()
    };
    assert!(report(true, checks.clone()).validate(&expected).is_err());
    checks.push(json!({"key":coverage,"passed":false,
        "evidence":"AC-7 omits the Task candidate and the Feature source"}));
    assert!(report(false, checks.clone()).validate(&expected).is_err());
    let check = checks.last_mut().unwrap();
    check["locations"] = json!([location]);
    assert!(report(true, checks.clone()).validate(&expected).is_err());
    assert!(report(false, checks).validate(&expected).is_ok());
}

#[test]
fn review_requires_a_located_regression_environment_check_for_design_and_task_plan() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let defaults = e.configuration_defaults(None).unwrap();
    let location = json!({
        "source_ref":"frozen-workspace",
        "value_digest":configuration_hash(&json!("require(process.env.JSDOM_MODULE)")),
        "locator":{"type":"lines","start":1,"end":1}
    });
    let readiness = "check-regression-environment-readiness";
    for step in ["design_review", "plan_review"] {
        let preview = e.query(
            "query.workflow_task_preview",
            &json!({
                "id":defaults["workflow_ref"],
                "step":step,
                "preview_agent_ref":defaults["role_agent_bindings"]["software-development.role-reviewer:2"]
            }),
            4,
        ).unwrap();
        let expected: Vec<ContentCheckDefinition> =
            serde_json::from_value(preview["task"]["outputs"]["result"]["required_checks"].clone())
                .unwrap();
        assert!(
            expected
                .iter()
                .any(|check| check.key == readiness && check.evidence_required),
            "{step}"
        );
        let mut checks = expected.iter().filter(|check| check.key != readiness).map(|check|
            json!({"key":check.key,"passed":true,"evidence":"Frozen document checked","locations":[location]})
        ).collect::<Vec<_>>();
        let report = |approved, checks| -> ContentCheckReport {
            serde_json::from_value(json!({
                "approve":approved,"summary":"Independent review","checks":checks
            }))
            .unwrap()
        };
        assert!(report(true, checks.clone()).validate(&expected).is_err());
        checks.push(json!({
            "key":readiness,"passed":false,
            "evidence":"A required regression file imports jsdom from an unprovisioned host cache",
            "locations":[location]
        }));
        assert!(report(true, checks.clone()).validate(&expected).is_err());
        assert!(report(false, checks).validate(&expected).is_ok());
    }
}

#[test]
fn detailed_delivery_catalog_has_content_standards_and_real_diff_ports() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let state = e.store.snapshot().unwrap();
    let deliveries: Vec<_> = state
        .governance
        .iter()
        .filter(|r| r.r#type == "delivery_type" && r.id != "fixture-delivery-object:1")
        .collect();
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../plugins/software-development/catalog/manifest.json"
    ))
    .unwrap();
    let core: Value =
        serde_json::from_str(include_str!("../../../kernel/core/manifest.json")).unwrap();
    let shipped = [&manifest, &core]
        .iter()
        .flat_map(|m| m["types"]["delivery_type"].as_array().unwrap().clone())
        .count();
    assert_eq!(
        deliveries.len(),
        shipped,
        "{:?}",
        deliveries.iter().map(|d| &d.id).collect::<Vec<_>>()
    );
    for delivery in &deliveries {
        state
            .validate_delivery_specs(&delivery.refs, &delivery.decode().unwrap(), &delivery.scope)
            .unwrap();
        assert_ne!(delivery.name, "结构化材料");
    }
    runtime::retired_configuration::install(&e);
    runtime::bind_default_permissions(&e);
    let state = e.store.snapshot().unwrap();
    let deliveries: Vec<_> = state
        .governance
        .iter()
        .filter(|r| r.r#type == "delivery_type")
        .collect();
    for name in [
        "Review Report",
        "Task Doc",
        "Test Doc",
        "Execution Report",
        "Task Report",
        "Test Report",
        "Diff",
    ] {
        assert!(deliveries.iter().any(|r| r.name == name), "{name}");
    }
    for (method, data) in [
        (
            "delivery_type.create",
            json!({"format":"text","body":"Only a description"}),
        ),
        (
            "delivery_type.create",
            json!({"format":"text","spec_refs":[]}),
        ),
        (
            "delivery_type.create",
            json!({"format":"text","spec_refs":["missing:1"]}),
        ),
    ] {
        assert!(command(&e, method, None, json!({"name":"Invalid", "data":data})).is_err());
    }
    let defaults = detailed_selection(e.configuration_defaults(None).unwrap());
    for (kind, reference) in [
        ("feature", &defaults["workflow_ref"]),
        ("task", &defaults["task_workflow_ref"]),
    ] {
        let workflow = state.configuration(reference.as_str().unwrap()).unwrap();
        let plan = e
            .compile_configured_workflow(&state, workflow, &Scope::global(), None)
            .unwrap();
        let positions = plan
            .document
            .stages
            .iter()
            .enumerate()
            .map(|(index, stage)| (stage.key.as_str(), index))
            .collect::<std::collections::BTreeMap<_, _>>();
        // Stage arrows must agree with every scheduling edge. In particular,
        // candidate preparation must precede the review that consumes it.
        for step in &plan.document.steps {
            for dependency in &step.dependencies {
                let source = plan
                    .document
                    .steps
                    .iter()
                    .find(|s| &s.key == dependency)
                    .unwrap();
                assert!(
                    positions[source.stage.as_str()] <= positions[step.stage.as_str()],
                    "{kind}: {} -> {} crosses stages backwards",
                    source.key,
                    step.key
                );
            }
        }
        assert_eq!(
            plan.document
                .steps
                .iter()
                .filter(|s| s.stage == "candidate_preparation")
                .count(),
            3
        );
        for step in &plan.document.steps {
            for port in step.outputs.values() {
                assert_ne!(port.delivery_ref, "builtin-delivery-object:1");
            }
        }
        for key in [
            "candidate",
            if kind == "task" {
                "implementation_snapshot"
            } else {
                "tests_snapshot"
            },
        ] {
            let step = plan.document.steps.iter().find(|s| s.key == key).unwrap();
            assert_eq!(step.outputs["diff"].delivery_ref, "builtin-delivery-diff:2");
        }
        for key in [
            "candidate_review",
            if kind == "task" {
                "review"
            } else {
                "closure_review"
            },
        ] {
            let step = plan.document.steps.iter().find(|s| s.key == key).unwrap();
            assert!(step.inputs.contains_key("candidate_diff"));
        }
    }
    let mut forged = state
        .configuration("builtin-workflow-task-sol-high:11")
        .unwrap()
        .data
        .clone();
    forged["steps"][0]["executor"] = json!({"type":"agent","role_ref":"builtin-role-developer:1"});
    forged["steps"][0]["task_instructions"] = json!("Pretend to make a real snapshot");
    let draft = command(
        &e,
        "workflow.create",
        None,
        json!({"name":"Forged producer","document":forged}),
    )
    .unwrap();
    assert!(command(&e, "workflow.publish", draft["id"].as_str(), json!({})).is_err());
}

#[test]
fn dsh_stacks_publish_recommended_models_and_manager_tool_parity() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let state = e.store.snapshot().unwrap();
    // Recommended context windows come from the harness model catalog sources.
    for (id, provider, wire, ctx, out) in [
        (
            "builtin-model-minimax-m3-1-flash:1",
            "minimax-cn",
            "MiniMax-M3.1-Flash",
            1000000u64,
            524288u64,
        ),
        (
            "builtin-model-glm-5-3:1",
            "zai-coding-cn",
            "glm-5.3",
            1000000,
            131072,
        ),
    ] {
        let model = state.configuration(id).unwrap();
        assert_eq!(model.data["provider"], json!(provider));
        assert_eq!(model.data["model"], json!(wire));
        assert_eq!(model.data["context_window"], json!(ctx));
        assert_eq!(model.data["max_output_tokens"], json!(out));
    }
    let defaults = e.configuration_defaults(None).unwrap();
    let codex_manager = state
        .resolve_agent(
            defaults["role_agent_bindings"]
                [crate::runtime::shipped("software-development.role-team-manager")]
            .as_str()
            .unwrap(),
        )
        .unwrap();
    let native_tools = vec![DEFAULT_DSH_NATIVE_TOOL_ID.to_owned()];
    let mut manager_tools = native_tools.clone();
    manager_tools.extend(
        codex_manager
            .tools
            .into_iter()
            .filter(|id| !id.contains("-native:")),
    );
    let mut compositions = Vec::new();
    for (vendor, model_id) in [
        ("minimax", "builtin-model-minimax-m3-1-flash:1"),
        ("glm", "builtin-model-glm-5-3:1"),
    ] {
        let runtime = AgentRuntimeBinding {
            harness_ref: Some("builtin-harness-dsh-multi-provider:3".into()),
            model_ref: Some(model_id.into()),
        };
        for role in [
            "analyst",
            "architect",
            "developer",
            "tester",
            "reviewer",
            "team-manager",
        ] {
            let role_ref = crate::runtime::shipped(&format!("software-development.role-{role}"));
            let agent_id = defaults["role_agent_bindings"][role_ref].as_str().unwrap();
            let composition = state
                .resolve_agent_with_runtime(agent_id, Some(&runtime))
                .unwrap();
            assert_eq!(
                composition.harness_ref,
                "builtin-harness-dsh-multi-provider:3"
            );
            assert_eq!(composition.model_ref, model_id);
            if role == "team-manager" {
                assert_eq!(&composition.tools, &manager_tools, "{vendor}/{role}");
            } else {
                assert!(
                    composition
                        .tools
                        .contains(&DEFAULT_DSH_NATIVE_TOOL_ID.to_owned()),
                    "{vendor}/{role} must swap native tool to DSH"
                );
            }
            assert!(
                composition.skills.iter().any(|id| id
                    == crate::runtime::shipped(
                        "software-development.skill-deliverable-validation"
                    )),
                "{vendor}/{role} lacks Deliverable Validation"
            );
            if role == "tester" {
                assert!(
                    composition.skills.iter().any(|id| id
                        == crate::runtime::shipped(
                            "software-development.skill-release-verification"
                        )),
                    "{vendor}/{role} lacks Release Verification"
                );
            }
            if role == "reviewer" {
                for skill in [
                    "software-development.skill-code-review:",
                    "software-development.skill-independent-review:",
                ] {
                    assert!(
                        composition.skills.iter().any(|id| id.starts_with(skill)),
                        "{vendor}/{role} lacks {skill}"
                    );
                }
            }
            if role == "team-manager" {
                // Each manager variant carries its own revision of these skills.
                for skill in [
                    "software-development.skill-project-operations:",
                    "software-development.skill-workflow-coordination:",
                    "software-development.skill-workflow-orchestration:",
                ] {
                    assert!(
                        composition.skills.iter().any(|id| id.starts_with(skill)),
                        "{vendor}/{role} lacks {skill}"
                    );
                }
            }
            compositions.push((vendor, role, composition));
        }
    }
    // Role skills mirror the codex counterparts, headed by the shared engineering context.
    for (vendor, role, composition) in &compositions {
        assert!(
            composition.skills.contains(
                &crate::runtime::shipped("software-development.skill-engineering-context")
                    .to_string()
            ),
            "{vendor}/{role}"
        );
    }
    let (_, _, analyst) = compositions
        .iter()
        .find(|(v, r, _)| *v == "minimax" && *r == "analyst")
        .unwrap();
    assert!(analyst.skills.contains(
        &crate::runtime::shipped("software-development.skill-requirements-analysis").to_string()
    ));
}

#[test]
fn shared_models_select_exact_subscription_connectors_per_harness() {
    let dir = tempfile::tempdir().unwrap();
    let state = engine(dir.path()).store.snapshot().unwrap();
    let shared = "builtin-model-minimax-m3-1-flash:1";
    let glm = "builtin-model-glm-5-3:1";
    let flash = "builtin-model-glm-5-3-flash:1";
    for (name, model, provider) in [
        ("builtin-harness-dsh-multi-provider:3", shared, "minimax-cn"),
        ("builtin-harness-pi-managed:2", shared, "pi-minimax-cn"),
        (
            "builtin-harness-opencode-managed:2",
            shared,
            "opencode-minimax-cn",
        ),
        (
            "builtin-harness-mcode-managed:2",
            shared,
            "mcode-minimax-cn",
        ),
        (
            "builtin-harness-zcode-managed:3",
            glm,
            "zcode-zai-coding-cn",
        ),
        ("builtin-harness-pi-managed:2", flash, "pi-zai-coding-cn"),
        (
            "builtin-harness-zcode-managed:3",
            "builtin-model-glm-5-4:1",
            "zcode-zai-coding-cn",
        ),
        (
            "builtin-harness-opencode-managed:2",
            "builtin-model-glm-5-4:1",
            "opencode-zai-coding-cn",
        ),
        (
            "builtin-harness-opencode-managed:2",
            "builtin-model-minimax-m4:1",
            "opencode-minimax-cn",
        ),
        (
            "builtin-harness-mcode-managed:2",
            "builtin-model-minimax-m4:1",
            "mcode-minimax-cn",
        ),
    ] {
        let harness = state.configuration(name).unwrap();
        let row = state.configuration(model).unwrap();
        assert!(template_record_current(&state, row), "{model}");
        let connection = state
            .resolve_model_connection(&row.decode().unwrap(), harness)
            .unwrap()
            .unwrap();
        assert_eq!(connection.provider, provider, "{name}/{model}");
        assert!(connection.endpoint.starts_with("https://"));
        assert!(!connection.api_key_env.is_empty());
    }
    for (current, model) in [
        ("builtin-harness-zcode-managed:3", shared),
        ("builtin-harness-mcode-managed:2", glm),
    ] {
        let model = state.configuration(model).unwrap().decode().unwrap();
        assert!(
            state
                .resolve_model_connection(&model, state.configuration(current).unwrap())
                .is_err()
        );
    }
}

#[test]
fn factory_matrix_binds_every_worker_and_root_manager_to_the_exact_model() {
    let dir = tempfile::tempdir().unwrap();
    let engine = project_engine(dir.path());
    let project = command(
        &engine,
        "project.create",
        None,
        json!({"title":"Harness matrix"}),
    )
    .unwrap();
    let project = project["id"].as_str().unwrap();
    let defaults = engine.configuration_defaults(Some(project)).unwrap();
    let state = engine.store.snapshot().unwrap();
    let glm = ["glm-5-3", "glm-5-3-flash", "glm-5-4"];
    let minimax = ["minimax-m3-1-flash", "minimax-m3", "minimax-m4"];
    let claude = [
        "claude-opus-5-6-high",
        "claude-sonnet-5-6-high",
        "claude-fable-5-2-high",
    ];
    let six = [
        "glm-5-3",
        "glm-5-3-flash",
        "minimax-m3-1-flash",
        "minimax-m3",
        "deepseek-pro",
        "deepseek-flash",
    ];
    let opencode = [six.as_slice(), &["glm-5-4", "minimax-m4"]].concat();
    // The current revision of each agent: older revisions stay readable but are not offered.
    let mut latest = std::collections::BTreeMap::<&str, &ConfigurationRecord>::new();
    // `agent-product-project-manager` predates the harness x model matrix; it stays
    // readable for older bindings but is not part of the matrix.
    for r in state.governance.iter().filter(|r| {
        r.r#type == "agent"
            && r.definition_id.starts_with("software-development.")
            && r.definition_id != "software-development.agent-product-project-manager"
    }) {
        let slot = latest.entry(r.definition_id.as_str()).or_insert(r);
        if r.version > slot.version {
            *slot = r;
        }
    }
    let (specialists, catalog_agents): (Vec<_>, Vec<_>) = latest
        .values()
        .map(|r| state.resolve_agent(&r.id).unwrap())
        .partition(|agent| {
            agent
                .capability_ref
                .as_deref()
                .is_some_and(|id| id.contains("-improvement-"))
        });
    let specialist_refs = specialists
        .iter()
        .map(|agent| agent.capability_ref.as_deref().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    let variants = [
        "gpt-6-3-astra-codex",
        "opus-5-6-claude-code",
        "sonnet-5-6-claude-code",
        "fable-5-2-claude-code",
    ];
    assert_eq!(specialists.len(), 2 * variants.len());
    for target in ["test-method", "workflow"] {
        for variant in variants {
            let identity =
                format!("software-development.capability-{target}-improvement-{variant}:");
            assert!(
                specialist_refs.iter().any(|id| id.starts_with(&identity)),
                "{identity} {specialist_refs:?}"
            );
        }
    }
    let bindings = defaults["role_agent_bindings"].as_object().unwrap();
    let software_roles = bindings
        .iter()
        .filter(|(role, _)| role.starts_with("software-development."))
        .collect::<Vec<_>>();
    assert_eq!(software_roles.len(), 7);
    assert_eq!(bindings.len(), software_roles.len() + 1);
    // The package as it is in the sources: the fixture the project runs is an older build.
    let administrator = "builtin-devdesk-role-administrator:2";
    let [platform, package] = [
        include_str!("../../../kernel/core/defaults.json"),
        include_str!("../../../plugins/software-development/catalog/defaults.json"),
    ]
    .map(|text| {
        serde_json::from_str::<Value>(text).unwrap()["role_agent_bindings"][administrator].clone()
    });
    assert!(platform.is_string());
    assert_eq!(package, platform);
    assert_eq!(catalog_agents.len(), 31 * software_roles.len());
    for (driver, harness_ref, models) in [
        (
            "codex",
            "builtin-harness-codex-managed:2",
            ["gpt-6-2-sol-high", "gpt-6-3-astra-high"].as_slice(),
        ),
        (
            "claude_code",
            "builtin-harness-claude-code-managed:1",
            claude.as_slice(),
        ),
        ("zcode", "builtin-harness-zcode-managed:3", glm.as_slice()),
        (
            "mcode",
            "builtin-harness-mcode-managed:2",
            minimax.as_slice(),
        ),
        (
            "opencode",
            "builtin-harness-opencode-managed:2",
            opencode.as_slice(),
        ),
        ("pi", "builtin-harness-pi-managed:2", six.as_slice()),
        (
            "dsh",
            "builtin-harness-dsh-multi-provider:3",
            six.as_slice(),
        ),
    ] {
        assert!(driver_supports(driver, "orchestration"));
        for model in models {
            let model_ref = format!("builtin-model-{model}:1");
            let mut runtime_bindings = serde_json::Map::new();
            let native_tool = crate::runtime::kernel_shipped(&format!(
                "builtin-tool-{}-native",
                driver.replace('_', "-")
            ));
            for &(role, default_agent) in &software_roles {
                let matching = catalog_agents
                    .iter()
                    .filter(|agent| {
                        agent.role_ref.as_deref() == Some(role)
                            && agent.harness_ref == harness_ref
                            && agent.model_ref == model_ref
                    })
                    .collect::<Vec<_>>();
                assert_eq!(matching.len(), 1, "{role}/{driver}/{model}");
                assert!(matching.iter().all(|a| a.tools.contains(&native_tool)));

                let override_binding = AgentRuntimeBinding {
                    harness_ref: Some(harness_ref.into()),
                    model_ref: Some(model_ref.clone()),
                };
                let composition = state
                    .resolve_agent_with_runtime(
                        default_agent.as_str().unwrap(),
                        Some(&override_binding),
                    )
                    .unwrap();
                assert_eq!(composition.model_ref, model_ref);
                assert_eq!(
                    state.configuration(&composition.harness_ref).unwrap().data["provider"],
                    driver
                );
                assert!(composition.tools.contains(&native_tool));
                runtime_bindings.insert(role.clone(), json!(override_binding));
            }
            let selected = command(
                &engine,
                "project.configuration.update",
                Some(project),
                json!({
                    "workflow_ref": defaults["workflow_ref"],
                    "role_agent_bindings": bindings,
                    "role_runtime_bindings": runtime_bindings,
                    "harness_permission_ref": defaults["harness_permission_ref"],
                    "sandbox_permission_ref": defaults["sandbox_permission_ref"],
                    "orchestration": {"mode":"agent-workflow"},
                }),
            )
            .unwrap_or_else(|error| panic!("{driver}/{model}: {error}"));
            assert_eq!(selected["data"]["role_agent_bindings"], json!(bindings));
            assert_eq!(
                selected["data"]["role_runtime_bindings"],
                json!(runtime_bindings)
            );
        }
    }
}

#[test]
fn product_manager_matches_the_team_manager_harness_and_model_matrix() {
    let dir = tempfile::tempdir().unwrap();
    let engine = project_engine(dir.path());
    let project = command(
        &engine,
        "project.create",
        None,
        json!({"title":"Product Manager matrix"}),
    )
    .unwrap();
    let project_id = project["id"].as_str().unwrap();
    let defaults = engine.configuration_defaults(Some(project_id)).unwrap();
    let state = engine.store.snapshot().unwrap();
    let product_role = "software-development.role-product-project-manager:1";
    let team_role = defaults["orchestrator_role_ref"].as_str().unwrap();
    let product_agent = defaults["role_agent_bindings"][product_role]
        .as_str()
        .unwrap();
    let selected = state.resolve_agent(product_agent).unwrap();
    assert_eq!(selected.harness_ref, "builtin-harness-codex-managed:2");
    assert_eq!(selected.model_ref, "builtin-model-gpt-6-2-sol-high:1");
    assert_eq!(
        selected.skills,
        [
            crate::runtime::shipped("software-development.skill-engineering-context"),
            crate::runtime::shipped("software-development.skill-deliverable-validation"),
            crate::runtime::shipped("software-development.skill-product-acceptance")
        ]
    );
    assert_eq!(
        selected.spec_refs,
        [crate::runtime::shipped(
            "software-development.spec-product-acceptance-opinion"
        )]
    );
    let pairs = [
        (
            "builtin-harness-codex-managed:2",
            "builtin-model-gpt-6-2-sol-high:1",
        ),
        (
            "builtin-harness-dsh-multi-provider:3",
            "builtin-model-glm-5-3:1",
        ),
        (
            "builtin-harness-dsh-multi-provider:3",
            "builtin-model-minimax-m3:1",
        ),
        (
            "builtin-harness-pi-managed:2",
            "builtin-model-glm-5-3-flash:1",
        ),
        ("builtin-harness-zcode-managed:3", "builtin-model-glm-5-3:1"),
        (
            "builtin-harness-mcode-managed:2",
            "builtin-model-minimax-m3-1-flash:1",
        ),
        (
            "builtin-harness-opencode-managed:2",
            "builtin-model-deepseek-pro:1",
        ),
        (
            "builtin-harness-claude-code-managed:1",
            "builtin-model-claude-sonnet-5-6-high:1",
        ),
    ];
    for (harness, model) in pairs {
        let provider = state.configuration(harness).unwrap().data["provider"]
            .as_str()
            .unwrap();
        let override_binding = AgentRuntimeBinding {
            harness_ref: Some(harness.into()),
            model_ref: Some(model.into()),
        };
        let composition = state
            .resolve_agent_with_runtime(product_agent, Some(&override_binding))
            .unwrap();
        // Only the harness's own tool changes; the platform tools stay the role's.
        let mut tools = vec![
            crate::runtime::kernel_shipped(&format!(
                "builtin-tool-{}-native",
                provider.replace('_', "-")
            ))
            .to_string(),
        ];
        tools.extend(
            selected
                .tools
                .iter()
                .filter(|id| !id.contains("-native:"))
                .cloned(),
        );
        assert_eq!(composition.tools, tools);
        assert_eq!(composition.skills, selected.skills);
        assert_eq!(composition.spec_refs, selected.spec_refs);
        let capability = state
            .configuration(composition.capability_ref.as_deref().unwrap())
            .unwrap();
        assert_eq!(capability.refs["role_refs"], json!([product_role]));
        let configured = command(
            &engine,
            "project.configuration.update",
            Some(project_id),
            json!({
                "standard_ref":defaults["standard_ref"],
                "role_agent_bindings":defaults["role_agent_bindings"],
                "role_runtime_bindings":{ product_role: override_binding },
                "harness_permission_ref":defaults["harness_permission_ref"],
                "sandbox_permission_ref":defaults["sandbox_permission_ref"],
                "orchestration":{"mode":"agent-workflow"},
            }),
        )
        .unwrap_or_else(|error| panic!("{harness}/{model}: {error}"));
        assert_eq!(
            configured["data"]["role_runtime_bindings"][product_role]["harness_ref"],
            harness
        );
        assert_eq!(
            configured["data"]["role_agent_bindings"][team_role],
            defaults["role_agent_bindings"][team_role]
        );
    }
}

#[test]
fn only_team_manager_roles_can_be_selected_for_project_orchestration() {
    let dir = tempfile::tempdir().unwrap();
    let e = project_engine(dir.path());
    let project = command(
        &e,
        "project.create",
        None,
        json!({"title":"Manager role boundary"}),
    )
    .unwrap();
    let project_id = project["id"].as_str().unwrap();
    let defaults = e.configuration_defaults(Some(project_id)).unwrap();
    let error = command(
        &e,
        "project.configuration.update",
        Some(project_id),
        json!({
            "workflow_ref": defaults["workflow_ref"],
            "role_agent_bindings": defaults["role_agent_bindings"],
            "orchestrator_role_ref": "software-development.role-product-project-manager:1",
        }),
    )
    .unwrap_err();
    assert!(error.message.contains("只有团队主管角色"), "{error}");
    let saved = command(
        &e,
        "project.configuration.update",
        Some(project_id),
        json!({
            "workflow_ref": defaults["workflow_ref"],
            "role_agent_bindings": defaults["role_agent_bindings"],
            "orchestrator_role_ref": defaults["orchestrator_role_ref"],
            "harness_permission_ref": defaults["harness_permission_ref"],
            "sandbox_permission_ref": defaults["sandbox_permission_ref"],
        }),
    )
    .unwrap();
    assert_eq!(
        saved["data"]["orchestrator_role_ref"],
        defaults["orchestrator_role_ref"]
    );
    let state = e.store.snapshot().unwrap();
    assert!(state.sessions.is_empty());
    assert!(!state.governance.iter().any(|r| matches!(
        r.r#type.as_str(),
        "workflow_instance" | "workflow_controller"
    )));
}

#[test]
fn deferred_feature_creation_freezes_inputs_and_configuration_until_explicit_start() {
    let dir = tempfile::tempdir().unwrap();
    let e = project_engine(dir.path());
    let project = command(
        &e,
        "project.create",
        None,
        json!({"title":"Create then start"}),
    )
    .unwrap();
    let project_id = project["id"].as_str().unwrap();
    let defaults = e.configuration_defaults(Some(project_id)).unwrap();
    let legacy_role = defaults["orchestrator_role_ref"].as_str().unwrap();
    let state = e.store.snapshot().unwrap();
    let mut successor = state.configuration(legacy_role).unwrap().source();
    successor.revision += 1;
    successor.name = "Revised manager".into();
    let revised_role = successor.into_record().unwrap();
    e.store
        .seed_fixture_state(None, &mut |state| {
            state.governance.push(revised_role.clone());
            Ok(Value::Null)
        })
        .unwrap();
    let role = revised_role.id.as_str();
    let mut bindings = defaults["role_agent_bindings"].clone();
    bindings[role] = bindings[legacy_role].clone();
    let spec = command(&e, "spec.create", None, json!({
        "name":"Start input content", "scope":format!("project:{project_id}"),
        "data":{"schema_version":3,"body":"提供明确的业务背景。","checks":[{"key":"brief","name":"业务背景","instructions":"说明工作目标。"}]}
    })).unwrap();
    let delivery = command(
        &e,
        "delivery_type.create",
        None,
        json!({
            "name":"Start input", "scope":format!("project:{project_id}"), "spec_refs":[spec["id"]],
            "data":{"format":"json","content_schema":{"type":"object"}}
        }),
    )
    .unwrap();
    let draft = command(
        &e,
        "workflow.create",
        None,
        json!({
            "name":"Explicit start", "document":{"schema_version":6,
                "orchestrator_role_ref":role,
                "inputs":{"brief":{"delivery_ref":delivery["id"],"required":true}},
                "stages":[{"key":"work","name":"Work"}],
                "steps":[{"key":"done","name":"Done","stage":"work","executor":{"type":"control"}}]
            }
        }),
    )
    .unwrap();
    let workflow = command(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let _selected = command(
        &e,
        "project.configuration.update",
        Some(project_id),
        json!({
            "workflow_ref":workflow["id"], "role_agent_bindings":bindings,
            "orchestration":{"mode":"agent-workflow"}
        }),
    )
    .unwrap();
    let feature_id = id();
    e.write_domain_entity(
        "fixture-digest",
        &Default::default(),
        &Command {
            command_id: id(),
            target: Some(feature_id.clone()),
            expected_revision: Some(0),
            payload: json!({
                "type_ref": "software-development.feature:1",
                "data": {"title": "Draft Feature", "initial_requirement": "保存需求后显式启动。"},
                "relations": {},
            }),
        },
        &InvocationContext::human(Some(project_id.into())),
    )
    .unwrap();
    e.drive_controllers().unwrap();
    let state = e.store.snapshot().unwrap();
    assert!(state.sessions.is_empty() && state.turns.is_empty());
    assert!(!state.governance.iter().any(|r| matches!(
        r.r#type.as_str(),
        "workflow_instance" | "workflow_controller" | "workflow_driver"
    )));
    drop(e);
    let e = project_engine(dir.path());
    let binding = DomainWorkflowBinding {
        digest: "fixture-digest".into(),
        owner_type: "software-development.feature:1".into(),
        input: "brief".into(),
        outputs: Default::default(),
    };
    let started = e
        .start_domain_workflow(
            &Command {
                command_id: id(),
                target: Some(feature_id.clone()),
                expected_revision: Some(1),
                payload: json!({
                    "workflow_ref": workflow["id"],
                    "role_agent_bindings": bindings,
                    "orchestration": {"mode": "agent-workflow"},
                    "inputs": {},
                }),
            },
            &binding,
        )
        .unwrap();
    let state = e.store.snapshot().unwrap();
    let root = state
        .configuration(started["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        root.data["user_request"]["initial_requirement"],
        "保存需求后显式启动。"
    );
    let driver = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_driver" && r.definition_id == root.id)
        .unwrap();
    assert_eq!(driver.data["mode"], "agent-workflow");
    let controller = state
        .configuration(driver.data["controller_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(controller.data["role_ref"], role);
    assert_eq!(controller.data["agent_revision_id"], bindings[role]);
    assert!(command(&e, "workflow.start", Some(&feature_id), json!({})).is_err());
}

#[test]
fn dsh_agents_can_be_bound_to_the_factory_manager_and_worker_roles() {
    let dir = tempfile::tempdir().unwrap();
    let e = project_engine(dir.path());
    let project = command(
        &e,
        "project.create",
        None,
        json!({"title":"DSH orchestration"}),
    )
    .unwrap();
    let project_id = project["id"].as_str().unwrap();
    let defaults = e.configuration_defaults(Some(project_id)).unwrap();
    let bindings = defaults["role_agent_bindings"].clone();
    let runtime_bindings = json!({
        "software-development.role-team-manager:2": {
            "harness_ref": "builtin-harness-dsh-multi-provider:3",
            "model_ref": "builtin-model-glm-5-3:1"
        },
        "software-development.role-analyst:2": {
            "harness_ref": "builtin-harness-dsh-multi-provider:3",
            "model_ref": "builtin-model-glm-5-3:1"
        }
    });
    let saved = command(
        &e,
        "project.configuration.update",
        Some(project_id),
        json!({
            "workflow_ref": defaults["workflow_ref"],
            "role_agent_bindings": bindings,
            "role_runtime_bindings": runtime_bindings,
            "orchestrator_role_ref": "software-development.role-team-manager:2",
            "orchestration": {"mode": "agent-workflow"},
            "harness_permission_ref": defaults["harness_permission_ref"],
            "sandbox_permission_ref": defaults["sandbox_permission_ref"],
        }),
    )
    .unwrap();
    assert_eq!(saved["data"]["role_agent_bindings"], bindings);
    assert_eq!(saved["data"]["role_runtime_bindings"], runtime_bindings);
    assert_eq!(
        saved["data"]["orchestrator_role_ref"],
        "software-development.role-team-manager:2"
    );
}

#[test]
fn dsh_workers_compile_custom_workflows_without_platform_tool_grants() {
    let dir = tempfile::tempdir().unwrap();
    let e = project_engine(dir.path());
    let before = e.store.snapshot().unwrap();
    // A custom permission context with no step tool grants.
    let mut source = selected_harness_profile(&before).unwrap().clone();
    source.data["step_grants"] = json!([]);
    let context = command(&e, "permission.profile.create", None, {
        let mut payload = json!({"name":"Bridge-free context","scope":"global","data":source.data});
        for (key, value) in &source.refs {
            payload[key] = value.clone();
        }
        payload
    })
    .unwrap();
    let draft = command(
        &e,
        "workflow.create",
        None,
        json!({"name":"Dsh worker flow","document":{"schema_version":6,"stages":[{"key":"work","name":"Work","default_role_ref":"software-development.role-analyst:2"}],"steps":[
            {"key":"draft","name":"Draft","stage":"work","executor":{"type":"agent"},"task_instructions":"Write the document","outputs":{"document":{"delivery_ref":crate::runtime::shipped("software-development.delivery-review")}}}
        ]}}),
    )
    .unwrap();
    let workflow = command(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let project = command(&e, "project.create", None, json!({"title":"Dsh workers"})).unwrap();
    let project_id = project["id"].as_str().unwrap();
    // Bind a DSH analyst via `role_runtime_bindings` to a custom workflow that uses the explicit profile.
    let bindings =
        e.configuration_defaults(Some(project_id)).unwrap()["role_agent_bindings"].clone();
    let runtime_bindings = json!({
        "software-development.role-analyst:2": {
            "harness_ref": "builtin-harness-dsh-multi-provider:3",
            "model_ref": "builtin-model-glm-5-3:1"
        }
    });
    let saved = command(
        &e,
        "project.configuration.update",
        Some(project_id),
        json!({
            "orchestration":{"mode":"manual"},"workflow_ref": workflow["id"],
            "role_agent_bindings": bindings,
            "role_runtime_bindings": runtime_bindings,
            "harness_permission_ref": context["id"],
        }),
    )
    .unwrap();
    assert_eq!(
        saved["data"]["role_runtime_bindings"]["software-development.role-analyst:2"]["harness_ref"],
        json!("builtin-harness-dsh-multi-provider:3")
    );
}

#[test]
fn project_usage_follows_flattened_agent_and_capability_references() {
    let root = tempfile::tempdir().unwrap();
    let engine = project_engine(root.path());
    let project = command(
        &engine,
        "project.create",
        None,
        json!({"title":"Transitive configuration usage"}),
    )
    .unwrap();
    let defaults = engine
        .configuration_defaults(project["id"].as_str())
        .unwrap();
    let selection = command(
        &engine,
        "project.configuration.update",
        project["id"].as_str(),
        json!({
            "workflow_ref":defaults["workflow_ref"],
            "role_agent_bindings":defaults["role_agent_bindings"],
            "orchestrator_role_ref":defaults["orchestrator_role_ref"],
            "harness_permission_ref":defaults["harness_permission_ref"],
        }),
    )
    .unwrap();
    let state = engine.store.snapshot().unwrap();
    // A project names only the Agent; its model, harness and tools are reached through it.
    let manager = defaults["role_agent_bindings"]
        [defaults["orchestrator_role_ref"].as_str().unwrap()]
    .as_str()
    .unwrap();
    let manager = state.resolve_agent(manager).unwrap();
    for reference in [&manager.model_ref, &manager.harness_ref, &manager.tools[0]] {
        let uses =
            project_configuration_references(&state, state.configuration(reference).unwrap());
        assert!(
            uses.iter().any(|row| row["id"] == selection["id"]),
            "missed transitive use of {reference}"
        );
    }
}

#[test]
fn default_document_structure_and_review_locations_are_real_configuration_rules() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let state = e.store.snapshot().unwrap();
    let defaults = e.configuration_defaults(None).unwrap();
    let workflow: WorkflowDefinition = state
        .configuration(defaults["workflow_ref"].as_str().unwrap())
        .unwrap()
        .decode()
        .unwrap();
    for key in ["requirements", "design"] {
        let step = workflow.steps.iter().find(|s| s.key == key).unwrap();
        let reference = &step.outputs["result"].delivery_ref;
        let delivery = state.configuration(reference).unwrap();
        let spec: ConfiguredSpecification = state
            .configuration(
                reference_list(&delivery.refs, "spec_refs")
                    .unwrap()
                    .first()
                    .unwrap(),
            )
            .unwrap()
            .decode()
            .unwrap();
        let headings = spec
            .checks
            .iter()
            .find_map(|c| match &c.assertion {
                Some(MachineAssertion::RequiredSections { headings }) => Some(headings),
                _ => None,
            })
            .unwrap();
        let valid = headings
            .iter()
            .map(|h| format!("## {h}\nConcrete scope and evidence\n"))
            .collect::<String>();
        let report = e
            .specification_lint(&json!({"delivery_ref":reference,"value":valid}))
            .unwrap();
        assert_eq!(report["structure_valid"], true);
        assert_eq!(report["semantic_quality"], "requires_judgment");
        assert!(
            report["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|check| check["status"] == "requires_judgment")
        );
        let missing = valid.replace(
            &format!("## {}", headings[0]),
            "plain text cannot replace a heading",
        );
        assert_eq!(
            e.specification_lint(&json!({"delivery_ref":reference,"value":missing}))
                .unwrap()["structure_valid"],
            false
        );
    }
    for workflow_ref in ["workflow_ref", "task_workflow_ref"] {
        let doc: WorkflowDefinition = state
            .configuration(defaults[workflow_ref].as_str().unwrap())
            .unwrap()
            .decode()
            .unwrap();
        for step in doc
            .steps
            .iter()
            .filter(|s| s.outputs.values().any(|p| p.content_checks))
        {
            for reference in &step.spec_refs {
                let spec: ConfiguredSpecification =
                    state.configuration(reference).unwrap().decode().unwrap();
                assert!(!spec.checks.is_empty());
                assert!(
                    spec.checks
                        .iter()
                        .any(|c| c.evidence_required || c.assertion.is_some()),
                    "{}",
                    step.key
                );
            }
        }
    }
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_confirmation" || r.r#type == "workflow_output")
    );
}

/// A project keeps the agent revisions it saved. Starting a workflow of an upgraded
/// package must not be refused because the saved revision predates a required skill.
#[test]
fn a_new_workflow_replaces_only_saved_agent_revisions_that_cannot_run_it() {
    let dir = tempfile::tempdir().unwrap();
    let e = project_engine(dir.path());
    let project = command(&e, "project.create", None, json!({"title":"Upgraded"})).unwrap();
    let project_id = project["id"].as_str().unwrap();
    let defaults = e.configuration_defaults(Some(project_id)).unwrap();
    let role = default_role_id("analyst");
    let role = role.as_str();
    let old = defaults["role_agent_bindings"][role].as_str().unwrap();
    let state = e.store.snapshot().unwrap();
    let agent = state.configuration(old).unwrap().source();
    let capability_ref = agent.refs["capability_ref"].as_str().unwrap().to_owned();
    let held = state.resolve_agent(old).unwrap().skills;
    // A skill the saved revision lacks and the next revision carries.
    let skill = state
        .governance
        .iter()
        .find(|r| r.r#type == "skill" && r.scope.is_global() && !held.contains(&r.id))
        .unwrap()
        .id
        .clone();
    let mut capability = state.configuration(&capability_ref).unwrap().source();
    capability.revision += 1;
    capability.refs.insert(
        "skills".into(),
        json!(held.iter().chain([&skill]).collect::<Vec<_>>()),
    );
    let capability = capability.into_record().unwrap();
    let mut next = agent.clone();
    next.revision += 1;
    next.refs
        .insert("capability_ref".into(), json!(capability.id));
    let next = next.into_record().unwrap();
    // The same capability under another identity: a deliberate choice of the project.
    let mut other = agent;
    other.identity = format!("{}-chosen", other.identity);
    let other = other.into_record().unwrap();
    e.store
        .seed_fixture_state(None, &mut |state| {
            state
                .governance
                .extend([capability.clone(), next.clone(), other.clone()]);
            Ok(Value::Null)
        })
        .unwrap();
    let spec = command(&e, "spec.create", None, json!({
        "name":"Start input content", "scope":format!("project:{project_id}"),
        "data":{"schema_version":3,"body":"提供明确的业务背景。","checks":[{"key":"brief","name":"业务背景","instructions":"说明工作目标。"}]}
    })).unwrap();
    let brief = command(
        &e,
        "delivery_type.create",
        None,
        json!({
            "name":"Start input", "scope":format!("project:{project_id}"), "spec_refs":[spec["id"]],
            "data":{"format":"json","content_schema":{"type":"object"}}
        }),
    )
    .unwrap();
    let publish = |skills: Value| {
        let draft = command(
            &e,
            "workflow.create",
            None,
            json!({"name":"Upgraded flow","document":{"schema_version":6,
                "inputs":{"brief":{"delivery_ref":brief["id"],"required":true}},
                "stages":[{"key":"work","name":"Work","default_role_ref":role}],
                "steps":[{"key":"draft","name":"Draft","stage":"work","executor":{"type":"agent"},
                    "required_skill_refs":skills,"task_instructions":"Write the document",
                    "outputs":{"document":{"delivery_ref":crate::runtime::shipped("software-development.delivery-review")}}}]}}),
        )
        .unwrap();
        command(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap()["id"].clone()
    };
    let (plain, demanding) = (publish(json!([])), publish(json!([skill])));
    let save = |agent: &str| {
        let mut bindings = defaults["role_agent_bindings"].clone();
        bindings[role] = json!(agent);
        command(
            &e,
            "project.configuration.update",
            Some(project_id),
            json!({"workflow_ref":plain,"role_agent_bindings":bindings,"orchestration":{"mode":"manual"}}),
        )
        .unwrap();
    };
    let start = |workflow: &Value| {
        let feature = id();
        e.write_domain_entity(
            "fixture-digest",
            &Default::default(),
            &Command {
                command_id: id(),
                target: Some(feature.clone()),
                expected_revision: Some(0),
                payload: json!({"type_ref":"software-development.feature:1",
                    "data":{"title":"After upgrade"},"relations":{}}),
            },
            &InvocationContext::human(Some(project_id.into())),
        )?;
        let mut bindings = defaults["role_agent_bindings"].clone();
        bindings[role] = json!(next.id);
        let started = e.start_domain_workflow(
            &Command {
                command_id: id(),
                target: Some(feature),
                expected_revision: Some(1),
                payload: json!({"workflow_ref":workflow,"role_agent_bindings":bindings,
                    "orchestration":{"mode":"manual"},"inputs":{}}),
            },
            &DomainWorkflowBinding {
                digest: "fixture-digest".into(),
                owner_type: "software-development.feature:1".into(),
                input: "brief".into(),
                outputs: Default::default(),
            },
        )?;
        let state = e.store.snapshot()?;
        let instance = state.configuration(started["id"].as_str().unwrap())?;
        Ok::<_, Error>(instance.data["role_agent_bindings"][role].clone())
    };
    save(old);
    assert_eq!(start(&plain).unwrap(), json!(old), "a working choice stays");
    assert_eq!(start(&demanding).unwrap(), json!(next.id));
    save(&other.id);
    let refused = start(&demanding).unwrap_err();
    assert!(refused.message.contains("缺少必需 Skill"), "{refused}");
}
