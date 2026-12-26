use super::*;
use crate::connection_pool::ManagedConnection;

fn sync_dir(dir: &Path) -> Result<()> {
    File::open(dir).and_then(|f| f.sync_all()).map_err(storage)
}
fn paths(root: &Path, key: &str) -> Result<PathBuf> {
    require(
        key.split_once('-').is_some_and(|(prefix, digest)| {
            matches!(prefix, "workflow" | "context")
                && digest.len() == 64
                && digest.bytes().all(|b| b.is_ascii_hexdigit())
        }),
        "无效实例路径",
    )?;
    reject_symlink(root)?;
    let file = root.join(format!("{key}.sqlite3"));
    for suffix in ["", "-wal", "-shm", "-journal"] {
        reject_symlink(&root.join(format!("{key}.sqlite3{suffix}")))?;
    }
    reject_symlink(&root.join(format!("{key}.registered")))?;
    Ok(file)
}
fn validate(db: &Connection, key: &str, project: &str) -> Result<Owner> {
    let (p, raw, g): (String, String, i64) = db
        .query_row("SELECT project,owner,generation FROM identity", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(storage)?;
    let owner: Owner = serde_json::from_str(&raw).map_err(storage)?;
    require(
        p == project
            && owner.file() == key
            && g == 1
            && db
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .map_err(storage)?
                == 2,
        "写入库身份或代次不匹配",
    )?;
    Ok(owner)
}
impl Owners {
    pub(super) fn database(&self, owner: &Owner) -> Result<ConnectionPool> {
        let key = owner.file();
        let file = paths(&self.root, &key)?;
        let registered = self.root.join(format!("{key}.registered"));
        if registered.try_exists().map_err(storage)? {
            require(file.is_file(), "已登记的写入库缺失")?;
            if let Some((used, pool)) = self.cache.lock().map_err(storage)?.get_mut(owner) {
                *used = std::time::Instant::now();
                crate::performance::counter("sqlite.owner_pool_hit", 1);
                return Ok(pool.clone());
            }
        } else {
            // Registration is durable before any command can be acknowledged.
            // A crash can only leave an empty, unregistered bootstrap file.
            let tmp = self.root.join(format!("{key}.init"));
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let path = self.root.join(format!("{key}.init{suffix}"));
                reject_symlink(&path)?;
                if path.try_exists().map_err(storage)? {
                    fs::remove_file(path).map_err(storage)?
                }
            }
            if !file.try_exists().map_err(storage)? {
                let db = ManagedConnection::open(&tmp)?;
                db.execute_batch(include_str!("schema.sql"))
                    .map_err(storage)?;
                db.execute(
                    "INSERT INTO identity VALUES(?,?,1)",
                    params![self.project, serde_json::to_string(owner).map_err(storage)?],
                )
                .map_err(storage)?;
                db.execute_batch("COMMIT; PRAGMA wal_checkpoint(TRUNCATE);")
                    .map_err(storage)?;
                drop(db);
                fs::rename(&tmp, &file).map_err(storage)?;
            } else {
                let db = ManagedConnection::read_only(&file)?;
                validate(&db, &key, &self.project)?;
                require(
                    db.query_row("SELECT NOT EXISTS(SELECT 1 FROM operations)", [], |r| {
                        r.get::<_, bool>(0)
                    })
                    .map_err(storage)?,
                    "写入库登记缺失",
                )?;
            }
            // This is an empty directory entry. Persist both names before
            // handing out the connection. No command can run at this point.
            File::create_new(&registered).map_err(storage)?;
            if let Err(error) = sync_dir(&self.root) {
                let _ = fs::remove_file(registered);
                return Err(error);
            }
        }
        let db = ManagedConnection::existing(&file)?;
        validate(&db, &key, &self.project)?;
        let pool = ConnectionPool::new(&file, db)?;
        let mut cache = self.cache.lock().map_err(storage)?;
        // Descriptors and physical connections have independent lifetimes.
        // Only evict descriptors with no leases or callers. A saturated cache
        // can temporarily overflow by the number of concurrent active owners.
        const DESCRIPTORS: usize = 64;
        if let Some((used, existing)) = cache.get_mut(owner) {
            *used = std::time::Instant::now();
            return Ok(existing.clone());
        }
        let mut retired = Vec::new();
        while cache.len() >= DESCRIPTORS {
            let Some(key) = cache
                .iter()
                .filter(|(_, (_, pool))| pool.unshared())
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            retired.push(cache.remove(&key));
        }
        cache.insert(owner.clone(), (std::time::Instant::now(), pool.clone()));
        drop(cache);
        drop(retired);
        Ok(pool)
    }

    pub(crate) fn recover(&self, pool: &ConnectionPool) -> Result<()> {
        let _span = performance::Span::new("owner.recover");
        reject_symlink(&self.root)?;
        self.retire(&*pool.raw_writer()?)?;
        let high = store_changes::cursor(&*pool.raw_read()?)?;
        let mut files = BTreeSet::new();
        for entry in fs::read_dir(&self.root).map_err(storage)? {
            let path = entry.map_err(storage)?.path();
            reject_symlink(&path)?;
            if matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("registered" | "sqlite3")
            ) {
                files.insert(
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .ok_or_else(|| err("storage", "写入库路径错误"))?
                        .to_string(),
                );
            }
        }
        let mut pending = BTreeMap::new();
        for key in files {
            let file = paths(&self.root, &key)?;
            require(file.is_file(), "已登记的写入库缺失")?;
            let db = ManagedConnection::read_only(&file)?;
            let owner = validate(&db, &key, &self.project)?;
            let registered = self.root.join(format!("{key}.registered")).is_file();
            if !registered {
                require(
                    db.query_row("SELECT NOT EXISTS(SELECT 1 FROM operations)", [], |r| {
                        r.get::<_, bool>(0)
                    })
                    .map_err(storage)?,
                    "写入库缺少登记",
                )?;
            }
            let mut stmt=db.prepare("SELECT cursor,request,receipt,digest,body FROM outbox JOIN operations USING(sequence) LEFT JOIN local_events USING(cursor) WHERE cursor>? ORDER BY cursor").map_err(storage)?;
            let mut rows = stmt.query([high]).map_err(storage)?;
            while let Some(row) = rows.next().map_err(storage)? {
                let cursor: u64 = row.get(0).map_err(storage)?;
                let request: String = row.get(1).map_err(storage)?;
                let receipt: String = row.get(2).map_err(storage)?;
                let digest: String = row.get(3).map_err(storage)?;
                let body: String = row.get(4).map_err(storage)?;
                require(
                    checksum(&request, &receipt, &body) == digest,
                    "未发布提交校验失败",
                )?;
                let p: PreparedChangeSet = serde_json::from_str(&request).map_err(storage)?;
                let r: CommitReceipt = serde_json::from_str(&receipt).map_err(storage)?;
                p.validate()?;
                require(
                    r.cursor == cursor && route::route(&p) == Some(owner.clone()),
                    "提交位置与归属不匹配",
                )?;
                require(
                    pending
                        .insert(
                            cursor,
                            Some(Arc::new(Entry {
                                delta: serde_json::from_str(&body).map_err(storage)?,
                                bytes: 0,
                                queued: Instant::now(),
                                request: p,
                                receipt: r,
                                owner: owner.clone(),
                            })),
                        )
                        .is_none(),
                    "重复事件位置",
                )?;
            }
        }
        self.state.lock().map_err(storage)?.pending = pending;
        self.flush(pool)
    }
}

