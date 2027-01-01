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
        let data = json!({"project_id":id,"owner_id":"same","root_instance_id":name,"status":"running","paused":false,"cancel_requested":false,"workflow_ref":"flow:1","control_version":1,"active_plan_revision_id":"plan","plan":{"workflow_ref":"flow:1","document":{"steps":[{"key":"first","stage":"st"},{"key":"second","stage":"st"}],"stages":[{"key":"st","name":"stage"}]}},"steps":[{"id":name,"workflow_instance_id":name,"step":"first","node_id":"first","status":"running","outputs":{}},{"id":format!("next-{name}"),"workflow_instance_id":name,"step":"second","node_id":"second","status":"waiting","outputs":{}}]});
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
    assert_eq!(row.revision, p.read_set.require(&row.resource).unwrap() + 1);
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
        let _paused = store
            .connection
            .owners()
            .unwrap()
            .publication
            .lock()
            .unwrap();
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
    let receipt = verify(&store, &p);
    assert_eq!(
        store
            .operational_read("query.tool_calls", &json!({"project_id":PROJECT}))
            .unwrap()["total"],
        0
    );
    let page = store
        .operational_read(
            "query.history",
            &json!({"event_id":receipt,"view":"summary"}),
        )
        .unwrap();
    assert_eq!(page["total"], 1);
    assert_eq!(page["events"][0]["id"], receipt);
    let combined = store
        .operational_read(
            "query.history",
            &json!({"target":"c","include_tool_calls":true,"limit":1}),
        )
        .unwrap();
    assert_eq!(combined["records"][0]["event"]["id"], receipt);
    let workspace = store
        .workspace_reading(&json!({"project_id":PROJECT}))
        .unwrap();
    assert_eq!(workspace["summary"]["running"], 1);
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
    store.connection.checkpoint().unwrap();
    assert_eq!(
        store
            .operational_read(
                "query.history",
                &json!({"event_id":receipt,"view":"summary"})
            )
            .unwrap(),
        page
    );
    assert_eq!(
        store
            .operational_read(
                "query.history",
                &json!({"target":"c","include_tool_calls":true,"limit":1})
            )
            .unwrap(),
        combined
    );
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

