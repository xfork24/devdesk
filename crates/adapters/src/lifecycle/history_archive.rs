//! Cold-history block archiving is disabled; all records stay directly in
//! SQLite while preserving lightweight read/checkpoint hooks.
use super::*;
use rusqlite::params;

pub(super) const LAYOUT: &str = "single-host-resource-v2-cold-history";
pub(super) const KEY: &str = "$devdesk_history_v1";

pub(super) struct Scope;

pub(super) fn read_scope() -> Scope {
    Scope
}

pub(super) fn initialize(_conn: &Connection) -> Result<()> {
    Ok(())
}

pub(super) fn expand_feature_cache(
    _conn: &Connection,
    _archive: &Connection,
    _root: &Path,
    _feature: &str,
) -> Result<()> {
    Ok(())
}

pub(super) fn block_id(_marker: &str) -> Option<i64> {
    None
}

pub(super) fn is_archived_text(_text: &str) -> bool {
    false
}

pub(super) fn text(
    _conn: &Connection,
    _table: &str,
    _id: Option<&str>,
    raw: String,
) -> Result<String> {
    Ok(raw)
}

pub(super) fn json_body(
    _conn: &Connection,
    _table: &str,
    _id: Option<&str>,
    _value: &mut Value,
) -> Result<()> {
    Ok(())
}

pub(super) fn archive(_conn: &mut Connection) -> Result<usize> {
    Ok(0)
}

pub(super) fn assistant(
    conn: &Connection,
    turn: &str,
    max_count: usize,
    max_bytes: usize,
    error: &str,
) -> Result<String> {
    let mut statement = conn
        .prepare_cached(
            "SELECT content FROM conversation_events WHERE turn_id=?1 AND kind='assistant'
           AND sequence>=(SELECT coalesce(max(sequence),0) FROM conversation_events
                           WHERE turn_id=?1 AND kind='assistant' AND mode='full')
         ORDER BY sequence LIMIT ?2",
        )
        .map_err(storage)?;
    let mut answer = String::new();
    for (index, part) in statement
        .query_map(params![turn, max_count + 1], |r| r.get::<_, String>(0))
        .map_err(storage)?
        .enumerate()
    {
        require(index < max_count, error)?;
        let part = payload_store::unpack_text(conn, part.map_err(storage)?)?;
        require(answer.len() + part.len() <= max_bytes, error)?;
        answer.push_str(&part);
    }
    Ok(answer)
}

pub(super) fn reclaim_pages(conn: &Connection, _offline: bool) -> Result<()> {
    storage_maintenance::checkpoint(conn)
}

pub(super) fn prune(_conn: &Connection) -> Result<usize> {
    Ok(0)
}
