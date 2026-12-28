//! How a request with money outside comes to an end: a refused refund, its replacement, and the
//! decision to leave a named amount where it is.
use super::*;

/// A request whose signed operations the saga driver would hold.
pub(super) fn call(ops: &[(&str, Value)]) -> Value {
    let order: Vec<_> = ops.iter().map(|(key, _)| *key).collect();
    let metas: serde_json::Map<_, _> = ops
        .iter()
        .map(|(key, meta)| ((*key).to_owned(), meta.clone()))
        .collect();
    json!({"id":"request-a","saga_order":order,"saga_ops":metas,"saga_holds":{}})
}

pub(super) fn undoable() -> Value {
    json!({"owner":"order-team","failure":"reverse","reversible_until":90000})
}

pub(super) fn next(f: &Fixture, r: &Value) -> Value {
    saga::decision(&f.value, r, f.now).unwrap()
}

fn charged(units: u64) -> Fixture {
    let mut f = Fixture::new();
    f.approved(Worker, spec("original", units));
    f.send(Worker, "original");
    f.record("original", units);
    cancel(&mut f.value, f.owner).unwrap();
    f
}

fn refused(f: &mut Fixture, key: &str, units: u64) {
    f.approved(Compensator, reverse(key, units));
    f.send(Compensator, key);
    f.ok(
        Observer,
        json!({"kind":"observe","key":key,"evidence":{"attempt":1,"receipt":format!("no-{key}"),
            "verdict":"rejected","closed":true}}),
    );
}

fn revision(f: &Fixture, key: &str) -> u64 {
    planned(&f.value, f.owner, key).unwrap()["revision"]
        .as_u64()
        .unwrap()
}

fn waive(f: &Fixture, key: &str, units: u64) -> Value {
    json!({"kind":"waive","key":key,"revision":revision(f,key),"units":units,
        "responsible":"treasury","reason":"渠道手续费不退"})
}

#[test]
fn a_refused_refund_can_be_replaced_and_the_entry_is_refunded_once() {
    let mut f = charged(100);
    refused(&mut f, "first", 100);
    let r = call(&[("original", undoable()), ("first", undoable())]);
    let open = next(&f, &r);
    assert_eq!(
        (&open["op"], &open["reason"]),
        (&json!("review"), &json!("undo_refused"))
    );
    assert_eq!(
        (&open["key"], &open["remaining"]),
        (&json!("original"), &json!(100))
    );
    // The refusal freed the units, and only a new operation with its own approval uses them.
    f.ok(
        Compensator,
        json!({"kind":"plan","spec":reverse("second",100)}),
    );
    let r = call(&[
        ("original", undoable()),
        ("first", undoable()),
        ("second", undoable()),
    ]);
    assert_eq!(next(&f, &r)["op"], "approve");
    f.denied(
        Compensator,
        json!({"kind":"permit","key":"second"}),
        "approval_required",
    );
    f.denied(
        Compensator,
        json!({"kind":"plan","spec":reverse("third",1)}),
        "insufficient_capacity",
    );
    let digest = f.ok(
        Compensator,
        json!({"kind":"plan","spec":reverse("second",100)}),
    )["digest"]
        .clone();
    f.ok(
        Approver,
        json!({"kind":"approve","key":"second","digest":digest,"until":90000}),
    );
    f.send(Compensator, "second");
    f.record("second", 100);
    assert_eq!(next(&f, &r)["op"], "settle");
    assert!(f.settle("cancelled"));
}

#[test]
fn an_approver_who_refuses_a_refund_closes_only_that_refund() {
    let mut f = charged(100);
    let plan = f.ok(
        Compensator,
        json!({"kind":"plan","spec":reverse("first",100)}),
    );
    let refusal = json!({"kind":"reject","key":"first","digest":plan["digest"],"attempt":0,"reason":"金额不符"});
    assert_eq!(f.ok(Approver, refusal)["stage"], "closed");
    let r = call(&[("original", undoable()), ("first", undoable())]);
    assert_eq!(next(&f, &r)["reason"], "undo_refused");
    assert!(!f.settle("cancelled") && !f.settle("failed"));
}

#[test]
fn an_unsent_refund_that_expired_is_closed_before_it_is_replaced() {
    let mut f = charged(100);
    let mut late = reverse("late", 100);
    late["expires_at"] = json!(2000);
    f.ok(Compensator, json!({"kind":"plan","spec":late}));
    f.now = 2000;
    let r = call(&[("original", undoable()), ("late", undoable())]);
    let step = next(&f, &r);
    assert_eq!(
        (&step["op"], &step["key"]),
        (&json!("close_unsent"), &json!("late"))
    );
    f.ok(
        Compensator,
        json!({"kind":"close_unsent","key":"late","revision":step["revision"],"reason":"expired"}),
    );
    assert_eq!(next(&f, &r)["reason"], "undo_refused");
}

