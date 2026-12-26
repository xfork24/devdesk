use super::*;
#[cfg(feature = "builtin-engineering")]
use std::sync::atomic::AtomicUsize;
#[cfg(feature = "builtin-engineering")]
#[test]
fn role_experience_uses_historical_agent_revisions_and_keeps_project_scope() {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    w.install_software_domain();
    let alternate_rec = w
        .dispatch(
            "agent.create",
            json!({
                "command_id": id(),
                "payload": {
                    "name": "Alternate Analyst",
                    "role_ref": "software-development.role-analyst:2",
                    "capability_ref": crate::test_runtime::shipped("software-development.capability-analyst-gpt-6-2-sol-codex"),
                    "data": {}
                }
            }),
        )
        .unwrap();
    let one = create(&w, "First experience project");
    let two = create(&w, "Second experience project");
    let analyst = default_configured_agent_id("analyst");
    let alternate = alternate_rec["id"].as_str().unwrap();
    let reviewer = default_configured_agent_id("reviewer");
    assert_ne!(analyst, alternate);
    let snapshot = id();
    for (project, agent, instance, capture) in [
        (&one, analyst.as_str(), "first-identity", snapshot.clone()),
        (&one, alternate, "second-identity", id()),
        (&one, reviewer.as_str(), "different-role", id()),
        (&two, alternate, "other-project", id()),
    ] {
        let e = w.project_engine(Some(project)).unwrap();
        // Imported workflow experience can outlive the Agent instance row.
        e.store
            .seed_fixture_state(None, &mut |state| {
                let data = json!({"project_id": project,"agent_instance_id":instance,
                "agent_revision_id":agent,"feature_id":"same-feature",
                "project_name":project,"feature_name":"Fixture work",
                "snapshot_id":capture,"session_id":id(),"captured_at":1});
                state.governance.push(ConfigurationRecord {
                    id: id(),
                    r#type: "experience".into(),
                    definition_id: capture.clone(),
                    scope: Scope::project(project),
                    name: "Workflow experience".into(),
                    version: 1,
                    supersedes: None,
                    content_hash: content_digest(&References::new(), &data),
                    refs: References::new(),
                    data,
                    immutable: true,
                    revision: 1,
                    created_at: 1,
                });
                Ok(Value::Null)
            })
            .unwrap();
    }
    let pid = &one;
    let role = "software-development.role-analyst";
    let project = json!({"project_id": pid, "role_id": role, "limit": 1});
    let result = w
        .dispatch("query.role_experience", project.clone())
        .unwrap();
    assert_eq!(result["total"], 2);
    assert_eq!(result["next_offset"], 1);
    assert_eq!(result["records"][0]["restorable"], false);
    let global = json!({"scope":"global","role_id":role});
    assert_eq!(
        w.dispatch("query.role_experience", global.clone()).unwrap()["total"],
        3
    );
    let command = json!({"scope":"global","command_id":id(),"target":snapshot,"expected_revision":0,
        "payload":{"role_id":role,"agent_instance_id":"first-identity",
            "source_project_id":pid,"snapshot_id":snapshot}});
    w.dispatch("experience.delete", command).unwrap();
    assert_eq!(
        w.dispatch("query.role_experience", project).unwrap()["total"],
        1
    );
    assert_eq!(
        w.dispatch("query.role_experience", global).unwrap()["total"],
        2
    );
}

