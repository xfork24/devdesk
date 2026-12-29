//! The term of a primary that a high-availability manager may replace while the service runs.
//!
//! A failover keeps the generation of the scope: the new primary has every record that was
//! confirmed, so requests, grants, rules and leases go on. That is safe because of four facts, each
//! with its own witness:
//!
//! - **Nothing confirmed is missing.** A record counts as confirmed only once the synchronous
//!   standby has it, and Patroni promotes no other standby. Every process keeps the last position it
//!   saw there and compares it with the end of the old timeline.
//! - **Nobody else confirms.** The standby the old primary waits for is the new primary, or it
//!   follows it. So the old primary finds no standby any more, whoever still reaches it.
//! - **The new primary holds the lock.** Patroni says so about the very server this process is
//!   connected to, which the start time of the server identifies.
//! - **There is no way back.** A process that knows a timeline uses no server on an earlier one.
//!
//! What cannot be shown stays closed. If confirmed records are missing, the whole database is closed
//! until people have decided (`scripts/domain/handover.py`).
use super::{
    Outcome, Value,
    durability::{FRESH, SIZES, written as end},
    error,
    manager::Manager,
};
use crate::telemetry::journal::{
    self,
    Level::{Error, Info},
};
use postgres::{Client, GenericClient};
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard},
    time::Instant,
};

pub(super) struct Term {
    system: String,
    pub manager: Manager,
    state: Mutex<State>,
    /// Only one connection at a time proves a term.
    turn: Mutex<()>,
}
#[derive(Default)]
struct State {
    known: Known,
    /// The last attempt to prove a term, if it failed.
    failed: Option<(Instant, String)>,
    /// What was last written to the log about it.
    said: Value,
    watched: Value,
}
/// The term this process works in. Timeline 0: none yet.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Known {
    timeline: u32,
    /// The standby has everything up to here.
    held: u64,
    /// Everything that was there when somebody last looked.
    next: u64,
}
impl Known {
    /// Positions are ends of records, so that the end of the timeline is never before one of them
    /// only because the standby had received half a record more.
    fn saw(&mut self, written: u64, flushed: u64) {
        for position in [self.next, written] {
            if flushed >= position {
                self.held = self.held.max(position);
            }
        }
        self.next = written;
    }
    /// Whether a server on a later timeline has everything. `None`: its history says nothing.
    fn continued(&self, ended: &BTreeMap<u32, u64>) -> Option<bool> {
        ended.get(&self.timeline).map(|end| *end >= self.held)
    }
}

/// One look at the server.
#[derive(Debug)]
pub(super) struct View {
    timeline: u32,
    written: u64,
    /// The least that the synchronous standbys have.
    flushed: u64,
}
impl View {
    pub fn reached(&self, lsn: i64) -> bool {
        self.flushed >= lsn as u64
    }
}

/// How many standbys a commit waits for. `None`: for nobody in particular.
fn awaited(names: &str) -> Option<i64> {
    // Every second part is a quoted name, which may contain anything. A star alone means everybody,
    // with quotes or without.
    let parts: Vec<_> = names.split('"').collect();
    let everybody = parts.iter().skip(1).step_by(2).any(|name| *name == "*");
    let plain = parts.into_iter().step_by(2).collect::<Vec<_>>().join("x");
    let plain = plain.trim().to_lowercase();
    if everybody || plain.is_empty() || plain.contains('*') {
        return None;
    }
    let Some((head, _)) = plain.split_once('(') else {
        return Some(1);
    };
    // `ANY` lets a commit pass with standbys that nobody can name afterwards.
    let head = head.strip_prefix("first").unwrap_or(head);
    head.trim().parse().ok().filter(|n| *n > 0)
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|p| p.into_inner())
}

impl Term {
    pub fn new(system: String, manager: &Value) -> Outcome<Self> {
        Ok(Self {
            system,
            manager: Manager::parse(manager)?,
            state: Mutex::default(),
            turn: Mutex::default(),
        })
    }

