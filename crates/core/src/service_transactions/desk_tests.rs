//! What an approver and an administrator read before they decide.
use super::*;

fn awaiting(f: &Fixture) -> Vec<Value> {
    Book::open(&f.value).unwrap().awaiting(f.owner, f.now)
}
fn keys(items: &[Value]) -> Vec<&str> {
    items.iter().map(|i| i["key"].as_str().unwrap()).collect()
}
fn plan(f: &mut Fixture, role: Permission, spec: Value) -> Value {
    f.ok(role, json!({"kind":"plan","spec":spec}))["digest"].clone()
}
fn charged() -> Fixture {
    let mut f = Fixture::new();
    f.approved(Worker, spec("original", 100));
    f.send(Worker, "original");
    f.record("original", 100);
    cancel(&mut f.value, f.owner).unwrap();
    f
}

#[test]
fn what_is_listed_is_exactly_what_an_approval_would_accept() {
    let mut f = Fixture::new();
    let one = plan(&mut f, Worker, spec("one", 10));
    let mut late = spec("two", 5);
    late["expires_at"] = json!(f.now + 10);
    plan(&mut f, Worker, late);
    let mut third = spec("three", 5);
    third["depends_on"] = json!(["one"]);
    f.run(Worker, json!({"kind":"plan","spec":third}))
        .unwrap_err();
    let items = awaiting(&f);
    assert_eq!(keys(&items), ["one", "two"]);
    assert_eq!(items[0]["payload"], json!({"object":17}));
    assert_eq!(
        (&items[0]["digest"], &items[0]["units"]),
        (&one, &json!(10))
    );
    assert_eq!(items[0]["attempts_left"], 3);
    f.now += 20;
    assert_eq!(keys(&awaiting(&f)), ["one"]);
    f.ok(
        Approver,
        json!({"kind":"approve","key":"one","digest":one,"until":90000}),
    );
    assert!(awaiting(&f).is_empty());
    // Nobody can approve for a request that has stopped.
    cancel(&mut f.value, f.owner).unwrap();
    assert!(awaiting(&f).is_empty());
}

#[test]
fn a_repeated_approval_says_why_the_first_one_is_over() {
    let mut f = Fixture::new();
    let digest = plan(&mut f, Worker, spec("one", 10));
    let approve = |f: &mut Fixture, until: u64| {
        let command = json!({"kind":"approve","key":"one","digest":digest,"until":until});
        f.ok(Approver, command)
    };
    approve(&mut f, 1500);
    let shown = awaiting(&f);
    assert!(shown.is_empty());
    f.now = 1500;
    let [item] = &awaiting(&f)[..] else { panic!() };
    assert_eq!(item["earlier"][0]["reason"], "approval_lapsed");
    let before = item["revision"].clone();
    approve(&mut f, 2000);
    let mut book = Book::open(&f.value).unwrap();
    assert_eq!(book.approved(f.owner, f.now), ["one"]);
    book.without_approval(f.owner, f.now, "one", "approval_revoked")
        .unwrap();
    let [item] = &book.awaiting(f.owner, f.now)[..] else {
        panic!()
    };
    let reasons: Vec<_> = item["earlier"].as_array().unwrap().iter().collect();
    assert_eq!(reasons.len(), 2);
    assert_eq!(reasons[1]["reason"], "approval_revoked");
    assert_eq!(reasons[1]["by"], "Approver");
    assert_ne!(item["revision"], before);
    // The book was a copy.
    assert!(awaiting(&f).is_empty());
}

/// The digest names the content only. After an approval was taken back the same content is asked
/// for again, and an answer to the first question must not count for the second.
#[test]
fn an_approval_with_the_revision_of_an_earlier_question_is_refused() {
    let mut f = Fixture::new();
    let digest = plan(&mut f, Worker, spec("one", 10));
    let command = |revision: &Value| json!({"kind":"approve","key":"one","digest":digest,"until":90000,"revision":revision});
    let first = awaiting(&f)[0]["revision"].clone();
    f.ok(Approver, command(&first));
    f.ok(
        Approver,
        json!({"kind":"revoke","key":"one","digest":digest,"until":90000}),
    );
    let second = awaiting(&f)[0]["revision"].clone();
    assert_ne!(first, second);
    assert_eq!(
        f.run(Approver, command(&first)).unwrap_err().code,
        "revision_conflict"
    );
    assert_eq!(awaiting(&f).len(), 1);
    f.ok(Approver, command(&second));
    // A caller that names no revision is bound to the content, as before.
    let other = plan(&mut f, Worker, spec("two", 10));
    f.ok(
        Approver,
        json!({"kind":"approve","key":"two","digest":other,"until":90000}),
    );
}

#[test]
fn a_replacement_names_the_entry_and_the_refund_it_replaces() {
    let mut f = charged();
    let digest = plan(&mut f, Compensator, reverse("first", 40));
    let [first] = &awaiting(&f)[..] else { panic!() };
    assert_eq!(first["original"]["receipt"], "posting-original");
    assert_eq!(first["original"]["units"], 100);
    assert_eq!(first["ends_request"], false);
    f.ok(
        Approver,
        json!({"kind":"reject","key":"first","digest":digest,"attempt":0,"reason":"wrong amount"}),
    );
    plan(&mut f, Compensator, reverse("second", 30));
    let [second] = &awaiting(&f)[..] else {
        panic!()
    };
    let replaced = &second["replaces"][0];
    assert_eq!(replaced["ended"], "refused_by_approver");
    assert_eq!(
        (&replaced["units"], &replaced["reason"]),
        (&json!(40), &json!("wrong amount"))
    );
}

#[test]
fn an_administrator_sees_what_stays_outside_and_the_evidence() {
    let mut f = charged();
    let book = Book::open(&f.value).unwrap();
    let [seen] = &book.operations(f.owner, f.now, true).unwrap()[..] else {
        panic!()
    };
    assert_eq!(
        (&seen["residual"], &seen["settled"]),
        (&json!(100), &json!(false))
    );
    assert_eq!(seen["audit"]["evidence"][0]["receipt"], "posting-original");
    // Nobody who only asked for the business reads who did what.
    let short = book.operations(f.owner, f.now, false).unwrap();
    assert!(short[0]["audit"].is_null() && short[0]["remaining"].is_null());
    f.approved(Compensator, reverse("undo", 100));
    f.send(Compensator, "undo");
    f.record("undo", 100);
    let book = Book::open(&f.value).unwrap();
    let rows = book.operations(f.owner, f.now, false).unwrap();
    let original = rows.iter().find(|r| r["key"] == "original").unwrap();
    assert_eq!(
        (&original["residual"], &original["settled"]),
        (&json!(0), &json!(true))
    );
}
