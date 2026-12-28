//! Short transactions in one scope. Handlers and object I/O run outside of them. What each one
//! locks is written down in `service_cluster/locks.rs`.
#[path = "service_cluster/address.rs"]
mod address;
#[path = "service_cluster/bells.rs"]
mod bells;
#[path = "service_cluster/connections.rs"]
mod connections;
#[path = "service_cluster/coordination.rs"]
mod coordination;
#[path = "service_cluster/desk.rs"]
mod desk;
#[path = "service_cluster/durability.rs"]
mod durability;
#[path = "service_cluster/ledger.rs"]
mod ledger;
#[path = "service_cluster/line.rs"]
mod line;
#[path = "service_cluster/link.rs"]
mod link;
#[path = "service_cluster/locks.rs"]
mod locks;
#[path = "service_cluster/registry.rs"]
mod registry;
#[path = "service_cluster/retention.rs"]
mod retention;
#[path = "service_cluster/rounds.rs"]
mod rounds;
#[path = "service_cluster/versions.rs"]
mod versions;
pub use bells::{Rest, SCAN, Watch, stir};
use connections::{Connections, Shared};
pub use desk::{Asked, Position, Search};
use link::{Link, Session};
use locks::{Held, Mode, TOO_NARROW};
pub use retention::Seal;
pub use rounds::Caller;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};
pub use versions::{drift, migrate};

pub type Outcome<T> = Result<T, String>;
/// Without a number from the deployment.
pub const CONNECTIONS: usize = 8;
const WRITING: &str =
    "SET lock_timeout='2s';SET statement_timeout='4s';SET idle_in_transaction_session_timeout='5s'";
/// How long a health check waits while other checks of this process use the connections.
const PROBE: Duration = Duration::from_millis(300);
const PROBING: &str = "SET statement_timeout='600ms';SET lock_timeout='150ms'";
pub struct Store {
    database: String,
    scope: String,
    generation: String,
    /// Transactions that lock the whole scope borrow under this name, one at a time. They wait for
    /// each other here, not in the database.
    alone: String,
    pool: Arc<Shared>,
    guard: Option<durability::Guard>,
    /// The ledger was seen in layout 1. Only an offline script changes that.
    single: AtomicBool,
}
/// Keeps what is known about a database while none of its services is open yet: a pass over many of
/// them asks a server that does not answer only once.
pub struct Hold {
    _shared: Arc<Shared>,
}
pub fn hold(database: &str) -> Hold {
    Hold {
        _shared: connections::shared(database),
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        self.pool.work.leave();
    }
}
pub struct Tx<'a> {
    db: Link<'a>,
    scope: &'a str,
    pub now: u64,
    mode: Mode,
    ledger: Option<ledger::Window>,
    held: Held,
    /// The request this transaction decides about. Records that belong to it name it.
    about: Option<String>,
    /// Written and numbered by the last statement before the commit.
    events: Vec<Value>,
    /// Who has to learn about this transaction once it is committed.
    told: BTreeSet<String>,
}
fn error(e: postgres::Error) -> String {
    if let Some(d) = e.as_db_error() {
        eprintln!("runtime SQL {}", d.code().code())
    }
    match e.code().map(|c| c.code()) {
        Some("40001" | "40P01") => "transaction_rolled_back",
        // The value itself cannot be stored, for example a NUL character.
        Some(state) if state.starts_with("22") => "invalid_data",
        _ => "runtime_storage",
    }
    .into()
}

