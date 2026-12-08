//! Explicit offline project database upgrades. The original remains usable
//! until the candidate and every new payload reference have been checked.
use super::*;
use rusqlite::OptionalExtension;

/// Attach a moved project without changing its identity or sealed execution facts.
pub(crate) fn relocate(host: &Path, project_id: &str, old: &Path, new: &Path) -> Result<()> {
    use devdesk_core::concurrency::{
        PreparedChangeSet, ReadSet, ResourceChange, ResourceKey, ResourceVersion,
    };
    use std::collections::BTreeMap;

    let (_, lock) = lock_dataset(new)?;
    // Open the existing store under the project lock, including older supported layouts.
    let database = new.join("engineering.sqlite3");
    catalog::check_engineering_baseline(&database)?;
    let connection = open_engineering_connection(&database)?;
    let project_count: usize = connection
        .query_row("SELECT count(*) FROM projects", [], |row| row.get(0))
        .map_err(storage)?;
    require(project_count == 1, "待接回数据库必须只包含原项目")?;
    let mut project = execution_read::project(&connection, project_id)?;
    let worktrees: Vec<RepositoryWorktree> = load_table(&connection, "repository_worktrees")?;
    let busy: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM executions WHERE NOT writer_revoked)
             OR EXISTS(SELECT 1 FROM repository_operations WHERE status!='completed')
             OR EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_instance'
                 AND json_extract(data,'$.status')='running')",
            [],
            |row| row.get(0),
        )
        .map_err(storage)?;
    require(!busy, "请先停止已移动项目中运行的任务并核对仓库操作")?;

    let mut changes = Vec::new();
    let old_repo = old.join("repository");
    let new_repo = new.join("repository");
    if let Some(workspace) = &mut project.workspace_definition {
        require(
            [Path::new(&workspace.path), Path::new(&project.workspace)]
                .iter()
                .all(|path| *path == old_repo || *path == new_repo),
            "待接回项目的仓库路径不属于原项目或目标项目",
        )?;
        let mut relocated = worktrees.clone();
        for tree in &mut relocated {
            let path = Path::new(&tree.path);
            let relative = path
                .strip_prefix(old)
                .or_else(|_| path.strip_prefix(new))
                .map_err(|_| err("incompatible_dataset", "工作树路径不属于原项目或目标项目"))?;
            require(
                relative.starts_with("execution/worktrees")
                    && relative
                        .components()
                        .all(|part| matches!(part, std::path::Component::Normal(_))),
                "待接回工作树路径无效",
            )?;
            tree.path = new
                .join(relative)
                .to_str()
                .ok_or_else(|| err("invalid_params", "项目路径需要使用 UTF-8"))?
                .into();
        }
        let new_workspace = new_repo
            .to_str()
            .ok_or_else(|| err("invalid_params", "项目路径需要使用 UTF-8"))?;
        let path_changed = workspace.path != new_workspace || project.workspace != new_workspace;
        let moved: BTreeMap<_, _> = worktrees
            .iter()
            .zip(&relocated)
            .filter(|(old, new)| old.path != new.path)
            .map(|(old, new)| (old.path.as_str(), new.path.as_str()))
            .collect();
        if (path_changed || !moved.is_empty())
            && let Ok(provider) = devdesk_core::workspace_view_provider()
        {
            provider.repair_relocated_worktrees(
                host,
                old,
                new,
                &workspace.repository,
                &relocated,
            )?;
        }
        if path_changed {
            workspace.path = new_workspace.into();
            project.workspace = new_workspace.into();
            project.revision += 1;
            changes.push(ResourceChange {
                resource: ResourceKey::new("project", project_id),
                value: json!(project),
            });
        }
        for (old, tree) in worktrees.iter().zip(&relocated) {
            if old.path != tree.path {
                changes.push(ResourceChange {
                    resource: ResourceKey::new("repository_worktree", &tree.id),
                    value: json!(tree),
                });
            }
        }
    }
    if !changes.is_empty() {
        let pool = connection_pool::ConnectionPool::new_engineering(&database, connection)?;
        let keys: Vec<_> = changes
            .iter()
            .map(|change| change.resource.clone())
            .collect();
        let versions = resource_commits::read(&pool, &keys)?
            .into_iter()
            .map(|row| ResourceVersion {
                resource: row.resource,
                revision: row.revision,
            })
            .collect();
        resource_commits::commit(
            &pool,
            &PreparedChangeSet {
                command_id: format!("project-relocation:{}", id()),
                fingerprint: configuration_hash(&(project_id, old, new)),
                read_set: ReadSet::new(versions)?,
                changes,
                result: json!({"project":project_id,"from":old,"to":new}),
                time: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64,
            },
        )?;
    }
    drop(lock);
    Ok(())
}

