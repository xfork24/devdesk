use super::*;

pub(super) fn clean_archived_project(
    conn: &mut Connection,
    store: &SqliteStore,
    runtime_idle: bool,
) -> Result<bool> {
    if !conn
        .prepare_cached("SELECT 1 FROM feature_cuts LIMIT 1")
        .map_err(storage)?
        .exists([])
        .map_err(storage)?
    {
        return Ok(true);
    }
    let root = &store.root;
    let idle = project_storage_idle(conn)?;
    if !idle
        && !conn
            .prepare_cached(
                "SELECT 1 FROM feature_archive_cleanup JOIN feature_cuts USING(feature_id) LIMIT 1",
            )
            .map_err(storage)?
            .exists([])
            .map_err(storage)?
    {
        return Ok(true);
    }
    let Some(_payloads) = store.connection.payload_cleanup()? else {
        return Ok(false);
    };
    let Some(_publication) = store.connection.archive_publication()? else {
        return Ok(false);
    };
    let pending = strings(
        conn,
        "SELECT c.feature_id FROM feature_archive_cleanup c
         JOIN feature_cuts s USING(feature_id) ORDER BY c.feature_id",
    )?;
    let idle = idle && project_storage_idle(conn)?;
    for feature in &pending {
        retire_scoped(conn, root, feature)?;
    }
    if root.join("payloads/objects").is_dir() {
        if idle {
            let mut retained = BTreeSet::new();
            // Older packs can refer to the original project payload store.
            let legacy: Vec<(String, String)> = {
                let mut query = conn.prepare(
                    "SELECT DISTINCT a.feature_id,a.digest FROM feature_archives a
                     JOIN feature_pack_members m USING(feature_id) WHERE m.kind IN ('payload','history')",
                ).map_err(storage)?;
                query
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                    .map_err(storage)?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(storage)?
            };
            for (feature, digest) in legacy {
                with_database(root, &feature, &digest, |archive| {
                    payload_store::keep_archive_references(conn, archive, &mut retained)
                })?;
            }
            payload_store::inline_small_receipts(conn)?;
            payload_store::retire_orphans(conn, root, retained)?;
        } else {
            payload_store::retire_archived_objects(conn, root, &pending)?;
        }
    }
    if idle && root.join("payloads/packs").is_dir() {
        retire_legacy_payloads(conn, root)?;
    }
    clean_empty(&root.join("payloads"))?;
    if !pending.is_empty() || idle && root.join("history").is_dir() {
        let tx = conn.transaction().map_err(storage)?;
        history_archive::prune(&tx)?;
        tx.execute(
            "DELETE FROM feature_archive_cleanup WHERE feature_id IN (SELECT value FROM json_each(?1))",
            [json!(pending).to_string()],
        ).map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    clean_empty(&root.join("history"))?;
    {
        let _directories = match ARTIFACT_DIRECTORIES.try_write() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(false),
            Err(error) => return Err(storage(error)),
        };
        clean_empty(&root.join("artifacts"))?;
    }
    if runtime_idle && idle {
        retire_runtime_cache(root, &[])?;
    }
    Ok(true)
}

pub(super) fn retire_legacy_payloads(conn: &Connection, root: &Path) -> Result<()> {
    use std::io::{Seek, SeekFrom};

    let dir = root.join("payloads/packs");
    reject_symlink(&root.join("payloads"))?;
    reject_symlink(&dir)?;
    let mut query = conn
        .prepare_cached(
            "SELECT m.identity, c.feature_id, c.digest FROM feature_pack_members m
         JOIN feature_cuts c USING(feature_id) JOIN feature_archives a USING(feature_id)
         WHERE m.kind='payload' AND c.digest=a.digest ORDER BY c.feature_id,m.identity",
        )
        .map_err(storage)?;
    let mut verified = BTreeSet::new();
    for row in query
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(storage)?
    {
        let (name, feature, digest) = row.map_err(storage)?;
        require(
            uuid::Uuid::parse_str(name.strip_prefix("gzip-").unwrap_or(&name)).is_ok(),
            "旧正文包身份无效",
        )?;
        let path = dir.join(format!("{name}.pack"));
        reject_symlink(&path)?;
        if !path.is_file() {
            continue;
        }
        if verified.insert(feature.clone()) {
            let mut pack = File::open(pack_path(root, &feature)?).map_err(storage)?;
            require(
                digest_reader(&mut pack)? == digest,
                "工作项包校验失败，无法清理原文件",
            )?;
        }
        let Some((mut packed, start, length)) = payload_location(conn, root, &name)? else {
            continue;
        };
        let mut loose = File::open(&path).map_err(storage)?;
        require(
            loose.metadata().map_err(storage)?.len() == length,
            "旧正文包大小与归档不符",
        )?;
        packed.seek(SeekFrom::Start(start)).map_err(storage)?;
        require(
            digest_reader(&mut loose)? == digest_reader(&mut packed.take(length))?,
            "旧正文包与归档内容不符",
        )?;
        fs::remove_file(path).map_err(storage)?;
    }
    Ok(())
}

