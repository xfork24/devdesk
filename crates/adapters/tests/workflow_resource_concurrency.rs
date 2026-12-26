//! Deterministic resource/reader acceptance. No production dataset or supplier.
use devdesk_adapters::{SqliteStore, performance};
use devdesk_core::{ResourceCommitStore, WorkflowReadStore, concurrency::*};
use devdesk_domain::*;
use serde_json::json;
use std::sync::{Arc, Barrier};
fn version(row: &ResourceSnapshot) -> ResourceVersion {
    ResourceVersion {
        resource: row.resource.clone(),
        revision: row.revision,
    }
}
fn change(
    command: &str,
    reads: Vec<ResourceVersion>,
    changes: Vec<ResourceChange>,
) -> PreparedChangeSet {
    PreparedChangeSet {
        command_id: command.into(),
        fingerprint: configuration_hash(&(command, &reads, &changes)),
        read_set: ReadSet::new(reads).unwrap(),
        changes,
        result: json!({"id":command}),
        time: 1,
    }
}
fn fixture(root: &std::path::Path) -> Arc<SqliteStore> {
    let project = "985a06d7-209d-4a19-b5d9-f8bd9d711617";
    let store = Arc::new(SqliteStore::open_project(root, project).unwrap());
    let source = SourceDefinition {
        identity: "concurrency-workflow".into(),
        revision: 1,
        r#type: "workflow".into(),
        scope: Scope::project(project),
        name: "Concurrency fixture".into(),
        refs: References::new(),
        data: json!({"stages":[{"key":"stage","name":"Stage"}],"steps":[{"key":"a","name":"A","stage":"stage"},{"key":"b","name":"B","stage":"stage"}]}),
    };
    let key = ResourceKey::new("source", "concurrency-workflow:1");
    let head = ResourceKey::new("source_head", "concurrency-workflow");
    store
        .commit_changes(&change(
            "source",
            vec![
                ResourceVersion {
                    resource: key.clone(),
                    revision: 0,
                },
                ResourceVersion {
                    resource: head.clone(),
                    revision: 0,
                },
            ],
            vec![
                ResourceChange {
                    resource: key,
                    value: json!(source),
                },
                ResourceChange {
                    resource: head,
                    value: json!({"reference":"concurrency-workflow:1"}),
                },
            ],
        ))
        .unwrap();
    let data = json!({"project_id":project,"owner_id":project,"root_instance_id":"root","status":"running","paused":false,"cancel_requested":false,"workflow_ref":"concurrency-workflow:1","control_version":1,"active_plan_revision_id":"plan","plan":{"$source":"workflow_plan","workflow_ref":"concurrency-workflow:1"},"steps":[{"id":"a","workflow_instance_id":"root","step":"a","node_id":"a","status":"running","outputs":{}},{"id":"b","workflow_instance_id":"root","step":"b","node_id":"b","status":"running","outputs":{}}]});
    let row = ConfigurationRecord {
        id: "root".into(),
        r#type: "workflow_instance".into(),
        definition_id: project.into(),
        scope: Scope::project(project),
        name: "Root".into(),
        version: 1,
        revision: 1,
        created_at: 1,
        supersedes: None,
        immutable: false,
        refs: References::new(),
        content_hash: content_digest(&References::new(), &data),
        data,
    };
    let key = ResourceKey::new("governance", "root");
    store
        .commit_changes(&change(
            "root",
            vec![ResourceVersion {
                resource: key.clone(),
                revision: 0,
            }],
            vec![ResourceChange {
                resource: key,
                value: row.to_storage(),
            }],
        ))
        .unwrap();
    store
}
fn step(store: &SqliteStore, id: &str) -> ResourceSnapshot {
    store
        .read_resources(&[ResourceKey::new(
            "workflow_step",
            json!(["root", id]).to_string(),
        )])
        .unwrap()
        .remove(0)
}
fn advance(
    store: &SqliteStore,
    id: &str,
    command: &str,
    status: &str,
) -> devdesk_domain::Result<CommitReceipt> {
    let row = step(store, id);
    let mut value = row.value.clone().unwrap();
    value["status"] = json!(status);
    store.commit_changes(&change(
        command,
        vec![version(&row)],
        vec![ResourceChange {
            resource: row.resource,
            value,
        }],
    ))
}
#[test]
fn batched_step_reads_preserve_order_absence_and_native_versions_after_structural_changes() {
    let directory = tempfile::tempdir().unwrap();
    let store = fixture(directory.path());
    let keys = [
        ResourceKey::new("workflow_step", json!(["root", "b"]).to_string()),
        ResourceKey::new("workflow_step", json!(["root", "absent"]).to_string()),
        ResourceKey::new("governance", "root"),
        ResourceKey::new("workflow_step", json!(["root", "a"]).to_string()),
        ResourceKey::new("workflow_step", json!(["root", "b"]).to_string()),
        ResourceKey::new("workflow_step", json!(["absent", "a"]).to_string()),
    ];
    let compare = || {
        let together = store.read_resources(&keys).unwrap();
        for (key, row) in keys.iter().zip(&together) {
            let separate = store.read_resources(std::slice::from_ref(key)).unwrap();
            assert_eq!(json!(row), json!(separate[0]));
        }
        together
    };
    let original = compare();
    let connection =
        rusqlite::Connection::open(std::path::Path::new(&store.root()).join("project.sqlite3"))
            .unwrap();
    // Isolated SQL trigger fixture: reordering is not a semantic step update.
    connection.execute("UPDATE governance_records SET data=json_set(data,'$.steps',json_array(json_extract(data,'$.steps[1]'),json_extract(data,'$.steps[0]'))),revision=revision+1 WHERE id='root'",[]).unwrap();
    let reordered = compare();
    assert_eq!(original[0].revision, reordered[0].revision);
    assert_eq!(original[3].revision, reordered[3].revision);
    connection.execute("UPDATE governance_records SET data=json_set(data,'$.steps[0].id','replacement'),revision=revision+1 WHERE id='root'",[]).unwrap();
    let replaced = compare();
    assert!(replaced[0].value.is_none());
    assert!(replaced[0].revision > original[0].revision);
    connection.execute("UPDATE governance_records SET data=json_remove(data,'$.steps[1]'),revision=revision+1 WHERE id='root'",[]).unwrap();
    let removed = compare();
    assert!(removed[3].value.is_none());
    assert!(removed[3].revision > original[3].revision);
}

