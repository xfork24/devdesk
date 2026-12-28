//! The messages of a service to its webhook, as an administrator sees them: which ones did not
//! arrive and why. One that nobody sends any more is sent again, or given up for good.
use super::*;

pub(super) const METHODS: [&str; 2] = ["service.deliveries", "service.deliveries.update"];
const COMMAND: &str = "delivery_command";

pub(super) fn handle(c: &Cluster, a: &Value, method: &str, p: &Value) -> Outcome<Value> {
    checked(a["role"] == "admin", "denied")?;
    if method == METHODS[0] {
        return c.viewed(a, |t| list(t, p));
    }
    checked(!c.cfg["webhook"].is_null(), "no_webhook")?;
    let url = text(&c.cfg["webhook"], "url")?;
    let key = hash(&(text(a, "principal")?, text(p, "command_id")?));
    let done = c.together(a, |t| {
        t.turn("webhook")?;
        let prior = t.get(COMMAND, &key)?;
        if !prior.is_null() {
            checked(prior["signature"] == hash(p), "idempotency_conflict")?;
            return Ok(prior["receipt"].clone());
        }
        let receipt = update(t, a, p, &hash(&url))?;
        let row = json!({"signature":hash(p),"receipt":receipt});
        t.put(COMMAND, &key, &row, None)?;
        Ok(receipt)
    })?;
    background::wake();
    Ok(done)
}

fn shown(job: &Value) -> Value {
    let event = &job["event"];
    let mut row = json!({"delivery_id":job["id"],"request_id":event["request_id"],
        "type":event["type"],"time_ms":event["time_ms"],
        "state":job["state"].as_str().unwrap_or("pending"),"attempts":job["attempt"]});
    for field in ["reason", "last_error", "node", "dead_at", "due", "resent"] {
        if !job[field].is_null() {
            row[field] = job[field].clone();
        }
    }
    row
}

fn list(t: &mut Tx, p: &Value) -> Outcome<Value> {
    let word = |name: &str| match &p[name] {
        Value::Null => Ok(None),
        _ => text(p, name).map(Some),
    };
    let page = desk::size(p)?;
    let after = word("cursor")?.unwrap_or_default();
    let found = t.deliveries(word("state")?, word("request_id")?, after, page as i64 + 1)?;
    let last = (found.len() > page).then(|| &found[page - 1]["id"]);
    let items: Vec<_> = found.iter().take(page).map(shown).collect();
    let (webhooks, _) = t.outgoing()?;
    Ok(json!({"items":items,"next_cursor":last,"waiting":webhooks,"at":t.now}))
}

/// `target`: where the deployment sends its events now. Whoever sends an old one again wants it
/// there. The identity stays, so that the receiver recognizes what it already has.
fn update(t: &mut Tx, a: &Value, p: &Value, target: &str) -> Outcome<Value> {
    let reason = text(p, "reason")?.trim();
    let action = text(p, "action")?;
    checked(matches!(action, "resend" | "discard"), "invalid_action")?;
    let ids = p["deliveries"].as_array().ok_or("invalid_deliveries")?;
    checked(!ids.is_empty() && ids.len() <= 100, "invalid_deliveries")?;
    for id in ids {
        let id = id.as_str().ok_or("invalid_deliveries")?;
        let mut job = t.get("webhook", id)?;
        // All of them or none. An answer that came late may have settled one meanwhile.
        checked(job["state"] == "dead", "not_dead")?;
        let was = job["reason"].clone();
        let due = if action == "resend" {
            job["state"] = json!("retry");
            job["attempt"] = json!(0);
            job["target"] = json!(target);
            job["resent"] = json!(job["resent"].as_u64().unwrap_or(0) + 1);
            job["reason"] = Value::Null;
            job["dead_at"] = Value::Null;
            Some(t.now)
        } else {
            job["state"] = json!("discarded");
            None
        };
        t.put("webhook", id, &job, due)?;
        let about = json!({"request_id":job["event"]["request_id"],"reason":reason,
            "detail":{"delivery":id,"type":job["event"]["type"],"was":was}});
        audit::note(t, audit::Kind::Delivery, action, a, about)?;
    }
    Ok(json!({"action":action,"deliveries":ids,"at":t.now}))
}
