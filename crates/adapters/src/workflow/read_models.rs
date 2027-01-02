//! Indexed display reads; no ProjectState construction or source expansion.
use crate::{connection_pool::ConnectionPool, *};
use devdesk_core::read_models::*;
use rusqlite::{OptionalExtension, params};

fn cursor(conn: &Connection) -> Result<u64> {
    conn.query_row("SELECT coalesce(max(id),0) FROM events", [], |row| {
        row.get(0)
    })
    .map_err(storage)
}
fn trim_page<T>(rows: &mut Vec<T>, limit: usize) -> bool {
    let more = rows.len() > limit;
    rows.truncate(limit);
    more
}

fn hide_encoded_reason(reason: &mut String, truncated: &mut bool) {
    if source_views::is_encoded_text(reason) {
        reason.clear();
        *truncated = true;
    }
}

pub(super) fn workflow_reason(
    pool: &ConnectionPool,
    project: &str,
    id: &str,
    execution: Option<&str>,
) -> Result<Value> {
    let conn = pool.instance_read(id)?;
    let result = if let Some(execution) = execution {
        conn.query_row(
            "SELECT s.step_revision,json_extract(step.value,'$.reason'),
                coalesce(json_extract(r.data,'$.retry_error.message'),json_extract(r.data,'$.error.message')),r.revision
             FROM governance_records i
             JOIN workflow_display_steps s ON s.instance_id=i.id AND s.execution_id=?3
             JOIN json_each(i.data,'$.steps') step ON json_extract(step.value,'$.id')=?3
             LEFT JOIN governance_records r ON r.id=(
                SELECT id FROM governance_records
                WHERE type='workflow_reconciliation' AND definition_id=?3
                  AND owner_project=?2 AND json_extract(data,'$.instance_id')=?1
                ORDER BY rowid DESC LIMIT 1)
             WHERE i.id=?1 AND i.type='workflow_instance' AND i.owner_project=?2",
            params![id, project, execution],
            |row| Ok(json!({"revision":row.get::<_,u64>(0)?,
                "reason":row.get::<_,Option<String>>(1)?,"reconciliation_message":row.get::<_,Option<String>>(2)?,
                "reconciliation_revision":row.get::<_,Option<u64>>(3)?})),
        )
    } else {
        conn.query_row(
            "SELECT d.revision,coalesce(json_extract(d.data,'$.reason.message'),json_extract(d.data,'$.reason'))
             FROM governance_records i JOIN governance_records d ON d.type='workflow_driver'
                AND d.definition_id=coalesce(json_extract(i.data,'$.root_instance_id'),i.id)
                AND d.owner_project=i.owner_project
             WHERE i.id=?1 AND i.type='workflow_instance' AND i.owner_project=?2
             ORDER BY d.rowid DESC LIMIT 1",
            params![id,project],
            |row| Ok(json!({"revision":row.get::<_,u64>(0)?,"reason":row.get::<_,Option<String>>(1)?})),
        )
    };
    result
        .optional()
        .map_err(storage)?
        .ok_or_else(|| err("not_found", "未找到当前项目的流程原因"))
}