#[test]
fn ordered_tail_waits_for_the_hole_but_history_and_continuous_writes_do_not() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let before = store.event_cursor().unwrap();
    let generation = store.scheduling_revision().unwrap();
    let (started, ready) = mpsc::channel();
    let (release, stopped) = mpsc::channel();
    let owners = store.connection.owners().unwrap();
    *owners.pause.lock().unwrap() = Some(Pause("reserved".into(), started, stopped));
    let handle = std::thread::spawn({
        let store = store.clone();
        move || verify(&store, &step("reserved", "a"))
    });
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let first = step("first", "b");
    let cursor = verify(&store, &first);
    let second = command(
        "second",
        ResourceKey::new("workflow_step", json!(["b", "next-b"]).to_string()),
        1,
        json!({"id":"next-b","workflow_instance_id":"b","step":"second","node_id":"second","status":"running","outputs":{}}),
    );
    verify(&store, &second);
    let first_edit = edit("e2", "a");
    let original = verify(&store, &first_edit);
    for rev in 3..=134 {
        let p = command(
            &format!("e{rev}"),
            ResourceKey::new("context", "a"),
            rev - 1,
            json!({"id":"a","owner_id":"same","content":format!("rev{rev}"),"revision":rev}),
        );
        assert!(store.submit_changes(&p).unwrap().applied);
    }
    assert_eq!(
        store.submit_changes(&first_edit).unwrap().receipt.cursor,
        original
    );
    assert_eq!(
        store.submit_changes(&edit("stale", "a")).unwrap_err().code,
        "revision_conflict"
    );
    assert_eq!(store.event_cursor().unwrap(), before);
    assert_ne!(store.scheduling_revision().unwrap(), generation);
    assert!(store.events_after(before, 100).unwrap().is_empty());
    assert!(store.event_hints_after(before, 100).unwrap().is_empty());
    let read = store.connection.history_read().unwrap();
    let history = store_changes::events_after(&read, before, 100).unwrap();
    assert!(history.iter().any(|e| e.id == cursor));
    let snapshot = store.connection.read().unwrap();
    let key = ResourceKey::new("governance", "b");
    let record = value(&snapshot, &key).unwrap().unwrap();
    assert_eq!(record["revision"], 3);
    assert_eq!(record["data"]["steps"][1]["status"], "running");
    assert_eq!(
        current_revision(&snapshot, &ResourceKey::new("context", "a")).unwrap(),
        134
    );
    let local = owners.database(&Owner::Workflow("b".into())).unwrap();
    assert_eq!(
        local
            .read()
            .unwrap()
            .query_row(
                "SELECT sum(n) FROM step_counts WHERE status IN ('completed','running')",
                [],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
        2
    );
    release.send(()).unwrap();
    assert!(handle.join().unwrap() < cursor);
    owners.flush(&store.connection).unwrap();
    assert_eq!(value(&snapshot, &key).unwrap().unwrap(), record);
    assert_eq!(
        store_changes::events_after(&read, before, 100)
            .unwrap()
            .len(),
        history.len()
    );
    drop(snapshot);
    drop(read);
    let db = store.connection.raw_read().unwrap();
    assert_eq!(
        db.query_row(
            "SELECT revision FROM governance_records WHERE id='b'",
            [],
            |r| r.get::<_, u64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM owner_step_index WHERE instance='b'",
            [],
            |r| r.get::<_, u64>(0)
        )
        .unwrap(),
        2
    );
    drop(db);
    let events = store.events_after(before, 100).unwrap();
    assert!(events.windows(2).all(|e| e[0].id < e[1].id));
    assert_eq!(events.iter().filter(|e| e.id == cursor).count(), 1);
    assert_eq!(
        value(&store.connection.read().unwrap(), &key)
            .unwrap()
            .unwrap(),
        record
    );
    store.connection.checkpoint().unwrap();
    assert_eq!(
        value(&store.connection.raw_read().unwrap(), &key)
            .unwrap()
            .unwrap(),
        record
    );
}

#[test]
fn retired_owner_is_cleaned_before_recovery_without_touching_siblings() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    verify(&store, &edit("old-a", "a"));
    let last = verify(&store, &edit("kept-b", "b"));
    let root = store.root.join("owners-v1");
    let a = Owner::Material("a".into()).file();
    let b = Owner::Material("b".into()).file();
    {
        let c = store.connection.lock().unwrap();
        c.execute("DELETE FROM contexts WHERE id='a'", []).unwrap();
    }
    drop(store);
    assert!(root.join(format!("{a}.registered")).exists());
    for _ in 0..2 {
        let reopened = SqliteStore::open_project(temp.path(), PROJECT).unwrap();
        assert!(!root.join(format!("{a}.registered")).exists());
        assert!(!root.join(format!("{a}.sqlite3")).exists());
        assert!(root.join(format!("{b}.sqlite3")).exists());
        assert_eq!(
            reopened
                .submit_changes(&edit("kept-b", "b"))
                .unwrap()
                .receipt
                .cursor,
            last
        );
        assert_eq!(reopened.event_cursor().unwrap(), last);
    }
}

#[test]
fn two_roots_contribute_once_and_the_rollup_matches_display_rows() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let owners = store.connection.owners().unwrap();
    let _paused = owners.publication.lock().unwrap();
    let counts = || {
        let c = store.connection.scoped_read(ReadScope::Directory).unwrap();
        execution_read::activity_counts(&c, PROJECT, store.connection.step_facts()).unwrap()
    };
    assert_eq!(counts(), (1, 0, 0));
    verify(&store, &step("one", "a"));
    assert_eq!(counts(), (1, 0, 0));
    let mut next = step("two", "b");
    next.changes[0].value["status"] = json!("waiting_confirmation");
    verify(&store, &next);
    assert_eq!(counts(), (0, 1, 0));
    let progress = store.workflow_progress("a", 0).unwrap();
    assert_eq!(progress.counts.completed, 1);
    assert_eq!(progress.stages[0].counts.completed, 1);
    drop(_paused);
    store.connection.checkpoint().unwrap();
    assert_eq!(counts(), (0, 1, 0));
    store
        .connection
        .lock()
        .unwrap()
        .execute("DELETE FROM owner_rollup", [])
        .unwrap();
    assert_eq!(counts(), (0, 1, 0));
    assert_eq!(
        json!(store.workflow_progress("a", 0).unwrap()),
        json!(progress)
    );
}

