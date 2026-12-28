//! Webhook outbox: registration, matching, signing, retry, dead-lettering and lease recovery.
use super::webhooks::*;
use super::*;
use devdesk_adapters::outbound_http::SendError;
use std::cell::RefCell;

fn ledger() -> (tempfile::TempDir, Ledger) {
    let dir = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
    let db = Ledger::open(&w).unwrap();
    (dir, db)
}

fn request(id: &str, source: &str) -> Value {
    json!({"id":id,"source":source,"scope":"svc","organization":null,"status":"running","revision":0,
        "subject":"user","owner":"o","decisions":[],"files":[],"calls":[],"workflows":[]})
}

fn register(db: &mut Ledger, extra: Value) -> Value {
    let mut p = json!({"url":"https://hooks.example.com/in","source":"web"});
    p.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    db.write(|tx| create(tx, "svc", &p)).unwrap()
}

fn states(db: &Ledger) -> Vec<(String, u32)> {
    let mut q = db
        .read()
        .0
        .prepare("SELECT state, attempts FROM outbox ORDER BY id")
        .unwrap();
    q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

type Sent = (String, Vec<(String, String)>, Vec<u8>);

#[test]
fn idle_delivery_skips_writer_lock() {
    let (_dir, mut db) = ledger();
    let writer = rusqlite::Connection::open(db.read().0.path().unwrap()).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    db.read().0.busy_timeout(std::time::Duration::ZERO).unwrap();
    assert_eq!(deliver_due(&mut db, &Fake::default()).unwrap(), 0);
}

#[derive(Default)]
struct Fake {
    answers: RefCell<Vec<std::result::Result<u16, SendError>>>,
    seen: RefCell<Vec<Sent>>,
}
impl Sender for Fake {
    fn send(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> std::result::Result<u16, SendError> {
        self.seen
            .borrow_mut()
            .push((url.to_owned(), headers.to_vec(), body.to_vec()));
        let mut answers = self.answers.borrow_mut();
        if answers.is_empty() {
            Ok(200)
        } else {
            answers.remove(0)
        }
    }
}
fn header<'a>(headers: &'a [(String, String)], name: &str) -> &'a str {
    headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
        .unwrap()
}

#[test]
fn hmac_matches_the_rfc_4231_vectors() {
    assert_eq!(
        hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );
    // Case 6: a key longer than the block size is hashed first.
    assert_eq!(
        hmac_sha256_hex(
            &[0xaa; 131],
            b"Test Using Larger Than Block-Size Key - Hash Key First"
        ),
        "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
    );
}

