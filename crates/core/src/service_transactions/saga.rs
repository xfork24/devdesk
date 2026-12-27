//! Pure next-action selection for delegated, signed business operations.
//! No actor may choose a different retry or bypass an outstanding observation.
use super::*;

pub fn resumable(state: &Value, id: &str, now: u64) -> Result<bool> {
    let ledger = Ledger::read(state)?;
    if ledger.stopped(id) || ledger.clear_to_act(id).is_err() || !ledger.acknowledged(id, true) {
        return Ok(false);
    }
    for (child, parent) in &ledger.parents {
        if parent == id && !super::can_finish(state, child, "completed")? {
            return Ok(false);
        }
    }
    for (key, op) in &ledger.operations {
        if op.owner != id {
            continue;
        }
        let row = ledger.planned(id, key)?;
        if row["stage"] != "applied"
            || row["result_ready"] != true
            || row["applied"] != row["spec"]["units"]
            || row["spec"]["reverse"].is_string()
        {
            return Ok(false);
        }
    }
    Ok(ledger
        .holds
        .iter()
        .filter(|(_, h)| h.owner == id)
        .all(|(key, h)| {
            ledger.confirmed(key)
                || h.valid(&Authority {
                    permission: Permission::Worker,
                    now_ms: now,
                    request_id: id,
                    principal: "resume",
                    lease: "check",
                })
        }))
}

/// A consumed dispatch may only leave while its original execution authority
/// is still current. This check never issues a permit or returns a payload.
pub fn egress_deadline(state: &Value, a: &Authority<'_>, key: &str, attempt: u64) -> Result<u64> {
    Ledger::read(state)?.egress_deadline(a, key, attempt)
}

pub fn decision(state: &Value, r: &Value, now: u64) -> Result<Value> {
    let ledger = Ledger::read(state)?;
    let id = r["id"]
        .as_str()
        .ok_or_else(|| err("invalid_params", "调用身份缺失"))?;
    let closing = ledger.stopped(id);
    let mut rows = Vec::new();
    for entry in r["saga_order"].as_array().into_iter().flatten() {
        let key = entry.as_str().ok_or_else(|| err("storage", "操作键无效"))?;
        let meta = &r["saga_ops"][key];
        let row = ledger.planned(id, key)?;
        rows.push((key, meta, row));
    }
    let action = |key: &str,
                  meta: &Value,
                  row: &Value,
                  op: &str,
                  reason: &str,
                  due: Option<u64>| {
        json!({"key":key,"digest":row["digest"],"revision":row["revision"],"op":op,
            "reason":reason,"owner":meta["owner"],"direction":if row["spec"]["reverse"].is_string(){"reverse"}else{"forward"},
            "active_units":row["applied"],"remaining":row["remaining"],"attempt":row["attempt"],
            "last_evidence":meta["last_evidence"],"resource":meta["resource"],"pending_units":if matches!(row["stage"].as_str(),Some("sent"|"permitted")){row["spec"]["units"].clone()}else{json!(0)},
            "expires_at":row["spec"]["expires_at"],"due":due})
    };
    for (key, meta, row) in &rows {
        if row["stage"] == "conflict" || row["pending"].as_array().is_some_and(|v| !v.is_empty()) {
            return Ok(action(key, meta, row, "review", "disputed_evidence", None));
        }
        if row["stage"] == "sent" || (row["stage"] == "applied" && row["result_ready"] != true) {
            if row["probe_exhausted"] == true
                || row["probe_deadline"].as_u64().is_none_or(|v| v <= now)
            {
                return Ok(action(key, meta, row, "review", "probe_limit", None));
            }
            return Ok(action(
                key,
                meta,
                row,
                "probe",
                "outcome_unknown",
                Some(row["next_probe"].as_u64().unwrap_or(now).max(now)),
            ));
        }
    }
    if ledger.clear_to_act(id).is_err() || (closing && !ledger.can_unwind(id)) {
        return Ok(json!({"op":"review","reason":"unsettled_children","owner":"supervisor"}));
    }
    let hold_deadline = r["saga_holds"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter(|item| item["state"] == "held")
        .filter_map(|item| item["until"].as_u64())
        .min()
        .unwrap_or(u64::MAX);
    for (key, meta, row) in &rows {
        if !closing && now >= hold_deadline {
            return Ok(action(
                key,
                meta,
                row,
                "abort",
                "reservation_expired",
                Some(now),
            ));
        }
        let reverse = row["spec"]["reverse"].is_string();
        if closing != reverse {
            continue;
        }
        let deadline = row["spec"]["expires_at"]
            .as_u64()
            .unwrap_or(0)
            .min(if closing { u64::MAX } else { hold_deadline })
            .min(
                row["spec"]["idempotency_until"]
                    .as_u64()
                    .unwrap_or(u64::MAX),
            );
        if row["stage"] == "applied" {
            if !reverse && row["applied"] != row["spec"]["units"] {
                return Ok(action(key, meta, row, "abort", "partial_result", Some(now)));
            }
            continue;
        }
        if row["stage"] == "closed" || now >= deadline {
            return Ok(if closing {
                action(key, meta, row, "review", "undo_expired_or_rejected", None)
            } else {
                action(key, meta, row, "abort", "expired_or_rejected", Some(now))
            });
        }
        if row["stage"] == "permitted" {
            return Ok(action(
                key,
                meta,
                row,
                "close_permit",
                "unused_permit",
                Some(now),
            ));
        }
        if row["approval_until"].as_u64().is_none_or(|n| n <= now) {
            return Ok(action(
                key,
                meta,
                row,
                "approve",
                "approval_required",
                Some(deadline),
            ));
        }
        return Ok(action(
            key,
            meta,
            row,
            "permit",
            "authorized",
            Some(
                now.max(row["retry_after"].as_u64().unwrap_or(0))
                    .min(deadline),
            ),
        ));
    }
    if closing {
        for (key, meta, row) in rows.iter().rev() {
            if row["spec"]["reverse"].is_string()
                || row["stage"] == "closed"
                || row["settled_reverse"] == true
            {
                continue;
            }
            if row["spec"]["irreversible"] == true
                || meta["failure"] != "reverse"
                || meta["reversible_until"].as_u64().is_none_or(|d| d <= now)
                || row["remaining"].as_u64().unwrap_or(0) == 0
            {
                return Ok(action(
                    key,
                    meta,
                    row,
                    "review",
                    "residual_obligation",
                    None,
                ));
            }
            return Ok(action(
                key,
                meta,
                row,
                "inverse",
                "undo_required",
                Some(now),
            ));
        }
        return Ok(json!({"op":"settle","due":now}));
    }
    Ok(json!({"op":"resume","due":now}))
}

/// The trusted store, under the same transaction as receive, detected a
/// posting previously attributed to a different deployment or request.
pub fn shared_dispute(
    state: &mut Value,
    auth: &Authority<'_>,
    key: &str,
    proof: String,
) -> Result<()> {
    auth.allow(Permission::Observer)?;
    let mut ledger = Ledger::read(state)?;
    ledger.planned(auth.request_id, key)?;
    ledger
        .operations
        .get_mut(key)
        .ok_or_else(|| err("not_found", "操作不存在"))?
        .dispute(auth, "shared_posting", proof)?;
    ledger.write(state)
}
