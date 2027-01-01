//! Workflow scheduling reads through the shared pool, without restoring history.
use super::*;
use crate::step_facts::StepFactsMemo;

// Only current signed rejections can wake a manager. The receipt is written
// alongside its next conversation intent, so reopening a project is idempotent.
pub(super) const CONTROLLER_REJECTED_REVIEWS: &str = "
 governance_records pending
 JOIN governance_records workflow ON workflow.id=pending.definition_id AND workflow.type='workflow_instance'
 JOIN governance_records human ON human.id=json_extract(pending.data,'$.decision_ref')
 JOIN workflow_display_steps step ON step.instance_id=workflow.id
   AND step.execution_id=json_extract(pending.data,'$.request.arguments.execution_id')
 WHERE pending.type='workflow_pending_decision' AND json_extract(pending.data,'$.status')='rejected'
   AND json_extract(pending.data,'$.request.operation') IN ('workflow.step.confirm','workflow.step.accept','workflow.step.approve')
   AND json_extract(workflow.data,'$.root_instance_id')=json_extract(c.data,'$.root_instance_id')
   AND json_extract(workflow.data,'$.active_plan_revision_id')=json_extract(pending.data,'$.plan_revision_id')
   AND json_extract(workflow.data,'$.status') NOT IN ('completed','cancelled')
   AND coalesce(json_extract(workflow.data,'$.cancel_requested'),0)=0
   AND json_extract(step.data,'$.status') IN ('waiting_confirmation','awaiting_acceptance','failed')
   AND human.type='workflow_human_decision' AND human.definition_id=pending.id
   AND human.scope=pending.scope AND human.immutable=1
   AND json_extract(human.data,'$.approved')=0 AND json_extract(human.data,'$.actor.kind')='human'
   AND NOT EXISTS(SELECT 1 FROM governance_records delivered
     WHERE delivered.id='controller-review-delivery:'||c.id||':'||human.id)";

// Shared by admission hints and cursor pages. An active authorization alone
// must not restore a waiting controller on every scheduler pass. Delegation
// reports and release transitions are extension writes, not workflow events.
// Admit only registered watches for rechecking. The controller compares them
// with its observed facts before it can dispatch a model turn.
pub(super) const CONTROLLER_READY: &str = "(
 coalesce(json_extract(c.data,'$.run_state'),'') IN ('','runnable','running')
 OR EXISTS(SELECT 1 FROM turns t WHERE t.session_id=json_extract(c.data,'$.session_id')
   AND t.status IN ('queued','dispatching','running','waiting_interaction','needs_reconciliation','failed','cancelled'))
 OR (coalesce(json_extract(c.data,'$.workspace_only'),0)=0
   AND (json_extract(c.data,'$.bootstrap_epoch')!=json_extract(c.data,'$.epoch')
     OR EXISTS(SELECT 1 FROM governance_records root
       WHERE root.id=json_extract(c.data,'$.root_instance_id') AND root.type='workflow_instance'
         AND json_extract(root.data,'$.status') IN ('completed','cancelled'))))
 OR json_extract(c.data,'$.wait_deadline')<=CAST(strftime('%s','now') AS INTEGER)*1000
 OR (coalesce(json_extract(c.data,'$.workspace_only'),0)=0
     AND json_type(c.data,'$.root_instance_id')='text'
     AND (json_array_length(c.data,'$.checkpoint.delegations')>0
       OR json_array_length(c.data,'$.checkpoint.external_watch')>0
       OR json_extract(c.data,'$.checkpoint.service_watch.awaiting_update')=1))
 OR EXISTS(SELECT 1 FROM governance_records u WHERE u.type='controller_input' AND u.definition_id=c.id AND json_extract(u.data,'$.consumed')=0)
 OR EXISTS(SELECT 1 FROM events e WHERE e.kind='workflow.runtime' AND e.id>coalesce(json_extract(c.data,'$.source_cursor'),0)
   AND json_extract(CASE WHEN e.kind='workflow.runtime' THEN e.detail ELSE '{}' END,'$.root_instance_id')=json_extract(c.data,'$.root_instance_id'))
)";

pub(super) const CONTROLLER_RECOVERABLE_BUDGET: &str = "(
 json_extract(c.data,'$.status')='budget_exhausted'
 AND json_extract(c.data,'$.reason')='编排唤醒预算已耗尽，请恢复或补充指令'
)";

pub(super) const REPLACED_CONTROLLER_READY: &str = "(
 json_extract(c.data,'$.status')='paused'
 AND EXISTS(SELECT 1 FROM governance_records root
   JOIN governance_records driver ON driver.type='workflow_driver' AND driver.definition_id=root.id
   WHERE root.id=json_extract(c.data,'$.root_instance_id') AND root.type='workflow_instance'
     AND json_extract(root.data,'$.root_instance_id')=root.id
     AND json_extract(root.data,'$.project_id')=json_extract(c.data,'$.project_id')
     AND json_extract(root.data,'$.status') IN ('completed','cancelled')
     AND json_extract(driver.data,'$.mode') IN ('rust','manual')
     AND json_extract(driver.data,'$.retiring_controller_id') IS NULL)
 AND NOT EXISTS(SELECT 1 FROM orchestration_leases l
   WHERE l.controller_id=c.id AND l.root_instance_id IS NOT NULL)
 AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.session_id=json_extract(c.data,'$.session_id')
   AND t.status NOT IN ('completed','failed','cancelled'))
)";

/// A controller that a Host before typed provider limits stopped for one, and whose
/// fixed delay has passed.
pub(super) const CONTROLLER_RATE_LIMIT_READY: &str = "(
 json_extract(c.data,'$.status')='failed'
 AND json_extract(c.data,'$.run_state')='rate_limited'
 AND coalesce(json_extract(c.data,'$.resume_at'),0)<=CAST(strftime('%s','now') AS INTEGER)*1000
 AND coalesce(json_extract(c.data,'$.workspace_only'),0)=0
 AND EXISTS(SELECT 1 FROM governance_records root
   JOIN governance_records driver ON driver.type='workflow_driver' AND driver.definition_id=root.id
   WHERE root.id=json_extract(c.data,'$.root_instance_id') AND root.type='workflow_instance'
     AND json_extract(root.data,'$.status') NOT IN ('completed','cancelled')
     AND coalesce(json_extract(root.data,'$.paused'),0)=0
     AND coalesce(json_extract(root.data,'$.cancel_requested'),0)=0
     AND json_extract(driver.data,'$.mode') IN ('agent-workflow','agent-auto')
     AND json_extract(driver.data,'$.controller_id')=c.id)
 AND (SELECT t.status FROM turns t WHERE t.session_id=json_extract(c.data,'$.session_id')
   ORDER BY t.rowid DESC LIMIT 1)='failed'
 AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.session_id=json_extract(c.data,'$.session_id')
   AND t.status NOT IN ('completed','failed','cancelled'))
 AND NOT EXISTS(SELECT 1 FROM executions e WHERE e.session_id=json_extract(c.data,'$.session_id')
   AND e.writer_revoked=0)
 )";

