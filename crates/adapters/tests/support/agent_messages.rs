//! Two native workers, a real SQLite project and real tool admission. The
//! deterministic harness substitutes only the provider, never the mailbox.
use super::*;
#[path = "../../../../tests/support/peers.rs"]
mod peers;
use peers::*;
fn paired(e: &Engine, project: &str) -> (String, String) {
    role_pair(e, project, "architect")
}
fn role_pair(e: &Engine, project: &str, recipient: &str) -> (String, String) {
    let capability=e.execute("capability.create",cmd(json!({"name":"Peer","model_ref":"builtin-model-gpt-6-2-sol-high:1","harness_ref":"builtin-harness-codex-managed:2","tools":["builtin-tool-agent-message:1"],"skills":[],"spec_refs":[],"data":{}}))).unwrap();
    let open = |role: &str| {
        let agent=e.execute("agent.create",cmd(json!({"name":role,"role_ref":format!("software-development.role-{role}:2"),"capability_ref":capability["id"],"data":{}}))).unwrap();
        let instance=e.execute("agent.instance.create",cmd(json!({"name":role,"agent_revision_id":agent["id"],"scope":format!("project:{project}"),"project_id":project}))).unwrap();
        queue_peer(
            e,
            project,
            agent["id"].as_str().unwrap(),
            instance["id"].as_str().unwrap(),
            e.store.as_ref(),
        )
    };
    (open("analyst"), open(recipient))
}
fn principal(project: &str, name: &str, role: ProjectRole) -> InvocationContext {
    InvocationContext::project_principal(
        name.into(),
        ProjectGrant {
            project_id: project.into(),
            role,
            version: 1,
        },
    )
    .unwrap()
}
fn open(e: &Engine, project: &str, a: &str, b: &str) -> InvocationContext {
    let operator =
        InvocationContext::operator(Some(project.into()), "local-engine".into(), "local_engine");
    let command = Command {
        target: Some(a.into()),
        expected_revision: Some(0),
        ..cmd(
            json!({"peer_session_id":b,"expires_at":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64+3600000,"budget":{"max_messages":16,"max_bytes":4096,"allow_delegation":true,"max_turns":8}}),
        )
    };
    for role in [ProjectRole::Auditor, ProjectRole::Operator] {
        let restricted = principal(project, "restricted", role);
        let denied = e
            .execute_in_context("agent.channel.configure", command.clone(), &restricted)
            .unwrap_err();
        assert_eq!(denied.code, "permission_denied");
    }
    let result = e
        .execute_in_context("agent.channel.configure", command.clone(), &operator)
        .unwrap();
    assert_eq!(
        result,
        e.execute_in_context("agent.channel.configure", command, &operator)
            .unwrap()
    );
    operator
}
fn create(dir: &std::path::Path, harness: &Arc<Peers>) -> Engine {
    let mut e = engine_with_store(dir, SqliteStore::open_fixture(dir).unwrap());
    e.harness = harness.clone();
    e
}
#[test]
fn v20_native_workers_consult_delegate_and_refuse_without_manager() {
    let dir = tempfile::tempdir().unwrap();
    let peers = Arc::new(Peers::default());
    let e = create(dir.path(), &peers);
    e.execute("project.create", cmd(json!({"title":"Two peers"})))
        .unwrap();
    let project = e.store.project_id().unwrap();
    let (a, b) = paired(&e, &project);
    settle(&e);
    let operator = open(&e, &project, &a, &b);
    let query = json!({"project_id":project,"session_id":a});
    let read = || {
        e.query_agent_messages(&query, &operator).unwrap()["data"]["channel"]["messages"].clone()
    };
    assert!(
        e.query_agent_messages(
            &query,
            &principal(&project, "stranger", ProjectRole::Operator)
        )
        .is_err()
    );
    assert!(
        e.query_agent_messages(&query, &principal(&project, "audit", ProjectRole::Auditor))
            .is_ok()
    );
    say(
        &e,
        &a,
        json!({"message":{"message_id":"q1","kind":"question","text":"can you help?"}}),
    );
    settle(&e);
    assert_eq!(
        read()[1]["message"]["kind"],
        "answer",
        "{:?}",
        peers.replies.lock().unwrap()
    );
    assert_eq!(e.store.snapshot().unwrap().turns.len(), 4);
    for (id, task) in [("d1", "do this"), ("d2", "decline")] {
        say(
            &e,
            &a,
            json!({"message":{"message_id":id,"kind":"delegate","text":task}}),
        );
        settle(&e);
    }
    let messages = read();
    assert_eq!(messages[3]["message"]["kind"], "accept");
    assert_eq!(messages[4]["message"]["kind"], "result");
    assert_eq!(messages[4]["turn_id"], messages[3]["admitted_turn"]);
    assert_eq!(messages[6]["message"]["text"], "outside my expertise");
    say(&e, &a, json!({}));
    settle(&e);
    let replies = peers.replies.lock().unwrap();
    assert!(replies.iter().all(|r| r.success));
    assert_eq!(
        replies.last().unwrap().structured_content.as_ref().unwrap()["channel"]["messages"],
        messages
    );
    let s = e.store.snapshot().unwrap();
    assert_eq!(
        s.governance
            .iter()
            .filter(|r| r.r#type == "agent_message_delivery" && r.data["work"] == true)
            .count(),
        1
    );
    assert!(!s.governance.iter().any(|r| r.r#type == "workflow_instance"));
    assert!(e.require_peer_authority(&a, None).is_err());
    assert!(
        e.require_peer_authority(
            &a,
            Some(&InvocationContext::domain_frame(
                Some(project.clone()),
                "untrusted".into()
            ))
        )
        .is_err()
    );
    assert!(e.require_peer_authority(&b, Some(&operator)).is_ok());
    for method in ["query.history", "query.tool_calls"] {
        let view = e
            .query(
                method,
                &json!({"project_id":project,"include_tool_calls":true}),
                1,
            )
            .unwrap()
            .to_string();
        assert!(view.contains("metadata_only") && !view.contains("outside my expertise"));
    }
    for (kind, items) in serde_json::to_value(&s).unwrap().as_object().unwrap() {
        for row in items
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r.to_string().contains("outside my expertise"))
        {
            let result = e.manager_knowledge(
                "project.record.read",
                &project,
                &json!({"kind":kind,"id":row["id"]}),
            );
            assert_eq!(
                result.unwrap_err().code,
                "permission_denied",
                "leaky {kind} {}",
                row["type"]
            );
        }
    }
    for artifact in &s.artifacts {
        assert_eq!(
            e.manager_knowledge(
                "project.artifact.read",
                &project,
                &json!({"id":artifact.id})
            )
            .unwrap_err()
            .code,
            "permission_denied",
            "{}",
            artifact.relative_path
        );
    }
    assert!(
        e.manager_knowledge(
            "project.record.read",
            &project,
            &json!({"kind":"projects","id":project})
        )
        .is_ok()
    );
}

fn prepare(dir: &std::path::Path, harness: &Arc<Peers>) -> (Engine, Id, Id, Id, InvocationContext) {
    let e = create(dir, harness);
    e.execute("project.create", cmd(json!({"title":"Two peers"})))
        .unwrap();
    let project = e.store.project_id().unwrap();
    let (a, b) = paired(&e, &project);
    settle(&e);
    let grant = open(&e, &project, &a, &b);
    (e, project, a, b, grant)
}
fn pending(e: &Engine) {
    for _ in 0..12 {
        if e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "agent_channel" && r.data["status"] == "queued")
        {
            for _ in 0..8 {
                if e.conversation_running().unwrap() == 0 {
                    return;
                }
                e.tick_conversations(2).unwrap();
            }
            break;
        }
        e.tick_conversations(2).unwrap();
    }
    panic!("missing queued message")
}
fn post(e: &Engine, harness: &Peers, sid: &str, message: Value) -> ToolReceipt {
    let n = harness.replies.lock().unwrap().len();
    say(e, sid, json!({"message":message}));
    settle(e);
    harness.replies.lock().unwrap()[n].clone()
}
#[test]
fn v21_sender_exit_redelivery_conflict_and_material_revocation() {
    let peers = Arc::new(Peers::default());
    let ask = json!({"message_id":"retry","kind":"question","text":"ping"});
    const CHILD: &str = "DEVDESK_PEER_TEST_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let root = std::path::Path::new(&path);
        let (e, project, a, b, _) = prepare(root, &peers);
        say(&e, &a, json!({"message":ask}));
        pending(&e);
        std::fs::write(root.join("peers"), json!([project, a, b]).to_string()).unwrap();
        std::process::exit(17)
    }
    let dir = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "agent_messages::v21_sender_exit_redelivery_conflict_and_material_revocation",
        ])
        .env(CHILD, dir.path())
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(17));
    let [project, a, b]: [Id; 3] =
        serde_json::from_slice(&std::fs::read(dir.path().join("peers")).unwrap()).unwrap();
    let e = create(dir.path(), &peers);
    let ledger = || {
        e.query_agent_messages(
            &json!({"project_id":project,"session_id":b}),
            &principal(&project, "audit", ProjectRole::Auditor),
        )
        .unwrap()["data"]["channel"]["messages"]
            .clone()
    };
    let initial = ledger();
    assert_eq!(initial[0]["queued_for"], b);
    settle(&e);
    let answered = ledger();
    assert_eq!(answered[1]["message"]["kind"], "answer");
    let repeated = post(&e, &peers, &a, ask.clone());
    assert_eq!(
        repeated.structured_content.unwrap()["message_id"],
        initial[0]["id"]
    );
    let mut changed = ask.clone();
    changed["text"] = json!("new");
    assert!(!post(&e, &peers, &a, changed).success);
    assert_eq!(ledger(), answered);
    assert!(post(&e, &peers, &b, ask).success);
    assert_ne!(ledger()[0]["id"], ledger()[2]["id"]);
    let state = e.store.snapshot().unwrap();
    let material = state
        .turns
        .iter()
        .find(|t| t.session_id == a && t.input == "Native scheduler fixture")
        .unwrap();
    let mut share = json!({"message_id":"ref","kind":"question","text":"look","materials":[{"project_id":"foreign","session_id":a,"turn_id":material.id,"input_digest":material.input_digest}]});
    assert!(!post(&e, &peers, &a, share.clone()).success);
    share["materials"][0]["project_id"] = json!(project);
    say(&e, &a, json!({"message":share}));
    pending(&e);
    let revision = e
        .store
        .snapshot()
        .unwrap()
        .sessions
        .iter()
        .find(|s| s.id == a)
        .unwrap()
        .revision;
    e.execute(
        "conversation.delete_turn",
        Command {
            target: Some(a.clone()),
            expected_revision: Some(revision),
            ..cmd(json!({"turn_id":material.id,"turn_revision":material.revision}))
        },
    )
    .unwrap();
    settle(&e);
    assert!(ledger()[4]["stopped"].is_string());
    assert!(ledger()[4]["admitted_turn"].is_null());
}

