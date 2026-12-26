//! Project-scoped redo journals for independently writable resources.
//! The durable order is a project checkpoint followed by unapplied owner
//! commands in cursor order. Never advance a checkpoint past a reservation.
use super::*;
use rusqlite::params;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Condvar, RwLock, RwLockWriteGuard},
};
mod files;
pub(crate) mod projection;
mod route;
mod rows;
use route::Owner;

pub(crate) const VERSION: u32 = 67;
struct Entry {
    owner: Owner,
    request: PreparedChangeSet,
    receipt: CommitReceipt,
}
#[derive(Default)]
struct State {
    keys: BTreeSet<ResourceKey>,
    readers: BTreeMap<ResourceKey, usize>,
    pending: BTreeMap<u64, Option<Arc<Entry>>>,
    high: u64,
    failed: bool,
    active: usize,
    queue: BTreeMap<Owner, std::collections::VecDeque<Arc<()>>>,
}

pub(crate) struct Owners {
    root: PathBuf,
    project: String,
    state: Mutex<State>,
    cache: Mutex<BTreeMap<Owner, ConnectionPool>>,
    wake: Condvar,
    native: RwLock<()>,
    publication: Mutex<()>,
    #[cfg(test)]
    pause: Mutex<Option<tests::Pause>>,
}

fn checksum(request: &str, receipt: &str) -> String {
    format!(
        "{:x}",
        Sha256::new()
            .chain_update(request)
            .chain_update([0])
            .chain_update(receipt)
            .finalize()
    )
}
struct Claim<'a> {
    owners: &'a Owners,
    keys: BTreeSet<ResourceKey>,
    reads: BTreeSet<ResourceKey>,
    cursor: Option<u64>,
}
impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if let Ok(mut s) = self.owners.state.lock() {
            s.active -= 1;
            for k in &self.keys {
                s.keys.remove(k);
            }
            for k in &self.reads {
                if let Some(n) = s.readers.get_mut(k) {
                    *n -= 1;
                    if *n == 0 {
                        s.readers.remove(k);
                    }
                }
            }
            if let Some(cursor) = self.cursor {
                // COMMIT response uncertain. Only startup can prove its outcome.
                s.pending.remove(&cursor);
                s.failed = true;
            }
            self.owners.wake.notify_all();
        }
    }
}
fn healthy(s: &State) -> Result<()> {
    if s.failed {
        return Err(err("storage", "提交状态未知，须重新打开项目核对"));
    }
    Ok(())
}

