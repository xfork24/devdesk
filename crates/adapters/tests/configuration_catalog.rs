use devdesk_adapters::{FileArtifacts, GlobalStore, SqliteStore, performance};
use devdesk_core::{CatalogStore, Engine, ProjectStore, ResourceCommitStore};
use devdesk_domain::*;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
#[path = "../../../tests/support/runtime.rs"]
mod runtime;

fn initialized(store: Arc<dyn ProjectStore>) -> Engine {
    let engine = Engine::new(
        store.clone(),
        Arc::new(FileArtifacts::new(store.root().into())),
        runtime::adapters(),
    );
    engine.bootstrap().unwrap();
    engine
}
fn source(identity: &str) -> ConfigurationRecord {
    SourceDefinition {
        r#type: "role".into(),
        identity: identity.into(),
        revision: 1,
        name: identity.into(),
        scope: Scope::global(),
        refs: Default::default(),
        data: json!({"instructions":"configuration cache test"}),
    }
    .into_record()
    .unwrap()
}

#[test]
fn importing_the_shared_catalog_keeps_private_role_memberships_in_their_project() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(GlobalStore::open(directory.path()).unwrap());
    let _engine = initialized(store.clone());
    let owner = devdesk_core::id();
    let sibling = devdesk_core::id();
    let mut private = source("project-private-role");
    private.scope = Scope::project(&owner);
    let shared = source("shared-role");
    store
        .seed_fixture_state(None, &mut |state| {
            state.governance.extend([private.clone(), shared.clone()]);
            devdesk_core::register_template_members(state, template_catalog_generation(state));
            Ok(json!({}))
        })
        .unwrap();

    for (project, has_private) in [(owner, true), (sibling, false)] {
        let local = initialized(Arc::new(
            SqliteStore::open_project(directory.path(), &project).unwrap(),
        ));
        local
            .sync_shared_configuration(store.as_ref(), None)
            .unwrap();
        let catalog = local.store.configuration_snapshot().unwrap();
        let has_member = |id: &str| {
            catalog
                .records("template_catalog_member")
                .any(|row| row.definition_id == id)
        };
        assert!(catalog.record(&shared.id).is_some());
        assert!(has_member(&shared.id));
        assert_eq!(catalog.record(&private.id).is_some(), has_private);
        assert_eq!(has_member(&private.id), has_private);
    }
}

#[test]
fn configuration_cache_pins_revisions_and_ignores_fact_only_commits() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(GlobalStore::open(directory.path()).unwrap());
    let _engine = initialized(store.clone());
    runtime::install_software_domain(&_engine);
    let before = store.configuration_snapshot().unwrap();
    let trace = performance::Trace::start();
    assert!(Arc::ptr_eq(
        &before,
        &store.configuration_snapshot().unwrap()
    ));
    let measured = trace.finish();
    assert_eq!(measured["spans"]["catalog.cache_hit"]["calls"], 1);
    assert!(measured["spans"]["global.full_snapshot"].is_null());
    assert!(measured["spans"]["source.load_records"].is_null());
    store
        .seed_fixture_state(None, &mut |state| {
            state.events.push(Event {
                id: 1,
                target: "test".into(),
                kind: "test.fact".into(),
                detail: String::new(),
                time: 0,
            });
            Ok(json!({}))
        })
        .unwrap();
    assert!(Arc::ptr_eq(
        &before,
        &store.configuration_snapshot().unwrap()
    ));
    let added = source("new-source");
    store
        .seed_fixture_state(None, &mut |state| {
            state.governance.push(added.clone());
            Ok(json!({}))
        })
        .unwrap();
    let after = store.configuration_snapshot().unwrap();
    assert!(after.revision > before.revision);
    assert!(before.record(&added.id).is_none());
    assert!(after.record(&added.id).is_some());
    let failed =
        store.seed_fixture_state(None, &mut |_| Err(err("test_rollback", "not committed")));
    assert!(failed.is_err());
    assert!(Arc::ptr_eq(
        &after,
        &store.configuration_snapshot().unwrap()
    ));
}

#[test]
fn configuration_and_events_do_not_decode_unrelated_engineering_history() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(SqliteStore::open(directory.path()).unwrap());
    let _engine = initialized(store.clone());
    runtime::install_software_domain(&_engine);
    // Deliberately damaged, unrelated history detects accidental full-history decoding.
    let conn = rusqlite::Connection::open(directory.path().join("project.sqlite3")).unwrap();
    conn.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    conn.execute("INSERT INTO conversation_events(id,session_id,turn_id,sequence,deduplication_key,kind,content,time) VALUES('unrelated','missing','missing',0,'unrelated','invalid-domain-event','',0)",[]).unwrap();
    assert!(store.snapshot().is_err());
    let trace = performance::Trace::start();
    let catalog = store.configuration_snapshot().unwrap();
    assert!(!catalog.state.governance.is_empty());
    assert!(catalog.state.conversation_events.is_empty());
    assert!(store.events_after(0, 100).is_ok());
    let measured = trace.finish();
    assert!(measured["spans"]["project.full_snapshot"].is_null());
    assert_eq!(measured["spans"]["events.indexed_read"]["calls"], 1);
}

