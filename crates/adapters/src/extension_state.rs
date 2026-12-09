//! Isolated OCC-versioned SQLite persistence for L1 platform extensions.
use crate::{Connection, storage};
use devdesk_core::ExtensionRecord;
use devdesk_domain::{ErrorCode, Result, err_code, require};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

const CREATE_TABLE_SQL: &str = "
CREATE TABLE IF NOT EXISTS extension_state (
    extension_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    revision INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (extension_id, key)
);
";

fn validate_key(extension_id: &str, key: &str) -> Result<()> {
    require(
        !extension_id.trim().is_empty() && extension_id.len() <= 128,
        "扩展状态标识无效",
    )?;
    require(!key.trim().is_empty() && key.len() <= 256, "扩展状态键无效")
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn ensure_table(conn: &Connection) -> Result<()> {
    conn.execute_batch(CREATE_TABLE_SQL).map_err(storage)
}

pub(crate) fn get(
    conn: &Connection,
    extension_id: &str,
    key: &str,
) -> Result<Option<ExtensionRecord>> {
    validate_key(extension_id, key)?;
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='extension_state')",
            [],
            |r| r.get(0),
        )
        .map_err(storage)?;
    if !exists {
        return Ok(None);
    }
    let row: Option<(String, i64, i64)> = conn
        .query_row(
            "SELECT value, revision, updated_at FROM extension_state WHERE extension_id=?1 AND key=?2",
            params![extension_id, key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(storage)?;
    row.map(|(raw, rev, updated_at)| {
        Ok(ExtensionRecord {
            extension_id: extension_id.to_owned(),
            key: key.to_owned(),
            value: serde_json::from_str(&raw).map_err(storage)?,
            revision: rev.max(0) as u64,
            updated_at,
        })
    })
    .transpose()
}

pub(crate) fn put(
    conn: &mut Connection,
    extension_id: &str,
    key: &str,
    expected_revision: Option<u64>,
    value: &Value,
) -> Result<ExtensionRecord> {
    validate_key(extension_id, key)?;
    ensure_table(conn)?;
    let encoded = serde_json::to_string(value).map_err(storage)?;
    let updated_at = now_ms();
    let tx = conn.transaction().map_err(storage)?;
    let current: Option<i64> = tx
        .query_row(
            "SELECT revision FROM extension_state WHERE extension_id=?1 AND key=?2",
            params![extension_id, key],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)?;
    let current_rev = current.unwrap_or(0).max(0) as u64;
    if let Some(expected) = expected_revision
        && expected != current_rev
    {
        return Err(err_code(
            ErrorCode::RevisionConflict,
            format!("扩展状态版本冲突：期望 {expected}，实际 {current_rev}"),
        ));
    }
    let next_rev = current_rev.saturating_add(1);
    tx.execute(
        "INSERT INTO extension_state(extension_id, key, value, revision, updated_at)
         VALUES(?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(extension_id, key) DO UPDATE
         SET value=excluded.value, revision=excluded.revision, updated_at=excluded.updated_at",
        params![extension_id, key, encoded, next_rev as i64, updated_at],
    )
    .map_err(storage)?;
    tx.commit().map_err(storage)?;
    Ok(ExtensionRecord {
        extension_id: extension_id.to_owned(),
        key: key.to_owned(),
        value: value.clone(),
        revision: next_rev,
        updated_at,
    })
}

pub(crate) fn delete(
    conn: &mut Connection,
    extension_id: &str,
    key: &str,
    expected_revision: Option<u64>,
) -> Result<bool> {
    validate_key(extension_id, key)?;
    ensure_table(conn)?;
    let tx = conn.transaction().map_err(storage)?;
    let current: Option<i64> = tx
        .query_row(
            "SELECT revision FROM extension_state WHERE extension_id=?1 AND key=?2",
            params![extension_id, key],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)?;
    let Some(rev) = current else {
        if let Some(expected) = expected_revision
            && expected != 0
        {
            return Err(err_code(
                ErrorCode::RevisionConflict,
                format!("扩展状态版本冲突：期望 {expected}，实际 0"),
            ));
        }
        return Ok(false);
    };
    let current_rev = rev.max(0) as u64;
    if let Some(expected) = expected_revision
        && expected != current_rev
    {
        return Err(err_code(
            ErrorCode::RevisionConflict,
            format!("扩展状态版本冲突：期望 {expected}，实际 {current_rev}"),
        ));
    }
    tx.execute(
        "DELETE FROM extension_state WHERE extension_id=?1 AND key=?2",
        params![extension_id, key],
    )
    .map_err(storage)?;
    tx.commit().map_err(storage)?;
    Ok(true)
}

pub(crate) fn list(
    conn: &Connection,
    extension_id: &str,
    prefix: Option<&str>,
    limit: usize,
) -> Result<Vec<ExtensionRecord>> {
    require(
        !extension_id.trim().is_empty() && extension_id.len() <= 128,
        "扩展状态标识无效",
    )?;
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='extension_state')",
            [],
            |r| r.get(0),
        )
        .map_err(storage)?;
    if !exists {
        return Ok(Vec::new());
    }
    let limit = limit.clamp(1, 500) as i64;
    let mut rows = Vec::new();
    let prefix = prefix.unwrap_or("");
    let mut stmt = conn
        .prepare(
            "SELECT key, value, revision, updated_at
             FROM extension_state
             WHERE extension_id=?1 AND (?2='' OR substr(key, 1, length(?2))=?2)
             ORDER BY key ASC
             LIMIT ?3",
        )
        .map_err(storage)?;
    let mapped = stmt
        .query_map(params![extension_id, prefix, limit], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })
        .map_err(storage)?;
    for item in mapped {
        let (key, raw, rev, updated_at) = item.map_err(storage)?;
        rows.push(ExtensionRecord {
            extension_id: extension_id.to_owned(),
            key,
            value: serde_json::from_str(&raw).map_err(storage)?,
            revision: rev.max(0) as u64,
            updated_at,
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extension_state_supports_occ_crud_and_namespace_isolation() {
        let mut conn = Connection::open_in_memory().unwrap();
        assert!(get(&conn, "ext.a", "k1").unwrap().is_none());
        let first = put(&mut conn, "ext.a", "k1", Some(0), &json!({"v": 1})).unwrap();
        assert_eq!(first.revision, 1);
        assert_eq!(first.value, json!({"v": 1}));

        // Stale OCC revision must fail cleanly.
        let conflict = put(&mut conn, "ext.a", "k1", Some(0), &json!({"v": 2})).unwrap_err();
        assert!(conflict.is(ErrorCode::RevisionConflict));

        let second = put(&mut conn, "ext.a", "k1", Some(1), &json!({"v": 2})).unwrap();
        assert_eq!(second.revision, 2);
        let _ = put(&mut conn, "ext.a", "prefix/a", None, &json!(1)).unwrap();
        let _ = put(&mut conn, "ext.b", "prefix/a", None, &json!(2)).unwrap();

        let listed_a = list(&conn, "ext.a", Some("prefix/"), 10).unwrap();
        assert_eq!(listed_a.len(), 1);
        assert_eq!(listed_a[0].value, json!(1));

        let del_conflict = delete(&mut conn, "ext.a", "k1", Some(1)).unwrap_err();
        assert!(del_conflict.is(ErrorCode::RevisionConflict));
        assert!(delete(&mut conn, "ext.a", "k1", Some(2)).unwrap());
        assert!(get(&conn, "ext.a", "k1").unwrap().is_none());
    }
}