#[test]
fn pending_command_record_shadows_a_reused_reader_until_checkin() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let ready = store.connection.owners().unwrap();
    let pause = ready.publication.lock().unwrap();
    let mut p = step("with-audit", "a");
    let data = json!({"context":{"actor":{"kind":"user"}}});
    let record = ConfigurationRecord {
        id: "audit".into(),
        r#type: "command_context".into(),
        definition_id: p.command_id.clone(),
        scope: Scope::project(PROJECT),
        name: "audit".into(),
        version: 1,
        revision: 1,
        created_at: 1,
        supersedes: None,
        immutable: true,
        refs: References::new(),
        content_hash: content_digest(&References::new(), &data),
        data,
    };
    let k = ResourceKey::new("governance", "audit");
    p.read_set = p
        .read_set
        .merge([ResourceVersion {
            resource: k.clone(),
            revision: 0,
        }])
        .unwrap();
    p.changes.push(ResourceChange {
        resource: k.clone(),
        value: record.to_storage(),
    });
    store.submit_changes(&p).unwrap();
    for _ in 0..2 {
        let c = store.connection.read().unwrap();
        assert_eq!(
            value(&c, &k).unwrap().unwrap()["definition_id"],
            "with-audit"
        );
        assert_eq!(
            current_revision(&c, &ResourceKey::new("governance", "a")).unwrap(),
            2
        );
        drop(c);
        assert!(
            value(&store.connection.raw_read().unwrap(), &k)
                .unwrap()
                .is_none()
        );
    }
    drop(pause);
    store.connection.checkpoint().unwrap();
    assert_eq!(
        value(&store.connection.raw_read().unwrap(), &k)
            .unwrap()
            .unwrap()["definition_id"],
        "with-audit"
    );
}

#[test]
fn scheduling_snapshot_tracks_unpublished_deadlines_and_keeps_native_indexes() {
    use devdesk_core::SchedulingStage as Stage;
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let owners = store.connection.owners().unwrap();
    let _paused = owners.publication.lock().unwrap();
    let clock = |ms| ExecutionClockAnchor {
        wall_ms: ms,
        process_epoch: None,
        monotonic_ms: None,
    };
    let hints = |at| store.scheduling_hints_at(&clock(at)).unwrap();
    let legacy = |at| {
        let c = store.connection.read().unwrap();
        runtime_queries::workflow_observations(&c, &clock(at), store.connection.step_facts())
            .unwrap()
    };
    assert_eq!(
        store
            .connection
            .raw_read()
            .unwrap()
            .query_row("SELECT count(*) FROM owner_rollup", [], |r| r
                .get::<_, u32>(0))
            .unwrap(),
        2
    );
    assert!(legacy(500)); // Install reusable reader views.
    let mut a = step("deadline", "a");
    a.changes[0].value["status"] = json!("queued");
    a.changes[0].value["time_budget"] = json!({"next_deadline_at":500,"clock":{"wall_ms":0}});
    verify(&store, &a);
    let mut b = step("waiting", "b");
    b.changes[0].value["status"] = json!("running");
    b.changes[0].value["provider_wait"] = json!({"state":"waiting","wake_at":700});
    verify(&store, &b);
    let trace = performance::Trace::start();
    let early = hints(499);
    let measured = trace.finish();
    assert_eq!(early.next_wake_ms, Some(500));
    assert!(!early.stages.contains(&Stage::Workflows));
    assert_eq!(measured["counters"]["scheduler.active_instances"], 2);
    assert!(measured["spans"]["owner.assemble"].is_null());
    assert!(measured["spans"]["scheduler.full_fallback"].is_null());
    assert!(measured["spans"]["owner.checkpoint"].is_null());
    assert!(
        measured["counters"]["scheduler.sql_vm_step"]
            .as_u64()
            .unwrap()
            > 0
    );
    for time in [0, 499, 500, 700] {
        assert_eq!(hints(time).stages.contains(&Stage::Workflows), legacy(time));
    }
    assert!(hints(500).stages.contains(&Stage::Workflows));
    assert_eq!(hints(500).next_wake_ms, Some(700));
    let c = store.connection.scoped_read(ReadScope::Scheduling).unwrap();
    let plan=scheduling_read::source_sql("EXPLAIN QUERY PLAN SELECT id FROM governance_records WHERE type='workflow_instance' AND json_extract(data,'$.status')='running'".into(),true);
    let used: String = c.query_row(&plan, [], |r| r.get(3)).unwrap();
    assert!(used.contains("idx_runtime_work_seek"), "{used}");
    drop(c);
    drop(_paused);
    store.connection.checkpoint().unwrap();
    assert_eq!(hints(499).next_wake_ms, Some(500));
    assert_eq!(hints(499).stages, early.stages);
    let mut done = step("remove-deadline", "a");
    done.read_set = ReadSet::new(vec![ResourceVersion {
        resource: done.changes[0].resource.clone(),
        revision: 2,
    }])
    .unwrap();
    verify(&store, &done);
    assert_eq!(hints(699).next_wake_ms, Some(700));
    assert!(!hints(699).stages.contains(&Stage::Workflows));
    assert!(hints(700).stages.contains(&Stage::Workflows));
}

