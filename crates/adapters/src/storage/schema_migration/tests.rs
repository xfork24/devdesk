use super::*;

const GLOBAL: &str = include_str!("../../../../../sql/global/schema-v24.sql");
const PROJECT: &str = include_str!("../../../../../sql/project/schema-v64.sql");

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    // These fixtures exercise the coordinator independently of the engineering
    // conversion, which the historical-Host acceptance tests cover.
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| register_project_v64_migration(|_| Ok(()), |_| Ok(false), &[]));
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let core = data.join("core");
    let discussion = SqliteStore::global_discussion_path(&core).unwrap();
    fs::create_dir_all(&discussion).unwrap();
    for path in [&core, &discussion] {
        fs::write(
            path.join(".devdesk-dataset"),
            "devdesk-profile-runtime-v2\n",
        )
        .unwrap();
    }
    let global = core.join(GLOBAL_FILE);
    let project = discussion.join(PROJECT_FILE);
    Connection::open(&global)
        .unwrap()
        .execute_batch(GLOBAL)
        .unwrap();
    Connection::open(&project)
        .unwrap()
        .execute_batch(PROJECT)
        .unwrap();
    (temp, data, global, project)
}

fn versions(global: &Path, discussion: &Path) -> (u32, u32) {
    (
        version(&read_only(global).unwrap()).unwrap(),
        version(&read_only(discussion).unwrap()).unwrap(),
    )
}

#[test]
fn disk_full_before_commit_leaves_old_databases_and_retry_works() {
    for checkpoint in ["checkpoint", "copy", "validate"] {
        let (_temp, data, global, discussion) = fixture();
        let old_hashes = (
            assets::hash(&global).unwrap(),
            assets::hash(&discussion).unwrap(),
        );
        let problem = run_with(&data, Action::Upgrade, &mut |point| {
            if point == checkpoint {
                return Err(storage(std::io::Error::from(
                    std::io::ErrorKind::StorageFull,
                )));
            }
            Ok(())
        })
        .unwrap_err();
        assert!(problem.message.contains("storage") || problem.message.contains("space"));
        assert_eq!(versions(&global, &discussion), (24, 64));
        assert_eq!(
            old_hashes,
            (
                assets::hash(&global).unwrap(),
                assets::hash(&discussion).unwrap()
            )
        );
        assert!(!data.join("core").join(JOURNAL).exists());
        assert!(GlobalStore::open(&data.join("core")).is_err());
        let result = run(&data, Action::Upgrade).unwrap();
        assert_eq!(result["state"], "upgraded");
        assert_eq!(versions(&global, &discussion), (26, 66));
        assert_eq!(run(&data, Action::Upgrade).unwrap()["state"], "unchanged");
    }
}

