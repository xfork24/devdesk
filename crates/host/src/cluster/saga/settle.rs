//! The end of a stopped request: the decisions of an administrator about what could not be
//! undone, and the final status once nothing is open.
use super::*;

fn stopped(r: &Value) -> Outcome<()> {
    checked(active(r) && r["status"] == "cancelling", "not_blocked")
}

/// Plans another inverse of the same original entry. It waits for its own approval.
pub(in crate::cluster) fn replace_undo(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    p: &Value,
) -> Outcome<Value> {
    stopped(r)?;
    let key = text(p, "key")?;
    checked(r["saga_ops"][key].is_object(), "not_found")?;
    let units = match p.get("units") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.as_u64().ok_or("invalid_units")?),
    };
    let mut ledger = t.get("meta", "transactions")?;
    let row = tx::planned(&ledger, text(r, "id")?, key).map_err(|e| e.code)?;
    checked(row["remaining"].as_u64().unwrap_or(0) > 0, "no_residual")?;
    let planned = driver::inverse(c, t, r, &mut ledger, key, &row, units)?;
    t.put("meta", "transactions", &ledger, None)?;
    Ok(planned)
}

/// Leaves the named amounts outside. Every item states what the ledger holds, so nobody signs
/// for another amount than the one he saw.
pub(in crate::cluster) fn accept_residual(
    t: &mut Tx,
    r: &mut Value,
    actor: &str,
    reason: &str,
    p: &Value,
) -> Outcome<Value> {
    stopped(r)?;
    let id = text(r, "id")?.to_owned();
    let responsible = text(p, "responsible")?;
    let items = p["items"]
        .as_array()
        .filter(|items| !items.is_empty())
        .ok_or("invalid_items")?;
    let mut ledger = t.get("meta", "transactions")?;
    for item in items {
        let key = text(item, "key")?;
        let row = tx::planned(&ledger, &id, key).map_err(|e| e.code)?;
        let auth = tx::Authority {
            request_id: &id,
            principal: actor,
            permission: tx::Permission::Admin,
            lease: "",
            now_ms: t.now,
        };
        let command = json!({"kind":"waive","key":key,"revision":row["revision"],
            "units":item["units"],"responsible":responsible,"reason":reason});
        tx::apply(
            &mut ledger,
            &auth,
            &hash(&("waive", key, &row["revision"])),
            &command,
        )
        .map_err(|e| e.code)?;
    }
    t.put("meta", "transactions", &ledger, None)?;
    Ok(json!({"items":items,"responsible":responsible}))
}

pub(super) fn settle(t: &mut Tx, r: &mut Value, state: &mut Value) -> Outcome<()> {
    let request = text(r, "id")?.to_owned();
    for (key, hold) in r["saga_holds"].as_object().cloned().unwrap_or_default() {
        let cmd = if hold["state"] == "confirmed" {
            json!({"kind":"reverse_hold","key":key,"revision":hold["revision"]})
        } else {
            json!({"kind":"release","key":key})
        };
        let receipt = apply(
            state,
            &request,
            t.now,
            tx::Permission::Compensator,
            "settle",
            &hash(&("undo-hold", &key)),
            cmd,
        )?;
        r["saga_holds"][&key] = receipt;
    }
    let left = tx::residuals(state, &request).map_err(|e| e.code)?;
    let status = if r["tx_abort"] == true || !left.is_empty() {
        "failed"
    } else {
        "cancelled"
    };
    checked(
        tx::can_finish(state, &request, status).map_err(|e| e.code)?,
        "unsettled_children",
    )?;
    tx::seal_child(state, &request, status).map_err(|e| e.code)?;
    transactions::close_with_residual(r, left);
    r["status"] = json!(status);
    r["pending_transactions"] = Value::Null;
    r["result"] = Value::Null;
    Ok(())
}