/// Every statement of a connection is compiled again after its schema changed. A step that runs
/// has results the project file does not hold yet, so each read lays them over the stored rows.
#[test]
fn reading_beside_a_running_step_keeps_the_compiled_statements() {
    for archived in [0, 1] {
        read_beside_a_running_step(archived);
    }
}

fn read_beside_a_running_step(archived: u64) {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let root = SqliteStore::project_path(temp.path(), PROJECT).unwrap();
    if archived == 1 {
        crate::feature_pack::tests::archive_one(&root, PROJECT);
    }
    verify(&store, &step("first", "a"));
    let owners = store.connection.owners().unwrap();
    owners.flush(&store.connection).unwrap();
    const SQL: &str = "SELECT c.data->>'$.steps[0].status',c.revision,h.record->>'$.revision',
        typeof(c.data),(SELECT count(*) FROM governance_records WHERE id='done')
      FROM governance_records c JOIN workflow_display_headers h ON h.instance_id=c.id WHERE c.id='a'";
    let read = || {
        let c = store.connection.read().unwrap();
        let mut query = c.prepare_cached(SQL).unwrap();
        let row = query
            .query_row([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, u64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, u64>(4)?,
                ))
            })
            .unwrap();
        (row, query.get_status(rusqlite::StatementStatus::RePrepare))
    };
    let (first, before) = read();
    assert_eq!(
        first,
        (
            "completed".into(),
            first.1,
            first.1,
            "text".into(),
            archived
        )
    );
    assert!(first.1 > 1, "the step is laid over the stored header");
    for _ in 0..5 {
        assert_eq!(read(), (first.clone(), before));
    }
}

/// A command reads through the merged views of the archive and is checked against the tables of
/// the project. Both have to name the same version, or nobody can commit it.
#[test]
fn records_that_are_only_added_have_one_version_with_and_without_the_archive_views() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let root = SqliteStore::project_path(temp.path(), PROJECT).unwrap();
    crate::feature_pack::tests::archive_one(&root, PROJECT);
    let plain = open_engineering_connection(&root.join("project.sqlite3")).unwrap();
    plain
        .execute_batch(
            r#"INSERT INTO governance_records(id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at) VALUES
            ('said','controller_input','manager','{}','said',1,'h','[]','{"consumed":1}',0,1,200),
            ('material','workflow_material_input','flow','{}','material',1,'h','[]','{}',1,1,200),
            ('read','controller_tool_call','manager','{}','read',1,'h','[]','{"epoch":4,"session_id":"s","method":"workflow.outputs.read","status":"succeeded"}',0,1,200);"#,
        )
        .unwrap();
    for (kind, id) in [
        (
            "controller_user_inputs",
            json!(["manager", 100]).to_string(),
        ),
        ("workflow_material_inputs", "flow".into()),
        (
            "controller_material_sources",
            json!(["manager", 4, "s"]).to_string(),
        ),
    ] {
        let key = ResourceKey::new(kind, id);
        let read = store.read_resources(std::slice::from_ref(&key)).unwrap();
        assert_eq!(read[0].revision, 1, "{kind}");
        assert_eq!(current_revision(&plain, &key).unwrap(), 1, "{kind}");
    }
}

