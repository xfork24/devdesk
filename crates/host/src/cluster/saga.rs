//! Signed saga protocol v2. Runtime commits declarations. The separate
//! adapter role drives only actions selected by the core ledger. Controls
//! accept human authorizations and signed evidence, never arbitrary egress.
use super::*;
use devdesk_core::{service_binding as binding, service_transactions as tx};
mod driver;
mod wire;
pub(super) use driver::{ingest, run};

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
    Ok(hash(&(cap, &cfg["saga_targets"][&rule.target])))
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
    let principal = match role {
        tx::Permission::Admin => "saga.resource",
        tx::Permission::Observer => "saga.observer",
        tx::Permission::Compensator => "saga.reverse",
        _ => "saga.worker",
    };
    let auth = tx::Authority {
        request_id: id,
        now_ms: now,
        permission: role,
        principal,
        lease,
    };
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
    now: u64,
    r: &mut Value,
    ledger: &mut Value,
    name: &str,
    command: &mut Value,
) -> Outcome<()> {
    let rule = binding::declaration(&r["contract"], name).map_err(|e| e.code)?;
    let Some(saga) = rule.saga.as_ref() else {
        return Ok(());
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
    let key = binding::saga::identity(route, &rule, &subject).map_err(|e| e.code)?;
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
    remember(
        r,
        &key,
        json!({"name":name,"action":saga.action,"owner":saga.owner,"subject":subject,"target":rule.target,
        "policy":policy,"failure":saga.failure,"resource":resource,"wait":wait,"reversible_until":reversible_until}),
    )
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
    if !terminal(r)
        && (r["status"] == "cancelling"
            || (r["status"] == "blocked" && r["pending_transactions"].is_array()))
    {
        let ledger = t.get("meta", "transactions")?;
        next = tx::saga::decision(&ledger, r, t.now).map_err(|e| e.code)?;
        if r["saga_blocker"].is_string() {
            next["op"] = json!("review");
            next["reason"] = r["saga_blocker"].clone();
            next["due"] = Value::Null;
        }
    }
    // A live reservation is also a timer while the handler is queued,
    // processing a local step, or waiting for an interaction. No worker
    // has to keep a lease or an open transaction during that wait.
    if !terminal(r)
        && next.is_null()
        && let Some((key, until)) = r["saga_holds"]
            .as_object()
            .into_iter()
            .flat_map(|holds| holds.iter())
            .filter(|(_, v)| v["state"] == "held")
            .filter_map(|(key, v)| Some((key, v["until"].as_u64()?)))
            .min_by_key(|(_, n)| *n)
    {
        next = json!({"op":"abort","reason":"reservation_expired","due":until,
            "owner":r["saga_ops"][key]["owner"],"key":key,"expires_at":until});
    }
    r["saga_next"] = next.clone();
    let due = next["due"].as_u64();
    // No signed dispatch, raw provider payload or credential in this queue.
    let task = json!({"id":id,"key":next["key"],"revision":next["revision"],"action":next["op"],"due":due});
    t.put("saga_outbox", &id, &task, due)
}

/// An adjudication links a case and accountable actor. It cannot invent an
/// external result, release a balance or authorize another delivery.
pub(super) fn review(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    a: &Value,
    body: &Value,
) -> Outcome<Value> {
    checked(
        active(r) && a["role"] == "admin" && a["principal"] != r["owner"],
        "denied",
    )?;
    let request = text(r, "id")?.to_owned();
    let actor = text(a, "principal")?;
    let ticket = text(body, "ticket")?;
    let action = text(body, "decision")?;
    let key = hash(&(&request, actor, ticket));
    let fingerprint = hash(body);
    let old = t.get("saga_review", &key)?;
    if !old.is_null() {
        checked(old["fingerprint"] == fingerprint, "idempotency_conflict")?;
        return Ok(old);
    }
    checked(
        body["revision"] == r["revision"] && r["revision"].is_u64(),
        "revision_conflict",
    )?;
    let observation = &r["saga_next"];
    match action {
        "resume" => checked(
            !terminal(r) && observation["op"] == "review" && r["saga_blocker"].is_string(),
            "not_resumable",
        )?,
        "accept_residual" => checked(
            observation["op"] == "review" || r["tx_discrepancy"] == true,
            "no_residual",
        )?,
        "new_business" => checked(
            text(body, "reference")? != request && (terminal(r) || observation["op"] == "review"),
            "new_identity_required",
        )?,
        _ => return Err("invalid_review".into()),
    }
    let receipt = json!({"fingerprint":fingerprint,"ticket":ticket,"principal":actor,"decision":action,
        "reference":body["reference"],"request":request,"before":observation,"at":t.now});
    t.put("saga_review", &key, &receipt, None)?;
    if !terminal(r) {
        r["saga_disposition"] = receipt.clone();
        if action == "resume" {
            r["saga_blocker"] = Value::Null
        }
        let due = r["scheduled_for"].as_u64();
        c.save(t, r, "saga.reviewed", due)?;
    }
    Ok(receipt)
}