/// A manager the platform starts again by itself. Its last turn has ended for good, or it
/// never got a session. `?1` is the application clock.
pub(super) const CONTROLLER_TIMEOUT_RECOVERY_READY: &str = "(
 json_extract(c.data,'$.status')='failed'
 AND json_extract(c.data,'$.run_state')='timeout_recovery'
 AND coalesce(json_extract(c.data,'$.resume_at'),0)<=?1
 AND coalesce(json_extract(c.data,'$.workspace_only'),0)=0
 AND ((json_type(c.data,'$.planning')='object' AND json_extract(c.data,'$.root_instance_id') IS NULL)
  OR EXISTS(SELECT 1 FROM governance_records root
   JOIN governance_records driver ON driver.type='workflow_driver' AND driver.definition_id=root.id
   WHERE root.id=json_extract(c.data,'$.root_instance_id') AND root.type='workflow_instance'
     AND json_extract(root.data,'$.status') NOT IN ('completed','cancelled')
     AND coalesce(json_extract(root.data,'$.paused'),0)=0
     AND coalesce(json_extract(root.data,'$.cancel_requested'),0)=0
     AND json_extract(driver.data,'$.mode') IN ('agent-workflow','agent-auto')
     AND json_extract(driver.data,'$.controller_id')=c.id))
 AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.session_id=json_extract(c.data,'$.session_id')
   AND t.status NOT IN ('completed','failed','cancelled'))
 AND NOT EXISTS(SELECT 1 FROM executions e WHERE e.session_id=json_extract(c.data,'$.session_id')
   AND e.writer_revoked=0)
 )";

/// Whether flow `w` is a member of a collection whose work comes after works that are not
/// finished. Its workspace starts from what they delivered, so it is not created before.
/// The group is looked up by id: with archived work `governance_records` is a merged view, whose
/// rowid is computed, and a lookup by it reads both whole tables.
pub(super) const AFTER_UNFINISHED_WORK: &str = r#"EXISTS(SELECT 1 FROM governance_records g
   JOIN json_each(g.data,'$.after."'||json_extract(w.data,'$.owner_id')||'"') earlier
   WHERE g.id=(SELECT latest.id FROM governance_records latest WHERE latest.type='workflow_children'
       AND latest.definition_id=json_extract(w.data,'$.parent_execution_id') ORDER BY latest.rowid DESC LIMIT 1)
     AND NOT EXISTS(SELECT 1 FROM json_each(g.data,'$.children') member
       JOIN governance_records c ON c.id=member.value AND c.type='workflow_instance'
       WHERE json_extract(c.data,'$.owner_id')=earlier.value AND json_extract(c.data,'$.status')='completed'))"#;

// Completed roots keep their driver for history, but must not consume cursor
// turns for runnable roots. Retirement is recoverable even on a terminal root.
pub(super) const DRIVER_WORK_PENDING: &str = "(
 json_extract(c.data,'$.retiring_controller_id') IS NOT NULL
 OR EXISTS(SELECT 1 FROM governance_records w WHERE w.id=c.definition_id
   AND w.type='workflow_instance'
   AND json_extract(w.data,'$.status') NOT IN ('completed','cancelled')
   AND coalesce(json_extract(w.data,'$.paused'),0)=0)
)";

// A technical suspension keeps the original manager epoch. Human takeover or
// replacement changes it, so their revoked delegations cannot match this read.
pub(super) const SEGMENT_RECOVERABLE: &str = "(
 json_extract(c.data,'$.status')='stopped'
 AND json_extract(c.data,'$.actor.kind')='controller'
 AND json_extract(c.data,'$.operations')<json_extract(c.data,'$.max_operations')
 AND EXISTS(SELECT 1 FROM governance_records a WHERE a.id=json_extract(c.data,'$.actor.controller_id')
   AND a.type='workflow_controller' AND json_extract(a.data,'$.status')='active'
   AND json_extract(a.data,'$.epoch')=json_extract(c.data,'$.actor.epoch'))
 AND EXISTS(SELECT 1 FROM governance_records w WHERE w.id=c.definition_id AND w.type='workflow_instance'
   AND json_extract(w.data,'$.active_plan_revision_id')=json_extract(c.data,'$.plan_revision_id')
   AND json_extract(w.data,'$.status') NOT IN ('completed','cancelled')
   AND coalesce(json_extract(w.data,'$.paused'),0)=0 AND coalesce(json_extract(w.data,'$.cancel_requested'),0)=0
   AND (json_extract(c.data,'$.reason')='blocked: 原委托决定者已撤权'
     OR (json_extract(c.data,'$.reason') LIKE '实际子流程执行未成功%' AND EXISTS(
       SELECT 1 FROM json_each(w.data,'$.steps') child
       WHERE json_extract(child.value,'$.id')=json_extract(c.data,'$.blocked_execution_id')
         AND json_extract(child.value,'$.node_id') IN (SELECT value FROM json_each(c.data,'$.node_ids'))
         AND json_extract(child.value,'$.status') IN ('awaiting_acceptance','waiting_confirmation','completed')
         AND json_extract(child.value,'$.failure') IS NULL))
     OR (json_extract(c.data,'$.reason')='步骤完成条件尚未满足' AND EXISTS(
       SELECT 1 FROM json_each(w.data,'$.steps') producer
       JOIN governance_records old ON old.type='workflow_execution_history'
         AND old.definition_id=json_extract(producer.value,'$.rework.assessment.failed_execution_id')
       JOIN json_each(w.data,'$.steps') successor
         ON json_extract(successor.value,'$.rework.previous_execution_id')=old.definition_id
       WHERE json_extract(producer.value,'$.status')='completed'
         AND json_extract(producer.value,'$.rework.assessment.kind') IN ('test_support','red_coverage')
         AND json_extract(producer.value,'$.rework.assessment.preserved_red_step') IS NULL
         AND json_extract(producer.value,'$.node_id') IN (SELECT value FROM json_each(c.data,'$.node_ids'))
         AND json_extract(successor.value,'$.node_id') IN (SELECT value FROM json_each(c.data,'$.node_ids'))
         AND json_extract(old.data,'$.node_id')=json_extract(successor.value,'$.node_id')
         AND json_extract(old.data,'$.workflow_instance_id')=w.id
         AND json_extract(old.data,'$.plan_revision_id')=json_extract(c.data,'$.plan_revision_id')
         AND old.immutable=1 AND json_extract(old.data,'$.status')='awaiting_acceptance'
         AND json_extract(producer.value,'$.rework.assessment.failed_test_report_id')
           IN (SELECT value FROM json_each(old.data,'$.outputs'))
         AND (old.definition_id=json_extract(c.data,'$.blocked_execution_id')
           OR (json_extract(c.data,'$.blocked_execution_id') IS NULL AND EXISTS(
             SELECT 1 FROM governance_records dispatch
             JOIN governance_records decision ON decision.id=json_extract(dispatch.data,'$.decision_id')
             WHERE dispatch.id=(SELECT latest.id FROM governance_records latest
               WHERE latest.type='workflow_dispatch' AND latest.definition_id=old.definition_id
                 AND json_extract(latest.data,'$.plan_revision_id')=json_extract(c.data,'$.plan_revision_id')
               ORDER BY latest.rowid DESC LIMIT 1)
               AND decision.type='workflow_decision' AND decision.immutable=1
               AND json_extract(decision.data,'$.instance_id')=w.id
               AND json_extract(decision.data,'$.execution_id')=old.definition_id
               AND json_extract(decision.data,'$.operation')='dispatch'
               AND json_extract(decision.data,'$.actor.kind')='segment'
               AND json_extract(decision.data,'$.actor.authorization_id')=c.id)))))
     OR EXISTS(
     SELECT 1 FROM json_each(w.data,'$.steps') AS step
     JOIN governance_records old ON old.type='workflow_execution_history'
       AND old.definition_id=json_extract(step.value,'$.retry_of')
     WHERE json_extract(step.value,'$.status') NOT IN ('failed','cancelled','needs_reconciliation','waiting_input')
       AND json_extract(step.value,'$.node_id') IN (SELECT value FROM json_each(c.data,'$.node_ids'))
       AND json_extract(old.data,'$.workflow_instance_id')=w.id
       AND json_extract(old.data,'$.node_id')=json_extract(step.value,'$.node_id')
       AND json_extract(old.data,'$.plan_revision_id')=json_extract(c.data,'$.plan_revision_id')
       AND json_extract(old.data,'$.status')='failed'
       AND (old.definition_id=json_extract(c.data,'$.blocked_execution_id')
         OR (json_extract(c.data,'$.blocked_execution_id') IS NULL
           AND ((json_extract(old.data,'$.reason')=json_extract(c.data,'$.reason')
             AND json_extract(c.data,'$.reason') LIKE '实际 Agent 输出不是声明的 JSON 封套:%'
             AND json_extract(old.data,'$.failure.code')='output_invalid')
             OR (json_extract(c.data,'$.reason')='实际 Agent 轮次失败'
               AND json_extract(old.data,'$.failure.code')='agent_failed_not_applied'
               AND json_extract(old.data,'$.failure.effect')='not_applied')
             OR (json_extract(c.data,'$.reason')='步骤完成条件尚未满足'
               AND json_extract(old.data,'$.failure.code')='project_regression_environment'
               AND json_extract(old.data,'$.failure.effect')='not_applied')))))))
 AND EXISTS(SELECT 1 FROM governance_records d WHERE d.id=json_extract(c.data,'$.driver_id')
   AND d.type='workflow_driver' AND json_extract(d.data,'$.epoch')=json_extract(c.data,'$.driver_epoch')
   AND json_extract(d.data,'$.mode')=json_extract(c.data,'$.driver_mode'))
)";

