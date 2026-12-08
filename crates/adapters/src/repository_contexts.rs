//! Exact entity rows and collection predicates share one committed read snapshot.
use crate::{connection_pool::ConnectionPool, *};
use devdesk_core::{concurrency::*, repository_updates::*};

// A failed connection is idle unless its original attempt is queued for
// reconciliation or compatible recovery. Keep this in step with dispatch.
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
    // Cancellation can leave unresolved evidence on a stopped workflow. A
    // package change preserves that evidence and allows reopening it later.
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

pub(super) fn registration(
    pool: &ConnectionPool,
    project: &str,
) -> Result<RepositoryRegistrationFacts> {
    let _span = performance::Span::new("mutation_context.repository_registration");
    let connection = pool.read()?;
    let tx = connection.unchecked_transaction().map_err(storage)?;
    let facts = registration_on(&tx, project)?;
    tx.commit().map_err(storage)?;
    Ok(facts)
}
fn registration_on(conn: &Connection, project: &str) -> Result<RepositoryRegistrationFacts> {
    let [project_row, repository_scope, feature_scope]: [_; 3] = resource_commits::read_on(
        conn,
        &[
            ResourceKey::new("project", project),
            repository_collection(project),
            feature_collection(project),
        ],
    )?
    .try_into()
    .map_err(|_| err("storage", "仓库上下文读取不完整"))?;
    let (has_registration, has_mainline) = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM repository_operations WHERE project_id=?1 AND json_extract(action,'$.kind')='connect'),EXISTS(SELECT 1 FROM repository_worktrees WHERE project_id=?1 AND kind='mainline')",
            [project],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(storage)?;
    let has_features: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM governance_records WHERE owner_project=?1 AND type='domain_entity' AND json_extract(data,'$.deleted') IS NOT 1)",
            [project],
            |row| row.get(0),
        )
        .map_err(storage)?;
    Ok(RepositoryRegistrationFacts {
        project: project_row,
        repository_scope,
        feature_scope,
        has_features,
        has_registration,
        has_mainline,
    })
}
pub(super) fn connect_projection(
    pool: &ConnectionPool,
    project: &str,
    operation: &str,
) -> Result<devdesk_core::repository_projection::RepositoryConnectProjectionFacts> {
    let _span = performance::Span::new("mutation_context.repository_connect_projection");
    let connection = pool.read()?;
    let tx = connection.unchecked_transaction().map_err(storage)?;
    let registration = registration_on(&tx, project)?;
    let [operation_row, head, mainline]: [_; 3] = resource_commits::read_on(
        &tx,
        &[
            ResourceKey::new("repository_operation", operation),
            ResourceKey::new("head", format!("main:{project}")),
            ResourceKey::new("repository_worktree", project),
        ],
    )?
    .try_into()
    .map_err(|_| err("storage", "仓库接纳上下文读取不完整"))?;
    let (has_other_pending_operation,has_git_call)=tx.query_row("SELECT EXISTS(SELECT 1 FROM repository_operations WHERE project_id=?1 AND id!=?2 AND status!='completed'),EXISTS(SELECT 1 FROM governance_records WHERE type='platform_call' AND owner_project=?1 AND substr(json_extract(data,'$.request.definition.qualified_name'),1,4)='git.' AND json_extract(data,'$.status') IN ('prepared','running','needs_reconciliation'))",rusqlite::params![project,operation],|row|Ok((row.get(0)?,row.get(1)?))).map_err(storage)?;
    tx.commit().map_err(storage)?;
    Ok(
        devdesk_core::repository_projection::RepositoryConnectProjectionFacts {
            registration,
            operation: operation_row,
            head,
            mainline,
            has_other_pending_operation,
            has_git_call,
        },
    )
}
pub(super) fn refresh(pool: &ConnectionPool, project: &str) -> Result<RepositoryRefreshFacts> {
    let _span = performance::Span::new("mutation_context.repository_refresh");
    let connection = pool.read()?;
    let tx = connection.unchecked_transaction().map_err(storage)?;
    let [project_row, repository_scope, mainline, head]: [_; 4] = resource_commits::read_on(
        &tx,
        &[
            ResourceKey::new("project", project),
            repository_collection(project),
            ResourceKey::new("repository_worktree", project),
            ResourceKey::new("head", format!("main:{project}")),
        ],
    )?
    .try_into()
    .map_err(|_| err("storage", "主干上下文读取不完整"))?;
    let (has_pending_operation,has_git_call)=tx.query_row("SELECT EXISTS(SELECT 1 FROM repository_operations WHERE project_id=?1 AND status!='completed'),EXISTS(SELECT 1 FROM governance_records WHERE type='platform_call' AND owner_project=?1 AND substr(json_extract(data,'$.request.definition.qualified_name'),1,4)='git.' AND json_extract(data,'$.status') IN ('prepared','running','needs_reconciliation'))",[project],|row|Ok((row.get(0)?,row.get(1)?))).map_err(storage)?;
    tx.commit().map_err(storage)?;
    Ok(RepositoryRefreshFacts {
        project: project_row,
        repository_scope,
        mainline,
        head,
        has_pending_operation,
        has_git_call,
    })
}

