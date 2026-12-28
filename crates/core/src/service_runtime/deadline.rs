//! A request's deadline limits work, never a person. It stands still while the
//! request, or work it called, waits for someone to answer, sign or place a
//! first order, and moves on by exactly the time that took.
use super::*;

const SINCE: &str = "person_wait_since";

/// The request itself waits for a person: an open interaction, or a handler
/// that said so for something done outside this request.
pub fn asks(r: &Value) -> bool {
    r["status"] == "waiting_interaction" || (r["status"] == "running" && r["person_wait"] == true)
}

/// `waiting`: whether a person is waited for in this request or below it. It is only asked when
/// the answer matters. An authority that did not decide in time has no such reprieve.
pub fn expired(r: &Value, now: u64, waiting: impl FnOnce() -> Result<bool>) -> Result<bool> {
    let over = |at: &Value| at.as_u64().is_some_and(|at| at <= now);
    if r["status"] == "blocked" && over(&r["transaction_expires"]) {
        return Ok(true);
    }
    Ok(over(&r["deadline"]) && !waiting()?)
}

/// Remembers when a wait began. When it ends the request gets the time back, and the host gives
/// the returned time to everything that called it.
pub fn track(r: &mut Value, now: u64) -> Option<u64> {
    match (asks(r), r[SINCE].as_u64()) {
        (true, None) => {
            r[SINCE] = json!(now);
            None
        }
        (false, Some(since)) => {
            r[SINCE] = Value::Null;
            let waited = now.saturating_sub(since);
            extend(r, waited);
            Some(waited)
        }
        _ => None,
    }
}

pub fn extend(r: &mut Value, waited: u64) {
    if let Some(deadline) = r["deadline"].as_u64() {
        r["deadline"] = json!(deadline.saturating_add(waited));
    }
}
