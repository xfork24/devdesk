//! A short cross-database writer barrier pins a read transaction in each store.
//! Copying and hashing happen after the barrier. Incomplete copies never admit a Host.
use super::*;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const HOLD: &str = ".devdesk-recovery";
const INDEX: &str = "backup.json";
const OWNER: &str = ".devdesk-domain-storage";
type Inventory = BTreeMap<PathBuf, (u64, String)>;

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: String,
    cut_ms: u64,
    barrier_ms: u128,
    roots: BTreeMap<PathBuf, PathBuf>,
    files: Inventory,
    pending: Vec<String>,
}

fn tree(root: &Path, path: &Path, files: &mut Inventory) -> Result<()> {
    for entry in fs::read_dir(path).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        let file = entry.path();
        let ty = entry.file_type().map_err(storage)?;
        if ty.is_dir() {
            tree(root, &file, files)?;
            continue;
        }
        require(ty.is_file(), "恢复目录包含非常规文件")?;
        let name = file.strip_prefix(root).map_err(storage)?;
        let leaf = entry.file_name();
        let leaf = leaf.to_string_lossy();
        if name == Path::new(HOLD) || name == Path::new(INDEX) || leaf.ends_with(".sqlite3-shm") {
            continue;
        }
        if leaf.ends_with(".sqlite3-wal") {
            require(
                entry.metadata().map_err(storage)?.len() == 0,
                "副本 WAL 尚未合回",
            )?;
            continue;
        }
        files.insert(name.into(), assets::hash(&file)?);
    }
    Ok(())
}

fn inventory(root: &Path) -> Result<Inventory> {
    let mut files = Inventory::new();
    tree(root, root, &mut files)?;
    Ok(files)
}

// Finder can update folder metadata between sealing, copying and admission.
// Only regular files reach this map. Keep verifying every entry of older
// manifests which explicitly sealed this metadata.
fn managed_files(mut files: Inventory) -> Inventory {
    files.retain(|path, _| path.file_name().is_none_or(|name| name != ".DS_Store"));
    files
}

fn matches_manifest(root: &Path, expected: &Inventory) -> Result<bool> {
    let files = inventory(root)?;
    Ok(&files == expected || &managed_files(files) == expected)
}

fn fresh(path: &Path) -> Result<PathBuf> {
    require(
        !path.try_exists().map_err(storage)?,
        "请指定未使用的独立目标目录",
    )?;
    assets::mkdir(path)?;
    let dir = path.canonicalize().map_err(storage)?;
    assets::json_file(&dir.join(HOLD), &json!({"state":"copying"}))?;
    Ok(dir)
}

fn pin(database: &Path, guards: &mut Vec<Connection>) -> Result<Connection> {
    let reader = read_only(database)?;
    let writer = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(storage)?;
    writer
        .busy_timeout(Duration::from_millis(150))
        .map_err(storage)?;
    writer.execute_batch("BEGIN IMMEDIATE").map_err(storage)?;
    guards.push(writer);
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM sqlite_schema")
        .map_err(storage)?;
    Ok(reader)
}

fn snapshot(source: &Connection, path: &Path) -> Result<()> {
    let mut dst = Connection::open(path).map_err(storage)?;
    Backup::new(source, &mut dst)
        .map_err(storage)?
        .run_to_completion(512, Duration::from_millis(1), None)
        .map_err(storage)?;
    schema::integrity(&dst)?;
    dst.close().map_err(|(_, e)| storage(e))?;
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(storage)
}

