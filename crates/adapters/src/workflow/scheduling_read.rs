//! Finite scheduling hints. Dispatch still checks authoritative domain facts.
use crate::runtime_queries::AFTER_UNFINISHED_WORK;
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
        .map_err(crate::sqlite_storage)
}
/// Whether a delegated segment can go on, as the last reader found it. The answer depends on
/// committed work alone, and it costs a look at every step of the run for each stopped segment.
/// It stands while the work does, and for a second at most, like the other fallbacks.
#[derive(Default)]
pub(crate) struct SegmentMemo(std::sync::Mutex<Option<(u64, std::time::Instant, bool)>>);
impl SegmentMemo {
    /// `work` is the generation observed before the read transaction began.
    fn answer(&self, work: u64, read: impl FnOnce() -> Result<bool>) -> Result<bool> {
        let kept = *self.0.lock().map_err(storage)?;
        if let Some((at, since, answer)) = kept
            && at == work
            && since.elapsed() < std::time::Duration::from_secs(1)
        {
            return Ok(answer);
        }
        let answer = read()?;
        *self.0.lock().map_err(storage)? = Some((work, std::time::Instant::now(), answer));
        Ok(answer)
    }
}
type Segments<'a> = Option<(&'a SegmentMemo, u64)>;

pub(super) fn pending(conn: &Connection) -> Result<bool> {
    stages(
        conn,
        &runtime_queries::utc_clock(),
        &StepFactsMemo::default(),
        None,
        None,
    )
    .map(|stages| !stages.is_empty())
}
fn stages(
    conn: &Connection,
    clock: &ExecutionClockAnchor,
    memo: &StepFactsMemo,
    segments: Segments<'_>,
    facts: Option<&str>,
) -> Result<Vec<devdesk_core::SchedulingStage>> {
    use devdesk_core::SchedulingStage as S;
    let drivers = format!(
        "EXISTS(SELECT 1 FROM governance_records c WHERE c.type='workflow_driver' AND json_extract(c.data,'$.mode')='rust' AND {})",
        runtime_queries::DRIVER_WORK_PENDING,
    );
    let extensions = format!("EXISTS(SELECT 1 FROM extension_operations WHERE runnable=1)
         OR EXISTS(SELECT 1 FROM governance_records w
            JOIN extension_resources template ON template.project_id=w.owner_project AND template.affects_catalog=1
            WHERE w.type='workflow_instance'
              AND json_extract(w.data,'$.status') NOT IN ('completed','failed','cancelled')
              AND json_extract(w.data,'$.owner_id')!=template.project_id
              AND NOT EXISTS(SELECT 1 FROM extension_resources r WHERE r.project_id=template.project_id
                  AND r.extension_id=template.extension_id AND r.resource_type=template.resource_type AND r.owner_id=json_extract(w.data,'$.owner_id'))
              AND NOT EXISTS(SELECT 1 FROM extension_operations o WHERE o.project_id=template.project_id
                  AND o.extension_id=template.extension_id AND o.owner_id=json_extract(w.data,'$.owner_id'))
              AND NOT {AFTER_UNFINISHED_WORK})");
    let work = &[
        (
            S::Conversations,
            "EXISTS(SELECT 1 FROM turns t WHERE t.status NOT IN ('completed','failed','cancelled')
               AND (t.status!='needs_reconciliation' OR t.cancel_requested=1
                 OR (t.finished IS NULL AND EXISTS(SELECT 1 FROM executions e WHERE e.session_id=t.session_id))
                 OR EXISTS(SELECT 1 FROM executions e WHERE e.session_id=t.session_id AND e.writer_revoked=0))) OR EXISTS(SELECT 1 FROM governance_records WHERE (type IN ('provider_poll_pending','provider_tool_intent','conversation_capture_intent','captured_experience_intent','sealed_command_intent') AND json_extract(data,'$.status') IN ('prepared','capturing','captured')) OR (type='worker_cleanup_work' AND json_extract(data,'$.status')='pending') OR (type='worker_cleanup_intent' AND json_extract(data,'$.status')='prepared'))",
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
        (S::Extensions, extensions.as_str()),
        (
            S::PlanChanges,
            "EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_change' AND json_extract(data,'$.status') IN ('prepared','waiting_quiescence'))",
        ),
    ];
    let sql = format!(
        "SELECT {}",
        work.iter()
            .map(|(_, sql)| format!("({sql})"))
            .collect::<Vec<_>>()
            .join(",")
    );
    let sql = source_sql(sql, facts.is_some());
    let stage_scan = performance::Span::new("scheduler.stage_predicates");
    let mut ready = observed_row(conn, &sql, [], |row| {
        work.iter()
            .enumerate()
            .filter_map(|(n, (stage, _))| match row.get::<_, bool>(n) {
                Ok(true) => Some(Ok(*stage)),
                Ok(false) => None,
                Err(e) => Some(Err(e)),
            })
            .collect::<rusqlite::Result<Vec<_>>>()
    })?;
    drop(stage_scan);
    let graph = |sql: String| {
        observed_row(conn, &source_sql(sql, facts.is_some()), [], |r| {
            r.get::<_, bool>(0)
        })
    };
    let read_segments = || {
        let _probe = performance::Span::new("scheduler.segment_predicate");
        graph(format!(
            "SELECT ({})",
            runtime_queries::segments_pending_sql()
        ))
    };
    if match segments {
        Some((memo, work)) => memo.answer(work, read_segments)?,
        None => read_segments()?,
    } {
        ready.push(S::Segments);
    }
    let driver_scan = performance::Span::new("scheduler.driver_predicate");
    if graph(format!("SELECT ({drivers})"))? {
        ready.push(S::Drivers);
    }
    drop(driver_scan);
    for stage in &ready {
        match stage {
            S::Drivers => performance::record("scheduler.driver_candidate", 0.),
            S::Segments => performance::record("scheduler.segment_candidate", 0.),
            _ => {}
        }
    }
    let observations = performance::Span::new("scheduler.workflow_observations");
    if !ready.contains(&S::Workflows)
        && match facts {
            Some(rows) => runtime_queries::observations_from(conn, clock, rows, true)?,
            None => runtime_queries::workflow_observations(conn, clock, memo)?,
        }
    {
        ready.push(S::Workflows);
    }
    drop(observations);
    let _controllers = performance::Span::new("scheduler.controller_checks");
    if !ready.contains(&S::Controllers)
        && (runtime_queries::controllers_from(conn, clock, facts.is_some())?
            || runtime_queries::controller_calls_from(conn, facts.is_some())?)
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
    pool: &connection_pool::ConnectionPool,
    clock: &ExecutionClockAnchor,
    memo: &StepFactsMemo,
    segments: Segments<'_>,
) -> Result<SchedulingHints> {
    let _span = performance::Span::new("read_model.scheduling_hints");
    if pool.owners().is_some() {
        let conn = pool.scoped_read(resource_commits::owners::ReadScope::Scheduling)?;
        let tx = connection_pool::read_transaction(&conn).map_err(storage)?;
        if let Some((facts, next)) = compact(&tx, clock.wall_ms)? {
            let result = hints(&tx, clock, memo, segments, Some(&facts), next)?;
            tx.commit().map_err(storage)?;
            return Ok(result);
        }
        performance::record("scheduler.full_fallback", 0.);
    }
    hints(&*pool.read()?, clock, memo, segments, None, None)
}
fn hints(
    conn: &Connection,
    clock: &ExecutionClockAnchor,
    memo: &StepFactsMemo,
    segments: Segments<'_>,
    facts: Option<&str>,
    next_wake_ms: Option<u64>,
) -> Result<SchedulingHints> {
    let tx = crate::connection_pool::read_transaction(conn).map_err(storage)?;
    let live = tx
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM projects WHERE execution_mode!='live')",
            [],
            |row| row.get(0),
        )
        .map_err(storage)?;
    let running_conversations = running(&tx)?;
    let stages = stages(&tx, clock, memo, segments, facts)?;
    // The full-snapshot path has no rollup. The cached hints still need the next timer,
    // because no durable event wakes this project then. This holds for a pending project
    // too: its stages may all wait for a commit.
    let next_wake_ms = if facts.is_none() {
        full_snapshot_deadline(&tx, clock.wall_ms)?
    } else {
        next_wake_ms
    };
    tx.commit().map_err(storage)?;
    let pending = !stages.is_empty();
    Ok(SchedulingHints {
        next_wake_ms,
        stages,
        pending,
        live,
        running_conversations,
    })
}

