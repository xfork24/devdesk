//! Local coordinator. All functions run in the caller's service transaction.
//! Project writes continue using their original authoritative command receipt.
//! A missing project receipt is never replaced with a guessed success.
use super::*;
pub(super) mod atomic;
use devdesk_core::{
    service_binding, service_runtime::transition, service_transactions as business,
};

const STATE: &str = "local_transactions.v1";
const JOURNAL: &str = "service_operation.v1";
fn namespace(r: &Value) -> String {
    hash(&("transactions/v1", &r["project_id"], &r["organization"]))
}

pub(super) fn stage(tx: &Tx<'_>, r: &mut Value, effect: &Value, cmd: &str) -> Result<Value> {
    let plans = service_binding::plans(&r["contract"], &r["input"], effect, &[])?;
    r["transaction_expires"] = json!(
        plans
            .iter()
            .filter_map(|p| p["spec"]["expires_at"].as_u64())
            .min()
    );
    let rule = service_binding::declaration(&r["contract"], text(effect, "operation")?)?;
    for plan in &plans {
        DomainPackages::validate_service(&rule.payload_schema, &plan["spec"]["payload"])?;
    }
    if rule.saga.is_none()
        && rule.mode == service_binding::EffectMode::Atomic
        && rule.target == "local.inventory"
    {
        return atomic::stage(r, &plans[0], cmd);
    }
    let ns = namespace(r);
    let mut ledger = tx.get(STATE, &ns)?.unwrap_or(Value::Null);
    let auth = business::Authority {
        request_id: text(r, "id")?,
        principal: "local-host",
        lease: cmd,
        now_ms: now(),
        permission: business::Permission::Worker,
    };
    let receipt = if rule.batch == service_binding::Batch::Independent {
        let mut items = vec![];
        for plan in &plans {
            let token = hash(&(auth.request_id, "plan", &plan["spec"]["key"]));
            items.push(business::apply(&mut ledger, &auth, &token, plan)?);
        }
        json!({"kind":"transaction","items":items})
    } else {
        business::apply(&mut ledger, &auth, cmd, &plans[0])?
    };
    tx.put(STATE, &ns, &ledger)?;
    // Local development has no production dispatch credentials. Keep the
    // planned operation open. In particular never synthesize an acknowledgement.
    r["transaction_scope"] = json!(ns);
    transition::awaits_authority(r, "transaction_authorization_required");
    Ok(receipt)
}
fn ledger(tx: &Tx<'_>, r: &Value) -> Result<Option<(String, Value)>> {
    if r["transaction_scope"].is_null() {
        return Ok(None);
    }
    let ns = namespace(r);
    require(r["transaction_scope"] == ns, "事务范围不一致")?;
    let state = tx
        .get(STATE, &ns)?
        .ok_or_else(|| err("storage", "事务记录缺失"))?;
    Ok(Some((ns, state)))
}

pub(super) fn cancel(tx: &Tx<'_>, r: &Value) -> Result<()> {
    if let Some((ns, mut state)) = ledger(tx, r)? {
        business::cancel(&mut state, text(r, "id")?)?;
        tx.put(STATE, &ns, &state)?;
    }
    Ok(())
}
pub(super) fn check_terminal(tx: &Tx<'_>, r: &Value) -> Result<()> {
    if terminal(r) && r["local_group"].is_object() {
        require(r["local_group"]["settled"] == true, "同库原子组未核对")?;
    }
    if terminal(r)
        && let Some((_, state)) = ledger(tx, r)?
    {
        require(
            business::can_finish(&state, text(r, "id")?, text(r, "status")?)?,
            "存在未核对或未结清的事务操作",
        )?;
    }
    Ok(())
}

/// Retain the fingerprint independently of a handler's ephemeral state.
/// Retries and old intents must agree with the same project command identity.
pub(super) fn intent(tx: &Tx<'_>, r: &Value, cmd: &str, effect: &Value) -> Result<()> {
    let row = json!({"request":r["id"],"project":r["project_id"],"step":r["step"],
        "kind":effect["kind"],"effect":hash(effect),"phase":"intent"});
    match tx.get(JOURNAL, cmd)? {
        Some(saved) => require(row == saved, "重放操作与账本不一致"),
        None => tx.put(JOURNAL, cmd, &row),
    }
}

pub(super) fn receipt(tx: &Tx<'_>, r: &Value, cmd: &str, receipt: &Value) -> Result<()> {
    let mut record = tx
        .get(JOURNAL, cmd)?
        .ok_or_else(|| err("storage", "操作意图缺失"))?;
    require(
        record["request"] == r["id"] && record["project"] == r["project_id"],
        "操作所属请求不一致",
    )?;
    record["phase"] = json!("recorded");
    record["receipt_digest"] = json!(hash(receipt));
    tx.put(JOURNAL, cmd, &record)
}

/// Development profiles are operator-owned and never read from the worker
/// directory. A strict service cannot opt itself into a permissive fallback.
pub(super) fn admit(r: &Value, services: &[Value]) -> Result<Value> {
    use devdesk_core::service_runtime::capability;
    let contract = &r["contract"];
    if capability::declaration(contract).is_null() {
        return Ok(Value::Null);
    }
    let inventory = capability::inventory(services, contract)?;
    DomainPackages::preflight_service(r, &inventory)?;
    Ok(json!(hash(&inventory)))
}

pub(super) fn recheck(w: &Workspace, r: &Value) -> Result<()> {
    use devdesk_core::service_runtime::capability;
    if capability::declaration(&r["contract"]).is_null() {
        return Ok(());
    }
    let (digest, _, services) = w
        .domain_packages()?
        .service_catalog(text(r, "project_id")?)?;
    let frozen = if r["digest"] == digest {
        services
    } else {
        let domain = text(r, "service")?
            .rsplit_once('.')
            .map(|(d, _)| d)
            .ok_or_else(invalid)?;
        w.domain_packages()?
            .archived_services(domain, text(r, "digest")?)?
    };
    let pin = admit(r, &frozen)?;
    if pin != r["dependencies_digest"] {
        return Err(err("incompatible_checkpoint", "依赖清单发生变化"));
    }
    Ok(())
}

/// Development-only model port. Never manufacture a model reply from worker
/// data. Consume only operator-recorded inputs for this exact binding.
pub(super) fn frozen_delivery(r: &Value, e: &Value) -> Result<Value> {
    use devdesk_core::service_runtime::capability;
    let profile = DomainPackages::development_profile(r)?;
    let operation = text(e, "operation")?;
    let op = &r["contract"]["operations"][operation];
    let role = text(&op["fixed"], "role")?;
    let binding = &profile["agents"][role];
    let round = capability::round(
        r,
        e,
        binding,
        profile["skills"].get(role).cloned(),
        DomainPackages::validate_service,
    )?;
    let matches = profile["development_receipts"][role]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .filter(|entry| {
            entry["operation"] == operation
                && entry["digest"] == r["digest"]
                && entry["input"] == e["input"]
                && entry["principal"] == binding["principal"]
                && entry["model"] == binding["model"]
                && entry["skill"] == round["skill"]["digest"]
        })
        .collect::<Vec<_>>();
    let [saved] = matches.as_slice() else {
        return Err(err("missing_fact", "没有唯一匹配的冻结模型交付"));
    };
    capability::delivery(&round, &saved["delivery"], DomainPackages::validate_service)
}
