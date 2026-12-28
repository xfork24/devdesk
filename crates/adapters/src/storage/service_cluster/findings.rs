//! What an alert is about: the requests behind it, where they are, and why. Every condition stands
//! here once, for the number that raises the alert and for the rows that explain it.
use super::{Outcome, Tx, Value, error};
use serde_json::json;

/// How many requests an alert names. The number says how many there are.
const NAMED: i64 = 5;

/// A counter, when a row counts, and the reason of the row. `$2`: now. `$3`: how long a step may
/// be silent.
type Condition = (&'static str, &'static str, &'static str);

const PENDING: &str = "jsonb_path_exists(body,'$.round.calls.*?(@.state==\"pending\")')";
const SAGA: &str = "coalesce(body#>>'{saga_next,trouble,code}',body->>'saga_blocker',
  body#>>'{error,code}','needs_decision')";
/// Of requests that have not ended.
const OPEN: &[Condition] = &[
    (
        "stalled",
        "body->>'status'='running' AND (body->>'until')::bigint>$2 AND
         coalesce((body->>'progress_deadline')::bigint,(body->>'progress_at')::bigint+$3::bigint)<=$2",
        "'no_progress'",
    ),
    (
        "approval_overdue",
        "body->>'status'='waiting_interaction' AND (body->>'wait_warning_at')::bigint<=$2",
        "'unanswered'",
    ),
    (
        "model_overdue",
        "body->>'status'='waiting_agent' AND (body->>'wait_warning_at')::bigint<=$2 AND NOT {pending}",
        "'no_turn'",
    ),
    (
        "tool_approval_overdue",
        "body->>'status'='waiting_agent' AND (body->>'wait_warning_at')::bigint<=$2 AND {pending}",
        "'write_unanswered'",
    ),
    (
        "rollback_overdue",
        "body->>'status'='cancelling' AND jsonb_typeof(body->'undo')='object'
         AND (body->>'progress_at')::bigint+$3::bigint<=$2",
        "'rollback_unanswered'",
    ),
    (
        "retrying",
        "body->>'status'='queued' AND
         greatest((body->>'deferrals')::bigint,(body->>'step_errors')::bigint)>2",
        "body#>>'{last_step_error,code}'",
    ),
    (
        "compensation_failed",
        "body->>'status'='cancelling' AND body#>>'{saga_next,op}'='review'",
        SAGA,
    ),
    (
        "transaction_blocked",
        "body->>'status'='blocked' AND body#>>'{saga_next,op}'='review'",
        SAGA,
    ),
    (
        "outcome_unconfirmed",
        "body->>'status' IN ('blocked','cancelling') AND body#>>'{saga_next,escalated}'='true'",
        SAGA,
    ),
    ("compensating", "body->>'status'='cancelling'", SAGA),
];
/// The same, for alerts whose number another query already gives.
const NAMES: &[Condition] = &[
    (
        "queued",
        "due IS NOT NULL AND body->>'status'='queued'",
        "'waiting'",
    ),
    ("blocked", "body->>'status'='blocked'", SAGA),
    (
        "expired",
        "due IS NOT NULL AND body->>'status'='running' AND (body->>'until')::bigint<=$2",
        "'lease_expired'",
    ),
    (
        "transaction_overdue",
        "body->>'status' IN ('cancelling','blocked') AND body->>'has_transactions'='true'
         AND (body->>'progress_at')::bigint+$3::bigint<=$2",
        SAGA,
    ),
];
const UNFINISHED: &str =
    "kind='request' AND body->>'status' NOT IN ('cancelled','completed','failed')";

/// The same for other records. `when` has to be the condition of an index.
struct Job {
    counter: &'static str,
    when: &'static str,
    reason: &'static str,
    request: &'static str,
    since: &'static str,
}
const JOBS: &[Job] = &[
    Job {
        counter: "disputed",
        when: "kind='request' AND (body?'posting_conflict' OR body->>'tx_discrepancy'='true')",
        reason: "CASE WHEN body?'posting_conflict' THEN 'posting_conflict' ELSE 'tx_discrepancy' END",
        request: "key",
        since: "(body->>'progress_at')::bigint",
    },
    Job {
        counter: "delegation_errors",
        when: "kind='delegation' AND (body->>'errors')::int>2 AND due IS NOT NULL",
        reason: "body->>'last_error'",
        request: "body->>'parent'",
        since: "due",
    },
    Job {
        counter: "archive_errors",
        when: "kind='archive' AND (body->>'errors')::int>2 AND due IS NOT NULL",
        reason: "body->>'last_error'",
        request: "key",
        since: "due",
    },
    Job {
        counter: "missing_replicas",
        when: "kind='object_degraded' AND body->>'missing'='true'",
        reason: "'copy_missing'",
        request: "NULL::text",
        since: "(body->>'at')::bigint",
    },
    Job {
        counter: "webhook_dead",
        when: "kind='webhook' AND body->>'state'='dead'",
        reason: "coalesce(body->>'reason','refused')",
        request: "body#>>'{event,request_id}'",
        since: "coalesce((body->>'dead_at')::bigint,(body#>>'{event,time_ms}')::bigint)",
    },
];
const LATE: Job = Job {
    counter: "archive_late",
    when: "kind='archive' AND due<=$2",
    reason: "coalesce(body->>'last_error','not_taken')",
    request: "key",
    since: "due",
};

fn condition(text: &str) -> String {
    text.replace("{pending}", PENDING)
}

impl Tx<'_> {
    /// How many requests and jobs are in each condition that somebody may have to know.
    pub fn stale_progress(&mut self, threshold: i64) -> Outcome<Value> {
        let counted: String = OPEN
            .iter()
            .map(|(name, when, _)| format!("'{name}',count(*) FILTER (WHERE {}),", condition(when)))
            .collect();
        let jobs: String = JOBS
            .iter()
            .map(|Job { counter, when, .. }| {
                format!(
                    "'{counter}',(SELECT count(*) FROM runtime_record WHERE scope=$1 AND {when}),"
                )
            })
            .collect();
        let sql = format!(
            "SELECT jsonb_build_object({counted}{jobs}
             'lease_losses',(SELECT coalesce(sum(lease_losses),0) FROM runtime_tally WHERE scope=$1),
             'oldest_transaction_ms',coalesce(max($2-(body->>'progress_at')::bigint)
               FILTER (WHERE body->>'status' IN ('cancelling','blocked') AND body->>'has_transactions'='true'),0))
             FROM runtime_record WHERE scope=$1 AND {UNFINISHED}"
        );
        self.db
            .query_one(&sql, &[&self.scope, &(self.now as i64), &threshold])
            .map_err(error)
            .map(|r| r.get(0))
    }

    /// The oldest rows behind a counter, and how many there are.
    pub fn found(&mut self, counter: &str, threshold: i64) -> Outcome<Value> {
        let open = OPEN.iter().chain(NAMES).find(|(name, ..)| *name == counter);
        if let Some((_, when, reason)) = open {
            let when = format!("{UNFINISHED} AND {}", condition(when));
            let since = "coalesce((body->>'progress_at')::bigint,(body->>'created_at')::bigint)";
            return self.rows(&when, reason, "key", since, threshold, None);
        }
        let job = JOBS.iter().chain([&LATE]).find(|j| j.counter == counter);
        let job = job.ok_or("unknown_condition")?;
        self.rows(
            job.when,
            job.reason,
            job.request,
            job.since,
            threshold,
            None,
        )
    }
    /// The open requests that a node worked on last.
    pub fn found_at(&mut self, node: &str) -> Outcome<Value> {
        let when = format!("{UNFINISHED} AND body->>'status' IN ('queued','running')");
        let reason = "coalesce(body#>>'{last_step_error,code}',body->>'status')";
        let since = "(body->>'progress_at')::bigint";
        self.rows(&when, reason, "key", since, 0, Some(node))
    }

    fn rows(
        &mut self,
        when: &str,
        reason: &str,
        request: &str,
        since: &str,
        threshold: i64,
        node: Option<&str>,
    ) -> Outcome<Value> {
        let sql = format!(
            "SELECT count(*) OVER (),jsonb_strip_nulls(jsonb_build_object('request_id',{request},
               'node',body->>'node','reason',{reason},'since',{since}))
             FROM runtime_record WHERE scope=$1 AND {when}
             AND $2::bigint IS NOT NULL AND $3::bigint IS NOT NULL
             AND ($4::text IS NULL OR body->>'node'=$4)
             ORDER BY {since} NULLS LAST,key LIMIT {NAMED}"
        );
        let rows = self
            .db
            .query(&sql, &[&self.scope, &(self.now as i64), &threshold, &node])
            .map_err(error)?;
        let count = rows.first().map_or(0, |row| row.get::<_, i64>(0));
        let rows: Vec<Value> = rows.iter().map(|row| row.get(1)).collect();
        Ok(json!({"count":count,"requests":rows}))
    }
}
