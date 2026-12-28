//! Independent model reservations. A claim may have dispatched a paid
//! inference and remains charged until a recorded turn or explicit review.
use super::*;

/// Whether the package leaves the choice of the model to the deployment.
pub(super) fn chosen(contract: &Value) -> bool {
    !kernel::capability::declaration(contract)["provider_requirements"]["agent"].is_null()
}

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

/// Before one more call leaves: what the gateway has counted has to stay within the reservation.
/// Where it does not, the same estimate is reserved once more, as far as the budget allows.
pub(super) fn cover(c: &Cluster, t: &mut Tx, r: &mut Value) -> Outcome<()> {
    let Some(key) = r["round"]["model_reservation"].as_str() else {
        return Ok(());
    };
    let counted = kernel::turn::counted(&r["round"])["micros"]
        .as_u64()
        .unwrap_or(0);
    let role = text(&r["round"], "role")?;
    let mut account = t.get("agent_budget", role)?;
    let held = account["slots"][key]["charge"]
        .as_u64()
        .ok_or("missing_model_reservation")?;
    let more = r["round"]["provider"]["estimated_micros"]
        .as_u64()
        .ok_or("invalid_budget")?;
    if counted == 0 || counted < held {
        return Ok(());
    }
    // What was used beyond the reservation, and one more estimate for what comes next.
    let more = more.checked_add(counted - held).ok_or("invalid_budget")?;
    let charged = account["charged"].as_u64().unwrap_or(0);
    let budget = c.cfg["agent_providers"][role]["budget_micros"]
        .as_u64()
        .ok_or("invalid_budget")?;
    let next = charged.checked_add(more).ok_or("invalid_budget")?;
    checked(next <= budget, "budget_exceeded")?;
    coordination::capacity(t, &c.cfg, "micros", more)?;
    account["charged"] = json!(next);
    account["slots"][key]["charge"] = json!(held + more);
    t.put("agent_budget", role, &account, None)
}

/// Closes the reservation of a turn. A turn that has provably sent nothing gets it back, and one
/// that has used more than was reserved is charged with what the gateway counted.
pub(super) fn account(t: &mut Tx, r: &mut Value, reason: &str) -> Outcome<()> {
    let round = &r["round"];
    let counted = kernel::turn::counted(round);
    let mut cost = json!({"request":r["id"],"round":round["id"],"turn":round["turn"],
        "selection":round["provider"],"counted":counted,"settled_at":t.now,"reason":reason});
    let Some(key) = round["model_reservation"].as_str() else {
        // Without a budget there is still a record of what was sent.
        if round["recorded"] == true && round["grant"].is_string() {
            let key = hash(&(&round["id"], &round["turn"]));
            t.put("agent_cost", &key, &cost, None)?;
        }
        return Ok(());
    };
    let role = text(round, "role")?;
    let mut account = t.get("agent_budget", role)?;
    let slot = account["slots"]
        .as_object_mut()
        .and_then(|s| s.remove(key))
        .ok_or("missing_model_reservation")?;
    let held = slot["charge"].as_u64().ok_or("invalid_budget")?;
    let used = counted["micros"].as_u64().unwrap_or(0);
    let charge = if kernel::turn::unspent(round) {
        0
    } else {
        held.max(used)
    };
    let charged = account["charged"].as_u64().unwrap_or(0);
    account["charged"] = json!(charged.saturating_sub(held).saturating_add(charge));
    t.put("agent_budget", role, &account, None)?;
    cost["reservation"] = slot;
    cost["charge"] = json!(charge);
    cost["exceeded"] = json!(used > held);
    t.put("agent_cost", key, &cost, None)?;
    r["round"]["model_reservation"] = Value::Null;
    Ok(())
}
