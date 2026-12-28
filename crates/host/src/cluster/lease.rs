//! What this worker knows about its right to one request, and what it does when the store does
//! not answer. A right that is lost, or that a leaving host gives back, ends the running handler.
use super::*;
use std::{
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};

const TICK: Duration = Duration::from_millis(100);

/// The host was asked to stop: it claims nothing more and gives back what it holds.
static LEAVING: OnceLock<Instant> = OnceLock::new();

pub(super) fn leave() {
    let _ = LEAVING.set(Instant::now());
    background::wake();
}
pub(super) fn leaving() -> bool {
    LEAVING.get().is_some()
}

pub(super) async fn left() {
    while !leaving() {
        tokio::time::sleep(TICK).await;
    }
}

/// The store gave no answer about a write, so it may or may not have happened. A fenced writer
/// got its answer.
pub(super) fn unanswered(code: &str) -> bool {
    !matches!(
        code,
        "stale" | "stale_lease" | "stale_object_generation" | "authority_closed"
    ) && kernel::failure::registered(code) == Some(kernel::failure::Class::Store)
}

pub(super) struct Lease {
    pub id: String,
    epoch: Value,
    node: String,
    ttl: Duration,
    /// Never later than the store's own deadline: counted from before the renewal was asked for.
    until: Mutex<Instant>,
    lost: AtomicBool,
    /// Raised to end the handler or the local process this step waits for.
    pub stop: Arc<AtomicBool>,
    /// A paid request is out. Its receipt is worth more than the time saved by killing it.
    sent: AtomicBool,
}

impl Lease {
    /// `asked`: when the claim was sent.
    pub(super) fn new(c: &Cluster, r: &Value, asked: Instant) -> Outcome<Self> {
        let ttl = Duration::from_millis(c.ttl);
        Ok(Self {
            id: text(r, "id")?.to_owned(),
            epoch: r["epoch"].clone(),
            node: c.node.clone(),
            ttl,
            until: Mutex::new(asked + ttl),
            lost: AtomicBool::new(false),
            stop: Arc::default(),
            sent: AtomicBool::new(false),
        })
    }
    fn until(&self) -> Instant {
        *self.until.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub(super) fn held(&self) -> bool {
        !self.lost.load(Ordering::Acquire) && Instant::now() < self.until()
    }
    pub(super) fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    pub(super) fn paid(&self, sent: bool) {
        self.sent.store(sent, Ordering::Release);
    }
    fn end(&self) {
        if !self.sent.load(Ordering::Acquire) {
            self.stop.store(true, Ordering::Release);
        }
    }
    /// Whether the stored row still names this worker.
    pub(super) fn owns(&self, r: &Value) -> bool {
        r["epoch"] == self.epoch && r["node"] == self.node.as_str()
    }

    pub(super) fn renew(&self, t: &mut Tx, ttl: u64) -> Outcome<()> {
        let mut latest = t.get("request", &self.id)?;
        checked(
            self.owns(&latest)
                && latest["status"] == "running"
                && latest["progress_deadline"]
                    .as_u64()
                    .is_none_or(|u| u > t.now)
                && latest["until"].as_u64().is_some_and(|v| v > t.now),
            "stale",
        )?;
        latest["until"] = json!(t.now + ttl);
        latest["scheduled_for"] = latest["until"].clone();
        t.put("request", &self.id, &latest, Some(t.now + ttl))
    }

    /// Renews until the step loop ends. An error is asked again until the lease itself is over:
    /// one slow lock must not cost the right to the request.
    pub(super) fn keep(&self, c: &Cluster, end: &mpsc::Receiver<()>) {
        let grace = Duration::from_millis(c.cfg["stop_grace_ms"].as_u64().unwrap_or(30_000));
        let mut next = Instant::now() + self.ttl / 3;
        while let Err(mpsc::RecvTimeoutError::Timeout) = end.recv_timeout(TICK) {
            if LEAVING.get().is_some_and(|since| since.elapsed() >= grace) {
                self.end();
            }
            if self.lost.load(Ordering::Acquire) || Instant::now() < next {
                continue;
            }
            let asked = Instant::now();
            match c.db.renewal(|t| self.renew(t, c.ttl)) {
                Ok(()) => {
                    *self.until.lock().unwrap_or_else(|p| p.into_inner()) = asked + self.ttl;
                    next = asked + self.ttl / 3;
                }
                Err(code) if unanswered(&code) && self.held() => {}
                Err(code) => {
                    let _about = c.about(Some(&self.id));
                    metrics::add("devdesk_leases_lost_total", &[("service", &c.title)], 1.0);
                    journal::failed(Warn, "lease.lost", &code, json!({}));
                    self.lost.store(true, Ordering::Release);
                    self.end();
                }
            }
        }
    }

    /// Records what already happened outside. Repeated while the store gives no answer, so
    /// `write` has to accept that it landed before. A stale owner still tries for one more term.
    pub(super) fn insist<T>(
        &self,
        c: &Cluster,
        mut write: impl FnMut(&mut Tx) -> Outcome<T>,
    ) -> Outcome<T> {
        let mut pause = TICK;
        loop {
            match c.db.shared(&mut write) {
                Err(code) if unanswered(&code) && Instant::now() < self.until() + self.ttl => {
                    thread::sleep(pause);
                    pause = (pause * 2).min(Duration::from_secs(2));
                }
                answer => return answer,
            }
        }
    }

    /// The row as the store has it, after a write whose outcome is unknown or out of date.
    pub(super) fn reread(&self, c: &Cluster) -> Outcome<Value> {
        self.insist(c, |t| {
            let live = t.get("request", &self.id)?;
            checked(
                self.owns(&live)
                    && (live["status"] != "running"
                        || (live["until"].as_u64().is_some_and(|u| u > t.now)
                            && live["progress_deadline"].as_u64().is_none_or(|u| u > t.now))),
                "stale",
            )?;
            Ok(live)
        })
    }

    /// Gives the request back at once instead of letting the next worker wait for the lease.
    pub(super) fn release(&self, c: &Cluster) -> Outcome<()> {
        self.insist(c, |t| {
            let mut live = t.get("request", &self.id)?;
            if !self.owns(&live) || live["status"] != "running" {
                return Ok(());
            }
            live["status"] = json!("queued");
            let now = t.now;
            c.save(t, &mut live, "request.released", Some(now))
        })
    }
}