#[cfg(feature = "builtin-engineering")]
#[test]
fn experience_uses_one_entry_per_turn_and_hides_late_captures_after_deletion() {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    w.install_software_domain();
    let pid = create(&w, "Discussion captures");
    let agent = crate::test_runtime::shipped("software-development.agent-gpt-6-2-sol-analyst");
    let role = "software-development.role-analyst";
    let instance = w
        .dispatch(
            "agent.instance.create",
            json!({"command_id":id(),"payload":{
                "name":"Discussion experience Agent","agent_revision_id":agent,"scope":"global"
            }}),
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let engine = w.project_engine(Some(&pid)).unwrap();
    let session = id();
    let first = id();
    let second = id();
    let pending = id();
    let capture = |turn: &str, kind: &str, time: u64| {
        let snapshot = id();
        engine.store.seed_fixture_state(None, &mut |state| {
            let data = json!({"project_id":pid,"agent_instance_id":instance,"agent_revision_id":agent,
                "snapshot_id":snapshot,"session_id":session,"turn_id":turn,"kind":kind,"captured_at":time});
            state.governance.push(ConfigurationRecord {
                id: id(),
                r#type: "experience".into(),
                definition_id: snapshot.clone(),
                scope: Scope::project(&pid),
                name: "Discussion capture".into(),
                version: 1,
                supersedes: None,
                content_hash: content_digest(&References::new(), &data),
                refs: References::new(),
                data,
                immutable: true,
                revision: 1,
                created_at: time,
            });
            Ok(Value::Null)
        }).unwrap();
        snapshot
    };
    capture(&first, "conversation_input", 1);
    let first_completed = capture(&first, "conversation_completed", 2);
    let pending_input = capture(&pending, "conversation_input", 3);
    let second_completed = capture(&second, "conversation_completed", 5);
    // Projection order must not let a later input hide the reply.
    let second_input = capture(&second, "conversation_input", 6);
    let list = |limit| {
        w.dispatch(
            "query.role_experience",
            json!({
                "project_id":pid,"role_id":role,"limit":limit
            }),
        )
        .unwrap()
    };
    let result = list(1);
    assert_eq!(result["total"], 3);
    assert_eq!(result["next_offset"], 1);
    assert_eq!(result["records"][0]["snapshot_id"], second_completed);
    assert_eq!(result["records"][0]["snapshot_count"], 2);
    assert_eq!(list(10)["records"][2]["snapshot_id"], first_completed);
    assert_eq!(list(10)["records"][1]["snapshot_id"], pending_input);
    let agent_list = w
        .dispatch(
            "query.agent_experience",
            json!({
                "project_id":pid,"agent_instance_id":instance,
            }),
        )
        .unwrap();
    assert_eq!(agent_list["total"], 3);

    let delete = |snapshot: &str| {
        json!({"project_id":pid,"command_id":id(),
        "target":snapshot,"expected_revision":0,"payload":{"role_id":role,
        "agent_instance_id":instance,"source_project_id":pid,"snapshot_id":snapshot}})
    };
    let command = delete(&second_completed);
    let receipt = w.dispatch("experience.delete", command.clone()).unwrap();
    assert_eq!(w.dispatch("experience.delete", command).unwrap(), receipt);
    assert_eq!(list(10)["total"], 2);
    assert_eq!(
        w.dispatch("experience.delete", delete(&second_input))
            .unwrap_err()
            .code,
        "not_found"
    );
    w.dispatch("experience.delete", delete(&pending_input))
        .unwrap();
    let late = capture(&pending, "conversation_completed", 7);
    assert_eq!(list(10)["total"], 1);
    assert_eq!(list(10)["records"][0]["snapshot_id"], first_completed);
    assert!(
        engine
            .store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|row| row.r#type == "experience" && row.data["snapshot_id"] == late)
    );
}

#[cfg(feature = "builtin-engineering")]
#[test]
fn experience_can_be_deleted_from_global_discussion_before_opening_a_session() {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    w.install_software_domain();
    let pid = create(&w, "Experience source");
    let instance = w.dispatch("agent.instance.create", json!({"command_id":id(),"payload":{
        "name":"Experience Agent","agent_revision_id":crate::test_runtime::shipped("software-development.agent-gpt-6-2-sol-analyst"),"scope":"global"
    }})).unwrap();
    let engine = w.project_engine(Some(&pid)).unwrap();
    let snapshot = id();
    let session = id();
    engine
        .store
        .seed_fixture_state(None, &mut |state| {
            let data = json!({"project_id":pid,"agent_instance_id":instance["id"],
            "snapshot_id":snapshot,"session_id":session,"captured_at":1});
            state.governance.push(ConfigurationRecord {
                id: id(),
                r#type: "experience".into(),
                definition_id: snapshot.clone(),
                scope: Scope::project(&pid),
                name: "Discussion experience".into(),
                version: 1,
                supersedes: None,
                content_hash: content_digest(&References::new(), &data),
                refs: References::new(),
                data,
                immutable: true,
                revision: 1,
                created_at: 1,
            });
            Ok(Value::Null)
        })
        .unwrap();
    let query = json!({"scope":"global","agent_instance_id":instance["id"]});
    assert_eq!(
        w.dispatch("query.agent_experience", query.clone()).unwrap()["total"],
        1
    );
    let command = json!({"scope":"global","command_id":id(),"target":snapshot,"expected_revision":0,
        "payload":{"agent_instance_id":instance["id"],"source_project_id":pid,"snapshot_id":snapshot}});
    let removed = w
        .dispatch_with_receipt("experience.delete", command.clone(), None)
        .unwrap();
    assert_eq!(removed.value["snapshot_id"], snapshot);
    assert!(removed.commit.is_some());
    assert_eq!(
        w.dispatch("experience.delete", command).unwrap(),
        removed.value
    );
    assert_eq!(
        w.dispatch("query.agent_experience", query).unwrap()["total"],
        0
    );
    assert!(
        !SqliteStore::global_discussion_path(root.path())
            .unwrap()
            .exists()
    );
    assert!(
        engine
            .store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|row| row.r#type == "experience" && row.data["snapshot_id"] == snapshot)
    );
}

#[test]
fn a_pending_driver_does_not_starve_the_improvement_observer() {
    let root = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let project = create(&workspace, "Driver waiting after failure");
    let engine = workspace.project_engine(Some(&project)).unwrap();
    engine.begin_observing().unwrap();
    engine
        .note_platform_fault("scheduler", &err("storage_busy", "database is locked"))
        .unwrap();
    let mut hints = engine.scheduling_hints().unwrap();
    hints.pending = true;
    hints.stages = vec![SchedulingStage::Drivers];
    for _ in 0..2 {
        scheduler::maintain_history(&engine, &hints).unwrap();
    }
    let query = json!({"project_id":project,"view":"findings","status":"classified"});
    let result = engine
        .query("query.workflow_improvement", &query, 0)
        .unwrap();
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["data"]["signal"], "platform_fault");
    assert_eq!(items[0]["data"]["count"], 1);
}

