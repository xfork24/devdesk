use super::*;
use std::collections::BTreeMap;

/// What the store does around the decisions: the requests, the facts and the rows of nodes.
fn freeze(s: &mut Value, request: &str, key: &str) -> Result<Value> {
    if let Some(saved) = s["requests"].get(request) {
        return Ok(saved.clone());
    }
    let id = choose(s, key)?.to_owned();
    let manifest = bound(s["manifests"][&id].clone(), revision(s));
    s["requests"][request] = manifest.clone();
    rebind(s);
    Ok(manifest)
}
fn finish(s: &mut Value, request: &str) {
    s["requests"].as_object_mut().unwrap().remove(request);
    rebind(s);
}
fn rebind(s: &mut Value) {
    let open = s["requests"].as_object().unwrap().values();
    s["bound"] = json!(open.map(|m| &m["release_id"]).collect::<Vec<_>>());
}
fn report(s: &mut Value, node: &str, protocol: u64, ids: &[String], at: u64) {
    let known: Vec<_> = ids.iter().map(|id| s["manifests"][id].clone()).collect();
    let mut row = prepared(s, protocol, known.iter());
    row["at_ms"] = json!(at);
    s["nodes"][node] = row;
}
fn eligible(s: &Value, node: &str, request: &str, now: u64) -> bool {
    let release = s["requests"][request]["release_id"].as_str().unwrap();
    rollout::ready_node(s, node, release, now)
}
fn observed(s: &Value, request: &str, event: &Value) -> Value {
    let source = s["source"].as_str().unwrap();
    let release = s["requests"][request]["release_id"].as_str().unwrap();
    feedback::fact(source, release, request, event)
        .unwrap()
        .unwrap()
}
/// Facts and feeds as `feedback::settle` leaves them.
#[derive(Default)]
struct Feeds(BTreeMap<String, (Value, Vec<Value>)>);
impl Feeds {
    fn add(&mut self, fact: &Value) {
        for key in ["all", fact["position"].as_str().unwrap()] {
            let (feed, rows) = self.0.entry(key.into()).or_default();
            let (at, chain) = feedback::link(feed, fact);
            let mut row = fact.clone();
            row["chain"] = json!(chain);
            rows.push(row);
            assert_eq!(at as usize, rows.len());
        }
    }
    fn page(&self, key: &str, source: &str, c: &Value) -> Result<Value> {
        let empty = Default::default();
        let (feed, rows) = self.0.get(key).unwrap_or(&empty);
        let (after, count) = feedback::asked(feed, c)?;
        let from = (after as usize).saturating_sub(1);
        feedback::cut(source, (after, count), &rows[from..], "chain", c)
    }
}

fn candidate(state: &mut Value, version: u64, protocol: u64) -> String {
    let manifest = json!({"service":"demo","project_id":"p","version":version,"protocol":protocol,
        "package_digest":hash(&(version,protocol))});
    manage(state, &json!({"op":"stage","manifest":manifest}), 10).unwrap()["release_id"]
        .as_str()
        .unwrap()
        .to_string()
}
fn decision_command(op: &str, id: &str, revision: u64) -> Value {
    json!({"op":op,"release_id":id,"expected_revision":revision,"approval":format!("approval-{revision}")})
}

