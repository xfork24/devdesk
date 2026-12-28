//! What is left of an operation: units a new reversal may use, units still with the target, and
//! whether a request may end with it.
use super::*;

impl Operation {
    /// The request goes on without this item. Nothing of it took place.
    pub(in crate::service_transactions) fn skipped(&self) -> bool {
        self.spec.optional && self.stage == Stage::Closed
    }
}

impl Ledger {
    pub(super) fn reversals<'a>(
        &'a self,
        original: &'a Operation,
    ) -> impl Iterator<Item = &'a Operation> {
        self.operations
            .values()
            .filter(|op| op.spec.reverse.as_ref() == Some(&original.spec.key))
    }

    // Includes pending and unknown postings. The authority serializes this
    // decision and insertion under the same resource lock across all requests.
    pub(super) fn unallocated(&self, original: &Operation) -> Result<u64> {
        self.operations
            .values()
            .filter(|op| {
                [&op.spec.reverse, &op.spec.refunds, &op.spec.consumes]
                    .iter()
                    .any(|key| key.as_ref() == Some(&original.spec.key))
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

    /// Units of an ended entry that a later refund may still take. Every refund counts from the
    /// moment it is planned, so requests that ask at the same time cannot take the same units.
    pub(super) fn refundable(&self, original: &Operation) -> u64 {
        let taken: u64 = self
            .operations
            .values()
            .filter(|op| {
                op.spec.reverse.as_ref() == Some(&original.spec.key)
                    || op.spec.refunds.as_ref() == Some(&original.spec.key)
            })
            .map(Operation::pending_units)
            .sum();
        original.applied.saturating_sub(taken)
    }

    /// The entry `spec` pays back, if a later request may do that.
    pub(super) fn refund_source(
        &self,
        id: &str,
        key: &str,
        spec: &Specification,
    ) -> Result<&Operation> {
        let original = self
            .operations
            .get(key)
            .ok_or_else(|| err("original_not_found", "没有这笔原流水"))?;
        ensure(
            original.owner != id
                && original.stage == Stage::Applied
                && !original.spec.irreversible
                && original.spec.reverse.is_none()
                && original.spec.currency == spec.currency
                && original.spec.target == spec.target,
            "original_not_refundable",
        )?;
        Ok(original)
    }

    /// What the target's entry number stands for, and how much of it can still go back.
    pub(in crate::service_transactions) fn refund_origin(
        &self,
        target: &str,
        receipt: &str,
    ) -> Result<Value> {
        let (key, op) = self
            .postings
            .get(&hash(&(target, receipt)))
            .and_then(|key| self.operations.get_key_value(key))
            .ok_or_else(|| err("original_not_found", "没有这笔原流水"))?;
        Ok(
            json!({"key":key,"request":op.owner,"receipt":op.receipt,"currency":op.spec.currency,
            "applied":op.applied,"refundable":self.refundable(op)}),
        )
    }

    /// Units proven to be back.
    pub(super) fn returned(&self, original: &Operation) -> u64 {
        self.reversals(original)
            .filter(|op| op.stage == Stage::Applied)
            .map(|op| op.applied)
            .sum()
    }

    /// Units that stay with the target if nothing more happens. A disputed operation counts in
    /// full: nobody has proven a smaller amount.
    pub(super) fn residual(&self, op: &Operation) -> u64 {
        match op.stage {
            Stage::Applied => op.applied.saturating_sub(self.returned(op)),
            Stage::Conflict => op.spec.units,
            _ => 0,
        }
    }

    pub(super) fn reversed(&self, original: &Operation) -> bool {
        self.reversals(original)
            .all(|op| matches!(op.stage, Stage::Applied | Stage::Closed))
            && self.returned(original) == original.applied
    }

    /// Whether a forward operation ended without a trace at its target: it never took place, or
    /// every unit is proven to be back. Only then the same business may be attempted again.
    pub(in crate::service_transactions) fn traceless(&self, id: &str, key: &str) -> Result<bool> {
        let op = self
            .operations
            .get(key)
            .filter(|op| op.owner == id && op.spec.reverse.is_none())
            .ok_or_else(|| err("not_found", "操作不存在"))?;
        Ok(op.waiver.is_none()
            && match op.stage {
                Stage::Closed => true,
                Stage::Applied => self.reversed(op),
                _ => false,
            })
    }

    /// Whether a reversal of this entry was refused, or ran out unsent.
    pub(super) fn undo_refused(&self, original: &Operation) -> bool {
        self.reversals(original).any(|op| op.stage == Stage::Closed)
    }

    /// A named person answers for what is left of this operation, or of the one it reverses.
    pub(super) fn waived(&self, op: &Operation) -> bool {
        op.waiver.is_some()
            || op
                .spec
                .reverse
                .as_ref()
                .and_then(|key| self.operations.get(key))
                .is_some_and(|original| original.waiver.is_some())
    }

    pub(super) fn settled(&self, op: &Operation, success: bool) -> bool {
        if success {
            return op.skipped()
                || op.stage == Stage::Applied
                    && op.applied == op.spec.units
                    && op.spec.reverse.is_none()
                    && op.result_ready()
                    && op.spec.hold.as_ref().is_none_or(|key| self.confirmed(key));
        }
        match op.stage {
            Stage::Closed => true,
            Stage::Applied => op.spec.reverse.is_some() || self.waived(op) || self.reversed(op),
            Stage::Conflict => self.waived(op),
            _ => false,
        }
    }

    pub(in crate::service_transactions) fn operations_settled(
        &self,
        owner: &str,
        success: bool,
    ) -> bool {
        self.operations
            .values()
            .filter(|op| op.owner == owner)
            .all(|op| self.settled(op, success))
    }

    /// The hold of an operation the target has applied in full.
    pub(in crate::service_transactions) fn hold_moved_by(
        &self,
        id: &str,
        operation: &str,
    ) -> Option<String> {
        self.operations
            .get(operation)
            .filter(|op| {
                op.owner == id && op.stage == Stage::Applied && op.applied == op.spec.units
            })
            .and_then(|op| op.spec.hold.clone())
    }

    pub(in crate::service_transactions) fn hold_ready(&self, key: &str, confirm: bool) -> bool {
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
}
