//! Conditional resource changes and expiring reservations. The reservation key
//! includes its generation. It is never deleted (even an empty cancel closes it).
use super::*;

#[derive(Serialize, Deserialize)]
pub(super) struct Inventory {
    available: u64,
    revision: u64,
}

/// `{name: {available, revision}}`, for a reader that needs no more of the ledger than this.
pub fn stock(state: &Value) -> &Value {
    &state["inventory"]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Revision {
    resource: String,
    expected: u64,
    delta: i64,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Condition {
    Held,
    Released,
    Confirmed,
    Reversed,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Hold {
    pub(super) owner: String,
    resource: String,
    units: u64,
    pub(super) until: u64,
    revision: u64,
    state: Condition,
}

impl Hold {
    pub(super) fn valid(&self, a: &Authority<'_>) -> bool {
        self.owner == a.request_id && self.state == Condition::Held && a.now_ms < self.until
    }
    fn summary(&self) -> Value {
        json!({"state":self.state,"revision":self.revision,"until":self.until,"units":self.units})
    }
}

fn next(revision: u64) -> Result<u64> {
    revision
        .checked_add(1)
        .ok_or_else(|| err("revision_conflict", "资源修订号已用尽"))
}

impl Ledger {
    pub(super) fn define(
        &mut self,
        a: &Authority<'_>,
        resource: String,
        capacity: u64,
    ) -> Result<Value> {
        a.allow(Permission::Admin)?;
        identifier(&resource)?;
        ensure(
            !self.inventory.contains_key(&resource),
            "idempotency_conflict",
        )?;
        self.inventory.insert(
            resource,
            Inventory {
                available: capacity,
                revision: 1,
            },
        );
        Ok(json!({"revision":1,"available":capacity}))
    }

    fn inventory(&mut self, key: &str) -> Result<&mut Inventory> {
        self.inventory
            .get_mut(key)
            .ok_or_else(|| err("not_found", "资源不存在"))
    }

    /// A trusted administrative adjustment. An insufficient balance or one
    /// stale read rejects every write in the group.
    pub(super) fn atomic(&mut self, a: &Authority<'_>, changes: Vec<Revision>) -> Result<Value> {
        a.allow(Permission::Admin)?;
        ensure(
            !changes.is_empty() && changes.len() <= 256,
            "invalid_params",
        )?;
        let mut result = BTreeMap::new();
        for change in changes {
            ensure(!result.contains_key(&change.resource), "invalid_params")?;
            let account = self.inventory(&change.resource)?;
            ensure(account.revision == change.expected, "revision_conflict")?;
            account.available = account
                .available
                .checked_add_signed(change.delta)
                .ok_or_else(|| err("insufficient_capacity", "资源调整超过上限"))?;
            account.revision = next(account.revision)?;
            result.insert(
                change.resource,
                json!({"available":account.available,"revision":account.revision}),
            );
        }
        Ok(json!({"changes":result}))
    }

    pub(super) fn reserve(
        &mut self,
        a: &Authority<'_>,
        key: String,
        resource: String,
        units: u64,
        until: u64,
    ) -> Result<Value> {
        a.allow(Permission::Worker)?;
        identifier(&key)?;
        ensure(!self.stopped(a.request_id), "cancelled")?;
        ensure(units > 0 && a.now_ms < until, "invalid_params")?;
        if let Some(hold) = self.holds.get(&key) {
            ensure(
                hold.valid(a)
                    && hold.resource == resource
                    && hold.units == units
                    && hold.until == until,
                "idempotency_conflict",
            )?;
            return Ok(hold.summary());
        }
        let account = self.inventory(&resource)?;
        account.available = account
            .available
            .checked_sub(units)
            .ok_or_else(|| err("insufficient_capacity", "可用资源不足"))?;
        account.revision = next(account.revision)?;
        let hold = Hold {
            owner: a.request_id.into(),
            resource,
            units,
            until,
            revision: 1,
            state: Condition::Held,
        };
        let answer = hold.summary();
        self.holds.insert(key, hold);
        Ok(answer)
    }

    pub(super) fn renew(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        revision: u64,
        until: u64,
    ) -> Result<Value> {
        a.allow(Permission::Worker)?;
        ensure(!self.stopped(a.request_id), "cancelled")?;
        let hold = self
            .holds
            .get_mut(key)
            .ok_or_else(|| err("not_found", "预留不存在"))?;
        ensure(
            hold.valid(a) && revision == hold.revision && until > hold.until,
            "revision_conflict",
        )?;
        hold.until = until;
        hold.revision = next(revision)?;
        Ok(hold.summary())
    }

    pub(super) fn confirm(&mut self, a: &Authority<'_>, key: &str, revision: u64) -> Result<Value> {
        a.allow(Permission::Worker)?;
        ensure(!self.stopped(a.request_id), "cancelled")?;
        ensure(self.hold_ready(key, true), "needs_reconciliation")?;
        let hold = self
            .holds
            .get_mut(key)
            .ok_or_else(|| err("not_found", "预留不存在"))?;
        ensure(
            hold.valid(a) && revision == hold.revision,
            "revision_conflict",
        )?;
        hold.revision = next(revision)?;
        hold.state = Condition::Confirmed;
        Ok(hold.summary())
    }

    /// What the target signed about an operation on a hold decides the state of the hold. That is
    /// so too when the receipt comes after `until`, or while its body is still missing.
    /// `renewed`: the time the target now holds it to, otherwise the hold was consumed.
    pub(super) fn follow_target(
        &mut self,
        a: &Authority<'_>,
        operation: &str,
        renewed: Option<u64>,
    ) -> Result<Value> {
        a.allow(Permission::Observer)?;
        let key = self
            .hold_moved_by(a.request_id, operation)
            .ok_or_else(|| err("not_applied", "目标没有确认这项预留操作"))?;
        let hold = self
            .holds
            .get_mut(&key)
            .filter(|hold| hold.owner == a.request_id)
            .ok_or_else(|| err("not_found", "预留不存在"))?;
        if hold.state == Condition::Held {
            match renewed {
                Some(until) => hold.until = hold.until.max(until),
                None => hold.state = Condition::Confirmed,
            }
            hold.revision = next(hold.revision)?;
        }
        let mut seen = hold.summary();
        seen["key"] = json!(key);
        Ok(seen)
    }

    pub(super) fn release(&mut self, a: &Authority<'_>, key: &str, expire: bool) -> Result<Value> {
        identifier(key)?;
        if expire {
            a.allow(Permission::Admin)?
        } else if self.stopped(a.request_id) {
            a.allow(Permission::Compensator)?
        } else {
            a.allow(Permission::Worker)?
        }
        let Some(hold) = self.holds.get(key) else {
            ensure(!expire, "not_found")?;
            let empty = Hold {
                owner: a.request_id.into(),
                resource: String::new(),
                units: 0,
                until: 0,
                revision: 1,
                state: Condition::Released,
            };
            let result = empty.summary();
            self.holds.insert(key.into(), empty);
            return Ok(result);
        };
        ensure(hold.owner == a.request_id, "denied")?;
        if hold.state == Condition::Released {
            return Ok(hold.summary());
        }
        ensure(hold.state == Condition::Held, "revision_conflict")?;
        if expire {
            ensure(a.now_ms >= hold.until, "blocked")?;
        } else {
            ensure(self.hold_ready(key, false), "needs_reconciliation")?;
        }
        self.restore_units(key, Condition::Released)
    }

    pub(super) fn reverse_hold(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        revision: u64,
    ) -> Result<Value> {
        a.allow(Permission::Compensator)?;
        ensure(
            self.stopped(a.request_id) && self.hold_ready(key, false),
            "blocked",
        )?;
        let hold = self
            .holds
            .get(key)
            .ok_or_else(|| err("not_found", "预留不存在"))?;
        ensure(
            hold.owner == a.request_id
                && hold.state == Condition::Confirmed
                && hold.revision == revision,
            "revision_conflict",
        )?;
        self.restore_units(key, Condition::Reversed)
    }

    fn restore_units(&mut self, key: &str, state: Condition) -> Result<Value> {
        let hold = self
            .holds
            .get_mut(key)
            .ok_or_else(|| err("not_found", "预留不存在"))?;
        let account = self
            .inventory
            .get_mut(&hold.resource)
            .ok_or_else(|| err("storage", "预留资源丢失"))?;
        account.available = account
            .available
            .checked_add(hold.units)
            .ok_or_else(|| err("storage", "资源数量越界"))?;
        account.revision = next(account.revision)?;
        hold.state = state;
        hold.revision = next(hold.revision)?;
        Ok(hold.summary())
    }

    pub(super) fn hold(&self, a: &Authority<'_>, key: &str) -> Result<Value> {
        let hold = self
            .holds
            .get(key)
            .ok_or_else(|| err("not_found", "预留不存在"))?;
        ensure(hold.owner == a.request_id, "denied")?;
        Ok(hold.summary())
    }

    pub(super) fn holds_settled(&self, owner: &str, success: bool) -> bool {
        self.holds
            .values()
            .filter(|h| h.owner == owner)
            .all(|h| match h.state {
                Condition::Held => false,
                Condition::Confirmed => success,
                _ => true,
            })
    }

    pub(super) fn confirmed(&self, key: &str) -> bool {
        self.holds
            .get(key)
            .is_some_and(|h| h.state == Condition::Confirmed)
    }
}
