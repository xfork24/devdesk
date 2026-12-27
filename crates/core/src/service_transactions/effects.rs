//! A logical operation survives retries and request migrations. Only consuming
//! a fresh permit can yield an external command. Every consumed permit with
//! no conclusive evidence is treated as possibly applied.
use super::*;
mod reconciliation;
pub(super) use reconciliation::Envelope;
use reconciliation::Review;

fn disabled(v: &bool) -> bool {
    !v
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Specification {
    key: String,
    target: String,
    units: u64,
    currency: String,
    payload: Value,
    expires_at: u64,
    #[serde(default)]
    hold: Option<String>,
    #[serde(default)]
    reverse: Option<String>,
    #[serde(default)]
    consumes: Option<String>,
    #[serde(default)]
    irreversible: bool,
    #[serde(default = "attempt_limit")]
    max_attempts: u64,
    // Omit defaults to preserve the v1 business digest on replay.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "disabled")]
    result_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    idempotency_until: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding_digest: Option<String>,
}

fn attempt_limit() -> u64 {
    3
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Stage {
    Pending,
    Permitted,
    Sent,
    Retryable,
    Closed,
    Applied,
    Conflict,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Unknown,
    Processing,
    Applied,
    NotApplied,
    Rejected,
}

/// Trusted target evidence, bound to one outbound key and attempt. NotApplied
/// additionally requires proof that a late first arrival can no longer apply.
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Evidence {
    digest: String,
    attempt: u64,
    verdict: Verdict,
    receipt: String,
    #[serde(default)]
    units: u64,
    #[serde(default)]
    closed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result_digest: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Permit {
    lease: String,
    principal: String,
    until: u64,
}

#[derive(Serialize, Deserialize)]
struct Approval {
    principal: String,
    until: u64,
}

#[derive(Serialize, Deserialize)]
struct Rejection {
    principal: String,
    reason: String,
    at: u64,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Operation {
    pub(super) owner: String,
    spec: Specification,
    digest: String,
    stage: Stage,
    approval: Option<Approval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rejection: Option<Rejection>,
    attempt: u64,
    permit: Option<Permit>,
    retry_after: u64,
    evidence: Vec<Evidence>,
    applied: u64,
    receipt: Option<String>,
    #[serde(default)]
    review: Review,
}

/// A posting collision can be discovered by a different request on this
/// ledger. Its earlier owner must see the dispute without rewriting history.
pub fn disputed(state: &Value, request_id: &str) -> Result<bool> {
    identifier(request_id)?;
    let ledger = Ledger::read(state)?;
    Ok(ledger
        .operations
        .values()
        .any(|op| op.owner == request_id && op.stage == Stage::Conflict))
}

impl Operation {
    pub(super) fn summary(&self) -> Value {
        json!({"digest":self.digest,"stage":self.stage,"attempt":self.attempt,"applied":self.applied,
            "receipt":self.receipt,"approved":self.approval.is_some(),"retry_after":self.retry_after})
    }

    pub(super) fn cancel(&mut self) {
        if self.spec.reverse.is_none()
            && matches!(
                self.stage,
                Stage::Pending | Stage::Permitted | Stage::Retryable
            )
        {
            self.review.close(self.attempt, "cancelled");
            self.stage = Stage::Closed;
            self.approval = None;
            self.permit = None;
        }
    }

    fn pending_units(&self) -> u64 {
        match self.stage {
            Stage::Closed => 0,
            Stage::Applied => self.applied,
            _ => self.spec.units,
        }
    }

    fn authorize(&self, a: &Authority<'_>) -> Result<()> {
        a.allow(if self.spec.reverse.is_some() {
            Permission::Compensator
        } else {
            Permission::Worker
        })
    }
}

impl Ledger {
    pub(super) fn operation(&self, a: &Authority<'_>, key: &str) -> Result<&Operation> {
        self.operations
            .get(key)
            .filter(|op| op.owner == a.request_id)
            .ok_or_else(|| err("not_found", "操作不存在"))
    }

    fn change(&mut self, key: &str) -> Result<&mut Operation> {
        self.operations
            .get_mut(key)
            .ok_or_else(|| err("not_found", "操作不存在"))
    }

    // Includes pending and unknown postings. The authority serializes this
    // decision and insertion under the same resource lock across all requests.
    fn unallocated(&self, original: &Operation) -> Result<u64> {
        self.operations
            .values()
            .filter(|op| {
                op.spec.reverse.as_ref() == Some(&original.spec.key)
                    || op.spec.consumes.as_ref() == Some(&original.spec.key)
            })
            .try_fold(original.applied, |available, op| {
                // A consumed share becomes available for a reversal only after
                // the actual consumption has itself been fully reversed.
                let debit = if op.spec.consumes.is_some()
                    && op.stage == Stage::Applied
                    && self.reversed(op)
                {
                    0
                } else {
                    op.pending_units()
                };
                available
                    .checked_sub(debit)
                    .ok_or_else(|| err("insufficient_capacity", "额度已用尽"))
            })
    }

    fn reversed(&self, original: &Operation) -> bool {
        let sum = self
            .operations
            .values()
            .filter(|op| op.spec.reverse.as_ref() == Some(&original.spec.key))
            .try_fold(0u64, |sum, op| match op.stage {
                Stage::Applied => sum.checked_add(op.applied),
                Stage::Closed => Some(sum),
                _ => None,
            });
        sum == Some(original.applied)
    }

    fn settled(&self, op: &Operation, success: bool) -> bool {
        if success {
            return op.stage == Stage::Applied
                && op.applied == op.spec.units
                && op.spec.reverse.is_none()
                && op.result_ready()
                && op.spec.hold.as_ref().is_none_or(|key| self.confirmed(key));
        }
        match op.stage {
            Stage::Closed => true,
            Stage::Applied => op.spec.reverse.is_some() || self.reversed(op),
            _ => false,
        }
    }

    pub(super) fn operations_settled(&self, owner: &str, success: bool) -> bool {
        self.operations
            .values()
            .filter(|op| op.owner == owner)
            .all(|op| self.settled(op, success))
    }

    pub(super) fn hold_ready(&self, key: &str, confirm: bool) -> bool {
        self.operations
            .values()
            .filter(|op| op.spec.hold.as_deref() == Some(key))
            .all(|op| {
                if confirm {
                    op.stage == Stage::Applied && op.applied == op.spec.units && op.result_ready()
                } else {
                    self.settled(op, false)
                }
            })
    }

    fn eligible(&self, a: &Authority<'_>, spec: &Specification) -> Result<()> {
        ensure(
            a.now_ms < spec.expires_at
                && spec.idempotency_until.is_none_or(|until| a.now_ms < until),
            "expired",
        )?;
        for key in &spec.depends_on {
            let op = self.operation(a, key)?;
            ensure(
                op.spec.reverse.is_none()
                    && op.stage == Stage::Applied
                    && op.applied == op.spec.units
                    && op.result_ready(),
                "dependency_unresolved",
            )?;
        }
        ensure(
            self.stopped(a.request_id) == spec.reverse.is_some(),
            "blocked",
        )?;
        if let Some(key) = spec.hold.as_ref() {
            ensure(
                self.holds.get(key).is_some_and(|hold| hold.valid(a)),
                "hold_unavailable",
            )?;
        }
        if let Some(key) = spec.reverse.as_ref().or(spec.consumes.as_ref()) {
            let original = self.operation(a, key)?;
            ensure(
                original.stage == Stage::Applied
                    && original.spec.reverse.is_none()
                    && original.spec.currency == spec.currency,
                "blocked",
            )?;
            if spec.consumes.is_some() {
                ensure(original.result_ready(), "dependency_unresolved")?;
            }
            if spec.reverse.is_some() {
                ensure(
                    self.operations
                        .values()
                        .filter(|x| x.owner == a.request_id && x.spec.depends_on.contains(key))
                        .all(|x| self.settled(x, false)),
                    "dependency_unresolved",
                )?;
                ensure(
                    !self.operations.values().any(|other| {
                        other.owner == a.request_id
                            && other.spec.irreversible
                            && matches!(other.stage, Stage::Sent | Stage::Conflict)
                    }),
                    "needs_reconciliation",
                )?;
                ensure(
                    !original.spec.irreversible && original.spec.target == spec.target,
                    "unsupported",
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn plan(&mut self, a: &Authority<'_>, spec: Specification) -> Result<Value> {
        a.allow(if spec.reverse.is_some() {
            Permission::Compensator
        } else {
            Permission::Worker
        })?;
        identifier(&spec.key)?;
        identifier(&spec.currency)?;
        identifier(&spec.target)?;
        ensure(
            spec.units > 0
                && (1..=32).contains(&spec.max_attempts)
                && spec.payload.is_object()
                && spec.payload.to_string().len() <= 65_536,
            "invalid_params",
        )?;
        ensure(
            !self.aliases.contains_key(&spec.key),
            "idempotency_conflict",
        )?;
        ensure(
            spec.depends_on.len() <= 64
                && spec.depends_on.iter().collect::<BTreeSet<_>>().len() == spec.depends_on.len(),
            "invalid_params",
        )?;
        if spec.reverse.is_some() {
            ensure(
                spec.depends_on.is_empty()
                    && spec.hold.is_none()
                    && spec.consumes.is_none()
                    && !spec.irreversible,
                "invalid_params",
            )?;
        }
        let digest = hash(&(a.request_id, &spec));
        if let Some(existing) = self.operations.get(&spec.key) {
            ensure(existing.digest == digest, "idempotency_conflict")?;
            return Ok(existing.summary());
        }
        self.eligible(a, &spec)?;
        if let Some(key) = spec.reverse.as_ref().or(spec.consumes.as_ref()) {
            let op = self.operation(a, key)?;
            ensure(self.unallocated(op)? >= spec.units, "insufficient_capacity")?;
        }
        let op = Operation {
            owner: a.request_id.into(),
            spec,
            digest,
            stage: Stage::Pending,
            approval: None,
            rejection: None,
            attempt: 0,
            permit: None,
            retry_after: 0,
            evidence: Vec::new(),
            applied: 0,
            receipt: None,
            review: Review::new(a),
        };
        let result = op.summary();
        self.operations.insert(op.spec.key.clone(), op);
        Ok(result)
    }

    // A refusal is a final decision on the pending forward operation.
    // It cannot revoke a consumed permit or manufacture a negative receipt.
    pub(super) fn reject(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        digest: &str,
        attempt: u64,
        reason: &str,
    ) -> Result<Value> {
        a.allow(Permission::Approver)?;
        identifier(reason)?;
        let op = self.operation(a, key)?;
        ensure(
            op.spec.reverse.is_none()
                && op.digest == digest
                && op.attempt == attempt
                && matches!(op.stage, Stage::Pending | Stage::Retryable)
                && op.approval.as_ref().is_none_or(|p| p.until <= a.now_ms),
            "revision_conflict",
        )?;
        let op = self.change(key)?;
        op.approval = None;
        op.rejection = Some(Rejection {
            principal: a.principal.into(),
            reason: reason.into(),
            at: a.now_ms,
        });
        self.stop_for(a, reason);
        Ok(json!({"stopped":true}))
    }

    /// Derived at read time, including late discrepancies. Different currencies
    /// and dependent operations must never be added into a single net balance.
    pub(super) fn assess(&self, a: &Authority<'_>) -> Value {
        let mut actions = vec![];
        for (key, op) in &self.operations {
            if op.owner != a.request_id {
                continue;
            }
            let state = match op.stage {
                Stage::Conflict => "discrepancy",
                Stage::Sent => "reconcile",
                Stage::Closed if op.rejection.is_some() => "rejected",
                Stage::Closed => "closed",
                Stage::Applied if op.spec.reverse.is_some() => "compensated_amount",
                Stage::Applied if self.reversed(op) => "reversed",
                Stage::Applied if op.spec.irreversible => "irreversible",
                Stage::Applied => "applied",
                _ => "pending",
            };
            actions.push(
                json!({"key":key, "state":state, "currency":op.spec.currency,
                "units":op.spec.units, "confirmed":op.applied, "reverse":op.spec.reverse,
                "attempt":op.attempt}),
            );
        }
        json!({"actions":actions,"stopped":self.stopped(a.request_id),
            "holds_clear":self.holds_settled(a.request_id,false)})
    }

    pub(super) fn approve(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        digest: &str,
        until: u64,
    ) -> Result<Value> {
        a.allow(Permission::Approver)?;
        let op = self.operation(a, key)?;
        self.eligible(a, &op.spec)?;
        ensure(
            matches!(op.stage, Stage::Pending | Stage::Retryable)
                && op.digest == digest
                && a.now_ms < until
                && until <= op.spec.expires_at,
            "revision_conflict",
        )?;
        let op = self.change(key)?;
        ensure(
            op.approval.as_ref().is_none_or(|p| p.until <= a.now_ms),
            "revision_conflict",
        )?;
        op.review.note(a, "approved", json!({"until":until}))?;
        op.approval = Some(Approval {
            principal: a.principal.into(),
            until,
        });
        Ok(op.summary())
    }

    pub(super) fn revoke(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        digest: &str,
        until: u64,
    ) -> Result<Value> {
        a.allow(Permission::Approver)?;
        let op = self.operation(a, key)?;
        ensure(
            op.digest == digest
                && op
                    .approval
                    .as_ref()
                    .is_some_and(|p| p.until == until && p.principal == a.principal),
            "revision_conflict",
        )?;
        let op = self.change(key)?;
        op.approval = None;
        op.review.note(a, "revoked", json!({"until":until}))?;
        if op.stage == Stage::Permitted {
            op.review.close(op.attempt, "revoked");
            op.permit = None;
            op.stage = if op.attempt >= op.spec.max_attempts {
                Stage::Closed
            } else {
                Stage::Retryable
            };
        }
        // A consumed permit is never reopened by a revocation.
        Ok(op.summary())
    }

    pub(super) fn egress_deadline(
        &self,
        a: &Authority<'_>,
        key: &str,
        attempt: u64,
    ) -> Result<u64> {
        let op = self.operation(a, key)?;
        ensure(
            op.stage == Stage::Sent && op.attempt == attempt,
            "stale_lease",
        )?;
        self.clear_to_act(a.request_id)?;
        self.validate_sender(a, op)?;
        let mut until = op
            .spec
            .expires_at
            .min(op.spec.idempotency_until.unwrap_or(u64::MAX))
            .min(op.approval.as_ref().map_or(0, |p| p.until));
        if op.spec.reverse.is_none() {
            for (id, hold) in &self.holds {
                if hold.owner == a.request_id && !self.confirmed(id) {
                    ensure(hold.valid(a), "hold_unavailable")?;
                    until = until.min(hold.until);
                }
            }
        }
        Ok(until)
    }

    fn validate_sender(&self, a: &Authority<'_>, op: &Operation) -> Result<()> {
        op.authorize(a)?;
        self.eligible(a, &op.spec)?;
        ensure(
            op.approval.as_ref().is_some_and(|approval| {
                a.now_ms < approval.until && approval.principal != a.principal
            }),
            "approval_required",
        )?;
        ensure(
            !self
                .operations
                .values()
                .any(|other| other.owner == op.owner && other.stage == Stage::Conflict),
            "needs_reconciliation",
        )
    }

    pub(super) fn permit(&mut self, a: &Authority<'_>, key: &str) -> Result<Value> {
        let op = self.operation(a, key)?;
        self.validate_sender(a, op)?;
        ensure(
            matches!(op.stage, Stage::Pending | Stage::Retryable),
            "needs_reconciliation",
        )?;
        ensure(
            a.now_ms >= op.retry_after && op.attempt < op.spec.max_attempts,
            "retry_limit",
        )?;
        let op = self.change(key)?;
        op.attempt += 1;
        op.stage = Stage::Permitted;
        op.review.grant(a, op.attempt)?;
        op.permit = Some(Permit {
            lease: hash(&a.lease),
            principal: a.principal.into(),
            until: a.now_ms.saturating_add(10_000),
        });
        Ok(op.summary())
    }

    pub(super) fn dispatch(&mut self, a: &Authority<'_>, key: &str, attempt: u64) -> Result<Value> {
        let op = self.operation(a, key)?;
        self.validate_sender(a, op)?;
        ensure(
            op.attempt == attempt
                && op.stage == Stage::Permitted
                && op.permit.as_ref().is_some_and(|p| {
                    p.lease == hash(&a.lease) && p.principal == a.principal && a.now_ms < p.until
                }),
            "stale_lease",
        )?;
        let op = self.change(key)?;
        op.stage = Stage::Sent;
        op.review.send(a, op.attempt)?;
        op.permit = None;
        // Do not include an attempt number in the external idempotency key.
        Ok(
            json!({"attempt":attempt,"dispatch":{"key":key,"target":op.spec.target,"payload":op.spec.payload,
            "currency":op.spec.currency,"units":op.spec.units,"digest":op.digest,"reverse":op.spec.reverse}}),
        )
    }

    pub(super) fn close_permit(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        attempt: u64,
    ) -> Result<Value> {
        let op = self.operation(a, key)?;
        op.authorize(a)?;
        // The egress adapter may only send after committing consumption.
        // Here the old token demonstrably hasn't been consumed.
        ensure(
            op.attempt == attempt && op.stage == Stage::Permitted,
            "needs_reconciliation",
        )?;
        let op = self.change(key)?;
        op.permit = None;
        op.review
            .note(a, "closed_unused", json!({"attempt":attempt}))?;
        op.review.close(attempt, "closed_unused");
        op.stage = if op.attempt >= op.spec.max_attempts {
            Stage::Closed
        } else {
            Stage::Retryable
        };
        Ok(op.summary())
    }

    pub(super) fn observe(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        evidence: Evidence,
    ) -> Result<Value> {
        a.allow(Permission::Observer)?;
        self.adjudicate(a, key, evidence)
    }

    fn adjudicate(&mut self, a: &Authority<'_>, key: &str, evidence: Evidence) -> Result<Value> {
        let op = self.operation(a, key)?;
        op.validate_evidence(&evidence)?;
        identifier(&evidence.receipt)?;
        ensure(evidence.digest == op.digest, "proof_mismatch")?;
        ensure(
            evidence.attempt > 0 && evidence.attempt <= op.attempt,
            "revision_conflict",
        )?;
        if op.evidence.contains(&evidence) {
            return Ok(op.summary());
        }
        let same_attempt = evidence.attempt == op.attempt;
        let was_sent = op.stage == Stage::Sent;
        let cancelled = self.stopped(a.request_id) && op.spec.reverse.is_none();
        let mut conflict = false;
        match evidence.verdict {
            Verdict::Unknown | Verdict::Processing => {
                ensure(evidence.units == 0, "invalid_params")?;
            }
            Verdict::Applied => {
                ensure(evidence.units > 0, "invalid_params")?;
                let posting = hash(&(&op.spec.target, &evidence.receipt));
                let prior = self.postings.get(&posting).cloned();
                let observed = op.evidence.iter().find(|e| e.verdict == Verdict::Applied);
                let inconsistent = observed.is_some_and(|earlier| {
                    earlier.receipt != evidence.receipt || earlier.units != evidence.units
                });
                conflict = evidence.units > op.spec.units
                    || !same_attempt
                    || inconsistent
                    || op
                        .review
                        .result_digest
                        .as_ref()
                        .zip(evidence.result_digest.as_ref())
                        .is_some_and(|(old, new)| old != new)
                    || (!was_sent && op.stage != Stage::Applied)
                    || prior.as_ref().is_some_and(|owner| owner != key);
                if prior.is_none() {
                    self.postings.insert(posting, key.into());
                } else if let Some(other) = prior.filter(|other| other != key) {
                    self.change(&other)?
                        .dispute(a, "shared_posting", hash(&evidence))?;
                }
            }
            Verdict::NotApplied | Verdict::Rejected => {
                ensure(
                    evidence.units == 0 && evidence.closed,
                    "needs_reconciliation",
                )?;
                if !same_attempt {
                    return Err(err("revision_conflict", "旧回执不能核销新尝试"));
                }
                // A partially applied result can never be downgraded to
                // not-applied, even if a subsequent query says "not found".
                let corroborated = op.evidence.iter().any(|e| {
                    e.attempt == evidence.attempt && e.verdict == evidence.verdict && e.closed
                });
                conflict = (!was_sent && !corroborated)
                    || op.evidence.iter().any(|e| e.verdict == Verdict::Applied);
            }
        }
        let op = self.change(key)?;
        op.review.note(
            a,
            "evidence",
            json!({"attempt":evidence.attempt,"verdict":evidence.verdict,"proof":hash(&evidence)}),
        )?;
        if conflict {
            op.dispute(a, "conflicting_evidence", hash(&evidence))?;
        } else if was_sent && same_attempt {
            match evidence.verdict {
                Verdict::Unknown | Verdict::Processing => (),
                Verdict::Applied => {
                    if evidence.units == op.spec.units || evidence.closed {
                        op.stage = Stage::Applied;
                        op.applied = evidence.units;
                        op.receipt = Some(evidence.receipt.clone());
                    }
                }
                Verdict::Rejected => op.stage = Stage::Closed,
                Verdict::NotApplied => {
                    if cancelled || op.attempt >= op.spec.max_attempts {
                        op.stage = Stage::Closed
                    } else {
                        op.stage = Stage::Retryable;
                        op.retry_after = a.now_ms.saturating_add(100u64 << op.attempt.min(10));
                    }
                }
            }
        }
        if same_attempt
            && op.stage == Stage::Applied
            && evidence.verdict == Verdict::Applied
            && evidence.result_digest.is_some()
        {
            op.review.result_digest = evidence.result_digest.clone();
        }
        if same_attempt && op.stage != Stage::Sent {
            op.review.close(
                op.attempt,
                match op.stage {
                    Stage::Applied => "applied",
                    Stage::Conflict => "conflict",
                    Stage::Retryable => "not_applied",
                    _ => "closed",
                },
            );
        }
        op.evidence.push(evidence);
        Ok(op.summary())
    }
}