pub(super) fn segments_pending_sql() -> String {
    format!(
        "EXISTS(SELECT 1 FROM governance_records c WHERE c.type='workflow_segment' AND (json_extract(c.data,'$.status')='active' OR {SEGMENT_RECOVERABLE}))"
    )
}

/// The projected scalar fields of the workflow row aliased `$row`, or NULL when its header is
/// missing or describes another revision of the record. A header may lag the record, and a
/// hint that believed one would leave running work unscheduled.
macro_rules! current_header {
    ($row:literal) => {
        concat!(
            "(SELECT json_extract(h.record,'$.data') FROM workflow_display_headers h
  WHERE h.instance_id=",
            $row,
            ".id AND json_extract(h.record,'$.content_hash')=",
            $row,
            ".content_hash)"
        )
    };
}

// The display rows are transactional hints, never dispatch authority. Include
// status repairs and cancellation as well as actual running receipts. Revisit
// older business/unknown projections of confirmed child cancellations once.
// The ancestor guard matches the partial idx_workflow_active_root predicate
// while retaining the original treatment of NULL status in legacy rows.
//
// Scalar fields come from the current header. `f.value` holds what the step rows say (see
// `step_facts`) and answers the step questions; the record's own steps are parsed only when
// those rows hold the status a branch looks for, or when no current header vouches for them.
pub(super) const WORKFLOW_READY: &str = concat!(
    "EXISTS(WITH header AS MATERIALIZED (SELECT ",
    current_header!("c"),
    " AS data),
 tally AS (SELECT json_extract(f.value,'$.total') AS total,
   json_extract(f.value,'$.running') AS running,
   json_extract(f.value,'$.reconciling') AS reconciling,
   json_extract(f.value,'$.failed') AS failed,
   coalesce(json_extract(f.value,'$.awaiting_call'),json_extract(f.value,'$.awaiting')) AS awaiting,
   json_extract(f.value,'$.started') AS started),
 w AS MATERIALIZED (SELECT tally.*, header.data IS NULL AS lagging,
   json_extract(coalesce(header.data,c.data),'$.status') AS status,
   coalesce(json_extract(coalesce(header.data,c.data),'$.cancel_requested'),0) AS cancel_requested,
   coalesce(json_extract(coalesce(header.data,c.data),'$.paused'),0) AS paused,
   json_extract(coalesce(header.data,c.data),'$.root_instance_id') AS root,
   json_extract(coalesce(header.data,c.data),'$.parent_execution_id') AS parent FROM header,tally)
 SELECT 1 FROM w WHERE w.status NOT IN ('completed','cancelled') AND (
 w.cancel_requested=1
 OR (w.status IN ('failed','needs_reconciliation') AND w.total>0
   AND NOT w.reconciling AND NOT (w.failed AND w.status='failed'))
 OR w.running
 OR (w.reconciling AND w.status!='needs_reconciliation')
 OR (w.failed AND w.status NOT IN ('failed','needs_reconciliation'))
 OR (w.status='queued' AND w.started)
 OR (w.paused=0 AND (w.lagging OR w.awaiting) AND EXISTS(
   SELECT 1 FROM json_each(c.data,'$.steps') step
   JOIN governance_records call ON call.id=json_extract(step.value,'$.tool_call_id') AND call.type='platform_call'
   WHERE json_extract(step.value,'$.status')='awaiting_acceptance'
     AND json_extract(call.data,'$.handler')='tests.project'
     AND json_extract(call.data,'$.status')='succeeded'
     AND json_extract(call.data,'$.receipt.status')='failed'
     AND NOT EXISTS(SELECT 1 FROM governance_records checked
       WHERE checked.id='workflow-regression-observed:'||json_extract(step.value,'$.id')||':'||call.id)))
 OR (w.reconciling AND EXISTS(SELECT 1 FROM workflow_display_steps s
   JOIN governance_records inspection ON inspection.type='workflow_reconciliation' AND inspection.definition_id=s.execution_id
   JOIN turns t ON t.id=json_extract(s.data,'$.turn_id')
   WHERE s.instance_id=c.id AND json_extract(s.data,'$.status')='needs_reconciliation'
     AND json_extract(inspection.data,'$.status')='unresolved' AND json_extract(inspection.data,'$.resolution')='inspect'
     AND json_extract(inspection.data,'$.error.code')='needs_reconciliation'
     AND json_extract(inspection.data,'$.original_step_revision')+1=s.step_revision
     AND coalesce(json_extract(inspection.data,'$.stopped_agent_failure_checked'),0)=0
     AND t.status='failed'))
 OR (w.paused=0 AND (w.lagging OR w.reconciling)
   AND EXISTS(SELECT 1 FROM json_each(c.data,'$.steps') e
     JOIN workflow_display_steps s ON s.instance_id=c.id AND s.execution_id=json_extract(e.value,'$.id')
     JOIN turns t ON t.id=json_extract(e.value,'$.turn_id')
     JOIN governance_records inspection ON inspection.type='workflow_reconciliation' AND inspection.definition_id=s.execution_id
     JOIN governance_records inspected_attempt ON inspected_attempt.id=json_extract(inspection.data,'$.attempt_id')
     JOIN governance_records attempt ON attempt.id='workflow-repair:'||s.execution_id||':'||json_extract(e.value,'$.sequence')
     WHERE json_extract(e.value,'$.status')='needs_reconciliation'
       AND json_extract(e.value,'$.failure.code')='execution_timeout'
       AND json_extract(e.value,'$.time_budget') IS NULL
       AND t.status='cancelled'
       AND json_extract(inspection.data,'$.status')='unresolved'
       AND json_extract(inspection.data,'$.resolution')='inspect'
       AND json_extract(inspection.data,'$.original_step_revision')+1=s.step_revision
       AND json_extract(inspected_attempt.data,'$.turn_id')=t.id
       AND json_extract(attempt.data,'$.source_failure.code')='output_invalid'
       AND NOT EXISTS(SELECT 1 FROM governance_records checked
         WHERE checked.id='workflow-agent-output-repair:'||s.execution_id||':'||t.id)))
 OR (w.paused=0 AND (w.lagging OR w.failed)
   AND EXISTS(SELECT 1 FROM json_each(c.data,'$.steps') s
     JOIN governance_records checkpoint ON checkpoint.id='workspace-checkpoint:'||json_extract(s.value,'$.turn_id')
     WHERE json_extract(s.value,'$.status')='failed'
       AND json_extract(s.value,'$.failure.code')='output_invalid'
       AND json_extract(s.value,'$.failure.effect')='applied'
       AND json_extract(s.value,'$.failure.source_ref')=json_extract(s.value,'$.turn_id')
       AND checkpoint.type='workspace_continuation_checkpoint' AND checkpoint.immutable=1
       AND NOT EXISTS(SELECT 1 FROM governance_records checked
         WHERE checked.id='workflow-agent-output-repair:'||json_extract(s.value,'$.id')||':'||json_extract(s.value,'$.turn_id'))))
 OR EXISTS(SELECT 1 FROM governance_records stop WHERE stop.type IN ('workflow_stop','workflow_stop_reassertion')
   AND stop.definition_id=w.parent
   AND NOT EXISTS(SELECT 1 FROM governance_records resolved WHERE resolved.type='workflow_stop_reconciliation'
     AND resolved.definition_id=stop.id AND resolved.immutable=1 AND json_extract(resolved.data,'$.issuer')='kernel_workspace_reconciliation'))
 OR ((w.lagging OR w.failed OR w.reconciling)
   AND EXISTS(SELECT 1 FROM json_each(c.data,'$.steps') s
   WHERE json_extract(s.value,'$.status') IN ('failed','needs_reconciliation')
   AND json_extract(s.value,'$.failure.code')='child_execution_failed'
   AND EXISTS(SELECT 1 FROM governance_records child WHERE child.type='workflow_instance'
     AND json_extract(child.data,'$.parent_execution_id')=json_extract(s.value,'$.id'))
   AND NOT EXISTS(SELECT 1 FROM governance_records child WHERE child.type='workflow_instance'
     AND json_extract(child.data,'$.parent_execution_id')=json_extract(s.value,'$.id')
     AND (json_extract(child.data,'$.status') IN ('failed','needs_reconciliation')
       OR (json_extract(child.data,'$.status')='cancelled'
         AND NOT (json_extract(s.value,'$.status')='needs_reconciliation'
           AND json_extract(s.value,'$.failure.kind')='business'
           AND json_extract(s.value,'$.failure.effect')='unknown'))))))
 OR EXISTS(SELECT 1 FROM governance_records a WHERE a.type='workflow_instance' AND a.id!=c.id
   AND json_extract(a.data,'$.root_instance_id')=w.root
   AND coalesce(json_extract(a.data,'$.status'),'') NOT IN ('completed','cancelled')
   AND EXISTS(SELECT 1 FROM (SELECT coalesce(",
    current_header!("a"),
    ",a.data) AS data) member
     WHERE json_extract(member.data,'$.status') NOT IN ('completed','cancelled')
       AND coalesce(json_extract(member.data,'$.cancel_requested'),0)=1))
))"
);

#[cfg(test)]
fn controllers(conn: &Connection, clock: &ExecutionClockAnchor) -> Result<bool> {
    controllers_from(conn, clock, false)
}
pub(super) fn controllers_from(
    conn: &Connection,
    clock: &ExecutionClockAnchor,
    native: bool,
) -> Result<bool> {
    let sql = crate::scheduling_read::source_sql(
        format!(
            "SELECT EXISTS(SELECT 1 FROM governance_records c WHERE c.type='workflow_controller' AND ((json_extract(c.data,'$.status')='active' AND {}) OR {CONTROLLER_RECOVERABLE_BUDGET} OR {CONTROLLER_TIMEOUT_RECOVERY_READY} OR {CONTROLLER_RATE_LIMIT_READY} OR {REPLACED_CONTROLLER_READY}))",
            controller_ready("?1")
        ),
        native,
    );
    crate::scheduling_read::observed_row(conn, &sql, [clock.wall_ms], |r| r.get(0))
}

/// `now` is the SQL parameter with the application clock. A manager held for its provider
/// is due at its wake-up time; until then only the end of its workflow concerns it.
pub(super) fn controller_ready(now: &str) -> String {
    format!(
        "(CASE WHEN json_extract(c.data,'$.run_state')='rate_limited'
     AND json_extract(c.data,'$.provider_wait.state')='waiting' THEN
   EXISTS(SELECT 1 FROM governance_records root WHERE root.id=json_extract(c.data,'$.root_instance_id')
     AND root.type='workflow_instance' AND json_extract(root.data,'$.status') IN ('completed','cancelled'))
   OR (json_extract(c.data,'$.resume_at')<={now} AND NOT EXISTS(SELECT 1 FROM governance_records root
     WHERE root.id=json_extract(c.data,'$.root_instance_id') AND root.type='workflow_instance'
       AND coalesce(json_extract(root.data,'$.paused'),0)=1))
 ELSE ({CONTROLLER_READY} OR EXISTS(SELECT 1 FROM {CONTROLLER_REJECTED_REVIEWS})) END)"
    )
}

