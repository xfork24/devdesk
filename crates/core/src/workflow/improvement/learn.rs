//! Personal lessons from findings, and what became of the lessons that were offered.
//!
//! A finding that belongs to an agent becomes a draft: the diagnosis worded it, the platform
//! names the agent and the evidence. A person makes it a lesson and may reword it first, or the
//! operator has approved that once for the project (`auto_learn`), for the words of the diagnosis.
//! Afterwards the observer judges every use by its step, and a lesson that hurts is suspended.
use super::{observer::SIGNAL, signals::Signal, *};
use crate::lesson_records::{lesson_key, new_lesson_change};
use devdesk_domain::{
    AgentLesson, Applicability, LessonEvidence, LessonOutcome, LessonStatus, LessonVerdict,
    OutcomeSource,
};
use std::collections::BTreeSet;

/// Occurrences searched for the agent and its experience, newest first.
const OCCURRENCES: usize = 5;

/// A lesson as a person approved it.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum LessonStep {
    Learn { title: String, lesson: String },
}

/// An operator's say about a stored lesson.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LessonAction {
    Activate,
    Suspend,
    Retire,
}

pub(super) struct Learned {
    pub data: Value,
    pub change: ResourceChange,
    pub read: ResourceVersion,
}

struct Origin {
    agent_ref: Id,
    agent_instance: Id,
    evidence: Vec<LessonEvidence>,
}

pub(super) fn learnable(data: &Value) -> bool {
    data["status"] == "classified"
        && !data["failure_claim"].is_object()
        && data["disposition"] == "repair"
        && data["category"] == "agent"
}

/// Where a later task has to look alike for the lesson to be offered.
fn applicability(data: &Value) -> Applicability {
    let place = data["place"].as_str().unwrap_or_default();
    let code = data["form"]
        .as_str()
        .and_then(|form| form.split(" · ").next())
        .filter(|code| !code.is_empty() && code.bytes().all(|b| b.is_ascii_graphic()));
    Applicability {
        step_keys: place
            .strip_prefix("step:")
            .map(str::to_owned)
            .into_iter()
            .collect(),
        terms: place
            .strip_prefix("tool:")
            .map(str::to_owned)
            .into_iter()
            .collect(),
        failure_codes: code.map(str::to_owned).into_iter().collect(),
        ..Applicability::default()
    }
}

