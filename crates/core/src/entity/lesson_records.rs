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
use devdesk_domain::{
    AgentLesson, LessonOperation, LessonOutcome, LessonProposal, LessonStatus, LessonUse,
    LessonVerdict,
};
use std::collections::BTreeSet;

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

/// Who an extraction run speaks for. All of it is chosen by the Host, never by the extractor.
pub struct LessonContext {
    pub project: String,
    pub subject: Id,
    pub origin_agent_instance_id: Id,
    pub role_ref: Id,
    pub request_id: Id,
    /// Evidence snapshots the Host verified belong to this subject and project.
    pub known_snapshots: BTreeSet<Id>,
    /// A person approved the proposal, so new lessons start active.
    pub human_approved: bool,
}

pub struct LessonPlan {
    pub changes: Vec<ResourceChange>,
    pub versions: Vec<ResourceVersion>,
    pub summary: Value,
}

impl Engine {
    /// Gate an extractor's proposal and turn it into record changes plus the versions they were
    /// read at. Nothing is written here, so a request can commit these changes together with its
    /// own `LessonsRecorded` transition.
    pub fn plan_lesson_operations(
        &self,
        context: &LessonContext,
        proposal: &LessonProposal,
    ) -> Result<LessonPlan> {
        proposal.validate()?;
        let now = now();
        let mut plan = LessonPlan {
            changes: vec![],
            versions: vec![],
            summary: json!({"added":[], "superseded":[], "retired":[]}),
        };
        let push = |kind: &str, id: &str, plan: &mut LessonPlan| {
            plan.summary[kind]
                .as_array_mut()
                .expect("array")
                .push(json!(id));
        };
        for (index, operation) in proposal.operations.iter().enumerate() {
            let identity = |suffix: &str| devdesk_domain::LessonIdentity {
                lesson_id: stable_id(&context.request_id, index, suffix),
                subject: context.subject.clone(),
                origin_agent_instance_id: context.origin_agent_instance_id.clone(),
                role_ref: context.role_ref.clone(),
                project_id: context.project.clone(),
                origin_request_id: Some(context.request_id.clone()),
                now,
            };
            let fresh = |proposed: &devdesk_domain::ProposedLesson,
                         replaces: &[Id],
                         plan: &mut LessonPlan|
             -> Result<AgentLesson> {
                let mut lesson = proposed.clone().into_lesson(&identity("new"))?;
                require(
                    lesson.evidence_belongs_to(&context.known_snapshots),
                    "lesson 的证据快照不属于该 Agent 在本项目的经验",
                )?;
                lesson.status = lesson.initial_status(context.human_approved);
                lesson.supersedes = replaces.first().cloned();
                plan.versions.push(ResourceVersion {
                    resource: ResourceKey::new("governance", lesson_key(&lesson.lesson_id)),
                    revision: 0,
                });
                plan.changes
                    .push(new_lesson_change(&context.project, &lesson)?);
                Ok(lesson)
            };
            match operation {
                LessonOperation::Add { lesson } => {
                    let added = fresh(lesson, &[], &mut plan)?;
                    push("added", &added.lesson_id, &mut plan);
                }
                LessonOperation::Update { lesson_id, lesson } => {
                    self.retire_existing(context, lesson_id, LessonStatus::Superseded, &mut plan)?;
                    let added = fresh(lesson, std::slice::from_ref(lesson_id), &mut plan)?;
                    push("added", &added.lesson_id, &mut plan);
                    push("superseded", lesson_id, &mut plan);
                }
                LessonOperation::Merge { lesson_ids, lesson } => {
                    for id in lesson_ids {
                        self.retire_existing(context, id, LessonStatus::Superseded, &mut plan)?;
                        push("superseded", id, &mut plan);
                    }
                    let added = fresh(lesson, lesson_ids, &mut plan)?;
                    push("added", &added.lesson_id, &mut plan);
                }
                LessonOperation::Retire { lesson_id, .. } => {
                    self.retire_existing(context, lesson_id, LessonStatus::Retired, &mut plan)?;
                    push("retired", lesson_id, &mut plan);
                }
            }
        }
        Ok(plan)
    }

    fn retire_existing(
        &self,
        context: &LessonContext,
        lesson_id: &str,
        status: LessonStatus,
        plan: &mut LessonPlan,
    ) -> Result<()> {
        let snapshot = one(self.store.as_ref(), "governance", &lesson_key(lesson_id))?;
        require(snapshot.value.is_some(), "要操作的 lesson 不存在")?;
        let mut stored = restored(self, &snapshot)?;
        let mut lesson = decode_lesson(&context.project, &stored)?;
        require(
            lesson.subject == context.subject
                && matches!(
                    lesson.status,
                    LessonStatus::Candidate | LessonStatus::Active | LessonStatus::Suspended
                ),
            "只能操作本 Agent 仍在使用中的 lesson",
        )?;
        lesson.status = status;
        lesson.updated_at = now();
        plan.versions.push(version(&snapshot));
        update_record(&mut stored, json!(lesson));
        plan.changes.push(change(stored));
        Ok(())
    }

    /// Plan and commit in one step, for runs that need no other record in the same commit.
    pub fn apply_lesson_proposal(
        &self,
        context: &LessonContext,
        proposal: &LessonProposal,
    ) -> Result<Value> {
        let plan = self.plan_lesson_operations(context, proposal)?;
        let fingerprint =
            configuration_hash(&("lesson-proposal/v1", &context.request_id, proposal));
        let command_id = format!("lesson-proposal:{}", context.request_id);
        if let Some(replayed) = self.store.replay_commit(&command_id, &fingerprint)? {
            return Ok(replayed.result);
        }
        Ok(self
            .store
            .commit_changes(&PreparedChangeSet {
                command_id,
                fingerprint,
                read_set: ReadSet::new(plan.versions)?,
                changes: plan.changes,
                result: plan.summary,
                time: now() as i64,
            })?
            .result)
    }

    /// Record the outcome of a use, then suspend the lesson when its record says it hurts.
    /// Returns whether the lesson was suspended by this call.
    pub fn judge_lesson_outcome(&self, project: &str, outcome: &LessonOutcome) -> Result<bool> {
        self.record_lesson_outcome(project, outcome)?;
        if outcome.verdict != LessonVerdict::Harmful {
            return Ok(false);
        }
        let Some(reader) = &self.context_reader else {
            return Ok(false);
        };
        if !reader
            .lesson_stats(project, &outcome.lesson_id)?
            .should_suspend()
        {
            return Ok(false);
        }
        // The outcome is kept already, so this use is not judged again. A person may change the
        // lesson at the same moment: read it again rather than lose the suspension.
        loop {
            let Some((mut lesson, _)) = self.read_lesson(project, &outcome.lesson_id)? else {
                return Ok(false);
            };
            if lesson.status != LessonStatus::Active {
                return Ok(false);
            }
            lesson.status = LessonStatus::Suspended;
            lesson.updated_at = now();
            let command = format!("lesson-suspend:{}:{}", lesson.lesson_id, outcome.use_id);
            match self.write_lesson(project, &command, &lesson) {
                Err(error) if error.retryable_conflict() => continue,
                result => return result.map(|_| true),
            }
        }
    }
}

fn stable_id(request: &str, index: usize, suffix: &str) -> Id {
    format!(
        "lesson-{}",
        &configuration_hash(&("lesson-id/v1", request, index, suffix))[..24]
    )
}
