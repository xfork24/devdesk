//! Finite scheduling hints. Dispatch still checks authoritative domain facts.
use crate::*;
use devdesk_core::read_models::SchedulingHints;

pub(super) const RUNNABLE_OPERATION: &str = "status IN ('prepared','dispatched','observed')
    OR (status='needs_reconciliation' AND (reason='reconcile_requested'
        OR (json_extract(action,'$.kind')='connect' AND reason='原物理观察已保留，原业务接纳版本冲突')))";

pub(super) fn domain_project_activity(conn: &Connection, project: &str) -> Result<Value> {
    let sql = format!(
        "WITH roots AS (
            SELECT json_extract(data,'$.status') AS status,
                   json_extract(data,'$.cancel_requested') AS cancel_requested
                FROM governance_records
                WHERE type='workflow_instance' AND json_extract(data,'$.project_id')=?1
                  AND json_extract(data,'$.parent_execution_id') IS NULL
                  AND json_extract(data,'$.status') NOT IN ('completed','cancelled')
        )
        SELECT
            EXISTS(SELECT 1 FROM roots),
            EXISTS(SELECT 1 FROM roots WHERE status!='needs_reconciliation' OR cancel_requested IS NOT 1),
            EXISTS(SELECT 1 FROM repository_operations
                WHERE project_id=?1 AND ({RUNNABLE_OPERATION}
                    OR (status='needs_reconciliation' AND json_extract(action,'$.kind') IS NOT 'connect'))),
            EXISTS(SELECT 1 FROM repository_operations WHERE project_id=?1
                AND status='needs_reconciliation' AND json_extract(action,'$.kind')='connect')"
    );
    let (open_workflow, blocking_workflow, pending_repository, connection_review) = conn
        .query_row(&sql, [project], |row| {
            Ok((
                row.get::<_, bool>(0)?,
                row.get::<_, bool>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, bool>(3)?,
            ))
        })
        .map_err(storage)?;
    let active_when_removed = open_workflow || pending_repository;
    let package_change_blocked = pending_repository
        || blocking_workflow
        || (open_workflow && cancelled_workflow_has_pending_work(conn, project)?);
    Ok(json!({
        "active": active_when_removed || connection_review,
        "active_when_removed": active_when_removed,
        "package_change_blocked": package_change_blocked,
        "connection_review": connection_review
    }))
}

