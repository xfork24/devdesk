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
    let claim = c.db.write(|t| {
        let Some(mut job) = t.ready("webhook")?.into_iter().next() else {
            return Ok(None);
        };
        checked(job["target"] == hash(&url), "webhook_target_changed")?;
        let attempt = job["attempt"].as_u64().unwrap_or(0) + 1;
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
    c.db.write(|t| {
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
        loop {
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
