use super::*;

pub(super) fn table(kind: &str) -> Result<&'static str> {
    match kind {
        "project" => Ok("projects"),
        "context" => Ok("contexts"),
        "document" => Ok("documents"),
        "session" => Ok("sessions"),
        "turn" => Ok("turns"),
        "interaction" => Ok("interactions"),
        "conversation_event" => Ok("conversation_events"),
        "proposal" => Ok("proposals"),
        "execution" => Ok("executions"),

        "orchestration_lease" => Ok("orchestration_leases"),
        "orchestration_wakeup" => Ok("orchestration_wakeups"),

        "snapshot" => Ok("snapshots"),
        "artifact" => Ok("artifacts"),

        "governance" => Ok("governance_records"),
        "runtime_installation" => Ok("runtime_installations"),
        "project_directory" => Ok("project_catalog"),
        _ => extension_ledger::record_table(kind)
            .ok_or_else(|| err("invalid_params", "不支持的资源类型")),
    }
}

pub(super) fn owner_documents(owner: &MaterialOwner) -> (&'static str, Vec<SqlValue>) {
    match owner {
        MaterialOwner::Global => ("project_id IS NULL", vec![]),
        MaterialOwner::Project { id } => ("project_id=?1", vec![SqlValue::Text(id.clone())]),
    }
}
