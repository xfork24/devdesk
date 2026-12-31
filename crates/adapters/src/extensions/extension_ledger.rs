//! Indexed, namespace-scoped reads for the project extension ledger.
use crate::{
    Connection, load_table_filtered_params, project_records,
    runtime_queries::AFTER_UNFINISHED_WORK, storage,
};
use devdesk_core::concurrency::ResourceKey;
use devdesk_domain::{Result, err, require};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

pub(super) fn decode_key<T: DeserializeOwned + Serialize>(key: &ResourceKey) -> Result<T> {
    let parts =
        serde_json::from_str(&key.id).map_err(|_| err("invalid_params", "无效扩展记录标识"))?;
    require(
        serde_json::to_string(&parts).map_err(storage)? == key.id,
        "扩展记录标识必须使用规范形式",
    )?;
    Ok(parts)
}

pub(super) fn record_table(kind: &str) -> Option<&'static str> {
    match kind {
        "extension_operation" => Some("extension_operations"),
        "extension_resource" => Some("extension_resources"),
        _ => None,
    }
}

pub(super) fn summary_key(key: &ResourceKey) -> Result<Option<ResourceKey>> {
    let (extension, project) = match key.kind.as_str() {
        "extension_ops_runnable_page" => {
            let (extension, project, _): (String, String, String) = decode_key(key)?;
            (extension, project)
        }
        _ => return Ok(None),
    };
    Ok(Some(ResourceKey::new(
        "extension_project_summary",
        json!([extension, project]).to_string(),
    )))
}