// Only fixed internal SQL is qualified. The two structural tables can be
// shadowed by TEMP views on a reused reader, even after rolling its rows back.
// Owner step commits never change the control header. Keep steps, events and
// counters unqualified so they still include the pinned unpublished suffix.
pub(super) fn source_sql(sql: String, native: bool) -> String {
    if native {
        sql.replace("governance_records", "main.governance_records")
            .replace("workflow_display_headers", "main.workflow_display_headers")
    } else {
        sql
    }
}

pub(super) fn observed_row<T>(
    c: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
    read: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<T> {
    use rusqlite::StatementStatus as S;
    let mut q = c.prepare_cached(sql).map_err(storage)?;
    if !performance::trace_active() {
        return q.query_row(args, read).map_err(storage);
    }
    let metrics = [
        (S::FullscanStep, "scheduler.sql_fullscan_step"),
        (S::Sort, "scheduler.sql_sort"),
        (S::AutoIndex, "scheduler.sql_autoindex"),
        (S::VmStep, "scheduler.sql_vm_step"),
    ];
    // A cached statement can have accumulated steps outside this trace.
    for (status, _) in metrics {
        q.reset_status(status);
    }
    let result = q.query_row(args, read);
    for (status, name) in metrics {
        performance::counter(name, q.reset_status(status).max(0) as u64);
    }
    result.map_err(storage)
}

// WORKFLOW_READY reads the raw step array only for these exceptional states.
// A stopped segment may also refer to a precise past execution. In those
// cases retry the entire query on a full snapshot, never mix two revisions.
fn compact(c: &Connection, now: u64) -> Result<Option<(String, Option<u64>)>> {
    let _selection = performance::Span::new("scheduler.compact_facts");
    let (rows,unsafe_rows,n):(String,bool,u64)=observed_row(c,"
        SELECT json_group_object(c.id,json(r.counts->'$.facts')),
          total(r.instance IS NULL OR r.counts->'$.facts' IS NULL
             OR h.record->>'$.content_hash' IS NOT c.content_hash
             OR coalesce(r.counts->>'$.facts.awaiting_call',r.counts->>'$.facts.awaiting') OR r.counts->>'$.facts.failed'
             OR r.counts->>'$.facts.reconciling')>0,
          count(*)
        FROM main.governance_records c
        LEFT JOIN owner_rollup r ON r.instance=c.id
        LEFT JOIN main.workflow_display_headers h ON h.instance_id=c.id
        WHERE c.type='workflow_instance'
          AND json_extract(c.data,'$.status') IN ('queued','running','failed','needs_reconciliation')",
        [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    performance::counter("scheduler.active_instances", n);
    if unsafe_rows || c.cached_row("SELECT EXISTS(SELECT 1 FROM main.governance_records WHERE type='workflow_segment' AND json_extract(data,'$.status')='stopped')",[],|r|r.get::<_,bool>(0)).map_err(storage)?{
        return Ok(None)
    }
    let _due = performance::Span::new("scheduler.next_due");
    let next:Option<i64>=observed_row(c,"
      SELECT min(due) FROM (
        SELECT min(json_extract(counts,'$.deadline')) due FROM owner_rollup WHERE json_extract(counts,'$.deadline') > ?1
        UNION ALL SELECT min(json_extract(counts,'$.wake')) FROM owner_rollup WHERE json_extract(counts,'$.wake') > ?1
        UNION ALL SELECT min(json_extract(data,'$.resume_at')) FROM main.governance_records WHERE type='workflow_controller' AND json_extract(data,'$.resume_at') > ?1
        UNION ALL SELECT min(json_extract(data,'$.wait_deadline')) FROM main.governance_records WHERE type='workflow_controller' AND json_extract(data,'$.wait_deadline') > ?1
      )",[i64::try_from(now).unwrap_or(i64::MAX)],|r|r.get(0))?;
    Ok(Some((rows, next.map(|n| n.max(0) as u64))))
}

fn full_snapshot_deadline(db: &Connection, now: u64) -> Result<Option<u64>> {
    let _due = performance::Span::new("scheduler.next_due");
    db.cached_row("SELECT min(CASE WHEN due>?1 AND wake>?1 THEN min(due,wake) WHEN due>?1 THEN due WHEN wake>?1 THEN wake END) FROM (
        SELECT json_extract(data,'$.time_budget.next_deadline_at') due,
               json_extract(data,'$.provider_wait.wake_at') wake
        FROM workflow_display_steps
        UNION ALL
        SELECT json_extract(data,'$.resume_at'),json_extract(data,'$.wait_deadline')
        FROM governance_records WHERE type='workflow_controller'
    ) AS clocks",[i64::try_from(now).unwrap_or(i64::MAX)],|r|r.get(0)).map_err(crate::sqlite_storage)
}

#[test]
fn fallback_clock_includes_provider_and_controller_deadlines() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(r#"CREATE TABLE workflow_display_steps(data TEXT);
        CREATE TABLE governance_records(type TEXT,data TEXT);
        INSERT INTO workflow_display_steps VALUES('{"provider_wait":{"wake_at":200},"time_budget":{"next_deadline_at":500}}');
        INSERT INTO governance_records VALUES('workflow_controller','{"resume_at":300,"wait_deadline":400}');"#).unwrap();
    for now in [100, 200, 300, 400, 500] {
        assert_eq!(
            full_snapshot_deadline(&db, now).unwrap(),
            (now < 500).then_some(now + 100)
        );
    }
}

/// A stopped segment is looked at again after work, not after every call of an Agent.
#[test]
fn the_answer_for_the_segments_stands_while_the_work_does() {
    let reads = std::cell::Cell::new(0);
    let read = |answer: bool| {
        let reads = &reads;
        move || {
            reads.set(reads.get() + 1);
            Ok(answer)
        }
    };
    let memo = SegmentMemo::default();
    assert!(!memo.answer(1, read(false)).unwrap());
    assert!(!memo.answer(1, read(true)).unwrap());
    assert_eq!(reads.get(), 1);
    assert!(memo.answer(2, read(true)).unwrap(), "after other work");
    assert!(memo.answer(3, || Err(err("storage", "busy"))).is_err());
    assert!(!memo.answer(3, read(false)).unwrap());
    // A signal that was missed is made up for within a second.
    let (at, since, answer) = memo.0.lock().unwrap().unwrap();
    let passed = since
        .checked_sub(std::time::Duration::from_secs(1))
        .unwrap();
    *memo.0.lock().unwrap() = Some((at, passed, answer));
    assert!(memo.answer(3, read(true)).unwrap());
    assert_eq!(reads.get(), 4);
}

/// The driver of a run that waits for a person is always pending. The project still has to be
/// read again when the next deadline passes.
#[test]
fn a_pending_project_reports_its_next_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let db = open_engineering_connection(&dir.path().join("project.sqlite3")).unwrap();
    db.execute_batch(
        r#"INSERT INTO governance_records(id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at) VALUES
            ('run','workflow_instance','run','{}','run',1,'hash','[]','{"status":"running","root_instance_id":"run","steps":[]}',0,1,0),
            ('driver','workflow_driver','run','{}','driver',1,'hash','[]','{"mode":"rust"}',0,1,0),
            ('manager','workflow_controller','run','{}','manager',1,'hash','[]','{"status":"paused","resume_at":300}',0,1,0);"#,
    )
    .unwrap();
    let clock = ExecutionClockAnchor {
        wall_ms: 100,
        ..runtime_queries::utc_clock()
    };
    let hints = hints(&db, &clock, &StepFactsMemo::default(), None, None, None).unwrap();
    assert_eq!(hints.stages, [devdesk_core::SchedulingStage::Drivers]);
    assert_eq!(hints.next_wake_ms, Some(300));
}

/// A turn whose outcome is unknown waits for its workflow or a person once nobody can write
/// any more and its end is written. A Host that kept looking at it would never be idle.
#[test]
fn a_stopped_turn_that_waits_for_a_decision_is_no_work_for_the_scheduler() {
    let dir = tempfile::tempdir().unwrap();
    let db = open_engineering_connection(&dir.path().join("project.sqlite3")).unwrap();
    crate::feature_pack::initialize(&db).unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys=OFF;
         INSERT INTO turns(id,project_id,session_id,client_message_id,input,input_digest,status,consumed,revision)
         VALUES('turn','project','session','message','','','needs_reconciliation',1,1);
         INSERT INTO executions(id,session_id,operation_id,image_digest,status,writer_revoked)
         VALUES('worker','session','operation','','running',0);",
    )
    .unwrap();
    assert!(pending(&db).unwrap());
    db.execute("UPDATE executions SET writer_revoked=1", [])
        .unwrap();
    assert!(pending(&db).unwrap());
    db.execute("UPDATE turns SET finished=1", []).unwrap();
    assert!(!pending(&db).unwrap());
    db.execute("UPDATE turns SET cancel_requested=1", [])
        .unwrap();
    assert!(pending(&db).unwrap());
}