#[test]
fn sibling_steps_commit_from_the_same_header_without_lost_updates_and_stale_target_conflicts() {
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path());
    let header = store
        .read_resources(&[ResourceKey::new("workflow_header", "root")])
        .unwrap()
        .remove(0);
    let rows = [step(&store, "a"), step(&store, "b")];
    let old = rows[0].clone();
    let gate = Arc::new(Barrier::new(2));
    let jobs = rows
        .into_iter()
        .enumerate()
        .map(|(i, row)| {
            let store = store.clone();
            let gate = gate.clone();
            let header = version(&header);
            std::thread::spawn(move || {
                let mut value = row.value.clone().unwrap();
                value["status"] = json!("completed");
                gate.wait();
                store.commit_changes(&change(
                    &format!("sibling-{i}"),
                    vec![version(&row), header],
                    vec![ResourceChange {
                        resource: row.resource,
                        value,
                    }],
                ))
            })
        })
        .collect::<Vec<_>>();
    for job in jobs {
        job.join().unwrap().unwrap();
    }
    assert_eq!(step(&store, "a").value.unwrap()["status"], "completed");
    assert_eq!(step(&store, "b").value.unwrap()["status"], "completed");
    let stale = change(
        "late-original-callback",
        vec![version(&old)],
        vec![ResourceChange {
            resource: old.resource.clone(),
            value: old.value.unwrap(),
        }],
    );
    let conflict = store.commit_changes(&stale).unwrap_err();
    assert_eq!(conflict.code, "revision_conflict");
    assert!(conflict.retryable_conflict());
    assert_eq!(
        conflict.execution_failure.unwrap().effect,
        ExecutionFailureEffect::NotApplied
    );
    assert_eq!(
        conflict.context[0].details["resource"]["kind"],
        "workflow_step"
    );
    assert_eq!(
        conflict.context[0].details["resource"]["id"],
        old.resource.id
    );
    assert!(
        conflict.context[0].details["actual_revision"].as_u64()
            > conflict.context[0].details["expected_revision"].as_u64()
    );
    assert_eq!(
        store.workflow_progress("root", 0).unwrap().counts.completed,
        2
    );
    let conn =
        rusqlite::Connection::open(std::path::Path::new(&store.root()).join("project.sqlite3"))
            .unwrap();
    let complete:u64=conn.query_row("SELECT count(*) FROM workflow_display_steps WHERE json_extract(data,'$.status')='completed'",[],|r|r.get(0)).unwrap();
    assert_eq!(complete, 2);
}
#[test]
fn one_hundred_readers_continue_while_resource_progress_is_committed() {
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path());
    let barrier = Arc::new(Barrier::new(101));
    let jobs = (0..100)
        .map(|_| {
            let store = store.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let trace = performance::Trace::start();
                barrier.wait();
                for _ in 0..20 {
                    let progress = store.workflow_progress("root", 0).unwrap();
                    assert_eq!(progress.counts.total, 2);
                    let row = step(&store, "a");
                    assert!(row.revision >= 1);
                }
                let report = trace.finish();
                for stage in [
                    "project.full_snapshot",
                    "project.transaction",
                    "workflow.compile",
                ] {
                    assert!(report["spans"][stage].is_null(), "{report}");
                }
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    for i in 0..20 {
        advance(
            &store,
            "a",
            &format!("progress-{i}"),
            if i % 2 == 0 { "completed" } else { "running" },
        )
        .unwrap();
    }
    for job in jobs {
        job.join().unwrap();
    }
    assert_eq!(step(&store, "a").revision, 21);
}

#[test]
fn selected_identity_change_conflicts_even_when_successor_has_the_same_revision() {
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path());
    let make = |id: &str, status: &str| {
        let data = json!({"owner_id":"owner","workspace_only":false,"status":status});
        ConfigurationRecord {
            id: id.into(),
            r#type: "workflow_controller".into(),
            definition_id: "owner".into(),
            scope: Scope::project("985a06d7-209d-4a19-b5d9-f8bd9d711617"),
            name: "Controller fixture".into(),
            version: 1,
            revision: 1,
            created_at: 1,
            supersedes: None,
            immutable: false,
            refs: References::new(),
            content_hash: content_digest(&References::new(), &data),
            data,
        }
    };
    let first = ResourceKey::new("governance", "controller-old");
    store
        .commit_changes(&change(
            "controller-old",
            vec![ResourceVersion {
                resource: first.clone(),
                revision: 0,
            }],
            vec![ResourceChange {
                resource: first.clone(),
                value: make("controller-old", "active").to_storage(),
            }],
        ))
        .unwrap();
    let alias = ResourceKey::new(
        "controller_owner_source",
        json!(["owner", false]).to_string(),
    );
    let selected = store
        .read_resources(std::slice::from_ref(&alias))
        .unwrap()
        .remove(0);
    assert_eq!(selected.revision, 1);
    let witness = ResourceKey::new(
        "selected_record",
        json!([alias.kind, alias.id, "controller-old"]).to_string(),
    );
    let mut closed = make("controller-old", "closed");
    closed.revision = 2;
    let next = ResourceKey::new("governance", "controller-new");
    store
        .commit_changes(&change(
            "replace-controller",
            vec![
                ResourceVersion {
                    resource: first.clone(),
                    revision: 1,
                },
                ResourceVersion {
                    resource: next.clone(),
                    revision: 0,
                },
            ],
            vec![
                ResourceChange {
                    resource: first,
                    value: closed.to_storage(),
                },
                ResourceChange {
                    resource: next,
                    value: make("controller-new", "active").to_storage(),
                },
            ],
        ))
        .unwrap();
    let now = store.read_resources(&[alias]).unwrap().remove(0);
    assert_eq!(now.revision, 1);
    assert_ne!(selected.value.unwrap()["id"], now.value.unwrap()["id"]);
    let target = ResourceKey::new("governance", "late-observation");
    let old = change(
        "late-from-old-controller",
        vec![
            ResourceVersion {
                resource: witness,
                revision: 1,
            },
            ResourceVersion {
                resource: target.clone(),
                revision: 0,
            },
        ],
        vec![ResourceChange {
            resource: target.clone(),
            value: make("late-observation", "active").to_storage(),
        }],
    );
    assert_eq!(
        store.commit_changes(&old).unwrap_err().code,
        "revision_conflict"
    );
    assert!(store.read_resources(&[target]).unwrap()[0].value.is_none());
}

