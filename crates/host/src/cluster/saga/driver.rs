//! Takes the next due step of any request and carries it out in one transaction. Calls to a
//! target leave through `call`, each on its own thread and in the lane of its target.
use super::{call::Call, *};
use devdesk_adapters::service_cluster::{Rest, SCAN};

/// What one turn of the driver did.
enum Turn {
    Idle,
    Stepped,
    Call(Call),
}
pub(super) fn permission(row: &Value) -> tx::Permission {
    if row["spec"]["reverse"].is_string() {
        tx::Permission::Compensator
    } else {
        tx::Permission::Worker
    }
}
pub(super) fn commit(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    ledger: &Value,
    event: &str,
) -> Outcome<()> {
    t.put("meta", "transactions", ledger, None)?;
    let due = match r["status"].as_str() {
        Some("queued") => r["scheduled_for"].as_u64().or(Some(t.now)),
        Some("running") => r["until"].as_u64(),
        _ => None,
    };
    c.save(t, r, event, due)
}
pub(super) fn stop(r: &mut Value, ledger: &mut Value, reason: &str) -> Outcome<()> {
    transactions::cancel(ledger, r, kernel::transition::HOST)?;
    kernel::transition::abandoned(r, reason);
    Ok(())
}
pub(super) fn check(
    c: &Cluster,
    t: &mut Tx,
    r: &Value,
    key: &str,
    grant: bool,
) -> Outcome<binding::TransactionDeclaration> {
    let m = &r["saga_ops"][key];
    let name = text(m, "name")?;
    let rule = binding::declaration(&r["contract"], name).map_err(|e| e.code)?;
    let cap = binding::authorize(&r["contract"], &c.cfg["transaction_targets"], name)
        .map_err(|e| e.code)?;
    unchanged(&m["policy"], &policy(&c.cfg, &rule, &cap, t.now)?)?;
    if grant {
        if m["reverse"].is_null() {
            checked(c.cfg["recovery_only"] != true, "recovery_only")?;
            admission::recheck(c, r, t.now)?;
        }
        let actor = &r["approvers"][hash(&key)];
        checked(
            actor["role"] == "approver"
                && actor["principal"] != c.cfg["adapter_identity"]["principal"],
            "approval_required",
        )?;
        authorize(t, actor).map_err(|_| "approval_revoked")?;
    }
    Ok(rule)
}
pub(super) fn request(r: &Value, key: &str, row: &Value, args: Value) -> Value {
    let m = &r["saga_ops"][key];
    // A later refund has its own number, but the target knows the sale by the original one.
    let subject = m.get("original_subject").unwrap_or(&m["subject"]);
    json!({"version":2,"op":if args.is_null(){"query"}else{"execute"},"target":m["target"],"action":m["action"],
        "request":r["id"],"attempt":row["attempt"],"key":key,"digest":row["digest"],"args":args,
        "subject":subject,"original":m["original"],"resource":m["resource"],"expires_at":row["spec"]["expires_at"]})
}

pub(super) fn inverse(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    state: &mut Value,
    key: &str,
    row: &Value,
    asked: Option<u64>,
) -> Outcome<Value> {
    let rule = check(c, t, r, key, false)?;
    let mut m = r["saga_ops"][key].clone();
    let count = r["saga_ops"]
        .as_object()
        .ok_or("missing_operations")?
        .values()
        .filter(|i| i["reverse"] == key)
        .count();
    let cap = &c.cfg["transaction_targets"][text(&m, "name")?];
    let deadline = m["reversible_until"]
        .as_u64()
        .ok_or("invalid_deadline")?
        .min(
            t.now.saturating_add(
                cap["idempotency_window_ms"]
                    .as_u64()
                    .ok_or("invalid_retention")?,
            ),
        );
    let mut cmd = binding::saga::inverse(
        row,
        &rule,
        count,
        row["remaining"].as_u64().ok_or("unknown_balance")?,
        asked,
        deadline,
    )
    .map_err(|e| e.code)?;
    let original = &row["receipt"];
    m["action"] = cmd["spec"]["payload"]["action"].clone();
    m["original"] = original.clone();
    m["reverse"] = json!(key);
    if let Some(reservation) = m["resource"]["key"].as_str() {
        m["resource"] = r["saga_holds"][reservation].clone();
    }
    cmd["spec"]["binding_digest"] = json!(hash(&(&m["policy"], original, &m["resource"])));
    let undo = rule.compensation.as_ref().ok_or("missing_compensation")?;
    DomainPackages::validate_service(&undo.payload_schema, &cmd["spec"]["payload"])
        .map_err(|_| "invalid_compensation")?;
    let new_key = text(&cmd["spec"], "key")?.to_owned();
    let planned = json!({"key":new_key,"original":key,"units":cmd["spec"]["units"]});
    apply(
        state,
        text(r, "id")?,
        t.now,
        tx::Permission::Compensator,
        &c.node,
        &hash(&("inverse", &new_key)),
        cmd,
    )?;
    remember(r, &new_key, m)?;
    Ok(planned)
}

