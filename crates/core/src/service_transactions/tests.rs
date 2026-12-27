use super::*;
use Permission::*;

struct Fixture {
    value: Value,
    counter: u64,
    owner: &'static str,
    now: u64,
    lease: &'static str,
}

impl Fixture {
    fn new() -> Self {
        Self {
            value: Value::Null,
            counter: 0,
            owner: "request-a",
            now: 1000,
            lease: "generation-1/node-a/epoch-3",
        }
    }
    fn run(&mut self, permission: Permission, command: Value) -> Result<Value> {
        self.counter += 1;
        self.submit(permission, &format!("command-{}", self.counter), command)
    }
    fn submit(&mut self, permission: Permission, id: &str, mut command: Value) -> Result<Value> {
        if command["kind"] == "observe" && command["evidence"]["digest"].is_null() {
            let key = command["key"].as_str().unwrap();
            command["evidence"]["digest"] = self.value["operations"][key]["digest"].clone();
        }
        let principal = format!("{permission:?}");
        let a = Authority {
            permission,
            now_ms: self.now,
            principal: &principal,
            request_id: self.owner,
            lease: self.lease,
        };
        let before = self.value.clone();
        let result = apply(&mut self.value, &a, id, &command);
        if result.is_err() {
            assert_eq!(before, self.value);
        }
        // Simulate a fresh store connection on every command.
        self.value = serde_json::from_slice(&serde_json::to_vec(&self.value).unwrap()).unwrap();
        result
    }
    fn ok(&mut self, p: Permission, c: Value) -> Value {
        self.run(p, c).unwrap()
    }
    fn denied(&mut self, p: Permission, c: Value, code: &str) {
        assert_eq!(self.run(p, c).unwrap_err().code, code);
    }
    fn settle(&self, status: &str) -> bool {
        can_finish(&self.value, self.owner, status).unwrap()
    }
    fn approved(&mut self, role: Permission, spec: Value) {
        let digest = self.ok(role, json!({"kind":"plan","spec":spec}))["digest"].clone();
        self.ok(
            Approver,
            json!({"kind":"approve","key":spec["key"],"digest":digest,"until":90000}),
        );
    }
    fn send(&mut self, role: Permission, key: &str) {
        let attempt = self.ok(role, json!({"kind":"permit","key":key}))["attempt"].clone();
        let out = self.ok(role, json!({"kind":"dispatch","key":key,"attempt":attempt}));
        assert_eq!(out["dispatch"]["key"], key);
    }
    fn record(&mut self, key: &str, units: u64) {
        let result = self.ok(Observer, proof(key, units));
        assert_eq!(result["applied"], units);
    }
}

fn spec(key: &str, units: u64) -> Value {
    json!({"key":key,"payload":{"object":17},"currency":"X","units":units,"target":"external.v1","expires_at":90000})
}

fn reverse(key: &str, units: u64) -> Value {
    let mut s = spec(key, units);
    s["reverse"] = json!("original");
    s
}

fn proof(key: &str, units: u64) -> Value {
    json!({"kind":"observe","key":key,"evidence":{"verdict":"applied","receipt":format!("posting-{key}"),"attempt":1,"units":units,"closed":true}})
}

#[test]
fn duplicate_command_and_alias_cannot_create_another_sender() {
    let mut f = Fixture::new();
    let command = json!({"kind":"plan","spec":spec("one",10)});
    let first = f.submit(Worker, "command-a", command.clone()).unwrap();
    assert_eq!(
        f.submit(Worker, "command-a", command.clone()).unwrap()["replay"],
        true
    );
    assert_eq!(
        f.submit(
            Worker,
            "command-a",
            json!({"kind":"plan","spec":spec("one",11)})
        )
        .unwrap_err()
        .code,
        "idempotency_conflict"
    );
    f.denied(
        Worker,
        json!({"kind":"approve","key":"one","digest":first["digest"],"until":90000}),
        "denied",
    );
    f.ok(Admin, json!({"kind":"alias","key":"one","alias":"v2.one"}));
    f.owner = "request-b";
    f.denied(Worker, command, "idempotency_conflict");
    f.denied(
        Worker,
        json!({"kind":"plan","spec":spec("v2.one",10)}),
        "idempotency_conflict",
    );
    f.denied(
        Requester,
        json!({"kind":"inspect","key":"one"}),
        "not_found",
    );
    f.ok(Requester, json!({"kind":"cancel"}));
    f.owner = "request-a";
    f.ok(
        Approver,
        json!({"kind":"approve","key":"one","digest":first["digest"],"until":90000}),
    );
    f.send(Worker, "one");
}

