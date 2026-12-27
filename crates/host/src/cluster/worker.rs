//! A worker never opens a project's SQLite store or runs dataset recovery.
use super::*;
use std::{sync::mpsc, thread};

pub(super) fn claim(c: &Cluster) -> Outcome<Option<Value>> {
    c.db.write(|t| {
        let limits = scheduling::policy(t)?;
        t.repair_ready()?;
        if !t.has_slot(limits.concurrency)? {
            return Ok(None);
        }
        let registry = if c.cfg["managed_release"] == true {
            t.get("meta", "release")?
        } else {
            Value::Null
        };
        let node = &registry["nodes"][&c.node];
        let prepared = node["packages"]
            .as_object()
            .map(|items| items.keys().cloned().collect::<Vec<_>>())
            .or_else(|| {
                node["prepared"].as_array().map(|items| {
                    items
                        .iter()
                        .filter_map(|i| i.as_str().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
            });
        let Some(mut r) = coordination::take(c, t, prepared.as_deref())? else {
            return Ok(None);
        };
        checked(
            !terminal(&r) && c.bundle(text(&r, "digest")?).is_some(),
            "missing_package",
        )?;
        if c.cfg["managed_release"] == true
            && !release::eligible(&registry, &c.node, text(&r, "id")?, t.now)
        {
            return Ok(None);
        }
        if park_disputed(c, t, &mut r)? {
            return Ok(None);
        }
        if r["status"] == "running" {
            let attempts = r["lease_losses"].as_u64().unwrap_or(0).saturating_add(1);
            r["lease_losses"] = json!(attempts);
            r["lease_losses_total"] = json!(
                r["lease_losses_total"]
                    .as_u64()
                    .unwrap_or(0)
                    .saturating_add(1)
            );
            if attempts > limits.retry_limit {
                r["status"] = json!("blocked");
                r["error"] = json!({"code":"lease_losses_exhausted"});
                c.save(t, &mut r, "request.blocked", None)?;
                return Ok(None);
            }
        }
        if let Some(previous) = r["node"].as_str() {
            r["resumed_local"] = json!(previous == c.node);
            r["resume_queue_ms"] = json!(
                t.now
                    .saturating_sub(r["scheduled_for"].as_u64().unwrap_or(t.now))
            );
        }
        r["node"] = json!(c.node);
        r["epoch"] = json!(
            r["epoch"]
                .as_u64()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or("epoch_exhausted")?
        );
        r["until"] = json!(t.now + c.ttl);
        r["status"] = json!("running");
        c.save(t, &mut r, "request.started", Some(t.now + c.ttl))?;
        Ok(Some(r))
    })
}
fn park_disputed(c: &Cluster, t: &mut Tx, r: &mut Value) -> Outcome<bool> {
    match binding::forward(t, r) {
        Ok(()) => Ok(false),
        Err(code) if code == "needs_reconciliation" => {
            r["status"] = json!("blocked");
            r["error"] = json!({"code":code});
            c.save(t, r, "request.blocked", None)?;
            Ok(true)
        }
        Err(code) => Err(code),
    }
}

fn current(t: &mut Tx, original: &Value) -> Outcome<Value> {
    let r = t.get("request", text(original, "id")?)?;
    checked(
        r["status"] == "running"
            && r["epoch"] == original["epoch"]
            && r["node"] == original["node"]
            && r["revision"] == original["revision"]
            && r["progress_deadline"].as_u64().is_none_or(|u| u > t.now)
            && r["until"].as_u64().is_some_and(|n| n > t.now),
        "stale",
    )?;
    kernel::ExecutionScope::bind(original)
        .and_then(|scope| scope.check(&r))
        .map_err(|_| "stale")?;
    Ok(r)
}
// Entity revision, service continuation and receipt share a commit.
fn entity(t: &mut Tx, r: &Value, e: &Value) -> Outcome<Value> {
    let rule = &r["contract"]["operations"][text(e, "operation")?];
    let key = text(e, "key")?;
    let ty = text(&rule["fixed"], "type_ref")?;
    let scope = hash(&(&r["service"], ty, key));
    let old = t.get("entity", &scope)?;
    let revision = old["revision"].as_u64().unwrap_or(0);
    match text(rule, "effect")? {
        "state_get" => Ok(json!({"key":key,"revision":revision,"data":old["data"]})),
        "state_put" => {
            if e["expected_revision"] != revision {
                checked(e["on_conflict"] == "receipt", "revision_conflict")?;
                return Ok(json!({"key":key,"conflict":true}));
            }
            checked(e["data"].is_object(), "invalid_data")?;
            let revision = revision.checked_add(1).ok_or("revision_exhausted")?;
            t.put(
                "entity",
                &scope,
                &json!({"revision":revision,"data":e["data"]}),
                None,
            )?;
            Ok(json!({"key":key,"revision":revision}))
        }
        _ => Err("unsupported_operation".into()),
    }
}
fn advance(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    next: &Value,
    receipt: &Value,
) -> Outcome<(&'static str, Option<u64>)> {
    use devdesk_domain::ServiceOperation as Op;
    use kernel::{ExecutionScope, Facts, Next};
    if nested::active(r) {
        return nested::settle(c, t, r, next);
    }
    let scope = ExecutionScope::bind(r).map_err(|e| e.code)?;
    let file = receipt.get("output").map(
        |output| json!({"file_id":output["file_id"],"kind":"intermediate","reference":output}),
    );
    let facts = Facts {
        receipt: receipt.clone(),
        file,
    };
    let decision = kernel::reduce(&scope, r, next, facts, t.now, |row, op, effect| {
        let mut apply = || -> Outcome<Next> {
            let suspended = |(event, due)| Next::Suspended(event, due);
            match op {
                Op::Call | Op::Observe | Op::Forward | Op::Adopt => {
                    nested::apply(c, t, row, effect).map(suspended)
                }
                Op::Workflow => {
                    agent::prepare(c, row, effect)?;
                    Ok(Next::Suspended("agent.required", None))
                }
                Op::Business => {
                    row["receipt"] = entity(t, row, effect)?;
                    Ok(Next::Progress)
                }
                Op::Transaction => super::transaction_effect(c, t, row, effect).map(suspended),
                Op::Interaction => {
                    checked(
                        (matches!(effect["role"].as_str(), Some("requester" | "reviewer"))
                            && effect.get("quorum").is_none()
                            || effect["role"] == "approver"
                                && effect["quorum"]
                                    .as_u64()
                                    .is_some_and(|n| (1..=25).contains(&n))
                                && !kernel::capability::declaration(&row["contract"]).is_null())
                            && effect.get("publish_key").is_none(),
                        "unsupported_gate",
                    )?;
                    let mut prompt = effect.clone();
                    kernel::stamp_question(&mut prompt, t.now);
                    prompt["interaction_id"] = json!(id());
                    prompt["revision"] = json!(row["revision"].as_u64().unwrap_or(0) + 1);
                    row["status"] = json!("waiting_interaction");
                    row["interaction"] = prompt;
                    Ok(Next::Suspended("interaction.required", None))
                }
                Op::Complete => {
                    nested::finish(row)?;
                    checked(effect.get("publish_key").is_none(), "unsupported_gate")?;
                    if let Some(schema) = row["contract"].get("output_schema") {
                        DomainPackages::validate_service(schema, &effect["result"])
                            .map_err(|e| e.code)?;
                    }
                    kernel::complete(row, effect).map_err(|e| e.code)?;
                    Ok(Next::Suspended("request.completed", None))
                }
                _ => Err("unsupported_effect".into()),
            }
        };
        apply().map_err(|code| devdesk_domain::err(&code, "集群执行端拒绝服务步骤"))
    })
    .map_err(|e| e.code)?;
    match decision {
        Next::Suspended(event, due) => Ok((event, due)),
        Next::Wake(wake) => {
            r["status"] = json!("queued");
            Ok(("request.progress", Some(wake)))
        }
        Next::Progress | Next::File => {
            r["until"] = json!(t.now + c.ttl);
            Ok((
                if decision == Next::File {
                    "file.available"
                } else {
                    "request.progress"
                },
                Some(t.now + c.ttl),
            ))
        }
    }
}
fn file(
    c: &Cluster,
    r: &Value,
    e: &Value,
    pending: &mut Option<object_generation::Stage>,
) -> Outcome<Value> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let name = text(e, "name")?;
    checked(
        !name.contains(['/', '\\']) && !name.chars().any(char::is_control),
        "invalid_filename",
    )?;
    let bytes = if let Some(raw) = e["content"].as_str() {
        raw.as_bytes().to_vec()
    } else {
        STANDARD
            .decode(e["content_base64"].as_str().ok_or("invalid_file")?)
            .map_err(|_| "invalid_file")?
    };
    checked(bytes.len() <= 16 * 1024 * 1024, "file_limit")?;
    *pending = Some(c.stage(&bytes)?);
    let digest = &pending.as_ref().ok_or("missing_stage")?.digest;
    let id = hash(&(&r["id"], &r["step"], &digest));
    Ok(
        json!({"file_id":id,"output":{"name":name,"filename":name,"file_id":id,"size":bytes.len(),"sha256":digest,"media_type":e["media_type"],"revision":1}}),
    )
}
fn drive(c: &Cluster, mut r: Value) -> Outcome<()> {
    let bundle = c.bundle(text(&r, "digest")?).ok_or("missing_package")?;
    loop {
        if let Err(reason) = kernel::decision::restore(&r)
            .map_err(|e| e.code)
            .and_then(|_| admission::recheck(c, &r, admission::clock()))
        {
            return c.db.write(|t| {
                let mut active = current(t, &r)?;
                active["status"] = json!("blocked");
                active["error"] = json!({"code":"execution_denied","reason":reason});
                c.save(t, &mut active, "request.blocked", None)
            });
        }
        let mut next = if nested::active(&r) {
            nested::dispatch(c, &bundle, &r)
        } else if r["intent"].is_object() {
            Ok(r["intent"].clone())
        } else {
            bundle.advance(&r).map_err(|e| e.code)
        };
        if !nested::active(&r) {
            next = next.and_then(|v| {
                if r["delegated"].is_string()
                    && !matches!(
                        v["effect"]["kind"].as_str(),
                        Some("wait" | "continue" | "complete" | "fail")
                    )
                {
                    return Err("delegate_effect_denied".into());
                }
                kernel::prepare(&r, &v["effect"]).map_err(|e| e.code)?;
                if v["effect"]["kind"] == "wait"
                    && let Some(sources) = v["effect"].get("sources")
                {
                    scheduling::validate_sources(sources)?;
                }
                Ok(v)
            });
        }
        // Freeze the exact intent before external work. Only the authenticated
        // material adapter can issue a receipt. Never trust a handler field.
        let mut receipt = Value::Null;
        let mut pending = None;
        if let Ok(v) = &next {
            let e = &v["effect"];
            if !nested::active(&r) && matches!(e["kind"].as_str(), Some("material" | "file")) {
                if r["intent"].is_null() {
                    r = c.db.write(|t| {
                        let mut active = current(t, &r)?;
                        admission::recheck(c, &active, t.now)?;
                        active["intent"] = v.clone();
                        let due = active["until"].as_u64();
                        c.save(t, &mut active, "effect.prepared", due)?;
                        Ok(active)
                    })?;
                }
                let result = admission::run_external(c, &r, e, &mut pending, |pending| {
                    if e["kind"] == "material" {
                        material::perform(c, &r, e, pending)
                    } else {
                        file(c, &r, e, pending)
                    }
                });
                match result {
                    Ok(value) => receipt = value,
                    Err(code) => next = Err(code),
                }
            }
        }
        r = c.db.write(|t| {
            let mut active = current(t, &r)?;
            if park_disputed(c, t, &mut active)? {
                return Ok(active);
            }
            admission::recheck(c, &active, t.now)?;
            let outcome = match &next {
                Ok(v) => t.attempt(|t| advance(c, t, &mut active, v, &receipt))?,
                Err(e) => Err(e.clone()),
            };
            let (event, due) = match outcome {
                Ok(x) => {
                    if let Some(stage) = &pending {
                        stage.pin(t)?
                    }
                    active["lease_losses"] = json!(0);
                    if !nested::active(&r)
                        && let Ok(ref v) = next
                        && v["effect"]["kind"] == "wait"
                        && let Some(sources) = v["effect"].get("sources")
                    {
                        scheduling::barrier(t, &mut active, sources)?
                    } else {
                        x
                    }
                }
                Err(code) => {
                    active = r.clone();
                    let decision = kernel::decision::record_failure(
                        &mut active,
                        &code,
                        t.now,
                        scheduling::policy(t)?.retry_limit,
                    );
                    if decision.event == "storage.retry" {
                        return Err(code);
                    }
                    if decision.event == "request.blocked" {
                        active["status"] = json!("blocked");
                        active["error"] = if decision.reason == "ocr_busy"
                            || decision.reason == "object_unavailable"
                        {
                            json!({"code":"deferrals_exhausted","reason":code})
                        } else {
                            json!({"code":code})
                        };
                        c.save(t, &mut active, "request.blocked", None)?;
                        return Ok(active);
                    }
                    if decision.action == kernel::decision::Action::Defer {
                        active["status"] = json!("queued");
                        c.save(t, &mut active, "effect.deferred", decision.wake_at)?;
                        return Ok(active);
                    }
                    nested::cancel(&mut active);
                    active["status"] = json!("failed");
                    active["error"] = json!({"code":code});
                    ("request.failed", None)
                }
            };
            c.save(t, &mut active, event, due)?;
            Ok(active)
        })?;
        if r["status"] != "running" {
            return Ok(());
        }
    }
}
fn renew(t: &mut Tx, heartbeat: &Cluster, key: &str, epoch: &Value) -> Outcome<()> {
    let mut latest = t.get("request", key)?;
    checked(
        latest["node"] == heartbeat.node
            && latest["epoch"] == *epoch
            && latest["status"] == "running"
            && latest["progress_deadline"]
                .as_u64()
                .is_none_or(|u| u > t.now)
            && latest["until"].as_u64().is_some_and(|v| v > t.now),
        "stale",
    )?;
    latest["until"] = json!(t.now + heartbeat.ttl);
    latest["scheduled_for"] = latest["until"].clone();
    t.put("request", key, &latest, Some(t.now + heartbeat.ttl))
}
pub(super) fn execute(c: Arc<Cluster>, r: Value) -> Outcome<()> {
    let (end, rx) = mpsc::channel::<()>();
    let key = text(&r, "id")?.to_owned();
    let epoch = r["epoch"].clone();
    let heartbeat = c.clone();
    let handle = thread::spawn(move || {
        while let Err(mpsc::RecvTimeoutError::Timeout) =
            rx.recv_timeout(Duration::from_millis(heartbeat.ttl / 3))
        {
            if heartbeat
                .db
                .renewal(&key, |t| renew(t, &heartbeat, &key, &epoch))
                .is_err()
            {
                break;
            }
        }
    });
    let result = drive(&c, r);
    drop(end);
    let _ = handle.join();
    result
}

#[test]
#[ignore = "uses the isolated database and object store of runtime_scheduler.py"]
fn local_scheduler_locks_and_gc() {
    let c = Cluster::open(true).unwrap();
    assert_eq!(c.cfg["scheduler_fixture"], true);
    c.db.write(|t| {
        let denied: Outcome<()> = t.attempt(|t| {
            t.put("entity", "rejected", &json!({"revision":1}), None)?;
            Err("rejected".into())
        })?;
        assert_eq!(denied.unwrap_err(), "rejected");
        assert!(t.get("entity", "rejected")?.is_null());
        Ok(())
    })
    .unwrap();
    let same_name = Cluster::open(true).unwrap();
    assert_ne!(c.node, same_name.node);
    let first = claim(&c).unwrap().unwrap();
    let key = text(&first, "id").unwrap();
    let epoch = &first["epoch"];
    assert!(
        claim(&same_name).unwrap().is_none(),
        "concurrency limit failed"
    );
    // Acquire the authoritative row before the heartbeat starts. The old
    // heartbeat must re-check the DB clock after its lock wait completes.
    let (tx, rx) = mpsc::channel();
    thread::scope(|threads| {
        threads.spawn(|| {
            same_name
                .db
                .write(|t| {
                    let mut r = t.get("request", key)?;
                    assert!(r["until"].as_u64().unwrap() > t.now);
                    r["until"] = json!(t.now + 350);
                    r["scheduled_for"] = r["until"].clone();
                    t.put("request", key, &r, Some(t.now + 350))?;
                    tx.send(()).unwrap();
                    thread::sleep(Duration::from_millis(600));
                    Ok(())
                })
                .unwrap()
        });
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            c.db.write(|t| renew(t, &c, key, epoch)).unwrap_err(),
            "stale"
        );
    });
    let takeover = claim(&same_name).unwrap().unwrap();
    assert_ne!(takeover["epoch"], first["epoch"]);
    assert!(c.db.write(|t| current(t, &first)).is_err());
    assert!(c.db.write(|t| renew(t, &c, key, epoch)).is_err());
    // A lock holder that exceeds lock_timeout cannot grant expired authority.
    let (tx, rx) = mpsc::channel();
    thread::scope(|threads| {
        threads.spawn(|| {
            same_name
                .db
                .write(|_| {
                    tx.send(()).unwrap();
                    thread::sleep(Duration::from_millis(2450));
                    Ok(())
                })
                .unwrap()
        });
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(c.db.write(|_| Ok(())).unwrap_err(), "runtime_storage");
    });
    c.db.write(|t| {
        let mut row = t.get("request", key)?;
        row["until"] = json!(t.now);
        row["scheduled_for"] = json!(t.now);
        t.put("request", key, &row, None)
    })
    .unwrap();
    // Missing due repaired, second consecutive loss exceeds the configured cap.
    assert!(claim(&c).unwrap().is_none());
    assert_eq!(
        c.db.write(|t| t.get("request", key)).unwrap()["status"],
        "blocked"
    );
    object_generation::exercise_gc(&c);
}
