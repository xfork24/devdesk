use super::*;

fn view(f: &mut Fixture, key: &str) -> Value {
    f.ok(Observer, json!({"kind":"audit","key":key}))["audit"].clone()
}

fn delivery(f: &mut Fixture, key: &str, id: &str, units: u64) -> Value {
    let mut evidence = proof(key, units)["evidence"].clone();
    evidence["digest"] = view(f, key)["digest"].clone();
    json!({"kind":"receive","key":key,"target":"external.v1","message_id":id,"evidence":evidence})
}

#[test]
fn inbox_recovery_blocks_dispatch_and_late_corruption_survives_cancel() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("one", 100));
    f.approved(Worker, spec("two", 100));
    f.send(Worker, "one");
    f.ok(Worker, json!({"kind":"permit","key":"two"}));
    let notice = delivery(&mut f, "one", "notice", 100);
    let rejected = json!({"kind":"dispatch","key":"two","attempt":1});
    let entry = f.ok(Observer, notice.clone());
    assert_eq!(entry, f.ok(Observer, notice.clone()));
    f.denied(Worker, rejected.clone(), "needs_reconciliation");
    let consume = json!({"kind":"consume","key":"one","envelope":entry["envelope"],"revision":entry["revision"]});
    let mut stale = consume.clone();
    stale["revision"] = json!(0);
    f.denied(Worker, stale, "revision_conflict");
    f.lease = "new-node";
    assert_eq!(f.ok(Worker, consume)["applied"], 100);
    assert_eq!(f.ok(Observer, notice)["pending"], false);
    f.denied(Worker, rejected, "stale_lease");
    f.ok(
        Worker,
        json!({"kind":"close_permit","key":"two","attempt":1}),
    );
    f.ok(Requester, json!({"kind":"cancel"}));
    let changed = delivery(&mut f, "one", "notice", 90);
    assert_eq!(f.ok(Observer, changed)["stage"], "conflict");
    f.denied(
        Compensator,
        json!({"kind":"plan","spec":reverse("r",100)}),
        "needs_reconciliation",
    );
    assert!(!f.settle("cancelled"));
}