impl Engine {
    /// The agent whose work the occurrences show, with its verified experience snapshots.
    fn finding_agent(&self, project: &str, finding: &Value) -> Result<Option<Origin>> {
        let Some(reader) = &self.context_reader else {
            return Ok(None);
        };
        let mut next = finding["latest"].as_str().map(str::to_owned);
        let mut origin: Option<Origin> = None;
        for _ in 0..OCCURRENCES {
            let Some(key) = next.take() else { break };
            let row = restored(self, &one(self.store.as_ref(), "governance", &key)?)?;
            require(row.r#type == SIGNAL, "问题的证据记录不符")?;
            next = row.data["previous"].as_str().map(str::to_owned);
            let signal: Signal =
                serde_json::from_value(row.data).map_err(|e| err("storage", e.to_string()))?;
            let Some(source) = &signal.source else {
                continue;
            };
            for id in self.work_of(source)? {
                for found in reader.experience_sources(project, &id)? {
                    let current = origin.get_or_insert_with(|| Origin {
                        agent_ref: found.agent_revision_id.clone(),
                        agent_instance: found.agent_instance_id.clone(),
                        evidence: vec![],
                    });
                    if current.agent_ref == found.agent_revision_id
                        && current
                            .evidence
                            .iter()
                            .all(|e| e.snapshot_id != found.evidence.snapshot_id)
                    {
                        current.evidence.push(found.evidence);
                    }
                }
            }
        }
        Ok(origin)
    }

    /// The step execution or session an evidence record belongs to, the narrower one first.
    pub(super) fn work_of(&self, source: &ResourceKey) -> Result<Vec<Id>> {
        let row = one(self.store.as_ref(), &source.kind, &source.id)?;
        let Some(value) = &row.value else {
            return Ok(vec![]);
        };
        let data = match source.kind.as_str() {
            "governance" => restored(self, &row)?.data,
            _ => value.clone(),
        };
        let step = if source.kind == "workflow_step" || data["step"].is_string() {
            &data["id"]
        } else {
            &data["execution_id"]
        };
        let bound = &data["preflight"]["binding"];
        let turn = match source.kind.as_str() {
            "conversation_event" => {
                self.turn_execution(data["turn_id"].as_str().unwrap_or_default())?
            }
            _ => None,
        };
        Ok([
            &json!(turn),
            step,
            &bound["execution_id"],
            &data["session_id"],
            &bound["session_id"],
        ]
        .into_iter()
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect())
    }

    /// The draft a person reviews. `reason` stands in when no lesson can be kept.
    pub(super) fn lesson_draft(&self, project: &str, data: &Value) -> Result<Option<Value>> {
        if !learnable(data) {
            return Ok(None);
        }
        let Some(origin) = self.finding_agent(project, data)? else {
            return Ok(Some(
                json!({"reason":"没有找到这个岗位的经验快照，不能生成经验教训"}),
            ));
        };
        let snapshot = self.store.configuration_snapshot()?;
        let subject = experience::subject(self, &snapshot.state, project, &origin.agent_ref)?;
        if subject.is_none() {
            return Ok(Some(
                json!({"agent_ref":origin.agent_ref,"reason":"这个岗位关闭了自我改进"}),
            ));
        }
        let words = |key: &str| evidence::plain(data[key].as_str().unwrap_or_default());
        Ok(Some(
            json!({"agent_ref":origin.agent_ref,"title":words("cause"),
            "lesson":words("proposal"),"applicability":applicability(data),
            "evidence":origin.evidence}),
        ))
    }

    /// Keeps the approved wording as an active lesson and starts watching the finding.
    pub(super) fn learned(
        &self,
        project: &str,
        finding: &str,
        data: &Value,
        step: LessonStep,
        operator: &Value,
    ) -> Result<Learned> {
        let LessonStep::Learn { title, lesson } = step;
        require(
            learnable(data),
            "只有已归类为智能体、且需要修复的问题可以形成经验教训",
        )?;
        let origin = self
            .finding_agent(project, data)?
            .filter(|origin| !origin.evidence.is_empty())
            .ok_or_else(|| err("conflict", "没有找到这个岗位的经验快照"))?;
        let snapshot = self.store.configuration_snapshot()?;
        let subject = experience::subject(self, &snapshot.state, project, &origin.agent_ref)?
            .ok_or_else(|| err("conflict", "这个岗位关闭了自我改进"))?;
        let role = snapshot
            .state
            .resolve_agent(&origin.agent_ref)?
            .role_ref
            .ok_or_else(|| err("configuration_required", "岗位缺少 Role"))?;
        let round = repair::round(data);
        let id = format!(
            "lesson-{}",
            &configuration_hash(&("finding-lesson/v1", finding, round))[..24]
        );
        let at = now();
        let lesson = AgentLesson {
            lesson_id: id.clone(),
            subject,
            origin_agent_instance_id: origin.agent_instance,
            role_ref: role,
            project_id: project.into(),
            title: title.trim().into(),
            lesson: lesson.trim().into(),
            applicability: applicability(data),
            evidence: origin.evidence,
            confidence: 1.0,
            status: LessonStatus::Active,
            supersedes: None,
            portable: false,
            promoted_to: None,
            origin_request_id: data["request_id"].as_str().map(str::to_owned),
            created_at: at,
            updated_at: at,
        };
        let change = new_lesson_change(project, &lesson)?;
        let mut data = data.clone();
        data["repair"] = json!({"round":round,"lesson_id":id,"at":at,"by":operator,
            "version":lesson.title,"deployed_at":at,"clean":0});
        data["status"] = json!("watching");
        Ok(Learned {
            data,
            change,
            read: ResourceVersion {
                resource: ResourceKey::new("governance", lesson_key(&id)),
                revision: 0,
            },
        })
    }

    /// Keeps the draft as the diagnosis worded it, under the operator's standing approval. A
    /// trouble that came back after a lesson needs something else, and a person says what.
    pub(super) fn learn_unasked(
        &self,
        project: &str,
        preferences: &ResourceSnapshot,
        row: &ResourceSnapshot,
        mut data: Value,
    ) -> Result<()> {
        if data["lesson_blocked"].is_string() {
            return Ok(());
        }
        let Some(draft) = self.lesson_draft(project, &data)? else {
            return Ok(());
        };
        let tried = data["repairs"]
            .as_array()
            .is_some_and(|rounds| rounds.iter().any(|r| r["lesson_id"].is_string()));
        let kept = if tried {
            Err(err("conflict", "上一条经验没有解决这个问题，请人工判断"))
        } else if let Some(reason) = draft["reason"].as_str() {
            Err(err("conflict", reason))
        } else {
            let step = LessonStep::Learn {
                title: text(&draft, "title")?,
                lesson: text(&draft, "lesson")?,
            };
            let by = json!({"kind":"project_preference","revision":preferences.revision});
            self.learned(project, &row.resource.id, &data, step, &by)
        };
        match kept {
            Ok(kept) => self.save_finding(
                project,
                row,
                kept.data,
                vec![version(preferences), kept.read],
                vec![kept.change],
            ),
            Err(error) if error.retryable_conflict() => Err(error),
            Err(error) => {
                data["lesson_blocked"] = json!(error.message);
                self.save_finding(project, row, data, vec![version(preferences)], vec![])
            }
        }
    }

    pub(super) fn lesson_view(&self, project: &str) -> Result<Value> {
        let rows = match &self.context_reader {
            Some(reader) => reader.lesson_list(project)?,
            None => vec![],
        };
        let mut items = vec![];
        for (lesson, stats) in rows {
            let (_, stored) = self
                .read_lesson(project, &lesson.lesson_id)?
                .ok_or_else(|| err("not_found", "经验教训不存在"))?;
            items.push(json!({"id":lesson.lesson_id,"revision":stored.revision,
                "data":lesson,"stats":stats}));
        }
        Ok(json!({"items":items}))
    }

    pub(super) fn set_lesson(
        &self,
        project: &str,
        command: &Command,
        id: &str,
        action: LessonAction,
    ) -> Result<Value> {
        let (mut lesson, stored) = self
            .read_lesson(project, id)?
            .ok_or_else(|| err("not_found", "经验教训不存在"))?;
        if command.expected_revision != Some(stored.revision) {
            return Err(err("revision_conflict", "经验教训已更新，请刷新"));
        }
        lesson.status = match action {
            LessonAction::Activate => LessonStatus::Active,
            LessonAction::Suspend => LessonStatus::Suspended,
            LessonAction::Retire => LessonStatus::Retired,
        };
        lesson.updated_at = now();
        self.write_lesson(project, &command.command_id, &lesson)
    }

    /// Judges the offered lessons once their work has an end. A step that was sent back or
    /// failed on its own work speaks against them; one whose run completed speaks for them.
    pub(super) fn judge_lesson_uses(&self, project: &str, hurt: &BTreeSet<Id>) -> Result<()> {
        let Some(reader) = &self.context_reader else {
            return Ok(());
        };
        for used in reader.open_lesson_uses(project)? {
            let judged = self.judge_lesson_use(project, &used, hurt);
            match judged {
                Err(error) if error.retryable_conflict() => return Err(error),
                // One use that cannot be judged says nothing about the others.
                Err(error) => {
                    eprintln!(
                        "improvement lesson use {}: {} {}",
                        used.use_id, error.code, error.message
                    );
                }
                Ok(()) => {}
            }
        }
        Ok(())
    }

    fn judge_lesson_use(
        &self,
        project: &str,
        used: &devdesk_domain::LessonUse,
        hurt: &BTreeSet<Id>,
    ) -> Result<()> {
        let execution = used.step_execution_id.as_deref();
        let (verdict, source) = if execution.is_some_and(|id| hurt.contains(id)) {
            (LessonVerdict::Harmful, OutcomeSource::Review)
        } else {
            let ended = match execution {
                Some(id) => self.end_of_step(id)?,
                // A manager works for a whole run and has no step of its own.
                None => self.end_of_management(&used.session_id)?,
            };
            match ended {
                Some(verdict) => (verdict, OutcomeSource::StepResult),
                None => return Ok(()),
            }
        };
        self.judge_lesson_outcome(
            project,
            &LessonOutcome {
                use_id: used.use_id.clone(),
                lesson_id: used.lesson_id.clone(),
                verdict,
                source,
            },
        )?;
        Ok(())
    }

    /// The record of one step execution: the current one, or its history once it was replaced.
    pub(super) fn executed_step(&self, execution: &str) -> Result<Option<Value>> {
        let read = |kind: &str, id: &str| one(self.store.as_ref(), kind, id);
        let owner = read("workflow_execution_owner", execution)?;
        if let Some(instance) = owner.value.as_ref().map(|v| text(v, "instance_id")) {
            let row = read("workflow_step", &json!([instance?, execution]).to_string())?;
            return row
                .value
                .as_ref()
                .map(|value| self.store.restore_runtime_value(value))
                .transpose();
        }
        let history = read("workflow_history_source", execution)?;
        if history.value.is_none() {
            return Ok(None);
        }
        Ok(Some(restored(self, &history)?.data))
    }

    /// What a step says about its lesson once its root run has ended. Only work that was
    /// completed speaks for it. `None` while the run goes on or may still be taken up again.
    fn end_of_step(&self, execution: &str) -> Result<Option<LessonVerdict>> {
        // Work that was removed since can no longer say anything.
        let Some(step) = self.executed_step(execution)? else {
            return Ok(Some(LessonVerdict::Neutral));
        };
        self.end_of_run(
            &text(&step, "workflow_instance_id")?,
            step["status"] == "completed",
        )
    }

    /// What the run of a manager says about the lessons its session was given.
    fn end_of_management(&self, session: &str) -> Result<Option<LessonVerdict>> {
        let read = |id: &str| one(self.store.as_ref(), "governance", id);
        let source = read(&format!("formal-session-source:{session}"))?;
        if source.value.is_none() {
            return Ok(None);
        }
        let source = restored(self, &source)?;
        if source.r#type != "controller_session" {
            return Ok(None);
        }
        let manager = read(&text(&source.data, "controller_id")?)?;
        if manager.value.is_none() {
            return Ok(Some(LessonVerdict::Neutral));
        }
        match restored(self, &manager)?.data["root_instance_id"].as_str() {
            Some(run) => self.end_of_run(run, true),
            None => Ok(None),
        }
    }

