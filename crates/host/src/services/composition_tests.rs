//! Ledger-level race and recovery tests, independent of service package names.
use super::*;

fn request(id: &str) -> Value {
    json!({"id":id,"source":"demo","scope":"svc","organization":"one","status":"running","revision":0,"subject":"user","root_request_id":"a",
        "project_id":id,"owner":"owner","interaction_mode":"interactive","decisions":[],"files":[],"calls":[],"workflows":[]})
}

#[test]
fn service_nested_limits_cannot_be_enlarged_or_reentered() -> Result<()> {
    let r = json!({"chain":["a","b"],"remaining_budget":2,"deadline":now()+60_000});
    let target = json!({"project_id":"c"});
    assert_eq!(calls::limits(&r, &json!({"budget":2}), &target)?.0, 2);
    for invalid in [
        json!({"budget":-1}),
        json!({"budget":0}),
        json!({"budget":3}),
        json!({"deadline":0}),
        json!({"deadline":now()+70_000}),
    ] {
        assert!(calls::limits(&r, &invalid, &target).is_err());
    }
    assert!(calls::limits(&r, &json!({}), &json!({"project_id":"a"})).is_err());
    let mut deep = r;
    deep["chain"] = json!(["a", "b", "c", "d", "e", "f", "g", "h"]);
    assert!(calls::limits(&deep, &json!({}), &json!({"project_id":"i"})).is_err());
    Ok(())
}

#[test]
fn service_ticket_reuses_only_the_exact_child_input() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    let ticket = json!({"source":"b","root":"workflow","id":"ticket","request":{"entry":"check","destination":"c"}});
    let mut c = request("c");
    c["call_id"] = json!("call");
    c["parent_request_id"] = json!("b1");
    c["ticket"] = json!({"source":"b","workflow_id":"workflow","delegation_id":"ticket"});
    c["contract"] = json!({"delegation_entry":"check"});
    c["files"] = json!([
      {"kind":"input","origin":{"request_id":"b1","file_id":"file"}},
      {"kind":"input","origin":{"request_id":"other"}},
      {"kind":"result","origin":{"request_id":"b1"}}
    ]);
    let key = hash(&(&ticket["source"], &ticket["id"]));
    assert!(ticket_inputs(&w, &ticket)?.is_empty());
    db.write(|tx| {
        tx.put("ticket", &key, &json!({"call_id":"call","child":"c"}))?;
        tx.save(&mut c, "call.accepted", json!({}))
    })?;
    assert_eq!(ticket_inputs(&w, &ticket)?, vec![c["files"][0].clone()]);
    for field in ["entry", "destination"] {
        let mut wrong = ticket.clone();
        wrong["request"][field] = json!("other");
        assert!(ticket_inputs(&w, &wrong).is_err());
    }
    c["status"] = json!("cancelled");
    db.write(|tx| tx.save(&mut c, "request.cancelled", json!({})))?;
    assert!(ticket_inputs(&w, &ticket).is_err());
    Ok(())
}