#[test]
fn registration_validates_the_destination_and_shows_the_secret_once() {
    let (_dir, mut db) = ledger();
    let made = register(&mut db, json!({}));
    assert!(made["secret"].as_str().unwrap().starts_with("whsec_"));
    assert!(
        made["events"]
            .as_array()
            .unwrap()
            .contains(&json!("request.completed"))
    );
    let shown = db
        .read()
        .get("webhook", made["webhook_id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        shown["secret"], made["secret"],
        "the Host keeps what it needs to sign"
    );
    let listed = db.read();
    let listing = list(&listed, "svc").unwrap();
    assert!(
        !listing.to_string().contains("whsec_"),
        "a listing never repeats the secret"
    );
    assert_eq!(
        listing["items"][0]["backlog"],
        json!({"pending":0,"delivered":0,"dead":0})
    );
    for url in [
        "http://hooks.example.com/",
        "https://127.0.0.1/",
        "https://localhost/x",
        "https://user@hooks.example.com/",
    ] {
        let refused = db
            .write(|tx| create(tx, "svc", &json!({"url":url,"source":"web"})))
            .unwrap_err();
        assert_eq!(refused.code, "invalid_params", "{url}");
    }
    let unknown = db
        .write(|tx| {
            create(
                tx,
                "svc",
                &json!({"url":"https://h.example.com/","source":"web","events":["nope"]}),
            )
        })
        .unwrap_err();
    assert_eq!(unknown.code, "invalid_params");
    for _ in 0..7 {
        register(&mut db, json!({}));
    }
    let full = db
        .write(|tx| {
            create(
                tx,
                "svc",
                &json!({"url":"https://h.example.com/","source":"web"}),
            )
        })
        .unwrap_err();
    assert!(full.message.contains("上限"));
}

#[test]
fn events_enqueue_only_for_the_matching_source_scope_and_type_and_only_once() {
    let (_dir, mut db) = ledger();
    let hook = register(&mut db, json!({"events":["request.completed"]}));
    let other = request("other", "someone-else");
    let mine = request("mine", "web");
    let mut child = request("child", "web");
    child["parent_request_id"] = json!("mine");
    let mut elsewhere = request("elsewhere", "web");
    elsewhere["scope"] = json!("other-scope");
    db.write(|tx| {
        for r in [
            &mut other.clone(),
            &mut mine.clone(),
            &mut child,
            &mut elsewhere,
        ] {
            tx.save(r, "request.started", json!({}))?; // not subscribed
            r["status"] = json!("completed");
            tx.save(r, "request.completed", json!({}))?;
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(
        states(&db),
        [("pending".to_owned(), 0)],
        "one delivery: the matching request's completion"
    );
    let payload: Value = db
        .read()
        .0
        .query_row("SELECT body FROM outbox", [], |r| r.get::<_, String>(0))
        .map(|s| serde_json::from_str(&s).unwrap())
        .unwrap();
    assert_eq!(payload["type"], "request.completed");
    assert_eq!(payload["request_id"], "mine");
    assert!(
        payload["id"]
            .as_str()
            .unwrap()
            .starts_with(hook["webhook_id"].as_str().unwrap())
    );
    // The same event is never queued twice.
    let rowid: i64 = db
        .read()
        .0
        .query_row("SELECT event FROM outbox", [], |r| r.get(0))
        .unwrap();
    db.write(|tx| {
        enqueue(
            tx,
            &mine,
            &json!({"type":"request.completed","request_id":"mine"}),
            rowid,
        )
    })
    .unwrap();
    assert_eq!(states(&db).len(), 1);
}

fn one_pending(db: &mut Ledger) -> Value {
    let hook = register(db, json!({"events":["request.completed"]}));
    let mut r = request("r", "web");
    r["status"] = json!("completed");
    db.write(|tx| tx.save(&mut r, "request.completed", json!({})))
        .unwrap();
    hook
}

#[test]
fn a_delivery_is_signed_with_the_webhook_secret_and_marked_delivered() {
    let (_dir, mut db) = ledger();
    let hook = one_pending(&mut db);
    let fake = Fake::default();
    assert_eq!(deliver_due(&mut db, &fake).unwrap(), 1);
    assert_eq!(states(&db), [("delivered".to_owned(), 1)]);
    let (url, headers, body) = fake.seen.borrow()[0].clone();
    assert_eq!(url, "https://hooks.example.com/in");
    let stamp: u64 = header(&headers, "X-DevDesk-Timestamp").parse().unwrap();
    assert_eq!(
        header(&headers, "X-DevDesk-Signature"),
        signature(hook["secret"].as_str().unwrap(), stamp, &body)
    );
    assert_eq!(header(&headers, "X-DevDesk-Event"), "request.completed");
    assert!(
        header(&headers, "X-DevDesk-Delivery").starts_with(hook["webhook_id"].as_str().unwrap())
    );
    assert_ne!(
        signature("another-secret", stamp, &body),
        header(&headers, "X-DevDesk-Signature"),
        "a different secret does not verify"
    );
    // A delivered payload is never sent again, however many passes run.
    assert_eq!(deliver_due(&mut db, &fake).unwrap(), 0);
    assert_eq!(fake.seen.borrow().len(), 1);
}

#[test]
fn a_transient_failure_backs_off_and_a_permanent_one_gives_up_at_once() {
    let (_dir, mut db) = ledger();
    one_pending(&mut db);
    let fake = Fake::default();
    fake.answers.borrow_mut().push(Err(SendError::Status(503)));
    assert_eq!(deliver_due(&mut db, &fake).unwrap(), 1);
    assert_eq!(states(&db), [("pending".to_owned(), 1)]);
    assert_eq!(
        deliver_due(&mut db, &fake).unwrap(),
        0,
        "not due again until the backoff has passed"
    );
    assert!(backoff_ms(2) > backoff_ms(1) && backoff_ms(30) == 3_600_000);
    // Pull the retry forward and fail it permanently.
    db.write(|tx| {
        tx.0.execute("UPDATE outbox SET next_at=0", [])
            .map_err(store::db_error)?;
        Ok(())
    })
    .unwrap();
    fake.answers.borrow_mut().push(Err(SendError::Status(410)));
    assert_eq!(deliver_due(&mut db, &fake).unwrap(), 1);
    assert_eq!(states(&db), [("dead".to_owned(), 2)]);
    let why: String = db
        .read()
        .0
        .query_row("SELECT last_error FROM outbox", [], |r| r.get(0))
        .unwrap();
    assert!(why.contains("410"));
}

#[test]
fn a_blocked_destination_is_dead_without_retrying_and_attempts_are_capped() {
    let (_dir, mut db) = ledger();
    one_pending(&mut db);
    let fake = Fake::default();
    fake.answers
        .borrow_mut()
        .push(Err(SendError::Blocked("非公网".into())));
    deliver_due(&mut db, &fake).unwrap();
    assert_eq!(states(&db), [("dead".to_owned(), 1)]);

    let (_dir2, mut db2) = ledger();
    one_pending(&mut db2);
    for _ in 0..(MAX_ATTEMPTS + 2) {
        fake.answers
            .borrow_mut()
            .push(Err(SendError::Transport("reset".into())));
        db2.write(|tx| {
            tx.0.execute("UPDATE outbox SET next_at=0 WHERE state='pending'", [])
                .map_err(store::db_error)?;
            Ok(())
        })
        .unwrap();
        deliver_due(&mut db2, &fake).unwrap();
    }
    assert_eq!(
        states(&db2),
        [("dead".to_owned(), MAX_ATTEMPTS)],
        "stops at the cap, no more sends"
    );
}

#[test]
fn a_delivery_lost_mid_flight_is_sent_again_after_its_lease_with_the_same_id() {
    let (_dir, mut db) = ledger();
    one_pending(&mut db);
    // The Host claims the payload and dies before recording a receipt.
    let claims = db.write(|tx| tx.outbox_claim(now(), 60_000, 16)).unwrap();
    assert_eq!(claims.len(), 1);
    assert_eq!(states(&db), [("sending".to_owned(), 1)]);
    assert!(
        db.write(|tx| tx.outbox_claim(now(), 60_000, 16))
            .unwrap()
            .is_empty(),
        "still leased"
    );
    let later = db
        .write(|tx| tx.outbox_claim(now() + 61_000, 60_000, 16))
        .unwrap();
    assert_eq!(later.len(), 1);
    assert_eq!(
        later[0].delivery, claims[0].delivery,
        "the receiver can deduplicate"
    );
    assert_eq!(later[0].attempts, 2);
}

#[test]
fn revoking_a_webhook_drops_its_backlog_and_stops_new_deliveries() {
    let (_dir, mut db) = ledger();
    let hook = one_pending(&mut db);
    let id = hook["webhook_id"].as_str().unwrap();
    let out = db
        .write(|tx| revoke(tx, "svc", &json!({"webhook_id":id})))
        .unwrap();
    assert_eq!(out["dropped"], 1);
    assert_eq!(states(&db), [("dead".to_owned(), 0)]);
    let mut r = request("r2", "web");
    r["status"] = json!("completed");
    db.write(|tx| tx.save(&mut r, "request.completed", json!({})))
        .unwrap();
    assert_eq!(
        states(&db).len(),
        1,
        "a revoked webhook receives nothing new"
    );
    assert_eq!(
        db.write(|tx| revoke(tx, "other", &json!({"webhook_id":id})))
            .unwrap_err()
            .code,
        "permission_denied"
    );
    assert_eq!(deliver_due(&mut db, &Fake::default()).unwrap(), 0);
}

#[test]
fn the_ledger_migrates_to_the_outbox_schema() {
    let (_dir, db) = ledger();
    let v: u32 = db
        .read()
        .0
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, 5);
    let structures: u32 = db
        .read()
        .0
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE (type='table' AND name='outbox')
         OR (type='index' AND name IN ('outbox_due','visibility_scope','ready_package'))",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(structures, 4);
}

#[test]
fn revoke_during_first_send_stops_the_whole_batch_and_audits_late_results() {
    struct Revoke<'a> {
        other: RefCell<Ledger>,
        hook: &'a Value,
        success: bool,
    }
    impl Sender for Revoke<'_> {
        fn send(
            &self,
            _: &str,
            _: &[(String, String)],
            _: &[u8],
        ) -> std::result::Result<u16, SendError> {
            let mut db = self.other.borrow_mut();
            assert_eq!(states(&db), vec![("sending".into(), 1); 16]);
            db.write(|tx| revoke(tx, "svc", self.hook)).unwrap();
            if self.success {
                Ok(202)
            } else {
                Err(SendError::Status(503))
            }
        }
    }
    for success in [true, false] {
        let (dir, mut db) = ledger();
        let hook = one_pending(&mut db);
        for i in 1..16 {
            let mut r = request(&format!("r{i}"), "web");
            r["status"] = json!("completed");
            db.write(|tx| tx.save(&mut r, "request.completed", json!({})))
                .unwrap();
        }
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let sender = Revoke {
            other: RefCell::new(Ledger::open(&w).unwrap()),
            hook: &hook,
            success,
        };
        assert_eq!(deliver_due(&mut db, &sender).unwrap(), 1);
        assert_eq!(states(&db), vec![("dead".into(), 1); 16]);
        let late = db
            .read()
            .get("webhook_late_receipt", "1:1")
            .unwrap()
            .unwrap();
        assert_eq!(late["status"] == 202, success);
        assert_eq!(late["error"].is_string(), !success);
        let old = db
            .read()
            .get("webhook", hook["webhook_id"].as_str().unwrap())
            .unwrap()
            .unwrap();
        assert!(old.get("secret").is_none());
    }
}

#[test]
fn old_claim_cannot_finish_a_newer_attempt() {
    let (_dir, mut db) = ledger();
    one_pending(&mut db);
    let first = db.write(|tx| tx.outbox_claim(now(), 1, 1)).unwrap();
    db.write(|tx| tx.outbox_claim(now() + 2, 60_000, 1))
        .unwrap();
    db.write(|tx| tx.finish_delivery(&first[0], &Ok(200)))
        .unwrap();
    assert_eq!(states(&db), vec![("sending".into(), 2)]);
}