#[test]
fn local_group_is_all_or_nothing_and_last_capacity_not_oversold() {
    let mut f = Fixture::new();
    for resource in ["first", "last"] {
        f.ok(
            Admin,
            json!({"kind":"define","resource":resource,"capacity":1}),
        );
    }
    f.denied(
        Admin,
        json!({"kind":"atomic","changes":[
            {"resource":"first","expected":1,"delta":-1},
            {"resource":"last","expected":1,"delta":-2}
        ]}),
        "insufficient_capacity",
    );
    f.ok(
        Worker,
        json!({"kind":"reserve","resource":"first","units":1,"key":"a","until":2000}),
    );
    f.owner = "request-b";
    f.denied(
        Worker,
        json!({"kind":"reserve","resource":"first","units":1,"key":"b","until":2000}),
        "insufficient_capacity",
    );
    f.owner = "request-a";
    f.ok(Worker, json!({"kind":"confirm","key":"a","revision":1}));
    assert!(f.settle("completed"));
    f.denied(
        Worker,
        json!({"kind":"release","key":"a"}),
        "revision_conflict",
    );
    f.ok(Requester, json!({"kind":"cancel"}));
    assert!(!f.settle("cancelled"));
    f.ok(
        Compensator,
        json!({"kind":"reverse_hold","key":"a","revision":2}),
    );
    assert!(f.settle("cancelled"));
    f.denied(
        Compensator,
        json!({"kind":"reverse_hold","key":"a","revision":2}),
        "revision_conflict",
    );
}

#[test]
fn old_lease_dispatch_and_consumed_permit_replay_are_rejected() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("one", 100));
    f.ok(Worker, json!({"kind":"permit","key":"one"}));
    f.lease = "new-authority";
    f.denied(
        Worker,
        json!({"kind":"dispatch","key":"one","attempt":1}),
        "stale_lease",
    );
    f.ok(
        Worker,
        json!({"kind":"close_permit","key":"one","attempt":1}),
    );
    f.ok(Worker, json!({"kind":"permit","key":"one"}));
    let send = json!({"kind":"dispatch","key":"one","attempt":2});
    assert!(
        f.submit(Worker, "cmd", send.clone())
            .unwrap()
            .get("dispatch")
            .is_some()
    );
    assert!(
        f.submit(Worker, "cmd", send.clone())
            .unwrap()
            .get("dispatch")
            .is_none()
    );
    f.denied(Worker, send, "stale_lease");
    f.denied(
        Worker,
        json!({"kind":"close_permit","key":"one","attempt":2}),
        "needs_reconciliation",
    );
    for s in ["failed", "cancelled", "completed"] {
        assert!(!f.settle(s));
    }
}

#[test]
fn unknown_transfer_and_partial_reversals_retain_unresolved_capacity() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("original", 100));
    f.send(Worker, "original");
    cancel(&mut f.value, f.owner).unwrap();
    f.denied(
        Compensator,
        json!({"kind":"plan","spec":reverse("second",60)}),
        "blocked",
    );
    f.record("original", 100);
    f.approved(Compensator, reverse("first", 40));
    f.send(Compensator, "first");
    f.record("first", 40);
    f.approved(Compensator, reverse("second", 60));
    f.send(Compensator, "second");
    f.denied(
        Compensator,
        json!({"kind":"plan","spec":reverse("third",40)}),
        "insufficient_capacity",
    );
    assert!(!f.settle("cancelled"));
    f.record("second", 20);
    f.record("second", 20);
    f.denied(
        Compensator,
        json!({"kind":"plan","spec":reverse("third",60)}),
        "insufficient_capacity",
    );
    f.approved(Compensator, reverse("third", 40));
    f.send(Compensator, "third");
    f.record("third", 40);
    assert!(f.settle("cancelled"));
    assert!(!f.settle("completed"));
}

