//! Indexed Session pages and exact Turn/event reads. Runtime source expansion
//! uses only the immutable configuration catalog after the read snapshot ends.
use crate::{connection_pool::ConnectionPool, *};
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeMap;

#[path = "model_usage.rs"]
pub(crate) mod model_usage;

fn controller_actions(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    controller: &Value,
    session: &Value,
    after: u64,
    limit: u64,
    turn_id: Option<&str>,
) -> Result<Value> {
    let mut stmt = conn.prepare_cached(r#"
        WITH activity AS (
            SELECT CASE kind.action WHEN 'dispatch' THEN d.rowid ELSE observed.rowid END AS cursor,
                   CASE kind.action WHEN 'dispatch' THEN d.id ELSE observed.id END AS id,
                   CASE kind.action WHEN 'dispatch' THEN d.created_at
                     ELSE coalesce(json_extract(call.data,'$.finished'),observed.created_at) END AS time,
                   w.data AS decision,
                   coalesce(json_extract(grant.data,'$.actor.turn_id'),json_extract(w.data,'$.actor.turn_id')) AS turn_id,
                   kind.action, coalesce(json_extract(call.data,'$.status'),
                     CASE observed.type WHEN 'workflow_output' THEN 'succeeded' END) AS outcome
            FROM governance_records d
            JOIN governance_records w ON w.id=json_extract(d.data,'$.decision_id')
            LEFT JOIN governance_records grant ON grant.id=json_extract(w.data,'$.actor.authorization_id')
              AND grant.type='workflow_segment' AND json_extract(w.data,'$.actor.kind')='segment'
            LEFT JOIN governance_records call ON call.id=d.definition_id AND call.type='platform_call'
              AND json_extract(call.data,'$.finished') IS NOT NULL
            LEFT JOIN governance_records observed ON observed.id=coalesce(
              json_extract(call.data,'$.observation_id'),
              (SELECT result.id FROM governance_records result
                WHERE result.type='workflow_output' AND result.immutable=1
                  AND result.definition_id=d.definition_id
                  AND json_extract(result.data,'$.provenance.kind')='workflow'
                ORDER BY result.rowid LIMIT 1))
              AND observed.type IN ('platform_effect_observation','workflow_output') AND observed.immutable=1
            CROSS JOIN (SELECT 'dispatch' AS action UNION ALL SELECT 'platform_reply') kind
            WHERE d.type='workflow_dispatch' AND d.immutable=1
              AND ((kind.action='dispatch' AND d.rowid>?4) OR
                   (kind.action='platform_reply' AND observed.rowid>?4))
              AND w.type='workflow_decision' AND w.immutable=1 AND json_extract(w.data,'$.operation')='dispatch'
              AND json_extract(w.data,'$.execution_id')=d.definition_id
              AND json_extract(w.data,'$.root_instance_id')=?1
              AND coalesce(json_extract(grant.data,'$.actor.kind'),json_extract(w.data,'$.actor.kind'))='controller'
              AND coalesce(json_extract(grant.data,'$.actor.controller_id'),json_extract(w.data,'$.actor.controller_id'))=?2
              AND coalesce(json_extract(grant.data,'$.actor.session_id'),json_extract(w.data,'$.actor.session_id'))=?3
            UNION ALL
            SELECT w.rowid, w.id, w.created_at, w.data, json_extract(w.data,'$.actor.turn_id'), 'input',NULL
            FROM governance_records w WHERE w.type='workflow_decision' AND w.immutable=1 AND w.rowid>?4
              AND json_extract(w.data,'$.root_instance_id')=?1 AND json_extract(w.data,'$.operation')='input'
              AND json_extract(w.data,'$.actor.kind')='controller'
              AND json_extract(w.data,'$.actor.controller_id')=?2 AND json_extract(w.data,'$.actor.session_id')=?3
        ), candidates AS (
            SELECT * FROM activity WHERE (?6 IS NULL OR turn_id=?6) ORDER BY cursor LIMIT ?5
        )
        SELECT json_object('cursor',c.cursor,'id',c.id,'time',c.time,'turn_id',c.turn_id,'action',c.action,
             'instance_id',json_extract(c.decision,'$.instance_id'),
             'execution_id',json_extract(c.decision,'$.execution_id'),'outcome',c.outcome,
             'execution',json(coalesce(s.data,(SELECT h.data FROM governance_records h
                 WHERE h.type='workflow_execution_history' AND h.definition_id=json_extract(c.decision,'$.execution_id')
                   AND json_extract(h.data,'$.workflow_instance_id')=json_extract(c.decision,'$.instance_id')
                 ORDER BY h.rowid DESC LIMIT 1))),
             'agent',(SELECT json_extract(i.data,'$.command.payload.agent') FROM governance_records i
                 WHERE i.type='workflow_intent' AND i.definition_id=json_extract(c.decision,'$.execution_id')
                   AND json_extract(i.data,'$.method')='session.open'
                 ORDER BY i.rowid LIMIT 1))
        FROM candidates c LEFT JOIN workflow_display_steps s
          ON s.instance_id=json_extract(c.decision,'$.instance_id')
          AND s.execution_id=json_extract(c.decision,'$.execution_id')
        ORDER BY c.cursor"#).map_err(storage)?;
    let rows = stmt
        .query_map(
            params![
                controller["data"]["root_instance_id"].as_str(),
                controller["id"].as_str(),
                session["id"].as_str(),
                after,
                limit,
                turn_id
            ],
            |r| r.get::<_, String>(0),
        )
        .map_err(storage)?;
    let project = session["project_id"].as_str().unwrap_or_default();
    let mut plans = BTreeMap::new();
    let mut events = Vec::new();
    let mut cursor = after;
    let mut count = 0;
    for raw in rows {
        count += 1;
        let row: Value = serde_json::from_str(&raw.map_err(storage)?).map_err(storage)?;
        cursor = row["cursor"].as_u64().unwrap_or(cursor);
        let execution = &row["execution"];
        let instance = row["instance_id"].as_str().unwrap_or_default();
        let title =
            workflow_readers::step_source(conn, catalog, project, instance, execution, &mut plans)
                .ok()
                .and_then(|step| step["name"].as_str())
                .or_else(|| execution["step"].as_str())
                .unwrap_or("流程步骤");
        let agent = row["agent"]
            .as_str()
            .and_then(|reference| catalog.state.configuration(reference).ok());
        let recipient = agent
            .map(|record| record.name.as_str())
            .or_else(|| row["agent"].as_str())
            .unwrap_or("devdesk-host");
        let platform_reply = row["action"] == "platform_reply";
        // Failed Agent attempts can also use platform operations for cleanup.
        // Only a platform step itself replies here.
        if platform_reply && row["agent"].is_string() {
            continue;
        }
        let caption = if platform_reply {
            let outcome = match row["outcome"].as_str() {
                Some("succeeded") => "已完成",
                Some("cancelled") => "已取消",
                Some("needs_reconciliation") => "结果待核对",
                _ => "执行失败",
            };
            format!("「{title}」{outcome}。")
        } else if row["action"] == "input" {
            format!("已转交补充输入，请继续执行「{title}」。")
        } else {
            format!("请执行「{title}」。")
        };
        let mut source = json!({"record_id":row["id"],"owner_id":controller["data"]["owner_id"],
            "action":row["action"],"execution_id":row["execution_id"]});
        if platform_reply {
            source["reply"] = json!(true);
            source["sender"] = json!({"kind":"host"});
        } else {
            source["recipient"] = json!(recipient);
        }
        events.push(json!({"id":format!("workflow-conversation:{}",row["id"].as_str().unwrap_or_default()),
            "kind":"assistant","time":row["time"],"sequence":0,"turn_id":row["turn_id"],"content":caption,
            "controller_message":source}));
        if row["action"] == "dispatch" && execution["status"] == "skipped" {
            events.push(
                json!({"id":format!("workflow-skipped:{}",row["id"].as_str().unwrap_or_default()),
                "kind":"assistant","time":execution["finished"].as_i64().or(row["time"].as_i64()),
                "sequence":0,"turn_id":row["turn_id"],
                "content":format!("「{title}」的运行条件未满足，已跳过。"),
                "controller_message":{"reply":true,"sender":{"kind":"host"},
                    "record_id":row["id"],"owner_id":controller["data"]["owner_id"],
                    "execution_id":row["execution_id"],"action":"skip"}}),
            );
        }
    }
    let more = count == limit;
    if !more {
        let head = conn
            .query_row(
                "SELECT coalesce(max(rowid),0) FROM governance_records",
                [],
                |r| r.get::<_, u64>(0),
            )
            .map_err(storage)?;
        cursor = cursor.max(head);
    }
    Ok(json!({"events":events,"next_cursor":cursor,"more":more}))
}

// Turn completion and its status event commit together. Cursor on that event,
// so a reply becomes visible even when the manager's dispatch page was read
// before the worker finished, and even when the manager was never woken.
fn controller_replies(
    conn: &Connection,
    catalog: &ConfigurationCatalogSnapshot,
    controller: &Value,
    session: &Value,
    after: u64,
    limit: u64,
    turn_id: Option<&str>,
) -> Result<Value> {
    let mut stmt = conn.prepare_cached(r#"
        SELECT e.rowid,e.id,e.time,t.status,e.content,e.session_id,e.turn_id,s.agent,
               coalesce(json_extract(g.data,'$.actor.turn_id'),json_extract(w.data,'$.actor.turn_id'))
        FROM conversation_events e
        JOIN turns t ON t.id=e.turn_id AND t.session_id=e.session_id
        JOIN sessions s ON s.id=e.session_id AND s.project_id=?4
        JOIN governance_records task ON task.id='configured-task:' || e.turn_id
          AND task.type IN ('configured_execution_task','archived_configured_execution_task')
        JOIN governance_records d ON d.type='workflow_dispatch' AND d.immutable=1
          AND d.definition_id=json_extract(task.data,'$.source.execution_id')
        JOIN governance_records w ON w.id=json_extract(d.data,'$.decision_id')
          AND w.type='workflow_decision' AND w.immutable=1 AND json_extract(w.data,'$.operation')='dispatch'
          AND json_extract(w.data,'$.execution_id')=d.definition_id
          AND json_extract(w.data,'$.instance_id')=json_extract(task.data,'$.source.instance_id')
        LEFT JOIN governance_records g ON g.id=json_extract(w.data,'$.actor.authorization_id')
          AND g.type='workflow_segment' AND json_extract(w.data,'$.actor.kind')='segment'
        WHERE e.rowid>?5 AND e.kind='status'
          AND e.deduplication_key LIKE e.turn_id || ':terminal:%'
          AND t.status IN ('completed','failed','cancelled')
          AND json_extract(w.data,'$.root_instance_id')=?1
          AND coalesce(json_extract(g.data,'$.actor.kind'),json_extract(w.data,'$.actor.kind'))='controller'
          AND coalesce(json_extract(g.data,'$.actor.controller_id'),json_extract(w.data,'$.actor.controller_id'))=?2
          AND coalesce(json_extract(g.data,'$.actor.session_id'),json_extract(w.data,'$.actor.session_id'))=?3
          AND (?7 IS NULL OR coalesce(json_extract(g.data,'$.actor.turn_id'),json_extract(w.data,'$.actor.turn_id'))=?7)
          AND NOT EXISTS(SELECT 1 FROM governance_records hidden
              WHERE hidden.id IN ('discussion-turn-deleted:' || t.id,'discussion-session-deleted:' || s.id))
        ORDER BY e.rowid LIMIT ?6"#).map_err(storage)?;
    let rows = stmt
        .query_map(
            params![
                controller["data"]["root_instance_id"].as_str(),
                controller["id"].as_str(),
                session["id"].as_str(),
                session["project_id"].as_str(),
                after,
                limit,
                turn_id
            ],
            |r| {
                Ok((
                    r.get::<_, u64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, Option<String>>(8)?,
                ))
            },
        )
        .map_err(storage)?;
    let mut latest = conn
        .prepare_cached(
            r#"
        SELECT id,time,content,mode,provider_item FROM conversation_events
        WHERE session_id=?1 AND turn_id=?2 AND kind='assistant' AND trim(content)<>''
        ORDER BY sequence DESC LIMIT 1"#,
        )
        .map_err(storage)?;
    let mut fragments = conn
        .prepare_cached(
            r#"
        SELECT content,mode FROM conversation_events WHERE session_id=?1 AND turn_id=?2
        AND provider_item=?3 AND kind='assistant' ORDER BY sequence"#,
        )
        .map_err(storage)?;
    let mut events = Vec::new();
    let mut cursor = after;
    let mut count = 0;
    for row in rows {
        count += 1;
        let (at, terminal, finished, status, reason, worker, turn, agent, manager_turn) =
            row.map_err(storage)?;
        cursor = at;
        let reply = latest
            .query_row(params![worker, turn], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .optional()
            .map_err(storage)?;
        let has_reply = reply.is_some();
        if let Some((event, time, body, mode, item)) = reply {
            let mut content = payload_store::unpack_text(conn, body)?;
            if mode == "delta" && item.is_some() {
                content.clear();
                let chunks = fragments
                    .query_map(params![worker, turn, item], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .map_err(storage)?;
                for chunk in chunks {
                    let (body, mode) = chunk.map_err(storage)?;
                    if mode != "delta" {
                        content.clear();
                    }
                    content.push_str(&payload_store::unpack_text(conn, body)?);
                }
            }
            let name = catalog
                .state
                .configuration(&agent)
                .ok()
                .map(|record| &record.name)
                .unwrap_or(&agent);
            events.push(
                json!({"id":format!("workflow-worker-reply:{turn}"),"kind":"assistant",
                "sequence":0,"time":time,"turn_id":manager_turn,"content":content,
                "controller_message":{"reply":true,"sender":{"kind":"agent","name":name},
                    "session_id":worker,"turn_id":turn,"event_id":event}}),
            );
        }
        if status != "completed" || !has_reply {
            let outcome = match status.as_str() {
                "completed" => "执行已结束。原会话没有记录文字回复。".into(),
                "cancelled" => format!("执行已取消。{reason}"),
                _ => format!("执行失败。{reason}"),
            };
            events.push(
                json!({"id":format!("workflow-worker-status:{turn}"),"kind":"assistant",
                "sequence":0,"time":finished,"turn_id":manager_turn,"content":outcome,
                "controller_message":{"reply":true,"sender":{"kind":"host"},
                    "session_id":worker,"turn_id":turn,"event_id":terminal}}),
            );
        }
    }
    let more = count == limit;
    if !more {
        cursor = cursor.max(
            conn.query_row(
                "SELECT coalesce(max(rowid),0) FROM conversation_events",
                [],
                |r| r.get::<_, u64>(0),
            )
            .map_err(storage)?,
        );
    }
    Ok(json!({"events":events,"next_cursor":cursor,"more":more}))
}

pub(super) fn agent_role_name<'a>(
    state: &'a ProjectState,
    agent: &ConfigurationRecord,
) -> Option<&'a str> {
    agent
        .refs
        .get("role_ref")
        .and_then(Value::as_str)
        .and_then(|role| state.configuration(role).ok())
        .filter(|role| role.r#type == "role")
        .map(|role| role.name.as_str())
}

// The rendered task's literal input contains the user's initial requirement.
// Its sender is the actor that actually dispatched this turn, recovered from
// the immutable decision (including the original grant for a delegated step).
pub(super) fn worker_input_sender(
    conn: &Connection,
    state: &ProjectState,
    sid: &str,
    turn: &str,
) -> Result<Option<Value>> {
    let row = conn.query_row(r#"
        SELECT coalesce(json_extract(supplement.data,'$.actor.kind'),
                        json_extract(g.data,'$.actor.kind'),json_extract(w.data,'$.actor.kind')),
               manager.agent
        FROM governance_records task
        JOIN governance_records d ON d.type='workflow_dispatch' AND d.immutable=1
           AND d.definition_id=json_extract(task.data,'$.source.execution_id')
        JOIN governance_records w ON w.id=json_extract(d.data,'$.decision_id')
           AND w.type='workflow_decision' AND w.immutable=1 AND json_extract(w.data,'$.operation')='dispatch'
           AND json_extract(w.data,'$.execution_id')=d.definition_id
           AND json_extract(w.data,'$.instance_id')=json_extract(task.data,'$.source.instance_id')
        JOIN turns t ON t.id=task.definition_id AND t.session_id=?1
        LEFT JOIN governance_records g ON g.id=json_extract(w.data,'$.actor.authorization_id')
           AND g.type='workflow_segment' AND json_extract(w.data,'$.actor.kind')='segment'
        LEFT JOIN governance_records supplement ON supplement.id=(
           SELECT i.id FROM governance_records sent
           JOIN governance_records i ON i.type='workflow_decision' AND i.immutable=1
             AND json_extract(i.data,'$.operation')='input'
             AND json_extract(i.data,'$.instance_id')=json_extract(task.data,'$.source.instance_id')
             AND json_extract(i.data,'$.execution_id')=d.definition_id
             AND json_extract(i.data,'$.input_digest')=json_extract(sent.data,'$.execution_authority.input_digest')
             AND i.created_at>=sent.created_at AND i.created_at<=t.started
           WHERE sent.type='workflow_intent' AND sent.definition_id=d.definition_id
             AND json_extract(sent.data,'$.method')='conversation.send'
             AND json_extract(sent.data,'$.command.target')=t.session_id
             AND json_extract(sent.data,'$.result.id')=t.id
           ORDER BY i.rowid DESC LIMIT 1)
        LEFT JOIN sessions manager ON manager.id=coalesce(json_extract(supplement.data,'$.actor.session_id'),
           json_extract(g.data,'$.actor.session_id'),json_extract(w.data,'$.actor.session_id'))
           AND manager.project_id=t.project_id
        WHERE task.id='configured-task:' || ?2
           AND task.type IN ('configured_execution_task','archived_configured_execution_task')
        ORDER BY d.rowid LIMIT 1"#, params![sid, turn], |r| {
        Ok((r.get::<_, Option<String>>(0)?,r.get::<_, Option<String>>(1)?))
    }).optional().map_err(storage)?;
    Ok(match row {
        Some((Some(kind), Some(agent))) if kind == "controller" => {
            let definition = state.configuration(&agent).ok();
            let name = definition.map(|record| &record.name).unwrap_or(&agent);
            let mut sender = json!({"kind":"agent","name":name});
            if let Some(role) = definition.and_then(|agent| agent_role_name(state, agent)) {
                sender["role_name"] = json!(role);
            }
            Some(sender)
        }
        Some((Some(kind), _)) if kind == "human" => Some(json!({"kind":"user"})),
        Some((Some(kind), _)) if matches!(kind.as_str(), "driver" | "coordinator") => {
            Some(json!({"kind":"host"}))
        }
        _ => None,
    })
}

fn context(conn: &Connection, sid: &str) -> Result<Option<Value>> {
    conn.query_row("SELECT json_object('step_instance_id',json_extract(data,'$.execution_id'),'step',json_extract(data,'$.step'),'instance_id',json_extract(data,'$.instance_id')) FROM governance_records WHERE type='configured_session' AND definition_id=?1",[sid],|r|r.get::<_,String>(0)).optional().map_err(storage)?.map(|s|serde_json::from_str(&s).map_err(storage)).transpose()
}

// A prepared intent may have failed the final permission check. Show only
// successful dispatches and reconstruct summaries from the closed vocabulary.
fn reference_receipts(conn: &Connection, sid: &str, turns: &mut [Value]) -> Result<()> {
    let ids = turns.iter().map(|t| &t["id"]).collect::<Vec<_>>();
    if ids.is_empty() {
        return Ok(());
    }
    let mut statement = conn.prepare_cached(r#"
        SELECT i.definition_id, json_extract(i.data,'$.general_experience')
        FROM governance_records i
        JOIN governance_records o ON o.id=json_extract(i.data,'$.observation_id')
        WHERE i.type='conversation_dispatch_intent'
          AND i.definition_id IN (SELECT value FROM json_each(?1))
          AND json_extract(i.data,'$.session_id')=?2
          AND json_extract(i.data,'$.status')='completed'
          AND json_array_length(i.data,'$.general_experience')>0
          AND o.type='conversation_start_observation' AND o.immutable=1
          AND json_extract(o.data,'$.session_id')=?2 AND json_extract(o.data,'$.turn_id')=i.definition_id
          AND json_extract(o.data,'$.worker_operation_id')=json_extract(i.data,'$.worker_operation_id')
          AND json_extract(o.data,'$.phase')='dispatch'
          AND json_type(o.data,'$.value.result.Ok') IS NOT NULL
    "#).map_err(storage)?;
    let mut receipts = statement
        .query_map(params![json!(ids).to_string(), sid], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()
        .map_err(storage)?;
    let mut attachments = conn
        .prepare_cached(
            r#"
        SELECT definition_id, json_extract(data,'$.materials')
        FROM governance_records
        WHERE type='conversation_context' AND immutable=1
          AND definition_id IN (SELECT value FROM json_each(?1))
          AND json_extract(data,'$.session_id')=?2
          AND json_array_length(data,'$.materials')>0
    "#,
        )
        .map_err(storage)?
        .query_map(params![json!(ids).to_string(), sid], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()
        .map_err(storage)?;
    for turn in turns {
        if let Some(raw) = attachments.remove(turn["id"].as_str().unwrap_or_default()) {
            turn["materials"] = serde_json::from_str(&raw).map_err(storage)?;
        }
        if let Some(raw) = receipts.remove(turn["id"].as_str().unwrap_or_default()) {
            let items: Vec<Value> = serde_json::from_str(&raw).map_err(storage)?;
            let mut references = Vec::new();
            for entry in items {
                let reference: ExperienceReference =
                    serde_json::from_value(entry["rsi_reference"].clone()).map_err(storage)?;
                require(entry == reference.as_context(), "参考摘要与派发记录不一致")?;
                references.push(reference.as_context());
            }
            turn["general_experience"] = json!(references);
        }
    }
    Ok(())
}

fn turn_delivery_receipts(
    conn: &Connection,
    session: &str,
    workflow: Option<&Value>,
    turns: &[Value],
) -> Result<Vec<Value>> {
    let Some((instance, execution)) = workflow.and_then(|ctx| {
        Some((
            ctx["instance_id"].as_str()?,
            ctx["step_instance_id"].as_str()?,
        ))
    }) else {
        return Ok(vec![]);
    };
    let turns = turns
        .iter()
        .filter(|turn| {
            matches!(
                turn["status"].as_str(),
                Some("completed" | "failed" | "cancelled" | "needs_reconciliation")
            )
        })
        .collect::<Vec<_>>();
    let Some(since) = turns
        .iter()
        .filter_map(|turn| turn["started"].as_u64())
        .min()
    else {
        return Ok(vec![]);
    };
    let ids = json!(turns.iter().map(|turn| &turn["id"]).collect::<Vec<_>>()).to_string();
    // A single execution may resume in a new Turn. Keep each Turn's actual
    // journal decision even after the current execution moves on.
    let mut query = conn.prepare_cached(r#"
        WITH outcomes AS (
            SELECT e.id,e.time,json_extract(CASE WHEN c.type='object' THEN c.value END,'$.execution') AS fact,
                   row_number() OVER (
                       PARTITION BY json_extract(CASE WHEN c.type='object' THEN c.value END,'$.execution.turn_id') ORDER BY e.id DESC
                   ) AS latest
            FROM events e
            CROSS JOIN json_each(CASE WHEN json_valid(e.detail) THEN e.detail END,'$.change.changes') c
            WHERE e.target=?1 AND e.kind='workflow.runtime' AND e.time>=?5
              AND json_extract(CASE WHEN c.type='object' THEN c.value END,'$.kind')='execution'
              AND json_extract(CASE WHEN c.type='object' THEN c.value END,'$.execution.execution_id')=?2
              AND json_extract(CASE WHEN c.type='object' THEN c.value END,'$.execution.session_id')=?3
              AND json_extract(CASE WHEN c.type='object' THEN c.value END,'$.execution.turn_id') IN (SELECT value FROM json_each(?4))
              AND json_extract(CASE WHEN c.type='object' THEN c.value END,'$.execution.status') IN (
                'waiting_input','awaiting_acceptance','waiting_confirmation','completed',
                'failed','cancelled','needs_reconciliation'
              )
        )
        SELECT id,time,fact FROM outcomes WHERE latest=1 ORDER BY id
    "#).map_err(storage)?;
    let rows = query
        .query_map(params![instance, execution, session, ids, since], |row| {
            Ok((
                row.get::<_, u64>(0)?,
                row.get::<_, u64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    let mut receipts = Vec::with_capacity(rows.len());
    for (event, time, raw) in rows {
        let fact: Value = serde_json::from_str(&raw).map_err(storage)?;
        let mut reason = fact["reason"].clone();
        if fact["status"] == "failed" {
            // SSE's reason is a preview. Use the complete failure from the
            // canonical or immutable archived execution only for this Turn.
            let full: Option<String> = conn.query_row(r#"
                SELECT coalesce(
                    (SELECT json_extract(CASE WHEN s.type='object' THEN s.value END,'$.failure.message')
                     FROM governance_records g CROSS JOIN json_each(g.data,'$.steps') s
                     WHERE g.id=?1 AND g.type='workflow_instance'
                       AND json_extract(CASE WHEN s.type='object' THEN s.value END,'$.id')=?2 AND json_extract(CASE WHEN s.type='object' THEN s.value END,'$.turn_id')=?3
                       AND json_extract(CASE WHEN s.type='object' THEN s.value END,'$.status')='failed'),
                    (SELECT json_extract(data,'$.failure.message') FROM governance_records
                     WHERE type='workflow_execution_history' AND definition_id=?2 AND immutable=1
                       AND json_extract(data,'$.workflow_instance_id')=?1
                       AND json_extract(data,'$.turn_id')=?3 AND json_extract(data,'$.status')='failed'
                     ORDER BY rowid DESC LIMIT 1))
            "#, params![instance, execution, fact["turn_id"].as_str()], |r| r.get(0)).map_err(storage)?;
            if let Some(full) = full {
                reason = json!(full);
            }
        }
        receipts.push(json!({
            "event_id":event,"time":time,"instance_id":instance,"execution_id":execution,
            "turn_id":fact["turn_id"],"status":fact["status"],"reason":reason,
            "failure_code":fact["failure_code"],"failure_effect":fact["failure_effect"],
        }));
    }
    Ok(receipts)
}

// ACP progress frames can omit parameters and use a different ID from the
// bridge. Only link a legacy call when its saved poll names a single ACP item
// and a single bridge request for the same tool.
fn attach_delivery_read_ids(
    conn: &Connection,
    session: &str,
    execution: &str,
    events: &mut [Value],
) -> Result<()> {
    const TOOL: &str = "devdesk_workflow_outputs_read";
    let mut reads_by_turn = BTreeMap::new();
    for event in events.iter_mut().filter(|event| event["kind"] == "tool") {
        let Some(content) = event["content"].as_str() else {
            continue;
        };
        if !content.contains(TOOL) {
            continue;
        }
        let Ok(payload) = serde_json::from_str::<Value>(content) else {
            continue;
        };
        if payload["title"] != "mcp__devdesk__devdesk_workflow_outputs_read"
            || payload
                .get("rawInput")
                .and_then(|input| input.get("ids"))
                .and_then(Value::as_array)
                .is_some_and(|ids| !ids.is_empty())
        {
            continue;
        }
        let (Some(turn), Some(item)) = (event["turn_id"].as_str(), event["provider_item"].as_str())
        else {
            continue;
        };
        if !reads_by_turn.contains_key(turn) {
            let polls = selected(
                conn,
                "governance_records",
                r#"
                id IN (
                    SELECT json_extract(request.data,'$.provider_poll_id')
                    FROM governance_records call
                    JOIN governance_records request ON request.id='agent-platform-request:' || call.id
                        AND request.type='agent_platform_request' AND request.immutable=1
                    WHERE call.type='platform_call'
                        AND coalesce(json_extract(call.data,'$.request.caller.execution_id'),call.definition_id)=?1
                        AND json_extract(call.data,'$.request.caller.session_id')=?2
                        AND json_extract(call.data,'$.request.caller.turn_id')=?3
                        AND json_extract(call.data,'$.handler')='workflow.outputs.read'
                    ORDER BY call.rowid DESC LIMIT 100
                ) AND type='provider_poll_observation' AND definition_id=?3 AND immutable=1
                    AND json_extract(data,'$.basis.session_id')=?2"#,
                &[&execution, &session, &turn],
            )?;
            let mut reads = BTreeMap::<String, Option<Value>>::new();
            for poll in polls {
                let Some(observations) = poll["data"]["value"]["observations"].as_array() else {
                    continue;
                };
                let mut calls = observations.iter().filter(|obs| {
                    obs["type"] == "tool_call" && obs["tool"] == TOOL && obs["turn"] == turn
                });
                let Some(call) = calls.next() else { continue };
                let Some(ids) = call["arguments"]["ids"].as_array() else {
                    continue;
                };
                if ids.is_empty()
                    || ids.len() > 100
                    || !ids.iter().all(Value::is_string)
                    || calls.next().is_some()
                {
                    continue;
                }
                let mut items = observations.iter().filter_map(|obs| {
                    if obs["type"] != "message" || obs["kind"] != "tool" || obs["turn"] != turn {
                        return None;
                    }
                    let status: Value = serde_json::from_str(obs["content"].as_str()?).ok()?;
                    (status["title"] == payload["title"] && status["status"] == "in_progress")
                        .then(|| obs["item"].as_str())
                        .flatten()
                });
                let Some(item) = items.next() else { continue };
                if items.next().is_some() {
                    continue;
                }
                let ids = json!(ids);
                reads
                    .entry(item.to_owned())
                    .and_modify(|prior| {
                        if prior.as_ref() != Some(&ids) {
                            *prior = None;
                        }
                    })
                    .or_insert(Some(ids));
            }
            reads_by_turn.insert(turn.to_owned(), reads);
        }
        if let Some(ids) = reads_by_turn[turn].get(item).and_then(Option::as_ref) {
            event["delivery_read_ids"] = ids.clone();
        }
    }
    Ok(())
}

fn instance(raw: &Value) -> Option<&str> {
    raw["runtime_binding"]["agent_configuration"]["instance_ref"]
        .as_str()
        .or_else(|| raw["runtime_binding"]["agent_configuration"]["agent_instance_id"].as_str())
}
fn selected(
    conn: &Connection,
    table: &str,
    predicate: &str,
    args: &[&dyn rusqlite::ToSql],
) -> Result<Vec<Value>> {
    load_table_filtered_params(conn, table, predicate, args)
        .map_err(|error| error.with_context("读取会话记录", json!({"table":table})))
}
/// Completed text streams can be read using the exact final assistant event.
/// Keep its original identity for the raw-event link and its start position
/// for the timeline; activity and unfinished streams retain all events.
fn completed_turn_events(
    conn: &Connection,
    session: &str,
    turn: &str,
    cursor: u64,
    limit: u64,
) -> Result<Option<(Vec<Value>, u64)>> {
    let terminal = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE id=?1 AND session_id=?2
            AND status IN ('completed','failed','cancelled')
            AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-turn-deleted:' || turns.id))",
        params![turn, session],
        |row| row.get::<_, bool>(0),
    ).map_err(storage)?;
    if !terminal {
        return Ok(None);
    }
    let mut statement = conn
        .prepare_cached(
            "WITH ordered AS MATERIALIZED (
           SELECT id,sequence,time,kind,provider_item,mode,
                  row_number() OVER (ORDER BY sequence) -
                  row_number() OVER (PARTITION BY kind,provider_item ORDER BY sequence) AS run
           FROM conversation_events WHERE turn_id=?1 AND session_id=?2 AND kind!='usage'
         ), sealed AS (
           SELECT kind,provider_item,run,min(sequence) AS first,max(sequence) AS last
           FROM ordered WHERE kind IN ('assistant','reasoning') AND provider_item IS NOT NULL AND provider_item!=''
           GROUP BY kind,provider_item,run
           HAVING count(*)>1 AND sum(mode='delta')=count(*)-1
              AND max(CASE WHEN mode='full' THEN sequence END)=max(sequence)
         )
         SELECT event.id,event.sequence,first.sequence,first.time
         FROM ordered event LEFT JOIN sealed
           ON event.kind=sealed.kind AND sealed.provider_item=event.provider_item
           AND sealed.run=event.run AND sealed.first>?3
         LEFT JOIN ordered first ON first.sequence=sealed.first
         WHERE event.sequence>?3 AND (sealed.last IS NULL OR event.sequence=sealed.last)
         ORDER BY event.sequence LIMIT ?4",
        )
        .map_err(storage)?;
    let positions = statement
        .query_map(params![turn, session, cursor, limit], |row| {
            Ok((
                row.get::<_, Id>(0)?,
                row.get::<_, u64>(1)?,
                row.get::<_, Option<u64>>(2)?,
                row.get::<_, Option<u64>>(3)?,
            ))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    let next = positions.last().map_or(cursor, |position| position.1);
    let ids = json!(
        positions
            .iter()
            .map(|position| &position.0)
            .collect::<Vec<_>>()
    )
    .to_string();
    let mut by_id = selected(
        conn,
        "conversation_events",
        "id IN (SELECT value FROM json_each(?1))",
        &[&ids],
    )?
    .into_iter()
    .map(|event| (event["id"].as_str().unwrap_or_default().to_owned(), event))
    .collect::<std::collections::BTreeMap<_, _>>();
    let events = positions
        .into_iter()
        .filter_map(|(id, _, sequence, time)| {
            let mut event = by_id.remove(&id)?;
            if let (Some(sequence), Some(time)) = (sequence, time) {
                event["sequence"] = json!(sequence);
                event["time"] = json!(time);
            }
            Some(event)
        })
        .collect();
    Ok(Some((events, next)))
}

fn entity_owner(conn: &rusqlite::Connection, id: &str) -> Result<Value> {
    let value: Option<String> = conn
        .query_row(
            "SELECT json_extract(data,'$.work_owner') FROM governance_records
         WHERE id IN ('agent-session:' || ?1,'formal-session-source:' || ?1)
            AND json_extract(data,'$.work_owner.kind')='entity' ORDER BY id LIMIT 1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    value.map_or(Ok(Value::Null), |value| {
        serde_json::from_str(&value).map_err(storage)
    })
}

// Internal preview only. Do not walk the public session pages or load older transcripts.
fn rule_history(conn: &Connection, sid: &str, tid: &str) -> Result<Value> {
    // Each confirmation is a new immutable v1 receipt. Use the (type, definition, version)
    // and (project, session) indexes to seek backwards in insertion order, even on time ties.
    let signed = selected(conn, "governance_records",
        "id=(SELECT g.id FROM governance_records g
         JOIN turns t ON t.id=json_extract(g.data,'$.basis.turn_id') AND t.session_id=?1
         WHERE g.type='discussion_rules' AND g.definition_id=?1 AND g.version=1 AND g.immutable=1
           AND t.rowid < (SELECT rowid FROM turns WHERE session_id=?1 AND id=?2)
           AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-turn-deleted:' || t.id)
           AND NOT EXISTS(SELECT 1 FROM json_each(g.data,'$.basis.rules.sources') src
               WHERE NOT EXISTS(SELECT 1 FROM turns material
                   WHERE material.session_id=?1 AND material.id=json_extract(src.value,'$.turn_id')
                   AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-turn-deleted:' || material.id)))
         ORDER BY g.rowid DESC LIMIT 1)", &[&sid, &tid])?.pop();
    let prior = selected(conn, "conversation_events",
        "id=(SELECT e.id FROM conversation_events e WHERE e.session_id=?1 AND e.kind='assistant'
           AND e.turn_id=(SELECT t.id FROM turns t WHERE t.session_id=?1 AND t.status='completed'
             AND t.project_id=(SELECT project_id FROM turns WHERE id=?2)
             AND t.client_message_id<>'' AND t.client_message_id NOT GLOB 'agent-mail:*'
             AND t.rowid < (SELECT rowid FROM turns WHERE session_id=?1 AND id=?2)
             AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-turn-deleted:' || t.id)
             ORDER BY t.rowid DESC LIMIT 1)
           AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-rules:' || e.turn_id)
           ORDER BY e.sequence DESC LIMIT 1)", &[&sid, &tid])?.pop();
    Ok(json!({"confirmed":signed.as_ref().map(|r|&r["data"]),"draft":prior}))
}

pub(super) fn query(
    pool: &ConnectionPool,
    catalog: &ConfigurationCatalogSnapshot,
    method: &str,
    p: &Value,
) -> Result<Value> {
    let conn = pool.read()?;
    conn.execute_batch("SAVEPOINT read_snapshot;")
        .map_err(storage)?;
    if configuration_cache::revision(&conn)? > catalog.revision {
        return Err(err("catalog_refresh_required", "会话读取需要当前源目录"));
    }
    let limit = p["limit"].as_u64().unwrap_or(50).clamp(1, 100);
    let offset = p["offset"].as_u64().unwrap_or(0).min(1_000_000);
    let mut result = if p["view"] == "usage" {
        model_usage::page(&conn, catalog, method, p, limit)?
    } else if method == "query.sessions" {
        let anchor = p["workflow_session_id"]
            .as_str()
            .map(|id| {
                selected(&conn, "sessions", "id=?1 AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-session-deleted:' || sessions.id)", &[&id]).map(|mut rows| rows.pop())
            })
            .transpose()?
            .flatten();
        let task = anchor.as_ref().filter(|v| v["scope"] == "task");
        let owner = p["owner_id"]
            .as_str()
            .or_else(|| task.and_then(|v| v["owner_id"].as_str()));
        let agent = p["agent"]
            .as_str()
            .or_else(|| task.and_then(|v| v["agent"].as_str()));
        let agent_instance = p["agent_instance_id"]
            .as_str()
            .or_else(|| anchor.as_ref().and_then(instance));
        let workflow = anchor
            .as_ref()
            .filter(|v| v["scope"] != "task")
            .map(|v| context(&conn, v["id"].as_str().unwrap_or("")))
            .transpose()?
            .flatten();
        let step = p["step_execution_id"].as_str().or_else(|| {
            workflow
                .as_ref()
                .and_then(|v| v["step_instance_id"].as_str())
        });
        let anchor_id = anchor.as_ref().and_then(|row| row["id"].as_str());
        let step_history = workflow.as_ref().and_then(|context| {
            if p["include_step_history"] != true
                || ["step_execution_id", "agent", "agent_instance_id"]
                    .iter()
                    .any(|key| p[*key].is_string())
            {
                return None;
            }
            Some((context["instance_id"].as_str()?, context["step"].as_str()?))
        });
        let (history_instance, history_step) = step_history.unzip();
        let predicate = r#"scope IS NOT NULL
            AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-session-deleted:' || sessions.id)
            AND (id=?5 OR (
                (?1 IS NULL OR coalesce((SELECT json_extract(o.data,'$.work_owner.id')
                    FROM governance_records o
                    WHERE o.id IN ('agent-session:' || sessions.id,'formal-session-source:' || sessions.id)
                      AND json_extract(o.data,'$.work_owner.kind')='entity'
                    ORDER BY o.id LIMIT 1),owner_id)=?1)
                AND (
                    (?6 IS NOT NULL AND EXISTS(
                        SELECT 1 FROM governance_records g
                        WHERE g.type='configured_session' AND g.definition_id=sessions.id
                          AND json_extract(g.data,'$.instance_id')=?6
                          AND json_extract(g.data,'$.step')=?7))
                    OR (?6 IS NULL
                        AND (?2 IS NULL OR agent=?2)
                        AND (?3 IS NULL OR coalesce(json_extract(runtime_binding,'$.agent_configuration.instance_ref'),
                            json_extract(runtime_binding,'$.agent_configuration.agent_instance_id'))=?3
                            OR EXISTS(SELECT 1 FROM governance_records a WHERE a.type='agent_session'
                                AND a.definition_id=sessions.id AND json_extract(a.data,'$.agent_instance_id')=?3))
                        AND (?4 IS NULL OR EXISTS(SELECT 1 FROM governance_records g
                            WHERE g.type='configured_session' AND g.definition_id=sessions.id
                              AND json_extract(g.data,'$.execution_id')=?4))
                    )
                )
            ))"#;
        let total: u64 = conn
            .query_row(
                &format!("SELECT count(*) FROM sessions WHERE {predicate}"),
                params![
                    owner,
                    agent,
                    agent_instance,
                    step,
                    anchor_id,
                    history_instance,
                    history_step
                ],
                |r| r.get(0),
            )
            .map_err(storage)?;
        let order = format!(
            "SELECT sessions.id,max(turns.finished) AS last_finished,
                    min(turns.started) AS first_started
             FROM sessions LEFT JOIN turns ON turns.session_id=sessions.id
               AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-turn-deleted:' || turns.id)
             WHERE sessions.id IN (SELECT id FROM sessions WHERE {predicate})
             GROUP BY sessions.id
             ORDER BY (sessions.id IS ?5) DESC,first_started DESC,sessions.id
             LIMIT ?8 OFFSET ?9"
        );
        let mut page = conn
            .prepare_cached(&order)
            .map_err(storage)?
            .query_map(
                params![
                    owner,
                    agent,
                    agent_instance,
                    step,
                    anchor_id,
                    history_instance,
                    history_step,
                    limit,
                    offset
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<u64>>(1)?,
                        row.get::<_, Option<u64>>(2)?,
                    ))
                },
            )
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        // The deep-linked session is included on the first page, then displayed in time order.
        page.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        let ids = json!(page.iter().map(|(id, _, _)| id).collect::<Vec<_>>()).to_string();
        let mut rows = selected(
            &conn,
            "sessions",
            "id IN (SELECT value FROM json_each(?1))",
            &[&ids],
        )?
        .into_iter()
        .filter_map(|row| row["id"].as_str().map(str::to_owned).map(|id| (id, row)))
        .collect::<BTreeMap<_, _>>();
        let mut sessions = vec![];
        for (id, last_finished, first_started) in page {
            let mut row = rows
                .remove(&id)
                .ok_or_else(|| err("storage", "会话列表缺少原会话"))?;
            row["finished"] = json!(last_finished);
            row["started"] = json!(first_started);
            let work_owner = entity_owner(&conn, &id)?;
            if let Some(id) = work_owner["id"].as_str() {
                row["owner_id"] = json!(id);
                row["work_owner"] = work_owner;
            }
            row["agent_instance_id"] = json!(instance(&row));
            row["workflow_context"] = json!(context(&conn, row["id"].as_str().unwrap_or(""))?);
            if let Some((workflow_id, _)) = step_history {
                row["same_step_history"] = json!(true);
                let execution = row["workflow_context"]["step_instance_id"].as_str();
                let status: Option<String> = conn
                    .query_row(
                        "SELECT coalesce(
                        (SELECT json_extract(data,'$.status') FROM workflow_display_steps
                         WHERE instance_id=?1 AND execution_id=?2),
                        (SELECT json_extract(data,'$.status') FROM governance_records
                         WHERE type='workflow_execution_history' AND definition_id=?2
                           AND json_extract(data,'$.workflow_instance_id')=?1
                         ORDER BY rowid DESC LIMIT 1))",
                        params![workflow_id, execution],
                        |r| r.get(0),
                    )
                    .map_err(storage)?;
                row["execution_status"] = json!(status);
            }
            sessions.push(row);
        }
        json!({"sessions":sessions,"total":total})
    } else {
        let sid = p["id"]
            .as_str()
            .or_else(|| p["session_id"].as_str())
            .ok_or_else(|| err("invalid_params", "需要 Session ID"))?;
        let mut session = selected(&conn, "sessions", "id=?1 AND scope IS NOT NULL", &[&sid])?
            .pop()
            .ok_or_else(|| err("not_found", "原会话不存在"))?;
        let work_owner = entity_owner(&conn, sid)?;
        if let Some(id) = work_owner["id"].as_str() {
            session["owner_id"] = json!(id);
            session["work_owner"] = work_owner;
        }
        if let Some(owner) = p["owner_id"].as_str() {
            require(session["owner_id"] == owner, "会话不属于所请求的对象")?;
        }
        if let Some(project) = p["project_id"].as_str() {
            require(session["project_id"] == project, "会话跨项目")?;
        }
        if let Some(event) = p["event_id"].as_str() {
            let event = selected(
                &conn,
                "conversation_events",
                "id=?1 AND session_id=?2",
                &[&event, &sid],
            )?
            .pop()
            .ok_or_else(|| err("not_found", "原事件不属于会话"))?;
            json!({"event":event})
        } else if let Some(tid) = p["diagnostic_turn_id"].as_str() {
            let turn = selected(&conn, "turns", "id=?1 AND session_id=?2", &[&tid, &sid])?
                .pop()
                .ok_or_else(|| err("not_found", "原轮次不属于会话"))?;
            let records = selected(
                &conn,
                "conversation_events",
                "id IN (SELECT id FROM conversation_events WHERE session_id=?1 AND turn_id=?2 AND mode!='delta' ORDER BY sequence LIMIT ?3 OFFSET ?4)",
                &[&sid, &tid, &limit, &offset],
            )?;
            let stops = records
                .iter()
                .filter_map(|r| serde_json::from_str::<Value>(r["content"].as_str()?).ok())
                .filter(|r| r.get("writer_revoked").is_some())
                .collect::<Vec<_>>();
            let operations = json!(
                stops
                    .iter()
                    .filter_map(|r| r["operation_id"].as_str())
                    .collect::<Vec<_>>()
            )
            .to_string();
            let executions = selected(
                &conn,
                "executions",
                "session_id=?1 AND operation_id IN (SELECT value FROM json_each(?2))",
                &[&sid, &operations],
            )?;
            json!({"session_id":sid,"turn":turn,"executions":executions,"stop_receipts":stops,"records":records,"offset":offset,"more":records.len() as u64==limit,"source":"persisted conversation records; streaming fragments omitted"})
        } else {
            let hidden: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-session-deleted:' || ?1)",
                [sid], |r| r.get(0),
            ).map_err(storage)?;
            if hidden {
                return Err(err("not_found", "会话已删除"));
            }
            let cursor = p["cursor"].as_u64().unwrap_or(0);
            let event_turn = p["events_turn_id"].as_str();
            let completed = event_turn
                .filter(|_| p["compact_completed_events"] == true)
                .map(|turn| completed_turn_events(&conn, sid, turn, cursor, limit))
                .transpose()?
                .flatten();
            let (mut events, next) = if let Some(page) = completed {
                page
            } else {
                let events = if let Some(turn) = event_turn {
                    selected(
                        &conn,
                        "conversation_events",
                        "id IN (SELECT id FROM conversation_events WHERE session_id=?1 AND sequence>?2 AND kind!='usage' AND turn_id=?4 AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-turn-deleted:' || conversation_events.turn_id) ORDER BY sequence LIMIT ?3)",
                        &[&sid, &cursor, &limit, &turn],
                    )?
                } else {
                    selected(
                        &conn,
                        "conversation_events",
                        "id IN (SELECT id FROM conversation_events WHERE session_id=?1 AND sequence>?2 AND kind!='usage' AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-turn-deleted:' || conversation_events.turn_id) ORDER BY sequence LIMIT ?3)",
                        &[&sid, &cursor, &limit],
                    )?
                };
                let next = events
                    .last()
                    .and_then(|r| r["sequence"].as_u64())
                    .unwrap_or(cursor);
                (events, next)
            };
            let turn_filter = "session_id=?1 AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-turn-deleted:' || turns.id)";
            let through = p["anchor_turn_id"].as_str();
            let mut turns = selected(
                &conn,
                "turns",
                &format!(
                    "id IN (SELECT id FROM turns WHERE {turn_filter} ORDER BY (id IS ?4) DESC,started DESC,id LIMIT ?2 OFFSET ?3)"
                ),
                &[&sid, &limit, &offset, &through],
            )?;
            turns.sort_by(|a, b| {
                b["started"]
                    .as_u64()
                    .cmp(&a["started"].as_u64())
                    .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
            });
            let total: u64 = conn
                .query_row(
                    &format!("SELECT count(*) FROM turns WHERE {turn_filter}"),
                    [sid],
                    |r| r.get(0),
                )
                .map_err(storage)?;
            let active_turn = if let Some(turn) = turns.iter().find(|turn| {
                !matches!(
                    turn["status"].as_str(),
                    Some("completed" | "failed" | "cancelled")
                )
            }) {
                json!({"id":turn["id"],"status":turn["status"],"consumed":turn["consumed"],"revision":turn["revision"]})
            } else if total > turns.len() as u64 {
                conn.query_row(
                    &format!("SELECT id,status,consumed,revision
                     FROM turns WHERE {turn_filter} AND status NOT IN ('completed','failed','cancelled') ORDER BY rowid DESC LIMIT 1"),
                    [sid], |row| Ok(json!({"id":row.get::<_,String>(0)?,"status":row.get::<_,String>(1)?,
                        "consumed":row.get::<_,bool>(2)?,"revision":row.get::<_,u64>(3)?})),
                ).optional().map_err(storage)?.unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            let interactions=selected(&conn,"interactions","id IN (SELECT id FROM interactions WHERE session_id=?1 AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-turn-deleted:' || interactions.turn_id) ORDER BY rowid DESC LIMIT ?2)",&[&sid,&limit])?.into_iter().rev().collect::<Vec<_>>();
            let proposals = selected(
                &conn,
                "proposals",
                "id IN (SELECT id FROM proposals WHERE session_id=?1 AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-turn-deleted:' || proposals.turn_id) ORDER BY rowid DESC LIMIT ?2)",
                &[&sid, &limit],
            )?
            .into_iter()
            .rev()
            .collect::<Vec<_>>();
            let executions=selected(&conn,"executions","id IN (SELECT id FROM executions WHERE session_id=?1 ORDER BY rowid DESC LIMIT ?2)",&[&sid,&limit])?.into_iter().rev().collect::<Vec<_>>();
            let binding = selected(
                &conn,
                "governance_records",
                "type='controller_session' AND definition_id=?1",
                &[&sid],
            )?
            .pop();
            let controller=binding.as_ref().map(|b|selected(&conn,"governance_records","id=?1 AND type='workflow_controller' AND json_extract(data,'$.session_id')=?2",&[&b["data"]["controller_id"].as_str().unwrap_or(""),&sid])).transpose()?.and_then(|mut rows|rows.pop());
            let predecessor_available = session["predecessor"].as_str().map(|id| conn.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-session-deleted:' || ?1)",
                [id], |r| r.get::<_, bool>(0),
            ).map_err(storage)).transpose()?;
            let workflow = context(&conn, sid)?;
            reference_receipts(&conn, sid, &mut turns)?;
            let delivery_receipts = turn_delivery_receipts(&conn, sid, workflow.as_ref(), &turns)
                .map_err(|error| {
                error.with_context("读取会话记录", json!({"section":"delivery history"}))
            })?;
            let actions = match (controller.as_ref(), p["action_cursor"].as_u64()) {
                (Some(controller), Some(cursor))
                    if controller["data"]["root_instance_id"].is_string() =>
                {
                    controller_actions(
                        &conn, catalog, controller, &session, cursor, limit, event_turn,
                    )?
                }
                _ => Value::Null,
            };
            let replies = match (controller.as_ref(), p["reply_cursor"].as_u64()) {
                (Some(controller), Some(cursor))
                    if controller["data"]["root_instance_id"].is_string() =>
                {
                    controller_replies(
                        &conn, catalog, controller, &session, cursor, limit, event_turn,
                    )?
                }
                _ => Value::Null,
            };
            if workflow.is_some() {
                for event in events.iter_mut().filter(|event| event["kind"] == "user") {
                    if let Some(turn) = event["turn_id"].as_str()
                        && let Some(sender) = worker_input_sender(&conn, &catalog.state, sid, turn)
                            .map_err(|error| {
                                error.with_context(
                                    "读取会话记录",
                                    json!({"section":"worker input sender"}),
                                )
                            })?
                    {
                        event["dialogue_sender"] = sender;
                    }
                }
            }
            if let Some(execution) = workflow
                .as_ref()
                .and_then(|context| context["step_instance_id"].as_str())
            {
                attach_delivery_read_ids(&conn, sid, execution, &mut events).map_err(|error| {
                    error.with_context("读取会话记录", json!({"section":"delivery links"}))
                })?;
            }
            let agent_name = session["agent"]
                .as_str()
                .and_then(|reference| catalog.state.configuration(reference).ok())
                .map(|agent| &agent.name);
            let experience=selected(&conn,"governance_records","id IN (SELECT id FROM governance_records WHERE type='agent_context_call' AND json_extract(data,'$.invocation.session_id')=?1 AND name LIKE 'agent.experience.%' AND NOT EXISTS(SELECT 1 FROM governance_records d WHERE d.id='discussion-turn-deleted:' || json_extract(governance_records.data,'$.invocation.turn_id')) ORDER BY rowid DESC LIMIT 50)",&[&sid])?.into_iter().rev().map(|r|json!({"id":r["id"],"method":r["name"],"status":r["data"]["status"],"source":r["data"]["result"]["entry"],"content_digest":r["data"]["result"]["content_digest"],"turn_id":r["data"]["invocation"]["turn_id"],"error":r["data"]["error"]})).collect::<Vec<_>>();
            json!({"session":session,"agent_name":agent_name,"predecessor_available":predecessor_available,"controller":controller,"current_runtime_binding":session["runtime_binding"],"workflow_context":workflow,"formal_execution":binding.is_some()||workflow.is_some(),"output_contract":null,"agent_instance_id":instance(&session),"experience_reads":experience,"turns":turns,"active_turn":active_turn,"delivery_receipts":delivery_receipts,"total_turns":total,"events":events,"next_cursor":next,"controller_actions":actions,"controller_replies":replies,"interactions":interactions,"proposals":proposals,"executions":executions})
        }
    };
    if method == "query.discussion_rules"
        && let (Some(sid), Some(tid)) = (p["id"].as_str(), p["events_turn_id"].as_str())
    {
        result["rule_history"] = rule_history(&conn, sid, tid)?;
    }
    // Use only the original admitted user ledger to display compact task inputs.
    let mut task_inputs = std::collections::BTreeMap::<String, Value>::new();
    if let Some(turn) = result.get("turn")
        && turn["input"]
            .as_str()
            .map(|s| source_views::task_descriptor(&json!(s)))
            .transpose()?
            .flatten()
            .is_some()
    {
        task_inputs.insert(turn["id"].as_str().unwrap_or("").into(), turn.clone());
    }
    for turn in result["turns"].as_array().into_iter().flatten() {
        if turn["input"]
            .as_str()
            .map(|s| source_views::task_descriptor(&json!(s)))
            .transpose()?
            .flatten()
            .is_some()
        {
            task_inputs.insert(turn["id"].as_str().unwrap_or("").into(), turn.clone());
        }
    }
    let mut literal = std::collections::BTreeMap::new();
    for (id, turn) in task_inputs {
        let body=conn.query_row("SELECT e.content,json_extract(g.data,'$.digest') FROM conversation_events e JOIN governance_records g ON g.definition_id=e.turn_id AND g.type IN ('configured_execution_task','archived_configured_execution_task') WHERE e.turn_id=?1 AND e.session_id=?2 AND e.kind='user' ORDER BY e.sequence LIMIT 1",params![id,turn["session_id"].as_str()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional().map_err(storage)?.ok_or_else(||err("storage","原任务用户账本缺失"))?;
        let content = payload_store::unpack_text(&conn, body.0)?;
        let value: Value = serde_json::from_str(&content).map_err(storage)?;
        require(configuration_hash(&value) == body.1, "原任务账本摘要不符")?;
        literal.insert(id, content);
    }
    if let Some(turn) = result.get_mut("turn")
        && let Some(body) = turn["id"].as_str().and_then(|id| literal.get(id))
    {
        turn["input"] = json!(body);
    }
    for turn in result["turns"].as_array_mut().into_iter().flatten() {
        if let Some(body) = turn["id"].as_str().and_then(|id| literal.get(id)) {
            turn["input"] = json!(body);
        }
    }
    conn.execute_batch("RELEASE read_snapshot;")
        .map_err(storage)?;
    drop(conn);
    let mut memo = Default::default();
    result = source_views::restore_with(&catalog.state, &result, &mut memo)?;
    Ok(result)
}
