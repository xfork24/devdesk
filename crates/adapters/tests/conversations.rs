#[macro_use]
#[path = "../../../tests/support/delegating_store.rs"]
mod delegating_store;
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
#[path = "../../../tests/support/schemas.rs"]
mod schemas;
use devdesk_adapters::*;
use devdesk_core::*;
use devdesk_domain::*;
use serde_json::{Value, json};
use std::sync::Arc;

#[path = "support/native_context_recovery.rs"]
mod native_context_recovery;

fn engine(path: &std::path::Path) -> Engine {
    let e = Engine::new(
        Arc::new(SqliteStore::open_fixture(path).unwrap()),
        Arc::new(FileArtifacts::new(path.into())),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(
        devdesk_adapters::integrations::NativeTools::new(path).unwrap(),
    ));
    e.bootstrap().unwrap();
    runtime::bind_default_permissions(&e);
    e
}

#[test]
fn pending_startups_reserve_slots_and_cancel_without_sending_input() {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };
    #[derive(Default)]
    struct Deferred {
        ready: AtomicBool,
        starts: Mutex<Vec<ports::SessionStart>>,
        sent: Mutex<Vec<Id>>,
        stopped: Mutex<Vec<Id>>,
    }
    impl ports::Harness for Deferred {
        fn begin_session(&self, r: &ports::SessionStart) -> Result<Option<ports::SessionReceipt>> {
            self.starts.lock().unwrap().push(r.clone());
            Ok(None)
        }
        fn poll_session_start(
            &self,
            _: &Session,
            e: &RuntimeExecution,
        ) -> Result<Option<ports::SessionReceipt>> {
            if !self.ready.load(Ordering::Acquire) {
                return Ok(None);
            }
            Ok(Some(ports::SessionReceipt {
                external_session: format!("native-{}", e.session_id),
                container_id: format!("container-{}", e.id),
                image_digest: e.image_digest.clone(),
                operation_id: e.operation_id.clone(),
            }))
        }
        fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
            self.sent.lock().unwrap().push(r.turn.id.clone());
            Ok(())
        }
        fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
            Ok(vec![])
        }
        fn stop_session(&self, _: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
            self.stopped.lock().unwrap().push(e.operation_id.clone());
            Ok(ports::WorkerStop {
                operation_id: e.operation_id.clone(),
                writer_revoked: true,
                mode: "explicit deferred fixture".into(),
                requires_successor: true,
            })
        }
        fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
            Ok(())
        }
    }
    let root = tempfile::tempdir().unwrap();
    let mut e = engine(root.path());
    let harness = Arc::new(Deferred::default());
    e.harness = harness.clone();
    let project = e
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"startup quota fixture"}),
            },
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for _ in 0..3 {
        runtime::queue_conversation(&e, &project);
    }
    for _ in 0..3 {
        e.tick_conversations(2).unwrap();
    }
    assert_eq!(harness.starts.lock().unwrap().len(), 2);
    assert!(harness.sent.lock().unwrap().is_empty());
    assert_eq!(e.conversation_running().unwrap(), 2);
    let before = e.store.snapshot().unwrap();
    // Admission is bounded and ordered by durable IDs, not fixture creation
    // order. Cancel an actually reserved startup and inspect the queued peer.
    let reserved = before
        .turns
        .iter()
        .filter(|t| t.status == TurnStatus::Dispatching)
        .collect::<Vec<_>>();
    assert_eq!(reserved.len(), 2);
    let cancelled = reserved[0].id.clone();
    let first_turn = reserved[1].id.clone();
    let third = before
        .turns
        .iter()
        .find(|t| t.status == TurnStatus::Queued)
        .unwrap()
        .id
        .clone();
    let turn = before.turns.iter().find(|t| t.id == cancelled).unwrap();
    e.execute(
        "conversation.cancel",
        Command {
            command_id: id(),
            target: Some(cancelled.clone()),
            expected_revision: Some(turn.revision),
            payload: json!({}),
        },
    )
    .unwrap();
    // The active scan can yield after the first turn. Exercise enough passes
    // to visit each turn while keeping the production tick budget in effect.
    let turn_count = before.turns.len();
    let mut after = before;
    for _ in 0..turn_count {
        e.tick_conversations(2).unwrap();
        after = e.store.snapshot().unwrap();
        if after
            .turns
            .iter()
            .any(|turn| turn.id == cancelled && turn.status == TurnStatus::Cancelled)
            && after
                .turns
                .iter()
                .any(|turn| turn.id == third && turn.status == TurnStatus::Dispatching)
        {
            break;
        }
    }
    assert_eq!(
        after
            .turns
            .iter()
            .find(|t| t.id == cancelled)
            .unwrap()
            .status,
        TurnStatus::Cancelled
    );
    assert!(
        !after
            .turns
            .iter()
            .find(|t| t.id == cancelled)
            .unwrap()
            .consumed
    );
    assert_eq!(
        after.turns.iter().find(|t| t.id == third).unwrap().status,
        TurnStatus::Dispatching
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while harness.starts.lock().unwrap().len() < 3 && std::time::Instant::now() < deadline {
        e.tick_conversations(2).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(harness.starts.lock().unwrap().len(), 3);
    harness.ready.store(true, Ordering::Release);
    for _ in 0..3 {
        e.tick_conversations(2).unwrap();
    }
    let sent = harness.sent.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert!(sent.contains(&first_turn) && sent.contains(&third));
    assert!(!sent.contains(&cancelled));
    drop(sent);
    let state = e.store.snapshot().unwrap();
    assert_eq!(state.executions.len(), 3);
    e.stop_owned_runtime().unwrap();
    assert_eq!(e.conversation_running().unwrap(), 0);
}
fn initialize(e: &Engine) -> (Id, Id, Id) {
    let pid = e
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"discussion domain fixture"}),
            },
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let sid = e
        .open_prepared_session(
            &runtime::ResourceFixture {
                store: e.store.as_ref(),
            },
            Command {
                command_id: id(),
                target: Some(pid.clone()),
                expected_revision: Some(1),
                payload: json!({"agent":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst")}),
            },
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let turn = e.execute("conversation.send",Command {
        command_id:id(), target:Some(sid.clone()), expected_revision:Some(1),
        payload:json!({"client_message_id":"message-1","input":"Discuss a requirement before a Feature exists"}),
    }).unwrap()["id"].as_str().unwrap().to_owned();
    (pid, sid, turn)
}
#[test]
fn session_preflight_keeps_credentials_and_image_failures_distinct_without_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let project = e
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"Execution prerequisites"}),
            },
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let check = |resources: &dyn ports::SessionResources, gap: &str| {
        let error = e
            .open_prepared_session(
                resources,
                Command {
                    command_id: id(),
                    target: Some(project.clone()),
                    expected_revision: Some(1),
                    payload: json!({"agent":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst")}),
                },
            )
            .unwrap_err();
        let context = &error.context.last().expect("preflight diagnostics").details;
        assert_eq!(context["gap"], gap, "{error:?}");
        assert!(
            context["action"].is_string()
                && context["owner"].is_string()
                && context["grants_authority"] == false
        );
        assert!(e.store.snapshot().unwrap().sessions.is_empty());
    };
    check(
        &runtime::ConfigurableResources::<false, true> {
            store: e.store.as_ref(),
        },
        "image",
    );
    check(
        &runtime::ConfigurableResources::<true, false> {
            store: e.store.as_ref(),
        },
        "credential",
    );
}
#[test]
fn discussion_before_feature_survives_restart_without_fabricating_runs() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let (pid, sid, turn) = initialize(&e);
    let s = e.store.snapshot().unwrap();
    assert_eq!(s.sessions[0].project_id.as_ref(), Some(&pid));
    assert_eq!(s.sessions[0].id, sid);
    assert_eq!(s.turns[0].id, turn);
    drop(e);
    let e = engine(dir.path());
    let restored = e.store.snapshot().unwrap();
    assert_eq!(
        serde_json::to_value(&restored.sessions).unwrap(),
        serde_json::to_value(&s.sessions).unwrap()
    );
    assert_eq!(restored.turns.len(), 1);
    assert_eq!(restored.conversation_events.len(), 1);
    let roles: Vec<_> = restored
        .definitions
        .iter()
        .filter(|d| d.agent_profile.is_some())
        .collect();
    assert_eq!(
        roles.len(),
        s.definitions
            .iter()
            .filter(|d| d.agent_profile.is_some())
            .count()
    );
    assert_eq!(
        restored
            .governance
            .iter()
            .filter(|record| record.r#type == "role")
            .count(),
        s.governance
            .iter()
            .filter(|record| record.r#type == "role")
            .count()
    );
    assert_eq!(
        roles
            .iter()
            .filter(|definition| definition.id.starts_with("builtin-agent-sol-high-"))
            .count(),
        s.definitions
            .iter()
            .filter(|d| d.agent_profile.is_some() && d.id.starts_with("builtin-agent-sol-high-"))
            .count()
    );
    assert_ne!(
        roles
            .iter()
            .find(|d| d.agent_profile.as_ref().unwrap().role == "software-development.role-reviewer")
            .unwrap()
            .id,
        roles
            .iter()
            .find(|d| d.agent_profile.as_ref().unwrap().role == "software-development.role-developer")
            .unwrap()
            .id
    );
}
#[test]
fn enforce_busy_cross_project_immutable_binding_and_append_only_messages() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    initialize(&e);
    assert!(
        e.store
            .seed_fixture_state(None, &mut |s| {
                s.sessions[0].runtime_binding.as_mut().unwrap().model = "changed".into();
                Ok(json!(null))
            })
            .is_err()
    );
    assert!(
        e.store
            .seed_fixture_state(None, &mut |s| {
                let mut t = s.turns[0].clone();
                t.id = id();
                t.client_message_id = "another-message".into();
                s.turns.push(t);
                Ok(json!(null))
            })
            .is_err()
    );
    assert!(
        e.store
            .seed_fixture_state(None, &mut |s| {
                s.turns[0].project_id = id();
                Ok(json!(null))
            })
            .is_err()
    );
    assert!(
        e.store
            .seed_fixture_state(None, &mut |s| {
                s.conversation_events[0].content = "rewritten".into();
                Ok(json!(null))
            })
            .is_err()
    );
    assert!(
        e.store
            .seed_fixture_state(None, &mut |s| {
                s.turns[0].status = TurnStatus::Completed;
                Ok(json!(null))
            })
            .is_err()
    );
    assert_eq!(
        e.store.snapshot().unwrap().turns[0].status,
        TurnStatus::Queued
    );
    e.store
        .seed_fixture_state(None, &mut |s| {
            s.turns[0].status = TurnStatus::NeedsReconciliation;
            Ok(json!(null))
        })
        .unwrap();
    assert!(
        e.store
            .seed_fixture_state(None, &mut |s| {
                let mut t = s.turns[0].clone();
                t.id = id();
                t.client_message_id = "resubmit".into();
                s.turns.push(t);
                Ok(json!(null))
            })
            .is_err()
    );
}
#[test]
fn completion_needs_external_session_consumption_and_writer_release_proof() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let (_, sid, _) = initialize(&e);
    e.store
        .seed_fixture_state(None, &mut |s| {
            s.sessions[0].external_session = Some("provider-session-1".into());
            s.turns[0].status = TurnStatus::Completed;
            s.turns[0].external_message = Some("provider-input-1".into());
            s.turns[0].external_turn = Some("provider-turn-1".into());
            s.turns[0].consumed = true;
            s.turns[0].started = Some(1);
            s.turns[0].finished = Some(2);
            s.executions.push(RuntimeExecution {
                permissions: None,
                kind: RuntimeExecutionKind::Harness,
                protocol_artifact: None,
                id: id(),
                session_id: sid.clone(),

                operation_id: id(),
                container_id: Some("fixture-container".into()),
                image_digest: "a".repeat(64),
                status: Status::Running,
                writer_revoked: false,
                started: Some(1),
                finished: None,
            });
            Ok(json!(null))
        })
        .unwrap();
    assert!(
        e.store
            .seed_fixture_state(None, &mut |s| {
                s.sessions[0].external_session = Some("different-provider-session".into());
                Ok(json!(null))
            })
            .is_err()
    );
    assert!(
        e.store
            .seed_fixture_state(None, &mut |s| {
                s.turns[0].status = TurnStatus::Queued;
                Ok(json!(null))
            })
            .is_err()
    );
    assert!(
        e.store
            .seed_fixture_state(None, &mut |s| {
                s.executions[0].status = Status::Released;
                Ok(json!(null))
            })
            .is_err()
    );
    e.store
        .seed_fixture_state(None, &mut |s| {
            s.executions[0].status = Status::Released;
            s.executions[0].writer_revoked = true;
            s.executions[0].finished = Some(3);
            Ok(json!(null))
        })
        .unwrap();
}

