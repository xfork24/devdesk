//! What the server has to prove before anything it says counts as confirmed: that it is the primary
//! of this history, that a synchronous standby has everything that was written, and that nobody has
//! taken its place. The deployment either names one timeline and one standby, and somebody fences
//! the old writer AND its egress before that name changes, or it names a manager (`term.rs`).
use super::{
    Outcome, Value, error,
    term::{Term, View},
};
use postgres::{Client, GenericClient};

/// A standby repeats its position at least every 10 s (`wal_receiver_status_interval`). One that is
/// silent for longer may have been promoted behind a broken network. The manager promotes nobody
/// before the leader lock has expired, which takes longer than this.
pub(super) const FRESH: &str = "15 seconds";

/// The sizes of a page and of a segment of the log, for `written`.
pub(super) const SIZES: &str = "current_setting('wal_block_size')::bigint,
    pg_size_bytes(current_setting('wal_segment_size'))";
/// Where the last record ends. When it fills its page, the insert position already counts the
/// header of the next one, which nobody writes before the next record: a standby that has
/// everything would never reach it. No record ends right behind a header, so this hides none.
pub(super) fn written(insert: i64, page: i64, segment: i64) -> i64 {
    const HEADER: i64 = 24;
    const FIRST_HEADER: i64 = 40;
    if insert % segment == FIRST_HEADER {
        insert - FIRST_HEADER
    } else if insert % page == HEADER {
        insert - HEADER
    } else {
        insert
    }
}

pub(super) enum Guard {
    Pinned(Pin),
    Managed(Box<Term>),
}
pub(super) struct Pin {
    system: String,
    timeline: String,
    standby: String,
}
fn word(value: &Value, key: &str) -> Outcome<String> {
    value[key]
        .as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "invalid_durability".into())
}

