//! A worker never opens a project's SQLite store or runs dataset recovery.
use super::*;
use lease::{Lease, unanswered};
use std::{sync::mpsc, thread, time::Instant};

/// Takes the next request for this node. A claim whose answer was lost may have landed: until its
/// lease is over, this worker first looks for it.
pub(super) fn claim(c: &Cluster, seat: &dispatch::Seat) -> Outcome<Option<Value>> {
    if c.unsure()
        && let Some(mine) = unseen(c, seat)?
    {
        return Ok(Some(mine));
    }
    let mut claimed = c.db.limited(|t| next(c, t, seat));
    if let Ok((found, true)) = &claimed {
        let found = found.is_some();
        if let Err(code) = c.db.shared(|t| t.repair_ready()) {
            journal::failed(Warn, "wakes.not_repaired", &code, json!({}));
        } else if !found {
            claimed = c.db.limited(|t| next(c, t, seat));
        }
    }
    if claimed.as_ref().is_err_and(|code| unanswered(code)) {
        c.doubt();
    }
    claimed.map(|(found, _)| found)
}

/// A request the store gave to this worker, which does not run it.
fn unseen(c: &Cluster, seat: &dispatch::Seat) -> Outcome<Option<Value>> {
    let running = c.running();
    c.db.shared(|t| {
        let Some(mine) = t.held_by(&c.node, &running)? else {
            return Ok(None);
        };
        checked(seat.take(), "no_place")?;
        let lease = Lease::new(c, &mine, Instant::now())?;
        if lease.renew(t, c.ttl).is_err() {
            return Ok(None);
        }
        t.get("request", &lease.id).map(Some)
    })
}

fn next(c: &Cluster, t: &mut Tx, seat: &dispatch::Seat) -> Outcome<(Option<Value>, bool)> {
    let limits = scheduling::policy(t)?;
    if !t.has_slot(limits.concurrency)? {
        return Ok((None, false));
    }
    // Promotion, draining and removal have the scope for themselves, so this standing is in force.
    let mut standing = if c.cfg["managed_release"] == true {
        Some(release::Standing::read(t, c)?)
    } else {
        None
    };
    let releases = standing.as_ref().map(|s| s.prepared(&c.node));
    let (found, missing) = coordination::take(c, t, releases.as_deref())?;
    let Some(mut r) = found else {
        return Ok((None, missing));
    };
    if c.bundle(text(&r, "digest")?).is_none() {
        without_package(c, t, &mut r)?;
        return Ok((None, missing));
    }
    if let Some(standing) = &mut standing
        && !standing.allows(t, &c.node, &r["release_id"])?
    {
        return Ok((None, missing));
    }
    if park_disputed(c, t, &mut r)? || !again(c, t, &mut r)? {
        return Ok((None, missing));
    }
    if !coordination::admits(c, t)? {
        return Ok((None, missing));
    }
    // What this transaction already said about the node does not hold then.
    checked(seat.take(), "no_place")?;
    begin(c, t, &mut r)?;
    Ok((Some(r), missing))
}

/// A request that is still marked as running lost its worker. Too many losses stop it.
fn again(c: &Cluster, t: &mut Tx, r: &mut Value) -> Outcome<bool> {
    if r["status"] != "running" {
        return Ok(true);
    }
    let one_more = |n: &Value| n.as_u64().unwrap_or(0).saturating_add(1);
    let attempts = one_more(&r["lease_losses"]);
    r["lease_losses"] = json!(attempts);
    r["lease_losses_total"] = json!(one_more(&r["lease_losses_total"]));
    let limit = coordination::allowance(&t.policy.rules, r)["retry_limit"].as_u64();
    if attempts <= limit.ok_or("invalid_scheduler_policy")? {
        return Ok(true);
    }
    r["status"] = json!("blocked");
    r["error"] = json!({"code":"lease_losses_exhausted"});
    c.save(t, r, "request.blocked", None)?;
    Ok(false)
}