impl Owners {
    /// Only at open or with the native writer fence. Never infer retirement
    /// from an absent hot row: the record may still belong to a cold pack.
    pub(crate) fn retire(&self, c: &Connection) -> Result<()> {
        let retired = c
            .prepare("SELECT kind,id FROM owner_retired")
            .map_err(storage)?
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        if retired.is_empty() {
            return Ok(());
        }
        self.memo.lock().map_err(storage)?.clear();
        for (kind, id) in retired {
            let owner = match kind.as_str() {
                "workflow" => Owner::Workflow(id),
                "context" => Owner::Material(id),
                _ => return Err(err("storage", "未知的对象清理类型")),
            };
            let retired = self.cache.lock().map_err(storage)?.remove(&owner);
            drop(retired);
            let key = owner.file();
            paths(&self.root, &key)?;
            for suffix in [
                ".sqlite3-wal",
                ".sqlite3-shm",
                ".sqlite3-journal",
                ".sqlite3",
                ".registered",
            ] {
                let path = self.root.join(format!("{key}{suffix}"));
                if path.try_exists().map_err(storage)? {
                    fs::remove_file(path).map_err(storage)?
                }
            }
        }
        sync_dir(&self.root)?;
        c.execute("DELETE FROM owner_retired", [])
            .map_err(storage)?;
        Ok(())
    }
}

#[cfg(feature = "test-fixtures")]
impl SqliteStore {
    /// The capacity matrix can overlap a bounded amount of preparation with
    /// creation. Use the real owner lease so first use cannot race bootstrap.
    pub fn warm_fixture_workflow(&self, id: &str) -> Result<()> {
        let Some(o) = self.connection.owners() else {
            return Ok(());
        };
        let owner = Owner::Workflow(id.into());
        let key = ResourceKey::new("@owner", owner.file());
        let mut state = o.state.lock().map_err(storage)?;
        if !state.keys.insert(key.clone()) {
            return Ok(());
        }
        drop(state);
        let _guard = o.native.read().map_err(storage)?;
        let result = o.database(&owner);
        o.state.lock().map_err(storage)?.keys.remove(&key);
        o.wake.notify_all();
        result.map(drop)
    }
}
