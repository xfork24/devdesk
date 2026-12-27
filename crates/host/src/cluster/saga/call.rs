//! One call to a target: from the permit, which is consumed first, to the stored answer. Every
//! call runs on its own thread, so a target that hangs holds up nobody else.
use super::{driver::*, *};
use std::time::Instant;

pub(super) struct Call {
    id: String,
    target: String,
    request: String,
    key: String,
    /// What to ask. An execution gets its body only when its permit is consumed.
    query: Option<Value>,
}

/// An execution whose permit is consumed. `until`: when the first question about it is due.
struct Dispatch {
    body: Value,
    revision: Value,
    until: u64,
}

/// `send_by` ends the right to send. `expires` is how long the target may still act on it.
struct Limits {
    now: u64,
    send_by: u64,
    expires: u64,
}

impl Call {
    fn new(id: &str, body: &Value, query: Option<Value>) -> Outcome<Self> {
        Ok(Self {
            id: id.to_owned(),
            target: text(body, "target")?.to_owned(),
            request: text(body, "request")?.to_owned(),
            key: text(body, "key")?.to_owned(),
            query,
        })
    }
    pub(super) fn query(id: &str, body: Value) -> Outcome<Self> {
        Self::new(id, &body.clone(), Some(body))
    }
    pub(super) fn permitted(id: &str, body: &Value) -> Outcome<Self> {
        Self::new(id, body, None)
    }

    pub(super) fn run(self, c: &Cluster) {
        let actor = &c.cfg["adapter_identity"];
        let Err(code) = self.carry(c, actor) else {
            return;
        };
        eprintln!("saga adapter: {} {}: {code}", self.target, self.key);
        if let Err(error) = c.authorized(actor, |t| self.failed(t, &code)) {
            eprintln!("saga adapter: {error}");
        }
    }

    fn carry(&self, c: &Cluster, actor: &Value) -> Outcome<()> {
        let body = match &self.query {
            Some(body) => body.clone(),
            None => {
                barrier(c, "permit");
                let sent = c.authorized(actor, |t| self.consume(c, t))?;
                barrier(c, "dispatch");
                // Losing this race leaves Sent + probe intact. Never reissue the payload.
                let asked = Instant::now();
                let limits = c.authorized(actor, |t| sent.recheck(c, t))?;
                // The synchronous commit wait itself can outlive the lease. Only elapsed time
                // counts: the clock of this machine may differ from the store's.
                let left = limits.send_by.saturating_sub(limits.now);
                checked(asked.elapsed() < Duration::from_millis(left), "stale_lease")?;
                let mut body = sent.body;
                body["expires_at"] = json!(limits.expires);
                body
            }
        };
        let answer = wire::exchange(c, &body)?;
        barrier(c, "receipt");
        c.authorized(actor, |t| {
            lane::leave(t, &self.target, &self.id)?;
            ingest(c, t, &self.request, &answer, None).map(drop)
        })
    }

    /// The request keeps why its target gave no usable answer, until there is one.
    fn failed(&self, t: &mut Tx, code: &str) -> Outcome<()> {
        lane::leave(t, &self.target, &self.id)?;
        let mut r = t.get("request", &self.request)?;
        if r["saga_next"]["op"] != "probe" || r["saga_next"]["key"] != self.key {
            return Ok(());
        }
        let trouble = json!({"code":code,"target":self.target,"at":t.now});
        r["saga_ops"][&self.key]["trouble"] = trouble.clone();
        r["saga_next"]["trouble"] = trouble;
        t.put("request", &self.request, &r, None)
    }

    fn consume(&self, c: &Cluster, t: &mut Tx) -> Outcome<Dispatch> {
        let job = t.get("saga_outbox", &self.request)?;
        let mut r = t.get("request", &self.request)?;
        checked(
            job["lease"] == hash(&self.id)
                && job["revision"] == r["revision"]
                && job["generation"] == c.cfg["generation"]
                && job["node"] == c.node
                && job["until"].as_u64().is_some_and(|v| v > t.now),
            "stale_lease",
        )?;
        let key = text(&job, "key")?;
        check(c, t, &r, key, true)?;
        let mut state = t.get("meta", "transactions")?;
        let row = tx::planned(&state, &self.request, key).map_err(|e| e.code)?;
        let result = apply(
            &mut state,
            &self.request,
            t.now,
            permission(&row),
            &self.id,
            &hash(&("dispatch", key, &row["attempt"])),
            json!({"kind":"dispatch","key":key,"attempt":row["attempt"]}),
        )?;
        checked(result["dispatch"].is_object(), "dispatch_consumed")?;
        let schedule = wire::probes(&wire::certificate(&c.cfg["saga_targets"][&self.target])?)?;
        let sender = authority(&self.request, t.now, permission(&row), &self.id);
        tx::saga::declare_probes(
            &mut state,
            &sender,
            key,
            schedule.after_ms,
            &schedule.pauses_ms,
            schedule.idle_ms,
        )
        .map_err(|e| e.code)?;
        commit(c, t, &mut r, &state, "saga.dispatched")?;
        let query_at = t.now.saturating_add(schedule.after_ms);
        Ok(Dispatch {
            body: request(&r, key, &row, result["dispatch"].clone()),
            revision: r["revision"].clone(),
            until: job["until"].as_u64().ok_or("stale_lease")?.min(query_at),
        })
    }
}

impl Dispatch {
    fn recheck(&self, c: &Cluster, t: &mut Tx) -> Outcome<Limits> {
        let request_id = text(&self.body, "request")?;
        let key = text(&self.body, "key")?;
        let r = t.get("request", request_id)?;
        checked(
            !terminal(&r)
                && r["revision"] == self.revision
                && t.now < self.until
                && r["saga_blocker"].is_null(),
            "stale_lease",
        )?;
        let rule = check(c, t, &r, key, true)?;
        let cert = wire::certificate(&c.cfg["saga_targets"][&rule.target])?;
        let reverse = r["saga_ops"][key]["reverse"].is_string();
        let role = if reverse {
            tx::Permission::Compensator
        } else {
            tx::Permission::Worker
        };
        let ledger = t.get("meta", "transactions")?;
        let attempt = self.body["attempt"].as_u64().ok_or("invalid_attempt")?;
        let sender = authority(request_id, t.now, role, "");
        let mut expires =
            tx::saga::egress_deadline(&ledger, &sender, key, attempt).map_err(|e| e.code)?;
        let until = |value: &Value| value.as_u64().unwrap_or(u64::MAX);
        let mut send_by = self
            .until
            .min(cert["valid_until"].as_u64().ok_or("unproven_target")?)
            .min(until(&c.cfg["adapter_identity"]["expires_at"]));
        if !reverse {
            expires = expires.min(until(&r["deadline"]));
            send_by = send_by.min(until(&c.cfg["capability_snapshot"]["expires_at"]));
        }
        Ok(Limits {
            now: t.now,
            send_by: send_by.min(expires),
            expires,
        })
    }
}

fn barrier(c: &Cluster, phase: &str) {
    if c.cfg["saga_fixture"] != true {
        return;
    }
    let path = std::path::Path::new(phase);
    if path.exists() {
        let _ = std::fs::write(format!("{phase}.ready"), "");
        while path.exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
