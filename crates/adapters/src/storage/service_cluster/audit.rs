//! Who decided, changed or was refused what in a scope. All of it has one form, whatever it is
//! about: `at`, `kind`, `action`, `actor`, `role`, and `request_id`, `reason` and `detail` where
//! there is one. Beside it: the messages to a webhook, which an administrator lists and repeats.
use super::{Outcome, Tx, Value, error};
use postgres::types::ToSql;
use serde_json::json;
use std::collections::BTreeMap;

/// Which rows a caller wants, the newest first.
#[derive(Default)]
pub struct Audits<'a> {
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub kind: Option<&'a str>,
    pub actor: Option<&'a str>,
    pub request: Option<&'a str>,
    /// The last row of the page before.
    pub before: Option<(i64, &'a str)>,
    pub limit: i64,
}

const AT: &str = "(body->>'at')::bigint";

impl Tx<'_> {
    pub fn audits(&mut self, asked: &Audits<'_>) -> Outcome<Vec<(String, Value)>> {
        let mut sql =
            "SELECT key,body FROM runtime_record WHERE scope=$1 AND kind='audit'".to_owned();
        let mut given: Vec<&(dyn ToSql + Sync)> = vec![&self.scope];
        let (from, to) = (format!("{AT}>="), format!("{AT}<"));
        // Only what was asked for gets into the text, so that each question finds its index.
        let numbers = [(&from, &asked.since), (&to, &asked.until)];
        for (condition, value) in numbers {
            if let Some(value) = value {
                given.push(value);
                sql.push_str(&format!(" AND {condition}${}", given.len()));
            }
        }
        let names = [
            ("kind", &asked.kind),
            ("actor", &asked.actor),
            ("request_id", &asked.request),
        ];
        for (field, value) in names {
            if let Some(value) = value {
                given.push(value);
                sql.push_str(&format!(" AND body->>'{field}'=${}", given.len()));
            }
        }
        if asked.request.is_some() {
            sql.push_str(" AND body?'request_id'");
        }
        if let Some((at, key)) = &asked.before {
            given.push(at);
            given.push(key);
            let n = given.len();
            sql.push_str(&format!(" AND ({AT},key)<(${},${n})", n - 1));
        }
        given.push(&asked.limit);
        let n = given.len();
        sql.push_str(&format!(" ORDER BY {AT} DESC,key DESC LIMIT ${n}"));
        let rows = self.db.query(&sql, &given).map_err(error)?;
        Ok(rows.iter().map(|row| (row.get(0), row.get(1))).collect())
    }

    /// Adds what one process has counted since it last said so. The rows are written in the order
    /// of their keys, so that two processes cannot wait for each other.
    pub fn refused(&mut self, counted: &BTreeMap<String, Value>) -> Outcome<()> {
        for (key, row) in counted {
            self.db
                .execute(
                    "INSERT INTO runtime_record AS old(scope,kind,key,body) VALUES($1,'audit',$2,$3)
                     ON CONFLICT(scope,kind,key) DO UPDATE SET body=old.body||jsonb_build_object(
                      'count',(old.body->>'count')::bigint+(excluded.body->>'count')::bigint,
                      'last_at',greatest((old.body->>'last_at')::bigint,(excluded.body->>'last_at')::bigint))",
                    &[&self.scope, key, row],
                )
                .map_err(error)?;
        }
        Ok(())
    }
    /// Refusals, ended alerts and delivered messages about them from before that time.
    pub fn forget_notes(&mut self, before: u64) -> Outcome<i64> {
        self.db
            .query_one(
                "SELECT runtime_forget_notes($1,$2)",
                &[&self.scope, &(before as i64)],
            )
            .map_err(error)
            .map(|row| row.get(0))
    }

    /// The messages in one state, or all of them, in the order of their identities.
    pub fn deliveries(
        &mut self,
        state: Option<&str>,
        request: Option<&str>,
        after: &str,
        limit: i64,
    ) -> Outcome<Vec<Value>> {
        // Each of them has an index: what is due, what is dead, and what belongs to a request.
        let state = match state {
            None => "",
            Some("dead") => " AND body->>'state'='dead'",
            Some("pending") => " AND due IS NOT NULL",
            Some("delivered") => " AND body->>'state'='delivered'",
            Some("discarded") => " AND body->>'state'='discarded'",
            Some(_) => return Err("invalid_state".into()),
        };
        let of = match request {
            Some(_) => " AND runtime_link(kind,key,request,body)=$4",
            None => " AND $4::text IS NULL",
        };
        let sql = format!(
            "SELECT body||jsonb_build_object('due',due) FROM runtime_record
             WHERE scope=$1 AND kind='webhook' AND key>$2{state}{of} ORDER BY key LIMIT $3"
        );
        let rows = self
            .db
            .query(&sql, &[&self.scope, &after, &limit, &request])
            .map_err(error)?;
        Ok(rows.iter().map(|row| row.get(0)).collect())
    }
    /// What is still to be sent, of events and of alerts, and what has not arrived so far.
    pub fn outgoing(&mut self) -> Outcome<(Value, Value)> {
        let row = self
            .db
            .query_one(
                "SELECT jsonb_build_object('pending',count(*) FILTER (WHERE kind='webhook'),
                  'retrying',count(*) FILTER (WHERE kind='webhook' AND body->>'state'='retry')),
                 jsonb_build_object('pending',count(*) FILTER (WHERE kind='alert_notice'),
                  'failing',count(*) FILTER (WHERE kind='alert_notice' AND body?'last_error'),
                  'attempts',max((body->>'attempt')::bigint) FILTER (WHERE kind='alert_notice'),
                  'oldest_at',min((body->>'at')::bigint) FILTER (WHERE kind='alert_notice'),
                  'last_error',max(body->>'last_error') FILTER (WHERE kind='alert_notice'))
                 FROM runtime_record WHERE scope=$1 AND kind IN ('webhook','alert_notice')
                 AND due IS NOT NULL",
                &[&self.scope],
            )
            .map_err(error)?;
        let (webhooks, alerts): (Value, Value) = (row.get(0), row.get(1));
        Ok((
            webhooks,
            if alerts["pending"] == 0 {
                json!({"pending":0,"failing":0})
            } else {
                alerts
            },
        ))
    }
}
