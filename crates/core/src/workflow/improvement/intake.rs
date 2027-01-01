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
#[path = "allocation.rs"]
mod allocation;
#[path = "driving.rs"]
mod driving;
pub(crate) use driving::diagnosis::receive_answer;
mod coverage;
mod discovery;
mod evidence;
mod exchanges;
pub(crate) mod experience;
mod handoff;
mod handover;
mod learn;
#[path = "links.rs"]
mod links;
#[path = "matching.rs"]
mod matching;
pub(crate) mod observer;
mod personal;
#[path = "platform.rs"]
mod platform;
mod receiver;
#[path = "release.rs"]
mod release;
mod repair;
mod replay;
mod routing;
mod sampling;
mod sharing;
mod signals;
#[path = "skill.rs"]
mod skill;
mod triage;
use platform::PlatformTarget;

const POLICY: &str = "workflow_improvement_policy";
const REQUEST: &str = "workflow_improvement_request";

#[path = "sources.rs"]
mod sources;
use matching::{Trigger, groups};
use observer::FAULT;
use sources::Admission;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImprovementPolicy {
    enabled: bool,
    #[serde(
        default = "matching::default_id",
        skip_serializing_if = "matching::is_default"
    )]
    policy_id: Id,
    #[serde(default, skip_serializing_if = "matching::Rule::implicit")]
    matching: matching::Rule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delegation: Option<Value>,
    baseline_ref: Id,
    #[serde(default)]
    selection_ref: Option<Id>,
    proposer_ref: Id,
    #[serde(default)]
    proposal_workflow_ref: Id,
    #[serde(default)]
    required_skill_refs: Vec<Id>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    failure_step: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    failure_code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skill: Option<SkillTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    platform: Option<PlatformTarget>,
    #[serde(default)]
    editable_fields: BTreeMap<String, Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    structure: Option<StructuralGrant>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    feedback_workflow_ref: Id,
    #[serde(default)]
    verification_cases: Vec<ImprovementVerificationCase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    evaluation: Option<EvaluationPlan>,
    max_attempts: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    budget: Option<allocation::Budget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diagnosis: Option<driving::diagnosis::Grant>,
    /// A person must accept the prepared adoption before it is published. Personal methods
    /// without `auto_adopt` always need one; this extends the same gate to every asset.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    require_human_decision: bool,
    /// How an eligible, verified candidate reaches the project (see [`AdoptionMode`]).
    #[serde(default, skip_serializing_if = "AdoptionMode::is_auto")]
    adoption_mode: AdoptionMode,
}

/// The adoption gate of one improvement policy. `Human` generalizes the older
/// `require_human_decision` flag (both stay valid; either one asks for a decision).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum AdoptionMode {
    /// Publish as soon as the evaluation is eligible.
    #[default]
    Auto,
    /// Wait for an explicit accept/reject decision on the prepared adoption.
    Human,
    /// Publish automatically, then watch the adopted use and roll back on regression.
    Canary,
}

