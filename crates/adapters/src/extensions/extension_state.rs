//! Isolated OCC-versioned SQLite persistence for L1 platform extensions.
use crate::{Connection, storage};
use devdesk_core::{ExtensionRecord, concurrency::ResourceKey};
use devdesk_domain::{ErrorCode, Result, err, err_code, require};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::Value;

const PUT: &str = "INSERT INTO extension_state(extension_id, key, value, updated_at, revision)
    VALUES(?1, ?2, ?3, ?4, coalesce((
        SELECT revision FROM resource_versions
        WHERE kind='extension_state' AND resource_id=json_array(?1,?2)
    ),0)+1)
    ON CONFLICT(extension_id, key) DO UPDATE
    SET value=excluded.value, revision=excluded.revision, updated_at=excluded.updated_at
    RETURNING revision";
const DELETE: &str = "DELETE FROM extension_state WHERE extension_id=?1 AND key=?2";

pub(crate) fn initialize(conn: &Connection) -> Result<()> {
    // Existing databases can contain the state table without the OCC triggers.
    let installed: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='trigger' AND name='extension_state_insert')",
            [],
            |row| row.get(0),
        )
        .map_err(storage)?;
    if !installed {
        conn.execute_batch(include_str!("../../../../sql/global/extension-state.sql"))
            .map_err(storage)?;
    }
    Ok(())
}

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

pub(crate) fn identity(resource: &ResourceKey) -> Result<(String, String)> {
    let (extension_id, key): (String, String) = serde_json::from_str(&resource.id)
        .map_err(|_| err("invalid_params", "扩展状态资源需要扩展标识及状态键"))?;
    validate_key(&extension_id, &key)?;
    require(
        *resource == ResourceKey::extension_state(&extension_id, &key),
        "扩展状态资源标识必须使用规范形式",
    )?;
    Ok((extension_id, key))
}

pub(crate) fn get(
    conn: &Connection,
    extension_id: &str,
    key: &str,
) -> Result<Option<ExtensionRecord>> {
    validate_key(extension_id, key)?;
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
            revision: rev as u64,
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
    let updated_at = now_ms();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(crate::resource_commits::sqlite_error)?;
    verify_revision(&tx, extension_id, key, expected_revision)?;
    let next_rev = write(&tx, extension_id, key, value, updated_at)?;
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
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(crate::resource_commits::sqlite_error)?;
    verify_revision(&tx, extension_id, key, expected_revision)?;
    let deleted = remove(&tx, extension_id, key)?;
    tx.commit().map_err(storage)?;
    Ok(deleted)
}

fn verify_revision(
    conn: &Connection,
    extension_id: &str,
    key: &str,
    expected_revision: Option<u64>,
) -> Result<()> {
    let Some(expected) = expected_revision else {
        return Ok(());
    };
    let current: Option<u64> = conn
        .query_row(
            "SELECT revision FROM extension_state WHERE extension_id=?1 AND key=?2",
            params![extension_id, key],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)?;
    let current = current.unwrap_or(0);
    if expected != current {
        return Err(err_code(
            ErrorCode::RevisionConflict,
            format!("扩展状态版本冲突：期望 {expected}，实际 {current}"),
        ));
    }
    Ok(())
}

pub(crate) fn write(
    conn: &Connection,
    extension_id: &str,
    key: &str,
    value: &Value,
    updated_at: i64,
) -> Result<u64> {
    conn.query_row(
        PUT,
        params![extension_id, key, value.to_string(), updated_at],
        |r| r.get(0),
    )
    .map_err(storage)
}

pub(crate) fn bind_owner(
    conn: &Connection,
    extension: &str,
    key: &str,
    project: &str,
    owner: &str,
) -> Result<()> {
    let updated = conn
        .execute(
            "UPDATE extension_state SET project_id=?3,owner_id=?4 WHERE extension_id=?1 AND key=?2
         AND (owner_id IS NULL OR (project_id=?3 AND owner_id=?4))",
            params![extension, key, project, owner],
        )
        .map_err(storage)?;
    require(updated == 1, "扩展状态不能转移到其他归属")
}

