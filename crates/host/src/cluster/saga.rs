//! Signed saga protocol v2. Runtime commits declarations. The separate
//! adapter role drives only actions selected by the core ledger. Controls
//! accept human authorizations and signed evidence, never arbitrary egress.
use super::*;
use devdesk_core::{service_binding as binding, service_transactions as tx};
mod approval;
mod attempts;
mod call;
#[cfg(test)]
mod contract_tests;
mod driver;
mod inbox;
mod lane;
mod refund;
mod settle;
mod wire;
pub(super) use approval::lost;
pub(super) use attempts::{allow, grants};
pub(super) use driver::{configured, run};
pub(super) use inbox::{dispute, ingest};
pub(super) use settle::{accept_residual, plan_undo, replace_undo, waive};
pub(super) use wire::{identity, usable};

pub(super) fn policy(
    cfg: &Value,
    rule: &binding::TransactionDeclaration,
    cap: &binding::TargetCapabilities,
    now: u64,
) -> Outcome<String> {
    if rule.saga.is_none() {
        return Ok(hash(cap));
    }
    let proof = wire::validate(cfg, rule, now)?;
    checked(
        cap.idempotency_window_ms
            .is_some_and(|n| n <= proof["capabilities"]["retention_ms"].as_u64().unwrap_or(0)),
        "invalid_retention",
    )?;
    let target = identity(&cfg["saga_targets"][&rule.target])?;
    Ok(format!("{POLICY}{}", hash(&(cap, target))))
}

/// Marks a frozen policy that names the target's identity. Older ones named its whole route.
const POLICY: &str = "target/v3:";

/// A request keeps the policy it was accepted with. A renewed certificate changes nothing in it.
pub(super) fn unchanged(frozen: &Value, current: &str) -> Outcome<()> {
    checked(
        !current.starts_with(POLICY) || frozen.as_str().is_some_and(|v| v.starts_with(POLICY)),
        "unsupported_ledger_revision",
    )?;
    checked(frozen == current, "binding_changed")
}

/// Whether `route` still leads to the target this operation was planned for.
fn same_target(meta: &Value, route: &Value) -> Outcome<()> {
    checked(meta["identity"].is_string(), "unsupported_ledger_revision")?;
    checked(
        meta["identity"] == hash(&identity(route)?),
        "binding_changed",
    )
}

fn authority<'a>(id: &'a str, now: u64, role: tx::Permission, lease: &'a str) -> tx::Authority<'a> {
    tx::Authority {
        request_id: id,
        now_ms: now,
        permission: role,
        principal: match role {
            tx::Permission::Admin => "saga.resource",
            tx::Permission::Observer => "saga.observer",
            tx::Permission::Compensator => "saga.reverse",
            _ => "saga.worker",
        },
        lease,
    }
}

fn apply(
    ledger: &mut Value,
    id: &str,
    now: u64,
    role: tx::Permission,
    lease: &str,
    token: &str,
    cmd: Value,
) -> Outcome<Value> {
    let auth = authority(id, now, role, lease);
    tx::apply(ledger, &auth, token, &cmd).map_err(|e| e.code)
}

fn remember(r: &mut Value, key: &str, meta: Value) -> Outcome<()> {
    if r["saga_order"].is_null() {
        r["saga_order"] = json!([])
    }
    let order = r["saga_order"].as_array_mut().ok_or("invalid_saga")?;
    checked(
        order.len() < 512 && !order.iter().any(|i| i == key),
        "duplicate_saga_action",
    )?;
    order.push(json!(key));
    r["saga_ops"][key] = meta;
    Ok(())
}

