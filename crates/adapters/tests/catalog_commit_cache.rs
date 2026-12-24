use devdesk_adapters::{FileArtifacts, GlobalStore, SqliteStore, performance};
use devdesk_core::{CatalogStore, Engine, ProjectStore, ResourceCommitStore, concurrency::*};
use devdesk_domain::{TEMPLATE_CATALOG_STATE, content_digest};
use serde_json::{Value, json};
use std::sync::Arc;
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
/// A global catalog and one project that has already adopted it.
fn synced_stores(root: &std::path::Path) -> (Arc<GlobalStore>, Arc<SqliteStore>, Engine) {
    let global = Arc::new(GlobalStore::open(root).unwrap());
    let _global_engine = initialized(global.clone());
    let project = "c8516249-60a3-444a-988d-e5bf0e257611";
    let store = Arc::new(SqliteStore::open_project(root, project).unwrap());
    let engine = initialized(store.clone());
    engine
        .sync_shared_configuration(global.as_ref(), None)
        .unwrap();
    (global, store, engine)
}
fn change(id: &str, kind: &str, key: &str, value: Value) -> PreparedChangeSet {
    let resource = ResourceKey::new(kind, key);
    PreparedChangeSet {
        command_id: id.into(),
        fingerprint: id.into(),
        read_set: ReadSet::new(vec![ResourceVersion {
            resource: resource.clone(),
            revision: 0,
        }])
        .unwrap(),
        changes: vec![ResourceChange { resource, value }],
        result: Value::Null,
        time: 1,
    }
}
#[test]
fn ordinary_resource_commits_preserve_the_source_view_and_source_commits_refresh_it() {
    let root = tempfile::tempdir().unwrap();
    let store = GlobalStore::open(root.path()).unwrap();
    let before = store.configuration_snapshot().unwrap();
    store
        .commit_changes(&change(
            "preference",
            "setting",
            "global_concurrency",
            json!(8),
        ))
        .unwrap();
    let trace = performance::Trace::start();
    let after = store.configuration_snapshot().unwrap();
    let trace = trace.finish();
    assert!(Arc::ptr_eq(&before, &after));
    assert!(trace["spans"]["catalog.build"].is_null());
    let source = ResourceKey::new("source", "cache-spec:1");
    let head = ResourceKey::new("source_head", "cache-spec");
    store.commit_changes(&PreparedChangeSet {
        command_id:"source-publication".into(),fingerprint:"source-publication".into(),
        read_set:ReadSet::new(vec![ResourceVersion {resource:source.clone(),revision:0},ResourceVersion {resource:head.clone(),revision:0}]).unwrap(),
        changes:vec![ResourceChange {resource:source,value:json!({"identity":"cache-spec","revision":1,"type":"spec","name":"Cache test","scope":"global","data":{"schema_version":3,"body":"Cache contract","checks":[]}})},ResourceChange {resource:head,value:json!({"reference":"cache-spec:1","revision":1,"type":"spec"})}],result:Value::Null,time:1,
    }).unwrap();
    let fresh = store.configuration_snapshot().unwrap();
    assert!(fresh.revision > before.revision);
    assert!(!Arc::ptr_eq(&before, &fresh));
    assert!(fresh.record("cache-spec:1").is_some());
}
#[test]
fn project_runtime_commits_do_not_rebuild_configuration() {
    let root = tempfile::tempdir().unwrap();
    let project = "c8516249-60a3-444a-988d-e5bf0e257611";
    let store = SqliteStore::open_project(root.path(), project).unwrap();
    let before = store.configuration_snapshot().unwrap();
    store.commit_changes(&change("runtime-context","context","runtime-context",json!({"id":"runtime-context","owner_id":project,"content":"Runtime facts","revision":1}))).unwrap();
    let trace = performance::Trace::start();
    let after = store.configuration_snapshot().unwrap();
    let trace = trace.finish();
    assert!(Arc::ptr_eq(&before, &after));
    assert!(trace["spans"]["catalog.build"].is_null());
}
#[test]
fn a_sync_settles_when_only_the_row_revision_differs() {
    let root = tempfile::tempdir().unwrap();
    let (global, store, engine) = synced_stores(root.path());
    let shared = global.configuration_snapshot().unwrap();
    let shared = shared.record(TEMPLATE_CATALOG_STATE).unwrap();
    // The project row is one write ahead of the global row it was copied from.
    let ahead = shared.revision + 1;
    let database =
        rusqlite::Connection::open(std::path::Path::new(&store.root()).join("project.sqlite3"))
            .unwrap();
    assert_eq!(
        database
            .execute(
                "UPDATE governance_records SET revision=?1 WHERE id=?2",
                rusqlite::params![ahead, TEMPLATE_CATALOG_STATE],
            )
            .unwrap(),
        1
    );
    database
        .execute(
            "UPDATE resource_versions SET revision=?1 WHERE kind='governance' AND resource_id=?2",
            rusqlite::params![ahead, TEMPLATE_CATALOG_STATE],
        )
        .unwrap();
    let drifted = store.configuration_snapshot().unwrap();
    let local = drifted.record(TEMPLATE_CATALOG_STATE).unwrap();
    assert_eq!(local.revision, ahead);
    assert_eq!(local.data, shared.data);
    let before = drifted.revision;

    for _ in 0..2 {
        engine
            .sync_shared_configuration(global.as_ref(), None)
            .unwrap();
        assert_eq!(store.configuration_snapshot().unwrap().revision, before);
    }
}
#[test]
fn a_changed_global_record_still_reaches_the_project() {
    let root = tempfile::tempdir().unwrap();
    let (global, store, engine) = synced_stores(root.path());
    global
        .seed_fixture_state(None, &mut |state| {
            let shared = state
                .governance
                .iter_mut()
                .find(|r| r.id == TEMPLATE_CATALOG_STATE)
                .unwrap();
            shared.data["bundle_version"] = json!("changed-in-the-global-catalog");
            shared.content_hash = content_digest(&shared.refs, &shared.data);
            shared.revision += 1;
            Ok(Value::Null)
        })
        .unwrap();

    engine
        .sync_shared_configuration(global.as_ref(), None)
        .unwrap();

    let shared = global.configuration_snapshot().unwrap();
    let shared = shared.record(TEMPLATE_CATALOG_STATE).unwrap();
    assert_eq!(
        shared.data["bundle_version"],
        "changed-in-the-global-catalog"
    );
    let local = store.configuration_snapshot().unwrap();
    assert_eq!(
        local.record(TEMPLATE_CATALOG_STATE).unwrap().data,
        shared.data
    );
}