    /// The server may confirm at all, whatever its term.
    fn look(&self, db: &mut impl GenericClient) -> Outcome<View> {
        let row = db
            .query_one(
                &format!(
                    "SELECT NOT pg_is_in_recovery() AND current_setting('transaction_read_only')='off',
                      current_setting('fsync')='on' AND current_setting('synchronous_commit') IN ('on','remote_apply')
                       AND (SELECT system_identifier::text FROM pg_control_system())=$1,
                      current_setting('synchronous_standby_names'),
                      CASE WHEN NOT pg_is_in_recovery()
                       THEN ('x'||left(pg_walfile_name(pg_current_wal_insert_lsn()),8))::bit(32)::bigint END,
                      CASE WHEN NOT pg_is_in_recovery()
                       THEN (pg_current_wal_insert_lsn()-'0/0')::bigint END,
                      s.n,s.flushed,s.fresh,{SIZES}
                     FROM (SELECT count(*) n,min(flush_lsn-'0/0')::bigint flushed,
                        coalesce(bool_and(flush_lsn IS NOT NULL
                         AND reply_time>clock_timestamp()-interval '{FRESH}'),false) fresh
                       FROM pg_stat_replication WHERE state='streaming' AND sync_state='sync') s"
                ),
                &[&self.system],
            )
            .map_err(error)?;
        if !row.get::<_, bool>(0) {
            return Err("database_standby".into());
        }
        if !row.get::<_, bool>(1) {
            return Err("durability_unavailable".into());
        }
        let wanted = awaited(row.get(2));
        if wanted.is_none_or(|n| row.get::<_, i64>(5) < n) || !row.get::<_, bool>(7) {
            return Err("standby_unavailable".into());
        }
        Ok(View {
            timeline: row.get::<_, i64>(3) as u32,
            written: end(row.get(4), row.get(8), row.get(9)) as u64,
            flushed: row.get::<_, i64>(6) as u64,
        })
    }
    /// The same server, still in the term this process knows.
    pub fn check(&self, db: &mut impl GenericClient) -> Outcome<View> {
        let view = self.look(db)?;
        let mut state = lock(&self.state);
        if state.known.timeline != view.timeline {
            return Err(Self::other(&state.known, view.timeline).into());
        }
        state.known.saw(view.written, view.flushed);
        Ok(view)
    }
    fn other(known: &Known, timeline: u32) -> &'static str {
        if timeline < known.timeline {
            "database_superseded"
        } else {
            "failover_unproven"
        }
    }
    pub fn admit(&self, db: &mut Client, proves: bool) -> Outcome<()> {
        let arrived = Instant::now();
        let view = self.look(db)?;
        {
            let state = lock(&self.state);
            if state.known.timeline == view.timeline {
                return Ok(());
            }
            let other = Self::other(&state.known, view.timeline);
            if !proves || other != "failover_unproven" {
                return Err(other.into());
            }
        }
        let _turn = lock(&self.turn);
        let before = {
            let state = lock(&self.state);
            if state.known.timeline == view.timeline {
                return Ok(());
            }
            // Somebody else has just tried in vain.
            if let Some((at, code)) = &state.failed
                && *at > arrived
            {
                return Err(code.clone());
            }
            state.known
        };
        let done = self.prove(db, before, view.timeline);
        let mut state = lock(&self.state);
        let (said, done) = match done {
            Ok(proof) => {
                state.known = Known {
                    timeline: view.timeline,
                    ..Known::default()
                };
                state.failed = None;
                (json!({"timeline":view.timeline,"proof":proof}), Ok(()))
            }
            Err((code, why)) => {
                state.failed = Some((Instant::now(), code.into()));
                let said = json!({"timeline":view.timeline,"code":code,"message":why});
                (said, Err(code.into()))
            }
        };
        if state.said != said {
            match &done {
                Ok(()) => journal::write(Info, "database.term", said.clone()),
                Err(_) => journal::write(Error, "database.term_refused", said.clone()),
            }
            state.said = said;
        }
        done
    }

    /// Opens a term, or says what is missing. Returns the proof for the log.
    fn prove(
        &self,
        db: &mut Client,
        before: Known,
        timeline: u32,
    ) -> Result<Value, (&'static str, String)> {
        let sql = |e: postgres::Error| match e.code().map(|state| state.code()) {
            // Never declared, or withdrawn. No later attempt finds anything else.
            Some("42501") => ("account_not_declared", e.to_string()),
            _ => ("runtime_storage", error(e)),
        };
        let table: bool = db
            .query_one("SELECT to_regclass('runtime_term') IS NOT NULL", &[])
            .map_err(sql)?
            .get(0);
        let (last, refused, opened, own) = if table {
            let row = db
                .query_one(
                    "SELECT l.timeline,l.refused,t.proof->'ended',runtime_ended()
                     FROM runtime_last_term() l
                     LEFT JOIN runtime_term t ON t.system=$1 AND t.timeline=$2",
                    &[&self.system, &i64::from(timeline)],
                )
                .map_err(sql)?;
            let read = |at| row.get::<_, Option<Value>>(at).as_ref().map(written);
            (row.get(0), row.get(1), read(2), read(3))
        } else {
            (None::<i64>, false, None, None)
        };
        if refused {
            return Err((
                "confirmed_records_lost",
                "another process refused it".into(),
            ));
        }
        let unproven = |why| ("failover_unproven", why);
        let lock = self.manager.lock(db, &self.system, timeline);
        let (ended, member) = match (lock, opened) {
            (Ok(lock), _) => {
                super::term::lock(&self.state).watched = lock.watched;
                (lock.ended, lock.member)
            }
            // The manager is away. Whoever opened this term has asked it, and wrote down what it said.
            (Err(_), Some(ended)) => (ended, "an earlier proof".into()),
            (Err(why), None) => return Err(unproven(why)),
        };
        // The file of the server is there at once, the manager repeats it a little later.
        let ended = own.unwrap_or(ended);
        let parent = match before.timeline {
            0 => last.map_or(0, |last| last as u32),
            known => known,
        };
        if parent != 0 && parent != timeline && !ended.contains_key(&parent) {
            return Err(unproven(format!(
                "its history does not name timeline {parent}"
            )));
        }
        let held = shown(before.held);
        if before.timeline != 0 && before.continued(&ended) == Some(false) {
            let end = shown(ended[&parent]);
            let why = format!("timeline {parent} ended at {end}, but {held} was confirmed here");
            db.query_one(
                "SELECT runtime_refuse_term($1)",
                &[&json!({"held":held,"ended":end,"parent":parent})],
            )
            .map_err(sql)?;
            return Err(("confirmed_records_lost", why));
        }
        let ends: BTreeMap<_, _> = ended.iter().map(|(t, end)| (t, shown(*end))).collect();
        let mut proof = json!({"member":member,"manager":self.manager.cluster,"ended":ends,
            "held":(before.timeline != 0).then_some(&held)});
        if table {
            let open: bool = db
                .query_one("SELECT runtime_open_term($1)", &[&proof])
                .map_err(sql)?
                .get(0);
            if !open {
                return Err((
                    "confirmed_records_lost",
                    "another process refused it".into(),
                ));
            }
        }
        proof["follows"] = json!((parent != 0 && parent != timeline).then_some(parent));
        Ok(proof)
    }
    /// The schema came after the first connection of a new deployment.
    pub fn record(&self, db: &mut Client) -> Outcome<()> {
        let proof = json!({"manager":self.manager.cluster,"ended":{}});
        db.query_one("SELECT runtime_open_term($1)", &[&proof])
            .map_err(error)?;
        Ok(())
    }
    /// Asks the manager again, for the health report.
    pub fn watch(&self) {
        let seen = self.manager.look();
        lock(&self.state).watched = seen;
    }
    pub fn report(&self) -> Value {
        let state = lock(&self.state);
        json!({"timeline":state.known.timeline,"manager":state.watched,
            "failed":state.failed.as_ref().map(|(_, code)| code)})
    }
}

