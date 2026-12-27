//! Short per-conflict-domain transactions. Handlers and object I/O run outside these locks.
#[path = "service_cluster/coordination.rs"]
mod coordination;
#[path = "service_cluster/durability.rs"]
mod durability;
#[path = "service_cluster/ledger.rs"]
mod ledger;
type Slot = Mutex<Option<Client>>;
use postgres::{Client, NoTls, Transaction};
use serde_json::{Value, json};
use std::sync::Mutex;

pub type Outcome<T> = Result<T, String>;
pub struct Store {
    database: String,
    scope: String,
    generation: String,
    connection: Slot,
    probes: [Slot; 2],
    commands: [Slot; 4],
    heartbeat: Slot,
    guard: Option<durability::Guard>,
}
pub struct Tx<'a> {
    db: Transaction<'a>,
    scope: &'a str,
    pub now: u64,
    ledger: Option<ledger::Window>,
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
        Self::open_guarded(database, scope, generation, initialize, &Value::Null)
    }
    pub fn open_guarded(
        database: String,
        scope: String,
        generation: String,
        initialize: bool,
        policy: &Value,
    ) -> Outcome<Self> {
        let guard = durability::Guard::parse(policy)?;
        let mut c = Client::connect(&database, NoTls).map_err(error)?;
        if let Some(strict) = &guard {
            strict.check(&mut c)?;
        }
        if initialize {
            let mut t = c.transaction().map_err(error)?;
            t.batch_execute("SELECT pg_advisory_xact_lock(46475228)")
                .map_err(error)?;
            t.batch_execute(include_str!("../../../../sql/runtime/001.sql"))
                .map_err(error)?;
            t.execute("INSERT INTO runtime_authority(scope,generation) VALUES ($1,$2) ON CONFLICT DO NOTHING",&[&scope,&generation]).map_err(error)?;
            t.commit().map_err(error)?;
        }
        let store = Self {
            database,
            scope,
            generation,
            connection: Mutex::new(Some(c)),
            probes: Default::default(),
            commands: Default::default(),
            heartbeat: Default::default(),
            guard,
        };
        store.write(|_| Ok(()))?;
        Ok(store)
    }

    pub fn write<T>(&self, action: impl FnOnce(&mut Tx<'_>) -> Outcome<T>) -> Outcome<T> {
        self.transact(&self.connection, None, action)
    }
    pub fn renewal<T>(
        &self,
        key: &str,
        action: impl FnOnce(&mut Tx<'_>) -> Outcome<T>,
    ) -> Outcome<T> {
        self.transact(
            &self.heartbeat,
            Some(ledger::Selection::heartbeat(key)),
            action,
        )
    }
    pub fn transaction<T>(
        &self,
        key: &str,
        actor: &Value,
        body: &Value,
        action: impl FnOnce(&mut Tx<'_>) -> Outcome<T>,
    ) -> Outcome<T> {
        if body["op"] == "renew" {
            return self.renewal(key, action);
        }
        let footprint = ledger::Selection::command(key, actor, body);
        let index = key
            .bytes()
            .fold(0usize, |a, b| a.wrapping_mul(33).wrapping_add(b as usize))
            % self.commands.len();
        self.transact(&self.commands[index], footprint, action)
    }
    fn client<'a>(&self, guard: &'a mut Option<Client>) -> Outcome<&'a mut Client> {
        if guard.as_ref().is_none_or(Client::is_closed) {
            let mut cfg = self.database.parse::<postgres::Config>().map_err(error)?;
            cfg.connect_timeout(std::time::Duration::from_secs(2));
            *guard = Some(cfg.connect(NoTls).map_err(error)?);
        }
        guard.as_mut().ok_or("no_connection".into())
    }
    /// Separate, bounded admission probes. Long synchronous WAL waits fail
    /// readiness even if the primary itself still responds to SELECT.
    pub fn ready(&self) -> Outcome<()> {
        let mut slot = self
            .probes
            .iter()
            .find_map(|s| s.try_lock().ok())
            .ok_or("probe_busy")?;
        let client = self.client(&mut slot)?;
        client
            .batch_execute("SET statement_timeout='600ms';SET lock_timeout='150ms'")
            .map_err(error)?;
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
    fn transact<T>(
        &self,
        slot: &Slot,
        mut subset: Option<ledger::Selection>,
        action: impl FnOnce(&mut Tx<'_>) -> Outcome<T>,
    ) -> Outcome<T> {
        // A backend can remain inside COMMIT while waiting for synchronous
        // replication. Never queue unbounded callers behind that connection.
        let mut guard = if self.guard.is_some() {
            let start = std::time::Instant::now();
            loop {
                match slot.try_lock() {
                    Ok(g) => break g,
                    Err(std::sync::TryLockError::Poisoned(_)) => {
                        return Err("connection_poisoned".into());
                    }
                    Err(_) if start.elapsed().as_millis() > 750 => {
                        return Err("writer_unavailable".into());
                    }
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
                }
            }
        } else {
            slot.lock().map_err(|_| "connection_poisoned")?
        };
        let client = self.client(&mut guard)?;
        let out = {
            let mut db = client.transaction().map_err(error)?;
            db.batch_execute("SET LOCAL lock_timeout='2s';SET LOCAL statement_timeout='4s';SET LOCAL idle_in_transaction_session_timeout='5s'").map_err(error)?;
            if let Some(strict) = &self.guard {
                strict.check(&mut db)?;
            }
            let shared = if subset.is_some() {
                db.query_opt("SELECT 1 FROM runtime_authority a WHERE scope=$1 AND generation=$2 AND enabled
              AND to_jsonb(a)->>'ledger_format'='2'
              AND EXISTS (SELECT 1 FROM pg_index WHERE indexrelid=to_regclass('runtime_writer_key') AND indisvalid AND indisunique)
              FOR KEY SHARE OF a", &[&self.scope,&self.generation]).map_err(error)?.is_some()
            } else {
                false
            };
            let format = if shared {
                // KEY SHARE fences generation changes only with the exact
                // non-partial composite key. Its name alone proves nothing.
                if !db
                    .query_one("SELECT runtime_valid_writer()", &[])
                    .map_err(error)?
                    .get::<_, bool>(0)
                {
                    return Err("invalid_writer_index".into());
                }
                if let Some(p) = &mut subset {
                    p.lock(&mut db, &self.scope)?;
                }
                2
            } else {
                subset = None;
                db.query_opt(
                    "SELECT coalesce((to_jsonb(a)->>'ledger_format')::int,1) FROM runtime_authority a
                     WHERE scope=$1 AND generation=$2 AND enabled FOR UPDATE",
                    &[&self.scope, &self.generation],
                )
                .map_err(error)?
                .ok_or("authority_closed")?
                .get::<_, i32>(0)
            };
            if !(1..=2).contains(&format) {
                return Err("unknown_ledger_format".into());
            }
            if let Some(strict) = &self.guard {
                // Clear the transaction's cached pg_stat snapshot after waiting for locks.
                db.batch_execute("SELECT pg_stat_clear_snapshot()")
                    .map_err(error)?;
                strict.check(&mut db)?;
            }
            let now = db
                .query_one(
                    "SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint",
                    &[],
                )
                .map_err(error)?
                .get::<_, i64>(0) as u64;
            let mut tx = Tx::locked(db, &self.scope, now, format);
            if let Some(window) = &mut tx.ledger {
                window.subset = subset;
            }
            let out = action(&mut tx)?;
            tx.db.commit().map_err(|e| {
                if e.as_db_error().is_none() {
                    String::from("commit_unknown")
                } else {
                    error(e)
                }
            })?;
            out
        };
        if let Some(strict) = &self.guard {
            strict.confirm(client)?;
        }
        Ok(out)
    }
}
impl<'a> Tx<'a> {
    fn locked(db: Transaction<'a>, scope: &'a str, now: u64, format: i32) -> Self {
        Self {
            db,
            scope,
            now,
            ledger: (format == 2).then(ledger::Window::default),
        }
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
        let result = action(self);
        if result.is_err() {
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

    pub fn get(&mut self, kind: &str, key: &str) -> Outcome<Value> {
        if kind == "meta"
            && key == "transactions"
            && let Some(w) = &mut self.ledger
        {
            return w.load(&mut self.db, self.scope);
        }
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
        if kind == "meta"
            && key == "transactions"
            && let Some(w) = &mut self.ledger
        {
            return w.save(&mut self.db, self.scope, value);
        }
        self.db
            .execute(
                "INSERT INTO runtime_record(scope,kind,key,body,due) VALUES ($1,$2,$3,$4,$5)
        ON CONFLICT(scope,kind,key) DO UPDATE SET body=excluded.body,due=excluded.due",
                &[&self.scope, &kind, &key, &value, &due.map(|n| n as i64)],
            )
            .map_err(error)?;
        Ok(())
    }
    pub fn count(&mut self, kind: &str) -> Outcome<i64> {
        Ok(self.db.query_one("SELECT count(*) FROM runtime_record WHERE scope=$1 AND kind=$2 AND due IS NOT NULL",&[&self.scope,&kind]).map_err(error)?.get(0))
    }
    pub fn health(&mut self) -> Outcome<Value> {
        self.db.query_one(
            "SELECT jsonb_build_object(
             'queued',count(*) FILTER (WHERE kind='request' AND body->>'status'='queued'),
             'running',count(*) FILTER (WHERE kind='request' AND body->>'status'='running'),
             'expired',count(*) FILTER (WHERE kind='request' AND body->>'status'='running' AND (body->>'until')::bigint <= $2),
             'blocked',count(*) FILTER (WHERE kind='request' AND body->>'status'='blocked'),
             'pending_archive',count(*) FILTER (WHERE kind='archive' AND due IS NOT NULL),
             'oldest_archive_ms',COALESCE($2-min(due) FILTER (WHERE kind='archive' AND due <= $2),0),
             'gc',count(*) FILTER (WHERE kind='object.gc' AND due IS NOT NULL))
             FROM runtime_record WHERE scope=$1 AND (due IS NOT NULL OR (kind='request' AND body->>'status'='blocked'))",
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
    /// Only a trusted runtime checkpoint contains scheduled_for.
    pub fn repair_ready(&mut self) -> Outcome<()> {
        self.db
            .execute(
                "WITH missing AS (
          SELECT key, (body->>'scheduled_for')::bigint expected FROM runtime_record
          WHERE scope=$1 AND kind='request' AND due IS NULL AND body->>'scheduled_for' IS NOT NULL
          AND body->>'status' IN ('running','queued') ORDER BY key LIMIT 32)
          UPDATE runtime_record r SET due=m.expected FROM missing m
          WHERE r.scope=$1 AND r.kind='request' AND r.key=m.key AND r.due IS NULL",
                &[&self.scope],
            )
            .map_err(error)?;
        Ok(())
    }
    pub fn has_slot(&mut self, maximum: i64) -> Outcome<bool> {
        self.db
            .query_one(
                "SELECT count(*) < $3 FROM runtime_record WHERE scope=$1 AND kind='request'
            AND body->>'status'='running' AND (body->>'until')::bigint>$2",
                &[&self.scope, &(self.now as i64), &maximum],
            )
            .map_err(error)
            .map(|r| r.get(0))
    }
    // Filter before LIMIT so incompatible pools cannot starve each other.
    pub fn claimable(&mut self, releases: Option<&[String]>) -> Outcome<Option<Value>> {
        Ok(self
            .db
            .query_opt(
                "SELECT body FROM runtime_record WHERE scope=$1 AND kind='request'
             AND due <= $2 AND (body->>'status'='queued'
                   OR (body->>'status'='running' AND (body->>'until')::bigint<=$2))
             AND ($3::text[] IS NULL OR body->>'release_id' = ANY($3))
             ORDER BY due,key LIMIT 1",
                &[&self.scope, &(self.now as i64), &releases],
            )
            .map_err(error)?
            .map(|row| row.get(0)))
    }
    pub fn ready(&mut self, kind: &str) -> Outcome<Vec<Value>> {
        Ok(self.db.query("SELECT body FROM runtime_record WHERE scope=$1 AND kind=$2 AND due <= $3 ORDER BY due,key LIMIT 32",&[&self.scope,&kind,&(self.now as i64)]).map_err(error)?.into_iter().map(|r|r.get(0)).collect())
    }
    /// The oldest job that does not need one of the `busy` lanes, so that a slow target only
    /// holds up its own.
    pub fn ready_outside(&mut self, kind: &str, busy: &[String]) -> Outcome<Option<Value>> {
        let found = self
            .db
            .query_opt(
                "SELECT body FROM runtime_record WHERE scope=$1 AND kind=$2 AND due <= $3
             AND NOT (coalesce(body->>'lane','') = ANY($4)) ORDER BY due,key LIMIT 1",
                &[&self.scope, &kind, &(self.now as i64), &busy],
            )
            .map_err(error)?;
        Ok(found.map(|row| row.get(0)))
    }
    pub fn event(&mut self, r: &mut Value, kind: &str) -> Outcome<Value> {
        let id = r["id"].as_str().ok_or("missing_request")?.to_owned();
        let revision = r["revision"].as_i64().unwrap_or_default() + 1;
        r["revision"] = json!(revision);
        let cursor: i64 = self
            .db
            .query_one(
                "UPDATE runtime_authority SET cursor=cursor+1 WHERE scope=$1 RETURNING cursor",
                &[&self.scope],
            )
            .map_err(error)?
            .get(0);
        let event = json!({"request_id":id,"cursor":cursor,"revision":revision,"seq":revision,"time_ms":self.now,"type":kind,"status":r["status"],"role":r["round"]["role"],"release_id":r["release_id"],"step":r["step"],"node":r["node"],"epoch":r["epoch"],"code":r["error"]["code"]});
        self.db
            .execute(
                "INSERT INTO runtime_events VALUES ($1,$2,$3,$4,$5,$6)",
                &[&self.scope, &cursor, &id, &revision, &event, &*r],
            )
            .map_err(error)?;
        Ok(event)
    }
    /// With their checkpoints events are large, so a full page holds few.
    pub fn history(&mut self, id: &str, after: i64, full: bool) -> Outcome<Vec<Value>> {
        self.db.query("SELECT event,CASE WHEN $4 THEN checkpoint ELSE NULL END FROM runtime_events WHERE scope=$1 AND request_id=$2 AND revision>$3 ORDER BY revision LIMIT CASE WHEN $4 THEN 16 ELSE 256 END",&[&self.scope,&id,&after,&full]).map_err(error)?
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
        if after < 0 || (after != 0 && after / STRIDE != generation) || after % STRIDE > last {
            return Err("resync_required".into());
        }
        let offset = generation * STRIDE;
        let after = after % STRIDE;
        let mut next = after;
        for row in self
            .db
            .query(
                "SELECT cursor, CASE WHEN $3::text IS NULL OR checkpoint->>'owner'=$3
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