#[test]
fn applied_without_required_body_can_only_be_recovered_by_receipt() {
    let mut f = Fixture::new();
    let mut spec = spec("task", 100);
    spec["result_required"] = json!(true);
    f.approved(Worker, spec.clone());
    f.send(Worker, "task");
    f.record("task", 100);
    assert!(!f.settle("completed"));
    let snapshot = planned(&f.value, f.owner, "task").unwrap();
    assert_eq!(snapshot["planner"], "Worker");
    assert_eq!(snapshot["result_ready"], false);
    assert!(planned(&f.value, "other", "task").is_err());
    f.denied(
        Worker,
        json!({"kind":"permit","key":"task"}),
        "needs_reconciliation",
    );
    let mut correct = proof("task", 100)["evidence"].clone();
    correct["digest"] = snapshot["digest"].clone();
    correct["result_digest"] = json!("ab".repeat(32));
    let record = json!({"kind":"reconcile","key":"task","revision":snapshot["revision"],"ticket":"T17","evidence":correct});
    f.ok(Observer, record.clone());
    assert!(f.settle("completed"));
    f.denied(Observer, record, "revision_conflict");
    assert_eq!(
        view(&mut f, "task")["attempts"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn a_signed_confirmation_counts_after_the_hold_ran_out_and_before_its_body_came() {
    let mut f = Fixture::new();
    f.ok(
        Admin,
        json!({"kind":"define","resource":"seat","capacity":1}),
    );
    f.ok(
        Worker,
        json!({"kind":"reserve","key":"hold","resource":"seat","units":1,"until":5000}),
    );
    let mut confirm = spec("confirm", 1);
    confirm["hold"] = json!("hold");
    confirm["result_required"] = json!(true);
    f.approved(Worker, confirm);
    f.send(Worker, "confirm");
    let observer = |f: &Fixture| Authority {
        permission: Observer,
        now_ms: f.now,
        principal: "Observer",
        request_id: f.owner,
        lease: "",
    };
    // Nothing is taken for granted before the target has signed it.
    let auth = observer(&f);
    let early = saga::follow_target(&mut f.value, &auth, "confirm", None);
    assert_eq!(early.unwrap_err().code, "not_applied");
    f.now = 9000;
    f.record("confirm", 1);
    let auth = observer(&f);
    let hold = saga::follow_target(&mut f.value, &auth, "confirm", None).unwrap();
    assert_eq!(
        (&hold["key"], &hold["state"]),
        (&json!("hold"), &json!("confirmed"))
    );
    let r = json!({"id":f.owner,"saga_order":["confirm"],
        "saga_ops":{"confirm":{"owner":"order-team","failure":"reverse"}},
        "saga_holds":{"hold":{"state":"confirmed","until":5000}}});
    // The entry is a fact. What is missing is asked for, and nothing is undone meanwhile.
    let next = saga::decision(&f.value, &r, f.now).unwrap();
    assert_eq!(
        (&next["op"], &next["reason"]),
        (&json!("probe"), &json!("result_missing"))
    );
    assert!(!saga::resumable(&f.value, f.owner, f.now).unwrap());
    let digest = json!("ab".repeat(32));
    let mut complete = proof("confirm", 1);
    complete["evidence"]["result_digest"] = digest;
    f.ok(Observer, complete);
    assert_eq!(saga::decision(&f.value, &r, f.now).unwrap()["op"], "resume");
    assert!(saga::resumable(&f.value, f.owner, f.now).unwrap());
}

#[test]
fn asking_goes_on_slowly_after_the_quick_series_and_needs_no_permission() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("one", 10));
    f.send(Worker, "one");
    let auth = Authority {
        permission: Worker,
        now_ms: f.now,
        principal: "Worker",
        request_id: f.owner,
        lease: f.lease,
    };
    saga::declare_probes(&mut f.value, &auth, "one", 700, &[500, 1000], 9000).unwrap();
    let ask = |f: &mut Fixture| {
        let q = json!({"kind":"probe","key":"one","revision":view(f, "one")["revision"]});
        f.denied(Observer, q.clone(), "retry_limit");
        f.now = view(f, "one")["next_probe"].as_u64().unwrap();
        let before = f.now;
        let answer = f.ok(Observer, q);
        assert_eq!(answer["probe"]["attempt"], 1);
        (
            answer["next_probe"].as_u64().unwrap() - before,
            view(f, "one")["manual"] == true,
        )
    };
    assert_eq!(ask(&mut f), (500, false));
    assert_eq!(ask(&mut f), (1000, false));
    let notes = |f: &mut Fixture| view(f, "one")["history"].as_array().unwrap().len();
    assert_eq!(ask(&mut f), (9000, true));
    let quiet = notes(&mut f);
    for _ in 0..50 {
        assert_eq!(ask(&mut f), (9000, true));
    }
    assert_eq!(notes(&mut f), quiet, "silence does not fill the ledger");
    // An administrator can ask for another quick series, but never for an end.
    let state = view(&mut f, "one");
    let grant = json!({"kind":"extend_probes","key":"one","limit":state["probes"].as_u64().unwrap()+2,
        "until":f.now+60_000,"reason":"case-T17","revision":state["revision"]});
    f.denied(Observer, grant.clone(), "denied");
    f.ok(Admin, grant);
    let q = json!({"kind":"probe","key":"one","revision":view(&mut f, "one")["revision"]});
    f.ok(Observer, q);
    assert_eq!(ask(&mut f), (1000, false));
    assert_eq!(ask(&mut f), (9000, true));
    // Never settled by silence.
    assert!(!f.settle("failed"));
}

#[test]
fn declared_dependencies_unwind_in_reverse_and_expired_unsent_undo_can_be_replaced() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("original", 100));
    f.send(Worker, "original");
    let mut later = spec("next", 50);
    later["depends_on"] = json!(["original"]);
    f.denied(
        Worker,
        json!({"kind":"plan","spec":later}),
        "dependency_unresolved",
    );
    f.record("original", 100);
    f.approved(Worker, later);
    f.send(Worker, "next");
    f.record("next", 50);
    f.ok(Worker, json!({"kind":"abort","reason":"invalid_output"}));
    f.denied(
        Compensator,
        json!({"kind":"plan","spec":reverse("a",100)}),
        "dependency_unresolved",
    );
    let mut undo = reverse("old", 50);
    undo["reverse"] = json!("next");
    undo["expires_at"] = json!(1200);
    f.ok(Compensator, json!({"kind":"plan","spec":undo}));
    let close = json!({"kind":"close_unsent","key":"old","revision":1,"reason":"expired"});
    f.denied(Compensator, close.clone(), "blocked");
    f.now = 1250;
    f.ok(Compensator, close);
    undo["expires_at"] = json!(90000);
    undo["key"] = json!("new");
    f.approved(Compensator, undo);
    f.send(Compensator, "new");
    f.record("new", 50);
    f.approved(Compensator, reverse("a", 100));
    f.send(Compensator, "a");
    f.record("a", 100);
    assert!(f.settle("failed"));
}

