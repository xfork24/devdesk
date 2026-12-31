//! Immutable terminal work packages, published before legacy files can be retired.
use super::*;
use rusqlite::{OptionalExtension, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufReader, Read},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(super) const LAYOUT: &str = "single-host-resource-v2-feature-packs";
pub(super) const DIRECTORY: &str = "workflows";
const LEGACY_DIRECTORY: &str = "features";
const FORMAT: &str = "devdesk-feature-pack/v1";

mod archive;
mod databases;
mod retirement;
mod sources;

use archive::*;
pub(crate) use archive::{archive_ready, ready, recover_replacements};
pub(crate) use databases::with_database;
use retirement::*;
pub(crate) use retirement::{
    archived_artifact_owner, archived_event_detail, archived_receipt, detach,
    include_purge_members, remove_pack,
};
fn owned_extension_journal(
    entry: &fs::DirEntry,
    kind: &str,
    owners: &BTreeSet<&str>,
) -> Result<bool> {
    if !entry.file_type().map_err(storage)?.is_file()
        || entry.metadata().map_err(storage)?.len() > 4 * 1024 * 1024
    {
        return Ok(false);
    }
    let Ok(body): std::result::Result<Value, _> =
        serde_json::from_slice(&fs::read(entry.path()).map_err(storage)?)
    else {
        return Ok(false);
    };
    Ok(devdesk_core::extension_matches_owned_journal(
        kind, &body, owners,
    ))
}