fn begin(c: &Cluster, t: &mut Tx, r: &mut Value) -> Outcome<()> {
    if let Some(previous) = r["node"].as_str() {
        r["resumed_local"] = json!(previous == c.node);
        r["resume_queue_ms"] = json!(
            t.now
                .saturating_sub(r["scheduled_for"].as_u64().unwrap_or(t.now))
        );
    }
    r["node"] = json!(c.node);
    if c.cfg["managed_release"] == true {
        r["node_build"] = json!(release::distribution::build()?);
    }
    r["epoch"] = json!(
        r["epoch"]
            .as_u64()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or("epoch_exhausted")?
    );
    r["until"] = json!(t.now + c.ttl);
    r["status"] = json!("running");
    c.save(t, r, "request.started", Some(t.now + c.ttl))
}
/// Another Runtime may hold the package. The request steps back with its reason, so that the
/// requests behind it go on.
fn without_package(c: &Cluster, t: &mut Tx, r: &mut Value) -> Outcome<()> {
    let prior = r["deferrals"].as_u64().unwrap_or(0);
    let mut reason = kernel::failure::describe(&coded("missing_package"), &r["step"], false);
    reason["retryable"] = json!(true);
    r["last_step_error"] = reason;
    r["deferrals"] = json!(prior.saturating_add(1));
    r["status"] = json!("queued");
    let due = t.now + (1_000 << prior.min(6)).min(60_000);
    c.save(t, r, "effect.deferred", Some(due))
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
/// The step is not allowed to start, or to be recorded, under the current deployment.
fn admitted(c: &Cluster, r: &Value, at: u64) -> devdesk_domain::Result<()> {
    kernel::decision::restore(r)
        .map_err(|e| e.code)
        .and_then(|()| admission::recheck(c, r, at))
        .map_err(|reason| {
            let error = coded(&reason);
            if kernel::failure::class(&error).retried() {
                return error;
            }
            coded("execution_denied").with_context("admission", json!({"reason":reason}))
        })
}

/// Ends the step in the transaction that holds the row, with what its error means.
fn refuse(c: &Cluster, t: &mut Tx, r: &mut Value, error: &devdesk_domain::Error) -> Outcome<()> {
    use kernel::decision::Action;
    let verdict = kernel::decision::record_failure(r, error, t.now, false);
    if verdict.event == "storage.retry" {
        return Err(error.code.clone());
    }
    let (status, event) = match verdict.action {
        Action::Defer => ("queued", "effect.deferred"),
        _ if verdict.event == "request.blocked" => ("blocked", "request.blocked"),
        _ => {
            nested::cancel(r);
            ("failed", "request.failed")
        }
    };
    r["status"] = json!(status);
    c.save(t, r, event, verdict.wake_at)
}

/// What a step asks for, and the receipt and object that already exist for it.
struct Step {
    next: Value,
    receipt: Value,
    stage: Option<object_generation::Stage>,
}

fn asked(c: &Cluster, bundle: &ServiceBundle, r: &Value) -> devdesk_domain::Result<Value> {
    if nested::active(r) {
        return nested::dispatch(c, bundle, r);
    }
    let next = if r["intent"].is_object() {
        r["intent"].clone()
    } else {
        bundle.advance(r)?
    };
    let effect = &next["effect"];
    if r["delegated"].is_string()
        && !matches!(
            effect["kind"].as_str(),
            Some("wait" | "continue" | "complete" | "fail")
        )
    {
        return Err(coded("delegate_effect_denied"));
    }
    kernel::prepare(r, effect)?;
    if effect["kind"] == "wait"
        && let Some(sources) = effect.get("sources")
    {
        scheduling::validate_sources(sources).map_err(coded)?;
    }
    Ok(next)
}

/// Freezes the exact intent before external work. Only the authenticated material adapter can
/// issue a receipt. Never trust a handler field.
fn perform(
    c: &Cluster,
    lease: &Lease,
    bundle: &ServiceBundle,
    r: &mut Value,
) -> devdesk_domain::Result<Step> {
    let next = asked(c, bundle, r)?;
    let mut step = Step {
        next,
        receipt: Value::Null,
        stage: None,
    };
    let e = &step.next["effect"];
    if nested::active(r) || !matches!(e["kind"].as_str(), Some("material" | "file")) {
        return Ok(step);
    }
    if r["intent"].is_null() {
        *r =
            c.db.shared(|t| {
                let mut active = current(t, r)?;
                active["intent"] = step.next.clone();
                let due = active["until"].as_u64();
                c.save(t, &mut active, "effect.prepared", due)?;
                Ok(active)
            })
            .map_err(coded)?;
    }
    step.receipt = admission::run_external(c, lease, r, e, &mut step.stage, |stage| {
        if e["kind"] == "material" {
            material::perform(c, lease, r, e, stage)
        } else {
            effects::file(c, r, e, stage)
        }
    })
    .map_err(coded)?;
    Ok(step)
}

fn record(c: &Cluster, t: &mut Tx, r: &mut Value, step: &Step) -> devdesk_domain::Result<()> {
    let nested = nested::active(r);
    let (mut event, mut due) = effects::advance(c, t, r, &step.next, &step.receipt)?;
    if let Some(stage) = &step.stage {
        stage.pin(t).map_err(coded)?;
    }
    let effect = &step.next["effect"];
    if !nested
        && effect["kind"] == "wait"
        && let Some(sources) = effect.get("sources")
    {
        (event, due) = scheduling::barrier(t, r, sources).map_err(coded)?;
    }
    r["lease_losses"] = json!(0);
    kernel::failure::resolved(r);
    c.save(t, r, event, due).map_err(coded)
}

/// One step: ask the handler, do the external part, commit. The commit holds either the step or
/// what its error means. `Err` is only an answer the store did not give.
fn step(c: &Cluster, lease: &Lease, bundle: &ServiceBundle, r: &mut Value) -> Outcome<()> {
    let began = Instant::now();
    let mut failure = None;
    let made = admitted(c, r, admission::clock()).and_then(|()| perform(c, lease, bundle, r));
    if lease.stopped() {
        return Err("stale".into());
    }
    // The signal that ends this process may also have ended the handler.
    let interrupted = |error| {
        lease::leaving() && kernel::failure::class(error) == kernel::failure::Class::Interrupted
    };
    if let Err(error) = &made {
        node::suspect(error);
    }
    if let Err(error) = &made
        && (unanswered(&error.code) || interrupted(error))
    {
        return Err(error.code.clone());
    }
    *r = c.db.shared(|t| {
        let mut active = current(t, r)?;
        if park_disputed(c, t, &mut active)? {
            return Ok(active);
        }
        let done = match &made {
            Err(error) => Err(error.clone()),
            Ok(step) => match admitted(c, &active, t.now) {
                Err(error) => Err(error),
                Ok(()) => t.attempt(|t| record(c, t, &mut active, step))?,
            },
        };
        failure = done.err();
        if let Some(error) = &failure {
            active = r.clone();
            refuse(c, t, &mut active, error)?;
        }
        Ok(active)
    })?;
    tell(r, failure.as_ref(), began);
    Ok(())
}

/// Counts the step and names what it failed with. What a handler says stays in the record.
fn tell(r: &Value, failure: Option<&devdesk_domain::Error>, began: Instant) {
    let outcome = failure.map_or("done", |error| kernel::failure::class(error).name());
    let names = ("devdesk_steps_total", "devdesk_step_seconds");
    metrics::attempt(names, &[], outcome, began);
    let Some(error) = failure else { return };
    let level = if r["status"] == "queued" { Warn } else { Error };
    let fields = json!({"step":r["step"],"code":error.code,"class":outcome,"status":r["status"]});
    journal::write(level, "request.step_failed", fields);
}

/// Runs the request until it waits, ends, or this worker may not continue. A write without an
/// answer costs neither the request nor its lease: the row tells whether the step landed.
fn drive(c: &Cluster, lease: &Lease, mut r: Value) -> Outcome<()> {
    let bundle = c.bundle(text(&r, "digest")?).ok_or("missing_package")?;
    let mut pause = Duration::from_millis(100);
    loop {
        let result = step(c, lease, &bundle, &mut r);
        // A process that has to stop gives back what it holds after the step it was in.
        let stops = lease::leaving() || c.differs().is_some();
        if stops && (result.is_err() || r["status"] == "running") {
            return lease.release(c);
        }
        match result {
            Ok(()) => pause = Duration::from_millis(100),
            Err(code) if lease.held() && !lease.stopped() && code != "authority_closed" => {
                journal::failed(Warn, "request.reads_again", &code, json!({}));
                thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_secs(2));
                r = lease.reread(c)?;
            }
            Err(code) => return Err(code),
        }
        if r["status"] != "running" {
            return Ok(());
        }
    }
}

