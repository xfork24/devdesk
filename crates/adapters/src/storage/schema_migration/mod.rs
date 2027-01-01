//! Explicit offline dataset upgrades. The journal is the commit decision for
//! the whole set; each database replacement is atomic on its own filesystem.
use super::*;
use rusqlite::{OpenFlags, backup::Backup};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;

mod assets;
mod driver_names;
pub mod online;
mod schema;
pub use schema::register_project_v64_migration;
pub(crate) use schema::upgrade_archived_view;

const JOURNAL: &str = ".devdesk-schema-migration.json";
const RESERVATION: &str = ".devdesk-schema-migration-project.json";
const PROJECT_FILE: &str = "project.sqlite3";
const GLOBAL_FILE: &str = "global.sqlite3";
const REGISTRY: &str = "domain-packages.sqlite3";
/// The Host's service ledger: requests, events, grants and webhook deliveries.
const SERVICES: &str = "domain-services.sqlite3";
const FORMAT: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Global,
    Project,
    Discussion,
}

impl Kind {
    fn target(self) -> u32 {
        if self == Self::Global {
            catalog::GLOBAL_SCHEMA_VERSION
        } else {
            PROJECT_SCHEMA_VERSION
        }
    }
    fn file(self) -> &'static str {
        if self == Self::Global {
            GLOBAL_FILE
        } else {
            PROJECT_FILE
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Plan,
    Upgrade,
    UpgradeGlobal,
    Rollback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Target {
    directory: PathBuf,
    kind: Kind,
    owner: Option<String>,
    version: u32,
    /// The database has the current layout but still stores a former driver name.
    #[serde(default)]
    stale_names: bool,
}

impl Target {
    fn pending(&self) -> bool {
        self.version != self.kind.target() || self.stale_names
    }
    fn database(&self) -> PathBuf {
        self.directory.join(self.kind.file())
    }
    fn directory_identity(&self) -> Result<(u64, u64)> {
        let metadata = fs::metadata(&self.directory).map_err(storage)?;
        Ok((metadata.dev(), metadata.ino()))
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Item {
    source: Target,
    target_version: u32,
    directory_identity: (u64, u64),
    source_sha256: String,
    target_sha256: String,
    wal_sha256: Option<String>,
    assets: Vec<assets::Asset>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    format: u32,
    id: String,
    core: PathBuf,
    backup: PathBuf,
    rollback: bool,
    items: Vec<Item>,
    retained: Vec<Retained>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Retained {
    source: Target,
    snapshot_sha256: String,
    assets: Vec<assets::Asset>,
}

pub(super) fn require_no_pending(root: &Path) -> Result<()> {
    for name in [JOURNAL, RESERVATION] {
        reject_symlink(&root.join(name))?;
        if root.join(name).try_exists().map_err(storage)? {
            return Err(err(
                "storage_migration_pending",
                "数据集存在未完成的离线迁移；请执行 storage migrate 或 storage rollback",
            ));
        }
    }
    Ok(())
}

/// Code of an error that the offline upgrade solves.
pub(super) const UNCONVERTED: &str = "storage_conversion_required";

/// The Host works on converted data only: it never guesses at a former driver name.
pub(super) fn require_converted(db: &Connection) -> Result<()> {
    if driver_names::stale(db)? {
        return Err(err(
            UNCONVERTED,
            "数据尚未转换：项目库仍保存旧的调度方式名称（agent、agent_auto）",
        ));
    }
    Ok(())
}

/// Adds the exact command to an error the offline upgrade solves. `core` is the directory of
/// the global database, which a data directory holds as `core`.
pub(super) fn with_command(core: &Path, mut error: Error) -> Error {
    if error.code == UNCONVERTED {
        let data = core.parent().filter(|_| core.ends_with("core"));
        error.message = format!(
            "{}。请先停止 Host，再执行：devdesk-host storage migrate --data '{}'",
            error.message,
            data.unwrap_or(core).display()
        );
    }
    error
}

pub(super) fn check_old_filename(root: &Path) -> Result<()> {
    if root.join(PROJECT_FILE).try_exists().map_err(storage)? {
        return Ok(());
    }
    require(
        !root
            .join("engineering.sqlite3")
            .try_exists()
            .map_err(storage)?,
        format!("旧工程数据库需要使用对应版本只读导出：{}", root.display()),
    )
}

fn read_only(path: &Path) -> Result<Connection> {
    reject_symlink(path)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        reject_symlink(&path.with_file_name(format!(
            "{}{suffix}",
            path.file_name().unwrap().to_string_lossy()
        )))?;
    }
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(storage)
}

fn version(db: &Connection) -> Result<u32> {
    db.pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(storage)
}

fn global_projects(db: &Connection) -> Result<Vec<(String, bool)>> {
    let mut statement = db
        .prepare("SELECT id, project IS NOT NULL FROM project_catalog ORDER BY id")
        .map_err(storage)?;
    statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

fn project_targets(core: &Path, db: &Connection) -> Result<Vec<Target>> {
    let mut targets = Vec::new();
    let mut owners: BTreeSet<_> = domain_packages::externally_stored_projects(core)?
        .into_iter()
        .collect();
    let catalog = global_projects(db)?;
    owners.extend(catalog.iter().map(|(owner, _)| owner.clone()));
    // Resolve registered roots with the Host's ownership checks. A copied
    // project that lacks a binding cannot be inferred from its directory alone.
    let roots =
        std::iter::once(core.to_owned()).chain(domain_packages::migration_project_roots(core)?);
    for root in roots {
        let projects = root.join("projects");
        reject_symlink(&projects)?;
        if !projects.try_exists().map_err(storage)? {
            continue;
        }
        for entry in fs::read_dir(&projects).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            reject_symlink(&entry.path())?;
            // Finder may create a regular .DS_Store alongside the project
            // directories. Never interpret such a file as a directory.
            if entry.file_name() == ".DS_Store" && entry.file_type().map_err(storage)?.is_file() {
                continue;
            }
            check_old_filename(&entry.path())?;
            if entry
                .path()
                .join(PROJECT_FILE)
                .try_exists()
                .map_err(storage)?
            {
                let owner = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| err("storage", "项目路径无效"))?;
                require(
                    SqliteStore::project_path(core, &owner)? == entry.path(),
                    format!(
                        "项目 {owner} 存在未登记的数据库副本：{}",
                        entry.path().display()
                    ),
                )?;
                owners.insert(owner);
            }
        }
    }
    for owner in owners {
        let directory = match SqliteStore::project_path(core, &owner) {
            Ok(directory) => directory,
            Err(error)
                if error.code == domain_packages::DOMAIN_STORAGE_UNAVAILABLE
                    && catalog::setting(db, &GlobalStore::project_removal_key(&owner).id)?
                        == Some(json!(true)) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        check_old_filename(&directory)?;
        if directory.join(PROJECT_FILE).try_exists().map_err(storage)? {
            targets.push(Target {
                directory,
                kind: Kind::Project,
                owner: Some(owner),
                version: 0,
                stale_names: false,
            });
        } else if catalog
            .iter()
            .any(|(id, published)| id == &owner && *published)
        {
            require(
                catalog::setting(db, &GlobalStore::project_removal_key(&owner).id)?
                    == Some(json!(true)),
                format!("项目 {owner} 的数据库缺失"),
            )?;
        }
    }
    let directory = SqliteStore::global_discussion_path(core)?;
    check_old_filename(&directory)?;
    if directory.join(PROJECT_FILE).try_exists().map_err(storage)? {
        targets.push(Target {
            directory,
            kind: Kind::Discussion,
            owner: Some(GLOBAL_DISCUSSION_NAMESPACE.into()),
            version: 0,
            stale_names: false,
        });
    }
    Ok(targets)
}

fn lock_targets(core: &Path, targets: &[Target]) -> Result<Vec<File>> {
    let mut directories = BTreeSet::new();
    let mut databases = BTreeSet::new();
    for target in targets {
        let path = &target.directory;
        require(
            path.canonicalize().map_err(storage)? == *path,
            format!("数据库目录身份不符：{}", path.display()),
        )?;
        require(directories.insert(path), "多个迁移目标共用同一目录")?;
        reject_symlink(&target.database())?;
        let meta = fs::metadata(target.database()).map_err(storage)?;
        require(
            meta.is_file() && meta.nlink() == 1 && databases.insert((meta.dev(), meta.ino())),
            "迁移数据库必须是独立的普通文件",
        )?;
    }
    directories
        .into_iter()
        .filter(|path| path.as_path() != core)
        .map(|dir| lock_dataset(dir).map(|(_, lock)| lock))
        .collect()
}

fn check_owner(db: &Connection, target: &Target) -> Result<()> {
    if let Some(owner) = &target.owner {
        let wrong: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id<>?1)",
                [owner],
                |row| row.get(0),
            )
            .map_err(storage)?;
        require(!wrong, format!("项目库身份不匹配：{owner}"))?;
    }
    Ok(())
}

fn checked_targets(core: &Path, action: Action) -> Result<(Vec<Target>, Vec<File>)> {
    let path = core.join(GLOBAL_FILE);
    if !path.try_exists().map_err(storage)? {
        return Ok((Vec::new(), Vec::new()));
    }
    let db = read_only(&path)?;
    let global_version = version(&db)?;
    schema::check(&db, Kind::Global, global_version)?;
    let mut targets = if action == Action::UpgradeGlobal {
        Vec::new()
    } else {
        project_targets(core, &db)?
    };
    targets.insert(
        0,
        Target {
            directory: core.into(),
            kind: Kind::Global,
            owner: None,
            version: global_version,
            stale_names: false,
        },
    );
    drop(db);
    let locks = lock_targets(core, &targets)?;
    for target in &mut targets {
        require_no_pending(&target.directory)?;
        let db = read_only(&target.database())?;
        target.version = version(&db)?;
        target.stale_names = target.kind != Kind::Global
            && target.version == target.kind.target()
            && driver_names::stale(&db)?;
        schema::check(&db, target.kind, target.version)
            .and_then(|()| check_owner(&db, target))
            .map_err(|e| {
                e.with_context("migration target",
                json!({"database":target.database(),"version":target.version,"owner":target.owner}))
            })?;
    }
    Ok((targets, locks))
}

fn backup_dir(core: &Path) -> Result<PathBuf> {
    let parent = core
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| err("storage", "数据集需要有可用于备份的父目录"))?;
    let base = parent.join(".devdesk-storage-backups");
    reject_symlink(&base)?;
    if let Err(error) = fs::DirBuilder::new().create(&base)
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(storage(error));
    }
    require(base.is_dir(), "无法使用数据集外备份目录")?;
    let directory = base.join(uuid::Uuid::new_v4().to_string());
    assets::mkdir(&directory)?;
    assets::sync_dir(&base)?;
    assets::sync_dir(parent)?;
    Ok(directory)
}

