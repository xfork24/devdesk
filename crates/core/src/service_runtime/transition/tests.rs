use super::*;

fn request(status: &str) -> Value {
    json!({"id":"r","status":status,"step":3,"revision":8,"wake_at":5,"person_wait":true,
        "watch":"w","interaction":{"interaction_id":"q"}})
}

fn with(status: &str, extra: Value) -> Value {
    let mut r = request(status);
    for (key, value) in extra.as_object().unwrap() {
        r[key] = value.clone();
    }
    r
}

const NOTHING: Open = Open {
    delegate: false,
    ledger: false,
    recognition: false,
};
const ORDERED: Open = Open {
    delegate: false,
    ledger: true,
    recognition: false,
};
const DELEGATED: Open = Open {
    delegate: true,
    ledger: false,
    recognition: false,
};

#[test]
fn a_cancelled_request_is_cancelling_before_it_has_ended() {
    for status in ["queued", "running", "waiting_interaction", "blocked"] {
        let mut r = request(status);
        assert!(cancel(&mut r, "").is_err());
        let question = cancel(&mut r, "alice").unwrap().unwrap();
        assert_eq!(question["interaction_id"], "q");
        assert_eq!(
            (&r["status"], &r["pending"]),
            (&json!("cancelling"), &json!("stopping"))
        );
        assert_eq!(r["cancelled_by"], "alice");
        for key in ["interaction", "wake_at", "person_wait", "watch"] {
            assert!(r[key].is_null(), "{key}");
        }
        assert!(cancel(&mut r, "bob").unwrap().is_none());
        assert!(settled(&mut r, &DELEGATED).is_none());
        assert!(settled(&mut r, &ORDERED).is_none());
        assert_eq!(r["status"], "cancelling");
        let v = settled(&mut r, &NOTHING).unwrap();
        assert_eq!(
            (v.action, v.event.as_str()),
            (Action::Close, "request.cancelled")
        );
        assert_eq!(
            (&r["status"], &r["pending"]),
            (&json!("cancelled"), &Value::Null)
        );
        assert!(cancel(&mut r, "bob").unwrap().is_none());
    }
}

#[test]
fn a_request_that_stood_still_for_an_error_ends_as_cancelled_and_keeps_the_reason() {
    let mut r = with("blocked", json!({"error":{"code":"execution_denied"}}));
    cancel(&mut r, "ops").unwrap();
    let v = settled(&mut r, &NOTHING).unwrap();
    assert_eq!(v.status, Some(Status::Cancelled));
    assert_eq!(r["error"]["code"], "execution_denied");
}

#[test]
fn a_request_stopped_before_this_rule_still_ends() {
    for (extra, expected) in [
        (json!({}), "cancelled"),
        (json!({"error":{"code":"deadline_exceeded"}}), "failed"),
    ] {
        let mut r = with("cancelling", extra);
        settled(&mut r, &NOTHING).unwrap();
        assert_eq!(r["status"], expected);
    }
    let mut r = with("cancelling", json!({"undo":{},"close_as":"failed"}));
    assert_eq!(undone(&mut r).event, "request.failed");
    assert_eq!((&r["status"], &r["undo"]), (&json!("failed"), &Value::Null));
}

#[test]
fn a_failed_step_stops_what_the_request_owns_and_then_ends_as_failed() {
    let refused = coded("domain_service_rejected");
    let mut r = with("running", json!({"undo":{"moves":[]}}));
    let v = decision::record_failure(&mut r, &refused, 1, false);
    assert_eq!(
        (v.action, v.status),
        (Action::Compensate, Some(Status::Cancelling))
    );
    assert_eq!(
        (&r["close_as"], &r["cancelled_by"]),
        (&json!("failed"), &json!(HOST))
    );
    assert!(
        settled(&mut r, &NOTHING).is_none(),
        "a person takes it back first"
    );
    undone(&mut r);
    assert_eq!(r["status"], "failed");

    let mut r = with("running", json!({"has_transactions":true}));
    decision::record_failure(&mut r, &refused, 1, false);
    assert_eq!(
        (&r["tx_abort"], &r["close_as"]),
        (&json!(true), &Value::Null)
    );
    assert_eq!(undone_as(&r, &[]), "failed");
    assert_eq!(
        settled(&mut r, &NOTHING).unwrap().status,
        Some(Status::Failed)
    );
}

