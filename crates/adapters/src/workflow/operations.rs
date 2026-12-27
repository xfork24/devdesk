//! Read-only project operations, keyed by accepted root rather than execution
//! attempts. All local facts (including the usage page) share one read snapshot.
use super::*;
use rusqlite::params;
use std::collections::BTreeSet;

// Use observes ordinary business work and carries only improvement_request.
// The evaluation marker is frozen by ImprovementLaunch::seal_evaluation.
macro_rules! evaluation {
    () => {
        "(i.refs->>'$.improvement_evaluation' IS NOT NULL)"
    };
}

#[path = "improvement_executions.rs"]
pub(crate) mod improvement;

const MAX_ROWS: usize = 256;
const STALLED_MS: u64 = 600_000;

fn rows(conn: &Connection, sql: &str, project: &str, root: &str) -> Result<Vec<Value>> {
    let mut query = conn.prepare_cached(sql).map_err(storage)?;
    query
        .query_map(params![project, root, MAX_ROWS + 1], |r| {
            r.get::<_, String>(0)
        })
        .map_err(storage)?
        .map(|r| serde_json::from_str(&r.map_err(storage)?).map_err(storage))
        .collect()
}

fn duration(intervals: &[Value], now: u64) -> u64 {
    let mut end = 0;
    let mut total = 0;
    for interval in intervals {
        let Some(start) = interval["started"].as_u64() else {
            continue;
        };
        let stop = interval["finished"].as_u64().unwrap_or(now).min(now);
        total += stop.saturating_sub(start.max(end));
        end = end.max(stop);
    }
    total
}

