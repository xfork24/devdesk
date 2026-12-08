//! Immutable terminal work packages, published before legacy files can be retired.
use super::*;
use rusqlite::{OptionalExtension, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufReader, Read},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(super) const LAYOUT: &str = "single-host-resource-v2-feature-packs";
const FORMAT: &str = "devdesk-feature-pack/v1";

pub fn owned_git_journal(
    entry: &fs::DirEntry,
    kind: &str,
    owners: &BTreeSet<&str>,
) -> Result<bool> {
    if !matches!(
        kind,
        "checkpoint"
            | "snapshot"
            | "publish_ref"
            | "delivery_projection"
            | "delivery_sync"
            | "worktree"
            | "repository_receipt"
    ) || !entry.file_type().map_err(storage)?.is_file()
        || entry.metadata().map_err(storage)?.len() > 4 * 1024 * 1024
    {
        return Ok(false);
    }
    let Ok(body): std::result::Result<Value, _> =
        serde_json::from_slice(&fs::read(entry.path()).map_err(storage)?)
    else {
        return Ok(false);
    };
    Ok([
        "/spec/owner",
        "/action/owner",
        "/receipt/worktree/owner",
        "/context/source/owner",
        "/context/target/owner",
        "/action/context/source/owner",
        "/action/context/target/owner",
    ]
    .into_iter()
    .filter_map(|path| body.pointer(path).and_then(Value::as_str))
    .any(|owner| owners.contains(owner)))
}

