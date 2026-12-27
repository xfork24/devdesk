//! Pure next-action selection for delegated, signed business operations.
//! No actor may choose a different retry or bypass an outstanding observation.
use super::{outlook::PLATFORM, *};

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
        if op.skipped() {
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

/// One signed operation of the request: what the driver noted, and what the ledger knows.
struct Entry<'a> {
    key: &'a str,
    meta: &'a Value,
    row: Value,
}

impl Entry<'_> {
    fn stage(&self) -> &str {
        self.row["stage"].as_str().unwrap_or_default()
    }
    fn undo(&self) -> bool {
        self.row["spec"]["reverse"].is_string()
    }
    fn optional(&self) -> bool {
        self.row["spec"]["optional"] == true
    }
    fn until(&self, field: &str) -> u64 {
        self.row["spec"][field].as_u64().unwrap_or(u64::MAX)
    }
    /// `due`: when the platform goes on by itself. Without it somebody has to act.
    fn step(&self, op: &str, reason: &str, due: Option<u64>) -> Value {
        let row = &self.row;
        let pending = if matches!(self.stage(), "sent" | "permitted") {
            row["spec"]["units"].clone()
        } else {
            json!(0)
        };
        json!({"key":self.key,"digest":row["digest"],"revision":row["revision"],"op":op,
            "reason":reason,"owner":self.meta["owner"],
            "direction":if self.undo() {"reverse"} else {"forward"},
            "active_units":row["applied"],"remaining":row["remaining"],"residual":row["residual"],
            "attempt":row["attempt"],"last_evidence":self.meta["last_evidence"],
            "target":row["spec"]["target"],"trouble":self.meta["trouble"],
            "resource":self.meta["resource"],"pending_units":pending,
            "expires_at":row["spec"]["expires_at"],"due":due})
    }
}

fn entries<'a>(ledger: &Ledger, id: &str, r: &'a Value) -> Result<Vec<Entry<'a>>> {
    r["saga_order"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let key = entry.as_str().ok_or_else(|| err("storage", "操作键无效"))?;
            Ok(Entry {
                key,
                meta: &r["saga_ops"][key],
                row: ledger.planned(id, key)?,
            })
        })
        .collect()
}

/// Facts first: a dispute or an outcome nobody has proven yet comes before every new action.
fn unproven(rows: &[Entry], now: u64) -> Option<Value> {
    for e in rows {
        let row = &e.row;
        if (e.stage() == "conflict" && row["waived"] != true)
            || row["pending"].as_array().is_some_and(|v| !v.is_empty())
        {
            return Some(e.step("review", "disputed_evidence", None));
        }
        if e.stage() == "sent" || (e.stage() == "applied" && row["result_ready"] != true) {
            // Asking goes on. After the quick series somebody else has to know about it.
            let escalated = row["probe_exhausted"] == true;
            let reason = match (e.stage(), escalated) {
                ("applied", _) => "result_missing",
                (_, true) => "outcome_unconfirmed",
                _ => "outcome_unknown",
            };
            let due = row["next_probe"].as_u64().unwrap_or(now).max(now);
            let mut step = e.step("probe", reason, Some(due));
            step["escalated"] = json!(escalated);
            return Some(step);
        }
    }
    None
}

/// The next step of an operation that has not been sent, or `None` once it is settled.
/// `alone`: every other item of its batch was refused as well.
fn advance(e: &Entry, closing: bool, alone: bool, hold: u64, now: u64) -> Option<Value> {
    let row = &e.row;
    if e.stage() == "applied" {
        let partial = !e.undo() && row["applied"] != row["spec"]["units"];
        return partial.then(|| e.step("abort", "partial_result", Some(now)));
    }
    if e.stage() == "permitted" {
        return Some(e.step("close_permit", "unused_permit", Some(now)));
    }
    if e.stage() == "closed" {
        // The original entry tells what follows a refused inverse.
        return (!closing && (alone || !e.optional()))
            .then(|| e.step("abort", "expired_or_rejected", Some(now)));
    }
    let deadline = e
        .until("expires_at")
        .min(e.until("idempotency_until"))
        .min(if closing { u64::MAX } else { hold });
    if now >= deadline {
        return Some(if closing {
            e.step("close_unsent", "undo_expired", Some(now))
        } else if e.optional() {
            e.step("close_unsent", "expired_or_rejected", Some(now))
        } else {
            e.step("abort", "expired_or_rejected", Some(now))
        });
    }
    if row["approval_until"].as_u64().is_none_or(|n| n <= now) {
        return Some(e.step("approve", "approval_required", Some(deadline)));
    }
    let due = now
        .max(row["retry_after"].as_u64().unwrap_or(0))
        .min(deadline);
    Some(e.step("permit", "authorized", Some(due)))
}