/// A second, then twice as long each time, up to a minute.
fn recheck_after(tries: u64) -> u64 {
    (1_000 << tries.min(6)).min(60_000)
}

/// One turn. A request that cannot be handled keeps its reason and waits longer each time, so
/// that it never holds up the others.
fn take(c: &Cluster, t: &mut Tx) -> Outcome<Turn> {
    let busy = lane::busy(c, t)?;
    let Some(job) = t.ready_outside("saga_outbox", &busy)? else {
        return Ok(Turn::Idle);
    };
    match t.attempt(|t| step(c, t, &job))? {
        Err(code) if !matches!(code.as_str(), "runtime_storage" | "authority_closed") => {
            let id = text(&job, "id")?;
            coordination::postpone(c, t, "saga_outbox", id, &code, 1_000, 60_000)?;
            let mut r = t.get("request", id)?;
            if r.is_object() && !terminal(&r) {
                r["saga_next"] = json!({"op":"review","reason":code,"owner":"operator","due":null});
                t.put("request", id, &r, None)?;
            }
            Ok(Turn::Stepped)
        }
        done => done,
    }
}

fn step(c: &Cluster, t: &mut Tx, job: &Value) -> Outcome<Turn> {
    let request_id = text(job, "id")?;
    let mut r = t.get("request", request_id)?;
    let mut state = t.get("meta", "transactions")?;
    if terminal(&r) || !active(&r) {
        t.put("saga_outbox", request_id, job, None)?;
        return Ok(Turn::Stepped);
    }
    // An obstacle is tried again on every turn. Most of them go away elsewhere.
    let obstacle = r["saga_blocker"].take();
    let decision = tx::saga::decision(&state, &r, t.now).map_err(|e| e.code)?;
    let key = decision["key"].as_str().unwrap_or("");
    let op = text(&decision, "op")?;
    let call = id();
    let mut turn = Turn::Stepped;
    if matches!(op, "permit" | "probe") {
        let target = text(&decision, "target")?;
        // An unreadable certificate is reported by the step itself.
        if lane::enter(c, t, target, &call) == Ok(false) {
            let mut later = job.clone();
            later["lane"] = json!(target);
            t.put("saga_outbox", request_id, &later, Some(t.now + 100))?;
            return Ok(Turn::Stepped);
        }
    }
    let prior = (r.clone(), state.clone());
    let mut quiet = decision["escalated"] == true && r["saga_next"]["escalated"] == true;
    let mut act = || -> Outcome<()> {
        match op {
            "abort" => stop(&mut r, &mut state, text(&decision, "reason")?),
            "settle" => settle::settle(t, &mut r, &mut state),
            "resume" => {
                super::super::binding::next(&mut r, &state, t.now)?;
                if r["status"] == "blocked" {
                    stop(&mut r, &mut state, "reservation_expired")?
                }
                Ok(())
            }
            "approve" | "review" => Ok(()),
            _ => {
                let row = tx::planned(&state, request_id, key).map_err(|e| e.code)?;
                if op == "inverse" {
                    return inverse(c, t, &mut r, &mut state, key, &row, None).map(drop);
                }
                if op == "probe" {
                    // Asking sends no money. It needs the same target, not a valid certificate.
                    let m = &r["saga_ops"][key];
                    same_target(m, &c.cfg["saga_targets"][text(m, "target")?])?;
                    let revision = row["revision"].as_u64().ok_or("invalid_revision")?;
                    let observer = authority(request_id, t.now, tx::Permission::Observer, &call);
                    tx::saga::probe(&mut state, &observer, key, revision).map_err(|e| e.code)?;
                    turn = Turn::Call(Call::query(&call, request(&r, key, &row, Value::Null))?);
                    return Ok(());
                }
                let cmd = match op {
                    "permit" => {
                        check(c, t, &r, key, true)?;
                        json!({"kind":"permit","key":key})
                    }
                    "close_permit" => {
                        json!({"kind":"close_permit","key":key,"attempt":row["attempt"]})
                    }
                    "close_unsent" => {
                        json!({"kind":"close_unsent","key":key,"revision":row["revision"],"reason":"expired"})
                    }
                    _ => return Err("invalid_next_action".into()),
                };
                apply(
                    &mut state,
                    request_id,
                    t.now,
                    permission(&row),
                    &call,
                    &hash(&(key, op, &row["revision"])),
                    cmd,
                )?;
                if op == "permit" {
                    turn = Turn::Call(Call::permitted(
                        &call,
                        &request(&r, key, &row, Value::Null),
                    )?);
                }
                Ok(())
            }
        }
    };
    let mut event = format!("saga.{op}");
    if let Err(code) = act() {
        (r, state) = prior;
        turn = Turn::Stepped;
        if matches!(code.as_str(), "runtime_storage" | "authority_closed") {
            return Err(code);
        }
        if let Some(target) = decision["target"].as_str() {
            lane::leave(t, target, &call)?;
        }
        let gone = matches!(
            code.as_str(),
            "expired" | "hold_unavailable" | "deadline_exceeded"
        );
        if gone && r["status"] != "cancelling" {
            stop(&mut r, &mut state, &code)?;
        } else if matches!(code.as_str(), "approval_revoked" | "approval_required")
            && approval::void(&mut state, request_id, t.now, key, &code)?
        {
            event = "saga.approval_void".into();
        } else {
            quiet = obstacle == code.as_str();
            let tries = if quiet {
                r["saga_recheck"]["tries"].as_u64().unwrap_or(0)
            } else {
                0
            };
            r["saga_recheck"] = json!({"tries":tries + 1,"at":t.now + recheck_after(tries)});
            r["saga_blocker"] = json!(code);
        }
    }
    if r["saga_blocker"].is_null() {
        r["saga_recheck"] = Value::Null;
    }
    r["saga_actor"] = json!({"node":c.node,"principal":c.cfg["adapter_identity"]["principal"],"op":op,"key":key,"at":t.now});
    if quiet {
        // The timeline says once that nothing goes on, not at every new attempt.
        t.put("meta", "transactions", &state, None)?;
        schedule(t, &mut r)?;
        t.put("request", request_id, &r, None)?;
        return Ok(turn);
    }
    commit(c, t, &mut r, &state, &event)?;
    if op == "permit" && matches!(turn, Turn::Call(_)) {
        // The permit is held like every other piece of work, for one lease. A store that takes a
        // second for each commit would otherwise lose one permit after the other.
        let until = t.now + c.ttl;
        let permit = json!({"id":request_id,"key":key,"lease":hash(&call),"node":c.node,"generation":c.cfg["generation"],
            "revision":r["revision"],"until":until,"due":until});
        t.put("saga_outbox", request_id, &permit, Some(until))?;
    }
    Ok(turn)
}