#[test]
fn service_nested_replay_and_cancel_are_ordered() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    let mut a = request("a");
    let mut b = request("b");
    let mut c = request("c");
    for (parent, child) in [("a", &mut b), ("b", &mut c)] {
        child["parent_request_id"] = json!(parent);
        child["call_id"] = json!(parent);
    }
    a["calls"] = json!([{"call_id":"a","child":"b","required":true,"call_revision":1}]);
    b["calls"] = json!([{"call_id":"b","child":"c","required":true,"call_revision":1}]);
    db.write(|tx| {
        for r in [&mut a, &mut b, &mut c] {
            tx.save(r, "request.started", json!({}))?;
        }
        for n in 0..130 {
            tx.save(
                &mut b,
                "progress",
                json!({"stage":"核实","completed":n,"secret":"NEVER_EXPORT"}),
            )?;
        }
        calls::project(tx, &mut a)?;
        assert_eq!(a["calls"][0]["cursor"], 131);
        let events = tx.events("a", 1)?;
        assert_eq!(events.len(), 2);
        assert!(!json!(events).to_string().contains("NEVER_EXPORT"));
        Ok(())
    })?;
    drop(db);
    Ledger::open(&w)?.write(|tx| {
        let mut a = tx.load("a")?;
        calls::project(tx, &mut a)?;
        assert_eq!(a["revision"], 3);
        calls::cancel(tx, &mut a, "user", &Value::Null)?;
        calls::cancel(tx, &mut a, "user", &Value::Null)?;
        assert_eq!(a["revision"], 4);
        for id in ["a", "b", "c"] {
            assert_eq!(tx.load(id)?["status"], "cancelling")
        }
        assert!(!calls::settled(tx, &a, false)?);
        c = tx.load("c")?;
        c["status"] = json!("cancelled");
        tx.save(&mut c, "request.cancelled", json!({}))?;
        b = tx.load("b")?;
        assert!(calls::settled(tx, &b, false)?);
        assert!(!calls::settled(tx, &b, true)?);
        assert!(!calls::settled(tx, &a, false)?);
        b["status"] = json!("cancelled");
        tx.save(&mut b, "request.cancelled", json!({}))?;
        assert!(calls::settled(tx, &a, false)?);
        Ok(())
    })
}

#[test]
fn service_nested_internal_questions_and_approvals_require_explicit_grants() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    let mut parent = request("a");
    let mut downstream = request("b");
    downstream["status"] = json!("waiting_interaction");
    downstream["interaction"] =
        json!({"role":"approver","interaction_id":"q","revision":1,"allow_supervisor":true});
    let edge = json!({"call_id":"call"});
    db.write(|tx|{
        let mut e=json!({"kind":"answer","interaction_id":"q","revision":1,"action":"answer","evidence":"previously checked"});
        assert!(routing::route(tx,&w,&mut parent,&mut downstream,&e,&edge).is_err());
        e["kind"]=json!("forward");
        assert!(routing::route(tx,&w,&mut parent,&mut downstream,&e,&edge).is_err());
        downstream["interaction"]["role"]=json!("requester");
        downstream["interaction"]["relay"]=json!(true);
        parent["interaction_mode"]=json!("none");
        assert!(routing::route(tx,&w,&mut parent,&mut downstream,&e,&edge).is_err());
        parent["interaction_mode"]=json!("interactive");
        routing::route(tx,&w,&mut parent,&mut downstream,&e,&edge)?;
        assert_ne!(parent["interaction"]["interaction_id"],"q");
        assert_eq!(parent["route"]["interaction_id"],"q");
        Ok(())
    })
}
#[test]
fn concurrent_first_request_lists_share_the_ledger() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|threads| {
        let jobs = (0..8)
            .map(|_| {
                threads.spawn(|| -> Result<()> {
                    barrier.wait();
                    let mut db = Ledger::open(&w)?;
                    let spec = json!({"project_id":"p","service":"test.read","version":1});
                    let list = request_operation(
                        &mut db,
                        &w,
                        &Credential::Local("op".into(), false),
                        "service.list_requests",
                        &spec,
                    )?;
                    assert_eq!(list["items"], json!([]));
                    Ok(())
                })
            })
            .collect::<Vec<_>>();
        for job in jobs {
            job.join().unwrap()?;
        }
        Ok(())
    })
}

