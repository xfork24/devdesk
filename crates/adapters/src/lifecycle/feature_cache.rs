//! Indexed, disposable read snapshots for archived work items.
use super::*;
use crate::connection_pool::ManagedConnection;
use devdesk_core::ports::ArchivedWorkCache;
use rusqlite::{OptionalExtension, backup::Backup};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    os::unix::fs::MetadataExt,
    time::{Duration, SystemTime},
};

const VERSION: u32 = 5;
const LAST_USED: &str = ".last-used";
const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const READ_INDEXES: &str = "
    CREATE INDEX feature_cache_session_turn_sequence
        ON conversation_events(session_id,turn_id,sequence);
    CREATE INDEX feature_cache_execution_operation ON executions(session_id,operation_id);
    CREATE INDEX feature_cache_workflow_step_versions
        ON resource_versions(json_extract(resource_id,'$[0]')) WHERE kind='workflow_step';
    CREATE INDEX feature_cache_delivery_execution
        ON governance_records(owner_project,json_extract(data,'$.execution_id'),created_at,id)
        WHERE type='workflow_output';

    CREATE TABLE feature_cache_plan_steps(
        plan_id TEXT NOT NULL,
        match_kind INTEGER NOT NULL,
        match_key TEXT NOT NULL,
        position INTEGER NOT NULL,
        step TEXT NOT NULL,
        stage TEXT,
        PRIMARY KEY(plan_id,match_kind,match_key)
    ) WITHOUT ROWID;
    WITH candidates AS (
        SELECT p.id AS plan_id, s.value AS step, st.value AS stage,
            json_extract(s.value,'$.node_id') AS node_id,
            json_extract(s.value,'$.key') AS step_key,
            s.key AS step_position, st.key AS stage_position
        FROM governance_records p
        LEFT JOIN source_definitions w ON w.type='workflow'
            AND w.reference=coalesce(json_extract(p.data,'$.plan.workflow_ref'),
                json_extract(p.data,'$.plan.workflow_revision_id'))
        CROSS JOIN json_each(coalesce(json_extract(p.data,'$.plan.document'),w.data),'$.steps') s
        LEFT JOIN json_each(coalesce(json_extract(p.data,'$.plan.document'),w.data),'$.stages') st
            ON json_extract(st.value,'$.key')=json_extract(s.value,'$.stage')
        WHERE p.type='workflow_plan_revision'
    ), keys AS (
        SELECT *,1 AS match_kind,node_id AS match_key FROM candidates WHERE node_id IS NOT NULL
        UNION ALL
        SELECT *,0 AS match_kind,step_key AS match_key FROM candidates
        WHERE coalesce(node_id,'')='' AND step_key IS NOT NULL
    )
    INSERT OR IGNORE INTO feature_cache_plan_steps
        SELECT plan_id,match_kind,match_key,step_position,step,stage FROM keys
        ORDER BY step_position,stage_position;
";