#[test]
fn canary_preserves_existing_sessions_and_rollback_cannot_destroy_pinned_versions() {
    let mut s = Value::Null;
    let a = candidate(&mut s, 1, 1);
    let b = candidate(&mut s, 1, 2);
    let first = decision_command("promote", &a, 0);
    assert!(manage(&mut s, &first, 10).is_err());
    report(&mut s, "a", 1, std::slice::from_ref(&a), 10);
    let original = manage(&mut s, &first, 11).unwrap();
    assert_eq!(original, manage(&mut s, &first, 12).unwrap());
    let saved = freeze(&mut s, "old", "bank").unwrap();
    let mut grey = decision_command("promote", &b, 1);
    grey["percent"] = json!(50);
    assert!(manage(&mut s, &grey, 12).is_err());
    report(&mut s, "b", 2, std::slice::from_ref(&b), 13);
    manage(&mut s, &grey, 14).unwrap();
    let mut chosen = BTreeSet::new();
    for i in 0..50 {
        let key = i.to_string();
        let cohort = freeze(&mut s, &format!("first-{i}"), &key).unwrap();
        chosen.insert(cohort["release_id"].as_str().unwrap().to_owned());
        assert_eq!(
            cohort,
            freeze(&mut s, &format!("second-{i}"), &key).unwrap()
        );
    }
    assert_eq!(chosen.len(), 2);
    manage(&mut s, &decision_command("promote", &b, 2), 15).unwrap();
    assert_eq!(freeze(&mut s, "new", "bank").unwrap()["release_id"], b);
    assert_eq!(freeze(&mut s, "old", "another").unwrap(), saved);
    let drain = json!({"op":"drain","node":"a","expected_revision":3});
    assert!(manage(&mut s, &drain, 16).is_err());
    report(&mut s, "b", 2, &[a.clone(), b.clone()], 16);
    manage(&mut s, &drain, 16).unwrap();
    assert!(!eligible(&s, "a", "old", 16));
    assert!(eligible(&s, "b", "old", 16));
    assert!(eligible(&s, "b", "new", 16));
    manage(&mut s, &decision_command("rollback", &a, 3), 17).unwrap();
    assert_eq!(freeze(&mut s, "after", "bank").unwrap()["release_id"], a);
    assert_eq!(s["requests"]["new"]["release_id"], b);
    let retire = json!({"op":"retire","release_id":b,"expected_revision":4});
    assert!(manage(&mut s, &retire, 17).is_err());
    for k in s["requests"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>()
    {
        finish(&mut s, &k);
    }
    manage(&mut s, &retire, 17).unwrap();
    assert_eq!(s["manifests"].as_object().unwrap().len(), 1);
}

#[test]
fn readiness_is_runtime_only_and_protocol_scope_revision_and_ttl_are_checked() {
    let mut s = json!({});
    let a = candidate(&mut s, 1, 1);
    let b = candidate(&mut s, 1, 3);
    let c = candidate(&mut s, 2, 1);
    let first = decision_command("promote", &a, 0);
    assert!(manage(&mut s, &json!({"op":"report","node":"fake"}), 10).is_err());
    report(&mut s, "a", 3, &[a.clone(), b.clone()], 10);
    assert!(manage(&mut s, &first, 11).is_err());
    report(&mut s, "a", 1, &[a.clone(), c.clone()], 11);
    assert!(manage(&mut s, &first, 11 + SILENT_MS).is_err());
    manage(&mut s, &first, 11).unwrap();
    report(&mut s, "b", 3, std::slice::from_ref(&b), 12);
    assert!(manage(&mut s, &decision_command("promote", &b, 1), 13).is_err());
    let mut grey = decision_command("promote", &c, 1);
    grey["percent"] = json!(5);
    assert!(manage(&mut s, &grey, 14).is_err());
    assert!(manage(&mut s, &decision_command("promote", &c, 2), 14).is_err());
    assert!(manage(&mut s, &decision_command("rollback", &c, 1), 14).is_err());
    let mut m = s["manifests"][&a].clone();
    m.as_object_mut().unwrap().remove("release_id");
    m["project_id"] = json!("other");
    assert!(manage(&mut s, &json!({"op":"stage","manifest":m}), 15).is_err());
    manage(&mut s, &decision_command("reject", &b, 1), 15).unwrap();
    assert!(manage(&mut s, &decision_command("promote", &b, 2), 15).is_err());
    assert_eq!(status(&s, 15)["active"], a);
}

#[test]
fn production_evidence_survives_retirement_and_replay_into_the_existing_observer() {
    use devdesk_adapters::{FileArtifacts, SqliteStore};
    use devdesk_core::{Command, Engine, InvocationContext, ResourceCommitStore};
    use std::sync::Arc;
    let mut s = json!({});
    let id = candidate(&mut s, 1, 1);
    report(&mut s, "worker", 1, std::slice::from_ref(&id), 1);
    manage(&mut s, &decision_command("promote", &id, 0), 1).unwrap();
    let mut feeds = Feeds::default();
    for i in 0..65 {
        let request = format!("customer-{i}");
        freeze(&mut s, &request, &request).unwrap();
        let status = if i < 3 { "failed" } else { "completed" };
        let code = ["storage", "delivery_rejected", "workflow_error"][i % 3];
        let event = json!({"request_id":request,"time_ms":10+i,"seq":1,"status":status,
          "code":code,"step":i%3,"role":"customer/private","message":"secret-text"});
        let fact = observed(&s, &request, &event);
        assert_eq!(fact, observed(&s, &request, &event));
        feeds.add(&fact);
        finish(&mut s, &request);
    }
    let successor = candidate(&mut s, 2, 1);
    report(&mut s, "worker", 1, &[id.clone(), successor.clone()], 100);
    manage(&mut s, &decision_command("promote", &successor, 1), 100).unwrap();
    manage(
        &mut s,
        &json!({"op":"retire","expected_revision":2,"release_id":id}),
        101,
    )
    .unwrap();
    let origin = s["source"].as_str().unwrap();
    let read = |c: &Value| feeds.page("all", origin, c);
    let p = read(&json!({"op":"evidence"})).unwrap();
    assert_eq!(p["items"].as_array().unwrap().len(), 64);
    assert!(!p.to_string().contains("customer"));
    assert!(!p.to_string().contains("secret-text"));
    assert!(read(&json!({"op":"evidence","after":64})).is_err());
    assert!(read(&json!({"op":"evidence","after":66})).is_err());
    let p2 = read(&json!({"op":"evidence","after":64,"source":p["source"],
        "previous":p["items"][63]["chain"]}))
    .unwrap();
    assert_eq!(p2["items"][0]["release"], id);
    let tmp = tempfile::tempdir().unwrap();
    let project = uuid::Uuid::new_v4().to_string();
    let open = || {
        let store = Arc::new(SqliteStore::open_project(tmp.path(), &project).unwrap());
        let files = Arc::new(FileArtifacts::new(store.root().into()));
        Engine::new(store, files, crate::test_runtime::adapters())
    };
    let engine = open();
    devdesk_core::project_creation::create(
        engine.store.as_ref(),
        &Command {
            command_id: "create".into(),
            target: None,
            expected_revision: None,
            payload: json!({"title":"Release observation"}),
        },
        &InvocationContext::human(Some(project.clone())),
    )
    .unwrap();
    let source = p["source"].as_str().unwrap();
    let accept = |e: &Engine, page: &Value| {
        e.import_runtime_evidence(source, page["page_digest"].as_str().unwrap(), page)
    };
    assert!(accept(&engine, &p2).is_err());
    let mut changed = p.clone();
    changed["items"][0]["kind"] = json!("completed");
    assert!(accept(&engine, &changed).is_err());
    assert!(
        engine
            .import_runtime_evidence(&hash(&"other"), p["page_digest"].as_str().unwrap(), &p)
            .is_err()
    );
    let receipt = accept(&engine, &p).unwrap();
    assert_eq!(receipt["signals"], 3);
    drop(engine);
    let engine = open();
    assert_eq!(accept(&engine, &p).unwrap(), receipt);
    assert_eq!(accept(&engine, &p2).unwrap()["cursor"], 65);
    let view = engine
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project,"view":"findings","status":"observing"}),
            100,
        )
        .unwrap();
    let findings = view["items"].as_array().unwrap();
    assert_eq!(findings.len(), 3);
    assert!(findings.iter().all(|row| row["data"]["count"] == 1));
}

