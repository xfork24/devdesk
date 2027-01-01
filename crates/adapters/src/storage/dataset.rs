use super::*;

/// Resolve the parent selected at Host startup or in Web setup.
pub fn core_data_root(base: &Path) -> Result<PathBuf> {
    let base = data_parent(base)?;
    require(
        !base
            .join(".devdesk-recovery")
            .try_exists()
            .map_err(storage)?,
        "隔离恢复尚未核对在途效果，请先完成恢复确认",
    )?;
    let core = base.join("core");
    reject_symlink(&core)?;
    require(
        !core
            .join(".devdesk-domain-storage")
            .try_exists()
            .map_err(storage)?,
        "core 目录已登记为领域数据目录",
    )?;
    Ok(core)
}

pub(super) fn data_parent(path: &Path) -> Result<PathBuf> {
    // Check the closest existing ancestor before creating anything under it.
    let mut existing = path;
    while !existing.try_exists().map_err(storage)? {
        existing = existing
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
    }
    let existing = existing.canonicalize().map_err(storage)?;
    for ancestor in existing.ancestors() {
        require(
            ![
                ".devdesk-dataset",
                ".devdesk-domain-storage",
                "global.sqlite3",
            ]
            .iter()
            .any(|name| ancestor.join(name).exists()),
            "请选择数据父目录，Core 和各领域各自使用独立子目录",
        )?;
    }
    fs::create_dir_all(path).map_err(storage)?;
    path.canonicalize().map_err(storage)
}

pub(super) fn lock_dataset(path: &Path) -> Result<(PathBuf, File)> {
    fs::create_dir_all(path).map_err(storage)?;
    let root = path.canonicalize().map_err(storage)?;
    for name in [
        ".devdesk-dataset",
        ".devdesk.lock",
        "project.sqlite3",
        "project.sqlite3-wal",
        "project.sqlite3-shm",
        "artifacts",
        "global.sqlite3",
        "global.sqlite3-wal",
        "global.sqlite3-shm",
        "projects",
        "runtime.json",
    ] {
        reject_symlink(&root.join(name))?;
    }
    let marker = root.join(".devdesk-dataset");
    // Clearing a dataset in Finder can leave its hidden marker, lock and folder metadata.
    // These files contain no dataset records; every other entry makes the directory nonempty.
    let metadata_only = || -> Result<bool> {
        for entry in fs::read_dir(&root).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            if !matches!(
                entry.file_name().to_str(),
                Some(".devdesk-dataset" | ".devdesk.lock" | ".DS_Store")
            ) || !entry.file_type().map_err(storage)?.is_file()
            {
                return Ok(false);
            }
        }
        Ok(true)
    };
    let validate_marker = || -> Result<()> {
        require(
            marker.exists(),
            "目录非空且不是 DevDesk 数据集；请选择空目录",
        )?;
        require(
            fs::read_to_string(&marker).map_err(storage)? == "devdesk-profile-runtime-v2\n",
            "数据集标记不受支持",
        )
    };
    // Reject foreign or incompatible data before creating any metadata in that directory.
    if !metadata_only()? {
        validate_marker()?;
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join(".devdesk.lock"))
        .map_err(storage)?;
    fs2::FileExt::try_lock_exclusive(&lock)
        .map_err(|_| err("dataset_locked", "此 data 已由另一个 host 打开"))?;
    // Recheck after obtaining ownership. Never replace a lock file that another Host can hold.
    if metadata_only()? {
        fs::write(&marker, "devdesk-profile-runtime-v2\n").map_err(storage)?;
    } else {
        validate_marker()?;
    }
    Ok((root, lock))
}

pub(super) fn open_engineering_connection(
    path: &Path,
) -> Result<connection_pool::ManagedConnection> {
    open_engineering_layout(
        path,
        std::env::var_os("DEVDESK_SQLITE_OWNER_WAL").as_deref() == Some(std::ffi::OsStr::new("1")),
    )
}
pub(super) fn open_engineering_layout(
    path: &Path,
    isolated: bool,
) -> Result<connection_pool::ManagedConnection> {
    let parent = path
        .parent()
        .ok_or_else(|| err("storage", "项目目录缺失"))?;
    let owners = parent.join("owners-v1");
    reject_symlink(&owners)?;
    require(
        !owners.try_exists().map_err(storage)? || path.is_file(),
        "写入库存在但项目检查点缺失",
    )?;
    let connection = connection_pool::ManagedConnection::open(path)?;
    let version: u32 = connection
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(storage)?;
    require(
        matches!(
            version,
            0 | PROJECT_SCHEMA_VERSION | resource_commits::owners::VERSION
        ),
        "数据集协议不兼容（当前支持 v67 或新建 v68 项目库。v64 和 v66 请停机运行 devdesk-host storage migrate --data PATH，v65 及 v64 以前的版本请只读导出）",
    )?;
    require(
        !owners.exists() || version == resource_commits::owners::VERSION,
        "写入库布局不匹配",
    )?;
    if version != 0 {
        check_dataset_layout(&connection)?;
        storage_maintenance::checkpoint(&connection)?;
    } else {
        connection
            .execute_batch("PRAGMA page_size=8192; PRAGMA auto_vacuum=INCREMENTAL;")
            .map_err(storage)?;
    }
    connection
        .execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;")
        .map_err(storage)?;
    if version == 0 {
        if isolated
            && let Some(project) = parent.file_name().and_then(|s| s.to_str())
            && uuid::Uuid::parse_str(project).is_ok()
        {
            fs::create_dir(&owners).map_err(storage)?;
            File::open(parent)
                .and_then(|dir| dir.sync_all())
                .map_err(storage)?;
            resource_commits::owners::projection::install(&connection)?;
            connection.execute_batch("CREATE TABLE owner_layout(project TEXT NOT NULL,generation INTEGER PRIMARY KEY CHECK(generation=1));PRAGMA user_version=68;").map_err(storage)?;
            connection
                .execute("INSERT INTO owner_layout VALUES(?,1)", [project])
                .map_err(storage)?;
            connection.execute_batch("COMMIT").map_err(storage)?;
        } else {
            connection
                .execute_batch(include_str!("../../../../sql/project/schema.sql"))
                .map_err(storage)?;
        }
    }
    connection
        .execute_batch(
            "DROP TRIGGER IF EXISTS source_immutable_update;
             CREATE TRIGGER IF NOT EXISTS catalog_source_update AFTER UPDATE ON source_definitions BEGIN UPDATE catalog_clock SET revision=revision+1 WHERE id=1; END;",
        )
        .map_err(storage)?;
    operational_reads::ensure_history_index(&connection)?;
    experience_index::ensure_role_index(&connection)?;
    history_archive::initialize(&connection)?;
    domain_entity_page::ensure_entity_index(&connection)?;

    Ok(connection)
}

pub(super) fn check_dataset_layout(conn: &Connection) -> Result<()> {
    let layout = conn.query_row("SELECT contract FROM dataset_layout WHERE id=1", [], |r| {
        r.get::<_, String>(0)
    });
    if !layout.is_ok_and(|v| {
        matches!(
            v.as_str(),
            "single-host-resource-v2"
                | history_archive::LAYOUT
                | feature_pack::LAYOUT
                | feature_projection::LAYOUT
        )
    }) {
        return Err(err(
            "incompatible_dataset",
            "数据集资源协议不兼容；保留原数据并使用新的空数据目录",
        ));
    }
    Ok(())
}
pub fn reject_symlink(path: &Path) -> Result<()> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        require(
            !metadata.file_type().is_symlink(),
            "数据集关键路径不能为符号链接",
        )?;
    }
    Ok(())
}
