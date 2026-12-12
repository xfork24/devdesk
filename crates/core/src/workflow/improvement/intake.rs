//! Admission of project-scoped workflow improvement requests from committed evidence.
use crate::{
    concurrency::*,
    governance::{record, reference, update_record},
    material_commands::stable_object_id,
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::version,
    *,
};
use std::collections::BTreeMap;

#[path = "adoption.rs"]
mod adoption;
#[path = "driving.rs"]
mod driving;
#[path = "platform.rs"]
mod platform;
#[path = "release.rs"]
mod release;
#[path = "skill.rs"]
mod skill;
use platform::PlatformTarget;

const POLICY: &str = "workflow_improvement_policy";
const REQUEST: &str = "workflow_improvement_request";

pub(crate) fn discussion_request_id(turn: &str) -> String {
    format!("{REQUEST}:{turn}")
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImprovementPolicy {
    enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delegation: Option<Value>,
    baseline_ref: Id,
    #[serde(default)]
    selection_ref: Option<Id>,
    proposer_ref: Id,
    proposal_workflow_ref: Id,
    required_skill_refs: Vec<Id>,
    failure_step: String,
    failure_code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skill: Option<SkillTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    platform: Option<PlatformTarget>,
    #[serde(default)]
    editable_fields: BTreeMap<String, Vec<Value>>,
    feedback_workflow_ref: Id,
    verification_cases: Vec<ImprovementVerificationCase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    evaluation: Option<EvaluationPlan>,
    max_attempts: u64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SkillTarget {
    /// The project role may delegate proposals to a narrower Agent of the same role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent_ref: Option<Id>,
    skill_ref: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    evaluation_workflow_ref: Option<Id>,
    evaluation_step: String,
    evaluation_port: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    failure_evidence_step: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    failure_evidence_port: String,
}

// Share only the frozen consumer's declared wiring with the proposer.
// Constants, independent checks, samples and runtime values stay private.
fn handoff_sources(step: &StepDefinition) -> BTreeMap<&str, &PortSource> {
    let StepExecutor::Tool { arguments, .. } = &step.executor else {
        return BTreeMap::new();
    };
    arguments
        .iter()
        .filter_map(|(key, binding)| match binding {
            InputBinding::Source { source } if source.step != "$input" => {
                Some((key.as_str(), source))
            }
            _ => None,
        })
        .collect()
}

impl ImprovementPolicy {
    fn verification_digest(&self) -> String {
        // Hash the frozen JSON representation shared with audit readers.
        configuration_hash(&json!({"cases":self.verification_cases,"evaluation":self.evaluation}))
    }

    fn asset(&self) -> ImprovementAsset {
        if self.platform.is_some() {
            ImprovementAsset::Platform
        } else if self.skill.is_some() {
            ImprovementAsset::Skill
        } else {
            ImprovementAsset::Workflow
        }
    }

    fn manager(&self) -> &Value {
        &self.delegation.as_ref().unwrap_or(&Value::Null)["manager"]
    }

    fn require_improvement_capability(&self, catalog: &ProjectState) -> Result<()> {
        let proposer = catalog.resolve_agent(&self.proposer_ref)?;
        let reference = proposer
            .capability_ref
            .as_deref()
            .ok_or_else(|| err("configuration_required", "提案 Agent 缺少 Capability"))?;
        let capability = catalog.configuration(reference)?;
        require(
            improvement_capability(&capability.data)?
                .is_some_and(|descriptor| descriptor.targets.contains(&self.asset())),
            "提案 Agent 须绑定支持本类资产的自我改进 Capability",
        )
    }

    fn validate(&self, engine: &Engine, catalog: &ProjectState, scope: &Scope) -> Result<()> {
        let base = reference(catalog, &self.baseline_ref, "workflow", scope)?;
        require(
            !self.failure_code.is_empty()
                && base.data["steps"]
                    .as_array()
                    .is_some_and(|steps| steps.iter().any(|step| step["key"] == self.failure_step)),
            "改进策略必须绑定确切的基线步骤和失败代码",
        )?;
        require(
            self.platform.is_none() || self.skill.is_none(),
            "一次改进只选择一种资产",
        )?;
        if self.skill.is_none() && self.platform.is_none() {
            require(
            !self.editable_fields.is_empty()
                && self.editable_fields.len() <= 8
                && self.editable_fields.iter().all(|(path, choices)| {
                    let tokens = path.split('/').collect::<Vec<_>>();
                    matches!(tokens.as_slice(), ["", "steps", index, "executor", "arguments", port, ..]
                        if index.parse::<usize>().is_ok() && !port.is_empty())
                        && base.data.pointer(path).is_some()
                        && !choices.is_empty()
                        && choices.len() <= 4
                        && choices.iter().all(|choice| choice.to_string().len() <= 4096)
                }),
                "改进策略只能列出基线中已有的工具参数和有限候选值",
            )?;
        } else {
            require(self.editable_fields.is_empty(), "一次改进只选择一种资产")?;
        }
        reference(catalog, &self.proposer_ref, "agent", scope)?;
        let proposer = catalog.resolve_agent(&self.proposer_ref)?;
        crate::governance::validate_composition(catalog, &proposer, scope)?;
        if let Some(target) = &self.skill {
            let subject = catalog.resolve_agent(self.skill_agent())?;
            require(
                subject.role_ref == proposer.role_ref,
                "被改进的岗位与提案 Agent 必须属于同一 Role",
            )?;
            target.validate(catalog, scope, base, &subject)?;
            if target.evaluation_workflow_ref.is_some() {
                require(
                    self.evaluation.is_some(),
                    "独立岗位验收需要配对评价与独立评审",
                )?;
            }
            if target.failure_evidence_step.is_empty() {
                require(
                    self.verification_cases.iter().all(|case| {
                        case.checks.iter().any(|c| {
                            c.step == target.evaluation_step && c.port == target.evaluation_port
                        })
                    }),
                    "每个用例必须逐项核对受评岗位的封存产物",
                )?;
            }
            require(
                self.verification_cases
                    .first()
                    .and_then(|case| case.baseline_passes)
                    == Some(false)
                    && self
                        .verification_cases
                        .iter()
                        .all(|case| case.baseline_passes.is_some()),
                "Skill 试点须先比对当前方法，并重现原失败",
            )?;
        }
        require(
            !self.required_skill_refs.is_empty()
                && self
                    .required_skill_refs
                    .iter()
                    .all(|reference| proposer.skills.contains(reference)),
            "提案 Agent 缺少项目要求的改进 Skill",
        )?;
        let proposal = reference(catalog, &self.proposal_workflow_ref, "workflow", scope)?;
        let feedback = reference(catalog, &self.feedback_workflow_ref, "workflow", scope)?;
        require(
            [proposal, feedback].iter().all(|workflow| {
                workflow.id != self.baseline_ref
                    && workflow.data["steps"].as_array().is_some_and(|steps| {
                        steps.iter().any(|step| {
                            step["executor"]["type"] == "agent"
                                && step["executor"]["role_ref"].as_str()
                                    == proposer.role_ref.as_deref()
                        })
                    })
            }),
            "改进流程必须独立并包含提案 Agent 的 Role",
        )?;
        if let Some(platform) = &self.platform {
            platform.validate(catalog, scope, proposal)?;
            require(self.max_attempts == 1, "平台委托仅允许一次正式交付")?;
            if let Some(grant) = &platform.release {
                grant.validate(engine)?;
                require(self.evaluation.is_some(), "发布委托需要独立配对评价")?;
            } else {
                return require(
                    self.verification_cases.is_empty() && self.evaluation.is_none(),
                    "未委托发布时只保留正式交付回执",
                );
            }
        }
        if let Some(rule) = &self.evaluation {
            rule.validate(&self.verification_cases)?;
            self.validate_reviewer(catalog, scope, rule)?;
            let hidden: Vec<_> = self
                .verification_cases
                .iter()
                .filter(|case| case.class == Some(EvaluationClass::Holdout))
                .map(|case| ResourceKey::new("governance", exposure_key(scope, case)))
                .collect();
            let markers = engine.store.read_resources(&hidden)?;
            require(
                markers.len() == hidden.len()
                    && markers.iter().all(|m| m.revision == 0 && m.value.is_none()),
                "该留出输入已暴露，须转为回归并补充新任务",
            )?;
            return require(
                (1..=3).contains(&self.max_attempts),
                "提案尝试预算应为 1 至 3",
            );
        }
        require(
            (1..=3).contains(&self.max_attempts)
                && (2..=4).contains(&self.verification_cases.len())
                && self
                    .verification_cases
                    .first()
                    .is_some_and(|case| case.key == "original")
                && self
                    .verification_cases
                    .iter()
                    .any(|case| case.key == "holdout")
                && self
                    .verification_cases
                    .iter()
                    .map(|case| &case.key)
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == self.verification_cases.len()
                && self
                    .verification_cases
                    .iter()
                    .all(|case| !case.checks.is_empty() && case.checks.len() <= 8),
            "验收策略需要固定原问题、保留任务及各自的产物断言",
        )
    }
}

fn exposure_key(scope: &Scope, case: &ImprovementVerificationCase) -> Id {
    format!(
        "improvement_exposed:{}",
        configuration_hash(&(scope, &case.inputs))
    )
}

pub(crate) struct ImprovementLaunch {
    pub selected: ResourceSnapshot,
    pub policy: ResourceSnapshot,
    pub request: ConfigurationRecord,
    pub workflow_ref: Id,
    pub run: ImprovementRun,
}

// Check the project defaults at admission and recheck the actual compiled lock at launch.
fn require_read_only_review(lock: &VersionedPermissionLock) -> Result<()> {
    require(
        profile_pair_workspace_access(&lock.harness.profile, &lock.sandbox.profile)
            .0
            .is_empty(),
        "独立评审必须冻结只读运行权限",
    )
}

impl ImprovementLaunch {
    pub(crate) fn seal_evaluation(
        &self,
        engine: &Engine,
        commit: &mut WorkflowCommit<'_>,
        row: &mut ConfigurationRecord,
        plan: &ConfiguredWorkflowPlan,
    ) -> Result<()> {
        if !matches!(
            self.run,
            ImprovementRun::Baseline | ImprovementRun::Verification | ImprovementRun::Review
        ) {
            return Ok(());
        }
        row.refs
            .insert("improvement_evaluation".into(), json!(self.request.id));
        row.content_hash = content_digest(&row.refs, &row.data);
        // The compiled lock includes inherited project permissions. A step declaring
        // no writes can still receive a writable session through those defaults.
        if self.run == ImprovementRun::Review {
            let lock = plan
                .permission_locks
                .get(&format!("{}:review", self.workflow_ref))
                .ok_or_else(|| err("permission_denied", "独立评审缺少冻结权限"))?;
            return require_read_only_review(lock);
        }
        let policy = ImprovementPolicy::deserialize(&self.request.data["policy"])
            .map_err(|e| err("storage", e.to_string()))?;
        let Some(rule) = policy.evaluation else {
            return Ok(());
        };
        let ordinal = ["baseline_verification", "verification"]
            .iter()
            .map(|key| self.request.data[key].as_array().map_or(0, Vec::len))
            .sum();
        let (index, _) = rule.slot(ordinal);
        if let Some(case) = policy.verification_cases.get(index)
            && ordinal % (rule.repetitions * 2) == 0
        {
            let digest = configuration_hash(&case.inputs);
            let key = exposure_key(&self.request.scope, case);
            let stored = one(engine.store.as_ref(), "governance", &key)?;
            if stored.revision != 0 || stored.value.is_some() {
                return require(
                    case.class != Some(EvaluationClass::Holdout),
                    "该留出输入已暴露，须转为回归并补充新任务",
                );
            }
            let mut marker = record(
                "improvement_exposed",
                self.request.id.clone(),
                self.request.scope.clone(),
                "已评价输入".into(),
                1,
                None,
                json!({"input_digest":digest,"case_digest":configuration_hash(case),"run_id":row.id}),
                true,
            );
            marker.id = key;
            commit.insert_record(&marker)?;
        }
        Ok(())
    }
    pub(crate) fn admitted(self, root: &str, command: &str) -> Result<ConfigurationRecord> {
        let mut data = self.request.data.clone();
        data[self.run.field()] = json!(root);
        driving::transition(
            &self.request,
            &self.selected,
            &self.policy,
            ImprovementEvent::Launch(self.run),
            data,
            command,
        )
    }
}

fn policy_key(project: &str, policy: &str) -> String {
    format!("{POLICY}:{project}:{policy}")
}

impl Engine {
    fn improvement_policy(
        &self,
        project: &str,
    ) -> Result<Option<(ResourceSnapshot, ImprovementPolicy)>> {
        let row = one(
            self.store.as_ref(),
            "governance",
            &policy_key(project, DEFAULT_IMPROVEMENT_POLICY),
        )?;
        let Some(_) = row.value else { return Ok(None) };
        let source = restored(self, &row)?;
        require(
            source.r#type == POLICY && source.scope == Scope::project(project),
            "改进策略不属于当前项目",
        )?;
        let policy: ImprovementPolicy = source.decode()?;
        Ok(policy.enabled.then_some((row, policy)))
    }

    pub(crate) fn configure_workflow_improvement(
        &self,
        command: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        require(
            context.operator_identity().is_some() && command.payload.get("delegation").is_none(),
            "改进委托只能来自已认证的项目操作员",
        )?;
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "需要项目"))?;
        context.require_project(&project)?;
        require(
            command.target.as_deref() == Some(&project),
            "改进策略目标必须是当前项目",
        )?;
        if let Some(receipt) = self.store.replay_commit(&command.command_id, fingerprint)? {
            return Ok(receipt.result);
        }
        let key = policy_key(&project, DEFAULT_IMPROVEMENT_POLICY);
        let selected = one(self.store.as_ref(), "governance", &key)?;
        if command.expected_revision != Some(selected.revision) {
            return Err(err("revision_conflict", "项目改进策略已变化"));
        }
        let mut policy: ImprovementPolicy = serde_json::from_value(command.payload.clone())
            .map_err(|error| err("invalid_params", error.to_string()))?;
        policy.delegation = Some(json!({
            "project_id":project, "delegator":context.operator_identity(),
            "configured_revision":selected.revision+1,
            "command_context": format!("command-context:{}",configuration_hash(&command.command_id)),
            "request_digest":command_fingerprint("workflow.improvement.configure",command),
        }));
        let snapshot = self.store.configuration_snapshot()?;
        let scope = Scope::project(&project);
        if policy.enabled {
            let current = adoption::current(&snapshot.state, &project)?;
            let effective = adoption::effective(&snapshot.state, current, &policy.baseline_ref)?;
            policy.validate(self, &effective, &scope)?;
            policy.require_improvement_capability(&snapshot.state)?;
            if policy.asset() == ImprovementAsset::Workflow
                && let Ok(role) = crate::configuration::workflow_orchestration_role(
                    &effective,
                    effective.configuration(&policy.baseline_ref)?,
                    current.data["orchestrator_role_ref"].as_str(),
                )
                && effective
                    .resolve_agent(&policy.proposer_ref)?
                    .role_ref
                    .as_ref()
                    == Some(&role.id)
                && let Some(agent) = current.data["role_agent_bindings"][&role.id].as_str()
            {
                policy.delegation.as_mut().expect("operator grant")["manager"] = json!({
                    "role_ref":role.id,"agent_ref":agent,
                    "runtime":current.data["role_runtime_bindings"][&role.id],
                });
            }
            if let Some(target) = &mut policy.platform {
                target.package_digest = None;
                target.package_digest = Some(target.binding(self, &project)?.digest);
            }
            policy.selection_ref = Some(current.id.clone());
            policy.require_skill_binding(&snapshot.state, current, policy.skill_agent())?;
        }
        let mut row = if selected.value.is_some() {
            let mut row = restored(self, &selected)?;
            update_record(&mut row, json!(policy));
            row
        } else {
            record(
                POLICY,
                DEFAULT_IMPROVEMENT_POLICY.into(),
                scope,
                "Workflow improvement policy".into(),
                1,
                None,
                json!(policy),
                false,
            )
        };
        row.id = key;
        let provenance = context.prepare_record("workflow.improvement.configure", command);
        Ok(self
            .store
            .commit_changes(&PreparedChangeSet {
                command_id: command.command_id.clone(),
                fingerprint: fingerprint.into(),
                read_set: ReadSet::new(vec![
                    version(&selected),
                    ResourceVersion {
                        resource: ResourceKey::new("catalog_clock", "configuration"),
                        revision: snapshot.revision,
                    },
                    ResourceVersion {
                        resource: provenance.resource.clone(),
                        revision: 0,
                    },
                ])?,
                changes: vec![
                    ResourceChange {
                        resource: selected.resource.clone(),
                        value: row.to_storage(),
                    },
                    provenance,
                ],
                result: json!({"policy_id":row.definition_id, "policy": row.data, "revision": selected.revision + 1}),
                time: now() as i64,
            })?
            .result)
    }

    pub(crate) fn query_workflow_improvement(&self, params: &Value) -> Result<Value> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "需要项目"))?;
        if let Some(view) = params.get("view") {
            let id = text(params, "id")?;
            if view == "rollback_preview" {
                return self.rollback_preview(&project, &id);
            }
            require(view == "adoption_preview", "未知采用视图")?;
        }
        let (kind, key) = if let Some(id) = params["id"].as_str() {
            (REQUEST, id.to_owned())
        } else {
            (POLICY, policy_key(&project, DEFAULT_IMPROVEMENT_POLICY))
        };
        let row = one(self.store.as_ref(), "governance", &key)?;
        if row.value.is_none() {
            return Ok(json!({"revision": 0}));
        }
        let source = restored(self, &row)?;
        require(
            source.r#type == kind && source.scope == Scope::project(&project),
            "改进记录不属于当前项目",
        )?;
        if params["view"] == "adoption_preview" {
            require(
                source.data["adoption_preview"].is_object(),
                "当前请求尚无完成验证的采用预演",
            )?;
            return Ok(source.data["adoption_preview"].clone());
        }
        let mut result = json!({"id": source.id, "revision": row.revision, "data": source.data});
        if kind == REQUEST && source.data["adoption"].is_object() {
            let rollback = one(
                self.store.as_ref(),
                "governance",
                &adoption::fact_id("rollback", &key),
            )?;
            if rollback.value.is_some() {
                result["rollback"] = restored(self, &rollback)?.data;
            }
        }
        if kind == REQUEST && source.data["release"].is_object() {
            let row = one(
                self.store.as_ref(),
                "governance",
                &adoption::fact_id("restore", &key),
            )?;
            if row.value.is_some() {
                let active = restored(self, &row)?;
                require(
                    active.scope == source.scope
                        && active.r#type == release::RESTORE
                        && active.data["request_id"] == key,
                    "切回记录与当前请求不匹配",
                )?;
                result["restore"] = json!({"revision":row.revision,"data":active.data});
            }
        }
        if kind == POLICY {
            result["policy_id"] = json!(source.definition_id);
        }
        Ok(result)
    }

    fn improvement_request(
        &self,
        policy: &(ResourceSnapshot, ImprovementPolicy),
        identity: &str,
        origin: Value,
    ) -> Result<(ResourceChange, [ResourceVersion; 2])> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "需要项目"))?;
        let id = format!("{REQUEST}:{identity}");
        let mut data = json!({"rounds":[], "policy":policy.1, "origin":origin,
            "policy_ref": policy.0.resource.id, "granted_policy_revision": policy.0.revision,
            "verification_digest":policy.1.verification_digest()});
        let status = if policy.1.release().is_some() {
            data["release"] =
                json!({"events":[],"origin_digest":configuration_hash(&data["origin"])});
            release::arm(&mut data, &id, "assess");
            ImprovementStatus::AwaitingRelease
        } else {
            ImprovementStatus::Pending
        };
        driving::project_state(
            &mut data,
            &ImprovementRequest {
                policy_id: DEFAULT_IMPROVEMENT_POLICY.into(),
                policy_revision: policy.0.revision,
                status,
                attempt: 1,
                reason_code: None,
                asset: policy.1.asset(),
            },
        );
        let mut row = record(
            REQUEST,
            project.clone(),
            Scope::project(&project),
            "Workflow improvement request".into(),
            1,
            None,
            data,
            false,
        );
        row.id = id;
        let key = ResourceKey::new("governance", &row.id);
        Ok((
            ResourceChange {
                resource: key.clone(),
                value: self.store.encode_runtime_record(&row)?,
            },
            [
                version(&policy.0),
                ResourceVersion {
                    resource: key,
                    revision: 0,
                },
            ],
        ))
    }

    pub(crate) fn prepare_improvement_feedback(
        &self,
        command: &Command,
        session: &Session,
        references: &Value,
    ) -> Result<(ResourceChange, [ResourceVersion; 2])> {
        let project = session
            .project_id
            .as_deref()
            .ok_or_else(|| err("project_required", "需要项目"))?;
        let policy = self
            .improvement_policy(project)?
            .ok_or_else(|| err("configuration_required", "项目尚未启用工作流改进"))?;
        let agent = session
            .runtime_binding
            .as_ref()
            .and_then(|binding| binding.agent_configuration.as_ref())
            .ok_or_else(|| err("configuration_required", "对话缺少冻结 Agent"))?;
        require(
            (agent.agent_revision_id == policy.1.proposer_ref
                || agent.agent_revision_id == policy.1.skill_agent()
                || policy.1.manager()["agent_ref"] == agent.agent_revision_id)
                && session.scope != Some(SessionScope::Global),
            "请选择项目配置的改进 Agent",
        )?;
        let refs = references
            .as_array()
            .filter(|rows| !rows.is_empty() && rows.len() <= 5)
            .ok_or_else(|| err("invalid_params", "请引用一到五条 Agent 经验"))?;
        let reader = self
            .context_reader
            .as_ref()
            .ok_or_else(|| err("unsupported", "未装配经验读取"))?;
        let catalog = self.store.configuration_snapshot()?;
        let proposer = catalog.state.resolve_agent(&agent.agent_revision_id)?;
        let mut evidence = Vec::new();
        for reference in refs {
            require(
                reference["source_project_id"] == project,
                "改进反馈需要当前项目的经验引用",
            )?;
            let fact = reader.role_experience_reference(
                project,
                &proposer.role,
                &text(reference, "snapshot_id")?,
            )?;
            require(
                fact["integrity"] == "verified" && fact["content_digest"].is_string(),
                "经验引用未能核验",
            )?;
            evidence.push(json!({"reference":reference, "entry":fact["entry"], "digest":fact["content_digest"]}));
        }
        let turn = stable_object_id(
            self.store.as_ref(),
            &command.command_id,
            "conversation-turn",
        )?;
        self.improvement_request(
            &policy,
            &turn,
            json!({"kind":"discussion", "session_id":session.id, "turn_id":turn, "agent_ref":agent.agent_revision_id,
            "manager":policy.1.manager(), "input":text(&command.payload,"input")?, "experience":evidence}),
        )
    }

    pub(crate) fn prepare_improvement_failure(
        &self,
        root: &WorkflowHeaderFacts,
        steps: &[&Value],
        commit: &mut WorkflowCommit<'_>,
    ) -> Result<()> {
        let Some(policy) = self.improvement_policy(&root.instance.project_id)? else {
            return Ok(());
        };
        if root.record.refs.contains_key("improvement_evaluation")
            || root.instance.workflow_ref != policy.1.baseline_ref
        {
            return Ok(());
        }
        for step in steps
            .iter()
            .filter(|step| step["step"] == policy.1.failure_step && step["status"] == "failed")
        {
            let step: StepExecution =
                serde_json::from_value(self.store.restore_runtime_value(step)?)
                    .map_err(|error| err("storage", error.to_string()))?;
            let Some(failure) = &step.failure else {
                continue;
            };
            if step.step != policy.1.failure_step
                || step.status != StepExecutionStatus::Failed
                || failure.code != policy.1.failure_code
                || failure.effect != ExecutionFailureEffect::NotApplied
            {
                continue;
            }
            let mut origin = json!({"kind":"workflow_failure",
                "workflow_ref": root.instance.workflow_ref, "instance_id":root.record.id,
                "plan_revision_id":step.plan_revision_id, "execution_id":step.id, "input_digest":step.input_digest,
                "owner_id":root.instance.owner_id,"work_configuration_ref":root.instance.plan.work_configuration_ref,
                "failure":failure, "step":step.step});
            if let Some(role) = policy.1.manager()["role_ref"].as_str() {
                // A pre-existing work selection can bind a different Agent of this role.
                let Some(agent) = root.instance.role_agent_bindings.get(role) else {
                    continue;
                };
                origin["manager"] = json!({"role_ref":role, "agent_ref":agent,
                    "runtime":root.instance.plan.role_runtime_bindings.get(role)});
            }
            if let Some(target) = &policy.1.skill {
                let Some((evidence, reads)) =
                    target.failure_evidence(self, root, policy.1.skill_agent())?
                else {
                    continue;
                };
                origin["agent_ref"] = json!(policy.1.skill_agent());
                origin["test_evidence"] = evidence;
                commit.witness(reads.versions().iter().cloned())?;
            }
            let (change, guards) = self.improvement_request(&policy, &step.id, origin)?;
            if one(self.store.as_ref(), "governance", &change.resource.id)?
                .value
                .is_some()
            {
                continue;
            }
            commit.witness(guards)?;
            commit.change(change)?;
        }
        Ok(())
    }

    fn start_improvement_proposal(
        &self,
        selected: ResourceSnapshot,
        request: ConfigurationRecord,
        policy_row: ResourceSnapshot,
        policy: ImprovementPolicy,
    ) -> Result<()> {
        let project = request
            .scope
            .project_id()
            .ok_or_else(|| err("storage", "改进请求缺少项目"))?
            .to_owned();
        let active = one(self.store.as_ref(), "workflow_active_owner", &project)?;
        if active
            .value
            .as_ref()
            .is_none_or(|value| value["active"] != false)
        {
            return Ok(());
        }
        let snapshot = self.store.configuration_snapshot()?;
        let selected_project = adoption::current(&snapshot.state, &project)?;
        let effective =
            adoption::effective(&snapshot.state, selected_project, &policy.baseline_ref)?;
        policy.validate(self, &effective, &Scope::project(&project))?;
        let base = effective.configuration(&policy.baseline_ref)?;
        let fields = policy
            .editable_fields
            .iter()
            .map(|(path, allowed)| {
                (
                    path.clone(),
                    json!({"current":base.data.pointer(path),"allowed":allowed}),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        let proposer = snapshot.state.resolve_agent(&policy.proposer_ref)?;
        let role = proposer
            .role_ref
            .ok_or_else(|| err("configuration_required", "提案 Agent 缺少 Role"))?;
        let owner = crate::work_owners::WorkOwnerFacts::read(self.store.as_ref(), &project)?;
        let mut bindings = if policy.platform.is_some() {
            crate::standards::project_configuration(&snapshot.state, &project)
                .and_then(|row| row.data["role_agent_bindings"].as_object())
                .cloned()
                .unwrap_or_default()
        } else {
            serde_json::Map::new()
        };
        bindings.insert(role, json!(policy.proposer_ref));
        let mut input = json!({"request_id":request.id, "baseline_ref":policy.baseline_ref,
            "origin":{"trigger":request.data["origin"], "last_feedback":request.data["last_feedback"]}, "editable_fields":fields});
        if policy.asset() == ImprovementAsset::Workflow
            && request.data["origin"]["kind"] == "workflow_failure"
        {
            let doc: WorkflowDefinition = base.decode()?;
            if let Some(step) = doc.steps.iter().find(|s| s.key == policy.failure_step)
                && let StepExecutor::Tool { tool_ref, .. } = &step.executor
            {
                input["origin"]["consumer"] = json!({"step":step.key,"tool_ref":tool_ref,
                    "sources":handoff_sources(step),"outputs":step.outputs});
            }
        }
        if policy.release().is_some() {
            let assessment = &request.data["release"]["assessment"];
            require(
                assessment["route"] == "platform",
                "缺口未经核对，不能登记交付",
            )?;
            input["origin"]["assessment"] = assessment.clone();
        }
        if let Some(target) = &policy.skill {
            let skill = snapshot.state.configuration(&target.skill_ref)?;
            input["baseline_ref"] = json!(skill.id);
            input["skill_body"] = skill.data["body"].clone();
        }
        let command = Command {
            command_id: driving::command_id(
                &request,
                ImprovementEvent::Launch(ImprovementRun::Proposal),
            ),
            target: Some(project.clone()),
            expected_revision: Some(owner.owner.revision),
            payload: json!({
                "workflow_ref":policy.proposal_workflow_ref, "orchestration":{"mode":"rust"},
                "role_agent_bindings":bindings,
                "role_runtime_bindings":{},
                "inputs":{"request":input},
            }),
        };
        self.start_improvement_run(
            &command,
            ImprovementLaunch {
                selected,
                policy: policy_row,
                request,
                workflow_ref: policy.proposal_workflow_ref,
                run: ImprovementRun::Proposal,
            },
        )?;
        Ok(())
    }
}
