//! Selected terminal ledger values and actual stopped-worker evidence. Normal
//! workflow observation does not load conversation or execution history.
use crate::*;
use rusqlite::OptionalExtension;

pub(super) fn turn(conn: &Connection, id: &str) -> Result<Option<Value>> {
    let raw = conn.query_row(
        "SELECT json_object('id',t.id,'session_id',t.session_id,'project_id',t.project_id,'client_message_id',t.client_message_id,
            'input_digest',t.input_digest,'status',t.status,'consumed',json(CASE WHEN t.consumed THEN 'true' ELSE 'false' END),
            'cancel_requested',json(CASE WHEN t.cancel_requested THEN 'true' ELSE 'false' END),'started',t.started,'finished',t.finished,'revision',t.revision,
            'session_has_workspace',json(CASE WHEN EXISTS (
                SELECT 1 FROM turns previous WHERE previous.session_id=t.session_id AND (previous.code_view IS NOT NULL
                    OR EXISTS (SELECT 1 FROM governance_records w WHERE w.id='conversation-workspace:'||previous.id))
            ) THEN 'true' ELSE 'false' END),
            'never_worked',json(CASE WHEN t.status='cancelled' AND NOT t.consumed AND t.started IS NULL AND NOT EXISTS (
                SELECT 1 FROM executions r WHERE r.session_id=t.session_id AND r.kind='harness' AND NOT r.writer_revoked
            ) AND NOT EXISTS (
                SELECT 1 FROM conversation_events e WHERE e.turn_id=t.id AND e.deduplication_key LIKE '%:stop-proof'
            ) THEN 'true' ELSE 'false' END)) FROM turns t WHERE t.id=?1",
        [id], |r| r.get::<_,String>(0),
    ).optional().map_err(storage)?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let mut actual: Value = serde_json::from_str(&raw).map_err(storage)?;
    if actual["status"] == "failed" || actual["never_worked"] == true {
        actual["error"] = json!(failure_words(conn, id)?);
    }
    let source=load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type IN ('configured_execution_task','archived_configured_execution_task') AND definition_id=?1 ORDER BY rowid LIMIT 1)",&[&id])?.into_iter().next();
    let assistant = if actual["status"] == "completed" {
        history_archive::assistant(conn, id)?
    } else {
        String::new()
    };
    // Stopping a prepared worker is valid evidence even when startup never
    // attached a container. Keep it separate from observed image execution.
    let mut stops = conn.prepare_cached("SELECT json_object('execution_id',r.id,'session_id',r.session_id,'turn_id',e.turn_id,'operation_id',r.operation_id,'writer_revoked',json('true')) FROM conversation_events e JOIN executions r ON r.session_id=e.session_id AND r.kind='harness' AND r.writer_revoked=1 AND e.deduplication_key=r.id||':stop-proof' WHERE e.turn_id=?1 AND e.kind='status' AND CASE WHEN json_valid(e.content) THEN json_extract(e.content,'$.operation_id')=r.operation_id AND json_extract(e.content,'$.writer_revoked')=1 ELSE 0 END ORDER BY e.sequence").map_err(storage)?;
    let stop_proofs = stops
        .query_map([id], |r| r.get::<_, String>(0))
        .map_err(storage)?
        .map(|r| serde_json::from_str::<Value>(&r.map_err(storage)?).map_err(storage))
        .collect::<Result<Vec<_>>>()?;
    let mut q=conn.prepare_cached("SELECT json_object('execution_id',r.id,'session_id',r.session_id,'turn_id',e.turn_id,'operation_id',r.operation_id,'image_digest',r.image_digest,'writer_revoked',json('true'),'protocol_artifact',r.protocol_artifact,'scope','Observed outer harness execution for this exact Turn; does not attest arbitrary nested or remote programs.') FROM conversation_events e JOIN executions r ON r.session_id=e.session_id AND r.kind='harness' AND r.writer_revoked=1 AND r.container_id IS NOT NULL AND e.deduplication_key=r.id||':stop-proof' WHERE e.turn_id=?1 AND e.kind='status' AND CASE WHEN json_valid(e.content) THEN json_extract(e.content,'$.operation_id')=r.operation_id AND json_extract(e.content,'$.writer_revoked')=1 ELSE 0 END ORDER BY e.sequence").map_err(storage)?;
    let runtime = q
        .query_map([id], |r| r.get::<_, String>(0))
        .map_err(storage)?
        .map(|r| serde_json::from_str::<Value>(&r.map_err(storage)?).map_err(storage))
        .collect::<Result<Vec<_>>>()?;
    let failure = conn.query_row(
        "SELECT json_object('code',json_extract(content,'$.code'),'message',substr(json_extract(content,'$.message'),1,4096),'execution_failure',json_extract(content,'$.execution_failure'),'provider_limit',json_extract(content,'$.provider_limit')) FROM conversation_events WHERE turn_id=?1 AND kind='status' AND CASE WHEN json_valid(content) THEN json_type(content,'$.code')='text' ELSE 0 END ORDER BY sequence DESC LIMIT 1",
        [id], |r|r.get::<_,String>(0)).optional().map_err(storage)?
        .map(|s|serde_json::from_str::<Value>(&s).map_err(storage)).transpose()?;
    Ok(Some(
        json!({"turn":actual,"task_source":source,"assistant":assistant,"runtime":runtime,"stop_proofs":stop_proofs,"failure":failure}),
    ))
}

