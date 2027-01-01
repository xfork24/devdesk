use super::*;

#[test]
fn archive_cleanup_keeps_stable_execution_mount_ancestors() {
    let project = tempfile::tempdir().unwrap();
    let execution = project.path().join("execution");
    let sessions = execution.join("sessions");
    let finished = sessions.join("finished/state/runtime");
    fs::create_dir_all(&finished).unwrap();
    fs::create_dir_all(execution.join("tests/finished")).unwrap();

    retire_runtime_cache(project.path(), &[]).unwrap();

    assert!(sessions.is_dir());
    assert!(!sessions.join("finished").exists());
    assert!(!execution.join("tests").exists());
}
use std::{io::Write, os::unix::fs::FileExt};

#[test]
fn improvement_schedule_and_archive_obey_the_same_lifecycle_after_reopen() {
    use ImprovementStatus::*;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.sqlite3");
    let mut db = open_engineering_connection(&path).unwrap();
    let work = id();
    initialize(&db).unwrap();
    feature_projection::initialize(&db).unwrap();
    db.execute_batch("INSERT INTO projects(id,title,workspace,concurrency,execution_mode,revision)
               VALUES('project','test','unused',1,'live',1);
        INSERT INTO governance_records VALUES
          ('improvement','workflow_improvement_request','project','{}','request',1,NULL,'hash','[]','{}',0,1,0),
          ('policy','workflow_improvement_policy','project','{}','default',1,NULL,'hash','[]','{}',0,1,0),
          ('source','workflow_improvement_source','project','{}','project',1,NULL,'hash','[]',
            json_object('request_id','improvement','cause_id','cause'),1,1,0),
          ('cause','workflow_improvement_cause','project','{}','project',1,NULL,'hash','[]',
            json_object('request_id','improvement','latest','source'),0,1,0),
          ('run','workflow_instance','project','{}','run',1,NULL,'hash','[]',
            json_object('project_id','project','root_instance_id','run','owner_id','project','steps',json_array(),'status','completed'),0,1,0);").unwrap();
    let mut data = json!({"delivery_work":{"id":work,"kind":"entity","project":"project"},"policy_ref":"policy","policy_revision":1,
                         "reason":"平台交付流程中止"});
    for run in [
        ImprovementRun::Delivery,
        ImprovementRun::Proposal,
        ImprovementRun::Use,
        ImprovementRun::Baseline,
        ImprovementRun::Feedback,
    ] {
        data[run.field()] = json!("run");
    }
    let wake = |conn: &Connection| {
        crate::runtime_queries::workflow_observations(
            conn,
            &crate::runtime_queries::utc_clock(),
            &Default::default(),
        )
        .unwrap()
    };
    for phase in ImprovementStatus::ACTIVE
        .into_iter()
        .chain([Blocked, Finished])
    {
        data["status"] = json!(phase);
        data["lifecycle"] = json!(phase.lifecycle(&data));
        db.execute(
            "UPDATE governance_records SET data=?1 WHERE id='improvement'",
            [data.to_string()],
        )
        .unwrap();
        let conn = open_engineering_connection(&path).unwrap();
        ownership(&conn, "work-b", &[], None).unwrap();
        assert!(!feature_records_busy(&conn).unwrap());
        ownership(&conn, &work, &[], None).unwrap();
        let active = !matches!(phase, Finished | Blocked);
        assert_eq!(feature_records_busy(&conn).unwrap(), active, "{phase:?}");
        for (status, ready) in [
            (
                "waiting_confirmation",
                matches!(phase, Pending | AwaitingDeliveryRecovery),
            ),
            (
                "failed",
                active
                    && !matches!(
                        phase,
                        AwaitingDeliveryRecovery | AwaitingRelease | AwaitingDecision
                    ),
            ),
            (
                "completed",
                active && !matches!(phase, AwaitingRelease | AwaitingDecision),
            ),
            (
                "cancelled",
                active && !matches!(phase, AwaitingRelease | AwaitingDecision),
            ),
        ] {
            db.execute(
                "UPDATE governance_records SET data=json_set(data,'$.status',?1) WHERE id='run'",
                [status],
            )
            .unwrap();
            assert_eq!(wake(&conn), ready, "{phase:?} {status}");
        }
        db.execute("UPDATE governance_records SET data=json_set(data,'$.status','waiting_confirmation') WHERE id='run'",[]).unwrap();
        db.execute(
            "UPDATE governance_records SET revision=2 WHERE id='policy'",
            [],
        )
        .unwrap();
        assert_eq!(wake(&conn), active);
        let mut clock = crate::runtime_queries::utc_clock();
        db.execute(
            "UPDATE governance_records SET revision=1, data=json_set(data,'$.matching.expires_at',?1) WHERE id='policy'",
            [clock.wall_ms+1],
        ).unwrap();
        assert_eq!(
            crate::runtime_queries::workflow_observations(&conn, &clock, &Default::default())
                .unwrap(),
            matches!(phase, Pending | AwaitingDeliveryRecovery)
        );
        clock.wall_ms += 1;
        assert_eq!(
            crate::runtime_queries::workflow_observations(&conn, &clock, &Default::default())
                .unwrap(),
            active
        );
        db.execute(
            "UPDATE governance_records SET data='{}' WHERE id='policy'",
            [],
        )
        .unwrap();
    }
    let root = dir.path();
    let sql = "SELECT data FROM governance_records WHERE id='improvement'";
    let hot = strings(&db, sql).unwrap();
    assert_eq!(hot, [data.to_string()]);
    package(&mut db, root, "project", &work, &[], false).unwrap();
    feature_projection::cut(&mut db, root, &work).unwrap();
    assert!(strings(&db, sql).unwrap().is_empty());
    // The project cursor must remain available for later events from a different work item.
    let retained = "SELECT id FROM governance_records WHERE id IN ('cause','source') ORDER BY id";
    assert_eq!(strings(&db, retained).unwrap(), ["cause", "source"]);
    let _scope = feature_read_scope(
        root,
        "query.workflow_improvement",
        &json!({"id":"improvement"}),
    );
    let gate = std::sync::Mutex::new(());
    let (cold, _) = crate::feature_cache::read(&db, root, &gate, |_| Ok(None))
        .unwrap()
        .unwrap();
    assert_eq!(strings(&cold, sql).unwrap(), hot);
    assert_eq!(strings(&cold, retained).unwrap(), ["cause", "source"]);
}

/// A project whose reads go through the merged views of current and archived records.
fn with_archived_work(root: &Path) -> connection_pool::ManagedConnection {
    let db = open_engineering_connection(&root.join("project.sqlite3")).unwrap();
    db.execute_batch(
        "INSERT INTO projects(id,title,workspace,concurrency,execution_mode,revision)
           VALUES('project','test','unused',1,'live',1);",
    )
    .unwrap();
    archive_one(root, "project");
    db
}

/// Packs one finished piece of work away, so that the project is read through the merged views.
pub(crate) fn archive_one(root: &Path, project: &str) {
    let mut db = open_engineering_connection(&root.join("project.sqlite3")).unwrap();
    let work = id();
    initialize(&db).unwrap();
    feature_projection::initialize(&db).unwrap();
    db.execute("INSERT INTO governance_records VALUES('done','experience',?1,'{}','capture',1,NULL,'hash','{}','{}',1,1,1)", [&work]).unwrap();
    package(&mut db, root, project, &work, &[], false).unwrap();
    feature_projection::cut(&mut db, root, &work).unwrap();
}

fn plan(conn: &Connection, sql: &str) -> Vec<String> {
    conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap()
        .query_map([], |row| row.get(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// SQLite takes a key from another table into a merged view only when both halves of the view
/// have columns of the same affinity. Otherwise every such lookup copies the whole table.
#[test]
fn a_lookup_by_key_reaches_inside_the_merged_views() {
    let dir = tempfile::tempdir().unwrap();
    let _db = with_archived_work(dir.path());
    let conn = open_engineering_connection(&dir.path().join("project.sqlite3")).unwrap();
    feature_projection::mount(&conn).unwrap();
    for (table, keys) in feature_projection::TABLES {
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM {table} t WHERE t.{}=p.id) FROM main.projects p",
            keys.last().unwrap()
        );
        let steps = plan(&conn, &sql);
        let copied = |step: &String| {
            step.contains("CO-ROUTINE")
                || step.contains("MATERIALIZE")
                || step.contains("AUTOMATIC")
        };
        assert!(!steps.iter().any(copied), "{table}: {steps:?}");
    }
    let steps = plan(&conn, crate::store_changes::CURSOR);
    assert!(
        steps.iter().any(|step| step == "MERGE (UNION ALL)"),
        "{steps:?}"
    );
}

/// The scheduler asks several times a second whether an open improvement request can go on.
/// With archived work in the project that question reads through the merged views, which hold
/// every version the project ever wrote.
#[test]
fn an_open_request_does_not_make_the_scheduler_copy_the_history() {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = with_archived_work(root);
    db.execute_batch("INSERT INTO governance_records VALUES
          ('request','workflow_improvement_request','project','{}','request',1,NULL,'hash','[]',
            json_object('status','proposing','policy_ref','policy','policy_revision',1,
              'lifecycle',json_object('archivable',json('false'),'can_advance',json('true'),'observed_execution_id','run')),0,1,0),
          ('policy','workflow_improvement_policy','project','{}','default',1,NULL,'hash','[]','{}',0,1,0),
          ('run','workflow_instance','project','{}','run',1,NULL,'hash','[]',
            json_object('project_id','project','root_instance_id','run','owner_id','project','steps',json_array(),'status','waiting_confirmation'),0,1,0);
        INSERT INTO resource_versions VALUES('governance','policy',1);").unwrap();
    let steps = || {
        let mut conn = open_engineering_connection(&root.join("project.sqlite3")).unwrap();
        feature_projection::mount(&conn).unwrap();
        assert!(
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name='resource_versions')",
                [],
                |row| row.get::<_, bool>(0),
            )
            .unwrap()
        );
        let count = Arc::new(AtomicU64::new(0));
        let seen = count.clone();
        conn.progress_handler(
            100,
            Some(move || {
                seen.fetch_add(1, Relaxed);
                false
            }),
        )
        .unwrap();
        assert!(
            !crate::runtime_queries::workflow_observations(
                &conn,
                &crate::runtime_queries::utc_clock(),
                &Default::default(),
            )
            .unwrap()
        );
        count.load(Relaxed)
    };
    let small = steps();
    db.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<20000)
         INSERT INTO resource_versions SELECT 'governance','old-'||i,1 FROM n;",
    )
    .unwrap();
    let large = steps();
    assert!(large < small + 100, "{small} -> {large}");
}

