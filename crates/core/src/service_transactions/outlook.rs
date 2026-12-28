//! Whose turn it is while a request with business operations does not wait for one of them: its
//! handler runs, waits for somebody, or has stopped. No open operation is without an answer.
use super::*;
use crate::service_runtime::handling;

pub const PLATFORM: &str = "platform";

/// `None` once the request has ended.
pub fn outlook(r: &Value) -> Option<Value> {
    let step = |op: &str, reason: &str, owner: &str| {
        Some(json!({"op":op,"reason":reason,"owner":owner,"due":null}))
    };
    let status = r["status"].as_str()?;
    match status {
        "completed" | "failed" | "cancelled" => None,
        "waiting_interaction" => step("respond", status, "reviewer"),
        "blocked" => {
            let (reason, owner) = handling::open(r).map_or_else(
                || ("internal".to_owned(), "operator"),
                |open| (open.code, open.party.name()),
            );
            step("review", &reason, owner)
        }
        _ => step("continue", status, PLATFORM),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_that_has_not_ended_always_has_a_next_action_and_an_owner() {
        for (status, error, op, owner) in [
            ("queued", None, "continue", PLATFORM),
            ("running", None, "continue", PLATFORM),
            ("waiting_child", None, "continue", PLATFORM),
            ("waiting_interaction", None, "respond", "reviewer"),
            (
                "blocked",
                Some("lease_losses_exhausted"),
                "review",
                "operator",
            ),
            ("blocked", Some("execution_denied"), "review", "operator"),
            ("blocked", Some("invalid_effect"), "review", "developer"),
            ("blocked", None, "review", "operator"),
        ] {
            let r = json!({"status":status,"error":error.map(|code| json!({"code":code}))});
            let next = outlook(&r).unwrap();
            assert_eq!(
                (&next["op"], &next["owner"]),
                (&json!(op), &json!(owner)),
                "{r}"
            );
            assert!(next["reason"].as_str().is_some_and(|v| !v.is_empty()));
        }
        assert!(outlook(&json!({"status":"failed"})).is_none());
    }
}
