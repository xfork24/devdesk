//! What is known about the model calls of one turn of an agent, and who may go on after it was
//! lost.
//!
//! A gateway asks for every model call before it sends the first byte, and only sends with the
//! answer in hand. The question is written into the round while the grant of the turn is live, so
//! once that grant has run out nothing can be added any more. What the round then says is the
//! proof: a turn without a call that may have reached the provider has cost nothing, and a turn
//! whose calls all ended with their answers kept can be taken up where it stood. Everything else
//! stays with a person, because going on might pay a second time.
use super::*;

/// Why a turn was given back without having cost anything, and what the requester reads about it.
/// The platform waits all of them out.
const SETBACKS: &[(&str, &str)] = &[
    (
        "model_rate_limited",
        "模型服务限制了请求频率或用量，没有产生费用，稍后自动重试",
    ),
    (
        "model_unavailable",
        "暂时无法连接模型服务，没有产生费用，稍后自动重试",
    ),
    (
        "model_refused",
        "模型服务拒绝了请求，没有产生费用。请管理员检查凭据、模型名称和额度，之后自动重试",
    ),
    (
        "model_missing",
        "执行端没有配置这个岗位的模型。请管理员补上配置，之后自动重试",
    ),
    (
        "budget_exceeded",
        "岗位的模型预算已经用完。请管理员调整预算，之后自动继续",
    ),
    (
        "executor_failed",
        "执行端没能启动模型容器，没有调用模型，稍后自动重试",
    ),
];
/// The executor ends for reasons of its own, and another one can go on at once.
const STOPPING: &str = "executor_stopping";

/// What the requester reads while a call may have been paid for and nobody knows its end.
pub const UNKNOWN: (&str, &str) = (
    "model_outcome_unknown",
    "一次模型调用的结果不明，可能已经计费，等待管理员核对",
);

fn told((code, message): (&str, &str), step: &Value, repeated: bool) -> Value {
    json!({"code":code,"message":message,"step":step,"kind":"technical","retryable":repeated})
}

/// What a request shows about its last obstacle, in the form of a step that did not go through.
pub fn obstacle(r: &Value) -> Value {
    if count(&r["round"], &["unknown"]) > 0 {
        return told(UNKNOWN, &r["step"], false);
    }
    let code = r["round"]["setback"]["code"].as_str().unwrap_or_default();
    let known = SETBACKS.iter().find(|(name, _)| *name == code);
    known.map_or(Value::Null, |known| told(*known, &r["step"], true))
}

/// What the next turn may start from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proof {
    /// No call can have reached the provider.
    Unspent,
    /// Every call has ended, and what the last one said is kept.
    Kept,
}
impl Proof {
    pub fn name(self) -> &'static str {
        match self {
            Self::Unspent => "no_model_call",
            Self::Kept => "answers_recorded",
        }
    }
}

fn unresolved(text: &str) -> devdesk_domain::Error {
    err("needs_reconciliation", text)
}

