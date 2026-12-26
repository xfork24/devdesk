//! A signed L2 request owns its operations. The worker never receives an
//! egress credential. It persists plans, then yields to the trusted target.
use super::*;
use devdesk_core::{service_binding as binding, service_transactions as tx};

pub(super) fn preflight(contract: &Value, cfg: &Value) -> Outcome<()> {
    if let Some(declared) = contract.get("transactions") {
        let rules = declared
            .as_object()
            .filter(|map| !map.is_empty())
            .ok_or("missing_transactions")?;
        for name in rules.keys() {
            binding::authorize(contract, &cfg["transaction_targets"], name)
                .map_err(|_| "transaction_target_incompatible")?;
        }
    }
    Ok(())
}

pub(super) fn transaction_effect(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    effect: &Value,
) -> Outcome<(&'static str, Option<u64>)> {
    let contract = &r["contract"];
    let name = text(effect, "operation")?;
    let rule = binding::declaration(contract, name).map_err(|e| e.code)?;
    let cap =
        binding::authorize(contract, &c.cfg["transaction_targets"], name).map_err(|e| e.code)?;
    let items = if rule.batch == binding::Batch::Independent {
        checked(
            effect.as_object().is_some_and(|o| o.len() == 3),
            "invalid_batch",
        )?;
        effect["items"]
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= 128)
            .ok_or("invalid_batch")?
            .clone()
    } else {
        vec![effect.clone()]
    };
    let mut ledger = t.get("meta", "transactions")?;
    let id = text(r, "id")?;
    let lease = hash(&(&r["node"], &r["epoch"], id));
    let actor = tx::Authority {
        request_id: id,
        principal: "runtime.plan",
        permission: tx::Permission::Worker,
        lease: &lease,
        now_ms: t.now,
    };
    let mut pending = Vec::new();
    let mut total = 0u64;
    let mut seen = std::collections::BTreeSet::new();
    for mut item in items {
        if rule.batch == binding::Batch::Independent {
            checked(
                item.is_object() && item.get("operation").is_none() && item.get("kind").is_none(),
                "invalid_batch",
            )?;
            item["operation"] = json!(name);
            item["kind"] = json!("transaction");
        }
        DomainPackages::validate_service(&rule.payload_schema, &item["payload"])
            .map_err(|e| e.code)?;
        let command = binding::plan(contract, &item).map_err(|e| e.code)?;
        let spec = &command["spec"];
        total = total
            .checked_add(spec["units"].as_u64().ok_or("invalid_units")?)
            .ok_or("invalid_units")?;
        checked(total <= cap.max_units, "target_limit")?;
        let key = text(spec, "key")?;
        checked(seen.insert(key.to_owned()), "duplicate_item")?;
        let receipt = tx::apply(&mut ledger, &actor, &hash(&(id, "plan", key)), &command)
            .map_err(|e| e.code)?;
        pending.push(
            json!({"key":key,"digest":receipt["digest"],"operation":name,"policy":hash(&cap)}),
        );
    }
    // A later handler failure can require undoing a previously delivered
    // batch. Retain the original target policy after its wake-up is consumed.
    for entry in &pending {
        let key = text(entry, "key")?;
        r["transaction_bindings"][key] = entry.clone();
    }
    r["pending_transactions"] = json!(pending);
    r["has_transactions"] = json!(true);
    r["status"] = json!("blocked");
    r["receipt"] = Value::Null;
    next(r, &ledger)?;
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
) -> Outcome<()> {
    if c.cfg["transaction_only"] == true {
        return Ok(());
    }
    checked(r["has_transactions"] == true, "denied")?;
    let cmd = &body["command"];
    let kind = cmd["kind"].as_str().unwrap_or("");
    let closing = r["status"] == "cancelling";
    let op = body["op"].as_str().unwrap_or("command");
    if op == "finish" {
        return checked(
            closing
                && role == "compensator"
                && body["status"]
                    == if r["tx_abort"] == true {
                        "failed"
                    } else {
                        "cancelled"
                    },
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
        checked(entry["policy"] == hash(&cap), "binding_changed")?;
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
        checked(
            cap.compensate && entry["policy"] == hash(&cap),
            "binding_changed",
        )?;
        let parent = tx::planned(ledger, text(r, "id")?, original).map_err(|e| e.code)?;
        checked(
            parent["digest"] == entry["digest"]
                && spec["target"] == cap.target
                && spec["currency"] == cap.currency,
            "transaction_mismatch",
        )?;
        let rule = binding::declaration(&r["contract"], name).map_err(|e| e.code)?;
        checked(
            spec["max_attempts"].as_u64().unwrap_or(3) <= u64::from(rule.max_attempts),
            "retry_limit",
        )?;
    }
    Ok(())
}

/// Only authoritative, fully reconciled receipts wake the same continuation.
/// A lost HTTP response cannot create a second grant or skip the next step.
pub(super) fn next(r: &mut Value, ledger: &Value) -> Outcome<()> {
    if r["status"] != "blocked" || r["has_transactions"] != true {
        return Ok(());
    }
    let mut receipts = vec![];
    for item in r["pending_transactions"]
        .as_array()
        .ok_or("missing_transaction")?
    {
        let row = tx::planned(ledger, text(r, "id")?, text(item, "key")?).map_err(|e| e.code)?;
        checked(row["digest"] == item["digest"], "transaction_mismatch")?;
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
    r["receipt"] = json!({"kind":"transaction","items":receipts});
    r["pending_transactions"] = Value::Null;
    r["tx_lease"] = Value::Null;
    r["status"] = json!("queued");
    Ok(())
}

pub(super) fn terminal_gate(t: &mut Tx, r: &mut Value) -> Outcome<()> {
    if r["has_transactions"] != true || !terminal(r) {
        return Ok(());
    }
    let mut ledger = t.get("meta", "transactions")?;
    let id = text(r, "id")?;
    // A late conflict annotates the archive. Never reopen a sealed invocation.
    if terminal(&t.get("request", id)?)
        || tx::can_finish(&ledger, id, text(r, "status")?).map_err(|e| e.code)?
    {
        return Ok(());
    }
    tx::cancel(&mut ledger, id).map_err(|e| e.code)?;
    if r["status"] == "failed" {
        r["tx_abort"] = json!(true);
    }
    t.put("meta", "transactions", &ledger, None)?;
    r["status"] = json!("cancelling");
    r["tx_lease"] = Value::Null;
    r["result"] = Value::Null;
    Ok(())
}
