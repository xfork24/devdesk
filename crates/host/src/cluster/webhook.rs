//! The outbox references immutable, public events only. Its target comes from
//! the private Control config. A timeout is not a negative acknowledgement.
use super::*;
use crate::services::webhooks;
use devdesk_adapters::outbound_http;

/// How often one message is sent before somebody has to look at it.
const ATTEMPTS: u64 = 8;

pub(super) fn enqueue(t: &mut Tx, r: &Value, event: &Value) -> Outcome<()> {
    let Some(target) = r["webhook"].as_str() else {
        return Ok(());
    };
    if !matches!(
        event["type"].as_str(),
        Some("interaction.required" | "request.completed" | "request.failed" | "request.cancelled")
    ) {
        return Ok(());
    }
    let body = api::transport::exposed(event);
    let key = hash(&(target, &body["request_id"], &body["seq"]));
    if !t.get("webhook", &key)?.is_null() {
        return Ok(());
    }
    t.put(
        "webhook",
        &key,
        &json!({"id":key,"target":target,"event":body,"attempt":0}),
        Some(t.now),
    )
}
fn payload(job: &Value) -> Value {
    let event = &job["event"];
    json!({"id":job["id"],"type":event["type"],"request_id":event["request_id"],
        "time_ms":event["time_ms"],"seq":event["seq"],"data":event})
}
/// The signature covers the time and the body. The identity stays the same in every attempt, so
/// that a receiver recognizes a message it has already taken.
pub(super) fn headers(
    secret: &str,
    job: &Value,
    kind: &str,
    body: &[u8],
) -> Outcome<Vec<(String, String)>> {
    let stamp = job["sent_at"].as_u64().ok_or("invalid_time")?;
    let pairs = [
        ("Content-Type", "application/json".to_owned()),
        ("X-DevDesk-Delivery", text(job, "id")?.to_owned()),
        ("X-DevDesk-Event", kind.to_owned()),
        ("X-DevDesk-Timestamp", stamp.to_string()),
        (
            "X-DevDesk-Signature",
            webhooks::signature(secret, stamp, body),
        ),
    ];
    let pairs = pairs.into_iter();
    Ok(pairs
        .map(|(name, value)| (name.to_owned(), value))
        .collect())
}

/// Nobody sends it any more until an administrator says so. The rest of the outbox goes on.
fn bury(c: &Cluster, t: &Tx, job: &mut Value, reason: &str) {
    job["state"] = json!("dead");
    job["reason"] = json!(reason);
    job["dead_at"] = json!(t.now);
    job["node"] = json!(c.node);
    let _about = c.about(job["event"]["request_id"].as_str());
    let what = json!({"delivery":job["id"],"attempt":job["attempt"],"message":job["last_error"]});
    journal::failed(Error, "webhook.dead", reason, what);
}

fn claim(c: &Cluster, t: &mut Tx, url: &str) -> Outcome<Option<Value>> {
    t.turn("webhook")?;
    let Some(mut job) = t.ready("webhook")?.into_iter().next() else {
        return Ok(None);
    };
    let key = text(&job, "id")?.to_owned();
    let previous = job["attempt"].as_u64().ok_or("invalid_attempt")?;
    let reason = if job["target"] != hash(&url) {
        // Never deliver an old event to a new target.
        Some("target_changed")
    } else if previous >= ATTEMPTS {
        Some("attempts_exhausted")
    } else {
        None
    };
    if let Some(reason) = reason {
        bury(c, t, &mut job, reason);
        t.put("webhook", &key, &job, None)?;
        return Ok(None);
    }
    job["attempt"] = json!(previous + 1);
    job["lease"] = json!(id());
    job["node"] = json!(c.node);
    job["sent_at"] = json!(t.now / 1000);
    t.put("webhook", &key, &job, Some(t.now + 60000))?;
    Ok(Some(job))
}

/// What the job is after this answer, and when it is due again.
fn answered(
    c: &Cluster,
    t: &Tx,
    job: &mut Value,
    answer: &Result<u16, outbound_http::SendError>,
) -> Outcome<Option<u64>> {
    let attempt = job["attempt"].as_u64().ok_or("invalid_attempt")?;
    let Err(why) = answer else {
        job["state"] = json!("delivered");
        return Ok(None);
    };
    job["last_error"] = json!(why.describe());
    if !why.retryable() {
        bury(c, t, job, "receiver_refused");
        return Ok(None);
    }
    if attempt >= ATTEMPTS {
        bury(c, t, job, "attempts_exhausted");
        return Ok(None);
    }
    job["state"] = json!("retry");
    Ok(Some(t.now + webhooks::backoff_ms(attempt as u32)))
}