#[test]
fn idle_rounds_publish_experience_metadata_without_restoring_project_history() {
    let root = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let project = create(&workspace, "Idle experience metadata");
    let engine = workspace.project_engine(Some(&project)).unwrap();
    engine.store.seed_fixture_state(None,&mut|state|{
        let data=json!({"project_id":project,"project_name":"Idle experience metadata","agent_instance_id":"fixture-agent","snapshot_id":"fixture-snapshot","session_id":"fixture-session","captured_at":1});
        state.governance.push(ConfigurationRecord {id:"fixture-experience".into(),r#type:"experience".into(),definition_id:"fixture-snapshot".into(),scope:Scope::project(&project),name:"Fixture metadata".into(),version:1,supersedes:None,content_hash:content_digest(&References::new(),&data),refs:References::new(),data,immutable:true,revision:1,created_at:1});
        Ok(Value::Null)
    }).unwrap();
    assert!(!engine.store.scheduling_hints().unwrap().pending);
    let trace = performance::Trace::start();
    workspace.tick_fixture(|| false).unwrap();
    let report = trace.finish();
    let key = devdesk_core::experience_directory::resource_key(
        &engine.store.namespace(),
        "fixture-experience",
    );
    let row = workspace.global.read_resources(&[key]).unwrap().remove(0);
    let row = ConfigurationRecord::from_storage(row.value.unwrap()).unwrap();
    assert_eq!(row.data["value"]["snapshot_id"], "fixture-snapshot");
    for stage in [
        "project.full_snapshot",
        "global.full_snapshot",
        "project.transaction",
        "global.transaction",
        "source.restore_records",
        "workflow.compile",
    ] {
        assert!(report["spans"][stage].is_null(), "{report}");
    }
}
#[cfg(feature = "builtin-engineering")]
#[test]
fn a_project_with_broken_scheduling_reads_does_not_starve_other_projects() {
    let root = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let mut projects = [
        create(&workspace, "Broken scheduler fixture"),
        create(&workspace, "Healthy scheduler fixture"),
    ];
    projects.sort();
    let broken_quota = workspace
        .project_engine(Some(&projects[0]))
        .unwrap()
        .store
        .project_metadata()
        .unwrap()
        .concurrency as usize;
    workspace.global.set_concurrency(broken_quota).unwrap();
    let healthy = workspace.project_engine(Some(&projects[1])).unwrap();
    crate::test_runtime::queue_conversation(&healthy, &projects[1]);
    // Fault injection is confined to the disposable project database. It
    // sorts first, so an early-returning hints read would starve the other project.
    let path = devdesk_adapters::SqliteStore::project_path(root.path(), &projects[0])
        .unwrap()
        .join("project.sqlite3");
    let broken = rusqlite::Connection::open(path).unwrap();
    broken.execute_batch("DROP TABLE turns;").unwrap();
    // Until the broken project's count is known, all its writer slots
    // remain reserved; the scheduler must not over-admit globally.
    for _ in 0..3 {
        let _ = workspace.tick(|| false);
        let _ = workspace.background.drain(|| false);
    }
    assert_eq!(healthy.conversation_running().unwrap(), 0);
    workspace.global.set_concurrency(broken_quota + 1).unwrap();
    let mut diagnostics = None;
    for _ in 0..16 {
        if let Err(error) = workspace.tick(|| false) {
            diagnostics = Some(serde_json::to_value(error).unwrap());
        }
        let _ = workspace.background.drain(|| false);
        if healthy.conversation_running().unwrap() == 1 {
            break;
        }
    }
    assert_eq!(healthy.conversation_running().unwrap(), 1);
    let diagnostics = diagnostics.expect("the real SQL fault must still be reported");
    assert!(diagnostics.to_string().contains(&projects[0]));
    assert!(diagnostics.to_string().contains("read_scheduling_hints"));
    assert!(diagnostics.to_string().contains("turns"));
}
#[cfg(feature = "builtin-engineering")]
#[test]
fn scheduler_polls_each_writer_once_and_shares_available_quota() {
    struct CountingHarness(AtomicUsize);
    impl ports::Harness for CountingHarness {
        fn open_session(&self, request: &ports::SessionStart) -> Result<ports::SessionReceipt> {
            ports::Harness::open_session(&crate::test_runtime::IdleHarness, request)
        }
        fn dispatch_turn(&self, _: &ports::TurnDispatch) -> Result<()> {
            Ok(())
        }
        fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(vec![])
        }
    }
    let root = tempfile::tempdir().unwrap();
    let harness = Arc::new(CountingHarness(AtomicUsize::new(0)));
    let mut adapters = crate::test_runtime::adapters();
    adapters.harness = harness.clone();
    let workspace = Workspace::open_with_adapters(root.path(), adapters).unwrap();
    workspace.global.set_concurrency(3).unwrap();
    let first = create(&workspace, "First");
    let first = workspace.project_engine(Some(&first)).unwrap();
    let first_id = first.store.project_id().unwrap();
    crate::test_runtime::queue_conversation(&first, &first_id);
    workspace.tick_fixture(|| false).unwrap();
    assert_eq!(first.conversation_running().unwrap(), 1);
    harness.0.store(0, Ordering::SeqCst);
    // Existing writers are counted once. Poll the original writer and admit
    // another in the same round.
    crate::test_runtime::queue_conversation(&first, &first_id);
    workspace.tick_fixture(|| false).unwrap();
    assert_eq!(first.conversation_running().unwrap(), 2);
    assert_eq!(harness.0.load(Ordering::SeqCst), 1);
    harness.0.store(0, Ordering::SeqCst);
    // A slow first poll can consume the time budget. The next tick then
    // continues from the cursor and visits the other writer.
    for _ in 0..2 {
        workspace.tick_fixture(|| false).unwrap();
        if harness.0.load(Ordering::SeqCst) >= 2 {
            break;
        }
    }
    assert_eq!(harness.0.load(Ordering::SeqCst), 2);
    let second = create(&workspace, "Second");
    let second = workspace.project_engine(Some(&second)).unwrap();
    let second_id = second.store.project_id().unwrap();
    crate::test_runtime::queue_conversation(&second, &second_id);
    crate::test_runtime::queue_conversation(&second, &second_id);
    for _ in 0..8 {
        workspace.tick_fixture(|| false).unwrap();
        let total = first.conversation_running().unwrap() + second.conversation_running().unwrap();
        assert!(total <= 3);
        if total == 3 {
            break;
        }
    }
    assert!(first.conversation_running().unwrap() >= 1);
    assert!(second.conversation_running().unwrap() >= 1);
    assert_eq!(
        first.conversation_running().unwrap() + second.conversation_running().unwrap(),
        3
    );
    assert_eq!(
        [first, second]
            .iter()
            .map(|engine| engine
                .store
                .snapshot()
                .unwrap()
                .turns
                .iter()
                .filter(|turn| turn.status == TurnStatus::Queued)
                .count())
            .sum::<usize>(),
        1
    );
}
#[test]
fn workspace_reads_do_not_publish_directory_state_and_idle_ticks_repair_it() {
    let root = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let created=workspace.dispatch("project.create",json!({"command_id":"directory-project","payload":{"title":"Original directory title"}})).unwrap();
    let project = created["id"].as_str().unwrap();
    let engine = workspace.project_engine(Some(project)).unwrap();
    let current = engine.store.project_metadata().unwrap();
    engine
        .execute(
            "project.update",
            Command {
                command_id: "background-title".into(),
                target: Some(project.into()),
                expected_revision: Some(current.revision),
                payload: json!({"title":"Background authoritative title"}),
            },
        )
        .unwrap();
    let trace = performance::Trace::start();
    let value = workspace
        .dispatch("query.workspace", json!({"project_id":project}))
        .unwrap();
    let report = trace.finish();
    assert_eq!(
        value["active_project"]["title"],
        "Background authoritative title"
    );
    assert!(report["spans"]["directory.publish"].is_null(), "{report}");
    assert_eq!(
        workspace.global.project(project).unwrap().unwrap().title,
        "Original directory title"
    );
    workspace.tick_fixture(|| false).unwrap();
    assert_eq!(
        workspace.global.project(project).unwrap().unwrap().title,
        "Background authoritative title"
    );
}
pub(super) fn cmd(
    w: &Workspace,
    method: &str,
    scope: Option<&str>,
    target: Option<&str>,
    key: &str,
    payload: Value,
) -> Value {
    w.dispatch(
        method,
        json!({"project_id":scope,"command_id":key,"target":target,"payload":payload}),
    )
    .unwrap()
}
pub(super) fn create(w: &Workspace, title: &str) -> String {
    cmd(
        w,
        "project.create",
        None,
        None,
        &devdesk_core::id(),
        json!({"title":title}),
    )["id"]
        .as_str()
        .unwrap()
        .into()
}
pub(super) fn read_project(w: &Workspace, id: &str) -> Value {
    w.dispatch("query.workspace", json!({"project_id":id}))
        .unwrap()
}

#[test]
fn runtime_registration_uses_finite_receipts_and_rejects_another_creation() {
    let root = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let registration = json!({"key":{"provider":"codex","version":"protocol-fixture","os":"linux","arch":"aarch64"},"artifact":{"kind":"oci_image","reference":format!("example.com/fixture/runtime@sha256:{}","a".repeat(64))},"source":"metadata fixture; not executed","license":"test"});
    let params =
        json!({"command_id":"register-fixture","expected_revision":0,"payload":registration});
    let trace = performance::Trace::start();
    let first = workspace
        .dispatch_with_receipt("runtime.register", params.clone(), None)
        .unwrap();
    let repeated = workspace
        .dispatch_with_receipt("runtime.register", params.clone(), None)
        .unwrap();
    let measurement = trace.finish();
    assert_eq!(first.value, repeated.value);
    assert_eq!(first.commit, repeated.commit);
    assert_eq!(first.commit.as_ref().unwrap()["versions"][0]["revision"], 1);
    for span in [
        "global.full_snapshot",
        "global.transaction",
        "project.full_snapshot",
        "catalog.gate_wait",
    ] {
        assert!(measurement["spans"][span].is_null(), "{measurement}");
    }
    let mut another = params.clone();
    another["command_id"] = json!("another-creation");
    assert_eq!(
        workspace
            .dispatch("runtime.register", another)
            .unwrap_err()
            .code,
        "revision_conflict"
    );
    let mut missing = params;
    missing["command_id"] = json!("missing");
    missing.as_object_mut().unwrap().remove("expected_revision");
    assert_eq!(
        workspace
            .dispatch("runtime.register", missing)
            .unwrap_err()
            .code,
        "precondition_required"
    );
}

#[test]
fn execution_summaries_bypass_the_catalog_gate_and_legacy_project_writer() {
    use std::{sync::mpsc, time::Duration};
    let dir = tempfile::tempdir().unwrap();
    let workspace = Arc::new(
        Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap(),
    );
    let project = create(&workspace, "Read admission");
    let engine = workspace.project_engine(Some(&project)).unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        engine.store.seed_fixture_state(None, &mut |_| {
            ready_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(Value::Null)
        })
    });
    ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let (result_tx, result_rx) = mpsc::channel();
    let reader_workspace = workspace.clone();
    let reader = std::thread::spawn(move || {
        let trace = performance::Trace::start();
        let summary = reader_workspace.dispatch(
            "query.orchestration_summary",
            json!({"project_id":project,"id":"missing"}),
        );
        let driver = reader_workspace.dispatch(
            "query.workflow_driver_summary",
            json!({"project_id":project,"id":"missing"}),
        );
        let decision = reader_workspace.dispatch(
            "query.orchestration_decision",
            json!({"project_id":project,"id":"missing"}),
        );
        let management = reader_workspace.dispatch(
            "query.workflow_management_summary",
            json!({"project_id":project,"id":"missing"}),
        );
        let progress = reader_workspace.dispatch(
            "query.workflow_progress",
            json!({"project_id":project,"id":"missing"}),
        );
        let execution =
            reader_workspace.dispatch("query.execution_workspace", json!({"project_id":project}));
        let metadata = reader_workspace.dispatch("query.workspace", json!({"project_id":project}));
        let hints = reader_workspace
            .project_engine(Some(&project))
            .unwrap()
            .store
            .scheduling_hints();
        result_tx
            .send((
                summary,
                driver,
                decision,
                management,
                progress,
                execution,
                metadata,
                hints,
                trace.finish(),
            ))
            .unwrap();
    });
    // Test admission independently of the locks; this is not a latency benchmark.
    // The writer keeps its lock for ten seconds, so a reader that waits for it is still caught.
    let result = result_rx.recv_timeout(Duration::from_secs(8));
    release_tx.send(()).unwrap();
    writer.join().unwrap().unwrap();
    reader.join().unwrap();
    let (summary, driver, decision, management, progress, execution, metadata, hints, trace) =
        result.expect("summary reads waited for a business lock");
    assert!(summary.unwrap()["record"].is_null());
    assert_eq!(driver.unwrap_err().code, "not_found");
    assert_eq!(decision.unwrap_err().code, "not_found");
    assert_eq!(management.unwrap_err().code, "not_found");
    assert_eq!(progress.unwrap_err().code, "not_found");
    assert_eq!(execution.unwrap()["kind"], "execution_workspace");
    assert_eq!(metadata.unwrap()["kind"], "workspace_metadata");
    assert_eq!(hints.unwrap().running_conversations, 0);
    for span in [
        "catalog.build",
        "catalog.gate_wait",
        "project.full_snapshot",
        "project.transaction",
        "source.restore_records",
        "source.restore_reference",
    ] {
        assert!(trace["spans"][span].is_null(), "{span}: {trace}");
    }
}