/// What the harness said when the turn failed, such as a provider's own words. Typed errors
/// and stop proofs are JSON and have their own readers.
fn failure_words(conn: &Connection, id: &str) -> Result<Option<String>> {
    conn.query_row(
        "SELECT substr(content,1,1024) FROM conversation_events WHERE turn_id=?1 AND kind='status' AND NOT json_valid(content) ORDER BY sequence DESC LIMIT 1",
        [id],
        |row| row.get(0),
    )
    .optional()
    .map_err(storage)
}

// Keep the bounded child tree on the outer side of the primary-key
// lookup. Reordering this join can scan every unrelated governance record
// for each budget refresh, including for a leaf with no children.
const TREE_WAITS: &str = "
WITH RECURSIVE children(id) AS (
    SELECT id FROM governance_records WHERE type='workflow_instance'
        AND json_extract(data,'$.parent_execution_id')=?2 AND json_extract(data,'$.root_instance_id')=?1
    UNION ALL
    SELECT c.id FROM children p JOIN governance_records i ON i.id=p.id
        JOIN json_each(i.data,'$.steps') e
        JOIN governance_records c ON c.type='workflow_instance'
            AND json_extract(c.data,'$.parent_execution_id')=json_extract(e.value,'$.id')
            AND json_extract(c.data,'$.root_instance_id')=?1
), executions(id) AS (
    SELECT ?2 UNION SELECT json_extract(e.value,'$.id')
    FROM children c CROSS JOIN governance_records i ON i.id=c.id JOIN json_each(i.data,'$.steps') e
), intervals(id,started,finished,kind) AS (
    SELECT w.id,CAST(json_extract(w.data,'$.started') AS INTEGER),CAST(json_extract(w.data,'$.finished') AS INTEGER),'workflow_wait'
        FROM governance_records w WHERE w.type='workflow_wait_interval' AND w.definition_id IN (SELECT id FROM executions)
    UNION ALL
    SELECT w.id,CAST(json_extract(w.data,'$.started') AS INTEGER),CAST(json_extract(w.data,'$.finished') AS INTEGER),'child_pause'
        FROM governance_records w WHERE w.type='workflow_pause_interval' AND w.definition_id IN (SELECT id FROM children)
    UNION ALL
    SELECT a.id,a.created_at,a.answered_at,'interaction' FROM interactions a
        JOIN governance_records t ON t.type IN ('configured_execution_task','archived_configured_execution_task') AND t.definition_id=a.turn_id
        WHERE json_extract(t.data,'$.source.execution_id') IN (SELECT id FROM executions) AND a.created_at IS NOT NULL
)
SELECT json_object('id',id,'started',started,'finished',finished,'kind',kind) FROM intervals
WHERE finished IS NULL OR finished>=?3 ORDER BY started,id";

