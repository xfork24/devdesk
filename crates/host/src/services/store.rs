//! One writer transaction orders receipt replay, cancellation, decisions and publication.
use super::*;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

pub(super) struct Ledger(Connection);

fn db_error(e: rusqlite::Error) -> Error {
    err("storage", format!("服务记录读写失败: {e}"))
}
pub(super) fn decode(s: String) -> Result<Value> {
    serde_json::from_str(&s).map_err(|_| err("storage", "服务记录损坏"))
}
impl Ledger {
    pub(super) fn open(w: &Workspace) -> Result<Self> {
        let db = Connection::open(
            std::path::Path::new(&w.global.root()).join("domain-services.sqlite3"),
        )
        .map_err(db_error)?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(db_error)?;
        if db
            .query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .map_err(db_error)?
            == 0
        {
            db.execute_batch("PRAGMA journal_mode=WAL;
            BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS entries(kind TEXT NOT NULL,k TEXT NOT NULL,v TEXT NOT NULL,PRIMARY KEY(kind,k));
            CREATE TABLE IF NOT EXISTS requests(id TEXT PRIMARY KEY,scope TEXT NOT NULL,owner TEXT NOT NULL,status TEXT NOT NULL,updated INTEGER NOT NULL,body TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS queue ON requests(status,updated);
            CREATE INDEX IF NOT EXISTS visibility ON requests(scope,owner);
            CREATE TABLE IF NOT EXISTS events(request TEXT NOT NULL,seq INTEGER NOT NULL,body TEXT NOT NULL,PRIMARY KEY(request,seq));
            PRAGMA user_version=1;
            COMMIT;").map_err(db_error)?;
        }
        Ok(Self(db))
    }
    pub(super) fn write<T>(&mut self, action: impl FnOnce(&Tx<'_>) -> Result<T>) -> Result<T> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let result = action(&Tx(&tx))?;
        tx.commit().map_err(db_error)?;
        Ok(result)
    }
    pub(super) fn read(&self) -> Tx<'_> {
        Tx(&self.0)
    }
}
pub(super) struct Tx<'a>(&'a Connection);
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
    pub(super) fn load(&self, id: &str) -> Result<Value> {
        self.0
            .query_row("SELECT body FROM requests WHERE id=?", [id], |r| r.get(0))
            .optional()
            .map_err(db_error)?
            .map(decode)
            .transpose()?
            .ok_or_else(denied)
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
    pub(super) fn runnable(&self) -> Result<Vec<String>> {
        let mut q=self.0.prepare("SELECT id FROM requests WHERE (status IN ('queued','running','cancelling') OR status='waiting_interaction') AND updated<=? ORDER BY updated,rowid LIMIT 16").map_err(db_error)?;
        q.query_map([now()], |r| r.get(0))
            .map_err(db_error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(db_error)
    }
    pub(super) fn list(
        &self,
        scope: &str,
        owner: Option<&str>,
        before: i64,
        limit: i64,
    ) -> Result<Vec<(i64, Value)>> {
        let mut q=self.0.prepare("SELECT rowid,body FROM requests WHERE scope=?1 AND (?2 IS NULL OR owner=?2) AND rowid<?3 ORDER BY rowid DESC LIMIT ?4").map_err(db_error)?;
        q.query_map(params![scope, owner, before, limit], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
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
    pub(super) fn save(&self, r: &mut Value, kind: &str, detail: Value) -> Result<()> {
        let n = r["revision"].as_u64().unwrap_or_default() + 1;
        r["revision"] = json!(n);
        let id = text(r, "id")?;
        let ts = now();
        let ready = if r["status"] == "waiting_interaction" {
            r["interaction"]["expires_at"]
                .as_u64()
                .unwrap_or(i64::MAX as u64)
        } else {
            ts
        };
        let ev = json!({"request_id":id,"seq":n,"revision":n,"type":kind,"status":r["status"],"time_ms":ts,"detail":detail});
        self.0
            .execute(
                "INSERT INTO events VALUES(?,?,?)",
                params![id, n, ev.to_string()],
            )
            .map_err(db_error)?;
        self.0.execute("INSERT INTO requests VALUES(?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET status=excluded.status,updated=excluded.updated,body=excluded.body",
        params![id,text(r,"scope")?,text(r,"owner")?,text(r,"status")?,ready,r.to_string()]).map_err(db_error)?;
        Ok(())
    }
}