#[test]
fn exceptional_and_missing_facts_use_the_exact_scheduling_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let owners = store.connection.owners().unwrap();
    let _paused = owners.publication.lock().unwrap();
    let mut p = step("failure", "a");
    p.changes[0].value["status"] = json!("failed");
    verify(&store, &p);
    let trace = performance::Trace::start();
    assert!(store.scheduling_hints().unwrap().pending);
    assert_eq!(
        trace.finish()["spans"]["scheduler.full_fallback"]["calls"],
        1
    );
    drop(_paused);
    store.connection.checkpoint().unwrap();
    store
        .connection
        .lock()
        .unwrap()
        .execute("DELETE FROM owner_rollup", [])
        .unwrap();
    let trace = performance::Trace::start();
    assert!(store.scheduling_hints().unwrap().pending);
    assert_eq!(
        trace.finish()["spans"]["scheduler.full_fallback"]["calls"],
        1
    );
}

#[test]
fn material_edits_wake_readers_only_and_step_replays_do_not_wake_twice() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let calls = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
    let make = |n: usize| -> Arc<dyn Fn() + Send + Sync> {
        let calls = calls.clone();
        Arc::new(move || {
            calls[n].fetch_add(1, Ordering::Relaxed);
        })
    };
    let (read, schedule) = (make(0), make(1));
    store.subscribe_changes(Arc::downgrade(&read));
    store.subscribe_scheduler(Arc::downgrade(&schedule));
    let before = store.scheduling_generation().unwrap();
    let mut change = edit("only-material", "a");
    let event = ResourceKey::new("event_entry", "material-event");
    let audit = devdesk_core::InvocationContext::human(Some(PROJECT.into())).prepare_record(
        "context.update",
        &devdesk_core::Command {
            command_id: change.command_id.clone(),
            target: Some("a".into()),
            expected_revision: Some(1),
            payload: json!({"content":"only-material"}),
        },
    );
    change.read_set = change
        .read_set
        .merge([
            ResourceVersion {
                resource: event.clone(),
                revision: 0,
            },
            ResourceVersion {
                resource: audit.resource.clone(),
                revision: 0,
            },
        ])
        .unwrap();
    change.changes.push(ResourceChange {
        resource: event,
        value: json!({"kind":"context.revised","target":"a","detail":"{}","time":5}),
    });
    change.changes.push(audit);
    verify(&store, &change);
    assert_eq!(calls[0].load(Ordering::Relaxed), 1);
    assert_eq!(calls[1].load(Ordering::Relaxed), 0);
    assert_eq!(store.scheduling_generation(), Some(before));
    verify(&store, &step("step-change", "b"));
    assert_eq!(calls[0].load(Ordering::Relaxed), 2);
    assert_eq!(calls[1].load(Ordering::Relaxed), 1);
    assert_eq!(store.scheduling_generation(), Some(before + 1));
}

