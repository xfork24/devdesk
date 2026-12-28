//! One call of a write tool, from the question to the receipt. The changes the approver sees, the
//! digest that is approved and the group the ledger writes are the same record in the round.
//!
//! The revision of a resource is read when the call is made, when it is shown and when it is
//! approved. Between the approval and the write it must not move: if it did, the approval is
//! void and the same call is asked again with new content. Nothing here repeats a write or an
//! approval by itself. A resource only moves by a write that a person has approved, so every new
//! question is paid for by a write that went through, and the questions come to an end.
use super::*;

/// The parts of an approval that end with it.
pub const MOVED: &str = "resource_changed";
pub const REVOKED: &str = "approval_revoked";
pub const TURN_ENDED: &str = "turn_ended";

/// What the same call always has in common, however often it is sent and by whichever instance.
pub fn identity(r: &Value, name: &str, tool: &Tool, parameters: &Value) -> String {
    let essence = tool.essence(parameters);
    hash(&(&r["id"], &r["round"]["id"], name, essence))
}

fn content(moves: impl Iterator<Item = (String, i64)>, stock: &Value) -> Result<Value> {
    let rows: Result<Vec<_>> = moves
        .map(|(resource, delta)| {
            let account = &stock[&resource];
            let (Some(before), Some(revision)) =
                (account["available"].as_u64(), account["revision"].as_u64())
            else {
                return Err(err(
                    "tool_resource_missing",
                    format!("{resource} 还没有建立，由管理员调用 service.agent.provision"),
                ));
            };
            let after = i128::from(before) + i128::from(delta);
            let after = i64::try_from(after).map_err(|_| {
                err(
                    "insufficient_capacity",
                    format!("{resource} 的数量超出范围"),
                )
            })?;
            Ok(
                json!({"resource":resource,"delta":delta,"expected":revision,
                "before":before,"after":after}),
            )
        })
        .collect();
    rows.map(Value::Array)
}

/// The first change that would leave less than nothing.
fn short(changes: &Value) -> Option<devdesk_domain::Error> {
    let rows = changes.as_array()?;
    let row = rows
        .iter()
        .find(|row| row["after"].as_i64().is_some_and(|n| n < 0))?;
    let text = format!(
        "{} 现有 {}，不能改动 {}",
        row["resource"].as_str().unwrap_or_default(),
        row["before"],
        row["delta"]
    );
    Some(err("insufficient_capacity", text))
}

/// A new call, or the one that was made before with the same effect.
pub fn propose(
    r: &mut Value,
    name: &str,
    tool: &Tool,
    parameters: &Value,
    moves: Vec<Move>,
    stock: &Value,
    now: u64,
) -> Result<(String, bool)> {
    let id = identity(r, name, tool, parameters);
    if r["round"]["calls"][&id].is_object() {
        return Ok((id, false));
    }
    let made = r["round"]["calls"].as_object().into_iter().flatten();
    if made.filter(|(_, call)| call["tool"] == name).count() as u64 >= tool.max_calls {
        return Err(err(
            "tool_calls_exhausted",
            format!("这一轮已经用不同参数调用过 {} 次 {name}", tool.max_calls),
        ));
    }
    let changes = content(moves.into_iter().map(|m| (m.resource, m.delta)), stock)?;
    if let Some(error) = short(&changes) {
        return Err(error);
    }
    r["round"]["calls"][&id] = json!({"tool":name,"parameters":parameters,
        "reason":tool.stated(parameters),"state":"pending","revision":1,"changes":changes,
        "asked_at":now,"earlier":[]});
    Ok((id, true))
}

fn void(call: &mut Value, reason: &str, now: u64) {
    let approval = call["approval"].take();
    let over =
        json!({"by":approval["principal"],"at":approval["at"],"ended_at":now,"reason":reason});
    if let Some(earlier) = call["earlier"].as_array_mut() {
        earlier.push(over);
    }
    call["revision"] = json!(call["revision"].as_u64().unwrap_or(0) + 1);
    call["state"] = json!("pending");
    call["asked_at"] = json!(now);
}

/// Brings a call up to date before it is shown, decided or written. An approval that no longer
/// counts is over, and a call that waits shows what it would do now. `rightful`: whether its
/// approver still may approve. Says why an approval has ended.
pub fn refresh(
    call: &mut Value,
    stock: &Value,
    rightful: bool,
    now: u64,
) -> Result<Option<&'static str>> {
    let mut over = None;
    if call["state"] == "approved" {
        let mut rows = call["changes"].as_array().into_iter().flatten();
        let moved = rows.any(|row| {
            stock[row["resource"].as_str().unwrap_or_default()]["revision"] != row["expected"]
        });
        over = if !rightful {
            Some(REVOKED)
        } else {
            moved.then_some(MOVED)
        };
        if let Some(reason) = over {
            void(call, reason, now);
        }
    }
    if call["state"] == "pending" {
        let rows = call["changes"].as_array().cloned().unwrap_or_default();
        let moves = rows
            .iter()
            .filter_map(|row| Some((row["resource"].as_str()?.to_owned(), row["delta"].as_i64()?)));
        call["changes"] = content(moves, stock)?;
    }
    Ok(over)
}

/// An approval belongs to one turn. What was written or refused stays. `awaiting`: the agent left
/// because it waits for a person, so what it asked in this turn may have been approved meanwhile.
/// The next turn is there to use exactly that.
pub fn end_turn(round: &mut Value, awaiting: bool, now: u64) {
    let since = round["claimed_at"].as_u64().unwrap_or(0);
    let calls = round["calls"].as_object_mut();
    for call in calls.into_iter().flat_map(|calls| calls.values_mut()) {
        let awaited = awaiting && call["asked_at"].as_u64().unwrap_or(0) >= since;
        if call["state"] == "approved" && !awaited {
            void(call, TURN_ENDED, now);
        }
    }
}

