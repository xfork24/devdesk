//! Disposable read projection of terminal work packs. The main connection
//! still owns the project transaction and its event and catalog clocks.
use super::*;
use rusqlite::OptionalExtension;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock},
};

pub(super) const TABLES: &[(&str, &[&str])] = &[
    ("artifacts", &["id"]),
    ("snapshots", &["id"]),
    ("sessions", &["id"]),
    ("turns", &["id"]),
    ("executions", &["id"]),
    ("conversation_events", &["id"]),
    ("interactions", &["id"]),
    ("proposals", &["id"]),
    ("resource_versions", &["kind", "resource_id"]),
    ("governance_records", &["id"]),
    ("workflow_display_headers", &["instance_id"]),
    ("workflow_display_steps", &["instance_id", "execution_id"]),
    ("events", &["id"]),
    ("operations", &["id"]),
];

/// Tables whose rows a running step changes before the project file does. Their views have a third
/// part, a table that stays empty between reads. Rows laid over the stored ones go in there, so
/// that a read need not change the schema and with it lose every compiled statement.
const OVERLAID: [&str; 2] = ["governance_records", "workflow_display_headers"];

type Cuts = Vec<(String, String)>;
struct Projection {
    cuts: Cuts,
    path: tempfile::TempPath,
    /// What `pragma_database_list` reports for this file once it is attached.
    marker: String,
}

/// SQLite reports the resolved pathname of an attached file, so the marker
/// that tells whether a connection already holds the projection has to be
/// resolved the same way. macOS temporary directories sit behind the
/// `/var -> /private/var` symlink, and comparing the unresolved path made
/// every read on such a host drop and rebuild all projection views.
fn marker(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// The view a project was read through last. Each project builds its own without holding up others.
type Current = Arc<Mutex<Option<Arc<Projection>>>>;
static PROJECTIONS: OnceLock<Mutex<BTreeMap<PathBuf, Current>>> = OnceLock::new();

const FILE_PREFIX: &str = "archive-view-";

/// The projections of a project live in its cache directory. A process never drops the one it
/// used last, so the first projection of the next process removes what the last one left.
fn projection_file(root: &Path, first: bool) -> Result<tempfile::NamedTempFile> {
    let dir = root.join("cache");
    reject_symlink(&dir)?;
    std::fs::create_dir_all(&dir).map_err(storage)?;
    if first {
        for entry in std::fs::read_dir(&dir).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            if entry.file_name().to_string_lossy().starts_with(FILE_PREFIX) {
                std::fs::remove_file(entry.path()).map_err(storage)?;
            }
        }
    }
    tempfile::Builder::new()
        .prefix(FILE_PREFIX)
        .tempfile_in(dir)
        .map_err(storage)
}

pub(super) fn initialize(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS feature_cuts(
           feature_id TEXT PRIMARY KEY REFERENCES feature_archives(feature_id),
           digest TEXT NOT NULL
         ) WITHOUT ROWID;",
    )
    .map_err(resource_commits::sqlite_error)
}

