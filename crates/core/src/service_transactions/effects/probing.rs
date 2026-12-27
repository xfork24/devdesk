//! How often the target is asked about an operation nobody has proven yet. The target declares
//! a quick series and a slow pace after it. Asking never ends by itself and never sends money.
use super::*;

/// For a target that declares nothing: six questions within a minute, then one a minute.
const PAUSES_MS: [u64; 6] = [500, 1_000, 2_000, 5_000, 10_000, 30_000];
const IDLE_MS: u64 = 60_000;

#[derive(Default, Serialize, Deserialize)]
pub(in crate::service_transactions) struct Probing {
    #[serde(default, rename = "probes")]
    asked: u64,
    /// More quick questions than declared, granted by an administrator until `deadline`.
    #[serde(default)]
    limit: u64,
    #[serde(default)]
    deadline: u64,
    #[serde(default, rename = "next_probe")]
    next: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pauses: Vec<u64>,
    #[serde(default)]
    idle: u64,
}

impl Probing {
    fn pauses(&self) -> &[u64] {
        if self.pauses.is_empty() {
            &PAUSES_MS
        } else {
            &self.pauses
        }
    }
    fn quick(&self) -> u64 {
        self.limit.max(self.pauses().len() as u64)
    }
    /// The quick series brought no answer, so somebody else has to know.
    pub(super) fn exhausted(&self) -> bool {
        self.asked > self.quick()
    }
    /// Every attempt has its own series.
    pub(super) fn restart(&mut self) {
        *self = Self {
            pauses: std::mem::take(&mut self.pauses),
            idle: self.idle,
            ..Self::default()
        };
    }
    fn ask(&mut self, now: u64) {
        self.asked += 1;
        if now >= self.deadline {
            self.limit = 0;
        }
        let pause = if self.exhausted() {
            Some(self.idle).filter(|ms| *ms > 0).unwrap_or(IDLE_MS)
        } else {
            let pauses = self.pauses();
            pauses[(self.asked as usize - 1).min(pauses.len() - 1)]
        };
        self.next = now.saturating_add(pause);
    }
    pub(super) fn describe(&self, out: &mut Value) {
        out["probes"] = json!(self.asked);
        out["limit"] = json!(self.quick());
        out["next_probe"] = json!(self.next);
        out["deadline"] = json!(self.deadline);
    }
}

impl Ledger {
    /// The schedule the target declared, from the moment an attempt leaves.
    pub(in crate::service_transactions) fn declare_probes(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        first: u64,
        pauses: &[u64],
        idle: u64,
    ) -> Result<()> {
        ensure(
            pauses.iter().all(|ms| *ms > 0) && !pauses.is_empty() && idle > 0 && first > 0,
            "invalid_probe_schedule",
        )?;
        self.operation(a, key)?;
        let op = self.change(key)?;
        ensure(op.stage == Stage::Sent, "not_dispatched")?;
        op.review.probing = Probing {
            next: a.now_ms.saturating_add(first),
            pauses: pauses.to_vec(),
            idle,
            ..Probing::default()
        };
        Ok(())
    }

    pub(in crate::service_transactions) fn probe(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        revision: u64,
    ) -> Result<Value> {
        a.allow(Permission::Observer)?;
        let op = self.operation(a, key)?;
        op.at(revision)?;
        ensure(op.unresolved() && op.review.pending.is_empty(), "blocked")?;
        ensure(a.now_ms >= op.review.probing.next, "retry_limit")?;
        let op = self.change(key)?;
        op.review.probing.ask(a.now_ms);
        let asked = op.review.probing.asked;
        let detail = json!({"attempt":op.attempt,"number":asked});
        if op.review.probing.exhausted() {
            // Days of silence are one entry with a growing number.
            op.review.repeat(a, "query", detail)?;
        } else {
            op.review.note(a, "query", detail)?;
        }
        Ok(
            json!({"query_number":asked,"next_probe":op.review.probing.next,"revision":op.review.revision(),
            "probe":{"key":key,"target":op.spec.target,"attempt":op.attempt,"digest":op.digest,"receipt":op.receipt}}),
        )
    }

    pub(in crate::service_transactions) fn extend_probes(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        revision: u64,
        limit: u64,
        until: u64,
        reason: &str,
    ) -> Result<Value> {
        a.allow(Permission::Admin)?;
        identifier(reason)?;
        let op = self.operation(a, key)?;
        op.at(revision)?;
        let probing = &op.review.probing;
        ensure(
            op.unresolved() && until > a.now_ms && limit > probing.asked && probing.exhausted(),
            "blocked",
        )?;
        let op = self.change(key)?;
        op.review.note(
            a,
            "extend",
            json!({"limit":limit,"until":until,"reason":reason}),
        )?;
        op.review.probing.limit = limit;
        op.review.probing.deadline = until;
        op.review.probing.next = a.now_ms;
        Ok(op.summary())
    }

    /// Whether this answer leaves the outcome as open as the one before it. A negative one that
    /// is already on record did not settle it either.
    pub(in crate::service_transactions) fn nothing_new(
        &self,
        id: &str,
        key: &str,
        evidence: &Evidence,
    ) -> bool {
        self.operations.get(key).is_some_and(|op| {
            op.owner == id
                && op.stage == Stage::Sent
                && evidence.digest == op.digest
                && evidence.verdict != Verdict::Applied
                && op.evidence.iter().any(|e| {
                    e.attempt == evidence.attempt
                        && e.verdict == evidence.verdict
                        && e.history_complete == evidence.history_complete
                })
        })
    }
}