#[test]
fn a_field_patch_keeps_a_current_header_current_and_a_lagging_one_lagging() {
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path());
    let connection =
        rusqlite::Connection::open(std::path::Path::new(&store.root()).join("project.sqlite3"))
            .unwrap();
    // Readers and scheduling hints take a header at its word only while this holds.
    let current = || {
        connection
            .query_row(
                "SELECT coalesce(json_extract(h.record,'$.content_hash')=g.content_hash,0) FROM workflow_display_headers h JOIN governance_records g ON g.id=h.instance_id WHERE g.id='root'",
                [],
                |row| row.get::<_, bool>(0),
            )
            .unwrap()
    };
    let patch_header = |command: &str, status: &str| {
        let row = store
            .read_resources(&[ResourceKey::new("workflow_header", "root")])
            .unwrap()
            .remove(0);
        let mut value = row.value.clone().unwrap();
        value["status"] = json!(status);
        store
            .commit_changes(&change(
                command,
                vec![version(&row)],
                vec![ResourceChange {
                    resource: row.resource,
                    value,
                }],
            ))
            .unwrap();
    };
    assert!(current());
    advance(&store, "a", "current-step", "completed").unwrap();
    assert!(current());
    patch_header("current-header", "queued");
    assert!(current());

    connection
        .execute(
            "UPDATE workflow_display_headers SET record=json_set(record,'$.content_hash','earlier','$.data.status','completed')",
            [],
        )
        .unwrap();
    advance(&store, "b", "lagging-step", "completed").unwrap();
    assert!(!current(), "a step patch copies no header field");
    // The step rows may lag with the header, and a header patch does not rebuild them.
    patch_header("lagging-header", "running");
    assert!(!current());

    connection
        .execute("DELETE FROM workflow_display_headers", [])
        .unwrap();
    patch_header("missing-header", "queued");
    assert!(!current());
    let stored: String = connection
        .query_row(
            "SELECT record FROM workflow_display_headers WHERE instance_id='root'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    // The status read parses the header as a record, so a header that vouches for nothing
    // still has to hold a digest string.
    ConfigurationRecord::from_storage(serde_json::from_str(&stored).unwrap())
        .expect("the header patch keeps the header readable");
}

