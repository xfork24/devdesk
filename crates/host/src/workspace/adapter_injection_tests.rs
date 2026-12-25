use super::tests::{create, read_project};
use super::*;
#[cfg(feature = "builtin-engineering")]
#[test]
fn shutdown_during_tick_preserves_queued_work_and_cleans_up_the_started_writer() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    struct StopOnDispatch {
        stopping: AtomicBool,
        dispatched: AtomicUsize,
        stopped: AtomicUsize,
        cleaned: AtomicUsize,
    }
    impl ports::Harness for StopOnDispatch {
        fn open_session(&self, request: &ports::SessionStart) -> Result<ports::SessionReceipt> {
            ports::Harness::open_session(&crate::test_runtime::IdleHarness, request)
        }
        fn dispatch_turn(&self, _: &ports::TurnDispatch) -> Result<()> {
            self.dispatched.fetch_add(1, Ordering::SeqCst);
            self.stopping.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
            Ok(vec![])
        }
        fn stop_session(
            &self,
            _: &Session,
            execution: &RuntimeExecution,
        ) -> Result<ports::WorkerStop> {
            self.stopped.fetch_add(1, Ordering::SeqCst);
            Ok(ports::WorkerStop {
                operation_id: execution.operation_id.clone(),
                writer_revoked: true,
                mode: "shutdown-test".into(),
                requires_successor: true,
            })
        }
        fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
            self.cleaned.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn session_log(&self, _: &RuntimeExecution) -> Result<Option<String>> {
            Ok(Some("synthetic shutdown protocol".into()))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let harness = Arc::new(StopOnDispatch {
        stopping: AtomicBool::new(false),
        dispatched: AtomicUsize::new(0),
        stopped: AtomicUsize::new(0),
        cleaned: AtomicUsize::new(0),
    });
    let mut providers = crate::test_runtime::adapters();
    providers.harness = harness.clone();
    let w = Workspace::open_with_adapters(dir.path(), providers).unwrap();
    let mut engines = vec![];
    for title in ["A", "B"] {
        let pid = create(&w, title);
        let engine = w.project_engine(Some(&pid)).unwrap();
        crate::test_runtime::queue_conversation(&engine, &pid);
        engines.push(engine);
    }
    harness.stopping.store(true, Ordering::SeqCst);
    w.tick_fixture(|| harness.stopping.load(Ordering::SeqCst))
        .unwrap();
    assert_eq!(harness.dispatched.load(Ordering::SeqCst), 0);
    harness.stopping.store(false, Ordering::SeqCst);
    w.background.stopped.store(false, Ordering::Release);
    w.tick_fixture(|| harness.stopping.load(Ordering::SeqCst))
        .unwrap();
    let dispatched = harness.dispatched.load(Ordering::SeqCst);
    assert!((1..=2).contains(&dispatched));
    w.stop_owned_runtime().unwrap();
    assert_eq!(harness.stopped.load(Ordering::SeqCst), dispatched);
    assert_eq!(harness.cleaned.load(Ordering::SeqCst), dispatched);
    let states: Vec<_> = engines
        .iter()
        .map(|e| e.store.snapshot().unwrap())
        .collect();
    assert_eq!(
        states
            .iter()
            .filter(|s| s.turns[0].status == TurnStatus::Queued)
            .count(),
        2 - dispatched
    );
    let started = states.iter().find(|s| !s.executions.is_empty()).unwrap();
    assert_eq!(started.turns[0].status, TurnStatus::NeedsReconciliation);
    assert!(started.executions[0].writer_revoked);
    assert_eq!(started.executions[0].status, Status::Released);
    assert!(
        started
            .artifacts
            .iter()
            .any(|artifact| Some(&artifact.id) == started.executions[0].protocol_artifact.as_ref())
    );
}
#[cfg(feature = "builtin-engineering")]
#[test]
fn bounded_scheduler_rounds_rotate_across_more_than_one_project_budget() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
    let settings = w.dispatch("query.settings", json!({})).unwrap();
    let guard = settings["versions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|guard| guard["resource"]["id"] == "global_concurrency")
        .unwrap();
    w.dispatch("settings.update",json!({"command_id":"scheduler-quota","preconditions":[guard],"payload":{"global_concurrency":32}})).unwrap();
    let mut engines = Vec::new();
    for n in 0..12 {
        let pid = create(&w, &format!("Scheduler project {n}"));
        let engine = w.project_engine(Some(&pid)).unwrap();
        crate::test_runtime::queue_conversation(&engine, &pid);
        engines.push(engine);
    }
    // A round has at most eight project visits and a time budget checked
    // between project stages. All twelve must progress over later rounds.
    w.tick_fixture(|| false).unwrap();
    let started = engines
        .iter()
        .filter(|engine| engine.conversation_running().unwrap() > 0)
        .count();
    assert!(started > 0 && started <= 8, "{started}");
    for _ in 0..24 {
        if engines
            .iter()
            .all(|engine| engine.conversation_running().unwrap() > 0)
        {
            break;
        }
        w.tick_fixture(|| false).unwrap();
    }
    assert!(
        engines
            .iter()
            .all(|engine| engine.conversation_running().unwrap() > 0),
        "scheduler facts: {:?}",
        engines
            .iter()
            .map(|engine| {
                let s = engine.store.snapshot().unwrap();
                (
                    engine.store.project_id(),
                    s.turns
                        .iter()
                        .map(|t| (t.status, t.revision))
                        .collect::<Vec<_>>(),
                    s.executions
                        .iter()
                        .map(|e| (e.status, e.writer_revoked))
                        .collect::<Vec<_>>(),
                    engine.store.scheduling_hints().unwrap(),
                )
            })
            .collect::<Vec<_>>()
    );
    assert!(w.scheduler_next.load(Ordering::Relaxed) > 0);
    // IdleHarness is a test-only protocol port; no native worker was started.
}
#[cfg(feature = "builtin-engineering")]
#[test]
fn injected_providers_are_shared_after_opening_another_project() {
    let dir = tempfile::tempdir().unwrap();
    let providers = crate::test_runtime::adapters();
    let harness = providers.harness.clone();
    let w = Workspace::open_with_adapters(dir.path(), providers).unwrap();
    let mut engines = vec![];
    for title in ["A", "B"] {
        let pid = w
            .dispatch(
                "project.create",
                json!({"command_id":id(),"payload":{"title":title}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let e = w.project_engine(Some(&pid)).unwrap();
        let (_, tid) = crate::test_runtime::queue_conversation(&e, &pid);
        for _ in 0..4 {
            if e.conversation_running().unwrap() > 0 {
                break;
            }
            w.tick_fixture(|| false).unwrap();
        }
        assert!(
            e.store.snapshot().unwrap().turns.iter().any(|t| t.id == tid
                && [TurnStatus::Dispatching, TurnStatus::Running].contains(&t.status))
        );
        engines.push(e);
    }
    for e in engines {
        assert!(Arc::ptr_eq(&e.harness, &harness));
    }
}
#[cfg(feature = "builtin-engineering")]
#[test]
fn switching_keeps_inactive_native_conversation_and_shared_quota() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
    w.global.set_concurrency(1).unwrap();
    let mut engines = vec![];
    for title in ["A", "B"] {
        let pid = w
            .dispatch(
                "project.create",
                json!({"command_id":id(),"payload":{"title":title}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let e = w.project_engine(Some(&pid)).unwrap();
        crate::test_runtime::queue_conversation(&e, &pid);
        w.tick_fixture(|| false).unwrap();
        engines.push(e);
    }
    assert_eq!(engines[0].conversation_running().unwrap(), 1);
    assert_eq!(engines[1].conversation_running().unwrap(), 0);
    assert_eq!(
        engines[1].store.snapshot().unwrap().turns[0].status,
        TurnStatus::Queued
    );
}
#[test]
fn project_owned_role_has_one_global_history_and_multiple_project_visibility() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
    let one = create(&w, "One");
    let two = create(&w, "Two");
    let other = create(&w, "Other");
    let role=w.dispatch("role.create",json!({"command_id":id(),"payload":{"name":"Shared specialist","scope":format!("project:{one}"),"data":{"instructions":"# Shared duty","visibility":{"kind":"projects","project_ids":[one,two]}}}})).unwrap();
    for pid in [&one, &two, &other] {
        read_project(&w, pid);
        let roles = w
            .dispatch(
                "query.roles",
                json!({"local":true,"project_id":pid,"limit":100}),
            )
            .unwrap();
        assert_eq!(
            roles["records"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["id"] == role["id"]),
            pid != &other
        );
    }
    let revised=w.dispatch("role.revise",json!({"command_id":id(),"target":role["id"],"expected_revision":role["revision"],"payload":{"name":"Narrowed specialist","data":{"instructions":"# Shared duty v2","visibility":{"kind":"projects","project_ids":[one]}}}})).unwrap();
    read_project(&w, &two);
    let roles = w
        .dispatch(
            "query.roles",
            json!({"local":true,"project_id":two,"include_history":true,"limit":100}),
        )
        .unwrap();
    assert!(
        roles["records"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["definition_id"] == role["definition_id"])
    );
    let global = w.global.snapshot().unwrap();
    assert_eq!(
        global
            .governance
            .iter()
            .filter(|r| r.r#type == "role" && json!(r.definition_id) == role["definition_id"])
            .count(),
        2
    );
    assert_eq!(
        global
            .configuration(revised["id"].as_str().unwrap())
            .unwrap()
            .scope,
        Scope::project(one)
    );
}
#[cfg(feature = "builtin-engineering")]
#[test]
fn composition_preserves_separate_harness_and_sandbox_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
    w.install_software_domain();
    let pid = create(&w, "Permission references");
    let create_resource = |method: &str, payload: Value| {
        w.dispatch(method, json!({"command_id":id(),"payload":payload}))
            .unwrap()
    };
    let harness = create_resource(
        "harness.create",
        json!({"name":"Explicit pinned Harness","model_providers":["builtin-model-provider-openai:1"],"data":w.project_engine(Some(&pid)).unwrap().store.snapshot().unwrap().configuration("builtin-harness-codex-managed:2").unwrap().data}),
    );
    let capability = create_resource(
        "capability.create",
        json!({"name":"Explicit capability","model_ref":DEFAULT_MODEL_ID,"harness_ref":harness["id"],"tools":[DEFAULT_NATIVE_TOOL_ID],"skills":[],"data":{}}),
    );
    let agent = create_resource(
        "agent.create",
        json!({"name":"Permission pair","role_ref":default_role_id("analyst"),"capability_ref":capability["id"],"data":{}}),
    );
    let e = w.project_engine(Some(&pid)).unwrap();
    w.sync_configuration(&e).unwrap();
    let mut command = Command {
        command_id: id(),
        target: Some(pid),
        expected_revision: Some(1),
        payload: json!({"agent":agent["id"]}),
    };
    e.resolve_session_composition(
        &crate::test_runtime::ResourceFixture {
            store: w.global.as_ref(),
        },
        &mut command,
    )
    .unwrap();
    assert!(command.payload.get("permission_overrides").is_none());
    let state = e.store.snapshot().unwrap();
    state.resolve_agent(agent["id"].as_str().unwrap()).unwrap();
    assert!(permission_selection(&state).ok().is_some());
}
#[cfg(feature = "builtin-engineering")]
#[test]
fn role_revisions_do_not_change_agents_pinned_to_the_previous_source() {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
    w.install_software_domain();
    let one = create(&w, "Visible");
    let two = create(&w, "Frozen");
    let e = w.project_engine(Some(&two)).unwrap();
    crate::test_runtime::configure_project(&e, &two);
    let rev_two = e.store.project_metadata().unwrap().revision;
    let defaults = w
        .dispatch("query.configuration_defaults", json!({"project_id":two}))
        .unwrap();
    w.dispatch(
        "workflow.start",
        json!({
            "project_id":two,"command_id":"frozen-workflow","target":two,"expected_revision":rev_two,
            "payload":{
                "orchestration":{"mode":"manual"},
                "workflow_ref":defaults["workflow_ref"],
                "role_agent_bindings":defaults["role_agent_bindings"],
                "inputs":{"feature":{"title":"Frozen","initial_requirement":"Keep the original role binding."}}
            }
        }),
    )
    .unwrap();
    let fid = two.as_str();
    let frozen = json!(e.store.snapshot().unwrap().frozen_test_plan(fid).unwrap());
    w.dispatch("role.revise",json!({"command_id":id(),"target":default_role_id("analyst"),"expected_revision":1,"payload":{"name":"Narrow analyst","data":{"instructions":"# Narrow responsibility","visibility":{"kind":"projects","project_ids":[one]}}}})).unwrap();
    w.sync_configuration(&e).unwrap();
    assert_eq!(e.project_configuration_status().unwrap()["ready"], true);
    let mut command = Command {
        command_id: id(),
        target: Some(two.clone()),
        expected_revision: Some(2),
        payload: json!({"agent":default_configured_agent_id("analyst")}),
    };
    assert!(
        e.resolve_session_composition(
            &crate::test_runtime::ResourceFixture {
                store: w.global.as_ref(),
            },
            &mut command,
        )
        .inspect_err(|error| eprintln!("compose failed: {error:?}"))
        .is_ok()
    );
    let payload = json!({"name":"Continuation instance","scope":format!("project:{two}"),"agent_revision_id":default_configured_agent_id("analyst")});
    assert!(
        e.execute(
            "agent.instance.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: payload.clone()
            }
        )
        .is_ok()
    );
    let mut payload = payload;
    payload["frozen_feature_id"] = json!(fid);
    let error = e
        .execute(
            "agent.instance.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload,
            },
        )
        .unwrap_err();
    assert!(error.message.contains("冻结"), "{error}");
    assert_eq!(
        json!(e.store.snapshot().unwrap().frozen_test_plan(fid).unwrap()),
        frozen
    );
}

#[cfg(feature = "builtin-engineering")]
use crate::test_runtime as runtime;
#[cfg(feature = "builtin-engineering")]
#[path = "../../../../tests/support/peers.rs"]
mod peers;

#[cfg(feature = "builtin-engineering")]
#[test]
fn v20_host_routes_native_tools_and_reopens_the_same_channel() {
    let dir = tempfile::tempdir().unwrap();
    let mut providers = runtime::adapters();
    providers.harness = Arc::new(peers::Peers::default());
    let w = Workspace::open_with_adapters(dir.path(), providers).unwrap();
    w.install_software_domain();
    let project = create(&w, "Peer collaboration");
    let e = w.project_engine(Some(&project)).unwrap();
    let (a, b) = paired_sessions(&w, &e, &project);
    let payload = json!({"peer_session_id":b,"expires_at":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64+3600000,"budget":{"max_messages":8,"max_bytes":4096,"allow_delegation":true,"max_turns":4}});
    let grant = json!({"project_id":project,"command_id":id(),"target":a,"expected_revision":0,"payload":payload});
    w.dispatch("agent.channel.configure", grant).unwrap();
    let send = |kind: &str, text: &str| {
        let revision = e
            .store
            .snapshot()
            .unwrap()
            .sessions
            .iter()
            .find(|s| s.id == a)
            .unwrap()
            .revision;
        let request = Command {
            target: Some(a.clone()),
            expected_revision: Some(revision),
            ..peers::cmd(
                json!({"input":json!({"message":{"message_id":id(),"text":text,"kind":kind}}).to_string(),"client_message_id":id()}),
            )
        };
        let actor = RequestOrigin::Fixture
            .context(Some(project.clone()))
            .unwrap();
        e.execute_in_context("conversation.send", request, &actor)
            .unwrap();
    };
    send("question", "Help");
    for _ in 0..16 {
        w.tick_fixture(|| false).unwrap();
        let state = e.store.snapshot().unwrap();
        if state.turns.len() == 4
            && state
                .turns
                .iter()
                .all(|t| t.status == TurnStatus::Completed)
        {
            break;
        }
    }
    let q = json!({"project_id":project,"session_id":a});
    let view = w.dispatch("query.agent_messages", q.clone()).unwrap();
    assert_eq!(
        view["data"]["channel"]["messages"][1]["message"]["kind"],
        "answer",
        "{view}: {:?}",
        e.store
            .snapshot()
            .unwrap()
            .turns
            .iter()
            .map(|t| t.status)
            .collect::<Vec<_>>()
    );
    let detail = json!({"project_id":project,"id":b});
    let history = w.dispatch("query.session", detail.clone()).unwrap();
    assert!(
        history["session"]["runtime_binding"]["agent_configuration"]["tool_revisions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "builtin-tool-agent-message:1")
    );
    assert!(history["events"].as_array().unwrap().iter().any(|v| {
        v["deduplication_key"]
            .as_str()
            .is_some_and(|k| k.starts_with("input:agent-mail:"))
    }));
    assert!(
        w.dispatch_method("query.session", detail.clone(), None, RequestOrigin::Client)
            .is_err()
    );
    assert!(
        w.dispatch_method(
            "query.session",
            detail,
            None,
            RequestOrigin::DomainFrame("unrelated")
        )
        .is_err()
    );
    // An installed domain can normally cancel its project's turns but cannot
    // interrupt work accepted under someone else's communication grant.
    send("delegate", "hold");
    let active = (0..32)
        .find_map(|_| {
            peers::step(&e);
            e.store.snapshot().unwrap().turns.into_iter().find(|t| {
                t.session_id == b
                    && t.status == TurnStatus::Running
                    && t.consumed
                    && t.input.contains("accepted_delegation")
            })
        })
        .expect("the accepted worker must have consumed its input");
    let view = w.dispatch("query.agent_messages", q.clone()).unwrap();
    assert_eq!(
        view["data"]["channel"]["messages"][3]["admitted_turn"],
        active.id
    );
    let epoch = w
        .domain_packages()
        .unwrap()
        .active_epoch()
        .unwrap()
        .unwrap();
    let cancel = || json!({"project_id":project,"command_id":id(),"target":active.id,"expected_revision":active.revision,"payload":{}});
    let mut attempted = cancel();
    attempted["domain_epoch"] = json!(epoch);
    let denied = w
        .dispatch_http_rpc(
            "conversation.cancel",
            attempted,
            RequestOrigin::DomainFrame("software-development"),
        )
        .err()
        .expect("a non-member must not be able to cancel");
    assert_eq!(denied.code, "permission_denied");
    let cancelled = || {
        e.store
            .snapshot()
            .unwrap()
            .turns
            .iter()
            .find(|t| t.id == active.id)
            .unwrap()
            .cancel_requested
    };
    assert!(!cancelled());
    w.dispatch("conversation.cancel", cancel()).unwrap();
    assert!(cancelled());
    drop(e);
    drop(w);
    let reopened = Workspace::open_with_adapters(dir.path(), runtime::adapters()).unwrap();
    assert_eq!(reopened.dispatch("query.agent_messages", q).unwrap(), view);
}

#[cfg(feature = "builtin-engineering")]
#[test]
fn t08_one_available_slot_rotates_across_two_projects_despite_a_persistent_head_failure() {
    use ports::ConversationObservation as O;
    #[derive(Default)]
    struct Immediate(std::sync::Mutex<Vec<(Id, Id)>>);
    impl ports::Harness for Immediate {
        fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
            ports::Harness::open_session(&crate::test_runtime::IdleHarness, r)
        }
        fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
            self.0
                .lock()
                .unwrap()
                .push((r.turn.project_id.clone(), r.turn.id.clone()));
            Ok(())
        }
        fn poll_session(&self, s: &Session) -> Result<Vec<O>> {
            let turn = self.0.lock().unwrap().last().unwrap().1.clone();
            Ok(vec![
                O::Admitted {
                    turn: turn.clone(),
                    message: None,
                    external_turn: Some(s.id.clone()),
                },
                O::Consumed {
                    turn: turn.clone(),
                    message: None,
                },
                O::Terminal {
                    turn,
                    outcome: ports::ProviderTerminal::Completed,
                    reason: "ok".into(),
                    quiescent: true,
                },
            ])
        }
        fn stop_session(
            &self,
            _: &Session,
            execution: &RuntimeExecution,
        ) -> Result<ports::WorkerStop> {
            Ok(ports::WorkerStop {
                operation_id: execution.operation_id.clone(),
                writer_revoked: true,
                mode: "fixture".into(),
                requires_successor: false,
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let mut providers = crate::test_runtime::adapters();
    let harness = Arc::new(Immediate::default());
    providers.harness = harness.clone();
    let w = Workspace::open_with_adapters(dir.path(), providers).unwrap();
    w.global.set_concurrency(1).unwrap();
    let mut engines = Vec::new();
    let mut blocked = String::new();
    for title in ["A", "B"] {
        let pid = create(&w, title);
        let e = w.project_engine(Some(&pid)).unwrap();
        for i in 0..10 {
            let agent = if i % 2 == 0 {
                crate::test_runtime::shipped("software-development.agent-gpt-6-2-sol-analyst")
            } else {
                crate::test_runtime::shipped("software-development.agent-gpt-6-2-sol-developer")
            };
            let bad = title == "A" && i == 0;
            let (_, turn) =
                crate::test_runtime::queue_conversation_for_agent(&e, &pid, agent, |_, binding| {
                    if bad {
                        binding.installation.artifact = RuntimeArtifact::OciImage {
                            reference: "unavailable".into(),
                        };
                    }
                    Ok(())
                });
            if bad {
                blocked = turn;
            }
        }
        engines.push(e);
    }
    let mut offered = 0;
    let mut waits = 0;
    let mut offers = Vec::new();
    for _ in 0..80 {
        if engines
            .iter()
            .all(|e| e.conversation_running().unwrap() == 0)
        {
            offered += 1;
        }
        if let Err(err) = w.tick_fixture(|| false) {
            assert!(format!("{err:?}").contains("讨论需要固定镜像"), "{err:?}");
            waits += 1;
            offers.push(engines[0].store.project_id().unwrap());
        }
        let starts = harness.0.lock().unwrap();
        if offers.len() < waits + starts.len() {
            offers.push(starts.last().unwrap().0.clone());
        }
        drop(starts);
        assert!(
            engines
                .iter()
                .map(|e| e.conversation_running().unwrap())
                .sum::<usize>()
                <= 1
        );
        if harness.0.lock().unwrap().len() == 19 {
            break;
        }
    }
    let starts = harness.0.lock().unwrap();
    eprintln!("T08 available={offered} unavailable={waits} starts={starts:?}");
    assert!(offered <= 40 && waits >= 1);
    assert_eq!(starts.len(), 19);
    assert_eq!(
        starts
            .iter()
            .map(|(_, id)| id)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        19
    );
    assert!(!starts.iter().any(|(_, id)| id == &blocked));
    // Include the project that used its offer on the blocked turn.
    assert_eq!(offers.len(), 20);
    assert!(offers.windows(2).all(|w| w[0] != w[1]), "{offers:?}");
    for e in engines {
        let state = e.store.snapshot().unwrap();
        for turn in state.turns.iter().filter(|t| t.id != blocked) {
            let proof = state
                .governance
                .iter()
                .find(|g| g.r#type == "conversation_open_intent" && g.definition_id == turn.id)
                .unwrap();
            assert_eq!(proof.data["started_at"], json!(turn.started));
            assert!(proof.data["admission"]["window_pending"].as_u64().unwrap() > 0);
        }
    }
}

#[cfg(feature = "builtin-engineering")]
fn paired_sessions(w: &Workspace, e: &Engine, project: &str) -> (Id, Id) {
    let add = |method: &str, payload: Value| {
        w.dispatch(
            method,
            json!({"project_id":project,"command_id":id(),"payload":payload}),
        )
        .unwrap_or_else(|e| panic!("{method} {e:?}"))["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let capability = add(
        "capability.create",
        json!({"name":"Bilateral","model_ref":DEFAULT_MODEL_ID,"harness_ref":"builtin-harness-codex-managed:2","tools":["builtin-tool-agent-message:1"],"skills":[],"spec_refs":[],"data":{}}),
    );
    let peer = |role: &str| {
        let agent = add(
            "agent.create",
            json!({"name":role,"role_ref":default_role_id(role),"capability_ref":capability,"data":{}}),
        );
        let instance = add(
            "agent.instance.create",
            json!({"name":role,"agent_revision_id":agent,"scope":format!("project:{project}"),"project_id":project}),
        );
        w.sync_configuration(e).unwrap();
        peers::queue_peer(e, project, &agent, &instance, w.global.as_ref())
    };
    let (a, b) = (peer("analyst"), peer("architect"));
    peers::settle(e);
    (a, b)
}
#[cfg(feature = "builtin-engineering")]
#[test]
fn x08_two_local_projects_require_matching_agreements_and_review_x16_x17() {
    let dir = tempfile::tempdir().unwrap();
    let mut providers = runtime::adapters();
    providers.harness = Arc::new(peers::Peers::default());
    let w = Workspace::open_with_adapters(dir.path(), providers).unwrap();
    w.install_software_domain();
    let addresses = ["first", "second"].map(|name| {
        let project = create(&w, name);
        let e = w.project_engine(Some(&project)).unwrap();
        let (a, b) = paired_sessions(&w, &e, &project);
        let sid = if name == "first" { a } else { b };
        let state = e.store.snapshot().unwrap();
        let session = state.sessions.iter().find(|s| s.id == sid).unwrap();
        let agent = session
            .runtime_binding
            .as_ref()
            .unwrap()
            .agent_configuration
            .as_ref()
            .unwrap();
        PeerAddress {
            host: format!("project/{project}"),
            project_id: project,
            session_id: sid,
            agent_revision_id: agent.agent_revision_id.clone(),
            agent_instance_id: agent.agent_instance_id.clone(),
        }
    });
    let deadline = devdesk_core::extension_runtime::now() + 120_000;
    for n in [0, 1] {
        let (me, other) = (&addresses[n], &addresses[1 - n]);
        let mut open = json!({"project_id":me.project_id,"target":me.session_id,"command_id":id(),"expected_revision":0,
            "payload":{"peer_session_id":other.session_id,"expires_at":deadline,"remote":{"peer":other},
            "local_allocation":{"agent_steps":1+n,"tool_steps":0,"human_decisions":1},
            "contract":{"goal":"Draft summary","version":1,"acceptance":"Verified summary","deliverables":["summary"],"allowed_effects":[],"deadline":deadline},
            "budget":{"max_messages":8,"max_turns":5,"max_bytes":8192,"allow_delegation":true}}});
        let bad = open.clone();
        open["payload"]["contract"]["deadline"] = json!(deadline + 1);
        assert!(w.dispatch("agent.channel.configure", open).is_err());
        w.dispatch("agent.channel.configure", bad).unwrap();
    }
    let me = &addresses[0];
    let e = w.project_engine(Some(&me.project_id)).unwrap();
    let q = json!({"project_id":me.project_id,"session_id":me.session_id});
    let read = || w.dispatch("query.agent_messages", q.clone()).unwrap();
    let snapshot = e.store.snapshot().unwrap();
    let session = snapshot
        .sessions
        .iter()
        .find(|s| s.id == me.session_id)
        .unwrap();
    let request = Command {
        target: Some(me.session_id.clone()),
        expected_revision: Some(session.revision),
        ..peers::cmd(
            json!({"input":json!({"message":{"message_id":id(),"text":"Draft summary","kind":"delegate"}}).to_string(),"client_message_id":id()}),
        )
    };
    e.execute_in_context(
        "conversation.send",
        request,
        &RequestOrigin::Fixture
            .context(Some(me.project_id.clone()))
            .unwrap(),
    )
    .unwrap();
    for _ in 0..32 {
        w.tick_fixture(|| false).unwrap();
        if read()["delegations"][0]["status"] == "delivered" {
            break;
        }
    }
    let state = read();
    let item = &state["delegations"][0];
    assert_eq!(item["status"], "delivered", "{state}");
    assert_eq!(state["data"]["local_allocation"]["agent_steps"], 1);
    assert!(item["acceptance_id"].is_string());
    let mut review = json!({"project_id":me.project_id,"target":me.session_id,"command_id":id(),"expected_revision":state["revision"],
        "payload":{"result_review":{"message_id":item["result_id"],"digest":"wrong","accepted":true,"reason":"Reviewed"}}});
    assert!(
        w.dispatch("agent.channel.configure", review.clone())
            .is_err()
    );
    review["payload"]["result_review"]["digest"] = item["result_digest"].clone();
    w.dispatch("agent.channel.configure", review).unwrap();
    assert_eq!(read()["delegations"][0]["status"], "signed");
    let mut audit = q.clone();
    audit["view"] = json!("audit");
    audit["compare"] = json!({"binding":state["data"]["binding"],"id":item["result_id"],"digest":item["result_digest"]});
    let page = w.dispatch("query.agent_messages", audit.clone()).unwrap();
    assert_eq!(page["audit"]["comparison"]["receipt_recorded"], true);
    assert!(page.get("data").is_none() && !page.to_string().contains("Draft summary"));
    audit["compare"]["digest"] = json!("wrong");
    assert!(w.dispatch("query.agent_messages", audit).is_err());

    let local = |side: usize| {
        w.dispatch("query.agent_messages",json!({"project_id":addresses[side].project_id,"session_id":addresses[side].session_id})).unwrap()
    };
    let share = |side: usize, body: Value| {
        w.dispatch(
            "agent.channel.configure",
            json!({"project_id":addresses[side].project_id,"target":addresses[side].session_id,
        "expected_revision":local(side)["revision"],"command_id":id(),"payload":{"learning":body}}),
        )
    };
    let send = |side: usize, body: Value| {
        let prior = local(1 - side)["suggestions"].as_array().unwrap().len();
        share(side, body).unwrap();
        for _ in 0..12 {
            w.tick_fixture(|| false).unwrap();
            let page = local(1 - side);
            if page["suggestions"][prior]["incoming"] == true {
                return page["suggestions"][prior].clone();
            }
        }
        panic!("对端没有收到改进事件");
    };
    let offer = json!({"action":"offer","result_id":item["result_id"],"result_digest":item["result_digest"],
        "issue":"Unclear acceptance","obligation":"review","difference":"Require a written acceptance summary","scope":"reports"});
    let mut wrong = offer.clone();
    wrong["hidden_cases"] = json!(["do not share"]);
    assert!(share(0, wrong).is_err());
    let rejected = send(0, offer.clone());
    let reply = |action: &str, source: &Value| json!({"action":action,"offer_id":source["id"],"digest":source["digest"],"reason":"Local decision"});
    assert_eq!(
        send(1, reply("reject", &rejected))["record"]["action"],
        "reject"
    );
    assert!(share(1, reply("evaluate", &rejected)).is_err());
    let accepted = send(0, offer);
    assert_eq!(
        send(1, reply("evaluate", &accepted))["record"]["action"],
        "evaluate"
    );
    assert!(share(1,json!({"action":"feedback","offer_id":accepted["id"],"digest":accepted["digest"],"request_id":"missing"})).is_err());
    assert_eq!(
        send(0, reply("withdraw", &accepted))["record"]["action"],
        "withdraw"
    );
    assert!(!local(1)["suggestions"].to_string().contains("hidden_cases"));
    assert_eq!(read()["delegations"][0]["status"], "signed");
}

/// A redeploy: the running turn finishes, nothing new starts, and the next Host goes on
/// with what was queued.
#[cfg(feature = "builtin-engineering")]
#[test]
fn a_drained_host_lets_running_turns_finish_and_leaves_the_queue_to_its_successor() {
    use ports::ConversationObservation as Observed;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    #[derive(Default)]
    struct Slow {
        dispatched: AtomicUsize,
        finish: AtomicBool,
        turns: Mutex<BTreeMap<String, String>>,
    }
    impl ports::Harness for Slow {
        fn open_session(&self, request: &ports::SessionStart) -> Result<ports::SessionReceipt> {
            ports::Harness::open_session(&crate::test_runtime::IdleHarness, request)
        }
        fn dispatch_turn(&self, request: &ports::TurnDispatch) -> Result<()> {
            self.dispatched.fetch_add(1, Ordering::SeqCst);
            let mut turns = self.turns.lock().unwrap();
            turns.insert(request.session.id.clone(), request.turn.id.clone());
            Ok(())
        }
        fn poll_session(&self, session: &Session) -> Result<Vec<Observed>> {
            if !self.finish.load(Ordering::SeqCst) {
                return Ok(vec![]);
            }
            let Some(turn) = self.turns.lock().unwrap().remove(&session.id) else {
                return Ok(vec![]);
            };
            Ok(vec![
                Observed::Admitted {
                    turn: turn.clone(),
                    message: Some(id()),
                    external_turn: Some(id()),
                },
                Observed::Consumed {
                    turn: turn.clone(),
                    message: None,
                },
                Observed::Terminal {
                    turn,
                    outcome: ports::ProviderTerminal::Completed,
                    reason: "fixture".into(),
                    quiescent: true,
                },
            ])
        }
        fn stop_session(
            &self,
            _: &Session,
            execution: &RuntimeExecution,
        ) -> Result<ports::WorkerStop> {
            Ok(ports::WorkerStop {
                operation_id: execution.operation_id.clone(),
                writer_revoked: true,
                mode: "drain-test".into(),
                requires_successor: true,
            })
        }
        fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
            Ok(())
        }
        fn session_log(&self, _: &RuntimeExecution) -> Result<Option<String>> {
            Ok(Some("synthetic drain protocol".into()))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let harness = Arc::new(Slow::default());
    let open = || {
        let mut providers = crate::test_runtime::adapters();
        providers.harness = harness.clone();
        Workspace::open_with_adapters(dir.path(), providers).unwrap()
    };
    let w = open();
    let project = create(&w, "A");
    let engine = w.project_engine(Some(&project)).unwrap();
    crate::test_runtime::queue_conversation(&engine, &project);
    for _ in 0..4 {
        w.tick_fixture(|| false).unwrap();
    }
    assert_eq!(harness.dispatched.load(Ordering::SeqCst), 1);
    let global = w.initialize_global_discussion().unwrap();
    crate::test_runtime::queue_conversation_for_agent(
        &global,
        devdesk_domain::GLOBAL_DISCUSSION_NAMESPACE,
        "builtin-devdesk-agent-assistant-pi-glm-5-3-flash:1",
        |_, _| Ok(()),
    );
    for _ in 0..4 {
        w.tick_fixture(|| false).unwrap();
    }
    let writer = w.enter_writer().unwrap();
    assert!(w.set_draining(true));
    assert!(w.enter_writer().is_none());
    assert_eq!(w.drain_status().unwrap()["active_writers"], 1);
    drop(writer);
    assert!(!w.set_draining(true), "a repeated request changes nothing");
    crate::test_runtime::queue_conversation(&engine, &project);
    for _ in 0..4 {
        w.tick_fixture(|| false).unwrap();
    }
    let busy = w.drain_status().unwrap();
    assert_eq!(busy["idle"], false, "{busy}");
    assert!(busy.get("active_writers").is_none(), "{busy}");
    let running = busy["running"].as_array().unwrap();
    assert_eq!(running.len(), 2, "{busy}");
    assert!(running.iter().any(|r| r["project_id"] == project));
    assert!(
        running
            .iter()
            .any(|r| r["project_id"] == devdesk_domain::GLOBAL_DISCUSSION_NAMESPACE)
    );
    harness.finish.store(true, Ordering::SeqCst);
    for _ in 0..8 {
        w.tick_fixture(|| false).unwrap();
    }
    let done = w.drain_status().unwrap();
    assert_eq!(done["idle"], true, "{done}");
    assert_eq!(harness.dispatched.load(Ordering::SeqCst), 2);
    drop(global);
    let turns = engine.store.snapshot().unwrap().turns;
    let count = |status| turns.iter().filter(|turn| turn.status == status).count();
    assert_eq!(count(TurnStatus::Completed), 1, "{turns:?}");
    assert_eq!(count(TurnStatus::Queued), 1);
    w.stop_owned_runtime().unwrap();
    drop((engine, w));

    let w = open();
    let engine = w.project_engine(Some(&project)).unwrap();
    assert_eq!(w.drain_status().unwrap()["draining"], false);
    for _ in 0..8 {
        w.tick_fixture(|| false).unwrap();
    }
    assert_eq!(harness.dispatched.load(Ordering::SeqCst), 3);
    let turns = engine.store.snapshot().unwrap().turns;
    assert!(
        turns
            .iter()
            .all(|turn| turn.status == TurnStatus::Completed),
        "{turns:?}"
    );
}
