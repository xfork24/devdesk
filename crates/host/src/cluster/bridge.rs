//! The harness receives an opaque grant, never a transaction credential.
//! A tool name resolves only to the current round's frozen input or to a write that the operator
//! has defined. The model supplies parameters, and the definition alone says what they can mean:
//! no resource, address, command or quantity outside of it can be named. `kernel::tool` holds
//! these rules, this file gives them the round, the ledger and the clock of one transaction.
use super::*;
use devdesk_core::service_transactions::{self as tx, Authority, Permission};
use kernel::tool::{Tool, calls};

/// Every tool of every role, before the deployment does anything with it.
pub(super) fn definitions(cfg: &Value) -> Outcome<()> {
    for (role, binding) in cfg["agents"].as_object().into_iter().flatten() {
        for (name, value) in binding["tools"].as_object().into_iter().flatten() {
            kernel::tool::check(
                value,
                &cfg["agent_inventory"],
                DomainPackages::usable_schema,
            )
            .map_err(|e| format!("{}: agents.{role}.tools.{name}: {}", e.code, e.message))?;
        }
    }
    Ok(())
}

/// A refusal the caller can act on needs more than its code.
fn explained(error: devdesk_domain::Error) -> String {
    format!("{}: {}", error.code, error.message)
}

/// The round is the one the caller means, and it is bound to what the deployment says today.
fn current(c: &Cluster, r: &Value, p: &Value) -> Outcome<()> {
    let round = &r["round"];
    checked(
        r["status"] == "waiting_agent"
            && r["id"] == p["request_id"]
            && round["id"] == p["round_id"]
            && round["binding"] == c.cfg["agents"][text(round, "role")?],
        "stale",
    )
}

fn live(c: &Cluster, round: &Value, now: u64) -> bool {
    round["generation"] == c.cfg["generation"]
        && round["grant"].is_string()
        && round["until"].as_u64().is_some_and(|u| u > now)
}

/// A person may also decide while nobody holds the round, so an agent that has asked can hand
/// over and be gone for as long as the answer takes. A grant that ran out is reconciled first.
fn scope(c: &Cluster, r: &Value, p: &Value, now: u64, deciding: bool) -> Outcome<()> {
    current(c, r, p)?;
    let round = &r["round"];
    checked(
        live(c, round, now) || (deciding && round["grant"].is_null()),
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
        lease: "",
        now_ms: t.now,
    };
    let result = tx::apply(&mut ledger, &authority, key, &command).map_err(|e| e.code)?;
    t.put("meta", "transactions", &ledger, None)?;
    Ok(result)
}

fn provision(c: &Cluster, t: &mut Tx, r: &Value, principal: &str) -> Outcome<Value> {
    let resources = c.cfg["agent_inventory"]
        .as_object()
        .filter(|v| !v.is_empty())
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

/// Whether the approver of this call may still approve.
fn rightful(t: &mut Tx, call: &Value) -> Outcome<bool> {
    if call["state"] != "approved" {
        return Ok(true);
    }
    match authorize(t, &call["approval"]["actor"]) {
        Err(code) if code != "denied" => Err(code),
        known => Ok(known.is_ok()),
    }
}

/// The call as it stands now, under the lock of the ledger if this transaction may write.
fn refreshed(t: &mut Tx, r: &mut Value, id: &str, stock: &Value) -> Outcome<Option<&'static str>> {
    let call = &mut r["round"]["calls"][id];
    let rightful = rightful(t, call)?;
    calls::refresh(call, stock, rightful, t.now).map_err(explained)
}

/// The writes of the current round that `principal` can decide about now.
pub(super) fn awaiting(
    c: &Cluster,
    t: &mut Tx,
    r: &Value,
    principal: &str,
    stock: &mut Option<Value>,
) -> Outcome<Vec<Value>> {
    let round = &r["round"];
    let named = json!({"request_id":r["id"],"round_id":round["id"]});
    if !round["calls"].is_object()
        || scope(c, r, &named, t.now, true).is_err()
        || round["binding"]["principal"] == principal
        || r["owner"] == principal
        || admission::recheck(c, r, t.now).is_err()
    {
        return Ok(vec![]);
    }
    if stock.is_none() {
        *stock = Some(tx::stock(&t.get("meta", "transactions")?).clone());
    }
    let stock = stock.as_ref().ok_or("missing_ledger_read")?;
    let mut copy = r.clone();
    let ids = round["calls"].as_object().into_iter().flatten();
    let mut found = vec![];
    for (id, _) in ids {
        refreshed(t, &mut copy, id, stock)?;
        if copy["round"]["calls"][id]["state"] == "pending" {
            found.push(shown(&copy, id));
        }
    }
    found.sort_by_key(|item| item["since"].as_u64());
    Ok(found)
}

