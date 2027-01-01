//! Bounded connection ownership. Pool mutexes never cover SQL or application work.
use crate::resource_commits::owners::{Owners, ReadScope};
use crate::{feature_cache::ReaderIdentity, host_tuning::active, performance, storage};
use devdesk_domain::{Result, err};
use rusqlite::{Connection, OpenFlags};
use std::{
    cell::Cell,
    collections::VecDeque,
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError,
        Weak,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

#[path = "connection_pool/facts.rs"]
mod facts;
#[path = "connection_pool/retry.rs"]
mod retry;
pub(crate) use retry::snapshot;
pub use retry::with_workspace_read_budget;
const DEFAULT_READERS: usize = 4;
const FEATURE_READERS: usize = 4;
const FEATURE_CACHE_SWEEP_INTERVAL: Duration = Duration::from_secs(60 * 60);
fn busy_limit() -> Duration {
    Duration::from_millis(active().busy_ms as u64)
}
#[path = "connection_pool/budget.rs"]
mod budget;
use budget::{Kind, OPEN, Permit};
static POOLS: OnceLock<Mutex<Vec<Weak<PoolInner>>>> = OnceLock::new();
thread_local! {
    static BUSY_UNTIL: Cell<Option<Instant>> = const { Cell::new(None) };
    static BUSY_LIMIT_OVERRIDE: Cell<Option<Duration>> = const { Cell::new(None) };
}

/// Run `f` with a longer wait for the physical write lock on this thread.
/// For rare human-initiated writes, which should queue behind the scheduler's
/// short commits instead of giving up after the default few milliseconds.
pub fn with_busy_limit<T>(limit: Duration, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Duration>);
    impl Drop for Restore {
        fn drop(&mut self) {
            BUSY_LIMIT_OVERRIDE.with(|cell| cell.set(self.0));
        }
    }
    let _restore = Restore(BUSY_LIMIT_OVERRIDE.with(|cell| cell.replace(Some(limit))));
    f()
}
// SQLite's default millisecond backoff can repeatedly miss the short gaps
// between a burst of independent WAL commits. Poll the physical lock at a
// finer, bounded cadence; no business operation or connection is serialized.
fn bounded_busy(attempt: i32) -> bool {
    let _span = performance::Span::new("sqlite.busy_wait");
    BUSY_UNTIL.with(|deadline| {
        if attempt == 0 {
            let limit = BUSY_LIMIT_OVERRIDE
                .with(Cell::get)
                .unwrap_or_else(busy_limit);
            deadline.set(Some(retry::limit(Instant::now() + limit)));
        }
        let Some(until) = deadline.get() else {
            return false;
        };
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_micros(100 + (attempt as u64 % 7) * 25));
        Instant::now() < until
    })
}