/// Whether somebody has to decide about a call of this round.
pub fn waiting(round: &Value) -> bool {
    let mut calls = round["calls"].as_object().into_iter().flatten();
    calls.any(|(_, call)| call["state"] == "pending")
}

/// Exactly what an approval stands for.
pub fn subject(r: &Value, id: &str) -> Value {
    let round = &r["round"];
    let call = &round["calls"][id];
    let name = call["tool"].as_str().unwrap_or_default();
    let subject = json!({
        "request_id":r["id"],"project_id":r["project_id"],"service":r["service"],
        "version":r["version"],"package":r["digest"],"round_id":round["id"],
        "role":round["role"],"principal":round["binding"]["principal"],
        "input_digest":hash(&round["input"]),"call":id,"tool":name,
        "definition":hash(&round["binding"]["tools"][name]),"parameters":call["parameters"],
        "revision":call["revision"],"changes":call["changes"]
    });
    json!({"digest":hash(&subject),"subject":subject})
}

/// Why this call cannot be approved as it stands.
pub fn obstacle(call: &Value) -> Option<devdesk_domain::Error> {
    short(&call["changes"])
}

/// `reason`: of a refusal, otherwise nothing. The same decision once more gives the same answer.
pub fn decide(
    r: &mut Value,
    id: &str,
    digest: &Value,
    actor: Value,
    reason: Option<&str>,
    now: u64,
) -> Result<(Value, bool)> {
    let shown = subject(r, id);
    let call = &mut r["round"]["calls"][id];
    let kept = if reason.is_some() {
        "rejection"
    } else {
        "approval"
    };
    if call["state"] != "pending" {
        let made = &call[kept];
        let same = made["digest"] == *digest
            && made["principal"] == actor["principal"]
            && (reason.is_none() || made["reason"].as_str() == reason);
        return if same && made.is_object() {
            Ok((made.clone(), false))
        } else {
            Err(err("approval_conflict", "这一项已经有了决定"))
        };
    }
    if shown["digest"] != *digest {
        return Err(err("approval_mismatch", "内容已经变化，请重新查看"));
    }
    if reason.is_none()
        && let Some(error) = obstacle(call)
    {
        return Err(error);
    }
    let decision = json!({"digest":digest,"principal":actor["principal"],"actor":actor,
        "reason":reason,"at":now});
    call[kept] = decision.clone();
    call["state"] = json!(if reason.is_some() {
        "rejected"
    } else {
        "approved"
    });
    Ok((decision, true))
}

/// The command of an approved call for the ledger, which checks the revisions once more.
pub fn write(call: &Value) -> Result<Value> {
    if call["state"] != "approved" {
        return Err(err("approval_required", "还没有批准"));
    }
    Ok(json!({"kind":"atomic","changes":group(&call["changes"])}))
}

/// Changes as the ledger takes them.
pub fn group(changes: &Value) -> Value {
    let rows = changes.as_array().into_iter().flatten();
    rows.map(
        |row| json!({"resource":row["resource"],"expected":row["expected"],"delta":row["delta"]}),
    )
    .collect()
}

pub fn commit(call: &mut Value, receipt: &Value) {
    call["state"] = json!("committed");
    call["receipt"] = receipt.clone();
}

/// What the agent gets for a call.
pub fn answer(id: &str, call: &Value) -> Value {
    let earlier = call["earlier"].as_array().and_then(|items| items.last());
    let (status, advice) = match call["state"].as_str() {
        Some("committed") => return call["receipt"].clone(),
        Some("rejected") => (
            "rejected",
            "审批人拒绝了这次写入，原因见 reason。没有写入任何内容",
        ),
        Some("approved") => ("approved", "已批准，再次调用后写入"),
        _ => (
            "awaiting_approval",
            "等待审批人决定。之后用同样的参数再次调用",
        ),
    };
    json!({"status":status,"call":id,"tool":call["tool"],"parameters":call["parameters"],
        "revision":call["revision"],"changes":call["changes"],
        "reason":call["rejection"]["reason"],"at":call["rejection"]["at"],
        "asked_again":earlier.map(|past| past["reason"].clone()),"advice":advice})
}

/// What is left to give back of one resource. A request that wrote before tools took parameters
/// kept it together with the revision of that time, and is still owed the same amount.
fn owed(entry: &Value) -> Result<i64> {
    entry
        .as_i64()
        .or_else(|| entry["delta"].as_i64())
        .ok_or_else(|| err("invalid_delta", "无法读出要退回的数量"))
}

/// Takes back exactly what the request has added, whatever others have done to the same
/// resources since. `undo` holds what is left to give back, by resource.
pub fn inverse(undo: &Value, stock: &Value) -> Result<Value> {
    let mut moves = vec![];
    for (resource, entry) in undo.as_object().into_iter().flatten() {
        let delta = owed(entry)?;
        if delta != 0 {
            moves.push((resource.clone(), delta));
        }
    }
    content(moves.into_iter(), stock)
}

/// Adds one written group to what a rollback has to give back.
pub fn remember(undo: &Value, changes: &Value) -> Result<Value> {
    let mut left = undo.as_object().cloned().unwrap_or_default();
    for row in changes.as_array().into_iter().flatten() {
        let resource = row["resource"].as_str().unwrap_or_default();
        let before = left.get(resource).map(owed).transpose()?.unwrap_or(0);
        let after = row["delta"].as_i64().and_then(|n| before.checked_sub(n));
        let after = after.ok_or_else(|| err("invalid_delta", "数量超出范围"))?;
        left.insert(resource.to_owned(), json!(after));
    }
    Ok(Value::Object(left))
}
