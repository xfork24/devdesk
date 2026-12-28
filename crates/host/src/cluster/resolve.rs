//! An administrator ends or resumes a request that does not go on by itself. The core says what
//! is allowed; the decision and its reason stay with the request.
use super::*;
use kernel::handling::{self, Move};
use kernel::transition;

/// What a person or the caller asks for. An open charge has to be cleared up first.
pub(super) fn cancel(c: &Cluster, t: &mut Tx, r: &mut Value, actor: &str) -> Outcome<()> {
    checked(!material::uncertain(t, r)?, "ocr_needs_reconciliation")?;
    stop(c, t, r, actor)
}

/// Stops a request and everything below it.
pub(super) fn stop(c: &Cluster, t: &mut Tx, r: &mut Value, actor: &str) -> Outcome<()> {
    if c.cfg["transaction_only"] == true || r["has_transactions"] == true {
        let mut shared = t.get("meta", "transactions")?;
        if transactions::cancel(&mut shared, r, actor)? {
            t.put("meta", "transactions", &shared, None)?;
            // Only the ledger knows when everything is settled.
            c.save(t, r, "request.cancelling", None)?;
        }
        return Ok(());
    }
    match transition::cancel(r, actor).map_err(|e| e.code)? {
        Some(_) => wind_down(c, t, r),
        None => Ok(()),
    }
}

/// Stops what a stopping request still does outside. It ends at once when nothing is open.
pub(super) fn wind_down(c: &Cluster, t: &mut Tx, r: &mut Value) -> Outcome<()> {
    let open = transition::Open {
        delegate: r["delegating"].is_string(),
        ledger: binding::unsettled(t, r, "failed")?,
    };
    if open.ledger {
        binding::stop(t, r)?;
    }
    c.save(t, r, "request.cancelling", None)?;
    match transition::settled(r, &open) {
        Some(end) => c.save(t, r, &end.event, None),
        None => Ok(()),
    }
}

/// The answer of `allow_attempt`. The ended request stays as it is: the decision is kept with
/// the business, and the next request shows it.
pub(super) fn attempt(
    c: &Cluster,
    t: &mut Tx,
    r: &Value,
    actor: &str,
    p: &Value,
) -> Outcome<Option<Value>> {
    if p["action"].as_str().and_then(Move::parse) != Some(Move::AllowAttempt) {
        return Ok(None);
    }
    checked(p["revision"] == r["revision"], "stale")?;
    checked(r["owner"] != actor, "denied")?;
    let reason = p["reason"].as_str().unwrap_or_default();
    let done = saga::allow(c, t, r, actor, reason, text(p, "key")?)?;
    decided(t, r, actor, p)?;
    Ok(Some(done))
}

fn decided(t: &mut Tx, r: &Value, actor: &str, p: &Value) -> Outcome<()> {
    let by = json!({"principal":actor,"role":"admin"});
    let about = json!({"request_id":r["id"],"reason":p["reason"],"detail":{"key":p["key"]}});
    audit::note(t, audit::Kind::Decision, text(p, "action")?, &by, about)
}

pub(super) fn apply(c: &Cluster, t: &mut Tx, r: &mut Value, actor: &str, p: &Value) -> Outcome<()> {
    checked(!r.is_null() && !terminal(r), "stale")?;
    checked(p["revision"] == r["revision"], "stale")?;
    let reason = p["reason"].as_str().unwrap_or_default();
    decided(t, r, actor, p)?;
    match p["action"].as_str().and_then(Move::parse) {
        Some(Move::Resume) => {
            handling::resume(r, actor, reason, t.now).map_err(|e| e.code)?;
            let due = (r["status"] == "queued").then_some(t.now);
            c.save(t, r, "request.resumed", due)
        }
        Some(Move::Cancel) => {
            handling::note(r, Move::Cancel, actor, reason, Value::Null, t.now)
                .map_err(|e| e.code)?;
            cancel(c, t, r, actor)
        }
        Some(step @ (Move::ReplaceUndo | Move::AcceptResidual)) => {
            // Whoever asked for the business does not decide what becomes of its money.
            checked(r["owner"] != actor, "denied")?;
            let detail = if step == Move::ReplaceUndo {
                saga::replace_undo(c, t, r, p)?
            } else {
                saga::accept_residual(t, r, actor, reason, p)?
            };
            handling::note(r, step, actor, reason, detail, t.now).map_err(|e| e.code)?;
            c.save(t, r, "saga.reviewed", None)
        }
        _ => Err("invalid_action".into()),
    }
}
