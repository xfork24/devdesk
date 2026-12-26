use super::*;

/// `query_row` through the connection's statement cache. Scheduling and commit reads run the
/// same few statements all the time, and compiling one costs more than answering it.
pub(super) trait CachedRow {
    fn cached_row<T, P: rusqlite::Params>(
        &self,
        sql: &str,
        params: P,
        read: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T>;
}
impl CachedRow for Connection {
    fn cached_row<T, P: rusqlite::Params>(
        &self,
        sql: &str,
        params: P,
        read: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        self.prepare_cached(sql)?.query_row(params, read)
    }
}

pub(super) fn columns(conn: &Connection, table: &str) -> Result<Vec<(String, String)>> {
    let mut q = conn
        .prepare_cached(&format!("PRAGMA main.table_info({table})"))
        .map_err(crate::sqlite_storage)?;
    q.query_map([], |r| Ok((r.get(1)?, r.get(2)?)))
        .map_err(crate::sqlite_storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(crate::sqlite_storage)
}
pub(super) fn load_table<T: DeserializeOwned>(conn: &Connection, table: &str) -> Result<Vec<T>> {
    load_table_filtered(conn, table, "1")
}
pub(super) fn load_table_filtered<T: DeserializeOwned>(
    conn: &Connection,
    table: &str,
    predicate: &str,
) -> Result<Vec<T>> {
    load_table_filtered_params(conn, table, predicate, &[])
}

pub(super) fn load_table_filtered_params<T: DeserializeOwned>(
    conn: &Connection,
    table: &str,
    predicate: &str,
    parameters: &[&dyn rusqlite::ToSql],
) -> Result<Vec<T>> {
    load_rows(conn, table, predicate, parameters, true)
}

pub(super) fn load_rows<T: DeserializeOwned>(
    conn: &Connection,
    table: &str,
    predicate: &str,
    parameters: &[&dyn rusqlite::ToSql],
    hydrate: bool,
) -> Result<Vec<T>> {
    let _span = performance::Span::new("sqlite.table_read_decode");
    let _packs = payload_store::read_scope();
    let _history = history_archive::read_scope();
    let columns = columns(conn, table)?;
    let selection = columns
        .iter()
        .map(|(name, _)| format!("\"{}\"", name.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(",");
    let mut q = conn
        .prepare_cached(&format!(
            "SELECT {selection} FROM {table} WHERE {predicate} ORDER BY rowid"
        ))
        .map_err(crate::sqlite_storage)?;
    let rows = q
        .query_map(parameters, |r| {
            let mut map = serde_json::Map::new();
            for (i, (name, typ)) in columns.iter().enumerate() {
                let v = match r.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(n) => {
                        if typ == "BOOLEAN" {
                            json!(n != 0)
                        } else {
                            json!(n)
                        }
                    }
                    ValueRef::Real(n) => json!(n),
                    ValueRef::Text(bytes) => {
                        let text = String::from_utf8_lossy(bytes);
                        if typ == "JSON" {
                            serde_json::from_str(&text).map_err(|e| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    i,
                                    rusqlite::types::Type::Text,
                                    Box::new(e),
                                )
                            })?
                        } else {
                            json!(text)
                        }
                    }
                    ValueRef::Blob(_) => Value::Null,
                };
                map.insert(
                    if table == "projects" && name == "workspace_metadata" {
                        "workspace_definition".into()
                    } else {
                        name.clone()
                    },
                    v,
                );
            }
            Ok(Value::Object(map))
        })
        .map_err(crate::sqlite_storage)?;
    rows.map(|row| {
        let mut value = row.map_err(crate::sqlite_storage)?;
        if table == "snapshots" && hydrate {
            project_storage::restore_snapshot(conn, &mut value)?;
        }
        if table == "events" {
            value["detail"] = json!(history_archive::text(
                conn,
                "events",
                Some(&value["id"].to_string()),
                value["detail"].as_str().unwrap_or_default().to_owned()
            )?);
        }
        if table == "events"
            && value["kind"] == "resource.changed"
            && let Some(detail) = value["detail"]
                .as_str()
                .filter(|detail| detail.starts_with("[["))
        {
            value["detail"] = json!(store_changes::encode_versions(
                &store_changes::decode_versions(detail)?,
                false
            )?);
        }
        if table == "governance_records" && hydrate {
            let kind = value["type"].as_str().unwrap_or("").to_owned();
            payload_store::restore_governance(conn, &kind, &mut value["data"])?;
        }
        if table == "conversation_events"
            && matches!(
                value["kind"].as_str(),
                Some("user" | "tool" | "assistant" | "reasoning")
            )
        {
            let text = value["content"]
                .take()
                .as_str()
                .ok_or_else(|| err("storage", "消息正文不是文本"))?
                .to_owned();
            value["content"] = json!(if value["kind"] == "reasoning" {
                payload_store::unpack_reasoning_text(conn, text)?
            } else {
                payload_store::unpack_text(conn, text)?
            });
        }
        serde_json::from_value(value).map_err(storage)
    })
    .collect()
}
#[cfg(any(test, feature = "test-fixtures"))]
pub(super) fn fixture_identity(value: &Value) -> String {
    if value["extension_id"].is_string() {
        json!([value["extension_id"], value["project_id"], value["id"]]).to_string()
    } else {
        value["id"]
            .as_str()
            .map_or_else(|| value["id"].to_string(), str::to_owned)
    }
}

#[cfg(any(test, feature = "test-fixtures"))]
pub(super) fn normalize_fixture_revisions<T: Serialize + DeserializeOwned>(
    items: &mut [T],
    before: &[T],
) -> Result<()> {
    let previous = before
        .iter()
        .map(|r| serde_json::to_value(r).map_err(storage))
        .collect::<Result<Vec<_>>>()?;
    for item in items {
        let mut value = serde_json::to_value(&*item).map_err(storage)?;
        let old = previous
            .iter()
            .find(|r| fixture_identity(r) == fixture_identity(&value));
        if old == Some(&value) {
            continue;
        }
        let revision = old.and_then(|r| r["revision"].as_u64()).unwrap_or(0);
        if value["revision"].as_u64().unwrap_or(0) <= revision {
            value["revision"] = json!(revision + 1);
            *item = serde_json::from_value(value).map_err(storage)?;
        }
    }
    Ok(())
}

#[cfg(any(test, feature = "test-fixtures"))]
pub(super) fn guard_fixture_revisions<T: Serialize>(
    conn: &Connection,
    kind: &str,
    items: &[T],
    before: &[T],
) -> Result<()> {
    let previous = before
        .iter()
        .map(|row| {
            let value = serde_json::to_value(row).map_err(storage)?;
            Ok((fixture_identity(&value), value))
        })
        .collect::<Result<std::collections::BTreeMap<_, _>>>()?;
    for row in items {
        let value = serde_json::to_value(row).map_err(storage)?;
        let id = fixture_identity(&value);
        let old = previous.get(&id);
        if old == Some(&value) {
            continue;
        }
        if kind == "session" && value["scope"].is_null() {
            continue;
        }
        let revision = old.and_then(|r| r["revision"].as_u64()).unwrap_or(0);
        require(
            value["revision"]
                .as_u64()
                .is_some_and(|next| next > revision),
            "会话事实变化必须推进原版本",
        )?;
        resource_commits::verify_read_set(
            conn,
            &concurrency::ReadSet::new(vec![concurrency::ResourceVersion {
                resource: concurrency::ResourceKey::new(kind, id),
                revision,
            }])?,
        )?;
    }
    Ok(())
}

#[cfg(any(test, feature = "test-fixtures"))]
pub(super) fn save_table<T: Serialize>(
    conn: &Connection,
    table: &str,
    items: &[T],
    before: &[T],
) -> Result<()> {
    let previous: std::collections::HashMap<String, Value> = before
        .iter()
        .map(|item| {
            let v = serde_json::to_value(item).map_err(storage)?;
            Ok((fixture_identity(&v), v))
        })
        .collect::<Result<_>>()?;
    if items.is_empty() {
        return Ok(());
    }
    let cols = columns(conn, table)?;
    let names = cols
        .iter()
        .map(|(n, _)| format!("\"{n}\""))
        .collect::<Vec<_>>();
    let placeholders = (1..=cols.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>();
    let updates = names
        .iter()
        .filter(|n| n.as_str() != "\"id\"")
        .map(|n| format!("{n}=excluded.{n}"))
        .collect::<Vec<_>>();
    let conflict = if matches!(table, "extension_operations" | "extension_resources") {
        "extension_id,project_id,id"
    } else {
        "id"
    };
    let sql = format!(
        "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT({conflict}) DO UPDATE SET {}",
        names.join(","),
        placeholders.join(","),
        updates.join(",")
    );
    let mut statement = conn.prepare_cached(&sql).map_err(storage)?;
    for item in items {
        let v = serde_json::to_value(item).map_err(storage)?;
        if previous.get(&fixture_identity(&v)) == Some(&v) {
            continue;
        }
        let values = cols
            .iter()
            .map(|(n, typ)| {
                let v = if table == "projects" && n == "workspace_metadata" {
                    &v["workspace_definition"]
                } else {
                    &v[n]
                };
                if v.is_null() {
                    SqlValue::Null
                } else if typ == "JSON" {
                    SqlValue::Text(v.to_string())
                } else {
                    match v {
                        Value::Bool(b) => SqlValue::Integer(i64::from(*b)),
                        Value::Number(n) => SqlValue::Integer(n.as_i64().unwrap_or_default()),
                        Value::String(s) => SqlValue::Text(s.clone()),
                        _ => SqlValue::Text(v.to_string()),
                    }
                }
            })
            .collect::<Vec<_>>();
        statement
            .execute(rusqlite::params_from_iter(values))
            .map_err(|e| err("storage", format!("{table} {}: {e}", v["id"])))?;
    }
    Ok(())
}

#[cfg(any(test, feature = "test-fixtures"))]
pub(super) fn append_events(conn: &Connection, events: &[Event], before: &[Event]) -> Result<()> {
    require(events.starts_with(before), "事件历史只能追加")?;
    let mut statement = conn
        .prepare_cached("INSERT INTO events(target,kind,detail,time) VALUES(?1,?2,?3,?4)")
        .map_err(storage)?;
    for event in &events[before.len()..] {
        // Temporary in-memory IDs are display hints. SQLite assigns the committed
        // stream cursor, including when an independent resource committed meanwhile.
        statement
            .execute(rusqlite::params![
                event.target,
                event.kind,
                event.detail,
                event.time
            ])
            .map_err(storage)?;
    }
    Ok(())
}