#[test]
fn interrupted_switch_blocks_host_and_can_complete_or_roll_back() {
    for rollback in [false, true] {
        let (_temp, data, global, discussion) = fixture();
        let old_hash = assets::hash(&global).unwrap();
        run_with(&data, Action::Upgrade, &mut |point| {
            if point == "switch" {
                return Err(err("interrupted", "test interruption after atomic replace"));
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(versions(&global, &discussion), (26, 64));
        assert_eq!(
            GlobalStore::open(&data.join("core")).err().unwrap().code,
            "storage_migration_pending"
        );
        assert_eq!(
            require_no_pending(discussion.parent().unwrap())
                .unwrap_err()
                .code,
            "storage_migration_pending"
        );
        let pending = run(&data, Action::Plan).unwrap();
        assert_eq!(pending["state"], "pending");
        let backup = Path::new(pending["journal"]["backup"].as_str().unwrap());
        let original = backup.join("0/original.sqlite3");
        schema::integrity(&read_only(&original).unwrap()).unwrap();
        assert_eq!(assets::hash(&original).unwrap(), old_hash);
        let action = if rollback {
            Action::Rollback
        } else {
            Action::Upgrade
        };
        let result = run(&data, action).unwrap();
        if rollback {
            assert_eq!(result["state"], "rolled_back");
            assert_eq!(versions(&global, &discussion), (24, 64));
            assert_eq!(assets::hash(&global).unwrap(), old_hash);
        } else {
            assert_eq!(result["state"], "upgraded");
            assert_eq!(versions(&global, &discussion), (26, 66));
        }
        assert_eq!(
            result,
            assets::readable_json::<Value>(&backup.join("receipt.json")).unwrap()
        );
        assert!(!data.join("core").join(JOURNAL).exists());
        require_no_pending(discussion.parent().unwrap()).unwrap();
    }
}

#[test]
fn checkpoint_keeps_committed_wal_and_old_backups_readable() {
    let (_temp, data, global, discussion) = fixture();
    let mut wal = Connection::open(&discussion).unwrap();
    wal.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; INSERT INTO events(target,kind,detail,time) VALUES('old','legacy','durable',1);").unwrap();
    // A second SQLite writer holds the write lock at the checkpoint.
    let hold = wal
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    assert!(run(&data, Action::Upgrade).is_err());
    drop(hold);
    // Keep the committed WAL across disconnect, as an abrupt old Host shutdown does.
    let snapshot = tempfile::tempdir().unwrap();
    let saved = snapshot.path().join(PROJECT_FILE);
    fs::copy(&discussion, &saved).unwrap();
    fs::copy(sibling(&discussion, "-wal"), sibling(&saved, "-wal")).unwrap();
    drop(wal);
    fs::copy(&saved, &discussion).unwrap();
    fs::copy(sibling(&saved, "-wal"), sibling(&discussion, "-wal")).unwrap();
    let receipt = run(&data, Action::Upgrade).unwrap();
    let item = &receipt["journal"]["items"][1];
    assert!(item["wal_sha256"].is_string());
    assert_eq!(versions(&global, &discussion), (26, 66));
    let value: String = read_only(&discussion)
        .unwrap()
        .query_row("SELECT detail FROM events WHERE target='old'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(value, "durable");
}

#[test]
fn empty_and_unknown_version_are_distinct() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("empty");
    assert_eq!(
        run(&missing, Action::Upgrade).unwrap()["state"],
        "unchanged"
    );
    let (_temp, data, global, discussion) = fixture();
    Connection::open(&discussion)
        .unwrap()
        .pragma_update(None, "user_version", 63)
        .unwrap();
    assert!(run(&data, Action::Upgrade).is_err());
    assert_eq!(versions(&global, &discussion), (24, 63));
}

#[test]
fn migration_backup_keeps_the_service_ledger_with_its_wal() {
    let (_temp, data, _global, _discussion) = fixture();
    let ledger = data.join("core").join(SERVICES);
    let db = Connection::open(&ledger).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
        CREATE TABLE requests(id TEXT); INSERT INTO requests VALUES('kept');",
    )
    .unwrap();
    let receipt = run(&data, Action::Upgrade).unwrap();
    let backup = Path::new(receipt["journal"]["backup"].as_str().unwrap());
    let copy = Connection::open(backup.join("0/assets").join(SERVICES)).unwrap();
    let id: String = copy
        .query_row("SELECT id FROM requests", [], |r| r.get(0))
        .unwrap();
    assert_eq!(id, "kept");
}

#[test]
fn a_migration_interrupted_by_an_older_host_ignores_the_ledger_it_never_listed() {
    for action in [Action::Upgrade, Action::Rollback] {
        let (_temp, data, _global, _discussion) = fixture();
        run_with(&data, Action::Upgrade, &mut |point| {
            if point == "switch" {
                return Err(err("interrupted", "test interruption"));
            }
            Ok(())
        })
        .unwrap_err();
        // The older journal has no entry for a ledger that was already there.
        fs::write(data.join("core").join(SERVICES), b"ledger").unwrap();
        run(&data, action).unwrap();
    }
}

#[test]
fn a_listed_service_ledger_must_not_change_during_a_migration() {
    let (_temp, data, _global, _discussion) = fixture();
    let ledger = data.join("core").join(SERVICES);
    fs::write(&ledger, b"ledger").unwrap();
    run_with(&data, Action::Upgrade, &mut |point| {
        if point == "switch" {
            return Err(err("interrupted", "test interruption"));
        }
        Ok(())
    })
    .unwrap_err();
    fs::write(&ledger, b"changed").unwrap();
    assert!(run(&data, Action::Upgrade).is_err());
}

#[test]
fn global_v25_keeps_its_installations_and_then_accepts_claude_code() {
    const V25: &str = include_str!("../../../../../sql/global/schema-v25.sql");
    const INSERT: &str = "INSERT INTO runtime_installations VALUES(?1,?2,'1','linux','aarch64','{}','source','MIT','recipe')";
    for from_v24 in [true, false] {
        let (_temp, data, global, _discussion) = fixture();
        if !from_v24 {
            fs::remove_file(&global).unwrap();
            Connection::open(&global)
                .unwrap()
                .execute_batch(V25)
                .unwrap();
        }
        let db = Connection::open(&global).unwrap();
        db.execute(INSERT, ["kept", "codex"]).unwrap();
        assert!(db.execute(INSERT, ["early", "claude_code"]).is_err());
        drop(db);
        let result = run(&data, Action::UpgradeGlobal).unwrap();
        assert_eq!(result["state"], "upgraded");
        let db = Connection::open(&global).unwrap();
        assert_eq!(version(&db).unwrap(), 26);
        let kept: String = db
            .query_row(
                "SELECT provider FROM runtime_installations WHERE id='kept'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(kept, "codex");
        db.execute(INSERT, ["new", "claude_code"]).unwrap();
        assert!(db.execute(INSERT, ["other", "unknown"]).is_err());
    }
}

#[test]
fn former_driver_names_are_rewritten_once_and_nothing_else_changes() {
    let (_temp, data, global, project) = fixture();
    run(&data, Action::Upgrade).unwrap();
    let db = Connection::open(&project).unwrap();
    let mut insert = |id: &str, kind: &str, body: Value, frozen: bool| {
        db.execute(
            "INSERT INTO governance_records(id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at)
             VALUES(?1,?2,?1,'\"global\"',?1,1,'h','{}',?3,?4,1,1)",
            rusqlite::params![id, kind, body.to_string(), frozen],
        )
        .unwrap();
    };
    let plan =
        json!({"orchestration":{"mode":"agent_auto"},"steps":[{"executor":{"type":"agent"}}]});
    insert("work", "work_configuration", plan, true);
    insert(
        "driver",
        "workflow_driver",
        json!({"mode":"agent","policy":{"agent":{"max":1}}}),
        false,
    );
    insert(
        "rust",
        "workflow_segment",
        json!({"driver_mode":"rust"}),
        false,
    );
    // The same word elsewhere is not a driver mode.
    insert("other", "experience", json!({"mode":"agent"}), true);
    db.execute(
        "INSERT INTO source_definitions(identity,revision,type,name,scope,refs,data)
         VALUES('p',1,'project_configuration','p','\"global\"','{}','{\"orchestration\":{\"mode\":\"agent\"}}')",
        [],
    )
    .unwrap();
    drop(db);

    let result = run(&data, Action::Upgrade).unwrap();
    assert_eq!(result["state"], "upgraded");
    assert_eq!(versions(&global, &project), (26, 66));
    let db = read_only(&project).unwrap();
    let read = |table: &str, key: &str, id: &str| -> Value {
        db.query_row(
            &format!("SELECT data FROM {table} WHERE {key}=?1"),
            [id],
            |row| row.get::<_, String>(0),
        )
        .map(|text| serde_json::from_str(&text).unwrap())
        .unwrap()
    };
    assert_eq!(
        read("governance_records", "id", "work"),
        json!({"orchestration":{"mode":"agent-auto"},"steps":[{"executor":{"type":"agent"}}]})
    );
    assert_eq!(
        read("governance_records", "id", "driver"),
        json!({"mode":"agent-workflow","policy":{"agent":{"max":1}}})
    );
    assert_eq!(
        read("governance_records", "id", "rust")["driver_mode"],
        "rust"
    );
    assert_eq!(read("governance_records", "id", "other")["mode"], "agent");
    assert_eq!(
        read("source_definitions", "identity", "p")["orchestration"]["mode"],
        "agent-workflow"
    );
    drop(db);
    // The guard on frozen records is back, and a second run has nothing to do.
    let db = Connection::open(&project).unwrap();
    assert!(
        db.execute(
            "UPDATE governance_records SET data='{}' WHERE id='work'",
            []
        )
        .is_err()
    );
    drop(db);
    assert_eq!(run(&data, Action::Upgrade).unwrap()["state"], "unchanged");
}