pub(crate) struct ManagedConnection {
    connection: Connection,
    idle: budget::Idle,
    life: performance::connections::Lifetime,
    _permit: Permit,
    changes: Option<Arc<facts::Changes>>,
}
impl ManagedConnection {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )
    }

    pub fn existing(path: &Path) -> Result<Self> {
        Self::open_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
    }
    pub fn read_only(path: &Path) -> Result<Self> {
        Self::open_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
    }

    fn open_flags(path: &Path, flags: OpenFlags) -> Result<Self> {
        Self::open_until(path, flags, Instant::now() + Duration::from_secs(2))
    }

    fn open_until(path: &Path, flags: OpenFlags, deadline: Instant) -> Result<Self> {
        let _span = performance::Span::new("sqlite.connection_budget_wait");
        let permit = Permit::acquire(
            retry::limit(deadline),
            !flags.contains(OpenFlags::SQLITE_OPEN_READ_ONLY),
        )?;
        Self::open_reserved(path, flags, permit)
    }
    fn open_reserved(path: &Path, flags: OpenFlags, permit: Permit) -> Result<Self> {
        let read_only = flags.contains(OpenFlags::SQLITE_OPEN_READ_ONLY);
        let identity = performance::connections::Identity::opening(path, read_only);
        let opening = performance::Span::new("sqlite.open");
        let connection = Connection::open_with_flags(path, flags).map_err(crate::sqlite_storage)?;
        drop(opening);
        let life = performance::connections::Lifetime::opened(identity);
        performance::counter("sqlite.opened", 1);
        let _configure = performance::Span::new("sqlite.configure");
        connection.set_prepared_statement_cache_capacity(active().statement_cache);
        // Plan without looking at bound values. Otherwise a statement that compares a
        // parameter with a column some partial index tests is compiled again for every
        // binding. A query that needs such an index names the value in its text.
        connection
            .set_db_config(
                rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG,
                true,
            )
            .map_err(crate::sqlite_storage)?;
        {
            let _first = performance::Span::new("sqlite.first_sql");
            connection
                .execute_batch("PRAGMA foreign_keys=ON;")
                .map_err(crate::sqlite_storage)?;
        }
        connection
            .busy_timeout(busy_limit())
            .map_err(crate::sqlite_storage)?;
        Ok(Self {
            connection,
            idle: budget::Idle::new(life.recent_reopen, read_only),
            life,
            _permit: permit,
            changes: None,
        })
    }
}
impl Drop for ManagedConnection {
    fn drop(&mut self) {
        self.life.closing();
    }
}
impl Deref for ManagedConnection {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.life.selected(&self.connection);
        &self.connection
    }
}
impl DerefMut for ManagedConnection {
    fn deref_mut(&mut self) -> &mut Connection {
        self.life.selected(&self.connection);
        &mut self.connection
    }
}
#[derive(Default)]
struct Available {
    idle: Vec<ManagedConnection>,
    created: usize,
    waiters: VecDeque<Arc<Condvar>>,
}
struct Lane {
    available: Mutex<Available>,
    limit: AtomicUsize,
}
impl Lane {
    fn new(limit: usize) -> Self {
        Self {
            available: Default::default(),
            limit: AtomicUsize::new(limit),
        }
    }
    fn ready(&self, a: &Available) -> bool {
        !a.idle.is_empty() || a.created < self.limit.load(Ordering::Relaxed)
    }

    // A notification alone does not reserve a slot: a fast caller can otherwise
    // drop and reacquire its lease indefinitely while an older reader wakes up.
    fn notify(&self, a: &Available) {
        if self.ready(a)
            && let Some(next) = a.waiters.front()
        {
            next.notify_one();
        }
    }

    fn reserve(&self, deadline: Instant) -> Result<Option<ManagedConnection>> {
        let mut a = self.available.lock().map_err(storage)?;
        let timeout = || err("storage_busy", "等待数据库连接超时");
        if Instant::now() >= deadline {
            return Err(timeout());
        }
        if !a.waiters.is_empty() || !self.ready(&a) {
            let waiter = Arc::new(Condvar::new());
            a.waiters.push_back(waiter.clone());
            performance::peak("sqlite.lane_depth", a.waiters.len());
            loop {
                let now = Instant::now();
                if now >= deadline {
                    a.waiters.retain(|w| !Arc::ptr_eq(w, &waiter));
                    self.notify(&a);
                    return Err(timeout());
                }
                if self.ready(&a) && a.waiters.front().is_some_and(|w| Arc::ptr_eq(w, &waiter)) {
                    a.waiters.pop_front();
                    break;
                }
                a = waiter.wait_timeout(a, deadline - now).map_err(storage)?.0;
            }
        }
        let mut existing = a.idle.pop();
        if let Some(c) = &mut existing {
            c.idle.checkout();
        }
        a.created += usize::from(existing.is_none());
        self.notify(&a);
        Ok(existing)
    }

    fn reclaim_slot(&self) -> bool {
        let mut a = self.available.lock().unwrap_or_else(|e| e.into_inner());
        if !a.idle.is_empty() || !self.ready(&a) {
            return false;
        }
        a.created += 1;
        true
    }

    fn release_slot(&self) {
        let mut a = self.available.lock().unwrap();
        a.created -= 1;
        self.notify(&a);
    }
}
struct PoolInner {
    facts: Arc<facts::Facts>,
    owners: Option<Owners>,
    path: PathBuf,
    observation_id: String,
    project_reads: bool,
    archive_publication: RwLock<()>,
    payload_publication: RwLock<()>,
    archive_cache_build: Mutex<()>,
    feature_cache_sweep: Mutex<Option<Instant>>,
    feature_readers: Mutex<Vec<(ReaderIdentity, ManagedConnection)>>,
    step_facts: crate::step_facts::StepFactsMemo,
    segments: crate::scheduling_read::SegmentMemo,
    readers: Lane,
    submitters: Lane,
}