/// What an approver sees of a call. The input of the turn is not part of it.
fn shown(r: &Value, id: &str) -> Value {
    let round = &r["round"];
    let call = &round["calls"][id];
    let name = &call["tool"];
    let tool = &round["binding"]["tools"][name.as_str().unwrap_or_default()];
    let fields = call["parameters"].as_object().into_iter().flatten();
    let parameters: Vec<_> = fields
        .filter(|(key, _)| tool["reason"] != **key)
        .map(|(key, value)| {
            json!({"name":key,"title":tool["parameters"]["properties"][key]["title"],"value":value})
        })
        .collect();
    let obstacle = calls::obstacle(call);
    let decisions: &[&str] = if obstacle.is_some() {
        &["reject"]
    } else {
        &["approve", "reject"]
    };
    let digest = calls::subject(r, id)["digest"].take();
    json!({"kind":"tool","request_id":r["id"],"round_id":round["id"],"key":id,"call":id,
        "version":digest,"digest":digest,"revision":call["revision"],"tool":name,
        "description":tool["description"],"parameters":parameters,"reason":call["reason"],
        "changes":call["changes"],"earlier":call["earlier"],"agent":round["role"],
        "agent_principal":round["binding"]["principal"],"service":r["service"],
        "asked_by":r["owner"],"since":call["asked_at"],"valid_until":round["until"],
        "blocked":obstacle.map(|error| error.code),"decisions":decisions})
}

/// `service.agent.review_tool`, `approve_tool` and `reject_tool`.
fn decide(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    actor: &Value,
    method: &str,
    p: &Value,
) -> Outcome<Value> {
    let id = text(p, "call")?;
    checked(r["round"]["calls"][id].is_object(), "not_found")?;
    let ledger = t.get("meta", "transactions")?;
    refreshed(t, r, id, tx::stock(&ledger))?;
    if method == "service.agent.review_tool" {
        let mut seen = calls::subject(r, id);
        for field in ["state", "earlier", "reason"] {
            seen[field] = r["round"]["calls"][id][field].clone();
        }
        return Ok(seen);
    }
    let refusing = method == "service.agent.reject_tool";
    let reason = refusing.then(|| text(p, "reason")).transpose()?;
    let (made, new) =
        calls::decide(r, id, &p["digest"], credential(actor), reason, t.now).map_err(explained)?;
    if new {
        let event = if refusing {
            "tool.rejected"
        } else {
            "tool.approved"
        };
        c.save(t, r, event, None)?;
        let action = if refusing {
            "reject_tool"
        } else {
            "approve_tool"
        };
        let about = json!({"request_id":r["id"],"reason":reason,
            "detail":{"call":id,"digest":p["digest"]}});
        audit::note(t, audit::Kind::Decision, action, actor, about)?;
    }
    Ok(made)
}

/// The frozen input of the round.
fn read(c: &Cluster, t: &mut Tx, r: &mut Value, tool: &str, given: &Value) -> Outcome<Value> {
    if *given != json!({}) {
        return Err(format!("invalid_tool_parameters: {tool} 不接受参数"));
    }
    let old = &r["round"]["tool_receipts"][tool];
    if !old.is_null() {
        return Ok(old.clone());
    }
    let value = r["round"]["input"].clone();
    let logical = hash(&(&r["id"], &r["round"]["id"], tool));
    let receipt = json!({"logical_id":logical,"tool":tool,"round_id":r["round"]["id"],
        "result_digest":hash(&value),"result":value,
        "principal":r["round"]["binding"]["principal"],"at":t.now});
    r["round"]["tool_receipts"][tool] = receipt.clone();
    c.save(t, r, "tool.committed", None)?;
    Ok(receipt)
}

/// Asks for a write, or carries out the one that was approved. The same parameters are the same
/// call, so another command, instance or turn finds what became of the first one.
fn write(
    c: &Cluster,
    t: &mut Tx,
    r: &mut Value,
    p: &Value,
    name: &str,
    given: &Value,
) -> Outcome<Value> {
    let tool = Tool::read(&r["round"]["binding"]["tools"][name]).map_err(explained)?;
    let moves = tool
        .moves(given, DomainPackages::validate_service)
        .map_err(explained)?;
    if given.to_string().contains(text(p, "grant")?) {
        return Err("invalid_tool_parameters: 参数不能包含本轮授权".into());
    }
    let id = calls::identity(r, name, &tool, given);
    let known = &r["round"]["calls"][&id];
    if matches!(known["state"].as_str(), Some("committed" | "rejected")) {
        return Ok(calls::answer(&id, known));
    }
    let ledger = t.get("meta", "transactions")?;
    let stock = tx::stock(&ledger);
    let (_, new) = calls::propose(r, name, &tool, given, moves, stock, t.now).map_err(explained)?;
    if new {
        c.save(t, r, "tool.proposed", None)?;
    } else if refreshed(t, r, &id, stock)?.is_some() {
        c.save(t, r, "tool.approval_void", None)?;
    } else if r["round"]["calls"][&id]["state"] == "approved" {
        commit(c, t, r, &id)?;
    }
    Ok(calls::answer(&id, &r["round"]["calls"][&id]))
}