fn candidate(target: &Target, id: &str) -> PathBuf {
    target
        .directory
        .join(format!(".devdesk-schema-{id}.sqlite3"))
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    path.with_file_name(format!(
        "{}{suffix}",
        path.file_name().unwrap().to_string_lossy()
    ))
}

fn verify_assets(db: &Connection, target: &Target) -> Result<()> {
    if target.kind == Kind::Global {
        let registry = target.directory.join(REGISTRY);
        if registry.try_exists().map_err(storage)? {
            let registry = read_only(&registry)?;
            schema::integrity(&registry)?;
            let mut query = registry
                .prepare("SELECT digest FROM domain_packages")
                .map_err(storage)?;
            let packages = query
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(storage)?;
            for package in packages {
                let expected = package.map_err(storage)?;
                domain_packages::registered_archive(&registry, &target.directory, &expected)?;
            }
        }
    } else {
        payload_store::verify_migration_bodies(db)?;
        history_archive::verify_migration_history(db)?;
        feature_pack::verify_migration_packs(db, &target.directory)?;
        let files = FileArtifacts::new(target.directory.clone());
        for artifact in load_table::<Artifact>(db, "artifacts")? {
            require(
                files.read_bound(db, &artifact)?.is_some(),
                format!("产物 {} 正文缺失", artifact.id),
            )?;
        }
    }
    Ok(())
}

