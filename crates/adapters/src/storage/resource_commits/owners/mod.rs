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
pub(crate) mod rollup;
mod route;
mod rows;
use route::Owner;

pub(crate) const VERSION: u32 = 68;
mod publisher;
mod snapshot;
pub(crate) use snapshot::Scope as ReadScope;
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Delta {
    step: Option<StepDelta>,
    runtime: Option<String>,
    events: Vec<(u64, String, String, String, i64)>,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct StepDelta {
    instance: String,
    ordinal: u64,
    revision: u64,
    authority: u64,
    status_changed: bool,
    body: String,
    display: String,
    counts: String,
}
pub(super) struct Entry {
    delta: Delta,
    bytes: usize,
    queued: Instant,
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
    generation: u64,
    failed: bool,
    scheduled: bool,
    warming: usize,
    stopping: bool,
    bytes: usize,
    commands: BTreeMap<String, u64>,
    latest: BTreeMap<ResourceKey, u64>,
    active: usize,
    queue: BTreeMap<Owner, std::collections::VecDeque<Arc<()>>>,
}

pub(crate) struct Owners {
    root: PathBuf,
    project: String,
    pub(super) columns: ColumnSpecs,
    pub(super) external: bool,
    pub(super) indexed: bool,
    state: Mutex<State>,
    released_suffix: std::sync::atomic::AtomicBool,
    memo: Mutex<projection::Memo>,
    cache: Mutex<BTreeMap<Owner, (std::time::Instant, ConnectionPool)>>,
    wake: Condvar,
    native: RwLock<()>,
    publication: Mutex<()>,
    #[cfg(test)]
    pause: Mutex<Option<tests::Pause>>,
}

fn checksum(request: &str, receipt: &str, delta: &str) -> String {
    format!(
        "{:x}",
        Sha256::new()
            .chain_update(request)
            .chain_update([0])
            .chain_update(receipt)
            .chain_update([0])
            .chain_update(delta)
            .finalize()
    )
}
struct Claim<'a> {
    owners: &'a Owners,
    keys: BTreeSet<ResourceKey>,
    reads: BTreeSet<ResourceKey>,
    cursor: Option<u64>,
    reserved: usize,
    committing: bool,
    pool: &'a ConnectionPool,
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
                if !self.committing {
                    self.owners.note_suffix(&s, cursor);
                }
                s.pending.remove(&cursor);
                s.bytes = s.bytes.saturating_sub(self.reserved);
                s.failed |= self.committing;
            }
            self.owners.wake.notify_all();
            drop(s);
            if self.cursor.is_some() && !self.committing {
                self.owners.schedule(self.pool);
            }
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
            columns: ColumnSpecs::from([
                ("contexts", columns(connection, "contexts")?),
                (
                    "governance_records",
                    columns(connection, "governance_records")?,
                ),
            ]),
            external: payload_store::enabled(connection)?,
            indexed: source_dependencies::enabled(connection)?,
            state: Default::default(),
            released_suffix: Default::default(),
            memo: Default::default(),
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
        projection::compact(pool)?;
        Ok(guard)
    }
    fn claim<'a>(
        &'a self,
        pool: &'a ConnectionPool,
        owner: &Owner,
        p: &PreparedChangeSet,
    ) -> Result<Claim<'a>> {
        let keys = route::writes(p, owner);
        let reads = route::dependencies(p);
        let mut s = self.state.lock().map_err(storage)?;
        let _queue = performance::Span::new("owner.queue");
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
            reserved: 0,
            committing: false,
            pool,
        })
    }

    // Completing or rolling back an earlier reservation can expose a
    // previously committed workflow.runtime event to a controller, even
    // when the reservation itself was for an ordinary material edit.
    fn note_suffix(&self, state: &State, cursor: u64) {
        use std::ops::Bound::{Excluded, Unbounded};
        if state
            .pending
            .range((Excluded(cursor), Unbounded))
            .next()
            .is_some_and(|(_, entry)| entry.is_some())
        {
            self.released_suffix
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }
    pub(crate) fn take_released_suffix(&self) -> bool {
        self.released_suffix
            .swap(false, std::sync::atomic::Ordering::AcqRel)
    }
    pub(crate) fn prefix(&self) -> Result<u64> {
        let s = self.state.lock().map_err(storage)?;
        healthy(&s)?;
        Ok(s.pending
            .iter()
            .take_while(|(_, e)| e.is_some())
            .map(|(k, _)| *k)
            .last()
            .unwrap_or(0))
    }
    pub(crate) fn generation(&self) -> Result<u64> {
        let s = self.state.lock().map_err(storage)?;
        healthy(&s)?;
        Ok(s.generation)
    }
    pub(crate) fn replay(&self, command: &str, fingerprint: &str) -> Result<Option<CommitReceipt>> {
        let s = self.state.lock().map_err(storage)?;
        healthy(&s)?;
        if let Some(entry) = s
            .commands
            .get(command)
            .and_then(|k| s.pending.get(k))
            .and_then(Option::as_ref)
        {
            if entry.request.fingerprint != fingerprint {
                return Err(err("invalid_params", "command_id 被不同参数或身份复用"));
            }
            return Ok(Some(entry.receipt.clone()));
        }
        Ok(None)
    }

    pub(crate) fn direct(&self, key: &ResourceKey) -> Result<Option<ResourceSnapshot>> {
        let s = self.state.lock().map_err(storage)?;
        healthy(&s)?;
        if !matches!(key.kind.as_str(), "workflow_step" | "context") {
            return Ok(None);
        }
        let Some(entry) = s
            .latest
            .get(key)
            .and_then(|cursor| s.pending.get(cursor))
            .and_then(Option::as_ref)
            .cloned()
        else {
            return Ok(None);
        };
        drop(s);
        if let Some(change) = entry.request.changes.iter().find(|c| c.resource == *key) {
            return Ok(Some(ResourceSnapshot {
                resource: key.clone(),
                revision: entry.request.read_set.require(key)? + 1,
                value: Some(change.value.clone()),
            }));
        }
        Ok(None)
    }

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
                Some(&entry),
            )?;
            require(
                actual.cursor == cursor
                    && actual.versions == entry.receipt.versions
                    && actual.result == entry.receipt.result,
                "写入回执与物化结果不符",
            )?;
            let mut state = self.state.lock().map_err(storage)?;
            state.pending.remove(&cursor);
            state.commands.remove(&entry.request.command_id);
            state.bytes = state.bytes.saturating_sub(entry.bytes);
            for key in route::writes(&entry.request, &entry.owner) {
                if state.latest.get(&key) == Some(&cursor) {
                    state.latest.remove(&key);
                }
            }
            performance::record(
                "owner.publication_latency",
                entry.queued.elapsed().as_secs_f64() * 1000.,
            );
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
        let mut claim = self.claim(pool, &owner, p)?;
        let _permit = self.native.read().map_err(storage)?;
        if let Some(receipt) = self.replay(&p.command_id, &p.fingerprint)? {
            return Ok(Some((receipt, false)));
        }
        let _held = performance::Span::new("owner.lease");
        // A lease covers every witness, including the implicit instance
        // revision. Capture overrides before reading the durable prefix.
        let simple = match &owner {
            Owner::Material(_) => claim.reads.iter().all(|k| {
                matches!(
                    k.kind.as_str(),
                    "project_live" | "project" | "context" | "event_entry" | "governance"
                )
            }),
            Owner::Workflow(_) => claim
                .reads
                .iter()
                .all(|k| matches!(k.kind.as_str(), "workflow_step" | "event_entry")),
        };
        let mut overrides = BTreeMap::new();
        let mut instance_revision = None;
        let mut witnesses = claim.reads.clone();
        if let Owner::Workflow(id) = &owner {
            witnesses.insert(ResourceKey::new("governance", id));
        }
        if simple {
            let state = self.state.lock().map_err(storage)?;
            for key in &witnesses {
                if let Some(entry) = state
                    .latest
                    .get(key)
                    .and_then(|v| state.pending.get(v))
                    .and_then(Option::as_ref)
                {
                    if let Some(step) = &entry.delta.step
                        && key.kind == "governance"
                        && step.instance == key.id
                    {
                        instance_revision = Some(step.revision);
                        overrides.insert(key.clone(), step.revision);
                    } else if let Some(v) =
                        entry.receipt.versions.iter().find(|v| &v.resource == key)
                    {
                        overrides.insert(key.clone(), v.revision);
                    }
                }
            }
        }
        let source = if simple {
            pool.raw_read()?
        } else {
            pool.scoped_read(ReadScope::Witness(&witnesses))?
        };
        if let Some(receipt) = replay_on(&source, &p.command_id, &p.fingerprint)? {
            return Ok(Some((receipt, false)));
        }
        verify_with(&source, &p.read_set, |k| overrides.get(k).copied())?;
        if simple
            && let Owner::Workflow(id) = &owner
            && instance_revision.is_none()
        {
            instance_revision = source
                .cached_row(
                    "SELECT max(revision) FROM owner_step_index WHERE instance=?",
                    [id],
                    |r| r.get(0),
                )
                .map_err(storage)?;
        }
        route::verify_wait(&source, p)?;
        let high = source
            .query_row("SELECT coalesce(max(id),0) FROM main.events", [], |r| {
                r.get::<_, u64>(0)
            })
            .map_err(storage)?;
        let db = self.database(&owner)?;
        let mut local = db.lock()?;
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
        let mut delta = rows::apply(&tx, &source, &owner, p, writes, instance_revision)?;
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
            if s.pending.len() >= 4096 || s.bytes.saturating_add(request.len()) > 64 * 1024 * 1024 {
                return Err(err("storage_busy", "项目索引积压达到上限"));
            }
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
        let mut id = receipt.cursor - size;
        for c in p
            .changes
            .iter()
            .filter(|c| c.resource.kind == "event_entry")
        {
            id += 1;
            let v = &c.value;
            delta.events.push((
                id,
                v["target"].as_str().unwrap().into(),
                v["kind"].as_str().unwrap().into(),
                v["detail"].as_str().unwrap().into(),
                v["time"].as_i64().unwrap(),
            ));
        }
        if let (Some(runtime), Some(step)) = (delta.runtime.take(), &delta.step) {
            delta.events.push((
                receipt.cursor - 1,
                step.instance.clone(),
                "workflow.runtime".into(),
                runtime,
                p.time,
            ));
        }
        delta.events.push((
            receipt.cursor,
            p.changes[0].resource.id.clone(),
            "resource.changed".into(),
            store_changes::encode_versions(&receipt.versions, false)?,
            p.time,
        ));
        let body = serde_json::to_string(&delta).map_err(storage)?;
        let bytes = body.len() + request.len() + encoded.len();
        {
            let mut s = self.state.lock().map_err(storage)?;
            healthy(&s)?;
            if s.bytes.saturating_add(bytes) > 64 * 1024 * 1024 {
                return Err(err("storage_busy", "项目待发布字节达到上限"));
            }
            s.bytes += bytes;
            claim.reserved = bytes;
        }
        let digest = checksum(&request, &encoded, &body);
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
        tx.execute(
            "INSERT INTO local_events VALUES(?,?)",
            params![receipt.cursor, body],
        )
        .map_err(sqlite_error)?;
        if let Some(t) = timing.as_mut() {
            t.committing()
        }
        #[cfg(test)]
        tests::pause(self, &p.command_id);
        claim.committing = true;
        let committed = tx.commit();
        if let Some(t) = timing.as_mut() {
            t.commit_returned(committed.is_ok())
        }
        committed.map_err(storage)?;
        let entry = Arc::new(Entry {
            owner,
            delta,
            bytes,
            queued: Instant::now(),
            request: p.clone(),
            receipt: receipt.clone(),
        });
        {
            let mut s = self.state.lock().map_err(storage)?;
            for k in route::writes(p, &entry.owner) {
                s.latest.insert(k, receipt.cursor);
            }
            s.commands.insert(p.command_id.clone(), receipt.cursor);
            if performance::trace_active() {
                eprintln!(
                    "{}",
                    json!({"type":"owner_pending","count":s.pending.len(),"bytes":s.bytes,"age_ms":s.pending.values().flatten().next().map(|e|e.queued.elapsed().as_millis()).unwrap_or(0)})
                );
            }
            self.note_suffix(&s, receipt.cursor);
            s.pending.insert(receipt.cursor, Some(entry));
            s.generation = s.generation.wrapping_add(1);
            claim.cursor = None;
            self.wake.notify_all();
        }
        drop(local);
        drop(claim);
        self.schedule(pool);
        let outcome = Ok((receipt, true));
        if let Some(t) = timing.as_mut() {
            t.finished(&outcome)
        }
        outcome.map(Some)
    }
}

#[cfg(test)]
mod tests;
