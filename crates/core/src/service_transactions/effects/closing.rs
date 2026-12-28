//! Ends an operation without another payment: an unsent one is closed, and a named person takes
//! over what stays with the target. Neither changes what the target has done.
use super::*;

#[derive(Serialize, Deserialize)]
pub(super) struct Waiver {
    units: u64,
    responsible: String,
    reason: String,
    principal: String,
    at: u64,
}

impl Ledger {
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
            (op.spec.reverse.is_some() || op.spec.optional)
                && matches!(op.stage, Stage::Pending | Stage::Retryable)
                && a.now_ms
                    >= op
                        .spec
                        .expires_at
                        .min(op.spec.idempotency_until.unwrap_or(u64::MAX)),
            "blocked",
        )?;
        let op = self.change(key)?;
        op.review
            .note(a, "abandoned_unsent", json!({"reason":reason}))?;
        op.stage = Stage::Closed;
        op.approval = None;
        Ok(op.summary())
    }

    /// Leaves a named amount with the target. The caller states it, so that a decision about
    /// another state of the ledger cannot pass. An open outcome has no amount to state.
    pub(in crate::service_transactions) fn waive(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        revision: u64,
        units: u64,
        responsible: &str,
        reason: &str,
    ) -> Result<Value> {
        a.allow(Permission::Admin)?;
        for text in [responsible, reason] {
            identifier(text)?;
        }
        let op = self.operation(a, key)?;
        op.at(revision)?;
        ensure(
            self.stopped(a.request_id) && op.spec.reverse.is_none() && op.waiver.is_none(),
            "blocked",
        )?;
        ensure(
            matches!(op.stage, Stage::Applied | Stage::Conflict)
                && op.review.pending.is_empty()
                && !self
                    .reversals(op)
                    .any(|undo| matches!(undo.stage, Stage::Permitted | Stage::Sent)),
            "needs_reconciliation",
        )?;
        ensure(units > 0 && units == self.residual(op), "residual_mismatch")?;
        let unsent: Vec<_> = self
            .reversals(op)
            .filter(|undo| matches!(undo.stage, Stage::Pending | Stage::Retryable))
            .map(|undo| undo.spec.key.clone())
            .collect();
        for undo in unsent {
            let undo = self.change(&undo)?;
            undo.review
                .note(a, "abandoned_unsent", json!({"reason":reason}))?;
            undo.stage = Stage::Closed;
            undo.approval = None;
        }
        let op = self.change(key)?;
        op.review.note(
            a,
            "waived",
            json!({"units":units,"responsible":responsible}),
        )?;
        op.waiver = Some(Waiver {
            units,
            responsible: responsible.into(),
            reason: reason.into(),
            principal: a.principal.into(),
            at: a.now_ms,
        });
        Ok(op.summary())
    }

    /// What a request leaves outside, per operation somebody took over.
    pub(in crate::service_transactions) fn residuals(&self, owner: &str) -> Vec<Value> {
        self.operations
            .iter()
            .filter(|(_, op)| op.owner == owner)
            .filter_map(|(key, op)| {
                let w = op.waiver.as_ref()?;
                Some(json!({"key":key,"target":op.spec.target,"currency":op.spec.currency,
                    "units":w.units,"returned":self.returned(op),"disputed":op.stage==Stage::Conflict,
                    "receipt":op.receipt,"responsible":w.responsible,"reason":w.reason,
                    "by":w.principal,"at":w.at}))
            })
            .collect()
    }
}