#[derive(Clone)]
pub(crate) struct ConnectionPool(Arc<PoolInner>);
impl ConnectionPool {
    pub(crate) fn unshared(&self) -> bool {
        Arc::strong_count(&self.0) == 1
    }
    pub fn path(&self) -> &Path {
        &self.0.path
    }
    pub fn identity(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
    pub fn observation_id(&self) -> &str {
        &self.0.observation_id
    }
    pub fn step_facts(&self) -> &crate::step_facts::StepFactsMemo {
        &self.0.step_facts
    }
    pub fn segments(&self) -> &crate::scheduling_read::SegmentMemo {
        &self.0.segments
    }
    /// Initialization and schema validation finish before the pool is published.
    pub fn new(path: &Path, initial: ManagedConnection) -> Result<Self> {
        Self::with_initial(path, initial, DEFAULT_READERS, false, false)
    }

    pub fn new_engineering(path: &Path, initial: ManagedConnection) -> Result<Self> {
        Self::with_initial(path, initial, active().project_readers, false, true)
    }

    pub fn read_only(path: &Path) -> Result<Self> {
        Self::with_initial(
            path,
            ManagedConnection::read_only(path)?,
            DEFAULT_READERS,
            true,
            false,
        )
    }

    fn with_initial(
        path: &Path,
        mut initial: ManagedConnection,
        readers: usize,
        read_only: bool,
        project_reads: bool,
    ) -> Result<Self> {
        // Schema initialization may use a longer busy timeout; runtime leases do not.
        initial.busy_handler(Some(bounded_busy)).map_err(storage)?;
        let inner = Arc::new(PoolInner {
            facts: Default::default(),
            owners: if project_reads {
                Owners::open(path, &initial)?
            } else {
                None
            },
            path: path.to_owned(),
            observation_id: {
                use sha2::{Digest, Sha256};
                format!("{:x}", Sha256::digest(path.to_string_lossy().as_bytes()))
            },
            project_reads,
            archive_publication: RwLock::new(()),
            payload_publication: RwLock::new(()),
            archive_cache_build: Mutex::new(()),
            feature_cache_sweep: Mutex::new(None),
            feature_readers: Default::default(),
            step_facts: Default::default(),
            segments: Default::default(),
            readers: Lane::new(readers),
            submitters: Lane::new(if read_only {
                0
            } else if project_reads {
                active().project_submitters
            } else {
                2
            }),
        });
        if project_reads {
            facts::Changes::install(&mut initial, &inner.facts)?;
        }
        if performance::trace_active() {
            let settings = [
                "user_version",
                "page_size",
                "cache_size",
                "journal_mode",
                "foreign_keys",
                "synchronous",
                "wal_autocheckpoint",
                "busy_timeout",
            ];
            let settings = settings
                .into_iter()
                .filter_map(|key| {
                    initial
                        .pragma_query_value(None, key, |row| {
                            Ok(match row.get_ref(0)? {
                                rusqlite::types::ValueRef::Integer(value) => {
                                    serde_json::json!(value)
                                }
                                rusqlite::types::ValueRef::Text(value) => {
                                    serde_json::json!(String::from_utf8_lossy(value))
                                }
                                _ => serde_json::Value::Null,
                            })
                        })
                        .ok()
                        .map(|value| (key.to_owned(), value))
                })
                .collect::<serde_json::Map<_, _>>();
            let compile_options: Option<Vec<String>> = initial
                .prepare("PRAGMA compile_options")
                .and_then(|mut statement| statement.query_map([], |row| row.get(0))?.collect())
                .ok();
            eprintln!(
                "{}",
                serde_json::json!({
                    "type":"sqlite_configuration", "database_path_sha256":inner.observation_id,
                    "sqlite_version":rusqlite::version(), "settings":settings, "compile_options":compile_options,
                    "busy_handler_limit_ms":busy_limit().as_millis(), "host_connection_limit":active().host_connections,
                    "statement_cache":active().statement_cache,"reader_limit":inner.readers.limit.load(Ordering::Relaxed), "submitter_limit":inner.submitters.limit.load(Ordering::Relaxed)
                })
            );
        }
        {
            let lane = if read_only {
                &inner.readers
            } else {
                &inner.submitters
            };
            let mut available = lane.available.lock().map_err(storage)?;
            available.created = 1;
            initial.idle.park(
                &inner,
                if read_only { Kind::Read } else { Kind::Submit },
                true,
            );
            available.idle.push(initial);
        }
        let mut pools = POOLS
            .get_or_init(Default::default)
            .lock()
            .map_err(storage)?;
        // This registry is used only to apply startup tuning. Idle reclamation
        // uses the generation index, never this list.
        if pools.len().is_multiple_of(256) {
            pools.retain(|pool| pool.strong_count() > 0);
        }
        pools.push(Arc::downgrade(&inner));
        drop(pools);
        let pool = Self(inner);
        if let Some(owners) = pool.owners() {
            owners.recover(&pool)?;
        }
        Ok(pool)
    }

    // Existing callers borrow a private submit connection while their use cases
    // migrate to explicit resource commits. This does not lock other connections.
    pub fn owners(&self) -> Option<&Owners> {
        self.0.owners.as_ref()
    }
    pub fn checkpoint(&self) -> Result<()> {
        if let Some(owners) = self.owners() {
            owners.flush(self)?;
            crate::resource_commits::owners::projection::compact(self)?
        }
        Ok(())
    }
    pub fn raw_writer(&self) -> Result<PooledConnection<'_>> {
        self.checkout(false)
    }
    pub fn lock(&self) -> Result<PooledConnection<'_>> {
        self.lock_until(Instant::now() + Duration::from_secs(2))
    }
    pub fn lock_until(&self, deadline: Instant) -> Result<PooledConnection<'_>> {
        let guard = self
            .owners()
            .map(|o| o.exclusive(self, deadline))
            .transpose()?;
        let mut lease = self.checkout_until(false, deadline)?;
        lease.owner_guard = guard;
        Ok(lease)
    }
    pub fn read(&self) -> Result<PooledConnection<'_>> {
        self.scoped_read(ReadScope::All)
    }
    pub fn instance_read(&self, id: &str) -> Result<PooledConnection<'_>> {
        self.scoped_read(ReadScope::Instance(id))
    }
    pub fn history_read(&self) -> Result<PooledConnection<'_>> {
        self.scoped_read(ReadScope::History)
    }
    pub fn tail_read(&self, cursor: u64, limit: usize) -> Result<PooledConnection<'_>> {
        self.scoped_read(ReadScope::Tail(cursor, limit.clamp(1, 100)))
    }
    pub fn scoped_read(&self, scope: ReadScope<'_>) -> Result<PooledConnection<'_>> {
        let conn = self.raw_read()?;
        if let Some(owners) = self.owners()
            && conn.feature_reader.is_none()
        {
            owners.snapshot(&conn, scope)?;
        }
        Ok(conn)
    }
    pub fn raw_read(&self) -> Result<PooledConnection<'_>> {
        // Waiting for the archive cleanup must not occupy a connection: the reads behind this
        // one would run out of connections and be refused as busy.
        let publication = self
            .0
            .project_reads
            .then(|| self.archive_reader())
            .transpose()?;
        let mut conn = self.checkout(true)?;
        if let Some(publication) = publication {
            if let Some(root) = self.0.path.parent()
                && crate::feature_cache::in_scope(root)
            {
                match crate::feature_cache::read(&conn, root, &self.0.archive_cache_build, |key| {
                    let mut readers = self.0.feature_readers.lock().map_err(storage)?;
                    let mut stale = Vec::new();
                    let mut index = readers.len();
                    while index > 0 {
                        index -= 1;
                        if readers[index].0.file == key.file && &readers[index].0 != key {
                            stale.push(readers.swap_remove(index));
                        }
                    }
                    let found = readers
                        .iter()
                        .position(|(existing, _)| existing == key)
                        .map(|i| readers.swap_remove(i).1);
                    drop(readers);
                    drop(stale);
                    Ok(found)
                }) {
                    Ok(Some((mut connection, key))) => {
                        connection.idle.checkout();
                        drop(conn);
                        return Ok(PooledConnection {
                            pool: self.0.clone(),
                            read_only: true,
                            connection: Some(connection),
                            owner_guard: None,
                            archive_snapshot: Some(publication),
                            feature_reader: Some(key),
                        });
                    }
                    Err(_) => performance::record("feature_cache.fallback", 0.0),
                    Ok(None) => {}
                }
            }
            conn.archive_snapshot = Some(publication);
            let _mount = performance::Span::new("sqlite.mount");
            crate::feature_projection::mount(&conn)?;
        }
        Ok(conn)
    }

    pub fn maintain_feature_cache(&self) -> Result<()> {
        let Some(root) = self.0.path.parent().filter(|_| self.0.project_reads) else {
            return Ok(());
        };
        let mut last = self.0.feature_cache_sweep.lock().map_err(storage)?;
        if last.is_some_and(|then| then.elapsed() < FEATURE_CACHE_SWEEP_INTERVAL) {
            return Ok(());
        }
        let Some(_publication) = self.archive_publication()? else {
            return Ok(());
        };
        crate::feature_cache::prune(root, SystemTime::now())?;
        let keys = self
            .0
            .feature_readers
            .lock()
            .map_err(storage)?
            .iter()
            .map(|(k, _)| k.clone())
            .collect::<Vec<_>>();
        for key in keys.into_iter().filter(|key| !key.still_exists()) {
            let mut readers = self.0.feature_readers.lock().map_err(storage)?;
            let retired = readers
                .iter()
                .position(|(k, _)| k == &key)
                .map(|i| readers.swap_remove(i));
            drop(readers);
            drop(retired);
        }
        *last = Some(Instant::now());
        Ok(())
    }

    pub fn archived_work_cache(
        &self,
        work_id: &str,
        prepare: bool,
    ) -> Result<devdesk_core::ports::ArchivedWorkCache> {
        let Some(root) = self.0.path.parent().filter(|_| self.0.project_reads) else {
            return Ok(devdesk_core::ports::ArchivedWorkCache::NotRequired);
        };
        let state = {
            self.checkpoint()?;
            let _publication = self.archive_reader()?;
            let source = self.checkout(true)?;
            crate::feature_cache::archived_work_cache(
                &source,
                root,
                &self.0.archive_cache_build,
                work_id,
                prepare,
            )?
        };
        if prepare && self.maintain_feature_cache().is_err() {
            performance::record("feature_cache.sweep_error", 0.0);
        }
        Ok(state)
    }

    pub fn archive_publication(&self) -> Result<Option<RwLockWriteGuard<'_, ()>>> {
        match self.0.archive_publication.try_write() {
            Ok(guard) => Ok(Some(guard)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(error) => Err(storage(error)),
        }
    }

    pub fn archive_removal(&self) -> Result<RwLockWriteGuard<'_, ()>> {
        self.0.archive_publication.write().map_err(storage)
    }

    pub fn archive_reader(&self) -> Result<RwLockReadGuard<'_, ()>> {
        self.0.archive_publication.read().map_err(storage)
    }

    pub fn payload_writer(&self) -> Result<RwLockReadGuard<'_, ()>> {
        self.0.payload_publication.read().map_err(storage)
    }

    pub fn payload_cleanup(&self) -> Result<Option<RwLockWriteGuard<'_, ()>>> {
        match self.0.payload_publication.try_write() {
            Ok(guard) => Ok(Some(guard)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(error) => Err(storage(error)),
        }
    }

    pub fn project_root(&self) -> Option<&Path> {
        self.0.project_reads.then(|| self.0.path.parent()).flatten()
    }

    // Reset preparation can hold a read snapshot while archiving payloads.
    // Keep that lease outside the short-lived foreground reader lane.
    pub fn maintenance_read(&self) -> Result<ManagedConnection> {
        self.checkpoint()?;
        let conn = ManagedConnection::read_only(&self.0.path)?;
        if self.0.project_reads {
            let _mount = performance::Span::new("sqlite.mount");
            crate::feature_projection::mount(&conn)?;
        }
        Ok(conn)
    }

    fn checkout(&self, read_only: bool) -> Result<PooledConnection<'_>> {
        self.checkout_until(read_only, Instant::now() + Duration::from_secs(2))
    }
    fn checkout_until(&self, read_only: bool, deadline: Instant) -> Result<PooledConnection<'_>> {
        let deadline = retry::limit(deadline);
        let _span = performance::Span::new("sqlite.pool_wait");
        let _lane_wait = performance::Span::new(if read_only {
            "sqlite.read_pool_wait"
        } else {
            "sqlite.submit_pool_wait"
        });
        let lane = if read_only {
            &self.0.readers
        } else {
            &self.0.submitters
        };
        let connection = loop {
            let reserved = {
                let _span = performance::Span::new("sqlite.queue");
                lane.reserve(deadline)?
            };
            if let Some(conn) = reserved {
                performance::counter("sqlite.reused", 1);
                conn.life.event("reuse", None, None);
                break conn;
            }
            // A cold opener must not hold local capacity while it sleeps on
            // the Host budget. Recheck after receiving the physical permit.
            let permit = if let Some(permit) = Permit::immediate() {
                permit
            } else {
                lane.release_slot();
                let _budget = performance::Span::new("sqlite.connection_budget_wait");
                let permit = Permit::acquire(
                    deadline,
                    !read_only || self.0.path.ends_with("global.sqlite3"),
                )?;
                if !lane.reclaim_slot() {
                    drop(permit);
                    continue;
                }
                permit
            };
            let flags = if read_only {
                OpenFlags::SQLITE_OPEN_READ_ONLY
            } else {
                OpenFlags::SQLITE_OPEN_READ_WRITE
            };
            break ManagedConnection::open_reserved(&self.0.path, flags, permit)
                .and_then(|mut conn| {
                    if self.0.project_reads && !read_only {
                        facts::Changes::install(&mut conn, &self.0.facts)?;
                    }
                    conn.busy_handler(Some(bounded_busy)).map_err(storage)?;
                    Ok(conn)
                })
                .inspect_err(|_| lane.release_slot())?;
        };
        Ok(PooledConnection {
            pool: self.0.clone(),
            read_only,
            connection: Some(connection),
            owner_guard: None,
            archive_snapshot: None,
            feature_reader: None,
        })
    }
}