fn commit(c: &Cluster, t: &mut Tx, r: &mut Value, id: &str) -> Outcome<()> {
    let call = r["round"]["calls"][id].clone();
    let approval = &call["approval"];
    // What was approved is what is written, down to the revision of the question.
    checked(
        calls::subject(r, id)["digest"] == approval["digest"],
        "approval_required",
    )?;
    let logical = hash(&(id, &call["revision"]));
    let command = calls::write(&call).map_err(explained)?;
    let value = apply(t, r, text(approval, "principal")?, &logical, command)?;
    r["undo"] = calls::remember(&r["undo"], &call["changes"]).map_err(explained)?;
    let receipt = json!({"status":"committed","call":id,"logical_id":logical,"tool":call["tool"],
        "parameters":call["parameters"],"round_id":r["round"]["id"],"result_digest":hash(&value),
        "result":value,"principal":r["round"]["binding"]["principal"],"at":t.now});
    calls::commit(&mut r["round"]["calls"][id], &receipt);
    c.save(t, r, "tool.committed", None)
}

fn execute(c: &Cluster, t: &mut Tx, r: &mut Value, p: &Value) -> Outcome<Value> {
    let name = text(p, "tool")?;
    let rule = &r["round"]["binding"]["tools"][name];
    checked(rule.is_object(), "denied")?;
    let writes = kernel::tool::writes(rule);
    let none = json!({});
    let given = p.get("parameters").unwrap_or(&none);
    let key = hash(&(&r["id"], &r["round"]["id"], text(p, "command_id")?));
    let signature = hash(&(name, given));
    let old = t.get("tool_command", &key)?;
    checked(
        old.is_null() || old["signature"] == signature,
        "idempotency_conflict",
    )?;
    let result = if writes {
        write(c, t, r, p, name, given)?
    } else {
        read(c, t, r, name, given)?
    };
    if old.is_null() {
        t.put("tool_command", &key, &json!({"signature":signature}), None)?;
    }
    Ok(result)
}

/// What a claim tells the harness: every tool with the schema its calls are checked with, and
/// what has become of the writes that were asked for in this round.
pub(super) fn offer(round: &Value) -> Value {
    let tools = round["binding"]["tools"].as_object().into_iter().flatten();
    let made = round["calls"].as_object().into_iter().flatten();
    let written = made
        .clone()
        .filter(|(_, call)| call["state"] == "committed")
        .filter_map(|(_, call)| call["tool"].as_str());
    let used: std::collections::BTreeSet<_> = round["tool_receipts"]
        .as_object()
        .into_iter()
        .flat_map(|items| items.keys().map(String::as_str))
        .chain(written)
        .collect();
    json!({"tools":used,
        "tool_definitions":tools.map(|(n, v)| kernel::tool::described(n, v)).collect::<Vec<_>>(),
        "tool_calls":made.map(|(id, call)| calls::answer(id, call)).collect::<Vec<_>>()})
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
    let (needed, fields): (_, &[&str]) = match method {
        "service.agent.provision" => ("admin", &[]),
        "service.agent.tool" => ("agent", &["tool", "parameters", "grant"]),
        "service.agent.review_tool" => ("approver", &["call"]),
        "service.agent.approve_tool" => ("approver", &["call", "digest"]),
        "service.agent.reject_tool" => ("approver", &["call", "digest", "reason"]),
        _ => return Err("denied".into()),
    };
    checked(role == needed, "denied")?;
    scope(c, r, p, t.now, role == "approver")?;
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
    let common = [
        "request_id",
        "round_id",
        "project_id",
        "service",
        "version",
        "command_id",
    ];
    let known = |key: &str| common.contains(&key) || fields.contains(&key);
    checked(
        p.as_object()
            .is_some_and(|obj| obj.keys().all(|k| known(k))),
        "invalid_params",
    )?;
    match role {
        "admin" => provision(c, t, r, principal),
        "agent" => execute(c, t, r, p),
        _ => decide(c, t, r, a, method, p),
    }
}
