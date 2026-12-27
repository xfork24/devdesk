//! The outbox references immutable, public events only. Its target comes from
//! the private Control config. A timeout is not a negative acknowledgement.
use super::*;
use crate::services::webhooks;
use devdesk_adapters::outbound_http;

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
fn advance(c: &Cluster, client: &outbound_http::Client) -> Outcome<bool> {
    let target = &c.cfg["webhook"];
    let url = text(target, "url")?;
    let secret = text(target, "secret")?;
    let claim = c.db.shared(|t| {
        t.turn("webhook")?;
        let Some(mut job) = t.ready("webhook")?.into_iter().next() else {
            return Ok(None);
        };
        let previous = job["attempt"].as_u64().ok_or("invalid_attempt")?;
        if previous >= 8 || job["target"] != hash(&url) {
            // Never deliver an old event to a new target. Retain a dead
            // letter for review without blocking the rest of the outbox.
            job["state"] = json!("dead");
            job["reason"] = if previous >= 8 {
                json!("attempts_exhausted")
            } else {
                json!("target_changed")
            };
            t.put("webhook", text(&job, "id")?, &job, None)?;
            return Ok(None);
        }
        let attempt = previous + 1;
        job["attempt"] = json!(attempt);
        job["lease"] = json!(id());
        job["sent_at"] = json!(t.now / 1000);
        t.put("webhook", text(&job, "id")?, &job, Some(t.now + 60000))?;
        Ok(Some(job))
    })?;
    let Some(mut job) = claim else {
        return Ok(false);
    };
    let key = text(&job, "id")?.to_owned();
    let body = serde_json::to_vec(&payload(&job)).map_err(|_| "invalid_payload")?;
    let stamp = job["sent_at"].as_u64().ok_or("invalid_time")?;
    let headers = vec![
        ("Content-Type".to_owned(), "application/json".to_owned()),
        ("X-DevDesk-Delivery".to_owned(), key.clone()),
        (
            "X-DevDesk-Event".to_owned(),
            text(&job["event"], "type")?.to_owned(),
        ),
        ("X-DevDesk-Timestamp".to_owned(), stamp.to_string()),
        (
            "X-DevDesk-Signature".to_owned(),
            webhooks::signature(secret, stamp, &body),
        ),
    ];
    let result = client.post(url, &headers, &body);
    c.db.shared(|t| {
        t.turn("webhook")?;
        let original = t.get("webhook", &key)?;
        checked(original["lease"] == job["lease"], "stale")?;
        let attempt = job["attempt"].as_u64().ok_or("invalid_attempt")? as u32;
        let (state, due) = match result {
            Ok(_) => ("delivered", None),
            Err(e) if e.retryable() && attempt < 8 => {
                ("retry", Some(t.now + webhooks::backoff_ms(attempt)))
            }
            Err(_) => ("dead", None),
        };
        job["state"] = json!(state);
        t.put("webhook", &key, &job, due)?;
        Ok(true)
    })
}
pub(super) fn start(c: Arc<Cluster>) -> Outcome<()> {
    if c.cfg["webhook"].is_null() {
        return Ok(());
    }
    let target = &c.cfg["webhook"];
    outbound_http::parse_target(text(target, "url")?, false).map_err(|_| "invalid_webhook")?;
    checked(text(target, "secret")?.len() >= 32, "invalid_webhook")?;
    let client = outbound_http::Client::strict().map_err(|e| e.code)?;
    std::thread::spawn(move || {
        while !lease::leaving() {
            match advance(&c, &client) {
                Ok(true) => continue,
                Ok(false) => (),
                Err(code) => eprintln!("webhook: {code}"),
            }
            std::thread::sleep(Duration::from_millis(500))
        }
    });
    Ok(())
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
    let c = Cluster::open(true).unwrap();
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
}