impl Owners {
    pub(crate) fn open(path: &Path, connection: &Connection) -> Result<Option<Self>> {
        if connection
            .query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .map_err(storage)?
            != VERSION
        {
            return Ok(None);
        }
        let project = connection
            .query_row(
                "SELECT project FROM owner_layout WHERE generation=1",
                [],
                |r| r.get::<_, String>(0),
            )
            .map_err(storage)?;
        let parent = path
            .parent()
            .ok_or_else(|| err("storage", "项目路径缺失"))?;
        require(
            parent.file_name().and_then(|s| s.to_str()) == Some(project.as_str()),
            "写入库项目身份不符",
        )?;
        let root = parent.join("owners-v1");
        reject_symlink(&root)?;
        require(root.is_dir(), "写入库目录缺失")?;
        Ok(Some(Self {
            root,
            project,
            state: Default::default(),
            cache: Default::default(),
            wake: Condvar::new(),
            native: Default::default(),
            publication: Default::default(),
            #[cfg(test)]
            pause: Default::default(),
        }))
    }
    pub(crate) fn exclusive<'a>(
        &'a self,
        pool: &ConnectionPool,
        deadline: Instant,
    ) -> Result<RwLockWriteGuard<'a, ()>> {
        let guard = loop {
            match self.native.try_write() {
                Ok(g) => break g,
                Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_micros(100))
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    return Err(err("storage_busy", "等待项目写入屏障超时"));
                }
                Err(e) => return Err(storage(e)),
            }
        };
        self.flush(pool)?;
        Ok(guard)
    }
    fn claim(&self, owner: &Owner, p: &PreparedChangeSet) -> Result<Claim<'_>> {
        let keys = route::writes(p, owner);
        let reads = route::dependencies(p);
        let mut s = self.state.lock().map_err(storage)?;
        let ticket = Arc::new(());
        let q = s.queue.entry(owner.clone()).or_default();
        if q.len() >= 1024 {
            return Err(err("storage_busy", "对象提交队列已满"));
        }
        q.push_back(ticket.clone());
        let (mut s, timeout) = self
            .wake
            .wait_timeout_while(s, Duration::from_secs(2), |s| {
                !s.failed
                    && (s.queue[owner]
                        .front()
                        .is_none_or(|t| !Arc::ptr_eq(t, &ticket))
                        || s.active
                            >= (crate::host_tuning::active().host_connections / 4).clamp(2, 32)
                        || !s.keys.is_disjoint(&keys)
                        || !s.keys.is_disjoint(&reads)
                        || keys.iter().any(|k| s.readers.contains_key(k)))
            })
            .map_err(storage)?;
        let q = s.queue.get_mut(owner).unwrap();
        q.retain(|t| !Arc::ptr_eq(t, &ticket));
        if q.is_empty() {
            s.queue.remove(owner);
        }
        healthy(&s)?;
        if timeout.timed_out() {
            self.wake.notify_all();
            return Err(err("storage_busy", "等待对象写入超时"));
        }
        s.active += 1;
        s.keys.extend(keys.iter().cloned());
        for k in &reads {
            *s.readers.entry(k.clone()).or_default() += 1;
        }
        Ok(Claim {
            reads,
            owners: self,
            keys,
            cursor: None,
        })
    }

    pub(crate) fn replay(&self, command: &str, fingerprint: &str) -> Result<Option<CommitReceipt>> {
        let s = self.state.lock().map_err(storage)?;
        healthy(&s)?;
        for entry in s.pending.values().flatten() {
            if entry.request.command_id == command {
                if entry.request.fingerprint != fingerprint {
                    return Err(err("invalid_params", "command_id 被不同参数或身份复用"));
                }
                return Ok(Some(entry.receipt.clone()));
            }
        }
        Ok(None)
    }

    pub(crate) fn direct(&self, key: &ResourceKey) -> Result<Option<ResourceSnapshot>> {
        let s = self.state.lock().map_err(storage)?;
        healthy(&s)?;
        if matches!(key.kind.as_str(), "workflow_step" | "context") {
            for entry in s.pending.values().rev().flatten() {
                if let Some(c) = entry.request.changes.iter().find(|c| c.resource == *key) {
                    return Ok(Some(ResourceSnapshot {
                        resource: key.clone(),
                        revision: entry.request.read_set.require(key)? + 1,
                        value: Some(c.value.clone()),
                    }));
                }
            }
        }
        Ok(None)
    }

    // A reader for a single instance only needs publications through its
    // last committed step. Other cursors may advance on a later event poll.
    pub(crate) fn flush_instance(&self, pool: &ConnectionPool, id: &str) -> Result<()> {
        let until = {
            let s = self.state.lock().map_err(storage)?;
            healthy(&s)?;
            s.pending.iter().rev().find_map(|(&cursor, entry)| {
                matches!(&entry.as_ref()?.owner,Owner::Workflow(instance) if instance==id)
                    .then_some(cursor)
            })
        };
        if let Some(until) = until {
            self.flush_through(pool, until)?;
        }
        Ok(())
    }

    // Called before legacy SQL snapshots, native writes and at recovery.
    // The projection uses exactly the native validators, events and triggers.
    pub(crate) fn flush(&self, pool: &ConnectionPool) -> Result<()> {
        let until = {
            let s = self.state.lock().map_err(storage)?;
            healthy(&s)?;
            let Some((&last, _)) = s.pending.iter().rev().find(|(_, v)| v.is_some()) else {
                return Ok(());
            };
            last
        };
        self.flush_through(pool, until)
    }
    fn flush_through(&self, pool: &ConnectionPool, until: u64) -> Result<()> {
        let _span = performance::Span::new("owner.checkpoint");
        let _publication = self.publication.lock().map_err(storage)?;
        loop {
            let entry = {
                let s = self.state.lock().map_err(storage)?;
                let (s, timeout) = self
                    .wake
                    .wait_timeout_while(s, Duration::from_secs(2), |s| {
                        !s.failed
                            && s.pending
                                .first_key_value()
                                .is_some_and(|(k, v)| *k <= until && v.is_none())
                    })
                    .map_err(storage)?;
                healthy(&s)?;
                if timeout.timed_out() {
                    return Err(err("storage_busy", "事件前序事务尚未完成"));
                }
                let Some((&cursor, Some(entry))) = s.pending.first_key_value() else {
                    return Ok(());
                };
                if cursor > until {
                    return Ok(());
                }
                Arc::clone(entry)
            };
            let p = &entry.request;
            let (writes, stored, compact, indexed) = prepare_writes(pool, p)?;
            let deps = commit::dependencies(p, indexed);
            let mut conn = pool.raw_writer()?;
            let cursor = entry.receipt.cursor;
            let (actual, _) = commit::commit_once(
                &mut conn,
                p,
                &writes,
                &stored,
                compact,
                &deps,
                None,
                Some(cursor),
            )?;
            require(
                actual.cursor == cursor
                    && actual.versions == entry.receipt.versions
                    && actual.result == entry.receipt.result,
                "写入回执与物化结果不符",
            )?;
            self.state.lock().map_err(storage)?.pending.remove(&cursor);
        }
    }

    /// Provision empty journals at creation rather than on the first user
    /// edit. The project transaction is already durable and its writer has
    /// been released. A failure here must not convert a success into a retry.
    pub(super) fn provision(&self, p: &PreparedChangeSet) {
        for c in &p.changes {
            let owner = match c.resource.kind.as_str() {
                "context" => Owner::Material(c.resource.id.clone()),
                "governance" if c.value["type"] == "workflow_instance" => {
                    Owner::Workflow(c.resource.id.clone())
                }
                _ => continue,
            };
            if !matches!(p.read_set.require(&c.resource), Ok(0)) {
                continue;
            }
            let _span = performance::Span::new("owner.provision");
            if let Err(error) = self
                .claim(&owner, p)
                .and_then(|_claim| self.database(&owner))
            {
                performance::record("owner.provision_deferred", 0.);
                eprintln!("DevDesk owner initialization deferred: {}", error.code);
            }
        }
    }

    pub(super) fn submit(
        &self,
        pool: &ConnectionPool,
        p: &PreparedChangeSet,
        writes: &[Option<SqlWrite>],
    ) -> Result<Option<(CommitReceipt, bool)>> {
        let owner = route::route(p);
        route::trace(p, owner.as_ref());
        let Some(owner) = owner else { return Ok(None) };
        let mut claim = self.claim(&owner, p)?;
        let _permit = self.native.read().map_err(storage)?;
        if let Some(receipt) = self.replay(&p.command_id, &p.fingerprint)? {
            return Ok(Some((receipt, false)));
        }
        // Advance only the checkpoint, never a caller's read witnesses.
        let needs_checkpoint = {
            let s = self.state.lock().map_err(storage)?;
            s.pending.len() >= 128
                || s.pending.values().flatten().any(|e| {
                    e.owner == owner
                        || !route::writes(&e.request, &e.owner).is_disjoint(&claim.reads)
                })
        };
        if needs_checkpoint {
            self.flush(pool)?
        }
        let db = self.database(&owner)?;
        let mut local = db.lock()?;
        let source = pool.raw_read()?;
        if let Some(receipt) = replay_on(&source, &p.command_id, &p.fingerprint)? {
            return Ok(Some((receipt, false)));
        }
        verify_read_set(&source, &p.read_set)?;
        route::verify_wait(&source, p)?;
        let high = store_changes::cursor(&source)?;
        let mut timing = performance::TransactionTiming::new(db.observation_id(), p, 0);
        if let Some(t) = timing.as_mut() {
            t.pool_acquired();
            t.beginning()
        }
        let tx = local
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        if let Some(t) = timing.as_mut() {
            t.began()
        }
        rows::apply(&tx, &source, &owner, p, writes)?;
        drop(source);
        let request = serde_json::to_string(p).map_err(storage)?;
        let mut receipt = CommitReceipt {
            result: p.result.clone(),
            versions: p
                .changes
                .iter()
                .map(|c| {
                    Ok(ResourceVersion {
                        resource: c.resource.clone(),
                        revision: p.read_set.require(&c.resource)? + 1,
                    })
                })
                .collect::<Result<_>>()?,
            cursor: 0,
        };
        // Each explicit event and at most one workflow.runtime precede the
        // compatibility cursor. Holes are legal, uncommitted gaps never leak.
        let size = p
            .changes
            .iter()
            .filter(|c| c.resource.kind == "event_entry")
            .count() as u64
            + 1
            + u64::from(matches!(owner, Owner::Workflow(_)));
        {
            let mut s = self.state.lock().map_err(storage)?;
            healthy(&s)?;
            let cursor = s
                .high
                .max(high)
                .checked_add(size)
                .filter(|v| *v <= i64::MAX as u64)
                .ok_or_else(|| err("storage", "事件序号已耗尽"))?;
            s.high = cursor;
            receipt.cursor = cursor;
            claim.cursor = Some(cursor);
            s.pending.insert(cursor, None);
        }
        let encoded = serde_json::to_string(&receipt).map_err(storage)?;
        let digest = checksum(&request, &encoded);
        tx.execute(
            "INSERT INTO operations(command,fingerprint,receipt,request,digest) VALUES(?,?,?,?,?)",
            params![p.command_id, p.fingerprint, encoded, request, digest],
        )
        .map_err(sqlite_error)?;
        tx.execute(
            "INSERT INTO outbox VALUES(?,last_insert_rowid())",
            [receipt.cursor],
        )
        .map_err(sqlite_error)?;
        if let Some(t) = timing.as_mut() {
            t.committing()
        }
        #[cfg(test)]
        tests::pause(self, &p.command_id);
        let committed = tx.commit();
        if let Some(t) = timing.as_mut() {
            t.commit_returned(committed.is_ok())
        }
        committed.map_err(storage)?;
        let entry = Arc::new(Entry {
            owner,
            request: p.clone(),
            receipt: receipt.clone(),
        });
        {
            let mut s = self.state.lock().map_err(storage)?;
            s.pending.insert(receipt.cursor, Some(entry));
            claim.cursor = None;
            self.wake.notify_all();
        }
        let outcome = Ok((receipt, true));
        if let Some(t) = timing.as_mut() {
            t.finished(&outcome)
        }
        outcome.map(Some)
    }
}

#[cfg(test)]
mod tests;