/// Only the actual execution's child tree contributes to its waiting budget.
/// Values are timing facts, never expanded configuration or dialogue bodies.
pub(super) fn waits(conn: &Connection, root: &str, execution: &str, since: u64) -> Result<Value> {
    let _span = crate::performance::Span::new("workflow.budget.tree_waits");
    let mut q = conn.prepare_cached(TREE_WAITS).map_err(storage)?;
    let rows = q
        .query_map(rusqlite::params![root, execution, since], |r| {
            r.get::<_, String>(0)
        })
        .map_err(storage)?
        .map(|r| serde_json::from_str::<Value>(&r.map_err(storage)?).map_err(storage))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!(rows))
}

// The compact index deliberately excludes serialized task inputs, raw requests,
// snapshots and credentials. The full transcript is selected by exact execution.
pub(super) fn session_rounds(conn: &Connection, key: &str) -> Result<Value> {
    let (project, instance, node, session): (Id, Id, Id, Id) =
        serde_json::from_str(key).map_err(storage)?;
    let mut query=conn.prepare_cached(r#"
        WITH history AS MATERIALIZED (
          SELECT data, definition_id execution, max(rowid)
          FROM governance_records
          WHERE type='workflow_execution_history' AND immutable=1 AND owner_project=?1
            AND json_extract(data,'$.workflow_instance_id')=?2 AND json_extract(data,'$.node_id')=?3
            AND json_extract(data,'$.step_session_id')=?4
            AND json_extract(data,'$.session_round') IS NOT NULL
          GROUP BY definition_id
        )
        SELECT json_object(
            'id',execution,'round',json_extract(h.data,'$.session_round'),
            'input_digest',json_extract(h.data,'$.input_digest'),
            'contract_digest',json_extract(h.data,'$.contract_digest'),
            'plan_revision_id',json_extract(h.data,'$.plan_revision_id'),
            'agent',json_extract(h.data,'$.agent_revision_id'),
            'session_id',json_extract(h.data,'$.session_id'),
            'turn_id',json_extract(h.data,'$.turn_id'),
            'outputs',json_extract(h.data,'$.outputs'),
            'failure',json_extract(h.data,'$.failure'),
            'status',json_extract(h.data,'$.status'),
            'reason',substr(json_extract(h.data,'$.reason'),1,1024),
            'feedback',json((SELECT json_group_array(json_object('id',d.id,
                'operation',json_extract(d.data,'$.operation'),'reason',json_extract(d.data,'$.reason'))
                ORDER BY d.rowid, d.id)
                FROM governance_records d WHERE d.type='workflow_decision' AND d.definition_id=?2
                AND d.owner_project=?1 AND json_extract(d.data,'$.execution_id')=+h.execution
                AND json_extract(d.data,'$.operation') NOT IN ('dispatch','accept'))),
            'supplements',json((SELECT json_group_array(json_extract(task.data,'$.task.supplemental_input')
                ORDER BY t.rowid, task.rowid, task.id)
                FROM turns t JOIN governance_records task ON task.definition_id=t.id
                 AND task.type='configured_execution_task' AND task.owner_project=?1
                WHERE json_extract(task.data,'$.source.instance_id')=?2
                 AND json_extract(task.data,'$.source.execution_id')=+h.execution
                 AND json_extract(task.data,'$.source.step_session_id')=?4
                 AND json_type(task.data,'$.task.supplemental_input')='text')),
            'calls',json((SELECT json_group_array(json_object(
                'id',c.id,'tool',c.name,'status',json_extract(c.data,'$.status'),
                'retry_abandoned_by',json_extract(c.data,'$.retry_abandoned_by'),
            'execution_id',json_extract(c.data,'$.request.caller.execution_id'),
            'effect',json_extract(c.data,'$.remote_effect'),
                'receipt_digest',json_extract(c.data,'$.receipt_digest'),
                'error',json_extract(c.data,'$.error.code'),
                'message',substr(json_extract(c.data,'$.error.message'),1,1024))
                ORDER BY c.rowid, c.id)
                FROM governance_records c
                WHERE c.type='platform_call' AND c.owner_project=?1
                  AND coalesce(json_extract(c.data,'$.request.caller.execution_id'),c.definition_id)=+h.execution
                  AND json_extract(c.data,'$.request.instance_id')=?2))
        ) FROM history h ORDER BY json_extract(h.data,'$.session_round')
    "#).map_err(storage)?;
    let rows = query
        .query_map(rusqlite::params![project, instance, node, session], |row| {
            row.get::<_, String>(0)
        })
        .map_err(storage)?
        .map(|s| serde_json::from_str::<Value>(&s.map_err(storage)?).map_err(storage))
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Array(rows))
}

