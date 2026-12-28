//! Another attempt at a business that ended without a trace. The contract says how many there may
//! be, a person allows each of them, and every operation in it needs its own approval again.
use super::*;

const GRANT: &str = "business_attempt";

/// The attempt that may be made now, with the decision behind it. The first one needs none.
pub(super) fn granted(t: &mut Tx, business: &str, limit: u32) -> Outcome<Value> {
    if limit <= 1 {
        return Ok(Value::Null);
    }
    let grant = t.get(GRANT, business)?;
    checked(
        grant["attempt"].as_u64().unwrap_or(1) <= u64::from(limit),
        "attempts_exhausted",
    )?;
    Ok(grant)
}

/// A decision about one operation of the business, and the record that keeps it.
type Grants = Vec<(Value, String, Value)>;

/// Allows one more attempt for the business that operation `key` of an ended request belongs to,
/// with everything that request planned for it.
pub(in crate::cluster) fn allow(
    c: &Cluster,
    t: &mut Tx,
    r: &Value,
    actor: &str,
    reason: &str,
    key: &str,
) -> Outcome<Value> {
    let ledger = t.get("meta", "transactions")?;
    let mut allowed = vec![];
    for (name, business, grant) in grants(c, t, r, &ledger, actor, reason, key)? {
        t.put(GRANT, &business, &grant, None)?;
        allowed.push(json!({"operation":name,"attempt":grant["attempt"]}));
    }
    Ok(json!({"request_id":r["id"],"subject":r["saga_ops"][key]["subject"],"allowed":allowed}))
}

/// What `allow` would record. Nothing is stored here.
pub(in crate::cluster) fn grants(
    c: &Cluster,
    t: &mut Tx,
    r: &Value,
    ledger: &Value,
    actor: &str,
    reason: &str,
    key: &str,
) -> Outcome<Grants> {
    checked(
        matches!(r["status"].as_str(), Some("failed" | "cancelled")),
        "not_ended",
    )?;
    checked(c.cfg["recovery_only"] != true, "recovery_only")?;
    checked(!reason.trim().is_empty(), "invalid_reason")?;
    let id = text(r, "id")?;
    let subject = text(&r["saga_ops"][key], "subject").map_err(|_| "not_found")?;
    let mut allowed = vec![];
    for (key, meta) in r["saga_ops"].as_object().ok_or("not_found")? {
        if meta["subject"] != subject || !meta["reverse"].is_null() {
            continue;
        }
        checked(
            tx::saga::traceless(ledger, id, key).map_err(|e| e.code)?,
            "trace_left",
        )?;
        let rule = binding::declaration(&r["contract"], text(meta, "name")?).map_err(|e| e.code)?;
        let limit = rule.saga.map_or(1, |saga| saga.business_attempts);
        let made = meta["business"]["attempt"].as_u64().unwrap_or(1);
        checked(made < u64::from(limit), "attempts_exhausted")?;
        let business = text(&meta["business"], "key")?;
        // The decision is about the latest attempt. Somebody may have allowed the next one.
        let current = t.get(GRANT, business)?["attempt"].as_u64().unwrap_or(1);
        checked(current == made, "attempt_superseded")?;
        let grant =
            json!({"attempt":made + 1,"by":actor,"reason":reason.trim(),"after":id,"at":t.now});
        allowed.push((meta["name"].clone(), business.to_owned(), grant));
    }
    Ok(allowed)
}
