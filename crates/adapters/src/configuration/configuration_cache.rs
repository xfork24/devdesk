//! Bounded, process-local read models over the authoritative source tables.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};

const CACHE_BYTES: usize = 128 * 1024 * 1024;
pub(super) fn revision(conn: &Connection) -> Result<u64> {
    conn.query_row("SELECT revision FROM catalog_clock WHERE id=1", [], |row| {
        row.get(0)
    })
    .map_err(crate::sqlite_storage)
}
static RETAINED_BYTES: AtomicUsize = AtomicUsize::new(0);
pub(super) struct Reservation(usize);
impl Reservation {
    #[cfg(test)]
    pub(super) fn granted(size: usize) -> Self {
        RETAINED_BYTES.fetch_add(size, Ordering::Relaxed);
        Self(size)
    }
    /// Hands a part of this reservation to another owner.
    pub(super) fn split(&mut self, size: usize) -> Self {
        let size = size.min(self.0);
        self.0 -= size;
        Self(size)
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        RETAINED_BYTES.fetch_sub(self.0, Ordering::Relaxed);
    }
}
type Snapshot = Arc<ConfigurationCatalogSnapshot>;
static CLOCK: AtomicU64 = AtomicU64::new(1);
static SLOTS: std::sync::LazyLock<Mutex<Vec<std::sync::Weak<Slot>>>> =
    std::sync::LazyLock::new(Default::default);
// A paginated display definition contains no live executions, permissions,
// role labels or session bindings. Key it by the exact visible membership.
struct DisplayPage {
    revision: u64,
    reference: Id,
    members: Vec<(Id, Id)>,
    document: WorkflowDefinition,
    _allocation: Reservation,
}
struct Slot {
    display: Mutex<Option<Arc<DisplayPage>>>,
    id: u64,
    used: AtomicU64,
    latest: AtomicU64,
    entry: Mutex<Option<Snapshot>>,
}
fn tick() -> u64 {
    CLOCK.fetch_add(1, Ordering::Relaxed)
}
impl Default for Slot {
    fn default() -> Self {
        Self {
            display: Default::default(),
            id: tick(),
            used: AtomicU64::new(0),
            latest: AtomicU64::new(0),
            entry: Default::default(),
        }
    }
}
impl Slot {
    // Clock reads are in the caller's committed snapshot. Do not allow an old
    // snapshot to replace the newest view, even after its eviction.
    fn lookup(&self, rev: u64) -> Result<Option<Snapshot>> {
        self.latest.fetch_max(rev, Ordering::Relaxed);
        let mut entry = self.entry.lock().map_err(storage)?;
        if let Some(view) = entry.as_ref() {
            if view.revision == rev {
                self.used.store(tick(), Ordering::Relaxed);
                performance::record("catalog.cache_hit", 0.0);
                performance::catalog_access(self.id, rev, true);
                return Ok(Some(view.clone()));
            }
            if view.revision < rev {
                let stale = entry.take();
                drop(entry);
                drop(stale);
                performance::counter("catalog.stale", 1);
            }
        }
        Ok(None)
    }
}
fn reserve(size: usize) -> Option<Reservation> {
    RETAINED_BYTES
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            n.checked_add(size).filter(|sum| *sum <= CACHE_BYTES)
        })
        .ok()
        .map(|_| Reservation(size))
}
fn reclaim(candidates: &[Arc<Slot>], size: usize) {
    let mut ordered: Vec<_> = candidates
        .iter()
        .map(|slot| (slot.used.load(Ordering::Relaxed), slot))
        .collect();
    ordered.sort_unstable_by_key(|(age, _)| *age);
    for (age, slot) in ordered {
        if RETAINED_BYTES.load(Ordering::Relaxed).saturating_add(size) <= CACHE_BYTES {
            break;
        }
        // Only drop unpinned entries. The reservation belongs to the snapshot,
        // not to this index. A concurrent cache hit also changes the ticket.
        if let Ok(mut page) = slot.display.try_lock()
            && slot.used.load(Ordering::Relaxed) == age
            && page.as_ref().is_some_and(|p| Arc::strong_count(p) == 1)
        {
            let old = page.take();
            drop(page);
            drop(old);
            if RETAINED_BYTES.load(Ordering::Relaxed).saturating_add(size) <= CACHE_BYTES {
                break;
            }
        }
        let Ok(mut guard) = slot.entry.try_lock() else {
            continue;
        };
        if slot.used.load(Ordering::Relaxed) != age
            || !guard.as_ref().is_some_and(|s| Arc::strong_count(s) == 1)
        {
            continue;
        }
        let old = guard.take();
        drop(guard);
        drop(old);
        performance::counter("catalog.evicted", 1);
    }
}