pub(super) fn round_messages(conn: &Connection, key: &str) -> Result<Value> {
    let (project, instance, execution, session): (Id, Id, Id, Id) =
        serde_json::from_str(key).map_err(storage)?;
    let mut q = conn
        .prepare_cached(
            r#"
        WITH RECURSIVE bindings(id,predecessor,agent) AS (
            SELECT id,predecessor,agent FROM sessions WHERE id=?4 AND project_id=?1
            UNION
            SELECT s.id,s.predecessor,s.agent FROM sessions s JOIN bindings b ON s.id=b.predecessor
              AND s.agent=b.agent AND s.project_id=?1
        )
        SELECT t.id,e.kind,e.sequence,e.content,e.mode,e.time,t.session_id,json_extract(g.data,'$.digest')
        FROM turns t JOIN governance_records g ON g.definition_id=t.id
          AND g.type IN ('configured_execution_task','archived_configured_execution_task')
          AND g.owner_project=?1 AND json_extract(g.data,'$.source.instance_id')=?2
          AND json_extract(g.data,'$.source.execution_id')=?3
        JOIN conversation_events e ON e.session_id=t.session_id AND e.turn_id=t.id
        WHERE t.session_id IN (SELECT id FROM bindings) AND t.project_id=?1 AND e.kind IN ('user','assistant')
        ORDER BY t.rowid,e.sequence LIMIT 16385
    "#,
        )
        .map_err(storage)?;
    let events = q
        .query_map(
            rusqlite::params![project, instance, execution, session],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, u64>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                ))
            },
        )
        .map_err(storage)?;
    let mut messages = Vec::new();
    let mut bytes = 0usize;
    for event in events {
        let (turn, kind, sequence, body, mode, time, binding, digest) = event.map_err(storage)?;
        let body = payload_store::unpack_text(conn, body)?;
        // Only the business task and its supplement are shared. Never replay
        // Agent configuration, system instructions or private experience.
        let content = if kind == "user" {
            let task: Value = serde_json::from_str(&body).map_err(storage)?;
            require(
                configuration_hash(&task) == digest
                    && task["source"]["execution_id"] == execution
                    && task["source"]["workflow_instance_id"] == instance,
                "原轮次输入来源与配置记录不符",
            )?;
            json!({"user_request":task["user_request"],"task_instructions":task["task_instructions"],
                "supplemental_input":task["supplemental_input"],"input_sources":task["input_sources"]})
        } else {
            Value::String(body)
        };
        bytes += content.to_string().len();
        require(
            messages.len() < 16384 && bytes <= 16 * 1024 * 1024,
            "原轮次消息超过分段上限",
        )?;
        messages.push(json!({"session_id":binding,"turn_id":turn,"kind":kind,"sequence":sequence,"time":time,"mode":mode,"content":content}));
    }
    Ok(Value::Array(messages))
}