/// The hints read a project with archived work through the merged views several times a second.
#[test]
fn finished_records_in_an_archive_are_not_read_by_the_scheduling_hints() {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    };
    let dir = tempfile::tempdir().unwrap();
    let _db = with_archived_work(dir.path());
    let mut conn = open_engineering_connection(&dir.path().join("project.sqlite3")).unwrap();
    feature_projection::mount(&conn).unwrap();
    let archive: String = conn
        .query_row(
            "SELECT file FROM pragma_database_list WHERE name='feature_read'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let mut steps = || {
        let count = Arc::new(AtomicU64::new(0));
        let seen = count.clone();
        conn.progress_handler(
            100,
            Some(move || {
                seen.fetch_add(1, Relaxed);
                false
            }),
        )
        .unwrap();
        assert!(!crate::scheduling_read::pending(&conn).unwrap());
        count.load(Relaxed)
    };
    let small = steps();
    Connection::open(archive).unwrap().execute_batch(
        r#"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<20000)
         INSERT INTO governance_records(_source_order,id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at)
           SELECT i,'poll-'||i,'provider_poll_pending','turn','{}','poll',1,'hash','[]','{"status":"completed"}',0,1,0 FROM n;"#,
    )
    .unwrap();
    let large = steps();
    assert!(large < small + 100, "{small} -> {large}");
}