#[test]
fn a_residual_names_the_exact_amount_and_who_answers_for_it() {
    let mut f = charged(100);
    f.approved(Compensator, reverse("part", 40));
    f.send(Compensator, "part");
    let open = waive(&f, "original", 100);
    // What the target did with the refund is unknown, so nobody can name an amount.
    f.denied(Admin, open, "needs_reconciliation");
    f.record("part", 40);
    refused(&mut f, "rest", 60);
    for (role, units, code) in [
        (Approver, 60, "denied"),
        (Compensator, 60, "denied"),
        (Admin, 100, "residual_mismatch"),
        (Admin, 0, "residual_mismatch"),
    ] {
        let command = waive(&f, "original", units);
        f.denied(role, command, code);
    }
    let mut nameless = waive(&f, "original", 60);
    nameless["responsible"] = json!("");
    f.denied(Admin, nameless, "invalid_params");
    assert!(!f.settle("failed"));
    let command = waive(&f, "original", 60);
    f.ok(Admin, command);
    let r = call(&[
        ("original", undoable()),
        ("part", undoable()),
        ("rest", undoable()),
    ]);
    assert_eq!(next(&f, &r)["op"], "settle");
    assert!(f.settle("failed"));
    // Money stayed outside, so nothing may call this a completed cancellation.
    assert!(!f.settle("cancelled") && !f.settle("completed"));
    let left = residuals(&f.value, f.owner).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(
        (&left[0]["units"], &left[0]["returned"]),
        (&json!(60), &json!(40))
    );
    assert_eq!(
        (&left[0]["responsible"], &left[0]["by"]),
        (&json!("treasury"), &json!("Admin"))
    );
    f.denied(
        Compensator,
        json!({"kind":"plan","spec":reverse("again",60)}),
        "blocked",
    );
}

#[test]
fn a_running_request_or_an_unknown_outcome_has_no_residual() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("original", 100));
    f.send(Worker, "original");
    f.record("original", 100);
    let command = waive(&f, "original", 100);
    f.denied(Admin, command, "blocked");
    f.approved(Worker, spec("two", 10));
    f.send(Worker, "two");
    cancel(&mut f.value, f.owner).unwrap();
    let command = waive(&f, "two", 10);
    f.denied(Admin, command, "needs_reconciliation");
}

#[test]
fn a_waived_dispute_lets_the_rest_of_the_order_unwind() {
    let mut f = Fixture::new();
    for key in ["original", "goods"] {
        f.approved(Worker, spec(key, 10));
        f.send(Worker, key);
        f.record(key, 10);
    }
    let mut other = proof("goods", 10);
    other["evidence"]["receipt"] = json!("another entry");
    f.ok(Observer, other);
    cancel(&mut f.value, f.owner).unwrap();
    let r = call(&[("original", undoable()), ("goods", undoable())]);
    assert_eq!(next(&f, &r)["reason"], "disputed_evidence");
    f.denied(
        Compensator,
        json!({"kind":"plan","spec":reverse("undo",10)}),
        "needs_reconciliation",
    );
    let command = waive(&f, "goods", 10);
    f.ok(Admin, command);
    assert_eq!(next(&f, &r)["op"], "inverse");
    f.approved(Compensator, reverse("undo", 10));
    f.send(Compensator, "undo");
    f.record("undo", 10);
    assert!(f.settle("failed"));
    assert!(disputed(&f.value, f.owner).unwrap());
}

fn later(key: &str, original: &str, units: u64) -> Value {
    let mut refund = spec(key, units);
    refund["refunds"] = json!(original);
    refund["irreversible"] = json!(true);
    refund
}

#[test]
fn later_refunds_share_what_is_left_of_the_original_entry() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("original", 100));
    f.send(Worker, "original");
    f.record("original", 100);
    let number = proof("original", 100)["evidence"]["receipt"].clone();
    let left = |f: &Fixture| {
        saga::refund_origin(&f.value, "external.v1", number.as_str().unwrap()).unwrap()["refundable"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(left(&f), 100);
    let plan = |spec| json!({"kind":"plan","spec":spec});
    // A request does not refund its own entry this way: it is undone instead.
    f.denied(
        Worker,
        plan(later("own", "original", 10)),
        "original_not_refundable",
    );
    f.owner = "refund-a";
    f.approved(Worker, later("a", "original", 70));
    // Nothing has been paid back yet, but the share is taken.
    f.owner = "refund-b";
    f.denied(
        Worker,
        plan(later("b", "original", 70)),
        "insufficient_capacity",
    );
    f.approved(Worker, later("b", "original", 30));
    assert_eq!(left(&f), 0);
    // A refund that never took effect gives its share back.
    f.send(Worker, "b");
    f.ok(
        Observer,
        json!({"kind":"observe","key":"b","evidence":{"attempt":1,"receipt":"no-b",
            "verdict":"rejected","closed":true}}),
    );
    assert_eq!(left(&f), 30);
    f.owner = "refund-a";
    f.send(Worker, "a");
    assert_eq!(left(&f), 30, "an unknown refund keeps its share");
    f.record("a", 70);
    assert!(f.settle("completed"));
    let seen = f.ok(Approver, json!({"kind":"audit","key":"a"}))["audit"]["original"].clone();
    assert_eq!(
        (&seen["receipt"], &seen["applied"], &seen["refundable"]),
        (&number, &json!(100), &json!(30))
    );
    // Neither another currency nor a refund of a refund.
    f.owner = "refund-c";
    let mut foreign = later("c", "original", 10);
    foreign["currency"] = json!("USD");
    f.denied(Worker, plan(foreign), "original_not_refundable");
    f.denied(Worker, plan(later("c", "a", 10)), "original_not_refundable");
}

#[test]
fn another_person_approves_when_the_first_one_lost_the_right() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("one", 10));
    let digest = planned(&f.value, f.owner, "one").unwrap()["digest"].clone();
    let again = json!({"kind":"approve","key":"one","digest":digest,"until":90000});
    f.denied(Approver, again.clone(), "revision_conflict");
    let auth = Authority {
        permission: Worker,
        now_ms: f.now,
        principal: "saga.worker",
        request_id: f.owner,
        lease: f.lease,
    };
    let void = |f: &mut Fixture| {
        saga::void_approval(&mut f.value, &auth, "one", "approval_revoked").unwrap()
    };
    assert!(void(&mut f));
    f.denied(
        Worker,
        json!({"kind":"permit","key":"one"}),
        "approval_required",
    );
    f.ok(Approver, again);
    f.send(Worker, "one");
    // What has left cannot lose its approval any more. Only the target's answer ends it.
    assert!(!void(&mut f));
    f.record("one", 10);
}

