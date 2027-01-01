//! How a request stands still, stops or ends. There is one entry for each kind of happening: it
//! reads the stored request and the facts a host brings, writes the state, and says what the host
//! has to save, release and schedule. Neither host writes `blocked`, `cancelling`, `cancelled` or
//! `failed` itself.
use super::*;
use children::private;
use decision::{Action, Status, Verdict, verdict};
use devdesk_domain::Error;
use failure::{Class, coded};

/// Who stops a request when no person did.
pub const HOST: &str = "host";
pub const BINDING_STALE: &str = "service_binding_stale";
const STOPPING: &str = "stopping";
/// Which of these rules a stored verdict came from.
pub(super) const LEASE_LOST: &str = "lease_lost";
pub(super) const WITHDRAWN: &str = "withdrawn";
pub(super) const GIVEN_UP: &str = "given_up";

/// What a request still has open outside itself. Only the host can look there.
#[derive(Debug, Default, Clone, Copy)]
pub struct Open {
    /// Another service still works for it, or still runs what it started.
    pub delegate: bool,
    /// Business operations that nobody has settled.
    pub ledger: bool,
    /// An external OCR request was sent and its cost has not been proved.
    pub recognition: bool,
}

fn terminal(r: &Value) -> bool {
    matches!(
        r["status"].as_str(),
        Some("completed" | "failed" | "cancelled")
    )
}

fn enter(r: &mut Value, status: Status) {
    r["status"] = json!(status);
}

/// Writes the state a verdict names. The reason a request stands still is what it waits for.
pub(super) fn apply(r: &mut Value, v: &Verdict) {
    let Some(status) = v.status else { return };
    match status {
        Status::Blocked => {
            enter(r, status);
            r["pending"] = json!(v.reason);
        }
        Status::Cancelling => {
            stop(r, HOST);
            close_as(r, Status::Failed);
            if r["has_transactions"] == true {
                r["tx_abort"] = json!(true);
            }
        }
        Status::Cancelled | Status::Failed => {
            enter(r, status);
            r["pending"] = Value::Null;
        }
    }
}

/// `None` when it has ended, is already stopping, or has reached the commit point of its
/// completion. Otherwise the question it was waiting for.
fn stop(r: &mut Value, actor: &str) -> Option<Value> {
    if terminal(r) || r["status"] == "cancelling" || completion::committing(r) {
        return None;
    }
    let question = clear_wait(r);
    if r["join"].is_object() {
        r["join"] = Value::Null;
    }
    enter(r, Status::Cancelling);
    r["pending"] = json!(STOPPING);
    r["cancelled_by"] = json!(actor);
    Some(question)
}

/// The end a stopping request comes to. One with business operations ends as its ledger says.
fn close_as(r: &mut Value, end: Status) {
    if r["has_transactions"] != true {
        r["close_as"] = json!(end);
    }
}

fn end(r: &mut Value, status: Status, event: &str, reason: &str) -> Verdict {
    let v = verdict(Action::Close, event, reason).to(status);
    apply(r, &v);
    v
}

fn event(status: Status) -> &'static str {
    match status {
        Status::Failed => "request.failed",
        Status::Cancelled => "request.cancelled",
        Status::Cancelling => "request.cancelling",
        Status::Blocked => "request.blocked",
    }
}

fn wanted(r: &Value) -> Option<Status> {
    match r["close_as"].as_str() {
        Some("failed") => Some(Status::Failed),
        Some("cancelled") => Some(Status::Cancelled),
        _ => None,
    }
}

/// Cancel only the target tree. Old waiters lose their current question and
/// timer immediately. Undecided writes and active rounds deliberately survive.
/// It ends as cancelled, also when it stood still because of an error: that stays in `error`.
pub fn cancel(r: &mut Value, actor: &str) -> Result<Option<Value>> {
    require(!actor.is_empty(), "缺少取消人")?;
    let stopped = stop(r, actor);
    if stopped.is_some() {
        close_as(r, Status::Cancelled);
    }
    Ok(stopped)
}

/// Private children live inside their parent and have nothing outside: they end with it.
pub fn stop_private(r: &mut Value) {
    let running = |(slot, child): (usize, &Value)| (!terminal(child)).then_some(slot);
    let open: Vec<_> = private::slots(r).filter_map(running).collect();
    for slot in open {
        if let Some(child) = private::at_mut(r, slot) {
            withdraw(child);
        }
        r["relay"] = Value::Null;
    }
    if r["join"].is_object() {
        r["join"] = Value::Null;
    }
}