/// The scheduler asks for the role of every waiting conversation on each pass.
#[test]
fn a_waiting_conversation_is_described_without_copying_the_archive() {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    };
    let dir = tempfile::tempdir().unwrap();
    let db = with_archived_work(dir.path());
    db.execute_batch(
        r#"PRAGMA foreign_keys=OFF;
           INSERT INTO sessions(id,owner_id,agent,harness,sandbox,origin)
             VALUES('chat','project','agent:1','','','test'),('plain','project','agent:1','','','test');
           INSERT INTO turns(id,project_id,session_id,client_message_id,input,input_digest,status,consumed,revision)
             VALUES('waiting','project','chat','a','','','queued',0,1),
                   ('other','project','plain','b','','','queued',0,1),
                   ('ended','project','chat','c','','','completed',0,1);
           INSERT INTO governance_records VALUES
             ('formal-session-source:chat','configured_session','chat','{}','chat',1,NULL,'hash','[]',
               '{"instance_id":"child"}',1,1,0),
             ('child','workflow_instance','project','{}','run',1,NULL,'hash','[]',
               '{"project_id":"project","root_instance_id":"root","owner_id":"work","steps":[],"status":"completed"}',0,1,0),
             ('root','workflow_instance','project','{}','run',1,NULL,'hash','{"improvement_request":"request"}',
               '{"project_id":"project","root_instance_id":"root","owner_id":"work","steps":[],"status":"completed"}',0,1,0);"#,
    )
    .unwrap();
    let mut conn = open_engineering_connection(&dir.path().join("project.sqlite3")).unwrap();
    feature_projection::mount(&conn).unwrap();
    let archive: String = conn
        .query_row(
            "SELECT file FROM pragma_database_list WHERE name='feature_read'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let ids = ["waiting", "other", "ended"].map(str::to_owned);
    let mut steps = || {
        let count = Arc::new(AtomicU64::new(0));
        let seen = count.clone();
        conn.progress_handler(
            100,
            Some(move || {
                seen.fetch_add(1, Relaxed);
                false
            }),
        )
        .unwrap();
        let found: Vec<_> = crate::conversation_reads::queued_on(&conn, &ids)
            .unwrap()
            .into_iter()
            .map(|turn| (turn.id, turn.role, turn.improvement))
            .collect();
        assert_eq!(
            found,
            [
                ("waiting".into(), "agent:1".into(), true),
                ("other".into(), "agent:1".into(), false)
            ]
        );
        count.load(Relaxed)
    };
    let small = steps();
    Connection::open(archive).unwrap().execute_batch(
        r#"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<20000)
         INSERT INTO governance_records(_source_order,id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at)
           SELECT i,'poll-'||i,'provider_poll_observation','turn','{}','poll',1,'hash','[]','{}',0,1,0 FROM n;"#,
    )
    .unwrap();
    let large = steps();
    assert!(large < small + 100, "{small} -> {large}");
}

/// A killed Host cannot remove its projection, and one is as large as the archived work itself.
#[test]
fn the_projection_of_an_earlier_process_is_removed_by_the_next() {
    let dir = tempfile::tempdir().unwrap();
    // The name SQLite reports, so that every connection belongs to the same project.
    let root = dir.path().canonicalize().unwrap();
    let _db = with_archived_work(&root);
    let cache = root.join("cache");
    let feature = cache.join(id());
    std::fs::create_dir_all(&feature).unwrap();
    std::fs::write(cache.join("archive-view-left"), "left by a killed Host").unwrap();
    let conn = open_engineering_connection(&root.join("project.sqlite3")).unwrap();
    feature_projection::mount(&conn).unwrap();
    let files: Vec<_> = std::fs::read_dir(&cache)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .collect();
    let mounted: String = conn
        .query_row(
            "SELECT file FROM pragma_database_list WHERE name='feature_read'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(files, [std::path::PathBuf::from(mounted)]);
    assert!(feature.is_dir());
}

/// A finished child of an earlier group must not make the hints read every record to find its group.
#[test]
fn the_group_of_a_waiting_child_is_found_without_reading_an_archive() {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    };
    let dir = tempfile::tempdir().unwrap();
    let db = with_archived_work(dir.path());
    db.execute_batch(
        r#"INSERT INTO governance_records VALUES
          ('group','workflow_children','step','{}','group',1,NULL,'hash','[]',
            '{"after":{"later":["earlier"]},"children":["first"]}',0,1,0),
          ('first','workflow_instance','project','{}','run',1,NULL,'hash','[]',
            '{"project_id":"project","root_instance_id":"first","owner_id":"earlier","steps":[],"status":"running"}',0,1,0),
          ('second','workflow_instance','project','{}','run',1,NULL,'hash','[]',
            '{"project_id":"project","root_instance_id":"second","owner_id":"later","steps":[],"status":"queued","parent_execution_id":"step"}',0,1,0);"#,
    )
    .unwrap();
    let mut conn = open_engineering_connection(&dir.path().join("project.sqlite3")).unwrap();
    feature_projection::mount(&conn).unwrap();
    let archive: String = conn
        .query_row(
            "SELECT file FROM pragma_database_list WHERE name='feature_read'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let mut steps = || {
        let count = Arc::new(AtomicU64::new(0));
        let seen = count.clone();
        conn.progress_handler(
            100,
            Some(move || {
                seen.fetch_add(1, Relaxed);
                false
            }),
        )
        .unwrap();
        let waiting: Vec<String> = conn
            .prepare(&format!(
                "SELECT id FROM governance_records w WHERE type='workflow_instance' AND {}",
                crate::runtime_queries::AFTER_UNFINISHED_WORK
            ))
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(waiting, ["second"]);
        count.load(Relaxed)
    };
    let small = steps();
    Connection::open(archive).unwrap().execute_batch(
        r#"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<20000)
         INSERT INTO governance_records(_source_order,id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at)
           SELECT i,'poll-'||i,'provider_poll_observation','turn','{}','poll',1,'hash','[]','{}',0,1,0 FROM n;"#,
    )
    .unwrap();
    let large = steps();
    assert!(large < small + 100, "{small} -> {large}");
}