#[test]
fn v21_only_original_grantor_revokes_and_stops_pending_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let peers = Arc::new(Peers::default());
    let (e, project, a, b, grant) = prepare(dir.path(), &peers);
    let query = json!({"project_id":project,"session_id":a});
    let read = || e.query_agent_messages(&query, &grant).unwrap();
    for role in [ProjectRole::Approver, ProjectRole::Service] {
        assert!(
            e.query_agent_messages(&query, &principal(&project, "other", role))
                .is_err()
        );
    }
    assert!(
        e.query_agent_messages(&query, &principal("foreign", "audit", ProjectRole::Auditor))
            .is_err()
    );
    assert!(
        e.execute(
            "conversation.send",
            Command {
                target: Some(a.clone()),
                expected_revision: Some(0),
                ..cmd(json!({"client_message_id":"agent-mail:forged","input":"forged"}))
            }
        )
        .unwrap_err()
        .message
        .contains("保留")
    );
    say(
        &e,
        &a,
        json!({"message":{"message_id":"stop","kind":"delegate","text":"task"}}),
    );
    pending(&e);
    let revoke = Command {
        target: Some(b.clone()),
        expected_revision: read()["revision"].as_u64(),
        ..cmd(json!({"revoke":true}))
    };
    let foreign = principal(&project, "other", ProjectRole::Operator);
    assert!(
        e.execute_in_context("agent.channel.configure", revoke.clone(), &foreign)
            .is_err()
    );
    e.execute_in_context("agent.channel.configure", revoke, &grant)
        .unwrap();
    settle(&e);
    assert_eq!(
        read()["data"]["channel"]["messages"][0]["stopped"],
        "revoked"
    );
    assert!(
        !post(
            &e,
            &peers,
            &a,
            json!({"message_id":"late","kind":"question","text":"late"})
        )
        .success
    );
    assert!(
        !e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "agent_message_delivery")
    );
}