#[test]
fn readonly_catalog_detects_commits_and_listeners_run_after_unlock() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(GlobalStore::open(directory.path()).unwrap());
    let _engine = initialized(store.clone());
    runtime::install_software_domain(&_engine);
    let before = GlobalStore::read_configuration(directory.path()).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let listener: Arc<dyn Fn() + Send + Sync> = {
        let store = store.clone();
        let calls = calls.clone();
        Arc::new(move || {
            assert!(store.configuration_snapshot().is_ok());
            assert!(store.events_after(0, 100).is_ok());
            calls.fetch_add(1, Ordering::SeqCst);
        })
    };
    store.subscribe_changes(Arc::downgrade(&listener));
    let added = source("outside-connection");
    store
        .seed_fixture_state(None, &mut |state| {
            state.governance.push(added.clone());
            Ok(json!({}))
        })
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let after = GlobalStore::read_configuration(directory.path()).unwrap();
    assert!(before.record(&added.id).is_none());
    assert!(after.record(&added.id).is_some());
    assert!(after.revision > before.revision);
}

#[test]
#[ignore = "explicit source scaling profile"]
fn configuration_source_scaling() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(GlobalStore::open(directory.path()).unwrap());
    let _engine = initialized(store.clone());
    runtime::install_software_domain(&_engine);
    let snapshot = store.configuration_snapshot().unwrap();
    let role = snapshot.records("role").next().unwrap().clone();
    for count in [200, 2000, 10000] {
        let mut state = snapshot.state.as_ref().clone();
        for n in state
            .governance
            .iter()
            .filter(|r| r.is_definition())
            .count()..count
        {
            let mut row = role.clone();
            row.definition_id = format!("scaling-role-{n}");
            row.id = format!("{}:1", row.definition_id);
            row.version = 1;
            state.governance.push(row);
        }
        let started = std::time::Instant::now();
        let catalog = devdesk_core::ConfigurationCatalogSnapshot::new(state, 1, true).unwrap();
        let construction = started.elapsed().as_secs_f64() * 1000.0;
        let started = std::time::Instant::now();
        let result =
            devdesk_core::configuration_index(&catalog, &json!({"limit":1000}), None).unwrap();
        println!(
            "{}",
            json!({"sources":count,"construction_ms":construction,"index_ms":started.elapsed().as_secs_f64()*1000.0,"page_bytes":result.to_string().len(),"total":result["total"]})
        );
    }
}

