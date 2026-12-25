//! Decides where a finding has to be fixed.
//!
//! The facts settle some findings by rule. The others go, one at a time and only while no
//! business work is running, to a read-only diagnosis. A judgement grants nothing: it names a
//! category, cites its evidence and proposes; repairing needs a person's decision.
use super::{
    observer::{FINDING, local},
    *,
};

pub(super) const DIAGNOSIS: &str = "finding-diagnosis";
const DIAGNOSER: &str = "builtin-devdesk-agent-finding-diagnosis-codex-gpt-6-3-astra:1";
const DIAGNOSIS_WORKFLOW: &str = "builtin-devdesk-workflow-finding-diagnosis:1";
const DIAGNOSIS_SKILLS: [&str; 2] = [
    "builtin-skill-agent-improvement:1",
    "builtin-skill-finding-diagnosis:1",
];
/// A reply that cites what is not there is asked for once more, then left to a person.
const ATTEMPTS: u64 = 2;
/// Where the next look at the open findings begins, so that none is left out for good.
const LOOK: &str = "improvement-triage";
/// A run that is still producing troubles is not idle: let it settle before a model is asked.
const QUIET_MS: u64 = 10 * 60 * 1000;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Category {
    External,
    Platform,
    Process,
    Agent,
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Disposition {
    Repair,
    None,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Citation {
    source: String,
    quote: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Judgement {
    evidence_digest: String,
    category: Category,
    cause: String,
    citations: Vec<Citation>,
    disposition: Disposition,
    proposal: String,
}

/// An operator's say about one finding.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum FindingDecision {
    /// Judge it by hand, or correct the diagnosis.
    Judge {
        category: Category,
        disposition: Disposition,
        reason: String,
    },
    /// Ask the diagnosis again, for example after signing in to the provider.
    Diagnose,
    /// A step of its repair (see [`repair`]).
    #[serde(untagged)]
    Repair(RepairStep),
    /// Keep a personal lesson for the agent it belongs to (see [`learn`]).
    #[serde(untagged)]
    Learn(learn::LessonStep),
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum RepairStep {
    /// The project that holds the source has accepted it as this request.
    HandOver {
        project_id: Id,
        request_id: Id,
        digest: String,
    },
    /// The repair is in use from now on: watch whether the trouble returns.
    Deployed { version: String },
    /// End it by hand, where the place gives no evidence of clean uses.
    Close { reason: String },
}

/// What the facts settle without a model: trouble of an outside service, and trouble the
/// platform reports about itself.
pub(super) fn settled(signal: &str, form: &str) -> Option<(Category, &'static str)> {
    let code = form.split(" · ").next().unwrap_or_default();
    match code {
        "rate_limited"
        | "provider_unavailable"
        | "provider_timeout"
        | "provider_io"
        | "provider_rejected"
        | "provider_failure"
        | "credentials_required"
        | "oauth_credential" => Some((Category::External, "外部服务、额度或登录的错误码")),
        "storage" | "storage_busy" | "internal" | "serialization" | "adapter_contract"
        | "tool_protocol" | "provider_protocol" => {
            Some((Category::Platform, "平台自身的内部错误码"))
        }
        _ if signal == "platform_fault" => Some((Category::Platform, "Host 内部报告的错误")),
        _ => None,
    }
}

/// Whether the project holds the built-in configuration the diagnosis runs on.
fn supplied(state: &ProjectState) -> bool {
    [DIAGNOSER, DIAGNOSIS_WORKFLOW]
        .iter()
        .chain(&DIAGNOSIS_SKILLS)
        .all(|reference| state.configuration(reference).is_ok())
}

struct Found {
    row: ResourceSnapshot,
    data: Value,
}

impl Engine {
    /// One bounded step. It reports its own trouble and never the caller's.
    pub(crate) fn drive_finding_triage(&self) {
        if let Err(error) = self.triage()
            && !error.retryable_conflict()
        {
            eprintln!("improvement triage: {} {}", error.code, error.message);
        }
    }

    fn triage(&self) -> Result<()> {
        let Some(project) = self.store.project_id() else {
            return Ok(());
        };
        let mut waiting = vec![];
        for found in self.open_findings()? {
            let text = |key: &str| found.data[key].as_str().unwrap_or_default();
            match settled(text("signal"), text("form")) {
                Some((category, reason)) => {
                    let mut data = found.data.clone();
                    data["category"] = json!(category);
                    data["disposition"] = json!(Disposition::Repair);
                    data["cause"] = json!(reason);
                    data["judged"] = json!({"by":"rule","at":now()});
                    data["status"] = json!("classified");
                    self.save_finding(&project, &found.row, data, vec![], vec![])?;
                }
                None if now().saturating_sub(found.data["last"].as_u64().unwrap_or(0))
                    < QUIET_MS => {}
                None => waiting.push(found),
            }
        }
        if let Some(found) = self
            .store
            .runtime_record_page(FINDING, "diagnosing", None)?
            .ids
            .first()
            .map(|id| self.found(id))
            .transpose()?
        {
            let received = self.receive_judgement(&project, &found);
            return self.or_undiagnosed(&project, &found, received);
        }
        // The one seen most often first: it costs the most.
        let Some(found) = waiting
            .into_iter()
            .max_by_key(|found| found.data["count"].as_u64())
        else {
            return Ok(());
        };
        // Waiting for a person or for another project leaves the project idle.
        if !self.rsi_preferences(&project)?.diagnose || self.store.active_conversation_count()? > 0
        {
            return Ok(());
        }
        let Some(policy) = self.diagnosis_policy(&project)? else {
            return Ok(());
        };
        let started = self.start_judgement(&project, &policy, &found);
        self.or_undiagnosed(&project, &found, started)
    }

    /// A finding that cannot be diagnosed waits for a person instead of holding up the others.
    fn or_undiagnosed(&self, project: &str, found: &Found, result: Result<()>) -> Result<()> {
        let error = match result {
            Err(error) if !error.retryable_conflict() => error,
            result => return result,
        };
        let mut data = found.data.clone();
        data["blocked"] = json!({"code":error.code,"reason":error.message,"at":now()});
        data["status"] = json!("undiagnosed");
        self.save_finding(project, &found.row, data, vec![], vec![])
    }

    fn found(&self, id: &str) -> Result<Found> {
        let row = one(self.store.as_ref(), "governance", id)?;
        let data = restored(self, &row)?.data;
        Ok(Found { row, data })
    }

    /// One page of the open findings. The next look goes on where this one ended.
    fn open_findings(&self) -> Result<Vec<Found>> {
        let after = self.runtime_callback_cursors.lock().remove(LOOK);
        let page = self
            .store
            .runtime_record_page(FINDING, "observing", after.as_deref())?;
        if let Some(next) = page.next_after {
            self.runtime_callback_cursors
                .lock()
                .insert(LOOK.into(), next);
        }
        page.ids.iter().map(|id| self.found(id)).collect()
    }

    fn save_finding(
        &self,
        project: &str,
        stored: &ResourceSnapshot,
        data: Value,
        mut reads: Vec<ResourceVersion>,
        mut changes: Vec<ResourceChange>,
    ) -> Result<()> {
        let mut row = local(
            FINDING,
            project,
            stored.resource.id.clone(),
            "发现的问题",
            data,
            false,
        );
        row.revision = stored.revision + 1;
        reads.push(version(stored));
        changes.push(ResourceChange {
            resource: stored.resource.clone(),
            value: self.store.encode_runtime_record(&row)?,
        });
        let fingerprint = configuration_hash(&(&row.id, row.revision));
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("improvement-triage:{fingerprint}"),
            fingerprint,
            read_set: ReadSet::new(reads)?,
            changes,
            result: json!({"id":row.id,"revision":row.revision}),
            time: now() as i64,
        })?;
        Ok(())
    }

    /// The standing, read-only grant of the diagnosis, following the project's selection.
    /// `None` while the project has no workflow selected: there is nothing to run in yet.
    fn diagnosis_policy(&self, project: &str) -> Result<Option<matching::Policy>> {
        let snapshot = self.store.configuration_snapshot()?;
        // A project that is older than the diagnosis receives it from the Host in the
        // background after a start. Until then its findings wait.
        if !supplied(&snapshot.state) {
            return Ok(None);
        }
        let Ok(selected) = adoption::current(&snapshot.state, project) else {
            return Ok(None);
        };
        let key = policy_key(project, DIAGNOSIS);
        let stored = one(self.store.as_ref(), "governance", &key)?;
        let policy: ImprovementPolicy = serde_json::from_value(json!({
            "enabled":true, "policy_id":DIAGNOSIS,
            "matching":{"sources":["finding"]},
            "baseline_ref":text(&selected.data,"workflow_ref")?, "selection_ref":selected.id,
            "proposer_ref":DIAGNOSER, "proposal_workflow_ref":DIAGNOSIS_WORKFLOW,
            "required_skill_refs":DIAGNOSIS_SKILLS, "max_attempts":1,
            "diagnosis":{"delegates":{}},
            "delegation":{"project_id":project,"delegator":{"kind":"project_preference","name":"diagnose"}},
        }))
        .map_err(|e| err("storage", e.to_string()))?;
        if stored.value.is_some() && restored(self, &stored)?.data == json!(policy) {
            return Ok(Some((stored, policy)));
        }
        let scope = Scope::project(project);
        let effective = adoption::effective(&snapshot.state, selected, &policy.baseline_ref)?;
        policy.validate(self, &effective, &scope)?;
        let mut row = record(
            POLICY,
            DIAGNOSIS.into(),
            scope,
            "Finding diagnosis".into(),
            1,
            None,
            json!(policy),
            false,
        );
        row.id = key.clone();
        row.revision = stored.revision + 1;
        let fingerprint = configuration_hash(&(&key, row.revision, &selected.id));
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("improvement-diagnosis-policy:{fingerprint}"),
            fingerprint,
            read_set: ReadSet::new(vec![
                version(&stored),
                ResourceVersion {
                    resource: ResourceKey::new("catalog_clock", "configuration"),
                    revision: snapshot.revision,
                },
            ])?,
            changes: vec![ResourceChange {
                resource: stored.resource,
                value: row.to_storage(),
            }],
            result: json!({"revision":row.revision}),
            time: now() as i64,
        })?;
        Ok(Some((
            one(self.store.as_ref(), "governance", &key)?,
            policy,
        )))
    }

    /// The diagnosis runs on the project's standing preference, not on an operator's
    /// delegation. That is enough only because it reads: it can adopt and publish nothing.
    pub(super) fn verify_diagnosis_preference(
        &self,
        project: &str,
        policy: &ResourceSnapshot,
        request: &ConfigurationRecord,
    ) -> Result<()> {
        let active = restored(self, policy)?;
        require(
            active.definition_id == DIAGNOSIS
                && active.scope == request.scope
                && active.data == request.data["policy"]
                && active.data["diagnosis"].is_object()
                && self.rsi_preferences(project)?.diagnose,
            "本项目没有开启问题诊断",
        )
    }

    fn start_judgement(
        &self,
        project: &str,
        policy: &matching::Policy,
        found: &Found,
    ) -> Result<()> {
        let id = &found.row.resource.id;
        let origin = json!({"kind":"finding","finding_id":id,
            "bundle":self.finding_evidence(project, &found.data)?});
        let identity = configuration_hash(&(id, found.row.revision));
        let (change, guards) = self.improvement_request(policy, &identity, &origin, id, id)?;
        let mut data = found.data.clone();
        data["status"] = json!("diagnosing");
        data["request_id"] = json!(change.resource.id);
        data["attempts"] = json!(data["attempts"].as_u64().unwrap_or(0) + 1);
        self.save_finding(project, &found.row, data, guards.to_vec(), vec![change])
    }

    fn receive_judgement(&self, project: &str, found: &Found) -> Result<()> {
        let request = one(
            self.store.as_ref(),
            "governance",
            &text(&found.data, "request_id")?,
        )?;
        let facts = restored(self, &request)?.data;
        let mut data = found.data.clone();
        match facts["status"].as_str() {
            Some("finished") => {
                let judged = &facts["diagnosis"];
                for key in ["category", "disposition", "cause", "citations", "proposal"] {
                    data[key] = judged["judgement"][key].clone();
                }
                data["judged"] = json!({"by":"diagnosis","at":now(),
                    "agent_ref":judged["receipt"]["agent_revision_id"],
                    "model":judged["receipt"]["model_identity"]});
                data["status"] = json!(if data["disposition"] == "none" {
                    "ignored"
                } else {
                    "classified"
                });
            }
            Some("blocked") => {
                let changed = matches!(
                    facts["reason_code"].as_str(),
                    Some("policy_changed" | "selection_changed")
                );
                let again = facts["reason_code"] == "invalid_evidence"
                    && data["attempts"].as_u64().unwrap_or(ATTEMPTS) < ATTEMPTS;
                data["blocked"] =
                    json!({"code":facts["reason_code"],"reason":facts["reason"],"at":now()});
                data["status"] = json!(if changed || again {
                    "observing"
                } else {
                    "undiagnosed"
                });
            }
            _ => return Ok(()),
        }
        self.save_finding(project, &found.row, data, vec![version(&request)], vec![])
    }

    /// An operator judges a finding or sends it back to the diagnosis.
    pub(super) fn decided_finding(
        &self,
        project: &str,
        row: &ResourceSnapshot,
        decision: FindingDecision,
        operator: &Value,
    ) -> Result<Value> {
        let stored = restored(self, row)?;
        require(
            stored.r#type == FINDING && stored.scope == Scope::project(project),
            "发现的问题不属于当前项目",
        )?;
        let mut data = stored.data;
        require(data["status"] != "diagnosing", "诊断正在进行，请等它结束")?;
        match decision {
            FindingDecision::Learn(_) => unreachable!("kept with its lesson"),
            FindingDecision::Repair(step) => repair::decided(&mut data, step, operator)?,
            _ if matches!(data["status"].as_str(), Some("repairing" | "watching")) => {
                return Err(err("conflict", "修复正在进行，先结束观察再改判断"));
            }
            FindingDecision::Judge {
                category,
                disposition,
                reason,
            } => {
                require(
                    !reason.trim().is_empty() && reason.len() <= 2048,
                    "请写明判断理由",
                )?;
                repair::set_aside(&mut data);
                data["category"] = json!(category);
                data["disposition"] = json!(disposition);
                data["cause"] = json!(reason);
                data["judged"] = json!({"by":"operator","at":now(),"operator":operator});
                data["status"] = json!(if disposition == Disposition::None {
                    "ignored"
                } else {
                    "classified"
                });
            }
            FindingDecision::Diagnose => {
                repair::set_aside(&mut data);
                let object = data.as_object_mut().expect("finding");
                for key in ["judged", "blocked", "attempts"] {
                    object.remove(key);
                }
                data["status"] = json!("observing");
            }
        }
        Ok(data)
    }

    /// Checks a diagnosis reply. Each quotation has to stand where the reply says it does.
    pub(super) fn checked_judgement(
        &self,
        project: &str,
        bundle: &Value,
        digest: &str,
        report: &Value,
    ) -> Result<()> {
        let judgement: Judgement = serde_json::from_value(report.clone())
            .map_err(|e| err("invalid_output", e.to_string()))?;
        require(
            judgement.evidence_digest == digest
                && !judgement.cause.trim().is_empty()
                && !judgement.proposal.trim().is_empty(),
            "诊断没有对应这份证据，或缺少根因和建议",
        )?;
        require(
            judgement.category == Category::Unknown || !judgement.citations.is_empty(),
            "诊断结论没有引用证据",
        )?;
        for citation in &judgement.citations {
            require(
                self.cited(project, bundle, &citation.source, &citation.quote)?,
                format!("诊断引用的原文不在 {}", citation.source),
            )?;
        }
        require(
            judgement.disposition == Disposition::Repair || judgement.category != Category::Unknown,
            "不能判定类别的问题不能直接不处理",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_outside_services_and_the_platform_itself_are_settled_by_rule() {
        let category = |signal, form| settled(signal, form).map(|(category, _)| category);
        assert_eq!(
            category("step_failed", "rate_limited · 额度"),
            Some(Category::External)
        );
        assert_eq!(
            category("platform_fault", "odd · 错误"),
            Some(Category::Platform)
        );
        assert_eq!(
            category("call_refused", "storage_busy · 锁"),
            Some(Category::Platform)
        );
        for open in ["blocked · OCR 配置不可用", "invalid_params · 缺字段", ""] {
            assert_eq!(category("call_refused", open), None);
        }
    }
    #[test]
    fn a_project_without_the_built_in_diagnosis_waits_for_it() {
        let mut complete = ProjectState::default();
        for reference in [DIAGNOSER, DIAGNOSIS_WORKFLOW]
            .into_iter()
            .chain(DIAGNOSIS_SKILLS)
        {
            let mut row = record(
                "source",
                reference.into(),
                Scope::global(),
                "Built-in".into(),
                1,
                None,
                json!({}),
                false,
            );
            row.id = reference.into();
            complete.governance.push(row);
        }
        assert!(supplied(&complete));
        for missing in [DIAGNOSER, DIAGNOSIS_WORKFLOW, DIAGNOSIS_SKILLS[0]] {
            let mut older = complete.clone();
            older.governance.retain(|row| row.id != missing);
            assert!(!supplied(&older), "{missing}");
        }
    }
}