#[test]
fn rollback_to_a_healthy_pool_during_outage_requires_coverage_of_outstanding_pins() {
    let mut s = json!({});
    let a = candidate(&mut s, 1, 1);
    let b = candidate(&mut s, 1, 2);
    report(&mut s, "n", 2, &[a.clone(), b.clone()], 10);
    manage(&mut s, &decision_command("promote", &a, 0), 10).unwrap();
    manage(&mut s, &decision_command("promote", &b, 1), 10).unwrap();
    freeze(&mut s, "r", "k").unwrap();
    report(&mut s, "n", 2, std::slice::from_ref(&a), 11);
    let rollback = decision_command("rollback", &a, 2);
    assert!(manage(&mut s, &rollback, 11).is_err());
    finish(&mut s, "r");
    manage(&mut s, &rollback, 12).unwrap();
    report(&mut s, "n", 2, &[a.clone(), b.clone()], 13);
    manage(
        &mut s,
        &json!({"op":"retire","release_id":b,"expected_revision":3}),
        14,
    )
    .unwrap();
    assert_eq!(candidate(&mut s, 1, 2), b);
    assert!(manage(&mut s, &decision_command("promote", &b, 3), 15).is_err());
}

#[test]
fn minimum_protocol_requires_every_remaining_node_to_serve_the_target() {
    let mut s = json!({});
    let a = candidate(&mut s, 1, 1);
    let b = candidate(&mut s, 1, 2);
    report(&mut s, "old", 1, std::slice::from_ref(&a), 10);
    report(&mut s, "new", 2, &[a.clone(), b.clone()], 10);
    manage(&mut s, &decision_command("promote", &a, 0), 10).unwrap();
    freeze(&mut s, "r", "k").unwrap();
    manage(&mut s, &decision_command("promote", &b, 1), 10).unwrap();
    let raise =
        json!({"op":"raise_minimum","protocol":2,"expected_revision":2,"approval":"upgrade"});
    assert_eq!(manage(&mut s, &raise, 10).unwrap_err(), "node_not_upgraded");
    manage(
        &mut s,
        &json!({"op":"drain","node":"old","expected_revision":2}),
        10,
    )
    .unwrap();
    let receipt = manage(&mut s, &raise, 10).unwrap();
    assert_eq!(receipt, manage(&mut s, &raise, 11).unwrap());
    report(&mut s, "another-old", 1, std::slice::from_ref(&a), 11);
    assert!(!eligible(&s, "another-old", "r", 11));
    assert!(eligible(&s, "new", "r", 11));
}