fn cancelled_workflow_has_pending_work(conn: &Connection, project: &str) -> Result<bool> {
    if crate::runtime_queries::domain_workflow_running(conn, project)? {
        return Ok(true);
    }
    conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM governance_records i, json_each(i.data,'$.steps') s
            WHERE i.type='workflow_instance' AND i.owner_project=?1
              AND json_extract(i.data,'$.status') NOT IN ('completed','cancelled','skipped')
              AND json_extract(s.value,'$.status') IN
                  ('queued','waiting_input','waiting_confirmation','awaiting_acceptance','failed')
        ) OR EXISTS(
            SELECT 1 FROM governance_records s
            WHERE s.owner_project=?1 AND s.type IN ('configured_session','controller_session')
              AND (EXISTS(SELECT 1 FROM executions e WHERE e.session_id=s.definition_id AND e.writer_revoked=0)
                OR EXISTS(SELECT 1 FROM turns t WHERE t.project_id=?1 AND t.session_id=s.definition_id
                           AND t.status IN ('queued','dispatching','running','waiting_interaction')))
        ) OR EXISTS(
            SELECT 1 FROM governance_records w
            WHERE w.owner_project=?1 AND (
                (w.type IN ('platform_call','tool_call') AND json_extract(w.data,'$.status') IN ('prepared','running'))
                OR (w.type IN ('workflow_intent','controller_tool_call') AND json_extract(w.data,'$.status')='prepared')
                OR (w.type='workflow_change' AND json_extract(w.data,'$.status') IN ('prepared','waiting_quiescence'))
                OR (w.type='workflow_reconciliation' AND json_extract(w.data,'$.status') IN ('prepared','inspecting','retry_ready'))
                OR (w.type='platform_workspace_fence' AND json_extract(w.data,'$.status')='active')
            )
        )",
        [project],
        |row| row.get(0),
    )
    .map_err(storage)
}
const RUNNING: &str = "SELECT count(*) FROM turns t WHERE t.status NOT IN ('queued','completed','failed','cancelled') AND EXISTS(SELECT 1 FROM executions e WHERE e.session_id=t.session_id AND e.writer_revoked=0)";
pub(super) fn running(conn: &Connection) -> Result<usize> {
    conn.query_row(RUNNING, [], |row| row.get(0))
        .map_err(storage)
}
pub(super) fn pending(conn: &Connection) -> Result<bool> {
    stages(conn, &runtime_queries::utc_clock()).map(|stages| !stages.is_empty())
}
fn stages(
    conn: &Connection,
    clock: &ExecutionClockAnchor,
) -> Result<Vec<devdesk_core::SchedulingStage>> {
    use devdesk_core::SchedulingStage as S;
    let segments = runtime_queries::segments_pending_sql();
    let drivers = format!(
        "EXISTS(SELECT 1 FROM governance_records c WHERE c.type='workflow_driver' AND json_extract(c.data,'$.mode')='rust' AND {})",
        runtime_queries::DRIVER_WORK_PENDING,
    );
    let repositories = format!(
        "EXISTS(SELECT 1 FROM repository_operations WHERE {}) OR EXISTS(
            SELECT 1 FROM governance_records w
            JOIN projects p ON p.id=json_extract(w.data,'$.project_id')
            WHERE w.type='workflow_instance'
              AND json_extract(w.data,'$.status') NOT IN ('completed','failed','cancelled')
              AND json_extract(w.data,'$.owner_id')!=p.id
              AND p.workspace_definition IS NOT NULL
              AND NOT EXISTS(SELECT 1 FROM repository_worktrees rw
                  WHERE rw.project_id=p.id AND rw.owner_id=json_extract(w.data,'$.owner_id'))
              AND NOT EXISTS(SELECT 1 FROM repository_operations o
                  WHERE json_extract(o.action,'$.kind')='create_worktree'
                    AND json_extract(o.action,'$.owner')=json_extract(w.data,'$.owner_id')))",
        RUNNABLE_OPERATION,
    );
    let work = &[
        (
            S::Conversations,
            "EXISTS(SELECT 1 FROM turns WHERE status NOT IN ('completed','failed','cancelled')) OR EXISTS(SELECT 1 FROM governance_records WHERE (type IN ('provider_poll_pending','provider_tool_intent','conversation_capture_intent','captured_experience_intent','sealed_command_intent') AND json_extract(data,'$.status') IN ('prepared','capturing','captured')) OR (type='worker_cleanup_work' AND json_extract(data,'$.status')='pending') OR (type='worker_cleanup_intent' AND json_extract(data,'$.status')='prepared'))",
        ),
        (
            S::Workflows,
            "EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_intent' AND json_extract(data,'$.status')='prepared') OR EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_reconciliation' AND json_extract(data,'$.status') IN ('prepared','inspecting','retry_ready'))",
        ),
        (
            S::Controllers,
            "EXISTS(SELECT 1 FROM governance_records WHERE type='controller_reply_work' AND json_extract(data,'$.status')='pending')",
        ),
        (
            S::Tools,
            "EXISTS(SELECT 1 FROM governance_records WHERE type='tool_call' AND (json_extract(data,'$.status') IN ('prepared','dispatched','needs_reconciliation') OR (coalesce(json_extract(data,'$.reply_sent'),0)=0 AND json_extract(data,'$.invocation.session_id') IS NOT NULL)))",
        ),
        (
            S::Platform,
            "EXISTS(SELECT 1 FROM governance_records WHERE (type IN ('platform_call','platform_test_cleanup','agent_context_call') AND json_extract(data,'$.status') IN ('prepared','running')) OR (type='platform_reply_work' AND json_extract(data,'$.status')='pending'))",
        ),
        (S::Repositories, repositories.as_str()),
        (
            S::PlanChanges,
            "EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_change' AND json_extract(data,'$.status') IN ('prepared','waiting_quiescence'))",
        ),
        (S::Segments, segments.as_str()),
        (S::Drivers, drivers.as_str()),
    ];
    let sql = format!(
        "SELECT {}",
        work.iter()
            .map(|(_, sql)| format!("({sql})"))
            .collect::<Vec<_>>()
            .join(",")
    );
    let mut ready = conn
        .query_row(&sql, [], |row| {
            work.iter()
                .enumerate()
                .filter_map(|(n, (stage, _))| match row.get::<_, bool>(n) {
                    Ok(true) => Some(Ok(*stage)),
                    Ok(false) => None,
                    Err(e) => Some(Err(e)),
                })
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(storage)?;
    if !ready.contains(&S::Workflows) && runtime_queries::workflow_observations(conn, clock)? {
        ready.push(S::Workflows);
    }
    if !ready.contains(&S::Controllers)
        && (runtime_queries::controllers(conn)? || runtime_queries::controller_calls_pending(conn)?)
    {
        ready.push(S::Controllers);
    }
    Ok(ready)
}
pub(super) fn hints(conn: &Connection) -> Result<SchedulingHints> {
    hints_at(conn, &runtime_queries::utc_clock())
}
pub(super) fn hints_at(conn: &Connection, clock: &ExecutionClockAnchor) -> Result<SchedulingHints> {
    let _span = performance::Span::new("read_model.scheduling_hints");
    let tx = conn.unchecked_transaction().map_err(storage)?;
    let live = tx
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM projects WHERE execution_mode!='live')",
            [],
            |row| row.get(0),
        )
        .map_err(storage)?;
    let running_conversations = running(&tx)?;
    let stages = stages(&tx, clock)?;
    tx.commit().map_err(storage)?;
    let pending = !stages.is_empty();
    Ok(SchedulingHints {
        stages,
        pending,
        live,
        running_conversations,
    })
}