#[test]
fn project_requirement_and_snapshot_have_real_owner_then_feature_pins_the_revision() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let call = |method: &str, target: Option<&str>, revision: Option<u64>, payload| {
        e.execute(
            method,
            Command {
                command_id: id(),
                target: target.map(str::to_owned),
                expected_revision: revision,
                payload,
            },
        )
    };
    let project = call(
        "project.create",
        None,
        None,
        json!({"title":"Requirement before Feature"}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let requirement=call("document.revise",Some(&project),Some(1),json!({"kind":"requirement","title":"Export","body":"Export rows","acceptance":[{"key":"EMPTY","description":"Empty input keeps the header"}]})).unwrap()["id"].as_str().unwrap().to_string();
    let snapshot = call(
        "snapshot.save",
        Some(&project),
        Some(2),
        json!({"documents":[requirement]}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    runtime::configure_project(&e, &project);
    let state = e.store.snapshot().unwrap();
    let document = state
        .documents
        .iter()
        .find(|d| d.id == requirement)
        .unwrap();
    assert_eq!(document.project_id.as_ref(), Some(&project));
    let saved = state.snapshots.iter().find(|s| s.id == snapshot).unwrap();
    assert_eq!(saved.project_id.as_ref(), Some(&project));
    assert!(
        state
            .artifacts
            .iter()
            .all(|a| a.project_id.as_ref() == Some(&project))
    );
    let _newer=call("document.revise",Some(&project),Some(state.projects.iter().find(|p| p.id == project).unwrap().revision),json!({"kind":"requirement","title":"Export v2","body":"Export with errors","supersedes":requirement})).unwrap()["id"].as_str().unwrap().to_string();
    let other_directory = tempfile::tempdir().unwrap();
    let other_engine = engine(other_directory.path());
    let other = other_engine
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"Other project"}),
            },
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        call(
            "snapshot.save",
            Some(&other),
            Some(1),
            json!({"documents":[requirement]})
        )
        .is_err()
    );
    drop(e);
    let reopened = engine(dir.path());
    let s = reopened.store.snapshot().unwrap();
    assert_eq!(
        s.documents
            .iter()
            .filter(|d| d.project_id.as_ref() == Some(&project))
            .count(),
        2
    );
}

