//! Offline feature-pack archiving is disabled; all active work stays directly
//! in SQLite without background ZIP packing or legacy directory migration.
use super::*;

pub(super) const LAYOUT: &str = "single-host-resource-v2-feature-packs";
pub(super) type Receipt = (String, String, String, u64);

pub(super) fn initialize(_conn: &Connection) -> Result<()> {
    Ok(())
}

pub(super) fn has_archive_directory(_root: &Path) -> bool {
    false
}

pub(super) fn object(
    _conn: &Connection,
    _root: &Path,
    _sha: &str,
    _ceiling: usize,
) -> Result<Option<Vec<u8>>> {
    Ok(None)
}

pub(super) fn payload_location(
    _conn: &Connection,
    _root: &Path,
    _name: &str,
) -> Result<Option<(File, u64, u64)>> {
    Ok(None)
}

pub(crate) fn archive_ready(
    _conn: &mut Connection,
    _store: &SqliteStore,
    _runtime_idle: bool,
) -> Result<(usize, bool)> {
    Ok((0, false))
}

pub(crate) fn ready(_conn: &Connection, _roots: &[String]) -> Result<bool> {
    Ok(false)
}

pub(crate) fn recover_replacements(_conn: &Connection, _root: &Path) -> Result<()> {
    Ok(())
}

pub(crate) fn with_database<T>(
    _root: &Path,
    _feature: &str,
    _digest: &str,
    _read: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    Err(err("not_found", "未启用历史工作包归档"))
}

pub(crate) fn include_purge_members(
    _conn: &Connection,
    _root: &Path,
    _feature: &str,
    _plan: &mut Value,
) -> Result<()> {
    Ok(())
}

pub(crate) fn detach(_conn: &Connection, _root: &Path, _feature: &str) -> Result<bool> {
    Ok(false)
}

pub(crate) fn remove_pack(_root: &Path, _feature: &str) -> Result<()> {
    Ok(())
}

pub(crate) fn archived_receipt(_conn: &Connection, _id: &str) -> Result<Option<Receipt>> {
    Ok(None)
}

pub(crate) fn archived_artifact_owner(
    _conn: &Connection,
    _root: &Path,
    _id: Option<&str>,
    _path: &str,
    _sha: &str,
) -> Result<Option<String>> {
    Ok(None)
}

pub(crate) fn archived_event_detail(_conn: &Connection, _cursor: u64) -> Result<Option<String>> {
    Ok(None)
}
