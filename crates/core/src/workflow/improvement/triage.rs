//! Decides where a finding has to be fixed.
//!
//! The facts settle some findings by rule. The others go, one at a time, to a read-only
//! diagnosis under the project's scheduling preference. A judgement grants nothing: it names a
//! category, cites its evidence and proposes; repairing needs a person's decision.
use super::{
    observer::{FINDING, local},
    *,
};

pub(super) const DIAGNOSIS: &str = "finding-diagnosis";
/// The diagnosis never follows the runtime of a project, so every project is judged alike.
const DIAGNOSIS_DUTY: &str = "finding_diagnosis";
const DIAGNOSTIC_ROLE: &str = "builtin-devdesk-role-administrator:2";
pub(super) const DIAGNOSIS_WORKFLOW: &str = "builtin-devdesk-workflow-finding-diagnosis:2";
const DIAGNOSIS_SKILLS: [&str; 2] = [
    "builtin-skill-agent-improvement:1",
    "builtin-skill-finding-diagnosis:3",
];
/// A reply that cites what is not there is asked for once more, then left to a person.
const ATTEMPTS: u64 = 2;
/// Where the next look at the open findings begins, so that none is left out for good.
const LOOK: &str = "improvement-triage";
/// A run that is still producing troubles is not idle: let it settle before a model is asked.
const QUIET_MS: u64 = 10 * 60 * 1000;

/// Allow the usual quiet interval, but a repeated symptom cannot postpone
/// its own diagnosis indefinitely. Existing projects keep idle-only scheduling.
fn diagnosis_after(data: &Value, background: bool) -> Option<u64> {
    let last = data["last"].as_u64()?;
    let quiet = last.saturating_add(QUIET_MS);
    if background && let Some(first) = data["first"].as_u64().filter(|v| *v <= last) {
        return Some(quiet.min(first.saturating_add(2 * QUIET_MS).max(last)));
    }
    Some(quiet)
}

fn diagnosis_due(data: &Value, at: u64, background: bool) -> bool {
    diagnosis_after(data, background).is_some_and(|due| due <= at)
}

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
    /// Absent from a reply under the first revision of the delivery.
    #[serde(default)]
    links: Vec<links::Link>,
    #[serde(default)]
    corrections: Vec<links::Correction>,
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

#[derive(Clone, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum RepairStep {
    /// The project that holds the source has accepted it as this request.
    HandOver {
        project_id: Id,
        request_id: Id,
        digest: String,
    },
    /// The repair is in use from now on: watch whether the trouble returns. Without an accepted
    /// request it was made in the source directly.
    Deployed { version: String },
    /// End it by hand, where the place gives no evidence of clean uses.
    Close { reason: String },
    /// The request stopped without a repair: the finding waits for a hand-over again, as a new round.
    Return { reason: String },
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
    [DIAGNOSTIC_ROLE, DIAGNOSIS_WORKFLOW]
        .iter()
        .chain(&DIAGNOSIS_SKILLS)
        .all(|reference| state.configuration(reference).is_ok())
}

fn waiting_for(code: &str) -> &'static str {
    match code {
        "authentication_required"
        | "credential_required"
        | "credential_store_unavailable"
        | "credentials_required" => "waiting_credentials",
        "rate_limited" | "provider_balance" => "waiting_quota",
        "runtime_image_unavailable"
        | "runtime_unavailable"
        | "runtime_verification_required"
        | "permission_unsupported"
        | "installation_required" => "waiting_runtime",
        _ => "waiting_configuration",
    }
}

/// Only a pair actually selected for this project is eligible. Re-resolve role
/// overrides before comparing. An old explicit choice must not silently follow a
/// different role after the operator changes the project's allowed combinations.
fn runtime_options(
    state: &ProjectState,
    selected: &ConfigurationRecord,
) -> Result<Vec<AgentRuntimeBinding>> {
    let overrides =
        crate::standards::role_runtime_bindings(&selected.data["role_runtime_bindings"])?;
    let mut options = Vec::new();
    for (role, id) in selected.data["role_agent_bindings"]
        .as_object()
        .into_iter()
        .flatten()
    {
        let Some(id) = id.as_str() else {
            continue;
        };
        let resolved = state.resolve_agent_with_runtime(id, overrides.get(role))?;
        let binding = AgentRuntimeBinding {
            harness_ref: Some(resolved.harness_ref),
            model_ref: Some(resolved.model_ref),
        };
        if !options.contains(&binding) {
            options.push(binding);
        }
    }
    Ok(options)
}