#[cfg(test)]
mod activity_tests {
    use super::*;

    #[test]
    fn package_change_preserves_stopped_reconciliation_but_blocks_live_work() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE governance_records (id TEXT, type TEXT, owner_project TEXT, definition_id TEXT, data JSON);
             CREATE TABLE repository_operations (project_id TEXT, status TEXT, action JSON, reason TEXT);
             CREATE TABLE turns (project_id TEXT, session_id TEXT, status TEXT);
             CREATE TABLE executions (session_id TEXT, writer_revoked BOOLEAN);",
        )
        .unwrap();
        let put = |id: &str, kind: &str, data: Value| {
            conn.execute("DELETE FROM governance_records WHERE id=?1", [id])
                .unwrap();
            conn.execute(
                "INSERT INTO governance_records VALUES (?1,?2,'project',?1,?3)",
                rusqlite::params![id, kind, data.to_string()],
            )
            .unwrap();
        };
        let workflow = |status, cancelled, step_status| {
            put(
                "root",
                "workflow_instance",
                json!({
                    "project_id":"project","status":status,"cancel_requested":cancelled,
                    "steps":[{"id":"step","status":step_status}]
                }),
            );
        };
        let activity = || domain_project_activity(&conn, "project").unwrap();
        for (status, cancelled, step_status) in [
            ("running", true, "needs_reconciliation"),
            ("needs_reconciliation", false, "needs_reconciliation"),
            ("needs_reconciliation", true, "running"),
            ("needs_reconciliation", true, "queued"),
        ] {
            workflow(status, cancelled, step_status);
            assert_eq!(activity()["package_change_blocked"], true);
        }

        workflow("needs_reconciliation", true, "needs_reconciliation");
        put("step-session", "configured_session", json!({}));
        conn.execute("INSERT INTO executions VALUES ('step-session',0)", [])
            .unwrap();
        assert_eq!(activity()["package_change_blocked"], true);
        conn.execute("UPDATE executions SET writer_revoked=1", [])
            .unwrap();

        put("call", "platform_call", json!({"status":"running"}));
        assert_eq!(activity()["package_change_blocked"], true);
        put(
            "call",
            "platform_call",
            json!({"status":"needs_reconciliation","remote_effect":"unknown"}),
        );
        put(
            "review",
            "workflow_reconciliation",
            json!({"status":"inspecting"}),
        );
        assert_eq!(activity()["package_change_blocked"], true);
        put(
            "review",
            "workflow_reconciliation",
            json!({"status":"unresolved"}),
        );
        assert_eq!(activity()["package_change_blocked"], false);
        assert_eq!(activity()["active_when_removed"], true);

        conn.execute(
            "INSERT INTO repository_operations VALUES ('project','needs_reconciliation',?1,'unknown')",
            [json!({"kind":"create_worktree"}).to_string()],
        )
        .unwrap();
        assert_eq!(activity()["package_change_blocked"], true);
    }
}