fn database_len(path: &Path) -> Result<u64> {
    Ok(path.metadata().map_err(storage)?.len())
}

fn validate(conn: &Connection, project: &str) -> Result<()> {
    check_dataset_layout(conn)?;
    let actual: Option<String> = conn
        .query_row("SELECT id FROM projects", [], |r| r.get(0))
        .optional()
        .map_err(storage)?;
    require(
        actual.as_deref() == (project != GLOBAL_DISCUSSION_NAMESPACE).then_some(project),
        "待迁移库的项目身份不符",
    )?;
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(storage)?;
    require(integrity == "ok", "工程库完整性检查失败")?;
    let foreign_keys = conn
        .query_row("PRAGMA foreign_key_check", [], |_| Ok(()))
        .optional()
        .map_err(storage)?;
    require(foreign_keys.is_none(), "工程库外键检查失败")
}

pub fn migrate(data: &Path, project: &str) -> Result<Value> {
    require(
        data.join("global.sqlite3").is_file(),
        "需要已初始化的 DevDesk 数据集",
    )?;
    let (data, _dataset_lock) = lock_dataset(data)?;
    let root = if project == GLOBAL_DISCUSSION_NAMESPACE {
        SqliteStore::global_discussion_path(&data)?
    } else {
        SqliteStore::project_path(&data, project)?
    };
    let live = root.join("engineering.sqlite3");
    reject_symlink(&live)?;
    require(live.is_file(), "工程库不存在")?;
    let (_root, _project_lock) = lock_dataset(&root)?;
    let source = Connection::open(&live).map_err(storage)?;
    let version: u32 = source
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(storage)?;
    if version == PROJECT_SCHEMA_VERSION {
        return Ok(
            json!({"project_id":project,"version":version,"changed":false,"bytes":database_len(&live)?}),
        );
    }
    Err(err(
        "incompatible_dataset",
        format!(
            "工程库版本 v{version} 不再兼容（当前需要 v{PROJECT_SCHEMA_VERSION}），请归档旧项目库后重建"
        ),
    ))
}

pub fn compact(data: &Path, project: &str) -> Result<Value> {
    pack(data, project, false)
}

pub fn archive(data: &Path, project: &str) -> Result<Value> {
    pack(data, project, true)
}

