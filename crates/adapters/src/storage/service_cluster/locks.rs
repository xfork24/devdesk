//! Which records a transaction locks, and in which order.
//!
//! There are three kinds of transactions in a scope:
//!
//! - **alone** (`Store::write`) closes the gate of the scope and needs no other lock. Revocation,
//!   admission, promotion and every other release command, a change of the rules, a new generation
//!   and the start of a process use it. The next transaction of anybody sees what it changed. The
//!   row of the authority names the revision of the rules, so everybody learns it with the gate.
//! - **shared** (`Store::shared`) passes the gate together with others and locks each record it
//!   decides about when it first reads it.
//! - **look** (`Store::read`) reads one snapshot and locks nothing.
//!
//! The gate is a fair queue, so steady shared work cannot keep out somebody who waits for it
//! alone. In a shared transaction the ranks below are the one order for everybody:
//!
//! | Rank | Record | Held by |
//! |---|---|---|
//! | 0 | the gate, then the row of the authority | everybody |
//! | 10 | `delegate_in`, `upload_session`, `submission`, the turn of a background job | acceptance, uploads, collector, webhooks and what an administrator does with them, alerts, retention |
//! | 20 | a place among the claims, or among the acceptances | claim, acceptance |
//! | 30 | `request` | claim (skips what is held), step, renewal, answer, adapter, archive, delegation, retention, a call of an agent and the decision about its write |
//! | 40 | the ledger. Layout 1: all of it. Layout 2: shared, then the family and the keys that the command names | steps, answers, commands with transactions, and the adapter: permit, answer, and an attempt that never left. Writes of an agent and their rollback. Retention, for a request with a ledger |
//! | 50 | business identities (`occupy`, `business_attempt`) | the same |
//! | 60 | `entity`, `saga_lane`, `agent_budget`, OCR quota, `node` | steps, adapter, node report, a turn of an agent |
//! | 70 | `object` | reservation and publication of a file |
//! | 80 | the groups with a declared limit | claim, acceptance, reservations |
//! | 100 | the event cursor, from the last statement to the commit | everybody who writes an event |
//! | 110 | the counters of the scope, by a trigger during the commit | who reserves or releases a file, or takes over a lost lease |
//!
//! A record without a rank is either constant, written alone (the release registry, the rules and
//! their proposals), written only by one process (`replica`) or by whoever has the turn for it (the
//! feeds of evidence), or belongs to a request and is read only by
//! those who hold that request. A transaction never holds two requests: it only looks at
//! the second one with `peek`. A child in another scope of the same database is locked after its
//! parent, and a child has no children there. Of one rank a transaction takes one record. Only the
//! collector takes several objects, and there is one collector at a time.
//!
//! What operators see needs no rank. A row of the audit is new and is not changed. Rows that count
//! refusals are written by several Controls, each time all of one transaction in the order of their
//! keys. `alert` and `alert_notice` belong to whoever has the turn of the same name.
//!
//! Retention removes one request in one transaction: its turn, the request, and the ledger if the
//! request has one. The end of the chain of statements is a row of its own, which only the holder
//! of the turn and a policy that is declared for the first time lock, both after the turn.
use super::{Outcome, Tx, Value, error};

pub(super) const PLACES: i32 = 16;
/// The transaction needs more than it locked. The store repeats it with everything it needs.
pub(super) const TOO_NARROW: &str = "too_narrow";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Alone,
    Shared,
    Look,
}
impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Alone => "alone",
            Self::Shared => "shared",
            Self::Look => "look",
        }
    }
}

fn rank(kind: &str, key: &str) -> Option<u8> {
    Some(match (kind, key) {
        ("delegate_in" | "upload_session" | "submission" | "turn", _) => 10,
        ("place", _) => 20,
        ("request", _) => 30,
        ("meta", "transactions") => 40,
        ("business_attempt", _) => 50,
        ("entity" | "saga_lane" | "agent_budget" | "node", _) | ("meta", "ocr.quota") => 60,
        ("object", _) => 70,
        _ => return None,
    })
}

/// The records this transaction holds, in the order in which it took them.
#[derive(Default)]
pub(super) struct Held {
    taken: Vec<(u8, String)>,
    /// Counts exactly, together with nobody.
    pub strict: bool,
}
impl Held {
    pub fn mark(&self) -> usize {
        self.taken.len()
    }
    /// The database gives back what was locked after a savepoint.
    pub fn back(&mut self, mark: usize) {
        self.taken.truncate(mark);
    }
    fn has(&self, name: &str) -> bool {
        self.taken.iter().any(|(_, held)| held == name)
    }
    fn add(&mut self, rank: u8, name: String) {
        debug_assert!(
            self.taken.iter().all(|(before, _)| *before <= rank),
            "{name} is locked after {:?}",
            self.taken
        );
        self.taken.push((rank, name));
    }
}