#[derive(Clone)]
enum Selection {
    Project,
    Pack(String),
    Owner(String),
    Record(&'static str, String),
}
struct Query {
    root: PathBuf,
    selection: Selection,
    build: bool,
    touched: BTreeSet<PathBuf>,
    opened: Option<String>,
}
thread_local! {
    static QUERY: RefCell<Option<Query>> = const { RefCell::new(None) };
}

pub struct FeatureReadScope {
    previous: Option<Query>,
    _history: history_archive::Scope,
    _payloads: payload_store::ReadScope,
}

impl Drop for FeatureReadScope {
    fn drop(&mut self) {
        QUERY.with(|query| query.replace(self.previous.take()));
    }
}

/// Set only around public read operations. Command preparation and scheduler
/// connections continue to use the engineering database and its live state.
pub fn feature_read_scope(root: &Path, method: &str, args: &Value) -> FeatureReadScope {
    let record = |table, key: &str| {
        args[key]
            .as_str()
            .map(|id| Selection::Record(table, id.into()))
    };
    let owner = || {
        args["owner_id"]
            .as_str()
            .map(|id| Selection::Owner(id.into()))
    };
    let selection = match method {
        "query.workspace" | "query.execution_workspace" | "query.history" => {
            Some(Selection::Project)
        }
        "query.workflow_executions"
        | "query.workflow_materials"
        | "query.workflow_contexts"
        | "query.workflow_record" => owner(),
        "query.workflow_instance"
        | "query.workflow_improvement"
        | "query.workflow_driver"
        | "query.workflow_control"
        | "query.workflow_progress"
        | "query.workflow_driver_summary"
        | "query.workflow_management_summary"
        | "query.orchestration_decision" => record("governance_records", "id"),
        "query.orchestration" | "query.orchestration_summary" => owner()
            .or_else(|| record("governance_records", "root_instance_id"))
            .or_else(|| record("governance_records", "id"))
            .or(Some(Selection::Project)),
        "query.session" | "query.sessions" if args["view"] == "usage" => Some(Selection::Project),
        "query.session" | "session.read" => record("sessions", "id"),
        "query.sessions" | "session.list" => owner().or(Some(Selection::Project)),
        "query.artifact" => record("artifacts", "id"),
        _ => None,
    };
    let previous = QUERY.with(|query| {
        query.replace(selection.map(|selection| Query {
            root: root.to_owned(),
            // A cache is a copy of the whole project and outdated by its next commit. It is
            // for opening archived work. What lists the project reads the merged views.
            build: !matches!(selection, Selection::Project),
            selection,
            touched: BTreeSet::new(),
            opened: None,
        }))
    });
    FeatureReadScope {
        previous,
        _history: history_archive::read_scope(),
        _payloads: payload_store::read_scope(),
    }
}

pub(super) fn in_scope(root: &Path) -> bool {
    QUERY.with_borrow(|query| query.as_ref().is_some_and(|query| query.root == root))
}

pub(super) fn cache_root(path: &Path) -> Option<&Path> {
    let dir = path.parent()?;
    let cache = dir.parent()?;
    let feature = dir.file_name()?.to_str()?;
    (path.file_name()? == "feature.sqlite3"
        && uuid::Uuid::parse_str(feature).is_ok()
        && cache.file_name()? == "cache")
        .then(|| cache.parent())
        .flatten()
}

pub(super) fn connection_feature(conn: &Connection) -> Option<&str> {
    let path = Path::new(conn.path()?);
    cache_root(path)?;
    path.parent()?.file_name()?.to_str()
}

pub(super) fn requested_artifact_feature(root: &Path, id: Option<&str>) -> Option<String> {
    QUERY.with_borrow(|query| {
        let query = query.as_ref()?;
        match &query.selection {
            Selection::Record("artifacts", selected)
                if root == query.root && id == Some(selected.as_str()) =>
            {
                query.opened.clone()
            }
            _ => None,
        }
    })
}

fn feature(
    conn: &Connection,
    root: &Path,
    selection: &Selection,
) -> Result<Option<(String, String)>> {
    let cuts = feature_projection::cuts(conn)?;
    if cuts.is_empty() {
        return Ok(None);
    }
    match selection {
        Selection::Project if cuts.len() == 1 => Ok(cuts.into_iter().next()),
        Selection::Project => Ok(None),
        Selection::Pack(id) => Ok(cuts.into_iter().find(|(feature, _)| feature == id)),
        Selection::Owner(id) => {
            let owner: Option<String> = conn.query_row(
                "SELECT feature_id FROM main.feature_pack_members WHERE kind='owner' AND identity=?1",
                [id],
                |row| row.get(0),
            ).optional().map_err(storage)?;
            Ok(cuts
                .into_iter()
                .find(|(feature, _)| feature == id || owner.as_ref() == Some(feature)))
        }
        Selection::Record(table, id) => {
            // The canonical row wins over projected history. Active workflow
            // calls arrive on every commit and must not rebuild an unrelated
            // archived work item's cache against the new project cursor.
            if conn
                .prepare_cached(&format!("SELECT 1 FROM main.{table} WHERE id=?1"))
                .map_err(storage)?
                .exists([id])
                .map_err(storage)?
            {
                return Ok(None);
            }
            let mut selected = None;
            for (feature, digest) in cuts {
                if feature_pack::with_database(root, &feature, &digest, |db| {
                    db.prepare_cached(&format!("SELECT 1 FROM {table} WHERE id=?1"))
                        .map_err(storage)?
                        .exists([id])
                        .map_err(storage)
                })? {
                    if selected.is_some() {
                        return Ok(None);
                    }
                    selected = Some((feature, digest));
                }
            }
            Ok(selected)
        }
    }
}

fn cache_directory(root: &Path, feature: &str) -> Result<PathBuf> {
    require(uuid::Uuid::parse_str(feature).is_ok(), "工作项缓存身份无效")?;
    let base = root.join("cache");
    let dir = base.join(feature);
    reject_symlink(&base)?;
    reject_symlink(&dir)?;
    Ok(dir)
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ReaderIdentity {
    pub(super) file: PathBuf,
    signature: String,
    device: u64,
    inode: u64,
}

impl ReaderIdentity {
    pub(super) fn still_exists(&self) -> bool {
        fs::symlink_metadata(&self.file)
            .is_ok_and(|m| m.is_file() && m.dev() == self.device && m.ino() == self.inode)
    }
}

fn cached(
    file: &Path,
    signature: &str,
    reuse: &impl Fn(&ReaderIdentity) -> Result<Option<ManagedConnection>>,
) -> Result<Option<(ManagedConnection, ReaderIdentity)>> {
    reject_symlink(file)?;
    let Ok(meta) = file.metadata() else {
        return Ok(None);
    };
    if !meta.is_file() {
        return Ok(None);
    }
    let identity = ReaderIdentity {
        file: file.to_owned(),
        signature: signature.into(),
        device: meta.dev(),
        inode: meta.ino(),
    };
    let conn = if let Some(conn) = reuse(&identity)? {
        conn
    } else {
        let Ok(conn) = ManagedConnection::read_only(file) else {
            return Ok(None);
        };
        let matches = conn
            .query_row("SELECT signature FROM feature_cache_signature", [], |row| {
                row.get::<_, String>(0)
            })
            .is_ok_and(|stored| stored == signature);
        if !matches || !identity.still_exists() {
            return Ok(None);
        }
        conn
    };
    if let Some(dir) = file.parent() {
        let _ = touch(dir);
        QUERY.with_borrow_mut(|query| {
            if let Some(query) = query {
                query.opened = dir
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned);
            }
        });
    }
    Ok(Some((conn, identity)))
}

fn touch(dir: &Path) -> Result<()> {
    if QUERY.with_borrow(|query| {
        query
            .as_ref()
            .is_some_and(|query| query.touched.contains(dir))
    }) {
        return Ok(());
    }
    let stamp = dir.join(LAST_USED);
    reject_symlink(&stamp)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(stamp)
        .map_err(storage)?;
    file.set_modified(SystemTime::now()).map_err(storage)?;
    QUERY.with_borrow_mut(|query| {
        if let Some(query) = query {
            query.touched.insert(dir.to_owned());
        }
    });
    Ok(())
}

pub(super) fn prune(root: &Path, now: SystemTime) -> Result<()> {
    let dir = root.join("cache");
    reject_symlink(&dir)?;
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(&dir).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        let name = entry.file_name();
        let Some(feature) = name
            .to_str()
            .filter(|name| uuid::Uuid::parse_str(name).is_ok())
        else {
            continue;
        };
        if !entry.file_type().map_err(storage)?.is_dir() {
            continue;
        }
        let stamp = entry.path().join(LAST_USED);
        let used = match fs::symlink_metadata(&stamp) {
            Ok(meta) if meta.is_file() => meta.modified().map_err(storage)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => entry
                .metadata()
                .map_err(storage)?
                .modified()
                .map_err(storage)?,
            Ok(_) => continue,
            Err(error) => return Err(storage(error)),
        };
        if now.duration_since(used).is_ok_and(|age| age > RETENTION) {
            remove(root, feature)?;
        }
    }
    Ok(())
}