/// Positions as PostgreSQL writes them.
fn shown(position: u64) -> String {
    format!("{:X}/{:X}", position >> 32, position & 0xffff_ffff)
}
fn written(ended: &Value) -> BTreeMap<u32, u64> {
    let read = |(timeline, end): (&String, &Value)| {
        let (high, low) = end.as_str()?.split_once('/')?;
        let part = |text| u64::from_str_radix(text, 16).ok();
        Some((timeline.parse().ok()?, (part(high)? << 32) | part(low)?))
    };
    let lines = ended.as_object().into_iter().flatten();
    lines.filter_map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_has_to_wait_for_somebody_with_a_name() {
        for (names, count) in [
            ("", None),
            ("*", None),
            ("\"pg-2\"", Some(1)),
            ("pg2", Some(1)),
            // PostgreSQL drops the quotes before it compares, so this is everybody as well.
            ("\"*\"", None),
            ("1 (a, \"*\")", None),
            ("\"a*b\"", Some(1)),
            ("2 (a,\"b*(\")", Some(2)),
            ("FIRST 1 (a, b)", Some(1)),
            ("1 (*)", None),
            ("ANY 1 (a,b)", None),
            ("any 2 (a,b)", None),
            ("0 (a)", None),
        ] {
            assert_eq!(awaited(names), count, "{names}");
        }
    }

    #[test]
    fn only_positions_the_standby_has_reached_are_held() {
        let mut known = Known {
            timeline: 1,
            ..Known::default()
        };
        known.saw(100, 90);
        assert_eq!((known.held, known.next), (0, 100));
        // What was there the last time has arrived, and half a record of the next one.
        known.saw(250, 130);
        assert_eq!((known.held, known.next), (100, 250));
        known.saw(250, 250);
        assert_eq!(known.held, 250);
        known.saw(300, 200);
        assert_eq!(known.held, 250);
    }

    #[test]
    fn a_later_timeline_continues_what_was_confirmed_or_it_does_not() {
        let known = Known {
            timeline: 2,
            held: 500,
            next: 600,
        };
        let ends = |lines: &[(u32, u64)]| known.continued(&lines.iter().copied().collect());
        assert_eq!(ends(&[(1, 100), (2, 500)]), Some(true));
        assert_eq!(ends(&[(1, 100), (2, 499), (3, 900)]), Some(false));
        assert_eq!(ends(&[(1, 100)]), None);
    }

    #[test]
    fn positions_are_written_and_read_alike() {
        for position in [0, 50_331_744, (7 << 32) | 0xab] {
            let text = shown(position);
            assert_eq!(written(&json!({"3":text})), BTreeMap::from([(3, position)]));
        }
        assert_eq!(shown((7 << 32) | 0xab), "7/AB");
        assert!(written(&json!({"3":"x","y":"0/1"})).is_empty());
    }
}