// Same allow-list for the platform's own agent and an explicit selection.
// An operator may authorize a different model, never the assistant's tools.
fn eligible(state: &ProjectState, row: &ConfigurationRecord) -> Option<AgentComposition> {
    if row.r#type != "agent"
        || !row.scope.is_global()
        || row.refs["role_ref"] != DIAGNOSTIC_ROLE
        || !row
            .definition_id
            .starts_with("builtin-devdesk-agent-finding-diagnosis-")
        || configuration_retired(state, row)
    {
        return None;
    }
    let agent = state.resolve_agent(&row.id).ok()?;
    let capability = state.configuration(agent.capability_ref.as_deref()?).ok()?;
    if !improvement_capability(&capability.data)
        .ok()??
        .targets
        .contains(&ImprovementAsset::Workflow)
        || agent.skills != DIAGNOSIS_SKILLS
        || agent.tools.len() != 3
        || !agent.tools.iter().all(|id| {
            state.configuration(id).is_ok_and(|t| {
                matches!(
                    t.data["qualified_name"].as_str(),
                    Some("configuration.catalog" | "configuration.read")
                ) || t.data["implementation"] == "harness.native"
            })
        })
        || [&agent.harness_ref, &agent.model_ref]
            .into_iter()
            .chain(agent.capability_ref.iter())
            .any(|id| {
                !state
                    .configuration(id)
                    .is_ok_and(|r| !configuration_retired(state, r))
            })
    {
        return None;
    }
    Some(agent)
}

fn check_diagnosis_lock(state: &ProjectState, agent: &AgentComposition) -> Result<()> {
    crate::governance::validate_composition(state, agent, &Scope::global())?;
    let workflow: WorkflowDefinition = state.configuration(DIAGNOSIS_WORKFLOW)?.decode()?;
    let step = workflow
        .steps
        .first()
        .ok_or_else(|| err("configuration_required", "缺少诊断步骤"))?;
    let profiles = step_permission_selection(state, step)?;
    require_read_only_review(&resolve_scoped_permission_lock(
        state,
        &agent.harness_ref,
        &profiles,
    )?)
}

fn dedicated_agent(state: &ProjectState, pair: &AgentRuntimeBinding) -> Result<String> {
    state
        .governance
        .iter()
        .filter(|r| {
            eligible(state, r).is_some_and(|a| {
                pair.harness_ref.as_ref() == Some(&a.harness_ref)
                    && pair.model_ref.as_ref() == Some(&a.model_ref)
            })
        })
        .max_by_key(|r| r.version)
        .map(|r| r.id.clone())
        .ok_or_else(|| err("configuration_required", "所选组合缺少等价只读诊断能力"))
}

struct Found {
    row: ResourceSnapshot,
    data: Value,
}