#[test]
fn request_list_and_files_read_committed_data_while_a_writer_is_active() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut reader = Ledger::open(&w)?;
    let mut writer = Ledger::open(&w)?;
    reader
        .read()
        .0
        .busy_timeout(std::time::Duration::ZERO)
        .map_err(store::db_error)?;
    let p = json!({"project_id":"p","service":"test.read","version":1,"request_id":"p"});
    let auth = Credential::Local("op".into(), false);
    let mut r = request("p");
    r["scope"] = json!(scope(&p)?);
    writer.write(|tx| tx.save(&mut r, "request.started", json!({})))?;
    writer.write(|tx| {
        r["status"] = json!("completed");
        tx.save(&mut r, "request.completed", json!({}))?;
        let list = request_operation(&mut reader, &w, &auth, "service.list_requests", &p)?;
        assert_eq!(list["items"][0]["status"], "running");
        let view = request_operation(&mut reader, &w, &auth, "service.get", &p)?;
        assert_eq!(view["status"], "running");
        let files = request_operation(&mut reader, &w, &auth, "service.files", &p)?;
        assert_eq!(files["items"], json!([]));
        Ok(())
    })?;
    let list = request_operation(&mut reader, &w, &auth, "service.list_requests", &p)?;
    assert_eq!(list["items"][0]["status"], "completed");
    Ok(())
}
#[test]
fn trace_snapshot_keeps_writer_free_and_lock_contention_is_retryable() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut reader = Ledger::open(&w)?;
    let mut worker = Ledger::open(&w)?;
    worker
        .read()
        .0
        .busy_timeout(std::time::Duration::ZERO)
        .map_err(store::db_error)?;
    let mut child = request("child");
    child["ticket"] = json!({"status":"reported"});
    worker.write(|tx| tx.save(&mut child, "request.started", json!({})))?;
    reader.snapshot(|tx| {
        let before = tx.load("child")?;
        worker.write(|other| other.save(&mut child, "request.progress", json!({})))?;
        assert_eq!(before, tx.load("child")?);
        Ok(())
    })?;
    assert_eq!(reader.read().load("child")?["revision"], 2);
    reader.write(|_| {
        let busy = worker
            .write(|tx| tx.save(&mut child, "request.progress", json!({})))
            .unwrap_err();
        assert_eq!(busy.code, "storage_busy");
        Ok(())
    })?;
    assert_eq!(worker.read().runnable(16, "", |_| false)?[0].1, "child");
    assert_eq!(worker.read().load("child")?, child);
    worker.write(|tx| tx.save(&mut child, "request.progress", json!({})))?;
    assert_eq!(child["revision"], 3);
    assert_eq!(child["ticket"]["status"], "reported");
    assert_eq!(
        store::db_error(rusqlite::Error::InvalidQuery).code,
        "storage"
    );
    Ok(())
}

#[test]
fn no_service_token_can_carry_a_signing_role() {
    for role in ["approver", "developer_authorizer", "release_approver"] {
        let refused = grantable_role(role).unwrap_err();
        assert!(
            refused.message.contains("Host"),
            "{role}: {}",
            refused.message
        );
    }
    assert!(grantable_role("requester").is_ok());
    assert!(grantable_role("reviewer").is_ok());
    assert!(grantable_role("operator").is_err());
}

fn signing_request() -> Value {
    let mut r = request("sign");
    r["status"] = json!("waiting_interaction");
    r["interaction"] = json!({"role":"approver","interaction_id":"q","revision":1,
        "actions":["approve"],"schema":{"type":"object"},"data":{"sha256":"s"}});
    r
}

fn access(role: &str, local: bool) -> Access {
    Access {
        organization: None,
        subject: "someone".into(),
        owner: "owner".into(),
        role: role.into(),
        scope: "svc".into(),
        source: "demo".into(),
        local,
    }
}

#[test]
fn a_token_issued_before_signing_roles_were_withdrawn_still_cannot_sign() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    let respond =
        json!({"interaction_id":"q","revision":1,"action":"approve","sha256":"s","answer":{}});
    db.write(|tx| {
        let mut r = signing_request();
        let refused =
            routing::respond(tx, &w, &mut r, &access("approver", false), &respond).unwrap_err();
        assert_eq!(refused.code, "permission_denied");
        assert_eq!(r["status"], "waiting_interaction", "nothing was decided");
        assert!(r["decisions"].as_array().unwrap().is_empty());
        Ok(())
    })
}

