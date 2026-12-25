//! Read side of personal lessons: indexed lookup by subject plus aggregation of the immutable
//! use/outcome facts. Ranking itself is the pure `devdesk_domain::rank_lessons`.
use super::*;
use devdesk_core::lesson_records::{LESSON, LESSON_OUTCOME, LESSON_USE, decode_lesson};
use devdesk_domain::{
    AgentLesson, LessonEvidence, LessonQuery, LessonRef, LessonStats, LessonStatus, LessonUse,
    rank_lessons,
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

pub(super) fn list(reader: &Reader, project: &str) -> Result<Vec<(AgentLesson, LessonStats)>> {
    let conn = open(reader, project)?;
    load_table_filtered_params::<Value>(
        &conn,
        "governance_records",
        "id IN (SELECT id FROM governance_records WHERE type=?1 ORDER BY created_at DESC,id)",
        &[&LESSON],
    )?
    .into_iter()
    .map(|row| {
        let lesson = decode_lesson(project, &ConfigurationRecord::from_storage(row)?)?;
        let counted = stats(&conn, &lesson.lesson_id)?;
        Ok((lesson, counted))
    })
    .collect()
}

/// Oldest first: judging a use takes it off this list.
pub(super) fn open_uses(reader: &Reader, project: &str) -> Result<Vec<LessonUse>> {
    let conn = open(reader, project)?;
    let mut query = conn
        .prepare_cached(
            "SELECT u.data FROM governance_records u WHERE u.type=?1
             AND json_extract(u.data,'$.step_execution_id') IS NOT NULL
             AND NOT EXISTS (SELECT 1 FROM governance_records o WHERE o.type=?2
               AND o.definition_id=u.definition_id)
             ORDER BY u.created_at,u.id",
        )
        .map_err(storage)?;
    query
        .query_map(rusqlite::params![LESSON_USE, LESSON_OUTCOME], |r| {
            r.get::<_, String>(0)
        })
        .map_err(storage)?
        .map(|row| serde_json::from_str(&row.map_err(storage)?).map_err(storage))
        .collect()
}

pub(super) fn sources(
    reader: &Reader,
    project: &str,
    work: &str,
) -> Result<Vec<devdesk_core::ports::ExperienceSource>> {
    let conn = open(reader, project)?;
    let mut query = conn
        .prepare_cached(
            "SELECT json_extract(data,'$.agent_revision_id'),json_extract(data,'$.agent_instance_id'),
              json_extract(data,'$.snapshot_id'),json_extract(data,'$.session_id'),
              json_extract(data,'$.step_execution_id')
             FROM governance_records WHERE type='experience'
             AND (json_extract(data,'$.step_execution_id')=?1 OR json_extract(data,'$.session_id')=?1)
             ORDER BY rowid DESC",
        )
        .map_err(storage)?;
    query
        .query_map([work], |r| {
            Ok(devdesk_core::ports::ExperienceSource {
                agent_revision_id: r.get(0)?,
                agent_instance_id: r.get(1)?,
                evidence: LessonEvidence {
                    snapshot_id: r.get(2)?,
                    session_id: r.get(3)?,
                    turn_id: None,
                    step_execution_id: r.get(4)?,
                },
            })
        })
        .map_err(storage)?
        .map(|row| row.map_err(storage))
        .collect()
}
