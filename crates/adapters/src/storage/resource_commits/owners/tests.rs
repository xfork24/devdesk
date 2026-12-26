use super::*;
use std::sync::mpsc::{self, Receiver, Sender};

pub(super) struct Pause(String, Sender<()>, Receiver<()>);
pub(super) fn pause(owners: &Owners, id: &str) {
    let mut guard = owners.pause.lock().unwrap();
    if guard.as_ref().is_some_and(|p| p.0 == id) {
        let p = guard.take().unwrap();
        drop(guard);
        p.1.send(()).unwrap();
        p.2.recv_timeout(Duration::from_secs(8)).unwrap();
    }
}

fn fixture(dir: &Path, id: &str) -> Arc<SqliteStore> {
    let path = SqliteStore::project_path(dir, id).unwrap();
    let (root, lock) = lock_dataset(&path).unwrap();
    drop(open_engineering_layout(&root.join("project.sqlite3"), true).unwrap());
    drop(lock);
    let store = Arc::new(SqliteStore::open_project(dir, id).unwrap());
    for name in ["a", "b"] {
        let data = json!({"project_id":id,"owner_id":"same","root_instance_id":name,"status":"running","paused":false,"cancel_requested":false,"workflow_ref":"flow:1","control_version":1,"active_plan_revision_id":"plan","plan":{"workflow_ref":"flow:1"},"steps":[{"id":name,"workflow_instance_id":name,"step":"first","node_id":"first","status":"running","outputs":{}},{"id":format!("next-{name}"),"workflow_instance_id":name,"step":"second","node_id":"second","status":"waiting","outputs":{}}]});
        let record = ConfigurationRecord {
            id: name.into(),
            r#type: "workflow_instance".into(),
            definition_id: "same".into(),
            scope: Scope::project(id),
            name: name.into(),
            version: 1,
            revision: 1,
            created_at: 1,
            supersedes: None,
            immutable: false,
            refs: References::new(),
            content_hash: content_digest(&References::new(), &data),
            data,
        };
        let p = command(
            &format!("create-{name}"),
            ResourceKey::new("governance", name),
            0,
            record.to_storage(),
        );
        store.submit_changes(&p).unwrap();
        let p = command(
            &format!("context-{name}"),
            ResourceKey::new("context", name),
            0,
            json!({"id":name,"revision":1,"owner_id":"same","content":"old"}),
        );
        store.submit_changes(&p).unwrap();
    }
    store
}
fn command(cmd: &str, key: ResourceKey, revision: u64, value: Value) -> PreparedChangeSet {
    PreparedChangeSet {
        command_id: cmd.into(),
        fingerprint: configuration_hash(&(cmd, &key, &value)),
        read_set: ReadSet::new(vec![ResourceVersion {
            resource: key.clone(),
            revision,
        }])
        .unwrap(),
        changes: vec![ResourceChange {
            resource: key,
            value,
        }],
        time: 5,
        result: json!({"ok":cmd}),
    }
}
fn edit(cmd: &str, name: &str) -> PreparedChangeSet {
    command(
        cmd,
        ResourceKey::new("context", name),
        1,
        json!({"id":name,"revision":2,"owner_id":"same","content":cmd}),
    )
}
fn step(cmd: &str, name: &str) -> PreparedChangeSet {
    command(
        cmd,
        ResourceKey::new("workflow_step", json!([name, name]).to_string()),
        1,
        json!({"id":name,"workflow_instance_id":name,"step":"first","node_id":"first","status":"completed","outputs":{}}),
    )
}
fn verify(store: &SqliteStore, p: &PreparedChangeSet) -> u64 {
    let result = store.submit_changes(p).unwrap();
    assert!(result.applied);
    let replay = store.submit_changes(p).unwrap();
    assert!(!replay.applied);
    assert_eq!(result.receipt.cursor, replay.receipt.cursor);
    let row = &store
        .read_resources(&[p.changes[0].resource.clone()])
        .unwrap()[0];
    assert_eq!(row.revision, 2);
    assert_eq!(row.value.as_ref(), Some(&p.changes[0].value));
    result.receipt.cursor
}
const PROJECT: &str = "985a06d7-209d-4a19-b5d9-f8bd9d711617";
#[test]
fn owners_commit_before_another_owner_and_the_project_writer_are_released() {
    for (first, other) in [("a", "b"), ("b", "a")] {
        let temp = tempfile::tempdir().unwrap();
        let store = fixture(temp.path(), PROJECT);
        let second = fixture(temp.path(), "985a06d7-209d-4a19-b5d9-f8bd9d711618");
        let (started, ready) = mpsc::channel();
        let (release, stopped) = mpsc::channel();
        *store.connection.owners().unwrap().pause.lock().unwrap() =
            Some(Pause("paused".into(), started, stopped));
        let db = Connection::open(store.root.join("project.sqlite3")).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        let handle = std::thread::spawn({
            let store = store.clone();
            move || verify(&store, &step("paused", first))
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        let b = verify(&store, &step("other", other));
        let keys = [
            ResourceKey::new("governance", other),
            ResourceKey::new("workflow_header", other),
            step("other", other).changes[0].resource.clone(),
        ];
        let local = store.read_resources(&keys).unwrap();
        assert_eq!(
            local[0].value.as_ref().unwrap()["data"]["steps"][0]["status"],
            "completed"
        );
        verify(&second, &step("other", first));
        verify(&store, &edit("edit-a", "a"));
        let last = verify(&store, &edit("edit-b", "b"));
        assert_eq!(
            store.submit_changes(&edit("other", "a")).unwrap_err().code,
            "invalid_params"
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM operations WHERE id IN ('other','edit-a','edit-b')",
                [],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
            0
        );
        release.send(()).unwrap();
        assert!(handle.join().unwrap() < b);
        db.execute_batch("ROLLBACK").unwrap();
        assert_eq!(store.event_cursor().unwrap(), last);
        assert_eq!(json!(store.read_resources(&keys).unwrap()), json!(local));
        let rows = store.events_after(b, 32).unwrap();
        assert_eq!(rows.len(), 2);
        let owner = store
            .connection
            .owners()
            .unwrap()
            .database(&Owner::Workflow(first.into()))
            .unwrap();
        let db = owner.read().unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM history", [], |r| r.get::<_, usize>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            db.query_row("SELECT version FROM steps WHERE ordinal=1", [], |r| r
                .get::<_, usize>(0))
                .unwrap(),
            1
        );
    }
}
#[test]
fn crash_replays_only_the_committed_tail_and_missing_files_fail_closed() {
    const KEY: &str = "DEVDESK_TEST_OWNER_EXIT";
    if let Some(path) = std::env::var_os(KEY) {
        let store = fixture(Path::new(&path), PROJECT);
        verify(&store, &edit("durable", "a"));
        verify(&store, &step("advance", "b"));
        std::process::exit(42);
    }
    let temp = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "crash_replays_only_the_committed_tail_and_missing_files_fail_closed",
            "--test-threads=1",
        ])
        .env(KEY, temp.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(42));
    let mut position = 0;
    for _ in 0..2 {
        let store = SqliteStore::open_project(temp.path(), PROJECT).unwrap();
        for p in [edit("durable", "a"), step("advance", "b")] {
            let outcome = store.submit_changes(&p).unwrap();
            assert!(!outcome.applied);
            assert_eq!(outcome.receipt.result, p.result);
            assert_eq!(
                store
                    .read_resources(&[p.changes[0].resource.clone()])
                    .unwrap()[0]
                    .revision,
                2
            );
        }
        let cursor = store.event_cursor().unwrap();
        assert!(position == 0 || cursor == position);
        position = cursor;
    }
    let file = SqliteStore::project_path(temp.path(), PROJECT)
        .unwrap()
        .join("owners-v1")
        .join(format!("{}.sqlite3", Owner::Material("a".into()).file()));
    fs::remove_file(&file).unwrap();
    assert!(SqliteStore::open_project(temp.path(), PROJECT).is_err());
    assert!(!file.exists());
}