#[test]
fn the_signing_link_names_the_request_and_nothing_secret() {
    let path = requests::link_path("p1", "domain-a", "svc.v", 2, "r-9").unwrap();
    assert_eq!(
        path,
        "/?project_id=p1&domain=domain-a&service_id=svc.v&service_version=2&service_request=r-9"
    );
    for hostile in ["a&b", "a b", "a/../b", "", "a#b", "a?b"] {
        assert!(
            requests::link_path(hostile, "d", "s", 1, "i").is_err(),
            "{hostile}"
        );
        assert!(
            requests::link_path("p", "d", "s", 1, hostile).is_err(),
            "{hostile}"
        );
    }
}

fn quorum_request(quorum: u64) -> Value {
    let mut r = signing_request();
    r["interaction"]["quorum"] = json!(quorum);
    r
}

fn signer_named(subject: &str) -> Access {
    Access {
        subject: subject.into(),
        ..access("approver", true)
    }
}

fn approval() -> Value {
    json!({"interaction_id":"q","revision":1,"action":"approve","sha256":"s","answer":{}})
}

#[test]
fn a_countersigned_request_completes_only_when_distinct_subjects_have_signed() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    db.write(|tx| {
        let mut r = quorum_request(2);
        routing::respond(tx, &w, &mut r, &signer_named("alice"), &approval())?;
        assert_eq!(
            r["status"], "waiting_interaction",
            "one of two is not enough"
        );
        assert_eq!(r["interaction"]["remaining"], 1);
        assert_eq!(r["decisions"].as_array().unwrap().len(), 1);
        assert_eq!(r["decisions"][0]["assurance"], "host_session");

        // The same subject cannot make up the second signature.
        let again =
            routing::respond(tx, &w, &mut r, &signer_named("alice"), &approval()).unwrap_err();
        assert_eq!(again.code, "interaction_closed");
        assert_eq!(r["decisions"].as_array().unwrap().len(), 1);

        routing::respond(tx, &w, &mut r, &signer_named("bob"), &approval())?;
        assert_eq!(r["status"], "running");
        assert!(r["interaction"].is_null());
        assert_eq!(r["decisions"].as_array().unwrap().len(), 2);
        assert_eq!(r["receipt"]["action"], "approve");
        let always = [
            "interaction_id",
            "action",
            "answer",
            "files",
            "role",
            "subject",
        ];
        assert_eq!(
            receipts::misfits("effects", "interaction", &r["receipt"], &always),
            Vec::<String>::new()
        );
        Ok(())
    })
}

#[test]
fn a_late_answer_to_a_superseded_ticket_is_refused() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    db.write(|tx| {
        let mut r = quorum_request(2);
        routing::respond(tx, &w, &mut r, &signer_named("alice"), &approval())?;
        // The question is re-issued (new id, next revision); the old ticket is stale.
        r["interaction"]["interaction_id"] = json!("q2");
        r["interaction"]["revision"] = json!(2);
        let late = routing::respond(tx, &w, &mut r, &signer_named("bob"), &approval()).unwrap_err();
        assert_eq!(late.code, "interaction_closed");
        assert_eq!(
            r["decisions"].as_array().unwrap().len(),
            1,
            "no decision was added"
        );
        assert_eq!(r["status"], "waiting_interaction");

        // An expired question cannot be signed either.
        let mut expired = quorum_request(1);
        expired["interaction"]["expires_at"] = json!(1);
        let refused = routing::respond(tx, &w, &mut expired, &signer_named("carol"), &approval())
            .unwrap_err();
        assert_eq!(refused.code, "interaction_expired");
        Ok(())
    })
}