/// Called by the worker inside the same savepoint as business occupancy and
/// the intent. The handler can provide only the original facts.
pub(super) fn bind(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    ledger: &mut Value,
    name: &str,
    command: &mut Value,
) -> Outcome<u64> {
    let now = t.now;
    let rule = binding::declaration(&r["contract"], name).map_err(|e| e.code)?;
    let Some(saga) = rule.saga.as_ref() else {
        return Ok(1);
    };
    let route = &c.cfg["saga_targets"][&rule.target];
    let cert = wire::validate(&c.cfg, &rule, now)?;
    let id = text(r, "id")?.to_owned();
    let spec = &mut command["spec"];
    let pointer = &rule
        .business_key
        .as_ref()
        .ok_or("missing_business_key")?
        .payload_pointer;
    let subject = spec["payload"]
        .pointer(pointer)
        .and_then(Value::as_str)
        .ok_or("invalid_business_key")?
        .to_owned();
    let business = binding::saga::identity(route, &rule, &subject).map_err(|e| e.code)?;
    let grant = attempts::granted(t, &business, saga.business_attempts)?;
    let attempt = grant["attempt"].as_u64().unwrap_or(1);
    let key = binding::saga::attempt(&business, attempt);
    spec["key"] = json!(key);
    let mut dependencies = Vec::new();
    let mut resource = Value::Null;
    for dep in &saga.depends_on {
        let predecessor = r["saga_ops"]
            .as_object()
            .into_iter()
            .flat_map(|v| v.iter())
            .find(|(_, item)| {
                item["name"] == *dep && item["subject"] == subject && item["reverse"].is_null()
            })
            .ok_or("missing_predecessor")?;
        let (prior, info) = predecessor;
        dependencies.push(prior.clone());
        let saved = tx::planned(ledger, &id, prior).map_err(|e| e.code)?;
        checked(
            saved["result_ready"] == true && saved["applied"] == saved["spec"]["units"],
            "dependency_unresolved",
        )?;
        if saga.hold.as_ref() == Some(dep) {
            spec["hold"] = json!(prior);
            resource = r["saga_holds"][prior].clone();
            checked(
                info["target"] == rule.target || saga.action == "charge" || saga.action == "record",
                "reservation_target",
            )?;
            checked(
                resource["until"].as_u64().is_some_and(|v| v > now),
                "hold_unavailable",
            )?;
            if saga.action == "renew" {
                resource["until"] =
                    json!(now.saturating_add(saga.reservation_ms.ok_or("invalid_saga")?));
            }
        }
        if saga.consumes.as_ref() == Some(dep) {
            spec["consumes"] = json!(prior)
        }
    }
    spec["depends_on"] = json!(dependencies);
    let mut origin = Value::Null;
    if let Some(pointer) = &saga.original_pointer {
        origin = refund::origin(t, r, ledger, &rule, route, pointer)?;
        spec["refunds"] = origin["key"].clone();
        spec["expires_at"] = json!(
            spec["expires_at"]
                .as_u64()
                .ok_or("invalid_expiry")?
                .min(origin["until"].as_u64().ok_or("invalid_deadline")?)
        );
    }
    if saga.action == "reserve" {
        let until = now
            .saturating_add(saga.reservation_ms.ok_or("invalid_saga")?)
            .min(spec["expires_at"].as_u64().ok_or("invalid_expiry")?);
        let units = &spec["units"];
        // A per-voucher local guard. Only the external resource authority
        // decides whether there is actually stock, never this projection.
        apply(
            ledger,
            &id,
            now,
            tx::Permission::Admin,
            "resource",
            &hash(&("guard", &key)),
            json!({"kind":"define","resource":key,"capacity":units}),
        )?;
        apply(
            ledger,
            &id,
            now,
            tx::Permission::Worker,
            "resource",
            &hash(&("reserve", &key)),
            json!({"kind":"reserve","key":key,"resource":key,"units":units,"until":until}),
        )?;
        resource = json!({"key":key,"revision":1,"until":until,"state":"held"});
        r["saga_holds"][&key] = resource.clone();
    }
    let policy = r["transaction_policies"][name].clone();
    let reversible_until =
        now.saturating_add(cert["capabilities"]["reversible_ms"].as_u64().unwrap_or(0));
    spec["binding_digest"] = json!(hash(&(
        &policy,
        &resource,
        &rule,
        &subject,
        reversible_until
    )));
    let wait = hash(&(&id, &r["step"], &r["epoch"], name));
    r["saga_wait"] = json!(wait);
    let mut meta = json!({"name":name,"action":saga.action,"owner":saga.owner,"subject":subject,"target":rule.target,
        "policy":policy,"identity":hash(&identity(route)?),"failure":saga.failure,"resource":resource,"wait":wait,"reversible_until":reversible_until});
    if !origin.is_null() {
        meta["original"] = origin["receipt"].clone();
        meta["original_subject"] = origin["subject"].clone();
    }
    if saga.business_attempts > 1 {
        meta["business"] = json!({"key":business,"attempt":attempt,"grant":grant});
    }
    remember(r, &key, meta)?;
    Ok(attempt)
}