#[test]
fn an_end_waits_for_what_is_open() {
    for (status, extra, open, close, abort) in [
        ("cancelled", json!({}), NOTHING, None, false),
        ("completed", json!({"undo":{}}), NOTHING, None, false),
        (
            "cancelled",
            json!({"undo":{}}),
            NOTHING,
            Some("cancelled"),
            false,
        ),
        ("failed", json!({"undo":{}}), NOTHING, Some("failed"), false),
        ("failed", json!({}), DELEGATED, Some("failed"), false),
        ("failed", json!({"undo":{},"result":1}), ORDERED, None, true),
        ("completed", json!({"result":1}), ORDERED, None, false),
        ("cancelled", json!({}), ORDERED, None, false),
    ] {
        let mut r = with(status, extra);
        let held = hold(&mut r, &open);
        let stops = close.is_some() || open.ledger;
        assert_eq!(held.is_some(), stops, "{r}");
        assert_eq!(
            r["status"],
            if stops { "cancelling" } else { status },
            "{r}"
        );
        assert_eq!(r["close_as"].as_str(), close, "{r}");
        assert_eq!(r["tx_abort"] == true, abort, "{r}");
        assert!(!open.ledger || r["result"].is_null(), "{r}");
    }
    for status in ["running", "blocked", "cancelling"] {
        assert!(hold(&mut request(status), &ORDERED).is_none());
    }
}

#[test]
fn a_request_that_keeps_losing_its_node_stands_still_with_its_reason() {
    let mut r = request("running");
    assert!(lease_lost(&mut r, 1, 9).is_none());
    assert_eq!(
        (&r["status"], &r["lease_losses"]),
        (&json!("running"), &json!(1))
    );
    let v = lease_lost(&mut r, 1, 9).unwrap();
    assert_eq!(
        (v.action, v.event.as_str()),
        (Action::Stop, "request.blocked")
    );
    assert_eq!(
        (&r["status"], &r["lease_losses_total"]),
        (&json!("blocked"), &json!(2))
    );
    assert_eq!(r["error"]["code"], "lease_losses_exhausted");
    assert!(r["error"]["message"].as_str().unwrap().contains("失联"));
    assert_eq!(r["decision"]["verdict"]["reason"], "lease_losses_exhausted");
}

#[test]
fn a_package_elsewhere_and_a_changed_binding_only_cost_time() {
    let mut r = request("running");
    for pause in [1_000, 2_000, 4_000, 8_000, 16_000, 32_000, 60_000, 60_000] {
        let v = elsewhere(&mut r, 100);
        assert_eq!((v.action, v.wake_at), (Action::Defer, Some(100 + pause)));
    }
    assert_eq!(r["last_step_error"]["code"], "missing_package");
    assert_eq!(r["last_step_error"]["retryable"], true);
    let mut r = request("running");
    assert_eq!(awaits_binding(&mut r, 100).wake_at, Some(30_100));
    assert_eq!(
        (&r["status"], &r["pending"]),
        (&json!("running"), &json!("binding_stale"))
    );
    assert!(r["step_errors"].is_null());
}

#[test]
fn an_order_waits_blocked_and_a_dispute_never_reopens_an_ended_request() {
    let mut r = request("running");
    awaits_authority(&mut r, "atomic_approval_required");
    assert_eq!(
        (&r["status"], &r["pending"]),
        (&json!("blocked"), &json!("atomic_approval_required"))
    );
    for (status, expected) in [("blocked", "blocked"), ("completed", "completed")] {
        let mut r = request(status);
        assert_eq!(disputed(&mut r, "entry").event, "transaction.disputed");
        assert_eq!(
            (&r["status"], &r["posting_conflict"]),
            (&json!(expected), &json!("entry"))
        );
    }
}

#[test]
fn the_end_of_a_delegate_ends_or_continues_its_caller() {
    let (service, cause) = (json!("peer"), json!({"code":"x"}));
    let done = |stopped, status: &'static str| {
        let status = Box::leak(Box::new(json!(status)));
        let (service, cause) = (&service, &cause);
        Delegate {
            stopped,
            service,
            status,
            cause,
        }
    };
    let mut r = request("waiting_child");
    assert!(delegate_ended(&mut r, &done(false, "completed"), 1).is_none());
    assert_eq!(r["status"], "waiting_child");
    let v = delegate_ended(&mut r, &done(false, "cancelled"), 1).unwrap();
    assert_eq!(
        (v.event.as_str(), &r["status"]),
        ("request.failed", &json!("failed"))
    );
    let error = &r["error"];
    assert_eq!(error["code"], "delegate_not_completed");
    assert_eq!(error["message"], "委托的服务没有完成本请求");
    assert_eq!(
        (&error["service"], &error["status"]),
        (&service, &json!("cancelled"))
    );
    assert_eq!(error["cause"], cause);

    // Whoever lost the permission is stopped, not failed, and keeps the reason.
    let mut r = request("waiting_child");
    let v = withdrawn(&mut r, "release_revoked", 1);
    assert_eq!(
        (v.event.as_str(), &r["status"]),
        ("delegation.withdrawn", &json!("cancelling"))
    );
    let v = delegate_ended(&mut r, &done(true, "completed"), 1).unwrap();
    assert_eq!(
        (v.event.as_str(), &r["status"]),
        ("request.cancelled", &json!("cancelled"))
    );
    assert_eq!(r["error"]["code"], "release_revoked");

    for (stopped, event, status) in [
        (true, "controller.cancelled", "cancelled"),
        (false, "controller.failed", "failed"),
    ] {
        let mut r = with("running", json!({"controller_ticket":"t"}));
        let v = delegate_ended(&mut r, &done(stopped, "failed"), 1).unwrap();
        assert_eq!((v.event.as_str(), &r["status"]), (event, &json!(status)));
        assert!(r["error"].is_null());
    }
}

