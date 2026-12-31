//! The databases inside the packs of a project, opened once and kept while they are in use.
//!
//! Every commit asks whether its command already ran in an archived work item. The answer is
//! almost always no, so it comes from the ids alone and no pack is read again for it.
use super::*;
use std::{
    collections::{BTreeMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

/// An open copy takes disk space. A project that is being read uses its packs again soon.
const KEPT_AFTER_USE: Duration = Duration::from_secs(600);

type Pack = (PathBuf, String);

struct Opened {
    used: Instant,
    /// Empty until its first reader has opened it. A pack is opened under its own lock, so
    /// the readers of other packs and other projects do not wait for it.
    connection: Arc<Mutex<Option<Connection>>>,
}

static OPENED: OnceLock<Mutex<BTreeMap<Pack, Opened>>> = OnceLock::new();
static RECEIPTS: OnceLock<Mutex<BTreeMap<Pack, HashSet<u64>>>> = OnceLock::new();

pub(crate) fn with_database<T>(
    root: &Path,
    feature: &str,
    digest: &str,
    read: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    let pack = (readable_pack_path(root, feature)?, digest.to_owned());
    let connection = {
        let mut opened = OPENED
            .get_or_init(Default::default)
            .lock()
            .map_err(storage)?;
        opened.retain(|_, entry| entry.used.elapsed() < KEPT_AFTER_USE);
        let entry = opened.entry(pack.clone()).or_insert_with(|| Opened {
            used: Instant::now(),
            connection: Default::default(),
        });
        entry.used = Instant::now();
        entry.connection.clone()
    };
    let mut connection = connection.lock().map_err(storage)?;
    if connection.is_none() {
        *connection = Some(open(root, feature, &pack)?);
    }
    read(
        connection
            .as_ref()
            .ok_or_else(|| err("storage", "工作项 数据库缓存未建立"))?,
    )
}

fn open(root: &Path, feature: &str, (path, digest): &Pack) -> Result<Connection> {
    let _span = performance::Span::new("feature_pack.open");
    require(
        digest_reader(&mut File::open(path).map_err(storage)?)? == *digest,
        "工作项包与项目索引的摘要不符",
    )?;
    let manifest = manifest(root, feature)?;
    let (size, sha): (u64, String) =
        serde_json::from_value(manifest["members"]["feature.sqlite3"].clone()).map_err(storage)?;
    let mut zip = archive(root, feature)?;
    let mut entry = zip.by_name("feature.sqlite3").map_err(storage)?;
    require(entry.size() == size, "工作项 数据库大小与清单不相符")?;
    let mut temporary = tempfile::NamedTempFile::new().map_err(storage)?;
    std::io::copy(&mut entry, &mut temporary).map_err(storage)?;
    require(
        digest_reader(&mut File::open(temporary.path()).map_err(storage)?)? == sha,
        "工作项 数据库校验失败",
    )?;
    let read_only =
        Connection::open_with_flags(temporary.path(), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(storage)?;
    schema_migration::upgrade_archived_view(&read_only, temporary.path())?;
    // The SQLite handle retains the unlinked file for as long as the connection is kept.
    drop(temporary);
    Ok(read_only)
}

fn fingerprint(id: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

/// False only when the pack has no receipt of this command. A true answer is checked in the
/// database, because two ids can share a fingerprint.
pub(super) fn may_hold_receipt(root: &Path, feature: &str, digest: &str, id: &str) -> Result<bool> {
    let pack = (pack_path(root, feature)?, digest.to_owned());
    let receipts = RECEIPTS.get_or_init(Default::default);
    if let Some(known) = receipts.lock().map_err(storage)?.get(&pack) {
        return Ok(known.contains(&fingerprint(id)));
    }
    let known = with_database(root, feature, digest, |archive| {
        Ok(strings(archive, "SELECT id FROM operations")?
            .iter()
            .map(|id| fingerprint(id))
            .collect::<HashSet<_>>())
    })?;
    let found = known.contains(&fingerprint(id));
    receipts.lock().map_err(storage)?.insert(pack, known);
    Ok(found)
}

/// The pack at this path was removed or replaced.
pub(super) fn forget(path: &Path) -> Result<()> {
    if let Some(opened) = OPENED.get() {
        opened
            .lock()
            .map_err(storage)?
            .retain(|(file, _), _| file != path);
    }
    if let Some(receipts) = RECEIPTS.get() {
        receipts
            .lock()
            .map_err(storage)?
            .retain(|(file, _), _| file != path);
    }
    Ok(())
}
