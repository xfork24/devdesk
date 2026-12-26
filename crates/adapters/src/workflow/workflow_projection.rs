//! Transactional display metadata. Canonical runtime facts remain resource
//! rows; these small projections never authorize control or replace sources.
use crate::*;
use devdesk_core::concurrency::*;
use std::collections::BTreeSet;
const STEP_FIELDS: &[&str] = &[
    "time_budget",
    "id",
    "node_id",
    "plan_revision_id",
    "step",
    "path",
    "round",
    "status",
    "input_digest",
    "outputs",
    "agent_revision_id",
    "step_session_id",
    "session_round",
    "previous_execution_id",
    "sequence",
    "session_id",
    "turn_id",
    "started",
    "finished",
];
pub(crate) fn step_metadata(value: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for key in STEP_FIELDS {
        out.insert((*key).into(), value[*key].clone());
    }
    let reason = value["reason"].as_str().unwrap_or("");
    out.insert(
        "reason".into(),
        json!(reason.chars().take(512).collect::<String>()),
    );
    out.insert(
        "reason_truncated".into(),
        json!(reason.chars().count() > 512),
    );
    if value["provider_wait"].is_object() {
        out.insert("provider_wait".into(), value["provider_wait"].clone());
    }
    if let Some(code) = value["failure"]["code"].as_str() {
        out.insert(
            "failure_code".into(),
            json!(code.chars().take(128).collect::<String>()),
        );
    }
    Value::Object(out)
}
// A header's `content_hash` says which record it and the step rows describe; readers and
// scheduling hints fall back to the record when it differs. Only a rebuild of both (`whole`)
// takes the record's digest. A header patch keeps the header's own, or an empty one when there
// was no header, which vouches for nothing and still parses as a record.
fn header(conn: &Connection, id: &str, whole: bool) -> Result<()> {
    conn.execute("INSERT INTO workflow_display_headers(instance_id,record) SELECT id,json_object('id',id,'type',type,'definition_id',definition_id,'scope',json(scope),'name',name,'revision',revision,'version',version,'created_at',created_at,'supersedes',supersedes,'immutable',json(CASE immutable WHEN 1 THEN 'true' ELSE 'false' END),'refs',json(refs),'content_hash',CASE WHEN ?2 THEN content_hash ELSE coalesce((SELECT json_extract(old.record,'$.content_hash') FROM workflow_display_headers old WHERE old.instance_id=?1),'') END,'data',json_remove(data,'$.steps','$.inputs')) FROM governance_records WHERE id=?1 AND type='workflow_instance' ON CONFLICT(instance_id) DO UPDATE SET record=excluded.record",rusqlite::params![id,whole]).map_err(storage)?;
    Ok(())
}
fn put_step(conn: &Connection, instance: &str, execution: &str, value: &Value) -> Result<()> {
    let key = serde_json::to_string(&(instance, execution)).map_err(storage)?;
    let revision: u64 = conn
        .query_row(
            "SELECT revision FROM resource_versions WHERE kind='workflow_step' AND resource_id=?1",
            [key],
            |r| r.get(0),
        )
        .map_err(storage)?;
    conn.execute("INSERT INTO workflow_display_steps(instance_id,execution_id,data,step_revision) VALUES(?1,?2,?3,?4) ON CONFLICT(instance_id,execution_id) DO UPDATE SET data=excluded.data,step_revision=excluded.step_revision",rusqlite::params![instance,execution,step_metadata(value).to_string(),revision]).map_err(storage)?;
    Ok(())
}
/// Carries a current header over to the digest a field patch is about to give its record.
/// Call before the record's own digest changes; a lagging header is left as it is.
pub(super) fn advance_header(conn: &Connection, id: &str, digest: &str) -> Result<()> {
    conn.execute(
        "UPDATE workflow_display_headers SET record=json_set(record,'$.content_hash',?2)
         WHERE instance_id=?1 AND json_extract(record,'$.content_hash')=(SELECT content_hash FROM governance_records WHERE id=?1)",
        rusqlite::params![id, digest],
    )
    .map_err(storage)?;
    Ok(())
}
pub(super) fn refresh_root(conn: &Connection, id: &str) -> Result<()> {
    header(conn, id, true)?;
    let data: String = conn
        .query_row(
            "SELECT data FROM governance_records WHERE id=?1 AND type='workflow_instance'",
            [id],
            |r| r.get(0),
        )
        .map_err(storage)?;
    let data: Value = serde_json::from_str(&data).map_err(storage)?;
    conn.execute(
        "DELETE FROM workflow_display_steps WHERE instance_id=?1",
        [id],
    )
    .map_err(storage)?;
    for step in data["steps"]
        .as_array()
        .ok_or_else(|| err("storage", "实际流程缺少步骤"))?
    {
        put_step(
            conn,
            id,
            step["id"]
                .as_str()
                .ok_or_else(|| err("storage", "实际步骤缺少身份"))?,
            step,
        )?;
    }
    Ok(())
}
/// A catalog rewrite may include legacy rows without a versioned preview.
pub(super) fn refresh_after_reset(conn: &Connection, id: &str) -> Result<()> {
    let rebuildable: bool = conn
        .query_row(
            "SELECT NOT EXISTS(
                SELECT 1 FROM governance_records root JOIN json_each(root.data,'$.steps') step
                WHERE root.id=?1 AND NOT EXISTS(
                    SELECT 1 FROM resource_versions rev WHERE rev.kind='workflow_step'
                      AND rev.resource_id=json_array(root.id,json_extract(step.value,'$.id'))))
             AND EXISTS(SELECT 1 FROM workflow_display_headers WHERE instance_id=?1)",
            [id],
            |row| row.get(0),
        )
        .map_err(storage)?;
    if rebuildable {
        refresh_root(conn, id)?;
    } else {
        conn.execute(
            "DELETE FROM workflow_display_steps WHERE instance_id=?1",
            [id],
        )
        .map_err(storage)?;
        conn.execute(
            "DELETE FROM workflow_display_headers WHERE instance_id=?1",
            [id],
        )
        .map_err(storage)?;
    }
    Ok(())
}

