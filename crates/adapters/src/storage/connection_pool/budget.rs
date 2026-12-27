//! Only the head waiter can reclaim. Pop under the index lock, revalidate
//! the exact idle generation under its lane lock and close outside both.
//! A weak pool reference never keeps a dataset or its handles alive.
use super::*;
use std::{
    collections::BTreeMap,
    sync::{LazyLock, atomic::AtomicU64},
};

pub(super) static OPEN: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);
static STATE: LazyLock<Mutex<Budget>> = LazyLock::new(Default::default);
type Key = (Instant, u64);

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Read,
    Submit,
    Archive,
}
struct Candidate {
    pool: Weak<PoolInner>,
    kind: Kind,
}
#[derive(Default)]
struct Budget {
    idle: BTreeMap<Key, Candidate>,
    queue: VecDeque<Arc<Condvar>>,
    // At most one protected admission between normal FIFO admissions.
    priority: VecDeque<Arc<Condvar>>,
    prefer_priority: bool,
}
impl Budget {
    fn head(&self) -> Option<&Arc<Condvar>> {
        if self.prefer_priority || self.queue.is_empty() {
            self.priority.front().or_else(|| self.queue.front())
        } else {
            self.queue.front()
        }
    }
    fn signal(&self) {
        if let Some(head) = self.head() {
            head.notify_one()
        }
    }
    fn enqueue(&mut self, priority: bool) -> Arc<Condvar> {
        // Do not displace a head currently closing a victim outside the lock.
        if self.queue.is_empty() || self.priority.is_empty() {
            self.prefer_priority = self.queue.is_empty() && (!self.priority.is_empty() || priority);
        }
        let waiter = Arc::new(Condvar::new());
        let target = if priority {
            &mut self.priority
        } else {
            &mut self.queue
        };
        target.push_back(waiter.clone());
        waiter
    }
    fn leave(&mut self, waiter: &Arc<Condvar>, priority: bool, granted: bool) {
        let target = if priority {
            &mut self.priority
        } else {
            &mut self.queue
        };
        if granted {
            debug_assert!(target.front().is_some_and(|w| Arc::ptr_eq(w, waiter)));
            target.pop_front();
            self.prefer_priority = !priority;
        } else {
            target.retain(|w| !Arc::ptr_eq(w, waiter));
        }
        self.signal();
    }
}
pub(super) struct Permit;
impl Permit {
    fn take() -> Self {
        let live = OPEN.fetch_add(1, Ordering::Release) + 1;
        performance::peak("sqlite.permits", live);
        Self
    }
    pub(super) fn immediate() -> Option<Self> {
        let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        (state.head().is_none() && OPEN.load(Ordering::Acquire) < active().host_connections)
            .then(Self::take)
    }
    pub(super) fn acquire(deadline: Instant, priority: bool) -> Result<Self> {
        let _waiting = performance::Span::new("sqlite.permit");
        let mut state = STATE.lock().map_err(storage)?;
        if state.head().is_none()
            && OPEN.load(Ordering::Acquire) < active().host_connections
            && Instant::now() < deadline
        {
            return Ok(Self::take());
        }
        let waiter = state.enqueue(priority);
        performance::counter("sqlite.budget_queued", 1);
        performance::peak(
            "sqlite.budget_depth",
            state.queue.len() + state.priority.len(),
        );
        loop {
            let now = Instant::now();
            if now >= deadline {
                state.leave(&waiter, priority, false);
                return Err(err("storage_busy", "数据库连接预算已用尽"));
            }
            if state.head().is_some_and(|w| Arc::ptr_eq(w, &waiter)) {
                if OPEN.load(Ordering::Acquire) < active().host_connections {
                    let permit = Self::take();
                    state.leave(&waiter, priority, true);
                    return Ok(permit);
                }
                if let Some((key, victim)) = state.idle.pop_first() {
                    drop(state);
                    performance::counter("sqlite.candidates", 1);
                    {
                        let _span = performance::Span::new("sqlite.evict_idle");
                        if victim.retire(key) {
                            performance::counter("sqlite.evicted", 1)
                        } else {
                            performance::counter("sqlite.stale_candidate", 1)
                        }
                    }
                    state = STATE.lock().map_err(storage)?;
                    continue;
                }
            }
            let _sleep = performance::Span::new("sqlite.budget_sleep");
            state = waiter
                .wait_timeout(state, deadline - now)
                .map_err(storage)?
                .0;
        }
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        OPEN.fetch_sub(1, Ordering::Release);
        state.signal();
    }
}