fn collect_pending(db: &Connection, project: &str, pending: &mut Vec<String>) -> Result<()> {
    let mut query = db
        .prepare(
            "SELECT extension_id,id FROM extension_operations
        WHERE blocking OR review_required OR runnable ORDER BY extension_id,id",
        )
        .map_err(storage)?;
    for item in query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?
    {
        let (owner, id) = item.map_err(storage)?;
        pending.push(format!("{project}/{owner}/{id}"));
    }
    let mut query=db.prepare("SELECT type,id FROM governance_records
        WHERE type IN ('agent_channel','provider_poll_pending','workflow_intent','platform_effect_intent')
           OR (type='tool_call' AND json_extract(data,'$.status') IN ('dispatched','needs_reconciliation'))
           OR (type='workflow_instance' AND coalesce(json_extract(data,'$.status'),'') NOT IN ('completed','cancelled','failed','succeeded'))
        ORDER BY type,id").map_err(storage)?;
    for item in query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?
    {
        let (kind, id) = item.map_err(storage)?;
        pending.push(format!("{project}/{kind}/{id}"));
    }
    Ok(())
}

/// Service work an admitted copy would resume by itself: unfinished requests run again and
/// undelivered webhooks are sent again. Deliveries are listed once per webhook.
fn collect_service_pending(db: &Connection, pending: &mut Vec<String>) -> Result<()> {
    for (table, sql) in [
        (
            "requests",
            "SELECT 'services/request/'||id FROM requests
             WHERE status NOT IN ('completed','failed','cancelled')",
        ),
        (
            "outbox",
            "SELECT DISTINCT 'services/webhook/'||webhook FROM outbox
             WHERE state IN ('pending','sending')",
        ),
    ] {
        // The ledger gains tables as it is used, so an older one may lack them.
        if !db.table_exists(None, table).map_err(storage)? {
            continue;
        }
        let mut query = db.prepare(sql).map_err(storage)?;
        for item in query
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(storage)?
        {
            pending.push(item.map_err(storage)?);
        }
    }
    Ok(())
}

fn pin_existing(path: &Path, guards: &mut Vec<Connection>) -> Result<Option<Connection>> {
    path.try_exists()
        .map_err(storage)?
        .then(|| pin(path, guards))
        .transpose()
}

pub fn backup(data: &Path, out: &Path) -> Result<Value> {
    let data = data.canonicalize().map_err(storage)?;
    let core = data.join("core");
    require(
        !data.join(HOLD).exists() && core.canonicalize().map_err(storage)? == core,
        "源目录正在恢复或别名不明确",
    )?;
    require_no_pending(&core)?;
    let dest = fresh(out)?;
    require(!dest.starts_with(&data), "备份须存放在数据目录外")?;
    let start = Instant::now();
    let mut guards = vec![];
    let global = pin(&core.join(GLOBAL_FILE), &mut guards)?;
    let registry = pin_existing(&core.join(REGISTRY), &mut guards)?;
    let services = pin_existing(&core.join(SERVICES), &mut guards)?;
    let mut roots = BTreeMap::new();
    let mut targets = project_targets(&core, &global)?;
    let mut dbs = vec![];
    for t in &targets {
        require_no_pending(&t.directory)?;
        dbs.push(pin(&t.database(), &mut guards)?);
    }
    let mut stores = domain_packages::migration_project_roots(&core)?;
    for target in &targets {
        if !target.directory.starts_with(&core) {
            stores.push(
                target
                    .directory
                    .parent()
                    .and_then(Path::parent)
                    .ok_or_else(|| err("storage", "项目目录无效"))?
                    .into(),
            );
        }
    }
    stores.sort();
    stores.dedup();
    for (n, src) in stores.into_iter().enumerate() {
        require(!dest.starts_with(&src), "备份与项目目录重叠")?;
        let relative = if src.parent() == Some(&data) {
            src.strip_prefix(&data).map_err(storage)?.to_owned()
        } else {
            PathBuf::from(format!(".external/{n}"))
        };
        roots.insert(src, relative);
    }
    let cut_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(storage)?
        .as_millis() as u64;
    drop(guards);
    let barrier_ms = start.elapsed().as_millis();
    targets.push(Target {
        directory: core.clone(),
        kind: Kind::Global,
        owner: None,
        version: 0,
        stale_names: false,
    });
    dbs.push(global);
    for (src, rel) in &roots {
        fs::create_dir_all(dest.join(rel)).map_err(storage)?;
        assets::copy(&src.join(OWNER), &dest.join(rel).join(OWNER))?;
    }
    fs::create_dir_all(dest.join("core")).map_err(storage)?;
    if let Some(db) = registry {
        snapshot(&db, &dest.join("core").join(REGISTRY))?;
    }
    let mut pending = vec![];
    if let Some(db) = services {
        snapshot(&db, &dest.join("core").join(SERVICES))?;
        collect_service_pending(&db, &mut pending)?;
    }
    for (t, db) in targets.iter().zip(dbs) {
        check_owner(&db, t)?;
        require(version(&db)? == t.kind.target(), "请先完成数据库版本校验")?;
        let dir = if t.directory.starts_with(&core) {
            dest.join(t.directory.strip_prefix(&data).map_err(storage)?)
        } else {
            let (root, rel) = roots
                .iter()
                .find(|(root, _)| t.directory.starts_with(root))
                .ok_or_else(|| err("storage", "项目不在绑定根目录内"))?;
            dest.join(rel)
                .join(t.directory.strip_prefix(root).map_err(storage)?)
        };
        fs::create_dir_all(&dir).map_err(storage)?;
        let copy = Target {
            directory: dir.clone(),
            ..t.clone()
        };
        snapshot(&db, &copy.database())?;
        drop(db);
        assets::collect(&t.directory, t.kind, Some(&dir), true)?;
        let db = read_only(&copy.database())?;
        verify_assets(&db, &copy)?;
        if let Some(owner) = &copy.owner {
            collect_pending(&db, owner, &mut pending)?;
        }
        assets::sync_dir(&dir)?;
    }
    pending.sort();
    let manifest = Manifest {
        format: "devdesk-online/1".into(),
        cut_ms,
        barrier_ms,
        roots,
        files: managed_files(inventory(&dest)?),
        pending,
    };
    assets::json_file(&dest.join(INDEX), &manifest)?;
    let digest = assets::hash(&dest.join(INDEX))?.1;
    let receipt = json!({"state":"sealed","manifest":digest,"cut_ms":cut_ms,"barrier_ms":barrier_ms,"stores":targets.len(),"pending":manifest.pending});
    assets::json_file(&dest.join(HOLD), &receipt)?;
    Ok(receipt)
}

fn digest(files: &Inventory) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(files).map_err(storage)?)
    ))
}