#[test]
fn experience_index_keeps_archived_and_live_work_visible_once() {
    let dir = tempfile::tempdir().unwrap();
    let project = id();
    let work = id();
    let root = dir.path().join("projects").join(&project);
    fs::create_dir_all(&root).unwrap();
    let mut db = open_engineering_connection(&root.join("project.sqlite3")).unwrap();
    initialize(&db).unwrap();
    feature_projection::initialize(&db).unwrap();
    db.execute("INSERT INTO projects(id,title,workspace,concurrency,execution_mode,revision) VALUES(?1,'test','unused',1,'live',1)", [&project]).unwrap();
    let capture = |key: &str, owner: &str| {
        let data = json!({"snapshot_id":key,"agent_instance_id":"agent","project_id":project});
        (key.to_owned(), owner.to_owned(), data.to_string())
    };
    let insert = "INSERT INTO governance_records VALUES(?1,'experience',?2,'{}','capture',1,NULL,'hash','{}',?3,1,1,1)";
    db.execute(insert, capture("before", &work)).unwrap();
    db.execute(insert, capture("other", "unrelated")).unwrap();
    let entries = |snapshot: Option<&str>| {
        crate::experience_index::entries(
            dir.path(),
            Some(&project),
            Some("agent"),
            None,
            snapshot,
            None,
            true,
        )
        .unwrap()
    };
    assert_eq!(entries(None).len(), 2);
    package(&mut db, &root, &project, &work, &[], false).unwrap();
    feature_projection::cut(&mut db, &root, &work).unwrap();
    assert_eq!(
        strings(
            &db,
            "SELECT id FROM governance_records WHERE type='experience'"
        )
        .unwrap(),
        ["other"]
    );
    assert_eq!(entries(None).len(), 2);
    assert_eq!(entries(Some("before"))[0]["snapshot_id"], "before");
}

#[test]
fn snapshot_copies_extension_resources_and_their_operation_by_full_identity() {
    let dir = tempfile::tempdir().unwrap();
    let conn = open_engineering_connection(&dir.path().join("project.sqlite3")).unwrap();
    conn.execute_batch(
        "INSERT INTO projects(id,title,workspace,concurrency,execution_mode,revision) VALUES('project','test','unused',1,'live',1);
         INSERT INTO extension_operations
            (extension_id,project_id,id,kind,action,status,runnable,blocking,reason,revision) VALUES
            ('example.first','project','op','sample','{}','completed',0,0,'',1),
            ('example.second','project','op','sample','{}','completed',0,0,'',1);
         INSERT INTO extension_resources
            (extension_id,project_id,id,resource_type,owner_id,operation_id,affects_catalog,immutable_delete,data,revision) VALUES
            ('example.first','project','res','sample','work-a','op',0,1,'{}',1),
            ('example.second','project','res','sample','work-b','op',0,1,'{}',1);",
    ).unwrap();
    ownership(&conn, "work-a", &[], None).unwrap();
    let archive = dir.path().join("snapshot.sqlite3");
    snapshot(&conn, &archive, "work-a", "project", &[], None).unwrap();
    let archived = Connection::open(archive).unwrap();
    assert_eq!(
        strings(&archived, "SELECT extension_id FROM extension_operations").unwrap(),
        ["example.first"]
    );
    assert_eq!(
        strings(&archived, "SELECT extension_id FROM extension_resources").unwrap(),
        ["example.first"]
    );
    assert_eq!(
        strings(
            &archived,
            "SELECT kind FROM resource_versions ORDER BY kind"
        )
        .unwrap(),
        ["extension_operation", "extension_resource"]
    );
}

