//! Immutable, checksummed history blocks. SQLite keeps the existing record keys
//! and fields used by indexed queries. Readers resolve bodies only on demand.
use super::*;
use flate2::{Compression, bufread::GzDecoder, write::GzEncoder};
use rusqlite::{OptionalExtension, params};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    io::{BufReader, Read, Write},
    sync::Arc,
};

pub(super) const LAYOUT: &str = "single-host-resource-v2-cold-history";
pub(super) const KEY: &str = "$devdesk_history_v1";
const PREFIX: &str = "\u{1d}h:";
/// Target size when batching entries into one block; larger entries get a block of their own.
const MAX_BLOCK_BYTES: usize = 32 * 1024 * 1024;

#[derive(Serialize, serde::Deserialize)]
struct Entry {
    table: String,
    id: String,
    body: String,
}

type Block = Arc<Vec<Entry>>;
type Blocks = BTreeMap<(PathBuf, i64), Block>;
thread_local! {
    static READ_BLOCKS: RefCell<Option<Blocks>> = const { RefCell::new(None) };
}

pub(super) struct Scope(bool);
pub(super) fn read_scope() -> Scope {
    Scope(READ_BLOCKS.with_borrow_mut(|blocks| {
        if blocks.is_some() {
            return false;
        }
        *blocks = Some(BTreeMap::new());
        true
    }))
}
impl Drop for Scope {
    fn drop(&mut self) {
        if self.0 {
            READ_BLOCKS.with_borrow_mut(|blocks| *blocks = None);
        }
    }
}

pub(super) fn initialize(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS history_blocks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            digest TEXT NOT NULL,
            bytes INTEGER NOT NULL
        );",
    )
    .map_err(storage)
}

fn directory(conn: &Connection) -> Result<PathBuf> {
    let path = project_storage::connection_root(conn)
        .ok_or_else(|| err("storage", "历史归档项目没有路径"))?
        .join("history");
    reject_symlink(&path)?;
    Ok(path)
}

fn path(dir: &Path, digest: &str) -> Result<PathBuf> {
    require(
        digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "无效历史归档摘要",
    )?;
    let path = dir.join(format!("{digest}.json.gz"));
    reject_symlink(&path)?;
    Ok(path)
}