pub fn restore(backup: &Path, data: &Path) -> Result<Value> {
    let backup = backup.canonicalize().map_err(storage)?;
    let seal: Value = assets::readable_json(&backup.join(HOLD))?;
    require(
        seal["state"] == "sealed" && seal["manifest"] == assets::hash(&backup.join(INDEX))?.1,
        "备份未完成或清单摘要不符",
    )?;
    let m: Manifest = assets::readable_json(&backup.join(INDEX))?;
    require(
        m.format == "devdesk-online/1" && matches_manifest(&backup, &m.files)?,
        "备份文件清单不一致",
    )?;
    let data = fresh(data)?;
    require(!data.starts_with(&backup), "不能在备份内恢复")?;
    for name in m.files.keys() {
        let file = data.join(name);
        fs::create_dir_all(file.parent().unwrap()).map_err(storage)?;
        assets::copy(&backup.join(name), &file)?;
    }
    require(matches_manifest(&data, &m.files)?, "副本文件校验失败")?;
    let core = data.join("core");
    let registry = core.join(REGISTRY);
    if registry.exists() {
        let mut db = Connection::open(&registry).map_err(storage)?;
        let tx = db.transaction().map_err(storage)?;
        for table in ["domain_storage", "domain_project_storage"] {
            let exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
                    [table],
                    |r| r.get(0),
                )
                .map_err(storage)?;
            if !exists {
                continue;
            }
            let mut statement = tx
                .prepare(&format!(
                    "SELECT DISTINCT data_root FROM {table} WHERE data_root IS NOT NULL"
                ))
                .map_err(storage)?;
            let paths = statement
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?;
            drop(statement);
            for path in paths {
                let relative = m
                    .roots
                    .get(Path::new(&path))
                    .ok_or_else(|| err("storage", "登记目录无备份"))?;
                let dest = data.join(relative);
                require(
                    dest.canonicalize().map_err(storage)?.starts_with(&data)
                        && dest.join(OWNER).is_file(),
                    "恢复后目录越界或缺少登记",
                )?;
                tx.execute(
                    &format!("UPDATE {table} SET data_root=?1 WHERE data_root=?2"),
                    [
                        dest.to_str()
                            .ok_or_else(|| err("storage", "目录编码无效"))?,
                        &path,
                    ],
                )
                .map_err(storage)?;
            }
        }
        tx.commit().map_err(storage)?;
        schema::integrity(&db)?;
    }
    let services = core.join(SERVICES);
    if services.exists() {
        schema::integrity(&read_only(&services)?)?;
    }
    let global = read_only(&core.join(GLOBAL_FILE))?;
    schema::integrity(&global)?;
    let targets = project_targets(&core, &global)?;
    for target in targets {
        require(
            target.directory.starts_with(&data),
            "恢复的项目仍指向外部数据",
        )?;
        let db = read_only(&target.database())?;
        schema::integrity(&db)?;
        check_owner(&db, &target)?;
        verify_assets(&db, &target)?;
    }
    drop(global);
    let result = json!({"state":"quarantined","manifest":seal["manifest"],"cut_ms":m.cut_ms,
        "pending":m.pending,"active_webhooks":active_webhooks(&services)?,"copy":digest(&managed_files(inventory(&data)?))?});
    assets::json_file(&data.join(HOLD), &result)?;
    Ok(result)
}