pub(super) fn cuts(conn: &Connection) -> Result<Cuts> {
    if !conn
        .prepare_cached("SELECT 1 FROM main.sqlite_schema WHERE name='feature_cuts'")
        .map_err(crate::sqlite_storage)?
        .exists([])
        .map_err(crate::sqlite_storage)?
    {
        return Ok(Vec::new());
    }
    let mut query = conn
        .prepare_cached(
            "SELECT c.feature_id,a.digest FROM main.feature_cuts c
                         JOIN main.feature_archives a USING(feature_id) ORDER BY c.feature_id",
        )
        .map_err(crate::sqlite_storage)?;
    query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(crate::sqlite_storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(crate::sqlite_storage)
}

pub(super) fn columns(conn: &Connection, table: &str) -> Result<Vec<String>> {
    Ok(typed_columns(conn, table)?
        .into_iter()
        .map(|(name, _)| name)
        .collect())
}

fn typed_columns(conn: &Connection, table: &str) -> Result<Vec<(String, String)>> {
    let mut query = conn
        .prepare(&format!("PRAGMA main.table_xinfo({table})"))
        .map_err(storage)?;
    query
        .query_map([], |row| Ok((row.get(1)?, row.get(2)?)))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

fn key_match(keys: &[&str], a: &str, b: &str) -> String {
    keys.iter()
        .map(|key| format!("{a}.{key}={b}.{key}"))
        .collect::<Vec<_>>()
        .join(" AND ")
}

pub(super) fn order(table: &str) -> &str {
    match table {
        "events" => "id",
        "operations" | "resource_versions" => "0",
        _ => "rowid",
    }
}

fn projection(root: &Path, source: &Connection, cuts: Cuts) -> Result<Arc<Projection>> {
    let current = PROJECTIONS
        .get_or_init(Default::default)
        .lock()
        .map_err(storage)?
        .entry(root.to_owned())
        .or_default()
        .clone();
    let mut current = current.lock().map_err(storage)?;
    if let Some(image) = current
        .as_ref()
        .filter(|image| image.cuts == cuts && image.path.is_file())
    {
        return Ok(image.clone());
    }
    let image = Arc::new(match current.as_deref() {
        Some(previous) if extends(previous, &cuts) => extended(root, source, previous, cuts)?,
        previous => built(root, source, cuts, previous.is_none())?,
    });
    *current = Some(image.clone());
    Ok(image)
}

/// Whether the wanted view holds everything of the previous one unchanged.
fn extends(previous: &Projection, cuts: &Cuts) -> bool {
    previous.path.is_file() && previous.cuts.iter().all(|cut| cuts.contains(cut))
}

/// Adds the newly archived work to a copy of the previous view: readers may still hold that one.
/// Building from every archive again would make each new item cost as much as all of them.
fn extended(
    root: &Path,
    source: &Connection,
    previous: &Projection,
    cuts: Cuts,
) -> Result<Projection> {
    let path = projection_file(root, false)?.into_temp_path();
    // A file system that shares blocks between copies does so only for a new file.
    std::fs::remove_file(&path).map_err(storage)?;
    std::fs::copy(&previous.path, &path).map_err(storage)?;
    let mut conn = open_projection(&path)?;
    let added = cuts
        .iter()
        .filter(|cut| !previous.cuts.contains(cut))
        .collect::<Vec<_>>();
    fill(
        root,
        &mut conn,
        &added,
        previous.cuts.len(),
        &fields(source)?,
    )?;
    drop(conn);
    Ok(Projection {
        cuts,
        marker: marker(&path),
        path,
    })
}

fn open_projection(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path).map_err(storage)?;
    conn.execute_batch("PRAGMA journal_mode=MEMORY; PRAGMA synchronous=OFF;")
        .map_err(storage)?;
    Ok(conn)
}

type Fields = BTreeMap<&'static str, Vec<String>>;

fn fields(source: &Connection) -> Result<Fields> {
    TABLES
        .iter()
        .map(|(table, _)| {
            let names = columns(source, table)?
                .into_iter()
                .map(|name| format!("\"{name}\""))
                .collect();
            Ok((*table, names))
        })
        .collect()
}

fn built(root: &Path, source: &Connection, cuts: Cuts, first: bool) -> Result<Projection> {
    let temp = projection_file(root, first)?;
    let mut conn = open_projection(temp.path())?;
    for (table, keys) in TABLES {
        // The types matter: SQLite looks up a key inside the merged view only when both of
        // its halves have the same column affinities. Without them it copies the whole table.
        let columns = typed_columns(source, table)?;
        let declared = columns
            .iter()
            .map(|(name, kind)| format!("\"{name}\" {kind}"))
            .collect::<Vec<_>>();
        let stmt = format!(
            "CREATE TABLE {table} (_source_order INTEGER NOT NULL, {}, PRIMARY KEY({}));",
            declared.join(","),
            keys.join(",")
        );
        conn.execute_batch(&stmt).map_err(storage)?;
    }
    fill(
        root,
        &mut conn,
        &cuts.iter().collect::<Vec<_>>(),
        0,
        &fields(source)?,
    )?;
    conn.execute_batch(
        "
        CREATE INDEX cold_turns_session ON turns(session_id,id);
        CREATE INDEX cold_executions_session ON executions(session_id,id);
        CREATE INDEX cold_governance_type ON governance_records(type,definition_id,version);
        CREATE INDEX cold_chat_session ON conversation_events(session_id,sequence);
        CREATE INDEX cold_chat_turn ON conversation_events(turn_id,sequence);
        CREATE INDEX cold_events_target ON events(target,id);
        -- The scheduling hints look for unfinished work. Archived work has none, and only an
        -- index like those of the project keeps them from reading all of it to find out.
        CREATE INDEX cold_governance_status ON governance_records(type,json_extract(data,'$.status'),id);
        CREATE INDEX cold_active_turn ON turns(status,session_id)
            WHERE status NOT IN ('queued','completed','failed','cancelled');
        CREATE INDEX cold_open_turn ON turns(session_id)
            WHERE status NOT IN ('completed','failed','cancelled');
    ",
    )
    .map_err(storage)?;
    drop(conn);
    let path = temp.into_temp_path();
    Ok(Projection {
        cuts,
        marker: marker(&path),
        path,
    })
}

/// Copies archived work into a view that already holds `held` items.
fn fill(
    root: &Path,
    conn: &mut Connection,
    cuts: &[&(String, String)],
    held: usize,
    field_names: &Fields,
) -> Result<()> {
    let tx = conn.transaction().map_err(storage)?;
    for (ordinal, (feature, digest)) in cuts.iter().enumerate() {
        let shift = ((held + ordinal) as u64) * 1_000_000_000;
        feature_pack::with_database(root, feature, digest, |archive| {
            for (table, _) in TABLES {
                // The initial pack format did not include these tables.
                if matches!(*table, "interactions" | "proposals" | "resource_versions")
                    && !archive
                        .prepare_cached(
                            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1",
                        )
                        .map_err(storage)?
                        .exists([table])
                        .map_err(storage)?
                {
                    continue;
                }
                let fields = &field_names[table];
                require(!fields.is_empty(), "工作档案投影表结构缺失")?;
                let placeholders = std::iter::repeat_n("?", fields.len() + 1)
                    .collect::<Vec<_>>()
                    .join(",");
                let mut insert = tx
                    .prepare_cached(&format!(
                        "INSERT OR IGNORE INTO {table} VALUES({placeholders})"
                    ))
                    .map_err(storage)?;
                let cols = fields.join(",");
                let mut selected = archive
                    .prepare(&format!("SELECT {},{cols} FROM {table}", order(table)))
                    .map_err(storage)?;
                let mut rows = selected.query([]).map_err(storage)?;
                while let Some(row) = rows.next().map_err(storage)? {
                    let mut values = Vec::with_capacity(fields.len() + 1);
                    let local: u64 = row.get(0).map_err(storage)?;
                    values.push(SqlValue::Integer((shift + local) as i64));
                    for i in 1..=fields.len() {
                        values.push(row.get(i).map_err(storage)?);
                    }
                    insert
                        .execute(rusqlite::params_from_iter(values))
                        .map_err(storage)?;
                }
            }
            Ok(())
        })?;
    }
    tx.commit().map_err(storage)
}

pub(super) fn mount(conn: &Connection) -> Result<()> {
    let cuts = cuts(conn)?;
    // The attached pathname is also a marker on this reader connection.
    let current: Option<String> = conn
        .query_row(
            "SELECT file FROM pragma_database_list WHERE name='feature_read'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(crate::sqlite_storage)?;
    if cuts.is_empty() && current.is_none() {
        return Ok(());
    }
    let root =
        project_storage::connection_root(conn).ok_or_else(|| err("storage", "项目路径缺失"))?;
    let image = if cuts.is_empty() {
        None
    } else {
        Some(projection(&root, conn, cuts)?)
    };
    if current.as_deref() == image.as_ref().map(|image| image.marker.as_str()) {
        return Ok(());
    }
    (|| {
        if current.is_some() {
            for (table, _) in TABLES {
                conn.execute_batch(&format!("DROP VIEW IF EXISTS temp.{table}"))
                    .map_err(storage)?;
            }
            for table in OVERLAID {
                conn.execute_batch(&format!("DROP TABLE IF EXISTS temp.live_{table}"))
                    .map_err(storage)?;
            }
            conn.execute_batch("DETACH DATABASE feature_read")
                .map_err(storage)?;
        }
        if let Some(image) = &image {
            if conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name='owner_current')",
                    [],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(storage)?
            {
                conn.execute_batch("DROP VIEW temp.governance_records; DROP VIEW temp.workflow_display_headers; DROP TABLE temp.owner_current").map_err(storage)?;
            }
            conn.execute(
                "ATTACH DATABASE ?1 AS feature_read",
                [image.path.to_string_lossy().as_ref()],
            )
            .map_err(storage)?;
            let active_shift = image.cuts.len() as u64 * 1_000_000_000;
            for (table, keys) in TABLES {
                let fields = typed_columns(conn, table)?;
                let names = |alias: &str| {
                    fields
                        .iter()
                        .map(|(col, _)| format!("{alias}.\"{col}\""))
                        .collect::<Vec<_>>()
                        .join(",")
                };
                let (mut unchanged, mut live) = (String::new(), String::new());
                if OVERLAID.contains(table) {
                    let typed = fields
                        .iter()
                        .map(|(col, kind)| format!("\"{col}\" {kind}"))
                        .collect::<Vec<_>>()
                        .join(",");
                    conn.execute_batch(&format!(
                        "CREATE TEMP TABLE live_{table}(_source_order INTEGER NOT NULL,{typed},PRIMARY KEY({}))",
                        keys.join(",")
                    ))
                    .map_err(storage)?;
                    unchanged = format!(
                        "WHERE NOT EXISTS (SELECT 1 FROM temp.live_{table} AS l WHERE {})",
                        key_match(keys, "l", "m")
                    );
                    live = format!(
                        "UNION ALL SELECT l._source_order AS rowid, {} FROM temp.live_{table} AS l",
                        names("l")
                    );
                }
                conn.execute_batch(&format!(
                    "CREATE TEMP VIEW {table} AS SELECT CAST({shift} AS INTEGER) AS rowid, {hot} FROM main.{table} AS m {unchanged} {live}
                       UNION ALL SELECT a._source_order AS rowid, {cold} FROM feature_read.{table} AS a
                       WHERE NOT EXISTS (SELECT 1 FROM main.{table} AS h WHERE {pk})",
                    shift=match order(table) { "rowid" => format!("{active_shift}+m.rowid"), "id" => "m.id".into(), _ => "0".into() },
                    hot=names("m"),cold=names("a"),pk=key_match(keys,"h","a"),
                )).map_err(storage)?;
            }
        }
        Ok(())
    })()
}

pub(super) const LAYOUT: &str = "single-host-resource-v2-feature-projection";

fn main_tables(conn: &Connection) -> Result<Vec<String>> {
    let mut query = conn
        .prepare(
            "SELECT name FROM main.sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        )
        .map_err(storage)?;
    query
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

fn protect_shared(conn: &Connection) -> Result<()> {
    let mut incoming = Vec::new();
    for child in main_tables(conn)? {
        // Both tables are rebuildable witnesses over the remaining online records.
        if matches!(
            child.as_str(),
            "governance_source_scans" | "governance_source_refs"
        ) {
            continue;
        }
        require(
            child
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "项目表名无效",
        )?;
        let mut q = conn
            .prepare(&format!("PRAGMA main.foreign_key_list({child})"))
            .map_err(storage)?;
        let fks = q
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        let mut groups = BTreeMap::<i64, Vec<_>>::new();
        for (fk, parent, source, target) in fks {
            if TABLES.iter().any(|(t, _)| *t == parent) {
                groups.entry(fk).or_default().push((parent, source, target));
            }
        }
        for group in groups.values() {
            let parent = &group[0].0;
            let parent_keys = TABLES.iter().find(|(t, _)| *t == parent).unwrap().1;
            let link = group
                .iter()
                .enumerate()
                .map(|(i, (_, src, to))| {
                    let target = to
                        .as_deref()
                        .or_else(|| parent_keys.get(i).copied())
                        .ok_or_else(|| err("storage", "引用字段缺少主键"))?;
                    Ok(format!("c.\"{src}\"=m.\"{target}\""))
                })
                .collect::<Result<Vec<_>>>()?
                .join(" AND ");
            let live = TABLES
                .iter()
                .find(|(t, _)| *t == child)
                .map(|(_, keys)| {
                    format!(
                        "AND NOT EXISTS (SELECT 1 FROM cut_{child} x WHERE {})",
                        key_match(keys, "x", "c"),
                    )
                })
                .unwrap_or_default();
            incoming.push(format!(
                "DELETE FROM cut_{parent} AS p WHERE EXISTS (
                SELECT 1 FROM main.{parent} m JOIN main.{child} c ON {link}
                WHERE {} {live})",
                key_match(parent_keys, "m", "p")
            ));
        }
    }
    loop {
        let mut protected = 0;
        for sql in &incoming {
            protected += conn.execute(sql, []).map_err(storage)?;
        }
        if protected == 0 {
            return Ok(());
        }
    }
}

fn stage_cuts(tx: &Connection, catalog: &str) -> Result<Value> {
    let latest: u64 = tx
        .query_row("SELECT coalesce(max(id),0) FROM main.events", [], |r| {
            r.get(0)
        })
        .map_err(storage)?;
    for (table, keys) in TABLES {
        let cols = columns(tx, table)?;
        let equal = cols
            .iter()
            .map(|col| format!("m.\"{col}\" IS a.\"{col}\""))
            .collect::<Vec<_>>()
            .join(" AND ");
        let select = keys
            .iter()
            .map(|key| format!("m.{key}"))
            .collect::<Vec<_>>()
            .join(",");
        let extra = match *table {
            "governance_records" => format!(
                "AND m.type!='domain_entity'
                AND m.type NOT IN (SELECT value FROM json_each('{catalog}'))
                AND m.type NOT IN ('configuration_transfer')"
            ),
            "events" => format!("AND m.id!={latest}"),
            "resource_versions" => "AND (m.kind!='governance' OR NOT EXISTS(
                 SELECT 1 FROM main.governance_records g WHERE g.id=m.resource_id AND g.type='domain_entity'))".into(),
            _ => String::new(),
        };
        tx.execute_batch(&format!(
            "CREATE TEMP TABLE cut_{table}({keys}, PRIMARY KEY({keys})) WITHOUT ROWID;
             INSERT INTO cut_{table} SELECT {select} FROM main.{table} m JOIN feature_stage.{table} a
              ON {join} WHERE {equal} {extra}",
            keys=keys.join(","),join=key_match(keys,"m","a"),
        )).map_err(storage)?;
    }
    protect_shared(tx)?;
    let triggers = {
        let mut statement=tx.prepare("SELECT name,sql FROM main.sqlite_schema WHERE type='trigger'
            AND name IN ('conversation_event_no_delete','governance_no_delete','interaction_no_delete',
              'session_no_delete','turn_no_delete','execution_no_delete','snapshot_no_delete')").map_err(storage)?;
        statement
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?
    };
    for (name, _) in &triggers {
        tx.execute_batch(&format!("DROP TRIGGER main.{name}"))
            .map_err(storage)?;
    }
    let mut moved = serde_json::Map::new();
    for (table, keys) in TABLES.iter().rev() {
        let count = tx
            .execute(
                &format!(
                    "DELETE FROM main.{table} AS m
             WHERE EXISTS(SELECT 1 FROM cut_{table} a WHERE {})",
                    key_match(keys, "m", "a")
                ),
                [],
            )
            .map_err(storage)?;
        moved.insert((*table).into(), json!(count));
    }
    for (_, sql) in triggers {
        tx.execute_batch(&sql).map_err(storage)?;
    }
    for (table, _) in TABLES {
        tx.execute_batch(&format!("DROP TABLE temp.cut_{table}"))
            .map_err(storage)?;
    }
    let violation: Option<(String, i64, String)> = tx
        .query_row("PRAGMA main.foreign_key_check", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()
        .map_err(storage)?;
    require(
        violation.is_none(),
        format!("在线业务引用还未转入档案: {violation:?}"),
    )?;
    Ok(Value::Object(moved))
}

pub(super) fn cut(conn: &mut Connection, root: &Path, feature: &str) -> Result<Value> {
    initialize(conn)?;
    let (digest, roots): (String, String) = conn
        .query_row(
            "SELECT digest,roots FROM feature_archives WHERE feature_id=?1",
            [feature],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(storage)?
        .ok_or_else(|| err("not_found", "找不到已经核验的工作档案"))?;
    if conn
        .prepare_cached("SELECT 1 FROM feature_cuts WHERE feature_id=?1 AND digest=?2")
        .map_err(storage)?
        .exists(rusqlite::params![feature, digest])
        .map_err(storage)?
    {
        return Ok(json!({"feature_id":feature,"changed":false}));
    }
    let active: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_instance'
           AND json_extract(data,'$.root_instance_id') IN (SELECT value FROM json_each(?1))
           AND coalesce(json_extract(data,'$.status'),'') NOT IN ('completed','cancelled','failed'))
          OR EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_controller'
           AND json_extract(data,'$.root_instance_id') IN (SELECT value FROM json_each(?1))
           AND coalesce(json_extract(data,'$.status'),'')!='closed')",
            [&roots],
            |r| r.get(0),
        )
        .map_err(storage)?;
    require(!active, "工作项仍在运转，无法切换历史存储")?;
    let stage = built(root, conn, vec![(feature.into(), digest.clone())], false)?;
    conn.execute(
        "ATTACH DATABASE ?1 AS feature_stage",
        [stage.path.to_string_lossy().as_ref()],
    )
    .map_err(storage)?;
    let outcome = (|| {
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage)?;
        let roots: Vec<String> = serde_json::from_str(&roots).map_err(storage)?;
        require(
            feature_pack::ready(&tx, &roots)?,
            "工作项重新启动，无法切换历史库",
        )?;
        let writer = tx
            .prepare_cached(
                "SELECT 1 FROM main.executions WHERE writer_revoked=0
               AND session_id IN (SELECT id FROM feature_stage.sessions) LIMIT 1",
            )
            .map_err(storage)?
            .exists([])
            .map_err(storage)?;
        require(!writer, "工作项仍有会话写权，无法切换历史库")?;
        tx.execute_batch("PRAGMA defer_foreign_keys=ON")
            .map_err(storage)?;
        let moved = stage_cuts(&tx, &json!(devdesk_core::CATALOG_RECORD_KINDS).to_string())?;
        tx.execute(
            "INSERT INTO feature_cuts VALUES(?1,?2) ON CONFLICT(feature_id) DO UPDATE SET digest=excluded.digest",
            rusqlite::params![feature, digest],
        )
        .map_err(storage)?;
        tx.execute("UPDATE dataset_layout SET contract=?1 WHERE id=1", [LAYOUT])
            .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(json!({"feature_id":feature,"changed":true,"rows":moved}))
    })();
    let detached = conn
        .execute_batch("DETACH DATABASE feature_stage")
        .map_err(storage);
    let result = outcome?;
    detached?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_mount_marker_matches_what_sqlite_reports_behind_a_symlinked_directory() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let attached = link.join("projection.sqlite3");
        Connection::open(&attached)
            .unwrap()
            .execute_batch("CREATE TABLE t(x)")
            .unwrap();

        let conn = Connection::open_in_memory().unwrap();
        conn.execute(
            "ATTACH DATABASE ?1 AS feature_read",
            [attached.to_string_lossy().as_ref()],
        )
        .unwrap();
        let reported: String = conn
            .query_row(
                "SELECT file FROM pragma_database_list WHERE name='feature_read'",
                [],
                |row| row.get(0),
            )
            .unwrap();

        assert_eq!(marker(&attached), reported);
    }
}