pub(super) fn register_old_owners(conn: &Connection, root: &Path) -> Result<()> {
    for (feature, digest) in archives(conn)? {
        if feature_for(conn, "owner", &feature)?.is_some() {
            continue;
        }
        let owners = with_database(root, &feature, &digest, |archive| {
            strings(
                archive,
                "SELECT DISTINCT json_extract(data,'$.owner_id') FROM governance_records
                WHERE type='workflow_instance' AND json_type(data,'$.owner_id')='text'",
            )
        })?;
        let mut insert = conn
            .prepare_cached("INSERT OR IGNORE INTO feature_pack_members VALUES('owner',?1,?2)")
            .map_err(storage)?;
        for owner in owners
            .iter()
            .filter(|o| uuid::Uuid::parse_str(o).is_ok())
            .chain(std::iter::once(&feature))
        {
            insert.execute(params![owner, feature]).map_err(storage)?;
        }
    }
    Ok(())
}

pub(super) fn retire_scoped(conn: &mut Connection, root: &Path, feature: &str) -> Result<()> {
    let digest: String = conn
        .query_row(
            "SELECT digest FROM feature_archives WHERE feature_id=?1",
            [feature],
            |row| row.get(0),
        )
        .map_err(storage)?;
    let (sessions, artifacts) = with_database(root, feature, &digest, |archive| {
        Ok((
            strings(archive, "SELECT id FROM sessions")?,
            load_table::<Artifact>(archive, "artifacts")?,
        ))
    })?;
    let files = FileArtifacts::new(root.to_owned());
    for artifact in artifacts {
        if conn
            .prepare_cached("SELECT 1 FROM main.artifacts WHERE relative_path=?1")
            .map_err(storage)?
            .exists([&artifact.relative_path])
            .map_err(storage)?
        {
            continue;
        }
        let path = files.checked_path(&artifact.relative_path)?;
        if path.is_file() {
            require(
                digest_reader(&mut File::open(&path).map_err(storage)?)? == artifact.sha256,
                "产物已变化，原文件仍需保留",
            )?;
            fs::remove_file(path).map_err(storage)?;
        }
    }
    for session in sessions {
        if uuid::Uuid::parse_str(&session).is_ok()
            && !conn
                .prepare_cached("SELECT 1 FROM main.sessions WHERE id=?1")
                .map_err(storage)?
                .exists([&session])
                .map_err(storage)?
        {
            crate::domain_work_purge::remove_path(
                root,
                &Path::new("execution/sessions").join(session),
                true,
            )?;
        }
    }
    let hashes: BTreeMap<String, (u64, String)> =
        serde_json::from_value(manifest(root, feature)?["members"].clone()).map_err(storage)?;
    for (name, (size, hash)) in hashes {
        let Some(operation) = name
            .strip_prefix("execution/git-operations/")
            .and_then(split_journal)
            .map(|(_, op)| op)
            .or_else(|| {
                name.strip_prefix("execution/tests/")
                    .and_then(|p| p.split_once('/'))
                    .map(|(op, _)| op)
            })
        else {
            continue;
        };
        if conn
            .prepare_cached(
                "SELECT 1 FROM main.extension_operations WHERE id=?1 AND (blocking OR review_required)",
            )
            .map_err(storage)?
            .exists([operation])
            .map_err(storage)?
        {
            continue;
        }
        let mut path = root.to_owned();
        for part in Path::new(&name).components() {
            let std::path::Component::Normal(part) = part else {
                return Err(err("storage", "执行归档路径无效"));
            };
            path.push(part);
            reject_symlink(&path)?;
        }
        if path.is_file() {
            require(
                path.metadata().map_err(storage)?.len() == size
                    && digest_reader(&mut File::open(&path).map_err(storage)?)? == hash,
                "Git 或测试记录已变化，原文件仍需保留",
            )?;
            fs::remove_file(path).map_err(storage)?;
        }
    }
    Ok(())
}
pub(super) fn clean_empty(root: &Path) -> Result<()> {
    prune_empty_descendants(root)?;
    if root.is_dir() {
        remove_empty_directory(root)?;
    }
    Ok(())
}

