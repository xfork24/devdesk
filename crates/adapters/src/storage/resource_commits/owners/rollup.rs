//! One shared reduction for the creation transaction and owner-local changes.
//! Only structural edits expand an instance. Subsequent edits use indexed
//! minima and the stage/status counters maintained by the local transaction.
use super::*;
const REDUCE: &str = "
 SELECT json_object('groups',json_group_array(json_array(stage,status,waiting,n)) FILTER (WHERE n IS NOT NULL),
   'started',started,'timed',deadline IS NOT NULL,'outputs',outputs,'deadline',deadline,'wake',wake,
   'facts',json_object('total',coalesce(sum(n),0),
      'running',total((status='running' AND waiting=0)*n)>0,
      'provider_waiting',total((status='running' AND waiting=1)*n)>0,
      'reconciling',total((status='needs_reconciliation')*n)>0,
      'failed',total((status='failed')*n)>0,
      'awaiting_call',awaiting_call,'awaiting',total((status='awaiting_acceptance')*n)>0,
      'waiting_input',total((status='waiting_input')*n)>0,
      'waiting_confirmation',total((status='waiting_confirmation')*n)>0,
      'started',started,'timed',deadline IS NOT NULL))
 FROM flags LEFT JOIN buckets ON true";

pub(super) fn local(db: &Connection) -> Result<String> {
    let _span = performance::Span::new("owner.schedule_delta");
    let sql=format!("WITH buckets AS (SELECT * FROM step_counts WHERE n>0),
     flags AS (SELECT EXISTS(SELECT 1 FROM steps WHERE body->>'$.started' IS NOT NULL) started,
     EXISTS(SELECT 1 FROM steps WHERE status='awaiting_acceptance' AND body->>'$.tool_call_id' IS NOT NULL) awaiting_call,
     (SELECT min(json_extract(body,'$.time_budget.next_deadline_at')) FROM steps WHERE status IN ('queued','waiting_input','waiting_confirmation','awaiting_acceptance') AND json_extract(body,'$.time_budget.next_deadline_at') IS NOT NULL) deadline,
     (SELECT min(json_extract(body,'$.provider_wait.wake_at')) FROM steps WHERE status='running' AND body->>'$.provider_wait.state'='waiting') wake,
     EXISTS(SELECT 1 FROM steps WHERE status='completed' AND body->>'$.outputs.result' IS NOT NULL) outputs)
     {REDUCE}");
    db.cached_row(&sql, [], |r| r.get(0)).map_err(storage)
}

pub(crate) fn seed(c: &Connection, id: &str) -> Result<()> {
    let _span = performance::Span::new("owner.schedule_seed");
    let sql=format!("WITH source AS MATERIALIZED (
      SELECT data,revision,coalesce(data->'$.plan.document.steps',(SELECT data->'$.steps' FROM source_definitions WHERE type='workflow' AND reference=coalesce(i.data->>'$.plan.workflow_ref',i.data->>'$.workflow_ref'))) graph
      FROM main.governance_records i WHERE id=?1 AND type='workflow_instance'),
     stages AS (SELECT value->>'$.key' k,coalesce(value->>'$.stage','') stage FROM source,json_each(graph) GROUP BY k),
     items AS MATERIALIZED (SELECT s.value body,s.value->>'$.status' status FROM source,json_each(data,'$.steps') s),
     buckets AS (SELECT coalesce(stage,'') stage,coalesce(status,'') status,coalesce(body->>'$.provider_wait.state'='waiting',0) waiting,count(*) n FROM items LEFT JOIN stages ON k=body->>'$.step' GROUP BY 1,2,3),
     flags AS (SELECT total(body->>'$.started' IS NOT NULL)>0 started,
      total(status='awaiting_acceptance' AND body->>'$.tool_call_id' IS NOT NULL)>0 awaiting_call,
      min(CASE WHEN status IN ('queued','waiting_input','waiting_confirmation','awaiting_acceptance') THEN body->>'$.time_budget.next_deadline_at' END) deadline,
      min(CASE WHEN status='running' AND body->>'$.provider_wait.state'='waiting' THEN body->>'$.provider_wait.wake_at' END) wake,
      total(status='completed' AND body->>'$.outputs.result' IS NOT NULL)>0 outputs FROM items)
     INSERT OR REPLACE INTO owner_rollup SELECT ?1,revision,({REDUCE}) FROM source");
    c.prepare_cached(&sql)
        .map_err(storage)?
        .execute([id])
        .map_err(storage)?;
    Ok(())
}