pub(super) fn initialize(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS feature_archives(
            feature_id TEXT PRIMARY KEY, filename TEXT NOT NULL UNIQUE,
            project_id TEXT NOT NULL, roots JSON NOT NULL, digest TEXT NOT NULL
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS feature_pack_members(
            kind TEXT NOT NULL, identity TEXT NOT NULL, feature_id TEXT NOT NULL
                REFERENCES feature_archives(feature_id),
            PRIMARY KEY(kind,identity)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS feature_pack_objects(
            sha256 TEXT NOT NULL, feature_id TEXT NOT NULL REFERENCES feature_archives(feature_id),
            PRIMARY KEY(sha256,feature_id)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS feature_pack_history(
            block_id INTEGER NOT NULL, feature_id TEXT NOT NULL REFERENCES feature_archives(feature_id),
            PRIMARY KEY(block_id,feature_id)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS feature_archive_cleanup(
            feature_id TEXT PRIMARY KEY REFERENCES feature_archives(feature_id)
         ) WITHOUT ROWID;",
    )
    .map_err(storage)
}

fn pack_path(root: &Path, feature: &str) -> Result<PathBuf> {
    require(
        uuid::Uuid::parse_str(feature).is_ok(),
        "工作项 归档身份无效",
    )?;
    let dir = root.join("features");
    reject_symlink(&dir)?;
    let path = dir.join(format!("{feature}.pack"));
    reject_symlink(&path)?;
    Ok(path)
}

fn feature_for(conn: &Connection, kind: &str, identity: &str) -> Result<Option<String>> {
    if conn
        .prepare_cached("SELECT 1 FROM sqlite_schema WHERE name='feature_pack_members'")
        .map_err(storage)?
        .exists([])
        .map_err(storage)?
    {
        conn.query_row(
            "SELECT feature_id FROM feature_pack_members WHERE kind=?1 AND identity=?2",
            params![kind, identity],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)
    } else {
        Ok(None)
    }
}

pub(super) fn archive(root: &Path, feature: &str) -> Result<ZipArchive<BufReader<File>>> {
    let input = File::open(pack_path(root, feature)?).map_err(storage)?;
    ZipArchive::new(BufReader::new(input)).map_err(storage)
}

pub(super) fn object(
    conn: &Connection,
    root: &Path,
    sha: &str,
    ceiling: usize,
) -> Result<Option<Vec<u8>>> {
    if !conn
        .prepare_cached("SELECT 1 FROM main.sqlite_schema WHERE name='feature_pack_objects'")
        .map_err(storage)?
        .exists([])
        .map_err(storage)?
    {
        return Ok(None);
    }
    let owner: Option<String> = conn.query_row(
        "SELECT feature_id FROM main.feature_pack_objects WHERE sha256=?1 ORDER BY feature_id LIMIT 1",
        [sha], |row| row.get(0)
    ).optional().map_err(storage)?;
    let Some(owner) = owner else { return Ok(None) };
    let mut zip = archive(root, &owner)?;
    let member = zip.by_name(&format!("objects/{sha}")).map_err(storage)?;
    require(member.size() <= ceiling as u64, "工作项正文超过大小上限")?;
    let mut bytes = Vec::new();
    member
        .take(ceiling as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(storage)?;
    require(
        format!("{:x}", Sha256::digest(&bytes)) == sha,
        "工作项正文摘要不匹配",
    )?;
    Ok(Some(bytes))
}

pub(super) fn history_owner(conn: &Connection, id: i64) -> Result<Option<String>> {
    if conn
        .prepare_cached("SELECT 1 FROM main.sqlite_schema WHERE name='feature_pack_history'")
        .map_err(storage)?
        .exists([])
        .map_err(storage)?
    {
        let scoped = conn.query_row(
            "SELECT feature_id FROM feature_pack_history WHERE block_id=?1 ORDER BY feature_id LIMIT 1",
            [id], |row| row.get(0),
        ).optional().map_err(storage)?;
        if scoped.is_some() {
            return Ok(scoped);
        }
    }
    feature_for(conn, "history", &id.to_string())
}

pub(super) fn history(conn: &Connection, identity: i64, digest: &str) -> Result<Option<Vec<u8>>> {
    let Some(feature) = history_owner(conn, identity)? else {
        return Ok(None);
    };
    let root = project_storage::connection_root(conn)
        .ok_or_else(|| err("storage", "工作项 归档目录无法解析"))?;
    let mut pack = archive(&root, &feature)?;
    let member = pack
        .by_name(&format!("history/{digest}.json.gz"))
        .map_err(storage)?;
    require(
        member.size() <= 33 * 1024 * 1024,
        "工作项 历史块超过大小上限",
    )?;
    let mut compressed = Vec::with_capacity(member.size() as usize);
    member
        .take(33 * 1024 * 1024 + 1)
        .read_to_end(&mut compressed)
        .map_err(storage)?;
    Ok(Some(compressed))
}

/// Legacy gzip packs are stored byte-for-byte within the 工作项 package.
/// SQLite's existing offsets therefore only need a base offset in the ZIP.
pub(super) fn payload_location(
    conn: &Connection,
    root: &Path,
    name: &str,
) -> Result<Option<(File, u64, u64)>> {
    let Some(feature) = feature_for(conn, "payload", name)? else {
        return Ok(None);
    };
    let mut pack = archive(root, &feature)?;
    let member = pack
        .by_name(&format!("payloads/{name}.pack"))
        .map_err(storage)?;
    require(
        member.compression() == CompressionMethod::Stored
            && member.size() == member.compressed_size(),
        "工作项 正文段必须支持原偏移读取",
    )?;
    let offset = member
        .data_start()
        .ok_or_else(|| err("storage", "工作项 正文段缺少偏移"))?;
    let length = member.size();
    Ok(Some((
        File::open(pack_path(root, &feature)?).map_err(storage)?,
        offset,
        length,
    )))
}

const OWNERSHIP: &str = "
DROP TABLE IF EXISTS temp.feature_roots;
DROP TABLE IF EXISTS temp.feature_workflows;
DROP TABLE IF EXISTS temp.feature_owners;
DROP TABLE IF EXISTS temp.feature_sessions;
DROP TABLE IF EXISTS temp.feature_steps;
DROP TABLE IF EXISTS temp.feature_operations;
DROP TABLE IF EXISTS temp.feature_records;
DROP TABLE IF EXISTS temp.feature_artifacts;
DROP TABLE IF EXISTS temp.feature_snapshots;
DROP TABLE IF EXISTS temp.feature_versions;
CREATE TEMP TABLE feature_roots(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_workflows(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_owners(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_sessions(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_steps(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_operations(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_records(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_artifacts(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_snapshots(id TEXT PRIMARY KEY) WITHOUT ROWID;
DROP TABLE IF EXISTS temp.feature_seed;
CREATE TEMP TABLE feature_seed(id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TEMP TABLE feature_versions(kind TEXT,resource_id TEXT,PRIMARY KEY(kind,resource_id)) WITHOUT ROWID;";

fn ownership(
    conn: &Connection,
    feature: &str,
    roots: &[String],
    seed: Option<&Path>,
) -> Result<()> {
    conn.execute_batch(OWNERSHIP).map_err(storage)?;
    for root in roots {
        conn.execute("INSERT INTO feature_roots VALUES(?1)", [root])
            .map_err(storage)?;
    }
    conn.execute("INSERT INTO feature_owners VALUES(?1)", [feature])
        .map_err(storage)?;
    if let Some(seed) = seed {
        conn.execute(
            "ATTACH DATABASE ?1 AS previous_feature",
            [seed.to_string_lossy().as_ref()],
        )
        .map_err(storage)?;
        let seeded = conn.execute_batch("
           INSERT OR IGNORE INTO feature_workflows SELECT id FROM previous_feature.governance_records WHERE type='workflow_instance';
           INSERT OR IGNORE INTO feature_owners SELECT json_extract(data,'$.owner_id')
              FROM previous_feature.governance_records WHERE type='workflow_instance' AND json_type(data,'$.owner_id')='text';
           INSERT OR IGNORE INTO feature_sessions SELECT id FROM previous_feature.sessions;
           INSERT OR IGNORE INTO feature_operations SELECT id FROM previous_feature.operations;
           INSERT OR IGNORE INTO feature_records SELECT id FROM previous_feature.governance_records;
           INSERT OR IGNORE INTO feature_steps SELECT execution_id FROM previous_feature.workflow_display_steps;
           INSERT OR IGNORE INTO feature_snapshots SELECT id FROM previous_feature.snapshots;
           INSERT OR IGNORE INTO feature_artifacts SELECT id FROM previous_feature.artifacts;
           INSERT OR IGNORE INTO feature_seed
             SELECT id FROM previous_feature.turns UNION SELECT id FROM previous_feature.executions
             UNION SELECT id FROM previous_feature.conversation_events;
        ").map_err(storage);
        let detach = conn
            .execute_batch("DETACH DATABASE previous_feature")
            .map_err(storage);
        seeded.and(detach)?;
    }
    conn.execute_batch("
        INSERT OR IGNORE INTO feature_workflows
        SELECT id FROM governance_records WHERE type='workflow_instance'
            AND json_extract(data,'$.root_instance_id') IN (SELECT id FROM feature_roots);
        INSERT OR IGNORE INTO feature_owners
        SELECT json_extract(data,'$.owner_id') FROM governance_records
         WHERE id IN (SELECT id FROM feature_workflows) AND json_type(data,'$.owner_id')='text';
        INSERT OR IGNORE INTO feature_sessions SELECT id FROM sessions WHERE owner_id IN (SELECT id FROM feature_owners);
        INSERT OR IGNORE INTO feature_sessions
        SELECT origin.definition_id FROM governance_records origin WHERE origin.type='configured_session'
           AND json_extract(origin.data,'$.instance_id') IN (SELECT id FROM feature_workflows);
        INSERT OR IGNORE INTO feature_sessions
        SELECT origin.definition_id FROM governance_records origin JOIN governance_records controller
          ON controller.id=json_extract(origin.data,'$.controller_id')
          WHERE origin.type='controller_session' AND controller.type='workflow_controller'
             AND json_extract(controller.data,'$.root_instance_id') IN (SELECT id FROM feature_roots);
        INSERT OR IGNORE INTO feature_steps SELECT execution_id FROM workflow_display_steps
          WHERE instance_id IN (SELECT id FROM feature_workflows);
        INSERT OR IGNORE INTO feature_operations SELECT operation_id FROM executions
          WHERE session_id IN (SELECT id FROM feature_sessions);
        INSERT OR IGNORE INTO feature_operations SELECT operation_id FROM repository_worktrees
          WHERE owner_id IN (SELECT id FROM feature_owners);
        INSERT OR IGNORE INTO feature_records SELECT id FROM governance_records
          WHERE id IN (SELECT id FROM feature_workflows)
            OR definition_id IN (SELECT id FROM feature_owners UNION SELECT id FROM feature_workflows
                 UNION SELECT id FROM feature_sessions UNION SELECT id FROM feature_steps
                 UNION SELECT id FROM feature_operations UNION SELECT id FROM turns WHERE session_id IN (SELECT id FROM feature_sessions))
            OR json_extract(data,'$.root_instance_id') IN (SELECT id FROM feature_roots)
            OR json_extract(data,'$.instance_id') IN (SELECT id FROM feature_workflows)
            OR json_extract(data,'$.workflow_instance_id') IN (SELECT id FROM feature_workflows)
            OR json_extract(data,'$.execution_id') IN (SELECT id FROM feature_steps)
            OR json_extract(data,'$.session_id') IN (SELECT id FROM feature_sessions)
            OR json_extract(data,'$.payload.id') IN (SELECT id FROM feature_owners);
        INSERT OR IGNORE INTO feature_records
          SELECT id FROM governance_records WHERE definition_id IN (SELECT id FROM feature_records);
        INSERT OR IGNORE INTO feature_snapshots SELECT snapshot_id FROM sessions
          WHERE id IN (SELECT id FROM feature_sessions) AND snapshot_id IS NOT NULL;
        INSERT OR IGNORE INTO feature_snapshots SELECT input_snapshot FROM turns
          WHERE session_id IN (SELECT id FROM feature_sessions) AND input_snapshot IS NOT NULL;
        INSERT OR IGNORE INTO feature_snapshots
          SELECT s.id FROM snapshots s, json_each(s.capture,'$.sessions') session
            WHERE session.value IN (SELECT id FROM feature_sessions);
        INSERT OR IGNORE INTO feature_snapshots
          WITH RECURSIVE ancestry(id) AS (
              SELECT id FROM feature_snapshots
              UNION SELECT s.inherited_from FROM snapshots s JOIN ancestry a ON s.id=a.id
                WHERE s.inherited_from IS NOT NULL)
          SELECT id FROM ancestry;
        INSERT OR IGNORE INTO feature_artifacts SELECT protocol_artifact FROM executions
          WHERE session_id IN (SELECT id FROM feature_sessions) AND protocol_artifact IS NOT NULL;
        INSERT OR IGNORE INTO feature_artifacts SELECT artifact_id FROM conversation_events
          WHERE session_id IN (SELECT id FROM feature_sessions) AND artifact_id IS NOT NULL;
        INSERT OR IGNORE INTO feature_artifacts SELECT json_extract(data,'$.artifact_id') FROM governance_records
          WHERE id IN (SELECT id FROM feature_records) AND json_type(data,'$.artifact_id')='text';
        INSERT OR IGNORE INTO feature_artifacts SELECT json_extract(data,'$.artifact.id') FROM governance_records
          WHERE id IN (SELECT id FROM feature_records) AND json_type(data,'$.artifact.id')='text';
        INSERT OR IGNORE INTO feature_artifacts SELECT json_extract(data,'$.artifact_seal.artifact.id') FROM governance_records
          WHERE id IN (SELECT id FROM feature_records) AND json_type(data,'$.artifact_seal.artifact.id')='text';
    ").map_err(storage)?;
    include_linked_records(conn)
}

fn include_linked_records(conn: &Connection) -> Result<()> {
    use crate::domain_work_purge::{ancestry, linked, operational};
    let mut identities: BTreeSet<String> = strings(conn,
        "SELECT id FROM feature_owners UNION SELECT id FROM feature_workflows
         UNION SELECT id FROM feature_sessions UNION SELECT id FROM feature_steps
         UNION SELECT id FROM feature_records UNION SELECT id FROM feature_operations
         UNION SELECT id FROM feature_snapshots UNION SELECT id FROM feature_artifacts UNION SELECT id FROM feature_seed
         UNION SELECT id FROM main.turns WHERE session_id IN (SELECT id FROM feature_sessions)
         UNION SELECT id FROM main.executions WHERE session_id IN (SELECT id FROM feature_sessions)
         UNION SELECT id FROM main.conversation_events WHERE session_id IN (SELECT id FROM feature_sessions)",
    )?.into_iter().collect();
    let mut query = conn
        .prepare(
            "SELECT id,type,definition_id,data FROM main.governance_records
          WHERE id NOT IN (SELECT id FROM feature_records)",
        )
        .map_err(storage)?;
    let mut pending = Vec::new();
    for row in query
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(storage)?
    {
        let (id, kind, definition, raw) = row.map_err(storage)?;
        if operational(&kind) && kind != "work_configuration" {
            let data: Value = serde_json::from_str(&raw).map_err(storage)?;
            pending.push((id, kind, definition, data));
        }
    }
    let mut records = conn
        .prepare("INSERT OR IGNORE INTO feature_records VALUES(?1)")
        .map_err(storage)?;
    let mut policy = conn
        .prepare("SELECT 1 FROM feature_roots WHERE id=?1")
        .map_err(storage)?;
    loop {
        let mut attached = 0;
        let mut retained = Vec::new();
        for (id, kind, definition, value) in pending {
            let foreign_root = value["root_instance_id"]
                .as_str()
                .map(|root| policy.exists([root]))
                .transpose()
                .map_err(storage)?
                == Some(false);
            if foreign_root {
                continue;
            }
            let mut belongs = linked(&id, &identities) || linked(&definition, &identities);
            if !belongs {
                ancestry(&value, &mut |text| belongs |= linked(text, &identities));
            }
            if belongs {
                records.execute([&id]).map_err(storage)?;
                identities.insert(id);
                if kind == "command_context" {
                    identities.insert(definition);
                }
                attached += 1;
            } else {
                retained.push((id, kind, definition, value));
            }
        }
        if attached == 0 {
            break;
        }
        pending = retained;
    }
    conn.execute_batch("
        INSERT OR IGNORE INTO feature_operations
          SELECT definition_id FROM main.governance_records WHERE type='command_context' AND id IN (SELECT id FROM feature_records);
        INSERT OR IGNORE INTO feature_operations SELECT operation.atom FROM main.governance_records g,
           json_each(json_array(json_extract(g.data,'$.operation_id'),json_extract(g.data,'$.request.operation_id'),
               json_extract(g.data,'$.invocation.operation_id'),json_extract(g.data,'$.receipt.operation_id'))) operation
           WHERE g.id IN (SELECT id FROM feature_records) AND operation.type='text';
        INSERT OR IGNORE INTO feature_artifacts SELECT json_extract(data,'$.artifact_id') FROM main.governance_records
          WHERE id IN (SELECT id FROM feature_records) AND json_type(data,'$.artifact_id')='text';
    ").map_err(storage)?;
    let mut versions = conn
        .prepare("SELECT kind,resource_id FROM main.resource_versions")
        .map_err(storage)?;
    let mut add_version = conn
        .prepare("INSERT INTO feature_versions VALUES(?1,?2)")
        .map_err(storage)?;
    for row in versions
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?
    {
        let (kind, id) = row.map_err(storage)?;
        if linked(&id, &identities)
            && !matches!(kind.as_str(), "project" | "head" | "source" | "source_head")
        {
            add_version.execute(params![kind, id]).map_err(storage)?;
        }
    }
    let _history = history_archive::read_scope();
    let mut commands = conn.prepare(
        "SELECT o.id,o.result,e.id,e.detail FROM main.operations o LEFT JOIN main.events e
           ON e.id=o.cursor AND e.kind='resource.changed'
         WHERE o.id NOT LIKE 'domain-work-purge:%' AND o.id NOT IN (SELECT id FROM feature_operations)"
    ).map_err(storage)?;
    let mut add_command = conn
        .prepare("INSERT OR IGNORE INTO feature_operations VALUES(?1)")
        .map_err(storage)?;
    let mut rows = commands.query([]).map_err(storage)?;
    while let Some(row) = rows.next().map_err(storage)? {
        let id: String = row.get(0).map_err(storage)?;
        let raw: String = row.get(1).map_err(storage)?;
        let mut scoped = linked(&id, &identities);
        if !scoped {
            let result: Value = serde_json::from_str(&raw).map_err(storage)?;
            ancestry(&result, &mut |text| scoped |= linked(text, &identities));
        }
        if !scoped && let Some(event) = row.get::<_, Option<i64>>(2).map_err(storage)? {
            let detail = history_archive::text(
                conn,
                "events",
                Some(&event.to_string()),
                row.get(3).map_err(storage)?,
            )?;
            if let Ok(versions) = crate::store_changes::decode_versions(&detail) {
                scoped = !versions.is_empty()
                    && versions
                        .iter()
                        .all(|version| linked(&version.resource.id, &identities));
            }
        }
        if scoped {
            add_command.execute([id]).map_err(storage)?;
        }
    }
    Ok(())
}

fn strings(conn: &Connection, sql: &str) -> Result<Vec<String>> {
    conn.prepare(sql)
        .map_err(storage)?
        .query_map([], |r| r.get(0))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

fn snapshot(
    conn: &Connection,
    path: &Path,
    feature: &str,
    project: &str,
    roots: &[String],
    legacy: Option<(&[i64], &[String])>,
) -> Result<()> {
    drop(Connection::open(path).map_err(storage)?);
    conn.execute(
        "ATTACH DATABASE ?1 AS feature_snapshot",
        [path.to_string_lossy().as_ref()],
    )
    .map_err(storage)?;
    let build = (|| -> Result<()> {
        conn.execute_batch("
          CREATE TABLE feature_snapshot.feature(id TEXT PRIMARY KEY, project_id TEXT NOT NULL, roots JSON NOT NULL);
          CREATE TABLE feature_snapshot.history_blocks AS SELECT * FROM main.history_blocks WHERE 0;
          CREATE UNIQUE INDEX feature_snapshot.history_by_id ON history_blocks(id);
          CREATE TABLE feature_snapshot.payload_pack_objects AS SELECT * FROM main.payload_pack_objects WHERE 0;
          CREATE UNIQUE INDEX feature_snapshot.payload_by_sha ON payload_pack_objects(sha256);
          CREATE TABLE feature_snapshot.governance_records AS SELECT * FROM main.governance_records WHERE id IN (SELECT id FROM feature_records);
          CREATE UNIQUE INDEX feature_snapshot.governance_by_id ON governance_records(id);
          CREATE INDEX feature_snapshot.governance_by_type ON governance_records(type,definition_id);
          CREATE TABLE feature_snapshot.sessions AS SELECT * FROM main.sessions WHERE id IN (SELECT id FROM feature_sessions);
          CREATE UNIQUE INDEX feature_snapshot.sessions_by_id ON sessions(id);
          CREATE TABLE feature_snapshot.turns AS SELECT * FROM main.turns WHERE session_id IN (SELECT id FROM feature_sessions);
          CREATE TABLE feature_snapshot.interactions AS SELECT * FROM main.interactions WHERE session_id IN (SELECT id FROM feature_sessions);
          CREATE TABLE feature_snapshot.proposals AS SELECT * FROM main.proposals WHERE session_id IN (SELECT id FROM feature_sessions);
          CREATE TABLE feature_snapshot.resource_versions AS SELECT m.* FROM main.resource_versions m
              JOIN feature_versions v ON v.kind=m.kind AND v.resource_id=m.resource_id
              WHERE m.kind!='governance' OR NOT EXISTS(SELECT 1 FROM main.governance_records g
                 WHERE g.id=m.resource_id AND g.type='domain_entity');
          CREATE INDEX feature_snapshot.turns_by_session ON turns(session_id,id);
          CREATE TABLE feature_snapshot.executions AS SELECT * FROM main.executions WHERE session_id IN (SELECT id FROM feature_sessions);
          CREATE INDEX feature_snapshot.executions_by_session ON executions(session_id,id);
          CREATE TABLE feature_snapshot.conversation_events AS SELECT * FROM main.conversation_events WHERE session_id IN (SELECT id FROM feature_sessions);
          CREATE INDEX feature_snapshot.chat_by_session ON conversation_events(session_id,sequence);
          CREATE TABLE feature_snapshot.workflow_display_headers AS SELECT * FROM main.workflow_display_headers WHERE instance_id IN (SELECT id FROM feature_workflows);
          CREATE TABLE feature_snapshot.workflow_display_steps AS SELECT * FROM main.workflow_display_steps WHERE instance_id IN (SELECT id FROM feature_workflows);
          CREATE TABLE feature_snapshot.repository_operations AS SELECT * FROM main.repository_operations WHERE id IN (SELECT id FROM feature_operations);
          CREATE TABLE feature_snapshot.snapshots AS SELECT * FROM main.snapshots WHERE id IN (SELECT id FROM feature_snapshots);
          CREATE UNIQUE INDEX feature_snapshot.snapshots_by_id ON snapshots(id);
          CREATE TABLE feature_snapshot.repository_worktrees AS SELECT * FROM main.repository_worktrees
            WHERE owner_id IN (SELECT id FROM feature_owners);
          CREATE TABLE feature_snapshot.source_definitions AS
            WITH RECURSIVE frozen(reference) AS (
              SELECT reference FROM main.governance_source_refs WHERE consumer IN (SELECT id FROM feature_records)
              UNION SELECT link.atom FROM main.source_definitions s JOIN frozen f ON s.reference=f.reference,
                 json_tree(s.refs) link WHERE link.type='text' AND instr(link.atom,':')>0
            )
            SELECT * FROM main.source_definitions WHERE reference IN (SELECT reference FROM frozen);
          CREATE UNIQUE INDEX feature_snapshot.frozen_sources_by_ref ON source_definitions(reference);

          CREATE TABLE feature_snapshot.artifacts AS SELECT * FROM main.artifacts WHERE id IN (SELECT id FROM feature_artifacts);
          CREATE UNIQUE INDEX feature_snapshot.artifacts_by_id ON artifacts(id);
          CREATE TABLE feature_snapshot.operations AS SELECT * FROM main.operations WHERE 0;
          CREATE UNIQUE INDEX feature_snapshot.operations_by_id ON operations(id);
          CREATE TABLE feature_snapshot.events AS SELECT * FROM main.events WHERE 0;
          CREATE UNIQUE INDEX feature_snapshot.events_by_id ON events(id);
        ").map_err(storage)?;
        conn.execute(
            "INSERT INTO feature_snapshot.feature VALUES(?1,?2,?3)",
            params![feature, project, json!(roots).to_string()],
        )
        .map_err(storage)?;
        let (history_ids, packs) = legacy.unwrap_or_default();
        let ids = json!(history_ids).to_string();
        conn.execute("INSERT INTO feature_snapshot.history_blocks SELECT * FROM main.history_blocks WHERE id IN (SELECT value FROM json_each(?1))", [&ids]).map_err(storage)?;
        conn.execute("INSERT INTO feature_snapshot.payload_pack_objects SELECT * FROM main.payload_pack_objects WHERE pack IN (SELECT value FROM json_each(?1))", [json!(packs).to_string()]).map_err(storage)?;
        let legacy = i64::from(legacy.is_some());
        conn.execute("INSERT INTO feature_snapshot.operations
          WITH receipts AS (SELECT *,json_extract(result,'$.\"$devdesk_history_v1\"') marker FROM main.operations)
          SELECT id,fingerprint,result,versions,cursor FROM receipts
          WHERE CAST(substr(marker,instr(substr(marker,4),':')+4) AS INTEGER) IN
              (SELECT value FROM json_each(?1))
            OR id IN (SELECT definition_id FROM main.governance_records WHERE type='command_context'
                         AND id IN (SELECT id FROM feature_records))
            OR id IN (SELECT id FROM feature_operations)
            OR (?2 AND id LIKE 'archive-formal-sessions:%')", params![ids,legacy]).map_err(storage)?;
        conn.execute("INSERT INTO feature_snapshot.events
          SELECT * FROM main.events WHERE id IN (SELECT cursor FROM feature_snapshot.operations)
            OR target IN (SELECT id FROM feature_workflows UNION SELECT id FROM feature_owners UNION SELECT id FROM feature_sessions)
            OR json_extract(CASE WHEN kind='workflow.runtime' AND json_valid(detail) THEN detail ELSE '{}' END,
                       '$.root_instance_id') IN (SELECT id FROM feature_roots)
            OR (substr(detail,1,3)=char(29)||'h:' AND
                CAST(substr(detail,instr(substr(detail,4),':')+4) AS INTEGER)
                   IN (SELECT value FROM json_each(?1)))", [&ids]).map_err(storage)?;
        Ok(())
    })();
    let detached = conn
        .execute_batch("DETACH DATABASE feature_snapshot")
        .map_err(storage);
    build.and(detached)?;
    let copy = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(storage)?;
    let integrity: String = copy
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(storage)?;
    require(integrity == "ok", "工作项 数据库完整性检查失败")
}

struct Member {
    name: String,
    source: PathBuf,
    compress: bool,
}

fn collected(dir: &Path, prefix: &str, members: &mut Vec<Member>) -> Result<()> {
    reject_symlink(dir)?;
    if !dir.is_dir() {
        return Ok(());
    }
    for item in fs::read_dir(dir).map_err(storage)? {
        let item = item.map_err(storage)?;
        let path = item.path();
        let name = item.file_name();
        let name = name
            .to_str()
            .filter(|name| !name.contains('\\'))
            .ok_or_else(|| err("storage", "工作项 运行文件名无效"))?;
        if name.starts_with('.') || matches!(name, "auth.json" | "credentials.json") {
            continue;
        }
        let kind = item.file_type().map_err(storage)?;
        let member = format!("{prefix}/{name}");
        if kind.is_dir() {
            collected(&path, &member, members)?;
        } else if kind.is_file() {
            members.push(Member {
                name: member,
                source: path,
                compress: true,
            });
        }
    }
    Ok(())
}

fn verify_members(path: &Path, hashes: &BTreeMap<String, (u64, String)>) -> Result<()> {
    let mut packed = ZipArchive::new(File::open(path).map_err(storage)?).map_err(storage)?;
    for (name, (bytes, digest)) in hashes {
        let mut member = packed.by_name(name).map_err(storage)?;
        require(
            member.size() == *bytes && digest_reader(&mut member)? == *digest,
            "工作项包成员核对失败",
        )?;
    }
    Ok(())
}

fn digest_reader(reader: &mut impl Read) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(reader, &mut hash).map_err(storage)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn migrate(conn: &mut Connection, root: &Path, project: &str) -> Result<Value> {
    initialize(conn)?;
    let groups = {
        let mut query = conn.prepare("SELECT id,json_extract(data,'$.owner_id') FROM governance_records
           WHERE type='workflow_instance' AND id=json_extract(data,'$.root_instance_id') ORDER BY id").map_err(storage)?;
        let mut groups = BTreeMap::<String, Vec<String>>::new();
        for row in query
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .map_err(storage)?
        {
            let (workflow, owner) = row.map_err(storage)?;
            let owner = owner
                .filter(|v| v != project)
                .ok_or_else(|| err("invalid_scope", "没有可独立归档的 工作项 归属"))?;
            groups.entry(owner).or_default().push(workflow);
        }
        groups
    };
    require(
        groups.len() == 1,
        "旧版项目共享包需要先核对多个工作项 的对象归属",
    )?;
    let (feature, roots) = groups.into_iter().next().unwrap();
    package(conn, root, project, &feature, &roots, true)
}

fn package(
    conn: &mut Connection,
    root: &Path,
    project: &str,
    feature: &str,
    roots: &[String],
    legacy: bool,
) -> Result<Value> {
    let destination = pack_path(root, feature)?;
    if let Some(digest) = conn
        .query_row(
            "SELECT digest FROM feature_archives WHERE feature_id=?1",
            [&feature],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(storage)?
    {
        require(
            digest_reader(&mut File::open(&destination).map_err(storage)?)? == digest,
            "已发布 工作项包校验失败",
        )?;
        return Ok(json!({"feature_id":feature,"pack":destination,"changed":false}));
    }

    ownership(conn, feature, roots, None)?;
    let all_sessions = strings(conn, "SELECT id FROM sessions ORDER BY id")?;
    let sessions = strings(conn, "SELECT id FROM feature_sessions ORDER BY id")?;
    require(
        !legacy || all_sessions == sessions,
        "项目包含其他会话，旧包无法整包迁入单个 工作项",
    )?;
    let history = {
        let mut q = conn
            .prepare("SELECT id,digest FROM history_blocks WHERE ?1 ORDER BY id")
            .map_err(storage)?;
        q.query_map([legacy], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?
    };
    let packs = if legacy {
        strings(
            conn,
            "SELECT DISTINCT pack FROM payload_pack_objects ORDER BY pack",
        )?
    } else {
        Vec::new()
    };
    let stage = tempfile::tempdir_in(root).map_err(storage)?;
    let database = stage.path().join("feature.sqlite3");
    let history_ids = history.iter().map(|(id, _)| *id).collect::<Vec<_>>();
    snapshot(
        conn,
        &database,
        feature,
        project,
        roots,
        legacy.then_some((&history_ids, &packs)),
    )?;

    let mut members = vec![Member {
        name: "feature.sqlite3".into(),
        source: database.clone(),
        compress: true,
    }];
    for (_, digest) in &history {
        require(
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "历史块摘要无效",
        )?;
        let name = format!("{digest}.json.gz");
        members.push(Member {
            source: root.join("history").join(&name),
            name: format!("history/{name}"),
            compress: false,
        });
    }
    for pack in &packs {
        require(
            uuid::Uuid::parse_str(pack.strip_prefix("gzip-").unwrap_or(pack)).is_ok(),
            "旧正文包身份无效",
        )?;
        let name = format!("{pack}.pack");
        members.push(Member {
            source: root.join("payloads/packs").join(&name),
            name: format!("payloads/{name}"),
            compress: false,
        });
    }
    for session in &sessions {
        require(uuid::Uuid::parse_str(session).is_ok(), "会话身份无效")?;
        collected(
            &root.join("execution/sessions").join(session),
            &format!("execution/sessions/{session}"),
            &mut members,
        )?;
    }
    if legacy {
        for name in ["git-operations", "tests"] {
            collected(
                &root.join("execution").join(name),
                &format!("execution/{name}"),
                &mut members,
            )?;
        }
    } else {
        let operations: BTreeSet<String> = strings(conn, "SELECT id FROM feature_operations")?
            .into_iter()
            .collect();
        let owners = strings(
            conn,
            "SELECT id FROM feature_owners UNION SELECT id FROM feature_workflows",
        )?;
        let owners = owners.iter().map(String::as_str).collect();
        let active_owners = strings(
            conn,
            "SELECT DISTINCT json_extract(data,'$.owner_id') FROM main.governance_records
             WHERE type='workflow_instance' AND json_type(data,'$.owner_id')='text'
               AND json_extract(data,'$.status') NOT IN ('completed','failed','cancelled')
               AND json_extract(data,'$.owner_id') NOT IN (SELECT id FROM feature_owners)",
        )?;
        let active_owners: BTreeSet<&str> = active_owners.iter().map(String::as_str).collect();
        let journal = root.join("execution/git-operations");
        reject_symlink(&root.join("execution"))?;
        reject_symlink(&journal)?;
        if journal.is_dir() {
            for entry in fs::read_dir(&journal).map_err(storage)? {
                let entry = entry.map_err(storage)?;
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                let Some((kind, operation)) = split_journal(name) else {
                    continue;
                };
                if entry.file_type().map_err(storage)?.is_file()
                    && (operations.contains(operation) || owned_git_journal(&entry, kind, &owners)?)
                    && (active_owners.is_empty()
                        || !owned_git_journal(&entry, kind, &active_owners)?)
                {
                    members.push(Member {
                        name: format!("execution/git-operations/{name}"),
                        source: entry.path(),
                        compress: true,
                    });
                }
            }
        }
        for operation in operations {
            if uuid::Uuid::parse_str(&operation).is_ok() {
                collected(
                    &root.join("execution/tests").join(&operation),
                    &format!("execution/tests/{operation}"),
                    &mut members,
                )?;
            }
        }
    }
    let (objects, blocks) = if legacy {
        (Vec::new(), Vec::new())
    } else {
        let feature_db = Connection::open(&database).map_err(storage)?;
        let archived_history =
            history_archive::copy_feature_blocks(conn, &feature_db, stage.path())?;
        members.extend(archived_history.into_iter().map(|(name, source)| Member {
            name,
            source,
            compress: false,
        }));
        let objects = payload_store::stage_feature_objects(conn, &feature_db, root, stage.path())?;
        members.extend(objects.iter().map(|(sha, source)| Member {
            name: format!("objects/{sha}"),
            source: source.clone(),
            compress: true,
        }));
        let blocks = strings(
            &feature_db,
            "SELECT CAST(id AS TEXT) FROM history_blocks ORDER BY id",
        )?;
        (objects, blocks)
    };

    let parent = destination.parent().unwrap();
    fs::create_dir_all(parent).map_err(storage)?;
    let mut pending = tempfile::NamedTempFile::new_in(parent).map_err(storage)?;
    let mut writer = ZipWriter::new(pending.as_file_mut());
    let mut hashes = BTreeMap::new();
    for member in members {
        reject_symlink(&member.source)?;
        let mut file = File::open(&member.source).map_err(storage)?;
        let bytes = file.metadata().map_err(storage)?.len();
        let digest = digest_reader(&mut File::open(&member.source).map_err(storage)?)?;
        writer
            .start_file(
                &member.name,
                SimpleFileOptions::default().compression_method(if member.compress {
                    CompressionMethod::Deflated
                } else {
                    CompressionMethod::Stored
                }),
            )
            .map_err(storage)?;
        std::io::copy(&mut file, &mut writer).map_err(storage)?;
        hashes.insert(member.name, (bytes, digest));
    }
    writer
        .start_file("feature.json", SimpleFileOptions::default())
        .map_err(storage)?;
    serde_json::to_writer(
        &mut writer,
        &json!({"format":FORMAT,"feature_id":feature,
        "project_id":project,"roots":roots,"members":hashes}),
    )
    .map_err(storage)?;
    writer.finish().map_err(storage)?;
    pending.as_file().sync_all().map_err(storage)?;
    verify_members(pending.path(), &hashes)?;
    let digest = digest_reader(&mut File::open(pending.path()).map_err(storage)?)?;
    let bytes = pending.as_file().metadata().map_err(storage)?.len();
    pending.persist(&destination).map_err(storage)?;
    File::open(parent)
        .and_then(|p| p.sync_all())
        .map_err(storage)?;
    File::open(root)
        .and_then(|p| p.sync_all())
        .map_err(storage)?;
    let tx = conn.transaction().map_err(storage)?;
    tx.execute(
        "INSERT INTO feature_archives VALUES(?1,?2,?3,?4,?5)",
        params![
            feature,
            format!("{feature}.pack"),
            project,
            json!(roots).to_string(),
            digest
        ],
    )
    .map_err(storage)?;
    for (id, _) in &history {
        tx.execute(
            "INSERT INTO feature_pack_members VALUES('history',?1,?2)",
            params![id.to_string(), feature],
        )
        .map_err(storage)?;
    }
    for pack in &packs {
        tx.execute(
            "INSERT INTO feature_pack_members VALUES('payload',?1,?2)",
            params![pack, feature],
        )
        .map_err(storage)?;
    }
    for (sha, _) in &objects {
        tx.execute(
            "INSERT INTO feature_pack_objects VALUES(?1,?2)",
            params![sha, feature],
        )
        .map_err(storage)?;
    }
    for id in blocks {
        tx.execute(
            "INSERT INTO feature_pack_history VALUES(?1,?2)",
            params![id, feature],
        )
        .map_err(storage)?;
    }
    tx.execute(
        "INSERT OR IGNORE INTO feature_pack_members
        SELECT 'owner',id,?1 FROM feature_owners",
        [feature],
    )
    .map_err(storage)?;
    if legacy {
        tx.execute("UPDATE dataset_layout SET contract=?1 WHERE id=1", [LAYOUT])
            .map_err(storage)?;
    }
    tx.commit().map_err(storage)?;
    Ok(
        json!({"feature_id":feature,"pack":destination,"bytes":bytes,"history_blocks":history.len(),
        "legacy_payload_packs":packs.len(),"archived_sessions":sessions.len(),"changed":true}),
    )
}

fn split_journal(name: &str) -> Option<(&str, &str)> {
    let stem = name.strip_suffix(".json")?;
    let (kind, suffix) = stem.split_at_checked(stem.len().checked_sub(37)?)?;
    let operation = suffix.strip_prefix('-')?;
    uuid::Uuid::parse_str(operation).ok()?;
    Some((kind, operation))
}

/// Only the selected owner and descendants must be quiescent. Other work
/// can keep running and never participates in its SQLite snapshot.
pub(super) fn archive_ready(
    conn: &mut Connection,
    store: &SqliteStore,
    runtime_idle: bool,
) -> Result<(usize, bool)> {
    let root = &store.root;
    let project = store
        .project_id
        .as_deref()
        .ok_or_else(|| err("storage", "项目身份缺失"))?;
    initialize(conn)?;
    feature_projection::initialize(conn)?;
    register_old_owners(conn, root)?;
    let candidates: Vec<(String, String)> = {
        let mut query = conn
            .prepare(
                "SELECT id, json_extract(data,'$.owner_id') FROM main.governance_records root
             WHERE type='workflow_instance' AND id=json_extract(data,'$.root_instance_id')
               AND json_type(data,'$.owner_id')='text' ORDER BY id",
            )
            .map_err(storage)?;
        query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(storage)?
            .collect::<rusqlite::Result<_>>()
            .map_err(storage)?
    };
    let mut groups = BTreeMap::<String, Vec<String>>::new();
    for (id, owner) in candidates {
        if owner != project && uuid::Uuid::parse_str(&owner).is_ok() {
            groups.entry(owner).or_default().push(id);
        }
    }
    let mut archived = 0;
    let mut deferred = false;
    for (owner, roots) in groups {
        let already_cut = conn
            .prepare_cached("SELECT 1 FROM feature_cuts WHERE feature_id=?1")
            .map_err(storage)?
            .exists([&owner])
            .map_err(storage)?;
        if already_cut {
            continue;
        }
        // A failed root can still be retried under its original identity.
        // Keep its write-side revisions until the root completes or is cancelled.
        if conn.prepare_cached(
            "SELECT 1 FROM main.governance_records WHERE id IN (SELECT value FROM json_each(?1))
               AND type='workflow_instance' AND json_extract(data,'$.status')='failed' LIMIT 1"
        ).map_err(storage)?.exists([json!(roots).to_string()]).map_err(storage)? {
            continue;
        }
        if !ready(conn, &roots)? {
            continue;
        }
        ownership(conn, &owner, &roots, None)?;
        let busy = conn.prepare_cached(
            "SELECT 1 FROM main.executions WHERE session_id IN (SELECT id FROM temp.feature_sessions) AND writer_revoked=0
             UNION ALL SELECT 1 FROM main.turns WHERE session_id IN (SELECT id FROM temp.feature_sessions)
               AND status NOT IN ('completed','cancelled','failed')
             UNION ALL SELECT 1 FROM main.repository_operations WHERE id IN (SELECT id FROM temp.feature_operations)
               AND status NOT IN ('completed','failed','cancelled')
             UNION ALL SELECT 1 FROM main.governance_records WHERE id IN (SELECT id FROM temp.feature_records) AND (
                (type IN ('provider_poll_pending','provider_tool_intent','conversation_capture_intent',
                    'captured_experience_intent','sealed_command_intent','workflow_intent','worker_cleanup_intent')
                    AND json_extract(data,'$.status') IN ('prepared','capturing','captured'))
                OR (type IN ('platform_call','platform_test_cleanup','agent_context_call')
                    AND json_extract(data,'$.status') IN ('prepared','running'))
                OR (type IN ('worker_cleanup_work','controller_reply_work','platform_reply_work')
                    AND json_extract(data,'$.status')='pending')
                OR (type IN ('workflow_reconciliation','tool_call','workflow_change')
                    AND json_extract(data,'$.status') IN ('prepared','inspecting','retry_ready',
                       'dispatched','needs_reconciliation','waiting_quiescence'))
             ) LIMIT 1",
        ).map_err(storage)?.exists([]).map_err(storage)?;
        if busy {
            continue;
        }
        package(conn, root, project, &owner, &roots, false)?;
        conn.execute(
            "INSERT OR IGNORE INTO feature_archive_cleanup VALUES(?1)",
            [&owner],
        )
        .map_err(storage)?;
        if let Some(_publication) = store.connection.archive_publication()? {
            feature_projection::cut(conn, root, &owner)?;
            archived += 1;
        } else {
            deferred = true;
        }
    }
    deferred |= !clean_archived_project(conn, store, runtime_idle)?;
    Ok((archived, deferred))
}

fn clean_archived_project(
    conn: &mut Connection,
    store: &SqliteStore,
    runtime_idle: bool,
) -> Result<bool> {
    if !conn
        .prepare_cached("SELECT 1 FROM feature_cuts LIMIT 1")
        .map_err(storage)?
        .exists([])
        .map_err(storage)?
    {
        return Ok(true);
    }
    let root = &store.root;
    let idle = project_storage_idle(conn)?;
    if !idle
        && !conn
            .prepare_cached(
                "SELECT 1 FROM feature_archive_cleanup JOIN feature_cuts USING(feature_id) LIMIT 1",
            )
            .map_err(storage)?
            .exists([])
            .map_err(storage)?
    {
        return Ok(true);
    }
    let Some(_payloads) = store.connection.payload_cleanup()? else {
        return Ok(false);
    };
    let Some(_publication) = store.connection.archive_publication()? else {
        return Ok(false);
    };
    let pending = strings(
        conn,
        "SELECT c.feature_id FROM feature_archive_cleanup c
         JOIN feature_cuts s USING(feature_id) ORDER BY c.feature_id",
    )?;
    let idle = idle && project_storage_idle(conn)?;
    for feature in &pending {
        retire_scoped(conn, root, feature)?;
    }
    if root.join("payloads/objects").is_dir() {
        if idle {
            let mut retained = BTreeSet::new();
            // Older packs can refer to the original project payload store.
            let legacy: Vec<(String, String)> = {
                let mut query = conn.prepare(
                    "SELECT DISTINCT a.feature_id,a.digest FROM feature_archives a
                     JOIN feature_pack_members m USING(feature_id) WHERE m.kind IN ('payload','history')",
                ).map_err(storage)?;
                query
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                    .map_err(storage)?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(storage)?
            };
            for (feature, digest) in legacy {
                with_database(root, &feature, &digest, |archive| {
                    payload_store::keep_archive_references(conn, archive, &mut retained)
                })?;
            }
            payload_store::inline_small_receipts(conn)?;
            payload_store::retire_orphans(conn, root, retained)?;
        } else {
            payload_store::retire_archived_objects(conn, root, &pending)?;
        }
    }
    if idle && root.join("payloads/packs").is_dir() {
        retire_legacy_payloads(conn, root)?;
    }
    clean_empty(&root.join("payloads"))?;
    if !pending.is_empty() || idle && root.join("history").is_dir() {
        let tx = conn.transaction().map_err(storage)?;
        history_archive::prune(&tx)?;
        tx.execute(
            "DELETE FROM feature_archive_cleanup WHERE feature_id IN (SELECT value FROM json_each(?1))",
            [json!(pending).to_string()],
        ).map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    clean_empty(&root.join("history"))?;
    {
        let _directories = match ARTIFACT_DIRECTORIES.try_write() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(false),
            Err(error) => return Err(storage(error)),
        };
        clean_empty(&root.join("artifacts"))?;
    }
    if runtime_idle && idle {
        retire_runtime_cache(root, &[])?;
    }
    Ok(true)
}

fn retire_legacy_payloads(conn: &Connection, root: &Path) -> Result<()> {
    use std::io::{Seek, SeekFrom};

    let dir = root.join("payloads/packs");
    reject_symlink(&root.join("payloads"))?;
    reject_symlink(&dir)?;
    let mut query = conn
        .prepare_cached(
            "SELECT m.identity, c.feature_id, c.digest FROM feature_pack_members m
         JOIN feature_cuts c USING(feature_id) JOIN feature_archives a USING(feature_id)
         WHERE m.kind='payload' AND c.digest=a.digest ORDER BY c.feature_id,m.identity",
        )
        .map_err(storage)?;
    let mut verified = BTreeSet::new();
    for row in query
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(storage)?
    {
        let (name, feature, digest) = row.map_err(storage)?;
        require(
            uuid::Uuid::parse_str(name.strip_prefix("gzip-").unwrap_or(&name)).is_ok(),
            "旧正文包身份无效",
        )?;
        let path = dir.join(format!("{name}.pack"));
        reject_symlink(&path)?;
        if !path.is_file() {
            continue;
        }
        if verified.insert(feature.clone()) {
            let mut pack = File::open(pack_path(root, &feature)?).map_err(storage)?;
            require(
                digest_reader(&mut pack)? == digest,
                "工作项包校验失败，无法清理原文件",
            )?;
        }
        let Some((mut packed, start, length)) = payload_location(conn, root, &name)? else {
            continue;
        };
        let mut loose = File::open(&path).map_err(storage)?;
        require(
            loose.metadata().map_err(storage)?.len() == length,
            "旧正文包大小与归档不符",
        )?;
        packed.seek(SeekFrom::Start(start)).map_err(storage)?;
        require(
            digest_reader(&mut loose)? == digest_reader(&mut packed.take(length))?,
            "旧正文包与归档内容不符",
        )?;
        fs::remove_file(path).map_err(storage)?;
    }
    Ok(())
}

fn register_old_owners(conn: &Connection, root: &Path) -> Result<()> {
    for (feature, digest) in archives(conn)? {
        if feature_for(conn, "owner", &feature)?.is_some() {
            continue;
        }
        let owners = with_database(root, &feature, &digest, |archive| {
            strings(
                archive,
                "SELECT DISTINCT json_extract(data,'$.owner_id') FROM governance_records
                WHERE type='workflow_instance' AND json_type(data,'$.owner_id')='text'",
            )
        })?;
        let mut insert = conn
            .prepare_cached("INSERT OR IGNORE INTO feature_pack_members VALUES('owner',?1,?2)")
            .map_err(storage)?;
        for owner in owners
            .iter()
            .filter(|o| uuid::Uuid::parse_str(o).is_ok())
            .chain(std::iter::once(&feature))
        {
            insert.execute(params![owner, feature]).map_err(storage)?;
        }
    }
    Ok(())
}

fn retire_scoped(conn: &mut Connection, root: &Path, feature: &str) -> Result<()> {
    let digest: String = conn
        .query_row(
            "SELECT digest FROM feature_archives WHERE feature_id=?1",
            [feature],
            |row| row.get(0),
        )
        .map_err(storage)?;
    let (sessions, artifacts) = with_database(root, feature, &digest, |archive| {
        Ok((
            strings(archive, "SELECT id FROM sessions")?,
            load_table::<Artifact>(archive, "artifacts")?,
        ))
    })?;
    let files = FileArtifacts::new(root.to_owned());
    for artifact in artifacts {
        if conn
            .prepare_cached("SELECT 1 FROM main.artifacts WHERE relative_path=?1")
            .map_err(storage)?
            .exists([&artifact.relative_path])
            .map_err(storage)?
        {
            continue;
        }
        let path = files.checked_path(&artifact.relative_path)?;
        if path.is_file() {
            require(
                digest_reader(&mut File::open(&path).map_err(storage)?)? == artifact.sha256,
                "产物已变化，原文件仍需保留",
            )?;
            fs::remove_file(path).map_err(storage)?;
        }
    }
    for session in sessions {
        if uuid::Uuid::parse_str(&session).is_ok()
            && !conn
                .prepare_cached("SELECT 1 FROM main.sessions WHERE id=?1")
                .map_err(storage)?
                .exists([&session])
                .map_err(storage)?
        {
            crate::domain_work_purge::remove_path(
                root,
                &Path::new("execution/sessions").join(session),
                true,
            )?;
        }
    }
    let hashes: BTreeMap<String, (u64, String)> =
        serde_json::from_value(manifest(root, feature)?["members"].clone()).map_err(storage)?;
    for (name, (size, hash)) in hashes {
        let Some(operation) = name
            .strip_prefix("execution/git-operations/")
            .and_then(split_journal)
            .map(|(_, op)| op)
            .or_else(|| {
                name.strip_prefix("execution/tests/")
                    .and_then(|p| p.split_once('/'))
                    .map(|(op, _)| op)
            })
        else {
            continue;
        };
        if conn
            .prepare_cached(
                "SELECT 1 FROM main.repository_operations WHERE id=?1
                                 AND status NOT IN ('completed','failed','cancelled')",
            )
            .map_err(storage)?
            .exists([operation])
            .map_err(storage)?
        {
            continue;
        }
        let mut path = root.to_owned();
        for part in Path::new(&name).components() {
            let std::path::Component::Normal(part) = part else {
                return Err(err("storage", "执行归档路径无效"));
            };
            path.push(part);
            reject_symlink(&path)?;
        }
        if path.is_file() {
            require(
                path.metadata().map_err(storage)?.len() == size
                    && digest_reader(&mut File::open(&path).map_err(storage)?)? == hash,
                "Git 或测试记录已变化，原文件仍需保留",
            )?;
            fs::remove_file(path).map_err(storage)?;
        }
    }
    Ok(())
}

pub(super) fn ready(conn: &Connection, roots: &[String]) -> Result<bool> {
    let active = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM main.governance_records WHERE type='workflow_instance'
           AND json_extract(data,'$.root_instance_id') IN (SELECT value FROM json_each(?1))
           AND coalesce(json_extract(data,'$.status'),'') NOT IN ('completed','cancelled','failed'))
          OR EXISTS(SELECT 1 FROM main.governance_records WHERE type='workflow_controller'
           AND json_extract(data,'$.root_instance_id') IN (SELECT value FROM json_each(?1))
           AND coalesce(json_extract(data,'$.status'),'')!='closed')",
            [json!(roots).to_string()],
            |row| row.get::<_, bool>(0),
        )
        .map_err(storage)?;
    Ok(!active)
}

fn manifest(root: &Path, feature: &str) -> Result<Value> {
    let mut archive = archive(root, feature)?;
    let file = archive.by_name("feature.json").map_err(storage)?;
    require(file.size() <= 4 * 1024 * 1024, "工作项 归档清单超出上限")?;
    let result: Value = serde_json::from_reader(file).map_err(storage)?;
    require(
        result["format"] == FORMAT && result["feature_id"] == feature,
        "工作项 归档清单身份不符",
    )?;
    Ok(result)
}

pub(super) fn recover_replacements(conn: &Connection, root: &Path) -> Result<()> {
    for (feature, digest) in archives(conn)? {
        let installed = pack_path(root, &feature)?;
        let previous = installed.with_extension("previous");
        reject_symlink(&previous)?;
        if previous.is_file() {
            let matches = |p: &Path| -> Result<bool> {
                Ok(p.is_file() && digest_reader(&mut File::open(p).map_err(storage)?)? == digest)
            };
            if matches(&installed)? {
                fs::remove_file(&previous).map_err(storage)?;
            } else {
                require(matches(&previous)?, "工作项包替换校验失败")?;
                fs::rename(&previous, &installed).map_err(storage)?;
            }
            File::open(installed.parent().unwrap())
                .and_then(|dir| dir.sync_all())
                .map_err(storage)?;
        }
    }
    Ok(())
}

/// Extend original v1 packs in place offline before cutting remaining
/// project copies. Existing immutable file members are carried forward.
pub(super) fn extend_legacy(conn: &mut Connection, root: &Path, feature: &str) -> Result<()> {
    initialize(conn)?;
    feature_projection::initialize(conn)?;
    recover_replacements(conn, root)?;
    let (project, roots, digest): (String, String, String) = conn
        .query_row(
            "SELECT project_id,roots,digest FROM feature_archives WHERE feature_id=?1",
            [feature],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(storage)?
        .ok_or_else(|| err("not_found", "工作项包未登记"))?;
    let complete = with_database(root, feature, &digest, |archive| {
        archive
            .prepare_cached(
                "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='resource_versions'",
            )
            .map_err(storage)?
            .exists([])
            .map_err(storage)
    })?;
    if complete {
        return Ok(());
    }
    let roots: Vec<String> = serde_json::from_str(&roots).map_err(storage)?;
    require(ready(conn, &roots)?, "工作项仍在运转，不能替换归档")?;
    let stage = tempfile::tempdir_in(root).map_err(storage)?;
    let original = stage.path().join("feature.sqlite3");
    let additional = stage.path().join("current.sqlite3");
    let mut archive = archive(root, feature)?;
    std::io::copy(
        &mut archive.by_name("feature.sqlite3").map_err(storage)?,
        &mut File::create(&original).map_err(storage)?,
    )
    .map_err(storage)?;
    let feature_db = Connection::open(&original).map_err(storage)?;
    let blocks = strings(&feature_db, "SELECT CAST(id AS TEXT) FROM history_blocks")?
        .iter()
        .map(|id| id.parse().map_err(storage))
        .collect::<Result<Vec<i64>>>()?;
    let packs = strings(
        &feature_db,
        "SELECT DISTINCT pack FROM payload_pack_objects",
    )?;
    ownership(conn, feature, &roots, Some(&original))?;
    snapshot(
        conn,
        &additional,
        feature,
        &project,
        &roots,
        Some((&blocks, &packs)),
    )?;
    feature_db
        .execute(
            "ATTACH DATABASE ?1 AS extra",
            [additional.to_string_lossy().as_ref()],
        )
        .map_err(storage)?;
    for (table, keys) in feature_projection::TABLES.iter().copied().chain([
        ("repository_operations", &["id"][..]),
        ("repository_worktrees", &["id"][..]),
        ("source_definitions", &["reference"][..]),
    ]) {
        if feature_db
            .prepare_cached("SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name=?1")
            .map_err(storage)?
            .exists([table])
            .map_err(storage)?
        {
            let key = keys
                .iter()
                .map(|key| format!("a.{key}=m.{key}"))
                .collect::<Vec<_>>()
                .join(" AND ");
            let cols = feature_projection::columns(&feature_db, table)?.join(",");
            feature_db
                .execute_batch(&format!(
                    "INSERT INTO main.{table} ({cols}) SELECT {cols} FROM extra.{table} a
                 WHERE NOT EXISTS(SELECT 1 FROM main.{table} m WHERE {key})"
                ))
                .map_err(storage)?;
        } else {
            feature_db
                .execute_batch(&format!(
                    "CREATE TABLE main.{table} AS SELECT * FROM extra.{table}"
                ))
                .map_err(storage)?;
        }
    }
    feature_db
        .execute_batch("DETACH DATABASE extra; VACUUM;")
        .map_err(storage)?;
    let check: String = feature_db
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(storage)?;
    require(check == "ok", "工作项数据库完整性检查失败")?;
    drop(feature_db);

    let value = manifest(root, feature)?;
    let mut hashes: BTreeMap<String, (u64, String)> =
        serde_json::from_value(value["members"].clone()).map_err(storage)?;
    let installed = pack_path(root, feature)?;
    let mut pending =
        tempfile::NamedTempFile::new_in(installed.parent().unwrap()).map_err(storage)?;
    let mut writer = ZipWriter::new(pending.as_file_mut());
    for name in hashes.keys().filter(|name| *name != "feature.sqlite3") {
        writer
            .raw_copy_file(archive.by_name(name).map_err(storage)?)
            .map_err(storage)?;
    }
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    writer
        .start_file("feature.sqlite3", options)
        .map_err(storage)?;
    std::io::copy(&mut File::open(&original).map_err(storage)?, &mut writer).map_err(storage)?;
    hashes.insert(
        "feature.sqlite3".into(),
        (
            original.metadata().map_err(storage)?.len(),
            digest_reader(&mut File::open(original).map_err(storage)?)?,
        ),
    );
    writer
        .start_file("feature.json", options)
        .map_err(storage)?;
    serde_json::to_writer(
        &mut writer,
        &json!({"format":FORMAT,"project_id":project,"feature_id":feature,
        "roots":roots,"members":hashes}),
    )
    .map_err(storage)?;
    writer.finish().map_err(storage)?;
    pending.as_file().sync_all().map_err(storage)?;
    verify_members(pending.path(), &hashes)?;
    let digest = digest_reader(&mut File::open(pending.path()).map_err(storage)?)?;

    let previous = installed.with_extension("previous");
    fs::hard_link(&installed, &previous).map_err(storage)?;
    let sync = || {
        File::open(installed.parent().unwrap())
            .and_then(|dir| dir.sync_all())
            .map_err(storage)
    };
    sync()?;
    pending.persist(&installed).map_err(storage)?;
    sync()?;
    let tx = conn.transaction().map_err(storage)?;
    tx.execute(
        "UPDATE feature_archives SET digest=?1 WHERE feature_id=?2",
        params![digest, feature],
    )
    .map_err(storage)?;
    // Keep readers on the replacement across an interrupted cut. A stale
    // digest in feature_cuts makes the next split retry duplicate removal.
    tx.commit().map_err(storage)?;
    recover_replacements(conn, root)
}

fn clean_empty(root: &Path) -> Result<()> {
    reject_symlink(root)?;
    if !root.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(root).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        if entry.file_type().map_err(storage)?.is_dir() {
            clean_empty(&entry.path())?;
        } else if entry.file_name() == ".DS_Store" && entry.file_type().map_err(storage)?.is_file()
        {
            fs::remove_file(entry.path()).map_err(storage)?;
        }
    }
    remove_empty_directory(root)
}

fn remove_empty_directory(root: &Path) -> Result<()> {
    match fs::remove_dir(root) {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::DirectoryNotEmpty | std::io::ErrorKind::NotFound
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(storage(error)),
    }
}

fn retire_runtime_cache(root: &Path, sessions: &[String]) -> Result<()> {
    let execution = root.join("execution");
    reject_symlink(&execution)?;
    for session in sessions {
        require(uuid::Uuid::parse_str(session).is_ok(), "归档会话身份无效")?;
        let session = execution.join("sessions").join(session);
        reject_symlink(&session)?;
        for relative in [
            "state/codex/auth.json",
            "state/codex/.sandbox_migration",
            "state/codex/.sqlite-maintenance.lock",
            "state/codex/thread-writer-locks/.coordination.lock",
            "state/zcode/.zcode/cli/config.json",
        ] {
            let mut path = session.clone();
            for part in Path::new(relative).components() {
                path.push(part);
                reject_symlink(&path)?;
            }
            if path.is_file() {
                fs::remove_file(path).map_err(storage)?;
            }
        }
    }
    if execution.is_dir() {
        for entry in fs::read_dir(&execution).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            let name = entry.file_name();
            let Some((prefix, suffix)) = name.to_str().and_then(|name| name.rsplit_once('.'))
            else {
                continue;
            };
            let digest = match suffix {
                "json" => prefix
                    .strip_prefix(".permission-")
                    .or_else(|| prefix.strip_prefix(".seccomp-")),
                "js" | "mjs" => prefix.strip_prefix(".tool-policy-"),
                _ => None,
            };
            if entry.file_type().map_err(storage)?.is_file()
                && (entry.file_name() == ".DS_Store"
                    || digest
                        .is_some_and(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit())))
            {
                fs::remove_file(entry.path()).map_err(storage)?;
            }
        }
    }
    for name in ["sessions", "git-operations", "tests"] {
        clean_empty(&execution.join(name))?;
    }
    remove_empty_directory(&execution)
}

pub(super) fn retire_sources(conn: &Connection, root: &Path) -> Result<Value> {
    let packs = {
        let mut q = conn
            .prepare("SELECT feature_id,digest FROM feature_archives")
            .map_err(storage)?;
        q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?
    };
    require(!packs.is_empty(), "请先发布并核验 工作项包")?;
    let mut retiring = Vec::new();
    let mut sessions = Vec::new();
    for (feature, digest) in packs {
        let packed = pack_path(root, &feature)?;
        require(
            digest_reader(&mut File::open(&packed).map_err(storage)?)? == digest,
            "工作项包校验失败，无法清理原文件",
        )?;
        let manifest = manifest(root, &feature)?;
        let hashes: BTreeMap<String, (u64, String)> =
            serde_json::from_value(manifest["members"].clone()).map_err(storage)?;
        verify_members(&packed, &hashes)?;
        sessions.extend(with_database(root, &feature, &digest, |archive| {
            strings(archive, "SELECT id FROM sessions")
        })?);
        for (member, (bytes, sha)) in hashes {
            let relative = if let Some(old) = member.strip_prefix("payloads/") {
                format!("payloads/packs/{old}")
            } else if member.starts_with("history/") || member.starts_with("execution/") {
                member
            } else {
                continue;
            };
            let mut target = root.to_owned();
            for part in Path::new(&relative).components() {
                let std::path::Component::Normal(part) = part else {
                    return Err(err("storage", "工作项 清理路径无效"));
                };
                target.push(part);
                reject_symlink(&target)?;
            }
            match File::open(&target) {
                Ok(mut source) => {
                    require(
                        source.metadata().map_err(storage)?.len() == bytes
                            && digest_reader(&mut source)? == sha,
                        "原文件已经变化，仍需保留",
                    )?;
                    retiring.push((target, bytes));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(storage(e)),
            }
        }
    }
    for (path, _) in &retiring {
        fs::remove_file(path).map_err(storage)?;
    }
    for dir in [
        "history",
        "payloads",
        "execution/sessions",
        "execution/git-operations",
        "execution/tests",
    ] {
        clean_empty(&root.join(dir))?;
    }
    retire_runtime_cache(root, &sessions)?;
    Ok(
        json!({"retired_files":retiring.len(),"retired_logical_bytes":retiring.iter().map(|(_,size)|size).sum::<u64>()}),
    )
}

type Receipt = (String, String, String, u64);

fn native_receipt(id: &str) -> bool {
    [
        "provider-observe-batch:",
        "provider-poll-settle:",
        "provider-poll-observe:",
    ]
    .iter()
    .any(|prefix| id.starts_with(prefix))
}

#[derive(Default)]
struct DatabaseCache(Vec<(PathBuf, String, Connection)>);
static DATABASES: std::sync::OnceLock<Mutex<DatabaseCache>> = std::sync::OnceLock::new();

pub(super) fn with_database<T>(
    root: &Path,
    feature: &str,
    digest: &str,
    read: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    let key = pack_path(root, feature)?;
    let mut cache = DATABASES
        .get_or_init(Default::default)
        .lock()
        .map_err(storage)?;
    if let Some(i) = cache
        .0
        .iter()
        .position(|(file, hash, _)| file == &key && hash == digest)
    {
        let entry = cache.0.remove(i);
        cache.0.push(entry);
    } else {
        require(
            digest_reader(&mut File::open(&key).map_err(storage)?)? == digest,
            "工作项包与项目索引的摘要不符",
        )?;
        let manifest = manifest(root, feature)?;
        let (size, sha): (u64, String) =
            serde_json::from_value(manifest["members"]["feature.sqlite3"].clone())
                .map_err(storage)?;
        require(size <= 256 * 1024 * 1024, "工作项 数据库超过解包上限")?;
        let mut zip = archive(root, feature)?;
        let mut entry = zip.by_name("feature.sqlite3").map_err(storage)?;
        require(entry.size() == size, "工作项 数据库大小与清单不相符")?;
        let mut temporary = tempfile::NamedTempFile::new().map_err(storage)?;
        std::io::copy(&mut entry, &mut temporary).map_err(storage)?;
        require(
            digest_reader(&mut File::open(temporary.path()).map_err(storage)?)? == sha,
            "工作项 数据库校验失败",
        )?;
        cache.0.retain(|(file, _, _)| file != &key);
        let read_only = Connection::open_with_flags(
            temporary.path(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(storage)?;
        // The SQLite handle retains the unlinked file for its bounded cache lifetime.
        drop(temporary);
        cache.0.push((key, digest.into(), read_only));
        if cache.0.len() > 4 {
            cache.0.remove(0);
        }
    }
    read(
        &cache
            .0
            .last()
            .ok_or_else(|| err("storage", "工作项 数据库缓存未建立"))?
            .2,
    )
}

pub(super) fn contains_archives(conn: &Connection) -> Result<bool> {
    Ok(!archives(conn)?.is_empty())
}

pub(super) fn include_purge_members(
    conn: &Connection,
    root: &Path,
    feature: &str,
    plan: &mut Value,
) -> Result<()> {
    let digest: Option<String> = conn
        .query_row(
            "SELECT digest FROM feature_archives WHERE feature_id=?1",
            [feature],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    let Some(digest) = digest else { return Ok(()) };
    with_database(root, feature, &digest, |archive| {
        for (key, sql) in [
            ("sessions", "SELECT id FROM sessions"),
            (
                "workflows",
                "SELECT id FROM governance_records WHERE type='workflow_instance'",
            ),
            (
                "owners",
                "SELECT json_extract(data,'$.owner_id') FROM governance_records
                WHERE type='workflow_instance' AND json_type(data,'$.owner_id')='text'",
            ),
            ("operations", "SELECT id FROM repository_operations"),
            (
                "experiences",
                "SELECT id FROM governance_records WHERE type='experience'",
            ),
        ] {
            let mut ids: BTreeSet<String> =
                serde_json::from_value(plan[key].clone()).map_err(storage)?;
            ids.extend(strings(archive, sql)?);
            plan[key] = json!(ids);
        }
        Ok(())
    })
}

pub(super) fn detach(conn: &Connection, root: &Path, feature: &str) -> Result<bool> {
    let sealed = conn
        .prepare_cached("SELECT 1 FROM feature_archives WHERE feature_id=?1")
        .map_err(storage)?
        .exists([feature])
        .map_err(storage)?;
    if !sealed {
        return Ok(false);
    }
    payload_store::preserve_before_feature_removal(conn, root, feature)?;
    history_archive::preserve_before_feature_removal(conn, feature)?;
    for table in [
        "feature_cuts",
        "feature_archive_cleanup",
        "feature_pack_members",
        "feature_pack_objects",
        "feature_pack_history",
        "feature_archives",
    ] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE feature_id=?1"),
            [feature],
        )
        .map_err(storage)?;
    }
    Ok(true)
}

pub(super) fn remove_pack(root: &Path, feature: &str) -> Result<()> {
    let path = pack_path(root, feature)?;
    feature_cache::remove(root, feature)?;
    crate::domain_work_purge::remove_path(
        root,
        &Path::new("features").join(format!("{feature}.pack")),
        false,
    )?;
    if let Some(cache) = DATABASES.get() {
        cache
            .lock()
            .map_err(storage)?
            .0
            .retain(|(file, _, _)| file != &path);
    }
    if let Some(parent) = path.parent().filter(|parent| parent.is_dir()) {
        File::open(parent)
            .and_then(|parent| parent.sync_all())
            .map_err(storage)?;
    }
    Ok(())
}

fn archives(conn: &Connection) -> Result<Vec<(String, String)>> {
    if !conn
        .prepare_cached("SELECT 1 FROM sqlite_schema WHERE name='feature_archives'")
        .map_err(storage)?
        .exists([])
        .map_err(storage)?
    {
        return Ok(Vec::new());
    }
    let mut query = conn
        .prepare_cached("SELECT feature_id,digest FROM feature_archives ORDER BY feature_id")
        .map_err(storage)?;
    query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

fn receipt(conn: &Connection, id: &str) -> Result<Option<Receipt>> {
    conn.query_row(
        "SELECT fingerprint,result,versions,cursor FROM operations WHERE id=?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )
    .optional()
    .map_err(storage)
}

pub(super) fn archived_receipt(conn: &Connection, id: &str) -> Result<Option<Receipt>> {
    if !native_receipt(id)
        && !conn
            .prepare_cached("SELECT 1 FROM main.sqlite_schema WHERE name='feature_cuts'")
            .map_err(storage)?
            .exists([])
            .map_err(storage)?
    {
        return Ok(None);
    }
    let packs = archives(conn)?;
    if packs.is_empty() {
        return Ok(None);
    }
    let root = project_storage::connection_root(conn)
        .ok_or_else(|| err("storage", "工作项 归档缺少项目目录"))?;
    for (feature, digest) in packs {
        if let Some(saved) =
            with_database(&root, &feature, &digest, |archive| receipt(archive, id))?
        {
            return Ok(Some(saved));
        }
    }
    Ok(None)
}

pub(super) fn archived_artifact_owner(
    conn: &Connection,
    root: &Path,
    id: Option<&str>,
    path: &str,
    sha: &str,
) -> Result<Option<String>> {
    for (feature, digest) in archives(conn)? {
        if with_database(root, &feature, &digest, |archive| {
            archive
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM artifacts WHERE (?1 IS NULL OR id=?1)
               AND relative_path=?2 AND sha256=?3)",
                    params![id, path, sha],
                    |row| row.get(0),
                )
                .map_err(storage)
        })? {
            return Ok(Some(feature));
        }
    }
    Ok(None)
}

pub(super) fn archived_event_detail(conn: &Connection, cursor: u64) -> Result<Option<String>> {
    let entries = archives(conn)?;
    if entries.is_empty() {
        return Ok(None);
    }
    let root =
        project_storage::connection_root(conn).ok_or_else(|| err("storage", "工作档案目录缺失"))?;
    for (feature, digest) in entries {
        if let Some(detail) = with_database(&root, &feature, &digest, |archive| {
            archive
                .query_row(
                    "SELECT detail FROM events WHERE id=?1 AND kind='resource.changed'",
                    [cursor],
                    |r| r.get(0),
                )
                .optional()
                .map_err(storage)
        })? {
            return Ok(Some(detail));
        }
    }
    Ok(None)
}

pub(super) fn retire_receipts(conn: &mut Connection, root: &Path) -> Result<usize> {
    let packs = archives(conn)?;
    let tx = conn.transaction().map_err(storage)?;
    let mut retired = 0;
    for (feature, digest) in packs {
        let rows = with_database(root, &feature, &digest, |archive| {
            let mut query = archive
                .prepare("SELECT id,fingerprint,result,versions,cursor FROM operations")
                .map_err(storage)?;
            query
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?),
                    ))
                })
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<(String, Receipt)>>>()
                .map_err(storage)
        })?;
        for (id, expected) in rows.into_iter().filter(|(id, _)| native_receipt(id)) {
            if let Some(actual) = receipt(&tx, &id)? {
                require(actual == expected, "要清退的幂等回执与 工作项包不一致")?;
                retired += tx
                    .execute("DELETE FROM operations WHERE id=?1", [id])
                    .map_err(storage)?;
            }
        }
    }
    tx.commit().map_err(storage)?;
    Ok(retired)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, os::unix::fs::FileExt};

    #[test]
    fn reads_a_retired_receipt_and_original_payload_offset_from_one_feature_pack() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let feature = id();
        let payload = id();
        let engine = Connection::open(root.join("engineering.sqlite3")).unwrap();
        initialize(&engine).unwrap();
        feature_projection::initialize(&engine).unwrap();
        engine.execute_batch("CREATE TABLE operations(id TEXT PRIMARY KEY,fingerprint TEXT,result TEXT,versions TEXT,cursor INTEGER);
              CREATE TABLE events(id INTEGER PRIMARY KEY,kind TEXT,detail TEXT);").unwrap();
        let database = root.join("fixture.sqlite3");
        let data = Connection::open(&database).unwrap();
        data.execute_batch("CREATE TABLE operations(id TEXT PRIMARY KEY,fingerprint TEXT,result TEXT,versions TEXT,cursor INTEGER);
             CREATE TABLE events(id INTEGER PRIMARY KEY,kind TEXT,detail TEXT);
             INSERT INTO operations VALUES('provider-poll-observe:key','fingerprint','true','[]',7),
               ('workflow-accept:old','fingerprint','true','{\"$devdesk_event_versions\":1}',10);
             INSERT INTO events VALUES(10,'resource.changed','[[\"governance\",\"old-result\",2]]');").unwrap();
        drop(data);
        let sqlite = fs::read(&database).unwrap();
        let digest = format!("{:x}", Sha256::digest(&sqlite));
        let path = pack_path(root, &feature).unwrap();
        fs::create_dir(path.parent().unwrap()).unwrap();
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file("feature.sqlite3", options).unwrap();
        zip.write_all(&sqlite).unwrap();
        zip.start_file(format!("payloads/{payload}.pack"), options)
            .unwrap();
        zip.write_all(b"prefixbody").unwrap();
        zip.start_file("feature.json", options).unwrap();
        serde_json::to_writer(
            &mut zip,
            &json!({"format":FORMAT,"feature_id":feature,
            "members":{"feature.sqlite3":[sqlite.len(),digest]}}),
        )
        .unwrap();
        zip.finish().unwrap();
        let archive_digest = digest_reader(&mut File::open(&path).unwrap()).unwrap();
        engine
            .execute(
                "INSERT INTO feature_archives VALUES(?1,?2,'project','[]',?3)",
                params![feature, format!("{feature}.pack"), archive_digest],
            )
            .unwrap();
        engine
            .execute(
                "INSERT INTO feature_cuts VALUES(?1,?2)",
                params![feature, archive_digest],
            )
            .unwrap();
        engine
            .execute(
                "INSERT INTO feature_pack_members VALUES('payload',?1,?2)",
                params![payload, feature],
            )
            .unwrap();
        let (file, base, size) = payload_location(&engine, root, &payload).unwrap().unwrap();
        assert_eq!(size, 10);
        let mut bytes = [0; 4];
        file.read_exact_at(&mut bytes, base + 6).unwrap();
        assert_eq!(&bytes, b"body");
        let old_dir = root.join("payloads/packs");
        fs::create_dir_all(&old_dir).unwrap();
        let old = old_dir.join(format!("{payload}.pack"));
        fs::write(&old, b"prefixedit").unwrap();
        assert!(retire_legacy_payloads(&engine, root).is_err());
        assert!(old.is_file());
        fs::write(&old, b"prefixbody").unwrap();
        retire_legacy_payloads(&engine, root).unwrap();
        assert!(!old.exists());
        let result = archived_receipt(&engine, "provider-poll-observe:key")
            .unwrap()
            .unwrap();
        assert_eq!(
            result,
            ("fingerprint".into(), "true".into(), "[]".into(), 7)
        );
        assert!(
            archived_receipt(&engine, "provider-poll-observe:missing")
                .unwrap()
                .is_none()
        );
        let replay = resource_commits::replay_on(&engine, "workflow-accept:old", "fingerprint")
            .unwrap()
            .unwrap();
        assert_eq!(replay.result, true);
        assert_eq!(replay.cursor, 10);
        assert_eq!(replay.versions[0].resource.id, "old-result");
        assert_eq!(replay.versions[0].revision, 2);
        assert!(resource_commits::replay_on(&engine, "workflow-accept:old", "wrong").is_err());
    }
}