fn advance(c: &Cluster, client: &outbound_http::Client) -> Outcome<bool> {
    let target = &c.cfg["webhook"];
    let url = text(target, "url")?;
    let Some(mut job) = c.db.shared(|t| claim(c, t, url))? else {
        return Ok(false);
    };
    let key = text(&job, "id")?.to_owned();
    let body = serde_json::to_vec(&payload(&job)).map_err(|_| "invalid_payload")?;
    let kind = text(&job["event"], "type")?;
    let headers = headers(text(target, "secret")?, &job, kind, &body)?;
    let answer = client.post(url, &headers, &body);
    c.db.shared(|t| {
        t.turn("webhook")?;
        let original = t.get("webhook", &key)?;
        checked(original["lease"] == job["lease"], "stale")?;
        let due = answered(c, t, &mut job, &answer)?;
        t.put("webhook", &key, &job, due)?;
        Ok(true)
    })
}
pub(super) fn job(c: &Arc<Cluster>) -> Outcome<Option<background::Job>> {
    let target = &c.cfg["webhook"];
    if target.is_null() {
        return Ok(None);
    }
    outbound_http::parse_target(text(target, "url")?, false).map_err(|_| "invalid_webhook")?;
    checked(text(target, "secret")?.len() >= 32, "invalid_webhook")?;
    let client = outbound_http::Client::strict().map_err(|e| e.code)?;
    let pause = Duration::from_millis(500);
    Ok(Some(background::Job::when(
        c,
        "webhook",
        &["webhook"],
        pause,
        move |c| advance(c, &client),
    )))
}
#[cfg(test)]
#[test]
fn redaction_and_redelivery_have_stable_identity() {
    let internal = json!({"request_id":"A","type":"request.completed","time_ms":1,"seq":4,"status":"completed","node":"sensitive","token":"sensitive","input":"sensitive"});
    let mut job = json!({"id":"same","event":api::transport::exposed(&internal),"attempt":1});
    let first = payload(&job);
    assert!(!first.to_string().contains("sensitive"));
    job["attempt"] = json!(2);
    assert_eq!(first, payload(&job))
}

/// Run by domain_runtime H in two separate test processes. The test client
/// has no route to a non-loopback destination. Production stays HTTPS-only.
#[test]
#[ignore = "requires the local PostgreSQL and callback fixture"]
fn local_delivery_replica() {
    struct Local;
    impl outbound_http::Resolver for Local {
        fn resolve(&self, host: &str, _: u16) -> std::io::Result<Vec<std::net::IpAddr>> {
            assert_eq!(host, "receiver.example.test");
            Ok(vec![std::net::Ipv4Addr::LOCALHOST.into()])
        }
    }
    let c = Cluster::open().unwrap();
    let target = hash(&text(&c.cfg["webhook"], "url").unwrap());
    let event = json!({"request_id":"callback","type":"request.completed","time_ms":1,
        "seq":4,"status":"completed","node":"private","token":"private","input":"private"});
    let r = json!({"webhook":target});
    let key = hash(&(&target, &event["request_id"], &event["seq"]));
    let client = outbound_http::Client::permissive_for_tests(Arc::new(Local));
    let first = c.cfg["bootstrap"] == true;
    c.db.write(|t| {
        enqueue(t, &r, &event)?;
        let job = t.get("webhook", &key)?;
        if !first {
            assert_eq!(job["state"], "retry");
            assert!(t.ready("webhook")?.is_empty());
            // Advance only this fixture's retry deadline.
            t.put("webhook", &key, &job, Some(t.now))?;
        }
        Ok(())
    })
    .unwrap();
    assert!(advance(&c, &client).unwrap());
    c.db.write(|t| {
        enqueue(t, &r, &event)?;
        let job = t.get("webhook", &key)?;
        assert_eq!(job["attempt"], if first { 1 } else { 2 });
        assert_eq!(job["state"], if first { "retry" } else { "delivered" });
        Ok(())
    })
    .unwrap();
    assert!(!advance(&c, &client).unwrap());
    if first {
        return;
    }
    // Given up, and sent again by an administrator: the receiver gets the same event.
    c.db.write(|t| {
        let mut job = t.get("webhook", &key)?;
        bury(&c, t, &mut job, "receiver_refused");
        t.put("webhook", &key, &job, None)
    })
    .unwrap();
    let admin = json!({"principal":"admin","role":"admin"});
    let order =
        json!({"action":"resend","reason":"it is back","command_id":"again","deliveries":[key]});
    deliveries::handle(&c, &admin, deliveries::METHODS[1], &order).unwrap();
    assert!(advance(&c, &client).unwrap());
    let job = c.db.read(|t| t.get("webhook", &key)).unwrap();
    assert_eq!(
        (&job["state"], &job["resent"]),
        (&json!("delivered"), &json!(1))
    );
}
