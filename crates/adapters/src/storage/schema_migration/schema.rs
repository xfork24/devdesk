//! Compare the actual SQLite schema to the pinned source before changing it.
use super::*;
use std::collections::BTreeMap;
use std::sync::OnceLock;

type ExtensionUpgrade = fn(&Connection) -> Result<()>;
type ArchiveProbe = fn(&Connection) -> Result<bool>;
struct ProjectExtension {
    upgrade: ExtensionUpgrade,
    archive_probe: ArchiveProbe,
    durable_assets: &'static [&'static str],
}
static PROJECT_EXTENSION: OnceLock<ProjectExtension> = OnceLock::new();

pub fn register_project_v64_migration(
    upgrade: ExtensionUpgrade,
    archive_probe: ArchiveProbe,
    durable_assets: &'static [&'static str],
) {
    assert!(
        PROJECT_EXTENSION
            .set(ProjectExtension {
                upgrade,
                archive_probe,
                durable_assets
            })
            .is_ok(),
        "one v64 project migration"
    );
}

pub(super) fn extension_assets() -> &'static [&'static str] {
    PROJECT_EXTENSION
        .get()
        .map_or(&[], |extension| extension.durable_assets)
}

const PROJECT_V64: &str = include_str!("../../../../../sql/project/schema-v64.sql");
const PROJECT_V66: &str = include_str!("../../../../../sql/project/schema-v66.sql");
const PROJECT: &str = include_str!("../../../../../sql/project/schema.sql");
const GLOBAL_V24: &str = include_str!("../../../../../sql/global/schema-v24.sql");
const GLOBAL_V25: &str = include_str!("../../../../../sql/global/schema-v25.sql");
const GLOBAL_V26: &str = include_str!("../../../../../sql/global/schema.sql");

type Schema = BTreeMap<(String, String), String>;

fn objects(db: &Connection) -> Result<Schema> {
    let mut query = db
        .prepare(
            "SELECT type,name,sql FROM sqlite_schema WHERE sql IS NOT NULL
           AND name NOT LIKE 'sqlite_%'",
        )
        .map_err(storage)?;
    let rows = query
        .query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))
        .map_err(storage)?;
    rows.collect::<rusqlite::Result<_>>().map_err(storage)
}

fn baseline(sql: &str) -> Result<Schema> {
    let db = Connection::open_in_memory().map_err(storage)?;
    db.execute_batch(sql).map_err(storage)?;
    objects(&db)
}

fn check_source(db: &Connection, expected: &Schema) -> Result<()> {
    let actual = objects(db)?;
    for (key, sql) in expected {
        require(
            actual.get(key) == Some(sql),
            format!("旧库 {} {} 与固定基线不匹配", key.0, key.1),
        )?;
    }
    // Runtime-generated indexes and read projections are copied verbatim.
    // Refuse extra triggers or foreign-key tables whose writes we cannot reason about.
    for ((kind, name), _) in actual
        .iter()
        .filter(|(key, _)| !expected.contains_key(*key))
    {
        require(
            kind == "index"
                || matches!(
                    name.as_str(),
                    "feature_archives"
                        | "feature_pack_members"
                        | "feature_pack_objects"
                        | "feature_pack_history"
                        | "feature_archive_cleanup"
                        | "feature_cuts"
                        | "domain_entity_index"
                        | "history_blocks"
                        | "external_extensions"
                ),
            format!("旧库存在未知的 {} {}", kind, name),
        )?;
    }
    Ok(())
}

pub(super) fn check(db: &Connection, kind: Kind, source: u32) -> Result<()> {
    integrity(db)?;
    match (kind, source) {
        (Kind::Global, 24) => check_source(db, &baseline(GLOBAL_V24)?),
        (Kind::Global, 25) => check_source(db, &baseline(GLOBAL_V25)?),
        (Kind::Global, 26) => catalog::validate_global_layout(db),
        (_, 64) => {
            check_dataset_layout(db)?;
            check_source(db, &baseline(PROJECT_V64)?)
        }
        (_, 66) => {
            check_dataset_layout(db)?;
            let (old, next) = (baseline(PROJECT_V66)?, baseline(PROJECT)?);
            let actual = objects(db)?;
            for name in changed(&old, &next, "trigger") {
                let key = ("trigger".to_owned(), name);
                require(
                    actual.get(&key) == old.get(&key),
                    format!("旧库触发器 {} 与固定基线不匹配", key.1),
                )?;
            }
            Ok(())
        }
        (_, PROJECT_SCHEMA_VERSION) => check_dataset_layout(db),
        _ => Err(err(
            "incompatible_dataset",
            format!(
                "不支持迁移 {:?} v{source}。请使用固定版本的只读导出流程",
                kind
            ),
        )),
    }
}

pub(super) fn integrity(db: &Connection) -> Result<()> {
    let status: String = db
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(storage)?;
    require(status == "ok", format!("SQLite 完整性检查失败：{status}"))?;
    let mut query = db.prepare("PRAGMA foreign_key_check").map_err(storage)?;
    require(!query.exists([]).map_err(storage)?, "SQLite 外键检查失败")
}

fn changed(old: &Schema, next: &Schema, kind: &str) -> Vec<String> {
    old.iter()
        .filter(|(key, sql)| key.0 == kind && next.get(*key) != Some(*sql))
        .map(|(key, _)| key.1.clone())
        .collect()
}