#[test]
fn conversation_commands_are_idempotent_and_switching_creates_a_snapshot_successor() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let (pid, sid, first_turn) = initialize(&e);
    let call = |method: &str, target: &str, revision: u64, payload| {
        e.execute(
            method,
            Command {
                command_id: id(),
                target: Some(target.into()),
                expected_revision: Some(revision),
                payload,
            },
        )
    };
    call("conversation.cancel", &first_turn, 1, json!({})).unwrap();
    let first = e.store.snapshot().unwrap().sessions[0].clone();
    let binding = first.runtime_binding.clone().unwrap();
    let original = Command {
        command_id: id(),
        target: Some(pid.clone()),
        expected_revision: Some(1),
        payload: json!({"agent":first.agent}),
    };
    let reused = e
        .open_prepared_session(
            &runtime::ResourceFixture {
                store: e.store.as_ref(),
            },
            original.clone(),
        )
        .unwrap();
    assert_eq!(reused["id"], sid);
    assert_eq!(reused["reused"], true);
    assert_eq!(
        e.open_prepared_session(
            &runtime::ResourceFixture {
                store: e.store.as_ref()
            },
            original.clone()
        )
        .unwrap(),
        reused
    );
    let mut forged = original;
    forged.command_id = id();
    forged.payload["binding"] = json!(binding);
    assert!(
        e.open_prepared_session(
            &runtime::ResourceFixture {
                store: e.store.as_ref()
            },
            forged
        )
        .is_err()
    );
    let payload = json!({"input":"Discuss acceptance criteria","client_message_id":"frontend-message","experience_refs":[{"source_project_id":pid,"snapshot_id":"historical-snapshot"}]});
    let submitted = call("conversation.send", &sid, first.revision, payload.clone()).unwrap();
    let replay = call("conversation.send", &sid, first.revision, payload.clone()).unwrap();
    assert_eq!(submitted["id"], replay["id"]);
    let state = e.store.snapshot().unwrap();
    let context = state
        .governance
        .iter()
        .find(|r| r.r#type == "conversation_context" && r.definition_id == submitted["id"])
        .unwrap();
    assert_eq!(context.data["experience_refs"], payload["experience_refs"]);
    let mut changed_references = payload;
    changed_references["experience_refs"] = json!([]);
    assert!(
        call(
            "conversation.send",
            &sid,
            first.revision,
            changed_references
        )
        .is_err()
    );
    assert!(
        call(
            "conversation.send",
            &sid,
            2,
            json!({"input":"changed","client_message_id":"frontend-message"})
        )
        .is_err()
    );
    call(
        "conversation.cancel",
        submitted["id"].as_str().unwrap(),
        1,
        json!({}),
    )
    .unwrap();
    let next = e
        .open_prepared_session(
            &runtime::ResourceFixture {
                store: e.store.as_ref(),
            },
            Command {
                command_id: id(),
                target: Some(pid.clone()),
                expected_revision: Some(1),
                payload: json!({"agent":first.agent,"force_new":true}),
            },
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let state = e.store.snapshot().unwrap();
    let successor = state.sessions.iter().find(|s| s.id == next).unwrap();
    assert_eq!(successor.predecessor.as_ref(), Some(&sid));
    assert!(successor.snapshot_id.is_some());
    let source = state
        .snapshots
        .iter()
        .find(|s| Some(&s.id) == successor.snapshot_id.as_ref())
        .unwrap();
    assert!(source.content.contains("Discuss acceptance criteria"));
    assert_eq!(source.capture.sessions, vec![sid.clone()]);
    assert_eq!(source.runtime_bindings, vec![binding.clone()]);
    let back = e
        .open_prepared_session(
            &runtime::ResourceFixture {
                store: e.store.as_ref(),
            },
            Command {
                command_id: id(),
                target: Some(pid.clone()),
                expected_revision: Some(1),
                payload: json!({"agent":first.agent,"force_new":true}),
            },
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(back, sid);
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .sessions
            .iter()
            .find(|s| s.id == back)
            .unwrap()
            .predecessor
            .as_ref(),
        Some(&next)
    );
    let artifacts: Vec<_> = e
        .store
        .snapshot()
        .unwrap()
        .artifacts
        .into_iter()
        .filter(|artifact| artifact.relative_path.contains("/snapshots/"))
        .collect();
    assert!(!artifacts.is_empty());
    for artifact in artifacts {
        let snapshot = serde_json::from_slice(&e.artifacts.read(&artifact).unwrap()).unwrap();
        schemas::SCHEMAS.assert_valid("manifest.schema.json", &snapshot);
        assert_eq!(artifact.origin, Origin::External);
    }
}

#[test]
fn discussion_continuation_uses_the_selected_boundary_and_deletion_preserves_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let (project, original, first) = initialize(&e);
    complete_fixture(&e, &original, &first);
    let before_second = e.store.snapshot().unwrap().sessions[0].revision;
    let second = e
        .execute(
            "conversation.send",
            Command {
                command_id: id(),
                target: Some(original.clone()),
                expected_revision: Some(before_second),
                payload: json!({"client_message_id":id(),"input":"marker after the first turn"}),
            },
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let active = e.store.snapshot().unwrap();
    let denied = e.execute(
        "session.delete",
        Command {
            command_id: id(),
            target: Some(original.clone()),
            expected_revision: Some(active.sessions[0].revision),
            payload: json!({}),
        },
    );
    assert!(denied.is_err());
    e.execute(
        "conversation.cancel",
        Command {
            command_id: id(),
            target: Some(second.clone()),
            expected_revision: Some(
                active
                    .turns
                    .iter()
                    .find(|row| row.id == second)
                    .unwrap()
                    .revision,
            ),
            payload: json!({}),
        },
    )
    .unwrap();
    e.store
        .seed_fixture_state(None, &mut |state| {
            state.sessions[0].lifecycle = Some(SessionLifecycle::RequiresSuccessor);
            Ok(Value::Null)
        })
        .unwrap();
    let original_detail = e
        .query("query.session", &json!({"id":original}), 1)
        .unwrap();
    let session = &original_detail["session"];
    let agent = &original_detail["agent_instance_id"];
    let turns = original_detail["turns"].as_array().unwrap();
    let first_revision = turns.iter().find(|row| row["id"] == first).unwrap()["revision"].clone();
    let second_revision = turns.iter().find(|row| row["id"] == second).unwrap()["revision"].clone();
    let open = |source: Value, revision| {
        e.open_prepared_session(
            &runtime::ResourceFixture {
                store: e.store.as_ref(),
            },
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: revision,
                payload: json!({"agent_instance_id":agent,"continue_from":source}),
            },
        )
    };
    let selected = json!({"session_id":original,"turn_id":first,"turn_revision":first_revision});
    assert_eq!(
        open(selected.clone(), Some(0)).unwrap_err().code,
        "revision_conflict"
    );
    let from_first = open(selected, session["revision"].as_u64()).unwrap();
    let from_cancelled = open(
        json!({"session_id":original,"turn_id":second,"turn_revision":second_revision}),
        session["revision"].as_u64(),
    )
    .unwrap();
    let state = e.store.snapshot().unwrap();
    let inherited = |opened: &Value| {
        let next = state
            .sessions
            .iter()
            .find(|row| row.id == opened["id"])
            .unwrap();
        assert_eq!(next.predecessor.as_deref(), Some(original.as_str()));
        assert!(next.external_session.is_none());
        let snap = state
            .snapshots
            .iter()
            .find(|snap| Some(&snap.id) == next.snapshot_id.as_ref())
            .unwrap();
        serde_json::from_str::<Value>(&snap.content).unwrap()
    };
    let first_context = inherited(&from_first);
    assert_eq!(first_context["source_turn"], first);
    assert!(first_context.to_string().contains("Discuss a requirement"));
    assert!(
        !first_context
            .to_string()
            .contains("marker after the first turn")
    );
    let cancelled_context = inherited(&from_cancelled);
    assert_eq!(cancelled_context["source_turn"], second);
    assert!(
        cancelled_context
            .to_string()
            .contains("marker after the first turn")
    );

    let delete = Command {
        command_id: id(),
        target: Some(original.clone()),
        expected_revision: session["revision"].as_u64(),
        payload: json!({"turn_id":second,"turn_revision":second_revision}),
    };
    let removed = e
        .execute("conversation.delete_turn", delete.clone())
        .unwrap();
    assert_eq!(
        e.execute("conversation.delete_turn", delete).unwrap(),
        removed
    );
    let detail = e
        .query("query.session", &json!({"id":original}), 1)
        .unwrap();
    assert_eq!(detail["total_turns"], 1);
    assert!(
        detail["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["turn_id"] != second)
    );
    let retained = e
        .query(
            "query.session",
            &json!({"id":original,"diagnostic_turn_id":second}),
            1,
        )
        .unwrap();
    assert_eq!(retained["turn"]["status"], "cancelled");
    let later = open(json!({"session_id":original}), removed["revision"].as_u64()).unwrap();
    let current = e.store.snapshot().unwrap();
    let next = current
        .sessions
        .iter()
        .find(|row| row.id == later["id"])
        .unwrap();
    let snap = current
        .snapshots
        .iter()
        .find(|snap| Some(&snap.id) == next.snapshot_id.as_ref())
        .unwrap();
    assert!(!snap.content.contains("marker after the first turn"));
    let input = e
        .execute(
            "conversation.send",
            Command {
                command_id: id(),
                target: Some(next.id.clone()),
                expected_revision: Some(next.revision),
                payload: json!({"client_message_id":id(),"input":"continue working"}),
            },
        )
        .unwrap();
    let dispatched = e
        .store
        .conversation_start_source(input["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(dispatched.snapshot.as_ref().unwrap().id, snap.id);
    assert!(
        dispatched
            .snapshot
            .as_ref()
            .unwrap()
            .content
            .contains("Discuss a requirement")
    );
    assert!(dispatched.authority.workflow.is_none());
    assert!(dispatched.authority.controller.is_none());
    e.execute(
        "session.delete",
        Command {
            command_id: id(),
            target: Some(original.clone()),
            expected_revision: removed["revision"].as_u64(),
            payload: json!({}),
        },
    )
    .unwrap();
    assert_eq!(
        e.query("query.session", &json!({"id":original}), 1)
            .unwrap_err()
            .code,
        "not_found"
    );
    assert!(
        e.query(
            "query.sessions",
            &json!({"owner_id":project,"workflow_session_id":original}),
            1
        )
        .unwrap()["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["id"] != original)
    );
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .turns
            .iter()
            .any(|row| row.id == second)
    );
}

fn complete_fixture(e: &Engine, sid: &str, tid: &str) {
    e.store
        .seed_fixture_state(None, &mut |s| {
            s.sessions
                .iter_mut()
                .find(|v| v.id == sid)
                .unwrap()
                .external_session = Some(format!("native-{sid}"));
            let t = s.turns.iter_mut().find(|t| t.id == tid).unwrap();
            t.status = TurnStatus::Completed;
            t.consumed = true;
            t.finished = Some(2);
            Ok(json!({"ok":true}))
        })
        .unwrap();
}

#[test]
fn discussion_pages_use_start_time_and_keep_the_linked_turn_available() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let (project, session, first_turn) = initialize(&e);
    let (newer_session, newer_turn) = runtime::queue_conversation(&e, &project);
    let (unfinished_session, _) = runtime::queue_conversation(&e, &project);
    let second_turn = id();
    let active_turn = id();
    e.store
        .seed_fixture_state(None, &mut |state| {
            state
                .sessions
                .iter_mut()
                .find(|row| row.id == session)
                .unwrap()
                .external_session = Some(format!("native-{session}"));
            let newer = state
                .turns
                .iter_mut()
                .find(|turn| turn.id == newer_turn)
                .unwrap();
            newer.status = TurnStatus::Failed;
            newer.started = Some(1001);
            newer.finished = Some(1234);
            let first = state
                .turns
                .iter_mut()
                .find(|turn| turn.id == first_turn)
                .unwrap();
            first.status = TurnStatus::Completed;
            first.consumed = true;
            first.started = Some(1000);
            first.finished = Some(1237);
            let mut second = first.clone();
            second.id = second_turn.clone();
            second.client_message_id = id();
            second.started = Some(1002);
            second.finished = Some(1236);
            let mut active = second.clone();
            active.id = active_turn.clone();
            active.client_message_id = id();
            active.status = TurnStatus::Running;
            active.started = Some(1238);
            active.finished = None;
            state.turns.extend([second, active]);
            Ok(Value::Null)
        })
        .unwrap();

    for (offset, (id, started, finished)) in [
        (&newer_session, json!(1001), json!(1234)),
        (&session, json!(1000), json!(1237)),
        (&unfinished_session, Value::Null, Value::Null),
    ]
    .into_iter()
    .enumerate()
    {
        let page = e
            .query(
                "query.sessions",
                &json!({"owner_id":project,"limit":1,"offset":offset}),
                1,
            )
            .unwrap();
        assert_eq!(page["sessions"][0]["id"], *id);
        assert_eq!(page["sessions"][0]["finished"], finished);
        assert_eq!(page["sessions"][0]["started"], started);
    }

    let first = e
        .query("query.session", &json!({"id":session,"limit":1}), 1)
        .unwrap();
    assert_eq!(first["turns"][0]["id"], active_turn);
    assert_eq!(first["active_turn"]["id"], active_turn);
    let anchored = e
        .query(
            "query.session",
            &json!({"id":session,"anchor_turn_id":first_turn,"limit":2}),
            1,
        )
        .unwrap();
    assert_eq!(anchored["turns"][0]["id"], active_turn);
    assert_eq!(anchored["turns"][1]["id"], first_turn);
    let second = e
        .query(
            "query.session",
            &json!({"id":session,"limit":1,"offset":1}),
            1,
        )
        .unwrap();
    assert_eq!(second["turns"][0]["id"], second_turn);
}

#[test]
fn generic_proposal_adopts_typed_material_with_sources_without_creating_business_objects() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let (project, session, turn) = initialize(&e);
    complete_fixture(&e, &session, &turn);
    let material = e
        .execute(
            "document.revise",
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(1),
                payload: json!({"kind":"source","title":"原始材料","body":"已记录输入"}),
            },
        )
        .unwrap();
    let draft=e.execute("proposal.create",Command{command_id:id(),target:None,expected_revision:None,payload:json!({"turn_id":turn,"content":{"delivery_ref":"fixture-delivery-object:1","title":"任意业务结果","value":{"risks":["scope"]},"input_refs":[material["id"]]}})}).unwrap();
    let adopted = e
        .execute(
            "proposal.adopt",
            Command {
                command_id: id(),
                target: Some(draft["id"].as_str().unwrap().into()),
                expected_revision: Some(1),
                payload: json!({}),
            },
        )
        .unwrap();
    let state = e.store.snapshot().unwrap();
    let document = state
        .documents
        .iter()
        .find(|d| Some(d.id.as_str()) == adopted["objects"][0].as_str())
        .unwrap();
    assert_eq!(
        document.input_refs,
        vec![material["id"].as_str().unwrap().to_string()]
    );
    assert_eq!(document.kind, "fixture-delivery-object:1");
    assert!(document.body.contains("risks"));
    assert!(
        e.execute(
            "proposal.adopt",
            Command {
                command_id: id(),
                target: Some(draft["id"].as_str().unwrap().into()),
                expected_revision: Some(1),
                payload: json!({})
            }
        )
        .is_err()
    );
}
struct ConversationFixture {
    store: Arc<SqliteStore>,
    dispatched: std::sync::atomic::AtomicUsize,
    stop_allowed: std::sync::atomic::AtomicBool,
    emit_terminal: std::sync::atomic::AtomicBool,
    log_allowed: std::sync::atomic::AtomicBool,
    cleaned: std::sync::atomic::AtomicUsize,
}
impl ports::Harness for ConversationFixture {
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        assert!(
            self.store
                .snapshot()?
                .executions
                .iter()
                .any(|e| e.operation_id == r.execution.operation_id)
        );
        Ok(ports::SessionReceipt {
            external_session: format!("fixture-native-{}", r.session.id),
            container_id: "fixture-container".into(),
            image_digest: r.execution.image_digest.clone(),
            operation_id: r.execution.operation_id.clone(),
        })
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        assert_eq!(
            self.store
                .snapshot()?
                .turns
                .iter()
                .find(|t| t.id == r.turn.id)
                .unwrap()
                .status,
            TurnStatus::Dispatching
        );
        self.dispatched
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
    fn poll_session(&self, s: &Session) -> Result<Vec<ports::ConversationObservation>> {
        if !self.emit_terminal.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(vec![]);
        }
        let tid = self
            .store
            .snapshot()?
            .turns
            .iter()
            .find(|t| t.session_id == s.id && t.status.active())
            .unwrap()
            .id
            .clone();
        Ok(vec![
            ports::ConversationObservation::Admitted {
                turn: tid.clone(),
                message: None,
                external_turn: Some("fixture-turn".into()),
            },
            ports::ConversationObservation::Consumed {
                turn: tid.clone(),
                message: None,
            },
            ports::ConversationObservation::Terminal {
                turn: tid,
                outcome: ports::ProviderTerminal::Completed,
                reason: "fixture terminal".into(),
                quiescent: true,
            },
        ])
    }
    fn stop_session(&self, _: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        require(
            self.stop_allowed.load(std::sync::atomic::Ordering::SeqCst),
            "fixture stop unavailable",
        )?;
        Ok(ports::WorkerStop {
            operation_id: e.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: true,
        })
    }
    fn inspect_worker_stop(
        &self,
        session: &Session,
        execution: &RuntimeExecution,
    ) -> Result<Option<ports::WorkerStop>> {
        if self.stop_allowed.load(std::sync::atomic::Ordering::SeqCst) {
            Ok(Some(ports::WorkerStop {
                operation_id: execution.operation_id.clone(),
                writer_revoked: true,
                mode: format!("fixture-readonly:{}", session.id),
                requires_successor: true,
            }))
        } else {
            Ok(None)
        }
    }
    fn session_log(&self, _: &RuntimeExecution) -> Result<Option<String>> {
        require(
            self.log_allowed.load(std::sync::atomic::Ordering::SeqCst),
            "fixture log temporarily unavailable",
        )?;
        Ok(Some("sanitized fixture frames".into()))
    }
    fn cleanup_worker(&self, _: &Session, e: &RuntimeExecution) -> Result<()> {
        let s = self.store.snapshot()?;
        let row = s.executions.iter().find(|v| v.id == e.id).unwrap();
        self.cleaned
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert!(row.writer_revoked && row.protocol_artifact.is_some());
        assert!(
            s.artifacts
                .iter()
                .any(|a| Some(&a.id) == row.protocol_artifact.as_ref())
        );
        Ok(())
    }
}
#[test]
fn coordinator_never_resends_unknown_input_or_finishes_without_stop_and_export() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(SqliteStore::open_fixture(dir.path()).unwrap());
    let fixture = Arc::new(ConversationFixture {
        store: store.clone(),
        dispatched: 0.into(),
        stop_allowed: false.into(),
        emit_terminal: true.into(),
        log_allowed: true.into(),
        cleaned: 0.into(),
    });
    let mut adapters = runtime::adapters();
    adapters.harness = fixture.clone();
    let e = Engine::new(
        store.clone(),
        Arc::new(FileArtifacts::new(dir.path().into())),
        adapters,
    );
    e.bootstrap().unwrap();
    runtime::bind_default_permissions(&e);
    assert!(!store.has_pending_work().unwrap());
    let (_, sid, tid) = initialize(&e);
    assert!(
        store.has_pending_work().unwrap(),
        "queued input must keep background scheduling eligible"
    );
    store
        .seed_fixture_state(None, &mut |s| {
            s.sessions
                .iter_mut()
                .find(|v| v.id == sid)
                .unwrap()
                .runtime_binding
                .as_mut()
                .unwrap()
                .installation
                .artifact = RuntimeArtifact::DockerImage {
                image_id: format!("sha256:{}", "c".repeat(64)),
            };
            Ok(json!({"ok":true}))
        })
        .unwrap_err();
    // Bind a valid new Session through the public resolved command rather than changing its frozen metadata.
    let state = store.snapshot().unwrap();
    let pid = state.projects[0].id.clone();
    e.execute(
        "conversation.cancel",
        Command {
            command_id: id(),
            target: Some(tid),
            expected_revision: Some(1),
            payload: json!({}),
        },
    )
    .unwrap();
    let opened = e
        .open_prepared_session(
            &runtime::ResourceFixture {
                store: e.store.as_ref(),
            },
            Command {
                command_id: id(),
                target: Some(pid),
                expected_revision: Some(1),
                payload: json!({"agent":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst"),"force_new":true}),
            },
        )
        .unwrap();
    let sid = opened["id"].as_str().unwrap();
    let sent = e
        .execute(
            "conversation.send",
            Command {
                command_id: id(),
                target: Some(sid.into()),
                expected_revision: Some(1),
                payload: json!({"client_message_id":"single-input","input":"fixture input"}),
            },
        )
        .unwrap();
    let tid = sent["id"].as_str().unwrap();
    e.tick_conversations(2).unwrap();
    e.tick_conversations(2).unwrap();
    assert_eq!(
        fixture.dispatched.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    let state = store.snapshot().unwrap();
    assert_eq!(
        state.turns.iter().find(|t| t.id == tid).unwrap().status,
        TurnStatus::NeedsReconciliation
    );
    assert!(!state.executions[0].writer_revoked);
    assert!(
        store.has_pending_work().unwrap(),
        "unknown writer must remain recoverable even with no running Run"
    );
    fixture
        .stop_allowed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    e.bootstrap().unwrap();
    runtime::bind_default_permissions(&e);
    e.tick_conversations(2).unwrap();
    assert_eq!(
        fixture.dispatched.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    let state = store.snapshot().unwrap();
    let turn = state.turns.iter().find(|t| t.id == tid).unwrap();
    e.execute(
        "conversation.cancel",
        Command {
            command_id: id(),
            target: Some(tid.into()),
            expected_revision: Some(turn.revision),
            payload: json!({}),
        },
    )
    .unwrap();
    e.tick_conversations(2).unwrap();
    let state = store.snapshot().unwrap();
    assert_eq!(
        state.turns.iter().find(|t| t.id == tid).unwrap().status,
        TurnStatus::Cancelled
    );
    assert!(state.executions[0].writer_revoked);
    assert!(state.executions[0].protocol_artifact.is_some());
    assert!(
        !store.has_pending_work().unwrap(),
        "stopped and sealed idle histories do not need continuous full-state loading"
    );
}

#[test]
fn failed_log_export_retains_the_stopped_worker_and_recovers_without_resending_input() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(SqliteStore::open_fixture(dir.path()).unwrap());
    let fixture = Arc::new(ConversationFixture {
        store: store.clone(),
        dispatched: 0.into(),
        stop_allowed: true.into(),
        emit_terminal: true.into(),
        log_allowed: false.into(),
        cleaned: 0.into(),
    });
    let mut adapters = runtime::adapters();
    adapters.harness = fixture.clone();
    let e = Engine::new(
        store.clone(),
        Arc::new(FileArtifacts::new(dir.path().into())),
        adapters,
    );
    e.bootstrap().unwrap();
    runtime::bind_default_permissions(&e);
    let (_, _, tid) = initialize(&e);
    for _ in 0..4 {
        let _ = e.tick_conversations(2);
    }
    assert_eq!(fixture.dispatched.load(SeqCst), 1);
    assert_eq!(fixture.cleaned.load(SeqCst), 0);
    let before = store.snapshot().unwrap();
    let worker = before
        .executions
        .iter()
        .find(|w| w.kind == RuntimeExecutionKind::Harness)
        .unwrap();
    assert!(worker.writer_revoked && worker.protocol_artifact.is_none());
    assert!(store.has_pending_work().unwrap());
    let raw = dir.path().join(format!(
        "execution/sessions/{}/coordinator/{}.jsonl",
        worker.session_id, worker.operation_id
    ));
    std::fs::create_dir_all(raw.parent().unwrap()).unwrap();
    std::fs::write(&raw, "sanitized fixture frames").unwrap();
    fixture.log_allowed.store(true, SeqCst);
    for _ in 0..8 {
        e.tick_conversations(2).unwrap();
    }
    let after = store.snapshot().unwrap();
    assert!(
        after
            .executions
            .iter()
            .find(|w| w.id == worker.id)
            .unwrap()
            .protocol_artifact
            .is_some()
    );
    assert_eq!(fixture.dispatched.load(SeqCst), 1);
    assert_eq!(fixture.cleaned.load(SeqCst), 1);
    let protocol = after.executions.iter().find(|w| w.id == worker.id).unwrap();
    let sealed = after
        .artifacts
        .iter()
        .find(|artifact| Some(&artifact.id) == protocol.protocol_artifact.as_ref())
        .unwrap();
    assert!(!raw.exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join(&sealed.relative_path)).unwrap(),
        "sanitized fixture frames"
    );
    assert!(
        after
            .turns
            .iter()
            .any(|t| t.id == tid && t.status == TurnStatus::Completed)
    );
    assert!(
        after
            .governance
            .iter()
            .any(|r| r.r#type == "worker_stop_observation"
                && r.data["value"]["log_error"].is_object())
    );
}

#[test]
fn global_agent_discussion_has_no_project_and_persists_identity_messages_and_snapshots() {
    global_discussion_with(
        crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst"),
        "Completed cross-project work",
        false,
    );
}

const ANALYST: &str = "builtin-devdesk-agent-domain-analyst:1";
const RULES: &str = r#"Completed cross-project work
```devdesk-rules
{"goal":"发布文稿","questions":[],"rules":[{"id":"review","object":"draft","role":"editor","from":"draft","to":"accepted","needs":[],"permission":"write","decision_by":"主编","delivery":"report","accept":"有署名","reject":"没有署名","exception":"退回","positive":"署名 A","negative":"未署名","source":"cross-project planning question"}]}
```"#;

#[test]
fn v18_v19_analyst_freezes_only_the_current_reply_with_authenticated_confirmation() {
    global_discussion_with(ANALYST, RULES, false);
}

#[test]
fn v19_compares_visible_confirmation_and_unsigned_draft_across_pages_and_withdrawal() {
    global_discussion_with(ANALYST, RULES, true);
}

fn global_discussion_with(agent: &str, response: &'static str, compare: bool) {
    let analyst = agent == ANALYST;
    let dir = tempfile::tempdir().unwrap();
    struct CompletionHarness(std::sync::Mutex<Option<Id>>, Arc<std::sync::Mutex<String>>);
    impl ports::Harness for CompletionHarness {
        fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
            Ok(ports::SessionReceipt {
                external_session: format!("global-fixture-{}", r.session.id),
                container_id: "offline".into(),
                image_digest: r.execution.image_digest.clone(),
                operation_id: r.execution.operation_id.clone(),
            })
        }
        fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
            *self.0.lock().unwrap() = Some(r.turn.id.clone());
            Ok(())
        }
        fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
            let Some(turn) = self.0.lock().unwrap().take() else {
                return Ok(vec![]);
            };
            Ok(vec![
                ports::ConversationObservation::Admitted {
                    turn: turn.clone(),
                    message: None,
                    external_turn: Some(turn.clone()),
                },
                ports::ConversationObservation::Consumed {
                    turn: turn.clone(),
                    message: None,
                },
                ports::ConversationObservation::Message {
                    turn: turn.clone(),
                    key: format!("answer-{turn}"),
                    content: self.1.lock().unwrap().clone(),
                    kind: ConversationEventKind::Assistant,
                    mode: MessageMode::Full,
                    item: format!("answer-{turn}"),
                },
                ports::ConversationObservation::Terminal {
                    turn,
                    outcome: ports::ProviderTerminal::Completed,
                    reason: "completed".into(),
                    quiescent: true,
                },
            ])
        }
        fn stop_session(&self, _: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
            Ok(ports::WorkerStop {
                operation_id: e.operation_id.clone(),
                writer_revoked: true,
                requires_successor: false,
                mode: "offline-fixture".into(),
            })
        }
    }
    let mut adapters = runtime::adapters();
    let reply = Arc::new(std::sync::Mutex::new(response.to_string()));
    adapters.harness = Arc::new(CompletionHarness(
        std::sync::Mutex::new(None),
        reply.clone(),
    ));
    let e = Engine::new(
        Arc::new(SqliteStore::open(dir.path()).unwrap()),
        Arc::new(FileArtifacts::new(dir.path().into())),
        adapters,
    );
    e.bootstrap().unwrap();
    runtime::bind_default_permissions(&e);
    if analyst {
        runtime::retired_configuration::legacy_analysis(&e);
    }
    let instance = e.execute("agent.instance.create",Command{command_id:id(),target:None,expected_revision:None,payload:json!({"name":"Global analyst","scope":"global","agent_revision_id":agent})}).unwrap()["id"].as_str().unwrap().to_owned();
    let opened = e
        .open_prepared_session(
            &runtime::ResourceFixture {
                store: e.store.as_ref(),
            },
            Command {
                command_id: id(),
                target: Some("global".into()),
                expected_revision: None,
                payload: json!({"agent":agent,"agent_instance_id":instance}),
            },
        )
        .unwrap();
    let sid = opened["id"].as_str().unwrap();
    let c = Command {
        command_id: id(),
        target: Some(sid.into()),
        expected_revision: Some(1),
        payload: json!({"client_message_id":id(),"input":"Remember this cross-project planning question"}),
    };
    if agent == ANALYST {
        let absent = InvocationContext::human(None);
        let frame = InvocationContext::domain_frame(None, "test-package".into());
        for context in [&absent, &frame] {
            let initial = e.store.snapshot().unwrap();
            let session = initial.sessions.iter().find(|s| s.id == sid).unwrap();
            let binding = session.runtime_binding.clone().unwrap();
            let denied = e
                .send_with_permission_binding_at(
                    c.clone(),
                    binding,
                    e.store.catalog_revision().unwrap(),
                    context,
                )
                .unwrap_err();
            assert_eq!(denied.code, "permission_denied");
            let denied = e
                .execute_in_context("conversation.send", c.clone(), context)
                .unwrap_err();
            assert_eq!(denied.code, "permission_denied");
        }
    }
    let sent = e.execute("conversation.send", c.clone()).unwrap();
    assert_eq!(e.execute("conversation.send", c).unwrap(), sent);
    e.tick_conversations(0).unwrap();
    let state = e.store.snapshot().unwrap();
    assert!(state.projects.is_empty());
    assert_eq!(state.sessions[0].scope, Some(SessionScope::Global));
    assert!(!state.snapshots.is_empty());
    assert!(state.governance.iter().any(|r| r.r#type == "experience"
        && r.scope == Scope::global()
        && r.data["agent_instance_id"] == instance));
    e.tick_conversations(1).unwrap();
    e.tick_conversations(1).unwrap();
    e.tick_conversations(0).unwrap();
    let completed = e.store.snapshot().unwrap();
    assert!(
        completed
            .snapshots
            .iter()
            .any(|snap| snap.kind == "conversation_completed"
                && snap.content.contains("Completed cross-project work"))
    );
    let preview = e.query("query.discussion_rules", &json!({"id":sid}), 1);
    if !analyst {
        assert!(preview.is_err());
    } else {
        let view = preview.unwrap();
        assert_eq!(view["basis"]["rules"]["issues"], json!([]));
        assert_eq!(view["basis"]["rules"]["order"], json!(["review"]));
        assert!(view["confirmation"].is_null());
        let signer = InvocationContext::operator(None, "reviewer-1".into(), "local");
        let command = Command {
            command_id: id(),
            target: Some(sid.into()),
            expected_revision: view["revision"].as_u64(),
            payload: json!({"digest":view["digest"]}),
        };
        let check = |c: Command, ctx: &InvocationContext| {
            e.execute_in_context("conversation.confirm_rules", c, ctx)
        };
        assert!(
            check(
                command.clone(),
                &InvocationContext::operator(Some("foreign".into()), "reviewer-1".into(), "local")
            )
            .is_err()
        );
        let mut wrong = command.clone();
        wrong.payload["digest"] = json!("wrong");
        assert!(check(wrong, &signer).is_err());
        let saved = check(command.clone(), &signer).unwrap();
        assert_eq!(check(command.clone(), &signer).unwrap(), saved);
        assert!(
            check(
                command,
                &InvocationContext::operator(None, "reviewer-2".into(), "local")
            )
            .is_err()
        );
        if compare {
            compare_rule_versions(&e, sid, &reply, &saved);
            return;
        }
    }
    drop(e);
    let e = Engine::new(
        Arc::new(SqliteStore::open(dir.path()).unwrap()),
        Arc::new(FileArtifacts::new(dir.path().into())),
        runtime::adapters(),
    );
    e.bootstrap().unwrap();
    let detail = e.query("query.session", &json!({"id":sid}), 1).unwrap();
    if analyst {
        let saved = e
            .query("query.discussion_rules", &json!({"id":sid}), 1)
            .unwrap();
        assert_eq!(saved["confirmation"]["subject_id"], "reviewer-1");
        e.execute(
            "conversation.send",
            Command {
                command_id: id(),
                target: Some(sid.into()),
                expected_revision: detail["session"]["revision"].as_u64(),
                payload: json!({"client_message_id":id(),"input":"Change one hard rule"}),
            },
        )
        .unwrap();
        assert!(
            e.query("query.discussion_rules", &json!({"id":sid}), 1)
                .is_err()
        );
    }
    assert!(
        detail["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["content"] == "Remember this cross-project planning question")
    );
    assert_eq!(detail["agent_instance_id"], instance);
    let owned = e
        .query(
            "query.sessions",
            &json!({"owner_id":"global","agent_instance_id":instance}),
            1,
        )
        .unwrap();
    assert_eq!(owned["total"], 1);
    assert_eq!(owned["sessions"][0]["agent_instance_id"], instance);
    assert_eq!(
        e.query(
            "query.sessions",
            &json!({"owner_id":"global","agent_instance_id":id()}),
            1
        )
        .unwrap()["total"],
        0
    );
    assert_eq!(detail["session"]["scope"], "global");
    assert!(e.store.snapshot().unwrap().projects.is_empty());
}

