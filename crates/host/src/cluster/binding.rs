//! A signed L2 request owns its operations. The worker never receives an
//! egress credential. It persists plans, then yields to the trusted target.
use super::*;
use devdesk_core::{service_binding as binding, service_transactions as tx};

pub(super) fn preflight(contract: &Value, cfg: &Value) -> Outcome<Value> {
    policies(contract, cfg, true)
}

pub(super) fn policies(contract: &Value, cfg: &Value, admitting: bool) -> Outcome<Value> {
    binding::saga::validate(contract).map_err(|e| e.code)?;
    // A node also starts while the certificate of a target has run out: open orders still have
    // to be settled. New business and every permit need a valid one.
    let at = if admitting { admission::clock() } else { 0 };
    let mut policies = json!({});
    if let Some(declared) = contract.get("transactions") {
        let rules = declared
            .as_object()
            .filter(|map| !map.is_empty())
            .ok_or("missing_transactions")?;
        for name in rules.keys() {
            let declaration = binding::declaration(contract, name).map_err(|e| e.code)?;
            checked(
                !admitting || declaration.business_key.is_some(),
                "missing_business_key",
            )?;
            checked(
                !admitting
                    || declaration.mode == binding::EffectMode::Irreversible
                    || declaration.compensation.is_some(),
                "missing_compensation",
            )?;
            let cap = binding::authorize(contract, &cfg["transaction_targets"], name)
                .map_err(|_| "transaction_target_incompatible")?;
            if declaration.saga.is_some() {
                checked(
                    cfg["trusted_keys"]
                        .as_array()
                        .is_some_and(|v| !v.is_empty()),
                    "signed_saga_required",
                )?;
            }
            policies[name] = json!(saga::policy(cfg, &declaration, &cap, at)?);
        }
    }
    Ok(policies)
}

pub(super) fn transaction_effect(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    effect: &Value,
) -> Outcome<(&'static str, Option<u64>)> {
    let contract = &r["contract"].clone();
    let name = text(effect, "operation")?;
    let rule = binding::declaration(contract, name).map_err(|e| e.code)?;
    let cap =
        binding::authorize(contract, &c.cfg["transaction_targets"], name).map_err(|e| e.code)?;
    let policy = saga::policy(&c.cfg, &rule, &cap, t.now)?;
    if let Some(policies) = r.get("transaction_policies") {
        saga::unchanged(&policies[name], &policy)?;
    }
    let mut ledger = t.get("meta", "transactions")?;
    let items = binding::plans(contract, &r["input"], effect, &saga::refused(&ledger, r)?)
        .map_err(|e| e.code)?;
    let id = text(r, "id")?.to_owned();
    let lease = hash(&(&r["node"], &r["epoch"], &id));
    let actor = tx::Authority {
        request_id: &id,
        principal: "runtime.plan",
        permission: tx::Permission::Worker,
        lease: &lease,
        now_ms: t.now,
    };
    let mut pending = Vec::new();
    let mut total = 0u64;
    let mut commands = vec![];
    for mut command in items {
        DomainPackages::validate_service(&rule.payload_schema, &command["spec"]["payload"])
            .map_err(|e| e.code)?;
        if let Some(window) = cap.idempotency_window_ms {
            command["spec"]["idempotency_until"] = json!(
                r["created_at"]
                    .as_u64()
                    .and_then(|t| t.checked_add(window))
                    .ok_or("invalid_time")?
            );
        }
        let legacy = text(&command["spec"], "key")?.to_owned();
        let attempt = saga::bind(c, t, r, &mut ledger, name, &mut command)?;
        let legacy = binding::saga::attempt(&legacy, attempt);
        let spec = &command["spec"];
        total = total
            .checked_add(spec["units"].as_u64().ok_or("invalid_units")?)
            .ok_or("invalid_units")?;
        checked(total <= cap.max_units, "target_limit")?;
        let key = text(spec, "key")?;
        let receipt = tx::apply(&mut ledger, &actor, &hash(&(&id, "plan", key)), &command)
            .map_err(|e| e.code)?;
        pending.push(
            json!({"key":key,"digest":receipt["digest"],"operation":name,"policy":policy,"wait":r["saga_wait"]}),
        );
        if rule.saga.is_some() {
            tx::apply(
                &mut ledger,
                &tx::Authority {
                    permission: tx::Permission::Admin,
                    ..actor
                },
                &hash(&(&id, "legacy", key)),
                &json!({"kind":"alias","key":key,"alias":legacy}),
            )
            .map_err(|e| e.code)?;
        }
        commands.push((command, legacy));
    }
    super::coordination::occupy(c, t, r, &commands)?;
    // A later handler failure can require undoing a previously delivered
    // batch. Retain the original target policy after its wake-up is consumed.
    for entry in &pending {
        let key = text(entry, "key")?;
        r["transaction_bindings"][key] = entry.clone();
    }
    r["pending_transactions"] = json!(pending);
    r["has_transactions"] = json!(true);
    kernel::transition::awaits_authority(r, "transaction_authorization_required");
    r["receipt"] = Value::Null;
    next(r, &ledger, t.now)?;
    t.put("meta", "transactions", &ledger, None)?;
    Ok(if r["status"] == "queued" {
        ("transaction.resolved", Some(t.now))
    } else {
        ("transaction.required", None)
    })
}

