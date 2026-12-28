//! The open question of a request with signed business operations. `saga_next` says what comes
//! next; here stands who has to act and how. A step the platform takes itself asks nobody.
use super::*;

/// Reasons of `service_transactions::saga` that wait for a decision, and the platform's wording.
const REVIEWS: &[(&str, &[Move], &str)] = &[
    (
        "undo_refused",
        &[Move::ReplaceUndo, Move::AcceptResidual],
        "逆向操作被拒绝或已过期，需要重新授权一笔，或注明残留金额后结案",
    ),
    (
        "manual_undo",
        &[Move::ReplaceUndo, Move::AcceptResidual],
        "契约规定这项操作的逆向由人工决定",
    ),
    (
        "irreversible",
        &[Move::AcceptResidual],
        "操作已经生效且不可逆，需要注明残留后结案",
    ),
    (
        "undo_window_closed",
        &[Move::AcceptResidual],
        "目标承诺的可逆期已过，需要注明残留后结案",
    ),
    (
        "residual_obligation",
        &[Move::AcceptResidual],
        "余额已被后续操作占用，需要注明残留后结案",
    ),
    (
        "disputed_evidence",
        &[Move::AcceptResidual],
        "目标给出了互相矛盾的回执，等待与目标核对",
    ),
];

struct Found {
    party: Party,
    moves: &'static [Move],
    retrying: bool,
    message: Option<&'static str>,
}

fn found(next: &Value, closing: bool) -> Option<Found> {
    let reason = next["reason"].as_str().unwrap_or_default();
    let asks = |moves, message| Found {
        party: Party::Counterparty,
        moves,
        retrying: false,
        message: Some(message),
    };
    match next["op"].as_str()? {
        "approve" if closing => Some(asks(
            &[Move::Approve, Move::Reject],
            "逆向操作等待审批人批准",
        )),
        "approve" => Some(asks(
            &[Move::Approve, Move::Reject, Move::Cancel],
            "业务操作等待审批人批准",
        )),
        "review" => Some(match REVIEWS.iter().find(|(code, ..)| *code == reason) {
            // The stop comes first: nothing may be left outside while the request still runs.
            Some((_, _, message)) if !closing => asks(&[Move::Cancel], message),
            Some((_, moves, message)) => asks(moves, message),
            None => Found {
                party: Party::Operator,
                moves: if closing {
                    &[Move::Resume]
                } else {
                    &[Move::Resume, Move::Cancel]
                },
                // Most of these causes go away without anybody touching the request.
                retrying: next["due"].is_u64(),
                message: None,
            },
        }),
        // The platform keeps asking. An observer may bring the target's receipt first.
        "probe" if next["escalated"] == true => Some(Found {
            party: Party::Counterparty,
            moves: if closing {
                &[Move::SubmitEvidence, Move::ExtendProbes]
            } else {
                &[Move::SubmitEvidence, Move::ExtendProbes, Move::Cancel]
            },
            retrying: true,
            message: Some(if reason == "result_missing" {
                "操作已在目标方生效，仍缺少回执正文，平台按较低频率继续查询"
            } else {
                "目标方没有给出明确结果，平台按较低频率继续查询，不会重发"
            }),
        }),
        _ => None,
    }
}

/// Operations no driver takes care of: those the operator's own program carries out, and an
/// entry disputed after its request had ended.
pub(super) fn outside(r: &Value) -> Option<Handling> {
    let ended = matches!(
        r["status"].as_str(),
        Some("completed" | "failed" | "cancelled")
    );
    let (code, moves, message): (_, &'static [Move], _) = if ended && r["tx_discrepancy"] == true {
        (
            "entry_disputed",
            &[Move::Correction],
            "请求结束后目标给出了矛盾的回执，结果不变，需要指定责任人与目标核对",
        )
    } else if r["status"] == "cancelling"
        && r["has_transactions"] == true
        && !r["saga_order"].is_array()
    {
        (
            "undo_pending",
            &[Move::Transaction, Move::AcceptResidual],
            "已停止正向操作，等待执行方逐项核清或撤回已生效的部分",
        )
    } else {
        return None;
    };
    Some(Handling {
        code: code.into(),
        party: Party::Counterparty,
        moves,
        retrying: false,
        message: Some(message),
        operation: Value::Null,
    })
}

/// `None` where the request holds no signed operation. The inner `None`: the platform goes on.
pub(super) fn open(r: &Value) -> Option<Option<Handling>> {
    let next = &r["saga_next"];
    if !r["saga_order"].is_array() || !next.is_object() {
        return None;
    }
    let closing = r["status"] == "cancelling";
    if !closing && !(r["status"] == "blocked" && r["pending_transactions"].is_array()) {
        return None;
    }
    Some(found(next, closing).map(|open| Handling {
        code: next["reason"].as_str().unwrap_or("internal").into(),
        party: open.party,
        moves: open.moves,
        retrying: open.retrying,
        message: open.message,
        operation: json!({"key":next["key"],"owner":next["owner"],"due":next["due"],
            "residual":next["residual"]}),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(status: &str, op: &str, reason: &str) -> Value {
        json!({"status":status,"saga_order":["k"],"pending_transactions":[{}],
            "saga_next":{"op":op,"reason":reason,"key":"k","owner":"order-team"}})
    }

    #[test]
    fn every_question_of_a_business_operation_has_somebody_and_something_to_do() {
        for status in ["blocked", "cancelling"] {
            for (reason, ..) in REVIEWS {
                let seen = shown(&request(status, "review", reason), false);
                assert_eq!(seen["responsible"], "counterparty", "{reason}");
                assert_eq!(seen["operation"]["owner"], "order-team");
                assert!(!seen["actions"].as_array().unwrap().is_empty(), "{reason}");
            }
            let seen = shown(&request(status, "review", "binding_changed"), false);
            assert_eq!(seen["responsible"], "operator");
            assert_eq!(seen["actions"][0]["action"], "resume");
            assert!(super::super::open(&request(status, "permit", "authorized")).is_none());
        }
        let mut open = request("blocked", "probe", "outcome_unconfirmed");
        assert!(super::super::open(&open).is_none());
        open["saga_next"]["escalated"] = json!(true);
        let seen = shown(&open, false);
        assert_eq!(seen["responsible"], "counterparty");
        assert_eq!(seen["retrying"], true);
        assert_eq!(seen["actions"][0]["action"], "submit_evidence");
        let ended = json!({"status":"completed","tx_discrepancy":true});
        assert_eq!(shown(&ended, false)["actions"][0]["action"], "correction");
        let manual = json!({"status":"cancelling","has_transactions":true});
        assert_eq!(shown(&manual, false)["code"], "undo_pending");
        let seen = shown(&request("cancelling", "review", "undo_refused"), false);
        let names: Vec<_> = seen["actions"].as_array().unwrap().iter().collect();
        assert_eq!(names[0]["action"], "replace_undo");
        assert_eq!(names[1]["method"], "service.resolve");
        let seen = shown(
            &request("cancelling", "approve", "approval_required"),
            false,
        );
        assert_eq!(
            (&seen["actions"][0]["role"], &seen["actions"][0]["method"]),
            (&json!("approver"), &json!("service.transaction"))
        );
    }
}