/// Private capacity diagnostic. Run the same Release binary with the creation
/// flag off and on. Only W1 measures end-to-end request latency.
#[test]
#[ignore = "low-load window only"]
fn owner_file_capacity() {
    use std::time::Instant;
    let project = "985a06d7-209d-4a19-b5d9-f8bd9d711617";
    for count in [1usize, 4, 16, 100] {
        let dir = tempfile::tempdir().unwrap();
        let store = fixture(dir.path());
        let root = std::path::PathBuf::from(store.root());
        let template = store
            .read_resources(&[ResourceKey::new("governance", "root")])
            .unwrap()
            .pop()
            .unwrap()
            .value
            .unwrap();
        let mut keys = vec![];
        let (send, recv) = std::sync::mpsc::sync_channel::<String>(16);
        let warmer = std::env::var_os("DEVDESK_MATRIX_PREPARE").map(|_| {
            let store = store.clone();
            std::thread::spawn(move || {
                for id in recv {
                    store.warm_fixture_workflow(&id).unwrap();
                }
            })
        });
        let setup_start = Instant::now();
        for n in 0..count {
            let mut record = ConfigurationRecord::from_storage(template.clone()).unwrap();
            record.id = format!("instance-{n}");
            record.data["root_instance_id"] = json!(record.id);
            for step in record.data["steps"].as_array_mut().unwrap() {
                step["workflow_instance_id"] = json!(record.id);
                step["id"] = json!(format!("{}-{n}", step["step"].as_str().unwrap()));
            }
            record.content_hash = content_digest(&record.refs, &record.data);
            let key = ResourceKey::new("governance", &record.id);
            store
                .submit_changes(&change(
                    &format!("setup-{n}"),
                    vec![ResourceVersion {
                        resource: key.clone(),
                        revision: 0,
                    }],
                    vec![ResourceChange {
                        resource: key,
                        value: record.to_storage(),
                    }],
                ))
                .unwrap();
            if warmer.is_some() {
                let _ = send.try_send(record.id.clone());
            }
            keys.push(ResourceKey::new(
                "workflow_step",
                json!([record.id, format!("a-{n}")]).to_string(),
            ));
        }
        drop(send);
        let setup_ms = setup_start.elapsed().as_secs_f64() * 1000.;
        let mut rounds = vec![];
        for round in 0..4 {
            let barrier = Arc::new(Barrier::new(count + 1));
            let mut handles = vec![];
            for (index, snapshot) in store.read_resources(&keys).unwrap().into_iter().enumerate() {
                let mut value = snapshot.value.clone().unwrap();
                value["reason"] = json!(format!("round-{round}"));
                let patch = change(
                    &format!("{index}-{round}"),
                    vec![version(&snapshot)],
                    vec![ResourceChange {
                        resource: snapshot.resource,
                        value,
                    }],
                );
                let store = store.clone();
                let barrier = barrier.clone();
                handles.push(std::thread::spawn(move || {
                    barrier.wait();
                    let start = Instant::now();
                    let result = store.submit_changes(&patch).unwrap();
                    assert!(result.applied);
                    start.elapsed().as_secs_f64() * 1000.
                }));
            }
            barrier.wait();
            let start = Instant::now();
            let mut times = handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>();
            let group = start.elapsed().as_secs_f64() * 1000.;
            times.sort_by(f64::total_cmp);
            let start = Instant::now();
            store.event_cursor().unwrap();
            let drain = start.elapsed().as_secs_f64() * 1000.;
            let visible = Instant::now();
            assert!(
                store
                    .read_resources(&keys)
                    .unwrap()
                    .iter()
                    .all(|s| s.revision == round + 2)
            );
            let visible_ms = visible.elapsed().as_secs_f64() * 1000.;
            let catchup = Instant::now();
            store.publish_fixture_index().unwrap();
            let catchup_ms = catchup.elapsed().as_secs_f64() * 1000.;
            let mut main = 0;
            let mut wal = 0;
            let mut files = 0;
            for path in std::iter::once(root.clone()).chain(
                root.join("owners-v1")
                    .is_dir()
                    .then(|| root.join("owners-v1")),
            ) {
                for file in std::fs::read_dir(path).unwrap().flatten() {
                    let name = file.file_name();
                    let name = name.to_string_lossy();
                    if name.ends_with(".sqlite3") {
                        files += 1;
                        main += file.metadata().unwrap().len();
                    }
                    if name.ends_with(".sqlite3-wal") {
                        wal += file.metadata().unwrap().len();
                    }
                }
            }
            rounds.push(json!({"cold":round==0,"group_ms":group,"checkpoint_ms":drain,"visible_ms":visible_ms,"catchup_ms":catchup_ms,"p95_ms":times[(count*95).div_ceil(100)-1],"p99_ms":times[(count*99).div_ceil(100)-1],"databases":files,"db_bytes":main,"wal_bytes":wal}));
        }
        if let Some(handle) = warmer {
            handle.join().unwrap();
        }
        drop(store);
        let start = Instant::now();
        let reopened = SqliteStore::open_project(dir.path(), project).unwrap();
        let reopen_ms = start.elapsed().as_secs_f64() * 1000.;
        assert!(
            reopened
                .read_resources(&keys)
                .unwrap()
                .iter()
                .all(|s| s.revision == 5)
        );
        println!(
            "{}",
            json!({"owners":count,"setup_ms":setup_ms,"rounds":rounds,"reopen_ms":reopen_ms})
        );
    }
}