#[derive(Default)]
pub(super) struct CatalogCache {
    slot: Arc<Slot>,
    registered: std::sync::OnceLock<()>,
    attempted: std::sync::atomic::AtomicBool,
    building: Mutex<std::collections::BTreeSet<u64>>,
    ready: std::sync::Condvar,
}
struct Building<'a>(&'a CatalogCache, u64);
impl Drop for Building<'_> {
    fn drop(&mut self) {
        self.0
            .building
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.1);
        self.0.ready.notify_all();
    }
}
impl CatalogCache {
    fn register(&self) {
        self.registered.get_or_init(|| {
            let mut slots = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
            slots.retain(|s| s.strong_count() > 0);
            slots.push(Arc::downgrade(&self.slot));
        });
    }
    pub(super) fn display_page(
        &self,
        conn: &Connection,
        reference: &str,
        steps: &[Value],
        load: impl FnOnce() -> Result<Option<WorkflowDefinition>>,
    ) -> Result<Option<WorkflowDefinition>> {
        let rev = revision(conn)?;
        let members: Vec<_> = steps
            .iter()
            .map(|s| {
                (
                    s["node_id"].as_str().unwrap_or_default().to_owned(),
                    s["step"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let hit = self
            .slot
            .display
            .lock()
            .map_err(storage)?
            .as_ref()
            .filter(|p| p.revision == rev && p.reference == reference && p.members == members)
            .cloned();
        if let Some(page) = hit {
            performance::counter("display.page_hit", 1);
            return Ok(Some(page.document.clone()));
        }
        let Some(document) = load()? else {
            return Ok(None);
        };
        let mut count = performance::ByteCount(0);
        serde_json::to_writer(&mut count, &(&document, &members, reference)).map_err(storage)?;
        let bytes = count.0.saturating_mul(2);
        // Never evict a full catalog to make room for a page.
        if bytes <= 128 * 1024
            && let Some(allocation) = reserve(bytes)
        {
            self.register();
            let page = Arc::new(DisplayPage {
                revision: rev,
                reference: reference.to_owned(),
                members,
                document: document.clone(),
                _allocation: allocation,
            });
            let mut entry = self.slot.display.lock().map_err(storage)?;
            if rev >= self.slot.latest.load(Ordering::Relaxed)
                && entry.as_ref().is_none_or(|p| p.revision <= rev)
            {
                let old = entry.replace(page);
                drop(entry);
                drop(old);
            }
        }
        Ok(Some(document))
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn invalidate(&self) -> Result<()> {
        *self.slot.entry.lock().map_err(storage)? = None;
        *self.slot.display.lock().map_err(storage)? = None;
        Ok(())
    }
    pub fn read<C: std::ops::Deref<Target = Connection>>(
        &self,
        acquire: impl Fn() -> Result<C>,
        project: bool,
    ) -> Result<Snapshot> {
        let _span = performance::Span::new("catalog.read");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let conn = acquire()?;
            let tx = crate::connection_pool::read_transaction(&conn).map_err(storage)?;
            let rev = revision(&tx)?;
            if let Some(snapshot) = self.slot.lookup(rev)? {
                tx.commit().map_err(storage)?;
                return Ok(snapshot);
            }
            let mut builders = self.building.lock().map_err(storage)?;
            if !builders.insert(rev) {
                drop(builders);
                tx.commit().map_err(storage)?;
                drop(conn);
                let _wait = performance::Span::new("catalog.join");
                let guard = self.building.lock().map_err(storage)?;
                let (_guard, timeout) = self
                    .ready
                    .wait_timeout_while(
                        guard,
                        deadline.saturating_duration_since(std::time::Instant::now()),
                        |busy| busy.contains(&rev),
                    )
                    .map_err(storage)?;
                if timeout.timed_out() {
                    return Err(err("storage_busy", "配置目录构建等待超时"));
                }
                continue;
            }
            drop(builders);
            let _building = Building(self, rev);
            let view = self.resolve(&tx, project, rev)?;
            tx.commit().map_err(storage)?;
            return Ok(view);
        }
    }
    pub fn read_in_snapshot(&self, tx: &Connection, project: bool) -> Result<Snapshot> {
        let _span = performance::Span::new("catalog.read");
        let rev = revision(tx)?;
        // A caller with an existing read set must not switch snapshots or wait
        // for a peer while holding a database lease.
        if self.building.lock().map_err(storage)?.contains(&rev) {
            performance::counter("catalog.pinned_peer", 1)
        }
        self.resolve(tx, project, rev)
    }
    fn resolve(&self, transaction: &Connection, project: bool, revision: u64) -> Result<Snapshot> {
        if let Some(snapshot) = self.slot.lookup(revision)? {
            return Ok(snapshot);
        }
        performance::counter(
            if !self.attempted.swap(true, Ordering::Relaxed) {
                "catalog.cold"
            } else {
                "catalog.reload"
            },
            1,
        );
        performance::catalog_miss(self.slot.id, revision, project);
        performance::catalog_access(self.slot.id, revision, false);
        let _build = performance::Span::new("catalog.build");
        let mut state = {
            let _load = performance::Span::new("catalog.load");
            ProjectState {
                governance: source_store::load_catalog_records(transaction)?,
                projects: if project {
                    load_table(transaction, "projects")?
                } else {
                    vec![]
                },
                ..Default::default()
            }
        };
        {
            let _refresh = performance::Span::new("catalog.refresh");
            state.refresh_configuration_views()?;
        }
        {
            let _restore = performance::Span::new("catalog.restore");
            source_store::restore_records(&mut state, &mut Default::default())?;
        }
        let ready = project
            && transaction
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM extension_resources WHERE affects_catalog=1)",
                    [],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(storage)?;
        let admission = {
            let _share = performance::Span::new("catalog.share");
            catalog_records::share(&mut state)?
        };
        let snapshot = {
            let _index = performance::Span::new("catalog.project_and_index");
            ConfigurationCatalogSnapshot::observed(state, revision, ready, performance::Span::new)?
        };
        self.retain(snapshot, admission)
    }
    fn retain(
        &self,
        snapshot: ConfigurationCatalogSnapshot,
        admission: catalog_records::Admission,
    ) -> Result<Snapshot> {
        let retained = admission.bytes();
        performance::peak("catalog.entry_bytes", retained);
        if snapshot.revision < self.slot.latest.load(Ordering::Relaxed) {
            performance::counter("catalog.old_reader", 1);
            return Ok(Arc::new(snapshot));
        }
        let reservation = reserve(retained).or_else(|| {
            performance::counter("catalog.capacity", 1);
            // What would not fit an empty cache must not empty it for the others.
            if retained > CACHE_BYTES {
                return None;
            }
            let candidates = {
                let slots = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
                slots
                    .iter()
                    .filter_map(std::sync::Weak::upgrade)
                    .filter(|s| s.id != self.slot.id)
                    .collect::<Vec<_>>()
            };
            reclaim(&candidates, retained);
            reserve(retained)
        });
        let Some(reservation) = reservation else {
            performance::counter("catalog.refused", 1);
            return Ok(Arc::new(snapshot));
        };
        self.register();
        performance::peak(
            "catalog.retained_bytes",
            RETAINED_BYTES.load(Ordering::Relaxed),
        );
        let snapshot = Arc::new(snapshot.with_allocation(admission.accept(reservation)));
        self.publish(snapshot.clone())?;
        Ok(snapshot)
    }
    fn publish(&self, snapshot: Snapshot) -> Result<()> {
        let mut entry = self.slot.entry.lock().map_err(storage)?;
        if snapshot.revision >= self.slot.latest.load(Ordering::Relaxed)
            && entry
                .as_ref()
                .is_none_or(|old| old.revision < snapshot.revision)
        {
            self.slot.used.store(tick(), Ordering::Relaxed);
            *entry = Some(snapshot);
        }
        Ok(())
    }
}
struct ReadOnlyCatalog {
    connection: connection_pool::ConnectionPool,
    cache: CatalogCache,
}
/// Reuse bounded read-only pools; the committed catalog clock detects outside changes.
pub(super) fn read_only(path: &Path, project: bool) -> Result<Arc<ConfigurationCatalogSnapshot>> {
    let reader = read_only_catalog(path)?;
    reader.cache.read(|| reader.connection.read(), project)
}

pub(super) fn read_only_snapshot<T>(
    path: &Path,
    read: impl FnOnce(&rusqlite::Transaction<'_>, &CatalogCache) -> Result<T>,
) -> Result<T> {
    let reader = read_only_catalog(path)?;
    let conn = reader.connection.read()?;
    // Experience snapshots span live rows and terminal work packs. This
    // read-only catalog pool does not mount project history on checkout.
    feature_projection::mount(&conn)?;
    let transaction = conn.unchecked_transaction().map_err(storage)?;
    let result = read(&transaction, &reader.cache)?;
    transaction.commit().map_err(storage)?;
    Ok(result)
}

fn read_only_catalog(path: &Path) -> Result<Arc<ReadOnlyCatalog>> {
    type Readers = std::collections::BTreeMap<PathBuf, (u64, Arc<ReadOnlyCatalog>)>;
    static READERS: std::sync::OnceLock<Mutex<Readers>> = std::sync::OnceLock::new();
    static CLOCK: AtomicU64 = AtomicU64::new(0);
    reject_symlink(path)?;
    let key = path.canonicalize().map_err(storage)?;
    let ticket = CLOCK.fetch_add(1, Ordering::Relaxed);
    let existing = READERS
        .get_or_init(Default::default)
        .lock()
        .map_err(storage)?
        .get_mut(&key)
        .map(|(last, reader)| {
            *last = ticket;
            reader.clone()
        });
    let reader = if let Some(existing) = existing {
        existing
    } else {
        // Opening and reclaiming connection budgets must not hold the map lock.
        let candidate = Arc::new(ReadOnlyCatalog {
            connection: connection_pool::ConnectionPool::read_only(&key)?,
            cache: Default::default(),
        });
        let mut readers = READERS
            .get_or_init(Default::default)
            .lock()
            .map_err(storage)?;
        if readers.len() >= 8
            && !readers.contains_key(&key)
            && let Some(oldest) = readers
                .iter()
                .min_by_key(|(_, v)| v.0)
                .map(|(key, _)| key.clone())
        {
            readers.remove(&oldest);
        }
        readers.entry(key).or_insert((ticket, candidate)).1.clone()
    };

    Ok(reader)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert_source(conn: &Connection) {
        conn.execute("INSERT INTO source_definitions(identity,revision,type,name,scope,refs,data) VALUES('sample-spec',1,'spec','Sample','\"global\"','{}',?1)",
            [json!({"schema_version":3,"body":"Sample contract","checks":[]}).to_string()]).unwrap();
    }

    #[test]
    fn pinned_snapshot_survives_reclaim_and_old_publish_is_refused() {
        let cache = CatalogCache::default();
        let snapshot =
            Arc::new(ConfigurationCatalogSnapshot::new(Default::default(), 9, false).unwrap());
        cache.publish(snapshot.clone()).unwrap();
        reclaim(std::slice::from_ref(&cache.slot), CACHE_BYTES + 1);
        assert!(Arc::ptr_eq(
            &cache.slot.lookup(9).unwrap().unwrap(),
            &snapshot
        ));
        drop(snapshot);
        reclaim(std::slice::from_ref(&cache.slot), CACHE_BYTES + 1);
        assert!(cache.slot.lookup(9).unwrap().is_none());
        cache
            .publish(Arc::new(
                ConfigurationCatalogSnapshot::new(Default::default(), 8, false).unwrap(),
            ))
            .unwrap();
        assert!(cache.slot.lookup(8).unwrap().is_none());
    }

    #[test]
    fn display_cache_requires_the_store_clock_reference_and_visible_members() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../../../sql/global/schema.sql"))
            .unwrap();
        let cache = CatalogCache::default();
        let steps = [json!({"node_id":"n","step":"s"})];
        let load = || {
            Ok(Some(
                serde_json::from_value(json!({"schema_version":6,"steps":[]})).unwrap(),
            ))
        };
        cache
            .display_page(&db, "w:1", &steps, load)
            .unwrap()
            .unwrap();
        assert!(
            cache
                .display_page(&db, "w:1", &steps, || panic!("same page"))
                .unwrap()
                .is_some()
        );
        assert!(
            cache
                .display_page(&db, "w:2", &steps, || Ok(None))
                .unwrap()
                .is_none()
        );
        assert!(
            cache
                .display_page(&db, "w:1", &[], || Ok(None))
                .unwrap()
                .is_none()
        );
        assert!(
            CatalogCache::default()
                .display_page(&db, "w:1", &steps, || Ok(None))
                .unwrap()
                .is_none()
        );
        insert_source(&db);
        assert!(
            cache
                .display_page(&db, "w:1", &steps, || Ok(None))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn refused_and_interrupted_builds_leave_the_cache_retryable() {
        let cache = CatalogCache::default();
        let snapshot = ConfigurationCatalogSnapshot::new(Default::default(), 2, false).unwrap();
        let view = cache
            .retain(snapshot, catalog_records::Admission::of(CACHE_BYTES + 1))
            .unwrap();
        assert_eq!(view.revision, 2);
        assert!(cache.slot.lookup(2).unwrap().is_none());
        cache.building.lock().unwrap().insert(2);
        let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = Building(&cache, 2);
            panic!("interrupted build");
        }));
        assert!(interrupted.is_err());
        assert!(cache.building.lock().unwrap().is_empty());
        let valid = ConfigurationCatalogSnapshot::new(Default::default(), 2, false).unwrap();
        let accepted = cache
            .retain(valid, catalog_records::Admission::of(1024))
            .unwrap();
        assert!(Arc::ptr_eq(
            &accepted,
            &cache.slot.lookup(2).unwrap().unwrap()
        ));
    }

    #[test]
    fn simultaneous_cold_readers_share_one_snapshot_and_release_after_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("global.sqlite3");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL").unwrap();
        conn.execute_batch(include_str!("../../../../sql/global/schema.sql"))
            .unwrap();
        let cache = CatalogCache::default();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let read = || {
                let db = Connection::open(&path).unwrap();
                barrier.wait();
                cache.read(|| Ok(&db), false).unwrap()
            };
            let other = scope.spawn(read);
            assert!(Arc::ptr_eq(&read(), &other.join().unwrap()));
        });
        cache.invalidate().unwrap();
        conn.execute_batch("ALTER TABLE source_definitions RENAME TO hidden")
            .unwrap();
        assert!(cache.read(|| Ok(&conn), false).is_err());
        assert!(cache.building.lock().unwrap().is_empty());
        conn.execute_batch("ALTER TABLE hidden RENAME TO source_definitions")
            .unwrap();
        cache.read(|| Ok(&conn), false).unwrap();
    }

    #[test]
    fn new_connections_and_late_publishers_cannot_hide_a_committed_catalog() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("global.sqlite3");
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
        writer
            .execute_batch(include_str!("../../../../sql/global/schema.sql"))
            .unwrap();
        let cache = CatalogCache::default();
        let old_reader = Connection::open(&path).unwrap();
        let old_read = old_reader.unchecked_transaction().unwrap();
        let old = cache.read_in_snapshot(&old_read, false).unwrap();
        insert_source(&writer);
        let new_reader = Connection::open(&path).unwrap();
        let new = cache.read(|| Ok(&new_reader), false).unwrap();
        assert!(new.revision > old.revision);
        assert!(old.record("sample-spec:1").is_none());
        assert!(new.record("sample-spec:1").is_some());
        let still_old = cache.read_in_snapshot(&old_read, false).unwrap();
        assert_eq!(still_old.revision, old.revision);
        assert!(still_old.record("sample-spec:1").is_none());
        old_read.commit().unwrap();
        assert!(Arc::ptr_eq(
            &cache.read(|| Ok(&old_reader), false).unwrap(),
            &new
        ));
        // An invalidation can race with an old build before any newer cache entry exists.
        cache.invalidate().unwrap();
        cache.publish(old).unwrap();
        let rebuilt = cache.read(|| Ok(&new_reader), false).unwrap();
        assert_eq!(rebuilt.revision, new.revision);
        assert!(rebuilt.record("sample-spec:1").is_some());
    }

    #[test]
    fn catalog_clock_changes_atomically_and_ignores_runtime_events() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("global.sqlite3");
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
        writer
            .execute_batch(include_str!("../../../../sql/global/schema.sql"))
            .unwrap();
        let reader = Connection::open(&path).unwrap();
        let clock = |conn: &Connection| {
            conn.query_row("SELECT revision FROM catalog_clock", [], |r| {
                r.get::<_, u64>(0)
            })
            .unwrap()
        };
        let initial = clock(&reader);
        writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
        insert_source(&writer);
        assert!(clock(&writer) > initial);
        assert_eq!(clock(&reader), initial);
        writer.execute_batch("ROLLBACK;").unwrap();
        assert_eq!(clock(&reader), initial);
        writer
            .execute(
                "INSERT INTO events(target,kind,detail,time) VALUES('runtime','progress','',1)",
                [],
            )
            .unwrap();
        assert_eq!(clock(&reader), initial);
        insert_source(&writer);
        assert!(clock(&reader) > initial);
    }

    #[test]
    fn every_catalog_governance_kind_advances_the_persisted_clock() {
        for schema in [
            include_str!("../../../../sql/global/schema.sql"),
            include_str!("../../../../sql/project/schema.sql"),
        ] {
            let conn = Connection::open_in_memory().unwrap();
            conn.execute_batch(schema).unwrap();
            for kind in CATALOG_RECORD_KINDS {
                let before: u64 = conn
                    .query_row("SELECT revision FROM catalog_clock", [], |r| r.get(0))
                    .unwrap();
                conn.execute("INSERT INTO governance_records(id,type,definition_id,scope,name,version,supersedes,content_hash,refs,data,immutable,revision,created_at) VALUES(?1,?1,?1,'\"global\"',?1,1,NULL,'fixture','{}','{}',0,1,1)",[kind]).unwrap();
                let after: u64 = conn
                    .query_row("SELECT revision FROM catalog_clock", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(after, before + 1, "missing clock trigger: {kind}");
            }
        }
    }

    #[test]
    fn cache_admission_and_eviction_do_not_change_the_committed_catalog_version() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../../../../sql/global/schema.sql"))
            .unwrap();
        let cache = CatalogCache::default();
        let first = cache.read(|| Ok(&conn), false).unwrap();
        *cache.slot.entry.lock().unwrap() = None;
        let rebuilt = cache.read(|| Ok(&conn), false).unwrap();
        assert_eq!(first.revision, rebuilt.revision);
        assert!(!Arc::ptr_eq(&first, &rebuilt));
        cache.invalidate().unwrap();
        assert_eq!(
            cache.read(|| Ok(&conn), false).unwrap().revision,
            first.revision
        );
    }
}
