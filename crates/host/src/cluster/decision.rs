//! What is checked about a command before the ledger is asked. A command goes through it, and so
//! does the offer of one on the desk, so that nobody is offered what would be refused.
use super::*;

/// Without its package, or in recovery, a deployment takes only commands that send nothing new.
pub(super) fn commanded(
    c: &Cluster,
    r: &Value,
    actor: &Value,
    body: &Value,
    now: u64,
) -> Outcome<()> {
    let closed = c.cfg["recovery_only"] == true
        || (c.cfg["transaction_only"] != true && admission::recheck(c, r, now).is_err());
    if closed {
        admission::recovery_command(r, actor, body)?;
    }
    Ok(())
}

/// Once a request is being undone, its ledger says what the dispute still allows.
pub(super) fn undisputed(r: &Value) -> Outcome<()> {
    checked(
        r["posting_conflict"].is_null() || r["status"] == "cancelling",
        "posting_disputed",
    )
}

/// Whoever asked for the business does not decide about it, and no approval outlives the right
/// of its approver.
pub(super) fn decidable(r: &Value, actor: &Value, cmd: &Value) -> Outcome<()> {
    checked(actor["principal"] != r["owner"], "denied")?;
    if cmd["kind"] == "approve"
        && let Some(expiry) = actor["expires_at"].as_u64()
    {
        let within = cmd["until"].as_u64().is_some_and(|v| v <= expiry);
        checked(within, "approval_expires")?;
    }
    Ok(())
}

/// What the ledger does not know about an approver's or an administrator's command. The desk
/// asks the same before it offers one.
pub(super) fn acceptable(
    c: &Cluster,
    r: &Value,
    ledger: &Value,
    actor: &Value,
    body: &Value,
    now: u64,
) -> Outcome<()> {
    commanded(c, r, actor, body, now)?;
    undisputed(r)?;
    binding::guard(c, r, body, &actor["role"], ledger, now)?;
    let cmd = &body["command"];
    if matches!(cmd["kind"].as_str(), Some("approve" | "reject")) {
        decidable(r, actor, cmd)?;
    }
    Ok(())
}
