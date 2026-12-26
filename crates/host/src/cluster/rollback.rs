//! A local tool adjustment can be reversed without contacting a provider.
//! Only the exact inverse of independently approved committed adjustments
//! is eligible. Never compensate over somebody else's intervening revision.
use super::*;

pub(super) fn record(r: &mut Value, rule: &Value, receipt: &Value) -> Outcome<()> {
    let mut undo = r["undo"].as_object().cloned().unwrap_or_default();
    for item in rule["changes"].as_array().ok_or("invalid_tool")? {
        let resource = text(item, "resource")?;
        let revision = receipt["changes"][resource]["revision"]
            .as_u64()
            .ok_or("missing_revision")?;
        let previous = undo.get(resource);
        checked(
            previous.is_none_or(|prev| prev["expected"] == item["expected"]),
            "intervening_write",
        )?;
        let inverse = previous
            .and_then(|prev| prev["delta"].as_i64())
            .unwrap_or(0)
            .checked_sub(item["delta"].as_i64().ok_or("invalid_delta")?)
            .ok_or("invalid_delta")?;
        undo.insert(
            resource.to_owned(),
            json!({"resource":resource,"delta":inverse,"expected":revision}),
        );
    }
    checked(undo.len() <= 256, "rollback_limit")?;
    r["undo"] = Value::Object(undo);
    Ok(())
}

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
    let changes = r["undo"]
        .as_object()
        .ok_or("missing_undo")?
        .values()
        .cloned()
        .collect::<Vec<_>>();
    let subject = json!({"request_id":r["id"],"changes":changes,"revision":r["revision"],"close_as":r["close_as"]});
    let digest = hash(&subject);
    if method == "service.agent.review_rollback" {
        return Ok(json!({"subject":subject,"digest":digest}));
    }
    checked(p["digest"] == digest, "approval_mismatch")?;
    let mut shared = t.get("meta", "transactions")?;
    let auth = devdesk_core::service_transactions::Authority {
        request_id: text(r, "id")?,
        principal: actor,
        lease: "",
        now_ms: t.now,
        permission: devdesk_core::service_transactions::Permission::Admin,
    };
    let inverse = json!({"kind":"atomic","changes":changes});
    let result = devdesk_core::service_transactions::apply(&mut shared, &auth, &digest, &inverse)
        .map_err(|e| e.code)?;
    t.put("meta", "transactions", &shared, None)?;
    r["rollback"] = json!({"digest":digest,"principal":actor,"result":result});
    r["undo"] = Value::Null;
    r["status"] = r["close_as"].clone();
    let event = if r["status"] == "failed" {
        "request.failed"
    } else {
        "request.cancelled"
    };
    c.save(t, r, event, None)?;
    t.put(
        "rollback",
        &key,
        &json!({"signature":hash(&(method,p)),"result":r["rollback"]}),
        None,
    )?;
    Ok(r["rollback"].clone())
}

#[cfg(test)]
#[test]
fn inverse_preserves_version_chain_and_cannot_clobber_a_foreign_change() {
    let mut r = json!({"status":"failed"});
    let add = |r: &mut Value, rev: i64, amount: i64| {
        record(
            r,
            &json!({"changes":[{"resource":"item","expected":rev,"delta":amount}]}),
            &json!({"changes":{"item":{"revision":rev+1}}}),
        )
    };
    add(&mut r, 1, 2).unwrap();
    add(&mut r, 2, -1).unwrap();
    assert!(add(&mut r, 4, 7).is_err());
    assert_eq!(r["undo"]["item"]["delta"], -1);
    assert_eq!(r["undo"]["item"]["expected"], 3);
    assert!(defer(&mut r));
    assert!(!terminal(&r));
}