/// What to do about an entry whose money or stock is still with the target.
fn unwind(e: &Entry, now: u64) -> Option<Value> {
    let (row, meta) = (&e.row, e.meta);
    if e.undo() || e.stage() == "closed" || row["settled_reverse"] == true || row["waived"] == true
    {
        return None;
    }
    // An inverse goes out by itself only while nobody has refused one and the contract, the
    // target and the balance allow it. Everything else is a decision of a person.
    let reason = if row["spec"]["irreversible"] == true {
        "irreversible"
    } else if row["undo_refused"] == true {
        "undo_refused"
    } else if meta["failure"] != "reverse" {
        "manual_undo"
    } else if meta["reversible_until"].as_u64().is_none_or(|d| d <= now) {
        "undo_window_closed"
    } else if row["remaining"].as_u64().unwrap_or(0) == 0 {
        "residual_obligation"
    } else {
        return Some(e.step("inverse", "undo_required", Some(now)));
    };
    Some(e.step("review", reason, None))
}

pub fn decision(state: &Value, r: &Value, now: u64) -> Result<Value> {
    let ledger = Ledger::read(state)?;
    let id = r["id"]
        .as_str()
        .ok_or_else(|| err("invalid_params", "调用身份缺失"))?;
    let closing = ledger.stopped(id);
    let rows = entries(&ledger, id, r)?;
    if let Some(open) = unproven(&rows, now) {
        return Ok(open);
    }
    if ledger.clear_to_act(id).is_err() || (closing && !ledger.can_unwind(id)) {
        return Ok(json!({"op":"review","reason":"unsettled_children","owner":"supervisor"}));
    }
    let hold = r["saga_holds"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter(|item| item["state"] == "held")
        .filter_map(|item| item["until"].as_u64())
        .min()
        .unwrap_or(u64::MAX);
    for e in &rows {
        if !closing && now >= hold {
            return Ok(e.step("abort", "reservation_expired", Some(now)));
        }
        let alone = rows
            .iter()
            .all(|other| other.meta["wait"] != e.meta["wait"] || other.stage() == "closed");
        if closing == e.undo()
            && let Some(step) = advance(e, closing, alone, hold, now)
        {
            return Ok(step);
        }
    }
    if !closing {
        return Ok(json!({"op":"resume","reason":"all_applied","owner":PLATFORM,"due":now}));
    }
    Ok(rows
        .iter()
        .rev()
        .find_map(|e| unwind(e, now))
        .unwrap_or_else(
            || json!({"op":"settle","reason":"all_settled","owner":PLATFORM,"due":now}),
        ))
}

/// The sender of a consumed permit returned before it called the target. Only the process that
/// consumed it can say so, and only the target's evidence settles the operation.
pub fn never_sent(state: &mut Value, auth: &Authority<'_>, key: &str, attempt: u64) -> Result<()> {
    let mut ledger = Ledger::read(state)?;
    ledger.never_sent(auth, key, attempt)?;
    ledger.write(state)
}

/// The schedule of questions the target declared for the attempt that is leaving now.
pub fn declare_probes(
    state: &mut Value,
    auth: &Authority<'_>,
    key: &str,
    first: u64,
    pauses: &[u64],
    idle: u64,
) -> Result<()> {
    let mut ledger = Ledger::read(state)?;
    ledger.declare_probes(auth, key, first, pauses, idle)?;
    ledger.write(state)
}

/// One question to the target. The revision makes it unique, so no command is remembered.
pub fn probe(state: &mut Value, auth: &Authority<'_>, key: &str, revision: u64) -> Result<Value> {
    let mut ledger = Ledger::read(state)?;
    let asked = ledger.probe(auth, key, revision)?;
    ledger.write(state)?;
    Ok(asked)
}

/// An answer that says as little as the one before it. It is no fact to keep.
pub fn nothing_new(state: &Value, id: &str, key: &str, evidence: &Value) -> Result<bool> {
    let Ok(evidence) = serde_json::from_value(evidence.clone()) else {
        return Ok(false);
    };
    Ok(Ledger::read(state)?.nothing_new(id, key, &evidence))
}

/// The hold after the target applied `operation`, a confirmation or a renewal of it.
pub fn follow_target(
    state: &mut Value,
    auth: &Authority<'_>,
    operation: &str,
    renewed: Option<u64>,
) -> Result<Value> {
    let mut ledger = Ledger::read(state)?;
    let hold = ledger.follow_target(auth, operation, renewed)?;
    ledger.write(state)?;
    Ok(hold)
}

/// Finds the entry a later refund names by the target's own number.
pub fn refund_origin(state: &Value, target: &str, receipt: &str) -> Result<Value> {
    Ledger::read(state)?.refund_origin(target, receipt)
}

/// Whether this business left nothing at its target, so that it may be attempted again.
pub fn traceless(state: &Value, id: &str, key: &str) -> Result<bool> {
    Ledger::read(state)?.traceless(id, key)
}

/// Takes back an approval whose approver may no longer give one, so that another person can.
/// Whether there was one that had not been used yet.
pub fn void_approval(
    state: &mut Value,
    auth: &Authority<'_>,
    key: &str,
    reason: &str,
) -> Result<bool> {
    let mut ledger = Ledger::read(state)?;
    let open = ledger.void_approval(auth, key, reason)?;
    ledger.write(state)?;
    Ok(open)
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