    fn end_of_run(&self, instance: &str, done: bool) -> Result<Option<LessonVerdict>> {
        if one(self.store.as_ref(), "governance", instance)?
            .value
            .is_none()
        {
            return Ok(Some(LessonVerdict::Neutral));
        }
        let run = WorkflowHeaderFacts::read(self, instance)?;
        let status = if run.instance.root_instance_id == instance {
            run.instance.status.clone()
        } else {
            WorkflowHeaderFacts::read(self, &run.instance.root_instance_id)?
                .instance
                .status
                .clone()
        };
        Ok(match status {
            StepExecutionStatus::Completed if done => Some(LessonVerdict::Helpful),
            StepExecutionStatus::Completed | StepExecutionStatus::Cancelled => {
                Some(LessonVerdict::Neutral)
            }
            _ => None,
        })
    }
}

/// Step executions a page of facts speaks against: sent back, or failed on their own work.
pub(super) fn hurt(signal: &Signal, row: &Value) -> Option<Id> {
    use signals::SignalKind::*;
    match signal.kind {
        Rework => row["execution_id"].as_str().map(str::to_owned),
        StepFailed if triage::settled("step_failed", &signal.form).is_none() => {
            row["id"].as_str().map(str::to_owned)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lesson_is_offered_where_the_trouble_arose() {
        let step = applicability(&json!({"place":"step:implement","form":"rework · E3"}));
        assert_eq!(step.step_keys, ["implement"]);
        assert_eq!(step.failure_codes, ["rework"]);
        let tool = applicability(&json!({"place":"tool:spec.lint","form":"缺少底稿"}));
        assert_eq!(tool.terms, ["spec.lint"]);
        assert!(tool.step_keys.is_empty() && tool.failure_codes.is_empty());
    }

    #[test]
    fn trouble_of_an_outside_service_is_not_held_against_a_lesson() {
        let signal = |kind: &str, form: &str| -> Signal {
            serde_json::from_value(json!({"kind":kind,"place":"step:a","form":form,
                "evidence":"e","at":1,"instance_id":null,"source":null}))
            .unwrap()
        };
        let row = json!({"id":"x","execution_id":"y"});
        assert_eq!(
            hurt(&signal("rework", "rework"), &row).as_deref(),
            Some("y")
        );
        assert_eq!(
            hurt(&signal("step_failed", "invalid_output · 缺字段"), &row).as_deref(),
            Some("x")
        );
        assert!(hurt(&signal("step_failed", "rate_limited · 额度"), &row).is_none());
        assert!(hurt(&signal("stalled", "waiting"), &row).is_none());
    }
}