impl Guard {
    pub fn parse(value: &Value) -> Outcome<Option<Self>> {
        if value.is_null() {
            return Ok(None);
        }
        if value.get("manager").is_some() {
            // The manager says who is the primary and who its standby, so the file must not.
            let known = ["system_id", "manager"];
            if !value
                .as_object()
                .is_some_and(|o| o.keys().all(|k| known.contains(&&**k)))
            {
                return Err("invalid_durability".into());
            }
            let term = Term::new(word(value, "system_id")?, &value["manager"])?;
            return Ok(Some(Self::Managed(Box::new(term))));
        }
        let pin = Pin {
            system: word(value, "system_id")?,
            timeline: word(value, "timeline")?,
            standby: word(value, "standby")?,
        };
        if pin.timeline.len() != 8
            || !pin.timeline.bytes().all(|b| b.is_ascii_hexdigit())
            || !pin
                .standby
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err("invalid_durability".into());
        }
        Ok(Some(Self::Pinned(pin)))
    }
    pub fn term(&self) -> Option<&Term> {
        match self {
            Self::Managed(term) => Some(term),
            Self::Pinned(_) => None,
        }
    }
    /// Whether a new connection may be used. `proves`: it may also take the time to prove a term
    /// that this process does not know yet.
    pub fn admit(&self, db: &mut Client, proves: bool) -> Outcome<()> {
        match self {
            Self::Pinned(pin) => pin.check(db),
            Self::Managed(term) => term.admit(db, proves),
        }
    }
    pub fn check(&self, db: &mut impl GenericClient) -> Outcome<()> {
        self.view(db).map(drop)
    }
    fn view(&self, db: &mut impl GenericClient) -> Outcome<Option<View>> {
        let view = match self {
            Self::Pinned(pin) => pin.check(db).map(|()| None)?,
            Self::Managed(term) => Some(term.check(db)?),
        };
        let clock: i64 = db
            .query_one(
                "SELECT (extract(epoch FROM clock_timestamp())*1000)::bigint",
                &[],
            )
            .map_err(error)?
            .get(0);
        let local = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "clock_invalid")?
            .as_millis() as i64;
        if clock.abs_diff(local) > 2000 {
            return Err("database_clock_skew".into());
        }
        Ok(view)
    }
    // Includes the observed prefix on read/replay paths, even when a writer
    // has become visible locally while waiting for synchronous replication.
    pub fn confirm(&self, db: &mut Client) -> Outcome<()> {
        let row = db
            .query_one(
                &format!("SELECT (pg_current_wal_insert_lsn()-'0/0')::bigint,{SIZES}"),
                &[],
            )
            .map_err(error)?;
        let lsn = written(row.get(0), row.get(1), row.get(2));
        for _ in 0..50 {
            let view = self.view(db)?;
            let reached = match (self, view) {
                (Self::Pinned(pin), _) => pin.reached(db, lsn)?,
                (_, view) => view.is_some_and(|view| view.reached(lsn)),
            };
            if reached {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Err("durability_unconfirmed".into())
    }
}

impl Pin {
    fn check(&self, db: &mut impl GenericClient) -> Outcome<()> {
        let ok:bool=db.query_one("SELECT NOT pg_is_in_recovery() AND current_setting('transaction_read_only')='off'
            AND current_setting('fsync')='on' AND current_setting('synchronous_commit') IN ('on','remote_apply')
            AND (SELECT system_identifier::text FROM pg_control_system())=$1
            AND left(pg_walfile_name(pg_current_wal_insert_lsn()),8)=$2
            AND current_setting('synchronous_standby_names')=$3
            AND (SELECT count(*) FROM pg_stat_replication WHERE application_name=$3)=1
            AND (SELECT count(*) FROM pg_stat_replication WHERE application_name=$3 AND state='streaming' AND sync_state='sync' AND flush_lsn IS NOT NULL)=1",
            &[&self.system,&self.timeline,&self.standby]).map_err(error)?.get(0);
        if ok {
            Ok(())
        } else {
            Err("durability_unavailable".into())
        }
    }
    fn reached(&self, db: &mut Client, lsn: i64) -> Outcome<bool> {
        db.query_one(
            "SELECT count(*)=1 AND count(*) FILTER (WHERE state='streaming' AND sync_state='sync'
                AND (flush_lsn-'0/0')::bigint >= $2)=1
             FROM pg_stat_replication WHERE application_name=$1",
            &[&self.standby, &lsn],
        )
        .map_err(error)
        .map(|row| row.get(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_header_without_a_record_is_not_waited_for() {
        const PAGE: i64 = 8192;
        for segment in [1 << 20, 16 << 20, 1 << 30] {
            let end = |insert| written(insert, PAGE, segment);
            let (first, later) = (3 * segment, 3 * segment + 5 * PAGE);
            assert_eq!(end(first + 40), first);
            assert_eq!(end(later + 24), later);
            // The rest of a record that began on the page before is written like any other.
            for record in [first + 48, first + 64, later + 32, later + 40, later + 48] {
                assert_eq!(end(record), record);
            }
            assert_eq!(end(first), first);
            assert_eq!(end(later), later);
        }
    }

    #[test]
    fn a_manager_and_a_pin_exclude_each_other() {
        let manager =
            json!({"kind":"patroni","cluster":"orders","members":["http://10.0.0.1:8008"]});
        let pinned = json!({"system_id":"7","timeline":"00000001","standby":"b"});
        assert!(Guard::parse(&Value::Null).unwrap().is_none());
        let read = |value: &Value| Guard::parse(value).map(|guard| guard.unwrap().term().is_some());
        assert_eq!(read(&pinned), Ok(false));
        assert_eq!(read(&json!({"system_id":"7","manager":manager})), Ok(true));
        let mut both = pinned.clone();
        both["manager"] = manager.clone();
        for wrong in [
            both,
            json!({"manager":manager}),
            json!({"system_id":"7","manager":{}}),
            json!({"system_id":"7"}),
            json!({"system_id":"7","timeline":"1","standby":"b"}),
        ] {
            assert_eq!(read(&wrong), Err("invalid_durability".into()), "{wrong}");
        }
    }
}
