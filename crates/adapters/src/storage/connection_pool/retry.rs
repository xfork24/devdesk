//! Bound all checkouts in one synchronous workspace read. Only the named,
//! side-effect-free snapshot readers below may replay, once per request.
use super::*;
thread_local! {
    static REQUEST: Cell<Option<(Instant,bool)>>=const {Cell::new(None)};
}
pub fn with_workspace_read_budget<T>(read: impl FnOnce() -> T) -> T {
    if REQUEST.get().is_some() {
        return read();
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            REQUEST.set(None)
        }
    }
    let _reset = Reset;
    REQUEST.set(Some((Instant::now() + Duration::from_secs(2), false)));
    read()
}
pub(super) fn limit(until: Instant) -> Instant {
    REQUEST
        .get()
        .map_or(until, |(deadline, _)| until.min(deadline))
}
pub(crate) fn snapshot<T>(mut read: impl FnMut() -> Result<T>) -> Result<T> {
    with_workspace_read_budget(|| {
        let mut result = read();
        let (deadline, used) = REQUEST.get().unwrap();
        if !used
            && result.as_ref().is_err_and(crate::retryable_read_busy)
            && Instant::now() + busy_limit() + Duration::from_millis(2) < deadline
        {
            REQUEST.set(Some((deadline, true)));
            // read() has returned. Its statements, snapshot and lease have
            // already been dropped. Do not sleep with any pool lock held.
            performance::counter("sqlite.read_retry", 1);
            let _retry = performance::Span::new("sqlite.read_retry");
            let jitter = std::time::SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .subsec_nanos()
                % 1000;
            std::thread::sleep(Duration::from_micros(250 + u64::from(jitter)));
            result = read();
            if result.is_ok() {
                performance::counter("sqlite.read_retry_success", 1);
            }
        }
        if let Err(e) = &result
            && e.context.iter().any(|c| {
                c.operation == "sqlite" && matches!(c.details["primary"].as_i64(), Some(5 | 6))
            })
        {
            performance::counter("sqlite.read_lock_final", 1);
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn failed(code: i32) -> Result<()> {
        Err(crate::sqlite_storage(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(code),
            None,
        )))
    }
    #[test]
    fn retry_only_a_fresh_snapshot_once_per_request() {
        let trace = performance::Trace::start();
        let mut attempts = 0;
        with_workspace_read_budget(|| {
            snapshot(|| {
                attempts += 1;
                if attempts == 1 { failed(517) } else { Ok(()) }
            })
            .unwrap();
            snapshot(|| {
                attempts += 1;
                failed(5)
            })
            .unwrap_err();
        });
        assert_eq!(attempts, 3);
        let report = trace.finish();
        assert_eq!(report["counters"]["sqlite.read_retry"], 1);
        assert_eq!(report["counters"]["sqlite.read_lock_final"], 1);
        assert_eq!(report["sqlite_errors"][0]["extended"], 517);
        for code in [6, 262, 10, 19] {
            let mut n = 0;
            snapshot(|| {
                n += 1;
                failed(code)
            })
            .unwrap_err();
            assert_eq!(n, 1);
        }
        let mut n = 0;
        snapshot(|| {
            n += 1;
            Err::<(), _>(err("storage_busy", "数据库连接预算已用尽"))
        })
        .unwrap_err();
        assert_eq!(n, 1);
    }
    #[test]
    fn deadline_and_release_precede_retry() {
        let lane = Lane::new(1);
        let mut n = 0;
        with_workspace_read_budget(|| {
            REQUEST.set(Some((Instant::now(), false)));
            snapshot(|| {
                n += 1;
                failed(5)
            })
            .unwrap_err();
        });
        assert_eq!(n, 1);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let db = ManagedConnection::open(&path).unwrap();
        let pool = ConnectionPool::new(&path, db).unwrap();
        pool.0.readers.limit.store(1, Ordering::Release);
        snapshot(|| {
            let c = pool.raw_read()?;
            assert!(c.is_autocommit());
            c.execute_batch("BEGIN").unwrap();
            n += 1;
            if n == 2 { failed(261) } else { Ok(()) }
        })
        .unwrap();
        assert_eq!(n, 3);
        assert!(lane.reserve(Instant::now()).is_err());
    }

    #[test]
    fn exclusive_lock_records_both_native_failures_and_leaves_other_file_readable() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("locked.sqlite3");
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("PRAGMA journal_mode=DELETE; CREATE TABLE catalog_clock(id INTEGER, revision INTEGER); INSERT INTO catalog_clock VALUES(1,11)").unwrap();
        let pool = ConnectionPool::read_only(&path).unwrap();
        let second = root.path().join("other.sqlite3");
        Connection::open(&second).unwrap().execute_batch("CREATE TABLE catalog_clock(id INTEGER, revision INTEGER); INSERT INTO catalog_clock VALUES(1,22)").unwrap();
        let other = ConnectionPool::read_only(&second).unwrap();
        writer.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let trace = performance::Trace::start();
        assert!(pool.clock_fact().is_err());
        let m = trace.finish();
        assert_eq!(m["sqlite_errors"].as_array().unwrap().len(), 2);
        assert_eq!(m["sqlite_errors"][0]["primary"], 5);
        assert_eq!(
            m["sqlite_errors"][0]["connection"]["database_path_sha256"],
            pool.observation_id()
        );
        assert_eq!(m["counters"]["sqlite.read_retry"], 1);
        assert_eq!(m["counters"]["sqlite.read_lock_final"], 1);
        assert!(!m.to_string().contains("locked.sqlite3"));
        assert_eq!(other.clock_fact().unwrap(), 22);
        writer.execute_batch("ROLLBACK").unwrap();
        assert_eq!(pool.clock_fact().unwrap(), 11);
    }
}