#[test]
fn reads_a_retired_receipt_and_original_payload_offset_from_one_feature_pack() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let feature = id();
    let payload = id();
    let engine = Connection::open(root.join("project.sqlite3")).unwrap();
    initialize(&engine).unwrap();
    feature_projection::initialize(&engine).unwrap();
    engine.execute_batch("CREATE TABLE operations(id TEXT PRIMARY KEY,fingerprint TEXT,result TEXT,versions TEXT,cursor INTEGER);
          CREATE TABLE events(id INTEGER PRIMARY KEY,kind TEXT,detail TEXT);").unwrap();
    let database = root.join("fixture.sqlite3");
    let data = Connection::open(&database).unwrap();
    data.execute_batch("CREATE TABLE operations(id TEXT PRIMARY KEY,fingerprint TEXT,result TEXT,versions TEXT,cursor INTEGER);
         CREATE TABLE events(id INTEGER PRIMARY KEY,kind TEXT,detail TEXT);
         INSERT INTO operations VALUES('provider-poll-observe:key','fingerprint','true','[]',7),
           ('workflow-accept:old','fingerprint','true','{\"$devdesk_event_versions\":1}',10);
         INSERT INTO events VALUES(10,'resource.changed','[[\"governance\",\"old-result\",2]]');").unwrap();
    drop(data);
    let sqlite = fs::read(&database).unwrap();
    let digest = format!("{:x}", Sha256::digest(&sqlite));
    let path = pack_path(root, &feature).unwrap();
    fs::create_dir(path.parent().unwrap()).unwrap();
    let mut zip = ZipWriter::new(File::create(&path).unwrap());
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    zip.start_file("feature.sqlite3", options).unwrap();
    zip.write_all(&sqlite).unwrap();
    zip.start_file(format!("payloads/{payload}.pack"), options)
        .unwrap();
    zip.write_all(b"prefixbody").unwrap();
    zip.start_file("feature.json", options).unwrap();
    serde_json::to_writer(
        &mut zip,
        &json!({"format":FORMAT,"feature_id":feature,
        "members":{"feature.sqlite3":[sqlite.len(),digest]}}),
    )
    .unwrap();
    zip.finish().unwrap();
    let archive_digest = digest_reader(&mut File::open(&path).unwrap()).unwrap();
    engine
        .execute(
            "INSERT INTO feature_archives VALUES(?1,?2,'project','[]',?3)",
            params![feature, format!("{feature}.pack"), archive_digest],
        )
        .unwrap();
    engine
        .execute(
            "INSERT INTO feature_cuts VALUES(?1,?2)",
            params![feature, archive_digest],
        )
        .unwrap();
    engine
        .execute(
            "INSERT INTO feature_pack_members VALUES('payload',?1,?2)",
            params![payload, feature],
        )
        .unwrap();
    // A dormant read-only project can still read its previous directory.
    fs::rename(root.join(DIRECTORY), root.join(LEGACY_DIRECTORY)).unwrap();
    assert!(archive(root, &feature).is_ok());
    migrate_directory(root).unwrap();
    migrate_directory(root).unwrap();
    assert!(!root.join(LEGACY_DIRECTORY).exists());
    assert_eq!(
        digest_reader(&mut File::open(&path).unwrap()).unwrap(),
        archive_digest
    );
    let (file, base, size) = payload_location(&engine, root, &payload).unwrap().unwrap();
    assert_eq!(size, 10);
    let mut bytes = [0; 4];
    file.read_exact_at(&mut bytes, base + 6).unwrap();
    assert_eq!(&bytes, b"body");
    let old_dir = root.join("payloads/packs");
    fs::create_dir_all(&old_dir).unwrap();
    let old = old_dir.join(format!("{payload}.pack"));
    fs::write(&old, b"prefixedit").unwrap();
    assert!(retire_legacy_payloads(&engine, root).is_err());
    assert!(old.is_file());
    fs::write(&old, b"prefixbody").unwrap();
    retire_legacy_payloads(&engine, root).unwrap();
    assert!(!old.exists());
    let result = archived_receipt(&engine, "provider-poll-observe:key")
        .unwrap()
        .unwrap();
    assert_eq!(
        result,
        ("fingerprint".into(), "true".into(), "[]".into(), 7)
    );
    assert!(
        archived_receipt(&engine, "provider-poll-observe:missing")
            .unwrap()
            .is_none()
    );
    let replay = resource_commits::replay_on(&engine, "workflow-accept:old", "fingerprint")
        .unwrap()
        .unwrap();
    assert_eq!(replay.result, true);
    assert_eq!(replay.cursor, 10);
    assert_eq!(replay.versions[0].resource.id, "old-result");
    assert_eq!(replay.versions[0].revision, 2);
    assert!(resource_commits::replay_on(&engine, "workflow-accept:old", "wrong").is_err());
}

#[test]
fn snapshot_keeps_frozen_source_ancestry_without_following_literal_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let conn = open_engineering_connection(&dir.path().join("project.sqlite3")).unwrap();
    let flow = json!({"schema_version":6,"stages":[],"steps":[{
        "key":"one","name":"unrelated:1","stage":"","executor":{"type":"control"},
        "inputs":{"note":{"type":"constant","value":{"role_ref":"unrelated:1"}}},
        "outputs":{"report":{"delivery_ref":"report:1"}}
    }]});
    for (id, kind, refs, data) in [
        (
            "source:1",
            "project_configuration",
            json!({}),
            json!({"standard_ref":"guide:1","orchestrator_role_ref":"manager:1"}),
        ),
        (
            "source:2",
            "project_configuration",
            json!({}),
            json!({"workflow_ref":"flow:2"}),
        ),
        (
            "guide:1",
            "standard",
            json!({"root_workflow_refs":["flow:1"]}),
            json!({"schema_version":4}),
        ),
        ("flow:1", "workflow", json!({}), flow.clone()),
        ("flow:2", "workflow", json!({}), flow.clone()),
        ("prior:1", "workflow", json!({}), flow),
        (
            "report:1",
            "delivery_type",
            json!({"spec_refs":["spec:1"]}),
            json!({}),
        ),
        ("spec:1", "spec", json!({}), json!({})),
        ("manager:1", "role", json!({}), json!({})),
        ("operator:1", "role", json!({}), json!({})),
        (
            "agent:1",
            "agent",
            json!({"role_ref":"operator:1","capability_ref":"cap:1"}),
            json!({}),
        ),
        (
            "cap:1",
            "capability",
            json!({"skills":[],"tools":[],"harness_ref":"driver:1","model_ref":"model:1"}),
            json!({}),
        ),
        ("driver:1", "harness", json!({}), json!({})),
        ("model:1", "model", json!({}), json!({})),
        ("sandbox:1", "sandbox", json!({}), json!({})),
        ("permission:1", "permission_profile", json!({}), json!({})),
        (
            "binding:1",
            "permission_binding",
            json!({}),
            json!({"permission_revision_id":"locked:1","target":{"kind":"sandbox","revision_id":"sandbox:1"}}),
        ),
        ("locked:1", "permission_profile", json!({}), json!({})),
        ("runtime:1", "tool", json!({}), json!({})),
        ("unrelated:1", "role", json!({}), json!({})),
    ] {
        let (identity, revision) = parse_source_reference(id).unwrap();
        conn.execute(
            "INSERT INTO source_definitions VALUES(?1,?2,?3,?1,'\"global\"',?4,?5)",
            params![identity, revision, kind, refs.to_string(), data.to_string()],
        )
        .unwrap();
    }
    for (id, kind, owner, data) in [
        (
            "run",
            "workflow_instance",
            "work",
            json!({"root_instance_id":"run","owner_id":"work","workflow_ref":"flow:1",
          "active_plan_revision_id":"active","inputs":{"agent_ref":"unrelated:1","workflow_ref":"flow:2"},
          "plan":{"$source":"workflow_plan","work_configuration_ref":"child:1",
            "runtime_tools":["runtime:1", {"arguments":{"role_ref":"unrelated:1"}}],
            "permission_bindings":{"one":{"sandbox":{"selection":{"mode":"pinned","binding_revision_id":"binding:1"},"target":{"revision_id":"sandbox:1"}}}},
            "execution_selection":{
            "sandbox_ref":"sandbox:1","harness":{"mode":"profile","permission_revision_id":"permission:1"}}}}),
        ),
        (
            "active",
            "workflow_plan_revision",
            "run",
            json!({"instance_id":"run","parent_revision_id":"older"}),
        ),
        (
            "older",
            "workflow_plan_revision",
            "other",
            json!({"workflow_ref":"prior:1"}),
        ),
        (
            "child:1",
            "work_configuration",
            "work",
            json!({"source_configuration_ref":"parent:1","role_agent_bindings":{"operator:1":"agent:1"}}),
        ),
        (
            "parent:1",
            "work_configuration",
            "other",
            json!({"source_configuration_ref":"source:1"}),
        ),
        (
            "unused:1",
            "work_configuration",
            "other",
            json!({"source_configuration_ref":"source:2"}),
        ),
    ] {
        conn.execute(
            "INSERT INTO governance_records VALUES(?1,?2,?3,'{}',?1,1,NULL,'hash','{}',?4,0,1,0)",
            params![id, kind, owner, data.to_string()],
        )
        .unwrap();
    }
    for attempt in 1..=2 {
        ownership(&conn, "work", &["run".into()], None).unwrap();
        let path = dir.path().join(format!("snapshot-{attempt}.sqlite3"));
        snapshot(&conn, &path, "work", "project", &["run".into()], None).unwrap();
        let archived = Connection::open(path).unwrap();
        assert_eq!(
            strings(
                &archived,
                "SELECT reference FROM source_definitions ORDER BY reference"
            )
            .unwrap(),
            [
                "agent:1",
                "binding:1",
                "cap:1",
                "driver:1",
                "flow:1",
                "guide:1",
                "locked:1",
                "manager:1",
                "model:1",
                "operator:1",
                "permission:1",
                "prior:1",
                "report:1",
                "runtime:1",
                "sandbox:1",
                "source:1",
                "spec:1"
            ]
        );
        assert_eq!(
            strings(
                &archived,
                "SELECT id FROM governance_records WHERE definition_id='other' ORDER BY id"
            )
            .unwrap(),
            ["older", "parent:1"]
        );
        assert!(
            strings(
                &conn,
                "SELECT id FROM feature_records WHERE id IN ('older','parent:1','unused:1')"
            )
            .unwrap()
            .is_empty()
        );
    }
}

