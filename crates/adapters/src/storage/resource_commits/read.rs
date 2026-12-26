use super::*;
use std::collections::BTreeSet;

pub(crate) fn read(pool: &ConnectionPool, keys: &[ResourceKey]) -> Result<Vec<ResourceSnapshot>> {
    require(keys.len() <= 4096, "一次读取的资源过多")?;
    if !resource_read_scope::active(pool) {
        return read_uncached(pool, keys);
    }
    for key in keys {
        key.validate()?;
    }
    let mut cached = keys
        .iter()
        .map(|key| resource_read_scope::get(pool, key))
        .collect::<Vec<_>>();
    let missing = keys
        .iter()
        .zip(&cached)
        .filter(|(_, v)| v.is_none())
        .map(|(k, _)| k.clone())
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return Ok(cached.into_iter().map(Option::unwrap).collect());
    }
    let values = read_uncached(pool, &missing)?;
    resource_read_scope::insert(pool, &values);
    let mut values = values.into_iter();
    for value in &mut cached {
        if value.is_none() {
            *value = values.next();
        }
    }
    Ok(cached.into_iter().map(Option::unwrap).collect())
}

pub(super) fn read_uncached(
    pool: &ConnectionPool,
    keys: &[ResourceKey],
) -> Result<Vec<ResourceSnapshot>> {
    let _span = performance::Span::new("resource.read");
    if let [key] = keys
        && let Some(owners) = pool.owners()
        && let Some(r) = owners.direct(key)?
    {
        return Ok(vec![r]);
    }
    // A bundle of exact rows needs only its instance patches, including
    // preceding unpublished steps, and any matching pending command records.
    // Confirmation, plan and child records only come from native writes.
    // Retry accounting also needs the current execution of the named instance.
    // Other predicates retain the general snapshot.
    let ids;
    let conn = if pool.owners().is_some()
        && !keys.is_empty()
        && keys.iter().all(|k| {
            matches!(
                k.kind.as_str(),
                "governance"
                    | "workflow_header"
                    | "workflow_step"
                    | "workflow_step_authority"
                    | "workflow_change_pending"
                    | "workflow_confirmations"
                    | "workflow_logical_retries"
                    | "workflow_driver_root"
                    | "workflow_children_source"
                    | "workflow_waiver"
            )
        }) {
        ids = keys
            .iter()
            .map(|k| {
                if k.kind == "workflow_logical_retries" {
                    let (_, id, _, _): (String, String, String, String) =
                        serde_json::from_str(&k.id).map_err(storage)?;
                    Ok(id)
                } else if matches!(k.kind.as_str(), "workflow_step" | "workflow_step_authority") {
                    let (id, _): (String, String) = serde_json::from_str(&k.id).map_err(storage)?;
                    Ok(id)
                } else {
                    Ok(k.id.clone())
                }
            })
            .collect::<Result<BTreeSet<_>>>()?;
        pool.scoped_read(owners::ReadScope::Rows(&ids))?
    } else if matches!(keys,[k] if matches!(k.kind.as_str(),"workflow_root_decisions"|"workflow_root_event"))
    {
        pool.scoped_read(owners::ReadScope::Decisions)?
    } else if matches!(keys,[key] if matches!(key.kind.as_str(),"context"|"project_live"))
        || keys.iter().all(|k| {
            k.kind == "project" || k.kind == "governance" && k.id.starts_with("domain-entity:")
        })
    {
        pool.raw_read()?
    } else {
        pool.read()?
    };
    conn.execute_batch("SAVEPOINT read_snapshot;")
        .map_err(storage)?;
    let values = read_on(&conn, keys)?;
    conn.execute_batch("RELEASE read_snapshot;")
        .map_err(storage)?;
    Ok(values)
}

