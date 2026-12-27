//! Short per-conflict-domain transactions. Handlers and object I/O run outside these locks.
use postgres::{Client, NoTls, Transaction};
use serde_json::{Value, json};
use std::sync::Mutex;

pub type Outcome<T> = Result<T, String>;
pub struct Store {
    database: String,
    scope: String,
    generation: String,
    connection: Mutex<Option<Client>>,
}
pub struct Tx<'a> {
    db: Transaction<'a>,
    scope: &'a str,
    pub now: u64,
}
fn error(e: postgres::Error) -> String {
    if let Some(d) = e.as_db_error() {
        eprintln!("runtime SQL {}", d.code().code())
    }
    "runtime_storage".into()
}

impl Store {
    pub fn open(
        database: String,
        scope: String,
        generation: String,
        initialize: bool,
    ) -> Outcome<Self> {
        let mut c = Client::connect(&database, NoTls).map_err(error)?;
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
        };
        store.write(|_| Ok(()))?;
        Ok(store)
    }

    pub fn write<T>(&self, action: impl FnOnce(&mut Tx<'_>) -> Outcome<T>) -> Outcome<T> {
        let mut guard = self.connection.lock().map_err(|_| "connection_poisoned")?;
        if guard.as_ref().is_none_or(Client::is_closed) {
            *guard = Some(Client::connect(&self.database, NoTls).map_err(error)?);
        }
        let mut db = guard
            .as_mut()
            .ok_or("no_connection")?
            .transaction()
            .map_err(error)?;
        db.batch_execute("SET LOCAL lock_timeout='2s'; SET LOCAL statement_timeout='4s'; SET LOCAL idle_in_transaction_session_timeout='5s'").map_err(error)?;
        let ok=db.query_opt("SELECT 1 FROM runtime_authority WHERE scope=$1 AND generation=$2 AND enabled FOR UPDATE",&[&self.scope,&self.generation]).map_err(error)?;
        if ok.is_none() {
            return Err("authority_closed".into());
        }
        let now = db
            .query_one(
                "SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint",
                &[],
            )
            .map_err(error)?
            .get::<_, i64>(0) as u64;
        let mut tx = Tx {
            db,
            scope: &self.scope,
            now,
        };
        let out = action(&mut tx)?;
        tx.db.commit().map_err(error)?;
        Ok(out)
    }
}
impl Tx<'_> {
    /// Discard a rejected handler step before persisting its failure. A
    /// savepoint failure itself aborts the entire enclosing transaction.
    pub fn attempt<T>(
        &mut self,
        action: impl FnOnce(&mut Self) -> Outcome<T>,
    ) -> Outcome<Outcome<T>> {
        self.db
            .batch_execute("SAVEPOINT runtime_step")
            .map_err(error)?;
        let result = action(self);
        if result.is_err() {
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
    pub fn history(&mut self, id: &str, after: i64, full: bool) -> Outcome<Vec<Value>> {
        self.db.query("SELECT event,CASE WHEN $4 THEN checkpoint ELSE NULL END FROM runtime_events WHERE scope=$1 AND request_id=$2 AND revision>$3 ORDER BY revision LIMIT 256",&[&self.scope,&id,&after,&full]).map_err(error)?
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
