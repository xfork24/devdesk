//! What leaves the store after its time. The application may delete nothing itself: the functions
//! of the schema do it, and each of them checks the conditions again.
use super::{Outcome, Tx, Value, Warn, error, journal, json};
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};
use std::time::Duration;

/// Records that belong to a request without saying so in their body.
pub(super) const LINKED: [&str; 5] = [
    "command",
    "signal",
    "agent_command",
    "tool_command",
    "rollback",
];
/// A long history may take longer than the statements of a step.
const LONG: Duration = Duration::from_secs(30);
/// Looking for the use of a file reads every record. The snapshot locks nothing. The limit only
/// ends the wait for a server that is gone.
const SCANNING: Duration = Duration::from_secs(1800);

/// The key a deployment signs its statements about removed history with.
pub struct Seal(SigningKey);
impl Seal {
    /// `None`: this is not the Base64 form of 32 bytes.
    pub fn new(seed: &str) -> Option<Self> {
        let bytes: [u8; 32] = STANDARD.decode(seed).ok()?.try_into().ok()?;
        Some(Self(SigningKey::from_bytes(&bytes)))
    }
    pub fn public_key(&self) -> String {
        STANDARD.encode(self.0.verifying_key().to_bytes())
    }
    pub fn sign(&self, statement: &str) -> String {
        STANDARD.encode(self.0.sign(statement.as_bytes()).to_bytes())
    }
}

/// What the function of the schema refused, which `error` would hide behind a code.
fn refused(e: postgres::Error) -> String {
    if let Some(said) = e.as_db_error().filter(|d| d.code().code() == "P0001") {
        let why = json!({"message":said.message()});
        journal::write(Warn, "retention.refused", why);
        return "retention_refused".into();
    }
    error(e)
}