/// Managers that stopped or wait while a step of their live workflow has failed, its result
/// is still unknown or still waits to be accepted, or no step is left to move it, and that have not seen this Host build.
pub(super) fn stuck_managers(conn: &Connection, build: &str) -> Result<Value> {
    let mut query = conn
        .prepare_cached(
            "SELECT c.id FROM governance_records c
        JOIN governance_records root ON root.id=json_extract(c.data,'$.root_instance_id') AND root.type='workflow_instance'
        WHERE c.type='workflow_controller' AND json_extract(c.data,'$.status')='active'
          AND coalesce(json_extract(c.data,'$.workspace_only'),0)=0
          AND json_extract(c.data,'$.run_state') IN ('waiting','needs_attention')
          AND json_extract(c.data,'$.bootstrap_epoch')=json_extract(c.data,'$.epoch')
          AND coalesce(json_extract(c.data,'$.checkpoint.host_build'),'')!=?1
          AND json_extract(root.data,'$.status') NOT IN ('completed','cancelled')
          AND coalesce(json_extract(root.data,'$.paused'),0)=0
          AND coalesce(json_extract(root.data,'$.cancel_requested'),0)=0
          AND (EXISTS(SELECT 1 FROM governance_records member
            JOIN workflow_display_steps step ON step.instance_id=member.id
            WHERE member.type='workflow_instance'
              AND json_extract(member.data,'$.root_instance_id')=root.id
              AND json_extract(step.data,'$.status') IN ('failed','needs_reconciliation','awaiting_acceptance'))
            OR NOT EXISTS(SELECT 1 FROM workflow_display_steps step WHERE step.instance_id=root.id
              AND json_extract(step.data,'$.status') NOT IN ('completed','skipped')))
        ORDER BY c.rowid",
        )
        .map_err(storage)?;
    let ids = query
        .query_map([build], |row| row.get::<_, String>(0))
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    Ok(json!(ids))
}