#[test]
fn repeated_failures_with_one_bearer_token_end_in_rate_limited_but_valid_tokens_are_unaffected()
-> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    let spec = json!({"project_id":"p","service":"svc","version":1});
    let live = format!("live-{}", uid());
    let grant = json!({"scope":scope(&spec)?,"subject":"site","source":"web","role":"requester",
        "expires_at":now()+60_000,"organization":null});
    db.write(|tx| tx.put("grant", &live, &grant))?;
    let guess = Credential::Bearer(format!("guess-{}", uid()));
    for _ in 0..throttle::PER_TOKEN {
        let e = Access::authorize(&db.read(), &guess, &spec).err().unwrap();
        assert_eq!(e.code, "unauthenticated");
    }
    let limited = Access::authorize(&db.read(), &guess, &spec).err().unwrap();
    assert_eq!(limited.code, "rate_limited");
    assert_eq!(
        http::error_status("rate_limited"),
        crate::StatusCode::TOO_MANY_REQUESTS
    );
    assert!(Access::authorize(&db.read(), &Credential::Bearer(live), &spec).is_ok());
    Ok(())
}

#[test]
fn a_refused_call_tells_the_delegation_it_was_to_hand_over() -> Result<()> {
    use devdesk_core::workflow_delegation as ledger;
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let project = w.dispatch(
        "project.create",
        json!({"project_id":null,"command_id":uid(),"target":null,"payload":{"title":"source"}}),
    )?["id"]
        .clone();
    let source = w.project_engine(project.as_str())?;
    let id = "d".repeat(64);
    let key = format!("out:{id}");
    source.store.extension_state_put(
        ledger::NAMESPACE,
        &key,
        Some(0),
        &json!({"id":id,"source":project,"root":"workflow","status":"offered","events":[]}),
    )?;
    let mut r = request("a");
    r["project_id"] = project;
    let call = json!({"kind":"call","call_key":"k","call_revision":1,"service":"none.check","version":1,
        "input":{},"workflow_id":"workflow","delegation_id":id});
    let refused = Ledger::open(&w)?
        .write(|tx| calls::execute(tx, &w, &mut r, &call))
        .unwrap_err();
    calls::report_handover(&w, &r, &refused);
    let told = ledger::item(&source, &key)?;
    assert_eq!(told.value["held_up"]["code"], refused.code);

    // A call that hands nothing over has no delegation to tell.
    let mut plain = call.clone();
    plain.as_object_mut().unwrap().remove("delegation_id");
    let refused = Ledger::open(&w)?
        .write(|tx| calls::execute(tx, &w, &mut r, &plain))
        .unwrap_err();
    calls::report_handover(&w, &r, &refused);
    assert_eq!(ledger::item(&source, &key)?.revision, told.revision);
    Ok(())
}

/// A handler that breaks a rule of composition breaks it again on every try. As a platform
/// fault it would be tried until the deadline of the request, days later.
#[test]
fn a_call_the_rules_forbid_is_the_handlers_refusal_and_not_a_platform_fault() -> Result<()> {
    const REFUSAL: &str = "domain_service_protocol";
    let r = json!({"chain":["a"],"remaining_budget":2,"deadline":now()+60_000});
    for beyond in [json!({"budget":3}), json!({"deadline":now()+70_000})] {
        let refused = calls::limits(&r, &beyond, &json!({"project_id":"c"})).unwrap_err();
        assert_eq!(refused.code, REFUSAL, "{beyond}");
    }

    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    db.write(|tx| {
        let mut asked = signing_request();
        asked["interaction"]["role"] = json!("requester");
        asked["interaction"]["relay"] = json!(true);
        let edge = json!({"call_id":"call"});
        let forward = json!({"kind":"forward","interaction_id":"q","revision":1});
        let mut silent = request("parent");
        silent["interaction_mode"] = json!("none");
        let refused = routing::route(tx, &w, &mut silent, &mut asked, &forward, &edge).unwrap_err();
        assert_eq!(refused.code, REFUSAL);
        assert!(refused.message.contains("none"), "{}", refused.message);
        assert_eq!(silent["status"], "running");
        // Someone is there to answer: the same question is passed on.
        let mut attended = request("parent");
        routing::route(tx, &w, &mut attended, &mut asked, &forward, &edge)?;
        assert_eq!(attended["status"], "waiting_interaction");
        Ok(())
    })
}