pub(super) fn orchestration(
    pool: &ConnectionPool,
    project: &str,
    request: &ControllerQuery,
) -> Result<OrchestrationSummary> {
    let _span = performance::Span::new("read_model.orchestration");
    // Controllers, messages, calls and pending approvals are native facts.
    // Step decisions are distinct from workflow_pending_decision.
    let conn = pool.raw_read()?;
    conn.execute_batch("SAVEPOINT read_snapshot;")
        .map_err(storage)?;
    let (selector, id) = match &request.selector {
        ControllerSelector::Id(id) => ("id", id),
        ControllerSelector::Root(id) => ("json_extract(data,'$.root_instance_id')", id),
        ControllerSelector::Owner(id) => ("json_extract(data,'$.owner_id')", id),
    };
    // Archived controllers can be restored in key order. Their rowids no longer
    // describe which run of the same owner was started most recently.
    let sql = format!(
        "SELECT id,substr(name,1,128),revision,json_extract(data,'$.project_id'),json_extract(data,'$.owner_id'),json_extract(data,'$.root_instance_id'),json_extract(data,'$.role_ref'),json_extract(data,'$.agent_revision_id'),json_extract(data,'$.harness_permission_ref'),json_extract(data,'$.session_id'),json_extract(data,'$.epoch'),json_extract(data,'$.status'),substr(coalesce(json_extract(data,'$.reason'),''),1,256),length(coalesce(json_extract(data,'$.reason'),''))>256,json_extract(data,'$.planning.instance_id'),coalesce(json_extract(data,'$.run_state'),'') FROM governance_records WHERE type='workflow_controller' AND {selector}=?1 AND owner_project=?2 AND (?3 IS NULL OR coalesce(json_extract(data,'$.workspace_only'),0)=?3) AND json_extract(data,'$.project_id')=?4 ORDER BY created_at DESC,rowid DESC LIMIT 1"
    );
    let record = conn
        .query_row(
            &sql,
            params![id, project, request.workspace_only, project],
            |row| {
                let reason: String = row.get(12)?;
                let opaque = source_views::is_encoded_text(&reason);
                Ok(RuntimeSummary {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    revision: row.get(2)?,
                    data: ControllerState {
                        planning_instance_id: row.get(14)?,
                        project_id: row.get(3)?,
                        owner_id: row.get(4)?,
                        root_instance_id: row.get(5)?,
                        role_ref: row.get(6)?,
                        agent_revision_id: row.get(7)?,
                        harness_permission_ref: row.get(8)?,
                        session_id: row.get(9)?,
                        epoch: row.get(10)?,
                        status: row.get(11)?,
                        run_state: row.get(15)?,
                        reason: if opaque { String::new() } else { reason },
                        reason_truncated: opaque || row.get(13)?,
                    },
                })
            },
        )
        .optional()
        .map_err(storage)?;
    let mut result = OrchestrationSummary {
        project_id: project.into(),
        cursor: cursor(&conn)?,
        record,
        next_decision_before: None,
        messages: vec![],
        calls: vec![],
        decisions: vec![],
        more: MoreControllerItems {
            messages: false,
            calls: false,
            decisions: false,
        },
    };
    if let Some(record) = &result.record {
        if let Some(session) = &record.data.session_id {
            let mut query=conn.prepare_cached("SELECT id,session_id,turn_id,sequence,CASE WHEN substr(content,1,3)=char(29)||'h:' OR substr(content,1,20)=char(29)||'devdesk-payload/v1:' THEN content ELSE substr(content,1,512) END,length(content)>512 FROM conversation_events WHERE session_id=?1 AND kind='assistant' AND EXISTS(SELECT 1 FROM sessions WHERE sessions.id=conversation_events.session_id AND sessions.project_id=?2 AND sessions.scope!='global') ORDER BY rowid DESC LIMIT 11").map_err(storage)?;
            result.messages = query
                .query_map(params![session, project], |row| {
                    Ok(MessagePreview {
                        id: row.get(0)?,
                        session_id: row.get(1)?,
                        turn_id: row.get(2)?,
                        sequence: row.get(3)?,
                        content_excerpt: row.get(4)?,
                        truncated: row.get(5)?,
                    })
                })
                .map_err(storage)?
                .collect::<rusqlite::Result<_>>()
                .map_err(storage)?;
            let _history = history_archive::read_scope();
            for message in &mut result.messages {
                if history_archive::is_archived_text(&message.content_excerpt)
                    || message
                        .content_excerpt
                        .starts_with("\u{1d}devdesk-payload/v1:")
                {
                    let content = payload_store::unpack_text(
                        &conn,
                        std::mem::take(&mut message.content_excerpt),
                    )?;
                    message.truncated = content.chars().count() > 512;
                    message.content_excerpt = content.chars().take(512).collect();
                }
            }
            result.more.messages = trim_page(&mut result.messages, 10);
        }
        let mut query=conn.prepare_cached("SELECT id,substr(json_extract(data,'$.method'),1,128),json_extract(data,'$.status'),substr(json_extract(data,'$.receipt.status'),1,128),substr(json_extract(data,'$.error.message'),1,256) FROM governance_records WHERE type='controller_tool_call' AND definition_id=?1 AND owner_project=?2 ORDER BY rowid DESC LIMIT 6").map_err(storage)?;
        result.calls = query
            .query_map(params![record.id, project], |row| {
                Ok(CallSummary {
                    id: row.get(0)?,
                    method: row.get(1)?,
                    status: row.get(2)?,
                    receipt_status: row.get(3)?,
                    error: row.get(4)?,
                })
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<_>>()
            .map_err(storage)?;
        result.more.calls = trim_page(&mut result.calls, 5);
    }
    let root = result
        .record
        .as_ref()
        .and_then(|r| r.data.root_instance_id.as_deref())
        .or(match &request.selector {
            ControllerSelector::Root(id) => Some(id.as_str()),
            _ => None,
        });
    if let Some(root) = root {
        let mut query=conn.prepare_cached("SELECT d.id,substr(d.name,1,128),d.revision,json_extract(d.data,'$.status'),coalesce(json_extract(d.data,'$.plan_revision_id'),''),coalesce(substr(json_extract(d.data,'$.request.operation'),1,128),''),d.rowid FROM governance_records d WHERE d.type='workflow_pending_decision' AND (?3 IS NULL OR d.rowid<?3) AND json_extract(d.data,'$.status')='pending' AND d.owner_project=?1 AND d.definition_id IN (SELECT i.id FROM governance_records i WHERE i.type='workflow_instance' AND i.owner_project=?1 AND json_extract(i.data,'$.root_instance_id')=?2) ORDER BY d.rowid DESC LIMIT 11").map_err(storage)?;
        let mut rows = query
            .query_map(params![project, root, request.decision_before], |row| {
                Ok((
                    row.get::<_, u64>(6)?,
                    RuntimeSummary {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        revision: row.get(2)?,
                        data: DecisionState {
                            status: row.get(3)?,
                            plan_revision_id: row.get(4)?,
                            operation: row.get(5)?,
                        },
                    },
                ))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        result.more.decisions = trim_page(&mut rows, 10);
        if result.more.decisions {
            result.next_decision_before = rows.last().map(|row| row.0);
        }
        result.decisions = rows.into_iter().map(|row| row.1).collect();
    }
    conn.execute_batch("RELEASE read_snapshot;")
        .map_err(storage)?;
    Ok(result)
}

pub(super) fn orchestration_history(
    pool: &ConnectionPool,
    project: &str,
    root: &str,
    before: Option<u64>,
) -> Result<Value> {
    let _span = performance::Span::new("read_model.orchestration_history");
    let conn = pool.read()?;
    conn.execute_batch("SAVEPOINT read_snapshot;")
        .map_err(storage)?;
    let found: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM governance_records
          WHERE id=?2 AND owner_project=?1 AND type='workflow_instance'
            AND coalesce(json_extract(data,'$.root_instance_id'),id)=id)",
            params![project, root],
            |r| r.get(0),
        )
        .map_err(storage)?;
    require(found, "经理历史不属于当前项目")?;
    let mut query = conn
        .prepare_cached(
            "WITH page AS MATERIALIZED (
          SELECT d.id,d.definition_id,d.name,d.created_at,d.data,d.rowid AS position
          FROM governance_records i
          CROSS JOIN governance_records d
            ON d.type='workflow_pending_decision' AND d.definition_id=i.id
          WHERE i.type='workflow_instance' AND i.owner_project=?1
            AND json_extract(i.data,'$.root_instance_id')=?2
            AND d.owner_project=?1 AND json_extract(d.data,'$.status')<>'pending'
            AND (?3 IS NULL OR d.rowid<?3)
          ORDER BY d.rowid DESC LIMIT 21
        )
        SELECT p.id,p.definition_id,p.position,p.created_at,
          coalesce(json_extract(p.data,'$.status'),''),
          substr(coalesce(json_extract(p.data,'$.request.arguments.step'),''),1,128),
          substr(json_extract(p.data,'$.request.interaction.title'),1,160),
          s.id,s.created_at,json_array_length(p.data,'$.request.interaction.materials'),
          (SELECT json_group_array(substr(json_extract(m.value,'$.label'),1,128)) FROM (
              SELECT value FROM json_each(p.data,'$.request.interaction.materials')
              WHERE type='object' LIMIT 4
           ) m),
          json_extract(p.data,'$.decided_by')
        FROM page p LEFT JOIN governance_records s ON s.id=json_extract(p.data,'$.decision_ref')
          AND s.type='workflow_human_decision' AND s.immutable=1 AND s.owner_project=?1
        ORDER BY p.position DESC",
        )
        .map_err(storage)?;
    let mut rows = query.query_map(params![project, root, before], |r| {
        let position: u64 = r.get(2)?;
        let labels: String = r.get(10)?;
        let decided_by: Option<String> = r.get(11)?;
        Ok((position, json!({
            "id": r.get::<_, String>(0)?, "instance_id": r.get::<_, String>(1)?,
            "created_at": r.get::<_, u64>(3)?, "status": r.get::<_, String>(4)?,
            "step": r.get::<_, String>(5)?, "title": r.get::<_, Option<String>>(6)?,
            "signed_decision_id": r.get::<_, Option<String>>(7)?, "signed_at": r.get::<_, Option<u64>>(8)?,
            "material_count": r.get::<_, Option<u64>>(9)?,
            "material_labels": serde_json::from_str::<Value>(&labels).unwrap_or_default(),
            "decided_by": decided_by.and_then(|by| serde_json::from_str::<Value>(&by).ok()),
        })))
    }).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;
    let more = trim_page(&mut rows, 20);
    let next = more.then(|| rows.last().map(|r| r.0)).flatten();
    let records: Vec<_> = rows.into_iter().map(|r| r.1).collect();
    drop(query);
    conn.execute_batch("RELEASE read_snapshot;")
        .map_err(storage)?;
    Ok(json!({"records":records, "next_decision_before":next}))
}

pub(super) fn orchestration_history_member(
    pool: &ConnectionPool,
    project: &str,
    root: &str,
    id: &str,
) -> Result<bool> {
    let conn = pool.read()?;
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM governance_records d
          JOIN governance_records i ON i.id=d.definition_id AND i.type='workflow_instance'
          WHERE d.id=?3 AND d.type='workflow_pending_decision' AND d.owner_project=?1
            AND i.owner_project=?1 AND json_extract(i.data,'$.root_instance_id')=?2
            AND json_extract(d.data,'$.status')<>'pending')",
        params![project, root, id],
        |r| r.get(0),
    )
    .map_err(storage)
}