pub(super) fn controller_rejected_reviews(conn: &Connection, id: &str) -> Result<Value> {
    let mut query = conn
        .prepare_cached(&format!(
            "SELECT human.id FROM governance_records c CROSS JOIN {CONTROLLER_REJECTED_REVIEWS}
        AND c.id=?1 ORDER BY pending.rowid DESC LIMIT 4"
        ))
        .map_err(storage)?;
    let ids = query
        .query_map([id], |row| row.get::<_, String>(0))
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    Ok(json!(ids))
}

/// The decisions people signed in any member of the run `root`, oldest first.
pub(super) fn signed_decisions(conn: &Connection, root: &str) -> Result<Value> {
    let mut query = conn
        .prepare_cached(
            "SELECT json_object('id',human.id,'data',json(human.data))
        FROM governance_records member
        JOIN governance_records pending ON pending.type='workflow_pending_decision'
          AND pending.definition_id=member.id
        JOIN governance_records human ON human.type='workflow_human_decision'
          AND human.definition_id=pending.id AND human.immutable=1
        WHERE member.type='workflow_instance'
          AND json_extract(member.data,'$.root_instance_id')=?1
        ORDER BY human.created_at,human.id",
        )
        .map_err(storage)?;
    let rows = query
        .query_map([root], |row| row.get::<_, String>(0))
        .map_err(storage)?
        .map(|row| serde_json::from_str(&row.map_err(storage)?).map_err(storage))
        .collect::<Result<Vec<Value>>>()?;
    Ok(json!(rows))
}