fn open_pools() -> Vec<Arc<PoolInner>> {
    POOLS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .iter()
        .filter_map(Weak::upgrade)
        .collect()
}

// Some databases are opened during recovery, before the Host can publish a successful
// startup. No user request has been admitted yet. Preserve warm handles within budget.
pub(crate) fn apply_startup_limits() {
    for pool in open_pools() {
        if pool.project_reads {
            pool.readers
                .limit
                .store(active().project_readers, Ordering::Relaxed);
            pool.submitters
                .limit
                .store(active().project_submitters, Ordering::Relaxed);
        }
        for lane in [&pool.readers, &pool.submitters] {
            let spare = {
                let mut a = lane.available.lock().unwrap();
                let excess = a
                    .created
                    .saturating_sub(lane.limit.load(Ordering::Relaxed))
                    .max(
                        OPEN.load(Ordering::Acquire)
                            .saturating_sub(active().host_connections),
                    )
                    .min(a.idle.len());
                let spare: Vec<_> = a.idle.drain(..excess).collect();
                a.created -= excess;
                for conn in &a.idle {
                    conn.set_prepared_statement_cache_capacity(active().statement_cache);
                }
                spare
            };
            drop(spare);
        }
    }
}

pub(crate) struct PooledConnection<'a> {
    pool: Arc<PoolInner>,
    read_only: bool,
    connection: Option<ManagedConnection>,
    owner_guard: Option<RwLockWriteGuard<'a, ()>>,
    archive_snapshot: Option<RwLockReadGuard<'a, ()>>,
    feature_reader: Option<ReaderIdentity>,
}
impl Deref for PooledConnection<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.connection.as_ref().expect("checked out connection")
    }
}
impl DerefMut for PooledConnection<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.connection.as_mut().expect("checked out connection")
    }
}
impl Drop for PooledConnection<'_> {
    fn drop(&mut self) {
        let Some(mut connection) = self.connection.take() else {
            return;
        };
        let reusable = connection.connection.is_autocommit()
            || connection.connection.execute_batch("ROLLBACK;").is_ok();
        if let Some(mark) = &connection.changes {
            mark.finish(reusable.then_some(&connection.connection));
        }
        if let Some(key) = self.feature_reader.take() {
            if reusable
                && key.still_exists()
                && let Ok(mut available) = self.pool.feature_readers.lock()
            {
                let spare = (available.len() == FEATURE_READERS).then(|| available.remove(0));
                connection.idle.park(&self.pool, Kind::Archive, false);
                available.push((key, connection));
                drop(available);
                drop(spare);
            }
            return;
        }
        connection.life.event("return", None, None);
        let lane = if self.read_only {
            &self.pool.readers
        } else {
            &self.pool.submitters
        };
        if reusable {
            let mut a = lane.available.lock().unwrap_or_else(|e| e.into_inner());
            connection.idle.park(
                &self.pool,
                if self.read_only {
                    Kind::Read
                } else {
                    Kind::Submit
                },
                a.idle.is_empty(),
            );
            a.idle.push(connection);
            lane.notify(&a);
        } else {
            lane.release_slot()
        }
    }
}