impl Engine {
    pub(super) fn diagnosis_agent(
        &self,
        state: &ProjectState,
        selected: &ConfigurationRecord,
        preference: &RsiPreferences,
    ) -> Result<String> {
        if let Some(id) = &preference.diagnosis_agent_ref {
            require(
                preference.diagnosis_runtime.is_none(),
                "诊断 Agent 与旧运行组合不能同时指定",
            )?;
            // The choice is a combination. It follows the revisions the platform ships for it.
            let chosen = state.configuration(id).ok();
            let current = chosen.filter(|r| eligible(state, r).is_some()).or_else(|| {
                state
                    .governance
                    .iter()
                    .filter(|r| {
                        chosen.is_some_and(|c| c.definition_id == r.definition_id)
                            && eligible(state, r).is_some()
                    })
                    .max_by_key(|r| r.version)
            });
            let (id, agent) = current
                .and_then(|r| Some((&r.id, eligible(state, r)?)))
                .ok_or_else(|| {
                    err(
                        "configuration_required",
                        "所选只读诊断 Agent 不可用，请重新选择",
                    )
                })?;
            check_diagnosis_lock(state, &agent)?;
            return Ok(id.clone());
        }
        if let Some(pair) = &preference.diagnosis_runtime {
            require(
                runtime_options(state, selected)?.contains(pair),
                "诊断组合不在当前项目已授权范围内",
            )?;
            return dedicated_agent(state, pair);
        }
        let own = platform_agent(DIAGNOSIS_DUTY)?;
        let agent = state
            .governance
            .iter()
            .filter(|r| r.definition_id == own && eligible(state, r).is_some())
            .max_by_key(|r| r.version)
            .ok_or_else(|| err("configuration_required", "平台的问题诊断 Agent 不可用"))?;
        Ok(agent.id.clone())
    }

    /// Whether a session of this agent could start now. No model is asked.
    fn session_ready(
        &self,
        state: &ProjectState,
        agent: &AgentComposition,
        step: &StepDefinition,
    ) -> Result<()> {
        let Some(reader) = &self.domain_reader else {
            return Ok(());
        };
        let profiles = step_permission_selection(state, step)?;
        let lock = resolve_scoped_permission_lock(state, &agent.harness_ref, &profiles)?;
        reader.check_background_session(state, agent, &lock)
    }

    /// What the agent has to wait for before it can work: a login, a quota or a runtime. The
    /// work waits with it, another model never takes over.
    pub(super) fn agent_wait(
        &self,
        state: &ProjectState,
        agent: &str,
        workflow: &str,
    ) -> Result<Option<Value>> {
        let agent = state.resolve_agent(agent)?;
        let document = state.resolve_workflow_source(state.configuration(workflow)?)?;
        let Some(step) = document
            .steps
            .iter()
            .find(|step| matches!(step.executor, StepExecutor::Agent { .. }))
        else {
            return Ok(None);
        };
        match self.session_ready(state, &agent, step) {
            Ok(()) => Ok(None),
            Err(error) if error.retryable_conflict() => Err(error),
            Err(error) => Ok(Some(waiting_for(&error.code))
                .filter(|wait| *wait != "waiting_configuration")
                .map(|wait| json!({"state":wait,"code":error.code,"reason":error.message}))),
        }
    }

    pub(super) fn diagnosis_view(&self, project: &str, prefs: &RsiPreferences) -> Result<Value> {
        let snapshot = self.store.configuration_snapshot()?;
        let state = &snapshot.state;
        let selected = adoption::current(state, project)?;
        let mut view = json!({"options":runtime_options(state,selected)?,"selection_ref":selected.id,"read_only":true});
        let candidates = state.governance.iter().filter_map(|row|{
            let agent=eligible(state,row)?;
            check_diagnosis_lock(state,&agent).ok()?;
            Some(json!({"id":row.id,"type":"agent","name":row.name,"version":row.version,"scope":row.scope,
               "definition_id":row.definition_id,"harness_ref":agent.harness_ref,"model_ref":agent.model_ref}))
        }).collect();
        view["agents"] = Value::Array(candidates);
        match self.diagnosis_agent(state, selected, prefs) {
            Ok(id) => {
                let agent = state.resolve_agent(&id)?;
                view["agent_ref"] = json!(id);
                view["harness_ref"] = json!(agent.harness_ref);
                view["model_ref"] = json!(agent.model_ref);
                view["wait"] = json!(self.agent_wait(state, &id, DIAGNOSIS_WORKFLOW)?);
            }
            Err(e) => view["blocked"] = json!(e.message),
        }
        Ok(view)
    }