/// The configuration of an adapter.
pub(in crate::cluster) fn configured(cfg: &Value) -> Outcome<()> {
    checked(
        cfg["adapter_identity"]["role"] == "adapter"
            && cfg["adapter_keys"].is_object()
            && cfg.get("tokens").is_none(),
        "invalid_adapter_role",
    )
}

/// Works as soon as the deployment is open.
pub(in crate::cluster) fn run(slot: &members::Slot) -> Outcome<()> {
    let mut rest = Rest::default();
    let c = loop {
        if lease::leaving() {
            return Ok(());
        }
        if let Some(c) = slot.cluster() {
            break c;
        }
        rest.until(std::time::Instant::now() + SCAN);
    };
    let actor = &c.cfg["adapter_identity"];
    let mut calls: Vec<std::thread::JoinHandle<()>> = vec![];
    background::serve(
        &c,
        "saga adapter",
        &["saga_outbox"],
        Duration::from_millis(100),
        || {
            calls.retain(|call| !call.is_finished());
            if c.differs().is_some() {
                return Ok(false);
            }
            match c.together(actor, |t| take(&c, t))? {
                Turn::Idle => return Ok(false),
                Turn::Stepped => {}
                Turn::Call(call) => {
                    let c = c.clone();
                    calls.push(std::thread::spawn(move || call.run(&c)));
                }
            }
            Ok(true)
        },
    );
    // A dispatch and its receipt finish before the process ends.
    for call in calls {
        let _ = call.join();
    }
    Ok(())
}