fn block(conn: &Connection, id: i64) -> Result<Block> {
    let dir = directory(conn)?;
    let key = (dir, id);
    if let Some(block) = READ_BLOCKS.with_borrow(|cache| cache.as_ref()?.get(&key).cloned()) {
        return Ok(block);
    }
    let (digest, bytes): (String, usize) = conn
        .query_row(
            "SELECT digest,bytes FROM history_blocks WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(storage)?;
    let raw = if let Some(compressed) = feature_pack::history(conn, id, &digest)? {
        decode(std::io::Cursor::new(compressed), &digest, bytes)?
    } else {
        read_file(&path(&key.0, &digest)?, &digest, bytes)?
    };
    let block = Arc::new(serde_json::from_slice::<Vec<Entry>>(&raw).map_err(storage)?);
    READ_BLOCKS.with_borrow_mut(|cache| {
        if let Some(cache) = cache {
            // A request that walks the ledger must not pin every historical block.
            if cache.len() >= 8 {
                cache.clear();
            }
            cache.insert(key, block.clone());
        }
    });
    Ok(block)
}

fn read_file(path: &Path, digest: &str, bytes: usize) -> Result<Vec<u8>> {
    decode(
        BufReader::new(File::open(path).map_err(storage)?),
        digest,
        bytes,
    )
}

fn decode(input: impl std::io::BufRead, digest: &str, bytes: usize) -> Result<Vec<u8>> {
    let mut raw = Vec::with_capacity(bytes);
    GzDecoder::new(input)
        .take((bytes + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(storage)?;
    require(
        raw.len() == bytes && format!("{:x}", Sha256::digest(&raw)) == digest,
        "历史归档摘要不匹配",
    )?;
    Ok(raw)
}

/// Expand each archived block once while constructing the read database.
/// Match the exact reference in the copy so that live rows retain precedence.
pub(super) fn expand_feature_cache(
    cache: &Connection,
    archived: &Connection,
    root: &Path,
    feature: &str,
) -> Result<()> {
    if !archived
        .prepare_cached("SELECT 1 FROM sqlite_schema WHERE type='table' AND name='history_blocks'")
        .map_err(storage)?
        .exists([])
        .map_err(storage)?
    {
        return Ok(());
    }
    let mut blocks = archived
        .prepare("SELECT id,digest,bytes FROM history_blocks ORDER BY id")
        .map_err(storage)?;
    let mut blocks = blocks.query([]).map_err(storage)?;
    let mut pack = feature_pack::archive(root, feature)?;
    while let Some(block) = blocks.next().map_err(storage)? {
        let identity: i64 = block.get(0).map_err(storage)?;
        let digest: String = block.get(1).map_err(storage)?;
        let bytes: usize = block.get(2).map_err(storage)?;
        let file = pack
            .by_name(&format!("history/{digest}.json.gz"))
            .map_err(storage)?;
        let raw = decode(BufReader::new(file), &digest, bytes)?;
        let entries: Vec<Entry> = serde_json::from_slice(&raw).map_err(storage)?;
        for (index, entry) in entries.into_iter().enumerate() {
            let marker = entry_marker(&entry, identity, index);
            let sql = match entry.table.as_str() {
                "conversation_events" => {
                    "UPDATE conversation_events SET content=?1 WHERE id=?2 AND content=?3"
                }
                // The command ledger is still resolved on demand.
                "events" | "operations" => continue,
                "governance_records" => {
                    "UPDATE governance_records SET data=?1 WHERE id=?2 AND type='workflow_output' AND json_extract(data,'$.\"$devdesk_history_v1\"')=?3"
                }
                _ => return Err(err("storage", "工作项缓存中的历史记录类型无效")),
            };
            cache
                .prepare_cached(sql)
                .map_err(storage)?
                .execute(params![entry.body, entry.id, marker])
                .map_err(storage)?;
        }
    }
    Ok(())
}

fn locator(text: &str) -> Option<(i64, usize)> {
    let (_, position) = text.strip_prefix(PREFIX)?.split_once(':')?;
    let (id, index) = position.split_once(':')?;
    Some((id.parse().ok()?, index.parse().ok()?))
}

pub(super) fn block_id(marker: &str) -> Option<i64> {
    locator(marker).map(|(id, _)| id)
}

fn restore(
    conn: &Connection,
    table: &str,
    key: Option<&str>,
    marker: &str,
) -> Result<Option<String>> {
    let Some((id, index)) = locator(marker) else {
        return Ok(None);
    };
    let block = block(conn, id)?;
    let entry = block
        .get(index)
        .filter(|e| e.table == table && key.is_none_or(|key| key == e.id))
        .ok_or_else(|| err("storage", "历史归档索引与记录不一致"))?;
    Ok(Some(entry.body.clone()))
}

pub(super) fn is_archived_text(text: &str) -> bool {
    locator(text).is_some()
}

pub(super) fn verify_migration_history(conn: &Connection) -> Result<()> {
    let _scope = read_scope();
    for id in referenced_blocks(conn)? {
        block(conn, id)?;
    }
    Ok(())
}

fn referenced_blocks(conn: &Connection) -> Result<BTreeSet<i64>> {
    let mut query = conn.prepare(
        "SELECT json_extract(data,'$.\"$devdesk_history_v1\"') FROM governance_records WHERE instr(data,'$devdesk_history_v1')>0
         UNION ALL SELECT json_extract(result,'$.\"$devdesk_history_v1\"') FROM operations WHERE instr(result,'$devdesk_history_v1')>0
         UNION ALL SELECT content FROM conversation_events WHERE substr(content,1,3)=char(29)||'h:'
         UNION ALL SELECT detail FROM events WHERE substr(detail,1,3)=char(29)||'h:'"
    ).map_err(storage)?;
    let mut live = BTreeSet::new();
    for marker in query
        .query_map([], |row| row.get::<_, Option<String>>(0))
        .map_err(storage)?
    {
        if let Some((id, _)) = marker.map_err(storage)?.as_deref().and_then(locator) {
            live.insert(id);
        }
    }
    Ok(live)
}

pub(super) fn copy_feature_blocks(
    project: &Connection,
    feature: &Connection,
    stage: &Path,
) -> Result<Vec<(String, PathBuf)>> {
    let dir = directory(project)?;
    let mut members = BTreeMap::new();
    for id in referenced_blocks(feature)? {
        let (digest, bytes): (String, usize) = project
            .query_row(
                "SELECT digest,bytes FROM history_blocks WHERE id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(storage)?;
        let file = if let Some(compressed) = feature_pack::history(project, id, &digest)? {
            let file = path(stage, &digest)?;
            fs::write(&file, compressed).map_err(storage)?;
            file
        } else {
            path(&dir, &digest)?
        };
        read_file(&file, &digest, bytes)?;
        feature
            .execute(
                "INSERT OR IGNORE INTO history_blocks VALUES(?1,?2,?3)",
                params![id, digest, bytes],
            )
            .map_err(storage)?;
        members.insert(format!("history/{digest}.json.gz"), file);
    }
    Ok(members.into_iter().collect())
}

pub(super) fn preserve_before_feature_removal(conn: &Connection, feature: &str) -> Result<()> {
    let live = referenced_blocks(conn)?;
    let dir = directory(conn)?;
    let mut query = conn.prepare(
        "SELECT h.id,h.digest,h.bytes FROM history_blocks h
         WHERE (EXISTS(SELECT 1 FROM feature_pack_history x WHERE x.block_id=h.id AND x.feature_id=?1)
             OR EXISTS(SELECT 1 FROM feature_pack_members x WHERE x.kind='history' AND x.identity=CAST(h.id AS TEXT) AND x.feature_id=?1))
           AND NOT EXISTS(SELECT 1 FROM feature_pack_history other WHERE other.block_id=h.id AND other.feature_id!=?1)
           AND NOT EXISTS(SELECT 1 FROM feature_pack_members other WHERE other.kind='history' AND other.identity=CAST(h.id AS TEXT) AND other.feature_id!=?1)",
    ).map_err(storage)?;
    for row in query
        .query_map([feature], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, usize>(2)?,
            ))
        })
        .map_err(storage)?
    {
        let (id, digest, size) = row.map_err(storage)?;
        if live.contains(&id) {
            let packed = feature_pack::history(conn, id, &digest)?
                .ok_or_else(|| err("storage", "仍在使用的历史块缺失"))?;
            fs::create_dir_all(&dir).map_err(storage)?;
            let mut pending = tempfile::NamedTempFile::new_in(&dir).map_err(storage)?;
            pending.write_all(&packed).map_err(storage)?;
            pending.as_file().sync_all().map_err(storage)?;
            read_file(pending.path(), &digest, size)?;
            pending.persist(path(&dir, &digest)?).map_err(storage)?;
            File::open(&dir)
                .and_then(|dir| dir.sync_all())
                .map_err(storage)?;
            File::open(dir.parent().unwrap())
                .and_then(|dir| dir.sync_all())
                .map_err(storage)?;
        } else {
            conn.execute("DELETE FROM history_blocks WHERE id=?1", [id])
                .map_err(storage)?;
        }
    }
    Ok(())
}

pub(super) fn text(
    conn: &Connection,
    table: &str,
    key: Option<&str>,
    value: String,
) -> Result<String> {
    Ok(restore(conn, table, key, &value)?.unwrap_or(value))
}

pub(super) fn json_body(
    conn: &Connection,
    table: &str,
    key: Option<&str>,
    value: &mut Value,
) -> Result<()> {
    if let Some(marker) = value.get(KEY).and_then(Value::as_str)
        && let Some(body) = restore(conn, table, key, marker)?
    {
        *value = serde_json::from_str(&body).map_err(storage)?;
    }
    Ok(())
}

fn publish(tx: &Connection, entries: &[Entry]) -> Result<i64> {
    let raw = serde_json::to_vec(entries).map_err(storage)?;
    let digest = format!("{:x}", Sha256::digest(&raw));
    let dir = directory(tx)?;
    fs::create_dir_all(&dir).map_err(storage)?;
    let destination = path(&dir, &digest)?;
    if destination.is_file() {
        read_file(&destination, &digest, raw.len())?;
    } else {
        let pending = tempfile::NamedTempFile::new_in(&dir).map_err(storage)?;
        let mut compressed = GzEncoder::new(pending.as_file(), Compression::fast());
        compressed.write_all(&raw).map_err(storage)?;
        compressed.finish().map_err(storage)?;
        pending.as_file().sync_all().map_err(storage)?;
        pending.persist(&destination).map_err(storage)?;
        File::open(&dir)
            .and_then(|dir| dir.sync_all())
            .map_err(storage)?;
        File::open(dir.parent().unwrap())
            .and_then(|dir| dir.sync_all())
            .map_err(storage)?;
    }
    tx.execute(
        "INSERT INTO history_blocks(digest,bytes) VALUES(?1,?2)",
        params![digest, raw.len()],
    )
    .map_err(storage)?;
    Ok(tx.last_insert_rowid())
}

fn rows(conn: &Connection, sql: &str, key: &str) -> Result<Vec<(String, String)>> {
    conn.prepare(sql)
        .map_err(storage)?
        .query_map([key], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

// A failed root can still have a live recovery controller. Defer the
// write transaction's expensive work until that controller has finished.
fn roots(conn: &Connection) -> Result<Vec<String>> {
    let mut q = conn.prepare(
        "SELECT root.id FROM governance_records root
         WHERE root.type='workflow_instance' AND root.id=json_extract(root.data,'$.root_instance_id')
           AND json_extract(root.data,'$.status') IN ('completed','failed','cancelled')
           AND (json_extract(root.data,'$.status')!='failed' OR NOT EXISTS (
                SELECT 1 FROM governance_records controller
                WHERE controller.type='workflow_controller'
                  AND json_extract(controller.data,'$.root_instance_id')=root.id
                  AND coalesce(json_extract(controller.data,'$.status'),'')!='closed'))
           AND NOT EXISTS (SELECT 1 FROM governance_records child
             WHERE child.type='workflow_instance' AND json_extract(child.data,'$.root_instance_id')=root.id
               AND coalesce(json_extract(child.data,'$.status'),'') NOT IN ('completed','failed','cancelled'))
         ORDER BY root.id"
    ).map_err(storage)?;
    q.query_map([], |r| r.get(0))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

const TURNS: &str = "
    WITH scoped_sessions AS (
        SELECT origin.definition_id AS session_id FROM governance_records parent
        JOIN governance_records origin ON origin.type='configured_session'
           AND json_extract(origin.data,'$.instance_id')=parent.id
        WHERE parent.type='workflow_instance' AND json_extract(parent.data,'$.root_instance_id')=?1
        UNION
        SELECT origin.definition_id FROM governance_records parent
        JOIN governance_records origin ON origin.type='controller_session'
           AND json_extract(origin.data,'$.controller_id')=parent.id
        WHERE parent.type='workflow_controller' AND json_extract(parent.data,'$.root_instance_id')=?1
          AND json_extract(parent.data,'$.status')='closed'
    )
    SELECT t.id,'' FROM scoped_sessions scope
    JOIN turns t ON t.session_id=scope.session_id
    WHERE t.status IN ('completed','failed','cancelled')
      AND NOT EXISTS (SELECT 1 FROM executions e WHERE e.session_id=t.session_id AND NOT e.writer_revoked)
    ORDER BY t.rowid";

// Keep each lookup scoped to this turn. A status-first index on pending
// polls would visit every completed poll in the project for each observation.
// Preserve the driving side with CROSS JOIN, including for ordered results.
fn turn_entries(conn: &Connection, turn: &str) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for (table, sql) in [
        ("governance_records",
         "WITH settled AS MATERIALIZED (
              SELECT o.id AS poll_id,p.id AS pending_id FROM governance_records o
              CROSS JOIN governance_records p INDEXED BY idx_governance_type ON p.type='provider_poll_pending' AND p.definition_id=o.id
              WHERE o.type='provider_poll_observation' AND o.definition_id=?1
                AND json_extract(p.data,'$.status') IN ('completed','rejected')
          ), eligible AS (
              SELECT poll_id AS id FROM settled UNION ALL SELECT pending_id FROM settled
              UNION ALL SELECT b.id FROM governance_records b JOIN settled s ON s.poll_id=json_extract(b.data,'$.poll_id')
              WHERE b.type='provider_observation_batch' AND b.definition_id=?1
          )
          SELECT g.id,g.data FROM eligible CROSS JOIN governance_records g ON g.id=eligible.id
          WHERE json_type(g.data,'$.\"$devdesk_history_v1\"') IS NULL ORDER BY g.rowid"),
        ("conversation_events",
         "SELECT id,content FROM conversation_events WHERE turn_id=?1 AND kind IN ('assistant','user','tool')
          AND trim(content)<>'' AND substr(content,1,3)<>char(29)||'h:' ORDER BY sequence"),
        ("operations",
         "SELECT op.id,op.result FROM governance_records poll
          JOIN operations op ON op.id='provider-poll-observe:'||substr(poll.id,15)
            OR op.id='provider-poll-settle:'||poll.id||':completed'
            OR op.id='provider-poll-settle:'||poll.id||':rejected'
            OR (op.id >= 'provider-observe-batch:'||poll.id||':'
                AND op.id < 'provider-observe-batch:'||poll.id||';')
          WHERE poll.type='provider_poll_observation' AND poll.definition_id=?1
            AND json_type(op.result,'$.\"$devdesk_history_v1\"') IS NULL
            AND EXISTS (SELECT 1 FROM governance_records p INDEXED BY idx_governance_type WHERE p.type='provider_poll_pending'
              AND p.definition_id=poll.id AND json_extract(p.data,'$.status') IN ('completed','rejected'))
          ORDER BY op.id"),
    ] {
        entries.extend(rows(conn, sql, turn)?.into_iter().map(|(id,body)| Entry { table: table.into(), id, body }));
    }
    let mut events = BTreeSet::new();
    for entry in entries.iter().filter(|entry| entry.table == "operations") {
        if let Some((id, detail)) = conn.query_row(
            "SELECT CAST(e.id AS TEXT),e.detail FROM operations op JOIN events e ON e.id=op.cursor
             WHERE op.id=?1 AND e.kind='resource.changed' AND substr(e.detail,1,3)<>char(29)||'h:'",
            [&entry.id], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?)),
        ).optional().map_err(storage)? {
            events.insert((id, detail));
        }
    }
    entries.extend(events.into_iter().map(|(id, body)| Entry {
        table: "events".into(),
        id,
        body,
    }));
    Ok(entries)
}

fn output_entries(conn: &Connection, root: &str) -> Result<Vec<Entry>> {
    Ok(rows(conn,
        "WITH steps AS (
            SELECT step.instance_id,step.data FROM workflow_display_steps step
            JOIN workflow_display_headers header ON header.instance_id=step.instance_id
            WHERE json_extract(header.record,'$.data.root_instance_id')=?1
            UNION ALL
            SELECT json_extract(older.data,'$.workflow_instance_id'),older.data FROM governance_records older
            JOIN workflow_display_headers header ON header.instance_id=json_extract(older.data,'$.workflow_instance_id')
            WHERE older.type='workflow_execution_history'
              AND json_extract(header.record,'$.data.root_instance_id')=?1
         )
         SELECT o.id,o.data FROM steps step JOIN json_each(step.data,'$.outputs') port
         JOIN governance_records o ON o.id=port.value AND o.type='workflow_output' AND o.immutable=1
         WHERE json_type(o.data,'$.\"$devdesk_history_v1\"') IS NULL
         GROUP BY o.id ORDER BY step.instance_id,o.id", root)?
         .into_iter().map(|(id,body)| Entry { table: "governance_records".into(), id, body }).collect())
}

fn entry_marker(entry: &Entry, block: i64, index: usize) -> String {
    let bytes = if entry.table == "conversation_events" {
        entry
            .body
            .strip_prefix("\u{1d}devdesk-payload/v1:")
            .and_then(|reference| reference.split_once(':'))
            .map_or(entry.body.len(), |(bytes, _)| bytes.parse().unwrap_or(0))
    } else {
        0
    };
    format!("{PREFIX}{bytes}:{block}:{index}")
}

fn write_entries(conn: &Connection, entries: &[Entry]) -> Result<usize> {
    let block = publish(conn, entries)?;
    for (index, entry) in entries.iter().enumerate() {
        let marker = entry_marker(entry, block, index);
        match entry.table.as_str() {
            "conversation_events" => conn.execute(
                "UPDATE conversation_events SET content=?1 WHERE id=?2",
                params![marker, entry.id],
            ),
            "operations" => conn.execute(
                "UPDATE operations SET result=?1 WHERE id=?2",
                params![json!({KEY:marker}).to_string(), entry.id],
            ),
            "events" => conn.execute(
                "UPDATE events SET detail=?1 WHERE id=?2",
                params![marker, entry.id],
            ),
            "governance_records" => {
                let mut data: Value = serde_json::from_str(&entry.body).map_err(storage)?;
                let mut projection = if entry.id.starts_with("provider-poll-pending:") {
                    json!({"status":data["status"]})
                } else if entry.id.starts_with("provider-poll:") {
                    json!({"basis":{"session_id":data["basis"]["session_id"]}})
                } else if entry.id.starts_with("provider-batch:") {
                    json!({})
                } else {
                    // Delivery identities, provenance and bounded summary values are SQL selectors.
                    // Only the remainder of the exact output is loaded for the body view.
                    let mut projection = data.clone();
                    projection
                        .as_object_mut()
                        .ok_or_else(|| err("storage", "无效交付正文"))?
                        .remove("spec_validation");
                    if let Some(value) = data.get("value").and_then(Value::as_object) {
                        let mut summary = serde_json::Map::new();
                        for key in [
                            "owner_id",
                            "workspace_id",
                            "status",
                            "skipped",
                            "expected_failure",
                            "reason",
                            "counts",
                            "revision",
                            "approve",
                        ] {
                            if let Some(content) = value.get(key) {
                                summary.insert(key.into(), content.clone());
                            }
                        }
                        if let Some(pointer) = value.get("$devdesk_project_payload_v1") {
                            summary.insert(
                                "$devdesk_project_payload_v1".into(),
                                json!({"bytes":pointer["bytes"]}),
                            );
                        } else {
                            projection["history_value_bytes"] =
                                json!(serde_json::to_vec(&data["value"]).map_err(storage)?.len());
                        }
                        projection["value"] = Value::Object(summary);
                    } else if let Some(value) = data.get_mut("value") {
                        let bytes = value
                            .as_str()
                            .map(str::len)
                            .unwrap_or_else(|| value.to_string().len());
                        projection["history_value_bytes"] = json!(bytes);
                        projection["value"] = Value::Null;
                    }
                    projection
                };
                projection[KEY] = json!(marker);
                conn.execute(
                    "UPDATE governance_records SET data=?1 WHERE id=?2",
                    params![projection.to_string(), entry.id],
                )
            }
            _ => unreachable!("history table was selected internally"),
        }
        .map_err(storage)?;
    }
    Ok(entries.len())
}

fn write_group(conn: &Connection, entries: &[Entry]) -> Result<usize> {
    let mut start = 0;
    let mut bytes = 2;
    let mut count = 0;
    // Bound range reads by serialized size and preserve independent blocks per turn.
    for (end, entry) in entries.iter().enumerate() {
        let size = serde_json::to_vec(entry).map_err(storage)?.len() + 1;
        if end > start && (end - start >= 128 || bytes + size > MAX_BLOCK_BYTES) {
            count += write_entries(conn, &entries[start..end])?;
            start = end;
            bytes = 2;
        }
        bytes += size;
    }
    if start < entries.len() {
        count += write_entries(conn, &entries[start..])?;
    }
    Ok(count)
}

pub(super) fn archive(conn: &mut Connection) -> Result<usize> {
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(resource_commits::sqlite_error)?;
    let mut count = 0;
    let mut triggers = Vec::new();
    for root in roots(&tx)? {
        let mut groups = Vec::new();
        for (turn, _) in rows(&tx, TURNS, &root)? {
            let entries = turn_entries(&tx, &turn)?;
            if !entries.is_empty() {
                groups.push(entries);
            }
        }
        let outputs = output_entries(&tx, &root)?;
        if !outputs.is_empty() {
            groups.push(outputs);
        }
        if groups.is_empty() {
            continue;
        }
        if triggers.is_empty() {
            for name in [
                "governance_immutable_update",
                "conversation_event_immutable",
                "summary_governance_records_update",
                "summary_conversation_events_update",
                "summary_events_update",
            ] {
                triggers.push(
                    tx.query_row("SELECT sql FROM sqlite_schema WHERE name=?1", [name], |r| {
                        r.get::<_, String>(0)
                    })
                    .map_err(storage)?,
                );
                tx.execute_batch(&format!("DROP TRIGGER {name}"))
                    .map_err(storage)?;
            }
        }
        for entries in groups {
            count += write_group(&tx, &entries)?;
        }
    }
    for sql in triggers {
        tx.execute_batch(&sql).map_err(storage)?;
    }
    if count > 0 {
        // Older hosts must reject the project before they can expose a projected body.
        tx.execute(
            "UPDATE dataset_layout SET contract=?1 WHERE id=1 AND contract!=?2",
            [LAYOUT, feature_pack::LAYOUT],
        )
        .map_err(storage)?;
    }
    tx.commit().map_err(resource_commits::sqlite_error)?;
    Ok(count)
}

pub(super) fn assistant(conn: &Connection, turn: &str) -> Result<String> {
    let _history = read_scope();
    let mut statement = conn
        .prepare_cached(
            "SELECT content FROM conversation_events WHERE turn_id=?1 AND kind='assistant'
           AND sequence>=(SELECT coalesce(max(sequence),0) FROM conversation_events
                           WHERE turn_id=?1 AND kind='assistant' AND mode='full')
         ORDER BY sequence",
        )
        .map_err(storage)?;
    let mut answer = String::new();
    for part in statement
        .query_map(params![turn], |r| r.get::<_, String>(0))
        .map_err(storage)?
    {
        let part = payload_store::unpack_text(conn, part.map_err(storage)?)?;
        answer.push_str(&part);
    }
    Ok(answer)
}

pub(super) fn reclaim_pages(conn: &Connection, offline: bool) -> Result<()> {
    let mode: u32 = conn
        .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
        .map_err(storage)?;
    if mode == 0 {
        // A format conversion is appropriate offline or when this project's
        // workflows are all idle. During an active run, pages remain reusable.
        if offline || project_storage_idle(conn)? {
            conn.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; VACUUM;")
                .map_err(resource_commits::sqlite_error)?;
        }
    } else if offline {
        conn.execute_batch("VACUUM")
            .map_err(resource_commits::sqlite_error)?;
    } else if project_storage_idle(conn)? {
        let mut vacuum = conn
            .prepare("PRAGMA incremental_vacuum")
            .map_err(resource_commits::sqlite_error)?;
        let mut pages = vacuum.query([]).map_err(resource_commits::sqlite_error)?;
        while pages
            .next()
            .map_err(resource_commits::sqlite_error)?
            .is_some()
        {}
    }
    storage_maintenance::checkpoint(conn)
}

/// Called with an exclusive SQLite writer after a work purge committed, or
/// with the project offline. A whole block may be retired only after its last
/// index entry disappears.
pub(super) fn prune(conn: &Connection) -> Result<usize> {
    let dir = directory(conn)?;
    if !dir.is_dir() {
        return Ok(0);
    }
    let live = referenced_blocks(conn)?;
    let mut index = conn
        .prepare("SELECT id,digest FROM history_blocks")
        .map_err(storage)?;
    let entries = index
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    let kept: BTreeSet<_> = entries
        .iter()
        .filter(|(id, _)| live.contains(id))
        .map(|(_, digest)| digest.as_str())
        .collect();
    for (id, _) in entries.iter().filter(|(id, _)| !live.contains(id)) {
        if feature_pack::history_owner(conn, *id)?.is_none() {
            conn.execute("DELETE FROM history_blocks WHERE id=?1", [id])
                .map_err(storage)?;
        }
    }
    let mut removed = 0;
    for entry in fs::read_dir(&dir).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        if let Some(digest) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.strip_suffix(".json.gz"))
            && !kept.contains(digest)
        {
            fs::remove_file(path(&dir, digest)?).map_err(storage)?;
            removed += 1;
        }
    }
    if removed > 0 {
        File::open(&dir)
            .and_then(|dir| dir.sync_all())
            .map_err(storage)?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_waits_for_terminal_authority_and_restores_exact_bodies_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("project.sqlite3");
        let mut conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE dataset_layout(id INTEGER PRIMARY KEY, contract TEXT);
            INSERT INTO dataset_layout VALUES (1,'single-host-resource-v2');
            CREATE TABLE governance_records(id TEXT PRIMARY KEY,type TEXT,definition_id TEXT,data JSON,immutable INTEGER);
            CREATE INDEX idx_governance_type ON governance_records(type,definition_id);
            CREATE TABLE turns(id TEXT,session_id TEXT,status TEXT);
            CREATE TABLE executions(session_id TEXT,writer_revoked INTEGER);
            CREATE TABLE conversation_events(id TEXT PRIMARY KEY,turn_id TEXT,kind TEXT,content TEXT,sequence INTEGER,mode TEXT);
            CREATE TABLE events(id INTEGER PRIMARY KEY,kind TEXT,detail TEXT);
            CREATE TABLE operations(id TEXT PRIMARY KEY,result JSON,cursor INTEGER);
            CREATE TABLE workflow_display_headers(instance_id TEXT,record JSON);
            CREATE TABLE workflow_display_steps(instance_id TEXT,data JSON);
            CREATE TRIGGER governance_immutable_update BEFORE UPDATE ON governance_records
                WHEN OLD.immutable=1 BEGIN SELECT RAISE(ABORT,'immutable'); END;
            CREATE TRIGGER conversation_event_immutable BEFORE UPDATE ON conversation_events
                BEGIN SELECT RAISE(ABORT,'immutable'); END;
            CREATE TRIGGER summary_governance_records_update AFTER UPDATE ON governance_records BEGIN SELECT 1; END;
            CREATE TRIGGER summary_conversation_events_update AFTER UPDATE ON conversation_events BEGIN SELECT 1; END;
            CREATE TRIGGER summary_events_update AFTER UPDATE ON events BEGIN SELECT 1; END;
            INSERT INTO governance_records VALUES
                ('root','workflow_instance','feature','{"root_instance_id":"root","status":"running"}',0),
                ('other','workflow_instance','feature','{"root_instance_id":"other","status":"running"}',0),
                ('session-source','configured_session','session','{"instance_id":"root"}',1),
                ('other-source','configured_session','other-session','{"instance_id":"other"}',1),
                ('controller','workflow_controller','feature','{"root_instance_id":"root","status":"running"}',0),
                ('controller-source','controller_session','manager','{"controller_id":"controller"}',1),
                ('provider-poll:key','provider_poll_observation','turn',
                   '{"basis":{"session_id":"session","external_turn":"a"},"value":{"raw":[1,2,3]}}',1),
                ('provider-poll-pending:key','provider_poll_pending','provider-poll:key',
                   '{"status":"completed","observation_id":"provider-poll:key"}',0),
                ('provider-batch:key','provider_observation_batch','turn',
                   '{"poll_id":"provider-poll:key","checkpoint":{"revision":7}}',1),
                ('material','workflow_output','step',
                   '{"delivery_ref":"prd:1","artifact_id":"a","execution_id":"step","value":{"body":"original PRD","status":"completed"}}',1);
            INSERT INTO turns VALUES ('turn','session','completed'),('other-turn','other-session','running'),
                ('manager-turn','manager','completed');
            INSERT INTO executions VALUES ('session',0),('other-session',0);
            INSERT INTO workflow_display_headers VALUES ('root','{"data":{"root_instance_id":"root"}}');
            INSERT INTO workflow_display_steps VALUES ('root','{"outputs":{"prd":"material"}}');
            INSERT INTO conversation_events VALUES
                ('chat','turn','assistant','original chat',1,'full'),
                ('active-chat','other-turn','assistant','live chat',1,'full'),
                ('manager-chat','manager-turn','assistant','manager chat',1,'full');
            INSERT INTO events VALUES (4,'resource.changed','[["governance","provider-poll:key",1]]');
            INSERT INTO operations VALUES ('provider-poll-observe:key','{"consumed":true}',4);
            "#,
        )
        .unwrap();
        initialize(&conn).unwrap();
        assert_eq!(archive(&mut conn).unwrap(), 0);
        conn.execute(
            "UPDATE governance_records SET data=json_set(data,'$.status','completed') WHERE id='root'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE executions SET writer_revoked=1 WHERE session_id='session'",
            [],
        )
        .unwrap();
        for status in ["active", "paused", "closed"] {
            conn.execute("UPDATE governance_records SET data=json_set(data,'$.status','failed') WHERE id='root'", []).unwrap();
            conn.execute("UPDATE governance_records SET data=json_set(data,'$.status',?1) WHERE id='controller'", [status]).unwrap();
            assert_eq!(
                roots(&conn).unwrap().contains(&"root".to_owned()),
                status == "closed"
            );
            if status != "closed" {
                assert_eq!(archive(&mut conn).unwrap(), 0);
            }
        }
        conn.execute("UPDATE governance_records SET data=json_set(data,'$.status','running') WHERE id='controller'", []).unwrap();
        conn.execute("UPDATE governance_records SET data=json_set(data,'$.status','completed') WHERE id='root'", []).unwrap();
        assert_eq!(archive(&mut conn).unwrap(), 7);
        assert_eq!(archive(&mut conn).unwrap(), 0);
        let chat: String = conn
            .query_row(
                "SELECT content FROM conversation_events WHERE id='manager-chat'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(chat, "manager chat");
        conn.execute(
            "UPDATE governance_records SET data=json_set(data,'$.status','closed') WHERE id='controller'",
            [],
        ).unwrap();
        assert_eq!(archive(&mut conn).unwrap(), 1);
        drop(conn);

        let conn = Connection::open(&db).unwrap();
        check_dataset_layout(&conn).unwrap();
        let datum = |id: &str| -> Value {
            conn.query_row(
                "SELECT data FROM governance_records WHERE id=?1",
                [id],
                |r| r.get::<_, String>(0),
            )
            .map(|raw| serde_json::from_str(&raw).unwrap())
            .unwrap()
        };
        let mut material = datum("material");
        assert!(material["value"]["body"].is_null());
        assert_eq!(material["artifact_id"], "a");
        json_body(&conn, "governance_records", Some("material"), &mut material).unwrap();
        assert_eq!(material["value"]["body"], "original PRD");
        let mut poll = datum("provider-poll:key");
        assert_eq!(poll["basis"]["session_id"], "session");
        assert!(poll["value"].is_null());
        json_body(
            &conn,
            "governance_records",
            Some("provider-poll:key"),
            &mut poll,
        )
        .unwrap();
        assert_eq!(poll["value"], json!({"raw":[1,2,3]}));
        assert_eq!(assistant(&conn, "turn").unwrap(), "original chat");
        assert_eq!(assistant(&conn, "other-turn").unwrap(), "live chat");
        let saved: String = conn
            .query_row("SELECT result FROM operations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            payload_store::decode_result(&conn, &saved).unwrap(),
            json!({"consumed":true})
        );
        let saved: String = conn
            .query_row("SELECT detail FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            text(&conn, "events", Some("4"), saved).unwrap(),
            r#"[["governance","provider-poll:key",1]]"#
        );
        assert!(
            conn.execute(
                "UPDATE conversation_events SET content='replacement' WHERE id='chat'",
                []
            )
            .is_err()
        );
    }
}