/// v67 judges a changed step with one trigger instead of four. No row changes.
fn upgrade_v66(tx: &Connection) -> Result<()> {
    let (old, next) = (baseline(PROJECT_V66)?, baseline(PROJECT)?);
    for kind in ["table", "index", "view"] {
        require(
            changed(&old, &next, kind).is_empty() && changed(&next, &old, kind).is_empty(),
            "项目基线表或索引已经改变，请提供明确的迁移",
        )?;
    }
    for name in changed(&old, &next, "trigger") {
        tx.execute_batch(&format!("DROP TRIGGER \"{name}\""))
            .map_err(storage)?;
    }
    for name in changed(&next, &old, "trigger") {
        tx.execute_batch(&next[&("trigger".into(), name)])
            .map_err(storage)?;
    }
    Ok(())
}

pub(super) fn upgrade(db: &mut Connection, target: &Target) -> Result<()> {
    let kind = target.kind;
    let tx = db.transaction().map_err(storage)?;
    if target.version == kind.target() {
        // Only stored names are out of date.
    } else if kind == Kind::Global {
        if version(&tx)? == 24 {
            tx.execute_batch(include_str!(
                "../../../../../sql/global/migrate-24-to-25.sql"
            ))
            .map_err(storage)?;
        }
        tx.execute_batch(include_str!(
            "../../../../../sql/global/migrate-25-to-26.sql"
        ))
        .map_err(storage)?;
        // SQLite stores replacement DDL verbatim. Check the expected names and
        // validate the replacement definition explicitly in the pinned SQL.
        let expected = baseline(GLOBAL_V26)?;
        require(
            objects(&tx)?
                .keys()
                .filter(|key| expected.contains_key(*key))
                .count()
                == expected.len(),
            "全局 v26 schema 对象缺失",
        )?;
    } else if target.version == 66 {
        upgrade_v66(&tx)?;
    } else {
        let old = baseline(PROJECT_V64)?;
        let next = baseline(PROJECT)?;
        for kind in ["trigger", "index"] {
            for name in changed(&old, &next, kind) {
                tx.execute_batch(&format!("DROP {kind} \"{name}\""))
                    .map_err(storage)?;
            }
        }
        // v65 renames the physical column; the value encodes the same frozen
        // workspace. Preserve its bytes and all foreign keys to projects.
        tx.execute_batch(
            "ALTER TABLE projects RENAME COLUMN workspace_definition TO workspace_metadata",
        )
        .map_err(storage)?;
        for kind in ["table", "index"] {
            for name in changed(&next, &old, kind) {
                if kind == "table" && name == "projects" {
                    require(
                        old[&("table".into(), name.clone())]
                            .replace("workspace_definition", "workspace_metadata")
                            == next[&("table".into(), name.clone())],
                        "项目表含未登记的结构变更",
                    )?;
                    continue;
                }
                require(
                    kind != "table" || !old.contains_key(&(kind.into(), name.clone())),
                    "项目基线表已经改变，请提供明确的迁移",
                )?;
                tx.execute_batch(&next[&(kind.into(), name)])
                    .map_err(storage)?;
            }
        }
        let retired: Vec<_> = changed(&old, &next, "table")
            .into_iter()
            .filter(|name| !next.contains_key(&("table".into(), name.clone())))
            .collect();
        if let Some(extension) = PROJECT_EXTENSION.get() {
            (extension.upgrade)(&tx)?;
        } else {
            for name in &retired {
                require(
                    !tx.prepare(&format!("SELECT 1 FROM \"{name}\" LIMIT 1"))
                        .map_err(storage)?
                        .exists([])
                        .map_err(storage)?,
                    format!("此 Host 缺少 v64 表 {name} 的数据转换扩展"),
                )?;
            }
        }
        // The candidate is isolated. The full foreign-key check runs after
        // removing the entire legacy group and before publishing its journal.
        for name in retired {
            tx.execute_batch(&format!("DROP TABLE \"{name}\""))
                .map_err(storage)?;
        }
        for name in changed(&next, &old, "trigger") {
            tx.execute_batch(&next[&("trigger".into(), name)])
                .map_err(storage)?;
        }
    }
    if kind != Kind::Global {
        driver_names::rename(&tx)?;
    }
    tx.pragma_update(None, "user_version", kind.target())
        .map_err(storage)?;
    tx.commit().map_err(storage)
}

/// Archive containers retain their original bytes and checksum. This runs on
/// an extracted temporary SQLite file, before any cache builds from it.
pub(crate) fn upgrade_archived_view(db: &Connection, path: &Path) -> Result<()> {
    let Some(extension) = PROJECT_EXTENSION.get() else {
        return Ok(());
    };
    if !(extension.archive_probe)(db)? {
        return Ok(());
    }
    let mut writable =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(storage)?;
    writable
        .execute_batch("PRAGMA foreign_keys=OFF")
        .map_err(storage)?;
    let db = &mut writable;
    let tx = db.transaction().map_err(storage)?;
    let current = baseline(PROJECT)?;
    // The archive format has no project rows and no authority to schedule
    // operations. Only expose the translated rows in its disposable view.
    for name in ["extension_operations", "extension_resources"] {
        tx.execute_batch(&current[&("table".into(), name.into())])
            .map_err(storage)?;
    }
    (extension.upgrade)(&tx)?;
    tx.commit().map_err(storage)
}
