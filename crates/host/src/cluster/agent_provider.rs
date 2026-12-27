//! Independent model reservations. A claim may have dispatched a paid
//! inference and remains charged until a recorded turn or explicit review.
use super::*;

fn policy<'a>(
    cfg: &'a Value,
    contract: &'a Value,
    role: &str,
) -> Outcome<Option<(&'a Value, &'a Value)>> {
    let requirements = &kernel::capability::declaration(contract)["provider_requirements"]["agent"];
    if requirements.is_null() {
        return Ok(None);
    }
    checked(
        requirements["contract"] == "agent/1",
        "invalid_agent_contract",
    )?;
    let rule = &cfg["agent_providers"][role];
    checked(
        rule["candidates"].is_array() && rule["budget_micros"].is_u64(),
        "missing_agent_provider",
    )?;
    Ok(Some((requirements, rule)))
}

fn choose(
    contract: &Value,
    requirements: &Value,
    rule: &Value,
    account: &Value,
    now: u64,
) -> Outcome<Value> {
    let remaining = rule["budget_micros"]
        .as_u64()
        .ok_or("invalid_budget")?
        .saturating_sub(account["charged"].as_u64().unwrap_or(0));
    let mut rows = rule["candidates"]
        .as_array()
        .ok_or("missing_agent_provider")?
        .clone();
    let allowed = &kernel::capability::declaration(contract)["models"];
    for row in &mut rows {
        let provider = hash(&(&row["provider"], &row["revision"], &row["model"]));
        let held = account["slots"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
            .filter(|v| v["provider"] == provider)
            .count();
        row["available"] = json!(
            row["available"]
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(held as u64)
        );
        if !allowed
            .as_array()
            .is_some_and(|a| a.contains(&row["model"]))
            || row["authorized"] != true
        {
            row["authorized"] = json!(false)
        }
    }
    kernel::provider::select(requirements, &rows, remaining, 1, now / 1000).map_err(|e| e.code)
}

pub(super) fn preflight(cfg: &Value, contract: &Value, role: &str, now: u64) -> Outcome<()> {
    if let Some((requirements, rule)) = policy(cfg, contract, role)? {
        choose(contract, requirements, rule, &Value::Null, now)?;
    }
    Ok(())
}

pub(super) fn reserve(c: &Cluster, t: &mut Tx, r: &mut Value) -> Outcome<()> {
    let role = text(&r["round"], "role")?;
    let Some((requirements, rule)) = policy(&c.cfg, &r["contract"], role)? else {
        return Ok(());
    };
    let mut account = t.get("agent_budget", role)?;
    let key = hash(&(&r["round"]["id"], &r["round"]["turn"]));
    checked(account["slots"][&key].is_null(), "needs_reconciliation")?;
    let decision = choose(&r["contract"], requirements, rule, &account, t.now)?;
    let charge = decision["estimated_micros"]
        .as_u64()
        .ok_or("invalid_budget")?;
    coordination::capacity(t, &c.cfg, "micros", charge)?;
    let provider = hash(&(
        &decision["provider"],
        &decision["revision"],
        &decision["model"],
    ));
    account["charged"] = json!(
        account["charged"]
            .as_u64()
            .unwrap_or(0)
            .checked_add(charge)
            .ok_or("invalid_budget")?
    );
    account["slots"][&key] = json!({"provider":provider,"at":t.now,"charge":charge});
    t.put("agent_budget", role, &account, None)?;
    r["round"]["provider"] = decision;
    r["round"]["model_reservation"] = json!(key);
    Ok(())
}

pub(super) fn account(t: &mut Tx, r: &mut Value, reason: &str) -> Outcome<()> {
    let Some(key) = r["round"]["model_reservation"].as_str() else {
        return Ok(());
    };
    let role = text(&r["round"], "role")?;
    let mut account = t.get("agent_budget", role)?;
    let slot = account["slots"]
        .as_object_mut()
        .and_then(|s| s.remove(key))
        .ok_or("missing_model_reservation")?;
    t.put("agent_budget", role, &account, None)?;
    t.put("agent_cost",key,&json!({"request":r["id"],"round":r["round"]["id"],"turn":r["round"]["turn"],"selection":r["round"]["provider"],"reservation":slot,"settled_at":t.now,"reason":reason}),None)?;
    r["round"]["model_reservation"] = Value::Null;
    Ok(())
}
