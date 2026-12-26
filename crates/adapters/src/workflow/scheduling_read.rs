//! Finite scheduling hints. Dispatch still checks authoritative domain facts.
use crate::step_facts::StepFactsMemo;
use crate::*;
use devdesk_core::read_models::SchedulingHints;

pub(super) fn domain_project_activity(conn: &Connection, project: &str) -> Result<Value> {
    let sql = "WITH roots AS (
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
            EXISTS(SELECT 1 FROM extension_operations WHERE project_id=?1 AND blocking=1),
            EXISTS(SELECT 1 FROM extension_operations WHERE project_id=?1 AND review_required=1)";
    let (open_workflow, blocking_workflow, pending_extension, connection_review) = conn
        .query_row(sql, [project], |row| {
            Ok((
                row.get::<_, bool>(0)?,
                row.get::<_, bool>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, bool>(3)?,
            ))
        })
        .map_err(storage)?;
    let active_when_removed = open_workflow || pending_extension;
    let package_change_blocked = pending_extension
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
    conn.cached_row(RUNNING, [], |row| row.get(0))
        .map_err(storage)
}
pub(super) fn pending(conn: &Connection) -> Result<bool> {
    stages(
        conn,
        &runtime_queries::utc_clock(),
        &StepFactsMemo::default(),
    )
    .map(|stages| !stages.is_empty())
}
fn stages(
    conn: &Connection,
    clock: &ExecutionClockAnchor,
    memo: &StepFactsMemo,
) -> Result<Vec<devdesk_core::SchedulingStage>> {
    use devdesk_core::SchedulingStage as S;
    let segments = runtime_queries::segments_pending_sql();
    let drivers = format!(
        "EXISTS(SELECT 1 FROM governance_records c WHERE c.type='workflow_driver' AND json_extract(c.data,'$.mode')='rust' AND {})",
        runtime_queries::DRIVER_WORK_PENDING,
    );
    let extensions = "EXISTS(SELECT 1 FROM extension_operations WHERE runnable=1)
         OR EXISTS(SELECT 1 FROM governance_records w
            JOIN extension_resources template ON template.project_id=w.owner_project AND template.affects_catalog=1
            WHERE w.type='workflow_instance'
              AND json_extract(w.data,'$.status') NOT IN ('completed','failed','cancelled')
              AND json_extract(w.data,'$.owner_id')!=template.project_id
              AND NOT EXISTS(SELECT 1 FROM extension_resources r WHERE r.project_id=template.project_id
                  AND r.extension_id=template.extension_id AND r.resource_type=template.resource_type AND r.owner_id=json_extract(w.data,'$.owner_id'))
              AND NOT EXISTS(SELECT 1 FROM extension_operations o WHERE o.project_id=template.project_id
                  AND o.extension_id=template.extension_id AND o.owner_id=json_extract(w.data,'$.owner_id')))";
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
            "EXISTS(SELECT 1 FROM governance_records WHERE (type IN ('platform_call','platform_test_cleanup','agent_context_call') AND json_extract(data,'$.status') IN ('prepared','running')) OR (type='agent_channel' AND json_extract(data,'$.status')='queued') OR (type='platform_reply_work' AND json_extract(data,'$.status')='pending'))",
        ),
        (S::Extensions, extensions),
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
        .cached_row(&sql, [], |row| {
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
    if !ready.contains(&S::Workflows) && runtime_queries::workflow_observations(conn, clock, memo)?
    {
        ready.push(S::Workflows);
    }
    if !ready.contains(&S::Controllers)
        && (runtime_queries::controllers(conn, clock)?
            || runtime_queries::controller_calls_pending(conn)?)
    {
        ready.push(S::Controllers);
    }
    if !ready.contains(&S::Extensions) && devdesk_core::extension_spi::has_periodic_extension_tick()
    {
        ready.push(S::Extensions);
    }
    Ok(ready)
}
pub(super) fn hints_at(
    conn: &Connection,
    clock: &ExecutionClockAnchor,
    memo: &StepFactsMemo,
) -> Result<SchedulingHints> {
    let _span = performance::Span::new("read_model.scheduling_hints");
    let tx = crate::connection_pool::read_transaction(conn).map_err(storage)?;
    let live = tx
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM projects WHERE execution_mode!='live')",
            [],
            |row| row.get(0),
        )
        .map_err(storage)?;
    let running_conversations = running(&tx)?;
    let stages = stages(&tx, clock, memo)?;
    tx.commit().map_err(storage)?;
    let pending = !stages.is_empty();
    Ok(SchedulingHints {
        stages,
        pending,
        live,
        running_conversations,
    })
}