/// A manager that takes over keeps the identity of the one before it. Its session, its commands and
/// their receipts are still in use when the earlier flow is archived.
#[test]
fn archiving_a_flow_leaves_the_records_of_a_session_still_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let conn = open_engineering_connection(&dir.path().join("project.sqlite3")).unwrap();
    conn.execute_batch(
        "INSERT INTO projects(id,title,workspace,concurrency,execution_mode,revision)
           VALUES('project','test','unused',1,'live',1);",
    )
    .unwrap();
    conn.execute_batch(
        "PRAGMA foreign_keys=OFF;
         INSERT INTO sessions(id,owner_id,agent,harness,sandbox,origin,project_id,runtime_binding,revision,scope,lifecycle)
           VALUES('session-done','project','agent:1','harness:1','sandbox:1','external','project','{}',1,'project','idle'),
                 ('session-live','project','agent:1','harness:1','sandbox:1','external','project','{}',1,'project','idle');",
    )
    .unwrap();
    let old = "0f9ee4c2-616f-8f54-c330-46db8872b2a0";
    let next = "12547e50-1fd2-8de1-96d9-fbd38cdaa2bc";
    let instance = format!("agent-instance.controller:{old}:1:session.open:0:agent-instance:1");
    for (id, kind, owner, data) in [
        (
            "done",
            "workflow_instance",
            "work",
            json!({"root_instance_id":"done","owner_id":"work"}),
        ),
        (
            old,
            "workflow_controller",
            "done",
            json!({"root_instance_id":"done","session_id":"session-done"}),
        ),
        (
            next,
            "workflow_controller",
            "live",
            json!({"root_instance_id":"live","session_id":"session-live"}),
        ),
        (
            "opened-done",
            "controller_session",
            "session-done",
            json!({"controller_id":old}),
        ),
        (
            "agent-session:session-done",
            "agent_session",
            "session-done",
            json!({"agent_instance_id":instance}),
        ),
        (
            "agent-session:session-live",
            "agent_session",
            "session-live",
            json!({"agent_instance_id":instance}),
        ),
        (
            "command-live",
            "command_context",
            &format!("controller:{next}:1:conversation.send:1"),
            json!({"agent_instance_id":instance}),
        ),
        (
            "intent-live",
            "workflow_intent",
            next,
            json!({"method":"session.open","agent_instance_id":instance}),
        ),
        (
            "observation-live",
            "workflow_intent_observation",
            "intent-live",
            json!({"agent_instance_id":instance,"value":{"reported":{"result_id":"session-live"}}}),
        ),
    ] {
        conn.execute(
            "INSERT INTO governance_records VALUES(?1,?2,?3,'{}',?1,1,NULL,'hash','{}',?4,0,1,0)",
            params![id, kind, owner, data.to_string()],
        )
        .unwrap();
    }

    ownership(&conn, "work", &["done".into()], None).unwrap();

    assert_eq!(
        strings(&conn, "SELECT id FROM feature_records ORDER BY id").unwrap(),
        [old, "agent-session:session-done", "done", "opened-done"]
    );
}