pub(crate) fn remove(conn: &Connection, extension_id: &str, key: &str) -> Result<bool> {
    conn.execute(DELETE, params![extension_id, key])
        .map(|changed| changed != 0)
        .map_err(storage)
}

pub(crate) fn list(
    conn: &Connection,
    extension_id: &str,
    prefix: Option<&str>,
    limit: usize,
) -> Result<Vec<ExtensionRecord>> {
    list_ordered(conn, extension_id, prefix, limit, false)
}

pub(crate) fn list_ordered(
    conn: &Connection,
    extension_id: &str,
    prefix: Option<&str>,
    limit: usize,
    recent: bool,
) -> Result<Vec<ExtensionRecord>> {
    require(
        !extension_id.trim().is_empty() && extension_id.len() <= 128,
        "扩展状态标识无效",
    )?;
    let limit = limit.clamp(1, 500) as i64;
    let mut rows = Vec::new();
    let prefix = prefix.unwrap_or("");
    let order = if recent {
        "updated_at DESC, key ASC"
    } else {
        "key ASC"
    };
    let mut stmt = conn
        .prepare(&format!(
            "SELECT key, value, revision, updated_at
             FROM extension_state
             WHERE extension_id=?1 AND (?2='' OR substr(key, 1, length(?2))=?2)
             ORDER BY {order}
             LIMIT ?3"
        ))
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
            revision: rev as u64,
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
    fn recent_state_orders_before_limiting_and_respects_prefix() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../../../sql/project/schema.sql"))
            .unwrap();
        for k in ["a:old", "a:recent", "b:new"] {
            put(&mut db, "example", k, Some(0), &json!({"v":k})).unwrap();
        }
        db.execute("UPDATE extension_state SET updated_at=CASE key WHEN 'a:old' THEN 10 WHEN 'a:recent' THEN 20 ELSE 30 END",[]).unwrap();
        assert_eq!(
            list_ordered(&db, "example", Some("a:"), 1, true).unwrap()[0].key,
            "a:recent"
        );
        assert_eq!(list(&db, "example", Some("a:"), 1).unwrap()[0].key, "a:old");
    }

    #[test]
    fn extension_state_competing_writers_only_retry_admission() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        let writer = Connection::open(&path).unwrap();
        writer
            .execute_batch(include_str!("../../../../sql/project/schema.sql"))
            .unwrap();
        let mut next = Connection::open(&path).unwrap();
        next.busy_timeout(std::time::Duration::ZERO).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let busy = put(&mut next, "trial", "output", Some(0), &json!({"n":1})).unwrap_err();
        assert!(busy.is(ErrorCode::StorageBusy) && busy.retryable_conflict());
        writer.execute_batch("ROLLBACK").unwrap();
        assert!(get(&next, "trial", "output").unwrap().is_none());
        assert_eq!(
            put(&mut next, "trial", "output", Some(0), &json!({"n":1}))
                .unwrap()
                .revision,
            1
        );
        let conflict = put(&mut next, "trial", "output", Some(0), &json!({"n":2})).unwrap_err();
        assert!(conflict.is(ErrorCode::RevisionConflict));
    }

    #[test]
    fn extension_state_supports_occ_crud_and_namespace_isolation() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../../../../sql/project/schema.sql"))
            .unwrap();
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
        let recreated = put(&mut conn, "ext.a", "k1", Some(0), &json!(3)).unwrap();
        assert_eq!(recreated.revision, 4);
    }

    #[test]
    fn configuration_database_initializes_existing_state_versions_once() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../../../../sql/global/schema.sql"))
            .unwrap();
        conn.execute_batch(
            "CREATE TABLE extension_state(
               extension_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,
               revision INTEGER NOT NULL,updated_at INTEGER NOT NULL,PRIMARY KEY(extension_id,key)
             );
             INSERT INTO extension_state VALUES('ext.a','existing','{\"v\":1}',9,1);",
        )
        .unwrap();
        initialize(&conn).unwrap();
        initialize(&conn).unwrap();
        let key = ResourceKey::extension_state("ext.a", "existing");
        let version = super::super::resource_commits::read_on(&conn, &[key])
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(version.revision, 9);
        assert_eq!(version.value.unwrap()["value"], json!({"v": 1}));
    }
}