#[derive(Default)]
pub(super) struct Idle {
    key: Option<Key>,
    hits: u8,
}
impl Idle {
    pub(super) fn new(reopened: bool, reader: bool) -> Self {
        Self {
            key: None,
            hits: if reopened && reader { 4 } else { 0 },
        }
    }
    fn retention(&self, project: bool, kind: Kind, first: bool) -> Duration {
        // Keep a bounded advantage for a reused primary lane, never for
        // duplicate readers. An idle generation remains reclaimable at once.
        let weight = match (first, project, kind) {
            (false, _, _) => 0,
            (true, true, Kind::Read) => 32,
            (true, _, _) => 4,
        };
        Duration::from_millis(u64::from(self.hits.min(8)) * weight)
    }
    pub(super) fn park(&mut self, pool: &Arc<PoolInner>, kind: Kind, first: bool) {
        debug_assert!(self.key.is_none());
        // Aging is finite. Even a hot reader can be reclaimed if it is the
        // only idle connection. No pinned handle per project.
        let grace = self.retention(pool.project_reads, kind, first);
        if !first {
            performance::counter("sqlite.spare_return", 1);
        } else if grace > Duration::from_millis(32) {
            performance::counter("sqlite.primary_return", 1);
        }
        let key = (Instant::now() + grace, NEXT.fetch_add(1, Ordering::Relaxed));
        self.key = Some(key);
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        state.idle.insert(
            key,
            Candidate {
                pool: Arc::downgrade(pool),
                kind,
            },
        );
        state.signal();
    }
    pub(super) fn checkout(&mut self) {
        if let Some(key) = self.key.take() {
            STATE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .idle
                .remove(&key);
            self.hits = self.hits.saturating_add(1);
        }
    }
}
impl Drop for Idle {
    fn drop(&mut self) {
        self.checkout();
    }
}
impl Candidate {
    fn retire(self, key: Key) -> bool {
        let Some(pool) = self.pool.upgrade() else {
            return false;
        };
        let found = match self.kind {
            Kind::Archive => {
                let mut entries = pool
                    .feature_readers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                entries
                    .iter()
                    .position(|(_, c)| c.idle.key == Some(key))
                    .map(|i| entries.remove(i).1)
            }
            Kind::Read | Kind::Submit => {
                let lane = match self.kind {
                    Kind::Read => &pool.readers,
                    _ => &pool.submitters,
                };
                let mut a = lane.available.lock().unwrap_or_else(|e| e.into_inner());
                let Some(i) = a.idle.iter().position(|c| c.idle.key == Some(key)) else {
                    return false;
                };
                let c = a.idle.remove(i);
                a.created -= 1;
                lane.notify(&a);
                Some(c)
            }
        };
        if let Some(mut conn) = found {
            conn.idle.key = None;
            conn.life.event("evict", None, None);
            drop(conn);
            true
        } else {
            false
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_primary_reused_reader_has_extended_bounded_grace() {
        let cold = Idle::new(false, true);
        let hot = Idle {
            hits: u8::MAX,
            ..Idle::default()
        };
        assert_eq!(cold.retention(true, Kind::Read, true), Duration::ZERO);
        assert_eq!(hot.retention(true, Kind::Read, false), Duration::ZERO);
        assert_eq!(
            hot.retention(true, Kind::Read, true),
            Duration::from_millis(256)
        );
        assert_eq!(
            hot.retention(false, Kind::Submit, true),
            Duration::from_millis(32)
        );
    }
    #[test]
    fn admission_preserves_each_fifo_and_cancels_timed_out_waiters() {
        let mut budget = Budget::default();
        let read = budget.enqueue(false);
        let expired = budget.enqueue(false);
        let next = budget.enqueue(false);
        let writer = budget.enqueue(true);
        let control = budget.enqueue(true);
        budget.leave(&expired, false, false);
        for (w, priority) in [
            (read, false),
            (writer, true),
            (next, false),
            (control, true),
        ] {
            assert!(Arc::ptr_eq(budget.head().unwrap(), &w));
            budget.leave(&w, priority, true);
        }
        assert!(budget.head().is_none());
    }
    #[test]
    fn retired_candidate_cannot_close_a_lease_or_its_next_idle_generation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cold.sqlite3");
        let db = ManagedConnection::open(&path).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE items(v); INSERT INTO items VALUES(42)",
        )
        .unwrap();
        let pool = ConnectionPool::new(&path, db).unwrap();
        let lane = &pool.0.submitters;
        let key = || lane.available.lock().unwrap().idle[0].idle.key.unwrap();
        let retire = |k| {
            Candidate {
                pool: Arc::downgrade(&pool.0),
                kind: Kind::Submit,
            }
            .retire(k)
        };
        let old = key();
        let lease = pool.raw_writer().unwrap();
        lease
            .execute_batch("BEGIN IMMEDIATE; UPDATE items SET v=0")
            .unwrap();
        assert!(!retire(old));
        drop(lease);
        assert_ne!(key(), old);
        assert!(!retire(old));
        let reader = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        reader.execute_batch("BEGIN;SELECT * FROM items").unwrap();
        let next = key();
        STATE.lock().unwrap().idle.remove(&next);
        let trace = performance::Trace::start();
        assert!(retire(next));
        let c = pool.raw_writer().unwrap();
        assert_eq!(
            c.query_row("SELECT v FROM items", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            42
        );
        assert_eq!(
            reader
                .query_row("SELECT v FROM items", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            42
        );
        let report = trace.finish();
        assert_eq!(report["counters"]["sqlite.last_close"], 1);
        assert_eq!(report["counters"]["sqlite.opened"], 1);
        assert!(!report.to_string().contains("cold.sqlite3"));
    }

    #[test]
    fn minimum_budget_hands_off_only_after_release() {
        // Host tuning is process-wide and frozen. Avoid changing other tests.
        const CHILD: &str = "DEVDESK_TEST_MIN_BUDGET_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "connection_pool::budget::tests::minimum_budget_hands_off_only_after_release",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let out = String::from_utf8_lossy(&result.stdout);
            assert!(result.status.success() && out.contains("1 passed"), "{out}");
            return;
        }
        crate::host_tuning::activate(Some(devdesk_core::settings::HostTuning {
            host_connections: 16,
            ..Default::default()
        }))
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut held = (0..16)
            .map(|i| ManagedConnection::open(&dir.path().join(i.to_string())).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(OPEN.load(Ordering::Acquire), 16);
        assert!(Permit::acquire(Instant::now(), false).is_err());
        let deadline = Instant::now() + Duration::from_secs(5);
        let next = std::thread::spawn(move || Permit::acquire(deadline, true).unwrap());
        while STATE.lock().unwrap().head().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        drop(held.pop());
        let permit = next.join().unwrap();
        assert_eq!(OPEN.load(Ordering::Acquire), 16);
        drop(permit);
        drop(held);
        assert_eq!(OPEN.load(Ordering::Acquire), 0);
        assert!(STATE.lock().unwrap().head().is_none());
    }
}