impl Tx<'_> {
    /// Whether this transaction still has to lock the record.
    pub(super) fn open(&self, kind: &str, key: &str) -> bool {
        self.mode == Mode::Shared
            && rank(kind, key).is_some()
            && !self.held.has(&format!("{kind}/{key}"))
    }
    pub(super) fn hold(&mut self, kind: &str, key: &str) {
        if let Some(rank) = rank(kind, key) {
            self.held.add(rank, format!("{kind}/{key}"));
        }
    }
    /// Locks a record and reads it as the last holder left it. The clock goes on with the wait.
    pub(super) fn take(&mut self, kind: &str, key: &str) -> Outcome<Value> {
        self.hold(kind, key);
        let row = self
            .db
            .query_one(
                "SELECT body,clock FROM runtime_take($1,$2,$3)",
                &[&self.scope, &kind, &key],
            )
            .map_err(error)?;
        self.now = row.get::<_, i64>(1) as u64;
        Ok(row.get::<_, Option<Value>>(0).unwrap_or_default())
    }
    /// Business identities and limit groups have locks of their own.
    pub(super) fn follow(&mut self, rank: u8, name: &str) {
        if self.mode == Mode::Shared {
            self.held.add(rank, name.to_owned());
        }
    }
    /// A record that this transaction creates. Nobody can wait for it before the commit, so it
    /// has no place in the order.
    pub(super) fn created(&mut self, kind: &str, key: &str) {
        self.held.taken.push((0, format!("{kind}/{key}")));
    }
    /// Only one transaction at a time does this kind of background work in the scope.
    pub fn turn(&mut self, work: &str) -> Outcome<()> {
        if self.open("turn", work) {
            self.take("turn", work)?;
        }
        Ok(())
    }
    /// Locks the ledger before other records that follow it in the order.
    pub fn hold_ledger(&mut self) -> Outcome<()> {
        if self.open("meta", "transactions") {
            self.lock_ledger(false)?;
        }
        Ok(())
    }
    /// `together`: with others that name other keys, which only layout 2 can tell apart.
    pub(super) fn lock_ledger(&mut self, together: bool) -> Outcome<()> {
        self.hold("meta", "transactions");
        let how = if together { "_shared" } else { "" };
        self.db
            .query_one(
                &format!(
                    "SELECT pg_advisory_xact_lock{how}(runtime_key($1,'meta','transactions'))"
                ),
                &[&self.scope],
            )
            .map_err(error)
            .map(drop)
    }

    /// Whether one more fits under a limit that all transactions of the scope share. Far from the
    /// limit up to `PLACES` of them go on side by side. Close to it `Store::limited` repeats the
    /// transaction, and then they wait for each other.
    pub(super) fn room(
        &mut self,
        what: &str,
        maximum: i64,
        count: impl FnOnce(&mut Self) -> Outcome<i64>,
    ) -> Outcome<bool> {
        if self.mode != Mode::Shared {
            return Ok(count(self)? < maximum);
        }
        self.hold("place", what);
        let how = if self.held.strict { "places" } else { "place" };
        self.db
            .query_one(
                &format!("SELECT runtime_{how}($1,$2,$3)"),
                &[&self.scope, &what, &PLACES],
            )
            .map_err(error)?;
        let taken = count(self)?;
        if self.held.strict || taken + i64::from(PLACES) <= maximum {
            Ok(taken < maximum)
        } else {
            Err(TOO_NARROW.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_savepoint_gives_back_what_was_locked_after_it() {
        let mut held = Held::default();
        held.add(30, "request/a".into());
        let mark = held.mark();
        held.add(60, "entity/b".into());
        assert!(held.has("entity/b"));
        held.back(mark);
        assert!(held.has("request/a") && !held.has("entity/b"));
        held.add(40, "meta/transactions".into());
    }

    #[test]
    #[should_panic = "is locked after"]
    fn a_lock_against_the_order_is_a_fault_of_the_program() {
        let mut held = Held::default();
        held.add(40, "meta/transactions".into());
        held.add(30, "request/a".into());
    }
}
