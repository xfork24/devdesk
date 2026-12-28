//! A local tool adjustment can be reversed without contacting a provider.
//! What a request has added is taken back as one group, whatever others have written to the same
//! resources since: the inverse is a difference, not an old balance. The compensator sees and
//! signs the balances it starts from, and nothing is written if one of them has moved.
use super::*;
use kernel::tool::calls;

pub(super) fn defer(r: &mut Value) -> bool {
    if r["undo"].is_object() && matches!(r["status"].as_str(), Some("cancelled" | "failed")) {
        r["close_as"] = r["status"].clone();
        r["status"] = json!("cancelling");
        return true;
    }
    false
}
pub(super) fn resolve(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    a: &Value,
    method: &str,
    p: &Value,
) -> Outcome<Value> {
    let actor = text(a, "principal")?;
    checked(
        a["role"] == "compensator"
            && actor != r["owner"]
            && actor != r["round"]["binding"]["principal"],
        "denied",
    )?;
    let key = hash(&(&r["id"], actor, text(p, "command_id")?));
    let prior = t.get("rollback", &key)?;
    if !prior.is_null() {
        checked(
            prior["signature"] == hash(&(method, p)),
            "idempotency_conflict",
        )?;
        return Ok(prior["result"].clone());
    }
    checked(
        r["status"] == "cancelling"
            && r["undo"].is_object()
            && matches!(r["close_as"].as_str(), Some("failed" | "cancelled")),
        "stale",
    )?;
    let mut shared = t.get("meta", "transactions")?;
    let changes = calls::inverse(
        &r["undo"],
        devdesk_core::service_transactions::stock(&shared),
    )
    .map_err(|e| e.code)?;
    let subject = json!({"request_id":r["id"],"changes":changes,"revision":r["revision"],"close_as":r["close_as"]});
    let digest = hash(&subject);
    if method == "service.agent.review_rollback" {
        return Ok(json!({"subject":subject,"digest":digest}));
    }
    checked(p["digest"] == digest, "approval_mismatch")?;
    let auth = devdesk_core::service_transactions::Authority {
        request_id: text(r, "id")?,
        principal: actor,
        lease: "",
        now_ms: t.now,
        permission: devdesk_core::service_transactions::Permission::Admin,
    };
    // Writes that cancel each other out leave nothing to give back.
    let result = if changes == json!([]) {
        json!({"changes":{}})
    } else {
        let inverse = json!({"kind":"atomic","changes":calls::group(&changes)});
        let done = devdesk_core::service_transactions::apply(&mut shared, &auth, &digest, &inverse)
            .map_err(|e| e.code)?;
        t.put("meta", "transactions", &shared, None)?;
        done
    };
    r["rollback"] = json!({"digest":digest,"principal":actor,"result":result});
    r["undo"] = Value::Null;
    r["status"] = r["close_as"].clone();
    let event = if r["status"] == "failed" {
        "request.failed"
    } else {
        "request.cancelled"
    };
    c.save(t, r, event, None)?;
    let about = json!({"request_id":r["id"],"detail":{"digest":digest}});
    audit::note(t, audit::Kind::Decision, "rollback", a, about)?;
    t.put(
        "rollback",
        &key,
        &json!({"signature":hash(&(method,p)),"result":r["rollback"]}),
        None,
    )?;
    Ok(r["rollback"].clone())
}