pub(super) fn read(
    source: &Connection,
    root: &Path,
    build_guard: &Mutex<()>,
    reuse: impl Fn(&ReaderIdentity) -> Result<Option<ManagedConnection>>,
) -> Result<Option<(ManagedConnection, ReaderIdentity)>> {
    let Some((selection, build)) =
        QUERY.with_borrow(|q| q.as_ref().map(|q| (q.selection.clone(), q.build)))
    else {
        return Ok(None);
    };
    match read_selected(source, root, build_guard, &selection, build, reuse)? {
        CacheRead::Ready(reader) => Ok(Some(*reader)),
        CacheRead::NotRequired | CacheRead::Missing => Ok(None),
    }
}

enum CacheRead {
    NotRequired,
    Missing,
    Ready(Box<(ManagedConnection, ReaderIdentity)>),
}

pub(super) fn archived_work_cache(
    source: &Connection,
    root: &Path,
    build_guard: &Mutex<()>,
    work_id: &str,
    prepare: bool,
) -> Result<ArchivedWorkCache> {
    let selection = Selection::Pack(work_id.into());
    Ok(
        match read_selected(source, root, build_guard, &selection, prepare, |_| Ok(None))? {
            CacheRead::NotRequired => ArchivedWorkCache::NotRequired,
            CacheRead::Missing => ArchivedWorkCache::Missing,
            CacheRead::Ready(_) => ArchivedWorkCache::Ready,
        },
    )
}

