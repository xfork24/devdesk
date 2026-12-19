//! Authoritative records for personal lessons. A lesson is one revisioned governance record;
//! its uses and outcomes are immutable facts keyed by the dispatch, so hot lessons never
//! cause revision conflicts. Retrieval and aggregation read these rows (see the adapters'
//! experience reader); nothing here ranks.
use crate::{
    concurrency::*,
    governance::{record, update_record},
    platform_facts::{one, restored},
    workflow_resources::version,
    *,
};
use devdesk_domain::{AgentLesson, LessonOutcome, LessonStatus, LessonUse};

pub const LESSON: &str = "agent_lesson";
pub const LESSON_USE: &str = "lesson_use";
pub const LESSON_OUTCOME: &str = "lesson_outcome";

pub fn lesson_key(lesson_id: &str) -> String {
    format!("{LESSON}:{lesson_id}")
}
pub fn use_key(use_id: &str) -> String {
    format!("{LESSON_USE}:{use_id}")
}
pub fn outcome_key(use_id: &str) -> String {
    format!("{LESSON_OUTCOME}:{use_id}")
}

fn row(
    project: &str,
    kind: &str,
    id: &str,
    key: String,
    data: Value,
    immutable: bool,
) -> ConfigurationRecord {
    let mut row = record(
        kind,
        id.to_owned(),
        Scope::project(project),
        "Agent lesson".into(),
        1,
        None,
        data,
        immutable,
    );
    row.id = key;
    row
}

fn change(row: ConfigurationRecord) -> ResourceChange {
    ResourceChange {
        resource: ResourceKey::new("governance", &row.id),
        value: row.to_storage(),
    }
}

/// A brand-new lesson record (revision 1).
pub fn new_lesson_change(project: &str, lesson: &AgentLesson) -> Result<ResourceChange> {
    lesson.validate()?;
    Ok(change(row(
        project,
        LESSON,
        &lesson.lesson_id,
        lesson_key(&lesson.lesson_id),
        json!(lesson),
        false,
    )))
}

/// The immutable fact that a lesson was offered to a dispatch. Writing it twice with the
/// same use id is a replay, not a second use.
pub fn use_change(project: &str, fact: &LessonUse) -> ResourceChange {
    change(row(
        project,
        LESSON_USE,
        &fact.use_id,
        use_key(&fact.use_id),
        json!(fact),
        true,
    ))
}

pub fn outcome_change(project: &str, fact: &LessonOutcome) -> ResourceChange {
    change(row(
        project,
        LESSON_OUTCOME,
        &fact.use_id,
        outcome_key(&fact.use_id),
        json!(fact),
        true,
    ))
}

/// Decode a lesson row after checking that it really is this project's lesson.
pub fn decode_lesson(project: &str, row: &ConfigurationRecord) -> Result<AgentLesson> {
    require(
        row.r#type == LESSON
            && row.scope == Scope::project(project)
            && row.content_hash == content_digest(&row.refs, &row.data),
        "lesson 记录无效",
    )?;
    let lesson: AgentLesson = row.decode()?;
    require(
        lesson.project_id == project && row.id == lesson_key(&lesson.lesson_id),
        "lesson 记录与项目或标识不符",
    )?;
    Ok(lesson)
}

impl Engine {
    /// Read one lesson with its resource snapshot (for read sets), if it exists.
    pub fn read_lesson(
        &self,
        project: &str,
        lesson_id: &str,
    ) -> Result<Option<(AgentLesson, ResourceSnapshot)>> {
        let snapshot = one(self.store.as_ref(), "governance", &lesson_key(lesson_id))?;
        if snapshot.value.is_none() {
            return Ok(None);
        }
        let lesson = decode_lesson(project, &restored(self, &snapshot)?)?;
        Ok(Some((lesson, snapshot)))
    }

    /// Add a lesson, or revise one (status change, supersession, promotion). A revision keeps
    /// identity and evidence; only the mutable fields may change.
    pub fn write_lesson(
        &self,
        project: &str,
        command_id: &str,
        next: &AgentLesson,
    ) -> Result<Value> {
        next.validate()?;
        let fingerprint = configuration_hash(&("lesson/v1", project, next));
        if let Some(replayed) = self.store.replay_commit(command_id, &fingerprint)? {
            return Ok(replayed.result);
        }
        let key = lesson_key(&next.lesson_id);
        let selected = one(self.store.as_ref(), "governance", &key)?;
        let (change, revision) = match selected.value {
            None => (new_lesson_change(project, next)?, 1),
            Some(_) => {
                let mut stored = restored(self, &selected)?;
                let current = decode_lesson(project, &stored)?;
                require(
                    current.subject == next.subject
                        && current.role_ref == next.role_ref
                        && current.created_at == next.created_at
                        && current.evidence == next.evidence
                        && current.status != LessonStatus::Retired
                        && current.status != LessonStatus::Superseded,
                    "lesson 的身份与证据不可修改，已退役或被取代的 lesson 不可再改",
                )?;
                update_record(&mut stored, json!(next));
                require(stored.revision > selected.revision, "lesson 没有变化")?;
                let revision = stored.revision;
                (self::change(stored), revision)
            }
        };
        let result = json!({"lesson_id":next.lesson_id,"status":next.status,"revision":revision});
        Ok(self
            .store
            .commit_changes(&PreparedChangeSet {
                command_id: command_id.to_owned(),
                fingerprint,
                read_set: ReadSet::new(vec![version(&selected)])?,
                changes: vec![change],
                result,
                time: now() as i64,
            })?
            .result)
    }

    /// Record how one use turned out. At most one outcome exists per use; a repeat with the same
    /// verdict replays, a different one is rejected. Returns whether this call wrote it.
    pub fn record_lesson_outcome(&self, project: &str, outcome: &LessonOutcome) -> Result<bool> {
        let used = one(self.store.as_ref(), "governance", &use_key(&outcome.use_id))?;
        let fact = restored(self, &used)?;
        require(
            fact.r#type == LESSON_USE
                && fact.scope == Scope::project(project)
                && fact.data["lesson_id"] == outcome.lesson_id,
            "lesson 使用事实不存在或不属于该 lesson",
        )?;
        let existing = one(
            self.store.as_ref(),
            "governance",
            &outcome_key(&outcome.use_id),
        )?;
        if existing.value.is_some() {
            let stored = restored(self, &existing)?;
            require(stored.data == json!(outcome), "该次使用已记录了不同的结果")?;
            return Ok(false);
        }
        let fingerprint = configuration_hash(&("lesson-outcome/v1", project, outcome));
        let command_id = format!("lesson-outcome:{}", outcome.use_id);
        if self
            .store
            .replay_commit(&command_id, &fingerprint)?
            .is_some()
        {
            return Ok(false);
        }
        self.store.commit_changes(&PreparedChangeSet {
            command_id,
            fingerprint,
            read_set: ReadSet::new(vec![version(&existing), version(&used)])?,
            changes: vec![outcome_change(project, outcome)],
            result: json!({"use_id":outcome.use_id,"verdict":outcome.verdict}),
            time: now() as i64,
        })?;
        Ok(true)
    }
}