/// Whoever signs sees what is to be signed, not what was handed in. The Host's own session
/// is its operator and reads everything.
#[test]
fn a_signing_role_never_reads_the_input_of_a_request() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    db.write(|tx| {
        let mut r = signing_request();
        r["organization"] = Value::Null;
        r["input"] = json!({"rows":["raw"]});
        r["files"] = json!([{"file_id":"raw","kind":"input","reference":{}},
            {"file_id":"draft","kind":"intermediate","reference":{}}]);
        tx.save(&mut r, "request.started", json!({}))?;
        let ids = |files: &Value| -> Vec<String> {
            let files = files.as_array().unwrap().iter();
            files
                .map(|f| f["file_id"].as_str().unwrap().into())
                .collect()
        };
        for (who, input, files) in [
            (access("approver", false), Value::Null, vec!["draft"]),
            (
                access("release_approver", false),
                Value::Null,
                vec!["draft"],
            ),
            (
                access("operator", true),
                r["input"].clone(),
                vec!["raw", "draft"],
            ),
        ] {
            if who.role == "release_approver" {
                r["interaction"]["role"] = json!("release_approver");
                tx.save(&mut r, "message", json!({}))?;
            }
            let ask =
                |method| requests::dispatch(tx, &w, &who, method, &json!({"request_id":"sign"}));
            let seen = ask("service.get")?;
            assert_eq!(seen["input"], input, "{}", who.role);
            assert_eq!(ids(&seen["files"]), files, "{}", who.role);
            assert_eq!(ids(&ask("service.files")?["items"]), files, "{}", who.role);
        }
        Ok(())
    })
}

/// A workbook that a step had made before the cancellation was never delivered. While the
/// request runs it is shown, afterwards nobody is offered it. The input stays readable.
#[test]
fn a_cancelled_request_offers_no_undelivered_file() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    db.write(|tx| {
        let mut r = request("cancelled");
        r["files"] = json!([{"file_id":"raw","kind":"input","reference":{}},
            {"file_id":"draft","kind":"intermediate","reference":{}}]);
        tx.save(&mut r, "request.started", json!({}))?;
        for (status, offered) in [
            ("running", vec!["raw", "draft"]),
            ("cancelling", vec!["raw"]),
            ("cancelled", vec!["raw"]),
        ] {
            r["status"] = json!(status);
            tx.save(&mut r, "message", json!({}))?;
            let who = access("operator", true);
            let ask = |method: &str| {
                requests::dispatch(tx, &w, &who, method, &json!({"request_id":"cancelled"}))
            };
            for files in [
                ask("service.get")?["files"].clone(),
                ask("service.files")?["items"].clone(),
            ] {
                let ids: Vec<_> = files
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| f["file_id"].clone())
                    .collect();
                assert_eq!(ids, offered, "{status}");
            }
        }
        Ok(())
    })
}

#[test]
fn a_busy_package_cannot_hide_a_later_package_and_spare_slots_are_used() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    db.write(|tx| {
        for (id, digest) in [
            ("a1", "a"),
            ("a2", "a"),
            ("a3", "a"),
            ("b1", "b"),
            ("c1", "c"),
        ] {
            let mut row = request(id);
            row["digest"] = json!(digest);
            if id == "a1" {
                row["status"] = json!("cancelling");
            }
            tx.save(&mut row, "request.started", json!({}))?;
        }
        tx.defer("c1", now() + 60_000)
    })?;
    let tx = db.read();
    assert_eq!(tx.cancelling()?, ["a1"]);
    let next = |slots, last: &str, active: &str| -> Result<Vec<String>> {
        Ok(tx
            .runnable(slots, last, |id| id == active)?
            .into_iter()
            .map(|item| item.1)
            .collect())
    };
    assert_eq!(next(1, "a", "")?, ["b1"]);
    assert_eq!(next(4, "b", "")?, ["a1", "b1", "a2", "a3"]);
    assert_eq!(next(3, "a", "a1")?, ["b1", "a2", "a3"]);
    assert_eq!(next(3, "a", "b1")?, ["a1", "a2", "a3"]);
    Ok(())
}