    /// Project the scheduler's current reason without writing a new fact or
    /// exposing the active conversations. One set of reads per result page.
    pub(super) fn describe_diagnosis_wait(&self, project: &str, items: &mut [Value]) -> Result<()> {
        if !items.iter().any(|v| v["data"]["status"] == "observing") {
            return Ok(());
        }
        let prefs = self.rsi_preferences(project)?;
        let enabled = prefs.observe && prefs.diagnose;
        let background = prefs.background_diagnosis;
        let busy = enabled && !background && self.store.active_conversation_count()? > 0;
        let pending = enabled
            && !self
                .store
                .runtime_record_page(FINDING, "diagnosing", None)?
                .ids
                .is_empty();
        let at = now();
        for row in items
            .iter_mut()
            .filter(|v| v["data"]["status"] == "observing")
        {
            let data = &row["data"];
            let due = diagnosis_after(data, background);
            let reason = if !enabled {
                "项目未开启自动发现和诊断"
            } else if settled(
                data["signal"].as_str().unwrap_or_default(),
                data["form"].as_str().unwrap_or_default(),
            )
            .is_some()
            {
                "等待平台按错误码归类"
            } else if !diagnosis_due(data, at, background) {
                "同类问题仍在观察期"
            } else if pending {
                "正在诊断另一个问题，完成后自动推进"
            } else if busy {
                "项目会话仍在运行，空闲后自动诊断"
            } else if data["blocked"].is_object() {
                "正在等待自动复核诊断条件"
            } else {
                "等待下一次自动诊断调度"
            };
            row["diagnosis_wait"] =
                json!({"reason":reason,"observation_until":due,"background":background});
        }
        Ok(())
    }