// Values are supplied by the application clock. This hint neither authorizes
// expiry nor compares monotonic counters from different process epochs.
pub(super) const WORKFLOW_TIME_READY: &str = concat!(
    "((json_extract(f.value,'$.timed') AND EXISTS(SELECT 1 FROM workflow_display_steps s WHERE s.instance_id=c.id
 AND json_extract(s.data,'$.time_budget.next_deadline_at') IS NOT NULL
 AND json_extract(s.data,'$.status') IN ('queued','waiting_input','waiting_confirmation','awaiting_acceptance')
 AND (CASE WHEN ?2 IS NOT NULL AND json_extract(s.data,'$.time_budget.clock.process_epoch')=?2 THEN
   (?3 IS NULL OR json_extract(s.data,'$.time_budget.clock.monotonic_ms') IS NULL
    OR ?3<json_extract(s.data,'$.time_budget.clock.monotonic_ms')
    OR json_extract(s.data,'$.time_budget.clock.wall_ms')+?3-json_extract(s.data,'$.time_budget.clock.monotonic_ms')>=json_extract(s.data,'$.time_budget.next_deadline_at'))
 ELSE (?1<json_extract(s.data,'$.time_budget.clock.wall_ms') OR ?1>=json_extract(s.data,'$.time_budget.next_deadline_at')) END)))
 OR (json_extract(f.value,'$.provider_waiting') AND EXISTS(SELECT 1 FROM workflow_display_steps s
   WHERE s.instance_id=c.id AND json_extract(s.data,'$.status')='running'
     AND json_extract(s.data,'$.provider_wait.state')='waiting'
     AND json_extract(s.data,'$.provider_wait.wake_at')<=?1)
   AND coalesce(json_extract(coalesce(",
    current_header!("c"),
    ",c.data),'$.paused'),0)=0))"
);
pub(super) fn utc_clock() -> ExecutionClockAnchor {
    ExecutionClockAnchor {
        wall_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
        process_epoch: None,
        monotonic_ms: None,
    }
}
pub(super) fn workflow_observations(
    conn: &Connection,
    clock: &ExecutionClockAnchor,
    memo: &StepFactsMemo,
) -> Result<bool> {
    let facts = memo.unfinished_records(conn)?;
    observations_from(conn, clock, &facts, false)
}
pub(super) fn observations_from(
    conn: &Connection,
    clock: &ExecutionClockAnchor,
    facts: &str,
    native: bool,
) -> Result<bool> {
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM json_each(?4) f JOIN governance_records c ON c.id=f.key WHERE c.type='workflow_instance' AND json_extract(c.data,'$.status') IN ('queued','running','failed','needs_reconciliation') AND ({WORKFLOW_READY} OR {WORKFLOW_TIME_READY}))"
    );
    let sql = crate::scheduling_read::source_sql(sql, native);
    let ready = crate::scheduling_read::observed_row(
        conn,
        &sql,
        rusqlite::params![
            clock.wall_ms,
            clock.process_epoch,
            clock.monotonic_ms,
            facts
        ],
        |r| r.get(0),
    )?;
    Ok(ready || improvement_ready(conn, clock.wall_ms, native)?)
}

/// The improvement requests that are not closed. The status is indexed and decides
/// `archivable`, so the text of closed requests, most of a project's, is not parsed.
fn open_improvements() -> String {
    let open = ImprovementStatus::ACTIVE.map(|status| json!(status).to_string());
    format!(
        "SELECT data FROM governance_records WHERE type='workflow_improvement_request'
           AND json_extract(data,'$.status') IN ({})
           AND json_extract(data,'$.lifecycle.archivable')=0",
        open.join(",").replace('"', "'")
    )
}

/// Whether an open improvement request can go on. The few open requests are read first and
/// what each one names is looked up by its id: a join would make SQLite copy whole tables
/// whenever the connection reads through merged views, because no key reaches inside those.
fn improvement_ready(conn: &Connection, now: u64, native: bool) -> Result<bool> {
    let source = |sql: &str| crate::scheduling_read::source_sql(sql.into(), native);
    let mut open = conn
        .prepare_cached(&source(&open_improvements()))
        .map_err(storage)?;
    let mut requests = open.query([]).map_err(storage)?;
    while let Some(request) = requests.next().map_err(storage)? {
        let text: String = request.get(0).map_err(storage)?;
        let data: Value = serde_json::from_str(&text).map_err(storage)?;
        let ready = conn
            .prepare_cached(&source(
                "WITH request AS (SELECT ?1 AS data),
                 policy AS (SELECT revision,json_extract(data,'$.matching.expires_at') AS expires
                   FROM governance_records WHERE type='workflow_improvement_policy' AND id=?2),
                 run AS (SELECT json_extract(data,'$.status') AS status
                   FROM governance_records WHERE type='workflow_instance' AND id=?3)
                 SELECT coalesce(
                   coalesce((SELECT coalesce((SELECT revision FROM resource_versions
                       WHERE kind='governance' AND resource_id=?2),revision) FROM policy),0)
                     <> json_extract(data,'$.policy_revision')
                   OR (SELECT expires FROM policy)<=?4
                   OR (NOT EXISTS(SELECT 1 FROM run)
                     AND json_extract(data,'$.status') NOT IN ('awaiting_release','awaiting_decision'))
                   OR CASE json_extract(data,'$.lifecycle.can_advance')
                      WHEN 1 THEN (SELECT status FROM run) IN ('completed','failed','cancelled')
                      WHEN 0 THEN (SELECT status FROM run)<>'failed' END,0)
                 FROM request",
            ))
            .map_err(storage)?
            .query_row(
                rusqlite::params![
                    text,
                    data["policy_ref"].as_str(),
                    data["lifecycle"]["observed_execution_id"].as_str(),
                    now
                ],
                |row| row.get(0),
            )
            .map_err(storage)?;
        if ready {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The next 17 workflows with `status` that have work, after the id `after`.
pub(super) fn ready_workflows(
    conn: &Connection,
    clock: &ExecutionClockAnchor,
    memo: &StepFactsMemo,
    status: &str,
    after: Option<&str>,
) -> Result<Vec<String>> {
    // The facts and the records they describe come from one snapshot.
    let tx = crate::connection_pool::read_transaction(conn).map_err(storage)?;
    let facts = memo.unfinished_records(&tx)?;
    let ids = tx
        .prepare_cached(&format!("SELECT c.id FROM json_each(?4) f JOIN governance_records c ON c.id=f.key WHERE c.type='workflow_instance' AND json_extract(c.data,'$.status')=?5 AND c.id>?6 AND ({WORKFLOW_READY} OR {WORKFLOW_TIME_READY}) ORDER BY c.id LIMIT 17"))
        .map_err(storage)?
        .query_map(
            rusqlite::params![clock.wall_ms, clock.process_epoch, clock.monotonic_ms, facts, status, after.unwrap_or("")],
            |row| row.get(0),
        )
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)?;
    tx.commit().map_err(storage)?;
    Ok(ids)
}

pub(super) fn domain_workflow_running(conn: &Connection, project: &str) -> Result<bool> {
    // A workflow header stays running between steps and while a human is
    // deciding. A running subflow wrapper represents its child, not a worker.
    conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM governance_records i
            WHERE i.type='workflow_instance' AND json_extract(i.data,'$.project_id')=?1
              AND json_extract(i.data,'$.status') NOT IN ('completed','cancelled','skipped')
              AND (
                (json_extract(i.data,'$.status')='running'
                    AND coalesce(json_extract(i.data,'$.paused'),0)=0
                    AND coalesce(json_array_length(i.data,'$.steps'),0)=0)
                OR EXISTS(SELECT 1 FROM json_each(i.data,'$.steps') s
                    WHERE json_extract(s.value,'$.status')='running'
                      AND NOT EXISTS(SELECT 1 FROM governance_records child
                          WHERE child.type='workflow_instance'
                            AND json_extract(child.data,'$.project_id')=?1
                            AND json_extract(child.data,'$.parent_execution_id')=json_extract(s.value,'$.id')))
              )
        ) OR EXISTS(
            SELECT 1 FROM governance_records c
            JOIN governance_records i ON i.id=json_extract(c.data,'$.root_instance_id')
            JOIN turns t ON t.session_id=json_extract(c.data,'$.session_id')
            WHERE c.type='workflow_controller' AND json_extract(c.data,'$.project_id')=?1
              AND i.type='workflow_instance' AND json_extract(i.data,'$.project_id')=?1
              AND json_extract(i.data,'$.status') NOT IN ('completed','cancelled','skipped')
              AND t.status IN ('dispatching','running')
        )",
        [project],
        |row| row.get(0),
    )
    .map_err(storage)
}

pub(super) fn native_prepared(conn: &Connection, id: &str) -> Result<bool> {
    let _span = performance::Span::new("runtime.pending_read");
    conn.query_row("SELECT EXISTS(SELECT 1 FROM governance_records WHERE id=?1 AND type='platform_call' AND json_extract(data,'$.status')='prepared' AND json_type(data,'$.request.caller')='object')",[id],|row|row.get(0)).map_err(storage)
}

#[cfg(test)]
fn controller_calls_pending(conn: &Connection) -> Result<bool> {
    controller_calls_from(conn, false)
}
// The status comes first on its own, so that SQLite answers from the index and does not parse
// every call a manager ever made.
const CONTROLLER_CALLS: &str = "SELECT EXISTS(SELECT 1 FROM governance_records c
    WHERE c.type='controller_tool_call' AND json_extract(c.data,'$.status') IN ('prepared','succeeded','failed')
      AND (json_extract(c.data,'$.status')='prepared'
        OR NOT EXISTS(SELECT 1 FROM governance_records r WHERE r.type='controller_tool_reply' AND r.definition_id=c.id)))";