#[cfg(test)]
mod busy_limit_tests {
    use super::*;

    fn write(conn: &Connection) -> rusqlite::Result<usize> {
        conn.execute("INSERT INTO t VALUES(1)", [])
    }

    #[test]
    fn a_longer_busy_limit_waits_out_another_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("busy.sqlite3");
        let setup = Connection::open(&path).unwrap();
        setup
            .execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(x);")
            .unwrap();
        let hold = |ms: u64| {
            let path = path.clone();
            let (ready, locked) = std::sync::mpsc::channel();
            let handle = std::thread::spawn(move || {
                let conn = Connection::open(path).unwrap();
                conn.execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES(0);")
                    .unwrap();
                ready.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(ms));
                conn.execute_batch("COMMIT").unwrap();
            });
            locked.recv().unwrap();
            handle
        };
        let mut other = Connection::open(&path).unwrap();
        other.busy_handler(Some(bounded_busy)).unwrap();
        let holder = hold(200);
        assert!(write(&other).is_err(), "the default limit gives up quickly");
        holder.join().unwrap();
        let holder = hold(200);
        assert_eq!(
            with_busy_limit(Duration::from_millis(1500), || write(&other)).unwrap(),
            1
        );
        holder.join().unwrap();
        // The override ends with its scope.
        let holder = hold(200);
        assert!(write(&other).is_err());
        holder.join().unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(path: &Path) -> ConnectionPool {
        let conn = ManagedConnection::open(path).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS values_at(id INTEGER PRIMARY KEY, value INTEGER); INSERT OR IGNORE INTO values_at VALUES(1,0);").unwrap();
        ConnectionPool::new(path, conn).unwrap()
    }

    /// A partial index on a column that a statement compares with a parameter makes SQLite
    /// look at the bound value while planning, and plan again after every binding.
    #[test]
    fn binding_a_value_a_partial_index_tests_does_not_compile_the_statement_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("values.sqlite3");
        let pool = pool(&path);
        let plain = Connection::open(&path).unwrap();
        plain
            .execute_batch(
                "CREATE TABLE records(id TEXT PRIMARY KEY, type TEXT, owner TEXT);
                 CREATE INDEX agents ON records(owner) WHERE type='agent';",
            )
            .unwrap();
        let compiled_again = |conn: &Connection| {
            let mut query = conn
                .prepare_cached("SELECT id FROM records WHERE type=?1 AND owner=?2")
                .unwrap();
            for kind in ["agent", "skill", "agent"] {
                assert!(!query.exists([kind, "nobody"]).unwrap());
            }
            query.get_status(rusqlite::StatementStatus::RePrepare)
        };
        assert!(compiled_again(&plain) > 0, "SQLite does it by default");
        assert_eq!(compiled_again(&pool.read().unwrap()), 0);
    }

    #[test]
    fn contended_slots_follow_arrival_order_and_expired_waiters_leave_the_queue() {
        let lane = Lane::new(1);
        let deadline = Instant::now() + Duration::from_secs(5);
        assert!(lane.reserve(deadline).unwrap().is_none());
        let order = Mutex::new(vec![]);
        std::thread::scope(|scope| {
            for i in 0..8 {
                let (lane, order) = (&lane, &order);
                scope.spawn(move || {
                    assert!(lane.reserve(deadline).unwrap().is_none());
                    order.lock().unwrap().push(i);
                    lane.release_slot();
                });
                // Establish order without relying on scheduler timing.
                while lane.available.lock().unwrap().waiters.len() != i + 1 {
                    assert!(Instant::now() < deadline);
                    std::thread::yield_now();
                }
            }
            assert!(matches!(
                lane.reserve(Instant::now() + Duration::from_millis(10)),
                Err(e) if e.code == "storage_busy"
            ));
            assert_eq!(lane.available.lock().unwrap().waiters.len(), 8);
            lane.release_slot();
            // The releasing thread must also wait its turn on immediate re-entry.
            assert!(lane.reserve(deadline).unwrap().is_none());
            assert_eq!(*order.lock().unwrap(), (0..8).collect::<Vec<_>>());
            lane.release_slot();
        });
        let state = lane.available.lock().unwrap();
        assert!(state.waiters.is_empty());
        assert_eq!(state.created, 0);
    }

    #[test]
    fn opening_a_missing_database_returns_the_reserved_slot() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("db.sqlite3");
        let seed = ManagedConnection::open(&directory.path().join("seed.sqlite3")).unwrap();
        let pool = ConnectionPool::new(&path, seed).unwrap();
        assert!(pool.read().is_err());
        assert_eq!(pool.0.readers.available.lock().unwrap().created, 0);
        drop(ManagedConnection::open(&path).unwrap());
        assert!(pool.read().unwrap().is_autocommit());
    }

    #[test]
    fn a_writer_and_two_read_snapshots_progress_independently() {
        let directory = tempfile::tempdir().unwrap();
        let pool = pool(&directory.path().join("db.sqlite3"));
        let first = pool.read().unwrap();
        let second = pool.read().unwrap();
        first.execute_batch("BEGIN;").unwrap();
        second.execute_batch("BEGIN;").unwrap();
        let read = |conn: &Connection| {
            conn.query_row("SELECT value FROM values_at", [], |r| r.get::<_, u64>(0))
                .unwrap()
        };
        assert_eq!(read(&first), 0);
        assert_eq!(read(&second), 0);
        pool.lock()
            .unwrap()
            .execute("UPDATE values_at SET value=1", [])
            .unwrap();
        assert_eq!(read(&first), 0);
        assert_eq!(read(&second), 0);
        assert_eq!(read(&pool.read().unwrap()), 1);
        assert!(first.execute("UPDATE values_at SET value=2", []).is_err());
    }

    #[test]
    fn returning_a_connection_rolls_back_unfinished_work() {
        let directory = tempfile::tempdir().unwrap();
        let pool = pool(&directory.path().join("db.sqlite3"));
        {
            let conn = pool.lock().unwrap();
            conn.execute_batch("BEGIN; UPDATE values_at SET value=9;")
                .unwrap();
        }
        let conn = pool.lock().unwrap();
        assert!(conn.is_autocommit());
        assert_eq!(
            conn.query_row("SELECT value FROM values_at", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            0
        );
        assert!(
            conn.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, bool>(0))
                .unwrap()
        );
    }

    #[test]
    fn cold_pools_can_reclaim_idle_connections_within_the_host_budget() {
        let directory = tempfile::tempdir().unwrap();
        let pools: Vec<_> = (0..active().host_connections + 8)
            .map(|n| pool(&directory.path().join(format!("{n}.sqlite3"))))
            .collect();
        for pool in &pools {
            assert!(pool.read().unwrap().is_autocommit());
            assert!(OPEN.load(Ordering::Acquire) <= active().host_connections);
        }
    }
}

// Some readers already pin a project snapshot while preparing their
// transaction-local views. A nested reader must not commit that snapshot.
pub(crate) struct ReadTransaction<'a>(&'a Connection, Option<rusqlite::Transaction<'a>>);
impl Deref for ReadTransaction<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.0
    }
}
impl ReadTransaction<'_> {
    pub fn commit(self) -> rusqlite::Result<()> {
        if let Some(transaction) = self.1 {
            transaction.commit()?
        }
        Ok(())
    }
}
pub(crate) fn read_transaction(c: &Connection) -> rusqlite::Result<ReadTransaction<'_>> {
    Ok(ReadTransaction(
        c,
        if c.is_autocommit() {
            Some(c.unchecked_transaction()?)
        } else {
            None
        },
    ))
}