impl Store {
    pub fn open(
        database: String,
        scope: String,
        generation: String,
        initialize: bool,
    ) -> Outcome<Self> {
        let store = Self::open_guarded(database, scope, generation, initialize, &Value::Null)?;
        store.allow_connections(CONNECTIONS, 1);
        Ok(store)
    }
    pub fn open_guarded(
        database: String,
        scope: String,
        generation: String,
        initialize: bool,
        policy: &Value,
    ) -> Outcome<Self> {
        let guard = durability::Guard::parse(policy)?;
        let pool = connections::shared(&database);
        pool.work.join();
        let store = Self {
            alone: format!("{scope} alone"),
            database,
            scope,
            generation,
            pool,
            guard,
            single: Default::default(),
        };
        store.prepare(initialize)?;
        store.write(|_| Ok(()))?;
        Ok(store)
    }
    fn prepare(&self, initialize: bool) -> Outcome<()> {
        let mut lent = self.lend(&self.pool.work, &self.alone, 1)?;
        let db = lent.session()?.client();
        if let Some(strict) = &self.guard {
            strict.check(db)?;
        }
        if initialize {
            // A service that runs already is only warned.
            if address::Address::parse(&self.database)?.exposed() && !self.known(db)? {
                return Err("plain_database".into());
            }
            versions::upgrade(db, &[], true)?;
            db.execute(
                "INSERT INTO runtime_authority(scope,generation) VALUES ($1,$2)
                 ON CONFLICT DO NOTHING",
                &[&self.scope, &self.generation],
            )
            .map_err(error)?;
        }
        versions::check(db)?;
        let known = db
            .query_opt(
                "SELECT generation=$2 FROM runtime_authority WHERE scope=$1",
                &[&self.scope, &self.generation],
            )
            .map_err(error)?;
        if known.is_some_and(|row| !row.get::<_, bool>(0)) {
            return Err("generation_replaced".into());
        }
        Ok(())
    }
    fn known(&self, db: &mut postgres::Client) -> Outcome<bool> {
        if versions::found(db)?.is_none() {
            return Ok(false);
        }
        let sql = "SELECT EXISTS(SELECT 1 FROM runtime_authority WHERE scope=$1)";
        let row = db.query_one(sql, &[&self.scope]).map_err(error)?;
        Ok(row.get(0))
    }
    /// `work`: how many transactions may be open at once. `renewals`: how many leases are kept
    /// at once. Each has a connection, so that a slow renewal costs no other request its lease.
    /// Services of one process in the same database share them, and the largest number counts.
    pub fn allow_connections(&self, work: usize, renewals: usize) {
        self.pool.work.allow(work);
        self.pool.renewals.allow(renewals);
    }

