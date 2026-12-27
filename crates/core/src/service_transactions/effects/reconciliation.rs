//! A callback is a durable fact, not a grant to perform another write.
//! The attempt trail survives lease loss. A reviewer can request a bounded
//! read-only query, but cannot turn unsealed negative evidence into a retry.
use super::*;

#[derive(Serialize, Deserialize)]
pub(in crate::service_transactions) struct Envelope {
    key: String,
    source: String,
    message_id: String,
    evidence: Evidence,
    consumed: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Review {
    planner: String,
    revision: u64,
    history: Vec<Value>,
    attempts: BTreeMap<u64, Value>,
    pending: BTreeSet<String>,
    pub(super) result_digest: Option<String>,
    probes: u64,
    limit: u64,
    next_probe: u64,
    deadline: u64,
    correction: Option<Value>,
}

impl Review {
    pub(super) fn new(a: &Authority<'_>) -> Self {
        Self {
            planner: a.principal.to_owned(),
            revision: 1,
            limit: 3,
            ..Self::default()
        }
    }
    pub(super) fn note(&mut self, a: &Authority<'_>, kind: &str, detail: Value) -> Result<()> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| err("revision_conflict", "修订已耗尽"))?;
        self.history.push(json!({"revision":self.revision,"at":a.now_ms,"actor":a.principal,"role":a.permission,"kind":kind,"detail":detail}));
        Ok(())
    }
    pub(super) fn grant(&mut self, a: &Authority<'_>, attempt: u64) -> Result<()> {
        self.note(a, "granted", json!({"attempt":attempt}))?;
        self.attempts.insert(
            attempt,
            json!({"attempt":attempt,"issued":a.now_ms,"holder":a.principal,
            "lease_hash":hash(&a.lease),"state":"permitted"}),
        );
        Ok(())
    }
    pub(super) fn send(&mut self, a: &Authority<'_>, attempt: u64) -> Result<()> {
        self.note(a, "consumed", json!({"attempt":attempt}))?;
        let record = self
            .attempts
            .entry(attempt)
            .or_insert_with(|| json!({"attempt":attempt}));
        record["consumed"] = json!(a.now_ms);
        record["state"] = json!("sent");
        if self.deadline == 0 {
            self.deadline = a.now_ms.saturating_add(86_400_000);
        }
        if self.limit == 0 {
            self.limit = 3;
        }
        Ok(())
    }
    pub(super) fn close(&mut self, attempt: u64, stage: &str) {
        if let Some(record) = self.attempts.get_mut(&attempt) {
            record["state"] = json!(stage);
        }
    }
}

impl Operation {
    pub(super) fn result_ready(&self) -> bool {
        self.stage == Stage::Applied
            && (!self.spec.result_required || self.review.result_digest.is_some())
    }
    fn unresolved(&self) -> bool {
        !self.review.pending.is_empty()
            || matches!(self.stage, Stage::Conflict | Stage::Sent)
            || (self.stage == Stage::Applied && !self.result_ready())
    }
    fn at(&self, revision: u64) -> Result<()> {
        ensure(self.review.revision == revision, "revision_conflict")
    }
    pub(super) fn validate_evidence(&self, proof: &Evidence) -> Result<()> {
        identifier(&proof.receipt)?;
        ensure(proof.digest == self.digest, "proof_mismatch")?;
        ensure(
            proof.attempt > 0 && proof.attempt <= self.attempt,
            "revision_conflict",
        )?;
        if let Some(digest) = &proof.result_digest {
            ensure(
                proof.verdict == Verdict::Applied
                    && digest.len() == 64
                    && digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
                "proof_mismatch",
            )?;
        }
        match proof.verdict {
            Verdict::Applied => ensure(proof.units > 0, "invalid_params"),
            Verdict::NotApplied | Verdict::Rejected => {
                ensure(proof.closed && proof.units == 0, "needs_reconciliation")
            }
            Verdict::Unknown | Verdict::Processing => {
                ensure(!proof.closed && proof.units == 0, "invalid_params")
            }
        }
    }
    pub(in crate::service_transactions) fn dispute(
        &mut self,
        a: &Authority<'_>,
        reason: &str,
        proof: String,
    ) -> Result<()> {
        self.stage = Stage::Conflict;
        self.permit = None;
        self.review.close(self.attempt, "conflict");
        self.review
            .note(a, "discrepancy", json!({"reason":reason,"proof":proof}))
    }
}

impl Ledger {
    fn root<'a>(&'a self, mut id: &'a str) -> &'a str {
        while let Some(parent) = self.parents.get(id) {
            id = parent;
        }
        id
    }
    pub(in crate::service_transactions) fn clear_to_act(&self, id: &str) -> Result<()> {
        let root = self.root(id);
        ensure(
            !self.operations.values().any(|op| {
                (op.stage == Stage::Conflict || !op.review.pending.is_empty())
                    && self.root(&op.owner) == root
            }),
            "needs_reconciliation",
        )
    }
    pub(in crate::service_transactions) fn planned(&self, id: &str, key: &str) -> Result<Value> {
        let op = self
            .operations
            .get(key)
            .filter(|op| op.owner == id)
            .ok_or_else(|| err("not_found", "无此操作"))?;
        let mut out = op.summary();
        out["spec"] = json!(op.spec);
        out["approval_until"] = json!(op.approval.as_ref().map(|v| v.until));
        out["remaining"] = json!(self.unallocated(op).ok());
        out["settled_reverse"] = json!(self.reversed(op));
        out["next_probe"] = json!(op.review.next_probe);
        out["probe_deadline"] = json!(op.review.deadline);
        out["probe_exhausted"] = json!(op.review.probes >= op.review.limit);
        out["pending"] = json!(op.review.pending);
        out["revision"] = json!(op.review.revision);
        out["planner"] = json!(op.review.planner);
        out["result_digest"] = json!(op.review.result_digest);
        out["result_ready"] = json!(op.result_ready());
        out["requires_reconciliation"] = json!(op.unresolved() || self.clear_to_act(id).is_err());
        Ok(out)
    }
    pub(in crate::service_transactions) fn audit(
        &self,
        a: &Authority<'_>,
        key: &str,
    ) -> Result<Value> {
        ensure(a.permission != Permission::Requester, "denied")?;
        let op = self.operation(a, key)?;
        let r = &op.review;
        let mut audit = json!({"key":key,"owner":op.owner,"planner":r.planner,"revision":r.revision,"stage":op.stage,
            "attempts":r.attempts.values().collect::<Vec<_>>(),"attempt":op.attempt,"history":r.history,
            "evidence":op.evidence,"pending":r.pending,"result_digest":r.result_digest,
            "result_ready":op.result_ready(),"requires_reconciliation":op.unresolved() || self.clear_to_act(&op.owner).is_err(),
            "probes":r.probes,"limit":r.limit,"next_probe":r.next_probe,"deadline":r.deadline,
            "manual":op.unresolved() && (r.probes>=r.limit || a.now_ms>=r.deadline || op.stage==Stage::Conflict),
            "correction":r.correction,"approval":op.approval,"rejection":op.rejection,
            "digest":op.digest,"target":op.spec.target,"units":op.spec.units,"currency":op.spec.currency,
            "reverse":op.spec.reverse,"consumes":op.spec.consumes,"depends_on":op.spec.depends_on,"confirmed":op.applied,
            "remaining":self.unallocated(op).ok(),"decision":self.stops.get(self.root(a.request_id))});
        if a.permission == Permission::Approver {
            audit["payload"] = op.spec.payload.clone();
        }
        Ok(json!({"audit":audit}))
    }
    pub(in crate::service_transactions) fn receive(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        target: &str,
        message_id: &str,
        evidence: Evidence,
    ) -> Result<Value> {
        a.allow(Permission::Observer)?;
        identifier(message_id)?;
        let op = self.operation(a, key)?;
        ensure(op.spec.target == target, "proof_mismatch")?;
        op.validate_evidence(&evidence)?;
        let envelope = hash(&(target, a.principal, message_id));
        if let Some(prior) = self.inbox.get(&envelope) {
            if prior.key != key || prior.evidence != evidence {
                let other = prior.key.clone();
                let proof = hash(&evidence);
                if other != key {
                    self.change(&other)?
                        .dispute(a, "message_collision", proof.clone())?;
                }
                self.change(key)?.dispute(a, "message_collision", proof)?;
            }
        } else {
            if evidence.verdict == Verdict::Applied {
                let posting = hash(&(target, &evidence.receipt));
                if let Some(previous) = self
                    .postings
                    .get(&posting)
                    .filter(|owner| *owner != key)
                    .cloned()
                {
                    self.change(&previous)?
                        .dispute(a, "shared_posting", hash(&evidence))?;
                    self.change(key)?
                        .dispute(a, "shared_posting", hash(&evidence))?;
                } else {
                    self.postings.insert(posting, key.to_owned());
                }
            }
            let op = self.change(key)?;
            op.review.note(
                a,
                "received",
                json!({"envelope":envelope,"proof":hash(&evidence)}),
            )?;
            op.review.pending.insert(envelope.clone());
            self.inbox.insert(
                envelope.clone(),
                Envelope {
                    source: a.principal.into(),
                    key: key.into(),
                    message_id: message_id.into(),
                    evidence,
                    consumed: false,
                },
            );
        }
        let op = self.operation(a, key)?;
        Ok(
            json!({"envelope":envelope,"revision":op.review.revision,"stage":op.stage,"pending":op.review.pending.contains(&envelope)}),
        )
    }
    pub(in crate::service_transactions) fn consume(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        envelope: &str,
        revision: u64,
    ) -> Result<Value> {
        a.allow(if self.stopped(a.request_id) {
            Permission::Compensator
        } else {
            Permission::Worker
        })?;
        self.consume_checked(a, key, envelope, revision)
    }
    pub(in crate::service_transactions) fn consume_checked(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        envelope: &str,
        revision: u64,
    ) -> Result<Value> {
        let op = self.operation(a, key)?;
        op.at(revision)?;
        ensure(op.review.pending.contains(envelope), "revision_conflict")?;
        let entry = self
            .inbox
            .get_mut(envelope)
            .filter(|r| r.key == key && !r.consumed)
            .ok_or_else(|| err("not_found", "收件未找到"))?;
        entry.consumed = true;
        let proof = entry.evidence.clone();
        let op = self.change(key)?;
        op.review.pending.remove(envelope);
        op.review
            .note(a, "adjudicated", json!({"envelope":envelope}))?;
        if proof.attempt < op.attempt
            && matches!(proof.verdict, Verdict::NotApplied | Verdict::Rejected)
        {
            // Preserve the receipt as historical evidence without clearing the newer attempt.
            op.evidence.push(proof);
            return Ok(op.summary());
        }
        self.adjudicate(a, key, proof)
    }
    pub(in crate::service_transactions) fn reconcile(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        revision: u64,
        ticket: &str,
        evidence: Evidence,
    ) -> Result<Value> {
        a.allow(Permission::Observer)?;
        identifier(ticket)?;
        let op = self.operation(a, key)?;
        op.at(revision)?;
        ensure(op.review.pending.is_empty(), "needs_reconciliation")?;
        self.change(key)?.review.note(
            a,
            "manual_review",
            json!({"ticket":ticket,"proof":hash(&evidence)}),
        )?;
        self.adjudicate(a, key, evidence)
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
        let op = self.change(key)?;
        let review = &mut op.review;
        ensure(
            a.now_ms >= review.next_probe
                && review.probes < review.limit
                && a.now_ms < review.deadline,
            "retry_limit",
        )?;
        review.probes += 1;
        review.next_probe = a.now_ms.saturating_add(250u64 << review.probes.min(10));
        review.note(
            a,
            "query",
            json!({"attempt":op.attempt,"number":review.probes}),
        )?;
        Ok(
            json!({"query_number":review.probes,"next_probe":review.next_probe,"revision":review.revision,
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
        ensure(
            op.unresolved()
                && until > a.now_ms
                && limit > op.review.probes
                && limit - op.review.probes <= 32
                && (op.review.probes >= op.review.limit || a.now_ms >= op.review.deadline),
            "blocked",
        )?;
        let op = self.change(key)?;
        op.review.note(
            a,
            "extend",
            json!({"limit":limit,"until":until,"reason":reason}),
        )?;
        op.review.limit = limit;
        op.review.deadline = until;
        Ok(op.summary())
    }
    pub(in crate::service_transactions) fn correction(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        revision: u64,
        ticket: &str,
        assignee: &str,
    ) -> Result<Value> {
        a.allow(Permission::Admin)?;
        identifier(ticket)?;
        identifier(assignee)?;
        let op = self.operation(a, key)?;
        op.at(revision)?;
        ensure(
            op.unresolved() || self.stopped(a.request_id) && !self.settled(op, false),
            "blocked",
        )?;
        let op = self.change(key)?;
        op.review.correction = Some(json!({"ticket":ticket,"assignee":assignee,"at":a.now_ms}));
        op.review.note(
            a,
            "correction",
            json!({"ticket":ticket,"assignee":assignee}),
        )?;
        Ok(op.summary())
    }
    pub(in crate::service_transactions) fn close_unsent(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        revision: u64,
        reason: &str,
    ) -> Result<Value> {
        identifier(reason)?;
        let op = self.operation(a, key)?;
        op.authorize(a)?;
        op.at(revision)?;
        self.clear_to_act(a.request_id)?;
        ensure(
            op.spec.reverse.is_some()
                && matches!(op.stage, Stage::Pending | Stage::Retryable)
                && a.now_ms >= op.spec.expires_at,
            "blocked",
        )?;
        let op = self.change(key)?;
        op.review
            .note(a, "abandoned_unsent", json!({"reason":reason}))?;
        op.stage = Stage::Closed;
        op.approval = None;
        Ok(op.summary())
    }
}