#[test]
fn v21_cancel_after_accept_stops_running_worker_and_never_creates_a_successor() {
    let dir = tempfile::tempdir().unwrap();
    let peers = Arc::new(Peers::default());
    let (e, project, a, b, grant) = prepare(dir.path(), &peers);
    let read = || {
        e.query_agent_messages(&json!({"project_id":project,"session_id":b}), &grant)
            .unwrap()["data"]["channel"]
            .clone()
    };
    say(
        &e,
        &a,
        json!({"message":{"message_id":"hold","kind":"delegate","text":"hold"}}),
    );
    for _ in 0..18 {
        step(&e);
        if e.store.snapshot().unwrap().turns.iter().any(|t| {
            t.status == TurnStatus::Running && read()["messages"][1]["admitted_turn"] == t.id
        }) {
            break;
        }
    }
    let mut channel: PeerChannel = serde_json::from_value(read()).unwrap();
    let task = channel.messages[0].id.clone();
    let active = channel.messages[1].admitted_turn.clone().unwrap();
    let status = || {
        e.store
            .snapshot()
            .unwrap()
            .turns
            .into_iter()
            .find(|t| t.id == active)
            .unwrap()
            .status
    };
    assert_eq!(status(), TurnStatus::Running);
    let frame = InvocationContext::domain_frame(Some(project.clone()), "unrelated".into());
    let revision = e
        .store
        .snapshot()
        .unwrap()
        .turns
        .iter()
        .find(|t| t.id == active)
        .unwrap()
        .revision;
    let cancel = Command {
        target: Some(active.clone()),
        expected_revision: Some(revision),
        ..cmd(json!({}))
    };
    assert_eq!(
        e.execute_in_context("conversation.cancel", cancel, &frame)
            .unwrap_err()
            .code,
        "permission_denied"
    );
    // A reply turn cannot start its own delegation, even with both peers
    // enabled and another delegation slot nominally available.
    let message = |kind: &str| {
        serde_json::from_value::<PeerMessage>(
            json!({"message_id":"new","kind":kind,"text":"follow up"}),
        )
        .unwrap()
    };
    let clock = channel.messages[1].sent_at;
    assert!(
        channel
            .append(&b, "new-turn", "call", message("delegate"), clock)
            .is_err()
    );
    assert!(
        channel
            .append(&b, &active, "call", message("suggestion"), clock)
            .is_err()
    );
    assert!(
        channel
            .append(
                &b,
                "new-turn",
                "call",
                message("question"),
                channel.expires_at
            )
            .is_err()
    );
    channel.budget.max_turns = 2;
    assert!(
        channel
            .append(&a, "new-turn", "call", message("question"), clock)
            .is_err()
    );
    channel.budget.max_bytes = 64;
    assert!(
        channel
            .append(&a, "new-turn", "call", message("suggestion"), clock)
            .is_err()
    );
    say(
        &e,
        &a,
        json!({"message":{"message_id":"stop","kind":"cancel","text":"stop now","reply_to":task}}),
    );
    for _ in 0..10 {
        step(&e)
    }
    assert_eq!(status(), TurnStatus::Cancelled);
    assert_eq!(read()["messages"][1]["stopped"], "cancelled");
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .executions
            .iter()
            .all(|w| w.writer_revoked)
    );
    let late = json!({"message_id":"late","kind":"result","text":"too late","reply_to":task});
    let state = e.store.snapshot().unwrap();
    let session = state.sessions.iter().find(|s| s.id == b).unwrap();
    assert_eq!(session.lifecycle, Some(SessionLifecycle::RequiresSuccessor));
    assert!(
        e.execute(
            "conversation.send",
            Command {
                target: Some(b.clone()),
                expected_revision: Some(session.revision),
                ..cmd(json!({"input":json!({"message":late}).to_string(),"client_message_id":id()}))
            }
        )
        .is_err()
    );
    let mut cancelled: PeerChannel = serde_json::from_value(read()).unwrap();
    assert!(
        cancelled
            .append(
                &b,
                &active,
                "late",
                serde_json::from_value(late).unwrap(),
                clock
            )
            .is_err()
    );
    assert_eq!(read()["messages"].as_array().unwrap().len(), 3);
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .filter(|r| r.r#type == "agent_message_delivery" && r.data["work"] == true)
            .count(),
        1
    );
}