/// What an Agent says changes no step, no turn and no writer. Its commits still wake the
/// scheduler, which polls the Agent again, but nothing that was already judged is due again.
#[test]
fn what_an_agent_says_or_asks_does_not_make_the_work_of_its_project_due_again() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    Connection::open(store.root.join("project.sqlite3"))
        .unwrap()
        .execute_batch(
            "PRAGMA foreign_keys=OFF; INSERT INTO turns(id,project_id,session_id,client_message_id,
             input,input_digest,status,consumed,revision,cancel_requested)
             VALUES('turn','project','session','message','','digest','running',0,1,0)",
        )
        .unwrap();
    let woken = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
    let make = |n: usize| -> Arc<dyn Fn() + Send + Sync> {
        let woken = woken.clone();
        Arc::new(move || {
            woken[n].fetch_add(1, Ordering::Relaxed);
        })
    };
    let (read, schedule) = (make(0), make(1));
    store.subscribe_changes(Arc::downgrade(&read));
    store.subscribe_scheduler(Arc::downgrade(&schedule));
    let holding = |kind: &str, n: u64, data: Value| {
        let id = format!("{kind}:{n}");
        let record = ConfigurationRecord {
            id: id.clone(),
            r#type: kind.into(),
            definition_id: "turn".into(),
            scope: Scope::project(PROJECT),
            name: kind.into(),
            version: 1,
            revision: 1,
            created_at: 1,
            supersedes: None,
            immutable: false,
            refs: References::new(),
            content_hash: content_digest(&References::new(), &data),
            data,
        };
        (ResourceKey::new("governance", id), record.to_storage())
    };
    let record = |kind: &str| holding(kind, 1, json!({"project_id":PROJECT,"status":"prepared"}));
    let message = |id: &str| {
        (
            ResourceKey::new("conversation_event", id),
            json!({"id":id,"session_id":"session","turn_id":"turn","sequence":0,
                "deduplication_key":id,"kind":"assistant","content":"读到这里","mode":"full","time":5}),
        )
    };
    let together = |cmd: &str, rows: Vec<(ResourceKey, Value)>| PreparedChangeSet {
        command_id: cmd.into(),
        fingerprint: cmd.into(),
        read_set: ReadSet::new(
            rows.iter()
                .map(|(resource, _)| ResourceVersion {
                    resource: resource.clone(),
                    revision: 0,
                })
                .collect(),
        )
        .unwrap(),
        changes: rows
            .into_iter()
            .map(|(resource, value)| ResourceChange { resource, value })
            .collect(),
        time: 5,
        result: json!({}),
    };
    let before = store.scheduling_generation().unwrap();
    for (n, rows) in [
        vec![
            record("provider_poll_observation"),
            record("provider_poll_pending"),
        ],
        vec![record("provider_observation_batch"), message("first")],
    ]
    .into_iter()
    .enumerate()
    {
        let said = store
            .submit_changes(&together(&format!("said-{n}"), rows))
            .unwrap();
        assert!(said.applied);
        assert_eq!(store.scheduling_generation(), Some(before), "commit {n}");
        for (who, count) in ["readers", "the scheduler"].iter().zip(woken.iter()) {
            assert_eq!(count.load(Ordering::Relaxed), n + 1, "{who}, commit {n}");
        }
    }
    // The records of a call an Agent makes are for the stages that carry it out.
    let work = store.work_generation().unwrap();
    let call = |n: u64, status: &str, caller: Value| {
        holding(
            "platform_call",
            n,
            json!({"status":status,"request":{"caller":caller}}),
        )
    };
    let agent = json!({"session_id":"session"});
    let asked = [
        vec![message("second"), record("provider_tool_intent")],
        vec![
            record("agent_platform_request"),
            holding(
                "workflow_intent",
                1,
                json!({"method":"workflow.tool.execute","status":"prepared","provider_request_id":"r"}),
            ),
        ],
        vec![call(1, "running", agent.clone()), record("command_context")],
        vec![record("platform_effect_observation")],
    ];
    let calls = asked.len() as u64;
    for (n, rows) in asked.into_iter().enumerate() {
        store
            .submit_changes(&together(&format!("asked-{n}"), rows))
            .unwrap();
        assert_eq!(store.hint_generation(), Some(before + n as u64 + 1));
        assert_eq!(store.work_generation(), Some(work), "commit {n}");
    }
    // The end of a call may end a step, and a step can itself be a call.
    for (n, rows) in [
        vec![call(2, "succeeded", agent)],
        vec![call(3, "running", Value::Null)],
        vec![holding(
            "workflow_intent",
            2,
            json!({"method":"workflow.tool.execute","status":"completed"}),
        )],
    ]
    .into_iter()
    .enumerate()
    {
        store
            .submit_changes(&together(&format!("worked-{n}"), rows))
            .unwrap();
        assert_eq!(store.work_generation(), Some(work + n as u64 + 1));
    }
    assert_eq!(store.hint_generation(), Some(before + calls + 3));
}

