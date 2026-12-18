//! Two independent databases, keys, listeners and native harnesses. The fault
//! shim drops only a successful reply after the remote transaction is durable.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use devdesk_adapters::peer_link::Loopback;
use ed25519_dalek::SigningKey;
use peer_transport::{Acknowledgement as Ack, Exchange, Packet, PeerLink, PeerTransport};
use std::{
    net::TcpListener,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

struct Faults {
    link: Arc<Loopback>,
    lost: AtomicBool,
    offline: AtomicBool,
    last: Mutex<Value>,
}
impl PeerTransport for Faults {
    fn hosts(&self) -> [Id; 2] {
        self.link.hosts()
    }
    fn exchange(&self, packet: &Packet) -> Result<Ack> {
        if self.offline.load(Ordering::SeqCst) {
            return Err(err("disconnected", "offline"));
        }
        let response = self.link.exchange(packet)?;
        if matches!(packet.operation, Exchange::Deliver(_)) {
            *self.last.lock().unwrap() = json!(packet);
            if self.lost.swap(false, Ordering::SeqCst) {
                assert!(matches!(response, Ack::Received(_)));
                return Err(err("ack_lost", "lost after commit"));
            }
        }
        Ok(response)
    }
}
struct Site {
    e: Arc<Engine>,
    harness: Arc<Peers>,
    link: Arc<Faults>,
    addr: PeerAddress,
    material: PeerMaterial,
}
fn open_site(dir: &Path, index: usize) -> Site {
    let harness = Arc::new(Peers::default());
    let mut e = create(&dir.join("dataset"), &harness);
    let link = Arc::new(Faults {
        link: Loopback::open(&dir.join("link.json")).unwrap(),
        lost: false.into(),
        offline: false.into(),
        last: Mutex::default(),
    });
    e.set_extension_service(Arc::new(PeerLink(link.clone())));
    let e = Arc::new(e);
    if e.store.snapshot().unwrap().projects.is_empty() {
        e.execute("project.create", cmd(json!({"title":"Standalone peer"})))
            .unwrap();
    }
    let project = e.store.project_id().unwrap();
    let sid = if e.store.snapshot().unwrap().sessions.is_empty() {
        let pair = paired(&e, &project);
        settle(&e);
        [pair.0, pair.1][index].clone()
    } else {
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .find(|r| r.r#type == "agent_peer")
            .unwrap()
            .definition_id
            .clone()
    };
    let state = e.store.snapshot().unwrap();
    let session = state.sessions.iter().find(|s| s.id == sid).unwrap();
    let binding = session
        .runtime_binding
        .as_ref()
        .unwrap()
        .agent_configuration
        .as_ref()
        .unwrap();
    let addr = PeerAddress {
        host: link.hosts()[0].clone(),
        session_id: sid,
        project_id: project,
        agent_instance_id: binding.agent_instance_id.clone(),
        agent_revision_id: binding.agent_revision_id.clone(),
    };
    let original = state
        .turns
        .iter()
        .find(|t| t.session_id == addr.session_id && t.input == "Native scheduler fixture")
        .unwrap();
    let material = PeerMaterial {
        turn_id: original.id.clone(),
        project_id: addr.project_id.clone(),
        session_id: addr.session_id.clone(),
        input_digest: original.input_digest.clone(),
    };
    let weak = Arc::downgrade(&e);
    link.link
        .listen(move |source, p| weak.upgrade().unwrap().receive_peer_packet(source, p))
        .unwrap();
    Site {
        e,
        harness,
        link,
        addr,
        material,
    }
}
impl Site {
    fn view(&self) -> Value {
        let p = &self.addr.project_id;
        self.e
            .query_agent_messages(
                &json!({"project_id":p,"session_id":self.addr.session_id}),
                &InvocationContext::operator(
                    Some(p.clone()),
                    "local-engine".into(),
                    "local_engine",
                ),
            )
            .unwrap()
    }
    fn messages(&self) -> Vec<Value> {
        self.view()["data"]["channel"]["messages"]
            .as_array()
            .unwrap()
            .clone()
    }
    fn configure(&self, payload: Value, expected: u64) -> Result<Value> {
        self.e.execute(
            "agent.channel.configure",
            Command {
                target: Some(self.addr.session_id.clone()),
                expected_revision: Some(expected),
                ..cmd(payload)
            },
        )
    }
    fn send(&self, message: Value) {
        settle(&self.e);
        say(&self.e, &self.addr.session_id, json!({"message":message}));
    }
    fn usage(&self) -> Value {
        let view=self.e.store.conversation_query("query.session",
            &json!({"id":self.addr.session_id,"project_id":self.addr.project_id,"view":"usage","limit":16})).unwrap();
        assert_eq!(view["scope_totals"]["turn_count"], self.turns());
        assert_eq!(view["scope_totals"]["unknown_cost_turns"], self.turns());
        assert!(view["cost_micros_by_currency"].is_null());
        view
    }
    fn turns(&self) -> usize {
        self.e
            .store
            .snapshot()
            .unwrap()
            .turns
            .iter()
            .filter(|t| t.session_id == self.addr.session_id)
            .count()
    }
}
fn prepare_sites(dirs: &[tempfile::TempDir; 2]) -> [Site; 2] {
    let listeners = dirs
        .each_ref()
        .map(|_| TcpListener::bind(("127.0.0.1", 0)).unwrap());
    let seeds = dirs.each_ref().map(|_| {
        let mut out = [0; 32];
        getrandom::fill(&mut out).unwrap();
        out
    });
    let ports = listeners.each_ref().map(|l| l.local_addr().unwrap().port());
    drop(listeners);
    for ix in 0..2 {
        let file = dirs[ix].path().join("link.json");
        let settings = json!({"listen_port":ports[ix],"peer_port":ports[1-ix],"signing_seed":STANDARD.encode(seeds[ix]),"peer_public_key":STANDARD.encode(SigningKey::from_bytes(&seeds[1-ix]).verifying_key().to_bytes())});
        std::fs::write(&file, settings.to_string()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    let sites = [0, 1].map(|i| open_site(dirs[i].path(), i));
    let expires_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + 600000;
    for (me, other) in [(&sites[0], &sites[1]), (&sites[1], &sites[0])] {
        let open = json!({"peer_session_id":other.addr.session_id,
            "contract":{"goal":"Draft summary","version":1,"acceptance":"Compare final receipt","deliverables":["summary"],"allowed_effects":[],"deadline":expires_at},
            "local_allocation":{"agent_steps":if me.addr==sites[0].addr{2}else{1},"tool_steps":0,"human_decisions":1},
            "expires_at":expires_at,"budget":{"max_messages":20,"max_bytes":12000,"max_turns":12,"allow_delegation":true},
            "remote":{"peer":other.addr,"allow_excerpts":true,"exports":[{"source":me.material,"excerpt":"Native scheduler"}]}});
        let mut local = open.clone();
        local["rules"] = json!({"session_id":"analyst","digest":"a".repeat(64)});
        assert!(me.configure(local, 0).is_err());
        for key in ["host", "session_id"] {
            let mut bad = open.clone();
            bad["remote"]["peer"][key] = json!("wrong");
            assert!(me.configure(bad, 0).is_err());
        }
        me.configure(open, 0).unwrap();
    }
    assert_eq!(
        sites[0].view()["data"]["binding"],
        sites[1].view()["data"]["binding"]
    );
    sites
}
fn until(a: &Site, b: &Site, done: impl Fn() -> bool) {
    for _ in 0..40 {
        if done() {
            return;
        }
        step(&a.e);
        step(&b.e);
    }
    for x in [a, b] {
        let detail = x.view();
        eprintln!(
            "messages {} status={} pending={} reason={} assistant_turns={}",
            x.messages().len(),
            detail["data"]["status"],
            detail["data"]["unconfirmed"],
            x.messages()
                .last()
                .map(|m| m["stopped"].clone())
                .unwrap_or_default(),
            x.turns()
        );
    }
    panic!("No progress");
}
#[test]
fn t19_signed_delivery_after_lost_receipt_is_idempotent_through_both_restarts() {
    let dirs = [0, 1].map(|_| tempfile::tempdir().unwrap());
    let [a, b] = prepare_sites(&dirs);
    a.link.lost.store(true, Ordering::SeqCst);
    a.send(json!({"message_id":"q1","kind":"question","text":"Which threshold?","materials":[a.material]}));
    for _ in 0..24 {
        step(&a.e);
        if a.view()["data"]["unconfirmed"] == "ack_lost" {
            break;
        }
    }
    assert_eq!(a.view()["data"]["unconfirmed"], "ack_lost");
    let recorded = b.view();
    let sent = a.link.last.lock().unwrap().clone();
    let stalled = a.view()["data"]["reconciliation"].clone();
    assert_eq!(stalled["action"], "lookup");
    assert_eq!(stalled["message_id"], sent["id"]);
    assert_eq!(stalled["requires_escalation"], false);
    assert!(stalled["deadline"].as_u64() > stalled["since"].as_u64());
    assert_eq!(b.turns(), 1);
    assert_eq!(
        recorded["data"]["inbox"][sent["id"].as_str().unwrap()]["excerpts"],
        json!(["Native scheduler"])
    );
    assert!(!recorded["data"]["inbox"].to_string().contains("fixture"));
    // The receiver stops immediately after the durable write. The sender
    // closes only after its native tool caller has consumed the local receipt.
    // An interrupted, unverified worker must reconcile before it can grant work.
    drop(b);
    a.link.offline.store(true, Ordering::SeqCst);
    for _ in 0..12 {
        step(&a.e);
        if a.e
            .store
            .snapshot()
            .unwrap()
            .turns
            .iter()
            .all(|t| t.status == TurnStatus::Completed)
        {
            break;
        }
    }
    assert!(
        a.e.store
            .snapshot()
            .unwrap()
            .turns
            .iter()
            .all(|t| t.status == TurnStatus::Completed)
    );
    assert_eq!(
        a.view()["data"]["outbox"][sent["id"].as_str().unwrap()]["state"],
        "pending"
    );
    drop(a);
    std::thread::sleep(Duration::from_millis(100));
    let [a, b] = [0, 1].map(|i| open_site(dirs[i].path(), i));
    assert_eq!(recorded, b.view());
    step(&a.e);
    assert_eq!(
        a.view()["data"]["outbox"][sent["id"].as_str().unwrap()]["state"],
        "received"
    );
    assert!(
        a.link.last.lock().unwrap().is_null(),
        "must look up the receipt first"
    );
    let recovered = a.view();
    assert!(recovered["data"]["reconciliation"].is_null());
    assert_eq!(
        recovered["data"]["last_reconciliation"]["message_id"],
        sent["id"]
    );
    assert!(recovered["data"]["last_reconciliation"]["resolved_at"].is_number());
    let replay = |v: Value| {
        a.link
            .exchange(&serde_json::from_value(v).unwrap())
            .unwrap()
    };
    let ack = replay(sent.clone());
    assert!(matches!(ack, Ack::Received(_)));
    let mut drift = sent.clone();
    drift["operation"]["deliver"]["message"]["text"] = json!("changed");
    assert!(matches!(replay(drift), Ack::Rejected(_)));
    assert_eq!(recorded, b.view());
    until(&a, &b, || a.messages().len() == 2);
    assert_eq!(a.messages()[1]["message"]["kind"], "answer");
    assert_eq!(a.messages()[0]["admitted_turn"], b.messages()[1]["turn_id"]);
    b.send(json!({"message_id":"q2","kind":"question","text":"Check source"}));
    until(&a, &b, || b.messages().len() == 4);
    a.send(json!({"message_id":"assign","kind":"delegate","text":"Draft summary"}));
    until(&a, &b, || a.messages().len() == 7);
    assert_eq!(a.messages()[5]["message"]["kind"], "accept");
    assert_eq!(a.messages()[6]["message"]["kind"], "result");
    assert_eq!(a.messages()[6]["turn_id"], b.messages()[5]["admitted_turn"]);
    b.send(json!({"message_id":"decline","kind":"delegate","text":"decline"}));
    until(&a, &b, || b.messages().len() == 9);
    assert_eq!(a.messages()[8]["message"]["kind"], "reject");
    assert_eq!(
        a.messages()
            .iter()
            .map(|m| m["id"].clone())
            .collect::<Vec<_>>(),
        b.messages()
            .iter()
            .map(|m| m["id"].clone())
            .collect::<Vec<_>>()
    );
    settle(&a.e);
    settle(&b.e);
    let result = a.messages()[6]["id"].as_str().unwrap().to_string();
    let proof = a.view();
    let review = json!({"result_review":{"message_id":result,"digest":proof["data"]["inbox"][&result]["digest"],"accepted":true,"reason":"已核对本次委托结果及对方接单轮次"}});
    let revision = proof["revision"].as_u64().unwrap();
    assert!(a.configure(review.clone(), revision - 1).is_err());
    let mut wrong = review.clone();
    wrong["result_review"]["digest"] = json!("other");
    assert!(a.configure(wrong, revision).is_err());
    assert_eq!(a.view(), proof);
    a.link.offline.store(true, Ordering::SeqCst);
    assert!(
        a.configure(review.clone(), revision).is_err(),
        "断连不得凭已收到的报告代签"
    );
    assert_eq!(a.view(), proof);
    a.link.offline.store(false, Ordering::SeqCst);
    a.configure(review.clone(), revision).unwrap();
    assert_eq!(
        a.view()["data"]["inbox"][&result]["review"]["decision"]["accepted"],
        true
    );
    assert!(a.configure(review, revision + 1).is_err());
    // Compare the bilateral evidence actually returned to the release CLI.
    let audits = [&a, &b].map(|site| {
        let project = &site.addr.project_id;
        let state = site.view();
        let item = &state["delegations"][0];
        let compare = json!({"id":item["id"],"binding":state["data"]["binding"],"digest":item["digest"]});
        let view = site.e.query_agent_messages(
            &json!({"project_id":project,"session_id":site.addr.session_id,"view":"audit","compare":compare}),
            &InvocationContext::operator(Some(project.clone()),"local-engine".into(),"local_engine")).unwrap();
        assert_eq!(view["audit"]["comparison"]["receipt_recorded"],true);
        assert!(!view.to_string().contains("local_allocation"));
        view["audit"].clone()
    });
    assert_eq!(audits[0]["contract_digest"], audits[1]["contract_digest"]);
    for index in 4..=6 {
        let [outgoing, incoming] = audits.each_ref().map(|v| &v["records"][index]);
        for key in ["id", "digest", "received_at"] {
            assert!(!outgoing[key].is_null());
            assert_eq!(outgoing[key], incoming[key], "{key}");
        }
        assert_ne!(outgoing["direction"], incoming["direction"]);
    }
    assert_eq!(audits[0]["records"][6]["accepted"], true);
    let counts = [a.usage(), b.usage()];
    assert_eq!(ack, replay(sent));
    for _ in 0..3 {
        step(&a.e);
        step(&b.e);
    }
    assert_eq!(counts, [a.usage(), b.usage()]);
    eprintln!(
        "T19 ledger rows before and after replay: {} / {}, all prices unknown",
        a.turns(),
        b.turns()
    );
}
#[test]
fn t20_excerpts_and_post_acceptance_require_current_bilateral_authority() {
    let dirs = [0, 1].map(|_| tempfile::tempdir().unwrap());
    let [a, b] = prepare_sites(&dirs);
    let wrong =
        json!({"message_id":"bad","kind":"question","text":"send","materials":[b.material]});
    let bad = post(&a.e, &a.harness, &a.addr.session_id, wrong);
    assert!(!bad.success);
    assert!(a.messages().is_empty() && b.messages().is_empty());
    a.send(json!({"message_id":"assign","kind":"delegate","text":"Draft summary"}));
    until(&a, &b, || a.messages().len() == 2);
    assert_eq!(a.messages()[1]["message"]["kind"], "accept");
    a.link.offline.store(true, Ordering::SeqCst);
    b.link.offline.store(true, Ordering::SeqCst);
    let count = b.turns();
    a.configure(
        json!({"revoke":true}),
        a.view()["revision"].as_u64().unwrap(),
    )
    .unwrap();
    for _ in 0..3 {
        step(&a.e);
        step(&b.e);
    }
    assert_eq!(b.turns(), count);
    assert_eq!(a.view()["data"]["withdraw"], "pending");
    assert_eq!(a.view()["data"]["reconciliation"]["action"], "revoke");
    a.link.offline.store(false, Ordering::SeqCst);
    b.link.offline.store(false, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(1050));
    until(&a, &b, || a.view()["data"]["withdraw"] == "confirmed");
    for _ in 0..3 {
        step(&a.e);
        step(&b.e);
    }
    assert_eq!(b.turns(), count);
    assert!(b.messages()[1]["stopped"].is_string());
    assert!(b.view()["data"]["channel"]["revoked_at"].is_number());
    assert!(
        !post(
            &a.e,
            &a.harness,
            &a.addr.session_id,
            json!({"message_id":"again","kind":"delegate","text":"again"})
        )
        .success
    );
}

#[test]
fn t20_disabled_transport_and_expired_grants_never_start_local_or_remote_work() {
    struct Deadline(u64);
    impl ApplicationEnvironment for Deadline {
        fn allocate_id(&self) -> Id {
            panic!("no new work expected")
        }
        fn unix_millis(&self) -> u64 {
            self.0
        }
    }
    let dirs = [0, 1].map(|_| tempfile::tempdir().unwrap());
    let [a, b] = prepare_sites(&dirs);
    let before = b.view();
    let lookup = || Packet {
        project_id: b.addr.project_id.clone(),
        session_id: b.addr.session_id.clone(),
        binding: before["data"]["binding"].as_str().unwrap().into(),
        id: "absent".into(),
        digest: "unused".into(),
        operation: Exchange::Lookup,
    };
    assert_eq!(a.link.exchange(&lookup()).unwrap(), Ack::Missing);
    let mut other = lookup();
    other.project_id = a.addr.project_id.clone();
    assert!(matches!(a.link.exchange(&other), Ok(Ack::Rejected(_))));
    other = lookup();
    other.binding = "another".into();
    assert!(matches!(a.link.exchange(&other), Ok(Ack::Rejected(_))));
    assert!(b.e.receive_peer_packet("unpaired", lookup()).is_err());
    let expiry = before["data"]["channel"]["expires_at"].as_u64().unwrap();
    let expired = with_application_environment(Arc::new(Deadline(expiry)), || {
        b.e.receive_peer_packet(&a.addr.host, lookup())
    })
    .unwrap_err();
    assert_eq!(expired.code, "permission_denied");
    let settings = dirs[0].path().join("link.json");
    let mut misconfigured: Value =
        serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
    misconfigured["peer_public_key"] =
        json!(STANDARD.encode(SigningKey::from_bytes(&[71; 32]).verifying_key().to_bytes()));
    std::fs::write(&settings, misconfigured.to_string()).unwrap();
    let wrong = Loopback::open(&settings).unwrap();
    assert_eq!(wrong.exchange(&lookup()).unwrap_err().code, "peer_identity");
    let sid = a.addr.session_id.clone();
    drop(a);
    let harness = Arc::new(Peers::default());
    let disabled = create(&dirs[0].path().join("dataset"), &harness);
    let denied = post(
        &disabled,
        &harness,
        &sid,
        json!({"message_id":"new","kind":"question","text":"disabled"}),
    );
    assert!(!denied.success);
    assert_eq!(denied.error.unwrap()["error"]["code"], "peer_disabled");
    assert_eq!(b.view(), before);
    assert_eq!(b.turns(), 1);
}

#[test]
fn t20_material_withdrawn_after_receipt_never_becomes_a_remote_turn() {
    let dirs = [0, 1].map(|_| tempfile::tempdir().unwrap());
    let [a, b] = prepare_sites(&dirs);
    a.send(
        json!({"message_id":"source","kind":"question","text":"Verify","materials":[a.material]}),
    );
    settle(&a.e);
    assert_eq!(b.messages()[0]["queued_for"], b.addr.session_id);
    let before = b.usage();
    let snapshot = a.e.store.snapshot().unwrap();
    let session = snapshot
        .sessions
        .iter()
        .find(|s| s.id == a.addr.session_id)
        .unwrap();
    let source = snapshot
        .turns
        .iter()
        .find(|t| t.id == a.material.turn_id)
        .unwrap();
    a.e.execute(
        "conversation.delete_turn",
        Command {
            target: Some(session.id.clone()),
            expected_revision: Some(session.revision),
            ..cmd(json!({"turn_id":source.id,"turn_revision":source.revision}))
        },
    )
    .unwrap();
    settle(&b.e);
    assert_eq!(b.messages()[0]["stopped"], "permission_denied");
    assert!(b.messages()[0]["admitted_turn"].is_null());
    assert_eq!(before, b.usage());
}

#[test]
fn t20_late_receipt_does_not_restore_revoked_work_or_block_local_discussions() {
    let dirs = [0, 1].map(|_| tempfile::tempdir().unwrap());
    let [a, b] = prepare_sites(&dirs);
    a.link.lost.store(true, Ordering::SeqCst);
    a.send(json!({"message_id":"lost","kind":"delegate","text":"summarize"}));
    for _ in 0..24 {
        step(&a.e);
        if a.view()["data"]["unconfirmed"] == "ack_lost" {
            break;
        }
    }
    let key = b.messages()[0]["id"].as_str().unwrap().to_string();
    let proof = b.view()["data"]["inbox"][&key].clone();
    let state = a.view();
    assert_eq!(state["data"]["unconfirmed"], "ack_lost");
    a.link.offline.store(true, Ordering::SeqCst);
    a.configure(json!({"revoke":true}), state["revision"].as_u64().unwrap())
        .unwrap();
    // Reuse both local restricted roles outside the remote link.
    let project = &a.addr.project_id;
    let sessions = a.e.store.snapshot().unwrap().sessions;
    let local = sessions
        .iter()
        .map(|s| {
            let agent = s
                .runtime_binding
                .as_ref()
                .unwrap()
                .agent_configuration
                .as_ref()
                .unwrap();
            queue_peer(
                &a.e,
                project,
                &agent.agent_revision_id,
                &agent.agent_instance_id,
                a.e.store.as_ref(),
            )
        })
        .collect::<Vec<_>>();
    let drain = || {
        for _ in 0..24 {
            step(&a.e);
            if a.e
                .store
                .snapshot()
                .unwrap()
                .turns
                .iter()
                .all(|t| t.status == TurnStatus::Completed)
            {
                return;
            }
        }
        panic!("local progress blocked");
    };
    drain();
    let who = open(&a.e, project, &local[0], &local[1]);
    say(
        &a.e,
        &local[0],
        json!({"message":{"message_id":"local","kind":"question","text":"ready?"}}),
    );
    for _ in 0..20 {
        step(&a.e)
    }
    let response =
        a.e.query_agent_messages(&json!({"project_id":project,"session_id":local[0]}), &who)
            .unwrap();
    assert_eq!(
        response["data"]["channel"]["messages"][1]["message"]["kind"],
        "answer"
    );
    assert_eq!(a.view()["data"]["withdraw"], "pending");
    assert_eq!(a.view()["data"]["outbox"][&key]["state"], "pending");
    a.link.offline.store(false, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(1050));
    until(&a, &b, || {
        a.view()["data"]["outbox"][&key]["state"] == "received"
    });
    assert_eq!(a.view()["data"]["withdraw"], "confirmed");
    assert_eq!(b.view()["data"]["inbox"][&key], proof);
    assert_eq!(b.turns(), 1);
    assert!(b.messages()[0]["stopped"].is_string());
}

#[path = "peer_learning.rs"]
mod peer_learning;