    /// Has the whole scope for itself.
    pub fn write<T>(&self, action: impl FnOnce(&mut Tx<'_>) -> Outcome<T>) -> Outcome<T> {
        self.transact(&self.pool.work, Mode::Alone, None, action)
    }
    /// Runs together with others and locks what it decides about.
    pub fn shared<T>(&self, action: impl FnOnce(&mut Tx<'_>) -> Outcome<T>) -> Outcome<T> {
        self.transact(&self.pool.work, Mode::Shared, None, action)
    }
    /// Like `shared`, for transactions that take one of a limited number of places. Close to the
    /// limit the action runs a second time.
    pub fn limited<T>(&self, action: impl Fn(&mut Tx<'_>) -> Outcome<T>) -> Outcome<T> {
        match self.shared(&action) {
            Err(code) if code == TOO_NARROW => self.shared(|t| {
                t.held.strict = true;
                action(t)
            }),
            done => done,
        }
    }
    /// Reads one snapshot and locks nothing. If the action finds something to write after all, it
    /// runs again with locks.
    pub fn read<T>(&self, action: impl Fn(&mut Tx<'_>) -> Outcome<T>) -> Outcome<T> {
        match self.transact(&self.pool.work, Mode::Look, None, &action) {
            Err(code) if code == TOO_NARROW => self.shared(action),
            done => done,
        }
    }
    /// Keeps the lease of one request.
    pub fn renewal<T>(&self, action: impl FnOnce(&mut Tx<'_>) -> Outcome<T>) -> Outcome<T> {
        self.transact(&self.pool.renewals, Mode::Shared, None, action)
    }
    /// A command on the ledger. In layout 2 it locks its request and the keys it names. Without
    /// such a list, and in layout 1, it has the scope for itself.
    pub fn transaction<T>(
        &self,
        key: &str,
        actor: &Value,
        body: &Value,
        action: impl Fn(&mut Tx<'_>) -> Outcome<T>,
    ) -> Outcome<T> {
        if !self.single.load(Relaxed)
            && let Some(named) = ledger::Selection::command(key, actor, body)
        {
            let connections = if body["op"] == "renew" {
                &self.pool.renewals
            } else {
                &self.pool.work
            };
            match self.transact(connections, Mode::Shared, Some(named), &action) {
                Err(code) if code == TOO_NARROW => self.single.store(true, Relaxed),
                done => return done,
            }
        }
        self.write(action)
    }
    /// Separate, bounded admission probes. Long synchronous WAL waits fail
    /// readiness even if the primary itself still responds to SELECT.
    pub fn ready(&self) -> Outcome<()> {
        let mut probe = self
            .pool
            .probes
            .lend(&self.database, &self.scope, usize::MAX, Some(PROBE))
            .map_err(|code| match code.as_str() {
                "writer_unavailable" => "probe_busy".into(),
                _ => code,
            })?;
        let client = probe.session()?.client();
        if let Some(strict) = &self.guard {
            strict.check(client)?;
        }
        let ok: bool = client
            .query_one(
                "SELECT NOT pg_is_in_recovery()
           AND current_setting('transaction_read_only')='off'
           AND has_column_privilege('runtime_authority','cursor','UPDATE')
           AND EXISTS (SELECT 1 FROM runtime_authority WHERE scope=$1 AND generation=$2 AND enabled)
           AND NOT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname=current_database()
               AND wait_event='SyncRep' AND query_start<clock_timestamp()-interval '2 seconds')",
                &[&self.scope, &self.generation],
            )
            .map_err(error)?
            .get(0);
        if !ok {
            return Err("authority_closed".into());
        }
        if let Some(strict) = &self.guard {
            strict.confirm(client)?;
        }
        Ok(())
    }
    /// A backend can remain inside COMMIT while waiting for synchronous replication. Never queue
    /// unbounded callers behind that connection, nor behind another service of this process.
    fn lend<'a>(
        &self,
        connections: &'a Connections,
        borrower: &str,
        most: usize,
    ) -> Outcome<connections::Lent<'a>> {
        let patience = match &self.guard {
            Some(_) => Some(Duration::from_millis(750)),
            None if self.pool.work.several() => Some(Duration::from_secs(5)),
            None => None,
        };
        connections.lend(&self.database, borrower, most, patience)
    }
    /// A connection that broke while it was at rest is replaced by another one. That is safe for
    /// as long as the transaction has only passed the gate, which writes nothing.
    fn transact<T>(
        &self,
        connections: &Connections,
        mode: Mode,
        named: Option<ledger::Selection>,
        action: impl FnOnce(&mut Tx<'_>) -> Outcome<T>,
    ) -> Outcome<T> {
        let mut work = Some((named, action));
        loop {
            let mut lent = if mode == Mode::Alone {
                self.lend(connections, &self.alone, 1)?
            } else {
                self.lend(connections, &self.scope, usize::MAX)?
            };
            let done = self.run(lent.session()?, mode, &mut work);
            if done.is_ok() || work.is_none() || !lent.stale() {
                return done;
            }
        }
    }
    /// Takes `work` once the transaction is open and past the gate.
    fn run<T>(
        &self,
        session: &mut Session,
        mode: Mode,
        work: &mut Option<(
            Option<ledger::Selection>,
            impl FnOnce(&mut Tx<'_>) -> Outcome<T>,
        )>,
    ) -> Outcome<T> {
        let out = {
            let db = session.begin(mode == Mode::Look).map_err(error)?;
            let mut tx = self.enter(db, mode)?;
            let (named, action) = work.take().ok_or("no_connection")?;
            if let Some(named) = named {
                tx.narrow(named)?;
            }
            let out = action(&mut tx)?;
            let told = std::mem::take(&mut tx.told);
            let ended = tx.commit();
            if ended.is_ok() || ended == Err("commit_unknown".into()) {
                self.ring(told);
            }
            ended?;
            out
        };
        if let Some(strict) = &self.guard {
            strict.confirm(session.client())?;
        }
        Ok(out)
    }
    /// The gate and the fence of the writer come before every other lock.
    fn enter<'a>(&'a self, mut db: Link<'a>, mode: Mode) -> Outcome<Tx<'a>> {
        if let Some(strict) = &self.guard {
            strict.check(&mut db.db)?;
        }
        let (scope, generation) = (&self.scope, &self.generation);
        let row = if mode == Mode::Look {
            db.query_opt(
                "SELECT ledger_format::int,runtime_clock() FROM runtime_authority
                 WHERE scope=$1 AND generation=$2 AND enabled",
                &[scope, generation],
            )
        } else {
            db.query_opt(
                "SELECT format,clock FROM runtime_enter($1,$2,$3)",
                &[scope, generation, &(mode == Mode::Alone)],
            )
        }
        .map_err(error)?
        .ok_or("authority_closed")?;
        let format: i32 = row.get(0);
        if format == 0 {
            return Err("invalid_writer_index".into());
        }
        if !(1..=2).contains(&format) {
            return Err("unknown_ledger_format".into());
        }
        if mode != Mode::Look
            && let Some(strict) = &self.guard
        {
            // Clear the transaction's cached pg_stat snapshot after waiting for locks.
            db.batch_execute("SELECT pg_stat_clear_snapshot()")
                .map_err(error)?;
            strict.check(&mut db.db)?;
        }
        Ok(Tx {
            db,
            scope,
            now: row.get::<_, i64>(1) as u64,
            mode,
            ledger: (format == 2).then(ledger::Window::default),
            held: Held::default(),
            about: None,
            events: vec![],
            told: BTreeSet::new(),
        })
    }
}
impl<'a> Tx<'a> {
    fn narrow(&mut self, mut named: ledger::Selection) -> Outcome<()> {
        if self.ledger.is_none() {
            return Err(TOO_NARROW.into());
        }
        self.take("request", named.request())?;
        self.lock_ledger(true)?;
        named.lock(&mut self.db, self.scope)?;
        if let Some(window) = &mut self.ledger {
            window.subset = Some(named);
        }
        Ok(())
    }
    fn publish(&mut self) -> Outcome<()> {
        if self.events.is_empty() {
            return Ok(());
        }
        let events = Value::Array(std::mem::take(&mut self.events));
        self.db
            .query_one("SELECT runtime_publish($1,$2)", &[&self.scope, &events])
            .map_err(error)
            .map(drop)
    }
    fn commit(mut self) -> Outcome<()> {
        self.publish()?;
        self.db.db.commit().map_err(|e| {
            if e.as_db_error().is_none() {
                String::from("commit_unknown")
            } else {
                error(e)
            }
        })
    }

    /// Discard a rejected handler step before persisting its failure. A
    /// savepoint failure itself aborts the entire enclosing transaction.
    pub fn attempt<T, E>(
        &mut self,
        action: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Outcome<Result<T, E>> {
        self.db
            .batch_execute("SAVEPOINT runtime_step")
            .map_err(error)?;
        let (held, events) = (self.held.mark(), self.events.len());
        let result = action(self);
        if result.is_err() {
            self.held.back(held);
            self.events.truncate(events);
            if let Some(window) = &mut self.ledger {
                window.loaded = None;
            }
            self.db
                .batch_execute("ROLLBACK TO SAVEPOINT runtime_step")
                .map_err(error)?;
        }
        self.db
            .batch_execute("RELEASE SAVEPOINT runtime_step")
            .map_err(error)?;
        Ok(result)
    }

    /// Reads a record. A shared transaction locks it first, unless it holds it already or the
    /// record needs no lock of its own.
    pub fn get(&mut self, kind: &str, key: &str) -> Outcome<Value> {
        if kind == "request" {
            self.about.get_or_insert_with(|| key.to_owned());
        }
        let open = self.open(kind, key);
        if kind == "meta" && key == "transactions" && self.ledger.is_some() {
            if open {
                self.lock_ledger(false)?;
            }
            let window = self.ledger.as_mut().ok_or("missing_ledger_read")?;
            return window.load(&mut self.db, self.scope);
        }
        if open {
            self.take(kind, key)
        } else {
            self.peek(kind, key)
        }
    }
    /// Reads a record as it was last committed, without a lock.
    pub fn peek(&mut self, kind: &str, key: &str) -> Outcome<Value> {
        Ok(self
            .db
            .query_opt(
                "SELECT body FROM runtime_record WHERE scope=$1 AND kind=$2 AND key=$3",
                &[&self.scope, &kind, &key],
            )
            .map_err(error)?
            .map_or(Value::Null, |r| r.get(0)))
    }
    pub fn put(&mut self, kind: &str, key: &str, value: &Value, due: Option<u64>) -> Outcome<()> {
        if self.mode == Mode::Look {
            return Err(TOO_NARROW.into());
        }
        if kind == "meta"
            && key == "transactions"
            && let Some(w) = &mut self.ledger
        {
            return w.save(&mut self.db, self.scope, value);
        }
        let soon = self.now + SCAN.as_millis() as u64;
        if due.is_some_and(|due| due <= soon) {
            self.tell(kind);
        }
        if kind == "access" {
            // Whoever lost a right stops reading events.
            self.tell("event");
        }
        let request = retention::LINKED
            .contains(&kind)
            .then_some(self.about.as_ref())
            .flatten();
        let new = self.open(kind, key);
        let conflict = if new {
            // Nobody read it, so it has to be a new one.
            "NOTHING"
        } else {
            "UPDATE SET body=excluded.body,due=excluded.due"
        };
        let written = self
            .db
            .execute(
                &format!(
                    "INSERT INTO runtime_record(scope,kind,key,body,due,request) VALUES ($1,$2,$3,$4,$5,$6)
                     ON CONFLICT(scope,kind,key) DO {conflict}"
                ),
                &[&self.scope, &kind, &key, &value, &due.map(|n| n as i64), &request],
            )
            .map_err(error)?;
        if new {
            debug_assert!(written == 1, "{kind}/{key} is written without its lock");
            if written == 0 {
                return Err("transaction_rolled_back".into());
            }
            self.created(kind, key);
        }
        Ok(())
    }
    fn tell(&mut self, kind: &str) {
        self.told.insert(bells::name(self.scope, kind));
    }
    pub fn count(&mut self, kind: &str) -> Outcome<i64> {
        Ok(self.db.query_one("SELECT count(*) FROM runtime_record WHERE scope=$1 AND kind=$2 AND due IS NOT NULL",&[&self.scope,&kind]).map_err(error)?.get(0))
    }
    /// Like every query of the health report and of a claim, reads only what is still open: an
    /// index or a counter stands between it and the history.
    pub fn health(&mut self) -> Outcome<Value> {
        self.db.query_one(
            "SELECT jsonb_build_object(
             'queued',count(*) FILTER (WHERE due IS NOT NULL AND body->>'status'='queued'),
             'running',count(*) FILTER (WHERE due IS NOT NULL AND body->>'status'='running'),
             'expired',count(*) FILTER (WHERE due IS NOT NULL AND body->>'status'='running' AND (body->>'until')::bigint <= $2),
             'blocked',count(*) FILTER (WHERE body->>'status'='blocked'),
             'pending_archive',(SELECT count(*) FROM runtime_record WHERE scope=$1 AND kind='archive' AND due IS NOT NULL),
             'oldest_archive_ms',(SELECT coalesce($2-min(due),0) FROM runtime_record WHERE scope=$1 AND kind='archive' AND due <= $2),
             'gc',(SELECT count(*) FROM runtime_record WHERE scope=$1 AND kind='object.gc' AND due IS NOT NULL))
             FROM runtime_record WHERE scope=$1 AND kind='request'
             AND body->>'status' NOT IN ('cancelled','completed','failed')",
            &[&self.scope, &(self.now as i64)]
        ).map_err(error).map(|r| r.get(0))
    }
    pub fn active_requests(&mut self) -> Outcome<i64> {
        self.db
            .query_one(
                "SELECT count(*) FROM runtime_record WHERE scope=$1 AND kind='request'
          AND body->>'status' NOT IN ('cancelled','completed','failed')",
                &[&self.scope],
            )
            .map_err(error)
            .map(|r| r.get(0))
    }
    /// Repair the index only; never synthesize a wake for a suspended request.
    /// Only a trusted runtime checkpoint contains scheduled_for. Has its own transaction,
    /// because the row locks it takes have no place in the order of the others.
    pub fn repair_ready(&mut self) -> Outcome<()> {
        self.db
            .execute(
                "WITH missing AS (
          SELECT key, (body->>'scheduled_for')::bigint expected FROM runtime_record
          WHERE scope=$1 AND kind='request' AND due IS NULL AND body->>'scheduled_for' IS NOT NULL
          AND body->>'status' IN ('running','queued') ORDER BY key LIMIT 32 FOR UPDATE SKIP LOCKED)
          UPDATE runtime_record r SET due=m.expected FROM missing m
          WHERE r.scope=$1 AND r.kind='request' AND r.key=m.key AND r.due IS NULL",
                &[&self.scope],
            )
            .map_err(error)?;
        Ok(())
    }
    /// Whether one more request may run. The place is kept until the commit.
    pub fn has_slot(&mut self, maximum: i64) -> Outcome<bool> {
        self.room("claim", maximum, |t| {
            t.db.query_one("SELECT runtime_busy($1)", &[&t.scope])
                .map_err(error)
                .map(|r| r.get(0))
        })
    }
    /// Whether one more request may be accepted.
    pub fn has_queue(&mut self, maximum: i64) -> Outcome<bool> {
        self.room("accept", maximum, Self::active_requests)
    }
    /// The first request that is due and that nobody else decides about right now. Filters by
    /// release, so that incompatible pools cannot starve each other. `grace` leaves a request to
    /// its last node for a while. Also says whether a wake has to be repaired.
    pub fn claimable(
        &mut self,
        releases: Option<&[String]>,
        node: &str,
        host: &str,
        grace: i64,
    ) -> Outcome<(Option<Value>, bool)> {
        let row = self
            .db
            .query_one(
                "SELECT body,clock,missing FROM runtime_claimable($1,$2,$3,$4,$5)",
                &[&self.scope, &releases, &node, &host, &grace],
            )
            .map_err(error)?;
        self.now = row.get::<_, i64>(1) as u64;
        let found: Option<Value> = row.get(0);
        if let Some(id) = found.as_ref().and_then(|r| r["id"].as_str()) {
            self.hold("request", id);
        }
        Ok((found, row.get(2)))
    }
    pub fn ready(&mut self, kind: &str) -> Outcome<Vec<Value>> {
        Ok(self.db.query("SELECT body FROM runtime_record WHERE scope=$1 AND kind=$2 AND due <= $3 ORDER BY due,key LIMIT 32",&[&self.scope,&kind,&(self.now as i64)]).map_err(error)?.into_iter().map(|r|r.get(0)).collect())
    }
    /// The oldest job that does not need one of the `busy` lanes, so that a slow target only
    /// holds up its own. Its key is a request, which this transaction holds from now on.
    pub fn ready_outside(&mut self, kind: &str, busy: &[String]) -> Outcome<Option<Value>> {
        let row = self
            .db
            .query_opt(
                "SELECT body,clock FROM runtime_job($1,$2,$3)",
                &[&self.scope, &kind, &busy],
            )
            .map_err(error)?;
        let Some(row) = row else { return Ok(None) };
        let job: Value = row.get(0);
        self.now = row.get::<_, i64>(1) as u64;
        self.hold("request", job["id"].as_str().ok_or("missing_request")?);
        Ok(Some(job))
    }
    /// The event gets its cursor when the transaction commits.
    pub fn event(&mut self, r: &mut Value, kind: &str) -> Outcome<Value> {
        if self.mode == Mode::Look {
            return Err(TOO_NARROW.into());
        }
        let id = r["id"].as_str().ok_or("missing_request")?.to_owned();
        let revision = r["revision"].as_i64().unwrap_or_default() + 1;
        r["revision"] = json!(revision);
        let event = json!({"request_id":id,"cursor":null,"revision":revision,"seq":revision,"time_ms":self.now,"type":kind,"status":r["status"],"role":r["round"]["role"],"release_id":r["release_id"],"step":r["step"],"node":r["node"],"epoch":r["epoch"],"code":r["error"]["code"]});
        self.tell("event");
        self.events.push(json!({"event":event,"checkpoint":r}));
        Ok(event)
    }
    /// With their checkpoints events are large, so a full page holds few.
    pub fn history(&mut self, id: &str, after: i64, full: bool) -> Outcome<Vec<Value>> {
        let (columns, page) = if full {
            ("event,checkpoint FROM runtime_history", 16)
        } else {
            ("event,NULL::jsonb FROM runtime_events", 256)
        };
        self.db.query(&format!("SELECT {columns} WHERE scope=$1 AND request_id=$2 AND revision>$3 ORDER BY revision LIMIT {page}"),&[&self.scope,&id,&after]).map_err(error)?
            .into_iter().map(|r| {let mut v:Value=r.get(0);if full{v["checkpoint"]=r.get(1)} Ok(v)}).collect()
    }
    /// Scan by committed scope cursor, including invisible entries in the
    /// watermark. Return one visible event per SDK page, since the published
    /// iterator exposes the page cursor with each individual delivery.
    pub fn feed(&mut self, after: i64, owner: Option<&str>) -> Outcome<(i64, Option<Value>)> {
        // Keep the public cursor JS-safe. A verified offline rotation always
        // appends one retained generation. Never accept an old numeric offset
        // as the same location in a newly activated database.
        const STRIDE: i64 = 1 << 36;
        let row = self.db.query_one(
            "SELECT cursor, (SELECT count(*) FROM runtime_record WHERE kind='retired_generation' AND scope=$1)
             FROM runtime_authority WHERE scope=$1", &[&self.scope]).map_err(error)?;
        let last: i64 = row.get(0);
        let generation: i64 = row.get(1);
        if generation >= (1 << 17) || last >= STRIDE {
            return Err("cursor_capacity".into());
        }
        let through = self.compacted_through()?;
        if after < 0
            || (after != 0 && after / STRIDE != generation)
            || after % STRIDE > last
            || (after != 0 && after % STRIDE < through)
        {
            return Err("resync_required".into());
        }
        let offset = generation * STRIDE;
        // Whoever begins, begins where nothing is missing.
        let after = (after % STRIDE).max(through);
        let mut next = after;
        for row in self
            .db
            .query(
                "SELECT cursor, CASE WHEN $3::text IS NULL OR coalesce(owner,checkpoint->>'owner')=$3
                     THEN event ELSE NULL END
                 FROM runtime_events WHERE scope=$1 AND cursor>$2 ORDER BY cursor LIMIT 256",
                &[&self.scope, &after, &owner],
            )
            .map_err(error)?
        {
            next = row.get(0);
            if let Some(item) = row.get(1) {
                return Ok((offset + next, Some(item)));
            }
        }
        Ok((offset + next, None))
    }
}

/// Content-addressed S3 objects. Credentials travel over stdin,
/// never in arguments, named files or logs. Loopback or HTTPS only.
pub struct Objects {
    prefix: String,
    credentials: String,
}
impl Objects {
    pub fn new(bucket: &str, access: &str, secret: &str, scope: &str) -> Outcome<Self> {
        let url = url::Url::parse(bucket).map_err(|_| "invalid_bucket")?;
        if !(url.scheme() == "https"
            || (url.scheme() == "http" && url.host_str() == Some("127.0.0.1")))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || [access, secret].iter().any(|s| {
                s.is_empty()
                    || s.bytes()
                        .any(|b| !b.is_ascii_graphic() || matches!(b, b'"' | b'\\' | b':'))
            })
        {
            return Err("invalid_object_config".into());
        }
        let credentials = format!("user = \"{access}:{secret}\"\n");
        Ok(Self {
            prefix: format!("{}/{}", bucket.trim_end_matches('/'), scope),
            credentials,
        })
    }
    fn call(&self, key: &str, put: Option<&[u8]>, delete: bool) -> Outcome<Vec<u8>> {
        use std::io::Write;
        if key.len() != 64 || !key.bytes().all(|x| x.is_ascii_hexdigit()) {
            return Err("invalid_digest".into());
        }
        let mut cmd = std::process::Command::new("curl");
        cmd.args([
            "-q",
            "-fs",
            "--max-time",
            "30",
            "--max-filesize",
            "67108864",
            "--config",
        ])
        .arg("-")
        .args(["--aws-sigv4", "aws:amz:us-east-1:s3"]);
        let mut config = tempfile::tempfile().map_err(|_| "object_io")?;
        config
            .write_all(self.credentials.as_bytes())
            .map_err(|_| "object_io")?;
        std::io::Seek::rewind(&mut config).map_err(|_| "object_io")?;
        cmd.stdin(config).arg("--globoff");
        let mut file = tempfile::NamedTempFile::new().map_err(|_| "object_io")?;
        if delete {
            cmd.args(["--request", "DELETE"]);
        } else if let Some(data) = put {
            file.write_all(data).map_err(|_| "object_io")?;
            cmd.args(["--header", "If-None-Match: *", "--upload-file"])
                .arg(file.path());
        }
        let result = cmd
            .arg(format!("{}/{key}", self.prefix))
            .output()
            .map_err(|_| "object_io")?;
        if result.status.success() {
            Ok(result.stdout)
        } else {
            Err("object_unavailable".into())
        }
    }
    /// The address identifies the exact generation; the digest verifies its contents.
    pub fn seal(&self, address: &str, data: &[u8]) -> Outcome<()> {
        let digest = devdesk_domain::MaterialRef::digest(data);
        if data.len() > 67108864 {
            return Err("object_limit".into());
        }
        // Conditional PUT may fail on replay or the acknowledgement can be
        // lost. Only a verified read of the exact object proves success.
        let attempt = self.call(address, Some(data), false);
        if let Err(read) = self.read(address, &digest) {
            return Err(attempt.err().unwrap_or(read));
        }
        Ok(())
    }
    pub fn delete_generation(&self, address: &str) -> Outcome<()> {
        self.call(address, None, true).map(|_| ())
    }
    pub fn read(&self, address: &str, key: &str) -> Outcome<Vec<u8>> {
        let data = self.call(address, None, false)?;
        if devdesk_domain::MaterialRef::digest(&data) != key {
            return Err("object_corrupt".into());
        }
        Ok(data)
    }
}