pub(super) fn read(conn: &Connection, key: &ResourceKey) -> Result<Option<Value>> {
    if let Some(table) = record_table(&key.kind) {
        let (extension, project, id): (String, String, String) = decode_key(key)?;
        return Ok(load_table_filtered_params::<Value>(
            conn,
            table,
            "extension_id=?1 AND project_id=?2 AND id=?3",
            &[&extension, &project, &id],
        )?
        .pop());
    }
    match key.kind.as_str() {
        "extension_project_summary" => {
            let (extension, project): (String, String) = decode_key(key)?;
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM extension_operations WHERE extension_id=?1 AND project_id=?2 AND runnable=1),
                        EXISTS(SELECT 1 FROM extension_operations WHERE extension_id=?1 AND project_id=?2 AND blocking=1),
                        EXISTS(SELECT 1 FROM extension_resources WHERE extension_id=?1 AND project_id=?2 AND affects_catalog=1)",
                [&extension, &project],
                |row| Ok(json!({"runnable": row.get::<_, bool>(0)?, "blocking": row.get::<_, bool>(1)?, "affects_catalog": row.get::<_, bool>(2)?})),
            ).map(Some).map_err(storage)
        }
        "extension_project_status" => {
            let (extension, project, dedup, resource_type, namespace): (
                String,
                String,
                String,
                String,
                String,
            ) = decode_key(key)?;
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM extension_operations WHERE extension_id=?1 AND project_id=?2 AND (blocking OR review_required)),
                        EXISTS(SELECT 1 FROM extension_operations WHERE extension_id=?1 AND project_id=?2 AND dedup_key=?3),
                        EXISTS(SELECT 1 FROM extension_resources WHERE extension_id=?1 AND project_id=?2 AND resource_type=?4),
                        EXISTS(SELECT 1 FROM governance_records WHERE type='platform_call' AND owner_project=?2
                            AND substr(json_extract(data,'$.handler'),1,instr(json_extract(data,'$.handler'),'.')-1)=?5
                            AND json_extract(data,'$.status') IN ('prepared','running','needs_reconciliation'))",
                [&extension, &project, &dedup, &resource_type, &namespace],
                |row| Ok(json!({"pending":row.get::<_,bool>(0)?,"connection_exists":row.get::<_,bool>(1)?,
                    "resource_exists":row.get::<_,bool>(2)?,"platform_pending":row.get::<_,bool>(3)?})),
            ).map(Some).map_err(storage)
        }
        "extension_operation_identity" => {
            let (extension, id): (String, String) = decode_key(key)?;
            let mut rows = load_table_filtered_params::<Value>(
                conn,
                "extension_operations",
                "rowid IN (SELECT rowid FROM extension_operations WHERE extension_id=?1 AND id=?2 LIMIT 2)",
                &[&extension, &id],
            )?;
            require(rows.len() <= 1, "扩展操作归属存在歧义")?;
            Ok(rows.pop())
        }
        "extension_resource_page" | "extension_operation_page" => {
            let (extension, project, resource_type, offset, limit): (
                String,
                String,
                Option<String>,
                u64,
                u64,
            ) = decode_key(key)?;
            let table = if key.kind == "extension_resource_page" {
                "extension_resources"
            } else {
                "extension_operations"
            };
            project_records::scoped_extension_page(
                conn,
                table,
                &extension,
                &project,
                resource_type.as_deref(),
                offset,
                limit,
            )
            .map(Some)
        }
        "extension_unprovisioned_owner_page" => {
            let (extension, project, resource_type, operation_kind, after): (
                String,
                String,
                String,
                String,
                String,
            ) = decode_key(key)?;
            let mut query = conn.prepare_cached(&format!(
                "SELECT DISTINCT json_extract(w.data,'$.owner_id') AS owner_id
                 FROM governance_records w
                 JOIN projects p ON p.id=json_extract(w.data,'$.project_id')
                 WHERE (?2='' OR p.id=?2) AND w.type='workflow_instance'
                   AND json_extract(w.data,'$.status') NOT IN ('completed','failed','cancelled')
                   AND json_extract(w.data,'$.owner_id')>?5
                   AND json_extract(w.data,'$.owner_id')!=p.id
                   AND p.workspace_metadata IS NOT NULL
                   AND NOT EXISTS(SELECT 1 FROM extension_resources r WHERE r.extension_id=?1
                       AND r.project_id=p.id AND r.resource_type=?3 AND r.owner_id=json_extract(w.data,'$.owner_id'))
                   AND NOT EXISTS(SELECT 1 FROM extension_operations o WHERE o.extension_id=?1
                       AND o.project_id=p.id AND o.kind=?4 AND o.owner_id=json_extract(w.data,'$.owner_id'))
                   AND NOT {AFTER_UNFINISHED_WORK}
                 ORDER BY owner_id LIMIT 16"
            )).map_err(storage)?;
            let ids = query
                .query_map(
                    [
                        &extension,
                        &project,
                        &resource_type,
                        &operation_kind,
                        &after,
                    ],
                    |row| row.get::<_, String>(0),
                )
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?;
            Ok(Some(json!(ids)))
        }
        "extension_ops_runnable_page" => {
            let (extension, project, after): (String, String, String) = decode_key(key)?;
            let mut query = conn.prepare_cached(
                "SELECT id FROM extension_operations WHERE extension_id=?1 AND (?2='' OR project_id=?2) AND id>?3 AND runnable=1 ORDER BY id LIMIT 16",
            ).map_err(storage)?;
            let ids = query
                .query_map([&extension, &project, &after], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?;
            Ok(Some(json!(ids)))
        }
        "extension_op_by_dedup" => {
            let (extension, project, dedup): (String, String, String) = decode_key(key)?;
            Ok(load_table_filtered_params::<Value>(
                conn,
                "extension_operations",
                "extension_id=?1 AND project_id=?2 AND dedup_key=?3",
                &[&extension, &project, &dedup],
            )?
            .pop())
        }
        "extension_resource_by_owner" => {
            let (extension, project, resource_type, owner): (String, String, String, String) =
                decode_key(key)?;
            Ok(load_table_filtered_params::<Value>(
                conn,
                "extension_resources",
                "extension_id=?1 AND project_id=?2 AND resource_type=?3 AND owner_id=?4",
                &[&extension, &project, &resource_type, &owner],
            )?
            .pop())
        }
        _ => Err(err("invalid_params", "不支持的扩展资源类型")),
    }
}