#[test]
fn improvement_requires_real_failure_and_a_distinct_binding_without_self_approval() {
    for (channel, binding, code) in [
        ("workflow", "workflow", "workflow_error"),
        ("platform", "build", "storage"),
        ("agent", "experience", "delivery_rejected"),
        ("agent", "skill", "delivery_rejected"),
    ] {
        let mut s = json!({});
        let base = candidate(&mut s, 1, 1);
        report(&mut s, "n", 1, std::slice::from_ref(&base), 1);
        manage(&mut s, &decision_command("promote", &base, 0), 1).unwrap();
        freeze(&mut s, "bad", "k").unwrap();
        let mut event = json!({"request_id":"bad","time_ms":10,"seq":1,"status":"failed",
            "code":code,"step":0,"role":"reviewer"});
        let bad = observed(&s, "bad", &event);
        finish(&mut s, "bad");
        s["cited"] = bad.clone();
        let mut c = json!({"op":"stage","manifest":{"project_id":"p","service":"demo","version":1,"package_digest":hash(&"package"),
            "bindings":{(binding):hash(&"new")},"improvement":{"evidence_id":hash(&"unrelated"),
            "channel":channel,"build_receipt":hash(&"approved build"),"replay_receipt":hash(&"offline replay")}}});
        assert!(manage(&mut s, &c, 11).is_err());
        c["manifest"]["improvement"]["evidence_id"] = bad["id"].clone();
        let id = manage(&mut s, &c, 11).unwrap()["release_id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(s["active"], base);
        assert_eq!(s["improvements"][&id]["binding"], binding);
        report(&mut s, "n", 1, &[base, id.clone()], 12);
        let promote = decision_command("promote", &id, 1);
        if binding == "build" {
            // Preparing the package alone cannot attest the running binary.
            assert_eq!(
                manage(&mut s, &promote, 12).unwrap_err(),
                format!("release_unavailable:{id}")
            );
            s["nodes"]["n"]["build_digest"] = c["manifest"]["bindings"]["build"].clone();
        }
        manage(&mut s, &promote, 12).unwrap();
        freeze(&mut s, "fixed", "k").unwrap();
        event["request_id"] = json!("fixed");
        event["status"] = json!("completed");
        event["step"] = json!(1);
        let used = json!({"used":true});
        let fact = observed(&s, "fixed", &event);
        improvement::count(&mut s["improvements"][&id], &used, &fact);
        assert_eq!(s["improvements"][&id]["uses"], 1);
        freeze(&mut s, "again", "other").unwrap();
        event["request_id"] = json!("again");
        event["status"] = json!("failed");
        event["step"] = json!(0);
        let fact = observed(&s, "again", &event);
        improvement::count(&mut s["improvements"][&id], &used, &fact);
        assert_eq!(s["improvements"][&id]["recurrences"], 1);
        // A request that did not use the change says nothing about it.
        let unused = json!({"used":false});
        improvement::count(&mut s["improvements"][&id], &unused, &fact);
        assert_eq!(s["improvements"][&id]["recurrences"], 1);
        assert_eq!(s["improvements"][&id]["actual_uses"], 2);
    }
}

#[test]
fn role_feed_does_not_expose_other_positions_or_accept_their_cursors() {
    let mut s = json!({});
    let id = candidate(&mut s, 1, 1);
    report(&mut s, "worker", 1, std::slice::from_ref(&id), 1);
    manage(&mut s, &decision_command("promote", &id, 0), 1).unwrap();
    let mut feeds = Feeds::default();
    for (name, position) in [("a", "reviewer"), ("b", "operator"), ("c", "reviewer")] {
        freeze(&mut s, name, name).unwrap();
        let event = json!({"request_id":name,"time_ms":10,"seq":1,
            "status":"failed","role":position,"code":"invalid_delivery"});
        feeds.add(&observed(&s, name, &event));
        finish(&mut s, name);
    }
    let cfg = json!({"tenant":"t","namespace":"n","project_id":"p","service":"s"});
    let mut actor = cfg.clone();
    actor["role"] = json!("evidence_reader");
    let read = |c: &Value, actor: &Value| {
        let role = feedback::granted(c, actor, &cfg)?;
        let source = feedback::position(s["source"].as_str().unwrap(), role);
        feeds.page(&source, &source, c)
    };
    let first = json!({"op":"evidence"});
    let all = feeds.page("all", s["source"].as_str().unwrap(), &first);
    let all = all.unwrap();
    actor["position"] = json!("reviewer");
    let a = read(&first, &actor).unwrap();
    assert_eq!(a["next_cursor"], 2);
    assert_eq!(a["items"][1]["id"], all["items"][2]["id"]);
    assert_ne!(a["items"][1]["chain"], all["items"][2]["chain"]);
    assert!(!a.to_string().contains("reviewer"));
    actor["position"] = json!("operator");
    let b = read(&first, &actor).unwrap();
    assert_eq!(b["next_cursor"], 1);
    assert_ne!(b["source"], a["source"]);
    let next =
        json!({"op":"evidence","after":1,"source":a["source"],"previous":a["items"][0]["chain"]});
    assert!(read(&next, &actor).is_err());
    actor.as_object_mut().unwrap().remove("position");
    assert!(read(&first, &actor).is_err());
}

#[test]
fn verified_contract_and_package_inventory_are_not_just_display_fields() {
    let mut s = Value::Null;
    let old = candidate(&mut s, 1, 1);
    let new = candidate(&mut s, 1, 2);
    s["manifests"][&old]["verified"] = json!({"contract":hash(&"base")});
    s["manifests"][&new]["verified"] = json!({"contract":hash(&"changed")});
    report(&mut s, "upgrade", 2, &[old.clone(), new.clone()], 10);
    manage(&mut s, &decision_command("promote", &old, 0), 11).unwrap();
    assert_eq!(
        manage(&mut s, &decision_command("promote", &new, 1), 11).unwrap_err(),
        "incompatible_verified_contract"
    );
    s["nodes"]["upgrade"]["packages"][&old] = json!(hash(&"foreign"));
    assert!(!rollout::ready_node(&s, "upgrade", &old, 11));
}

#[test]
fn shrink_requires_live_dual_writer_and_blocks_legacy_report_afterwards() {
    let mut s = Value::Null;
    let id = candidate(&mut s, 1, 2);
    report(&mut s, "v2", 2, std::slice::from_ref(&id), 10);
    manage(&mut s, &decision_command("promote", &id, 0), 11).unwrap();
    let cmd = json!({"op":"contract_storage","approval":"shrink","expected_revision":2});
    manage(
        &mut s,
        &json!({"op":"raise_minimum","approval":"upgrade","protocol":2,"expected_revision":1}),
        11,
    )
    .unwrap();
    assert_eq!(manage(&mut s, &cmd, 11).unwrap_err(), "node_not_upgraded");
    s["nodes"]["v2"]["build_digest"] = json!(hash(&"v2"));
    let receipt = manage(&mut s, &cmd, 11).unwrap();
    assert_eq!(receipt, manage(&mut s, &cmd, 12).unwrap());
    assert!(s["nodes"]["v2"].get("prepared").is_none());
    assert!(rollout::ready_node(&s, "v2", &id, 12));
    s["nodes"]["legacy"] = json!({"protocol":2,"prepared":[id],"at_ms":12});
    assert!(!rollout::ready_node(&s, "legacy", &id, 12));
}

#[test]
fn a_silent_node_blocks_the_floor_until_somebody_removes_it_or_it_expires() {
    let mut s = json!({});
    let a = candidate(&mut s, 1, 1);
    let b = candidate(&mut s, 1, 2);
    report(&mut s, "old", 1, std::slice::from_ref(&a), 10);
    report(&mut s, "new", 2, &[a.clone(), b.clone()], 10);
    manage(&mut s, &decision_command("promote", &a, 0), 10).unwrap();
    manage(&mut s, &decision_command("promote", &b, 1), 10).unwrap();
    let raise = json!({"op":"raise_minimum","protocol":2,"expected_revision":2,"approval":"up"});
    let remove = |node: &str, revision: u64| json!({"op":"remove_node","node":node,"expected_revision":revision});
    assert_eq!(
        manage(&mut s, &remove("old", 2), 11).unwrap_err(),
        "node_alive"
    );
    let later = 10 + SILENT_MS;
    report(&mut s, "new", 2, &[a.clone(), b.clone()], later);
    assert_eq!(
        manage(&mut s, &raise, later).unwrap_err(),
        "node_not_upgraded"
    );
    assert_eq!(
        manage(&mut s, &remove("old", 1), later).unwrap_err(),
        "release_revision_changed"
    );
    assert_eq!(
        manage(&mut s, &remove("other", 2), later).unwrap_err(),
        "unknown_node"
    );
    // Its expiry, its own farewell and its removal have the same effect.
    let mut expired = s.clone();
    assert_eq!(rollout::expire(&mut expired, 10), ["old"]);
    manage(&mut expired, &raise, later).unwrap();
    let mut left = s.clone();
    left["nodes"]["old"]["left"] = json!(11);
    manage(&mut left, &raise, later).unwrap();
    let receipt = manage(&mut s, &remove("old", 2), later).unwrap();
    assert_eq!(receipt["last_report_ms"], 10);
    manage(&mut s, &raise, later).unwrap();
    // Back again, it is a new node of an old protocol.
    report(&mut s, "old", 1, &[a, b], later);
    assert_eq!(s["nodes"]["old"]["packages"], json!({}));
}