#[test]
fn v21_unknown_cost_prevents_an_automatic_turn_with_a_currency_ceiling() {
    let dir = tempfile::tempdir().unwrap();
    let peers = Arc::new(Peers::default());
    let e = create(dir.path(), &peers);
    e.execute("project.create", cmd(json!({"title":"Metered peers"})))
        .unwrap();
    let project = e.store.project_id().unwrap();
    let (a, b) = paired(&e, &project);
    settle(&e);
    let operator =
        InvocationContext::operator(Some(project.clone()), "local-engine".into(), "local_engine");
    let budget = json!({"max_messages":4,"max_turns":1,"max_bytes":512,"allow_delegation":false,"spend":{"currency":"USD","max_micros":1}});
    let payload = json!({"peer_session_id":b,"expires_at":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64+3600000,"budget":budget});
    e.execute_in_context(
        "agent.channel.configure",
        Command {
            target: Some(a.clone()),
            expected_revision: Some(0),
            ..cmd(payload)
        },
        &operator,
    )
    .unwrap();
    assert!(
        !post(
            &e,
            &peers,
            &a,
            json!({"message_id":"no","kind":"delegate","text":"work"})
        )
        .success
    );
    assert!(
        post(
            &e,
            &peers,
            &a,
            json!({"message_id":"ok","kind":"question","text":"ping"})
        )
        .success
    );
    let read = e
        .query_agent_messages(&json!({"project_id":project,"session_id":a}), &operator)
        .unwrap();
    let record = &read["data"]["channel"]["messages"][0];
    assert_eq!(record["stopped"], "agent_cost_unknown");
    assert!(record["admitted_turn"].is_null());
}