fn prune_empty_descendants(root: &Path) -> Result<()> {
    reject_symlink(root)?;
    if !root.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(root).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        if entry.file_type().map_err(storage)?.is_dir() {
            clean_empty(&entry.path())?;
        } else if entry.file_name() == ".DS_Store" && entry.file_type().map_err(storage)?.is_file()
        {
            fs::remove_file(entry.path()).map_err(storage)?;
        }
    }
    Ok(())
}

/// An empty directory holds nothing to retire. Docker Desktop leaves a rule against deletion
/// on former mount points; such a directory stays and must not stop the cleanup.
pub(super) fn remove_empty_directory(root: &Path) -> Result<()> {
    match fs::remove_dir(root) {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::DirectoryNotEmpty
                    | std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(storage(error)),
    }
}

pub(super) fn retire_runtime_cache(root: &Path, sessions: &[String]) -> Result<()> {
    let execution = root.join("execution");
    reject_symlink(&execution)?;
    for session in sessions {
        require(uuid::Uuid::parse_str(session).is_ok(), "归档会话身份无效")?;
        let session = execution.join("sessions").join(session);
        reject_symlink(&session)?;
        for relative in [
            "state/codex/auth.json",
            "state/codex/.sandbox_migration",
            "state/codex/.sqlite-maintenance.lock",
            "state/codex/thread-writer-locks/.coordination.lock",
            "state/zcode/.zcode/cli/config.json",
        ] {
            let mut path = session.clone();
            for part in Path::new(relative).components() {
                path.push(part);
                reject_symlink(&path)?;
            }
            if path.is_file() {
                fs::remove_file(path).map_err(storage)?;
            }
        }
    }
    if execution.is_dir() {
        for entry in fs::read_dir(&execution).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            let name = entry.file_name();
            let Some((prefix, suffix)) = name.to_str().and_then(|name| name.rsplit_once('.'))
            else {
                continue;
            };
            let digest = match suffix {
                "json" => prefix
                    .strip_prefix(".permission-")
                    .or_else(|| prefix.strip_prefix(".seccomp-")),
                "js" | "mjs" => prefix.strip_prefix(".tool-policy-"),
                _ => None,
            };
            if entry.file_type().map_err(storage)?.is_file()
                && (entry.file_name() == ".DS_Store"
                    || digest
                        .is_some_and(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit())))
            {
                fs::remove_file(entry.path()).map_err(storage)?;
            }
        }
    }
    for name in ["git-operations", "tests"] {
        clean_empty(&execution.join(name))?;
    }
    // Stable bind ancestors keep their identity across archival cleanup.
    prune_empty_descendants(&execution.join("sessions"))
}

pub(super) type Receipt = (String, String, String, u64);

pub(super) fn native_receipt(id: &str) -> bool {
    [
        "provider-observe-batch:",
        "provider-poll-settle:",
        "provider-poll-observe:",
    ]
    .iter()
    .any(|prefix| id.starts_with(prefix))
}

#[derive(Default)]
pub(super) struct DatabaseCache(Vec<(PathBuf, String, Connection)>);
pub(super) static DATABASES: std::sync::OnceLock<Mutex<DatabaseCache>> = std::sync::OnceLock::new();