#[test]
fn a_parent_that_waits_for_several_looks_again_when_one_comes_to_rest() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    let (mut parent, mut one, mut other) = (request("a"), request("b"), request("c"));
    for child in [&mut one, &mut other] {
        child["parent_request_id"] = json!("a");
        child["status"] = json!("queued");
    }
    parent["join"] = json!({"until":"first","calls":[]});
    let due = |db: &Ledger| -> Result<bool> {
        let rows = db.read().runnable(9, "", |_| false)?;
        Ok(rows.iter().any(|(_, id)| id == "a"))
    };
    let later = |tx: &Tx<'_>| tx.defer("a", now() + 600_000);
    db.write(|tx| {
        tx.save(&mut parent, "request.started", json!({}))?;
        later(tx)?;
        one["status"] = json!("running");
        tx.save(&mut one, "request.started", json!({}))
    })?;
    assert!(!due(&db)?, "a child that goes on is no news");
    for status in ["completed", "waiting_interaction"] {
        db.write(|tx| {
            later(tx)?;
            other["status"] = json!(status);
            tx.save(&mut other, "request.progress", json!({}))
        })?;
        assert!(due(&db)?, "{status}");
    }
    db.write(|tx| {
        parent["join"] = Value::Null;
        tx.save(&mut parent, "progress", json!({}))?;
        later(tx)?;
        one["status"] = json!("failed");
        tx.save(&mut one, "request.failed", json!({}))
    })?;
    assert!(!due(&db)?, "a parent that waits for nobody is left alone");
    Ok(())
}

#[test]
fn service_scheduler_resumes_due_interaction_and_stops_cleanly() -> Result<()> {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    let mut row = request("a");
    row["digest"] = json!("package");
    row["status"] = json!("waiting_interaction");
    row["interaction"] = json!({"interaction_id":"old","expires_at":0});
    db.write(|tx| tx.save(&mut row, "interaction.required", json!({})))?;
    let app = rest_tests::app(w, "127.0.0.1:4321".parse().unwrap());
    let scheduler = start_scheduler(app.clone()).unwrap();
    app.service_wake.notify_one();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && db.read().load("a").is_ok_and(|r| r["revision"] == 1) {
        std::thread::sleep(Duration::from_millis(20));
    }
    app.stopping
        .store(true, std::sync::atomic::Ordering::Relaxed);
    app.service_wake.notify_one();
    scheduler.join().unwrap();
    let resumed = db.read().load("a")?;
    assert_eq!(resumed["revision"], 2);
    assert_ne!(resumed["interaction"]["interaction_id"], "old");
    assert!(resumed["interaction"]["expires_at"].as_u64().unwrap() > now());
    Ok(())
}

#[test]
fn formal_gate_cannot_be_signed_by_its_own_local_applicant() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    for role in ["approver", "release_approver"] {
        let mut r = signing_request();
        r["interaction"]["role"] = json!(role);
        r["interaction"]["data"]["binding"] = json!("decide");
        let error = db
            .write(|tx| routing::respond(tx, &w, &mut r, &signer_named("user"), &approval()))
            .unwrap_err();
        assert!(error.message.contains("独立授权人"));
        assert_eq!(r["decisions"], json!([]));
    }
    Ok(())
}

#[test]
fn former_signing_tokens_are_not_read_capabilities() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let mut db = Ledger::open(&w)?;
    let p = json!({"project_id":"p","service":"example.test","version":1});
    let token = uid();
    let v = json!({"scope":scope(&p)?,"subject":"former","source":"portal","role":"approver","expires_at":now()+60_000});
    db.write(|tx| tx.put("grant", &token, &v))?;
    assert!(Access::authorize(&db.read(), &Credential::Bearer(token), &p).is_err());
    Ok(())
}
