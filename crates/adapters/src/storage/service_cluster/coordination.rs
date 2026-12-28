//! Arbitration happens in the same transaction as the domain transition.
//! Cross-scope readers see aggregate consumption and opaque owner keys only.
use super::{Mode, Outcome, Tx, Value, error};
use serde_json::json;

impl Tx<'_> {
    pub fn check_authority(&mut self, cluster: &str, database: &str) -> Outcome<()> {
        let ok:bool=self.db.query_one("SELECT (SELECT system_identifier::text FROM pg_control_system())=$1
          AND current_database()::text=$2 AND EXISTS(SELECT 1 FROM pg_index WHERE indexrelid=to_regclass('runtime_shared_owner') AND indisvalid AND indisunique)",
          &[&cluster,&database]).map_err(error)?.get(0);
        if ok {
            Ok(())
        } else {
            Err("shared_authority_unavailable".into())
        }
    }
    /// The timeline of the server and the standby it waits for, as a file names them.
    pub fn writer(&mut self) -> Outcome<(String, String)> {
        let row = self
            .db
            .query_one(
                "SELECT left(pg_walfile_name(pg_current_wal_insert_lsn()),8),
                 btrim(current_setting('synchronous_standby_names'),'\"')",
                &[],
            )
            .map_err(error)?;
        Ok((row.get(0), row.get(1)))
    }
    pub fn occupy(&mut self, key: &str, owner: &str) -> Outcome<()> {
        self.follow(50, key);
        let count = self
            .db
            .execute(
                "INSERT INTO runtime_record AS current(scope,kind,key,body)
          VALUES($1,'shared_occupation',$2,$3)
          ON CONFLICT (key) WHERE kind='shared_occupation' DO UPDATE SET body=excluded.body
          WHERE current.scope=excluded.scope AND current.body=excluded.body",
                &[&self.scope, &key, &json!(owner)],
            )
            .map_err(error)?;
        if count == 1 {
            Ok(())
        } else {
            Err("business_key_reserved".into())
        }
    }
    pub fn quota_group(&mut self, key: &str, limits: &Value, register: bool) -> Outcome<()> {
        self.follow(80, key);
        self.db
            .query_one(
                "SELECT pg_advisory_xact_lock(hashtextextended($1,1752))",
                &[&key],
            )
            .map_err(error)?;
        if register {
            let mismatch: bool = self
                .db
                .query_one(
                    "SELECT EXISTS (SELECT 1 FROM runtime_record
               WHERE kind='quota_membership' AND key=$1 AND body<>$2 AND body<>'{}')",
                    &[&key, &limits],
                )
                .map_err(error)?
                .get(0);
            if mismatch {
                return Err("group_limit_mismatch".into());
            }
            self.put("quota_membership", key, limits, None)?;
        } else if self.get("quota_membership", key)? != *limits {
            return Err("group_not_registered".into());
        }
        Ok(())
    }
    pub fn quota_usage(&mut self, key: &str, meter: &str) -> Outcome<u64> {
        if meter == "running" {
            let n: i64 = self
                .db
                .query_one(
                    "SELECT coalesce(sum(runtime_busy(scope)),0)::bigint FROM runtime_record
                     WHERE kind='quota_membership' AND key=$1 AND body<>'{}'",
                    &[&key],
                )
                .map_err(error)?
                .get(0);
            return n.try_into().map_err(|_| "invalid_meter".into());
        }
        // One that declares no limit any more has left the group.
        const MEMBERS: &str = "(SELECT scope FROM runtime_record
             WHERE kind='quota_membership' AND key=$1 AND body<>'{}')";
        let sql = match meter {
            "queue" => format!(
                "SELECT count(*) FROM runtime_record WHERE scope IN {MEMBERS} AND kind='request'
                 AND body->>'status' NOT IN ('cancelled','completed','failed')"
            ),
            "bytes" => format!(
                "SELECT coalesce(sum(bytes),0)::bigint FROM runtime_tally WHERE scope IN {MEMBERS}"
            ),
            // One account for each role, and one for recognition.
            "micros" => format!(
                "SELECT ((SELECT coalesce(sum((body->>'charged')::bigint),0) FROM runtime_record
                   WHERE scope IN {MEMBERS} AND kind='agent_budget')
                 +(SELECT coalesce(sum((body->>'reserved_micros')::bigint),0) FROM runtime_record
                   WHERE scope IN {MEMBERS} AND kind='meta' AND key='ocr.quota'))::bigint"
            ),
            _ => return Err("invalid_meter".into()),
        };
        let n: i64 = self.db.query_one(&sql, &[&key]).map_err(error)?.get(0);
        n.try_into().map_err(|_| "invalid_meter".into())
    }
    /// Requests that stopped until somebody decides, oldest first. One that is being undone waits
    /// only at some of its steps.
    pub fn blocked(&mut self) -> Outcome<Vec<Value>> {
        Ok(self
            .db
            .query(
                "SELECT body FROM runtime_record WHERE scope=$1 AND kind='request'
                 AND body->>'status' NOT IN ('cancelled','completed','failed')
                 AND (body->>'status'='blocked' OR (body->>'status'='cancelling'
                  AND (body#>>'{saga_next,op}' IN ('review','approve') OR body#>>'{saga_next,escalated}'='true'
                   OR (body->>'has_transactions'='true' AND NOT body?'saga_order'))))
                 ORDER BY (body->>'progress_at')::bigint,key LIMIT 32",
                &[&self.scope],
            )
            .map_err(error)?
            .into_iter()
            .map(|row| row.get(0))
            .collect())
    }
    /// Background work that keeps failing, worst first.
    pub fn failing_jobs(&mut self) -> Outcome<Value> {
        self.db
            .query_one(
                "SELECT coalesce(jsonb_agg(job),'[]') FROM (SELECT jsonb_build_object(
                 'kind',kind,'key',key,'request_id',coalesce(body->'parent',body->'id'),
                 'errors',body->'errors','code',body->'last_error','retry_at',due) job
                 FROM runtime_record WHERE scope=$1 AND kind IN ('archive','delegation','saga_outbox')
                 AND due IS NOT NULL AND (body->>'errors')::int>0
                 ORDER BY (body->>'errors')::int DESC,key LIMIT 32) jobs",
                &[&self.scope],
            )
            .map_err(error)
            .map(|r| r.get(0))
    }
    pub fn stale_progress(&mut self, threshold: i64) -> Outcome<Value> {
        self.db.query_one("SELECT jsonb_build_object('stalled',count(*) FILTER (WHERE body->>'status'='running'
           AND (body->>'until')::bigint>$2 AND coalesce((body->>'progress_deadline')::bigint,(body->>'progress_at')::bigint+$3::bigint)<=$2),
           'approval_overdue',count(*) FILTER (WHERE body->>'status'='waiting_interaction' AND (body->>'wait_warning_at')::bigint<=$2),
           'model_overdue',count(*) FILTER (WHERE body->>'status'='waiting_agent' AND (body->>'wait_warning_at')::bigint<=$2),
           'lease_losses',(SELECT coalesce(sum(lease_losses),0) FROM runtime_tally WHERE scope=$1),
           'disputed',(SELECT count(*) FROM runtime_record WHERE scope=$1 AND kind='request'
             AND (body?'posting_conflict' OR body->>'tx_discrepancy'='true')),
           'retrying',count(*) FILTER (WHERE body->>'status'='queued' AND
             greatest((body->>'deferrals')::bigint,(body->>'step_errors')::bigint)>2),
           'compensation_failed',count(*) FILTER (WHERE body->>'status'='cancelling' AND body#>>'{saga_next,op}'='review'),
           'transaction_blocked',count(*) FILTER (WHERE body->>'status'='blocked' AND body#>>'{saga_next,op}'='review'),
           'outcome_unconfirmed',count(*) FILTER (WHERE body->>'status' IN ('blocked','cancelling') AND body#>>'{saga_next,escalated}'='true'),
           'delegation_errors',(SELECT count(*) FROM runtime_record WHERE scope=$1 AND kind='delegation' AND (body->>'errors')::int>2 AND due IS NOT NULL),
           'archive_errors',(SELECT count(*) FROM runtime_record WHERE scope=$1 AND kind='archive' AND (body->>'errors')::int>2 AND due IS NOT NULL),
           'missing_replicas',(SELECT count(*) FROM runtime_record WHERE scope=$1 AND kind='object_degraded' AND body->>'missing'='true'),
           'oldest_transaction_ms',coalesce(max($2-(body->>'progress_at')::bigint)
             FILTER (WHERE body->>'status' IN ('cancelling','blocked') AND body->>'has_transactions'='true'),0),
           'compensating',count(*) FILTER (WHERE body->>'status'='cancelling'))
            FROM runtime_record WHERE scope=$1 AND kind='request'
            AND body->>'status' NOT IN ('cancelled','completed','failed')",
          &[&self.scope,&(self.now as i64),&threshold]).map_err(error).map(|r|r.get(0))
    }
}
impl Tx<'_> {
    /// A request this worker holds according to the store, but not among the ones it runs.
    pub fn held_by(&mut self, node: &str, running: &[String]) -> Outcome<Option<Value>> {
        Ok(self
            .db
            .query_opt(
                "SELECT body FROM runtime_record WHERE scope=$1 AND kind='request'
                 AND body->>'status'='running' AND body->>'node'=$2 AND key<>ALL($3) LIMIT 1",
                &[&self.scope, &node, &running],
            )
            .map_err(error)?
            .map(|row| row.get(0)))
    }
    pub fn has_records(&mut self, kind: &str) -> Outcome<bool> {
        Ok(self
            .db
            .query_one(
                "SELECT EXISTS(SELECT 1 FROM runtime_record WHERE scope=$1 AND kind=$2)",
                &[&self.scope, &kind],
            )
            .map_err(error)?
            .get(0))
    }
}
impl Tx<'_> {
    /// A local child must join the caller's database transaction. Scope
    /// changes are only allowed for a configured target, never a client key.
    pub fn in_scope<T>(
        &mut self,
        target: &super::Store,
        run: impl FnOnce(&mut Tx<'_>) -> Outcome<T>,
    ) -> Outcome<T> {
        let mut inner = target.enter(self.db.nested().map_err(error)?, Mode::Shared)?;
        inner.held.strict = true;
        let out = run(&mut inner)?;
        let told = std::mem::take(&mut inner.told);
        inner.commit()?;
        self.told.extend(told);
        Ok(out)
    }
}

