//! The harness receives an opaque grant, never a transaction credential.
//! A tool name resolves only to the current round's frozen input or an exact
//! operator-defined atomic adjustment. Input, addresses, files and commands
//! supplied by the model cannot become a write template.
use super::*;
use devdesk_core::service_transactions::{self as tx, Authority, Permission};

fn scope(c: &Cluster, r: &Value, p: &Value, now: u64) -> Outcome<()> {
    let round = &r["round"];
    checked(
        r["status"] == "waiting_agent"
            && r["id"] == p["request_id"]
            && round["id"] == p["round_id"]
            && round["binding"] == c.cfg["agents"][text(round, "role")?]
            && round["generation"] == c.cfg["generation"]
            && round["grant"].is_string()
            && round["until"].as_u64().is_some_and(|u| u > now),
        "stale",
    )
}

// The adapter, not the agent, is the trusted R3 administrator. The public
// protocol never accepts a transaction command or a target resource name.
fn apply(t: &mut Tx, r: &Value, principal: &str, key: &str, command: Value) -> Outcome<Value> {
    let mut ledger = t.get("meta", "transactions")?;
    let authority = Authority {
        request_id: text(r, "id")?,
        principal,
        permission: Permission::Admin,
        lease: text(&r["round"], "grant")?,
        now_ms: t.now,
    };
    let result = tx::apply(&mut ledger, &authority, key, &command).map_err(|e| e.code)?;
    t.put("meta", "transactions", &ledger, None)?;
    Ok(result)
}

fn provision(c: &Cluster, t: &mut Tx, r: &Value, principal: &str) -> Outcome<Value> {
    let resources = c.cfg["agent_inventory"]
        .as_object()
        .filter(|v| !v.is_empty() && v.len() <= 64)
        .ok_or("denied")?;
    let mut defined = json!({});
    for (name, capacity) in resources {
        let key = hash(&("agent.inventory", name));
        defined[name] = apply(
            t,
            r,
            principal,
            &key,
            json!({"kind":"define","resource":name,"capacity":capacity}),
        )?;
    }
    Ok(defined)
}

fn proposal(r: &Value, tool: &str, rule: &Value) -> Outcome<Value> {
    checked(
        rule["kind"] == "atomic"
            && rule["changes"]
                .as_array()
                .is_some_and(|v| !v.is_empty() && v.len() <= 64),
        "denied",
    )?;
    let round = &r["round"];
    let subject = json!({
        "request_id":r["id"],"project_id":r["project_id"],"service":r["service"],
        "version":r["version"],"package":r["digest"],"round_id":round["id"],
        "generation":round["generation"],"role":round["role"],
        "turn":round["turn"],"grant_digest":hash(&round["grant"]),
        "principal":round["binding"]["principal"],"input_digest":hash(&round["input"]),
        "until":round["until"],"tool":tool,"changes":rule["changes"]
    });
    Ok(json!({"subject":subject,"digest":hash(&subject)}))
}

/// The adjustments of the current turn that `principal` can approve now.
pub(super) fn awaiting(c: &Cluster, r: &Value, principal: &str, now: u64) -> Vec<Value> {
    let round = &r["round"];
    let named = json!({"request_id":r["id"],"round_id":round["id"]});
    if scope(c, r, &named, now).is_err()
        || round["binding"]["principal"] == principal
        || r["owner"] == principal
        || admission::recheck(c, r, now).is_err()
    {
        return vec![];
    }
    let tools = round["binding"]["tools"].as_object().into_iter().flatten();
    tools
        .filter(|(tool, _)| {
            round["approvals"][*tool].is_null() && round["tool_receipts"][*tool].is_null()
        })
        .filter_map(|(tool, rule)| Some((tool, rule, proposal(r, tool, rule).ok()?)))
        .map(|(tool, rule, plan)| {
            json!({"kind":"tool","request_id":r["id"],"key":format!("{}/{tool}", round["id"]),
                "version":plan["digest"],"digest":plan["digest"],"round_id":round["id"],
                "tool":tool,"changes":rule["changes"],"agent":round["role"],
                "service":r["service"],"asked_by":r["owner"],"since":r["progress_at"],
                "valid_until":round["until"],"decisions":["approve"]})
        })
        .collect()
}