#[test]
fn project_updates_reject_obsolete_or_unrecognized_execution_settings() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
    let project = create(&w, "Explicit Agent configuration");
    for payload in [
        json!({"runtime_preferences":{"default":{},"roles":[]}}),
        json!({"role_models":{}}),
    ] {
        assert!(w.dispatch("project.update",json!({"project_id":project,"command_id":id(),"target":project,"expected_revision":1,"payload":payload})).is_err());
    }
    let state = w
        .project_engine(Some(&project))
        .unwrap()
        .store
        .snapshot()
        .unwrap();
    assert_eq!(state.projects[0].revision, 1);
    assert!(
        json!(state.projects[0])
            .get("runtime_preferences")
            .is_none()
    );
}

#[cfg(feature = "builtin-engineering")]
#[test]
fn switching_projects_isolates_state_artifacts_and_idempotency() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open(dir.path()).unwrap();
    let a = create(&w, "项目 A");
    let engine_a = w.project_engine(Some(&a)).unwrap();
    crate::test_runtime::configure_project(&engine_a, &a);
    let rev_a = engine_a.store.project_metadata().unwrap().revision;
    let doc_a = w
        .dispatch(
            "document.revise",
            json!({"project_id":a,"command_id":"same-doc-command","target":a,"expected_revision":rev_a,"payload":{"kind":"requirement","title":"A 需求","body":"项目 A 专属内容"}}),
        )
        .unwrap();
    let artifact = engine_a.store.snapshot().unwrap().artifacts[0].clone();
    let b = create(&w, "项目 B");
    let engine_b = w.project_engine(Some(&b)).unwrap();
    crate::test_runtime::configure_project(&engine_b, &b);
    let rev_b = engine_b.store.project_metadata().unwrap().revision;
    let doc_b = w
        .dispatch(
            "document.revise",
            json!({"project_id":b,"command_id":"same-doc-command","target":b,"expected_revision":rev_b,"payload":{"kind":"requirement","title":"B 需求","body":"项目 B 专属内容"}}),
        )
        .unwrap();
    assert_ne!(doc_a, doc_b);
    assert_ne!(engine_a.store.root(), engine_b.store.root());
    let view = w
        .dispatch("query.workspace", json!({"project_id":b}))
        .unwrap();
    assert_eq!(view["active_project_id"], b);
    assert_eq!(view["total_projects"], 2);
    let page = w
        .dispatch("query.workspace", json!({"project_id":b,"limit":1}))
        .unwrap();
    assert_eq!(page["projects"].as_array().unwrap().len(), 1);
    assert_eq!(page["projects"][0]["id"], a);
    assert_eq!(page["active_project"]["id"], b);
    assert!(
        engine_b
            .query("query.artifact", &json!({"id":artifact.id}), 4)
            .is_err()
    );
    assert_eq!(read_project(&w, &a)["active_project_id"], a);
    let rev_a2 = engine_a.store.project_metadata().unwrap().revision;
    w.dispatch("document.revise",json!({"project_id":a,"command_id":"independent-a","target":a,"expected_revision":rev_a2,"payload":{"kind":"requirement","title":"A 的独立请求","body":"独立内容"}})).unwrap();
    // Requests for A keep writing to A while another frontend reads B.
    let rev_a3 = engine_a.store.project_metadata().unwrap().revision;
    engine_a
        .execute(
            "document.revise",
            Command {
                command_id: "in-flight-a".into(),
                target: Some(a.clone()),
                expected_revision: Some(rev_a3),
                payload: json!({"kind":"requirement","title":"已绑定的 A 请求","body":"绑定内容"}),
            },
        )
        .unwrap();
    assert_eq!(engine_b.store.snapshot().unwrap().documents.len(), 1);
    read_project(&w, &a);
    assert_eq!(
        w.dispatch(
            "document.revise",
            json!({"project_id":a,"command_id":"same-doc-command","target":a,"expected_revision":rev_a,"payload":{"kind":"requirement","title":"A 需求","body":"项目 A 专属内容"}}),
        )
        .unwrap(),
        doc_a
    );
    assert_eq!(
        engine_a.artifacts.read(&artifact).unwrap(),
        "项目 A 专属内容".as_bytes()
    );
    assert_eq!(engine_a.store.snapshot().unwrap().projects.len(), 1);
    assert_eq!(
        w.dispatch("query.workspace", json!({})).unwrap()["documents"]
            .as_array()
            .map_or(0, Vec::len),
        0
    );
    assert_eq!(engine_a.store.snapshot().unwrap().documents.len(), 3);
}
#[cfg(feature = "builtin-engineering")]
#[test]
fn global_settings_definitions_and_project_routing_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open(dir.path()).unwrap();
    w.install_software_domain();
    let a = create(&w, "A");
    let old = w
        .global
        .snapshot()
        .unwrap()
        .governance
        .iter()
        .find(|r| r.r#type == "skill")
        .unwrap()
        .clone();
    let b = create(&w, "B");
    let mut data = old.data.clone();
    data["body"] = json!("共享新修订");
    let new=w.dispatch("skill.revise",json!({"command_id":"global-definition","target":old.id,"expected_revision":old.revision,"payload":{"name":old.name,"data":data}})).unwrap();
    let versions = devdesk_core::settings::read(w.global.as_ref())
        .unwrap()
        .versions;
    let versions: Vec<_> = versions
        .into_iter()
        .filter(|v| v.resource.id == "global_concurrency")
        .collect();
    w.dispatch("settings.update", json!({"command_id":"set-limit","preconditions":versions,"payload":{"global_concurrency":3}})).unwrap();
    // Catalog propagation is eventual and maintenance is time bounded.
    // Wait for its observable result rather than assuming four busy ticks.
    let began = std::time::Instant::now();
    let a_state = loop {
        w.tick_fixture(|| false).unwrap();
        let state = w
            .project_engine(Some(&a))
            .unwrap()
            .store
            .snapshot()
            .unwrap();
        if state
            .definitions
            .iter()
            .any(|d| d.id == new["id"].as_str().unwrap())
        {
            break state;
        }
        assert!(
            began.elapsed() < std::time::Duration::from_secs(5),
            "global catalog publication did not reach project A"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    assert_eq!(
        a_state
            .definitions
            .iter()
            .find(|d| d.id == old.id)
            .unwrap()
            .body,
        old.data["body"].as_str().unwrap()
    );
    drop(w);
    let w = Workspace::open(dir.path()).unwrap();
    assert_eq!(read_project(&w, &a)["active_project_id"], a);
    assert_eq!(w.global.concurrency().unwrap(), 3);
    assert_eq!(
        w.dispatch("query.workspace", json!({})).unwrap()["total_projects"],
        2
    );
    read_project(&w, &b);
    assert!(
        w.project_engine(Some(&b))
            .unwrap()
            .store
            .snapshot()
            .unwrap()
            .definitions
            .iter()
            .any(|d| d.id == new["id"].as_str().unwrap())
    );
    assert!(!dir.path().join("runtime.json").exists());
    assert!(!dir.path().join("project.sqlite3").exists());
}
#[test]
fn invalid_project_reads_preserve_other_projects_and_creation_resumes_reserved_identity() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open(dir.path()).unwrap();
    let a = create(&w, "A");
    let c = Command {
        command_id: "reserved".into(),
        target: None,
        expected_revision: None,
        payload: json!({"title":"恢复创建"}),
    };
    let reserved = w
        .global
        .reserve_project(&c, &devdesk_core::InvocationContext::human(None))
        .unwrap();
    drop(w);
    let w = Workspace::open(dir.path()).unwrap();
    assert_eq!(
        cmd(
            &w,
            "project.create",
            None,
            None,
            &c.command_id,
            c.payload.clone()
        )["id"],
        reserved
    );
    read_project(&w, &a);
    assert!(
        w.dispatch("query.workspace", json!({"project_id":devdesk_core::id()}))
            .is_err()
    );
    assert_eq!(read_project(&w, &a)["active_project_id"], a);
    let projects = dir.path().join("core/projects");
    let missing = projects.join(&reserved).join("project.sqlite3");
    std::fs::rename(&missing, missing.with_file_name("missing.sqlite3")).unwrap();
    assert_eq!(read_project(&w, &a)["active_project_id"], a);
    drop(w);
    assert!(Workspace::open(dir.path()).is_err());
    assert!(!missing.exists());
    assert!(projects.join(&a).join("project.sqlite3").is_file());
}

#[cfg(feature = "builtin-engineering")]
#[test]
fn workspace_pages_and_clocks_share_committed_facts_without_foreign_checkouts() {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let a = create(&w, "Directory reader");
    let b = create(&w, "Directory peer");
    let first = w.project_engine(Some(&a)).unwrap();
    let other = w.project_engine(Some(&b)).unwrap();
    let version = || w.configuration_version(&first, None).unwrap();
    let before = version();
    let previous = other.store.project_metadata().unwrap();
    other
        .execute(
            "project.update",
            Command {
                command_id: "rename-peer".into(),
                target: Some(b.clone()),
                expected_revision: Some(previous.revision),
                payload: json!({"title":"Committed peer"}),
            },
        )
        .unwrap();
    let trace = performance::Trace::start();
    let after = version();
    let directory = w.project_directory(&json!({}), None).unwrap();
    let report = trace.finish();
    assert_eq!(before["source_epochs"][&a], after["source_epochs"][&a]);
    assert_ne!(before["source_epochs"][&b], after["source_epochs"][&b]);
    assert!(report["counters"]["facts.miss"].is_null(), "{report}");
    assert!(
        directory["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == b && p["title"] == "Committed peer")
    );
    for method in ["query.workspace", "query.execution_workspace"] {
        let trace = performance::Trace::start();
        let page = w
            .dispatch(method, json!({"project_id":a,"limit":1}))
            .unwrap();
        let report = trace.finish();
        assert!(
            report["counters"]["facts.miss"].is_null(),
            "{method} {report}"
        );
        assert_eq!(page["active_project"]["id"], a);
        assert_eq!(page["projects"].as_array().unwrap().len(), 1);
        assert_eq!(page["total_projects"], 2);
    }
    drop(other);
    drop(first);
    drop(w);
    let reopened =
        Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let fresh = reopened.project_engine(Some(&b)).unwrap();
    assert_eq!(
        fresh.store.project_metadata().unwrap().title,
        "Committed peer"
    );
    assert_eq!(
        fresh.store.catalog_revision().unwrap(),
        after["source_epochs"][&b]
    );
}