type Boundary<'a> = &'a mut dyn FnMut(&str) -> Result<()>;

fn prepare(target: &Target, backup: &Path, id: &str, boundary: Boundary<'_>) -> Result<Item> {
    let source = target.database();
    let wal = sibling(&source, "-wal");
    let wal_sha256 =
        if wal.try_exists().map_err(storage)? && fs::metadata(&wal).map_err(storage)?.len() > 0 {
            let raw = backup.join("before-checkpoint");
            assets::mkdir(&raw)?;
            assets::copy(&source, &raw.join(target.kind.file()))?;
            let wal_copy = raw.join(wal.file_name().unwrap());
            assets::copy(&wal, &wal_copy)?;
            schema::integrity(&read_only(&raw.join(target.kind.file()))?)?;
            assets::sync_dir(&raw)?;
            Some(assets::hash(&wal_copy)?.1)
        } else {
            None
        };
    boundary("checkpoint")?;
    {
        let db = Connection::open_with_flags(&source, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(storage)?;
        let busy: i64 = db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
            .map_err(storage)?;
        require(busy == 0, "SQLite 数据库仍有读写连接，无法切换")?;
    }
    let original = backup.join("original.sqlite3");
    let source_sha256 = assets::hash(&source)?.1;
    assets::copy(&source, &original)?;
    require(
        assets::hash(&original)?.1 == source_sha256,
        "原库备份摘要不符",
    )?;
    let original_db = read_only(&original)?;
    schema::integrity(&original_db)?;
    drop(original_db);
    let asset_dir = backup.join("assets");
    assets::mkdir(&asset_dir)?;
    let assets = assets::inventory(&target.directory, target.kind, Some(&asset_dir))?;
    boundary("copy")?;
    let pending = tempfile::NamedTempFile::new_in(&target.directory).map_err(storage)?;
    std::io::copy(
        &mut File::open(&original).map_err(storage)?,
        &mut pending.as_file(),
    )
    .map_err(storage)?;
    let mut db = Connection::open(pending.path()).map_err(storage)?;
    db.execute_batch(
        "PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA foreign_keys=OFF;",
    )
    .map_err(storage)?;
    schema::upgrade(&mut db, target)?;
    boundary("validate")?;
    schema::check(&db, target.kind, target.kind.target())?;
    check_owner(&db, target)?;
    verify_assets(&db, target)?;
    drop(db);
    pending.as_file().sync_all().map_err(storage)?;
    let target_sha256 = assets::hash(pending.path())?.1;
    pending
        .persist_noclobber(candidate(target, id))
        .map_err(storage)?;
    assets::sync_dir(&target.directory)?;
    assets::sync_dir(&asset_dir)?;
    assets::sync_dir(backup)?;
    Ok(Item {
        source: target.clone(),
        source_sha256,
        target_sha256,
        wal_sha256,
        assets,
        directory_identity: target.directory_identity()?,
        target_version: target.kind.target(),
    })
}

fn retain(target: &Target, directory: &Path) -> Result<Retained> {
    assets::mkdir(directory)?;
    let source = read_only(&target.database())?;
    verify_assets(&source, target)?;
    let path = directory.join("original.sqlite3");
    let mut snapshot = Connection::open(&path).map_err(storage)?;
    Backup::new(&source, &mut snapshot)
        .map_err(storage)?
        .run_to_completion(512, std::time::Duration::from_millis(5), None)
        .map_err(storage)?;
    snapshot
        .execute_batch("PRAGMA journal_mode=DELETE")
        .map_err(storage)?;
    schema::integrity(&snapshot)?;
    drop(snapshot);
    File::open(&path)
        .and_then(|file| file.sync_all())
        .map_err(storage)?;
    let asset_dir = directory.join("assets");
    assets::mkdir(&asset_dir)?;
    let files = assets::inventory(&target.directory, target.kind, Some(&asset_dir))?;
    assets::sync_dir(&asset_dir)?;
    assets::sync_dir(directory)?;
    Ok(Retained {
        source: target.clone(),
        snapshot_sha256: assets::hash(&path)?.1,
        assets: files,
    })
}

fn entry_dir(journal: &Journal, index: usize) -> PathBuf {
    journal.backup.join(index.to_string())
}

fn ensure_no_wal(db: &Path) -> Result<()> {
    for suffix in ["-wal", "-journal"] {
        let path = sibling(db, suffix);
        reject_symlink(&path)?;
        if path.try_exists().map_err(storage)? {
            require(
                fs::metadata(path).map_err(storage)?.len() == 0,
                format!("数据库有新的日志，停止切换：{}", db.display()),
            )?;
        }
    }
    Ok(())
}

fn resume_locked(
    core: &Path,
    mut journal: Journal,
    action: Action,
    boundary: Boundary<'_>,
    _locks: Vec<File>,
) -> Result<Value> {
    require(
        journal.core == core
            && journal.format == FORMAT
            && uuid::Uuid::parse_str(&journal.id).is_ok(),
        "迁移清单与当前 Core 目录不符",
    )?;
    require(
        journal.backup.parent().is_some_and(|parent| {
            parent
                .file_name()
                .is_some_and(|name| name == ".devdesk-storage-backups")
        }) && journal
            .backup
            .file_name()
            .is_some_and(|part| part == journal.id.as_str()),
        "迁移备份目录身份不符",
    )?;
    reject_symlink(&journal.backup)?;

    let receipt_path = journal.backup.join("receipt.json");
    if receipt_path.try_exists().map_err(storage)? {
        require(action != Action::Rollback, "此迁移已经完成切换，不能再回退")?;
        let receipt: Value = assets::readable_json(&receipt_path)?;
        require(
            receipt["journal"] == json!(&journal),
            "完成回执与迁移清单不符",
        )?;
        finish(core, &journal)?;
        return Ok(receipt);
    }
    for (index, item) in journal.items.iter().enumerate() {
        let db = item.source.database();
        require(
            item.source.directory_identity()? == item.directory_identity,
            "迁移目标目录已经替换",
        )?;
        ensure_no_wal(&db)?;
        let hash = assets::hash(&db)?.1;
        require(
            hash == item.source_sha256 || hash == item.target_sha256,
            "迁移目标在停机后已变化",
        )?;
        require(
            assets::hash(&entry_dir(&journal, index).join("original.sqlite3"))?.1
                == item.source_sha256,
            "原库备份已经变化",
        )?;
        require(
            assets::unchanged(
                assets::inventory(&item.source.directory, item.source.kind, None)?,
                &item.assets,
            ),
            "需保留的资产已变化，请先核对迁移备份",
        )?;
        let pending = candidate(&item.source, &journal.id);
        if action != Action::Rollback && !journal.rollback && hash != item.target_sha256 {
            require(
                assets::hash(&pending)?.1 == item.target_sha256,
                "候选库摘要不符",
            )?;
        }
        if item.source.kind != Kind::Global {
            let reservation = item.source.directory.join(RESERVATION);
            if reservation.try_exists().map_err(storage)? {
                let owner: String = assets::readable_json(&reservation)?;
                require(owner == journal.id, "项目由另一个离线迁移保留")?;
            } else {
                assets::json_file(&reservation, &journal.id)?;
            }
        }
    }
    if action == Action::Rollback && !journal.rollback {
        journal.rollback = true;
        assets::json_file(&core.join(JOURNAL), &journal)?;
    }
    for (index, item) in journal.items.iter().enumerate() {
        let db = item.source.database();
        let pending = candidate(&item.source, &journal.id);
        let desired = if journal.rollback {
            &item.source_sha256
        } else {
            &item.target_sha256
        };
        if assets::hash(&db)?.1 != *desired {
            ensure_no_wal(&db)?;
            if journal.rollback {
                let file =
                    tempfile::NamedTempFile::new_in(&item.source.directory).map_err(storage)?;
                let original = entry_dir(&journal, index).join("original.sqlite3");
                std::io::copy(
                    &mut File::open(&original).map_err(storage)?,
                    &mut file.as_file(),
                )
                .map_err(storage)?;
                file.as_file().sync_all().map_err(storage)?;
                file.persist(&db).map_err(storage)?;
            } else {
                fs::rename(&pending, &db).map_err(storage)?;
            }
            assets::sync_dir(&item.source.directory)?;
            boundary("switch")?;
        }
    }
    let receipt = json!({"state":if journal.rollback {"rolled_back"} else {"upgraded"},
        "journal":journal});
    assets::json_file(&receipt_path, &receipt)?;
    finish(core, &journal)?;
    Ok(receipt)
}

fn finish(core: &Path, journal: &Journal) -> Result<()> {
    for item in &journal.items {
        let reservation = item.source.directory.join(RESERVATION);
        if reservation.try_exists().map_err(storage)? {
            let owner: String = assets::readable_json(&reservation)?;
            require(owner == journal.id, "项目由另一个离线迁移保留")?;
            fs::remove_file(reservation).map_err(storage)?;
        }
        let path = candidate(&item.source, &journal.id);
        reject_symlink(&path)?;
        if path.try_exists().map_err(storage)? {
            fs::remove_file(&path).map_err(storage)?;
        }
        assets::sync_dir(&item.source.directory)?;
    }
    fs::remove_file(core.join(JOURNAL)).map_err(storage)?;
    assets::sync_dir(core)
}

pub fn run(data: &Path, action: Action) -> Result<Value> {
    run_with(data, action, &mut |_| Ok(()))
}

fn run_with(data: &Path, action: Action, boundary: Boundary<'_>) -> Result<Value> {
    let core = core_data_root(data)?;
    if !core.try_exists().map_err(storage)? {
        require(action != Action::Rollback, "没有待回退的存储迁移")?;
        return Ok(json!({"state":"unchanged","databases":[]}));
    }
    let (core, _dataset_lock) = lock_dataset(&core)?;
    let path = core.join(JOURNAL);
    reject_symlink(&path)?;
    if path.try_exists().map_err(storage)? {
        let journal: Journal = assets::readable_json(&path)?;
        if action == Action::Plan {
            return Ok(json!({"state":"pending","journal":journal}));
        }
        require(
            action != Action::UpgradeGlobal
                || journal
                    .items
                    .iter()
                    .all(|item| item.source.kind == Kind::Global),
            "有待完成的项目迁移，请使用 storage migrate 或 storage rollback",
        )?;
        let targets: Vec<_> = journal
            .items
            .iter()
            .map(|item| item.source.clone())
            .collect();
        let locks = lock_targets(&core, &targets)?;
        return resume_locked(&core, journal, action, boundary, locks);
    }
    require(action != Action::Rollback, "没有待回退的存储迁移")?;
    let (targets, locks) = checked_targets(&core, action)?;
    if action == Action::Plan {
        let mut plan = Vec::new();
        for target in &targets {
            let db = read_only(&target.database())?;
            verify_assets(&db, target)?;
            let wal = sibling(&target.database(), "-wal");
            plan.push(
                json!({"source":target, "target_version":target.kind.target(),
                "wal_bytes":fs::metadata(wal).map(|m| m.len()).unwrap_or(0),
                "assets":assets::inventory(&target.directory,target.kind,None)?}),
            );
        }
        return Ok(json!({"state":"planned","databases":plan}));
    }
    let changes: Vec<_> = targets.iter().filter(|target| target.pending()).collect();
    if changes.is_empty() {
        return Ok(json!({"state":"unchanged","databases":targets}));
    }
    let backup = backup_dir(&core)?;
    let id = backup.file_name().unwrap().to_string_lossy().into_owned();
    let mut journal = Journal {
        format: FORMAT,
        id,
        core: core.clone(),
        backup,
        rollback: false,
        items: Vec::new(),
        retained: Vec::new(),
    };
    let staged = (|| {
        for (index, target) in changes.iter().enumerate() {
            let dir = entry_dir(&journal, index);
            assets::mkdir(&dir)?;
            let item = prepare(target, &dir, &journal.id, boundary)?;
            journal.items.push(item);
        }
        for target in targets.iter().filter(|target| !target.pending()) {
            let directory = journal
                .backup
                .join(format!("retained-{}", journal.retained.len()));
            journal.retained.push(retain(target, &directory)?);
        }
        assets::json_file(&journal.backup.join("prepared.json"), &journal)?;
        assets::json_file(&path, &journal)
    })();
    if let Err(error) = staged {
        if !path.exists() {
            for item in &journal.items {
                let _ = fs::remove_file(candidate(&item.source, &journal.id));
            }
        }
        return Err(error.with_context("offline migration", json!({"backup":journal.backup})));
    }
    // The dataset lock remains held. Keep the same project locks through the
    // first switch, so another dataset cannot open a shared path in between.
    resume_locked(&core, journal, action, boundary, locks)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod v67_tests;
