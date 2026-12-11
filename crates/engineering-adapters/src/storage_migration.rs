//! The v64 engineering rows and the v65 engineering extension use the same
//! domain types. Keep the legacy encodings at this boundary.
use super::*;
use rusqlite::{OptionalExtension, params, params_from_iter};

pub(super) fn legacy_archive(db: &Connection) -> Result<bool> {
    db.prepare("SELECT 1 FROM sqlite_schema WHERE type='table' AND name='repository_operations'")
        .map_err(storage)?
        .exists([])
        .map_err(storage)
}

pub(super) fn convert(db: &Connection) -> Result<()> {
    for (table, kind, query) in [
        ("repository_operations", "repository_operation",
         "SELECT json_object('id',id,'project_id',project_id,'action',json(action),'status',status,
                              'receipt',json(receipt),'reason',reason,'revision',revision) FROM repository_operations"),
        ("repository_worktrees", "repository_worktree",
         "SELECT json_object('id',id,'project_id',project_id,'owner_id',owner_id,'kind',kind,
                              'branch',branch,'path',path,'base',base,'operation_id',operation_id) FROM repository_worktrees"),
        ("heads", "head", "SELECT json_object('id',id,'project_id',project_id,'revision',revision) FROM heads"),
    ] {
        if !db.prepare("SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1")
            .map_err(storage)?.exists([table]).map_err(storage)? {
            continue; // Some v1 packs never included heads.
        }
        let mut query = db.prepare(query).map_err(storage)?;
        let mut rows = query.query([]).map_err(storage)?;
        while let Some(row) = rows.next().map_err(storage)? {
            let raw: String = row.get(0).map_err(storage)?;
            let value: Value = serde_json::from_str(&raw).map_err(storage)?;
            let result = convert_row(db, kind, value.clone());
            result.map_err(|error| error.with_context("v64 engineering row",
                json!({"table":table,"id":value["id"],"project_id":value["project_id"]})))?;
        }
    }
    Ok(())
}

fn convert_row(db: &Connection, kind: &str, value: Value) -> Result<()> {
    let id = value["id"]
        .as_str()
        .ok_or_else(|| err("storage", "v64 row identity missing"))?;
    let revision: Option<u64> = db
        .query_row(
            "SELECT revision FROM resource_versions WHERE kind=?1 AND resource_id=?2",
            params![kind, id],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    let (key, value, table, columns) = if kind == "repository_operation" {
        let op: RepositoryOperation = serde_json::from_value(value.clone()).map_err(storage)?;
        require(
            revision.is_none_or(|value| value == op.revision),
            "v64 operation revision mismatch",
        )?;
        // Preserve the legacy action and receipt fields. The domain types
        // validate their shape and compute the new ledger fields.
        let key = operation_key(&op.project_id, &op.id);
        let mut ledger = operation_value(&op);
        ledger["action"] = value["action"].clone();
        ledger["receipt"] = value["receipt"].clone();
        (
            key,
            ledger,
            "extension_operations",
            &[
                "extension_id",
                "project_id",
                "id",
                "owner_id",
                "kind",
                "dedup_key",
                "action",
                "status",
                "runnable",
                "blocking",
                "review_required",
                "receipt",
                "reason",
                "revision",
            ][..],
        )
    } else {
        let (change, raw) = if kind == "head" {
            let head: GitHead = serde_json::from_value(value.clone()).map_err(storage)?;
            (revision_change(&head, revision.unwrap_or(1)), value)
        } else {
            let work: RepositoryWorktree =
                serde_json::from_value(value.clone()).map_err(storage)?;
            (workspace_change(&work, revision.unwrap_or(1)), value)
        };
        let mut ledger = change.value;
        ledger["data"] = raw;
        (
            change.resource,
            ledger,
            "extension_resources",
            &[
                "extension_id",
                "project_id",
                "id",
                "resource_type",
                "owner_id",
                "slot_kind",
                "unique_key",
                "operation_id",
                "affects_catalog",
                "immutable_delete",
                "data",
                "revision",
            ][..],
        )
    };
    let sqlite_values: Vec<_> = columns
        .iter()
        .map(|column| match &value[column] {
            Value::Null => rusqlite::types::Value::Null,
            Value::Bool(b) => rusqlite::types::Value::Integer(i64::from(*b)),
            Value::Number(n) => n.as_i64().map_or_else(
                || rusqlite::types::Value::Text(n.to_string()),
                rusqlite::types::Value::Integer,
            ),
            Value::String(s) => rusqlite::types::Value::Text(s.clone()),
            value => rusqlite::types::Value::Text(value.to_string()),
        })
        .collect();
    let values = vec!["?"; columns.len()].join(",");
    db.execute(
        &format!(
            "INSERT INTO {table} ({}) VALUES ({values})",
            columns.join(",")
        ),
        params_from_iter(sqlite_values),
    )
    .map_err(storage)?;
    db.execute(
        "INSERT INTO resource_versions(kind,resource_id,revision) VALUES(?1,?2,?3)",
        params![key.kind, key.id, value["revision"].as_u64()],
    )
    .map_err(storage)?;
    Ok(())
}