/// `asked`: when the claim was sent.
pub(super) fn execute(c: &Cluster, r: Value, asked: Instant) -> Outcome<()> {
    let lease = Lease::new(c, &r, asked)?;
    let (end, ended) = mpsc::channel::<()>();
    thread::scope(|threads| {
        let lease = &lease;
        threads.spawn(move || lease.keep(c, &ended));
        let result =
            devdesk_adapters::domain_packages::worker::stoppable(lease.stop.clone(), || {
                crate::material_processor::stoppable(lease.stop.clone(), || drive(c, lease, r))
            });
        drop(end);
        result
    })
}

#[test]
#[ignore = "uses the isolated database and object store of runtime_scheduler.py"]
fn local_scheduler_locks_and_gc() {
    let c = Cluster::open().unwrap();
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
    let same_name = Cluster::open().unwrap();
    assert_ne!(c.node, same_name.node);
    let first = claim(&c, &dispatch::Seat::free()).unwrap().unwrap();
    let key = text(&first, "id").unwrap();
    let lease = Lease::new(&c, &first, Instant::now()).unwrap();
    assert!(
        claim(&same_name, &dispatch::Seat::free())
            .unwrap()
            .is_none(),
        "concurrency limit failed"
    );
    // Acquire the authoritative row before the heartbeat starts. The old
    // heartbeat must re-check the DB clock after its lock wait completes.
    let (tx, rx) = mpsc::channel();
    thread::scope(|threads| {
        threads.spawn(|| {
            same_name
                .db
                .shared(|t| {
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
        assert_eq!(c.db.shared(|t| lease.renew(t, c.ttl)).unwrap_err(), "stale");
    });
    let takeover = claim(&same_name, &dispatch::Seat::free()).unwrap().unwrap();
    assert_ne!(takeover["epoch"], first["epoch"]);
    assert!(c.db.write(|t| current(t, &first)).is_err());
    assert!(c.db.write(|t| lease.renew(t, c.ttl)).is_err());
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
    assert!(claim(&c, &dispatch::Seat::free()).unwrap().is_none());
    assert_eq!(
        c.db.write(|t| t.get("request", key)).unwrap()["status"],
        "blocked"
    );
    object_generation::exercise_gc(&c);
}
