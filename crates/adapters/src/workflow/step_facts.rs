//! What the display step rows of each unfinished workflow say, read once per record revision.
//!
//! Scheduling hints and the workspace summary ask about the steps of every unfinished
//! workflow on each read, while one step of one workflow changes at a time. A current header
//! vouches that the step rows describe the record with its `content_hash`, so the answer is
//! kept until that digest changes. Rows without a current header are read again every time.
use crate::*;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub(super) struct StepFacts {
    total: u64,
    /// A step runs and does not wait for its provider.
    running: bool,
    provider_waiting: bool,
    reconciling: bool,
    failed: bool,
    awaiting: bool,
    waiting_input: bool,
    waiting_confirmation: bool,
    started: bool,
    /// A step that is not running has a deadline.
    timed: bool,
}

const FACTS: &str = "SELECT count(*),
   total(status='running' AND NOT waits)>0, total(status='running' AND waits)>0,
   total(status='needs_reconciliation')>0, total(status='failed')>0,
   total(status='awaiting_acceptance')>0, total(status='waiting_input')>0,
   total(status='waiting_confirmation')>0, total(json_extract(data,'$.started') IS NOT NULL)>0,
   total(status IN ('queued','waiting_input','waiting_confirmation','awaiting_acceptance')
     AND json_extract(data,'$.time_budget.next_deadline_at') IS NOT NULL)>0
   FROM (SELECT data,json_extract(data,'$.status') AS status,
       coalesce(json_extract(data,'$.provider_wait.state'),'')='waiting' AS waits
     FROM workflow_display_steps WHERE instance_id=?1 LIMIT -1)";

pub(super) fn indexed(conn: &Connection) -> Result<bool> {
    conn.cached_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE type='table' AND name='owner_rollup')",[],|r|r.get(0)).map_err(storage)
}
fn indexed_facts(conn: &Connection, instance: &str) -> Result<Option<StepFacts>> {
    use rusqlite::OptionalExtension;
    conn.cached_row("SELECT sum(n),total((s='running' AND w=0)*n)>0,total((s='running' AND w=1)*n)>0,
        total((s='needs_reconciliation')*n)>0,total((s='failed')*n)>0,total((s='awaiting_acceptance')*n)>0,
        total((s='waiting_input')*n)>0,total((s='waiting_confirmation')*n)>0,started,timed
        FROM (SELECT g.value->>1 s,g.value->>2 w,g.value->>3 n,r.counts->>'$.started' started,r.counts->>'$.timed' timed
          FROM owner_rollup r,json_each(r.counts,'$.groups') g WHERE r.instance=?)
        HAVING count(*)>0",[instance],|r|Ok(StepFacts{total:r.get(0)?,running:r.get(1)?,provider_waiting:r.get(2)?,reconciling:r.get(3)?,failed:r.get(4)?,awaiting:r.get(5)?,waiting_input:r.get(6)?,waiting_confirmation:r.get(7)?,started:r.get(8)?,timed:r.get(9)?})).optional().map_err(storage)
}
fn read_one(conn: &Connection, instance: &str) -> Result<StepFacts> {
    conn.prepare_cached(FACTS)
        .map_err(storage)?
        .query_row([instance], |row| {
            Ok(StepFacts {
                total: row.get(0)?,
                running: row.get(1)?,
                provider_waiting: row.get(2)?,
                reconciling: row.get(3)?,
                failed: row.get(4)?,
                awaiting: row.get(5)?,
                waiting_input: row.get(6)?,
                waiting_confirmation: row.get(7)?,
                started: row.get(8)?,
                timed: row.get(9)?,
            })
        })
        .map_err(storage)
}

/// The facts of one database, shared by its readers. The default keeps nothing useful for a
/// second caller and serves reads outside a pool.
#[derive(Default)]
pub(crate) struct StepFactsMemo(Mutex<HashMap<String, (String, StepFacts)>>);

impl StepFactsMemo {
    /// The facts of the workflows that `selection` names, as a JSON object by instance.
    /// `selection` returns each instance with the digest a current header vouches for, or
    /// NULL. Call inside the read transaction that uses the answer.
    fn select(
        &self,
        conn: &Connection,
        selection: &str,
        params: impl rusqlite::Params,
    ) -> Result<String> {
        let instances = conn
            .prepare_cached(selection)
            .map_err(storage)?
            .query_map(params, |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<(String, Option<String>)>>>()
            .map_err(storage)?;
        let mut facts = BTreeMap::new();
        let indexed = indexed(conn)?;
        for (instance, digest) in &instances {
            if indexed && let Some(read) = indexed_facts(conn, instance)? {
                facts.insert(instance.as_str(), read);
                continue;
            }
            let known = digest.as_ref().and_then(|digest| {
                self.entries()
                    .get(instance)
                    .and_then(|(kept, facts)| (kept == digest).then_some(*facts))
            });
            let read = match known {
                Some(facts) => facts,
                None => {
                    let read = read_one(conn, instance)?;
                    if let Some(digest) = digest {
                        self.entries()
                            .insert(instance.clone(), (digest.clone(), read));
                    }
                    read
                }
            };
            facts.insert(instance.as_str(), read);
        }
        self.forget_finished(&instances);
        serde_json::to_string(&facts).map_err(storage)
    }

    /// Workflows whose record is unfinished, for the scheduling hints.
    pub(super) fn unfinished_records(&self, conn: &Connection) -> Result<String> {
        self.select(
            conn,
            "SELECT c.id,(SELECT c.content_hash FROM workflow_display_headers h WHERE h.instance_id=c.id
               AND json_extract(h.record,'$.content_hash')=c.content_hash)
             FROM governance_records c WHERE c.type='workflow_instance'
               AND json_extract(c.data,'$.status') IN ('queued','running','failed','needs_reconciliation')",
            [],
        )
    }

    /// Workflows whose header is unfinished, for the display reads.
    pub(super) fn unfinished_headers(&self, conn: &Connection) -> Result<String> {
        self.select(
            conn,
            "SELECT h.instance_id,(SELECT c.content_hash FROM governance_records c WHERE c.id=h.instance_id
               AND json_extract(h.record,'$.content_hash')=c.content_hash)
             FROM workflow_display_headers h
             WHERE json_extract(h.record,'$.data.status') NOT IN ('completed','cancelled')",
            [],
        )
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<String, (String, StepFacts)>> {
        // An entry is inserted whole, so an interrupted caller leaves only complete ones.
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Finished workflows leave the selection; drop them once they outnumber it.
    fn forget_finished(&self, instances: &[(String, Option<String>)]) {
        let mut entries = self.entries();
        if entries.len() > instances.len() * 2 + 64 {
            let current: HashSet<_> = instances.iter().map(|(id, _)| id).collect();
            entries.retain(|id, _| current.contains(id));
        }
    }
}

#[cfg(test)]
#[path = "step_facts_tests.rs"]
mod tests;
