//! Reads for the people who approve and operate: which requests wait for whom, and a search.
//! They belong into a snapshot (`Store::read`) and lock nothing. Every query names its scope.
//! A position in a list is the time a request was accepted and its id, which never change.
use super::{Link, Mode, Outcome, Tx, Value, error};
use postgres::types::ToSql;

/// Large parts that no list shows.
const UNSHOWN: [&str; 7] = [
    "contract",
    "input",
    "files",
    "state",
    "result",
    "manifest",
    "worker_context",
];
/// Written exactly like the predicate of the index `runtime_active`.
const OPEN: &str = "body->>'status' NOT IN ('cancelled','completed','failed')";
const ACCEPTED: &str = "(body->>'created_at')::bigint";

/// Whose questions are asked for. A requester only sees the own ones.
pub struct Asked<'a> {
    pub role: &'a str,
    pub owner: Option<&'a str>,
    /// Every open request may hold an operation: a deployment without a service of its own.
    pub ledger_only: bool,
}

#[derive(Default)]
pub struct Search<'a> {
    pub ids: Option<&'a [String]>,
    pub owner: Option<&'a str>,
    pub statuses: Option<&'a [String]>,
    /// Requests that have not ended, and ended ones with a dispute.
    pub open: bool,
    pub since: Option<i64>,
    pub until: Option<i64>,
}

/// The time and the id of the last request a reader has seen.
pub type Position<'a> = Option<(i64, &'a str)>;

fn found(db: &mut Link, sql: &str, values: &[&(dyn ToSql + Sync)]) -> Outcome<Vec<Value>> {
    let rows = db.query(sql, values).map_err(error)?;
    rows.iter()
        .map(|row| row.try_get(0).map_err(error))
        .collect()
}

impl Tx<'_> {
    /// Requests that may wait for somebody with this role, the oldest first. Who asks still has to
    /// look into the ledger: an operation may be approved already.
    pub fn asking(&mut self, asked: &Asked, after: Position, limit: i64) -> Outcome<Vec<Value>> {
        let (at, id) = after.unwrap_or((i64::MIN, ""));
        found(
            &mut self.db,
            &format!(
                "SELECT body FROM runtime_record WHERE scope=$1 AND kind='request' AND {OPEN}
                 AND (body->>'status'='waiting_interaction' AND body#>>'{{interaction,role}}'=$2
                  OR $2='approver' AND ($4
                   OR body->>'has_transactions'='true' AND body->>'status' IN ('blocked','cancelling')
                   OR body->>'status'='waiting_agent' AND body#>'{{round,binding,tools}}' IS NOT NULL))
                 AND ($3::text IS NULL OR body->>'owner'=$3) AND ({ACCEPTED},key)>($5,$6)
                 ORDER BY {ACCEPTED},key LIMIT $7"
            ),
            &[&self.scope, &asked.role, &asked.owner, &asked.ledger_only, &at, &id, &limit],
        )
    }

    /// Requests without their large parts, the latest first. The text of the query is made of the
    /// constants below; every value is a parameter.
    pub fn search(&mut self, by: &Search, before: Position, limit: i64) -> Outcome<Vec<Value>> {
        let unshown: &[&str] = &UNSHOWN;
        let mut wanted = String::new();
        let mut values: Vec<&(dyn ToSql + Sync)> = vec![&self.scope, &unshown, &limit];
        let (at, id) = before.unwrap_or((i64::MAX, ""));
        if let Some(ids) = &by.ids {
            values.push(ids);
            wanted += &format!(" AND key=ANY(${})", values.len());
        }
        if let Some(owner) = &by.owner {
            values.push(owner);
            wanted += &format!(" AND body->>'owner'=${}", values.len());
        }
        if let Some(statuses) = &by.statuses {
            values.push(statuses);
            wanted += &format!(" AND body->>'status'=ANY(${})", values.len());
        }
        if by.open {
            // Two short lists with an index each, however long the history is.
            wanted += &format!(
                " AND key IN (SELECT key FROM runtime_record WHERE scope=$1 AND kind='request' AND {OPEN}
                  UNION SELECT key FROM runtime_record WHERE scope=$1 AND kind='request'
                  AND (body?'posting_conflict' OR body->>'tx_discrepancy'='true'))"
            );
        }
        if let Some(since) = &by.since {
            values.push(since);
            wanted += &format!(" AND {ACCEPTED}>=${}", values.len());
        }
        if let Some(until) = &by.until {
            values.push(until);
            wanted += &format!(" AND {ACCEPTED}<${}", values.len());
        }
        if before.is_some() {
            values.extend([&at as &(dyn ToSql + Sync), &id]);
            wanted += &format!(
                " AND ({ACCEPTED},key)<(${},${})",
                values.len() - 1,
                values.len()
            );
        }
        found(
            &mut self.db,
            &format!(
                "SELECT body-$2::text[] FROM runtime_record WHERE scope=$1 AND kind='request'{wanted}
                 ORDER BY {ACCEPTED} DESC,key DESC LIMIT $3"
            ),
            &values,
        )
    }

    /// Whether the ledger can be read in parts.
    pub fn split(&self) -> bool {
        self.ledger.is_some()
    }

    /// The part of the ledger that one request and its family can see, which is all of it in
    /// layout 1. Only for reading: nothing can be saved from it.
    pub fn ledger_of(&mut self, request: &str) -> Outcome<Value> {
        if self.ledger.is_none() || self.mode != Mode::Look {
            return self.get("meta", "transactions");
        }
        let none: &[&str] = &[];
        let seen: Option<Value> = self
            .db
            .query_one(
                "SELECT runtime_slice($1,runtime_family($1,$2),'','',$3)",
                &[&self.scope, &request, &none],
            )
            .map_err(error)?
            .get(0);
        seen.ok_or_else(|| "corrupt_layout".into())
    }

    /// Where the feed stands in this snapshot, so that a reader of a list continues from here.
    pub fn feed_position(&mut self) -> Outcome<i64> {
        let row = self
            .db
            .query_one(
                "SELECT cursor,(SELECT count(*) FROM runtime_record WHERE scope=$1
                  AND kind='retired_generation') FROM runtime_authority WHERE scope=$1",
                &[&self.scope],
            )
            .map_err(error)?;
        // Like `Tx::feed`, which gives every generation of the database its own range.
        Ok(row.get::<_, i64>(1) * (1 << 36) + row.get::<_, i64>(0))
    }
}