fn approve(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    actor: &Value,
    p: &Value,
    tool: &str,
    plan: &Value,
) -> Outcome<Value> {
    checked(p["digest"] == plan["digest"], "approval_mismatch")?;
    let approval = json!({"actor":credential(actor),"digest":plan["digest"],"principal":actor["principal"],"until":r["round"]["until"]});
    let old = &r["round"]["approvals"][tool];
    if !old.is_null() {
        checked(*old == approval, "approval_conflict")?;
        return Ok(approval);
    }
    r["round"]["approvals"][tool] = approval.clone();
    c.save(t, r, "tool.approved", None)?;
    Ok(approval)
}

fn execute(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    p: &Value,
    tool: &str,
    rule: &Value,
) -> Outcome<Value> {
    let key = hash(&(&r["id"], &r["round"]["id"], text(p, "command_id")?));
    let logical = hash(&(&r["id"], &r["round"]["id"], tool));
    let signature = hash(&(tool, rule));
    let old = t.get("tool_command", &key)?;
    checked(
        old.is_null() || old["signature"] == signature,
        "idempotency_conflict",
    )?;
    let old = &r["round"]["tool_receipts"][tool];
    let result = if old.is_null() {
        let value = match text(rule, "kind")? {
            "input" => r["round"]["input"].clone(),
            "atomic" => {
                let plan = proposal(r, tool, rule)?;
                let approval = &r["round"]["approvals"][tool];
                checked(
                    approval["digest"] == plan["digest"]
                        && approval["until"].as_u64().is_some_and(|u| u > t.now),
                    "approval_required",
                )?;
                authorize(t, &approval["actor"]).map_err(|_| "approval_revoked")?;
                apply(
                    t,
                    r,
                    text(approval, "principal")?,
                    &logical,
                    json!({"kind":"atomic","changes":rule["changes"]}),
                )?
            }
            _ => return Err("denied".into()),
        };
        if rule["kind"] == "atomic" {
            rollback::record(r, rule, &value)?;
        }
        let receipt = json!({"logical_id":logical,"tool":tool,"round_id":r["round"]["id"],"result":value,
            "result_digest":hash(&value),"principal":r["round"]["binding"]["principal"],"at":t.now});
        r["round"]["tool_receipts"][tool] = receipt.clone();
        c.save(t, r, "tool.committed", None)?;
        receipt
    } else {
        old.clone()
    };
    t.put("tool_command", &key, &json!({"signature":signature}), None)?;
    Ok(result)
}

/// Called inside agent::handle's request transaction, before legacy delivery
/// replay. Even a read receipt requires a live matching grant and generation.
pub(super) fn handle(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    a: &Value,
    method: &str,
    p: &Value,
) -> Outcome<Value> {
    let principal = text(a, "principal")?;
    let role = text(a, "role")?;
    let permitted = match method {
        "service.agent.provision" => role == "admin",
        "service.agent.review_tool" | "service.agent.approve_tool" => role == "approver",
        "service.agent.tool" => role == "agent",
        _ => false,
    };
    checked(permitted, "denied")?;
    scope(c, r, p, t.now)?;
    let agent = text(&r["round"]["binding"], "principal")?;
    if role == "agent" {
        checked(
            principal == agent
                && r["round"]["actor"] == credential(a)
                && r["round"]["grant"] == hash(&text(p, "grant")?),
            "denied",
        )?;
    } else {
        checked(principal != agent && r["owner"] != principal, "denied")?;
    }
    checked(
        p.as_object().is_some_and(|obj| {
            obj.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "request_id"
                        | "round_id"
                        | "project_id"
                        | "service"
                        | "version"
                        | "command_id"
                        | "tool"
                ) || (k == "grant" && role == "agent")
                    || (k == "digest" && method == "service.agent.approve_tool")
            })
        }),
        "invalid_params",
    )?;
    if method == "service.agent.provision" {
        return provision(c, t, r, principal);
    }
    let tool = text(p, "tool")?;
    let rule = r["round"]["binding"]["tools"][tool].clone();
    checked(rule.is_object(), "denied")?;
    if role == "agent" {
        return execute(c, t, r, p, tool, &rule);
    }
    let plan = proposal(r, tool, &rule)?;
    if method == "service.agent.review_tool" {
        return Ok(plan);
    }
    approve(c, t, r, a, p, tool, &plan)
}