// Include intents with no final receipt. A concurrent command must first prove
// what happened to the original operation before a second writer is admitted.
pub(super) fn operation_attempts(conn: &Connection, key: &str) -> Result<Value> {
    let (project, instance, session, digest): (Id, Id, Id, String) =
        serde_json::from_str(key).map_err(storage)?;
    let mut query=conn.prepare_cached(r#"
        SELECT json_object('call_id',a.definition_id,'status',json_extract(c.data,'$.status'),
            'effect',json_extract(c.data,'$.remote_effect'),'error',json_extract(c.data,'$.error'),
            'receipt_digest',json_extract(c.data,'$.receipt_digest'),
            'basis',json_extract(a.data,'$.operation_basis'),'at',a.created_at)
        FROM governance_records a LEFT JOIN governance_records c ON c.id=a.definition_id
          AND c.type='platform_call' AND c.owner_project=?1
        WHERE a.type='agent_platform_request' AND a.owner_project=?1
          AND json_extract(a.data,'$.request.instance_id')=?2
          AND json_extract(a.data,'$.step_session_id')=?3 AND json_extract(a.data,'$.operation_digest')=?4
        ORDER BY a.rowid DESC
    "#).map_err(storage)?;
    let rows = query
        .query_map(
            rusqlite::params![project, instance, session, digest],
            |row| row.get::<_, String>(0),
        )
        .map_err(storage)?
        .map(|s| serde_json::from_str::<Value>(&s.map_err(storage)?).map_err(storage))
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Array(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_waits_are_bounded_by_the_actual_execution_tree() {
        use rusqlite::StatementStatus;
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(r#"CREATE TABLE governance_records(id TEXT PRIMARY KEY, type TEXT, definition_id TEXT, data TEXT);
            CREATE INDEX idx_governance_type ON governance_records(type,definition_id);
            CREATE TABLE interactions(id TEXT, turn_id TEXT,created_at INTEGER,answered_at INTEGER);
            INSERT INTO governance_records VALUES
              ('a','workflow_instance','','{"root_instance_id":"r","parent_execution_id":"parent","steps":[{"id":"child"}]}'),
              ('b','workflow_instance','','{"root_instance_id":"r","parent_execution_id":"child","steps":[{"id":"leaf"}]}'),
              ('c','workflow_instance','','{"root_instance_id":"other","parent_execution_id":"parent","steps":[{"id":"foreign"}]}'),
              ('one','workflow_wait_interval','parent','{"started":1,"finished":5}'),
              ('two','workflow_pause_interval','b','{"started":2}'),
              ('three','workflow_wait_interval','child','{"started":3,"finished":6}'),
              ('archived','archived_configured_execution_task','t','{"source":{"execution_id":"leaf"}}'),
              ('excluded','workflow_wait_interval','foreign','{"started":1}'),
              ('old','workflow_wait_interval','parent','{"started":1,"finished":4}');
            INSERT INTO interactions VALUES('four','t',4,NULL);"#).unwrap();
        let expected = waits(&db, "r", "parent", 5).unwrap();
        assert_eq!(
            expected
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["one", "two", "three", "four"]
        );
        let legacy = TREE_WAITS
            .replace("children(id)", "children(id,depth)")
            .replace(
                "SELECT id FROM governance_records WHERE type='workflow_instance'",
                "SELECT id,1 FROM governance_records WHERE type='workflow_instance'",
            )
            .replace(
                "SELECT c.id FROM children p",
                "SELECT c.id,p.depth+1 FROM children p",
            )
            .replace("CROSS JOIN", "JOIN");
        let mut first = std::collections::BTreeMap::new();
        for (lo, hi) in [(1, 20_000), (20_001, 230_000)] {
            db.execute(
                "WITH RECURSIVE nums(x) AS (SELECT ?1 UNION ALL SELECT x+1 FROM nums WHERE x<?2)
                INSERT INTO governance_records SELECT x,'poll','','{}' FROM nums",
                [lo, hi],
            )
            .unwrap();
            for count in [21, 46] {
                db.execute("DELETE FROM governance_records WHERE id LIKE 'extra-%'", [])
                    .unwrap();
                db.execute("WITH RECURSIVE nums(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM nums WHERE x<?1)
                    INSERT INTO governance_records SELECT 'extra-'||x,'workflow_wait_interval','leaf',json_object('started',x) FROM nums",
                    [count-4]).unwrap();
                let read = |stmt: &mut rusqlite::Statement<'_>| {
                    stmt.query_map(("r", "parent", 5), |row| row.get::<_, String>(0))
                        .unwrap()
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .unwrap()
                };
                let mut old = db.prepare(&legacy).unwrap();
                let mut stmt = db.prepare(TREE_WAITS).unwrap();
                let rows = read(&mut stmt);
                assert_eq!(rows, read(&mut old));
                assert_eq!(rows.len(), count);
                let steps = stmt.get_status(StatementStatus::VmStep);
                let scans = stmt.get_status(StatementStatus::FullscanStep);
                let mut timings = Vec::new();
                for _ in 0..30 {
                    let start = std::time::Instant::now();
                    let sample = waits(&db, "r", "parent", 5).unwrap();
                    timings.push(start.elapsed().as_micros());
                    assert_eq!(sample.as_array().unwrap().len(), count);
                }
                timings.sort_unstable();
                eprintln!(
                    "unrelated={hi} intervals={count} legacy_scans={} scans={scans} vm={steps} p95_us={} samples={timings:?}",
                    old.get_status(StatementStatus::FullscanStep),
                    timings[28]
                );
                assert!(scans < 1_000);
                assert!(steps * 5 <= *first.entry(count).or_insert(steps) * 6);
            }
        }
    }

    fn stopped_observation(revoked: bool, operation: &str, session: &str) -> Value {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../../../../sql/project/schema.sql"))
            .unwrap();
        // This reader fixture supplies only the selected turn/worker/event rows.
        conn.execute_batch("PRAGMA foreign_keys=OFF; INSERT INTO turns(id,project_id,session_id,client_message_id,input,input_digest,status,consumed,finished,revision,cancel_requested) VALUES('turn','project','session','message','','digest','cancelled',0,10,1,1);
            INSERT INTO conversation_events(id,session_id,turn_id,sequence,deduplication_key,kind,content,time) VALUES('stop','session','turn',1,'worker:stop-proof','status','{\"operation_id\":\"operation\",\"writer_revoked\":true}',10);").unwrap();
        conn.execute("INSERT INTO executions(id,session_id,operation_id,image_digest,status,writer_revoked,kind) VALUES('worker',?1,?2,'image','released',?3,'harness')", rusqlite::params![session, operation, revoked]).unwrap();
        turn(&conn, "turn").unwrap().unwrap()
    }

    #[test]
    fn a_failed_turn_carries_the_words_of_its_failure() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../../../../sql/project/schema.sql"))
            .unwrap();
        conn.execute_batch("PRAGMA foreign_keys=OFF; INSERT INTO turns(id,project_id,session_id,client_message_id,input,input_digest,status,consumed,finished,revision,cancel_requested) VALUES('turn','project','session','message','','digest','failed',1,10,1,0);
            INSERT INTO conversation_events(id,session_id,turn_id,sequence,deduplication_key,kind,content,time) VALUES
            ('said','session','turn',2,'said','status','provider_error：connection reset',10),
            ('stop','session','turn',3,'worker:stop-proof','status','{\"operation_id\":\"operation\"}',11);").unwrap();
        let observed = turn(&conn, "turn").unwrap().unwrap();
        assert_eq!(
            observed["turn"]["error"],
            "provider_error：connection reset"
        );
        assert!(observed["failure"].is_null());
        conn.execute("UPDATE turns SET status='cancelled'", [])
            .unwrap();
        assert!(turn(&conn, "turn").unwrap().unwrap()["turn"]["error"].is_null());
    }

    #[test]
    fn stop_proof_before_container_attachment_is_not_an_image_execution() {
        let observed = stopped_observation(true, "operation", "session");
        assert_eq!(observed["stop_proofs"].as_array().map(Vec::len), Some(1));
        assert_eq!(observed["stop_proofs"][0]["turn_id"], "turn");
        assert_eq!(observed["stop_proofs"][0]["writer_revoked"], true);
        assert!(observed["runtime"].as_array().unwrap().is_empty());
        for (revoked, operation, session) in [
            (false, "operation", "session"),
            (true, "other", "session"),
            (true, "operation", "other"),
        ] {
            let changed = stopped_observation(revoked, operation, session);
            assert!(changed["stop_proofs"].as_array().unwrap().is_empty());
        }
    }

    #[test]
    fn a_turn_withdrawn_before_any_worker_took_it_says_why() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../../../../sql/project/schema.sql"))
            .unwrap();
        conn.execute_batch("PRAGMA foreign_keys=OFF; INSERT INTO turns(id,project_id,session_id,client_message_id,input,input_digest,status,consumed,finished,revision,cancel_requested) VALUES('turn','project','session','message','','digest','cancelled',0,10,1,0);
            INSERT INTO conversation_events(id,session_id,turn_id,sequence,deduplication_key,kind,content,time) VALUES('said','session','turn',2,'said','status','委托已失效',10);").unwrap();
        let read = || turn(&conn, "turn").unwrap().unwrap()["turn"].clone();
        assert_eq!(read()["never_worked"], true);
        assert_eq!(read()["error"], "委托已失效");
        // A worker of this session that may still write could have taken the turn.
        conn.execute("INSERT INTO executions(id,session_id,operation_id,image_digest,status,writer_revoked,kind) VALUES('worker','session','operation','image','running',0,'harness')", []).unwrap();
        assert_eq!(read()["never_worked"], false);
        conn.execute("UPDATE executions SET writer_revoked=1", [])
            .unwrap();
        assert_eq!(read()["never_worked"], true);
        conn.execute("UPDATE turns SET started=5", []).unwrap();
        assert_eq!(read()["never_worked"], false);
    }

    #[test]
    fn session_rounds_orders_calls_and_feedback_deterministically_by_rowid() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../../../../sql/project/schema.sql"))
            .unwrap();
        conn.execute_batch(
            r#"INSERT INTO governance_records(id,type,definition_id,scope,name,revision,version,created_at,immutable,refs,content_hash,data) VALUES
             ('h1','workflow_execution_history','ex1','"project:p1"','h1',1,1,1,1,'{}','h','{"workflow_instance_id":"wf1","node_id":"n1","step_session_id":"ss1","session_round":1,"status":"failed"}'),
             ('call-z','platform_call','ex1','"project:p1"','workflow.outputs.read',1,1,2,0,'{}','h','{"status":"succeeded","request":{"instance_id":"wf1","caller":{"execution_id":"ex1"}}}'),
             ('call-a','platform_call','ex1','"project:p1"','workflow.outputs.read',1,1,3,0,'{}','h','{"status":"succeeded","request":{"instance_id":"wf1","caller":{"execution_id":"ex1"}}}'),
             ('call-m','platform_call','ex1','"project:p1"','workflow.outputs.read',1,1,4,0,'{}','h','{"status":"succeeded","request":{"instance_id":"wf1","caller":{"execution_id":"ex1"}}}');"#,
        )
        .unwrap();
        let key = json!(["p1", "wf1", "n1", "ss1"]).to_string();
        let rounds = session_rounds(&conn, &key).unwrap();
        let ids: Vec<_> = rounds[0]["calls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["call-z", "call-a", "call-m"]);
    }
}
