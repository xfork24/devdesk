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
        let _about = c.about(Some(&self.request));
        let actor = &c.cfg["adapter_identity"];
        let Err(code) = self.carry(c, actor) else {
            return;
        };
        self.note("target.call_failed", &code);
        if let Err(error) = c.together(actor, |t| self.failed(t, &code)) {
            self.note("target.failure_not_recorded", &error);
        }
    }

    fn note(&self, event: &'static str, code: &str) {
        let what = json!({"target":self.target,"key":self.key});
        journal::failed(Warn, event, code, what);
    }

    fn carry(&self, c: &Cluster, actor: &Value) -> Outcome<()> {
        let body = match &self.query {
            Some(body) => body.clone(),
            None => {
                barrier(c, "permit");
                let sent = c.together(actor, |t| self.consume(c, t))?;
                barrier(c, "dispatch");
                match sent.release(c, actor) {
                    Ok(body) => body,
                    Err(code) => {
                        // Only this thread had the payload, and it gives it up here.
                        if let Err(error) = c.together(actor, |t| self.never_sent(c, t, &sent)) {
                            self.note("target.unsent_not_recorded", &error);
                        }
                        return Err(code);
                    }
                }
            }
        };
        let began = Instant::now();
        let answer = wire::exchange(c, &body);
        let kind = if self.query.is_some() { "ask" } else { "send" };
        let outcome = if answer.is_ok() { "answered" } else { "failed" };
        let names = ("devdesk_target_calls_total", "devdesk_target_call_seconds");
        metrics::attempt(
            names,
            &[("target", &self.target), ("kind", kind)],
            outcome,
            began,
        );
        let answer = answer?;
        barrier(c, "receipt");
        c.together(actor, |t| {
            ingest(c, t, &self.request, &answer, None)?;
            lane::leave(t, &self.target, &self.id)
        })
    }

    /// The request keeps why its target gave no usable answer, until there is one.
    fn failed(&self, t: &mut Tx, code: &str) -> Outcome<()> {
        let mut r = t.get("request", &self.request)?;
        lane::leave(t, &self.target, &self.id)?;
        if r["saga_next"]["op"] != "probe" || r["saga_next"]["key"] != self.key {
            return Ok(());
        }
        let trouble = json!({"code":code,"target":self.target,"at":t.now});
        r["saga_ops"][&self.key]["trouble"] = trouble.clone();
        r["saga_next"]["trouble"] = trouble;
        t.put("request", &self.request, &r, None)
    }

    /// Notes that this attempt never left. Its target still has to prove it.
    fn never_sent(&self, c: &Cluster, t: &mut Tx, sent: &Dispatch) -> Outcome<()> {
        let mut r = t.get("request", &self.request)?;
        let mut ledger = t.get("meta", "transactions")?;
        let row = tx::planned(&ledger, &self.request, &self.key).map_err(|e| e.code)?;
        let sender = authority(&self.request, t.now, permission(&row), &self.id);
        tx::saga::never_sent(&mut ledger, &sender, &self.key, sent.attempt()?)
            .map_err(|e| e.code)?;
        t.put("meta", "transactions", &ledger, None)?;
        let after = tx::planned(&ledger, &self.request, &self.key).map_err(|e| e.code)?;
        if after["stage"] != "conflict" {
            return Ok(());
        }
        r["tx_discrepancy"] = json!(true);
        if terminal(&r) {
            return t.put("request", &self.request, &r, None);
        }
        commit(c, t, &mut r, &ledger, "saga.observed")
    }

    fn consume(&self, c: &Cluster, t: &mut Tx) -> Outcome<Dispatch> {
        let mut r = t.get("request", &self.request)?;
        let job = t.get("saga_outbox", &self.request)?;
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
    fn attempt(&self) -> Outcome<u64> {
        Ok(self.body["attempt"].as_u64().ok_or("invalid_attempt")?)
    }

    /// The payload, if it may still leave. Losing this race leaves Sent + probe intact. Never
    /// reissue the payload.
    fn release(&self, c: &Cluster, actor: &Value) -> Outcome<Value> {
        let asked = Instant::now();
        let limits = c.together(actor, |t| self.recheck(c, t))?;
        // The synchronous commit wait itself can outlive the lease. Only elapsed time counts:
        // the clock of this machine may differ from the store's.
        let left = limits.send_by.saturating_sub(limits.now);
        if asked.elapsed() >= Duration::from_millis(left) {
            let what = json!({"target":self.body["target"],"key":self.body["key"],"why":"late",
                "late_ms":(asked.elapsed().as_millis() as u64).saturating_sub(left)});
            journal::failed(Warn, "target.send_withheld", "stale_lease", what);
            return Err("stale_lease".into());
        }
        let mut body = self.body.clone();
        body["expires_at"] = json!(limits.expires);
        Ok(body)
    }

    /// Why the payload may no longer leave, although its permit is consumed.
    fn overtaken(&self, r: &Value, now: u64) -> Option<&'static str> {
        if terminal(r) {
            Some("ended")
        } else if r["revision"] != self.revision {
            Some("changed")
        } else if !r["saga_blocker"].is_null() {
            Some("blocked")
        } else {
            (now >= self.until).then_some("late")
        }
    }

    fn recheck(&self, c: &Cluster, t: &mut Tx) -> Outcome<Limits> {
        let request_id = text(&self.body, "request")?;
        let key = text(&self.body, "key")?;
        let r = t.get("request", request_id)?;
        if let Some(why) = self.overtaken(&r, t.now) {
            let late = t.now.saturating_sub(self.until);
            let what = json!({"target":self.body["target"],"key":key,"why":why,"late_ms":late});
            journal::failed(Warn, "target.send_withheld", "stale_lease", what);
            return Err("stale_lease".into());
        }
        let rule = check(c, t, &r, key, true)?;
        let cert = wire::certificate(&c.cfg["saga_targets"][&rule.target])?;
        let reverse = r["saga_ops"][key]["reverse"].is_string();
        let role = if reverse {
            tx::Permission::Compensator
        } else {
            tx::Permission::Worker
        };
        let ledger = t.get("meta", "transactions")?;
        let attempt = self.attempt()?;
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