pub(super) fn commit(conn: &Connection, prepared: &PreparedChangeSet, native: bool) -> Result<()> {
    let mut roots = BTreeSet::new();
    for change in &prepared.changes {
        if change.resource.kind == "governance" && change.value["type"] == "workflow_instance" {
            refresh_root(conn, &change.resource.id)?;
            roots.insert(change.resource.id.clone());
        } else if change.resource.kind == "workflow_header" {
            header(conn, &change.resource.id, false)?;
            roots.insert(change.resource.id.clone());
        } else if matches!(
            change.resource.kind.as_str(),
            "workflow_step"
                | "workflow_step_replace"
                | "workflow_step_restore"
                | "workflow_step_delete"
                | "workflow_step_create"
        ) {
            let (instance, execution): (String, String) =
                serde_json::from_str(&change.resource.id).map_err(storage)?;
            if change.resource.kind != "workflow_step" {
                conn.execute(
                    "DELETE FROM workflow_display_steps WHERE instance_id=?1 AND execution_id=?2",
                    rusqlite::params![instance, execution],
                )
                .map_err(storage)?;
            }
            if change.resource.kind != "workflow_step_delete" {
                put_step(
                    conn,
                    &instance,
                    change.value["id"]
                        .as_str()
                        .ok_or_else(|| err("storage", "步骤变化缺少实际身份"))?,
                    &change.value,
                )?;
            }
            roots.insert(instance);
        }
    }
    let indexed = native && !roots.is_empty() && step_facts::indexed(conn)?;
    for id in roots {
        // A single published step already brought its exact local aggregate.
        // Native edits invalidate it in the same transaction.
        if indexed
            && !conn
                .cached_row(
                    "SELECT EXISTS(SELECT 1 FROM main.owner_rollup WHERE instance=?)",
                    [&id],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(storage)?
        {
            resource_commits::owners::rollup::seed(conn, &id)?;
        }
        conn.execute("UPDATE workflow_display_headers SET record=json_set(record,'$.revision',(SELECT revision FROM governance_records WHERE id=?1)) WHERE instance_id=?1",[id]).map_err(storage)?;
    }
    Ok(())
}
