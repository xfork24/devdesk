//! Webhooks: push the events an external platform could otherwise read from /service/feed.
//!
//! Intent first. An event and its outbox rows commit in the same ledger transaction, so a
//! crash can neither lose a delivery nor create one for an event that never happened. The
//! HTTP call runs outside any transaction, and its receipt is recorded afterwards. A call
//! whose outcome is unknown (the Host died while sending) is repeated after its lease
//! expires with the same `X-DevDesk-Delivery` id, so a receiver deduplicates by that id.
use super::*;
use devdesk_adapters::outbound_http::{self, SendError};
use rusqlite::params;
use sha2::{Digest, Sha256};

/// Delivery attempts before a payload is given up on (it stays readable as `dead`).
pub(super) const MAX_ATTEMPTS: u32 = 8;
/// How long a claimed delivery is left alone before it counts as lost and is sent again.
const LEASE_MS: u64 = 60_000;
const MAX_WEBHOOKS_PER_SCOPE: usize = 8;
const BATCH: i64 = 16;
const DEFAULT_EVENTS: &[&str] = &[
    "request.completed",
    "request.failed",
    "request.cancelled",
    "interaction.required",
    "file.available",
];

/// Where deliveries go. Production uses [`outbound_http::Client`]; tests use a fake.
pub(super) trait Sender {
    fn send(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> std::result::Result<u16, SendError>;
}

impl Sender for outbound_http::Client {
    fn send(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> std::result::Result<u16, SendError> {
        self.post(url, headers, body)
    }
}

pub(super) fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let pad = |byte: u8| k.iter().map(|b| b ^ byte).collect::<Vec<u8>>();
    let mut inner = Sha256::new();
    inner.update(pad(0x36));
    inner.update(message);
    let mut outer = Sha256::new();
    outer.update(pad(0x5c));
    outer.update(inner.finalize());
    outer
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `X-DevDesk-Signature: v1=<hex>` is HMAC-SHA256 of `"<timestamp>.<body>"` with the
/// webhook secret; `X-DevDesk-Timestamp` is that timestamp (seconds). A receiver rejects a
/// timestamp that is too old, which stops a captured delivery from being replayed.
pub(crate) fn signature(secret: &str, timestamp: u64, body: &[u8]) -> String {
    let mut message = format!("{timestamp}.").into_bytes();
    message.extend_from_slice(body);
    format!("v1={}", hmac_sha256_hex(secret.as_bytes(), &message))
}

pub(crate) fn backoff_ms(attempts: u32) -> u64 {
    30_000u64
        .saturating_mul(1u64 << attempts.saturating_sub(1).min(7))
        .min(3_600_000)
}

fn webhook_id(url: &str, scope: &str, at: u64) -> String {
    format!("wh_{}", &hash(&(url, scope, at, uid()))[..24])
}

/// `service.webhook_create`: register a destination for the events of one scope and source.
pub(super) fn create(tx: &Tx<'_>, scope: &str, p: &Value) -> Result<Value> {
    let url = text(p, "url")?;
    outbound_http::parse_target(url, false).map_err(|e| err("invalid_params", e.describe()))?;
    let source = text(p, "source")?;
    let organization = p
        .get("organization")
        .map(|_| text(p, "organization"))
        .transpose()?;
    let events: Vec<String> = match p.get("events") {
        None => DEFAULT_EVENTS.iter().map(|e| e.to_string()).collect(),
        Some(list) => list
            .as_array()
            .filter(|l| !l.is_empty())
            .ok_or_else(invalid)?
            .iter()
            .map(|e| {
                e.as_str()
                    .filter(|e| store::EVENT_TYPES.contains(e))
                    .map(str::to_owned)
                    .ok_or_else(|| err("invalid_params", "未知的事件类型"))
            })
            .collect::<Result<_>>()?,
    };
    if tx.webhooks(scope)?.len() >= MAX_WEBHOOKS_PER_SCOPE {
        return Err(err("invalid_params", "该服务的 webhook 数量已达上限"));
    }
    let at = now();
    let id = webhook_id(url, scope, at);
    let secret = format!(
        "whsec_{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    );
    tx.put(
        "webhook",
        &id,
        &json!({"scope":scope,"url":url,"events":events,"source":source,"organization":organization,
            "secret":secret,"active":true,"created_at":at}),
    )?;
    Ok(json!({"webhook_id":id,"secret":secret,"url":url,"events":events}))
}

/// `service.webhook_revoke`: stop the destination and give up its undelivered payloads.
pub(super) fn revoke(tx: &Tx<'_>, scope: &str, p: &Value) -> Result<Value> {
    let id = text(p, "webhook_id")?;
    let mut hook = tx
        .get("webhook", id)?
        .filter(|h| h["scope"] == scope)
        .ok_or_else(denied)?;
    hook["active"] = json!(false);
    hook["revoked_at"] = json!(now());
    hook.as_object_mut().ok_or_else(invalid)?.remove("secret");
    tx.put("webhook", id, &hook)?;
    let cancelled = tx.outbox_close(id, "webhook revoked")?;
    Ok(json!({"revoked":true,"dropped":cancelled}))
}

/// `service.webhooks`: the destinations of a scope, without their secrets, with their backlog.
pub(super) fn list(tx: &Tx<'_>, scope: &str) -> Result<Value> {
    let items = tx
        .webhooks(scope)?
        .into_iter()
        .map(|(id, mut hook)| {
            hook.as_object_mut().map(|o| o.remove("secret"));
            hook["webhook_id"] = json!(id);
            hook
        })
        .collect::<Vec<_>>();
    let mut out = Vec::new();
    for mut hook in items {
        let counts = tx.outbox_counts(hook["webhook_id"].as_str().unwrap_or_default())?;
        hook["backlog"] = counts;
        out.push(hook);
    }
    Ok(json!({"items":out}))
}

/// Called inside the transaction that records `event`. Idempotent per (webhook, event).
pub(super) fn enqueue(tx: &Tx<'_>, request: &Value, event: &Value, event_rowid: i64) -> Result<()> {
    // A child of a nested call is internal: external callers never see it either.
    if request["parent_request_id"].is_string() {
        return Ok(());
    }
    let Some(scope) = request["scope"].as_str() else {
        return Ok(());
    };
    for (id, hook) in tx.webhooks(scope)? {
        let wants = hook["active"] == true
            && hook["source"] == request["source"]
            && hook["organization"].as_str() == request["organization"].as_str()
            && hook["events"]
                .as_array()
                .is_some_and(|e| e.contains(&event["type"]));
        if !wants {
            continue;
        }
        let delivery = format!("{id}:{event_rowid}");
        let body = json!({"id":delivery,"type":event["type"],"request_id":event["request_id"],
            "seq":event["seq"],"time_ms":event["time_ms"],"data":event});
        tx.outbox_add(&id, event_rowid, &body.to_string())?;
    }
    Ok(())
}

pub(super) struct Claim {
    pub(super) id: i64,
    pub(super) delivery: String,
    pub(super) event_type: String,
    pub(super) attempts: u32,
    pub(super) body: String,
    pub(super) url: String,
    pub(super) secret: String,
}

/// One delivery pass: claim due payloads, send them outside the transaction, record receipts.
/// Returns how many were sent (successfully or not).
pub(super) fn deliver_due(db: &mut Ledger, sender: &dyn Sender) -> Result<usize> {
    let at = now();
    // Avoid contending with active service requests for a writer on idle ticks.
    // The transactional claim still rechecks eligibility after any racing worker.
    if !db.read().outbox_has_due(at)? {
        return Ok(0);
    }
    let claims = db.write(|tx| tx.outbox_claim(at, LEASE_MS, BATCH))?;
    let mut sent = 0;
    for claim in claims {
        let seconds = now() / 1000;
        let body = claim.body.as_bytes();
        let headers = vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            ("X-DevDesk-Delivery".to_owned(), claim.delivery.clone()),
            ("X-DevDesk-Event".to_owned(), claim.event_type.clone()),
            ("X-DevDesk-Timestamp".to_owned(), seconds.to_string()),
            (
                "X-DevDesk-Signature".to_owned(),
                signature(&claim.secret, seconds, body),
            ),
        ];
        // Dispatch starts at this final check. Never keep a writer across network I/O.
        if !db.read().dispatchable(&claim, now())? {
            continue;
        }
        sent += 1;
        let outcome = sender.send(&claim.url, &headers, body);
        db.write(|tx| tx.finish_delivery(&claim, &outcome))?;
    }
    Ok(sent)
}

impl Tx<'_> {
    pub(super) fn webhooks(&self, scope: &str) -> Result<Vec<(String, Value)>> {
        let mut q = self
            .0
            .prepare("SELECT k, v FROM entries WHERE kind='webhook' AND json_extract(v,'$.scope')=?1 AND json_extract(v,'$.active')=1 ORDER BY k")
            .map_err(store::db_error)?;
        q.query_map([scope], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(store::db_error)?
        .map(|row| {
            let (id, body) = row.map_err(store::db_error)?;
            Ok((id, store::decode(body)?))
        })
        .collect()
    }
    pub(super) fn outbox_add(&self, webhook: &str, event: i64, body: &str) -> Result<()> {
        self.0
            .execute(
                "INSERT OR IGNORE INTO outbox(webhook,event,state,attempts,next_at,body,created_at)
                 VALUES(?1,?2,'pending',0,?3,?4,?3)",
                params![webhook, event, now(), body],
            )
            .map_err(store::db_error)?;
        Ok(())
    }
    pub(super) fn outbox_close(&self, webhook: &str, why: &str) -> Result<usize> {
        self.0
            .execute(
                "UPDATE outbox SET state='dead', last_error=?2 WHERE webhook=?1 AND state IN ('pending','sending')",
                params![webhook, why],
            )
            .map_err(store::db_error)
    }
    pub(super) fn outbox_counts(&self, webhook: &str) -> Result<Value> {
        let mut out = json!({"pending":0,"delivered":0,"dead":0});
        let mut q = self
            .0
            .prepare("SELECT CASE state WHEN 'sending' THEN 'pending' ELSE state END, COUNT(*) FROM outbox WHERE webhook=?1 GROUP BY 1")
            .map_err(store::db_error)?;
        for row in q
            .query_map([webhook], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(store::db_error)?
        {
            let (state, n) = row.map_err(store::db_error)?;
            out[state] = json!(n);
        }
        Ok(out)
    }
    fn outbox_has_due(&self, at: u64) -> Result<bool> {
        self.0
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM outbox WHERE state IN ('pending','sending') AND next_at<=?1)",
                [at],
                |row| row.get(0),
            )
            .map_err(store::db_error)
    }
    /// Claim due rows: a pending row, or a sending row whose lease ran out (its outcome is unknown).
    pub(super) fn outbox_claim(&self, at: u64, lease: u64, limit: i64) -> Result<Vec<Claim>> {
        let rows = {
            let mut q = self
                .0
                .prepare(
                    "SELECT o.id, o.webhook, o.event, o.attempts, o.body, w.v FROM outbox o
                     LEFT JOIN entries w ON w.kind='webhook' AND w.k=o.webhook
                     WHERE o.state IN ('pending','sending') AND o.next_at<=?1 ORDER BY o.id LIMIT ?2",
                )
                .map_err(store::db_error)?;
            q.query_map(params![at, limit], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, u32>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(store::db_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(store::db_error)?
        };
        let mut claims = Vec::new();
        for (id, webhook, event, attempts, body, hook) in rows {
            let hook = hook.map(store::decode).transpose()?;
            let Some(hook) = hook.filter(|h| h["active"] == true) else {
                self.outbox_dead(id, "webhook is gone")?;
                continue;
            };
            self.0
                .execute(
                    "UPDATE outbox SET state='sending', attempts=attempts+1, next_at=?2 WHERE id=?1",
                    params![id, at + lease],
                )
                .map_err(store::db_error)?;
            claims.push(Claim {
                id,
                delivery: format!("{webhook}:{event}"),
                event_type: store::decode(body.clone())?["type"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                attempts: attempts + 1,
                body,
                url: text(&hook, "url")?.to_owned(),
                secret: text(&hook, "secret")?.to_owned(),
            });
        }
        Ok(claims)
    }
    fn dispatchable(&self, claim: &Claim, at: u64) -> Result<bool> {
        self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM outbox o JOIN entries w ON w.kind='webhook' AND w.k=o.webhook
              WHERE o.id=?1 AND o.state='sending' AND o.attempts=?2 AND o.next_at>?3
                AND json_extract(w.v,'$.active')=1)",
            params![claim.id,claim.attempts,at], |r| r.get(0)).map_err(store::db_error)
    }

    pub(super) fn finish_delivery(
        &self,
        claim: &Claim,
        outcome: &std::result::Result<u16, SendError>,
    ) -> Result<()> {
        let at = now();
        let (state, next) = match outcome {
            Ok(_) => ("delivered", at),
            Err(e) if e.retryable() && claim.attempts < MAX_ATTEMPTS => {
                ("pending", at + backoff_ms(claim.attempts))
            }
            Err(_) => ("dead", at),
        };
        let why = outcome.as_ref().err().map(SendError::describe);
        let changed = self
            .0
            .execute(
                "UPDATE outbox SET state=?3,next_at=?4,delivered_at=?5,last_error=?6
             WHERE id=?1 AND attempts=?2 AND state='sending'",
                params![
                    claim.id,
                    claim.attempts,
                    state,
                    next,
                    outcome.is_ok().then_some(at),
                    why
                ],
            )
            .map_err(store::db_error)?;
        if changed == 0 {
            // Revocation, purge or a newer claim won. Audit the actual response separately.
            self.put(
                "webhook_late_receipt",
                &format!("{}:{}", claim.id, claim.attempts),
                &json!({"delivery":claim.delivery,"attempt":claim.attempts,"at":at,
                    "status":outcome.as_ref().ok(),"error":why}),
            )?;
        }
        Ok(())
    }
    pub(super) fn outbox_dead(&self, id: i64, why: &str) -> Result<()> {
        self.0
            .execute(
                "UPDATE outbox SET state='dead', last_error=?2 WHERE id=?1",
                params![id, why],
            )
            .map_err(store::db_error)?;
        Ok(())
    }
}

/// One scheduler pass for the production sender. The TLS configuration is built once.
pub(super) fn run(app: &App) -> Result<usize> {
    static CLIENT: std::sync::OnceLock<std::result::Result<outbound_http::Client, String>> =
        std::sync::OnceLock::new();
    let client = CLIENT
        .get_or_init(|| outbound_http::Client::strict().map_err(|e| e.message))
        .as_ref()
        .map_err(|why| err("config", why.clone()))?;
    let w = app.workspace()?;
    let mut db = Ledger::open(&w)?;
    deliver_due(&mut db, client)
}