fn compare_rule_versions(e: &Engine, sid: &str, reply: &std::sync::Mutex<String>, saved: &Value) {
    // Put the confirmed version beyond the session's 100-turn window.
    e.store
        .seed_fixture_state(None, &mut |state| {
            let mut gap = state.turns[0].clone();
            gap.status = TurnStatus::Cancelled;
            gap.external_turn = None;
            gap.started = gap.started.map(|v| v + 1);
            for _ in 0..101 {
                gap.id = id();
                gap.client_message_id = id();
                state.turns.push(gap.clone());
            }
            Ok(Value::Null)
        })
        .unwrap();
    let read = || e.query("query.discussion_rules", &json!({"id":sid}), 1);
    let round = |input: &str, answer: String| {
        *reply.lock().unwrap() = answer;
        let session = e
            .query("query.session", &json!({"id":sid,"limit":1}), 1)
            .unwrap();
        e.execute(
            "conversation.send",
            Command {
                command_id: id(),
                target: Some(sid.into()),
                expected_revision: session["session"]["revision"].as_u64(),
                payload: json!({"client_message_id":id(),"input":input}),
            },
        )
        .unwrap();
        for _ in 0..4 {
            e.tick_conversations(1).unwrap();
        }
        read()
    };
    assert!(round("clarify", "```devdesk-rules\n{".into()).is_err());
    let pending = round(
        "署名待确认",
        RULES
            .replace("cross-project planning question", "署名待确认")
            .replace("\"主编\"", "null")
            .replace("\"questions\":[]", "\"questions\":[\"谁签署？\"]"),
    )
    .unwrap();
    assert_eq!(pending["changes"]["digest"], saved["digest"]);
    assert!(pending["draft_changes"].is_null());
    assert!(
        !pending["basis"]["rules"]["issues"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let final_view = round(
        "主编确认须双签",
        RULES
            .replace("cross-project planning question", "主编确认须双签")
            .replace("有署名", "须双签"),
    )
    .unwrap();
    assert_eq!(
        final_view["basis"]["domain_id"],
        pending["basis"]["domain_id"]
    );
    assert!(
        final_view["basis"]["domain_revision"].as_u64().unwrap()
            > pending["basis"]["domain_revision"].as_u64().unwrap()
    );
    assert_eq!(final_view["changes"]["digest"], saved["digest"]);
    assert_eq!(final_view["changes"]["questions"], false);
    let draft = &final_view["draft_changes"];
    assert_eq!(draft["turn_id"], pending["basis"]["turn_id"]);
    assert_eq!(draft["rule_ids"], json!(["review"]));
    assert_eq!(draft["questions"], true);
    assert!(final_view["confirmation"].is_null());
    let sign = |digest: &Value| {
        e.execute_in_context(
            "conversation.confirm_rules",
            Command {
                command_id: id(),
                target: Some(sid.into()),
                expected_revision: final_view["revision"].as_u64(),
                payload: json!({"digest":digest}),
            },
            &InvocationContext::operator(None, "reviewer-1".into(), "local"),
        )
    };
    assert!(sign(&saved["digest"]).is_err());
    let state = e.store.snapshot().unwrap();
    // Withdrawing the signed origin only removes the comparison, not the current draft.
    let origin = state
        .turns
        .iter()
        .find(|turn| turn.id == saved["turn_id"])
        .unwrap();
    e.execute(
        "conversation.delete_turn",
        Command {
            command_id: id(),
            target: Some(sid.into()),
            expected_revision: Some(state.sessions[0].revision),
            payload: json!({"turn_id":origin.id,"turn_revision":origin.revision}),
        },
    )
    .unwrap();
    let visible = read().unwrap();
    assert!(visible["changes"].is_null());
    assert_eq!(visible["draft_changes"], *draft);
    assert_eq!(visible["digest"], final_view["digest"]);
    sign(&visible["digest"]).unwrap();
}

#[test]
fn turn_diagnostics_include_final_messages_and_stop_proof_without_stream_fragments() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let (pid, sid, tid) = initialize(&e);
    e.store.seed_fixture_state(None,&mut |s| {
        for (sequence,mode,content,kind) in [(2,MessageMode::Delta,"part",ConversationEventKind::Assistant),(3,MessageMode::Delta,"more",ConversationEventKind::Assistant),
            (4,MessageMode::Full,"final answer",ConversationEventKind::Assistant),
            (5,MessageMode::Full,r#"{"operation_id":"worker","writer_revoked":true,"mode":"normal_stop","requires_successor":false}"#,ConversationEventKind::Status)] {
            s.conversation_events.push(ConversationEvent {id:id(),session_id:sid.clone(),turn_id:tid.clone(),sequence,deduplication_key:format!("message-{sequence}"),kind,content:content.into(),artifact_id:None,time:sequence,mode,provider_item:Some("message".into())});
        } Ok(json!(null))
    }).unwrap();
    let read = |cursor, limit, compact| {
        e.query(
            "query.session",
            &json!({"id":sid,"project_id":pid,"events_turn_id":tid,"cursor":cursor,
                   "limit":limit,"compact_completed_events":compact}),
            1,
        )
        .unwrap()
    };
    assert_eq!(read(1, 1, true)["events"][0]["content"], "part");
    complete_fixture(&e, &sid, &tid);
    let raw = read(1, 4, false);
    let compact = read(1, 1, true);
    let final_event = &compact["events"][0];
    assert_eq!(final_event["id"], raw["events"][2]["id"]);
    assert_eq!(final_event["content"], "final answer");
    assert_eq!(final_event["sequence"], 2);
    assert_eq!(final_event["time"], 2);
    assert_eq!(compact["next_cursor"], 4);
    assert_eq!(read(2, 1, true)["events"][0]["content"], "more");
    assert_eq!(read(4, 1, true)["events"][0]["kind"], "status");
    let detail = e
        .query(
            "query.session",
            &json!({"id":sid,"project_id":pid,"diagnostic_turn_id":tid}),
            1,
        )
        .unwrap();
    assert_eq!(detail["records"].as_array().unwrap().len(), 3);
    assert_eq!(detail["stop_receipts"][0]["writer_revoked"], true);
    assert!(!detail.to_string().contains("\"mode\":\"delta\""));
    assert!(
        e.query(
            "query.session",
            &json!({"id":sid,"diagnostic_turn_id":id()}),
            1
        )
        .is_err()
    );
    assert!(
        e.query(
            "query.session",
            &json!({"id":sid,"project_id":id(),"diagnostic_turn_id":tid}),
            1
        )
        .is_err()
    );
}

#[test]
fn completed_turn_compacts_reasoning_and_assistant_deltas_separately() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let (pid, sid, tid) = initialize(&e);
    e.store
        .seed_fixture_state(None, &mut |s| {
            for (sequence, mode, content, kind) in [
                (
                    2,
                    MessageMode::Delta,
                    "think 1 ",
                    ConversationEventKind::Reasoning,
                ),
                (
                    3,
                    MessageMode::Delta,
                    "think 2",
                    ConversationEventKind::Reasoning,
                ),
                (
                    4,
                    MessageMode::Full,
                    "think 1 think 2",
                    ConversationEventKind::Reasoning,
                ),
                (
                    5,
                    MessageMode::Delta,
                    "ans 1 ",
                    ConversationEventKind::Assistant,
                ),
                (
                    6,
                    MessageMode::Delta,
                    "ans 2",
                    ConversationEventKind::Assistant,
                ),
                (
                    7,
                    MessageMode::Full,
                    "ans 1 ans 2",
                    ConversationEventKind::Assistant,
                ),
            ] {
                s.conversation_events.push(ConversationEvent {
                    id: id(),
                    session_id: sid.clone(),
                    turn_id: tid.clone(),
                    sequence,
                    deduplication_key: format!("paired-{sequence}"),
                    kind,
                    content: content.into(),
                    artifact_id: None,
                    time: sequence,
                    mode,
                    provider_item: Some("pi-turn:pi-assistant:0".into()),
                });
            }
            Ok(json!(null))
        })
        .unwrap();
    complete_fixture(&e, &sid, &tid);
    let compact = e
        .query(
            "query.session",
            &json!({"id":sid,"project_id":pid,"events_turn_id":tid,"cursor":1,"limit":20,"compact_completed_events":true}),
            1,
        )
        .unwrap();
    let events = compact["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["kind"], "reasoning");
    assert_eq!(events[0]["content"], "think 1 think 2");
    assert_eq!(events[0]["provider_item"], "pi-turn:pi-assistant:0");
    assert_eq!(events[1]["kind"], "assistant");
    assert_eq!(events[1]["content"], "ans 1 ans 2");
    assert_eq!(events[1]["provider_item"], "pi-turn:pi-assistant:0");
}

#[derive(Default)]
enum WireEnd {
    #[default]
    Complete,
    DisconnectWithUsage,
    DisconnectWithoutUsage,
    /// The answer comes in three pieces, then whole.
    Stream,
}

#[derive(Default)]
struct OnceHarness {
    end: WireEnd,
    turn: std::sync::Mutex<Option<Id>>,
    sends: std::sync::atomic::AtomicUsize,
    batches: std::sync::atomic::AtomicUsize,
}

#[test]
fn text_on_its_way_is_written_once_and_survives_a_busy_store() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct CountingStore {
        inner: Arc<dyn ProjectStore>,
        busy: AtomicUsize,
        commits: std::sync::Mutex<Vec<String>>,
    }
    delegate_aux_store_ports!(CountingStore);
    impl ResourceCommitStore for CountingStore {
        fn root(&self) -> String {
            self.inner.root()
        }
        fn snapshot(&self) -> Result<ProjectState> {
            self.inner.snapshot()
        }
        delegated_resource_commit_store!();
        fn submit_changes(
            &self,
            changes: &concurrency::PreparedChangeSet,
        ) -> Result<concurrency::CommitOutcome> {
            let command = &changes.command_id;
            if command.starts_with("provider-observe-batch:text:")
                && self
                    .busy
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
            {
                return Err(err("storage_busy", "text commit is contended"));
            }
            let outcome = self.inner.submit_changes(changes)?;
            if command.starts_with("provider-") {
                self.commits.lock().unwrap().push(command.clone());
            }
            Ok(outcome)
        }
    }
    for busy in [0, 1] {
        let dir = tempfile::tempdir().unwrap();
        let mut e = engine(dir.path());
        let project = e
            .execute(
                "project.create",
                Command {
                    command_id: id(),
                    target: None,
                    expected_revision: None,
                    payload: json!({"title":"Streamed text"}),
                },
            )
            .unwrap();
        let (_, turn) = runtime::queue_conversation(&e, project["id"].as_str().unwrap());
        e.harness = Arc::new(OnceHarness {
            end: WireEnd::Stream,
            ..Default::default()
        });
        let storage = Arc::new(CountingStore {
            inner: e.store.clone(),
            busy: AtomicUsize::new(busy),
            commits: Default::default(),
        });
        e.store = storage.clone();
        for _ in 0..20 {
            e.tick_conversations(4).unwrap();
        }
        let state = e.store.snapshot().unwrap();
        let original = state.turns.iter().find(|t| t.id == turn).unwrap();
        assert_eq!(original.status, TurnStatus::Completed);
        let text = |mode: MessageMode| -> Vec<_> {
            state
                .conversation_events
                .iter()
                .filter(|row| row.turn_id == turn && row.mode == mode)
                .filter(|row| row.kind == ConversationEventKind::Assistant)
                .map(|row| row.content.clone())
                .collect()
        };
        assert_eq!(
            text(MessageMode::Delta),
            ["Only ", "the original ", "answer"]
        );
        assert_eq!(text(MessageMode::Full), ["Only the original answer"]);
        // The first and the last batch, and a piece the busy store refused, are handed over in
        // three commits. Every other piece takes one.
        let commits = storage.commits.lock().unwrap();
        let count = |prefix: &str| commits.iter().filter(|c| c.starts_with(prefix)).count();
        assert_eq!(count("provider-observe-batch:text:"), 3 - busy);
        assert_eq!(count("provider-poll-observe:"), 2 + busy);
        assert_eq!(count("provider-poll-settle:"), 2 + busy);
    }
}

#[test]
fn stopped_worker_keeps_its_pending_terminal_during_local_commit_contention() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct BusyTerminalStore {
        inner: Arc<dyn ProjectStore>,
        remaining: AtomicUsize,
    }
    delegate_aux_store_ports!(BusyTerminalStore);
    impl ResourceCommitStore for BusyTerminalStore {
        fn root(&self) -> String {
            self.inner.root()
        }
        fn snapshot(&self) -> Result<ProjectState> {
            self.inner.snapshot()
        }
        delegated_resource_commit_store!();
        fn submit_changes(
            &self,
            changes: &concurrency::PreparedChangeSet,
        ) -> Result<concurrency::CommitOutcome> {
            if changes.command_id.starts_with("conversation-transition:")
                && changes.result["status"] == "completed"
                && self
                    .remaining
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
            {
                return Err(err(
                    "storage_busy",
                    "terminal commit temporarily unavailable",
                ));
            }
            self.inner.submit_changes(changes)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let project = e
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"Terminal handoff contention"}),
            },
        )
        .unwrap();
    let (session, turn) = runtime::queue_conversation(&e, project["id"].as_str().unwrap());
    let harness = Arc::new(OnceHarness::default());
    e.harness = harness.clone();
    let storage = Arc::new(BusyTerminalStore {
        inner: e.store.clone(),
        remaining: AtomicUsize::new(3),
    });
    e.store = storage.clone();
    for _ in 0..12 {
        e.tick_conversations(4).unwrap();
    }
    let state = e.store.snapshot().unwrap();
    let actual = state.turns.iter().find(|t| t.id == turn).unwrap();
    assert_eq!(actual.status, TurnStatus::Completed);
    assert_eq!(storage.remaining.load(Ordering::SeqCst), 0);
    assert_eq!(harness.sends.load(Ordering::SeqCst), 1);
    assert_eq!(harness.batches.load(Ordering::SeqCst), 1);
    assert!(state.executions.iter().all(|w| w.writer_revoked));
    assert!(state.conversation_events.iter().all(|event| {
        event.turn_id != turn
            || !event
                .content
                .contains("original_worker_stopped_or_stop_pending")
    }));
    let usage = e
        .query(
            "query.session",
            &json!({"id":session,"project_id":project["id"],"view":"usage"}),
            1,
        )
        .unwrap();
    assert_eq!(usage["scope_totals"]["observed_calls"], 1);
    assert_eq!(usage["scope_totals"]["unknown_usage_turns"], 0);
}