#[test]
fn same_revision_has_one_winner_and_a_mixed_batch_never_partially_applies() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let barrier = Arc::new(std::sync::Barrier::new(100));
    let handles = (0..100)
        .map(|n| {
            let store = store.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let p = edit(&format!("contend-{n}"), "a");
                barrier.wait();
                match store.submit_changes(&p) {
                    Ok(o) => usize::from(o.applied),
                    Err(e) => {
                        assert_eq!(e.code, "revision_conflict");
                        0
                    }
                }
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        handles
            .into_iter()
            .map(|t| t.join().unwrap())
            .sum::<usize>(),
        1
    );
    let mut mixed = edit("mixed", "b");
    let stale = edit("stale", "a");
    mixed.read_set = mixed
        .read_set
        .merge(stale.read_set.versions().iter().cloned())
        .unwrap();
    mixed.changes.extend(stale.changes);
    assert_eq!(
        store.submit_changes(&mixed).unwrap_err().code,
        "revision_conflict"
    );
    verify(&store, &edit("valid", "b"));
}

#[test]
fn stopped_backup_restores_receipts_and_v66_remains_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let backup = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let p = step("backup", "b");
    let cursor = verify(&store, &p);
    let root = store.root.clone();
    drop(store);
    fn copy_tree(source: &Path, dest: &Path) {
        fs::create_dir_all(dest).unwrap();
        for file in fs::read_dir(source).unwrap() {
            let file = file.unwrap();
            let new = dest.join(file.file_name());
            if file.file_type().unwrap().is_dir() {
                copy_tree(&file.path(), &new)
            } else {
                fs::copy(file.path(), new).unwrap();
            }
        }
    }
    copy_tree(
        &root,
        &SqliteStore::project_path(backup.path(), PROJECT).unwrap(),
    );
    let restored = SqliteStore::open_project(backup.path(), PROJECT).unwrap();
    let outcome = restored.submit_changes(&p).unwrap();
    assert!(!outcome.applied);
    assert_eq!(outcome.receipt.cursor, cursor);
    verify(&restored, &step("after-restore", "a"));
    let old = tempfile::tempdir().unwrap();
    let path = SqliteStore::project_path(old.path(), PROJECT).unwrap();
    let (_root, lock) = lock_dataset(&path).unwrap();
    let db = path.join("project.sqlite3");
    drop(open_engineering_layout(&db, false).unwrap());
    drop(lock);
    let reopened = open_engineering_layout(&db, true).unwrap();
    assert_eq!(
        reopened
            .query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        66
    );
    assert!(!path.join("owners-v1").exists());
}