pub(super) fn initialize(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS feature_archives(
            feature_id TEXT PRIMARY KEY, filename TEXT NOT NULL UNIQUE,
            project_id TEXT NOT NULL, roots JSON NOT NULL, digest TEXT NOT NULL
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS feature_pack_members(
            kind TEXT NOT NULL, identity TEXT NOT NULL, feature_id TEXT NOT NULL
                REFERENCES feature_archives(feature_id),
            PRIMARY KEY(kind,identity)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS feature_pack_objects(
            sha256 TEXT NOT NULL, feature_id TEXT NOT NULL REFERENCES feature_archives(feature_id),
            PRIMARY KEY(sha256,feature_id)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS feature_pack_history(
            block_id INTEGER NOT NULL, feature_id TEXT NOT NULL REFERENCES feature_archives(feature_id),
            PRIMARY KEY(block_id,feature_id)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS feature_archive_cleanup(
            feature_id TEXT PRIMARY KEY REFERENCES feature_archives(feature_id)
         ) WITHOUT ROWID;",
    )
    .map_err(resource_commits::sqlite_error)
}

/// Upgrade the directory name while opening the project under its exclusive lock.
pub(super) fn migrate_directory(root: &Path) -> Result<()> {
    let legacy = root.join(LEGACY_DIRECTORY);
    let current = root.join(DIRECTORY);
    reject_symlink(&legacy)?;
    reject_symlink(&current)?;
    if legacy.try_exists().map_err(storage)? {
        require(legacy.is_dir(), "原工作流归档路径不是目录")?;
        require(
            !current.try_exists().map_err(storage)?,
            "工作流归档同时存在 features 和 workflows 目录",
        )?;
        fs::rename(legacy, current).map_err(storage)?;
        File::open(root)
            .and_then(|dir| dir.sync_all())
            .map_err(storage)?;
    } else if current.try_exists().map_err(storage)? {
        require(current.is_dir(), "工作流归档路径不是目录")?;
    }
    Ok(())
}

pub(super) fn has_archive_directory(root: &Path) -> bool {
    root.join(DIRECTORY).is_dir() || root.join(LEGACY_DIRECTORY).is_dir()
}

fn pack_path_in(dir: PathBuf, feature: &str) -> Result<PathBuf> {
    require(
        uuid::Uuid::parse_str(feature).is_ok(),
        "工作项 归档身份无效",
    )?;
    reject_symlink(&dir)?;
    let path = dir.join(format!("{feature}.pack"));
    reject_symlink(&path)?;
    Ok(path)
}

fn pack_path(root: &Path, feature: &str) -> Result<PathBuf> {
    pack_path_in(root.join(DIRECTORY), feature)
}

fn readable_pack_path(root: &Path, feature: &str) -> Result<PathBuf> {
    let current = pack_path(root, feature)?;
    if current.parent().unwrap().try_exists().map_err(storage)? {
        return Ok(current);
    }
    // Read-only snapshots can open a project before an exclusive Host migrates it.
    let legacy = pack_path_in(root.join(LEGACY_DIRECTORY), feature)?;
    if legacy.try_exists().map_err(storage)? {
        return Ok(legacy);
    }
    Ok(current)
}

pub(super) fn verify_migration_packs(conn: &Connection, root: &Path) -> Result<()> {
    require(
        !(root.join(LEGACY_DIRECTORY).exists() && root.join(DIRECTORY).exists()),
        "工作流归档同时存在 features 和 workflows 目录",
    )?;
    for (id, digest) in archives(conn)? {
        let path = readable_pack_path(root, &id)?;
        require(
            digest_reader(&mut File::open(&path).map_err(storage)?)? == digest,
            format!("工作项 {id} 的封存包摘要不符"),
        )?;
        let manifest = manifest(root, &id)?;
        let hashes = serde_json::from_value(manifest["members"].clone()).map_err(storage)?;
        verify_members(&path, &hashes)?;
        with_database(root, &id, &digest, |db| {
            let status: String = db
                .query_row("PRAGMA integrity_check", [], |row| row.get(0))
                .map_err(storage)?;
            require(status == "ok", format!("工作项 {id} 的封存库不完整"))
        })?;
    }
    Ok(())
}

fn feature_for(conn: &Connection, kind: &str, identity: &str) -> Result<Option<String>> {
    if conn
        .prepare_cached("SELECT 1 FROM sqlite_schema WHERE name='feature_pack_members'")
        .map_err(storage)?
        .exists([])
        .map_err(storage)?
    {
        conn.query_row(
            "SELECT feature_id FROM feature_pack_members WHERE kind=?1 AND identity=?2",
            params![kind, identity],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)
    } else {
        Ok(None)
    }
}

pub(super) fn archive(root: &Path, feature: &str) -> Result<ZipArchive<BufReader<File>>> {
    let input = File::open(readable_pack_path(root, feature)?).map_err(storage)?;
    ZipArchive::new(BufReader::new(input)).map_err(storage)
}

type OpenArchives = BTreeMap<PathBuf, ZipArchive<BufReader<File>>>;
/// A read keeps at most this many packs open, each with its parsed directory.
const OPEN_ARCHIVES: usize = 4;
thread_local! {
    static ARCHIVES: std::cell::RefCell<Option<OpenArchives>> = const { std::cell::RefCell::new(None) };
}

/// Follows the outermost `payload_store::ReadScope`: packs opened by one read
/// are reused until it ends, never by a later read.
pub(super) fn reuse_archives(active: bool) {
    ARCHIVES.with_borrow_mut(|open| *open = active.then(BTreeMap::new));
}

fn with_archive<T>(
    root: &Path,
    feature: &str,
    read: impl FnOnce(&mut ZipArchive<BufReader<File>>) -> Result<T>,
) -> Result<T> {
    ARCHIVES.with_borrow_mut(|open| {
        let Some(open) = open else {
            return read(&mut archive(root, feature)?);
        };
        let key = root.join(feature);
        if let Some(zip) = open.get_mut(&key) {
            return read(zip);
        }
        let mut zip = archive(root, feature)?;
        let value = read(&mut zip)?;
        if open.len() < OPEN_ARCHIVES {
            open.insert(key, zip);
        }
        Ok(value)
    })
}

pub(super) fn object(
    conn: &Connection,
    root: &Path,
    sha: &str,
    ceiling: usize,
) -> Result<Option<Vec<u8>>> {
    if !conn
        .prepare_cached("SELECT 1 FROM main.sqlite_schema WHERE name='feature_pack_objects'")
        .map_err(storage)?
        .exists([])
        .map_err(storage)?
    {
        return Ok(None);
    }
    let owner: Option<String> = conn.query_row(
        "SELECT feature_id FROM main.feature_pack_objects WHERE sha256=?1 ORDER BY feature_id LIMIT 1",
        [sha], |row| row.get(0)
    ).optional().map_err(storage)?;
    let Some(owner) = owner else { return Ok(None) };
    let bytes = with_archive(root, &owner, |zip| {
        let member = zip.by_name(&format!("objects/{sha}")).map_err(storage)?;
        let mut bytes = Vec::new();
        member
            .take((ceiling as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(storage)?;
        Ok(bytes)
    })?;
    require(
        format!("{:x}", Sha256::digest(&bytes)) == sha,
        "工作项正文摘要不匹配",
    )?;
    Ok(Some(bytes))
}

pub(super) fn history_owner(conn: &Connection, id: i64) -> Result<Option<String>> {
    if conn
        .prepare_cached("SELECT 1 FROM main.sqlite_schema WHERE name='feature_pack_history'")
        .map_err(storage)?
        .exists([])
        .map_err(storage)?
    {
        let scoped = conn.query_row(
            "SELECT feature_id FROM feature_pack_history WHERE block_id=?1 ORDER BY feature_id LIMIT 1",
            [id], |row| row.get(0),
        ).optional().map_err(storage)?;
        if scoped.is_some() {
            return Ok(scoped);
        }
    }
    feature_for(conn, "history", &id.to_string())
}

pub(super) fn history(conn: &Connection, identity: i64, digest: &str) -> Result<Option<Vec<u8>>> {
    let Some(feature) = history_owner(conn, identity)? else {
        return Ok(None);
    };
    let root = project_storage::connection_root(conn)
        .ok_or_else(|| err("storage", "工作项 归档目录无法解析"))?;
    let mut pack = archive(&root, &feature)?;
    let mut member = pack
        .by_name(&format!("history/{digest}.json.gz"))
        .map_err(storage)?;
    let mut compressed = Vec::with_capacity(member.size() as usize);
    member.read_to_end(&mut compressed).map_err(storage)?;
    Ok(Some(compressed))
}

/// Legacy gzip packs are stored byte-for-byte within the 工作项 package.
/// SQLite's existing offsets therefore only need a base offset in the ZIP.
pub(super) fn payload_location(
    conn: &Connection,
    root: &Path,
    name: &str,
) -> Result<Option<(File, u64, u64)>> {
    let Some(feature) = feature_for(conn, "payload", name)? else {
        return Ok(None);
    };
    let mut pack = archive(root, &feature)?;
    let member = pack
        .by_name(&format!("payloads/{name}.pack"))
        .map_err(storage)?;
    require(
        member.compression() == CompressionMethod::Stored
            && member.size() == member.compressed_size(),
        "工作项 正文段必须支持原偏移读取",
    )?;
    let offset = member
        .data_start()
        .ok_or_else(|| err("storage", "工作项 正文段缺少偏移"))?;
    let length = member.size();
    Ok(Some((
        File::open(readable_pack_path(root, &feature)?).map_err(storage)?,
        offset,
        length,
    )))
}

const OWNERSHIP: &str = "
DROP TABLE IF EXISTS temp.feature_roots;
DROP TABLE IF EXISTS temp.feature_workflows;
DROP TABLE IF EXISTS temp.feature_owners;
DROP TABLE IF EXISTS temp.feature_sessions;
DROP TABLE IF EXISTS temp.feature_steps;
DROP TABLE IF EXISTS temp.feature_operations;
DROP TABLE IF EXISTS temp.feature_extension_operations;
DROP TABLE IF EXISTS temp.feature_records;
DROP TABLE IF EXISTS temp.feature_artifacts;
DROP TABLE IF EXISTS temp.feature_snapshots;
DROP TABLE IF EXISTS temp.feature_versions;
CREATE TEMP TABLE feature_roots(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_workflows(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_owners(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_sessions(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_steps(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_operations(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_extension_operations(
 extension_id TEXT, project_id TEXT, id TEXT, PRIMARY KEY(extension_id,project_id,id)
) WITHOUT ROWID;
CREATE TEMP TABLE feature_records(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_artifacts(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_snapshots(id TEXT PRIMARY KEY) WITHOUT ROWID;
DROP TABLE IF EXISTS temp.feature_seed;
CREATE TEMP TABLE feature_seed(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_versions(kind TEXT,resource_id TEXT,PRIMARY KEY(kind,resource_id)) WITHOUT ROWID;";

#[cfg(test)]
pub(crate) mod tests;