fn number(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

fn count(round: &Value, states: &[&str]) -> usize {
    let calls = round["model_calls"].as_object().into_iter().flatten();
    calls
        .filter(|(_, call)| call["state"].as_str().is_some_and(|s| states.contains(&s)))
        .count()
}

/// A new turn. `recorded`: whether its executor asks before every call.
pub fn begin(round: &mut Value, recorded: bool, now: u64) {
    round["recorded"] = json!(recorded);
    round["model_calls"] = json!({});
    round["progress"] = Value::Null;
    round["claimed_at"] = json!(now);
}

/// Notes a call that is about to leave. The same call may ask again, because its first answer can
/// get lost. A second call has to wait for the end of the first.
pub fn send(round: &mut Value, call: &str, now: u64) -> Result<bool> {
    require(round["recorded"] == true, "这一轮没有登记模型调用")?;
    match round["model_calls"][call]["state"].as_str() {
        Some("open") => return Ok(false),
        Some(_) => {
            return Err(err(
                "model_call_ended",
                "这次模型调用已经结束，不能再次发送",
            ));
        }
        None => (),
    }
    if count(round, &["open", "unknown"]) > 0 {
        return Err(err(
            "model_call_open",
            "上一次模型调用的结果还不清楚，不能再发送",
        ));
    }
    round["model_calls"][call] = json!({"state":"open","at":now});
    Ok(true)
}

/// Notes how a call ended: `answered`, `refused` by the provider before it worked, `unsent`, or
/// `unknown`. The same end once more changes nothing.
pub fn settle(round: &mut Value, call: &str, end: &Value, now: u64) -> Result<bool> {
    let state = end["outcome"]
        .as_str()
        .filter(|state| ["answered", "refused", "unsent", "unknown"].contains(state))
        .ok_or_else(|| err("invalid_outcome", "没有这种结果"))?;
    let usage = &end["usage"];
    let fields = usage.as_object().into_iter().flatten();
    for (name, value) in fields {
        let known = ["input", "cached", "output", "micros"].contains(&name.as_str());
        if !known || !(value.is_u64() || value.is_null()) {
            return Err(err("invalid_usage", "用量只包含非负整数"));
        }
    }
    let known = &round["model_calls"][call];
    if known["state"] == state && known["usage"] == *usage {
        return Ok(false);
    }
    if known["state"] != "open" {
        return Err(err("model_call_ended", "这次模型调用没有登记，或已经结束"));
    }
    round["model_calls"][call] = json!({"state":state,"at":known["at"],"ended_at":now,
        "usage":usage,"code":end["code"]});
    if state == "answered" {
        round["setback"] = Value::Null;
    }
    Ok(true)
}

/// Keeps where the turn stands. It covers exactly the calls that have been answered so far.
pub fn keep(round: &mut Value, context: &Value) -> Value {
    let turn = number(&round["turn"]).max(1);
    let digest = json!(hash(&(context, &round["id"], turn)));
    round["progress"] = json!({"turn":turn,"digest":digest,"context":context,
        "calls":count(round, &["answered"])});
    digest
}

/// What the gateway has counted in this turn. `null` where a provider did not say.
pub fn counted(round: &Value) -> Value {
    let calls = || round["model_calls"].as_object().into_iter().flatten();
    let answered = || calls().filter(|(_, call)| call["state"] == "answered");
    let sum = |name: &str| {
        answered()
            .map(|(_, call)| call["usage"][name].as_u64())
            .try_fold(0u64, |sum, n| Some(sum.saturating_add(n?)))
    };
    json!({"sent":count(round, &["open", "unknown", "answered", "refused"]),
        "answered":answered().count(),"refused":count(round, &["refused"]),
        "unknown":count(round, &["open", "unknown"]),
        "input":sum("input"),"cached":sum("cached"),"output":sum("output"),"micros":sum("micros")})
}

/// Whether it is proven that this turn has cost nothing.
pub fn unspent(round: &Value) -> bool {
    round["recorded"] == true && count(round, &["open", "unknown", "answered"]) == 0
}

/// `max_turns` of a position: the first value, the smallest and the largest.
pub const TURNS: (u64, u64, u64) = (8, 1, 32);
/// Whether another turn may follow. Turns that waited for a person or cost nothing do not count.
pub fn another(round: &Value) -> bool {
    let (first, low, high) = TURNS;
    let limit = round["binding"]["max_turns"].as_u64();
    let limit = limit.unwrap_or(first).clamp(low, high);
    number(&round["turn"])
        .max(1)
        .saturating_sub(number(&round["exempt"]))
        < limit
}

pub fn exempt(round: &mut Value) {
    round["exempt"] = json!(number(&round["exempt"]) + 1);
}

/// Whether the agent has asked a person in this turn and nobody has answered.
pub fn asked(round: &Value) -> bool {
    let since = number(&round["claimed_at"]);
    let mut calls = round["calls"].as_object().into_iter().flatten();
    calls.any(|(_, call)| call["state"] == "pending" && number(&call["asked_at"]) >= since)
}

/// The same for an agent that hands over for this one reason: the decision may have come while it
/// was still putting its things away.
pub fn awaited(round: &Value) -> bool {
    let since = number(&round["claimed_at"]);
    let mut calls = round["calls"].as_object().into_iter().flatten();
    calls.any(|(_, call)| {
        matches!(
            call["state"].as_str(),
            Some("pending" | "approved" | "rejected")
        ) && number(&call["asked_at"]) >= since
    })
}

/// What is proven about a turn whose grant has run out.
pub fn lost(round: &Value) -> Result<Proof> {
    if round["recorded"] != true {
        return Err(unresolved(
            "执行端没有逐次登记模型调用，无法证明这一轮是否已经计费",
        ));
    }
    if count(round, &["open", "unknown"]) > 0 {
        return Err(unresolved("有一次模型调用可能已经计费，结果不明"));
    }
    let answered = count(round, &["answered"]);
    let kept = &round["progress"];
    let proof = if answered == 0 {
        Proof::Unspent
    } else if kept["turn"] == number(&round["turn"]).max(1) && kept["calls"] == answered {
        Proof::Kept
    } else {
        return Err(unresolved("模型已经作答并计费，但答复没有保存下来"));
    };
    if !another(round) {
        return Err(unresolved("岗位的轮次已经用完"));
    }
    Ok(proof)
}

/// Leaves the turn behind, with what the next one starts from. Its grant is revoked by the host.
pub fn pass_on(round: &mut Value, proof: Proof) {
    let turn = number(&round["turn"]).max(1);
    let from = match proof {
        Proof::Kept => &round["progress"],
        Proof::Unspent => &round["checkpoint"],
    };
    let context = if from["context"].is_object() {
        from["context"].clone()
    } else {
        json!({})
    };
    let digest = hash(&(&context, &round["id"], turn));
    round["checkpoint"] = json!({"turn":turn,"digest":digest,"context":context,
        "by":proof.name()});
    round["turn"] = json!(turn + 1);
}

/// Puts the round aside until the obstacle may be gone. `after`: what the provider asked for.
pub fn set_back(round: &mut Value, code: &str, message: &str, after: u64, now: u64) -> Result<()> {
    if code == STOPPING {
        round["setback"] = Value::Null;
        return Ok(());
    }
    if !SETBACKS.iter().any(|(name, _)| *name == code) {
        return Err(err("invalid_code", "没有这种退回原因"));
    }
    let times = number(&round["setback"]["times"]) + 1;
    let pause = (5_000u64 << times.min(7)).min(600_000).max(after);
    round["setback"] = json!({"code":code,"message":message,"times":times,"at":now,
        "retry_at":now.saturating_add(pause)});
    Ok(())
}

/// What an executor that looks for work should know about a round.
#[derive(Debug, PartialEq, Eq)]
pub enum Standing {
    /// It can be claimed now.
    Open,
    /// Nothing can happen before this time.
    Until(u64),
    /// The next step is a person's.
    Person,
}

pub fn standing(round: &Value, now: u64) -> Standing {
    if round["grant"].is_string() {
        let until = number(&round["until"]);
        return if until > now {
            Standing::Until(until)
        } else if lost(round).is_ok() {
            Standing::Open
        } else {
            Standing::Person
        };
    }
    if tool::calls::waiting(round) {
        return Standing::Person;
    }
    match round["setback"]["retry_at"].as_u64() {
        Some(at) if at > now => Standing::Until(at),
        _ => Standing::Open,
    }
}

#[cfg(test)]
mod tests;