#[test]
fn prior_guard_change_rejects_stale_commit_and_shared_changes_remain_atomic() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let mut dependent = edit("use-old", "b");
    dependent.read_set = dependent
        .read_set
        .merge([ResourceVersion {
            resource: ResourceKey::new("context", "a"),
            revision: 1,
        }])
        .unwrap();
    verify(&store, &edit("revoke", "a"));
    assert_eq!(
        store.submit_changes(&dependent).unwrap_err().code,
        "revision_conflict"
    );
    let mut mixed = edit("multi", "b");
    let patch = step("unused", "a");
    mixed.read_set = mixed
        .read_set
        .merge(patch.read_set.versions().iter().cloned())
        .unwrap();
    mixed.changes.extend(patch.changes);
    let result = store.submit_changes(&mixed).unwrap();
    assert!(result.applied);
    assert_eq!(result.receipt.versions.len(), 2);
    assert!(!store.submit_changes(&mixed).unwrap().applied);
    let rows = store
        .read_resources(
            &mixed
                .changes
                .iter()
                .map(|c| c.resource.clone())
                .collect::<Vec<_>>(),
        )
        .unwrap();
    assert!(rows.iter().all(|r| r.revision == 2));
}

#[test]
fn scoped_queries_do_not_drain_unrelated_commits_or_skip_membership() {
    use devdesk_core::read_models::WorkflowReadingView;
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let project = command(
        "project",
        ResourceKey::new("project", PROJECT),
        0,
        json!({"id":PROJECT,"title":"project","revision":1,"execution_mode":"local","workspace":"","concurrency":1}),
    );
    store.submit_changes(&project).unwrap();
    let material = command(
        "material",
        ResourceKey::new("context", "c"),
        0,
        json!({"id":"c","revision":1,"content":"old","owner_id":PROJECT}),
    );
    store.submit_changes(&material).unwrap();
    let frozen = store.catalog_revision().unwrap();
    let block = Connection::open(store.root.join("project.sqlite3")).unwrap();
    block.execute_batch("BEGIN IMMEDIATE").unwrap();
    verify(&store, &step("advance", "a"));
    let p = command(
        "edit",
        ResourceKey::new("context", "c"),
        1,
        json!({"id":"c","revision":2,"content":"edited","owner_id":PROJECT}),
    );
    verify(&store, &p);
    assert_eq!(store.catalog_revision().unwrap(), frozen);
    assert_eq!(store.project_metadata().unwrap().id, PROJECT);
    assert_eq!(
        store.workflow_reason("b", Some("b")).unwrap()["revision"],
        1
    );
    let params = json!({"project_id":PROJECT,"owner_id":PROJECT,"context_id":"c"});
    let read = store
        .workflow_reading(WorkflowReadingView::Contexts, &params)
        .unwrap();
    assert_eq!(read["context"]["content"], "edited");
    let wrong = json!({"owner_id":"absent","context_id":"c"});
    assert!(
        store
            .workflow_reading(WorkflowReadingView::Contexts, &wrong)
            .is_err()
    );
    block.execute_batch("ROLLBACK").unwrap();
    store.event_cursor().unwrap();
    assert_eq!(
        store
            .workflow_reading(WorkflowReadingView::Contexts, &params)
            .unwrap(),
        read
    );
}

