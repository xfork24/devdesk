//! One writer transaction orders receipt replay, cancellation, decisions and publication.
use super::*;
use devdesk_adapters::performance::Span;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

pub(super) struct Ledger(Connection);
// Older ledgers migrate on open. Only this version admits business writes.
const WRITABLE_VERSION: u32 = 5;

/// A write transaction longer than this is worth a line in the log.
const SLOW_WRITE: std::time::Duration = std::time::Duration::from_secs(1);

pub(super) use devdesk_core::service_runtime::events::PUBLIC as EVENT_TYPES;

/// How long one lock request may wait before it fails as `storage_busy`.
const BUSY_LIMIT: Duration = Duration::from_secs(5);

/// SQLite's default backoff grows to 100 ms per sleep, while a write holds the ledger for
/// well under 1 ms: waiters slept past one free gap after another. Ask again after 0.1 ms,
/// doubling to the configured per-sleep limit (default 2 ms).
fn ledger_busy(attempt: i32) -> bool {
    thread_local! {
        static SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
    }
    SINCE.with(|since| {
        if attempt == 0 {
            since.set(Some(Instant::now()));
        }
        if since
            .get()
            .is_none_or(|first| first.elapsed() >= BUSY_LIMIT)
        {
            return false;
        }
        std::thread::sleep(Duration::from_micros(
            (100 << attempt.clamp(0, 10))
                .min(devdesk_adapters::host_tuning::active().ledger_backoff_us as u64),
        ));
        true
    })
}

pub(super) fn db_error(e: rusqlite::Error) -> Error {
    let code = match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
            "storage_busy"
        }
        _ => "storage",
    };
    err(code, format!("服务记录读写失败: {e}"))
}
/// One scope, newest first. Each statement reads an index that is already in rowid order, so
/// a page costs the same however long the history is. The planner would otherwise take
/// `visibility` for the unfiltered list and sort every body of the scope.
const LIST_ALL: &str = "SELECT rowid,body FROM requests INDEXED BY visibility_scope WHERE scope=?1 AND rowid<?2 ORDER BY rowid DESC LIMIT ?3";
const LIST_OWNED: &str = "SELECT rowid,body FROM requests WHERE scope=?1 AND owner=?2 AND rowid<?3 ORDER BY rowid DESC LIMIT ?4";

pub(super) fn decode(s: String) -> Result<Value> {
    serde_json::from_str(&s).map_err(|_| err("storage", "服务记录损坏"))
}
impl Ledger {
    pub(super) fn open(w: &Workspace) -> Result<Self> {
        let _span = Span::new("service.ledger_open");
        let mut db = Connection::open(
            std::path::Path::new(&w.global.root()).join("domain-services.sqlite3"),
        )
        .map_err(db_error)?;
        db.busy_handler(Some(ledger_busy)).map_err(db_error)?;
        // Already-current ledgers need no writer lock for a status poll.
        let version = Self::schema_version(&db)?;
        if version == 0 {
            // Changing journal mode requires an exclusive lock outside a transaction.
            static INITIALIZE: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _initializing = INITIALIZE.lock().unwrap_or_else(|e| e.into_inner());
            if Self::schema_version(&db)? == 0 {
                db.execute_batch("PRAGMA journal_mode=WAL;")
                    .map_err(db_error)?;
            }
        }
        if version < WRITABLE_VERSION {
            Self::migrate(&mut db)?;
        }
        Ok(Self(db))
    }

    pub(super) fn read_existing(w: &Workspace) -> Result<Option<Self>> {
        let path = std::path::Path::new(&w.global.root()).join("domain-services.sqlite3");
        if !path.is_file() {
            return Ok(None);
        }
        let mut db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(db_error)?;
        db.busy_handler(Some(ledger_busy)).map_err(db_error)?;
        Ok(Some(Self(db)))
    }

    fn schema_version(db: &Connection) -> Result<u32> {
        let version = db
            .query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .map_err(db_error)?;
        if version > WRITABLE_VERSION {
            return Err(err("storage", "服务账本版本过高，请升级 Host"));
        }
        Ok(version)
    }

