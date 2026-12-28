//! Whose turn it is with a request, as one word that a list can be filtered by.
use super::*;

/// Everybody `turn` can name.
pub const TURNS: &[&str] = &[
    "requester",
    "reviewer",
    "approver",
    "compensator",
    "operator",
    "developer",
    "counterparty",
    "agent",
    "platform",
];

/// `None` once nobody has anything to do.
pub fn turn(r: &Value) -> Option<&'static str> {
    if let Some(open) = open(r) {
        return Some(if open.moves.contains(&Move::Approve) {
            "approver"
        } else {
            open.party.name()
        });
    }
    match r["status"].as_str()? {
        "completed" | "failed" | "cancelled" => None,
        "waiting_interaction" => {
            let role = r["interaction"]["role"].as_str().unwrap_or_default();
            // A role that only a development Host knows is somebody of the deployment here.
            let known = TURNS[..3].iter().find(|name| **name == role);
            Some(known.copied().unwrap_or("operator"))
        }
        "waiting_agent" if tool::calls::waiting(&r["round"]) => Some("approver"),
        "waiting_agent" => Some("agent"),
        // What an agent has written is only taken back by a person who may do that.
        "cancelling" if r["undo"].is_object() => Some("compensator"),
        // The condition comes from a party outside.
        "waiting_signals" => Some("counterparty"),
        _ => Some("platform"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_open_request_is_somebodys_turn() {
        for (r, who) in [
            (json!({"status":"queued"}), Some("platform")),
            (json!({"status":"completed"}), None),
            (
                json!({"status":"completed","tx_discrepancy":true}),
                Some("counterparty"),
            ),
            (
                json!({"status":"waiting_interaction","interaction":{"role":"reviewer"}}),
                Some("reviewer"),
            ),
            (json!({"status":"waiting_agent"}), Some("agent")),
            (
                json!({"status":"waiting_agent","round":{"calls":{"one":{"state":"pending"}}}}),
                Some("approver"),
            ),
            (
                json!({"status":"blocked","error":{"code":"execution_denied"}}),
                Some("operator"),
            ),
            (
                json!({"status":"blocked","error":{"code":"invalid_effect"}}),
                Some("developer"),
            ),
            (
                json!({"status":"blocked","saga_order":["k"],"pending_transactions":[{}],
                    "saga_next":{"op":"approve","reason":"approval_required"}}),
                Some("approver"),
            ),
            (
                json!({"status":"cancelling","saga_order":["k"],
                    "saga_next":{"op":"review","reason":"undo_refused"}}),
                Some("counterparty"),
            ),
            (
                json!({"status":"cancelling","close_as":"cancelled","undo":{"moves":[]}}),
                Some("compensator"),
            ),
            (json!({"status":"cancelling"}), Some("platform")),
        ] {
            assert_eq!(turn(&r), who, "{r}");
            assert!(who.is_none_or(|who| TURNS.contains(&who)));
        }
    }
}