/// Items of earlier batches that were refused. The rest of the request goes on without them.
pub(super) fn refused(ledger: &Value, r: &Value) -> Outcome<Vec<binding::saga::Refused>> {
    let mut found = vec![];
    for key in r["saga_order"].as_array().into_iter().flatten() {
        let key = key.as_str().ok_or("invalid_saga")?;
        let row = tx::planned(ledger, text(r, "id")?, key).map_err(|e| e.code)?;
        if row["stage"] == "closed" && row["spec"]["optional"] == true {
            let meta = &r["saga_ops"][key];
            found.push(binding::saga::Refused {
                operation: text(meta, "name")?.into(),
                item: text(meta, "subject")?.into(),
                units: row["spec"]["units"].as_u64().ok_or("invalid_units")?,
            });
        }
    }
    Ok(found)
}

pub(super) fn active(r: &Value) -> bool {
    r["saga_order"].is_array()
}

pub(super) fn schedule(t: &mut Tx, r: &mut Value) -> Outcome<()> {
    if !active(r) {
        return Ok(());
    }
    let id = text(r, "id")?.to_owned();
    let mut next = Value::Null;
    let mut lane = Value::Null;
    if !terminal(r)
        && (r["status"] == "cancelling"
            || (r["status"] == "blocked" && r["pending_transactions"].is_array()))
    {
        let ledger = t.get("meta", "transactions")?;
        next = tx::saga::decision(&ledger, r, t.now).map_err(|e| e.code)?;
        if matches!(next["op"].as_str(), Some("permit" | "probe")) {
            lane = next["target"].clone();
        }
        if r["saga_blocker"].is_string() {
            next["op"] = json!("review");
            next["reason"] = r["saga_blocker"].clone();
            next["due"] = r["saga_recheck"]["at"].clone();
            next["escalated"] = json!(false);
        }
    }
    let mut timer = next.clone();
    if next.is_null() {
        next = tx::outlook::outlook(r).unwrap_or_default();
        // A live reservation is also a timer while the handler is queued, processing a local
        // step, or waiting for an interaction. No worker keeps a lease during that wait.
        if let Some((key, until)) = r["saga_holds"]
            .as_object()
            .filter(|_| !terminal(r))
            .into_iter()
            .flat_map(|holds| holds.iter())
            .filter(|(_, v)| v["state"] == "held")
            .filter_map(|(key, v)| Some((key, v["until"].as_u64()?)))
            .min_by_key(|(_, n)| *n)
        {
            timer = json!({"op":"abort","reason":"reservation_expired","due":until,
                "owner":r["saga_ops"][key]["owner"],"key":key,"expires_at":until});
            // Who has to act now comes before what happens if nobody does.
            if next["op"] == "continue" {
                next = timer.clone();
            }
        }
    }
    r["saga_next"] = next;
    let due = timer["due"].as_u64();
    // No signed dispatch, raw provider payload or credential in this queue.
    let task = json!({"id":id,"key":timer["key"],"revision":timer["revision"],"action":timer["op"],"lane":lane,"due":due});
    t.put("saga_outbox", &id, &task, due)
}
