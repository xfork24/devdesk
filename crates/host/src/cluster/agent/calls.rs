//! The model calls of a turn, as its gateway reports them, and what becomes of a turn that ended
//! without a delivery. The rules are in `kernel::turn`.
use super::*;
use kernel::turn::{self, Proof};

/// A refusal the caller can act on needs more than its code.
pub(super) fn explained(error: devdesk_domain::Error) -> String {
    format!("{}: {}", error.code, error.message)
}

/// What an agent wants to have kept between two turns.
pub(super) fn context<'a>(p: &'a Value, round: &Value, message: &str) -> Outcome<&'a Value> {
    let context = &p["context"];
    let grant = text(p, "grant")?;
    let written = context.to_string();
    checked(
        context.as_object().is_some_and(|v| !v.is_empty())
            && written.len() <= 16384
            && message.len() <= 4096
            && kernel::decision::safe_fact(context)
            && !message.contains(grant)
            && !written.contains(grant)
            && p["round_id"] == round["id"],
        "invalid_context",
    )?;
    Ok(context)
}

/// Before a call leaves the gateway. Only an answer to this allows it to send.
fn send(c: &Cluster, t: &mut Tx, r: &mut Value, p: &Value) -> Outcome<Value> {
    let call = text(p, "call")?;
    if turn::send(&mut r["round"], call, t.now).map_err(explained)? {
        agent_provider::cover(c, t, r)?;
        c.save(t, r, "agent.model_call", None)?;
    }
    Ok(json!({"call":call,"permitted":true}))
}

/// After a call. What the model said is kept in the same transaction that says it was paid for.
fn settle(c: &Cluster, t: &mut Tx, r: &mut Value, p: &Value) -> Outcome<Value> {
    let call = text(p, "call")?;
    if !p["code"].is_null() {
        text(p, "code")?;
    }
    let new = turn::settle(&mut r["round"], call, p, t.now).map_err(explained)?;
    let mut ack = json!({"call":call,"outcome":p["outcome"]});
    if !p["context"].is_null() {
        let kept = context(p, &r["round"], "")?.clone();
        ack["checkpoint"] = turn::keep(&mut r["round"], &kept);
    }
    if new {
        show(r);
        c.save(t, r, "agent.model_answered", None)?;
    }
    Ok(ack)
}

/// Why the round waits. The requester learns what kind of obstacle it is, an administrator reads
/// the rest in `service.health` and `service.diagnostics`.
pub(super) fn set_back(r: &mut Value, p: &Value, now: u64) -> Outcome<()> {
    let code = text(p, "code")?;
    let message = p["message"].as_str().unwrap_or_default();
    checked(message.len() <= 512, "invalid_message")?;
    let after = p["retry_after_ms"].as_u64().unwrap_or(0);
    turn::set_back(&mut r["round"], code, message, after, now).map_err(explained)?;
    show(r);
    Ok(())
}

/// What the requester sees of an obstacle, or nothing once it is gone.
fn show(r: &mut Value) {
    let found = turn::obstacle(r);
    if found.is_object() {
        r["last_step_error"] = found;
    } else if let Some(row) = r.as_object_mut() {
        row.remove("last_step_error");
    }
}

/// Gives back a turn that has cost nothing. It does not count, and its reservation is returned.
fn release(c: &Cluster, t: &mut Tx, r: &mut Value, p: &Value) -> Outcome<Value> {
    checked(p["turn"] == r["round"]["turn"], "stale")?;
    checked(turn::unspent(&r["round"]), "needs_reconciliation")?;
    set_back(r, p, t.now)?;
    agent_provider::account(t, r, text(p, "code")?)?;
    revoke(&mut r["round"], t.now);
    turn::pass_on(&mut r["round"], Proof::Unspent);
    turn::exempt(&mut r["round"]);
    c.save(t, r, "agent.released", None)?;
    Ok(json!({"turn":r["round"]["turn"],"retry_at":r["round"]["setback"]["retry_at"]}))
}

/// Takes up a turn whose executor is gone, if the round proves that nothing is paid twice.
pub(super) fn resume(c: &Cluster, t: &mut Tx, r: &mut Value) -> Outcome<()> {
    let round = &r["round"];
    if round["grant"].is_null() || round["until"].as_u64().is_some_and(|u| u > t.now) {
        return Ok(());
    }
    let proof = turn::lost(round).map_err(explained)?;
    let waited = turn::asked(round);
    let ended = round["turn"].clone();
    agent_provider::account(t, r, proof.name())?;
    revoke(&mut r["round"], t.now);
    turn::pass_on(&mut r["round"], proof);
    if waited {
        turn::exempt(&mut r["round"]);
    }
    r["round"]["resolution"] =
        json!({"by":"platform","proof":proof.name(),"turn":ended,"at":t.now});
    c.save(t, r, "agent.resumed", None)
}

pub(super) fn handle(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    method: &str,
    p: &Value,
) -> Outcome<Value> {
    checked(p["round_id"] == r["round"]["id"], "stale")?;
    match method {
        "service.agent.send" => send(c, t, r, p),
        "service.agent.settle" => settle(c, t, r, p),
        _ => release(c, t, r, p),
    }
}