pub(super) fn controller_calls_from(conn: &Connection, native: bool) -> Result<bool> {
    let _span = performance::Span::new("runtime.pending_read");
    let sql = crate::scheduling_read::source_sql(CONTROLLER_CALLS.into(), native);
    crate::scheduling_read::observed_row(conn, &sql, [], |row| row.get(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn database() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE turns(id TEXT,session_id TEXT,status TEXT,cancel_requested BOOLEAN);
            CREATE TABLE executions(session_id TEXT,writer_revoked BOOLEAN);
            CREATE TABLE governance_records(id TEXT,type TEXT,definition_id TEXT,data JSON,scope TEXT,immutable INTEGER);
            CREATE TABLE workflow_display_steps(instance_id TEXT,execution_id TEXT,data JSON);
            CREATE TABLE events(id INTEGER,kind TEXT,detail TEXT);
            CREATE TABLE orchestration_leases(controller_id TEXT,root_instance_id TEXT);",
        )
        .unwrap();
        conn
    }
    fn record(conn: &Connection, id: &str, kind: &str, parent: &str, data: Value) {
        conn.execute(
            "INSERT INTO governance_records(id,type,definition_id,data) VALUES(?1,?2,?3,?4)",
            rusqlite::params![id, kind, parent, data.to_string()],
        )
        .unwrap();
    }
    #[test]
    fn a_revoked_paused_controller_is_scheduled_only_to_close_terminal_work() {
        let conn = database();
        record(
            &conn,
            "root",
            "workflow_instance",
            "owner",
            json!({"project_id":"project","root_instance_id":"root","status":"running"}),
        );
        record(
            &conn,
            "driver",
            "workflow_driver",
            "root",
            json!({"mode":"rust"}),
        );
        record(
            &conn,
            "manager",
            "workflow_controller",
            "owner",
            json!({"project_id":"project","root_instance_id":"root","status":"paused","session_id":"session"}),
        );
        assert!(!controllers(&conn, &utc_clock()).unwrap());
        conn.execute("UPDATE governance_records SET data=json_set(data,'$.status','completed') WHERE id='root'", []).unwrap();
        assert!(controllers(&conn, &utc_clock()).unwrap());
        conn.execute(
            "INSERT INTO orchestration_leases VALUES('manager','root')",
            [],
        )
        .unwrap();
        assert!(!controllers(&conn, &utc_clock()).unwrap());
        conn.execute("UPDATE orchestration_leases SET root_instance_id=NULL", [])
            .unwrap();
        conn.execute("INSERT INTO turns VALUES('turn','session','running',0)", [])
            .unwrap();
        assert!(!controllers(&conn, &utc_clock()).unwrap());
        conn.execute("UPDATE turns SET status='completed'", [])
            .unwrap();
        assert!(controllers(&conn, &utc_clock()).unwrap());
    }
    #[test]
    fn native_ready_hint_distinguishes_prepared_callers_from_workflow_tools_and_replays() {
        let conn = database();
        record(
            &conn,
            "native",
            "platform_call",
            "step",
            json!({"status":"prepared","request":{"caller":{"request_id":7}}}),
        );
        record(
            &conn,
            "workflow",
            "platform_call",
            "step",
            json!({"status":"prepared","request":{"caller":null}}),
        );
        record(
            &conn,
            "done",
            "platform_call",
            "step",
            json!({"status":"succeeded","request":{"caller":{"request_id":8}}}),
        );
        assert!(native_prepared(&conn, "native").unwrap());
        for id in ["workflow", "done", "missing"] {
            assert!(!native_prepared(&conn, id).unwrap());
        }
        conn.execute(
            "UPDATE governance_records SET data=?1 WHERE id='native'",
            [json!({"status":"running","request":{"caller":{"request_id":7}}}).to_string()],
        )
        .unwrap();
        assert!(!native_prepared(&conn, "native").unwrap());
    }
    #[test]
    fn count_preserves_unknown_writer_slots_without_multiplying_execution_joins() {
        let conn = database();
        for status in [
            "queued",
            "dispatching",
            "running",
            "waiting_interaction",
            "needs_reconciliation",
            "completed",
            "failed",
            "cancelled",
        ] {
            conn.execute("INSERT INTO turns VALUES(?1,'session',?1,0)", [status])
                .unwrap();
        }
        conn.execute_batch(
            "INSERT INTO executions VALUES('session',0),('session',0),('session',1);",
        )
        .unwrap();
        assert_eq!(scheduling_read::running(&conn).unwrap(), 4);
        conn.execute_batch("UPDATE executions SET writer_revoked=1; DELETE FROM turns WHERE status!='needs_reconciliation';").unwrap();
        assert_eq!(scheduling_read::running(&conn).unwrap(), 0);
    }
    #[test]
    fn undelivered_controller_calls_remain_schedulable_until_reply() {
        let conn = database();
        record(
            &conn,
            "call",
            "controller_tool_call",
            "manager",
            json!({"status":"succeeded"}),
        );
        assert!(controller_calls_pending(&conn).unwrap());
        record(
            &conn,
            "reply",
            "controller_tool_reply",
            "call",
            json!({"status":"worker_unavailable"}),
        );
        assert!(!controller_calls_pending(&conn).unwrap());
    }
    #[test]
    fn idle_hints_do_not_restore_unrelated_history() {
        let conn = database();
        record(
            &conn,
            "bad-history",
            "snapshot",
            "old",
            json!({"source_view":{"missing":"historical-source"}}),
        );
        record(
            &conn,
            "controller",
            "workflow_controller",
            "root",
            json!({"status":"paused"}),
        );
        assert!(!controllers(&conn, &utc_clock()).unwrap());
        assert_eq!(scheduling_read::running(&conn).unwrap(), 0);
    }

    #[test]
    fn external_watches_reach_controller_without_a_workflow_event() {
        let conn = database();
        let mut c = json!({"status":"active","run_state":"waiting","root_instance_id":"root",
            "epoch":6,"bootstrap_epoch":6,"source_cursor":100});
        record(&conn, "ctl", "workflow_controller", "root", c.clone());
        assert!(!controllers(&conn, &utc_clock()).unwrap());
        for (watch, expected) in [
            (
                json!({"delegations":[{"id":"original","status":"in_flight"}]}),
                true,
            ),
            (json!({"service_watch":{"awaiting_update":true}}), true),
            (
                json!({"delegations":[],"service_watch":{"awaiting_update":false}}),
                false,
            ),
        ] {
            c["checkpoint"] = watch;
            conn.execute(
                "UPDATE governance_records SET data=?1 WHERE id='ctl'",
                [c.to_string()],
            )
            .unwrap();
            assert_eq!(controllers(&conn, &utc_clock()).unwrap(), expected);
        }
    }

    #[test]
    fn waiting_controller_still_observes_its_live_or_failed_native_turn() {
        let conn = database();
        record(
            &conn,
            "controller",
            "workflow_controller",
            "root",
            json!({"status":"active","run_state":"waiting","session_id":"manager","epoch":1,"bootstrap_epoch":1,"source_cursor":0}),
        );
        assert!(!controllers(&conn, &utc_clock()).unwrap());
        conn.execute("INSERT INTO turns VALUES('turn','manager','running',0)", [])
            .unwrap();
        assert!(controllers(&conn, &utc_clock()).unwrap());
        conn.execute("UPDATE turns SET status='completed'", [])
            .unwrap();
        assert!(!controllers(&conn, &utc_clock()).unwrap());
        conn.execute("UPDATE turns SET status='failed'", [])
            .unwrap();
        assert!(controllers(&conn, &utc_clock()).unwrap());
        conn.execute("UPDATE turns SET status='cancelled'", [])
            .unwrap();
        assert!(controllers(&conn, &utc_clock()).unwrap());
    }

    #[test]
    fn waiting_controller_observes_its_terminal_root_after_reading_the_last_event() {
        let conn = database();
        let mut controller = json!({"status":"active","run_state":"waiting","session_id":"manager","root_instance_id":"root","epoch":1,"bootstrap_epoch":1,"source_cursor":100});
        record(
            &conn,
            "controller",
            "workflow_controller",
            "root",
            controller.clone(),
        );
        record(
            &conn,
            "unrelated",
            "workflow_instance",
            "project",
            json!({"status":"completed"}),
        );
        record(
            &conn,
            "root",
            "workflow_instance",
            "project",
            json!({"status":"running"}),
        );
        conn.execute(
            "INSERT INTO turns VALUES('turn','manager','completed',0)",
            [],
        )
        .unwrap();
        assert!(!controllers(&conn, &utc_clock()).unwrap());

        for terminal in ["completed", "cancelled"] {
            conn.execute(
                "UPDATE governance_records SET data=?1 WHERE id='root'",
                [json!({"status":terminal}).to_string()],
            )
            .unwrap();
            assert!(controllers(&conn, &utc_clock()).unwrap());
        }
        controller["status"] = json!("closed");
        conn.execute(
            "UPDATE governance_records SET data=?1 WHERE id='controller'",
            [controller.to_string()],
        )
        .unwrap();
        assert!(!controllers(&conn, &utc_clock()).unwrap());
    }

    #[test]
    fn a_manager_held_for_its_provider_is_due_only_at_the_wake_up_or_when_its_work_ends() {
        let conn = database();
        record(
            &conn,
            "root",
            "workflow_instance",
            "root",
            json!({"status":"running"}),
        );
        record(
            &conn,
            "manager",
            "workflow_controller",
            "owner",
            json!({"status":"active","run_state":"rate_limited","root_instance_id":"root","epoch":2,
                "bootstrap_epoch":1,"resume_at":5_000,"provider_wait":{"state":"waiting"}}),
        );
        let at = |wall_ms| ExecutionClockAnchor {
            wall_ms,
            ..utc_clock()
        };
        let root = |data: Value| {
            conn.execute(
                "UPDATE governance_records SET data=?1 WHERE id='root'",
                [data.to_string()],
            )
            .unwrap();
        };
        assert!(!controllers(&conn, &at(4_999)).unwrap());
        assert!(controllers(&conn, &at(5_000)).unwrap());
        root(json!({"status":"running","paused":true}));
        assert!(!controllers(&conn, &at(5_000)).unwrap());
        root(json!({"status":"cancelled"}));
        assert!(controllers(&conn, &at(1)).unwrap());
    }

    #[test]
    fn only_a_legacy_wakeup_count_suspension_is_automatically_recoverable() {
        let conn = database();
        let mut data = json!({"status":"budget_exhausted","run_state":"waiting","epoch":1,"bootstrap_epoch":1,"reason":"编排唤醒预算已耗尽，请恢复或补充指令"});
        record(
            &conn,
            "controller",
            "workflow_controller",
            "root",
            data.clone(),
        );
        assert!(controllers(&conn, &utc_clock()).unwrap());
        for (status, reason) in [
            ("budget_exhausted", "经理轮次超时，已请求停止"),
            ("paused", "编排唤醒预算已耗尽，请恢复或补充指令"),
            ("failed", "原经理轮次失败"),
            ("needs_reconciliation", "原经理轮次结果未知"),
            ("closed", ""),
        ] {
            data["status"] = json!(status);
            data["reason"] = json!(reason);
            conn.execute(
                "UPDATE governance_records SET data=?1 WHERE id='controller'",
                [data.to_string()],
            )
            .unwrap();
            assert!(
                !controllers(&conn, &utc_clock()).unwrap(),
                "{status}: {reason}"
            );
        }
    }

    #[test]
    fn an_unstarted_workbench_waits_without_bootstrap_polling_until_a_real_message() {
        let conn = database();
        record(
            &conn,
            "workbench",
            "workflow_controller",
            "project",
            json!({"status":"active","workspace_only":true,"run_state":"waiting","epoch":1,"bootstrap_epoch":0}),
        );
        assert!(!controllers(&conn, &utc_clock()).unwrap());
        record(
            &conn,
            "message",
            "controller_input",
            "workbench",
            json!({"consumed":false}),
        );
        assert!(controllers(&conn, &utc_clock()).unwrap());
        conn.execute(
            "UPDATE governance_records SET data=?1 WHERE id='message'",
            [json!({"consumed":true}).to_string()],
        )
        .unwrap();
        assert!(!controllers(&conn, &utc_clock()).unwrap());
    }
}

