//! Read side of personal lessons: indexed lookup by subject plus aggregation of the immutable
//! use/outcome facts. Ranking itself is the pure `devdesk_domain::rank_lessons`.
use super::*;
use devdesk_core::lesson_records::{LESSON, LESSON_OUTCOME, LESSON_USE, decode_lesson};
use devdesk_domain::{
    AgentLesson, LessonQuery, LessonRef, LessonStats, LessonStatus, rank_lessons,
};

fn open(reader: &Reader, project: &str) -> Result<connection_pool::ManagedConnection> {
    let path = SqliteStore::project_path(&reader.root, project)?;
    connection_pool::ManagedConnection::read_only(&path.join("project.sqlite3"))
}

pub(super) fn stats(conn: &rusqlite::Connection, lesson_id: &str) -> Result<LessonStats> {
    let used: u64 = conn
        .query_row(
            "SELECT count(*) FROM governance_records
             WHERE type=?1 AND json_extract(data,'$.lesson_id')=?2",
            rusqlite::params![LESSON_USE, lesson_id],
            |r| r.get(0),
        )
        .map_err(storage)?;
    let mut counted = LessonStats {
        used,
        ..LessonStats::default()
    };
    let mut query = conn
        .prepare(
            "SELECT json_extract(data,'$.verdict'), count(*) FROM governance_records
             WHERE type=?1 AND json_extract(data,'$.lesson_id')=?2 GROUP BY 1",
        )
        .map_err(storage)?;
    let rows = query
        .query_map(rusqlite::params![LESSON_OUTCOME, lesson_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?))
        })
        .map_err(storage)?;
    for row in rows {
        let (verdict, count) = row.map_err(storage)?;
        match verdict.as_str() {
            "helpful" => counted.helpful = count,
            "harmful" => counted.harmful = count,
            _ => {}
        }
    }
    Ok(counted)
}

fn lessons_of(
    conn: &rusqlite::Connection,
    project: &str,
    subject: &str,
    status: Option<&str>,
) -> Result<Vec<AgentLesson>> {
    let rows = load_table_filtered_params::<Value>(
        conn,
        "governance_records",
        "id IN (SELECT id FROM governance_records WHERE type=?1
         AND json_extract(data,'$.subject')=?2
         AND (?3 IS NULL OR json_extract(data,'$.status')=?3)
         ORDER BY created_at DESC,id LIMIT 256)",
        &[&LESSON, &subject, &status],
    )?;
    rows.into_iter()
        .map(|row| decode_lesson(project, &ConfigurationRecord::from_storage(row)?))
        .collect()
}

pub(super) fn rank(
    reader: &Reader,
    project: &str,
    subject: &str,
    query: &LessonQuery,
) -> Result<Vec<LessonRef>> {
    let conn = open(reader, project)?;
    let candidates = lessons_of(&conn, project, subject, Some("active"))?
        .into_iter()
        .map(|lesson| {
            let counted = stats(&conn, &lesson.lesson_id)?;
            Ok((lesson, counted))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(rank_lessons(&candidates, query))
}

pub(super) fn stats_for(reader: &Reader, project: &str, lesson_id: &str) -> Result<LessonStats> {
    let conn = open(reader, project)?;
    stats(&conn, lesson_id)
}

pub(super) fn is_active(reader: &Reader, project: &str, lesson_id: &str) -> Result<bool> {
    let conn = open(reader, project)?;
    let rows = load_table_filtered_params::<Value>(
        &conn,
        "governance_records",
        "type=?1 AND id=?2",
        &[&LESSON, &format!("{LESSON}:{lesson_id}")],
    )?;
    let Some(row) = rows.into_iter().next() else {
        return Ok(false);
    };
    Ok(
        decode_lesson(project, &ConfigurationRecord::from_storage(row)?)?.status
            == LessonStatus::Active,
    )
}