#[test]
fn two_seventy_unit_reversals_compete_for_a_hundred() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("original", 100));
    f.send(Worker, "original");
    f.record("original", 100);
    cancel(&mut f.value, f.owner).unwrap();
    f.approved(Compensator, reverse("first", 70));
    f.denied(
        Compensator,
        json!({"kind":"plan","spec":reverse("second",70)}),
        "insufficient_capacity",
    );
}

#[test]
fn cancellation_before_reserve_and_expiry_during_external_work() {
    let mut f = Fixture::new();
    f.ok(
        Admin,
        json!({"kind":"define","resource":"unique","capacity":1}),
    );
    f.ok(Worker, json!({"kind":"release","key":"early"}));
    f.denied(
        Worker,
        json!({"kind":"reserve","key":"early","resource":"unique","units":1,"until":1200}),
        "idempotency_conflict",
    );
    f.ok(
        Worker,
        json!({"kind":"reserve","key":"new","resource":"unique","units":1,"until":1200}),
    );
    let mut s = spec("one", 10);
    s["hold"] = json!("new");
    f.approved(Worker, s);
    f.send(Worker, "one");
    f.now = 1201;
    f.ok(Admin, json!({"kind":"expire","key":"new"}));
    f.record("one", 10);
    assert!(!f.settle("completed"));
    f.denied(
        Worker,
        json!({"kind":"confirm","key":"new","revision":1}),
        "revision_conflict",
    );
    f.denied(
        Worker,
        json!({"kind":"renew","key":"new","revision":1,"until":2000}),
        "revision_conflict",
    );
}

#[test]
fn cancelled_parent_closes_outstanding_permits_but_not_external_evidence() {
    let mut f = Fixture::new();
    link_child(&mut f.value, "request-a", "child").unwrap();
    f.owner = "child";
    f.approved(Worker, spec("one", 10));
    f.ok(Worker, json!({"kind":"permit","key":"one"}));
    f.approved(Worker, spec("two", 10));
    f.send(Worker, "two");
    cancel(&mut f.value, "request-a").unwrap();
    f.denied(
        Worker,
        json!({"kind":"dispatch","key":"one","attempt":1}),
        "blocked",
    );
    f.record("two", 10);
    f.owner = "request-a";
    assert!(!f.settle("cancelled"));
    assert!(link_child(&mut f.value, "request-a", "late").is_err());
}

#[test]
fn contradictory_proof_stops_progress_and_claims_never_become_sends() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("one", 10));
    f.approved(Worker, spec("other", 10));
    f.send(Worker, "one");
    f.record("one", 10);
    f.ok(Worker, json!({"kind":"permit","key":"other"}));
    f.ok(Observer,json!({"kind":"observe","key":"one","evidence":{"receipt":"different","attempt":1,"verdict":"not_applied","closed":true}}));
    f.denied(
        Worker,
        json!({"kind":"dispatch","key":"other","attempt":1}),
        "needs_reconciliation",
    );
    for s in ["failed", "cancelled", "completed"] {
        assert!(!f.settle(s));
    }
}

