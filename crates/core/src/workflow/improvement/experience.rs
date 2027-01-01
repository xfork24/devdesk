//! Local classification and revocation. Only an observation code has a portable rendering.
use super::*;
use crate::lesson_records;
use devdesk_domain::{LessonQuery, LessonUse};

const PREFERENCES: &str = "rsi_preferences";
const OBSERVATIONS: &str = "rsi_observations";
const SUBJECT: &str = "rsi_subject";

fn key(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

fn local(project: &str, kind: &str, id: &str, data: Value) -> ConfigurationRecord {
    let mut row = record(
        kind,
        id.to_owned(),
        Scope::project(project),
        "Agent 经验".into(),
        1,
        None,
        data,
        kind == SUBJECT,
    );
    row.id = key(kind, id);
    row
}
fn change(row: ConfigurationRecord) -> ResourceChange {
    ResourceChange {
        resource: ResourceKey::new("governance", &row.id),
        value: row.to_storage(),
    }
}
pub(crate) fn preferences_record(project: &str, preferences: RsiPreferences) -> ResourceChange {
    change(local(project, PREFERENCES, project, json!(preferences)))
}

pub(super) fn lineage(
    engine: &Engine,
    catalog: &ProjectState,
    project: &str,
    previous: &str,
    agent: &str,
    request: &str,
) -> Result<Option<ResourceChange>> {
    let Some(subject) = subject(engine, catalog, project, previous)? else {
        return Ok(None);
    };
    Ok(Some(change(local(
        project,
        SUBJECT,
        agent,
        json!({"subject":subject,"previous":previous,"request":request}),
    ))))
}
pub(super) fn subject(
    engine: &Engine,
    catalog: &ProjectState,
    project: &str,
    agent: &str,
) -> Result<Option<String>> {
    let item = catalog.configuration(agent)?;
    if item.r#type != "agent"
        || !item.scope.visible_from(&Scope::project(project))
        || configuration_retired(catalog, item)
        || catalog.validate_agent_rsi(&item.data, &item.refs, &item.scope)? == AgentRsi::Disabled
    {
        return Ok(None);
    }
    if item.scope.is_global() {
        return Ok(Some(configuration_hash(&(
            "rsi-agent/v1",
            &item.definition_id,
        ))));
    }
    let link = one(engine.store.as_ref(), "governance", &key(SUBJECT, agent))?;
    if link.value.is_none() {
        return Ok(None);
    }
    let row = restored(engine, &link)?;
    require(
        row.scope == item.scope
            && row.immutable
            && row.r#type == SUBJECT
            && row.definition_id == agent,
        "个人方法沿革不符",
    )?;
    Ok(Some(text(&row.data, "subject")?))
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Operation {
    Preferences {
        preferences: RsiPreferences,
    },
    Classify {
        agent_ref: Id,
        observations: Vec<Observation>,
        reason: String,
    },
    Method {
        publication: String,
        candidate_digest: String,
        export_digest: Option<String>,
    },
    Withdraw {
        withdraw: bool,
    },
    Finding {
        finding: triage::FindingDecision,
    },
    Repair {
        repair: repair::Acceptance,
    },
    Lesson {
        lesson: learn::LessonAction,
    },
}

impl Engine {
    fn classify_observations(
        &self,
        catalog: &ProjectState,
        project: &str,
        target: &str,
        agent_ref: &str,
        observations: &[Observation],
        reason: &str,
    ) -> Result<Value> {
        require(
            !reason.trim().is_empty()
                && observations.len() <= 5
                && observations
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == observations.len(),
            "请逐项分类并提供依据",
        )?;
        let agent = catalog.resolve_agent(agent_ref)?;
        let fact = self
            .context_reader
            .as_ref()
            .ok_or_else(|| err("unsupported", "缺少经验读取服务"))?
            .role_experience_reference(project, &agent.role, target)?;
        let entry = &fact["entry"];
        require(
            fact["integrity"] == "verified"
                && entry["project_id"] == project
                && entry["snapshot_id"] == target
                && entry["agent_revision_id"] == agent_ref
                && entry["work_owner"]["kind"] != "entity"
                && entry["origin_project_id"].is_null()
                && !matches!(
                    entry["kind"].as_str(),
                    Some("experience_import" | "conversation_input")
                ),
            "仅支持本人在当前项目中的已核验经验",
        )?;
        let instance = text(entry, "agent_instance_id")?;
        let subject = subject(self, catalog, project, agent_ref)?;
        if !observations.is_empty() {
            if let Some(session) = entry["session_id"].as_str() {
                let history = one(
                    self.store.as_ref(),
                    "governance",
                    &format!("rsi-history:{session}"),
                )?;
                let source = one(
                    self.store.as_ref(),
                    "governance",
                    &format!("formal-session-source:{session}"),
                )?;
                require(
                    history.value.is_none()
                        && source
                            .value
                            .as_ref()
                            .is_none_or(|v| v["data"]["isolated_evaluation"] != true),
                    "已使用通用参考的会话或隔离验收不能作为新的共享来源",
                )?;
            }
            let source = catalog.configuration(&instance)?;
            let bound: AgentInstance = source.decode()?;
            require(
                subject.is_some()
                    && source.r#type == "agent_instance"
                    && !configuration_retired(catalog, source)
                    && (bound.scope.is_global() || bound.managed_execution)
                    && bound.agent_revision_id == agent_ref
                    && bound.source_instance_id.is_none()
                    && source.scope.visible_from(&Scope::project(project)),
                "私有、停用或复制的身份不能提供通用经验",
            )?;
        }
        Ok(
            json!({"classification":if observations.is_empty(){"project"}else{"general"},"observations":observations,
                    "reason":reason,"subject":subject,"snapshot_id":target,"project_id":project,"agent_revision_id":agent_ref,
                    "agent_instance_id":instance,"session_id":entry["session_id"],"turn_id":entry["turn_id"],
                    "source_digest":fact["content_digest"],"role":agent.role}),
        )
    }

    /// Automatic classification never replaces a correction or republishes a withdrawal.
    pub(super) fn proposed_observations(
        &self,
        catalog: &ProjectState,
        request: &ConfigurationRecord,
        candidate: &Value,
    ) -> Result<Option<ResourceChange>> {
        let origin = &request.data["origin"];
        let Some([source]) = origin["experience"].as_array().map(Vec::as_slice) else {
            return Ok(None);
        };
        let Some(project) = request.scope.project_id() else {
            return Ok(None);
        };
        let Some(values) = candidate.get("observations") else {
            return Ok(None);
        };
        let observations: Vec<Observation> = serde_json::from_value(values.clone())
            .map_err(|e| err("invalid_output", e.to_string()))?;
        let id = text(&source["reference"], "snapshot_id")?;
        if observations.is_empty()
            || one(self.store.as_ref(), "governance", &key(OBSERVATIONS, &id))?
                .value
                .is_some()
        {
            return Ok(None);
        }
        let Ok(mut data) = self.classify_observations(
            catalog,
            project,
            &id,
            &text(origin, "agent_ref")?,
            &observations,
            &text(candidate, "diagnosis")?,
        ) else {
            return Ok(None);
        };
        if data["source_digest"] != source["digest"] {
            return Ok(None);
        }
        data["request_id"] = json!(request.id);
        Ok(Some(change(local(project, OBSERVATIONS, &id, data))))
    }
    pub(super) fn rsi_experience_view(&self, project: &str, params: &Value) -> Result<Value> {
        let id = params["id"].as_str().unwrap_or(project);
        let kind = if id.starts_with("workflow_improvement_request:") {
            sharing::PUBLICATION
        } else if id == project {
            PREFERENCES
        } else {
            OBSERVATIONS
        };
        let selected = one(self.store.as_ref(), "governance", &key(kind, id))?;
        let data = if selected.value.is_some() {
            let row = restored(self, &selected)?;
            require(
                row.r#type == kind && row.scope == Scope::project(project),
                "经验范围不符",
            )?;
            if kind == PREFERENCES {
                // Settings saved by an older version show what is in force now.
                json!(row.decode::<RsiPreferences>()?)
            } else {
                row.data
            }
        } else if kind == sharing::PUBLICATION {
            let request = one(self.store.as_ref(), "governance", id)?;
            let row = restored(self, &request)?;
            require(
                row.r#type == REQUEST && row.scope == Scope::project(project),
                "改进请求不属于当前项目",
            )?;
            match self.import_origin(row.data["candidate_ref"].as_str().unwrap_or_default())? {
                Some(link) => self.import_status(project, &link)?,
                None => json!({"status":"unpublished"}),
            }
        } else if kind == PREFERENCES {
            json!(RsiPreferences::default())
        } else {
            json!({"classification":"project","observations":[]})
        };
        let mut result = json!({"revision":selected.revision,"data":data});
        if kind == PREFERENCES {
            result["diagnosis"] = self
                .diagnosis_view(
                    project,
                    &serde_json::from_value(data).map_err(|e| err("storage", e.to_string()))?,
                )
                .unwrap_or_else(|e| json!({"blocked":e.message}));
        }
        Ok(result)
    }

    pub(crate) fn configure_rsi_experience(
        &self,
        command: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "需要项目"))?;
        context.require_project(&project)?;
        let operator = context
            .operator_identity()
            .ok_or_else(|| err("permission_denied", "仅项目操作员可调整经验授权"))?;
        if let Some(r) = self.store.replay_commit(&command.command_id, fingerprint)? {
            return Ok(r.result);
        }
        let target = command
            .target
            .as_deref()
            .filter(|s| !s.is_empty() && s.len() <= 512)
            .ok_or_else(|| err("invalid_params", "缺少项目或经验快照"))?;
        let op: Operation = serde_json::from_value(command.payload.clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        if let Operation::Finding { finding } = op {
            return self.decide_finding(&project, target, finding, command, fingerprint, context);
        }
        if let Operation::Repair { repair } = op {
            return self.accept_issue(&project, target, repair, command, fingerprint, context);
        }
        if let Operation::Lesson { lesson } = op {
            return self.set_lesson(&project, command, target, lesson);
        }
        let kind = if matches!(op, Operation::Method { .. }) {
            sharing::PUBLICATION
        } else if matches!(op, Operation::Preferences { .. }) {
            PREFERENCES
        } else {
            OBSERVATIONS
        };
        require(
            (kind == PREFERENCES) == (target == project),
            "经验授权目标不符",
        )?;
        let selected = one(self.store.as_ref(), "governance", &key(kind, target))?;
        if command.expected_revision != Some(selected.revision) {
            return Err(err("revision_conflict", "经验分类已更新，请刷新"));
        }
        let provenance = context.prepare_record("workflow.improvement.experience", command);
        let mut versions = vec![
            version(&selected),
            ResourceVersion {
                resource: provenance.resource.clone(),
                revision: 0,
            },
        ];
        let mut resumed = vec![];
        let data = match op {
            Operation::Preferences { mut preferences } => {
                // Older clients replace preferences without knowing the new field.
                // Explicit null selects the platform's agent; omission preserves the grant.
                let previous = self.rsi_preferences(&project)?;
                // Nobody chooses the source project any more. An earlier choice only goes when
                // an operator grants the project its own repairs anew.
                preferences.repair_project = previous.repair_project.clone();
                if command.payload["preferences"]
                    .get("background_diagnosis")
                    .is_none()
                {
                    preferences.background_diagnosis = previous.background_diagnosis;
                }
                if command.payload["preferences"].get("auto_learn").is_none() {
                    preferences.auto_learn = previous.auto_learn;
                }
                if command.payload["preferences"]
                    .get("diagnosis_agent_ref")
                    .is_none()
                {
                    preferences.diagnosis_agent_ref = previous.diagnosis_agent_ref.clone();
                }
                require(
                    preferences.diagnosis_agent_ref.is_none()
                        || preferences.diagnosis_runtime.is_none(),
                    "诊断 Agent 与旧运行组合不能同时指定",
                )?;
                if preferences.diagnosis_agent_ref != previous.diagnosis_agent_ref
                    || preferences.diagnosis_runtime != previous.diagnosis_runtime
                {
                    let snapshot = self.store.configuration_snapshot()?;
                    let selected = adoption::current(&snapshot.state, &project)?;
                    self.diagnosis_agent(&snapshot.state, selected, &preferences)?;
                    versions.push(ResourceVersion {
                        resource: ResourceKey::new("catalog_clock", "configuration"),
                        revision: snapshot.revision,
                    });
                }
                if preferences.observe && !previous.observe {
                    let (reads, changes) = self.resume_observing(&project)?;
                    versions.extend(reads);
                    resumed = changes;
                }
                json!(preferences)
            }
            Operation::Method {
                publication,
                candidate_digest,
                export_digest,
            } => {
                let preview = publication == "preview";
                let action = if preview {
                    "publish"
                } else {
                    publication.as_str()
                };
                let publication = self.publication_change(
                    &project,
                    target,
                    (action, &candidate_digest),
                    &selected,
                    &mut versions,
                )?;
                if preview {
                    // Exactly the allowlist read by the receiver. No source
                    // identifiers, observations or internal approval receipts.
                    return Ok(json!({"revision":selected.revision, "export":{
                        "digest":publication["digest"], "body":publication["body"],
                        "applies_when":publication["applies_when"]}}));
                }
                if action == "publish" {
                    require(
                        export_digest.as_deref() == publication["digest"].as_str()
                            && export_digest.is_some(),
                        "请预览并核对本次共享的实际内容与适用范围",
                    )?;
                }
                publication
            }
            Operation::Finding { .. } | Operation::Repair { .. } | Operation::Lesson { .. } => {
                unreachable!("decided above")
            }
            Operation::Withdraw { withdraw } => {
                require(withdraw && selected.value.is_some(), "无可撤回的摘要")?;
                let mut data = restored(self, &selected)?.data;
                data["classification"] = json!("project");
                data["observations"] = json!([]);
                data["withdrawn"] = json!(true);
                data
            }
            Operation::Classify {
                agent_ref,
                observations,
                reason,
            } => {
                let snapshot = self.store.configuration_snapshot()?;
                versions.push(ResourceVersion {
                    resource: ResourceKey::new("catalog_clock", "configuration"),
                    revision: snapshot.revision,
                });
                self.classify_observations(
                    &snapshot.state,
                    &project,
                    target,
                    &agent_ref,
                    &observations,
                    &reason,
                )?
            }
        };
        let mut row = if selected.value.is_none() {
            local(&project, kind, target, data)
        } else {
            let mut row = restored(self, &selected)?;
            require(
                row.scope == Scope::project(&project) && row.r#type == kind && row.data != data,
                "项目不符或内容没有改变",
            )?;
            update_record(&mut row, data);
            row
        };
        row.revision = selected.revision + 1;
        let result = json!({"revision":row.revision,"data":row.data,"operator":operator,"command_context":provenance.resource.id});
        Ok(self
            .store
            .commit_changes(&PreparedChangeSet {
                command_id: command.command_id.clone(),
                fingerprint: fingerprint.to_owned(),
                read_set: ReadSet::new(versions)?,
                changes: [vec![change(row), provenance], resumed].concat(),
                result,
                time: now() as i64,
            })?
            .result)
    }

    fn decide_finding(
        &self,
        project: &str,
        target: &str,
        decision: triage::FindingDecision,
        command: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        let stored = one(self.store.as_ref(), "governance", target)?;
        if command.expected_revision != Some(stored.revision) {
            return Err(err("revision_conflict", "问题已有新的记录，请刷新"));
        }
        let operator = json!(context.operator_identity());
        let mut row = restored(self, &stored)?;
        let mut reads = vec![version(&stored)];
        let mut changes = vec![];
        let data = match decision {
            triage::FindingDecision::Learn(step) => {
                require(
                    row.r#type == observer::FINDING && row.scope == Scope::project(project),
                    "发现的问题不属于当前项目",
                )?;
                let learned = self.learned(project, target, &row.data, step, &operator)?;
                reads.push(learned.read);
                changes.push(learned.change);
                learned.data
            }
            decision => {
                let (data, members) =
                    self.decided_finding(project, &stored, decision, &operator)?;
                self.member_changes(project, members, &mut reads, &mut changes)?;
                data
            }
        };
        update_record(&mut row, data);
        row.revision = stored.revision + 1;
        let provenance = context.prepare_record("workflow.improvement.experience", command);
        reads.push(ResourceVersion {
            resource: provenance.resource.clone(),
            revision: 0,
        });
        let result = json!({"revision":row.revision,"data":row.data,"operator":operator,
            "command_context":provenance.resource.id});
        let value = self.store.encode_runtime_record(&row)?;
        changes.push(ResourceChange {
            resource: stored.resource,
            value,
        });
        changes.push(provenance);
        Ok(self
            .store
            .commit_changes(&PreparedChangeSet {
                command_id: command.command_id.clone(),
                fingerprint: fingerprint.to_owned(),
                read_set: ReadSet::new(reads)?,
                changes,
                result,
                time: now() as i64,
            })?
            .result)
    }

    /// The Agent identity and task a dispatch is for, when the Agent keeps a personal subject.
    /// `strict` adds the gates general (cross-project) experience needs on top of the ones a
    /// project-local lesson needs: a context protocol and a work owner equal to the session's.
    fn experience_basis(
        &self,
        dispatch: &ports::TurnDispatch,
        strict: bool,
    ) -> Result<Option<ExperienceBasis>> {
        let session = &dispatch.session;
        let Some(project) = session
            .project_id
            .as_deref()
            .filter(|_| session.scope != Some(SessionScope::Global))
        else {
            return Ok(None);
        };
        let Some(binding) = session
            .runtime_binding
            .as_ref()
            .and_then(|b| b.agent_configuration.as_ref())
        else {
            return Ok(None);
        };
        if strict
            && (binding.context_protocol.is_none()
                || self.session_work_owner(session)?.0 != session.owner_id)
        {
            return Ok(None);
        }
        let snapshot = self.store.configuration_snapshot()?;
        let catalog = &snapshot.state;
        let source = catalog.configuration(&binding.agent_instance_id)?;
        let instance: AgentInstance = source.decode()?;
        if source.r#type != "agent_instance"
            || configuration_retired(catalog, source)
            || instance.source_instance_id.is_some()
            || !instance.scope.visible_from(&Scope::project(project))
            || (!instance.scope.is_global() && !instance.managed_execution)
            || instance.agent_revision_id != binding.agent_revision_id
        {
            return Ok(None);
        }
        let Some(subject) = subject(self, catalog, project, &binding.agent_revision_id)? else {
            return Ok(None);
        };
        let role = catalog
            .resolve_agent(&binding.agent_revision_id)
            .ok()
            .and_then(|agent| agent.role_ref);
        let task = dispatch
            .configured_task
            .as_ref()
            .map_or(dispatch.turn.input.as_str(), |t| t.rendered_input.as_str())
            .to_owned();
        let source = dispatch.configured_task.as_ref().map(|t| &t.task["source"]);
        Ok(Some(ExperienceBasis {
            project: project.to_owned(),
            subject,
            task,
            role,
            step_key: source.and_then(|s| s["step"].as_str()).map(str::to_owned),
            step_execution_id: source
                .and_then(|s| s["execution_id"].as_str())
                .map(str::to_owned),
        }))
    }

    pub(crate) fn task_references(&self, dispatch: &ports::TurnDispatch) -> Result<Vec<Value>> {
        let Some(reader) = &self.context_reader else {
            return Ok(vec![]);
        };
        let Some(basis) = self.experience_basis(dispatch, true)? else {
            return Ok(vec![]);
        };
        let references = reader.general_experience(&basis.project, &basis.subject, &basis.task)?;
        Ok(references
            .iter()
            .take(3)
            .map(ExperienceReference::as_context)
            .collect())
    }

    /// Project-local lessons for this dispatch plus the immutable use facts to write with the
    /// dispatch's prepare commit. Lessons are suggestions: the block never grants anything.
    pub(crate) fn task_lessons(&self, dispatch: &ports::TurnDispatch) -> Result<OfferedLessons> {
        let Some(reader) = &self.context_reader else {
            return Ok(OfferedLessons::default());
        };
        let Some(basis) = self.experience_basis(dispatch, false)? else {
            return Ok(OfferedLessons::default());
        };
        let query = LessonQuery {
            task: basis.task.clone(),
            step_key: basis.step_key.clone(),
            failure_code: None,
            role_ref: basis.role.clone(),
            workflow_def: None,
            k: LESSONS_PER_DISPATCH,
            token_budget: LESSON_TOKEN_BUDGET,
            now: now(),
        };
        let found = reader.lessons(&basis.project, &basis.subject, &query)?;
        let mut offered = OfferedLessons::default();
        for lesson in found {
            let use_id = configuration_hash(&(
                "lesson-use/v1",
                &dispatch.session.id,
                &dispatch.turn.id,
                &lesson.lesson_id,
            ));
            offered
                .context
                .push(json!({"lesson_reference":lesson,"read_only":true}));
            offered.changes.push(lesson_records::use_change(
                &basis.project,
                &LessonUse {
                    use_id,
                    lesson_id: lesson.lesson_id,
                    session_id: dispatch.session.id.clone(),
                    turn_id: dispatch.turn.id.clone(),
                    step_execution_id: basis.step_execution_id.clone(),
                },
            ));
        }
        offered.project = Some(basis.project);
        Ok(offered)
    }

    /// Every lesson offered to a dispatch must still be active when it is sent. Ranking and
    /// counters drift on every use, so only the lesson's own status can revoke it.
    pub(crate) fn lessons_still_active(&self, offered: &[Value], project: &str) -> Result<bool> {
        match &self.context_reader {
            Some(reader) => all_lessons_active(reader.as_ref(), offered, project),
            None => Ok(offered.is_empty()),
        }
    }
}

fn all_lessons_active(
    reader: &dyn ports::AgentContextReader,
    offered: &[Value],
    project: &str,
) -> Result<bool> {
    for item in offered {
        let id = item["lesson_reference"]["lesson_id"]
            .as_str()
            .ok_or_else(|| err("storage", "冻结的 lesson 缺少标识"))?;
        if !reader.lesson_is_active(project, id)? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod lesson_revocation_tests {
    use super::*;
    use ports::AgentContextReader;
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    /// A reader whose ranking changes on every call, as live counters do.
    struct Drifting {
        active: Mutex<BTreeSet<String>>,
        calls: Mutex<u64>,
    }
    impl ports::AgentContextReader for Drifting {
        fn experience(&self, _: &str, _: Option<&str>, _: &Value) -> Result<Value> {
            unreachable!()
        }
        fn workflow_outputs(&self, _: &str, _: Option<&str>, _: &Value) -> Result<Value> {
            unreachable!()
        }
        fn lessons(
            &self,
            _: &str,
            _: &str,
            _: &LessonQuery,
        ) -> Result<Vec<devdesk_domain::LessonRef>> {
            let mut calls = self.calls.lock().unwrap();
            *calls += 1;
            let mut ids: Vec<_> = self.active.lock().unwrap().iter().cloned().collect();
            if (*calls).is_multiple_of(2) {
                ids.reverse();
            }
            Ok(ids
                .into_iter()
                .map(|id| devdesk_domain::LessonRef {
                    title: id.clone(),
                    lesson: id.clone(),
                    lesson_id: id,
                })
                .collect())
        }
        fn lesson_is_active(&self, _: &str, id: &str) -> Result<bool> {
            Ok(self.active.lock().unwrap().contains(id))
        }
    }

    fn frozen(reader: &Drifting) -> Vec<Value> {
        reader
            .lessons("p", "s", &LessonQuery::default())
            .unwrap()
            .into_iter()
            .map(|l| json!({"lesson_reference":l,"read_only":true}))
            .collect()
    }

    #[test]
    fn ranking_drift_never_revokes_but_losing_active_status_does() {
        let reader = Drifting {
            active: Mutex::new(["a", "b", "c"].map(String::from).into()),
            calls: Mutex::new(0),
        };
        let offered = frozen(&reader);
        // The order a later query would produce differs from what was frozen...
        let again = frozen(&reader);
        assert_ne!(offered, again);
        // ...and that is not a reason to refuse the send.
        assert!(all_lessons_active(&reader, &offered, "p").unwrap());
        reader.active.lock().unwrap().remove("b");
        assert!(!all_lessons_active(&reader, &offered, "p").unwrap());
        assert!(all_lessons_active(&reader, &[], "p").unwrap());
        assert!(all_lessons_active(&reader, &[json!({})], "p").is_err());
    }
}

const LESSONS_PER_DISPATCH: usize = 5;
const LESSON_TOKEN_BUDGET: usize = 800;

struct ExperienceBasis {
    project: String,
    subject: String,
    task: String,
    role: Option<Id>,
    step_key: Option<String>,
    step_execution_id: Option<Id>,
}

/// What a dispatch offers as lessons: the context entries it carries and the use facts that
/// must commit with its prepare record.
#[derive(Default)]
pub(crate) struct OfferedLessons {
    pub project: Option<String>,
    pub context: Vec<Value>,
    pub changes: Vec<ResourceChange>,
}