/// Stopping the executor and ending the turn are two commits. When the second one fails after a
/// restart, the turn still gets its end: without it the step can never be reconciled.
#[test]
fn a_turn_whose_executor_was_stopped_after_a_restart_still_gets_its_end() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct BusyEndStore {
        inner: Arc<dyn ProjectStore>,
        remaining: AtomicUsize,
    }
    delegate_aux_store_ports!(BusyEndStore);
    impl ResourceCommitStore for BusyEndStore {
        fn root(&self) -> String {
            self.inner.root()
        }
        fn snapshot(&self) -> Result<ProjectState> {
            self.inner.snapshot()
        }
        delegated_resource_commit_store!();
        fn submit_changes(
            &self,
            changes: &concurrency::PreparedChangeSet,
        ) -> Result<concurrency::CommitOutcome> {
            if changes.command_id.starts_with("conversation-transition:")
                && self
                    .remaining
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
            {
                return Err(err("storage_busy", "the end of the turn was not written"));
            }
            self.inner.submit_changes(changes)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let sqlite = Arc::new(SqliteStore::open_fixture(dir.path()).unwrap());
    let mut adapters = runtime::adapters();
    adapters.harness = Arc::new(ConversationFixture {
        store: sqlite.clone(),
        dispatched: 0.into(),
        stop_allowed: true.into(),
        emit_terminal: false.into(),
        log_allowed: true.into(),
        cleaned: 0.into(),
    });
    let mut e = Engine::new(
        sqlite,
        Arc::new(FileArtifacts::new(dir.path().into())),
        adapters,
    );
    e.bootstrap().unwrap();
    runtime::bind_default_permissions(&e);
    let project = e
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"Restart during a turn"}),
            },
        )
        .unwrap();
    let (_, turn) = runtime::queue_conversation(&e, project["id"].as_str().unwrap());
    let storage = Arc::new(BusyEndStore {
        inner: e.store.clone(),
        remaining: AtomicUsize::new(0),
    });
    e.store = storage.clone();
    let current = |e: &Engine| {
        let state = e.store.snapshot().unwrap();
        state.turns.into_iter().find(|t| t.id == turn).unwrap()
    };
    for _ in 0..6 {
        e.tick_conversations(4).unwrap();
    }
    assert_eq!(current(&e).status, TurnStatus::Running);

    e.bootstrap().unwrap();
    storage.remaining.store(1, Ordering::SeqCst);
    assert_eq!(e.tick_conversations(4).unwrap_err().code, "storage_busy");
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .executions
            .iter()
            .all(|w| w.writer_revoked)
    );
    assert!(current(&e).finished.is_none());
    assert!(e.scheduling_hints().unwrap().pending);

    for _ in 0..4 {
        e.tick_conversations(4).unwrap();
    }
    let ended = current(&e);
    assert_eq!(ended.status, TurnStatus::NeedsReconciliation);
    assert!(ended.finished.is_some());
    assert!(!e.scheduling_hints().unwrap().pending);
}