pub(crate) fn with_database<T>(
    root: &Path,
    feature: &str,
    digest: &str,
    read: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    let key = readable_pack_path(root, feature)?;
    let mut cache = DATABASES
        .get_or_init(Default::default)
        .lock()
        .map_err(storage)?;
    if let Some(i) = cache
        .0
        .iter()
        .position(|(file, hash, _)| file == &key && hash == digest)
    {
        let entry = cache.0.remove(i);
        cache.0.push(entry);
    } else {
        require(
            digest_reader(&mut File::open(&key).map_err(storage)?)? == digest,
            "工作项包与项目索引的摘要不符",
        )?;
        let manifest = manifest(root, feature)?;
        let (size, sha): (u64, String) =
            serde_json::from_value(manifest["members"]["feature.sqlite3"].clone())
                .map_err(storage)?;
        let mut zip = archive(root, feature)?;
        let mut entry = zip.by_name("feature.sqlite3").map_err(storage)?;
        require(entry.size() == size, "工作项 数据库大小与清单不相符")?;
        let mut temporary = tempfile::NamedTempFile::new().map_err(storage)?;
        std::io::copy(&mut entry, &mut temporary).map_err(storage)?;
        require(
            digest_reader(&mut File::open(temporary.path()).map_err(storage)?)? == sha,
            "工作项 数据库校验失败",
        )?;
        cache.0.retain(|(file, _, _)| file != &key);
        let read_only = Connection::open_with_flags(
            temporary.path(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(storage)?;
        schema_migration::upgrade_archived_view(&read_only, temporary.path())?;
        // The SQLite handle retains the unlinked file for its bounded cache lifetime.
        drop(temporary);
        cache.0.push((key, digest.into(), read_only));
        if cache.0.len() > 4 {
            cache.0.remove(0);
        }
    }
    read(
        &cache
            .0
            .last()
            .ok_or_else(|| err("storage", "工作项 数据库缓存未建立"))?
            .2,
    )
}

pub(crate) fn include_purge_members(
    conn: &Connection,
    root: &Path,
    feature: &str,
    plan: &mut Value,
) -> Result<()> {
    let digest: Option<String> = conn
        .query_row(
            "SELECT digest FROM feature_archives WHERE feature_id=?1",
            [feature],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    let Some(digest) = digest else { return Ok(()) };
    with_database(root, feature, &digest, |archive| {
        for (key, sql) in [
            ("sessions", "SELECT id FROM sessions"),
            (
                "workflows",
                "SELECT id FROM governance_records WHERE type='workflow_instance'",
            ),
            (
                "owners",
                "SELECT json_extract(data,'$.owner_id') FROM governance_records
                WHERE type='workflow_instance' AND json_type(data,'$.owner_id')='text'",
            ),
            ("operations", "SELECT id FROM extension_operations"),
            (
                "experiences",
                "SELECT id FROM governance_records WHERE type='experience'",
            ),
        ] {
            let mut ids: BTreeSet<String> =
                serde_json::from_value(plan[key].clone()).map_err(storage)?;
            ids.extend(strings(archive, sql)?);
            plan[key] = json!(ids);
        }
        Ok(())
    })
}

// A pack may hold evidence for more than one root. Restore missing files of
// surviving sessions and operations only, without replacing newer live files.
fn preserve_execution_files(conn: &Connection, root: &Path, feature: &str) -> Result<()> {
    let hashes: BTreeMap<String, (u64, String)> =
        serde_json::from_value(manifest(root, feature)?["members"].clone()).map_err(storage)?;
    let mut zip = archive(root, feature)?;
    let mut sessions = conn
        .prepare_cached("SELECT 1 FROM main.sessions WHERE id=?1")
        .map_err(storage)?;
    let mut operations = conn
        .prepare_cached("SELECT 1 FROM main.extension_operations WHERE id=?1")
        .map_err(storage)?;
    for (name, (size, hash)) in hashes {
        let Some((kind, tail)) = name
            .strip_prefix("execution/")
            .and_then(|s| s.split_once('/'))
        else {
            continue;
        };
        let (lookup, id) = match kind {
            "sessions" => (&mut sessions, tail.split_once('/').map(|v| v.0)),
            "tests" => (&mut operations, tail.split_once('/').map(|v| v.0)),
            "git-operations" => (&mut operations, split_journal(tail).map(|v| v.1)),
            _ => continue,
        };
        let Some(id) = id.filter(|id| uuid::Uuid::parse_str(id).is_ok()) else {
            continue;
        };
        if !lookup.exists([id]).map_err(storage)? {
            continue;
        }
        let mut path = root.to_owned();
        for part in Path::new(&name).components() {
            let std::path::Component::Normal(part) = part else {
                return Err(err("storage", "执行归档路径无效"));
            };
            path.push(part);
            reject_symlink(&path)?;
        }
        if path.is_file() {
            continue;
        }
        let parent = path
            .parent()
            .ok_or_else(|| err("storage", "执行归档路径无效"))?;
        fs::create_dir_all(parent).map_err(storage)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(storage)?;
        let mut entry = zip.by_name(&name).map_err(storage)?;
        require(
            entry.size() == size
                && std::io::copy(&mut entry, &mut temporary).map_err(storage)? == size
                && digest_reader(&mut File::open(temporary.path()).map_err(storage)?)? == hash,
            "执行证据校验失败",
        )?;
        temporary.persist_noclobber(path).map_err(storage)?;
    }
    Ok(())
}

pub(crate) fn detach(conn: &Connection, root: &Path, feature: &str) -> Result<bool> {
    let sealed = conn
        .prepare_cached("SELECT 1 FROM feature_archives WHERE feature_id=?1")
        .map_err(storage)?
        .exists([feature])
        .map_err(storage)?;
    if !sealed {
        return Ok(false);
    }
    preserve_execution_files(conn, root, feature)?;
    payload_store::preserve_before_feature_removal(conn, root, feature)?;
    history_archive::preserve_before_feature_removal(conn, feature)?;
    for table in [
        "feature_cuts",
        "feature_archive_cleanup",
        "feature_pack_members",
        "feature_pack_objects",
        "feature_pack_history",
        "feature_archives",
    ] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE feature_id=?1"),
            [feature],
        )
        .map_err(storage)?;
    }
    Ok(true)
}

pub(crate) fn remove_pack(root: &Path, feature: &str) -> Result<()> {
    let path = pack_path(root, feature)?;
    feature_cache::remove(root, feature)?;
    crate::domain_work_purge::remove_path(
        root,
        &Path::new(DIRECTORY).join(format!("{feature}.pack")),
        false,
    )?;
    if let Some(cache) = DATABASES.get() {
        cache
            .lock()
            .map_err(storage)?
            .0
            .retain(|(file, _, _)| file != &path);
    }
    if let Some(parent) = path.parent().filter(|parent| parent.is_dir()) {
        File::open(parent)
            .and_then(|parent| parent.sync_all())
            .map_err(storage)?;
    }
    Ok(())
}

pub(super) fn archives(conn: &Connection) -> Result<Vec<(String, String)>> {
    if !conn
        .prepare_cached("SELECT 1 FROM sqlite_schema WHERE name='feature_archives'")
        .map_err(storage)?
        .exists([])
        .map_err(storage)?
    {
        return Ok(Vec::new());
    }
    let mut query = conn
        .prepare_cached("SELECT feature_id,digest FROM feature_archives ORDER BY feature_id")
        .map_err(storage)?;
    query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

pub(super) fn receipt(conn: &Connection, id: &str) -> Result<Option<Receipt>> {
    conn.query_row(
        "SELECT fingerprint,result,versions,cursor FROM operations WHERE id=?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )
    .optional()
    .map_err(storage)
}

pub(crate) fn archived_receipt(conn: &Connection, id: &str) -> Result<Option<Receipt>> {
    if !native_receipt(id)
        && !conn
            .prepare_cached("SELECT 1 FROM main.sqlite_schema WHERE name='feature_cuts'")
            .map_err(storage)?
            .exists([])
            .map_err(storage)?
    {
        return Ok(None);
    }
    let packs = archives(conn)?;
    if packs.is_empty() {
        return Ok(None);
    }
    let root = project_storage::connection_root(conn)
        .ok_or_else(|| err("storage", "工作项 归档缺少项目目录"))?;
    for (feature, digest) in packs {
        if let Some(saved) =
            with_database(&root, &feature, &digest, |archive| receipt(archive, id))?
        {
            return Ok(Some(saved));
        }
    }
    Ok(None)
}

pub(crate) fn archived_artifact_owner(
    conn: &Connection,
    root: &Path,
    id: Option<&str>,
    path: &str,
    sha: &str,
) -> Result<Option<String>> {
    for (feature, digest) in archives(conn)? {
        if with_database(root, &feature, &digest, |archive| {
            archive
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM artifacts WHERE (?1 IS NULL OR id=?1)
               AND relative_path=?2 AND sha256=?3)",
                    params![id, path, sha],
                    |row| row.get(0),
                )
                .map_err(storage)
        })? {
            return Ok(Some(feature));
        }
    }
    Ok(None)
}

pub(crate) fn archived_event_detail(conn: &Connection, cursor: u64) -> Result<Option<String>> {
    let entries = archives(conn)?;
    if entries.is_empty() {
        return Ok(None);
    }
    let root =
        project_storage::connection_root(conn).ok_or_else(|| err("storage", "工作档案目录缺失"))?;
    for (feature, digest) in entries {
        if let Some(detail) = with_database(&root, &feature, &digest, |archive| {
            archive
                .query_row(
                    "SELECT detail FROM events WHERE id=?1 AND kind='resource.changed'",
                    [cursor],
                    |r| r.get(0),
                )
                .optional()
                .map_err(storage)
        })? {
            return Ok(Some(detail));
        }
    }
    Ok(None)
}

#[cfg(unix)]
#[test]
fn a_protected_empty_directory_does_not_stop_the_cleanup() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let guarded = directory.path().join("guarded");
    fs::create_dir_all(guarded.join("mount")).unwrap();
    fs::create_dir_all(directory.path().join("scratch/cache")).unwrap();
    let mode = |mode| fs::set_permissions(&guarded, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    let pruned = prune_empty_descendants(directory.path());
    let kept = guarded.join("mount").is_dir();
    mode(0o755);
    pruned.unwrap();
    assert!(kept, "the rule against deletion holds");
    assert!(!directory.path().join("scratch").exists());
}
