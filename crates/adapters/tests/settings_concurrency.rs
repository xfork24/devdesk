use devdesk_adapters::{GlobalStore, SqliteStore, performance};
use devdesk_core::{
    Command, InvocationContext, ProjectStore, ResourceCommitStore,
    concurrency::{ReadSet, ResourceVersion},
    settings,
};
use serde_json::{Value, json};

fn save(
    store: &dyn ProjectStore,
    baseline: &[ResourceVersion],
    id: &str,
    payload: Value,
) -> devdesk_domain::Result<devdesk_core::concurrency::CommitReceipt> {
    let guards = baseline
        .iter()
        .filter(|v| payload.get(&v.resource.id).is_some())
        .cloned()
        .collect();
    settings::save(
        store,
        &Command {
            command_id: id.into(),
            target: None,
            expected_revision: None,
            payload,
        },
        &ReadSet::new(guards)?,
        &InvocationContext::human(None),
    )
}

#[test]
fn independent_edits_commit_but_stale_same_field_cannot_overwrite() {
    let directory = tempfile::tempdir().unwrap();
    let store = GlobalStore::open(directory.path()).unwrap();
    assert_eq!(store.concurrency().unwrap(), 32);
    let baseline = settings::read(&store).unwrap().versions;
    let first = save(
        &store,
        &baseline,
        "concurrency",
        json!({"global_concurrency":7}),
    )
    .unwrap();
    save(
        &store,
        &baseline,
        "provider",
        json!({"default_harness":"dsh"}),
    )
    .unwrap();
    save(
        &store,
        &baseline,
        "project-default",
        json!({"default_project_concurrency":12}),
    )
    .unwrap();
    let conflict = save(&store, &baseline, "stale", json!({"global_concurrency":2})).unwrap_err();
    assert_eq!(conflict.code, "revision_conflict");
    let current = settings::read(&store).unwrap();
    assert_eq!(current.global_concurrency, 7);
    assert_eq!(store.concurrency().unwrap(), 7);
    assert_eq!(current.default_project_concurrency, 12);
    assert_eq!(
        current.default_harness,
        devdesk_domain::HarnessProvider::Dsh
    );
    save(
        &store,
        &current.versions,
        "newer",
        json!({"global_concurrency":8}),
    )
    .unwrap();
    let replay = save(
        &store,
        &baseline,
        "concurrency",
        json!({"global_concurrency":7}),
    )
    .unwrap();
    assert_eq!(replay.cursor, first.cursor);
    assert_eq!(replay.versions, first.versions);
    assert_eq!(replay.result, first.result);
    assert_eq!(settings::read(&store).unwrap().global_concurrency, 8);
    assert!(
        save(
            &store,
            &baseline,
            "concurrency",
            json!({"global_concurrency":9})
        )
        .is_err()
    );
    assert_eq!(store.events_after(0, 100).unwrap().len(), 4);
}

#[test]
fn invalid_batches_and_missing_guards_leave_both_settings_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let store = GlobalStore::open(directory.path()).unwrap();
    let baseline = settings::read(&store).unwrap();
    for (i, payload) in [
        json!({}),
        json!({"default_harness":"dsh","global_concurrency":0}),
        json!({"default_harness":null}),
        json!({"global_concurrency":33}),
        json!({"unknown":1}),
        json!({"global_concurrency":1.5}),
        json!({"global_concurrency":7,"default_project_concurrency":0}),
        json!({"default_project_concurrency":33}),
        json!({"default_project_concurrency":1.5}),
        json!({"default_project_concurrency":null}),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(save(&store, &baseline.versions, &format!("invalid-{i}"), payload).is_err());
    }
    let missing = save(&store, &[], "missing", json!({"default_harness":"dsh"})).unwrap_err();
    assert_eq!(missing.code, "precondition_required");
    let command = Command {
        command_id: "extra".into(),
        target: None,
        expected_revision: None,
        payload: json!({"default_harness":"dsh"}),
    };
    assert!(
        settings::save(
            &store,
            &command,
            &ReadSet::new(baseline.versions.clone()).unwrap(),
            &InvocationContext::human(None)
        )
        .is_err()
    );
    assert_eq!(
        serde_json::to_value(settings::read(&store).unwrap()).unwrap(),
        serde_json::to_value(baseline).unwrap()
    );
    assert!(store.events_after(0, 100).unwrap().is_empty());
}

#[test]
fn configuration_namespace_is_explicit_and_reads_never_restore_history() {
    let directory = tempfile::tempdir().unwrap();
    let store = GlobalStore::open(&directory.path().join("global")).unwrap();
    let trace = performance::Trace::start();
    settings::read(&store).unwrap();
    assert!(trace.finish()["spans"]["global.full_snapshot"].is_null());
    let engineering = SqliteStore::open_project(
        &directory.path().join("project"),
        "c8516249-60a3-444a-988d-e5bf0e257611",
    )
    .unwrap();
    assert_eq!(
        settings::read(&engineering).unwrap_err().code,
        "invalid_scope"
    );
    assert_eq!(
        save(
            &engineering,
            &[],
            "wrong-namespace",
            json!({"global_concurrency":7})
        )
        .unwrap_err()
        .code,
        "invalid_scope"
    );
}

#[test]
fn host_tuning_is_one_guarded_profile_and_only_changes_after_startup() {
    let dir = tempfile::tempdir().unwrap();
    let store = GlobalStore::open(dir.path()).unwrap();
    let live = *devdesk_adapters::host_tuning::active();
    let baseline = settings::read(&store).unwrap();
    assert!(baseline.host_tuning.is_none());
    let saved = settings::HostTuning {
        service_slots: 1000,
        project_readers: 9,
        background_jobs: 12,
        ..Default::default()
    };
    let payload = json!({"host_tuning":saved});
    for (field, value) in [
        ("project_readers", json!(0)),
        ("host_connections", json!(16)),
        ("worker_per_entry", json!(25)),
        ("service_slots", json!(1001)),
        ("statement_cache", json!(-1)),
        ("unknown", json!(5)),
    ] {
        let mut invalid = payload.clone();
        invalid["host_tuning"][field] = value;
        assert!(save(&store, &baseline.versions, field, invalid).is_err());
    }
    assert!(save(&store, &[], "unguarded", payload.clone()).is_err());
    let first = save(&store, &baseline.versions, "save-profile", payload.clone()).unwrap();
    assert_eq!(
        save(&store, &baseline.versions, "save-profile", payload.clone())
            .unwrap()
            .cursor,
        first.cursor
    );
    assert_eq!(
        save(&store, &baseline.versions, "lost-update", payload)
            .unwrap_err()
            .code,
        "revision_conflict"
    );
    assert_eq!(*devdesk_adapters::host_tuning::active(), live);
    drop(store);
    let reopened = GlobalStore::open(dir.path()).unwrap();
    assert_eq!(settings::read(&reopened).unwrap().host_tuning, Some(saved));
}
