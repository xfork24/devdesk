//! Optional external project storage. A project's root is fixed when it is bound.
use super::*;

const REGISTRY: &str = "domain-packages.sqlite3";
const OWNER: &str = ".devdesk-domain-storage";
pub const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS domain_storage(
        package_id TEXT PRIMARY KEY, data_root TEXT, revision INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS domain_project_storage(
        project TEXT PRIMARY KEY REFERENCES domain_projects(project), data_root TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS domain_detached_projects(
        project TEXT PRIMARY KEY REFERENCES domain_projects(project));";

/// Older registries discarded the manifest on uninstall. An external project's
/// pinned root still carries the original domain ID in its ownership marker.
pub(super) fn restore_package_identities(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction().map_err(storage)?;
    let candidates = {
        let mut query = tx
            .prepare(
                "SELECT DISTINCT d.digest,s.data_root FROM domain_projects d
             JOIN domain_project_storage s ON s.project=d.project
             LEFT JOIN domain_package_identities p ON p.digest=d.digest
             WHERE p.digest IS NULL",
            )
            .map_err(storage)?;
        query
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?
    };
    let mut recovered = BTreeMap::<String, Option<String>>::new();
    for (digest, path) in candidates {
        let Ok(id) = storage_domain(Path::new(&path)) else {
            continue;
        };
        recovered
            .entry(digest)
            .and_modify(|previous| {
                if previous.as_deref() != Some(id.as_str()) {
                    *previous = None;
                }
            })
            .or_insert(Some(id));
    }
    for (digest, id) in recovered {
        if let Some(id) = id {
            tx.execute(
                "INSERT INTO domain_package_identities VALUES(?,?)",
                params![digest, id],
            )
            .map_err(storage)?;
        }
    }
    tx.commit().map_err(storage)
}

impl DomainPackages {
    /// Called under the active package lease held by the project opener.
    pub fn project_import_root(&self, digest: &str) -> Result<PathBuf> {
        let db = self.registry_connection()?;
        let package: String = db
            .query_row(
                "SELECT id FROM domain_packages WHERE digest=?",
                [digest],
                |row| row.get(0),
            )
            .map_err(storage)?;
        project_import_root(&db, &self.data_parent, &package)
    }

    pub fn storage(&self, domain_id: Option<&str>, epoch: u64) -> Result<Value> {
        let (slot, clock_epoch) = self.resolve_slot(domain_id, epoch)?;
        let guard = self.read_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        self.storage_view(&*self.registry_connection()?, &entry.package)
    }

    pub fn with_configured_storage(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
        action: impl FnOnce(&str, &Path) -> Result<()>,
    ) -> Result<()> {
        let (slot, clock_epoch) = match self.resolve_slot(domain_id, epoch) {
            Ok(resolved) => resolved,
            Err(error) if error.code == "domain_inactive" && domain_id.is_none() => return Ok(()),
            Err(error) => return Err(error),
        };
        let guard = self.read_slot(&slot)?;
        let Some(entry) = guard.as_ref() else {
            return Ok(());
        };
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let root = match self.project_import_root(&entry.package.digest) {
            Ok(root) => root,
            Err(error) if error.code == DOMAIN_STORAGE_UNAVAILABLE => return Ok(()),
            Err(error) => return Err(error),
        };
        action(&entry.package.digest, &root)
    }

    pub fn configure_storage(
        &self,
        global: &crate::GlobalStore,
        domain_id: Option<&str>,
        epoch: u64,
        expected_revision: u64,
        path: Option<&Path>,
    ) -> Result<(Value, Vec<Id>)> {
        let (slot, clock_epoch) = self.resolve_slot(domain_id, epoch)?;
        // Storage binding changes must exclude project opens for this domain.
        let guard = self.write_slot(&slot)?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let package = entry.package.as_ref();
        let db = self.registry_connection()?;
        let (current, revision) = storage_setting(&db, &package.manifest.id)?;
        if revision != expected_revision {
            return Err(err(
                "revision_conflict",
                "领域数据目录已修改，请重新读取设置",
            ));
        }
        let parent = if let Some(path) = path {
            require(path.is_absolute(), "请输入 Host 所在机器上的绝对路径")?;
            crate::data_parent(path)?
        } else {
            self.data_parent.clone()
        };
        let target = claim_root(&parent, &package.manifest.id)?;
        let configured = if parent == self.data_parent {
            None
        } else {
            Some(
                target
                    .to_str()
                    .ok_or_else(|| err("invalid_params", "目录路径需要使用 UTF-8"))?,
            )
        };
        let tx = db.unchecked_transaction().map_err(storage)?;
        recover_project_roots(&tx, &self.root, &package.manifest.id, &target, Some(global))?;
        if current.as_deref() != configured {
            tx.execute(
                "INSERT INTO domain_storage VALUES(?,?,?)
                 ON CONFLICT(package_id) DO UPDATE SET data_root=excluded.data_root, revision=excluded.revision",
                params![package.manifest.id, configured, next_epoch(revision)?],
            ).map_err(storage)?;
        }
        forget_missing_removed_roots(&tx, global)?;
        tx.commit().map_err(storage)?;
        let view = self.storage_view(&db, package)?;
        drop(db);
        Ok((view, self.projects(&package.manifest.id)?))
    }

    /// Run after startup recovery, before opening the registered projects.
    pub fn forget_missing_removed_roots(&self, global: &crate::GlobalStore) -> Result<()> {
        let db = self.registry_connection()?;
        let tx = db.unchecked_transaction().map_err(storage)?;
        forget_missing_removed_roots(&tx, global)?;
        tx.commit().map_err(storage)
    }

    /// Retry discovery when a project was copied into the configured root after startup.
    pub fn recover_project_from_storage(&self, digest: &str) -> Result<()> {
        let db = self.registry_connection()?;
        let package: String = db
            .query_row(
                "SELECT id FROM domain_packages WHERE digest=?",
                [digest],
                |row| row.get(0),
            )
            .map_err(storage)?;
        recover_configured_projects(&db, &self.root, &self.data_parent, &package)
    }

    fn storage_view(&self, db: &Connection, package: &Package) -> Result<Value> {
        let (configured_root, revision) = storage_setting(db, &package.manifest.id)?;
        let default_root = self.data_parent.join(&package.manifest.id);
        let target = configured_root
            .as_deref()
            .map_or(default_root.as_path(), Path::new);
        let mut query = db
            .prepare(
                "SELECT d.project, s.data_root
             FROM domain_projects d
             JOIN domain_package_identities p ON p.digest=d.digest
             JOIN domain_project_storage s ON s.project=d.project
             WHERE p.id=?1 AND NOT EXISTS(
                 SELECT 1 FROM domain_detached_projects x WHERE x.project=d.project)",
            )
            .map_err(storage)?;
        let projects = query
            .query_map([&package.manifest.id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(storage)?;
        let mut roots = BTreeMap::<String, usize>::new();
        for project in projects {
            let (id, root) = project.map_err(storage)?;
            if uuid::Uuid::parse_str(&id).is_ok()
                && SqliteStore::project_path_in(Path::new(&root), &id)
                    .is_ok_and(|path| path.join("project.sqlite3").is_file())
            {
                *roots.entry(root).or_default() += 1;
            }
        }
        let rows: Vec<_> = roots
            .into_iter()
            .filter(|(root, _)| validate_root(Path::new(root), Some(&package.manifest.id)).is_ok())
            .map(|(root, projects)| json!({"data_root":root, "projects":projects}))
            .collect();
        Ok(json!({
            "package_id":package.manifest.id, "revision":revision,
            "configured_root":configured_root.as_deref().and_then(|path| Path::new(path).parent()),
            "data_parent":&self.data_parent,
            "available": validate_root(target, Some(&package.manifest.id)).is_ok(),
            "data_root":target, "project_roots":rows
        }))
    }
}

fn forget_missing_removed_roots(db: &Connection, global: &crate::GlobalStore) -> Result<()> {
    let mut query = db
        .prepare(
            "SELECT s.project,s.data_root FROM domain_project_storage s
             JOIN domain_projects d ON d.project=s.project
             JOIN domain_package_identities p ON p.digest=d.digest
             LEFT JOIN domain_storage c ON c.package_id=p.id
             WHERE s.data_root IS NOT c.data_root
                AND NOT EXISTS (
                    SELECT 1 FROM domain_package_archives a
                    WHERE COALESCE(json_extract(a.location,'$.delivery.source.project_id'),
                                   json_extract(a.location,'$.source.project_id'))=s.project)",
        )
        .map_err(storage)?;
    let candidates = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    for (id, root) in candidates {
        if fs::symlink_metadata(root)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            && global.project_removed(&id)?
        {
            db.execute(
                "INSERT OR IGNORE INTO domain_detached_projects VALUES(?)",
                [&id],
            )
            .map_err(storage)?;
            db.execute("DELETE FROM domain_project_storage WHERE project=?", [&id])
                .map_err(storage)?;
        }
    }
    Ok(())
}

fn storage_setting(db: &Connection, package: &str) -> Result<(Option<String>, u64)> {
    Ok(db
        .query_row(
            "SELECT data_root,revision FROM domain_storage WHERE package_id=?",
            [package],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(storage)?
        .unwrap_or_default())
}

fn claim_root(parent: &Path, package: &str) -> Result<PathBuf> {
    require(
        is_identifier(package) && !package.eq_ignore_ascii_case("core"),
        "无效的领域数据目录名称",
    )?;
    let root = parent.join(package);
    reject_symlink(&root)?;
    fs::create_dir_all(&root).map_err(storage)?;
    let root = root.canonicalize().map_err(storage)?;
    let marker = root.join(OWNER);
    reject_symlink(&marker)?;
    if !marker.exists() {
        for entry in fs::read_dir(&root).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            require(
                entry.file_name() == ".DS_Store" && entry.file_type().map_err(storage)?.is_file(),
                "请使用空目录或已登记给当前领域的数据目录",
            )?;
        }
        let mut temporary = tempfile::NamedTempFile::new_in(&root).map_err(storage)?;
        // Keep the old field so older Hosts can still open directories they own.
        serde_json::to_writer(
            &mut temporary,
            &json!({"host_root":parent, "package_id":package}),
        )
        .map_err(storage)?;
        temporary.as_file().sync_all().map_err(storage)?;
        if let Err(error) = temporary.persist_noclobber(&marker)
            && error.error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(storage(error.error));
        }
    }
    validate_root(&root, Some(package))?;
    reject_symlink(&root.join("projects"))?;
    Ok(root)
}

fn storage_domain(root: &Path) -> Result<Id> {
    let mismatch = "领域项目数据目录归属不符";
    require(root.is_absolute(), mismatch)?;
    let canonical = root
        .canonicalize()
        .map_err(|error| root_error(root, error))?;
    require(canonical == root, mismatch)?;
    let marker = root.join(OWNER);
    reject_symlink(&marker)?;
    let metadata = fs::metadata(&marker).map_err(|error| root_error(root, error))?;
    require(metadata.is_file(), "领域数据目录登记标记无效")?;
    let file = fs::File::open(marker).map_err(|error| root_error(root, error))?;
    let owner: Value = serde_json::from_reader(file).map_err(storage)?;
    owner["package_id"]
        .as_str()
        .filter(|id| is_identifier(id))
        .map(str::to_owned)
        .ok_or_else(|| err("blocked", "领域数据目录登记标记缺少有效的领域 ID"))
}

fn root_error(root: &Path, error: std::io::Error) -> Error {
    match error.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => err(
            DOMAIN_STORAGE_UNAVAILABLE,
            format!("找不到领域数据目录或登记标记：{}", root.display()),
        ),
        _ => storage(error),
    }
}

fn validate_root(root: &Path, package: Option<&str>) -> Result<()> {
    let actual = storage_domain(root)?;
    require(
        package.is_none_or(|id| id == actual),
        "领域数据目录已登记给其他领域",
    )
}

pub(super) fn require_configured_storage(db: &Connection, package: &str) -> Result<()> {
    if let Some(path) = storage_setting(db, package)?.0 {
        validate_root(Path::new(&path), Some(package))?;
    }
    Ok(())
}

pub(super) fn project_import_root(
    db: &Connection,
    parent: &Path,
    package: &str,
) -> Result<PathBuf> {
    if let Some(path) = storage_setting(db, package)?.0 {
        let root = PathBuf::from(path);
        validate_root(&root, Some(package))?;
        Ok(root)
    } else {
        claim_root(parent, package)
    }
}

pub(super) fn recover_configured_projects(
    db: &Connection,
    host: &Path,
    parent: &Path,
    package: &str,
) -> Result<()> {
    let target = match project_import_root(db, parent, package) {
        Ok(target) => target,
        Err(error) if error.code == DOMAIN_STORAGE_UNAVAILABLE => return Ok(()),
        Err(error) => return Err(error),
    };
    let tx = db.unchecked_transaction().map_err(storage)?;
    recover_project_roots(&tx, host, package, &target, None)?;
    tx.commit().map_err(storage)
}

fn recover_project_roots(
    db: &Connection,
    host: &Path,
    package: &str,
    target: &Path,
    global: Option<&crate::GlobalStore>,
) -> Result<()> {
    let mut query = db
        .prepare(
            "SELECT d.project,s.data_root FROM domain_projects d
         JOIN domain_package_identities p ON p.digest=d.digest
         LEFT JOIN domain_project_storage s ON s.project=d.project
         LEFT JOIN domain_detached_projects x ON x.project=d.project
         WHERE p.id=?1 AND (s.data_root<>?2 OR (?3 AND x.project IS NOT NULL)) ORDER BY d.project",
        )
        .map_err(storage)?;
    let projects = query
        .query_map(params![package, target.to_str(), global.is_some()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    for (id, old) in projects {
        require(uuid::Uuid::parse_str(&id).is_ok(), "无效的领域项目 ID")?;
        let new = SqliteStore::project_path_in(target, &id)?;
        if !new.join("project.sqlite3").is_file() {
            continue;
        }
        let old = if let Some(old) = old {
            PathBuf::from(old)
        } else {
            // An explicit save can reattach a backup using the published checkout
            // path to verify the move, even after forgetting the storage binding.
            let Some(project) = global
                .map(|store| store.project(&id))
                .transpose()?
                .flatten()
            else {
                continue;
            };
            let repository = Path::new(&project.workspace);
            let Some(root) = repository
                .ancestors()
                .nth(3)
                .filter(|root| root.is_absolute())
            else {
                continue;
            };
            if repository != root.join("projects").join(&id).join("repository") {
                continue;
            }
            root.to_path_buf()
        };
        let old_project = SqliteStore::project_path_in(&old, &id)?;
        if old != target
            && old_project
                .join("project.sqlite3")
                .try_exists()
                .map_err(storage)?
        {
            continue;
        }
        match validate_root(&old, Some(package)) {
            Err(error) if error.code == DOMAIN_STORAGE_UNAVAILABLE => {}
            result => result?,
        }
        match crate::project_migration::relocate(host, &id, &old_project, &new) {
            Err(error) if error.code == "dataset_locked" => continue,
            result => result?,
        }
        db.execute(
            "INSERT INTO domain_project_storage VALUES(?,?)
             ON CONFLICT(project) DO UPDATE SET data_root=excluded.data_root",
            params![id, target.to_str()],
        )
        .map_err(storage)?;
        db.execute(
            "DELETE FROM domain_detached_projects WHERE project=?",
            [&id],
        )
        .map_err(storage)?;
    }
    Ok(())
}

fn open_project_registry(host: &Path) -> Result<Option<(Connection, bool, bool)>> {
    let path = host.join(REGISTRY);
    reject_symlink(&path)?;
    if !path.try_exists().map_err(storage)? {
        return Ok(None);
    }
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(storage)?;
    // Global dataset preflight also runs before an older registry is upgraded.
    let (has_storage, has_detached, has_identities): (bool, bool, bool) = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='domain_project_storage' AND type='table'),
                EXISTS(SELECT 1 FROM sqlite_schema WHERE name='domain_detached_projects' AND type='table'),
                EXISTS(SELECT 1 FROM sqlite_schema WHERE name='domain_package_identities' AND type='table')",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).map_err(storage)?;
    Ok(has_storage.then_some((db, has_detached, has_identities)))
}

fn project_storage_binding(host: &Path, project: &str) -> Result<Option<(Option<Id>, Option<Id>)>> {
    let Some((db, has_detached, has_identities)) = open_project_registry(host)? else {
        return Ok(None);
    };
    let binding = if has_identities {
        "SELECT s.data_root, i.id FROM domain_projects d
         LEFT JOIN domain_project_storage s ON d.project=s.project
         LEFT JOIN domain_package_identities i ON i.digest=d.digest WHERE d.project=?1"
    } else {
        "SELECT data_root, NULL FROM domain_project_storage WHERE project=?1"
    };
    let sql = if has_detached {
        format!(
            "{binding} UNION ALL SELECT NULL, NULL FROM domain_detached_projects WHERE project=?1"
        )
    } else {
        binding.to_owned()
    };
    db.query_row(&sql, [project], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(storage)
}

pub(crate) fn project_domain_id(host: &Path, project: &str) -> Result<Option<Id>> {
    Ok(project_storage_binding(host, project)?.and_then(|(_, domain)| domain))
}

pub(crate) fn project_storage_root(host: &Path, project: &str) -> Result<Option<PathBuf>> {
    match project_storage_binding(host, project)? {
        Some((Some(path), package)) => {
            let root = PathBuf::from(path);
            validate_root(&root, package.as_deref())?;
            Ok(Some(root))
        }
        Some((None, _)) => Err(err(
            DOMAIN_STORAGE_UNAVAILABLE,
            "领域项目的数据目录未登记或已取消登记",
        )),
        None => Ok(None),
    }
}

/// Storage roots that the Host may scan for projects after opening the registry.
pub(crate) fn migration_project_roots(host: &Path) -> Result<Vec<PathBuf>> {
    let mut roots = Vec::new();
    let parent = host.parent().unwrap_or(host);
    for entry in fs::read_dir(parent).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        if entry.file_type().map_err(storage)?.is_dir()
            && entry.path().join(OWNER).try_exists().map_err(storage)?
        {
            validate_root(&entry.path(), entry.file_name().to_str())?;
            roots.push(entry.path());
        }
    }
    let Some((db, _, _)) = open_project_registry(host)? else {
        return Ok(roots);
    };
    let mut query = db
        .prepare("SELECT package_id,data_root FROM domain_storage WHERE data_root IS NOT NULL")
        .map_err(storage)?;
    let rows = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?;
    for row in rows {
        let (package, root) = row.map_err(storage)?;
        let root = PathBuf::from(root);
        validate_root(&root, Some(&package))?;
        roots.push(root);
    }
    roots.sort();
    roots.dedup();
    Ok(roots)
}

pub(crate) fn externally_stored_projects(host: &Path) -> Result<Vec<Id>> {
    let Some((db, _, _)) = open_project_registry(host)? else {
        return Ok(Vec::new());
    };
    let mut query = db
        .prepare("SELECT project FROM domain_project_storage")
        .map_err(storage)?;
    query
        .query_map([], |row| row.get(0))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsolete_removed_root_is_forgotten_and_a_backup_can_be_reattached() {
        devdesk_engineering::register();
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        let global = crate::GlobalStore::open(&crate::core_data_root(&parent).unwrap()).unwrap();
        let host = PathBuf::from(global.root());
        let domain = "software-development";
        let old = claim_root(&parent.join("old"), domain).unwrap();
        let current = claim_root(&parent.join("current"), domain).unwrap();
        let unavailable = claim_root(&parent.join("unavailable"), domain).unwrap();
        let removed = id();
        let checkout = SqliteStore::project_path_in(&old, &removed).unwrap();
        let repo = checkout.join("repository");
        let store = SqliteStore::open(&checkout).unwrap();
        let conn = Connection::open(checkout.join("project.sqlite3")).unwrap();
        conn.execute(
            "INSERT INTO projects(id,title,workspace,execution_mode,concurrency,revision,workspace_metadata)
             VALUES(?1,'Archived',?2,'live',2,3,json_object('repository','owner/repo','mainline','main','path',?2))",
            params![removed, repo.to_str().unwrap()],
        )
        .unwrap();
        let project = crate::execution_read::project(&conn, &removed).unwrap();
        global.reserve_copied_project(&project).unwrap();
        global.publish_project(&project).unwrap();
        drop(conn);
        drop(store);
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "--bare", repo.to_str().unwrap()]);
        git(&[
            "-C",
            repo.to_str().unwrap(),
            "remote",
            "add",
            "origin",
            "https://github.com/owner/repo.git",
        ]);
        let global_db = Connection::open(host.join("global.sqlite3")).unwrap();
        global_db
            .execute(
                "INSERT INTO settings(key,value) VALUES(?1,'true')",
                [crate::GlobalStore::project_removal_key(&removed).id],
            )
            .unwrap();
        drop(global_db);
        let available = id();
        SqliteStore::open(&SqliteStore::project_path_in(&current, &available).unwrap()).unwrap();
        let active = id();
        {
            let packages = DomainPackages::open(&host, &parent).unwrap();
            let digest = packages
                .install(include_bytes!(
                    "../../../../tests/fixtures/domain-packages/software-development-current.zip"
                ))
                .unwrap()["digest"]
                .as_str()
                .unwrap()
                .to_owned();
            let db = packages.db.lock().unwrap();
            db.execute(
                "INSERT INTO enabled_domains(domain_id, digest, epoch) VALUES(?, ?, 1)",
                params![domain, &digest],
            )
            .unwrap();
            db.execute(
                "UPDATE domain_epoch_clock SET epoch=1, primary_domain=? WHERE singleton=1",
                [domain],
            )
            .unwrap();
            db.execute(
                "INSERT INTO domain_storage VALUES(?,?,1)",
                params![domain, current.to_str()],
            )
            .unwrap();
            for (id, root) in [
                (&removed, &old),
                (&available, &current),
                (&active, &unavailable),
            ] {
                db.execute(
                    "INSERT INTO domain_projects VALUES(?,?)",
                    params![id, digest],
                )
                .unwrap();
                db.execute(
                    "INSERT INTO domain_project_storage VALUES(?,?)",
                    params![id, root.to_str()],
                )
                .unwrap();
            }
        }
        let backup_parent = parent.join("backup");
        fs::create_dir(&backup_parent).unwrap();
        let backup = backup_parent.join(domain);
        fs::rename(&old, &backup).unwrap();
        fs::remove_file(unavailable.join(OWNER)).unwrap();
        fs::remove_dir(&unavailable).unwrap();
        let packages = DomainPackages::open(&host, &parent).unwrap();
        let settings = packages.storage(None, 1).unwrap();
        assert_eq!(
            settings["project_roots"],
            json!([{"data_root":current,"projects":1}])
        );
        packages.forget_missing_removed_roots(&global).unwrap();
        packages.forget_missing_removed_roots(&global).unwrap();
        assert!(global.removed_project_missing(&removed).unwrap());
        assert!(global.project(&removed).unwrap().is_some());
        assert!(
            global
                .domain_connected_project(
                    "owner/repo",
                    "main",
                    &packages.project_visibility(None, Some(1)).unwrap()
                )
                .unwrap()
                .is_none()
        );
        let db = packages.db.lock().unwrap();
        let registered_root = |id: &str| -> Option<String> {
            db.query_row(
                "SELECT data_root FROM domain_project_storage WHERE project=?",
                [id],
                |r| r.get(0),
            )
            .optional()
            .unwrap()
        };
        assert_eq!(registered_root(&removed), None);
        assert_eq!(registered_root(&active).as_deref(), unavailable.to_str());
        drop(db);
        let (settings, _) = packages
            .configure_storage(&global, None, 1, 1, Some(&backup_parent))
            .unwrap();
        assert_eq!(
            settings["project_roots"],
            json!([{"data_root":backup,"projects":1},{"data_root":current,"projects":1}])
        );
        assert!(!global.removed_project_missing(&removed).unwrap());
        let moved = SqliteStore::project_path(&host, &removed).unwrap();
        let conn = Connection::open(moved.join("project.sqlite3")).unwrap();
        let project = crate::execution_read::project(&conn, &removed).unwrap();
        assert_eq!(Path::new(&project.workspace), moved.join("repository"));
    }

    #[test]
    fn missing_configured_directory_deactivates_package_without_any_projects() {
        devdesk_engineering::register();
        crate::factory_bundle::initialize().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let host = temp.path().canonicalize().unwrap();
        let external = claim_root(&host.join("external"), "software-development").unwrap();
        let digest = {
            let packages = DomainPackages::open(&host, &host).unwrap();
            let archive = include_bytes!(
                "../../../../tests/fixtures/domain-packages/software-development-current.zip"
            );
            let digest = packages.install(archive).unwrap()["digest"]
                .as_str()
                .unwrap()
                .to_owned();
            let db = packages.db.lock().unwrap();
            db.execute(
                "INSERT INTO enabled_domains(domain_id, digest, epoch) VALUES('software-development', ?, 1)",
                [&digest],
            )
            .unwrap();
            db.execute(
                "UPDATE domain_epoch_clock SET epoch=1, primary_domain='software-development' WHERE singleton=1",
                [],
            )
            .unwrap();
            db.execute(
                "INSERT INTO domain_storage VALUES('software-development',?,1)",
                [external.to_str().unwrap()],
            )
            .unwrap();
            digest
        };
        fs::rename(&external, host.join("unmounted")).unwrap();
        for _ in 0..2 {
            let packages = DomainPackages::open(&host, &host).unwrap();
            assert_eq!(packages.status().unwrap()["active"], Value::Null);
            assert_eq!(packages.epoch().unwrap(), 2);
            assert_eq!(packages.installed().unwrap()[0]["digest"], digest);
            let db = packages.db.lock().unwrap();
            assert_eq!(
                storage_setting(&db, "software-development").unwrap(),
                (Some(external.to_str().unwrap().to_owned()), 1)
            );
        }
        assert!(!external.exists());
    }

    #[test]
    fn legacy_external_projects_recover_their_domain_after_the_zip_was_removed() {
        let host_dir = tempfile::tempdir().unwrap();
        let host = host_dir.path().canonicalize().unwrap();
        let project_dir = tempfile::tempdir().unwrap();
        let external = claim_root(project_dir.path(), "software-development").unwrap();
        let digest = "ab".repeat(32);
        {
            let packages = DomainPackages::open(&host, &host).unwrap();
            let db = packages.db.lock().unwrap();
            db.execute(
                "INSERT INTO domain_projects VALUES('old-project',?)",
                [&digest],
            )
            .unwrap();
            db.execute(
                "INSERT INTO domain_project_storage VALUES('old-project',?)",
                [external.to_str().unwrap()],
            )
            .unwrap();
        }
        let packages = DomainPackages::open(&host, &host).unwrap();
        assert_eq!(packages.installed().unwrap(), json!([]));
        assert_eq!(
            packages.projects("software-development").unwrap(),
            ["old-project"]
        );
        assert!(packages.projects("manuscript").unwrap().is_empty());
        assert!(
            !packages
                .project_visibility(None, None)
                .unwrap()
                .includes("old-project")
        );
        assert_eq!(
            project_storage_root(&host, "old-project").unwrap(),
            Some(external)
        );
    }
}