#[test]
fn technical_retry_requires_closed_attempt_and_original_negative_cannot_clear_new_attempt() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("one", 10));
    f.send(Worker, "one");
    let mut cmd = json!({"kind":"observe","key":"one","evidence":{"receipt":"n1","attempt":1,"verdict":"not_applied"}});
    f.denied(Observer, cmd.clone(), "needs_reconciliation");
    f.denied(
        Worker,
        json!({"kind":"permit","key":"one"}),
        "needs_reconciliation",
    );
    cmd["evidence"]["closed"] = json!(true);
    f.ok(Observer, cmd.clone());
    f.denied(Worker, json!({"kind":"permit","key":"one"}), "retry_limit");
    f.now = 1500;
    f.send(Worker, "one");
    cmd["evidence"]["receipt"] = json!("late");
    f.denied(Observer, cmd, "revision_conflict");
    let mut accepted = proof("one", 10);
    accepted["evidence"]["attempt"] = json!(2);
    f.ok(Observer, accepted);
    assert!(f.settle("completed"));
}

#[test]
fn an_unsent_permit_costs_no_attempt_and_a_sent_one_does() {
    let mut f = Fixture::new();
    let mut s = spec("last", 10);
    s["max_attempts"] = json!(1);
    f.approved(Worker, s);
    // A node that is too slow, over and over.
    for attempt in 1..=5 {
        f.ok(Worker, json!({"kind":"permit","key":"last"}));
        let r = f.ok(
            Worker,
            json!({"kind":"close_permit","key":"last","attempt":attempt}),
        );
        assert_eq!(r["stage"], "retryable");
        f.now = r["retry_after"].as_u64().unwrap().max(f.now);
    }
    let permit = f.ok(Worker, json!({"kind":"permit","key":"last"}));
    let r = f.ok(
        Approver,
        json!({"kind":"revoke","key":"last","digest":permit["digest"],"until":90000}),
    );
    assert_eq!(r["stage"], "retryable");
    f.now = r["retry_after"].as_u64().unwrap();
    let digest = &permit["digest"];
    f.ok(
        Approver,
        json!({"kind":"approve","key":"last","digest":digest,"until":90000}),
    );
    f.ok(Worker, json!({"kind":"permit","key":"last"}));
    f.ok(Worker, json!({"kind":"dispatch","key":"last","attempt":7}));
    let answer = json!({"attempt":7,"receipt":"no","verdict":"not_applied","closed":true});
    let r = f.ok(
        Observer,
        json!({"kind":"observe","key":"last","evidence":answer}),
    );
    assert_eq!(r["stage"], "closed");
}

#[test]
fn revoke_closes_previously_granted_permit() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("one", 10));
    let approved = f.ok(Worker, json!({"kind":"permit","key":"one"}));
    f.ok(
        Approver,
        json!({"kind":"revoke","key":"one","digest":approved["digest"],"until":90000}),
    );
    f.denied(
        Worker,
        json!({"kind":"dispatch","key":"one","attempt":1}),
        "approval_required",
    );
}

#[test]
fn conflicting_partial_or_misbound_result_never_reopens_budget() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("original", 100));
    f.send(Worker, "original");
    let mut out = proof("original", 20);
    out["evidence"]["digest"] = json!("different");
    f.denied(Observer, out.clone(), "proof_mismatch");
    out["evidence"]["digest"] = Value::Null;
    out["evidence"]["closed"] = json!(false);
    f.ok(Observer, out);
    f.ok(
        Observer,
        json!({"kind":"observe","key":"original","evidence":{
            "receipt":"late-incorrect","attempt":1,"verdict":"not_applied","closed":true
        }}),
    );
    f.now = 2000;
    f.denied(
        Worker,
        json!({"kind":"permit","key":"original"}),
        "needs_reconciliation",
    );
    assert!(!f.settle("failed"));
}

#[test]
fn once_consumed_the_share_must_be_undone_before_its_source() {
    let mut f = Fixture::new();
    f.approved(Worker, spec("original", 100));
    f.send(Worker, "original");
    f.record("original", 100);
    let mut consume = spec("dependent", 100);
    consume["consumes"] = json!("original");
    f.approved(Worker, consume);
    f.send(Worker, "dependent");
    f.record("dependent", 100);
    cancel(&mut f.value, f.owner).unwrap();
    f.denied(
        Compensator,
        json!({"kind":"plan","spec":reverse("undo",100)}),
        "insufficient_capacity",
    );
    let mut undo = reverse("release", 100);
    undo["reverse"] = json!("dependent");
    f.approved(Compensator, undo);
    f.send(Compensator, "release");
    f.record("release", 100);
    f.approved(Compensator, reverse("undo", 100));
    f.send(Compensator, "undo");
    f.record("undo", 100);
    assert!(f.settle("cancelled"));
}