#[test]
fn pending_control_acceptance_only_needs_raw_facts_for_a_tool_receipt() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let owners = store.connection.owners().unwrap();
    let _paused = owners.publication.lock().unwrap();
    for (name, tool) in [("a", false), ("b", true)] {
        let mut p = step(&format!("accept-{name}"), name);
        p.changes[0].value["status"] = json!("awaiting_acceptance");
        if tool {
            p.changes[0].value["tool_call_id"] = json!("call");
        }
        verify(&store, &p);
        let trace = performance::Trace::start();
        let stages = store.scheduling_hints().unwrap().stages;
        let observed = trace.finish();
        assert_eq!(
            !observed["spans"]["scheduler.full_fallback"].is_null(),
            tool
        );
        let full = store.connection.read().unwrap();
        assert_eq!(
            stages.contains(&devdesk_core::SchedulingStage::Workflows),
            runtime_queries::workflow_observations(
                &full,
                &runtime_queries::utc_clock(),
                store.connection.step_facts()
            )
            .unwrap()
        );
    }
}

#[test]
fn driver_decision_reads_one_snapshot_and_disposes_advisory_facts_before_commit() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let owners = store.connection.owners().unwrap();
    let _paused = owners.publication.lock().unwrap();
    verify(&store, &step("peer", "b"));
    verify(&store, &step("candidate", "a"));
    let keys = [
        ResourceKey::new("workflow_step", json!(["a", "a"]).to_string()),
        ResourceKey::new("workflow_change_pending", "a"),
        ResourceKey::new("workflow_confirmations", "a"),
        ResourceKey::new(
            "workflow_logical_retries",
            json!([PROJECT, "a", "first", "a"]).to_string(),
        ),
    ];
    let scope = store.advisory_read_scope();
    let trace = performance::Trace::start();
    let rows = store.read_resources(&keys).unwrap();
    for (k, row) in keys.iter().zip(&rows) {
        let single = store.read_resources(std::slice::from_ref(k)).unwrap();
        assert_eq!(row.value, single[0].value);
        assert_eq!(row.revision, single[0].revision);
    }
    drop(scope);
    let observations = trace.finish();
    assert_eq!(observations["spans"]["sqlite.read_pool_wait"]["calls"], 1);
    let expected = resource_commits::read_on(&store.connection.read().unwrap(), &keys).unwrap();
    for (row, exact) in rows.iter().zip(expected) {
        assert_eq!(row.value, exact.value);
        assert_eq!(row.revision, exact.revision);
    }
    assert_eq!(rows[3].value.as_ref().unwrap()["current_started"], false);
    let mut changed = step("updated", "a");
    changed.changes[0].value["started"] = json!(100);
    changed.read_set = ReadSet::new(vec![ResourceVersion {
        resource: keys[0].clone(),
        revision: 2,
    }])
    .unwrap();
    verify(&store, &changed);
    let after = store.read_resources(&keys).unwrap();
    assert_eq!(after[0].revision, 3);
    assert_eq!(after[3].value.as_ref().unwrap()["current_started"], true);
    assert_ne!(rows[3].revision, after[3].revision);
}

#[test]
fn a_material_reservation_releasing_a_workflow_event_wakes_the_scheduler_again() {
    let temp = tempfile::tempdir().unwrap();
    let store = fixture(temp.path(), PROJECT);
    let owners = store.connection.owners().unwrap();
    let _paused = owners.publication.lock().unwrap();
    let (started, ready) = mpsc::channel();
    let (release, stopped) = mpsc::channel();
    *owners.pause.lock().unwrap() = Some(Pause("earlier-edit".into(), started, stopped));
    let handle = std::thread::spawn({
        let store = store.clone();
        move || verify(&store, &edit("earlier-edit", "a"))
    });
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let later = verify(&store, &step("later-workflow", "b"));
    let generation = store.scheduling_generation().unwrap();
    assert!(store.event_cursor().unwrap() < later);
    release.send(()).unwrap();
    handle.join().unwrap();
    assert!(store.event_cursor().unwrap() >= later);
    assert!(store.scheduling_generation().unwrap() > generation);
}