    fn migrate(db: &mut Connection) -> Result<()> {
        // An opener can wait behind another Host. Decide what to migrate only
        // after taking SQLite's writer lock, then publish the final version once.
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let version = Self::schema_version(&tx)?;
        if version == WRITABLE_VERSION {
            return tx.commit().map_err(db_error);
        }
        if version < 1 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS entries(kind TEXT NOT NULL,k TEXT NOT NULL,v TEXT NOT NULL,PRIMARY KEY(kind,k));
            CREATE TABLE IF NOT EXISTS requests(id TEXT PRIMARY KEY,scope TEXT NOT NULL,owner TEXT NOT NULL,status TEXT NOT NULL,updated INTEGER NOT NULL,body TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS queue ON requests(status,updated);
            CREATE INDEX IF NOT EXISTS visibility ON requests(scope,owner);
            CREATE TABLE IF NOT EXISTS events(request TEXT NOT NULL,seq INTEGER NOT NULL,body TEXT NOT NULL,PRIMARY KEY(request,seq));",
            ).map_err(db_error)?;
        }
        if version < 2 {
            // Webhook outbox: one row per (webhook, event), written with the event.
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS outbox(id INTEGER PRIMARY KEY AUTOINCREMENT,webhook TEXT NOT NULL,event INTEGER NOT NULL,
                  state TEXT NOT NULL,attempts INTEGER NOT NULL,next_at INTEGER NOT NULL,body TEXT NOT NULL,created_at INTEGER NOT NULL,
                  delivered_at INTEGER,last_error TEXT,UNIQUE(webhook,event));
                CREATE INDEX IF NOT EXISTS outbox_due ON outbox(state,next_at);",
            ).map_err(db_error)?;
        }
        if version < 3 {
            // The index includes the rowid, so this lists a scope in creation order.
            tx.execute_batch("CREATE INDEX IF NOT EXISTS visibility_scope ON requests(scope);")
                .map_err(db_error)?;
        }
        if version < 4 {
            // The frozen package digest is a scheduling key only. Leave historical rows alone.
            tx.execute_batch(
                "CREATE INDEX IF NOT EXISTS ready_package ON requests(
                    coalesce(json_extract(body,'$.digest'),''),updated)
                    WHERE status IN ('queued','running','cancelling','waiting_interaction');",
            )
            .map_err(db_error)?;
        }
        if version < 5 {
            tx.execute_batch(
                "UPDATE entries SET v=json_remove(v,'$.secret')
                  WHERE kind='webhook' AND json_extract(v,'$.active')=0;",
            )
            .map_err(db_error)?;
        }
        tx.pragma_update(None, "user_version", WRITABLE_VERSION)
            .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    /// Everyone else waits while `action` runs, and gives up after the busy timeout.
    /// A writer that takes long names itself in the log.
    #[track_caller]
    pub(super) fn write<T>(&mut self, action: impl FnOnce(&Tx<'_>) -> Result<T>) -> Result<T> {
        let waiting = Span::new("service.ledger_lock");
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        drop(waiting);
        let version: u32 = tx
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(db_error)?;
        if version != WRITABLE_VERSION {
            return Err(err(
                "storage",
                "服务账本版本已变化，请停止写入并核对 Host 版本",
            ));
        }
        let _write = Span::new("service.ledger_held");
        let held = std::time::Instant::now();
        let result = action(&Tx(&tx));
        let result = match result {
            Ok(value) => {
                let _span = Span::new("service.ledger_commit");
                tx.commit().map_err(db_error).map(|()| value)
            }
            Err(error) => {
                drop(tx);
                Err(error)
            }
        };
        if held.elapsed() >= SLOW_WRITE {
            let (caller, ms) = (std::panic::Location::caller(), held.elapsed().as_millis());
            eprintln!("service ledger: the writer at {caller} held the lock for {ms} ms");
        }
        result
    }
    pub(super) fn read(&self) -> Tx<'_> {
        Tx(&self.0)
    }
    // A trace can page through long workflow histories. Pin a single WAL
    // snapshot for the whole call tree without reserving the writer lock.
    pub(super) fn snapshot<T>(&mut self, action: impl FnOnce(&Tx<'_>) -> Result<T>) -> Result<T> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(db_error)?;
        let result = action(&Tx(&tx))?;
        tx.rollback().map_err(db_error)?;
        Ok(result)
    }
}
pub(super) struct Tx<'a>(pub(super) &'a Connection);
impl Tx<'_> {
    pub(super) fn get(&self, kind: &str, key: &str) -> Result<Option<Value>> {
        self.0
            .query_row(
                "SELECT v FROM entries WHERE kind=? AND k=?",
                [kind, key],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)?
            .map(decode)
            .transpose()
    }
    pub(super) fn put(&self, kind: &str, key: &str, value: &Value) -> Result<()> {
        self.0
            .execute(
                "INSERT OR REPLACE INTO entries VALUES(?,?,?)",
                params![kind, key, value.to_string()],
            )
            .map_err(db_error)?;
        Ok(())
    }
    /// Every live entry of one kind with its key.
    pub(super) fn entries(&self, kind: &str) -> Result<Vec<(String, Value)>> {
        let mut q = self
            .0
            .prepare("SELECT k, v FROM entries WHERE kind=? AND v<>'null' ORDER BY k")
            .map_err(db_error)?;
        q.query_map([kind], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(db_error)?
        .map(|row| {
            let (key, body) = row.map_err(db_error)?;
            Ok((key, decode(body)?))
        })
        .collect()
    }
    pub(super) fn load(&self, id: &str) -> Result<Value> {
        self.0
            .query_row("SELECT body FROM requests WHERE id=?", [id], |r| r.get(0))
            .optional()
            .map_err(db_error)?
            .map(decode)
            .transpose()?
            .ok_or_else(denied)
    }
    /// Host bookkeeping on a request nobody is told about: no revision, no event.
    pub(super) fn replace(&self, r: &Value) -> Result<()> {
        self.0
            .execute(
                "UPDATE requests SET body=? WHERE id=?",
                params![r.to_string(), text(r, "id")?],
            )
            .map_err(db_error)?;
        Ok(())
    }
    pub(super) fn defer(&self, id: &str, until: u64) -> Result<()> {
        self.0
            .execute(
                "UPDATE requests SET updated=? WHERE id=?",
                params![until, id],
            )
            .map_err(db_error)?;
        Ok(())
    }
    /// Take turns between package revisions, then use the spare capacity for
    /// other work. A large backlog cannot hide a later package behind a LIMIT.
    /// The caller owns the only active set and advances the cursor on admission.
    pub(super) fn runnable(
        &self,
        slots: usize,
        last: &str,
        occupied: impl Fn(&str) -> bool,
    ) -> Result<Vec<(String, String)>> {
        use std::collections::VecDeque;
        let at = now();
        // Seek past each package's backlog. The index stores the digest, so a tick
        // need not parse every queued request body, including a single hot package.
        let mut next = self.0.prepare(
            "SELECT coalesce(json_extract(body,'$.digest'),'') FROM requests INDEXED BY ready_package
             WHERE status IN ('queued','running','cancelling','waiting_interaction')
             AND coalesce(json_extract(body,'$.digest'),'') > ?1 AND updated<=?2
             ORDER BY 1 LIMIT 1"
        ).map_err(db_error)?;
        let mut packages: Vec<String> = Vec::new();
        // SQLite sorts numeric values before all text, including the empty legacy key.
        let first = -1_i64;
        loop {
            let after: &dyn rusqlite::ToSql = match packages.last() {
                Some(digest) => digest,
                None => &first,
            };
            let Some(digest) = next
                .query_row(params![after, at], |r| r.get(0))
                .optional()
                .map_err(db_error)?
            else {
                break;
            };
            packages.push(digest);
        }
        let start = packages.partition_point(|digest| digest.as_str() <= last);
        packages.rotate_left(start);
        let mut select = self
            .0
            .prepare(
                "SELECT id FROM requests INDEXED BY ready_package
             WHERE status IN ('queued','running','cancelling','waiting_interaction')
             AND coalesce(json_extract(body,'$.digest'),'')=?1 AND updated<=?2
             ORDER BY updated,rowid LIMIT ?3",
            )
            .map_err(db_error)?;
        // A blocked transaction has no runnable handler. Wake it only to
        // expire the business intent or the enclosing request, whichever is first.
        let mut result = Vec::new();
        let mut expired=self.0.prepare_cached(
            "SELECT coalesce(body->>'$.digest',''),id FROM requests
             WHERE status='blocked' AND updated<=?1 AND json_type(body,'$.transaction_expires')='integer'
             ORDER BY updated LIMIT ?2"
        ).map_err(db_error)?;
        for item in expired
            .query_map(params![at, slots], |row| {
                Ok((row.get(0)?, row.get::<_, String>(1)?))
            })
            .map_err(db_error)?
        {
            let item = item.map_err(db_error)?;
            if !occupied(&item.1) {
                result.push(item);
                if result.len() == slots {
                    return Ok(result);
                }
            }
        }
        let mut queues = VecDeque::new();
        for digest in packages {
            let mut ids = select
                .query_map(params![digest, at, slots], |r| r.get::<_, String>(0))
                .map_err(db_error)?
                .filter(|id| !id.as_ref().is_ok_and(|v| occupied(v)))
                .collect::<rusqlite::Result<VecDeque<_>>>()
                .map_err(db_error)?;
            if let Some(id) = ids.pop_front() {
                result.push((digest.clone(), id));
                if result.len() == slots {
                    return Ok(result);
                }
                if !ids.is_empty() {
                    queues.push_back((digest, ids));
                }
            }
        }
        while let Some((digest, mut ids)) = queues.pop_front() {
            if let Some(id) = ids.pop_front() {
                result.push((digest.clone(), id));
                if result.len() == slots {
                    break;
                }
                queues.push_back((digest, ids));
            }
        }
        Ok(result)
    }

    // The queue index starts with status. Look up cancellation signals in one
    // read even when hundreds of unrelated requests are active.
    pub(super) fn cancelling(&self) -> Result<Vec<String>> {
        self.0
            .prepare_cached("SELECT id FROM requests WHERE status='cancelling'")
            .map_err(db_error)?
            .query_map([], |row| row.get(0))
            .map_err(db_error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(db_error)
    }

    pub(super) fn status(&self, id: &str) -> Result<String> {
        self.0
            .prepare_cached("SELECT status FROM requests WHERE id=?1")
            .map_err(db_error)?
            .query_row([id], |r| r.get(0))
            .map_err(db_error)
    }
    /// Live (unexpired, unrevoked) grants that admit one scope, without secrets: the key is
    /// the hash. A business-wide grant appears under its own scope and every scope it covers.
    pub(super) fn live_grants(&self, scope: &str) -> Result<Vec<Value>> {
        let mut q = self
            .0
            .prepare(
                "SELECT k, v FROM entries WHERE kind='grant'
                 AND (json_extract(v,'$.scope')=?1
                      OR EXISTS(SELECT 1 FROM json_each(v,'$.scopes') WHERE value=?1))
                 AND json_extract(v,'$.expires_at')>?2 ORDER BY k",
            )
            .map_err(db_error)?;
        q.query_map(params![scope, now()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(db_error)?
        .map(|row| {
            let (id, body) = row.map_err(db_error)?;
            let mut g = decode(body)?;
            g["grant_id"] = json!(id);
            Ok(g)
        })
        .collect()
    }
    pub(super) fn digest_in_use(&self, digest: &str) -> Result<Option<String>> {
        self.0
            .query_row(
                "SELECT id FROM requests
                 WHERE status NOT IN ('completed','failed','cancelled')
                   AND json_extract(body, '$.digest') = ?1
                 LIMIT 1",
                [digest],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)
    }
    pub(super) fn list(
        &self,
        scope: &str,
        owner: Option<&str>,
        before: i64,
        limit: i64,
    ) -> Result<Vec<(i64, Value)>> {
        let mut q = self
            .0
            .prepare(if owner.is_some() {
                LIST_OWNED
            } else {
                LIST_ALL
            })
            .map_err(db_error)?;
        let row = |r: &rusqlite::Row<'_>| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?));
        match owner {
            Some(owner) => q.query_map(params![scope, owner, before, limit], row),
            None => q.query_map(params![scope, before, limit], row),
        }
        .map_err(db_error)?
        .map(|row| {
            let (id, s) = row.map_err(db_error)?;
            Ok((id, decode(s)?))
        })
        .collect()
    }
    pub(super) fn events(&self, id: &str, cursor: u64) -> Result<Vec<Value>> {
        let mut q = self
            .0
            .prepare("SELECT body FROM events WHERE request=? AND seq>? ORDER BY seq LIMIT 128")
            .map_err(db_error)?;
        q.query_map(params![id, cursor], |r| r.get(0))
            .map_err(db_error)?
            .map(|r| decode(r.map_err(db_error)?))
            .collect()
    }
    /// Events of every request in one scope after a global cursor (the events table's rowid),
    /// each with its request body so the caller can apply per-request visibility.
    pub(super) fn feed(
        &self,
        scope: &str,
        cursor: u64,
        limit: i64,
    ) -> Result<Vec<(u64, Value, Value)>> {
        let mut q = self
            .0
            .prepare(
                "SELECT e.rowid, e.body, r.body FROM events e JOIN requests r ON r.id = e.request
                 WHERE r.scope = ?1 AND e.rowid > ?2 ORDER BY e.rowid LIMIT ?3",
            )
            .map_err(db_error)?;
        q.query_map(params![scope, cursor, limit], |r| {
            Ok((
                r.get::<_, u64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(db_error)?
        .map(|row| {
            let (id, event, request) = row.map_err(db_error)?;
            Ok((id, decode(event)?, decode(request)?))
        })
        .collect()
    }
    pub(super) fn feed_head(&self) -> Result<u64> {
        self.0
            .query_row("SELECT MAX(COALESCE((SELECT MAX(rowid) FROM events),0),
                 COALESCE((SELECT CAST(v AS INTEGER) FROM entries WHERE kind='cursor' AND k='events'),0))", [], |r| {
                r.get(0)
            })
            .map_err(db_error)
    }
    pub(super) fn save(&self, r: &mut Value, kind: &str, detail: Value) -> Result<()> {
        debug_assert!(
            EVENT_TYPES.contains(&kind),
            "unregistered service event type: {kind}"
        );
        operations::check_terminal(self, r)?;
        deadline::track(self, r)?;
        let n = r["revision"].as_u64().unwrap_or_default() + 1;
        r["revision"] = json!(n);
        let id = text(r, "id")?;
        let ts = now();
        let ready = if r["status"] == "blocked" && r["transaction_expires"].is_u64() {
            r["transaction_expires"]
                .as_u64()
                .unwrap_or(ts)
                .min(r["deadline"].as_u64().unwrap_or(i64::MAX as u64))
                .min(i64::MAX as u64)
        } else if r["status"] == "waiting_interaction" {
            r["interaction"]["expires_at"]
                .as_u64()
                .unwrap_or(i64::MAX as u64)
        } else {
            ts
        };
        let ready = if r["status"] == "waiting_interaction"
            && r["interaction"]["data"]["binding"].is_string()
        {
            ready.min(ts + 5000)
        } else if r["status"] == "waiting_interaction" && r["route"].is_object() {
            ready.min(ts + 2000)
        } else {
            ready
        };
        let ev = json!({"request_id":id,"seq":n,"revision":n,"type":kind,"status":r["status"],"time_ms":ts,"detail":detail});
        self.0
            .execute(
                "INSERT INTO events(rowid,request,seq,body) VALUES(?,?,?,?)",
                params![self.feed_head()? + 1, id, n, ev.to_string()],
            )
            .map_err(db_error)?;
        webhooks::enqueue(self, r, &ev, self.0.last_insert_rowid())?;
        self.0.execute("INSERT INTO requests VALUES(?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET status=excluded.status,updated=excluded.updated,body=excluded.body",
        params![id,text(r,"scope")?,text(r,"owner")?,text(r,"status")?,ready,r.to_string()]).map_err(db_error)?;
        self.tell_parent(r, ts)
    }
    /// A parent that waits for several children looks again when one of them has come to rest.
    fn tell_parent(&self, r: &Value, now: u64) -> Result<()> {
        if let Some(parent) = r["parent_request_id"].as_str()
            && devdesk_core::service_runtime::children::rests(&r["status"])
        {
            self.0
                .execute(
                    "UPDATE requests SET updated=min(updated,?1) WHERE id=?2 AND status='running'
                     AND json_extract(body,'$.join') IS NOT NULL",
                    params![now, parent],
                )
                .map_err(db_error)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> (tempfile::TempDir, std::sync::Arc<Workspace>) {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        (dir, w)
    }

    fn add(db: &mut Ledger, id: &str, owner: &str) {
        let mut r = json!({"id":id,"source":"web","scope":"svc","organization":null,"status":"completed",
            "revision":0,"subject":"user","owner":owner,"decisions":[],"files":[],"calls":[],"workflows":[]});
        db.write(|tx| tx.save(&mut r, "request.accepted", json!({})))
            .unwrap();
    }

    fn ids(rows: &[(i64, Value)]) -> Vec<String> {
        rows.iter()
            .map(|(_, r)| r["id"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_waiting_writer_takes_the_lock_soon_after_release() {
        let (_dir, w) = workspace();
        // SQLite's own steps grow to 100 ms. Releases spread over one such step meet it at every
        // phase, so most of them would wait long; short steps add only the time of a commit.
        let mut delays: Vec<_> = (0..10)
            .map(|phase| {
                let mut holder = Ledger::open(&w).unwrap();
                let mut waiter = Ledger::open(&w).unwrap();
                let (locked, is_locked) = std::sync::mpsc::channel();
                let holding = std::thread::spawn(move || {
                    holder.write(|_| {
                        locked.send(()).unwrap();
                        std::thread::sleep(Duration::from_millis(240 + phase * 10));
                        Ok(Instant::now())
                    })
                });
                is_locked.recv().unwrap();
                let taken = waiter.write(|_| Ok(Instant::now())).unwrap();
                taken.duration_since(holding.join().unwrap().unwrap())
            })
            .collect();
        delays.sort();
        assert!(delays[7] < Duration::from_millis(40), "{delays:?}");
    }

    #[test]
    fn list_statements_read_the_index_in_order() {
        let (_dir, w) = workspace();
        let db = Ledger::open(&w).unwrap();
        for (sql, values) in [(LIST_ALL, 3), (LIST_OWNED, 4)] {
            let mut q = db.0.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let plan = q
                .query_map(rusqlite::params_from_iter(vec!["1"; values]), |r| {
                    r.get::<_, String>(3)
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
                .join("; ");
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
            assert!(plan.contains("INDEX visibility"), "{plan}");
        }
    }

    #[test]
    fn listing_pages_newest_first_and_keeps_to_the_owner() {
        let (_dir, w) = workspace();
        let mut db = Ledger::open(&w).unwrap();
        for (id, owner) in [("a", "x"), ("b", "y"), ("c", "x"), ("d", "y"), ("e", "x")] {
            add(&mut db, id, owner);
        }
        // A later change to an old request must not move it in the list.
        let mut old = db.read().load("a").unwrap();
        db.write(|tx| tx.save(&mut old, "request.completed", json!({})))
            .unwrap();
        let first = db.read().list("svc", None, i64::MAX, 2).unwrap();
        let rest = db.read().list("svc", None, first[1].0, 10).unwrap();
        assert_eq!(ids(&first), ["e", "d"]);
        assert_eq!(ids(&rest), ["c", "b", "a"]);
        let mine = db.read().list("svc", Some("x"), i64::MAX, 2).unwrap();
        let more = db.read().list("svc", Some("x"), mine[1].0, 10).unwrap();
        assert_eq!(ids(&mine), ["e", "c"]);
        assert_eq!(ids(&more), ["a"]);
        assert!(
            db.read()
                .list("svc", Some("z"), i64::MAX, 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn old_inactive_hooks_lose_secrets_and_future_ledgers_are_not_migrated() {
        let (_dir, w) = workspace();
        let mut db = Ledger::open(&w).unwrap();
        db.write(|tx| {
            tx.put("webhook", "old", &json!({"active":false,"secret":"old"}))?;
            tx.put(
                "webhook",
                "current",
                &json!({"active":true,"secret":"live"}),
            )
        })
        .unwrap();
        db.0.execute_batch("PRAGMA user_version=4").unwrap();
        drop(db);
        let db = Ledger::open(&w).unwrap();
        assert_eq!(
            db.read().get("webhook", "old").unwrap(),
            Some(json!({"active":false}))
        );
        assert_eq!(
            db.read().get("webhook", "current").unwrap().unwrap()["secret"],
            "live"
        );
        let mut prior = Ledger::open(&w).unwrap();
        db.0.execute_batch("PRAGMA user_version=6").unwrap();
        assert!(
            prior
                .write(|tx| tx.put("webhook", "new", &json!({"active":true})))
                .is_err()
        );
        assert!(db.read().get("webhook", "new").unwrap().is_none());
        let before: i64 =
            db.0.query_row("PRAGMA data_version", [], |r| r.get(0))
                .unwrap();
        assert!(Ledger::open(&w).is_err());
        let after: i64 =
            db.0.query_row("PRAGMA data_version", [], |r| r.get(0))
                .unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn delayed_migration_rechecks_the_version_under_the_writer_lock() {
        let (_dir, w) = workspace();
        let mut delayed = Ledger::open(&w).unwrap();
        let other = Ledger::open(&w).unwrap();
        other.0.execute_batch("PRAGMA user_version=3").unwrap();
        assert_eq!(Ledger::schema_version(&delayed.0).unwrap(), 3);
        // A newer Host finishes between the fast-path check and BEGIN IMMEDIATE.
        other.0.execute_batch("PRAGMA user_version=6").unwrap();
        assert!(Ledger::migrate(&mut delayed.0).is_err());
        let version: u32 = other
            .0
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 6);
    }

    #[test]
    fn failed_migration_never_publishes_an_intermediate_ledger_version() {
        let (_dir, w) = workspace();
        let db = Ledger::open(&w).unwrap();
        db.0.execute_batch(
            r#"DROP INDEX ready_package;
               PRAGMA user_version=3;
               INSERT INTO entries VALUES('webhook','old','{"active":false,"secret":"test"}');
               CREATE TRIGGER fail_cleanup BEFORE UPDATE ON entries
               BEGIN SELECT RAISE(ABORT,'cleanup interrupted'); END;"#,
        )
        .unwrap();
        assert!(Ledger::open(&w).is_err());
        let state = || {
            db.0.query_row(
                "SELECT user_version, EXISTS(SELECT 1 FROM sqlite_master WHERE name='ready_package')
                 FROM pragma_user_version",
                [],
                |row| Ok((row.get::<_, u32>(0)?, row.get::<_, bool>(1)?)),
            ).unwrap()
        };
        assert_eq!(state(), (3, false));
        db.0.execute_batch("DROP TRIGGER fail_cleanup").unwrap();
        Ledger::open(&w).unwrap();
        assert_eq!(state(), (WRITABLE_VERSION, true));
    }

    #[test]
    fn an_older_ledger_gains_the_list_index_and_keeps_its_requests() {
        let (_dir, w) = workspace();
        let mut db = Ledger::open(&w).unwrap();
        add(&mut db, "a", "x");
        db.0.execute_batch("DROP INDEX IF EXISTS visibility_scope; DROP INDEX IF EXISTS ready_package; PRAGMA user_version=2;")
            .unwrap();
        drop(db);
        let db = Ledger::open(&w).unwrap();
        let indexes: u32 =
            db.0.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name='visibility_scope'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(indexes, 1);
        assert!(db.read().runnable(2, "", |_| false).unwrap().is_empty());
        assert_eq!(
            ids(&db.read().list("svc", None, i64::MAX, 10).unwrap()),
            ["a"]
        );
    }
}