/// A duplicate observation with a fresh command ID needs an idempotency
/// receipt, but must not revoke the continuation already running on a worker.
pub(super) fn observation_revision(ledger: &Value, r: &Value, cmd: &Value) -> Option<u64> {
    if r["has_transactions"] != true || !matches!(cmd["kind"].as_str(), Some("observe" | "receive"))
    {
        return None;
    }
    tx::planned(ledger, r["id"].as_str()?, cmd["key"].as_str()?).ok()?["revision"].as_u64()
}

pub(super) fn guard(
    c: &Cluster,
    r: &Value,
    body: &Value,
    role: &Value,
    ledger: &Value,
    now: u64,
) -> Outcome<()> {
    if c.cfg["transaction_only"] == true {
        return Ok(());
    }
    checked(r["has_transactions"] == true, "denied")?;
    let cmd = &body["command"];
    let kind = cmd["kind"].as_str().unwrap_or("");
    let closing = r["status"] == "cancelling";
    let op = body["op"].as_str().unwrap_or("command");
    if saga::active(r) {
        checked(
            op == "command"
                && matches!(
                    kind,
                    "approve"
                        | "reject"
                        | "revoke"
                        | "audit"
                        | "assessment"
                        | "inspect"
                        | "cancel"
                        | "correction"
                        | "extend_probes"
                ),
            "adapter_managed",
        )?;
    }
    if op == "finish" {
        return checked(
            closing
                && role == "compensator"
                && body["status"] == transactions::undone_as(ledger, r)?,
            "denied",
        );
    }
    if op != "command" {
        return checked(closing || r["status"] == "blocked", "denied");
    }
    checked(
        !matches!(
            kind,
            "define"
                | "atomic"
                | "alias"
                | "reserve"
                | "confirm"
                | "release"
                | "expire"
                | "renew"
                | "reverse_hold"
        ),
        "denied",
    )?;
    if kind == "plan" {
        checked(
            closing && role == "compensator" && cmd["spec"]["reverse"].is_string(),
            "denied",
        )?;
    }
    if !closing
        && matches!(
            kind,
            "permit" | "dispatch" | "approve" | "reject" | "close_permit"
        )
    {
        let entry = r["pending_transactions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|i| i["key"] == cmd["key"])
            .ok_or("denied")?;
        let cap = binding::authorize(
            &r["contract"],
            &c.cfg["transaction_targets"],
            text(entry, "operation")?,
        )
        .map_err(|_| "target_revoked")?;
        let rule =
            binding::declaration(&r["contract"], text(entry, "operation")?).map_err(|e| e.code)?;
        saga::unchanged(&entry["policy"], &saga::policy(&c.cfg, &rule, &cap, now)?)?;
    }
    if closing && matches!(kind, "plan" | "permit" | "dispatch" | "approve") {
        // Both the original operation and its compensation must use the
        // original approved provider. Check on every new authorization,
        // including a permit consumed through a different Control.
        let spec = if kind == "plan" {
            cmd["spec"].clone()
        } else {
            tx::planned(ledger, text(r, "id")?, text(cmd, "key")?).map_err(|e| e.code)?["spec"]
                .clone()
        };
        let original = spec["reverse"].as_str().ok_or("denied")?;
        let entry = r["transaction_bindings"]
            .get(original)
            .or_else(|| {
                // An in-flight pre-upgrade batch may only have the pending list.
                r["pending_transactions"]
                    .as_array()?
                    .iter()
                    .find(|i| i["key"] == original)
            })
            .ok_or("missing_transaction_binding")?;
        let name = text(entry, "operation")?;
        let cap = binding::authorize(&r["contract"], &c.cfg["transaction_targets"], name)
            .map_err(|_| "target_revoked")?;
        let bound = binding::declaration(&r["contract"], name).map_err(|e| e.code)?;
        checked(cap.compensate, "binding_changed")?;
        saga::unchanged(&entry["policy"], &saga::policy(&c.cfg, &bound, &cap, now)?)?;
        let parent = tx::planned(ledger, text(r, "id")?, original).map_err(|e| e.code)?;
        checked(
            parent["digest"] == entry["digest"]
                && spec["target"] == cap.target
                && spec["currency"] == cap.currency,
            "transaction_mismatch",
        )?;
        let rule = binding::declaration(&r["contract"], name).map_err(|e| e.code)?;
        // Recheck the signed inverse on every grant, including after failover.
        // Legacy calls admitted before this declaration retain their old rules.
        if let Some(undo) = &rule.compensation {
            DomainPackages::validate_service(&undo.payload_schema, &spec["payload"])
                .map_err(|_| "invalid_compensation")?;
            checked(
                spec["payload"][&undo.units_field] == spec["units"]
                    && undo.copy_fields.iter().all(|k| {
                        !parent["spec"]["payload"][k].is_null()
                            && spec["payload"][k] == parent["spec"]["payload"][k]
                    }),
                "transaction_mismatch",
            )?;
        }
        if let Some(window) = cap.idempotency_window_ms
            && kind == "plan"
        {
            checked(
                spec["idempotency_until"]
                    .as_u64()
                    .or_else(|| spec["expires_at"].as_u64())
                    .is_some_and(|v| v <= now.saturating_add(window)),
                "idempotency_window",
            )?;
        }
        checked(
            spec["max_attempts"].as_u64().unwrap_or(3) <= u64::from(rule.max_attempts),
            "retry_limit",
        )?;
    }
    Ok(())
}

fn resumable(ledger: &Value, r: &Value, now: u64) -> Outcome<bool> {
    let id = text(r, "id")?;
    if saga::active(r) {
        tx::saga::resumable(ledger, id, now).map_err(|e| e.code)
    } else {
        tx::can_finish(ledger, id, "completed").map_err(|e| e.code)
    }
}

/// Only authoritative, fully reconciled receipts wake the same continuation.
/// A lost HTTP response cannot create a second grant or skip the next step.
pub(super) fn next(r: &mut Value, ledger: &Value, now: u64) -> Outcome<()> {
    if r["status"] != "blocked"
        || r["has_transactions"] != true
        || r["saga_blocker"].is_string()
        || !r["pending_transactions"].is_array()
    {
        return Ok(());
    }
    let mut receipts = vec![];
    let mut applied = false;
    for item in r["pending_transactions"]
        .as_array()
        .ok_or("missing_transaction")?
    {
        let row = tx::planned(ledger, text(r, "id")?, text(item, "key")?).map_err(|e| e.code)?;
        checked(
            row["digest"] == item["digest"] && item["wait"] == r["saga_wait"],
            "transaction_mismatch",
        )?;
        if row["stage"] == "closed" && row["spec"]["optional"] == true {
            receipts.push(json!({"key":item["key"],"receipt":null,"units":0,"result_digest":null,"refused":true}));
            continue;
        }
        applied = true;
        if row["stage"] != "applied"
            || row["requires_reconciliation"] == true
            || row["result_ready"] != true
            || row["applied"] != row["spec"]["units"]
        {
            return Ok(());
        }
        receipts.push(json!({"key":item["key"],"receipt":row["receipt"],"units":row["applied"],"result_digest":row["result_digest"]}));
    }
    checked(!receipts.is_empty(), "missing_transaction")?;
    if !applied || !resumable(ledger, r, now)? {
        return Ok(());
    }
    r["receipt"] = json!({"kind":"transaction","items":receipts});
    r["pending_transactions"] = Value::Null;
    r["tx_lease"] = Value::Null;
    r["pending"] = Value::Null;
    r["status"] = json!("queued");
    Ok(())
}

/// Once a batch has resumed, new evidence can still invalidate the decision.
/// Recheck under the write lock before any subsequent forward action.
pub(super) fn forward(t: &mut Tx, r: &Value) -> Outcome<()> {
    if r["has_transactions"] == true {
        checked(
            resumable(&t.get("meta", "transactions")?, r, t.now)?,
            "needs_reconciliation",
        )?;
    }
    Ok(())
}

/// Whether the ledger still holds something open that forbids this end.
pub(super) fn unsettled(t: &mut Tx, r: &Value, status: &str) -> Outcome<bool> {
    if r["has_transactions"] != true {
        return Ok(false);
    }
    let ledger = t.get("meta", "transactions")?;
    let id = text(r, "id")?;
    // A late conflict annotates the live audit trail. Never reopen a sealed invocation.
    Ok(!terminal(&t.get("request", id)?)
        && !tx::can_finish(&ledger, id, status).map_err(|e| e.code)?)
}

/// Nothing new is sent for the request. What is out is settled operation by operation.
pub(super) fn stop(t: &mut Tx, r: &Value) -> Outcome<()> {
    let mut ledger = t.get("meta", "transactions")?;
    tx::cancel(&mut ledger, text(r, "id")?).map_err(|e| e.code)?;
    t.put("meta", "transactions", &ledger, None)
}