#[test]
fn compatibility_patch_checks_every_sibling_and_advances_only_changed_epochs() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let mut cmd = step("reason", "a");
    cmd.changes[0].value["status"] = json!("running");
    cmd.changes[0].value["reason"] = json!("changed");
    verify(&store, &cmd);
    let snapshot = || {
        let conn = store.connection.read().unwrap();
        let version =
            |kind: &str, id: &str| current_revision(&conn, &ResourceKey::new(kind, id)).unwrap();
        let key = json!(["a", "a"]).to_string();
        [
            version("workflow_step", &key),
            version("workflow_step_authority", &key),
            version("collection", "workflow-capacity:a"),
            version("workflow_header", "a"),
        ]
    };
    assert_eq!(snapshot(), [2, 1, 1, 1]);
    let mut next = step("finish", "a");
    next.read_set = ReadSet::new(vec![ResourceVersion {
        resource: next.changes[0].resource.clone(),
        revision: 2,
    }])
    .unwrap();
    store.submit_changes(&next).unwrap();
    assert_eq!(snapshot(), [3, 2, 2, 1]);
    let mut conn = store.connection.lock().unwrap();
    let tx = conn.transaction().unwrap();
    tx.execute(
        "INSERT INTO owner_step_patch(instance,execution,ordinal) VALUES('a','a',0)",
        [],
    )
    .unwrap();
    for assignment in [
        "json_set(data,'$.steps[0].status','running','$.steps[1].status','failed')",
        "json_set(data,'$.steps[0].id','unexpected')",
        "json_set(data,'$.steps[0].status','running','$.paused',1)",
    ] {
        let error = tx
            .execute(
                &format!("UPDATE governance_records SET data={assignment} WHERE id='a'"),
                [],
            )
            .unwrap_err();
        assert!(error.to_string().contains("unproved step patch"), "{error}");
    }
    tx.rollback().unwrap();
    drop(conn);
    assert_eq!(snapshot(), [3, 2, 2, 1]);
}