/// Compose several indexed facts and predicate tokens in the caller's one read snapshot.
pub(crate) fn read_on(conn: &Connection, keys: &[ResourceKey]) -> Result<Vec<ResourceSnapshot>> {
    require(keys.len() <= 4096, "一次读取的资源过多")?;
    if keys
        .iter()
        .filter(|key| key.kind == "workflow_step")
        .count()
        < 2
    {
        return keys.iter().map(|key| snapshot(conn, key)).collect();
    }
    // Header observations witness every native step. Read each selected array
    // once instead of performing one json_each scan per requested identity.
    let mut groups = std::collections::BTreeMap::<String, Vec<(usize, String)>>::new();
    let mut values = vec![None; keys.len()];
    for (index, key) in keys.iter().enumerate() {
        key.validate()?;
        if key.kind == "workflow_step" {
            let (instance, execution): (String, String) =
                serde_json::from_str(&key.id).map_err(storage)?;
            groups.entry(instance).or_default().push((index, execution));
        } else {
            values[index] = Some(snapshot(conn, key)?);
        }
    }
    for (instance, selected) in groups {
        let ids = json!(selected.iter().map(|(_, id)| id).collect::<Vec<_>>()).to_string();
        let mut query = conn.prepare_cached("SELECT json_extract(s.value,'$.id'),s.value FROM governance_records i,json_each(i.data,'$.steps') s WHERE i.id=?1 AND i.type='workflow_instance' AND json_extract(s.value,'$.id') IN (SELECT value FROM json_each(?2))").map_err(storage)?;
        let rows = query
            .query_map(rusqlite::params![instance, ids], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<std::collections::BTreeMap<_, _>>>()
            .map_err(storage)?;
        let resources = json!(
            selected
                .iter()
                .map(|(index, _)| &keys[*index].id)
                .collect::<Vec<_>>()
        )
        .to_string();
        let mut query = conn.prepare_cached("SELECT resource_id,revision FROM resource_versions WHERE kind='workflow_step' AND resource_id IN (SELECT value FROM json_each(?1))").map_err(storage)?;
        let versions = query
            .query_map([resources], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<std::collections::BTreeMap<_, _>>>()
            .map_err(storage)?;
        for (index, execution) in selected {
            let key = &keys[index];
            values[index] = Some(ResourceSnapshot {
                resource: key.clone(),
                revision: versions.get(&key.id).copied().unwrap_or(0),
                value: rows
                    .get(&execution)
                    .map(|value| payload_store::decode_step(conn, value))
                    .transpose()?,
            });
        }
    }
    values
        .into_iter()
        .map(|value| value.ok_or_else(|| err("storage", "批量资源读取不完整")))
        .collect()
}

pub(crate) fn sqlite_error(error: rusqlite::Error) -> Error {
    if matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    ) {
        if let rusqlite::Error::SqliteFailure(code, _) = &error {
            crate::performance::connections::failure(code.extended_code);
        }
        err("storage_busy", "数据库短事务正在竞争")
            .technical_not_applied()
            .with_context("sqlite_error", json!({"cause":format!("{error:?}")}))
    } else {
        storage(error)
    }
}

pub(crate) fn replay_on(
    conn: &Connection,
    command_id: &str,
    expected_fingerprint: &str,
) -> Result<Option<CommitReceipt>> {
    let _packs = payload_store::read_scope();
    let previous = conn
        .prepare_cached(
            "SELECT fingerprint,CAST(result AS TEXT),versions,cursor FROM operations WHERE id=?1",
        )
        .map_err(sqlite_error)?
        .query_row([command_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, u64>(3)?,
            ))
        })
        .optional()
        .map_err(sqlite_error)?;
    let previous = match previous {
        Some(receipt) => Some(receipt),
        None => feature_pack::archived_receipt(conn, command_id)?,
    };
    previous
        .map(|(fingerprint, result, versions, cursor)| {
            if !project_storage::fingerprint_matches(&fingerprint, expected_fingerprint) {
                return Err(err("invalid_params", "command_id 被不同参数或身份复用"));
            }
            let versions = if versions == project_storage::EVENT_VERSIONS {
                let event = conn.query_row(
                    "SELECT CAST(detail AS TEXT) FROM events WHERE id=?1 AND kind='resource.changed'",
                    [cursor], |row| row.get(0),
                ).optional().map_err(sqlite_error)?;
                match event {
                    Some(detail) => detail,
                    None => feature_pack::archived_event_detail(conn,cursor)?
                        .ok_or_else(||err("storage", "命令版本回执缺少原事件"))?,
                }
            } else {
                versions
            };
            let versions = history_archive::text(conn, "events", Some(&cursor.to_string()), versions)?;
            Ok(CommitReceipt {
                result: payload_store::decode_result(conn, &result)?,
                versions: store_changes::decode_versions(&versions)?,
                cursor,
            })
        })
        .transpose()
}

pub(crate) fn replay(
    pool: &ConnectionPool,
    command_id: &str,
    fingerprint: &str,
) -> Result<Option<CommitReceipt>> {
    if let Some(owners) = pool.owners()
        && let Some(r) = owners.replay(command_id, fingerprint)?
    {
        return Ok(Some(r));
    }
    let conn = pool.raw_read()?;
    replay_on(&conn, command_id, fingerprint)
}