fn read_selected(
    source: &Connection,
    root: &Path,
    build_guard: &Mutex<()>,
    selection: &Selection,
    build: bool,
    reuse: impl Fn(&ReaderIdentity) -> Result<Option<ManagedConnection>>,
) -> Result<CacheRead> {
    // Pin the live rows and their generation together with SQLite's read snapshot.
    source.execute_batch("BEGIN").map_err(storage)?;
    let outcome = (|| {
        let Some((feature, digest)) = feature(source, root, selection)? else {
            return Ok(CacheRead::NotRequired);
        };
        let (cursor, catalog): (u64, u64) = source
            .query_row(
                "SELECT (SELECT coalesce(max(id),0) FROM main.events),
                    (SELECT revision FROM main.catalog_clock WHERE id=1)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(storage)?;
        let schema: u32 = source
            .query_row("PRAGMA main.schema_version", [], |r| r.get(0))
            .map_err(storage)?;
        let signature = configuration_hash(&(VERSION, root, &digest, cursor, catalog, schema));
        let dir = cache_directory(root, &feature)?;
        let file = dir.join("feature.sqlite3");
        if let Some(conn) = cached(&file, &signature, &reuse)? {
            return Ok(CacheRead::Ready(Box::new(conn)));
        }
        if !build {
            return Ok(CacheRead::Missing);
        }

        let _guard = build_guard.lock().map_err(storage)?;
        if let Some(conn) = cached(&file, &signature, &reuse)? {
            return Ok(CacheRead::Ready(Box::new(conn)));
        }
        let _span = performance::Span::new("feature_cache.build");
        fs::create_dir_all(&dir).map_err(storage)?;
        let pending = tempfile::NamedTempFile::new_in(&dir).map_err(storage)?;
        let mut copy = Connection::open(pending.path()).map_err(storage)?;
        Backup::new(source, &mut copy)
            .map_err(storage)?
            .run_to_completion(512, Duration::from_millis(5), None)
            .map_err(storage)?;
        copy.execute_batch(
            "PRAGMA journal_mode=DELETE; PRAGMA synchronous=OFF; PRAGMA foreign_keys=OFF;",
        )
        .map_err(storage)?;
        let tx = copy.transaction().map_err(storage)?;
        remove_write_triggers(&tx)?;
        feature_pack::with_database(root, &feature, &digest, |archive| {
            merge(&tx, archive, false)?;
            history_archive::expand_feature_cache(&tx, archive, root, &feature)
        })?;
        tx.execute_batch(READ_INDEXES).map_err(storage)?;
        tx.execute_batch(
            "CREATE TABLE feature_cache_signature(signature TEXT NOT NULL);
                          ANALYZE;",
        )
        .map_err(storage)?;
        tx.execute(
            "INSERT INTO feature_cache_signature VALUES(?1)",
            [&signature],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        drop(copy);
        pending.as_file().sync_all().map_err(storage)?;
        pending.persist(&file).map_err(storage)?;
        cached(&file, &signature, &reuse)?
            .map(Box::new)
            .map(CacheRead::Ready)
            .ok_or_else(|| err("storage", "无法打开已发布的工作项缓存"))
    })();
    let end = source.execute_batch("ROLLBACK").map_err(storage);
    let result = outcome?;
    end?;
    Ok(result)
}

fn remove_write_triggers(conn: &Connection) -> Result<()> {
    let mut query = conn
        .prepare("SELECT name FROM sqlite_schema WHERE type='trigger'")
        .map_err(storage)?;
    let names = query
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    for name in names {
        conn.execute_batch(&format!("DROP TRIGGER \"{}\"", name.replace('"', "\"\"")))
            .map_err(storage)?;
    }
    Ok(())
}

pub(super) fn merge(destination: &Connection, archive: &Connection, restoring: bool) -> Result<()> {
    let tables = feature_projection::TABLES;
    for (table, _) in tables {
        if !archive
            .prepare_cached("SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1")
            .map_err(storage)?
            .exists([table])
            .map_err(storage)?
        {
            continue;
        }
        let mut fields = destination
            .prepare(&format!("PRAGMA main.table_xinfo({table})"))
            .map_err(storage)?;
        let mut fields = fields
            .query_map([], |row| {
                Ok((row.get::<_, String>(1)?, row.get::<_, i32>(6)?))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?
            .into_iter()
            .filter_map(|(name, hidden)| (hidden == 0).then_some(format!("\"{name}\"")))
            .collect::<Vec<_>>();
        if feature_projection::order(table) == "rowid" && !restoring {
            // Preserve the archive order, with all project-side versions after it.
            destination
                .execute_batch(&format!("UPDATE {table} SET rowid=rowid+1000000000"))
                .map_err(storage)?;
            fields.insert(0, "rowid".into());
        }
        let values = std::iter::repeat_n("?", fields.len())
            .collect::<Vec<_>>()
            .join(",");
        let cols = fields.join(",");
        let mut insert = destination
            .prepare(&format!(
                "INSERT INTO {table} ({cols}) VALUES({values}) ON CONFLICT DO NOTHING"
            ))
            .map_err(storage)?;
        let order = if feature_projection::order(table) == "rowid" {
            " ORDER BY rowid"
        } else {
            ""
        };
        let mut query = archive
            .prepare(&format!("SELECT {cols} FROM {table}{order}"))
            .map_err(storage)?;
        let mut rows = query.query([]).map_err(storage)?;
        while let Some(row) = rows.next().map_err(storage)? {
            let values = (0..fields.len())
                .map(|i| row.get::<_, SqlValue>(i))
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?;
            insert
                .execute(rusqlite::params_from_iter(values))
                .map_err(storage)?;
        }
    }
    Ok(())
}

pub(super) fn remove(root: &Path, feature: &str) -> Result<()> {
    let dir = cache_directory(root, feature)?;
    crate::domain_work_purge::remove_path(root, &Path::new("cache").join(feature), true)?;
    if let Some(base) = dir.parent() {
        let _ = fs::remove_dir(base);
    }
    Ok(())
}

// The caller established the body reference in a scoped read. The loader
// verifies newly decoded bytes; cache hits verify the digest on disk.
pub(super) fn cached_body(
    root: &Path,
    feature: &str,
    sha: &str,
    ceiling: usize,
    load: impl FnOnce() -> Result<Option<Vec<u8>>>,
) -> Result<Option<Vec<u8>>> {
    use std::io::{Read, Write};
    if !in_scope(root) || sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return load();
    }
    let Ok(dir) = cache_directory(root, feature) else {
        return load();
    };
    let dir = dir.join("objects");
    let path = dir.join(sha);
    let matches =
        |bytes: &[u8]| bytes.len() <= ceiling && format!("{:x}", Sha256::digest(bytes)) == sha;
    if reject_symlink(&dir).is_ok()
        && reject_symlink(&path).is_ok()
        && let Ok(file) = File::open(&path)
    {
        let mut bytes = Vec::new();
        // A cached file cannot expand the original artifact read budget.
        if file
            .take((ceiling as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .is_ok()
            && matches(&bytes)
        {
            let _ = touch(dir.parent().unwrap());
            return Ok(Some(bytes));
        }
    }
    let Some(bytes) = load()? else {
        return Ok(None);
    };
    let publish = || -> Result<()> {
        reject_symlink(&dir)?;
        reject_symlink(&path)?;
        fs::create_dir_all(&dir).map_err(storage)?;
        let mut pending = tempfile::NamedTempFile::new_in(&dir).map_err(storage)?;
        pending.write_all(&bytes).map_err(storage)?;
        pending.persist(&path).map_err(storage)?;
        touch(dir.parent().unwrap())
    };
    if publish().is_err() {
        performance::record("feature_cache.artifact_fallback", 0.0);
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    #[test]
    fn pruning_uses_last_access_and_leaves_the_feature_pack() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let old = id();
        let recent = id();
        let now = SystemTime::now();
        for (feature, age) in [
            (&old, RETENTION + Duration::from_secs(3600)),
            (&recent, RETENTION),
        ] {
            let dir = cache_directory(root, feature).unwrap();
            fs::create_dir_all(&dir).unwrap();
            File::create(dir.join(LAST_USED))
                .unwrap()
                .set_modified(now - age)
                .unwrap();
            File::create(dir.join("feature.sqlite3")).unwrap();
        }
        let features = root.join(feature_pack::DIRECTORY);
        fs::create_dir(&features).unwrap();
        let pack = features.join(format!("{old}.pack"));
        File::create(&pack).unwrap();
        prune(root, now).unwrap();
        assert!(!cache_directory(root, &old).unwrap().exists());
        assert!(
            cache_directory(root, &recent)
                .unwrap()
                .join("feature.sqlite3")
                .is_file()
        );
        assert!(pack.is_file());
    }

    #[test]
    fn cached_snapshot_rebuilds_after_eviction_and_preserves_new_live_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let file = root.join("project.sqlite3");
        let project = open_engineering_connection(&file).unwrap();
        feature_pack::initialize(&project).unwrap();
        feature_projection::initialize(&project).unwrap();
        project.execute("INSERT INTO events(id,target,kind,detail,time) VALUES(2,'feature','read','live',2)", []).unwrap();

        let archived_db = root.join("archive.sqlite3");
        let archived = Connection::open(&archived_db).unwrap();
        archived.execute_batch("CREATE TABLE events(id INTEGER PRIMARY KEY,target TEXT,kind TEXT,detail TEXT,time INTEGER);
            INSERT INTO events VALUES(1,'feature','read','from pack',1);").unwrap();
        drop(archived);
        let bytes = fs::read(archived_db).unwrap();
        let feature = id();
        let folder = root.join(feature_pack::DIRECTORY);
        fs::create_dir(&folder).unwrap();
        let filename = format!("{feature}.pack");
        let pack = folder.join(&filename);
        let mut zip = ZipWriter::new(File::create(&pack).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file("feature.sqlite3", options).unwrap();
        zip.write_all(&bytes).unwrap();
        zip.start_file("feature.json", options).unwrap();
        serde_json::to_writer(
            &mut zip,
            &json!({"format":"devdesk-feature-pack/v1","feature_id":feature,
                "members":{"feature.sqlite3":[bytes.len(),format!("{:x}",Sha256::digest(&bytes))]}}),
        ).unwrap();
        zip.finish().unwrap();
        let digest = format!("{:x}", Sha256::digest(fs::read(&pack).unwrap()));
        project
            .execute(
                "INSERT INTO feature_archives VALUES(?1,?2,'project','[]',?3)",
                rusqlite::params![feature, filename, digest],
            )
            .unwrap();
        project
            .execute(
                "INSERT INTO feature_cuts VALUES(?1,?2)",
                rusqlite::params![feature, digest],
            )
            .unwrap();

        let read_live = ManagedConnection::read_only(&file).unwrap();
        let gate = Mutex::new(());
        let live_instance = id();
        let live_owner = id();
        project
            .execute(
                "INSERT INTO governance_records
                   (id,type,name,scope,definition_id,version,data,content_hash,refs,immutable,revision,created_at)
                 VALUES(?1,'workflow_instance','active','\"project:project\"',?2,1,?3,'hash','{}',0,1,1)",
                rusqlite::params![
                    live_instance,
                    live_owner,
                    json!({"owner_id": live_owner, "root_instance_id": live_instance,
                        "project_id": "project", "status": "running", "steps": []}).to_string(),
                ],
            )
            .unwrap();
        for (method, args) in [
            ("query.workflow_instance", json!({"id": live_instance})),
            ("query.workflow_materials", json!({"owner_id": live_owner})),
            // What lists the whole project is asked again after every commit.
            ("query.orchestration", json!({})),
            ("query.sessions", json!({})),
            ("query.history", json!({})),
        ] {
            let _scope = feature_read_scope(root, method, &args);
            assert!(
                read(&read_live, root, &gate, |_| Ok(None))
                    .unwrap()
                    .is_none(),
                "{method} must not copy the project"
            );
        }
        assert!(!cache_directory(root, &feature).unwrap().exists());
        {
            let _scope = feature_read_scope(root, "query.execution_workspace", &json!({}));
            assert!(
                read(&read_live, root, &gate, |_| Ok(None))
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(
            archived_work_cache(&read_live, root, &gate, &id(), false).unwrap(),
            ArchivedWorkCache::NotRequired
        );
        assert_eq!(
            archived_work_cache(&read_live, root, &gate, &feature, false).unwrap(),
            ArchivedWorkCache::Missing
        );
        assert_eq!(
            archived_work_cache(&read_live, root, &gate, &feature, true).unwrap(),
            ArchivedWorkCache::Ready
        );
        let _scope = feature_read_scope(
            root,
            "query.workflow_materials",
            &json!({"owner_id":feature}),
        );
        let cached = read(&read_live, root, &gate, |_| Ok(None))
            .unwrap()
            .unwrap()
            .0;
        let cached_path = root.join("cache").join(&feature).join("feature.sqlite3");
        let detail = |db: &Connection| {
            db.query_row("SELECT detail FROM events WHERE id=1", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
        };
        assert!(cached_path.is_file());
        assert_eq!(cache_root(&cached_path), Some(root));
        assert_eq!(detail(&cached), "from pack");
        assert_eq!(
            project
                .query_row("SELECT count(*) FROM events", [], |row| row
                    .get::<_, u32>(0))
                .unwrap(),
            1
        );

        fs::remove_file(&cached_path).unwrap();
        assert_eq!(
            archived_work_cache(&read_live, root, &gate, &feature, false).unwrap(),
            ArchivedWorkCache::Missing
        );
        let rebuilt = read(&read_live, root, &gate, |_| Ok(None))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(detail(&rebuilt), "from pack");
        assert!(cached_path.is_file());
        project.execute_batch("INSERT INTO events VALUES(1,'feature','read','new live row',1), (3,'feature','read','new event',3);").unwrap();
        let refreshed = read(&read_live, root, &gate, |_| Ok(None))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(detail(&refreshed), "new live row");
        assert_eq!(detail(&rebuilt), "from pack");

        remove(root, &feature).unwrap();
        assert!(!cached_path.exists());
        assert!(pack.is_file());
    }

    #[test]
    fn cached_payload_reuses_verified_bytes_and_repairs_a_damaged_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let feature = id();
        let _scope = feature_read_scope(root, "query.artifact", &json!({"id":id()}));
        let original = b"sealed data";
        let sha = format!("{:x}", Sha256::digest(original));
        let load = || Ok(Some(original.to_vec()));
        let first = cached_body(root, &feature, &sha, original.len(), load).unwrap();
        let hit = cached_body(root, &feature, &sha, original.len(), || {
            panic!("cache missed")
        })
        .unwrap();
        assert_eq!(hit, first);
        let source = cache_directory(root, &feature)
            .unwrap()
            .join("objects")
            .join(&sha);
        fs::write(&source, b"bad").unwrap();
        assert_eq!(
            cached_body(root, &feature, &sha, original.len(), load).unwrap(),
            first
        );
        assert_eq!(fs::read(source).unwrap(), original);
    }
}