fn pack(data: &Path, project: &str, archive: bool) -> Result<Value> {
    require(
        data.join("global.sqlite3").is_file(),
        "需要已初始化的 DevDesk 数据集",
    )?;
    let (data, _dataset_lock) = lock_dataset(data)?;
    let root = if project == GLOBAL_DISCUSSION_NAMESPACE {
        SqliteStore::global_discussion_path(&data)?
    } else {
        SqliteStore::project_path(&data, project)?
    };
    let live = root.join("engineering.sqlite3");
    reject_symlink(&live)?;
    require(live.is_file(), "工程库不存在")?;
    let (root, _project_lock) = lock_dataset(&root)?;
    let mut connection =
        Connection::open_with_flags(&live, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(storage)?;
    require(payload_store::enabled(&connection)?, "请先执行项目正文迁移")?;
    validate(&connection, project)?;
    require(
        !feature_pack::contains_archives(&connection)?,
        "该项目已使用 工作项包，请使用 storage archive-feature",
    )?;
    connection
        .execute_batch("PRAGMA synchronous=FULL;")
        .map_err(storage)?;
    let mut report = if archive {
        let active: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM executions WHERE NOT writer_revoked)
             OR EXISTS(SELECT 1 FROM repository_operations WHERE status!='completed')
             OR EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_instance'
                 AND coalesce(json_extract(data,'$.status'),'') NOT IN ('completed','failed','cancelled'))",
            [], |row| row.get(0),
        ).map_err(storage)?;
        require(
            !active && !scheduling_read::pending(&connection)?,
            "请先结束项目运行并核对待处理操作",
        )?;
        let runtime = root.join("execution");
        if runtime.is_dir() {
            require(
                crate::docker::DockerSandbox::new(&runtime)?.dataset_containers_absent()?,
                "清理前须确认项目容器已退出",
            )?;
        }
        project_storage::maintain(&mut connection, &root)?;
        let observations = payload_store::stage_consumed_observations(&mut connection, &root)?;
        history_archive::initialize(&connection)?;
        let history = history_archive::archive(&mut connection)?;
        let retired_blocks = history_archive::prune(&connection)?;
        let mut report = payload_store::archive(&mut connection, &root)?;
        report["archived_observation_rows"] = json!(observations);
        report["archived_history_rows"] = json!(history);
        report["removed_history_blocks"] = json!(retired_blocks);
        history_archive::reclaim_pages(&connection, true)?;
        report
    } else {
        payload_store::compact(&mut connection, &root)?
    };
    if !archive && report["packed_objects"].as_u64().is_some_and(|n| n > 0) {
        connection.execute_batch("VACUUM").map_err(storage)?;
    }
    storage_maintenance::checkpoint(&connection)?;
    validate(&connection, project)?;
    report["database_bytes"] = json!(database_len(&live)?);
    if archive {
        report["sessions_retired"] = json!(retire_formal_sessions(&root, connection)?);
    }
    Ok(report)
}

fn retire_formal_sessions(root: &Path, connection: Connection) -> Result<usize> {
    use devdesk_core::concurrency::{
        PreparedChangeSet, ReadSet, ResourceChange, ResourceKey, ResourceVersion,
    };

    let mut query = connection.prepare(
        "SELECT id,lifecycle FROM sessions WHERE lifecycle IN ('idle','requires_successor','closed')
         AND NOT EXISTS (SELECT 1 FROM turns t WHERE t.session_id=sessions.id AND t.status NOT IN ('completed','failed','cancelled'))
         AND EXISTS (SELECT 1 FROM executions e WHERE e.session_id=sessions.id)
         AND NOT EXISTS (SELECT 1 FROM executions e WHERE e.session_id=sessions.id
             AND (e.status!='released' OR NOT e.writer_revoked OR e.protocol_artifact IS NULL))
         AND EXISTS (SELECT 1 FROM governance_records origin JOIN governance_records parent
             ON parent.id=CASE origin.type
                 WHEN 'configured_session' THEN json_extract(origin.data,'$.instance_id')
                 WHEN 'controller_session' THEN json_extract(origin.data,'$.controller_id') END
             WHERE origin.definition_id=sessions.id AND (
                 (parent.type='workflow_instance' AND json_extract(parent.data,'$.status') IN ('completed','failed','cancelled'))
                 OR (parent.type='workflow_controller' AND json_extract(parent.data,'$.status')='closed')))",
    ).map_err(storage)?;
    let sessions = query
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    drop(query);
    let execution = root.join("execution");
    let parent = execution.join("sessions");
    reject_symlink(&execution)?;
    reject_symlink(&parent)?;
    let mut paths = Vec::new();
    let mut keys = Vec::new();
    for (session, lifecycle) in sessions {
        require(uuid::Uuid::parse_str(&session).is_ok(), "无效会话目录 ID")?;
        let path = parent.join(&session);
        reject_symlink(&path)?;
        if !path.is_dir() || has_session_files_to_keep(&path)? {
            continue;
        }
        paths.push(path);
        if lifecycle == "idle" {
            keys.push(ResourceKey::new("session", session));
        }
    }
    drop(connection);
    if !keys.is_empty() {
        keys.sort();
        let path = root.join("engineering.sqlite3");
        let pool = connection_pool::ConnectionPool::new_engineering(
            &path,
            open_engineering_connection(&path)?,
        )?;
        let mut versions = Vec::new();
        let mut changes = Vec::new();
        for row in resource_commits::read(&pool, &keys)? {
            let mut value = row
                .value
                .ok_or_else(|| err("storage", "待归档会话不存在"))?;
            require(value["lifecycle"] == "idle", "待归档会话已改变")?;
            value["lifecycle"] = json!(SessionLifecycle::RequiresSuccessor);
            value["revision"] = json!(row.revision + 1);
            versions.push(ResourceVersion {
                resource: row.resource.clone(),
                revision: row.revision,
            });
            changes.push(ResourceChange {
                resource: row.resource,
                value,
            });
        }
        let fingerprint = configuration_hash(&("archive-formal-sessions/v1", &versions));
        resource_commits::commit(
            &pool,
            &PreparedChangeSet {
                command_id: format!("archive-formal-sessions:{fingerprint}"),
                fingerprint,
                read_set: ReadSet::new(versions)?,
                changes,
                result: json!({"retired_sessions": keys}),
                time: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64,
            },
        )?;
    }
    for path in &paths {
        storage_maintenance::remove_scratch(path)?;
    }
    Ok(paths.len())
}