#[test]
fn indexed_membership_retirement_and_heads_match_authoritative_rules() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(GlobalStore::open(directory.path()).unwrap());
    let _engine = initialized(store.clone());
    runtime::install_software_domain(&_engine);
    let mut state = store
        .configuration_snapshot()
        .unwrap()
        .state
        .as_ref()
        .clone();
    let role = state
        .governance
        .iter()
        .find(|r| r.r#type == "role")
        .unwrap()
        .clone();
    let member = state
        .governance
        .iter()
        .find(|r| r.r#type == "template_catalog_member" && r.definition_id == role.id)
        .unwrap()
        .clone();
    state
        .governance
        .iter_mut()
        .find(|r| r.id == TEMPLATE_CATALOG_STATE)
        .unwrap()
        .data["generation"] = json!(2);
    let mut current = member.clone();
    current.id = "new-membership".into();
    current.data["generation"] = json!(2);
    state.governance.push(current);
    for (kind, target, data) in [
        ("role_retirement", role.definition_id.clone(), json!({})),
        ("configuration_retirement", role.id.clone(), json!({})),
        (
            "standard_archive",
            state
                .governance
                .iter()
                .find(|r| r.r#type == "standard")
                .unwrap()
                .id
                .clone(),
            json!({"archived":true}),
        ),
    ] {
        let mut row = role.clone();
        row.id = format!("test-{kind}");
        row.r#type = kind.into();
        row.definition_id = target;
        row.data = data;
        state.governance.push(row);
    }
    let catalog = devdesk_core::ConfigurationCatalogSnapshot::new(state, 2, true).unwrap();
    for record in &catalog.state.governance {
        assert_eq!(
            catalog.is_current(record),
            template_record_current(&catalog.state, record),
            "{}",
            record.id
        );
        assert_eq!(
            catalog.is_retired(record),
            devdesk_core::configuration_retired(&catalog.state, record),
            "{}",
            record.id
        );
        assert_eq!(
            catalog.is_head(record),
            !catalog
                .state
                .governance
                .iter()
                .any(|n| n.r#type == record.r#type
                    && n.definition_id == record.definition_id
                    && n.version > record.version)
        );
    }
    assert!(catalog.is_current(&role));
    assert!(catalog.is_retired(&role));
}

#[test]
fn improvement_revocation_after_restart_commits_one_stop_and_keeps_frozen_policy() {
    use devdesk_core::{
        Command, InvocationContext, ProjectGrant, ProjectRole, concurrency::*,
        extension_runtime::record, id,
    };
    let root = tempfile::tempdir().unwrap();
    let project = id();
    let open = || {
        initialized(Arc::new(
            SqliteStore::open_project(root.path(), &project).unwrap(),
        ))
    };
    let engine = open();
    engine
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"improvement"}),
            },
        )
        .unwrap();
    let policy_id = DEFAULT_IMPROVEMENT_POLICY;
    let mut policy = record(
        "workflow_improvement_policy",
        policy_id.into(),
        Scope::project(&project),
        "policy".into(),
        1,
        None,
        json!({"enabled":true,"baseline_ref":"workflow:1","proposer_ref":"agent:1","proposal_workflow_ref":"proposal:1",
            "required_skill_refs":["skill:1"],"failure_step":"check","failure_code":"failed",
            "feedback_workflow_ref":"feedback:1","verification_cases":[],"max_attempts":2}),
        false,
    );
    policy.id = format!("workflow_improvement_policy:{project}:{policy_id}");
    let mut request = record(
        "workflow_improvement_request",
        project.clone(),
        Scope::project(&project),
        "pending".into(),
        1,
        None,
        json!({"policy_id":policy_id,"policy_ref":policy.id,"policy_revision":1,"policy":policy.data,
          "origin":{"kind":"workflow_failure"},"attempt":1,"asset":"workflow","status":"pending",
          "lifecycle":ImprovementStatus::Pending.lifecycle(&json!({}))}),
        false,
    );
    request.id = format!("workflow_improvement_request:{}", id());
    let changes: Vec<_> = [&policy, &request]
        .into_iter()
        .map(|r| ResourceChange {
            resource: ResourceKey::new("governance", &r.id),
            value: r.to_storage(),
        })
        .collect();
    let prepared = PreparedChangeSet {
        command_id: id(),
        fingerprint: id(),
        read_set: ReadSet::new(
            changes
                .iter()
                .map(|c| ResourceVersion {
                    resource: c.resource.clone(),
                    revision: 0,
                })
                .collect(),
        )
        .unwrap(),
        changes,
        result: json!({"id":request.id}),
        time: 1,
    };
    let admitted = engine.store.commit_changes(&prepared).unwrap();
    assert_eq!(
        admitted.cursor,
        engine.store.commit_changes(&prepared).unwrap().cursor
    );
    let read = |e: &Engine| {
        e.query(
            "query.workflow_improvement",
            &json!({"project_id":project,"id":request.id}),
            0,
        )
        .unwrap()
    };
    assert_eq!(read(&engine)["data"]["status"], "pending");
    let mut revoked = policy.data.clone();
    revoked["enabled"] = json!(false);
    let operator = InvocationContext::project_principal(
        "revoker".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 2,
        },
    )
    .unwrap();
    let disable = Command {
        command_id: id(),
        target: Some(project.clone()),
        expected_revision: Some(1),
        payload: revoked,
    };
    let saved = engine
        .execute_in_context("workflow.improvement.configure", disable.clone(), &operator)
        .unwrap();
    assert_eq!(saved["policy_id"], policy_id);
    assert_eq!(saved["revision"], 2);
    assert_eq!(
        engine
            .execute_in_context("workflow.improvement.configure", disable, &operator)
            .unwrap(),
        saved
    );
    drop(engine);
    let restarted = open();
    restarted.evaluate_workflows().unwrap();
    let stopped = read(&restarted);
    assert_eq!(stopped["revision"], 2);
    assert_eq!(stopped["data"]["reason_code"], "policy_changed");
    assert_eq!(stopped["data"]["status"], "blocked");
    assert_eq!(stopped["data"]["policy"], policy.data);
    assert_eq!(stopped["data"]["lifecycle"]["can_write"], false);
    assert_eq!(stopped["data"]["lifecycle"]["archivable"], true);
    restarted.evaluate_workflows().unwrap();
    assert_eq!(read(&restarted), stopped);
}