impl Tx<'_> {
    /// Makes this policy the one of the scope, unless a later revision is there already.
    pub fn declare_retention(&mut self, revision: i64, policy: &Value) -> Outcome<()> {
        let said: String = self
            .db
            .query_one(
                "SELECT runtime_declare($1,$2,$3)",
                &[&self.scope, &revision, &policy],
            )
            .map_err(error)?
            .get(0);
        if said == "ok" { Ok(()) } else { Err(said) }
    }
    /// Archived requests that are still whole and ended before that time, the oldest first. Those
    /// that were held back come again at their own time.
    pub fn aged(&mut self, before: u64, limit: i64) -> Outcome<Vec<String>> {
        Ok(self
            .db
            .query(
                "SELECT runtime_aged($1,$2,$3,$4)",
                &[&self.scope, &(before as i64), &(self.now as i64), &limit],
            )
            .map_err(error)?
            .iter()
            .map(|row| row.get(0))
            .collect())
    }
    /// Why the request has to stay whole. `None`: nothing speaks against its removal.
    pub fn held(&mut self, id: &str) -> Outcome<Option<String>> {
        self.db.allow(LONG).map_err(error)?;
        self.db
            .query_one("SELECT runtime_held($1,$2)", &[&self.scope, &id])
            .map_err(error)
            .map(|row| row.get(0))
    }
    /// The time of the last event of a request.
    pub fn last_event_at(&mut self, id: &str) -> Outcome<i64> {
        self.db
            .query_one(
                "SELECT coalesce(max((event->>'time_ms')::bigint),0) FROM runtime_events
                 WHERE scope=$1 AND request_id=$2",
                &[&self.scope, &id],
            )
            .map_err(error)
            .map(|row| row.get(0))
    }
    /// The records that would be removed together with the events of the request, as JSON.
    pub fn records_of(&mut self, id: &str) -> Outcome<String> {
        self.db.allow(LONG).map_err(error)?;
        self.db
            .query_one("SELECT runtime_records($1,$2)", &[&self.scope, &id])
            .map_err(error)
            .map(|row| row.get(0))
    }
    /// What the next signed statement has to say about this request.
    pub fn statement(&mut self, id: &str) -> Outcome<Value> {
        self.db.allow(LONG).map_err(error)?;
        self.db
            .query_one("SELECT runtime_statement($1,$2)", &[&self.scope, &id])
            .map_err(error)?
            .get::<_, Option<Value>>(0)
            .ok_or_else(|| "retention_refused".into())
    }
    /// Reduces the request to its archive. This cannot be undone.
    pub fn compact(&mut self, id: &str, statement: &str, signature: &str) -> Outcome<()> {
        // Keep only the scoped owner/key hash when the signed archive
        // replaces a submission. The marker and deletion commit together.
        for row in self
            .db
            .query(
                "SELECT key FROM runtime_going($1,$2) WHERE kind='submission'",
                &[&self.scope, &id],
            )
            .map_err(error)?
        {
            let key: String = row.get(0);
            self.put("retired_submission", &key, &Value::Bool(true), None)?;
        }
        self.db
            .query_one(
                "SELECT runtime_compact($1,$2,$3,$4)",
                &[&self.scope, &id, &statement, &signature],
            )
            .map_err(refused)
            .map(drop)
    }
    /// What was removed so far and what is held back. `Null`: there is no policy.
    pub fn retention(&mut self) -> Outcome<Value> {
        Ok(self
            .db
            .query_opt(
                "SELECT jsonb_build_object('revision',p.revision,'policy',p.policy,'requests',r.number,
                  'events',r.events,'through',r.through,'statement',r.digest,
                  'held',(SELECT count(*) FROM runtime_record WHERE scope=$1 AND kind='archive' AND body?'held'),
                  'oldest_held',(SELECT coalesce(jsonb_agg(h),'[]') FROM (SELECT key request_id,body#>'{held,code}' code,
                    body#>'{held,since}' since FROM runtime_record WHERE scope=$1 AND kind='archive' AND body?'held'
                    ORDER BY (body#>>'{held,since}')::bigint,key LIMIT 32) h))
                 FROM runtime_retention r JOIN runtime_retention_policy p USING(scope)
                 WHERE scope=$1 ORDER BY p.revision DESC LIMIT 1",
                &[&self.scope],
            )
            .map_err(error)?
            .map_or(Value::Null, |row| row.get(0)))
    }
    /// The last removed event. A reader that has not come so far has missed something.
    pub fn compacted_through(&mut self) -> Outcome<i64> {
        Ok(self
            .db
            .query_opt(
                "SELECT through FROM runtime_retention WHERE scope=$1",
                &[&self.scope],
            )
            .map_err(error)?
            .map_or(0, |row| row.get(0)))
    }

    /// Of the files published before that time: which are used, and which nothing names.
    pub fn unreferenced(&mut self, before: u64) -> Outcome<Value> {
        self.db.allow(SCANNING).map_err(error)?;
        self.db
            .query_one(
                "SELECT runtime_unreferenced($1,$2)",
                &[&self.scope, &(before as i64)],
            )
            .map_err(error)
            .map(|row| row.get(0))
    }
    /// A file that was used once stays as long as the archive of that use, so nobody has to look
    /// again.
    pub fn mark_referenced(&mut self, digests: &[String]) -> Outcome<()> {
        self.db
            .execute(
                "UPDATE runtime_record SET body=body||'{\"referenced\":true}' WHERE scope=$1
                 AND kind='object' AND key=ANY($2) AND body->>'state'='pinned'",
                &[&self.scope, &digests],
            )
            .map_err(error)
            .map(drop)
    }
    /// Gives up files that nothing names, as of the event `seen`. The bytes go at `due`. Only for
    /// a transaction that has the scope alone.
    pub fn retire_files(&mut self, orphans: &Value, seen: i64, due: u64) -> Outcome<i64> {
        self.db
            .query_one(
                "SELECT runtime_retire($1,$2,$3,$4)",
                &[&self.scope, &orphans, &seen, &(due as i64)],
            )
            .map_err(refused)
            .map(|row| row.get(0))
    }
    /// Forgets files that were deleted and uploads that ended, both before that time.
    pub fn sweep(&mut self, before: u64) -> Outcome<i64> {
        self.db
            .query_one(
                "SELECT runtime_sweep($1,$2)",
                &[&self.scope, &(before as i64)],
            )
            .map_err(error)
            .map(|row| row.get(0))
    }
}
