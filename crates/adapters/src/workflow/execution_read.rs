//! Bounded execution-page facts, read from one committed snapshot.
use crate::{connection_pool::ConnectionPool, step_facts::StepFactsMemo, *};
use devdesk_core::read_models::*;
use rusqlite::{OptionalExtension, params};

pub(super) fn project(conn: &Connection, id: &str) -> Result<Project> {
    load_table_filtered_params(conn, "projects", "id=?1", &[&id])?
        .into_iter()
        .next()
        .ok_or_else(|| err("not_found", "项目不存在"))
}

// One row per workflow owner with actionable steps under its current workflow root.
// `?2` holds the step facts of every unfinished workflow, see `step_facts`.
const OWNER_ACTIVITY: &str = "SELECT coalesce(sum(running),0),coalesce(sum(waiting_confirmation),0),coalesce(sum(blocked),0) FROM (
    SELECT max(json_extract(f.value,'$.running') OR json_extract(f.value,'$.provider_waiting')) AS running,
           max(json_extract(f.value,'$.waiting_confirmation')) AS waiting_confirmation,
           max(json_extract(f.value,'$.failed') OR json_extract(f.value,'$.reconciling')
             OR json_extract(f.value,'$.waiting_input')) AS blocked
    FROM workflow_display_headers root
    JOIN workflow_display_headers h ON h.instance_id=root.instance_id
        OR json_extract(h.record,'$.data.root_instance_id')=root.instance_id
    JOIN json_each(?2) f ON f.key=h.instance_id
    WHERE coalesce(json_extract(root.record,'$.data.project_id'),?1)=?1
      AND json_extract(root.record,'$.data.parent_execution_id') IS NULL
      AND json_extract(root.record,'$.data.status') NOT IN ('completed','cancelled')
      AND coalesce(json_extract(h.record,'$.data.project_id'),?1)=?1
    GROUP BY json_extract(root.record,'$.data.owner_id')
)";

pub(super) fn activity_counts(
    conn: &Connection,
    project: &str,
    memo: &StepFactsMemo,
) -> Result<(u64, u64, u64)> {
    let facts = memo.unfinished_headers(conn)?;
    conn.cached_row(OWNER_ACTIVITY, params![project, facts], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })
    .map_err(crate::sqlite_storage)
}

pub(super) fn workspace(
    pool: &ConnectionPool,
    id: &str,
    query: &ExecutionWorkspaceQuery,
) -> Result<ExecutionWorkspace> {
    let _span = performance::Span::new("read_model.execution_workspace");
    crate::connection_pool::snapshot(|| {
        let conn = pool.scoped_read(crate::resource_commits::owners::ReadScope::Directory)?;
        let tx = crate::connection_pool::read_transaction(&conn).map_err(crate::sqlite_storage)?;
        let result = workspace_on(&tx, id, query)?;
        tx.commit().map_err(crate::sqlite_storage)?;
        Ok(result)
    })
}
pub(super) fn workspace_on(
    tx: &Connection,
    id: &str,
    query: &ExecutionWorkspaceQuery,
) -> Result<ExecutionWorkspace> {
    require(
        query.limit > 0
            && query.limit <= 100
            && query.feature_offset <= 1_000_000
            && query.task_offset <= 1_000_000,
        "无效的执行分页",
    )?;
    let current = project(tx, id)?;
    let total_features = 0;
    let features = Vec::new();
    let detail = None;
    let owners =
        std::iter::once(id).chain(query.feature_id.as_deref().filter(|owner| *owner != id));
    let mut workflow_roots = Vec::new();
    let mut statement = tx.prepare_cached("SELECT i.id,substr(i.name,1,128),i.revision,json_extract(i.data,'$.owner_id'),coalesce(json_extract(i.data,'$.root_instance_id'),i.id),json_extract(i.data,'$.parent_execution_id'),json_extract(i.data,'$.active_plan_revision_id'),json_extract(i.data,'$.workflow_ref'),json_extract(i.data,'$.status'),json_extract(i.data,'$.plan.standard_ref'),json_extract(i.data,'$.plan.harness_permission_ref') FROM governance_records i WHERE i.type='workflow_instance' AND i.definition_id=?1 AND i.owner_project=?2 AND json_extract(i.data,'$.owner_id')=?1 AND coalesce(json_extract(i.data,'$.project_id'),?2)=?2 AND (json_extract(i.data,'$.parent_execution_id') IS NULL OR EXISTS(SELECT 1 FROM governance_records v WHERE v.type='workflow_invocation' AND v.owner_project=?2 AND json_extract(v.data,'$.child_instance_id')=i.id AND json_extract(v.data,'$.member_identity')=?1)) ORDER BY i.rowid DESC LIMIT 1").map_err(crate::sqlite_storage)?;
    for owner in owners {
        if let Some(root) = statement
            .query_row(params![owner, id], |row| {
                Ok(WorkRootMetadata {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    revision: row.get(2)?,
                    r#type: "workflow_instance",
                    work_root: true,
                    metadata_only: true,
                    data: WorkRootState {
                        owner_id: row.get(3)?,
                        root_instance_id: row.get(4)?,
                        parent_execution_id: row.get(5)?,
                        active_plan_revision_id: row.get(6)?,
                        workflow_ref: row.get(7)?,
                        status: row.get(8)?,
                        plan: PlanSelectionSummary {
                            standard_ref: row.get(9)?,
                            harness_permission_ref: row.get(10)?,
                        },
                    },
                })
            })
            .optional()
            .map_err(crate::sqlite_storage)?
        {
            workflow_roots.push(root);
        }
    }
    drop(statement);
    if crate::step_facts::indexed(tx)? {
        for root in &mut workflow_roots {
            if let Some(rev) = tx
                .cached_row(
                    "SELECT revision FROM owner_rollup WHERE instance=?",
                    [&root.id],
                    |r| r.get::<_, u64>(0),
                )
                .optional()
                .map_err(crate::sqlite_storage)?
            {
                root.revision = rev;
            }
        }
    }
    let cursor = tx
        .query_row("SELECT coalesce(max(id),0) FROM events", [], |row| {
            row.get(0)
        })
        .map_err(crate::sqlite_storage)?;
    let repository_ready = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM extension_resources WHERE affects_catalog=1)",
            [],
            |row| row.get(0),
        )
        .map_err(crate::sqlite_storage)?;
    Ok(ExecutionWorkspace {
        kind: "execution_workspace",
        project_id: id.into(),
        cursor,
        active_project: current,
        repository_ready,
        features,
        total_features,
        detail,
        workflow_roots,
        observed_only: true,
    })
}