pub(super) fn driver(
    pool: &ConnectionPool,
    project: &str,
    id: &str,
) -> Result<WorkflowDriverSummary> {
    let _span = performance::Span::new("read_model.driver");
    let conn = pool.scoped_read(crate::resource_commits::owners::ReadScope::Tree(id))?;
    conn.execute_batch("SAVEPOINT read_snapshot;")
        .map_err(storage)?;
    let (revision,root):(u64,String)=conn.query_row("SELECT revision,coalesce(json_extract(data,'$.root_instance_id'),id) FROM governance_records WHERE id=?1 AND type='workflow_instance' AND owner_project=?2",params![id,project],|row|Ok((row.get(0)?,row.get(1)?))).optional().map_err(storage)?.ok_or_else(||err("not_found","工作流不属于本次请求的项目"))?;
    let mut driver=conn.query_row("SELECT id,substr(name,1,128),revision,json_extract(data,'$.mode'),json_extract(data,'$.epoch'),substr(coalesce(json_extract(data,'$.reason.message'),json_extract(data,'$.reason'),''),1,256),length(coalesce(json_extract(data,'$.reason.message'),json_extract(data,'$.reason'),''))>256 FROM governance_records WHERE type='workflow_driver' AND definition_id=?1 AND owner_project=?2 ORDER BY rowid DESC LIMIT 1",params![root,project],|row|Ok(RuntimeSummary {id:row.get(0)?,name:row.get(1)?,revision:row.get(2)?,data:DriverState {mode:row.get(3)?,epoch:row.get(4)?,reason:row.get(5)?,reason_truncated:row.get(6)?}})).optional().map_err(storage)?;
    let mut waiting = {
        let mut query=conn.prepare_cached("SELECT h.instance_id,json_extract(h.record,'$.data.owner_id'),s.execution_id,substr(json_extract(s.data,'$.step'),1,128),substr(coalesce(json_extract(s.data,'$.path'),''),1,256),json_extract(s.data,'$.status'),substr(coalesce(json_extract(s.data,'$.reason'),''),1,256),(coalesce(json_extract(s.data,'$.reason_truncated'),0) OR length(coalesce(json_extract(s.data,'$.reason'),''))>256),NULL,NULL,json_extract(h.record,'$.revision'),coalesce(json_extract(h.record,'$.data.active_plan_revision_id'),''),coalesce(json_extract(h.record,'$.data.control_version'),0),s.step_revision,json_extract(s.data,'$.failure_code') FROM workflow_display_headers h JOIN workflow_display_steps s ON s.instance_id=h.instance_id WHERE json_extract(h.record,'$.data.project_id')=?1 AND json_extract(h.record,'$.data.root_instance_id')=?2 AND coalesce(json_extract(h.record,'$.data.status'),'') NOT IN ('completed','cancelled') AND json_extract(s.data,'$.status') IN ('waiting_input','waiting_confirmation','awaiting_acceptance','failed','needs_reconciliation') ORDER BY h.instance_id,json_extract(s.data,'$.path'),s.execution_id LIMIT 21").map_err(storage)?;
        query
            .query_map(params![project, root], |row| {
                Ok(WaitingStep {
                    revision: row.get(10)?,
                    plan_revision_id: row.get(11)?,
                    control_version: row.get(12)?,
                    step_revision: row.get(13)?,
                    feature_id: row.get(8)?,
                    task_id: row.get(9)?,
                    instance_id: row.get(0)?,
                    owner_id: row.get(1)?,
                    execution_id: row.get(2)?,
                    step: row.get(3)?,
                    path: row.get(4)?,
                    status: row.get(5)?,
                    reason: row.get(6)?,
                    reason_truncated: row.get(7)?,
                    failure_code: row.get(14)?,
                })
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?
    };
    if let Some(driver) = &mut driver {
        hide_encoded_reason(&mut driver.data.reason, &mut driver.data.reason_truncated);
    }
    for row in &mut waiting {
        hide_encoded_reason(&mut row.reason, &mut row.reason_truncated);
    }
    let workflow_approval_pending: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM workflow_display_steps s JOIN workflow_display_headers h ON h.instance_id=s.instance_id WHERE json_extract(h.record,'$.data.root_instance_id')=?1 AND (json_extract(s.data,'$.status')='waiting_confirmation' OR (json_extract(s.data,'$.status')='awaiting_acceptance' AND EXISTS(SELECT 1 FROM governance_records r WHERE r.type='workflow_rule_hint' AND r.definition_id=s.execution_id AND json_extract(r.data,'$.satisfied')=0))))",[&root],|r|r.get(0)).map_err(storage)?;
    let (runtime_approval_pending, runtime_question_pending) = conn
        .query_row(
            "SELECT COALESCE(MAX(a.kind='tool_approval'),0), COALESCE(MAX(a.kind='agent_question'),0)
             FROM interactions a WHERE a.status='pending' AND a.turn_id IN (
               SELECT json_extract(s.data,'$.turn_id') FROM workflow_display_steps s
               JOIN workflow_display_headers h ON h.instance_id=s.instance_id
               WHERE json_extract(h.record,'$.data.root_instance_id')=?1
             )",
            [&root],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(storage)?;
    let waiting_more = trim_page(&mut waiting, 20);
    let cursor = cursor(&conn)?;
    conn.execute_batch("RELEASE read_snapshot;")
        .map_err(storage)?;
    Ok(WorkflowDriverSummary {
        project_id: project.into(),
        cursor,
        root_instance_id: root,
        instance_revision: revision,
        driver,
        waiting,
        waiting_more,
        runtime_approval_pending,
        runtime_question_pending,
        workflow_approval_pending,
        observed_only: true,
    })
}

pub(super) fn decision(pool: &ConnectionPool, project: &str, id: &str) -> Result<DecisionDetail> {
    let _span = performance::Span::new("read_model.decision_detail");
    let conn = pool.read()?;
    conn.query_row(
        "SELECT id,name,revision,json_extract(data,'$.status'),coalesce(json_extract(data,'$.plan_revision_id'),''),json_extract(data,'$.request') FROM governance_records WHERE type='workflow_pending_decision' AND id=?1 AND owner_project=?2",
        params![id,project],
        |row| Ok(RuntimeSummary {
            id: row.get(0)?, name: row.get(1)?, revision: row.get(2)?,
            data: DecisionRequest {
                status: row.get(3)?, plan_revision_id: row.get(4)?, request_json: row.get(5)?,
            },
        }),
    ).optional().map_err(storage)?.ok_or_else(||err("not_found","待决定请求不属于本次项目"))
}

pub(super) fn decision_context(
    pool: &ConnectionPool,
    project: &str,
    instance: &str,
    execution: Option<&str>,
) -> Result<DecisionContext> {
    let _span = performance::Span::new("read_model.decision_context");
    let conn = pool.read()?;
    conn.execute_batch("SAVEPOINT read_snapshot;")
        .map_err(storage)?;
    let header = |id: &str| -> Result<(String, Option<String>, String, u64)> {
        conn.query_row(
            "SELECT json_extract(data,'$.active_plan_revision_id'),json_extract(data,'$.parent_execution_id'),coalesce(json_extract(data,'$.root_instance_id'),id),coalesce(json_extract(data,'$.control_version'),0) FROM governance_records WHERE id=?1 AND type='workflow_instance' AND owner_project=?2 AND coalesce(json_extract(data,'$.project_id'),?2)=?2",
            params![id, project],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(storage)?
        .ok_or_else(|| err("not_found", "审批流程不属于当前项目"))
    };
    let (active_plan_revision_id, mut parent, root, control_version) = header(instance)?;
    let execution = execution
        .map(|id| {
            conn.query_row(
                "SELECT json_object('revision',step_revision,'status',json_extract(data,'$.status'),'input_digest',json_extract(data,'$.input_digest'),'outputs',json(coalesce(data->'$.outputs','{}'))) FROM workflow_display_steps WHERE instance_id=?1 AND execution_id=?2",
                params![instance, id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(storage)?
            .map(|value| serde_json::from_str(&value).map_err(storage))
            .transpose()
        })
        .transpose()?
        .flatten();
    let mut ancestor_instance_ids = Vec::new();
    while let Some(execution) = parent {
        let mut query = conn.prepare_cached("SELECT json_extract(v.resource_id,'$[0]') FROM resource_versions v JOIN governance_records i ON i.id=json_extract(v.resource_id,'$[0]') AND i.type='workflow_instance' AND i.owner_project=?2 WHERE v.kind='workflow_step_authority' AND json_extract(v.resource_id,'$[1]')=?1 LIMIT 2").map_err(storage)?;
        let ids = query
            .query_map(params![execution, project], |row| row.get::<_, String>(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        require(ids.len() == 1, "审批祖先执行缺失或存在歧义")?;
        let id = &ids[0];
        require(
            id != instance && !ancestor_instance_ids.contains(id),
            "审批流程祖先循环",
        )?;
        let (_, next, actual_root, _) = header(id)?;
        require(actual_root == root, "审批流程祖先不属于同一根")?;
        ancestor_instance_ids.push(id.clone());
        parent = next;
    }
    conn.execute_batch("RELEASE read_snapshot;")
        .map_err(storage)?;
    Ok(DecisionContext {
        active_plan_revision_id,
        control_version,
        execution,
        ancestor_instance_ids,
    })
}

pub(super) fn management(
    pool: &ConnectionPool,
    project: &str,
    id: &str,
    child_offset: u64,
) -> Result<WorkflowManagementSummary> {
    let _span = performance::Span::new("read_model.workflow_management");
    let conn = pool.scoped_read(crate::resource_commits::owners::ReadScope::Tree(id))?;
    conn.execute_batch("SAVEPOINT read_snapshot;")
        .map_err(storage)?;
    let record=conn.query_row(
        "SELECT id,substr(name,1,128),revision,json_extract(data,'$.owner_id'),coalesce(json_extract(data,'$.root_instance_id'),id),json_extract(data,'$.parent_execution_id'),json_extract(data,'$.workflow_ref'),json_extract(data,'$.active_plan_revision_id'),coalesce(json_extract(data,'$.control_version'),0),json_extract(data,'$.status'),coalesce(json_extract(data,'$.paused'),0),coalesce(json_extract(data,'$.cancel_requested'),0),json_extract(data,'$.plan.standard_ref'),json_extract(data,'$.plan.harness_permission_ref'),CASE WHEN length(coalesce(json_extract(data,'$.role_agent_bindings'),'{}'))<=8192 THEN coalesce(json_extract(data,'$.role_agent_bindings'),'{}') ELSE '{}' END,length(coalesce(json_extract(data,'$.role_agent_bindings'),'{}'))>8192 FROM governance_records WHERE id=?1 AND type='workflow_instance' AND owner_project=?2 AND coalesce(json_extract(data,'$.project_id'),?3)=?3",
        params![id,project,project],|row| {
            let bindings:String=row.get(14)?;
            Ok(RuntimeSummary {id:row.get(0)?,name:row.get(1)?,revision:row.get(2)?,data:InstanceManagementState {
                project_id:project.into(),owner_id:row.get(3)?,root_instance_id:row.get(4)?,parent_execution_id:row.get(5)?,workflow_ref:row.get(6)?,active_plan_revision_id:row.get(7)?,control_version:row.get(8)?,status:row.get(9)?,paused:row.get(10)?,cancel_requested:row.get(11)?,plan:PlanSelectionSummary {standard_ref:row.get(12)?,harness_permission_ref:row.get(13)?},
                role_agent_bindings:serde_json::from_str(&bindings).map_err(|error|rusqlite::Error::FromSqlConversionFailure(14,rusqlite::types::Type::Text,Box::new(error)))?,configuration_truncated:row.get(15)?,
            }})
        }).optional().map_err(storage)?.ok_or_else(||err("not_found","工作流不属于本次请求的项目"))?;
    let mut children = {
        let mut query=conn.prepare_cached("SELECT c.id,substr(c.name,1,128),c.revision,json_extract(c.data,'$.owner_id'),coalesce(json_extract(c.data,'$.status'),'queued'),0 FROM governance_records c WHERE c.type='workflow_instance' AND c.owner_project=?1 AND coalesce(json_extract(c.data,'$.project_id'),?4)=?4 AND json_extract(c.data,'$.parent_execution_id') IN (SELECT json_extract(s.value,'$.id') FROM governance_records p,json_each(p.data,'$.steps') s WHERE p.id=?2 AND p.type='workflow_instance' AND p.owner_project=?1) ORDER BY c.rowid LIMIT 21 OFFSET ?3").map_err(storage)?;
        query
            .query_map(params![project, id, child_offset, project], |row| {
                Ok(WorkflowChildSummary {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    revision: row.get(2)?,
                    owner_id: row.get(3)?,
                    status: row.get(4)?,
                    dependency_wait_count: row.get(5)?,
                    delivery: None,
                })
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?
    };
    let children_more = trim_page(&mut children, 20);
    let delivery = None;
    let mut child_slots = Vec::new();
    {
        let mut query=conn.prepare_cached("SELECT g.definition_id,json_extract(g.data,'$.max_concurrency'),(SELECT count(*) FROM json_each(g.data,'$.children') members JOIN governance_records c ON c.id=members.value AND c.type='workflow_instance' AND c.owner_project=?1 WHERE json_extract(c.data,'$.status') IN ('running','needs_reconciliation')) FROM governance_records g WHERE g.type='workflow_children' AND g.owner_project=?1 AND g.definition_id IN (SELECT json_extract(s.value,'$.id') FROM governance_records p,json_each(p.data,'$.steps') s WHERE p.id=?2 AND p.type='workflow_instance' AND p.owner_project=?1) ORDER BY g.rowid LIMIT 20").map_err(storage)?;
        for row in query
            .query_map(params![project, id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, u64>(2)?,
                ))
            })
            .map_err(storage)?
        {
            let (execution_id, limit, active) = row.map_err(storage)?;
            child_slots.push(WorkflowChildSlots {
                execution_id,
                limit,
                active,
                available: limit.saturating_sub(active),
            });
        }
    }

    let has_history: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_plan_revision' AND owner_project=?1 AND json_extract(data,'$.instance_id')=?2 AND json_extract(data,'$.parent_revision_id') IS NOT NULL) OR EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_execution_history' AND owner_project=?1 AND json_extract(data,'$.workflow_instance_id')=?2 AND json_extract(data,'$.status')<>'queued') OR EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_change' AND definition_id=?2 AND owner_project=?1 AND json_extract(data,'$.status')<>'applied')",
            params![project, id],
            |row| row.get(0),
        )
        .map_err(storage)?;
    let cursor = cursor(&conn)?;
    conn.execute_batch("RELEASE read_snapshot;")
        .map_err(storage)?;
    Ok(WorkflowManagementSummary {
        project_id: project.into(),
        cursor,
        record,
        children,
        children_more,
        next_child_offset: children_more.then_some(child_offset + 20),
        observed_only: true,
        delivery,
        child_slots,
        has_history,
    })
}

fn step_counts(row: &rusqlite::Row<'_>, start: usize) -> rusqlite::Result<WorkflowStepCounts> {
    Ok(WorkflowStepCounts {
        total: row.get(start)?,
        completed: row.get(start + 1)?,
        running: row.get(start + 2)?,
        waiting: row.get(start + 3)?,
        failed: row.get(start + 4)?,
        skipped: row.get(start + 5)?,
    })
}

pub(super) fn progress(
    pool: &ConnectionPool,
    project: &str,
    id: &str,
    stage_offset: u64,
) -> Result<WorkflowProgress> {
    let _span = performance::Span::new("read_model.workflow_progress");
    let conn = pool.scoped_read(crate::resource_commits::owners::ReadScope::Progress(id))?;
    conn.execute_batch("SAVEPOINT read_snapshot;")
        .map_err(storage)?;
    let mut record=conn.query_row(
        "SELECT id,substr(name,1,128),revision,json_extract(data,'$.owner_id'),coalesce(json_extract(data,'$.root_instance_id'),id),json_extract(data,'$.status'),coalesce(json_extract(data,'$.paused'),0),coalesce(json_extract(data,'$.cancel_requested'),0) FROM governance_records WHERE id=?1 AND type='workflow_instance' AND owner_project=?2 AND coalesce(json_extract(data,'$.project_id'),?2)=?2",
        params![id,project],|row|Ok(RuntimeSummary {id:row.get(0)?,name:row.get(1)?,revision:row.get(2)?,data:WorkflowProgressState {owner_id:row.get(3)?,root_instance_id:row.get(4)?,status:row.get(5)?,paused:row.get(6)?,cancel_requested:row.get(7)?}})
    ).optional().map_err(storage)?.ok_or_else(||err("not_found","工作流不属于本次请求的项目"))?;
    let rollup = if pool.owners().is_some() {
        conn.cached_row("SELECT revision,counts FROM owner_rollup WHERE instance=?1 AND EXISTS(SELECT 1 FROM workflow_display_headers h WHERE h.instance_id=?1 AND h.record->>'$.data.project_id'=?2)",params![id,project],|r|Ok((r.get::<_,u64>(0)?,r.get::<_,String>(1)?))).optional().map_err(storage)?
    } else {
        None
    };
    let mut groups = None;
    if let Some((revision, raw)) = rollup {
        record.revision = revision;
        let v: Value = serde_json::from_str(&raw).map_err(storage)?;
        // Output records carry an independent skipped marker. In that case
        // the original joins are required, even if the execution is unchanged.
        if v["outputs"] == 0 {
            groups = Some(v["groups"].to_string());
        }
    }
    let counts = if let Some(groups) = &groups {
        conn.cached_row("SELECT sum(n),sum(n*(s='completed'))+0,sum(n*(s='running'))+0,sum(n*(s IN ('waiting_input','waiting_confirmation','awaiting_acceptance')))+0,sum(n*(s IN ('failed','needs_reconciliation')))+0,sum(n*(s='skipped'))+0 FROM (SELECT value->>1 s,value->>3 n FROM json_each(?))",[groups],|r|step_counts(r,0)).map_err(storage)?
    } else {
        conn.query_row(
        "SELECT count(*),coalesce(sum(json_extract(s.data,'$.status')='completed' AND coalesce(json_extract(o.data,'$.value.skipped'),0)=0),0),coalesce(sum(json_extract(s.data,'$.status')='running'),0),coalesce(sum(json_extract(s.data,'$.status') IN ('waiting_input','waiting_confirmation','awaiting_acceptance')),0),coalesce(sum(json_extract(s.data,'$.status') IN ('failed','needs_reconciliation')),0),coalesce(sum(json_extract(s.data,'$.status')='skipped' OR (json_extract(s.data,'$.status')='completed' AND json_extract(o.data,'$.value.skipped')=1)),0) FROM workflow_display_steps s LEFT JOIN governance_records o ON o.id=json_extract(s.data,'$.outputs.result') AND o.owner_project=?2 AND o.type='workflow_output' AND json_extract(o.data,'$.execution_id')=s.execution_id WHERE s.instance_id=?1 AND EXISTS(SELECT 1 FROM workflow_display_headers h WHERE h.instance_id=s.instance_id AND json_extract(h.record,'$.data.project_id')=?2)",params![id,project],|row|step_counts(row,0)
    ).map_err(storage)?
    };
    // The packed plan names its exact immutable workflow source. Never compile
    // it, follow today's head/default, or reconstruct unrelated engineering rows.
    let source_exists:bool=conn.query_row(
        "SELECT json_type(i.data,'$.plan.document')='object' OR EXISTS(SELECT 1 FROM source_definitions w WHERE w.type='workflow' AND w.reference=coalesce(json_extract(i.data,'$.plan.workflow_ref'),json_extract(i.data,'$.workflow_ref'))) FROM governance_records i WHERE i.id=?1",[id],|row|row.get::<_,Option<bool>>(0)
    ).map_err(storage)?.unwrap_or(false);
    require(
        source_exists,
        "冻结工作流源缺失，不能以当前默认替换阶段进度",
    )?;
    let mut stages = if let Some(groups) = groups {
        let mut q=conn.prepare_cached(
        "WITH labels AS (SELECT s.key pos,s.value->>'$.key' stage,substr(s.value->>'$.name',1,128) name
          FROM workflow_display_headers h LEFT JOIN source_definitions w ON w.type='workflow' AND w.reference=coalesce(h.record->>'$.data.plan.workflow_ref',h.record->>'$.data.workflow_ref'),
          json_each(coalesce(h.record->'$.data.plan.document',w.data),'$.stages') s WHERE h.instance_id=?1),
        totals AS (SELECT value->>0 stage,value->>1 s,value->>3 n FROM json_each(?2))
        SELECT l.stage,l.name,coalesce(sum(n),0),coalesce(sum(n*(s='completed')),0),coalesce(sum(n*(s='running')),0),
        coalesce(sum(n*(s IN ('waiting_input','waiting_confirmation','awaiting_acceptance'))),0),coalesce(sum(n*(s IN ('failed','needs_reconciliation'))),0),coalesce(sum(n*(s='skipped')),0)
        FROM labels l LEFT JOIN totals t ON l.stage=t.stage GROUP BY l.pos ORDER BY l.pos LIMIT 21 OFFSET ?3").map_err(storage)?;
        q.query_map(params![id, groups, stage_offset], |r| {
            Ok(WorkflowStageProgress {
                key: r.get(0)?,
                name: r.get(1)?,
                counts: step_counts(r, 2)?,
            })
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?
    } else {
        let mut statement=conn.prepare_cached(
            "WITH instance AS MATERIALIZED (SELECT h.instance_id,coalesce(json_extract(h.record,'$.data.plan.document'),w.data) AS document FROM workflow_display_headers h LEFT JOIN source_definitions w ON w.type='workflow' AND w.reference=coalesce(json_extract(h.record,'$.data.plan.workflow_ref'),json_extract(h.record,'$.data.workflow_ref')) WHERE h.instance_id=?1 AND json_extract(h.record,'$.data.project_id')=?2), definitions AS MATERIALIZED (SELECT json_extract(d.value,'$.key') AS step,json_extract(d.value,'$.stage') AS stage FROM instance,json_each(instance.document,'$.steps') d), labels AS MATERIALIZED (SELECT s.key AS position,json_extract(s.value,'$.key') AS stage,substr(json_extract(s.value,'$.name'),1,128) AS name FROM instance,json_each(instance.document,'$.stages') s), progress AS MATERIALIZED (SELECT d.stage,count(*) AS total,sum(json_extract(e.data,'$.status')='completed' AND coalesce(json_extract(o.data,'$.value.skipped'),0)=0) AS completed,sum(json_extract(e.data,'$.status')='running') AS running,sum(json_extract(e.data,'$.status') IN ('waiting_input','waiting_confirmation','awaiting_acceptance')) AS waiting,sum(json_extract(e.data,'$.status') IN ('failed','needs_reconciliation')) AS failed,sum(json_extract(e.data,'$.status')='skipped' OR (json_extract(e.data,'$.status')='completed' AND coalesce(json_extract(o.data,'$.value.skipped'),0)=1)) AS skipped FROM instance JOIN workflow_display_steps e ON e.instance_id=instance.instance_id LEFT JOIN governance_records o ON o.id=json_extract(e.data,'$.outputs.result') AND o.owner_project=?2 AND o.type='workflow_output' AND json_extract(o.data,'$.execution_id')=e.execution_id JOIN definitions d ON d.step=json_extract(e.data,'$.step') GROUP BY d.stage) SELECT l.stage,l.name,coalesce(p.total,0),coalesce(p.completed,0),coalesce(p.running,0),coalesce(p.waiting,0),coalesce(p.failed,0),coalesce(p.skipped,0) FROM labels l LEFT JOIN progress p ON p.stage=l.stage ORDER BY l.position LIMIT 21 OFFSET ?3"
        ).map_err(storage)?;
        statement
            .query_map(params![id, project, stage_offset], |row| {
                Ok(WorkflowStageProgress {
                    key: row.get(0)?,
                    name: row.get(1)?,
                    counts: step_counts(row, 2)?,
                })
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?
    };
    let more = trim_page(&mut stages, 20);
    let result = WorkflowProgress {
        project_id: project.into(),
        cursor: cursor(&conn)?,
        record,
        counts,
        stages,
        next_stage_offset: more.then_some(stage_offset + 20),
        observed_only: true,
    };
    require(
        serde_json::to_vec(&result).map_err(storage)?.len() <= 64 * 1024,
        "阶段进度摘要超过 64 KiB",
    )?;
    conn.execute_batch("RELEASE read_snapshot;")
        .map_err(storage)?;
    Ok(result)
}