impl ports::Harness for OnceHarness {
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        Ok(ports::SessionReceipt {
            external_session: "original-session".into(),
            container_id: "fixture".into(),
            image_digest: r.execution.image_digest.clone(),
            operation_id: r.execution.operation_id.clone(),
        })
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        self.sends.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.turn.lock().unwrap() = Some(r.turn.id.clone());
        Ok(())
    }
    fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
        let mut current = self.turn.lock().unwrap();
        let Some(turn) = current.clone() else {
            return Ok(vec![]);
        };
        let batch = self
            .batches
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let live: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/protocols/codex-usage.json"
        ))
        .unwrap();
        let usage = ports::ConversationObservation::Message {
            turn: turn.clone(),
            key: format!("{turn}:codex:usage:fixture"),
            content: live["usage"][0]["tokenUsage"].to_string(),
            kind: ConversationEventKind::Usage,
            mode: MessageMode::Full,
            item: "codex:usage:fixture".into(),
        };
        let mut events = vec![
            ports::ConversationObservation::Admitted {
                turn: turn.clone(),
                message: None,
                external_turn: Some("original-turn".into()),
            },
            ports::ConversationObservation::Consumed {
                turn: turn.clone(),
                message: None,
            },
        ];
        match (&self.end, batch) {
            (WireEnd::Complete, _) => *current = None,
            (_, 0) => return Ok(events),
            (WireEnd::Stream, 1..=3) => {
                return Ok(vec![ports::ConversationObservation::Message {
                    turn: turn.clone(),
                    key: format!("piece-{batch}"),
                    content: ["Only ", "the original ", "answer"][batch - 1].into(),
                    kind: ConversationEventKind::Assistant,
                    mode: MessageMode::Delta,
                    item: "answer".into(),
                }]);
            }
            (WireEnd::Stream, _) => {
                *current = None;
                events.clear();
            }
            (WireEnd::DisconnectWithUsage, 1 | 2) => {
                let mut later = live["usage"][0]["tokenUsage"].clone();
                for v in later["total"].as_object_mut().unwrap().values_mut() {
                    *v = json!(v.as_u64().unwrap() * 2);
                }
                let second = ports::ConversationObservation::Message {
                    turn: turn.clone(),
                    key: format!("{turn}:codex:usage:later"),
                    content: later.to_string(),
                    kind: ConversationEventKind::Usage,
                    mode: MessageMode::Full,
                    item: "codex:usage:later".into(),
                };
                return Ok(if batch == 1 {
                    vec![second]
                } else {
                    vec![usage, second]
                });
            }
            _ => {
                *current = None;
                return Err(
                    err("needs_reconciliation", "fixture worker disconnected").technical_unknown()
                );
            }
        }
        events.extend([
            usage.clone(),
            usage,
            ports::ConversationObservation::Message {
                turn: turn.clone(),
                key: "original-answer".into(),
                content: "Only the original answer".into(),
                kind: ConversationEventKind::Assistant,
                mode: MessageMode::Full,
                item: "answer".into(),
            },
            ports::ConversationObservation::Terminal {
                turn,
                outcome: ports::ProviderTerminal::Completed,
                reason: "completed".into(),
                quiescent: true,
            },
        ]);
        Ok(events)
    }
    fn stop_session(&self, _: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        Ok(ports::WorkerStop {
            operation_id: e.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture completed".into(),
            requires_successor: false,
        })
    }
    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
}

#[test]
fn model_usage_cross_batch_disconnect_preserves_late_calls_or_unknown_after_restart() {
    for (end, calls) in [
        (WireEnd::DisconnectWithoutUsage, 0),
        (WireEnd::DisconnectWithUsage, 2),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut e = engine(dir.path());
        let project = e
            .execute(
                "project.create",
                Command {
                    command_id: id(),
                    target: None,
                    expected_revision: None,
                    payload: json!({"title":"disconnect"}),
                },
            )
            .unwrap();
        let (session, turn) = runtime::queue_conversation(&e, project["id"].as_str().unwrap());
        let harness = Arc::new(OnceHarness {
            end,
            ..Default::default()
        });
        e.harness = harness.clone();
        for _ in 0..12 {
            e.tick_conversations(4).unwrap();
        }
        let params = json!({"project_id":project["id"],"view":"usage","id":session});
        let usage = e.query("query.session", &params, 1).unwrap();
        let row = &usage["turns"][0];
        assert_eq!(row["turn_id"], turn);
        assert_ne!(row["status"], "completed");
        assert_eq!(
            row["unknown_reason"],
            if calls == 0 {
                "usage_unreported"
            } else {
                "unconfirmed_terminal_usage"
            },
            "{usage}"
        );
        assert_eq!(usage["scope_totals"]["observed_calls"], calls);
        assert_eq!(usage["scope_totals"]["known_tokens"], calls * 10284);
        assert_eq!(usage["scope_totals"]["unknown_usage_turns"], 1);
        assert_eq!(usage["scope_totals"]["unknown_cost_turns"], 1);
        assert!(usage["cost_micros_by_currency"].is_null() && usage["actual_bill"].is_null());
        assert_eq!(harness.sends.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            harness.batches.load(std::sync::atomic::Ordering::SeqCst),
            2 + calls
        );
        drop(e);
        let restored = engine(dir.path())
            .query("query.session", &params, 1)
            .unwrap();
        assert_eq!(restored["scope_totals"], usage["scope_totals"]);
        assert_eq!(restored["turns"][0]["calls"], row["calls"]);
    }
}

#[test]
fn local_busy_journaling_and_projection_do_not_interrupt_or_resend_a_model_turn() {
    contended_original_provider_poll(false, 0);
}

#[test]
fn cancellation_preserves_and_rejects_a_late_buffered_provider_poll() {
    contended_original_provider_poll(true, 0);
}

#[test]
fn dispatch_journal_contention_retains_the_sole_model_input_receipt() {
    contended_original_provider_poll(false, 17);
}