    /// One bounded step. It reports its own trouble and never the caller's.
    pub(crate) fn drive_finding_triage(&self) {
        if let Err(error) = self.triage()
            && !error.retryable_conflict()
        {
            eprintln!("improvement triage: {} {}", error.code, error.message);
        }
        if let Err(error) = self.route_local_findings()
            && !error.retryable_conflict()
        {
            eprintln!("improvement routing: {} {}", error.code, error.message);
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
        if waiting.is_empty() {
            return Ok(());
        }
        let preferences = self.rsi_preferences(&project)?;
        if !preferences.observe || !preferences.diagnose {
            return Ok(());
        }
        let background = preferences.background_diagnosis;
        let at = now();
        let Some(found) = waiting
            .into_iter()
            .filter(|f| diagnosis_due(&f.data, at, background))
            .max_by_key(|f| {
                let age = at.saturating_sub(f.data["first"].as_u64().unwrap_or(at));
                (if background { age } else { 0 }, f.data["count"].as_u64())
            })
        else {
            return Ok(());
        };
        if !background && self.store.active_conversation_count()? > 0 {
            return Ok(());
        }
        let policy = match self.diagnosis_policy(&project, &preferences) {
            Ok(Some(policy)) => policy,
            Ok(None) => return Ok(()),
            Err(e) if e.retryable_conflict() => return Err(e),
            Err(e) => {
                let mut data = found.data.clone();
                let wait = json!({"state":waiting_for(&e.code),"code":e.code,"reason":e.message,
                    "resume":"按项目诊断设置自动复核配置、凭据与运行环境，不切换模型"});
                if data["blocked"] == wait {
                    return Ok(());
                }
                data["blocked"] = wait;
                return self.save_finding(&project, &found.row, data, vec![], vec![]);
            }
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

    pub(super) fn save_finding(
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
    fn diagnosis_policy(
        &self,
        project: &str,
        preferences: &RsiPreferences,
    ) -> Result<Option<matching::Policy>> {
        let snapshot = self.store.configuration_snapshot()?;
        // A project that is older than the diagnosis receives it from the Host in the
        // background after a start. Until then its findings wait.
        require(supplied(&snapshot.state), "项目尚未安装诊断流程或技能")?;
        let selected = adoption::current(&snapshot.state, project)?;
        let diagnoser = self.diagnosis_agent(&snapshot.state, selected, preferences)?;
        let state = &snapshot.state;
        let agent = state.resolve_agent(&diagnoser)?;
        let workflow: WorkflowDefinition = state.configuration(DIAGNOSIS_WORKFLOW)?.decode()?;
        let profiles = step_permission_selection(state, &workflow.steps[0])?;
        let lock = resolve_scoped_permission_lock(state, &agent.harness_ref, &profiles)?;
        require_read_only_review(&lock)?;
        self.session_ready(state, &agent, &workflow.steps[0])?;
        let key = policy_key(project, DIAGNOSIS);
        let stored = one(self.store.as_ref(), "governance", &key)?;
        let policy: ImprovementPolicy = serde_json::from_value(json!({
            "enabled":true, "policy_id":DIAGNOSIS,
            "matching":{"sources":["finding"]},
            "baseline_ref":selected.data["workflow_ref"].as_str().unwrap_or(DIAGNOSIS_WORKFLOW), "selection_ref":selected.id,
            "proposer_ref":diagnoser, "proposal_workflow_ref":DIAGNOSIS_WORKFLOW,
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
        let fingerprint =
            configuration_hash(&(&key, row.revision, &selected.id, &policy.proposer_ref));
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
        let mut bundle = self.finding_evidence(project, &found.data)?;
        bundle["others"] = self.other_findings(project, id)?;
        let origin = json!({"kind":"finding","finding_id":id,"bundle":bundle});
        let identity = configuration_hash(&(id, found.row.revision));
        let (change, guards) = self.improvement_request(policy, &identity, &origin, id, id)?;
        let mut data = found.data.clone();
        data.as_object_mut().unwrap().remove("blocked");
        data["status"] = json!("diagnosing");
        data["diagnosis_agent_ref"] = json!(policy.1.proposer_ref);
        data["selection_ref"] = json!(policy.1.selection_ref);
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
        let mut reads = vec![version(&request)];
        let mut changes = vec![];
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
                let said: Judgement = serde_json::from_value(judged["judgement"].clone())
                    .map_err(|e| err("invalid_output", e.to_string()))?;
                let members = self.linked_members(
                    project,
                    &found.row.resource.id,
                    &mut data,
                    &facts["origin"]["bundle"]["others"],
                    &said.links,
                    &said.corrections,
                )?;
                self.member_changes(project, members, &mut reads, &mut changes)?;
            }
            Some("blocked") => {
                let changed = matches!(
                    facts["reason_code"].as_str(),
                    Some("policy_changed" | "selection_changed")
                );
                // The container or the model never got the question: nothing was judged yet.
                let unasked = facts["execution_error"]["effect"] == "not_applied";
                let again = (facts["reason_code"] == "invalid_evidence" || unasked)
                    && data["attempts"].as_u64().unwrap_or(ATTEMPTS) < ATTEMPTS;
                data["blocked"] = json!({"code":facts.get("execution_error").map_or(&facts["reason_code"],|error|&error["code"]),
                        "reason":facts["reason"],"execution":facts["execution_error"],"at":now()});
                data["status"] = json!(if changed || again {
                    "observing"
                } else {
                    "undiagnosed"
                });
            }
            _ => return Ok(()),
        }
        self.save_finding(project, &found.row, data, reads, changes)
    }

    /// An operator judges a finding or sends it back to the diagnosis. A repair step takes
    /// the whole cause with it, so the members that change are returned as well.
    pub(super) fn decided_finding(
        &self,
        project: &str,
        row: &ResourceSnapshot,
        decision: FindingDecision,
        operator: &Value,
    ) -> Result<(Value, Vec<links::Member>)> {
        let stored = restored(self, row)?;
        require(
            stored.r#type == FINDING && stored.scope == Scope::project(project),
            "发现的问题不属于当前项目",
        )?;
        let mut data = stored.data;
        let mut members = vec![];
        require(data["status"] != "diagnosing", "诊断正在进行，请等它结束")?;
        match decision {
            FindingDecision::Learn(_) => unreachable!("kept with its lesson"),
            FindingDecision::Repair(RepairStep::Deployed { .. })
                if data["repair"]["by"]["kind"] == "project_policy"
                    && !data["repair"]["delivered"].is_object() =>
            {
                return Err(err(
                    "conflict",
                    "自动修复必须核对原请求的采用、使用和反馈回执",
                ));
            }
            FindingDecision::Repair(step @ RepairStep::HandOver { .. }) => {
                repair::decided(&mut data, step, operator)?;
                members = self.joined_members(project, &data)?;
            }
            FindingDecision::Repair(step @ RepairStep::Deployed { .. })
                if repair::correctable(&data) =>
            {
                // One correction serves the whole cause.
                members = self.same_cause(project, &data)?;
                members.retain(|member| repair::correctable(&member.data));
                for member in &mut members {
                    repair::decided(&mut member.data, step.clone(), operator)?;
                }
                repair::decided(&mut data, step, operator)?;
            }
            FindingDecision::Repair(step) => {
                members = self.repaired_members(project, &data)?;
                for member in &mut members {
                    // One that is in use already is not put into use a second time.
                    if matches!(step, RepairStep::Close { .. } | RepairStep::Return { .. })
                        || member.data["status"] == "repairing"
                    {
                        repair::decided(&mut member.data, step.clone(), operator)?;
                    }
                }
                repair::decided(&mut data, step, operator)?;
            }
            _ if matches!(
                data["status"].as_str(),
                Some("repairing" | "repair_blocked" | "watching")
            ) =>
            {
                return Err(err("conflict", "问题已关联修复请求，先结束观察再改判断"));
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
                // Another conclusion is no longer the one its links and corrections rest on.
                if data["category"] != json!(category) || data["disposition"] != json!(disposition)
                {
                    members = self.detached(project, &row.resource.id, &mut data)?;
                }
                repair::set_aside(&mut data);
                data["category"] = json!(category);
                data["disposition"] = json!(disposition);
                data["cause"] = json!(reason);
                data["judged"] = json!({"by":"operator","at":now(),"operator":operator});
                data.as_object_mut().expect("finding").remove("corrected");
                data["status"] = json!(if disposition == Disposition::None {
                    "ignored"
                } else {
                    "classified"
                });
            }
            FindingDecision::Diagnose => {
                members = self.detached(project, &row.resource.id, &mut data)?;
                repair::set_aside(&mut data);
                let object = data.as_object_mut().expect("finding");
                for key in ["judged", "blocked", "attempts"] {
                    object.remove(key);
                }
                data["status"] = json!("observing");
            }
        }
        Ok((data, members))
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
        links::check(
            &bundle["others"],
            judgement.category,
            judgement.disposition,
            &judgement.links,
            &judgement.corrections,
        )?;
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
    fn background_diagnosis_bounds_wait_without_changing_saved_projects() {
        let old: RsiPreferences =
            serde_json::from_value(json!({"provide":true,"receive":true})).unwrap();
        let new = RsiPreferences::new_project();
        assert!(!old.background_diagnosis);
        assert!(new.background_diagnosis);
        assert!(json!(old).get("background_diagnosis").is_none());
        let once = json!({"first":1,"last":1});
        let repeating = json!({"first":1,"last":2*QUIET_MS});
        for background in [false, true] {
            assert!(!diagnosis_due(&once, QUIET_MS, background));
            assert!(diagnosis_due(&once, QUIET_MS + 1, background));
            assert!(!diagnosis_due(&repeating, 2 * QUIET_MS, background));
            assert_eq!(
                diagnosis_due(&repeating, 2 * QUIET_MS + 1, background),
                background
            );
            assert!(!diagnosis_due(
                &json!({"first":0,"last":4*QUIET_MS}),
                3 * QUIET_MS,
                background
            ));
        }
    }
    #[test]
    fn a_project_without_the_built_in_diagnosis_waits_for_it() {
        let mut complete = ProjectState::default();
        for reference in [DIAGNOSTIC_ROLE, DIAGNOSIS_WORKFLOW]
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
        for missing in [DIAGNOSTIC_ROLE, DIAGNOSIS_WORKFLOW, DIAGNOSIS_SKILLS[0]] {
            let mut older = complete.clone();
            older.governance.retain(|row| row.id != missing);
            assert!(!supplied(&older), "{missing}");
        }
    }
}
