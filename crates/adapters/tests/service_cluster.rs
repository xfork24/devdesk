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
    // A closed generation may open again. A replaced one never does, which a start says.
    let cases = [
        (
            "UPDATE runtime_authority SET enabled=false WHERE scope=$1",
            "authority_closed",
        ),
        (
            "UPDATE runtime_authority SET enabled=true, generation='g2' WHERE scope=$1",
            "generation_replaced",
        ),
    ];
    for (change, at_start) in cases {
        db.execute(change, &[&name]).unwrap();
        let denied = || Err::<(), _>(String::from("authority_closed"));
        assert_eq!(
            store.write(|t| t.put("probe", "k", &json!(2), None)),
            denied()
        );
        assert_eq!(
            store.renewal(|t| t.put("probe", "k", &json!(2), None)),
            denied()
        );
        assert_eq!(
            store.shared(|t| t.put("probe", "k", &json!(2), None)),
            denied()
        );
        assert_eq!(store.read(|t| t.get("probe", "k").map(|_| ())), denied());
        assert_eq!(store.ready(), denied());
        assert_eq!(
            Store::open(database(), name.clone(), "g1".into(), false).err(),
            Some(at_start.to_owned())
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
    assert!(store.renewal(|_| Ok(())).is_err());
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "{:?}",
        start.elapsed()
    );
    hold.rollback().unwrap();
    store.renewal(|_| Ok(())).unwrap();
}

/// Holds what `lock` takes until the returned sender is dropped.
fn holding(
    store: &Arc<Store>,
    lock: impl Fn(&mut devdesk_adapters::service_cluster::Tx) -> Result<(), String> + Send + 'static,
) -> (mpsc::Sender<()>, thread::JoinHandle<()>) {
    let (release, held) = mpsc::channel::<()>();
    let (entered, wait) = mpsc::channel();
    let store = store.clone();
    let holder = thread::spawn(move || {
        store
            .shared(|t| {
                lock(t)?;
                entered.send(()).unwrap();
                let _ = held.recv();
                Ok(())
            })
            .unwrap();
    });
    wait.recv().unwrap();
    (release, holder)
}

#[test]
#[ignore = "needs PostgreSQL"]
fn only_work_on_the_same_record_waits() {
    let store = Arc::new(open(&scope()));
    for id in ["a", "b"] {
        store
            .shared(|t| t.put("request", id, &json!({"n":0}), None))
            .unwrap();
    }
    let (release, holder) = holding(&store, |t| {
        t.get("request", "a")?;
        t.put("request", "a", &json!({"n":1}), None)
    });
    let add = |id: &'static str| {
        let store = store.clone();
        move || {
            store.shared(|t| {
                let mut row = t.get("request", id)?;
                row["n"] = json!(row["n"].as_i64().unwrap() + 1);
                t.put("request", id, &row, None)
            })
        }
    };
    // Another request and every reader go on. The reader sees what is committed.
    add("b")().unwrap();
    let seen = store.read(|t| t.get("request", "a")).unwrap();
    assert_eq!(seen, json!({"n":0}));
    let same = thread::spawn(add("a"));
    thread::sleep(Duration::from_millis(200));
    assert!(!same.is_finished());
    drop(release);
    holder.join().unwrap();
    same.join().unwrap().unwrap();
    // It read the record after its wait, so nothing is lost.
    let seen = store.read(|t| t.get("request", "a")).unwrap();
    assert_eq!(seen, json!({"n":2}));
}

#[test]
#[ignore = "needs PostgreSQL"]
fn whoever_needs_the_scope_alone_is_served_under_steady_work() {
    let name = scope();
    let store = Arc::new(open(&name));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // At every moment several of these overlap, so the scope is never free by itself.
    let steady: Vec<_> = (0..6)
        .map(|n| {
            let (store, stop) = (store.clone(), stop.clone());
            thread::spawn(move || {
                let mut done = 0;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    store
                        .shared(|t| {
                            t.get("request", &format!("r{n}"))?;
                            thread::sleep(Duration::from_millis(40));
                            Ok(())
                        })
                        .unwrap();
                    done += 1;
                }
                done
            })
        })
        .collect();
    thread::sleep(Duration::from_millis(300));
    let other = open(&name);
    for n in 0..20 {
        let start = Instant::now();
        other
            .write(|t| t.put("access", "k", &json!(n), None))
            .unwrap();
        assert!(
            start.elapsed() < Duration::from_millis(1500),
            "{:?}",
            start.elapsed()
        );
        // Who begins now sees it.
        assert_eq!(store.shared(|t| t.get("access", "k")).unwrap(), json!(n));
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let done: Vec<i32> = steady.into_iter().map(|t| t.join().unwrap()).collect();
    assert!(done.iter().all(|n| *n > 5), "{done:?}");
}

