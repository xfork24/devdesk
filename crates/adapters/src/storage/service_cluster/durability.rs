//! Optional strict primary + designated synchronous standby. The deployment
//! manager fences the old writer AND its egress before changing this pin.
use super::{Outcome, Value, error};
use postgres::{Client, GenericClient};

pub(super) struct Guard {
    system: String,
    timeline: String,
    standby: String,
}
impl Guard {
    pub fn parse(value: &Value) -> Outcome<Option<Self>> {
        if value.is_null() {
            return Ok(None);
        }
        let field = |k: &str| {
            value[k]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .ok_or("invalid_durability")
        };
        let guard = Self {
            system: field("system_id")?,
            timeline: field("timeline")?,
            standby: field("standby")?,
        };
        if guard.timeline.len() != 8
            || !guard.timeline.bytes().all(|b| b.is_ascii_hexdigit())
            || !guard
                .standby
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err("invalid_durability".into());
        }
        Ok(Some(guard))
    }

    pub fn check(&self, db: &mut impl GenericClient) -> Outcome<()> {
        let ok:bool=db.query_one("SELECT NOT pg_is_in_recovery() AND current_setting('transaction_read_only')='off'
            AND current_setting('fsync')='on' AND current_setting('synchronous_commit') IN ('on','remote_apply')
            AND (SELECT system_identifier::text FROM pg_control_system())=$1
            AND left(pg_walfile_name(pg_current_wal_insert_lsn()),8)=$2
            AND current_setting('synchronous_standby_names')=$3
            AND (SELECT count(*) FROM pg_stat_replication WHERE application_name=$3)=1
            AND (SELECT count(*) FROM pg_stat_replication WHERE application_name=$3 AND state='streaming' AND sync_state='sync' AND flush_lsn IS NOT NULL)=1",
            &[&self.system,&self.timeline,&self.standby]).map_err(error)?.get(0);
        if !ok {
            return Err("durability_unavailable".into());
        }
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
        Ok(())
    }
    // Includes the observed prefix on read/replay paths, even when a writer
    // has become visible locally while waiting for synchronous replication.
    pub fn confirm(&self, db: &mut Client) -> Outcome<()> {
        let lsn: String = db
            .query_one("SELECT pg_current_wal_insert_lsn()::text", &[])
            .map_err(error)?
            .get(0);
        for _ in 0..50 {
            self.check(db)?;
            let ok: bool = db
                .query_one(
                    "SELECT count(*)=1 AND count(*) FILTER (WHERE state='streaming' AND sync_state='sync' AND flush_lsn >= $2::text::pg_lsn)=1
                FROM pg_stat_replication WHERE application_name=$1",
                    &[&self.standby, &lsn],
                )
                .map_err(error)?
                .get(0);
            if ok {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Err("durability_unconfirmed".into())
    }
}