impl Tx<'_> {
    /// This projection never returns input, prompt, delivery or credentials.
    pub fn diagnostics(&mut self, id: &str) -> Outcome<Value> {
        self.db.query_opt("SELECT jsonb_build_object(
            'request_id',key,'step',body->'step','revision',body->'revision','status',body->'status',
            'digest',body->'digest','release_id',body->'release_id','epoch',body->'epoch',
            'lease_losses',body->'lease_losses_total','last_progress_ms',body->'progress_at',
            'blocked_by',body->'saga_blocker','transaction_stage',body#>'{transaction,stage}',
            'resolutions',body->'resolutions',
            'disputed',body?'posting_conflict' OR body->>'tx_discrepancy'='true',
            'archive_sha256',(SELECT body->'sha256' FROM runtime_record WHERE scope=$1 AND kind='archive' AND key=$2),
            'charges',(SELECT coalesce(jsonb_agg(sample),'[]') FROM (
                SELECT jsonb_build_object('kind',kind,'provider',coalesce(body->'provider',body#>'{selection,provider}'),
                 'state',coalesce(body->'state',body->'reason'),'cost_micros',coalesce(body->'cost_micros',body#>'{reservation,charge}')) sample
                FROM runtime_record WHERE scope=$1 AND
                ((kind='agent_cost' AND body->>'request'=$2) OR (kind='ocr.binding' AND body->>'request_id'=$2))
                ORDER BY key LIMIT 128) costs),
            'events',(SELECT jsonb_agg(sample ORDER BY revision) FROM (
                SELECT revision,jsonb_build_object('revision',revision,'type',event->'type','cursor',cursor) sample
                FROM runtime_events WHERE scope=$1 AND request_id=$2 ORDER BY revision DESC LIMIT 32) history))
            FROM runtime_record WHERE scope=$1 AND kind='request' AND key=$2",&[&self.scope,&id])
            .map_err(error)?.map(|r|r.get(0)).ok_or("denied".into())
    }
}