#[test]
fn irreversible_windows_do_not_certify_a_false_rollback() {
    for sent in [false, true] {
        let mut f = Fixture::new();
        f.approved(Worker, spec("original", 100));
        f.send(Worker, "original");
        f.record("original", 100);
        let mut ship = spec("ship", 100);
        ship["consumes"] = json!("original");
        ship["irreversible"] = json!(true);
        f.approved(Worker, ship);
        f.ok(Worker, json!({"kind":"permit","key":"ship"}));
        let dispatch = json!({"kind":"dispatch","key":"ship","attempt":1});
        if sent {
            f.ok(Worker, dispatch.clone());
        }
        cancel(&mut f.value, f.owner).unwrap();
        f.denied(Worker, dispatch, "blocked");
        let refund = json!({"kind":"plan","spec":reverse("refund",100)});
        if sent {
            f.denied(Compensator, refund.clone(), "needs_reconciliation");
            assert!(!f.settle("cancelled"));
            f.record("ship", 100);
            f.denied(Compensator, refund, "insufficient_capacity");
            let report = f.ok(Requester, json!({"kind":"assessment"}));
            assert_eq!(report["actions"][1]["state"], "irreversible");
            assert!(!f.settle("cancelled"));
        } else {
            f.approved(Compensator, reverse("refund", 100));
            f.send(Compensator, "refund");
            f.record("refund", 100);
            assert!(f.settle("cancelled"));
        }
    }
}

#[test]
fn reordered_batch_retries_only_the_sealed_negative_item() {
    let mut f = Fixture::new();
    for key in ["a", "b", "c"] {
        f.approved(Worker, spec(key, 10));
        f.send(Worker, key);
    }
    f.record("a", 10);
    for receipt in ["poll", "callback"] {
        let result = f.ok(
            Observer,
            json!({"kind":"observe","key":"b","evidence":{
                "attempt":1,"receipt":receipt,"verdict":"not_applied","closed":true
            }}),
        );
        assert_eq!(result["stage"], "retryable");
    }
    f.ok(
        Observer,
        json!({"kind":"observe","key":"c","evidence":{
            "attempt":1,"receipt":"timeout","verdict":"unknown"
        }}),
    );
    f.lease = "another-node";
    f.now += 2000;
    for key in ["c", "b", "a"] {
        let permit = json!({"kind":"permit","key":key});
        if key == "b" {
            assert_eq!(f.ok(Worker, permit)["attempt"], 2);
        } else {
            f.denied(Worker, permit, "needs_reconciliation");
        }
    }
    assert!(!f.settle("completed"));
}

#[test]
fn conflicting_posting_freezes_both_owners_even_after_initial_success() {
    let mut f = Fixture::new();
    for (owner, key) in [("a", "first"), ("b", "second")] {
        f.owner = owner;
        f.approved(Worker, spec(key, 100));
        f.send(Worker, key);
        let mut receipt = proof(key, 100);
        receipt["evidence"]["receipt"] = json!("shared");
        f.ok(Observer, receipt.clone());
        f.ok(Observer, receipt);
        assert_eq!(f.settle("completed"), owner == "a");
    }
    for owner in ["a", "b"] {
        f.owner = owner;
        let report = f.ok(Requester, json!({"kind":"assessment"}));
        assert_eq!(report["actions"][0]["state"], "discrepancy");
        assert!(!f.settle("completed"));
    }
}

#[path = "desk_tests.rs"]
mod desk;
#[path = "model_tests.rs"]
mod model;
#[path = "recovery_tests.rs"]
mod recovery;
#[path = "settlement_tests.rs"]
mod settlement;