fn contended_original_provider_poll(cancel: bool, dispatch_contention: usize) {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    struct BusyStore {
        inner: Arc<dyn ProjectStore>,
        replays: AtomicUsize,
        journals: AtomicUsize,
        dispatch_journals: AtomicUsize,
        projection: AtomicBool,
    }
    delegate_aux_store_ports!(BusyStore);
    impl ResourceCommitStore for BusyStore {
        fn root(&self) -> String {
            self.inner.root()
        }
        fn snapshot(&self) -> Result<ProjectState> {
            self.inner.snapshot()
        }
        fn namespace(&self) -> concurrency::StoreNamespace {
            self.inner.namespace()
        }
        fn read_resources(
            &self,
            keys: &[concurrency::ResourceKey],
        ) -> Result<Vec<concurrency::ResourceSnapshot>> {
            self.inner.read_resources(keys)
        }
        fn replay_commit(
            &self,
            command: &str,
            fingerprint: &str,
        ) -> Result<Option<concurrency::CommitReceipt>> {
            if command.starts_with("provider-poll-observe:")
                && self
                    .replays
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
            {
                return Err(err(
                    "storage_busy",
                    "injected observation replay contention",
                ));
            }
            self.inner.replay_commit(command, fingerprint)
        }
        fn observe_query(&self, stage: &'static str) -> Box<dyn ports::QueryObservation> {
            self.inner.observe_query(stage)
        }
        fn event_cursor(&self) -> Result<u64> {
            self.inner.event_cursor()
        }
        fn event_hints_after(
            &self,
            cursor: u64,
            limit: usize,
        ) -> Result<Vec<devdesk_core::read_models::TailEvent>> {
            self.inner.event_hints_after(cursor, limit)
        }
        fn events_after(&self, cursor: u64, limit: usize) -> Result<Vec<Event>> {
            self.inner.events_after(cursor, limit)
        }
        fn subscribe_changes(&self, listener: std::sync::Weak<dyn Fn() + Send + Sync>) {
            self.inner.subscribe_changes(listener)
        }
        fn project_id(&self) -> Option<String> {
            self.inner.project_id()
        }
        fn submit_changes(
            &self,
            changes: &concurrency::PreparedChangeSet,
        ) -> Result<concurrency::CommitOutcome> {
            if changes
                .command_id
                .starts_with("conversation-dispatch-journal:")
                && self
                    .dispatch_journals
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
            {
                return Err(err("storage_busy", "dispatch observation is contended"));
            }
            if changes.command_id.starts_with("provider-poll-observe:")
                && self
                    .journals
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
            {
                return Err(err("storage_busy", "injected local journal contention"));
            }
            if changes
                .changes
                .iter()
                .any(|c| c.value["type"] == "provider_observation_batch")
                && self.projection.swap(false, Ordering::SeqCst)
            {
                return Err(err("storage_busy", "injected local projection contention"));
            }
            self.inner.submit_changes(changes)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let project = e
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"Local contention"}),
            },
        )
        .unwrap();
    let (session, turn) = runtime::queue_conversation(&e, project["id"].as_str().unwrap());
    let harness = Arc::new(OnceHarness::default());
    e.harness = harness.clone();
    let storage = Arc::new(BusyStore {
        inner: e.store.clone(),
        replays: AtomicUsize::new(11),
        journals: AtomicUsize::new(11),
        dispatch_journals: AtomicUsize::new(dispatch_contention),
        projection: AtomicBool::new(true),
    });
    e.store = storage.clone();
    for index in 0..30 {
        e.tick_conversations(4).unwrap();
        if cancel && index == 2 {
            let state = e.store.snapshot().unwrap();
            let original = state.turns.iter().find(|t| t.id == turn).unwrap();
            assert_eq!(original.status, TurnStatus::Running);
            e.execute("conversation.cancel", Command {
                command_id: "cancel-before-original-proof-is-durable".into(),
                target: Some(turn.clone()), expected_revision: Some(original.revision),
                payload: json!({"reason":"Revoke the exact original while its consumed batch awaits local persistence"}),
            }).unwrap();
        }
    }
    let state = e.store.snapshot().unwrap();
    let actual = state.turns.iter().find(|t| t.id == turn).unwrap();
    assert_eq!(storage.dispatch_journals.load(Ordering::SeqCst), 0);
    if cancel {
        assert_eq!(actual.status, TurnStatus::Cancelled);
        assert!(actual.cancel_requested);
        assert_eq!(harness.sends.load(Ordering::SeqCst), 1);
        assert_eq!(harness.batches.load(Ordering::SeqCst), 1);
        assert_eq!(storage.journals.load(Ordering::SeqCst), 0);
        assert_eq!(storage.replays.load(Ordering::SeqCst), 0);
        assert!(
            !state.conversation_events.iter().any(
                |event| event.turn_id == turn && event.kind == ConversationEventKind::Assistant
            )
        );
        assert!(
            state
                .governance
                .iter()
                .any(|record| record.r#type == "provider_poll_observation")
        );
        assert_eq!(
            e.scheduling_hints().unwrap().stages,
            e.store.scheduling_hints().unwrap().stages
        );
        return;
    }
    assert_eq!(actual.status, TurnStatus::Completed);
    assert!(!actual.cancel_requested);
    assert_eq!(harness.sends.load(Ordering::SeqCst), 1);
    assert_eq!(harness.batches.load(Ordering::SeqCst), 1);
    assert_eq!(storage.journals.load(Ordering::SeqCst), 0);
    assert_eq!(storage.replays.load(Ordering::SeqCst), 0);
    assert!(!storage.projection.load(Ordering::SeqCst));
    assert_eq!(
        state
            .conversation_events
            .iter()
            .filter(|e| e.turn_id == turn && e.kind == ConversationEventKind::Assistant)
            .count(),
        1
    );
    let params = json!({"project_id":project["id"],"view":"usage","id":session});
    let usage = e.query("query.session", &params, 1).unwrap();
    assert_eq!(usage["page_totals"]["observed_calls"], 1, "{usage}");
    assert_eq!(usage["page_totals"]["known_tokens"], 10284);
    assert_eq!(usage["page_totals"]["unknown_usage_turns"], 0);
    assert_eq!(usage["page_totals"]["unknown_cost_turns"], 1);
    assert!(usage["cost_micros_by_currency"].is_null());
    let detail = &usage["turns"][0];
    assert_eq!(detail["turn_id"], turn);
    assert_eq!(detail["unknown_reason"], "price_unavailable");
    assert!(detail["role_ref"].is_string(), "{detail}");
    assert_eq!(
        detail["calls"][0]["usage"]["last"]["cachedInputTokens"],
        8064
    );
    assert!(!usage.to_string().contains("Only the original answer"));
    let ordinary = e.query("query.session", &json!({"id":session}), 1).unwrap();
    assert!(
        ordinary["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["kind"] != "usage")
    );
    drop(e);
    drop(storage);
    let reopened = engine(dir.path());
    assert_eq!(reopened.query("query.session", &params, 1).unwrap(), usage);
    assert!(
        reopened
            .query(
                "query.session",
                &json!({"view":"usage","project_id":id(),"id":session}),
                1
            )
            .is_err()
    );
    let report = reopened
        .query(
            "query.sessions",
            &json!({"project_id":project["id"],"view":"usage","role_ref":detail["role_ref"]}),
            1,
        )
        .unwrap();
    assert_eq!(report, usage);
    assert!(
        reopened
            .query("query.sessions", &json!({"view":"usage"}), 1)
            .is_err()
    );
}

#[test]
fn model_usage_replays_old_prices_counts_retries_and_keeps_unmetered_attempts() {
    use devdesk_core::extension_runtime::record;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let (project, unmetered, _) = initialize(&e);
    let price = |state: &mut ProjectState, version: u64, rate: u64| -> Result<Value> {
        let mut source = state
            .configuration("builtin-model-gpt-6-2-sol-high:1")?
            .source();
        source.identity = "usage-fixture-model".into();
        source.revision = version;
        source.data["pricing"] = json!({"revision":format!("replay-{version}"),"currency":"USD","rule":"micros_per_million_half_up_v1",
            "tiers":[{"input":rate,"cached_input":250000,"output":2000000}]});
        state.governance.push(source.into_record()?);
        Ok(Value::Null)
    };
    e.store
        .seed_fixture_state(None, &mut |s| price(s, 1, 1_000_000))
        .unwrap();
    let (session, turn) = runtime::queue_conversation_with(&e, &project, |state, binding| {
        let agent = crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst");
        let composition = state.resolve_agent(agent)?;
        binding.model = "gpt-6.2-sol".into();
        binding.agent_configuration = Some(AgentExecutionConfiguration {
            context_protocol: None,
            integration_lock: None,
            agent_instance_id: id(),
            agent_revision_id: agent.into(),
            composition_hash: state.configuration(agent)?.content_hash.clone(),
            model_revision_id: "usage-fixture-model:1".into(),
            harness_revision_id: composition.harness_ref,
            model_provider: "openai".into(),
            model_parameters: Default::default(),
            tool_revisions: composition.tools,
        });
        Ok(())
    });
    let live: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/protocols/codex-usage.json"
    ))
    .unwrap();
    let raw = &live["usage"][0]["tokenUsage"];
    e.store.seed_fixture_state(None,&mut |state|{
        state.sessions.iter_mut().find(|s|s.id==session).unwrap().external_session=Some("metered-thread".into());
        let row=state.turns.iter_mut().find(|t| t.id==turn).unwrap();
        row.status=TurnStatus::Completed;
        row.started=Some(100);row.finished=Some(110);
        row.consumed=true;
        state.conversation_events.push(ConversationEvent{id:id(),turn_id:turn.clone(),session_id:session.clone(),sequence:2,
            kind:ConversationEventKind::Usage,time:109,mode:MessageMode::Full,content:raw.to_string(),provider_item:Some("codex:usage:first".into()),
            deduplication_key:id(),artifact_id:None});
        let mut link=record("configured_session",session.clone(),Scope::project(&project),"step".into(),1,None,
            json!({"execution_id":"attempt","instance_id":"root","step":"verify","plan_revision_id":"historical-plan"}),true);
        link.id=format!("formal-session-source:{session}");
        state.governance.push(link);
        for (request,links) in [
            ("request",json!({"proposal_execution_id":"root"})),
            ("request-shared",json!({"verification":[{"run_id":"root"}],"use_execution_id":"root"})),
            ("request-rejected",json!({"rounds":[{"rejection":{"run_id":"root"}}]})),
            ("untrusted",json!({"rounds":[{"proposal_output":{"verification":[{"run_id":"root"}]}}]})),
        ] {
            let mut improvement=record("workflow_improvement_request",id(),Scope::project(&project),"test".into(),1,None,links,false);
            improvement.id=request.into();
            state.governance.push(improvement);
        }
        Ok(Value::Null)
    }).unwrap();
    let report = |filter: Value| {
        let mut p = json!({"view":"usage","project_id":project});
        p.as_object_mut()
            .unwrap()
            .extend(filter.as_object().unwrap().clone());
        e.query("query.sessions", &p, 1).unwrap()
    };
    let first = report(json!({"step_execution_id":"attempt"}));
    assert_eq!(first["cost_micros_by_currency"]["USD"], 4243, "{first}");
    assert_eq!(first["turns"][0]["plan_revision_id"], "historical-plan");
    assert_eq!(first["turns"][0]["improvement_request_id"], "request");
    e.store
        .seed_fixture_state(None, &mut |s| price(s, 2, 9_000_000))
        .unwrap();
    assert_eq!(report(json!({"improvement_request_id":"request"})), first);
    let total = report(json!({}));
    assert_eq!(
        total["page_totals"]["known_micros_by_currency"]["USD"],
        4243
    );
    assert_eq!(total["page_totals"]["unknown_cost_turns"], 1);
    assert_eq!(
        total["turns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["session_id"] == unmetered)
            .unwrap()["unknown_reason"],
        "usage_unreported"
    );
    assert!(total["cost_micros_by_currency"].is_null());
    let page = report(json!({"limit":1}));
    assert!(page["next_cursor"].is_object(), "{page}");
    let schema = schemas::SCHEMAS.validator("rpc.schema.json");
    let mut request = json!({"jsonrpc":"2.0","id":1,"method":"query.sessions","params":{
        "project_id":project,"view":"usage","cursor":page["next_cursor"]}});
    assert!(schema.is_valid(&request));
    request["params"]["offset"] = json!(1);
    assert!(!schema.is_valid(&request));
    assert!(e.query("query.sessions", &request["params"], 1).is_err());
    assert_eq!(page["scope_totals"], total["page_totals"]);
    assert_eq!(page["complete"], false);
    assert_eq!(
        first["turns"][0]["improvement_request_ids"],
        json!(["request", "request-rejected", "request-shared"])
    );
    assert!(first["actual_bill"].is_null());
    let stale = |filter: Value| {
        let mut p = json!({"view":"usage","project_id":project,"cursor":page["next_cursor"]});
        p.as_object_mut()
            .unwrap()
            .extend(filter.as_object().unwrap().clone());
        assert_eq!(
            e.query("query.sessions", &p, 1).unwrap_err().code,
            "usage_snapshot_changed"
        );
    };
    stale(json!({"role_ref": first["turns"][0]["role_ref"]}));
    stale(json!({"cursor":{"through":1,"after":turn,"proof":"untrusted"}}));
    for (index, status) in [
        TurnStatus::Completed,
        TurnStatus::Failed,
        TurnStatus::Cancelled,
    ]
    .into_iter()
    .enumerate()
    {
        e.store
            .seed_fixture_state(None, &mut |s| {
                let mut cumulative = raw.clone();
                let mut attempt = s.turns.iter().find(|t| t.id == turn).unwrap().clone();
                attempt.id = id();
                attempt.client_message_id = id();
                attempt.status = status;
                attempt.started = Some(200 + index as u64 * 20);
                attempt.finished = Some(210 + index as u64 * 20);
                for value in cumulative["total"].as_object_mut().unwrap().values_mut() {
                    *value = json!(value.as_u64().unwrap() * (index as u64 + 2));
                }
                s.conversation_events.push(ConversationEvent {
                    id: id(),
                    turn_id: attempt.id.clone(),
                    session_id: session.clone(),
                    sequence: index as u64 + 3,
                    kind: ConversationEventKind::Usage,
                    time: attempt.finished.unwrap(),
                    mode: MessageMode::Full,
                    content: cumulative.to_string(),
                    provider_item: Some(format!("codex:usage:retry-{index}")),
                    deduplication_key: id(),
                    artifact_id: None,
                });
                s.turns.push(attempt);
                Ok(Value::Null)
            })
            .unwrap();
        if index == 0 {
            let priced = report(json!({"root_instance_id":"root","limit":1}));
            let tail = report(json!({"root_instance_id":"root","cursor":priced["next_cursor"]}));
            for part in [&priced, &tail] {
                assert_eq!(part["complete"], true);
                assert_eq!(part["page_totals"]["known_micros_by_currency"]["USD"], 4243);
                assert_eq!(part["cost_micros_by_currency"]["USD"], 8486);
                assert!(part["actual_bill"].is_null());
            }
            assert_ne!(priced["turns"][0]["turn_id"], tail["turns"][0]["turn_id"]);
        }
    }
    // Interleaved new Turns must not enter an earlier report.
    let second = report(json!({"cursor":page["next_cursor"]}));
    assert_eq!(second["scope_totals"], page["scope_totals"]);
    assert_eq!(second["turns"].as_array().unwrap().len(), 1);
    assert_ne!(page["turns"][0]["turn_id"], second["turns"][0]["turn_id"]);
    assert!(second["next_cursor"].is_null());
    let retries = report(json!({"root_instance_id":"root"}));
    assert_eq!(
        retries["page_totals"]["known_tokens"],
        10284 * 4,
        "{retries}"
    );
    assert_eq!(
        retries["page_totals"]["known_micros_by_currency"]["USD"],
        4243 * 4
    );
    assert_eq!(retries["page_totals"]["unknown_usage_turns"], 2);
    assert_eq!(retries["complete"], false);
    let all = report(json!({}));
    assert_eq!(all["scope_totals"]["observed_calls"], 4);
    assert_eq!(all["scope_totals"]["turn_count"], 5);
    for mut filter in [
        json!({}),
        json!({"role_ref":first["turns"][0]["role_ref"]}),
        json!({"root_instance_id":"root"}),
        json!({"improvement_request_id":"request"}),
        json!({"improvement_request_id":"request-shared"}),
        json!({"improvement_request_id":"request-rejected"}),
    ] {
        let expected = report(filter.clone())["scope_totals"].clone();
        let mut ids = std::collections::BTreeSet::new();
        let (mut tokens, mut cost, mut rows) = (0, 0, 0usize);
        filter["limit"] = json!(1);
        loop {
            let part = report(filter.clone());
            assert_eq!(part["scope_totals"], expected);
            assert!(part["cost_micros_by_currency"].is_null());
            assert!(part["actual_bill"].is_null());
            rows += 1;
            assert!(rows <= 5);
            for call in part["turns"][0]["calls"].as_array().unwrap() {
                assert!(ids.insert(call["event_id"].as_str().unwrap().to_owned()));
                tokens += call["usage"]["last"]["totalTokens"].as_u64().unwrap();
                cost += call["cost_micros"].as_u64().unwrap();
            }
            if part["next_cursor"].is_null() {
                break;
            }
            filter["cursor"] = part["next_cursor"].clone();
        }
        assert_eq!(ids.len(), 4);
        assert_eq!(expected["turn_count"], rows);
        assert_eq!(expected["known_tokens"], tokens);
        assert_eq!(expected["known_micros_by_currency"]["USD"], cost);
    }
    // Updating an existing Turn invalidates the cursor even if its usage
    // counters happen to be unchanged.
    e.store
        .seed_fixture_state(None, &mut |s| {
            let t = s
                .turns
                .iter_mut()
                .find(|t| t.session_id == unmetered)
                .unwrap();
            t.status = TurnStatus::Cancelled;
            t.finished = Some(333);
            Ok(Value::Null)
        })
        .unwrap();
    stale(json!({}));
}

