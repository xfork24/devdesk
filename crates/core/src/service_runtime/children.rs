//! The services a request calls: how a step names several at once, when the request goes on, what
//! it learns about each of them, and when it may end. Both hosts take these rules from here. The
//! development Host keeps a child as a request of its own, a cluster inside its parent, see
//! [`private`].
use super::*;

pub mod private;
#[cfg(test)]
mod tests;

/// When the request goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    All,
    First,
}

/// What a `call` or `observe` asks of several children at once.
#[derive(Debug)]
pub struct Group {
    /// Each as the step of its own it could have been.
    pub calls: Vec<Value>,
    pub until: Until,
}

/// `None`: the step names one child, in its own fields.
pub fn group(e: &Value) -> Result<Option<Group>> {
    // Any other effect may have a field of that name.
    let several = matches!(e["kind"].as_str(), Some("call" | "observe"));
    let Some(list) = e.get("calls").filter(|_| several) else {
        return Ok(None);
    };
    let until = match e.get("until").map(Value::as_str) {
        None | Some(Some("all")) => Until::All,
        Some(Some("first")) => Until::First,
        _ => return Err(protocol("until 只能是 all 或 first".into())),
    };
    let own = |key: &&String| !matches!(key.as_str(), "kind" | "calls" | "until");
    if let Some(key) = e.as_object().and_then(|e| e.keys().find(own)) {
        return Err(protocol(format!(
            "带 calls 列表时，{key} 写在列表的每一项里"
        )));
    }
    let list = list.as_array().filter(|list| !list.is_empty());
    let list = list.ok_or_else(|| protocol("calls 须为非空数组".into()))?;
    let mut names = std::collections::BTreeSet::new();
    let mut calls = Vec::with_capacity(list.len());
    for one in list {
        let named = one["call_key"].as_str().filter(|key| !key.is_empty());
        if !named.is_some_and(|key| names.insert(key)) || one["call_revision"].as_u64().is_none() {
            return Err(protocol(
                "calls 的每一项须有互不相同的 call_key 和从 1 开始的 call_revision".into(),
            ));
        }
        let mut one = one.clone();
        one["kind"] = e["kind"].clone();
        calls.push(one);
    }
    Ok(Some(Group { calls, until }))
}

/// What the request keeps while it waits. `alone`: it gets the receipt of a step that names one.
pub fn waits(calls: &[Value], until: Until, alone: bool) -> Value {
    let calls: Vec<_> = calls
        .iter()
        .map(|c| json!({"call_key":c["call_key"],"call_revision":c["call_revision"]}))
        .collect();
    let until = if until == Until::All { "all" } else { "first" };
    let mut join = json!({"calls":calls,"until":until});
    if alone {
        join["alone"] = json!(true);
    }
    join
}

/// The child has ended, or needs its parent to ask a person.
pub fn rests(status: &Value) -> bool {
    status == "waiting_interaction" || ended(status)
}

pub fn ended(status: &Value) -> bool {
    matches!(status.as_str(), Some("completed" | "failed" | "cancelled"))
}

/// `statuses`: of the children in `join`, in its order.
pub fn satisfied(join: &Value, statuses: &[Value]) -> bool {
    if join["until"] == "first" {
        statuses.iter().any(rests)
    } else {
        statuses.iter().all(rests)
    }
}

/// Adds why a child failed to what its parent learns.
pub fn reason(view: &mut Value, error: &Value) {
    if error["code"].is_string() {
        view["error_code"] = error["code"].clone();
        view["error_message"] = error["message"].clone();
        if error["handler_code"].is_string() {
            view["handler_code"] = error["handler_code"].clone();
        }
    }
}

/// One child in the receipt of a step that named several: the same fields on both hosts. The
/// result comes with `adopt`.
pub fn listed(view: &Value) -> Value {
    let mut one = json!({"call_key":view["call_key"],"call_revision":view["call_revision"],
        "status":view["status"],"interaction":view["interaction"],"error_code":view["error_code"],
        "files":view["files"].as_array().cloned().unwrap_or_default()});
    for key in ["error_message", "handler_code"] {
        if let Some(told) = view.get(key) {
            one[key] = told.clone();
        }
    }
    one
}

/// Whether a key may be used for a new call: the first is number 1, a later one takes the place
/// of one that has ended. `prior`: the last call under this key, and whether it has.
pub fn revises(prior: Option<(&Value, bool)>, revision: &Value) -> Result<()> {
    let (expected, ended) = match prior {
        Some((call, ended)) => (call["call_revision"].as_u64().unwrap_or(0) + 1, ended),
        None => (1, true),
    };
    if revision.as_u64() == Some(expected) && ended {
        return Ok(());
    }
    Err(protocol(if prior.is_some() {
        "须在上一修订结束后递增".into()
    } else {
        "调用须从第一版开始".into()
    }))
}

/// Whether the parent may complete: every call has ended, and each one it needs was adopted, or
/// a later one under its key was.
pub fn concluded(calls: &[(&Value, bool)]) -> bool {
    calls.iter().all(|(call, ended)| {
        *ended
            && (call["required"] == false
                || call["adopted"] == true
                || calls.iter().any(|(later, _)| {
                    later["call_key"] == call["call_key"]
                        && later["call_revision"].as_u64() > call["call_revision"].as_u64()
                        && later["adopted"] == true
                }))
    })
}