#[cfg(test)]
#[path = "runtime_hint_tests.rs"]
mod hint_tests;

#[cfg(test)]
mod domain_uninstall_tests {
    use super::*;

    #[test]
    fn uninstall_activity_tracks_running_steps_and_controller_turns() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE governance_records (id TEXT, type TEXT, data TEXT);
             CREATE TABLE turns (session_id TEXT, status TEXT);",
        )
        .unwrap();
        let workflow = |status: &str, steps: Value| json!({"project_id":"project","status":status,"steps":steps});
        let set_workflows = |rows: &[Value]| {
            conn.execute("DELETE FROM governance_records", []).unwrap();
            for row in rows {
                conn.execute(
                    "INSERT INTO governance_records VALUES (json_extract(?1,'$.id'), 'workflow_instance', ?1)",
                    [row.to_string()],
                )
                .unwrap();
            }
        };
        for status in [
            "queued",
            "blocked",
            "waiting_input",
            "waiting_confirmation",
            "failed",
            "needs_reconciliation",
            "completed",
            "cancelled",
        ] {
            set_workflows(&[workflow(status, json!([]))]);
            assert!(
                !domain_workflow_running(&conn, "project").unwrap(),
                "{status}"
            );
        }
        let wrapper = workflow("running", json!([{"id":"parent","status":"running"}]));
        set_workflows(std::slice::from_ref(&wrapper));
        assert!(domain_workflow_running(&conn, "project").unwrap());
        let mut child = workflow(
            "running",
            json!([{"id":"worker","status":"waiting_confirmation"}]),
        );
        child["parent_execution_id"] = json!("parent");
        set_workflows(&[wrapper.clone(), child.clone()]);
        assert!(!domain_workflow_running(&conn, "project").unwrap());

        child["steps"][0]["status"] = json!("running");
        child["paused"] = json!(true);
        set_workflows(&[wrapper, child]);
        assert!(domain_workflow_running(&conn, "project").unwrap());
        assert!(!domain_workflow_running(&conn, "another-project").unwrap());

        let mut root = workflow("running", json!([{"id":"step","status":"blocked"}]));
        root["id"] = json!("root");
        root["paused"] = json!(true);
        set_workflows(&[root]);
        assert!(!domain_workflow_running(&conn, "project").unwrap());
        conn.execute(
            "INSERT INTO governance_records VALUES ('controller', 'workflow_controller', ?1)",
            [
                json!({"project_id":"project","root_instance_id":"root","session_id":"manager"})
                    .to_string(),
            ],
        )
        .unwrap();
        conn.execute("INSERT INTO turns VALUES ('manager','running')", [])
            .unwrap();
        assert!(domain_workflow_running(&conn, "project").unwrap());
        conn.execute("UPDATE governance_records SET data=json_set(data,'$.status','completed') WHERE id='root'", [])
            .unwrap();
        assert!(!domain_workflow_running(&conn, "project").unwrap());
        conn.execute(
            "UPDATE governance_records SET data=json_set(data,'$.status','queued') WHERE id='root'",
            [],
        )
        .unwrap();
        conn.execute("UPDATE turns SET status='waiting_interaction'", [])
            .unwrap();
        assert!(!domain_workflow_running(&conn, "project").unwrap());
    }
}