#[test]
fn model_usage_pi_response_replay_across_sessions_is_charged_only_once() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let project = e
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"Pi replay"}),
            },
        )
        .unwrap();
    let mut sessions = Vec::new();
    // Consume a delayed earlier receipt after the replay. Database row order can
    // also change when a session is read from a different archive pack.
    for (response, received) in [("native-1", 3), ("native-1", 2), ("native-2", 2)] {
        let (session, turn) =
            runtime::queue_conversation_with(&e, project["id"].as_str().unwrap(), |_, binding| {
                binding.installation.key.provider = HarnessProvider::Pi;
                Ok(())
            });
        sessions.push(session.clone());
        e.store.seed_fixture_state(None,&mut |state|{
            state.sessions.iter_mut().find(|s|s.id==session).unwrap().external_session=Some(id());
            let t=state.turns.iter_mut().find(|t|t.id==turn).unwrap();
            t.started=Some(1);
            t.finished=Some(3);
            t.status=TurnStatus::Completed;
            t.consumed=true;
            state.conversation_events.push(ConversationEvent{
                id:id(),turn_id:turn.clone(),session_id:session.clone(),sequence:1,
                kind:ConversationEventKind::Usage,time:received,mode:MessageMode::Full,
                content:json!({"last":{"inputTokens":15,"cachedInputTokens":3,"cacheWriteInputTokens":2,
                            "outputTokens":5,"totalTokens":20}}).to_string(),
                provider_item:Some(format!("pi:usage:{}",configuration_hash(&response))),
                deduplication_key:id(),artifact_id:None,
            });
            Ok(Value::Null)
        }).unwrap();
    }
    let report = e
        .query(
            "query.sessions",
            &json!({"project_id":project["id"],"view":"usage","limit":1}),
            1,
        )
        .unwrap();
    let totals = &report["scope_totals"];
    assert_eq!(totals["turn_count"], 3);
    assert_eq!(totals["observed_calls"], 2, "{totals}");
    assert_eq!(totals["known_tokens"], 40);
    assert_eq!(totals["cache_write_input_tokens"], 4);
    assert!(report["cost_micros_by_currency"].is_null() && report["actual_bill"].is_null());
    let per_session: Vec<_> = sessions
        .iter()
        .map(|id| {
            e.query(
                "query.session",
                &json!({"project_id":project["id"],"view":"usage","id":id}),
                1,
            )
            .unwrap()["scope_totals"]["known_tokens"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert_eq!(
        per_session.iter().sum::<u64>(),
        totals["known_tokens"].as_u64().unwrap()
    );
    assert_eq!(per_session, [0, 20, 20]);
}

#[test]
fn material_observation_contention_does_not_abandon_the_remaining_original_files() {
    original_material_observation_contention(3);
}

#[test]
fn material_observation_contention_exceeding_one_retry_window_retains_the_whole_original_batch() {
    original_material_observation_contention(11);
}

fn original_material_observation_contention(busy_observations: usize) {
    struct OriginalFiles {
        inner: Arc<dyn ports::ArtifactStore>,
        writes: std::sync::Mutex<std::collections::BTreeMap<String, usize>>,
    }
    impl ports::ArtifactStore for OriginalFiles {
        fn seal_prepared(&self, seal: &ArtifactSeal, body: &str) -> Result<Artifact> {
            *self
                .writes
                .lock()
                .unwrap()
                .entry(seal.artifact.id.clone())
                .or_default() += 1;
            self.inner.seal_prepared(seal, body)
        }
        fn inspect_prepared(&self, seal: &ArtifactSeal) -> Result<Option<Artifact>> {
            self.inner.inspect_prepared(seal)
        }
        fn seal_scoped(
            &self,
            owner: &MaterialOwner,
            category: &str,
            body: &str,
        ) -> Result<Artifact> {
            self.inner.seal_scoped(owner, category, body)
        }
        fn seal(
            &self,
            feature: &str,
            task: Option<&str>,
            category: &str,
            body: &str,
        ) -> Result<Artifact> {
            self.inner.seal(feature, task, category, body)
        }
        fn read(&self, artifact: &Artifact) -> Result<Vec<u8>> {
            self.inner.read(artifact)
        }
    }
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    struct BusyProof {
        inner: Arc<dyn ProjectStore>,
        remaining: AtomicUsize,
        saw_partial_files: AtomicBool,
    }
    delegate_aux_store_ports!(BusyProof);
    impl ResourceCommitStore for BusyProof {
        fn root(&self) -> String {
            self.inner.root()
        }
        fn snapshot(&self) -> Result<ProjectState> {
            self.inner.snapshot()
        }
        delegated_resource_commit_store!();
        fn submit_changes(
            &self,
            prepared: &concurrency::PreparedChangeSet,
        ) -> Result<concurrency::CommitOutcome> {
            if prepared.command_id.ends_with(":observation:0:journal")
                && prepared
                    .changes
                    .iter()
                    .any(|c| c.value["type"] == "sealed_command_observation")
                && self
                    .remaining
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
            {
                let state = self.inner.snapshot()?;
                let intent = state
                    .governance
                    .iter()
                    .find(|r| r.r#type == "sealed_command_intent" && r.data["status"] == "prepared")
                    .unwrap();
                let seals = intent.data["seals"].as_array().unwrap();
                assert_eq!(seals.len(), 2);
                let exists = |index: usize| {
                    std::path::Path::new(&self.inner.root())
                        .join(seals[index]["artifact"]["relative_path"].as_str().unwrap())
                        .is_file()
                };
                assert!(exists(0) && !exists(1));
                self.saw_partial_files.store(true, Ordering::SeqCst);
                return Err(err(
                    "storage_busy",
                    "first file exists, its local proof is contended before the second file",
                ));
            }
            self.inner.submit_changes(prepared)
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let project = e
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"Exact two-file material proof"}),
            },
        )
        .unwrap();
    let session = e
        .open_prepared_session(
            &runtime::ResourceFixture {
                store: e.store.as_ref(),
            },
            Command {
                command_id: id(),
                target: Some(project["id"].as_str().unwrap().into()),
                expected_revision: Some(1),
                payload: json!({"agent":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst")}),
            },
        )
        .unwrap();
    let storage = Arc::new(BusyProof {
        inner: e.store.clone(),
        remaining: AtomicUsize::new(busy_observations),
        saw_partial_files: AtomicBool::new(false),
    });
    e.store = storage.clone();
    let files = Arc::new(OriginalFiles {
        inner: e.artifacts.clone(),
        writes: Default::default(),
    });
    e.artifacts = files.clone();
    let text = "保留原材料与确切版本。".repeat(100);
    let request = Command {
        command_id: "exact-original-two-file-input".into(),
        target: Some(session["id"].as_str().unwrap().into()),
        expected_revision: Some(1),
        payload: json!({"client_message_id":"original-two-file-input","input":text}),
    };
    let initial = e.execute("conversation.send", request.clone());
    let original = if busy_observations > 8 {
        assert_eq!(initial.unwrap_err().code, "storage_busy");
        let mut altered = request.clone();
        altered.payload["input"] =
            json!("A different body cannot reuse the original material command");
        assert!(e.execute("conversation.send", altered).is_err());
        e.execute("conversation.send", request.clone()).unwrap()
    } else {
        initial.unwrap()
    };
    assert!(storage.saw_partial_files.load(Ordering::SeqCst));
    assert_eq!(
        storage.remaining.load(Ordering::SeqCst),
        busy_observations.saturating_sub(8)
    );
    assert_eq!(
        e.execute("conversation.send", request.clone()).unwrap(),
        original
    );
    let state = e.store.snapshot().unwrap();
    assert_eq!(state.turns.len(), 1);
    assert_eq!(state.turns[0].input, text);
    assert_eq!(state.turns[0].status, TurnStatus::Queued);
    assert!(state.executions.is_empty());
    assert_eq!(state.artifacts.len(), 2);
    let intent = state
        .governance
        .iter()
        .find(|r| r.r#type == "sealed_command_intent")
        .unwrap();
    assert_eq!(intent.data["status"], "completed");
    let seals = intent.data["seals"].as_array().unwrap();
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "sealed_command_observation")
            .count(),
        2
    );
    for seal in seals {
        let artifact = state
            .artifacts
            .iter()
            .find(|a| json!(a) == seal["artifact"])
            .unwrap();
        assert_eq!(
            e.artifacts.read(artifact).unwrap().len() as u64,
            seal["bytes"].as_u64().unwrap()
        );
    }
    let writes = files.writes.lock().unwrap();
    assert_eq!(writes.len(), 2);
    assert!(writes.values().all(|count| *count == 1));
    drop(writes);
    drop(e);
    drop(storage);
    let restarted = engine(directory.path());
    assert_eq!(
        restarted.execute("conversation.send", request).unwrap(),
        original
    );
    assert_eq!(restarted.store.snapshot().unwrap().artifacts.len(), 2);
}

#[test]
fn a_durable_original_input_receipt_survives_callback_read_contention_without_resending() {
    contended_original_input_admission(false);
}

#[test]
fn a_missing_original_input_receipt_still_requires_reconciliation_without_resending() {
    contended_original_input_admission(true);
}

fn contended_original_input_admission(lose_ack: bool) {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    #[derive(Default)]
    struct DeferredAck(OnceHarness);
    impl ports::Harness for DeferredAck {
        fn begin_session(&self, _: &ports::SessionStart) -> Result<Option<ports::SessionReceipt>> {
            Ok(None)
        }
        fn poll_session_start(
            &self,
            _: &Session,
            execution: &RuntimeExecution,
        ) -> Result<Option<ports::SessionReceipt>> {
            Ok(Some(ports::SessionReceipt {
                external_session: "original-session".into(),
                container_id: "fixture".into(),
                image_digest: execution.image_digest.clone(),
                operation_id: execution.operation_id.clone(),
            }))
        }
        fn dispatch_turn(&self, request: &ports::TurnDispatch) -> Result<()> {
            self.0.dispatch_turn(request)
        }
        fn poll_session(&self, session: &Session) -> Result<Vec<ports::ConversationObservation>> {
            self.0.poll_session(session)
        }
        fn stop_session(
            &self,
            session: &Session,
            execution: &RuntimeExecution,
        ) -> Result<ports::WorkerStop> {
            self.0.stop_session(session, execution)
        }
        fn cleanup_worker(&self, session: &Session, execution: &RuntimeExecution) -> Result<()> {
            self.0.cleanup_worker(session, execution)
        }
    }
    struct BusyInputCallback {
        inner: Arc<dyn ProjectStore>,
        acknowledged: AtomicBool,
        original_turn: Mutex<Option<Id>>,
        reads_remaining: AtomicUsize,
        lose_ack: bool,
    }
    delegate_aux_store_ports!(BusyInputCallback);
    impl ResourceCommitStore for BusyInputCallback {
        fn root(&self) -> String {
            self.inner.root()
        }
        fn snapshot(&self) -> Result<ProjectState> {
            self.inner.snapshot()
        }
        fn namespace(&self) -> concurrency::StoreNamespace {
            self.inner.namespace()
        }
        fn read_resources(
            &self,
            keys: &[concurrency::ResourceKey],
        ) -> Result<Vec<concurrency::ResourceSnapshot>> {
            if self.acknowledged.load(Ordering::SeqCst)
                && keys.len() == 1
                && keys[0].kind == "turn"
                && self.original_turn.lock().unwrap().as_deref() == Some(keys[0].id.as_str())
                && self
                    .reads_remaining
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                        left.checked_sub(1)
                    })
                    .is_ok()
            {
                return Err(err("storage_busy", "Original input acknowledgement is durable; its local callback read is contended").technical_not_applied());
            }
            self.inner.read_resources(keys)
        }
        fn replay_commit(
            &self,
            command: &str,
            fingerprint: &str,
        ) -> Result<Option<concurrency::CommitReceipt>> {
            self.inner.replay_commit(command, fingerprint)
        }
        fn observe_query(&self, stage: &'static str) -> Box<dyn ports::QueryObservation> {
            self.inner.observe_query(stage)
        }
        fn event_cursor(&self) -> Result<u64> {
            self.inner.event_cursor()
        }
        fn event_hints_after(
            &self,
            cursor: u64,
            limit: usize,
        ) -> Result<Vec<devdesk_core::read_models::TailEvent>> {
            self.inner.event_hints_after(cursor, limit)
        }
        fn events_after(&self, cursor: u64, limit: usize) -> Result<Vec<Event>> {
            self.inner.events_after(cursor, limit)
        }
        fn subscribe_changes(&self, listener: std::sync::Weak<dyn Fn() + Send + Sync>) {
            self.inner.subscribe_changes(listener);
        }
        fn project_id(&self) -> Option<String> {
            self.inner.project_id()
        }
        fn submit_changes(
            &self,
            prepared: &concurrency::PreparedChangeSet,
        ) -> Result<concurrency::CommitOutcome> {
            let acknowledgement = prepared.changes.iter().find(|change| {
                change.value["type"] == "conversation_start_observation"
                    && change.value["data"]["phase"] == "dispatch"
                    && change.value["data"]["value"]["result"].get("Ok").is_some()
            });
            if self.lose_ack && acknowledgement.is_some() {
                return Err(err(
                    "storage_busy",
                    "The physical input was sent, but its acknowledgement cannot be journalled",
                )
                .technical_not_applied());
            }
            let outcome = self.inner.submit_changes(prepared)?;
            if outcome.applied
                && let Some(ack) = acknowledgement
            {
                *self.original_turn.lock().unwrap() =
                    Some(ack.value["data"]["turn_id"].as_str().unwrap().to_owned());
                self.acknowledged.store(true, Ordering::SeqCst);
            }
            Ok(outcome)
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let project = e
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"Original input callback contention"}),
            },
        )
        .unwrap();
    let (session, turn) = runtime::queue_conversation(&e, project["id"].as_str().unwrap());
    let harness = Arc::new(DeferredAck::default());
    e.harness = harness.clone();
    let storage = Arc::new(BusyInputCallback {
        inner: e.store.clone(),
        acknowledged: AtomicBool::new(false),
        original_turn: Mutex::new(None),
        reads_remaining: AtomicUsize::new(2),
        lose_ack,
    });
    e.store = storage.clone();
    for _ in 0..24 {
        if let Err(error) = e.tick_conversations(4) {
            assert_eq!(error.code, "storage_busy", "{error:?}");
        }
    }
    let state = e.store.snapshot().unwrap();
    let actual = state.turns.iter().find(|row| row.id == turn).unwrap();
    assert_eq!(
        harness.0.sends.load(Ordering::SeqCst),
        1,
        "the original provider input must never be resent"
    );
    if lose_ack {
        assert_eq!(actual.status, TurnStatus::NeedsReconciliation);
        assert!(!storage.acknowledged.load(Ordering::SeqCst));
        assert!(
            !state.conversation_events.iter().any(
                |event| event.turn_id == turn && event.kind == ConversationEventKind::Assistant
            )
        );
    } else {
        assert_eq!(storage.reads_remaining.load(Ordering::SeqCst), 0);
        assert_eq!(actual.status, TurnStatus::Completed);
        assert_eq!(harness.0.batches.load(Ordering::SeqCst), 1);
        assert_eq!(
            state
                .conversation_events
                .iter()
                .filter(
                    |event| event.turn_id == turn && event.kind == ConversationEventKind::Assistant
                )
                .count(),
            1
        );
        let usage = e
            .query(
                "query.session",
                &json!({"id":session,"view":"usage","project_id":project["id"]}),
                1,
            )
            .unwrap();
        assert_eq!(usage["page_totals"]["observed_calls"], 1);
        assert_eq!(usage["page_totals"]["known_tokens"], 10284);
    }
}