fn has_session_files_to_keep(root: &Path) -> Result<bool> {
    for part in ["coordinator", "work"] {
        let dir = root.join(part);
        reject_symlink(&dir)?;
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(storage(error)),
        };
        for entry in entries {
            let entry = entry.map_err(storage)?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let should_check = (part == "coordinator"
                && (name.ends_with(".jsonl") || name.ends_with(".command-output")))
                || (part == "work"
                    && !matches!(name.as_ref(), "devdesk-context.json" | ".DS_Store"));
            if should_check && contains_files(&entry.path())? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn contains_files(path: &Path) -> Result<bool> {
    if !fs::symlink_metadata(path).map_err(storage)?.is_dir() {
        return Ok(true);
    }
    for entry in fs::read_dir(path).map_err(storage)? {
        if contains_files(&entry.map_err(storage)?.path())? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn rebuild_workflow_display(data: &Path, project: &str) -> Result<Value> {
    require(
        data.join("global.sqlite3").is_file(),
        "需要已初始化的 DevDesk 数据集",
    )?;
    let (data, _dataset_lock) = lock_dataset(data)?;
    let root = SqliteStore::project_path(&data, project)?;
    let live = root.join("engineering.sqlite3");
    reject_symlink(&live)?;
    require(live.is_file(), "工程库不存在")?;
    let (_root, _project_lock) = lock_dataset(&root)?;
    let mut connection =
        Connection::open_with_flags(&live, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(storage)?;
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(storage)?;
    require(
        version == PROJECT_SCHEMA_VERSION,
        "工程库版本不支持流程展示回填（需要 v64 项目库）",
    )?;
    validate(&connection, project)?;
    connection
        .execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")
        .map_err(storage)?;
    let mut report = workflow_projection::rebuild(&mut connection)?;
    report["project_id"] = json!(project);
    report["version"] = json!(version);
    Ok(report)
}

pub fn archive_feature(
    data: &Path,
    project: &str,
    retire: bool,
    retire_worktrees: impl FnOnce(&Path, &str) -> Result<usize>,
) -> Result<Value> {
    require(
        data.join("global.sqlite3").is_file(),
        "需要已初始化的 DevDesk 数据集",
    )?;
    let (data, _dataset_lock) = lock_dataset(data)?;
    let root = SqliteStore::project_path(&data, project)?;
    let live = root.join("engineering.sqlite3");
    reject_symlink(&live)?;
    require(live.is_file(), "工程库不存在")?;
    let (root, _project_lock) = lock_dataset(&root)?;
    let mut connection =
        Connection::open_with_flags(&live, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(storage)?;
    validate(&connection, project)?;
    let active: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM executions WHERE NOT writer_revoked)
         OR EXISTS(SELECT 1 FROM repository_operations WHERE status!='completed')
         OR EXISTS(SELECT 1 FROM governance_records WHERE (type='workflow_instance'
            AND coalesce(json_extract(data,'$.status'),'') NOT IN ('completed','failed','cancelled'))
            OR (type='workflow_controller' AND json_extract(data,'$.status')!='closed'))",
        [], |r|r.get(0),
    ).map_err(storage)?;
    require(
        !active && !scheduling_read::pending(&connection)?,
        "请先结束项目运行并核对待处理操作",
    )?;
    connection
        .execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")
        .map_err(storage)?;
    if root.join("execution").is_dir() {
        require(
            crate::docker::DockerSandbox::new(&root.join("execution"))?
                .dataset_containers_absent()?,
            "清理前须确认项目容器已退出",
        )?;
    }
    let report = if retire {
        let mut retired = feature_pack::retire_sources(&connection, &root)?;
        retired["retired_native_receipts"] =
            json!(feature_pack::retire_receipts(&mut connection, &root)?);
        retired["retired_worktrees"] = json!(retire_worktrees(&data, project)?);
        match fs::remove_dir(root.join("execution")) {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(error) => return Err(storage(error)),
        }
        history_archive::reclaim_pages(&connection, true)?;
        retired
    } else {
        feature_pack::migrate(&mut connection, &root, project)?
    };
    storage_maintenance::checkpoint(&connection)?;
    validate(&connection, project)?;
    Ok(report)
}

pub fn split_feature(data: &Path, project: &str, feature: &str) -> Result<Value> {
    let (data, _dataset_lock) = lock_dataset(data)?;
    let root = SqliteStore::project_path(&data, project)?;
    let live = root.join("engineering.sqlite3");
    require(live.is_file(), "工程库不存在")?;
    reject_symlink(&live)?;
    let (root, _project_lock) = lock_dataset(&root)?;
    let mut conn = Connection::open_with_flags(&live, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(storage)?;
    validate(&conn, project)?;
    conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")
        .map_err(storage)?;
    feature_pack::extend_legacy(&mut conn, &root, feature)?;
    let mut report = feature_projection::cut(&mut conn, &root, feature)?;
    history_archive::reclaim_pages(&conn, true)?;
    validate(&conn, project)?;
    report["database_bytes"] = json!(database_len(&live)?);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_session_retirement_keeps_unsealed_evidence_and_user_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let output = root.join("coordinator/operation.command-output");
        let settings = root.join("work/.codex");
        fs::create_dir_all(&output).unwrap();
        fs::create_dir_all(&settings).unwrap();
        fs::write(root.join("work/devdesk-context.json"), b"{}").unwrap();
        assert!(!has_session_files_to_keep(root).unwrap());

        let command = output.join("result.json");
        fs::write(&command, b"raw command evidence").unwrap();
        assert!(has_session_files_to_keep(root).unwrap());
        fs::remove_file(command).unwrap();

        let file = root.join("work/draft.md");
        fs::write(&file, b"still available only in work").unwrap();
        assert!(has_session_files_to_keep(root).unwrap());
        fs::remove_file(file).unwrap();

        let raw = root.join("coordinator/operation.jsonl");
        fs::write(raw, b"unsealed protocol").unwrap();
        assert!(has_session_files_to_keep(root).unwrap());
    }
}