/// Two items of one batch, of which the contract allows either to be left out.
fn batch(f: &mut Fixture) -> Value {
    for (key, units) in [("a", 60), ("b", 40)] {
        let mut item = spec(key, units);
        item["optional"] = json!(true);
        f.ok(Worker, json!({"kind":"plan","spec":item}));
    }
    let meta = || {
        let mut meta = undoable();
        meta["wait"] = json!("batch");
        meta
    };
    call(&[("a", meta()), ("b", meta())])
}

fn turn_down(f: &mut Fixture, key: &str) {
    let digest = planned(&f.value, f.owner, key).unwrap()["digest"].clone();
    f.ok(
        Approver,
        json!({"kind":"reject","key":key,"digest":digest,"attempt":0,"reason":"超出额度"}),
    );
}

fn buy(f: &mut Fixture, key: &str, units: u64) {
    let digest = planned(&f.value, f.owner, key).unwrap()["digest"].clone();
    f.ok(
        Approver,
        json!({"kind":"approve","key":key,"digest":digest,"until":90000}),
    );
    f.send(Worker, key);
    f.record(key, units);
}

#[test]
fn a_refused_item_ends_alone_where_the_contract_says_so() {
    let mut f = Fixture::new();
    let r = batch(&mut f);
    turn_down(&mut f, "b");
    assert!(!is_stopped(&f.value, f.owner).unwrap());
    assert_eq!(next(&f, &r)["key"], "a");
    buy(&mut f, "a", 60);
    assert_eq!(next(&f, &r)["op"], "resume");
    assert!(saga::resumable(&f.value, f.owner, f.now).unwrap());
    assert!(f.settle("completed"));
    assert!(saga::traceless(&f.value, f.owner, "b").unwrap());
    assert!(!saga::traceless(&f.value, f.owner, "a").unwrap());
}

#[test]
fn a_batch_without_any_accepted_item_stops_the_request() {
    let mut f = Fixture::new();
    let r = batch(&mut f);
    turn_down(&mut f, "a");
    turn_down(&mut f, "b");
    let step = next(&f, &r);
    assert_eq!(
        (&step["op"], &step["reason"]),
        (&json!("abort"), &json!("expired_or_rejected"))
    );
}

#[test]
fn an_item_nobody_approved_in_time_is_left_out() {
    let mut f = Fixture::new();
    let r = batch(&mut f);
    buy(&mut f, "a", 60);
    f.now = 90000;
    let step = next(&f, &r);
    assert_eq!(
        (&step["op"], &step["key"]),
        (&json!("close_unsent"), &json!("b"))
    );
    f.ok(
        Worker,
        json!({"kind":"close_unsent","key":"b","revision":revision(&f,"b"),"reason":"expired"}),
    );
    assert_eq!(next(&f, &r)["op"], "resume");
}

#[test]
fn a_business_may_be_repeated_only_after_every_unit_came_back() {
    let mut f = charged(100);
    assert!(!saga::traceless(&f.value, f.owner, "original").unwrap());
    f.approved(Compensator, reverse("part", 40));
    f.send(Compensator, "part");
    f.record("part", 40);
    assert!(!saga::traceless(&f.value, f.owner, "original").unwrap());
    f.approved(Compensator, reverse("rest", 60));
    f.send(Compensator, "rest");
    assert!(!saga::traceless(&f.value, f.owner, "original").unwrap());
    f.record("rest", 60);
    assert!(saga::traceless(&f.value, f.owner, "original").unwrap());
}
