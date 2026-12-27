//! The cluster store against a real PostgreSQL. `DEVDESK_TEST_POSTGRES` names a database this
//! suite may write to; every test uses its own scope.
//!
//! `python3 scripts/check/runtime-suites.py store` starts one and runs these tests.
use devdesk_adapters::service_cluster::Store;
use serde_json::json;
use std::{
    sync::{Arc, Barrier, mpsc},
    thread,
    time::{Duration, Instant},
};

fn database() -> String {
    std::env::var("DEVDESK_TEST_POSTGRES").expect("DEVDESK_TEST_POSTGRES names a database")
}
fn scope() -> String {
    format!("store-{}", uuid::Uuid::new_v4().simple())
}
fn open(scope: &str) -> Store {
    Store::open(database(), scope.into(), "g1".into(), true).unwrap()
}
fn admin() -> postgres::Client {
    postgres::Client::connect(&database(), postgres::NoTls).unwrap()
}

#[test]
#[ignore = "needs PostgreSQL"]
fn one_owner_wins_a_shared_key_and_repeats_are_idempotent() {
    let name = scope();
    let key = format!("key-{name}");
    let gate = Arc::new(Barrier::new(2));
    let results: Vec<_> = ["left", "right"]
        .map(|owner| {
            let (name, key, gate) = (name.clone(), key.clone(), gate.clone());
            thread::spawn(move || {
                let store = open(&name);
                gate.wait();
                store.write(|t| t.occupy(&key, owner)).map(|()| owner)
            })
        })
        .into_iter()
        .map(|t| t.join().unwrap())
        .collect();
    let winners: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    assert_eq!(winners.len(), 1, "{results:?}");
    assert!(
        results.contains(&Err("business_key_reserved".into())),
        "{results:?}"
    );
    open(&name).write(|t| t.occupy(&key, winners[0])).unwrap();
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_reader_never_passes_an_event_that_is_not_committed_yet() {
    let name = scope();
    let (first, second) = (open(&name), open(&name));
    let (entered, wait) = mpsc::channel();
    let slow = thread::spawn(move || {
        first
            .write(|t| {
                let mut r = json!({"id":"slow","status":"queued"});
                t.event(&mut r, "request.accepted")?;
                entered.send(()).unwrap();
                thread::sleep(Duration::from_millis(400));
                Ok(())
            })
            .unwrap();
    });
    wait.recv().unwrap();
    second
        .write(|t| {
            let mut r = json!({"id":"fast","status":"queued"});
            t.event(&mut r, "request.accepted").map(|_| ())
        })
        .unwrap();
    slow.join().unwrap();
    let mut cursor = 0;
    let mut seen = vec![];
    loop {
        let (next, event) = second.write(|t| t.feed(cursor, None)).unwrap();
        let Some(event) = event else { break };
        assert!(next > cursor);
        cursor = next;
        seen.push(event["request_id"].as_str().unwrap().to_owned());
    }
    assert_eq!(seen, ["slow", "fast"]);
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_closed_or_replaced_generation_rejects_every_path() {
    let name = scope();
    let store = open(&name);
    store
        .write(|t| t.put("probe", "k", &json!(1), None))
        .unwrap();
    let mut db = admin();
    let cases = [
        "UPDATE runtime_authority SET enabled=false WHERE scope=$1",
        "UPDATE runtime_authority SET enabled=true, generation='g2' WHERE scope=$1",
    ];
    for change in cases {
        db.execute(change, &[&name]).unwrap();
        let denied = || Err::<(), _>(String::from("authority_closed"));
        assert_eq!(
            store.write(|t| t.put("probe", "k", &json!(2), None)),
            denied()
        );
        assert_eq!(
            store.renewal("k", |t| t.put("probe", "k", &json!(2), None)),
            denied()
        );
        assert_eq!(store.ready(), denied());
        assert_eq!(
            Store::open(database(), name.clone(), "g1".into(), false).err(),
            denied().err()
        );
    }
    let kept: i64 = db
        .query_one(
            "SELECT count(*) FROM runtime_record WHERE scope=$1 AND kind='probe' AND body='1'",
            &[&name],
        )
        .unwrap()
        .get(0);
    assert_eq!(kept, 1);
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_failed_step_leaves_nothing_behind_in_its_transaction() {
    let store = open(&scope());
    store
        .write(|t| {
            let step: Result<(), String> = t.attempt(|t| {
                t.put("probe", "partial", &json!(1), None)?;
                Err::<(), _>("refused".into())
            })?;
            assert_eq!(step, Err("refused".into()));
            t.put("probe", "failure", &json!(1), None)
        })
        .unwrap();
    store
        .write(|t| {
            assert!(t.get("probe", "partial")?.is_null());
            assert_eq!(t.get("probe", "failure")?, json!(1));
            Ok(())
        })
        .unwrap();
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_held_lock_ends_in_a_bounded_error_and_the_store_recovers() {
    let name = scope();
    let store = open(&name);
    let mut db = admin();
    let mut hold = db.transaction().unwrap();
    hold.query(
        "SELECT 1 FROM runtime_authority WHERE scope=$1 FOR UPDATE",
        &[&name],
    )
    .unwrap();
    let start = Instant::now();
    assert!(store.renewal("k", |_| Ok(())).is_err());
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "{:?}",
        start.elapsed()
    );
    hold.rollback().unwrap();
    store.renewal("k", |_| Ok(())).unwrap();
}