#[test]
fn deleting_one_archived_run_keeps_its_sibling_and_shared_entity() {
    let dir = tempfile::tempdir().unwrap();
    let project = id();
    let work = id();
    let roots = [id(), id()];
    let root = dir.path().join("projects").join(&project);
    drop(SqliteStore::open_project(dir.path(), &project).unwrap());
    let mut db = open_engineering_connection(&root.join("project.sqlite3")).unwrap();
    initialize(&db).unwrap();
    feature_projection::initialize(&db).unwrap();
    db.execute("INSERT INTO projects(id,title,workspace,concurrency,execution_mode,revision) VALUES(?1,'test','unused',1,'live',1)", [&project]).unwrap();
    let insert = "INSERT INTO governance_records VALUES(?1,?2,?3,json_quote('project:'||?4),'test',1,NULL,'hash','{}',?5,0,1,1)";
    let entity = json!({"payload":json!({"project_id":project,"id":work,"type_ref":"test.job:1","data":{}}).to_string()});
    db.execute(
        insert,
        params![work, "domain_entity", work, project, entity.to_string()],
    )
    .unwrap();
    let execution = id();
    let output = id();
    let session = id();
    for run in &roots {
        let mut data = json!({"project_id":project,"root_instance_id":run,"owner_id":work,"steps":[],"status":"cancelled"});
        if run == &roots[1] {
            data["steps"] =
                json!([{"id":execution,"session_id":session,"outputs":{"result":output}}]);
        }
        db.execute(
            insert,
            params![run, "workflow_instance", work, project, data.to_string()],
        )
        .unwrap();
    }
    // A retry can point back to another run in provenance. Ownership
    // still follows the actual execution, not that reference.
    for (key, kind, definition, data) in [
        (
            &output,
            "workflow_output",
            &execution,
            json!({"execution_id":execution,"provenance":{"source_id":roots[0]}}),
        ),
        (
            &session,
            "configured_session",
            &session,
            json!({"instance_id":roots[1],"execution_id":execution,"source_id":roots[0]}),
        ),
    ] {
        db.execute(
            insert,
            params![key, kind, definition, project, data.to_string()],
        )
        .unwrap();
    }
    let child = id();
    let task = json!({"payload":json!({"project_id":project,"id":child,"type_ref":"test.task:1","relations":{"parent":[work]}}).to_string()});
    db.execute(
        insert,
        params![child, "domain_entity", child, project, task.to_string()],
    )
    .unwrap();
    let instance = json!({"project_id":project,"root_instance_id":roots[0],"owner_id":child,"steps":[],"status":"completed","parent_execution_id":id()});
    db.execute(
        insert,
        params![
            id(),
            "workflow_instance",
            child,
            project,
            instance.to_string()
        ],
    )
    .unwrap();
    let ticket = id();
    for (key, data) in [
        (
            format!("in:{ticket}"),
            json!({"target_root":roots[0],"status":"accepted"}),
        ),
        (format!("parent:{work}"), json!({"id":ticket})),
        (format!("package:{ticket}"), json!({"receipt":true})),
        ("entry:test".to_owned(), json!({"name":"test"})),
    ] {
        db.execute("INSERT INTO extension_state(extension_id,key,value,revision,updated_at) VALUES(?1,?2,?3,1,0)",
            params![devdesk_core::workflow_delegation::NAMESPACE,key,data.to_string()]).unwrap();
    }
    package(&mut db, &root, &project, &work, &roots, false).unwrap();
    feature_projection::cut(&mut db, &root, &work).unwrap();
    drop(db);
    let store = SqliteStore::open_project(dir.path(), &project).unwrap();
    let remove = |index: usize, revision: u64| {
        store.purge_work(
            &json!({"id":roots[index],"revision":revision,"by_root":true}),
            &|_| Ok(()),
        )
    };
    assert!(remove(0, 2).is_err());
    assert!(pack_path(&root, &work).unwrap().exists());
    remove(0, 1).unwrap();
    remove(0, 1).unwrap();
    let remaining = || {
        let db = Connection::open(root.join("project.sqlite3")).unwrap();
        assert_eq!(
            strings(&db, "SELECT key FROM extension_state").unwrap(),
            ["entry:test"]
        );
        strings(&db,"SELECT id FROM governance_records WHERE type IN ('workflow_instance','domain_entity') ORDER BY type").unwrap()
    };
    assert_eq!(remaining(), [work, roots[1].clone()]);
    let evidence = || {
        let db = Connection::open(root.join("project.sqlite3")).unwrap();
        strings(&db, "SELECT id FROM governance_records WHERE type IN ('workflow_output','configured_session') ORDER BY type").unwrap()
    };
    assert_eq!(evidence(), [session, output]);
    remove(1, 1).unwrap();
    assert!(evidence().is_empty());
    assert!(remaining().is_empty());
}

/// A work item's detail restores a few hundred bodies from one pack. Parsing
/// the pack's directory again for each of them took longer than reading them.
#[test]
fn one_read_scope_opens_a_pack_once() {
    let root = tempfile::tempdir().unwrap();
    let feature = "6f1d9c53-0a6c-4c0e-9d0a-0d0c0b0a0908";
    let bodies = [b"first".as_slice(), b"second".as_slice()];
    let names = bodies.map(|body| format!("{:x}", Sha256::digest(body)));
    let path = pack_path(root.path(), feature).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = ZipWriter::new(File::create(&path).unwrap());
    for (name, body) in names.iter().zip(bodies) {
        zip.start_file(format!("objects/{name}"), SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, body).unwrap();
    }
    zip.finish().unwrap();
    let conn = Connection::open_in_memory().unwrap();
    initialize(&conn).unwrap();
    conn.execute(
        "INSERT INTO feature_archives VALUES(?1,'pack','project','[]','digest')",
        [feature],
    )
    .unwrap();
    for name in &names {
        conn.execute(
            "INSERT INTO feature_pack_objects VALUES(?1,?2)",
            [name.as_str(), feature],
        )
        .unwrap();
    }
    let read = |index: usize| object(&conn, root.path(), &names[index], 64);
    {
        let _scope = payload_store::read_scope();
        assert_eq!(read(0).unwrap().unwrap(), bodies[0]);
        fs::rename(&path, path.with_extension("moved")).unwrap();
        // Served by the pack this scope already opened.
        assert_eq!(read(1).unwrap().unwrap(), bodies[1]);
    }
    // The next read looks at the files as they are now.
    assert!(read(1).is_err());
}