/// Ends one private child, for example because its parent no longer needs it.
pub fn withdraw(child: &mut Value) {
    if !terminal(child) {
        stop_private(child);
        enter(child, Status::Cancelled);
        child["interaction"] = Value::Null;
    }
}

/// Called before a request is saved. One that wants to end but still owns something outside
/// stops first.
pub fn hold(r: &mut Value, open: &Open) -> Option<Verdict> {
    if open.recognition && r["status"] == "cancelling" {
        r["pending"] = json!("ocr_needs_reconciliation");
        return None;
    }
    let end = match r["status"].as_str()? {
        "failed" => Some(Status::Failed),
        "cancelled" => Some(Status::Cancelled),
        "completed" => None,
        _ => return None,
    };
    if open.ledger {
        if end == Some(Status::Failed) {
            r["tx_abort"] = json!(true);
        }
        r["tx_lease"] = Value::Null;
        r["result"] = Value::Null;
    } else if open.recognition || open.delegate || (r["undo"].is_object() && end.is_some()) {
        r["close_as"] = json!(end.unwrap_or(Status::Cancelled));
    } else {
        return None;
    }
    enter(r, Status::Cancelling);
    r["pending"] = if open.recognition {
        r["result"] = Value::Null;
        json!("ocr_needs_reconciliation")
    } else {
        json!(STOPPING)
    };
    Some(verdict(Action::Compensate, event(Status::Cancelling), "").to(Status::Cancelling))
}

/// Ends a stopping request once nothing is open. What an agent wrote is taken back first, by a
/// person, see [`undone`].
pub fn settled(r: &mut Value, open: &Open) -> Option<Verdict> {
    if r["status"] != "cancelling"
        || open.delegate
        || open.recognition
        || open.ledger
        || (r["undo"].is_object() && r["has_transactions"] != true)
    {
        return None;
    }
    let status = wanted(r).unwrap_or(if r["tx_abort"] == true || r["error"].is_object() {
        Status::Failed
    } else {
        Status::Cancelled
    });
    #[cfg(feature = "planted-rules")]
    let status = planted::other_state(status);
    Some(end(r, status, event(status), ""))
}

/// What an agent wrote has been taken back.
pub fn undone(r: &mut Value) -> Verdict {
    r["undo"] = Value::Null;
    let status = wanted(r).unwrap_or(Status::Cancelled);
    end(r, status, event(status), "")
}

/// The request was still running when its lease was over. `None`: the next node takes it.
pub fn lease_lost(r: &mut Value, limit: u64, now: u64) -> Option<Verdict> {
    let one_more = |n: &Value| n.as_u64().unwrap_or(0).saturating_add(1);
    let losses = one_more(&r["lease_losses"]);
    r["lease_losses"] = json!(losses);
    r["lease_losses_total"] = json!(one_more(&r["lease_losses_total"]));
    (losses > limit).then(|| {
        let error = err(
            "lease_losses_exhausted",
            "执行节点多次在执行中失联，已停止自动接管",
        );
        let v = verdict(Action::Stop, "request.blocked", &error.code).to(Status::Blocked);
        note(r, &error, &v, now, LEASE_LOST);
        r["decision"]["limit"] = json!(limit);
        apply(r, &v);
        v
    })
}

/// This node does not have the package, another one may. The request steps back with its reason,
/// so that the requests behind it go on.
pub fn elsewhere(r: &mut Value, now: u64) -> Verdict {
    let error = coded("missing_package");
    let prior = r["deferrals"].as_u64().unwrap_or(0);
    let mut reason = failure::describe(&error, &r["step"], false);
    reason["retryable"] = json!(true);
    r["last_step_error"] = reason;
    r["deferrals"] = json!(prior.saturating_add(1));
    let pause = failure::pause(Class::Unavailable, prior);
    verdict(Action::Defer, "effect.deferred", &error.code).after(now.saturating_add(pause))
}

/// Waiting for a new authorization is not a failing step: it never counts towards stopping the
/// work the request started.
pub fn awaits_binding(r: &mut Value, now: u64) -> Verdict {
    let until = now.saturating_add(30_000);
    r["pending"] = json!("binding_stale");
    r["wake_at"] = json!(until);
    verdict(Action::Defer, "effect.deferred", BINDING_STALE).after(until)
}

