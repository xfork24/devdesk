//! Archived feature-pack SQLite caches are disabled because all active work
//! stays directly in the primary project database.
use super::*;
use devdesk_core::ports::ArchivedWorkCache;
use std::time::SystemTime;

pub struct FeatureReadScope;

pub fn feature_read_scope(_root: &Path, _method: &str, _args: &Value) -> FeatureReadScope {
    FeatureReadScope
}

pub(super) fn in_scope(_root: &Path) -> bool {
    false
}

pub(super) fn cache_root(_path: &Path) -> Option<&Path> {
    None
}

pub(super) fn connection_feature(_conn: &Connection) -> Option<&str> {
    None
}

pub(super) fn requested_artifact_feature(_root: &Path, _id: Option<&str>) -> Option<String> {
    None
}

#[derive(PartialEq, Eq)]
pub(super) struct ReaderIdentity {
    pub(super) file: PathBuf,
}

impl ReaderIdentity {
    pub(super) fn still_exists(&self) -> bool {
        false
    }
}

pub(super) fn prune(_root: &Path, _now: SystemTime) -> Result<()> {
    Ok(())
}

pub(super) fn read(
    _source: &Connection,
    _root: &Path,
    _build_guard: &Mutex<()>,
    _reuse: impl Fn(&ReaderIdentity) -> Result<Option<ManagedConnection>>,
) -> Result<Option<(ManagedConnection, ReaderIdentity)>> {
    Ok(None)
}

pub(super) fn archived_work_cache(
    _source: &Connection,
    _root: &Path,
    _build_guard: &Mutex<()>,
    _work_id: &str,
    _prepare: bool,
) -> Result<ArchivedWorkCache> {
    Ok(ArchivedWorkCache::NotRequired)
}

pub(super) fn merge(
    _destination: &Connection,
    _archive: &Connection,
    _restoring: bool,
) -> Result<()> {
    Ok(())
}

pub(super) fn cached_body(
    _root: &Path,
    _feature: &str,
    _sha: &str,
    _ceiling: usize,
    load: impl FnOnce() -> Result<Option<Vec<u8>>>,
) -> Result<Option<Vec<u8>>> {
    load()
}
