//! Stored driver modes were renamed: `agent` to `agent-workflow` and `agent_auto` to `agent-auto`.
//! The offline upgrade rewrites them once, only where a record holds a driver mode.
use super::*;
use rusqlite::OptionalExtension;

/// Record type and the path of the driver mode inside its data.
const GOVERNANCE: [(&str, &str); 6] = [
    ("project_configuration", "$.orchestration.mode"),
    ("work_configuration", "$.orchestration.mode"),
    ("workflow_plan_request", "$.payload.orchestration.mode"),
    ("workflow_driver", "$.mode"),
    ("workflow_segment", "$.driver_mode"),
    ("workflow_improvement_request", "$.delivery_scheduling.mode"),
];
const SOURCES: [(&str, &str); 1] = [("project_configuration", "$.orchestration.mode")];
const FROZEN: &str = "governance_immutable_update";

fn places() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    let governance = GOVERNANCE.map(|(kind, path)| ("governance_records", kind, path));
    let sources = SOURCES.map(|(kind, path)| ("source_definitions", kind, path));
    governance.into_iter().chain(sources)
}

fn condition(table: &str) -> String {
    format!("FROM {table} WHERE type=?1 AND json_extract(data,?2) IN ('agent','agent_auto')")
}

/// Whether a current project database still names a driver the old way.
pub(super) fn stale(db: &Connection) -> Result<bool> {
    for (table, kind, path) in places() {
        let found = db
            .prepare(&format!("SELECT 1 {} LIMIT 1", condition(table)))
            .and_then(|mut query| query.exists([kind, path]))
            .map_err(storage)?;
        if found {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Frozen records keep every other byte of meaning, so their guard is lifted inside this
/// transaction alone and restored verbatim.
pub(super) fn rename(tx: &Connection) -> Result<()> {
    let guard: Option<String> = tx
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type='trigger' AND name=?1",
            [FROZEN],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    if guard.is_some() {
        tx.execute_batch(&format!("DROP TRIGGER {FROZEN}"))
            .map_err(storage)?;
    }
    for (table, kind, path) in places() {
        tx.execute(
            &format!(
                "UPDATE {table} SET data=json_set(data,?2,CASE json_extract(data,?2)
                 WHEN 'agent' THEN 'agent-workflow' ELSE 'agent-auto' END)
                 WHERE rowid IN (SELECT rowid {})",
                condition(table)
            ),
            [kind, path],
        )
        .map_err(storage)?;
    }
    if let Some(sql) = guard {
        tx.execute_batch(&sql).map_err(storage)?;
    }
    Ok(())
}