fn say(e: &Engine, sid: &str, payload: Value) {
    let state = e.store.snapshot().unwrap();
    let revision = state
        .sessions
        .iter()
        .find(|s| s.id == sid)
        .unwrap()
        .revision;
    e.execute(
        "conversation.send",
        Command {
            target: Some(sid.into()),
            expected_revision: Some(revision),
            ..cmd(json!({"input":payload.to_string(),"client_message_id":id()}))
        },
    )
    .unwrap();
}

#[path = "remote_messages.rs"]
mod remote_messages;
#[path = "scoped_segments.rs"]
mod scoped_segments;

#[test]
fn x01_named_sender_is_bound_to_owned_conversation_and_current_assignment() {
    let dir = tempfile::tempdir().unwrap();
    let peers = Arc::new(Peers::default());
    let mut e = create(dir.path(), &peers);
    let valid = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let verifier = Arc::new(ports::PeerAssignments::default());
    let live = valid.clone();
    assert!(
        verifier
            .0
            .set(Box::new(move |actor| {
                if actor["subject_id"] == "owner" && live.load(std::sync::atomic::Ordering::SeqCst)
                {
                    Ok(())
                } else {
                    Err(err("permission_denied", "assignment revoked"))
                }
            }))
            .is_ok()
    );
    e.set_extension_service(verifier);
    e.execute("project.create", cmd(json!({"title":"Named teams"})))
        .unwrap();
    let project = e.store.project_id().unwrap();
    let (a, b) = paired(&e, &project);
    settle(&e);
    let time = devdesk_core::extension_runtime::now();
    let membership = Membership {
        id: "1".into(),
        organization_id: "org".into(),
        team_id: "team".into(),
        position_id: "lead".into(),
        source: "local".into(),
        starts_at: 0,
        expires_at: time + 240_000,
        actions: Some(vec![
            "conversation.send".into(),
            "query.agent_messages".into(),
            "agent.channel.configure".into(),
        ]),
    };
    let operator = InvocationContext::project_member(
        "owner".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 1,
        },
        Some(membership),
    )
    .unwrap();
    let send = || {
        let state = e.store.snapshot().unwrap();
        let revision = state.sessions.iter().find(|s| s.id == a).unwrap().revision;
        e.execute_in_context("conversation.send",Command{target:Some(a.clone()),expected_revision:Some(revision),
            ..cmd(json!({"input":json!({"message":{"message_id":id(),"kind":"question","text":"Please review"}}).to_string(),"client_message_id":id()}))},&operator)
    };
    assert!(send().is_err());
    let open = |until: u64| {
        e.execute_in_context("agent.channel.configure",Command{target:Some(a.clone()),expected_revision:Some(0),
        ..cmd(json!({"peer_session_id":b,"expires_at":until,"budget":{"max_messages":6,"max_turns":4,"max_bytes":4096,"allow_delegation":true}}))},&operator)
    };
    assert!(open(time + 250_000).is_err());
    open(time + 120_000).unwrap();
    send().unwrap();
    settle(&e);
    let query = json!({"project_id":project,"session_id":a});
    assert_eq!(
        e.query_agent_messages(&query, &operator).unwrap()["data"]["channel"]["messages"][1]["message"]
            ["kind"],
        "answer"
    );
    valid.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(send().is_err());
}