// Re-read the actual restored ledger, including old backups whose manifest
// only lists hooks with pending deliveries. Never export the signing secret.
fn active_webhooks(path: &Path) -> Result<Vec<String>> {
    if !path.try_exists().map_err(storage)? {
        return Ok(Vec::new());
    }
    let db = read_only(path)?;
    if !db.table_exists(None, "entries").map_err(storage)? {
        return Ok(Vec::new());
    }
    let mut q=db.prepare("SELECT k FROM entries WHERE kind='webhook' AND json_extract(v,'$.active')=1 ORDER BY k").map_err(storage)?;
    q.query_map([], |r| r.get(0))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

fn reconcile_webhooks(path: &Path, decision: &Value) -> Result<()> {
    let hooks = active_webhooks(path)?;
    let choices = decision["webhooks"].as_object();
    require(
        hooks.len() == choices.map_or(0, |v| v.len()),
        "请逐项核对恢复副本中的活跃 Webhook",
    )?;
    if hooks.is_empty() {
        return Ok(());
    }
    let mut db = Connection::open(path).map_err(storage)?;
    let tx = db.transaction().map_err(storage)?;
    for id in hooks {
        let choice = &decision["webhooks"][&id];
        require(
            choice["evidence"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
            "缺少 Webhook 核对依据",
        )?;
        match choice["action"].as_str() {
            Some("keep") => continue,
            Some("revoke") => {
                tx.execute("UPDATE entries SET v=json_remove(json_set(v,'$.active',json('false')),'$.secret')
                    WHERE kind='webhook' AND k=?1",[&id]).map_err(storage)?;
                tx.execute(
                    "UPDATE outbox SET state='dead',last_error='webhook revoked at recovery'
                    WHERE webhook=?1 AND state IN ('pending','sending')",
                    [&id],
                )
                .map_err(storage)?;
            }
            _ => return Err(err("storage", "Webhook 核对结果须为 keep 或 revoke")),
        }
    }
    tx.commit().map_err(storage)
}

pub fn admit(data: &Path, receipt: &Path) -> Result<Value> {
    let hold = data.join(HOLD);
    let current: Value = assets::readable_json(&hold)?;
    let decision: Value = assets::readable_json(receipt)?;
    let files = inventory(data)?;
    require(
        current["state"] == "quarantined"
            && (current["copy"] == digest(&files)?
                || current["copy"] == digest(&managed_files(files))?)
            && decision["copy"] == current["copy"]
            && decision["manifest"] == current["manifest"]
            && decision["old_writer_stopped"] == true
            && decision["journal_checked"] == true
            && decision["reauthorized"] == true
            && decision["operator"]
                .as_str()
                .is_some_and(|v| !v.trim().is_empty())
            && decision["evidence"]
                .as_str()
                .is_some_and(|v| !v.trim().is_empty()),
        "恢复副本、接管或增量核对依据不完整",
    )?;
    let pending = current["pending"]
        .as_array()
        .ok_or_else(|| err("storage", "待核对清单无效"))?;
    let resolutions = decision["resolutions"]
        .as_object()
        .ok_or_else(|| err("storage", "缺少在途核对记录"))?;
    require(
        pending.len() == resolutions.len()
            && pending.iter().all(|item| {
                item.as_str()
                    .and_then(|key| resolutions.get(key))
                    .and_then(Value::as_str)
                    .is_some_and(|v| !v.trim().is_empty())
            }),
        "仍有待核对的在途动作",
    )?;
    reconcile_webhooks(&data.join("core").join(SERVICES), &decision)?;
    assets::json_file(
        &data.join(".devdesk-recovery-receipt"),
        &json!({"snapshot":current,"reconciliation":decision}),
    )?;
    fs::remove_file(hold).map_err(storage)?;
    assets::sync_dir(data)?;
    Ok(json!({"state":"admitted","cut_ms":current["cut_ms"]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn live(base: &Path) -> Connection {
        let core = base.join("core");
        let discussion = core.join("conversations/global");
        fs::create_dir_all(&discussion).unwrap();
        fs::create_dir_all(core.join("projects")).unwrap();
        fs::write(core.join("projects/.DS_Store"), b"finder metadata").unwrap();
        for dir in [&core, &discussion] {
            fs::write(dir.join(".devdesk-dataset"), "devdesk-profile-runtime-v2\n").unwrap();
        }
        Connection::open(core.join(GLOBAL_FILE))
            .unwrap()
            .execute_batch(include_str!("../../../../../sql/global/schema.sql"))
            .unwrap();
        let source = Connection::open(discussion.join(PROJECT_FILE)).unwrap();
        source
            .execute_batch(include_str!("../../../../../sql/project/schema.sql"))
            .unwrap();
        source
    }

    #[test]
    fn online_copy_pins_committed_wal_and_fences_interrupted_restore() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("live");
        let source = live(&base);
        source.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; INSERT INTO events(target,kind,detail,time) VALUES('x','waiting','receipt',1);").unwrap();
        let out = tmp.path().join("sealed");
        let data = tmp.path().join("recovered");
        backup(&base, &out).unwrap();
        assert!(!out.join("core/projects/.DS_Store").exists());
        fs::write(out.join(".DS_Store"), b"new Finder metadata").unwrap();
        source
            .execute_batch(
                "INSERT INTO events(target,kind,detail,time) VALUES('y','after','later',2);",
            )
            .unwrap();
        let recovered = restore(&out, &data).unwrap();
        fs::write(data.join(".DS_Store"), b"other folder").unwrap();
        assert!(crate::core_data_root(&data).is_err());
        let receipt = tmp.path().join("reconcile.json");
        assets::json_file(&receipt, &json!({})).unwrap();
        assert!(admit(&data, &receipt).is_err());
        assets::json_file(&receipt,&json!({"copy":recovered["copy"],"manifest":recovered["manifest"],
        "old_writer_stopped":true,"journal_checked":true,"reauthorized":true,"operator":"test","evidence":"isolated rehearsal","resolutions":{}})).unwrap();
        admit(&data, &receipt).unwrap();
        let ready = crate::core_data_root(&data).unwrap();
        let db = read_only(&ready.join("conversations/global/project.sqlite3")).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM events", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            1
        );
        assert!(restore(&out, &data).is_err());
        fs::remove_file(out.join("core").join(GLOBAL_FILE)).unwrap();
        assert!(restore(&out, &tmp.path().join("damaged")).is_err());
        assert_eq!(
            source
                .query_row("SELECT count(*) FROM events", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            2
        );
    }

    #[test]
    fn service_ledger_is_copied_at_the_cut_and_its_open_work_needs_reconciliation() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("live");
        let _source = live(&base);
        let ledger = Connection::open(base.join("core").join(SERVICES)).unwrap();
        ledger
            .execute_batch(
                "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
                CREATE TABLE requests(id TEXT PRIMARY KEY,status TEXT NOT NULL);
                CREATE TABLE outbox(id INTEGER PRIMARY KEY,webhook TEXT NOT NULL,state TEXT NOT NULL);
                INSERT INTO requests VALUES('done','completed'),('bad','failed'),('gone','cancelled'),
                  ('stuck','blocked'),('wait','waiting_interaction');
                INSERT INTO outbox(webhook,state) VALUES('sent','delivered'),('lost','dead'),
                  ('hook','pending'),('hook','sending');",
            )
            .unwrap();
        let out = tmp.path().join("sealed");
        let receipt = backup(&base, &out).unwrap();
        let open = json!([
            "services/request/stuck",
            "services/request/wait",
            "services/webhook/hook"
        ]);
        assert_eq!(receipt["pending"], open);
        ledger
            .execute_batch("INSERT INTO requests VALUES('later','queued')")
            .unwrap();
        let data = tmp.path().join("recovered");
        assert_eq!(restore(&out, &data).unwrap()["pending"], open);
        let copy = read_only(&data.join("core").join(SERVICES)).unwrap();
        assert_eq!(
            copy.query_row("SELECT count(*) FROM requests", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            5
        );
    }

    #[test]
    fn recovery_requires_an_explicit_decision_even_for_idle_webhooks() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("live");
        let _source = live(&base);
        let ledger = Connection::open(base.join("core").join(SERVICES)).unwrap();
        ledger
            .execute_batch(
                r#"CREATE TABLE entries(kind TEXT,k TEXT,v TEXT);
            CREATE TABLE outbox(webhook TEXT,state TEXT,last_error TEXT);
            INSERT INTO entries VALUES ('webhook','idle','{"active":true,"secret":"test1"}'),
              ('webhook','queued','{"active":true,"secret":"test2"}');
            INSERT INTO outbox VALUES('queued','sending',NULL);"#,
            )
            .unwrap();
        let backup_dir = tmp.path().join("backup");
        backup(&base, &backup_dir).unwrap();
        let data = tmp.path().join("copy");
        let copy = restore(&backup_dir, &data).unwrap();
        assert_eq!(copy["active_webhooks"], json!(["idle", "queued"]));
        let receipt = tmp.path().join("receipt");
        let mut decision = json!({"manifest":copy["manifest"],"copy":copy["copy"],"operator":"tester","evidence":"journal",
            "old_writer_stopped":true,"journal_checked":true,"reauthorized":true,
            "resolutions":{"services/webhook/queued":"withdrawn"},
            "webhooks":{"queued":{"action":"revoke","evidence":"revocation"}}});
        assets::json_file(&receipt, &decision).unwrap();
        assert!(admit(&data, &receipt).is_err());
        decision["webhooks"]["idle"] = json!({"action":"keep","evidence":"owner confirmed"});
        fs::write(&receipt, decision.to_string()).unwrap();
        admit(&data, &receipt).unwrap();
        let path = data.join("core").join(SERVICES);
        assert_eq!(active_webhooks(&path).unwrap(), ["idle"]);
        let db = read_only(&path).unwrap();
        assert!(
            db.query_row(
                "SELECT json_extract(v,'$.secret') IS NULL FROM entries WHERE k='queued'",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
        );
        assert_eq!(
            db.query_row("SELECT state FROM outbox", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "dead"
        );
    }

    #[test]
    fn a_service_ledger_from_before_webhooks_is_backed_up() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("live");
        let _source = live(&base);
        Connection::open(base.join("core").join(SERVICES))
            .unwrap()
            .execute_batch(
                "CREATE TABLE requests(id TEXT PRIMARY KEY,status TEXT NOT NULL);
                INSERT INTO requests VALUES('open','running');",
            )
            .unwrap();
        let out = tmp.path().join("sealed");
        let receipt = backup(&base, &out).unwrap();
        assert_eq!(receipt["pending"], json!(["services/request/open"]));
        assert!(out.join("core").join(SERVICES).is_file());
    }
}