// Finished work comes from `UNION ALL` views without an indexed rowid, so every
// joined record names its type and is matched by id.
pub(crate) const ROOTS: &str = concat!(
    r#"
 SELECT json_object('root_instance_id',i.id,'owner_id',i.definition_id,'title',substr(i.name,1,180),
    'revision',i.revision,'created_at',i.created_at,'plan_revision_id',i.data->>'$.active_plan_revision_id',
    'control_version',i.data->>'$.control_version','workflow_ref',i.data->>'$.workflow_ref',
    'status',i.data->>'$.status','paused',json(coalesce(i.data->'$.paused','false')),
    'cancel_requested',json(coalesce(i.data->'$.cancel_requested','false')),
    'driver_id',d.id,'driver_epoch',d.data->>'$.epoch','mode',coalesce(d.data->>'$.mode','unknown'),'lease_until',d.data->>'$.expires_at',
    'accepted_at',c.created_at,'completion_id',c.id,'completion_decision',c.data->>'$.decision_id',
    'admission_id',a.id,'proposal_digest',a.data->>'$.proposal_digest',
    'initial_plan_revision_id',a.data->>'$.plan_revision_id','configuration_ref',a.data->>'$.configuration_ref','peer',
    CASE WHEN json_type(a.data,'$.request.rules.peer')='object' THEN json_object(
       'binding',a.data->>'$.request.rules.peer.binding',
       'delegation_id',a.data->>'$.request.rules.peer.delegation_id',
       'acceptance_id',a.data->>'$.request.rules.peer.acceptance_id',
       'message_id',a.data->>'$.request.rules.peer.message_id',
       'digest',a.data->>'$.request.rules.peer.digest',
       'kind',a.data->>'$.request.rules.peer.kind') END,
    'work_kind',CASE WHEN "#,
    evaluation!(),
    r#" THEN 'improvement' ELSE 'business' END,
    'improvement_request_id',i.refs->>'$.improvement_request')
 FROM governance_records i
 LEFT JOIN governance_records d ON d.type='workflow_driver' AND d.id=(
    SELECT id FROM governance_records WHERE type='workflow_driver' AND definition_id=i.id
      AND owner_project=?1 ORDER BY rowid DESC LIMIT 1)
 LEFT JOIN governance_records c ON c.type='workflow_completion' AND c.id=(
    SELECT id FROM governance_records WHERE type='workflow_completion' AND definition_id=i.id
      AND immutable=1 AND owner_project=?1 AND data->>'$.plan_revision_id'=i.data->>'$.active_plan_revision_id'
      ORDER BY rowid DESC LIMIT 1)
 LEFT JOIN governance_records a ON a.id='workflow-plan-admission:'||i.id AND a.owner_project=?1
    AND a.type='workflow_plan_admission' AND a.definition_id=i.id AND a.immutable=1
 WHERE i.type='workflow_instance' AND i.owner_project=?1 AND i.data->>'$.root_instance_id'=i.id
   AND i.data->>'$.parent_execution_id' IS NULL AND (?2 IS NULL OR i.id=?2)
 AND (?5 IS NULL OR "#,
    evaluation!(),
    r#"=?5)
 ORDER BY i.rowid DESC LIMIT ?3 OFFSET ?4"#
);

// Contributions can display the same delivery and scheduling facts as the
// worklist without receiving operator decisions, leases or delegation grants.
/// Only the two facts the execution list shows (driver mode and completion id), for a page of
/// roots in one statement. The full `ROOTS` projection also reads the admission record and the
/// event log per root, which made a ten-row list slower than the page's ten second budget.
const ROOT_LIST_INFO: &str = r#"
 SELECT i.id,
   (SELECT coalesce(d.data->>'$.mode','unknown') FROM governance_records d
     WHERE d.type='workflow_driver' AND d.definition_id=i.id AND d.owner_project=?1
     ORDER BY d.rowid DESC LIMIT 1),
   (SELECT c.id FROM governance_records c
     WHERE c.type='workflow_completion' AND c.definition_id=i.id AND c.immutable=1
       AND c.owner_project=?1 AND c.data->>'$.plan_revision_id'=i.data->>'$.active_plan_revision_id'
     ORDER BY c.rowid DESC LIMIT 1)
 FROM governance_records i
 WHERE i.id IN (SELECT value FROM json_each(?2)) AND i.type='workflow_instance'
   AND i.owner_project=?1 AND i.data->>'$.root_instance_id'=i.id
   AND i.data->>'$.parent_execution_id' IS NULL"#;

pub(super) fn execution_info(
    conn: &Connection,
    project: &str,
    records: &[ConfigurationRecord],
) -> Result<Value> {
    let mut info = json!({});
    if records.is_empty() {
        return Ok(info);
    }
    let ids = json!(records.iter().map(|r| r.id.as_str()).collect::<Vec<_>>()).to_string();
    let mut query = conn.prepare_cached(ROOT_LIST_INFO).map_err(storage)?;
    let rows = query
        .query_map(params![project, ids], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(storage)?;
    for row in rows {
        let (id, mode, completion) = row.map_err(storage)?;
        info[&id] = json!({"mode":mode,"completion_id":completion});
    }
    Ok(info)
}

/// Bound per root so that the target reaches the index on both sides of the view.
pub(crate) const LAST_EVENT: &str = "SELECT max(time) FROM events WHERE target=?1";

/// A request can only be answered while its workflow is open, its plan is the
/// active one and the execution it signs is still current. Records written
/// before supersession withdrew them keep saying `pending`, including inside
/// immutable archives, so the page reports what they mean now.
const DECISIONS: &str = r#"
 SELECT json_object('id',id,'revision',revision,'instance_id',definition_id,'created_at',created_at,
   'status',state,'operation',data->>'$.request.operation',
   'plan_revision_id',data->>'$.plan_revision_id','reason',substr(name,1,256),
   'requester',data->>'$.operator.subject_id','reviewers',data->'$.request.reviewers',
   'decision_by',data->>'$.request.decision_by','minimum_approvals',data->>'$.request.minimum_approvals',
   'decision_deadline',data->>'$.request.decision_deadline','escalation',data->>'$.request.escalation',
   'votes',data->'$.votes','delegations',data->'$.delegations',
   'decision_ref',data->>'$.decision_ref')
 FROM (
   SELECT d.rowid AS position,d.id,d.revision,d.definition_id,d.created_at,d.name,d.data,
     CASE WHEN d.data->>'$.status'='pending' AND (
         i.data->>'$.status' IN ('completed','cancelled')
         OR coalesce(i.data->>'$.cancel_requested',0)
         OR d.data->>'$.plan_revision_id' IS NOT i.data->>'$.active_plan_revision_id'
         OR (d.data->>'$.request.arguments.execution_id' IS NOT NULL AND NOT EXISTS(
           SELECT 1 FROM workflow_display_steps s WHERE s.instance_id=i.id
             AND s.execution_id=d.data->>'$.request.arguments.execution_id'))
       ) THEN 'withdrawn' ELSE d.data->>'$.status' END AS state
   FROM governance_records d JOIN governance_records i ON i.id=d.definition_id
   WHERE i.type='workflow_instance' AND i.owner_project=?1 AND i.data->>'$.root_instance_id'=?2
     AND d.type='workflow_pending_decision' AND d.owner_project=?1)
 ORDER BY state='pending' DESC,position DESC LIMIT ?3"#;

// task_state checks the bounded workbench page. A later queued step must
// never displace the active step and turn a normal wait into a stall alert.
const STEPS: &str = r#"
 SELECT json_object('instance_id',s.instance_id,'id',s.execution_id,'revision',s.step_revision,
    'plan_revision_id',s.data->>'$.plan_revision_id','step',s.data->>'$.step','round',s.data->>'$.round',
    'status',s.data->>'$.status','agent',s.data->>'$.agent_revision_id','session_id',s.data->>'$.session_id',
    'turn_id',s.data->>'$.turn_id','started',s.data->>'$.started','finished',s.data->>'$.finished',
    'deadline',s.data->>'$.time_budget.next_deadline_at','failure_code',s.data->>'$.failure_code',
    'reason',substr(s.data->>'$.reason',1,256),'input_digest',s.data->>'$.input_digest','outputs',s.data->'$.outputs')
 FROM governance_records i JOIN workflow_display_steps s ON s.instance_id=i.id
 WHERE i.type='workflow_instance' AND i.owner_project=?1 AND i.data->>'$.root_instance_id'=?2
 ORDER BY CASE
   WHEN s.data->>'$.status'='needs_reconciliation' THEN 0
   WHEN s.data->>'$.status' IN ('running','waiting_confirmation','waiting_input','awaiting_acceptance') THEN 1
   WHEN s.data->>'$.status' IN ('completed','skipped','cancelled') THEN 3
   ELSE 2 END, s.rowid DESC LIMIT ?3"#;

const CONTROLLERS: &str = r#"
 SELECT json_object('id',id,'epoch',data->>'$.epoch','role',data->>'$.role_ref',
    'policy_digest',data->>'$.policy_digest','session_id',data->>'$.session_id','state',data->>'$.run_state','status',data->>'$.status')
 FROM governance_records WHERE type='workflow_controller' AND owner_project=?1
   AND data->>'$.root_instance_id'=?2 ORDER BY rowid DESC LIMIT ?3"#;

const CHANGES: &str = r#"
 SELECT json_object('id',id,'status',data->>'$.status','reason',substr(name,1,256),
    'plan_revision_id',data->>'$.new_plan_revision_id','affected',data->'$.preview.affected',
    'actor',data->>'$.actor.session_id','at',created_at)
 FROM governance_records WHERE type='workflow_change' AND owner_project=?1
   AND data->>'$.root_instance_id'=?2 ORDER BY rowid DESC LIMIT ?3"#;

const ACTIONS: &str = r#"
 SELECT json_object('id',id,'operation',data->>'$.operation','actor',data->>'$.actor.kind',
   'session_id',data->>'$.actor.session_id','execution_id',data->>'$.execution_id',
   'plan_revision_id',data->>'$.plan_revision_id','at',created_at)
 FROM governance_records WHERE type='workflow_decision' AND owner_project=?1
   AND data->>'$.root_instance_id'=?2 AND immutable=1 ORDER BY rowid DESC LIMIT ?3"#;

const WAITS: &str = r#"
 WITH instances AS (
   SELECT id FROM governance_records WHERE type='workflow_instance' AND owner_project=?1 AND data->>'$.root_instance_id'=?2
 ), executions AS (
   SELECT execution_id FROM workflow_display_steps WHERE instance_id IN instances
   UNION SELECT definition_id FROM governance_records WHERE type='workflow_execution_history'
       AND owner_project=?1 AND data->>'$.workflow_instance_id' IN instances
 )
 SELECT json_object('id',id,'started',data->>'$.started','finished',data->>'$.finished','reason',data->>'$.reason',
   'execution_id',CASE WHEN type='workflow_wait_interval' THEN definition_id END,
   'turn_id',CASE WHEN type='workflow_wait_interval' THEN data->>'$.turn_id' END)
 FROM governance_records WHERE owner_project=?1 AND
 ((type='workflow_wait_interval' AND definition_id IN executions)
   OR (type='workflow_pause_interval' AND definition_id IN instances))
 ORDER BY data->>'$.started',id LIMIT ?3"#;

// A pause belongs to the workflow. Only attach a step wait to its own
// turn. Older acceptance intervals lack a turn id, but begin at the
// recorded turn finish on that execution. Never charge a parallel agent.
fn attribute_waits(task: &mut Value, now: u64) {
    let waits = task["waits"].as_array().unwrap();
    let mut by_turn = std::collections::BTreeMap::<String, Vec<Value>>::new();
    for wait in waits {
        let Some(execution) = wait["execution_id"].as_str() else {
            continue;
        };
        let turn = wait["turn_id"].as_str().or_else(|| {
            if wait["reason"] != "awaiting_acceptance" {
                return None;
            }
            task["steps"]
                .as_array()?
                .iter()
                .find(|step| step["id"] == execution)?["turn_id"]
                .as_str()
        });
        if let Some(id) = turn {
            by_turn.entry(id.to_owned()).or_default().push(wait.clone());
        }
    }
    for turn in task["usage"]["turns"].as_array_mut().unwrap() {
        let Some(execution) = turn["step_execution_id"].as_str() else {
            continue;
        };
        let mut intervals = by_turn
            .remove(turn["turn_id"].as_str().unwrap())
            .unwrap_or_default();
        intervals.retain(|wait| {
            wait["execution_id"] == execution
                && (wait["turn_id"].is_string()
                    || (turn["finished"].is_u64() && wait["started"] == turn["finished"]))
        });
        turn["workflow_wait_ms"] = json!(duration(&intervals, now));
        turn["workflow_waits"] = json!(intervals);
    }
}

fn task_state(row: &mut Value, now: u64) {
    let active = !matches!(
        row["status"].as_str(),
        Some("completed" | "cancelled" | "failed")
    );
    let mut last = row["created_at"]
        .as_u64()
        .unwrap_or(0)
        .max(row["last_event_at"].as_u64().unwrap_or(0));
    let mut waiting = false;
    let mut queued = 0;
    let mut alerts = BTreeSet::new();
    let mut deadline = None;
    for step in row["steps"].as_array().into_iter().flatten() {
        last = last
            .max(step["started"].as_u64().unwrap_or(0))
            .max(step["finished"].as_u64().unwrap_or(0));
        match step["status"].as_str() {
            Some("needs_reconciliation") => {
                alerts.insert("effect_unknown");
            }
            Some("waiting_input" | "waiting_confirmation" | "awaiting_acceptance" | "running") => {
                waiting = true
            }
            Some("queued") => queued += 1,
            _ => continue,
        }
        if let Some(at) = step["deadline"].as_u64() {
            deadline = Some(at.min(deadline.unwrap_or(at)));
            if active && at <= now {
                alerts.insert("deadline_elapsed");
            }
        }
    }
    if row["status"] == "needs_reconciliation" {
        alerts.insert("effect_unknown");
    }
    let pending = row["decisions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["status"] == "pending")
        .count();
    if active
        && row["paused"] != true
        && row["cancel_requested"] != true
        && pending == 0
        && !waiting
        && !alerts.contains("effect_unknown")
    {
        if queued > 0 && now.saturating_sub(last) >= STALLED_MS {
            alerts.insert("queue_stalled");
        }
        if row["lease_until"].as_u64().is_some_and(|t| t <= now) {
            alerts.insert("lease_expired");
        }
    }
    if row["usage"]["scope_totals"]["unknown_cost_turns"]
        .as_u64()
        .is_some_and(|n| n > 0)
    {
        alerts.insert("cost_incomplete");
    }
    row["pending"] = json!(pending);
    row["queued"] = json!(queued);
    row["last_progress_at"] = json!(last);
    row["deadline"] = json!(deadline);
    row["alerts"] = json!(alerts);
    row["delivery_ms"] = json!(
        (row["status"] == "completed")
            .then(|| row["accepted_at"]
                .as_u64()?
                .checked_sub(row["created_at"].as_u64()?))
            .flatten()
    );
}

pub(super) const EVALUATION: &str = evaluation!();

pub(super) fn work_filter(p: &Value) -> Result<Option<bool>> {
    Ok(match &p["work_kind"] {
        Value::Null => None,
        v if v == "business" => Some(false),
        v if v == "improvement" => Some(true),
        _ => return Err(err("invalid_params", "未知工作类别")),
    })
}

pub(super) fn page(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    project: Option<&str>,
    p: &Value,
) -> Result<Value> {
    let project = project
        .filter(|id| p["project_id"] == *id && p["scope"].is_null())
        .ok_or_else(|| err("project_required", "工作台需要当前项目"))?;
    let precise = p["root_instance_id"].as_str();
    require(
        p["root_instance_id"].is_null() || precise.is_some_and(|id| !id.is_empty()),
        "无效的根工作",
    )?;
    let filter = work_filter(p)?.filter(|_| precise.is_none());
    let (offset, limit) = page_size(p)?;
    let cursor: u64 = conn
        .query_row("SELECT coalesce(max(id),0) FROM events", [], |r| r.get(0))
        .map_err(storage)?;
    if !p["snapshot"].is_null() && p["snapshot"] != cursor {
        return Err(err("revision_conflict", "工作台已更新，请从首项重新读取"));
    }
    let now = runtime_queries::utc_clock().wall_ms;
    let mut tasks = conn
        .prepare_cached(ROOTS)
        .map_err(storage)?
        .query_map(params![project, precise, limit + 1, offset, filter], |r| {
            r.get::<_, String>(0)
        })
        .map_err(storage)?
        .map(|v| serde_json::from_str(&v.map_err(storage)?).map_err(storage))
        .collect::<Result<Vec<Value>>>()?;
    let more = tasks.len() > limit as usize;
    tasks.truncate(limit as usize);
    for item in &mut tasks {
        let root = item["root_instance_id"].as_str().unwrap().to_owned();
        let last_event: Option<u64> = conn
            .prepare_cached(LAST_EVENT)
            .map_err(storage)?
            .query_row([&root], |row| row.get(0))
            .map_err(storage)?;
        item["last_event_at"] = json!(last_event);
        let mut truncated = vec![];
        for (name, sql) in [
            ("decisions", DECISIONS),
            ("steps", STEPS),
            ("controllers", CONTROLLERS),
            ("changes", CHANGES),
            ("actions", ACTIONS),
            ("waits", WAITS),
        ] {
            if precise.is_none() && matches!(name, "changes" | "actions" | "waits") {
                continue;
            }
            let mut facts = rows(conn, sql, project, &root)?;
            let cap = if precise.is_some() { MAX_ROWS } else { 12 };
            if facts.len() > cap {
                facts.truncate(cap);
                truncated.push(name);
            }
            item[name] = json!(facts);
        }
        if precise.is_some() {
            item["usage"] = conversation_queries::model_usage::page(
                conn,
                catalog,
                "query.sessions",
                &json!({"project_id":project,"root_instance_id":root,"cursor":p["cursor"]}),
                50,
            )?;
            if !truncated.contains(&"waits") {
                item["wait_ms"] = json!(duration(item["waits"].as_array().unwrap(), now));
                attribute_waits(item, now);
            }
        }
        item["truncated"] = json!(truncated);
        task_state(item, now);
    }
    Ok(
        json!({"project_id":project,"snapshot":cursor,"tasks":tasks,"observed_at":now,
        "next_offset":more.then_some(offset+limit)}),
    )
}

fn page_size(p: &Value) -> Result<(u64, u64)> {
    let (offset, limit) = super::page(p)?;
    require(
        offset == 0 || p["snapshot"].is_u64(),
        "工作台分页需要原快照",
    )?;
    require(
        p["cursor"].is_null() || p["root_instance_id"].is_string(),
        "计量续页需要根工作",
    )?;
    Ok((offset, limit.min(25)))
}

#[test]
fn compact_workbench_keeps_live_steps_ahead_of_queued_descendants() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(r#"
        CREATE TABLE governance_records(id TEXT, type TEXT, owner_project TEXT, data TEXT);
        CREATE TABLE workflow_display_steps(instance_id TEXT, execution_id TEXT, step_revision INTEGER, data TEXT);
        INSERT INTO governance_records VALUES ('i','workflow_instance','p','{"root_instance_id":"i"}');
        INSERT INTO workflow_display_steps VALUES ('i','active',1,'{"step":"design","status":"waiting_input"}');
        WITH RECURSIVE seq(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM seq WHERE x<300)
        INSERT INTO workflow_display_steps SELECT 'i',x,1,'{"status":"queued"}' FROM seq;
    "#).unwrap();
    for state in [
        "running",
        "waiting_input",
        "waiting_confirmation",
        "awaiting_acceptance",
        "needs_reconciliation",
        "queued",
    ] {
        db.execute("UPDATE workflow_display_steps SET data=json_set(data,'$.status',?1) WHERE execution_id='active'",[state]).unwrap();
        let mut steps = rows(&db, STEPS, "p", "i").unwrap();
        steps.truncate(12);
        let mut row = json!({"steps":steps,"lease_until":1,"status":"running","created_at":1});
        task_state(&mut row, STALLED_MS + 2);
        if state == "queued" {
            assert_eq!(row["alerts"], json!(["lease_expired", "queue_stalled"]));
        } else {
            assert_eq!(row["steps"][0]["id"], "active");
            assert_eq!(
                row["alerts"],
                if state == "needs_reconciliation" {
                    json!(["effect_unknown"])
                } else {
                    json!([])
                }
            );
        }
    }
}

#[test]
fn turn_waits_preserve_attribution_across_parallel_and_older_runs() {
    let mut task = json!({
        "steps":[{"id":"step","turn_id":"last"}],
        "waits":[
            {"started":10,"finished":30,"turn_id":"prior","execution_id":"step"},
            {"started":20,"finished":40,"turn_id":"prior","execution_id":"step"},
            {"started":25,"finished":75,"reason":"pause"},
            {"started":50,"finished":70,"reason":"awaiting_acceptance","execution_id":"step"},
            {"started":75,"finished":80,"reason":"awaiting_acceptance","execution_id":"step"},
            {"started":85,"finished":null,"turn_id":"parallel","execution_id":"other"}
        ],
        "usage":{"turns":[
            {"step_execution_id":"step","turn_id":"prior","finished":10},
            {"step_execution_id":"step","turn_id":"last","finished":50},
            {"step_execution_id":"other","turn_id":"parallel","finished":50},
            {"turn_id":"controller"}
        ]}
    });
    attribute_waits(&mut task, 90);
    let turns = &task["usage"]["turns"];
    assert_eq!(turns[0]["workflow_wait_ms"], 30);
    assert_eq!(turns[1]["workflow_wait_ms"], 20);
    assert_eq!(turns[2]["workflow_wait_ms"], 5);
    assert!(turns[3]["workflow_wait_ms"].is_null());
}