#[test]
fn child_signoff_and_remote_stop_proofs_are_distinct() {
    let mut f = Fixture::new();
    link_child(&mut f.value, f.owner, "local").unwrap();
    link_remote(&mut f.value, f.owner, "other", "destination").unwrap();
    seal_child(&mut f.value, "local", "completed").unwrap();
    assert!(!f.settle("completed"));
    let report = |f: &mut Fixture, stopped, clear, proof: &str| {
        let a = Authority {
            permission: Observer,
            principal: "inbox",
            now_ms: f.now,
            request_id: f.owner,
            lease: "",
        };
        remote_proof(
            &mut f.value,
            &a,
            "other",
            "destination",
            proof,
            stopped,
            clear,
        )
        .unwrap()
    };
    let ack = |f: &mut Fixture, role, key: &str| {
        let list = f.ok(role, json!({"kind":"delegations"}));
        let entry = list["delegations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["key"] == key)
            .unwrap();
        f.ok(
            role,
            json!({"kind":"acknowledge","key":key,"digest":entry["receipt"]["digest"]}),
        );
    };
    ack(&mut f, Worker, "local");
    report(&mut f, false, false, "received");
    assert!(!f.settle("completed"));
    ack(&mut f, Worker, "other");
    assert!(f.settle("completed"));
    f.ok(Requester, json!({"kind":"cancel"}));
    assert!(!f.settle("cancelled"));
    report(&mut f, true, false, "stop-pending");
    ack(&mut f, Compensator, "other");
    assert!(!f.settle("cancelled"));
    report(&mut f, true, true, "stop-confirmed");
    assert!(!f.settle("cancelled"));
    ack(&mut f, Compensator, "other");
    assert!(f.settle("cancelled"));
    let mut remote = Value::Null;
    cancel(&mut remote, "other").unwrap();
    assert!(link_child(&mut remote, "parent", "other").is_err());
}

#[test]
fn expired_target_grant_and_residual_assignment_never_reauthorize_egress() {
    let mut f = Fixture::new();
    let mut data = spec("one", 10);
    data["idempotency_until"] = json!(1100);
    f.approved(Worker, data);
    f.send(Worker, "one");
    f.now = 2000;
    f.ok(Requester, json!({"kind":"cancel"}));
    let report = view(&mut f, "one");
    let cmd = json!({"kind":"correction","key":"one","revision":report["revision"],"ticket":"C17","assignee":"audit-team"});
    f.denied(Compensator, cmd.clone(), "denied");
    f.ok(Admin, cmd);
    assert_eq!(view(&mut f, "one")["correction"]["ticket"], "C17");
    assert!(!f.settle("cancelled"));
    f.denied(Worker, json!({"kind":"permit","key":"one"}), "expired");
}

#[test]
fn a_target_that_may_have_forgotten_the_key_proves_nothing_with_a_negative_answer() {
    let mut f = Fixture::new();
    let mut transfer = spec("transfer", 100);
    transfer["idempotency_until"] = json!(5000);
    f.approved(Worker, transfer);
    f.send(Worker, "transfer");
    let no = |receipt: &str, complete: bool| {
        let mut evidence =
            json!({"attempt":1,"receipt":receipt,"verdict":"not_applied","closed":true});
        if complete {
            evidence["history_complete"] = json!(true);
        }
        json!({"kind":"observe","key":"transfer","evidence":evidence})
    };
    f.now = 5000;
    assert_eq!(f.ok(Observer, no("lagging", false))["stage"], "sent");
    let row = planned(&f.value, f.owner, "transfer").unwrap();
    assert_eq!(row["requires_reconciliation"], true);
    // The money turns up. The earlier answer was no contradiction.
    let mut late = f.value.clone();
    let mut other = Fixture::new();
    std::mem::swap(&mut other.value, &mut late);
    other.now = 5001;
    other.record("transfer", 100);
    let row = planned(&other.value, other.owner, "transfer").unwrap();
    assert_eq!(row["stage"], "applied");
    // The target may instead sign that nothing is missing from its books.
    assert_eq!(f.ok(Observer, no("complete", true))["stage"], "retryable");
}

/// The process that consumed the permit of `attempt` under `lease` says that nothing has left.
fn never_sent(f: &mut Fixture, principal: &str, lease: &str, attempt: u64) -> Result<()> {
    let auth = Authority {
        permission: Worker,
        now_ms: f.now,
        principal,
        request_id: f.owner,
        lease,
    };
    saga::never_sent(&mut f.value, &auth, "one", attempt)
}

fn not_applied(attempt: u64) -> Value {
    json!({"kind":"observe","key":"one","evidence":{"verdict":"not_applied",
        "receipt":format!("closed-{attempt}"),"attempt":attempt,"closed":true}})
}

/// An operation with one attempt, whose permit has been consumed.
fn consumed() -> Fixture {
    let mut f = Fixture::new();
    let mut only = spec("one", 10);
    only["max_attempts"] = json!(1);
    f.approved(Worker, only);
    f.send(Worker, "one");
    f
}

#[test]
fn a_consumed_attempt_that_never_left_costs_nothing_once_the_target_has_proven_it() {
    let mut f = consumed();
    for (principal, lease, attempt) in [
        ("Worker", "another-process", 1),
        ("another-principal", f.lease, 1),
        ("Worker", f.lease, 2),
    ] {
        let denied = never_sent(&mut f, principal, lease, attempt).unwrap_err();
        assert_eq!(denied.code, "stale_lease");
    }
    let lease = f.lease;
    never_sent(&mut f, "Worker", lease, 1).unwrap();
    // The word of the sender settles nothing. Only the target does.
    assert_eq!(view(&mut f, "one")["stage"], "sent");
    let again = json!({"kind":"permit","key":"one"});
    f.denied(Worker, again, "needs_reconciliation");
    let closed = f.ok(Observer, not_applied(1));
    assert_eq!(closed["stage"], "retryable");
    // Said twice, counted once: the second attempt does leave and is the last one.
    never_sent(&mut f, "Worker", lease, 1).unwrap();
    f.now = closed["retry_after"].as_u64().unwrap();
    f.send(Worker, "one");
    assert_eq!(f.ok(Observer, not_applied(2))["stage"], "closed");
}

#[test]
fn a_process_that_is_lost_or_speaks_after_the_end_leaves_its_attempt_counted() {
    let mut f = consumed();
    assert_eq!(f.ok(Observer, not_applied(1))["stage"], "closed");
    let lease = f.lease;
    never_sent(&mut f, "Worker", lease, 1).unwrap();
    assert_eq!(view(&mut f, "one")["stage"], "closed");
}

#[test]
fn the_word_of_the_sender_may_come_after_the_proof_of_the_target() {
    let mut f = Fixture::new();
    let mut two = spec("one", 10);
    two["max_attempts"] = json!(2);
    f.approved(Worker, two);
    let lease = f.lease;
    for attempt in 1..=4 {
        f.send(Worker, "one");
        let closed = f.ok(Observer, not_applied(attempt));
        assert_eq!(closed["stage"], "retryable", "attempt {attempt}");
        never_sent(&mut f, "Worker", lease, attempt).unwrap();
        f.now = closed["retry_after"].as_u64().unwrap();
    }
}

#[test]
fn an_attempt_that_never_left_and_took_effect_is_a_contradiction() {
    let lease = consumed().lease;
    for said_first in [true, false] {
        let mut f = consumed();
        if said_first {
            never_sent(&mut f, "Worker", lease, 1).unwrap();
        }
        f.ok(Observer, proof("one", 10));
        if !said_first {
            assert_eq!(view(&mut f, "one")["stage"], "applied");
            never_sent(&mut f, "Worker", lease, 1).unwrap();
        }
        let state = view(&mut f, "one");
        assert_eq!(
            (&state["stage"], &state["manual"]),
            (&json!("conflict"), &json!(true))
        );
        assert!(disputed(&f.value, f.owner).unwrap());
        assert!(!f.settle("completed"));
    }
}