#[test]
fn only_work_runs_out_of_time() {
    let late = with("running", json!({"deadline":10,"person_wait":false}));
    assert!(!deadline::expired(&late, 9, || panic!()).unwrap());
    assert!(deadline::expired(&late, 10, || Ok(false)).unwrap());
    assert!(!deadline::expired(&late, 10, || Ok(true)).unwrap());
    let order = with("blocked", json!({"transaction_expires":10}));
    assert!(deadline::expired(&order, 10, || panic!()).unwrap());
    let mut r = late;
    assert!(expire(&mut r).is_some());
    assert_eq!(
        (&r["status"], &r["cancelled_by"]),
        (&json!("cancelling"), &json!(HOST))
    );
    assert_eq!(r["error"]["code"], "deadline_exceeded");
    assert!(expire(&mut r).is_none());
    settled(&mut r, &NOTHING).unwrap();
    assert_eq!(r["status"], "failed");
}

#[test]
fn a_residual_is_named_and_a_private_child_ends_with_its_parent() {
    let mut r = with("cancelling", json!({"error":{"code":"expired"}}));
    let left = vec![json!({"key":"k","units":1})];
    assert_eq!(undone_as(&r, &left), "failed");
    finish(&mut r, "failed", left).unwrap();
    assert_eq!(
        (&r["status"], &r["error"]["code"]),
        (&json!("failed"), &json!("closed_with_residual"))
    );
    assert_eq!(
        (&r["error"]["cause"], &r["settlement"]["outcome"]),
        (&json!("expired"), &json!("residual"))
    );
    assert!(finish(&mut r, "running", vec![]).is_err());

    let mut r = with(
        "cancelling",
        json!({"relay":{},"child":{"status":"running",
        "child":{"status":"completed"}}}),
    );
    stop_private(&mut r);
    assert_eq!(r["child"]["status"], "cancelled");
    assert_eq!(r["child"]["child"]["status"], "completed");
    assert!(r["relay"].is_null());
}

#[test]
fn pending_cost_keeps_the_stop_and_never_publishes_a_premature_end() {
    let pending = Open {
        recognition: true,
        ..NOTHING
    };
    let mut r = request("blocked");
    cancel(&mut r, "alice").unwrap();
    assert!(hold(&mut r, &pending).is_none());
    assert_eq!(r["pending"], "ocr_needs_reconciliation");
    assert!(settled(&mut r, &pending).is_none());
    // Another obligation can finish before the cost proof arrives.
    undone(&mut r);
    assert_eq!(hold(&mut r, &pending).unwrap().event, "request.cancelling");
    assert_eq!(r["status"], "cancelling");
    assert_eq!(r["cancelled_by"], "alice");
    assert_eq!(
        settled(&mut r, &NOTHING).unwrap().event,
        "request.cancelled"
    );
}

#[test]
fn cancellation_projection_matches_the_wire_and_preserves_frozen_errors() {
    let rules: Value = serde_json::from_str(include_str!(
        "../../../../../web/src/sdk/service-states.json"
    ))
    .unwrap();
    for (status, rule) in rules.as_object().unwrap() {
        let mut r = with(status, json!({"error":{"code":"prior"},"input":{"id":42}}));
        let before = r.clone();
        assert_eq!(terminal(&r), !rule["end"].is_null(), "{status}");
        let changed = cancel(&mut r, "alice").unwrap().is_some();
        assert_eq!(changed, !rule["cancel"].is_null(), "{status}");
        if changed {
            assert_eq!(r["status"], rule["cancel"]);
            assert_eq!(r["status"], json!(Status::Cancelling));
            assert!(r["interaction"].is_null());
            assert_eq!(r["input"], before["input"]);
            assert_eq!(r["error"], before["error"]);
            assert!(cancel(&mut r, "other").unwrap().is_none());
            assert!(settled(&mut r, &DELEGATED).is_none());
            let verdict = settled(&mut r, &NOTHING).unwrap();
            assert_eq!(verdict.status, Some(Status::Cancelled));
            assert_eq!(rules[r["status"].as_str().unwrap()]["end"], "cancelled");
            assert_eq!(r["error"], before["error"]);
        } else {
            assert_eq!(r, before);
        }
    }
}
