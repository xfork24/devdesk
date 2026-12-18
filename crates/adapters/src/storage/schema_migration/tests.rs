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
        assert_eq!(versions(&global, &discussion), (25, 65));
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
        assert_eq!(versions(&global, &discussion), (25, 64));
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
            assert_eq!(versions(&global, &discussion), (25, 65));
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
    assert_eq!(versions(&global, &discussion), (25, 65));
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
