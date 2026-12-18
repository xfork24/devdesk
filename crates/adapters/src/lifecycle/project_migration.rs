//! Project relocation attachment without changing identity or sealed execution facts.
use super::*;

/// Attach a moved project without changing its identity or sealed execution facts.
pub(crate) fn relocate(host: &Path, project_id: &str, old: &Path, new: &Path) -> Result<()> {
    use devdesk_core::concurrency::{
        PreparedChangeSet, ReadSet, ResourceChange, ResourceKey, ResourceVersion,
    };
    use std::collections::BTreeMap;

    let (_, lock) = lock_dataset(new)?;
    let database = new.join("project.sqlite3");
    catalog::check_engineering_baseline(&database)?;
    let connection = open_engineering_connection(&database)?;
    let project_count: usize = connection
        .query_row("SELECT count(*) FROM projects", [], |row| row.get(0))
        .map_err(storage)?;
    require(project_count == 1, "待接回数据库必须只包含原项目")?;
    let mut project = execution_read::project(&connection, project_id)?;
    let slot_rows = load_table_filtered_params::<Value>(
        &connection,
        "extension_resources",
        "project_id=?1 AND slot_kind IS NOT NULL AND json_type(data,'$.path')='text'",
        &[&project_id],
    )?;
    let worktrees: Vec<Value> = slot_rows.iter().map(|row| row["data"].clone()).collect();
    let busy: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM executions WHERE NOT writer_revoked)
             OR EXISTS(SELECT 1 FROM extension_operations WHERE blocking=1 OR review_required=1)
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
            let existing = tree["path"]
                .as_str()
                .ok_or_else(|| err("incompatible_dataset", "工作区槽位缺少路径"))?;
            let path = Path::new(existing);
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
            let next_path = new
                .join(relative)
                .to_str()
                .ok_or_else(|| err("invalid_params", "项目路径需要使用 UTF-8"))?
                .to_owned();
            tree["path"] = json!(next_path);
        }
        let new_workspace = new_repo
            .to_str()
            .ok_or_else(|| err("invalid_params", "项目路径需要使用 UTF-8"))?;
        let path_changed = workspace.path != new_workspace || project.workspace != new_workspace;
        let moved: BTreeMap<_, _> = worktrees
            .iter()
            .zip(&relocated)
            .filter(|(old, new)| old["path"] != new["path"])
            .filter_map(|(old, new)| Some((old["path"].as_str()?, new["path"].as_str()?)))
            .collect();
        if path_changed || !moved.is_empty() {
            for provider in devdesk_core::workspace_lease_providers() {
                let reference = provider.extension_id();
                let extension = reference
                    .split_once('/')
                    .map_or(reference, |(name, _)| name);
                let slots: Vec<_> = slot_rows
                    .iter()
                    .zip(&relocated)
                    .filter_map(|(row, tree)| (row["extension_id"] == extension).then_some(tree))
                    .collect();
                let payload = json!({"repository":workspace.repository,"relocated":slots});
                provider.repair_relocated(host, old, new, &payload)?;
            }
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
        for ((old, tree), row) in worktrees.iter().zip(&relocated).zip(slot_rows) {
            if old["path"] != tree["path"] {
                let tree_id = tree["id"]
                    .as_str()
                    .ok_or_else(|| err("incompatible_dataset", "工作区槽位缺少身份"))?;
                let resource = ResourceKey::new(
                    "extension_resource",
                    json!([row["extension_id"], project_id, tree_id]).to_string(),
                );
                let mut next = row;
                if next["unique_key"] == old["path"] {
                    next["unique_key"] = tree["path"].clone();
                }
                next["data"] = tree.clone();
                next["revision"] = json!(
                    next["revision"]
                        .as_u64()
                        .ok_or_else(|| err("storage", "扩展资源版本缺失"))?
                        + 1
                );
                changes.push(ResourceChange {
                    resource,
                    value: next,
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