/// Every commit looks for its command in the archived work items. Reading the packs again for
/// each of them costs as much as the packs are large, and all other commits wait meanwhile.
#[test]
fn a_command_that_no_archive_knows_reads_each_pack_only_once() {
    let dir = tempfile::tempdir().unwrap();
    // A connection reports the resolved path of its project.
    let root = &dir.path().canonicalize().unwrap();
    let engine = Connection::open(root.join("project.sqlite3")).unwrap();
    initialize(&engine).unwrap();
    feature_projection::initialize(&engine).unwrap();
    let paths = (0..6)
        .map(|n| {
            let feature = id();
            let database = root.join("fixture.sqlite3");
            let data = Connection::open(&database).unwrap();
            data.execute_batch(&format!(
                "CREATE TABLE operations(id TEXT PRIMARY KEY,fingerprint TEXT,result TEXT,versions TEXT,cursor INTEGER);
                 INSERT INTO operations VALUES('provider-poll-observe:{n}','fingerprint','true','[]',{n});"
            ))
            .unwrap();
            drop(data);
            let sqlite = fs::read(&database).unwrap();
            fs::remove_file(&database).unwrap();
            let path = pack_path(root, &feature).unwrap();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut zip = ZipWriter::new(File::create(&path).unwrap());
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zip.start_file("feature.sqlite3", options).unwrap();
            zip.write_all(&sqlite).unwrap();
            zip.start_file("feature.json", options).unwrap();
            let digest = format!("{:x}", Sha256::digest(&sqlite));
            serde_json::to_writer(
                &mut zip,
                &json!({"format":FORMAT,"feature_id":feature,
                    "members":{"feature.sqlite3":[sqlite.len(),digest]}}),
            )
            .unwrap();
            zip.finish().unwrap();
            let digest = digest_reader(&mut File::open(&path).unwrap()).unwrap();
            engine
                .execute(
                    "INSERT INTO feature_archives VALUES(?1,?2,'project','[]',?3)",
                    params![feature, format!("{feature}.pack"), digest],
                )
                .unwrap();
            path
        })
        .collect::<Vec<_>>();
    let found = |id: &str| archived_receipt(&engine, id).unwrap();
    assert!(found("provider-poll-observe:missing").is_none());
    for path in &paths {
        fs::remove_file(path).unwrap();
    }
    assert!(found("provider-poll-observe:missing").is_none());
    assert!(found("provider-poll-observe:another").is_none());
    assert_eq!(found("provider-poll-observe:5").unwrap().3, 5);
    // A pack that was removed or replaced is not answered from memory.
    databases::forget(&paths[0]).unwrap();
    assert!(archived_receipt(&engine, "provider-poll-observe:0").is_err());
}

/// Cleaning up finished work holds the publication back for a while. A read that waits for it
/// must not occupy a connection meanwhile: the reads behind it would be refused as busy.
#[test]
fn reads_that_wait_for_the_archive_cleanup_leave_the_connections_free() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open_fixture(dir.path()).unwrap();
    let pool = &store.connection;
    let cleanup = pool.archive_removal().unwrap();
    std::thread::scope(|scope| {
        let reads = (0..12)
            .map(|_| scope.spawn(|| pool.raw_read().map(|_| ())))
            .collect::<Vec<_>>();
        // Longer than a read waits for a connection.
        std::thread::sleep(std::time::Duration::from_millis(2_300));
        assert!(reads.iter().all(|read| !read.is_finished()));
        drop(cleanup);
        for read in reads {
            read.join().unwrap().unwrap();
        }
    });
}

/// A project reads its finished work through one merged view. Archiving one more item adds that
/// item to the view. Building the view from every archive again would make each item cost as much
/// as all of them, while the reads of the project wait for a connection.
#[test]
fn one_more_archived_item_is_added_to_the_view_without_reading_the_others() {
    let dir = tempfile::tempdir().unwrap();
    // The kept databases are known by the resolved path.
    let root = &dir.path().canonicalize().unwrap();
    let path = root.join("project.sqlite3");
    let _db = with_archived_work(root);
    let known = |conn: &Connection| {
        strings(
            conn,
            "SELECT id FROM governance_records WHERE type='experience' ORDER BY id",
        )
        .unwrap()
    };
    let before = open_engineering_connection(&path).unwrap();
    feature_projection::mount(&before).unwrap();
    assert_eq!(known(&before), ["done"]);
    let (first, _) = archives(&before).unwrap().remove(0);

    let mut db = open_engineering_connection(&path).unwrap();
    let work = id();
    db.execute("INSERT INTO governance_records VALUES('later','experience',?1,'{}','capture',1,NULL,'hash','{}','{}',1,1,1)", [&work]).unwrap();
    package(&mut db, root, "project", &work, &[], false).unwrap();
    feature_projection::cut(&mut db, root, &work).unwrap();

    let pack = pack_path(root, &first).unwrap();
    fs::rename(&pack, pack.with_extension("moved")).unwrap();
    databases::forget(&pack).unwrap();
    let after = open_engineering_connection(&path).unwrap();
    feature_projection::mount(&after).unwrap();
    assert_eq!(known(&after), ["done", "later"]);
    // Whoever read before keeps the view it holds.
    assert_eq!(known(&before), ["done"]);
}