#[test]
#[ignore = "needs PostgreSQL"]
fn concurrent_commits_number_their_events_without_a_gap() {
    const WRITERS: i64 = 8;
    const EACH: i64 = 25;
    let name = scope();
    let store = Arc::new(open(&name));
    let writers: Vec<_> = (0..WRITERS)
        .map(|w| {
            let store = store.clone();
            thread::spawn(move || {
                for n in 0..EACH {
                    let done = store.shared(|t| {
                        for part in ["x", "y"] {
                            let mut r = json!({"id":format!("{w}-{n}-{part}"),"status":"queued"});
                            t.event(&mut r, "request.accepted")?;
                            thread::sleep(Duration::from_millis((w * n % 4) as u64));
                        }
                        // Some change their mind after they wrote their events.
                        if (w + n) % 5 == 0 {
                            return Err("refused".into());
                        }
                        Ok(())
                    });
                    assert!(done.is_ok() || done == Err("refused".into()), "{done:?}");
                }
            })
        })
        .collect();
    let kept = (0..WRITERS)
        .flat_map(|w| (0..EACH).map(move |n| w + n))
        .filter(|n| n % 5 != 0)
        .count();
    let mut db = admin();
    let mut seen = 0;
    loop {
        let ended = writers.iter().all(|w| w.is_finished());
        let row = db
            .query_one(
                "SELECT count(*),coalesce(max(cursor),0),
                 (SELECT cursor FROM runtime_authority WHERE scope=$1),
                 count(*) FILTER (WHERE (event->>'cursor')::bigint<>cursor)
                 FROM runtime_events WHERE scope=$1",
                &[&name],
            )
            .unwrap();
        let (count, last, next): (i64, i64, i64) = (row.get(0), row.get(1), row.get(2));
        // Whatever moment a reader hits, no number below one it sees is missing.
        assert_eq!((count, count), (last, next));
        assert_eq!(row.get::<_, i64>(3), 0);
        assert!(count >= seen);
        seen = count;
        if ended {
            break;
        }
    }
    assert_eq!(seen, 2 * kept as i64);
    writers.into_iter().for_each(|w| w.join().unwrap());
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_common_limit_is_exact_however_many_ask_at_once() {
    const LIMIT: i64 = 30;
    let store = Arc::new(open(&scope()));
    let accepted: usize = (0..12)
        .map(|w| {
            let store = store.clone();
            thread::spawn(move || {
                (0..6)
                    .filter(|n| {
                        store
                            .limited(|t| {
                                if !t.has_queue(LIMIT)? {
                                    return Ok(false);
                                }
                                thread::sleep(Duration::from_millis(5));
                                let row = json!({"status":"queued"});
                                t.put("request", &format!("{w}-{n}"), &row, None)?;
                                Ok(true)
                            })
                            .unwrap()
                    })
                    .count()
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|t| t.join().unwrap())
        .sum();
    assert_eq!(accepted as i64, LIMIT);
    assert_eq!(store.read(|t| t.active_requests()).unwrap(), LIMIT);
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_lease_that_is_being_renewed_when_it_ends_still_counts() {
    let store = Arc::new(open(&scope()));
    let row = |until: u64| json!({"id":"a","status":"running","until":until});
    store
        .shared(|t| t.put("request", "a", &row(t.now + 300), Some(t.now + 300)))
        .unwrap();
    // The renewal is in time, but its commit is not.
    let (release, holder) = holding(&store, move |t| {
        t.get("request", "a")?;
        t.put("request", "a", &row(t.now + 60_000), Some(t.now + 60_000))
    });
    thread::sleep(Duration::from_millis(500));
    let free = || store.limited(|t| t.has_slot(1)).unwrap();
    assert!(!free());
    drop(release);
    holder.join().unwrap();
    assert!(!free());
    // A lease that really ended gives its place back.
    store
        .shared(|t| {
            t.get("request", "a")?;
            t.put("request", "a", &row(t.now), Some(t.now))
        })
        .unwrap();
    assert!(free());
}

#[test]
#[ignore = "needs PostgreSQL"]
fn a_claim_passes_over_what_somebody_else_decides_about() {
    let store = Arc::new(open(&scope()));
    for id in ["a", "b"] {
        let row = json!({"id":id,"status":"queued","scheduled_for":1});
        store
            .shared(|t| t.put("request", id, &row, Some(1)))
            .unwrap();
    }
    let (release, holder) = holding(&store, |t| t.get("request", "a").map(|_| ()));
    let claim = || {
        store
            .shared(|t| t.claimable(None, "n", "h", 0))
            .unwrap()
            .0
            .map(|r| r["id"].as_str().unwrap().to_owned())
    };
    assert_eq!(claim().as_deref(), Some("b"));
    drop(release);
    holder.join().unwrap();
    assert_eq!(claim().as_deref(), Some("a"));
}