/// The step went through and its business operation waits for somebody who may decide about it.
pub fn awaits_authority(r: &mut Value, what: &str) {
    let v = verdict(Action::Stop, "transaction.required", what).to(Status::Blocked);
    apply(r, &v);
}

/// One posting receipt was given for two operations. An ended request only carries the note.
pub fn disputed(r: &mut Value, entry: &str) -> Verdict {
    r["posting_conflict"] = json!(entry);
    let mut v = verdict(Action::Stop, "transaction.disputed", "posting_disputed");
    if !terminal(r) {
        v = v.to(Status::Blocked);
        apply(r, &v);
    }
    v
}

/// The request lost its permission while another service works for it. That work stops first.
pub fn withdrawn(r: &mut Value, reason: &str, now: u64) -> Verdict {
    let error = coded(reason);
    let v = verdict(Action::Compensate, "delegation.withdrawn", reason).to(Status::Cancelling);
    note(r, &error, &v, now, WITHDRAWN);
    stop(r, HOST);
    close_as(r, Status::Cancelled);
    v
}

/// How the service that worked for this request ended.
pub struct Delegate<'a> {
    /// The request had asked it to stop.
    pub stopped: bool,
    pub service: &'a Value,
    pub status: &'a Value,
    pub cause: &'a Value,
}

/// `None`: there is a result, and the request goes on with it. The anchor of a workflow ticket
/// has its own events, and its reason stays with the ticket.
pub fn delegate_ended(r: &mut Value, done: &Delegate<'_>, now: u64) -> Option<Verdict> {
    let anchor = r["controller_ticket"].is_string();
    if done.stopped {
        let status = wanted(r).unwrap_or(Status::Cancelled);
        let name = if anchor {
            "controller.cancelled"
        } else {
            event(status)
        };
        return Some(end(r, status, name, ""));
    }
    if done.status == "completed" {
        return None;
    }
    let error = err("delegate_not_completed", "委托的服务没有完成本请求");
    if anchor {
        return Some(end(r, Status::Failed, "controller.failed", &error.code));
    }
    let v = given_up(r, &error, "request.failed", now);
    r["error"]["service"] = done.service.clone();
    r["error"]["status"] = done.status.clone();
    r["error"]["cause"] = done.cause.clone();
    Some(v)
}

/// Somebody decided that the request does not go on, whatever the class of the error.
pub fn given_up(r: &mut Value, error: &Error, event: &str, now: u64) -> Verdict {
    let v = verdict(Action::Close, event, &error.code).to(Status::Failed);
    note(r, error, &v, now, GIVEN_UP);
    apply(r, &v);
    v
}

fn note(r: &mut Value, error: &Error, v: &Verdict, now: u64, entry: &str) {
    r["error"] = failure::describe(error, &r["step"], false);
    decision::remember(r, v, now, entry);
}

/// The time of the request is over. The question it was waiting for, as [`cancel`].
pub fn expire(r: &mut Value) -> Option<Value> {
    if terminal(r) || r["status"] == "cancelling" || completion::committing(r) {
        return None;
    }
    r["error"] = json!({"code":"deadline_exceeded","message":"请求期限已到"});
    stop(r, HOST)
}

/// The order can no longer be carried out as planned: what was done is undone, and it failed.
pub fn abandoned(r: &mut Value, reason: &str) {
    r["tx_abort"] = json!(true);
    r["error"] = json!({"code":reason});
}

/// How a stopped order ends. Only one that left nothing behind counts as cancelled.
pub fn undone_as(r: &Value, left: &[Value]) -> &'static str {
    if r["tx_abort"] == true || !left.is_empty() {
        "failed"
    } else {
        "cancelled"
    }
}

/// The ledger has nothing open for this end. It names every amount that a person decided to
/// leave with its target.
pub fn finish(r: &mut Value, status: &str, left: Vec<Value>) -> Result<Verdict> {
    if !left.is_empty() {
        let cause = r["error"]["code"].take();
        r["error"] = json!({"code":"closed_with_residual","cause":cause,
            "message":"请求已结案，部分数量留在目标方，责任人与数量见 settlement"});
        r["settlement"] = json!({"outcome":"residual","items":left});
    }
    match status {
        "failed" => Ok(end(r, Status::Failed, "request.failed", "")),
        "cancelled" => Ok(end(r, Status::Cancelled, "request.cancelled", "")),
        "completed" => {
            r["status"] = json!("completed");
            r["pending"] = Value::Null;
            Ok(verdict(Action::Close, "request.completed", ""))
        }
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests;
