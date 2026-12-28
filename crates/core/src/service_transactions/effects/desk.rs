//! What the ledger shows a person before a decision. A book is a copy that nobody stores, and what
//! waits for an approval is decided by the check the approval itself goes through.
use super::*;

/// The ledger, read once for any number of requests.
pub struct Book(Ledger);

impl Book {
    pub fn open(state: &Value) -> Result<Self> {
        Ledger::read(state).map(Self)
    }

    /// Operations of the request that an approver can decide about now.
    pub fn awaiting(&self, id: &str, now: u64) -> Vec<Value> {
        let a = reader(id, now, Permission::Approver);
        let ledger = &self.0;
        if ledger.clear_to_act(id).is_err()
            || (ledger.child_receipts.contains_key(id) && !ledger.stopped(id))
        {
            return vec![];
        }
        let own = ledger.operations.iter().filter(|(_, op)| op.owner == id);
        own.filter(|(key, _)| ledger.approvable(&a, key).is_ok())
            .map(|(key, op)| {
                let mut seen = ledger.outline(key, op);
                seen["payload"] = op.spec.payload.clone();
                seen["attempts_left"] =
                    json!((op.spec.max_attempts + op.unused).saturating_sub(op.attempt));
                seen["ends_request"] = json!(op.spec.reverse.is_none() && !op.spec.optional);
                seen["earlier"] = json!(op.lapsed(now));
                seen["replaces"] = json!(ledger.replaced(key, op));
                seen
            })
            .collect()
    }

    /// Approvals that count and have not been used yet.
    pub fn approved(&self, id: &str, now: u64) -> Vec<String> {
        let own = self.0.operations.iter().filter(|(_, op)| op.owner == id);
        own.filter(|(_, op)| {
            matches!(op.stage, Stage::Pending | Stage::Retryable)
                && op.approval.as_ref().is_some_and(|p| p.until > now)
        })
        .map(|(key, _)| key.clone())
        .collect()
    }

    /// Reads on as if this approval had been taken back, which the next command will do.
    pub fn without_approval(&mut self, id: &str, now: u64, key: &str, why: &str) -> Result<()> {
        let a = reader(id, now, Permission::Worker);
        self.0.void_approval(&a, key, why).map(drop)
    }

    /// Every operation of the request. `full`: with the evidence and who did what.
    pub fn operations(&self, id: &str, now: u64, full: bool) -> Result<Vec<Value>> {
        let a = reader(id, now, Permission::Admin);
        let ledger = &self.0;
        let own = ledger.operations.iter().filter(|(_, op)| op.owner == id);
        own.map(|(key, op)| {
            let mut seen = ledger.outline(key, op);
            seen["residual"] = json!(if op.spec.reverse.is_none() && op.waiver.is_none() {
                ledger.residual(op)
            } else {
                0
            });
            seen["settled"] = json!(ledger.settled(op, false));
            if full {
                seen["remaining"] = json!(ledger.unallocated(op).ok());
                seen["escalated"] = json!(op.stage == Stage::Sent && op.review.probing.exhausted());
                seen["audit"] = ledger.audit(&a, key)?["audit"].take();
            }
            Ok(seen)
        })
        .collect()
    }
}

/// Reads on behalf of nobody in particular, so no decision can be made with it.
fn reader(id: &str, now_ms: u64, permission: Permission) -> Authority<'_> {
    Authority {
        request_id: id,
        principal: "",
        lease: "",
        now_ms,
        permission,
    }
}

impl Operation {
    /// Approvals this operation has had and that no longer count, with the reason.
    fn lapsed(&self, now: u64) -> Vec<Value> {
        let mut given: Vec<Value> = vec![];
        for note in &self.review.history {
            let why = match note["kind"].as_str() {
                Some("approved") => {
                    given.push(json!({"by":note["actor"],"at":note["at"],
                        "until":note["detail"]["until"]}));
                    continue;
                }
                Some("revoked") => json!("withdrawn_by_approver"),
                Some("approval_void") => note["detail"]["reason"].clone(),
                _ => continue,
            };
            if let Some(last) = given.last_mut() {
                last["ended_at"] = note["at"].clone();
                last["reason"] = why;
            }
        }
        for approval in &mut given {
            if approval["reason"].is_null() && approval["until"].as_u64().is_none_or(|u| u <= now) {
                approval["ended_at"] = approval["until"].clone();
                approval["reason"] = json!("approval_lapsed");
            }
        }
        given.retain(|approval| !approval["reason"].is_null());
        given
    }

    fn ending(&self) -> &'static str {
        if self.rejection.is_some() {
            "refused_by_approver"
        } else if self.evidence.iter().any(|e| e.verdict == Verdict::Rejected) {
            "refused_by_target"
        } else {
            "expired"
        }
    }
}

impl Ledger {
    fn outline(&self, key: &str, op: &Operation) -> Value {
        let mut seen = op.summary();
        seen["key"] = json!(key);
        seen["revision"] = json!(op.review.revision());
        seen["target"] = json!(op.spec.target);
        seen["units"] = json!(op.spec.units);
        seen["currency"] = json!(op.spec.currency);
        seen["expires_at"] = json!(op.spec.expires_at);
        seen["reverse"] = json!(op.spec.reverse);
        seen["irreversible"] = json!(op.spec.irreversible);
        seen["max_attempts"] = json!(op.spec.max_attempts);
        let named = op.spec.reverse.as_ref().or(op.spec.refunds.as_ref());
        if let Some((key, original)) = named.and_then(|key| self.operations.get_key_value(key)) {
            seen["original"] = json!({"key":key,"request_id":original.owner,
                "receipt":original.receipt,"units":original.applied,
                "currency":original.spec.currency,"returned":self.returned_in_all(original)});
        }
        seen
    }

    /// Units of an entry that are proven to be back, by its own request or by a later one.
    fn returned_in_all(&self, original: &Operation) -> u64 {
        let key = Some(&original.spec.key);
        self.operations
            .values()
            .filter(|op| op.stage == Stage::Applied)
            .filter(|op| op.spec.reverse.as_ref() == key || op.spec.refunds.as_ref() == key)
            .map(|op| op.applied)
            .sum()
    }

    /// Earlier inverses of the same entry that ended without giving anything back.
    fn replaced(&self, key: &str, op: &Operation) -> Vec<Value> {
        let Some(original) = &op.spec.reverse else {
            return vec![];
        };
        self.operations
            .iter()
            .filter(|(other, undo)| {
                *other != key
                    && undo.spec.reverse.as_ref() == Some(original)
                    && undo.stage == Stage::Closed
            })
            .map(|(other, undo)| {
                json!({"key":other,"units":undo.spec.units,"currency":undo.spec.currency,
                    "ended":undo.ending(),
                    "by":undo.rejection.as_ref().map(|r| &r.principal),
                    "reason":undo.rejection.as_ref().map(|r| &r.reason),
                    "at":undo.rejection.as_ref().map(|r| r.at)})
            })
            .collect()
    }
}