impl AdoptionMode {
    fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SkillTarget {
    /// The project role may delegate proposals to a narrower Agent of the same role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent_ref: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    personal: Option<personal::PersonalMethod>,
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
    pub(super) fn adoption_mode_is_canary(&self) -> bool {
        self.adoption_mode == AdoptionMode::Canary
    }

    /// Whether adoption waits for an explicit decision instead of publishing as soon as
    /// the evaluation is eligible. New release grants always require a separate
    /// operator decision; older frozen requests keep their original contract.
    fn requires_human_decision(&self) -> bool {
        (self.platform.is_none() || self.release().is_some())
            && (self.require_human_decision
                || self.adoption_mode == AdoptionMode::Human
                || self.personal().is_some_and(|v| !v.auto_adopt))
    }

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

    fn require_improvement_capability(&self, catalog: &ProjectState, actor: &str) -> Result<()> {
        let proposer = catalog.resolve_agent(actor)?;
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

    /// The assets this policy needs to run an improvement (recursion rule 2).
    fn closure(&self) -> PolicyClosure {
        let evaluation = self.evaluation.as_ref();
        PolicyClosure::of(
            [
                self.proposal_workflow_ref.as_str(),
                self.feedback_workflow_ref.as_str(),
                self.proposer_ref.as_str(),
            ]
            .into_iter()
            .chain(evaluation.map(|e| e.reviewer_ref.as_str()))
            .chain(evaluation.map(|e| e.review_workflow_ref.as_str())),
        )
    }

    fn validate(&self, engine: &Engine, catalog: &ProjectState, scope: &Scope) -> Result<()> {
        if let Some(budget) = &self.budget {
            budget.validate()?;
        }
        let base = reference(catalog, &self.baseline_ref, "workflow", scope)?;
        if let Some(grant) = &self.diagnosis {
            return grant.validate(self, catalog, scope);
        }
        check_not_self_referential(&self.baseline_ref, &self.closure())?;
        require(
            !self.matching.accepts_findings() || self.platform.is_some(),
            "只有源码交付策略可以接收转交的问题",
        )?;
        require(
            self.matching.only_findings()
                || !self.failure_code.is_empty()
                    && base.data["steps"].as_array().is_some_and(|steps| {
                        steps.iter().any(|step| step["key"] == self.failure_step)
                    }),
            "改进策略必须绑定确切的基线步骤和失败代码",
        )?;
        require(
            self.platform.is_none() || self.skill.is_none(),
            "一次改进只选择一种资产",
        )?;
        if let Some(grant) = &self.structure {
            require(
                self.skill.is_none()
                    && self.platform.is_none()
                    && self.evaluation.is_some()
                    && self.editable_fields.is_empty()
                    && !grant.optional_steps.contains(&self.failure_step),
                "结构改进需要独立配对评价，不能删除失败步骤或合并其他改进",
            )?;
            grant.validate(&base.decode()?)?;
        } else if self.skill.is_none() && self.platform.is_none() {
            require(
            !self.editable_fields.is_empty()
                && self.editable_fields.len() <= 8
                && self.editable_fields.iter().all(|(path, choices)| {
                    let tokens = path.split('/').collect::<Vec<_>>();
                    matches!(tokens.as_slice(), ["", "steps", index, "executor", "arguments", port, ..]
                        if index.parse::<usize>().is_ok() && !port.is_empty())
                        && base.data.pointer(path).is_some()
                        && !choices.is_empty()
                }),
                "改进策略只能列出基线中已有的工具参数和有限候选值",
            )?;
        } else {
            require(self.editable_fields.is_empty(), "一次改进只选择一种资产")?;
        }
        reference(catalog, &self.proposer_ref, "agent", scope)?;
        let proposer = self.proposal_binding(catalog)?;
        crate::governance::validate_composition(catalog, &proposer, scope)?;
        if let Some(target) = &self.skill {
            let subject = catalog.resolve_agent(self.skill_agent())?;
            require(
                subject.role_ref == proposer.role_ref,
                "被改进的岗位与提案 Agent 必须属于同一 Role",
            )?;
            target.validate(catalog, scope, base, &subject)?;
            if self.personal().is_some() || target.evaluation_workflow_ref.is_some() {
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
                (self.collecting()
                    || self
                        .verification_cases
                        .first()
                        .and_then(|case| case.baseline_passes)
                        == Some(false))
                    && self
                        .verification_cases
                        .iter()
                        .all(|case| case.baseline_passes.is_some()),
                "Skill 试点须先比对当前方法，并重现原失败",
            )?;
        }
        require(
            (self.personal().is_some() || !self.required_skill_refs.is_empty())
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
            if self.source_scope() && self.verification_cases.is_empty() {
                self.check_source_scope(engine)?;
                rule.validate_limits()?;
            } else if self.collecting() {
                rule.validate_limits()?;
                self.validate_sampling(catalog)?;
            } else {
                rule.validate(&self.verification_cases)?;
            }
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
    if case.inputs.contains_key("snapshot")
        && let Some(digest) = case.inputs.get("arguments_digest").and_then(Value::as_str)
    {
        return format!(
            "improvement_exposed:{}",
            configuration_hash(&(scope, "handoff", digest))
        );
    }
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
        "独立评审或结构改进必须冻结只读运行权限",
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
        row.refs
            .insert("improvement_request".into(), json!(self.request.id));
        if self.run != ImprovementRun::Use {
            row.refs
                .insert("improvement_evaluation".into(), json!(self.request.id));
        }
        row.content_hash = content_digest(&row.refs, &row.data);
        if self.run == ImprovementRun::Proposal
            && self.request.data["policy"]["diagnosis"].is_object()
        {
            let snapshot = engine.store.configuration_snapshot()?;
            let project = text(&self.request.data["policy"]["delegation"], "project_id")?;
            require(
                self.request.data["policy"]["selection_ref"]
                    == adoption::current(&snapshot.state, &project)?.id,
                "诊断项目选择已变化",
            )?;
            commit.witness([ResourceVersion {
                resource: ResourceKey::new("catalog_clock", "configuration"),
                revision: snapshot.revision,
            }])?;
            let lock = plan
                .permission_locks
                .get(&format!("{}:diagnose", self.workflow_ref))
                .ok_or_else(|| err("permission_denied", "诊断缺少冻结权限"))?;
            return require_read_only_review(lock);
        }
        if !matches!(
            self.run,
            ImprovementRun::Baseline
                | ImprovementRun::Verification
                | ImprovementRun::Recheck
                | ImprovementRun::Review
        ) {
            return Ok(());
        }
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
        if let Some(grant) = &policy.structure {
            let added = self.request.data["structural_impact"]["added"]
                .as_array()
                .ok_or_else(|| err("invalid_workflow", "缺少结构评价影响范围"))?;
            for step in &plan.document.steps {
                if grant.editable_steps.contains(&step.key) || added.iter().any(|k| k == &step.key)
                {
                    let lock = plan
                        .permission_locks
                        .get(&format!("{}:{}", self.workflow_ref, step.key))
                        .ok_or_else(|| err("permission_denied", "结构改进缺少步骤权限锁"))?;
                    require_read_only_review(lock)?;
                }
            }
        }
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
    pub(crate) fn admitted(
        self,
        root: &str,
        command: &str,
        configuration: Option<&ConfigurationRecord>,
    ) -> Result<ConfigurationRecord> {
        let mut data = self.request.data.clone();
        if data["allocation_scope"].is_null() {
            data["allocation_scope"] = json!({"project_id":self.request.scope.project_id(),"request_id":self.request.id,
                "origin_root":data["origin"]["instance_id"],"policy_id":data["policy_id"],"policy_revision":data["policy_revision"]});
        }
        // Observing an already completed owner is not a new delegated run.
        if self.run != ImprovementRun::Use || !data["use_decision_id"].is_string() {
            allocation::admit(&mut data, root, self.run)?;
        }
        data[self.run.field()] = json!(root);
        if self.run == ImprovementRun::Delivery {
            let frozen = configuration.ok_or_else(|| err("storage", "交付缺少冻结配置"))?;
            data["delivery_scheduling"] = json!({
                "mode": frozen.data["orchestration"]["mode"],
                "selection_ref": data["policy"]["selection_ref"],
                "configuration_ref": frozen.id,
                "workflow_ref": frozen.data["workflow_ref"],
                "role_agent_bindings": frozen.data["role_agent_bindings"],
                "instance_id": root
            });
        }
        // A planning submission has its own controller command ID. The RSI
        // transition belongs to the original, reserved coordinator command.
        let original;
        let command =
            if self.run == ImprovementRun::Delivery && data["delivery_planning"].is_object() {
                require(
                    data["delivery_planning"]["instance_id"] == root,
                    "规划实例已变化",
                )?;
                original = driving::command_id(&self.request, ImprovementEvent::Launch(self.run));
                &original
            } else {
                command
            };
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

// The project selection may roll forward, and so may the package an operator confirmed
// again after an upgrade: a delivery under way keeps its own frozen workflow. Whether new
// findings are taken in without asking says nothing about one already taken in. A different
// delegate, grant, expiry, workflow, budget or release recipe always breaks this chain.
// Keeping a floor also prevents a disable/enable cycle from resurrecting old grants.
fn same_delivery_grant(old: &Value, new: &Value) -> bool {
    if !old["platform"].is_object() || old["enabled"] != true || new["enabled"] != true {
        return false;
    }
    let normalize = |raw: &Value| {
        let mut p = raw.clone();
        p["selection_ref"] = Value::Null;
        p["platform"]["package_digest"] = Value::Null;
        if let Some(matching) = p["matching"].as_object_mut() {
            matching.remove("auto_route");
        }
        if let Some(d) = p["delegation"].as_object_mut() {
            for k in [
                "configured_revision",
                "command_context",
                "request_digest",
                "delivery_grant_since",
                "route_since",
            ] {
                d.remove(k);
            }
        }
        p
    };
    normalize(old) == normalize(new)
}

fn delivery_selection_compatible(catalog: &ProjectState, old: &Value, new: &Value) -> bool {
    let selection = |policy: &Value| {
        catalog
            .configuration(policy["selection_ref"].as_str()?)
            .ok()
    };
    let (Some(before), Some(after)) = (selection(old), selection(new)) else {
        return false;
    };
    before.definition_id == after.definition_id
        && before.scope == after.scope
        && [
            "harness_permission_ref",
            "sandbox_permission_ref",
            "sandbox_ref",
            "standard_ref",
            "standard_overrides",
            "workflow_ref",
        ]
        .iter()
        .all(|k| before.data[*k] == after.data[*k])
}

fn effective_policy_revision(data: &Value, policy: &ResourceSnapshot) -> u64 {
    let Some(original) = data["policy_revision"].as_u64() else {
        return policy.revision;
    };
    if original >= policy.revision
        || !data["delivery_execution_id"].is_string()
        || data["policy_ref"] != policy.resource.id
    {
        return policy.revision;
    }
    if let Some(stored) = &policy.value
        && stored["data"]["delegation"]["delivery_grant_since"]
            .as_u64()
            .is_some_and(|floor| floor > 0 && original >= floor)
        && same_delivery_grant(&data["policy"], &stored["data"])
    {
        return original;
    }
    policy.revision
}

fn policy_key(project: &str, policy: &str) -> String {
    format!("{POLICY}:{project}:{policy}")
}

impl Engine {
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
        let mut payload = if command.payload.get("preset").is_some() {
            require(
                command.expected_revision == Some(0) || command.payload["preset"] == "source",
                "首次业务改进授权不能覆盖现有策略",
            )?;
            if command.payload["preset"] == "handoff" {
                self.handoff_approval(&project, &command.payload)?
            } else if command.payload["preset"] == "source" {
                self.source_approval(&project, &command.payload)?
            } else {
                self.business_approval(&project, &command.payload)?
            }
        } else {
            command.payload.clone()
        };
        let suggestion = payload
            .as_object_mut()
            .and_then(|v| v.remove("peer_suggestion"));
        let mut preference_reads = vec![];
        if let Some(method) = payload["skill"]
            .get_mut("personal")
            .and_then(Value::as_object_mut)
            && (!method.contains_key("auto_reflect") || !method.contains_key("auto_adopt"))
        {
            let prefs = self.rsi_experience_view(&project, &json!({}))?;
            preference_reads.push(ResourceVersion {
                resource: ResourceKey::new("governance", format!("rsi_preferences:{project}")),
                revision: prefs["revision"].as_u64().unwrap_or(0),
            });
            for flag in ["auto_reflect", "auto_adopt"] {
                method
                    .entry(flag)
                    .or_insert_with(|| prefs["data"][flag].clone());
            }
        }
        let handoff = payload["structure"] == "@handoff";
        if handoff {
            require(
                command.payload["preset"] == "handoff"
                    && payload["enabled"] == true
                    && payload["proposal_workflow_ref"] == "@kernel"
                    && payload["skill"].is_null()
                    && payload["platform"].is_null()
                    && payload["selection_ref"].is_string(),
                "交接授权须确认当前项目入口及内核独立评审",
            )?;
            payload["structure"] = Value::Null;
        }
        let sample = payload["verification_cases"] == "@business";
        if sample {
            require(
                payload["skill"]["evaluation_workflow_ref"] == "@package"
                    && payload["enabled"] == true
                    && suggestion.is_none(),
                "业务取样须明确授权包内独立验证流程",
            )?;
            payload["verification_cases"] = json!([]);
        }
        let mut policy: ImprovementPolicy = serde_json::from_value(payload)
            .map_err(|error| err("invalid_params", error.to_string()))?;
        matching::valid_id(&policy.policy_id)?;
        require(
            policy.policy_id != triage::DIAGNOSIS,
            "该策略 ID 由平台用于问题诊断，请在经验设置里开启或关闭",
        )?;
        let key = policy_key(&project, &policy.policy_id);
        let selected = one(self.store.as_ref(), "governance", &key)?;
        if command.expected_revision != Some(selected.revision) {
            return Err(err("revision_conflict", "项目改进策略已变化"));
        }
        if command.payload["preset"] == "source" && selected.value.is_some() {
            let previous: ImprovementPolicy = restored(self, &selected)?.decode()?;
            require(
                !previous.enabled && previous.platform.is_some(),
                "请先核对在途请求并撤销旧源码授权",
            )?;
        }
        policy.delegation = Some(json!({
            "project_id":project, "delegator":context.operator_identity(),
            "configured_revision":selected.revision+1,
            "command_context": format!("command-context:{}",configuration_hash(&command.command_id)),
            "request_digest":command_fingerprint("workflow.improvement.configure",command),
        }));
        if sample {
            let target = policy.skill.as_ref().expect("package target");
            policy.failure_step = target.failure_evidence_step.clone();
            policy.failure_code = sampling::FAILURE.into();
            policy.delegation.as_mut().expect("local delegation")["business_sampling"] =
                json!(true);
        }
        if command.payload["preset"] == "source" {
            policy.delegation.as_mut().expect("operator grant")["source_scope"] =
                if command.payload["include_rpc"] == true {
                    json!("handler_rpc_discovery")
                } else {
                    json!("handler_discovery")
                };
        }
        if command.payload["preset"] == "handoff" {
            let d = policy.delegation.as_mut().expect("operator grant");
            d["handoff_sampling"] = json!(true);
            d["business_sampling"] = json!(true);
        }
        let mut suggestion_reads = preference_reads;
        if let Some(link) = suggestion {
            require(
                policy.enabled
                    && policy.evaluation.is_some()
                    && policy.platform.is_none()
                    && policy.diagnosis.is_none(),
                "跨项目建议必须经过接收方本地基线、未见任务和独立评审",
            )?;
            let (frozen, guards) = self.peer_suggestion(&project, &link)?;
            suggestion_reads.extend(guards);
            policy.delegation.as_mut().expect("local delegation")["peer_suggestion"] = frozen;
        }
        let snapshot = self.store.configuration_snapshot()?;
        let scope = Scope::project(&project);
        let mut publication = None;
        if policy.enabled {
            let current = adoption::current(&snapshot.state, &project)?;
            if sample && policy.selection_ref.is_some() {
                require(
                    policy.selection_ref.as_ref() == Some(&current.id),
                    "当前项目岗位选择已改变，请重新核对",
                )?;
            }
            if policy.release().is_some() || handoff {
                policy.require_human_decision = true;
            }
            if handoff {
                require(
                    policy.selection_ref.as_deref() == Some(&current.id),
                    "交接授权的项目选择已改变",
                )?;
                policy.delegation.as_mut().expect("operator grant")["recheck_original"] =
                    json!(true);
            }
            if policy.matching.auto_route {
                require(
                    policy.policy_id == receiver::RECEIVER
                        && policy.platform.is_some()
                        && policy.diagnosis.is_none()
                        && policy.selection_ref.as_deref() == Some(&current.id)
                        && current.data["orchestration"]["mode"] == "agent-auto",
                    "自动转交须确认当前全自动调度项目的源码接收策略",
                )?;
                policy.delegation.as_mut().expect("operator grant")["route_since"] = json!(now());
            }
            if policy.platform.is_some()
                && policy
                    .selection_ref
                    .as_ref()
                    .is_some_and(|expected| expected != &current.id)
            {
                return Err(err(
                    "revision_conflict",
                    "接收项目配置已改变，请重新核对后授权",
                ));
            }
            if policy.skill.as_ref().is_some_and(|s| {
                matches!(
                    s.evaluation_workflow_ref.as_deref(),
                    Some("@package" | "@step")
                )
            }) {
                policy.require_human_decision = true;
                policy.delegation.as_mut().expect("operator grant")["recheck_original"] =
                    json!(true);
            }
            policy.selection_ref = Some(current.id.clone());
            let mut effective =
                adoption::effective(&snapshot.state, current, &policy.baseline_ref)?;
            if handoff {
                let base = effective.configuration(&policy.baseline_ref)?;
                let doc: WorkflowDefinition = base.decode()?;
                policy.structure = Some(StructuralGrant::handoff(&doc, &policy.failure_step)?);
            }
            if let Some(target) = &policy.skill
                && target.personal.is_none()
                && target.evaluation_workflow_ref.as_deref() == Some("@package")
            {
                let id = target.package_trial(
                    &snapshot,
                    &effective,
                    &scope,
                    effective.configuration(&policy.baseline_ref)?,
                    &effective.resolve_agent(policy.skill_agent())?,
                )?;
                policy
                    .skill
                    .as_mut()
                    .expect("skill target")
                    .evaluation_workflow_ref = Some(id);
            }
            publication = self.prepare_improvement_contracts(
                &mut policy,
                &project,
                &snapshot,
                &selected,
                &mut effective,
            )?;
            policy.validate(self, &effective, &scope)?;
            if policy.personal().is_none() {
                policy.require_improvement_capability(&snapshot.state, &policy.proposer_ref)?;
            }
            let actor = snapshot.state.resolve_agent(&policy.proposer_ref)?;
            policy.matching.validate(actor.role_ref.as_deref())?;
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
            require(
                !policy.matching.accept_handoff
                    || (policy.diagnosis.is_none()
                        && policy.skill.is_none()
                        && (policy.platform.is_some()
                            || policy.manager()["agent_ref"].is_string())),
                "仅有指定主管的 Workflow 策略或平台策略可接收改进转交",
            )?;
            policy.require_skill_binding(&snapshot.state, current, policy.skill_agent())?;
        }
        let grants_source = policy.enabled && policy.matching.auto_route;
        let mut row = if selected.value.is_some() {
            let mut row = restored(self, &selected)?;
            require(
                row.r#type == POLICY && row.scope == scope && row.definition_id == policy.policy_id,
                "策略不属于当前项目",
            )?;
            let mut next = json!(policy);
            if same_delivery_grant(&row.data, &next)
                && delivery_selection_compatible(&snapshot.state, &row.data, &next)
            {
                if [
                    "/selection_ref",
                    "/platform/package_digest",
                    "/matching/auto_route",
                ]
                .iter()
                .all(|at| row.data.pointer(at) == next.pointer(at))
                {
                    next = row.data.clone();
                } else {
                    let since = row.data["delegation"]["delivery_grant_since"]
                        .as_u64()
                        .unwrap_or(row.revision);
                    next["delegation"]["delivery_grant_since"] = json!(since);
                }
            }
            update_record(&mut row, next);
            row
        } else {
            record(
                POLICY,
                policy.policy_id.clone(),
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
        let mut reads = vec![
            version(&selected),
            ResourceVersion {
                resource: ResourceKey::new("catalog_clock", "configuration"),
                revision: snapshot.revision,
            },
            ResourceVersion {
                resource: provenance.resource.clone(),
                revision: 0,
            },
        ];
        let mut changes = vec![provenance];
        if grants_source {
            // The new grant replaces the earlier choice of another project.
            let saved = one(
                self.store.as_ref(),
                "governance",
                &format!("rsi_preferences:{project}"),
            )?;
            let earlier = saved
                .value
                .as_ref()
                .map(|_| restored(self, &saved))
                .transpose()?
                .filter(|row| row.data["repair_project"].is_string());
            if let Some(mut preferences) = earlier {
                let mut data = preferences.data.clone();
                data.as_object_mut()
                    .expect("preferences")
                    .remove("repair_project");
                update_record(&mut preferences, data);
                preferences.revision = saved.revision + 1;
                reads.push(version(&saved));
                changes.push(ResourceChange {
                    resource: saved.resource,
                    value: preferences.to_storage(),
                });
            }
        }
        if row.revision != selected.revision {
            changes.push(ResourceChange {
                resource: selected.resource.clone(),
                value: row.to_storage(),
            });
        }
        if selected.revision == 0 && !matching::is_default(&row.definition_id) {
            let (index, mut ids) = self.policy_names(&project)?;
            require(
                ids.len() < 127 && ids.insert(row.definition_id.clone()),
                "项目策略目录已满或策略身份重复",
            )?;
            let mut directory = if index.value.is_some() {
                let mut r = restored(self, &index)?;
                update_record(&mut r, json!(ids));
                r
            } else {
                record(
                    matching::DIRECTORY,
                    project.clone(),
                    Scope::project(&project),
                    "改进策略目录".into(),
                    1,
                    None,
                    json!(ids),
                    false,
                )
            };
            directory.id = index.resource.id.clone();
            reads.push(version(&index));
            changes.push(ResourceChange {
                resource: index.resource,
                value: directory.to_storage(),
            });
        }
        if let Some(contracts) = publication {
            suggestion_reads.extend(contracts.read_set.versions().iter().cloned());
            changes.extend(contracts.changes);
        }
        let result =
            json!({"policy_id":row.definition_id, "policy":row.data, "revision":row.revision});
        Ok(self
            .store
            .commit_changes(&PreparedChangeSet {
                command_id: command.command_id.clone(),
                fingerprint: fingerprint.into(),
                read_set: ReadSet::new(reads)?.merge(suggestion_reads)?,
                changes,
                result,
                time: now() as i64,
            })?
            .result)
    }

    pub(crate) fn query_workflow_improvement(&self, params: &Value) -> Result<Value> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "需要项目"))?;
        require(
            params.get("project_id").is_none_or(|p| p == &project),
            "改进查询不能跨项目",
        )?;
        if matches!(
            params["view"].as_str(),
            Some("executions" | "execution" | "work_counts")
        ) {
            return self
                .store
                .operational_read("query.workflow_improvement", params);
        }
        if params["view"] == "coverage" {
            return self.personal_coverage(&project);
        }
        if params["view"] == "methods" {
            return self.method_directory(&project, &text(params, "id")?);
        }
        if params["view"] == "replay" {
            return self.replay_view(&project, &text(params, "id")?);
        }
        if params["view"] == "lessons" {
            return self.lesson_view(&project);
        }
        if params["view"] == "receiver" {
            return self.receiver_view(&project);
        }
        if params["view"] == "experience" {
            return self.rsi_experience_view(&project, params);
        }
        let max = if params["view"] == "sources" { 16 } else { 100 };
        require(
            !(params.get("id").is_some() && params.get("policy_id").is_some())
                && params
                    .get("id")
                    .is_none_or(|id| id.as_str().is_some_and(|v| !v.is_empty()))
                && params
                    .get("limit")
                    .is_none_or(|n| n.as_u64().is_some_and(|n| (1..=max).contains(&n)))
                && params.get("after").is_none_or(Value::is_string),
            "改进查询身份或分页参数无效",
        )?;
        if matches!(
            params["view"].as_str(),
            Some("sources" | "source" | "decisions")
        ) {
            return self.source_view(&project, params);
        }
        if params["view"] == "release_work" {
            return self.release_work(&project, &text(params, "id")?);
        }
        if params["view"] == "release_queue" {
            return self.release_queue(&project, params["after"].as_str());
        }
        if params["view"] == "team" {
            return self.team_page(params);
        }
        if matches!(params["view"].as_str(), Some("findings" | "finding")) {
            return self.finding_view(&project, params);
        }
        if matches!(params["view"].as_str(), Some("match" | "policies")) {
            return self.policy_view(&project, params);
        }
        if let Some(view) = params.get("view") {
            let id = text(params, "id")?;
            if view == "rollback_preview" {
                return self.rollback_preview(&project, &id);
            }
            require(view == "adoption_preview", "未知改进视图")?;
        }
        let (kind, key) = if let Some(id) = params["id"].as_str() {
            (REQUEST, id.to_owned())
        } else {
            let id = match params.get("policy_id") {
                Some(_) => text(params, "policy_id")?,
                None => matching::default_id(),
            };
            matching::valid_id(&id)?;
            (POLICY, policy_key(&project, &id))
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
        if kind == REQUEST
            && let Some(wait) = self.stage_wait(&source.data)?
        {
            result["wait"] = wait;
        }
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
        origin: &Value,
        source_id: &str,
        cause_id: &str,
    ) -> Result<(ResourceChange, [ResourceVersion; 2])> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "需要项目"))?;
        require(
            !policy.1.source_scope() || !policy.1.verification_cases.is_empty(),
            "源码立项缺少匹配的真实失败调用",
        )?;
        require(!policy.1.collecting(), "业务取样尚未达到配对评价门槛")?;
        let id = format!("{REQUEST}:{identity}");
        let mut data = json!({"rounds":[], "policy":policy.1, "origin":origin,
            "source_id":source_id,"cause_id":cause_id,"asset_key":policy.1.asset_key(),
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
                policy_id: policy.1.policy_id.clone(),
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
    ) -> Result<Admission> {
        let project = session
            .project_id
            .as_deref()
            .ok_or_else(|| err("project_required", "需要项目"))?;
        let (reads, policies) = self.policies(project)?;
        let agent = session
            .runtime_binding
            .as_ref()
            .and_then(|binding| binding.agent_configuration.as_ref())
            .ok_or_else(|| err("configuration_required", "对话缺少冻结 Agent"))?;
        require(
            session.scope != Some(SessionScope::Global),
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
        let handoff: Option<ImprovementAsset> = command
            .payload
            .get("improvement_handoff")
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()
            .map_err(|e| err("invalid_params", e.to_string()))?;
        let role_ref = proposer
            .role_ref
            .clone()
            .ok_or_else(|| err("configuration_required", "改进 Agent 缺少角色"))?;
        let trigger = if let Some(asset) = handoff {
            require(asset != ImprovementAsset::Skill, "个人方法不能经由团队转交")?;
            Trigger::Handoff { asset, role_ref }
        } else {
            Trigger::Discussion {
                proposer_ref: agent.agent_revision_id.clone(),
                role_ref,
            }
        };
        let applicable = groups(&policies, &trigger);
        require(!applicable.is_empty(), "请选择项目授权的改进 Agent")?;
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
            if handoff.is_some()
                || applicable
                    .iter()
                    .any(|g| g.selected.is_some_and(|(_, p)| p.personal().is_some()))
            {
                require(
                    fact["entry"]["agent_revision_id"] == agent.agent_revision_id
                        && fact["entry"]["project_id"] == project
                        && fact["entry"]["work_owner"]["kind"] != "entity",
                    "个人反思需要本项目当前目标 Agent 本人的经验",
                )?;
            }
            evidence.push(json!({"reference":reference, "entry":fact["entry"], "digest":fact["content_digest"]}));
        }
        let turn = stable_object_id(
            self.store.as_ref(),
            &command.command_id,
            "conversation-turn",
        )?;
        let mut batch = Admission::new(reads);
        batch.response.handoff = handoff;
        let mut origin = json!({"kind":"discussion", "session_id":session.id, "turn_id":turn,"agent_ref":agent.agent_revision_id,
            "input":text(&command.payload,"input")?, "experience":evidence});
        if let Some(asset) = handoff {
            origin["handoff"] = json!({"asset":asset,"author":agent.agent_revision_id,"turn":turn});
        }
        for group in applicable {
            let mut evidence = origin.clone();
            if let Some((_, policy)) = group.selected {
                if policy.platform.is_some() {
                    require(
                        policy.selection_ref.as_deref()
                            == Some(adoption::current(&catalog.state, project)?.id.as_str()),
                        "接收项目配置已变化，请先核对并重新授权平台交付",
                    )?;
                    batch.reads = batch.reads.merge([ResourceVersion {
                        resource: ResourceKey::new("catalog_clock", "configuration"),
                        revision: catalog.revision,
                    }])?;
                }
                evidence["manager"] = policy.manager().clone();
                if handoff.is_some() {
                    evidence["handoff"]["policy_id"] = json!(policy.policy_id);
                    evidence["handoff"]["proposer"] = json!(policy.proposer_ref);
                }
            }
            batch.observe(self, project, group, evidence)?;
        }
        batch.feedback(self, project, &turn)?;
        Ok(batch)
    }

    pub(crate) fn prepare_improvement_failure(
        &self,
        root: &WorkflowHeaderFacts,
        steps: &[&Value],
        commit: &mut WorkflowCommit<'_>,
    ) -> Result<()> {
        if root.record.refs.contains_key("improvement_evaluation")
            || (root.instance.root_instance_id != root.record.id
                && WorkflowHeaderFacts::read(self, &root.instance.root_instance_id)?
                    .record
                    .refs
                    .contains_key("improvement_evaluation"))
        {
            return Ok(());
        }
        let project = &root.instance.project_id;
        let (reads, policies) = self.policies(project)?;
        if !policies.iter().any(|(_, p)| {
            p.enabled
                && (p.baseline_ref == root.instance.workflow_ref
                    || (p.handoff_sampling() && p.baseline_ref == sampling::sampled_workflow(root)))
        }) {
            return commit.witness(reads.versions().iter().cloned());
        }
        let mut batch = Admission::new(reads);
        let reconciling = steps.iter().any(|s| s["status"] == "needs_reconciliation");
        for raw in steps.iter().filter(|s| {
            matches!(
                s["status"].as_str(),
                Some("failed" | "needs_reconciliation")
            )
        }) {
            let step: StepExecution =
                serde_json::from_value(self.store.restore_runtime_value(raw)?)
                    .map_err(|e| err("storage", e.to_string()))?;
            let Some(failure) = &step.failure else {
                continue;
            };
            if !reconciling
                && failure.code == "schema_validation"
                && failure.effect == ExecutionFailureEffect::NotApplied
                && policies.iter().any(|(_, p)| {
                    p.enabled
                        && p.handoff_sampling()
                        && p.failure_step == step.step
                        && p.baseline_ref == sampling::sampled_workflow(root)
                })
            {
                self.observe_business(root, None, Some(&step), commit)?;
            }
            let doc = &root.instance.plan.document;
            let role_ref = doc
                .steps
                .iter()
                .find(|s| s.key == step.step)
                .and_then(|s| doc.responsible_role(s))
                .map(str::to_owned);
            let trigger = Trigger::WorkflowFailure {
                workflow_ref: root.instance.workflow_ref.clone(),
                step: step.step.clone(),
                kind: failure.kind,
                code: failure.code.clone(),
                role_ref,
            };
            let mut repair = sources::Feedback::default();
            for group in groups(&policies, &trigger) {
                let diagnostic = group.diagnostic;
                if !diagnostic
                    && (reconciling
                        || step.status != StepExecutionStatus::Failed
                        || failure.effect != ExecutionFailureEffect::NotApplied)
                {
                    continue;
                }
                let mut origin = json!({"kind":"workflow_failure",
                    "workflow_ref": root.instance.workflow_ref, "instance_id":root.record.id,
                    "plan_revision_id":step.plan_revision_id, "execution_id":step.id, "input_digest":step.input_digest,
                    "owner_id":root.instance.owner_id,"work_configuration_ref":root.instance.plan.work_configuration_ref,
                    "failure":failure, "step":step.step});
                if let Some((_, policy)) = group.selected
                    && let Some(role) = policy.manager()["role_ref"].as_str()
                {
                    // A pre-existing work selection can bind a different Agent of this role.
                    let Some(agent) = root.instance.role_agent_bindings.get(role) else {
                        continue;
                    };
                    origin["manager"] = json!({"role_ref":role, "agent_ref":agent,
                    "runtime":root.instance.plan.role_runtime_bindings.get(role)});
                }

                if diagnostic {
                    origin["facts"] =
                        driving::diagnosis::facts(self, root, &step, failure, commit)?;
                }
                if let Some((_, policy)) = group.selected
                    && let Some(target) = &policy.skill
                {
                    let direct = target.personal.is_some()
                        && target.failure_evidence_step.is_empty()
                        && target.evaluation_step == step.step
                        && step.agent_revision_id.as_deref() == Some(policy.skill_agent());
                    let (evidence, reads) = if direct {
                        (
                            json!({"execution_id":step.id,"source_ref":failure.source_ref,"failure_code":failure.code}),
                            ReadSet::default(),
                        )
                    } else if let Some(fact) =
                        target.failure_evidence(self, root, policy.skill_agent())?
                    {
                        fact
                    } else {
                        continue;
                    };
                    origin["agent_ref"] = json!(policy.skill_agent());
                    origin["test_evidence"] = evidence;
                    commit.witness(reads.versions().iter().cloned())?;
                }
                let source_start = batch.response.sources.len();
                let request_start = batch.response.requests.len();
                batch.observe(self, project, group, origin)?;
                // Diagnosis produces a report only. It neither reserves a repair nor
                // makes one unambiguous, already-authorized repair ambiguous.
                if !diagnostic {
                    repair
                        .sources
                        .extend_from_slice(&batch.response.sources[source_start..]);
                    repair
                        .requests
                        .extend_from_slice(&batch.response.requests[request_start..]);
                }
            }
            batch.index_failure(self, project, &step.id, &repair)?;
        }
        commit.witness(batch.reads.versions().iter().cloned())?;
        for change in batch.changes {
            commit.change(change)?;
        }
        Ok(())
    }

    /// What this project is already repairing. Two projects that meet one fault report it on
    /// their own, and only who reads both can tell.
    fn repairs_in_progress(&self, but: &str) -> Result<Value> {
        let mut found = Vec::new();
        for status in ImprovementStatus::ACTIVE {
            let tag = json!(status);
            let tag = tag.as_str().expect("status");
            let mut after = None;
            loop {
                let page = self
                    .store
                    .runtime_record_page(REQUEST, tag, after.as_deref())?;
                for id in page.ids.iter().filter(|id| *id != but) {
                    let other = restored(self, &one(self.store.as_ref(), "governance", id)?)?;
                    let work = &other.data["candidate"]["items"][0];
                    if work["title"].is_string() {
                        found.push(json!({"request_id":id, "status":tag,
                            "cause":other.data["origin"]["issue"]["cause"],
                            "diagnosis":other.data["candidate"]["diagnosis"],
                            "title":work["title"],
                            "initial_requirement":work["initial_requirement"]}));
                    }
                }
                after = page.next_after;
                if after.is_none() {
                    break;
                }
            }
        }
        Ok(json!(found))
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
        require(
            adoption::unchanged_inputs(&snapshot.state, &policy, selected_project)?,
            "当前项目运行绑定发生变化，请重新确认策略",
        )?;
        let proposer = policy.proposal_binding(&snapshot.state)?;
        let runtime = policy.proposal_runtime(&snapshot.state)?;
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
        if let Some(method) = self.imported_method(&snapshot.state, &project, &policy)? {
            input["origin"]["import"] = method;
        }
        if let Some(frozen) = policy
            .delegation
            .as_ref()
            .and_then(|grant| grant.get("peer_suggestion"))
        {
            let (current, _) = self.peer_suggestion(&project, &frozen["link"])?;
            require(current == *frozen, "改进建议的来源或决定已变化")?;
            input["origin"]["peer_observation"] = current["offer"].clone();
        }
        if policy.platform.is_some() {
            input["origin"]["in_progress"] = self.repairs_in_progress(&request.id)?;
        }
        if let Some(grant) = &policy.structure {
            let mut document: WorkflowDefinition = base.decode()?;
            document.assign_node_ids(&base.id);
            input["origin"]["structure"] = json!({"grant":grant,"document":document,
              "evidence_digest":configuration_hash(&request.data["origin"])});
        } else if policy.asset() == ImprovementAsset::Workflow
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
            input["baseline_ref"] = json!(target.skill_ref);
            input["skill_body"] = if target.skill_ref == personal::EMPTY {
                json!("")
            } else {
                snapshot.state.configuration(&target.skill_ref)?.data["body"].clone()
            };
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
                "role_runtime_bindings":runtime,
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
