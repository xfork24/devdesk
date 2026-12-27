//! A method candidate can replace one Skill body while preserving the Agent's execution authority.
use super::*;
use crate::{
    handler_registry::{EvaluationOutcome, ReceiptAssessment},
    platform_facts::{PlatformAction, PlatformPlan},
    workflow_resources::WorkflowResources,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillCandidate {
    baseline_ref: Id,
    body: String,
    diagnosis: String,
    expected_behavior: String,
    #[serde(default)]
    classification: Option<String>,
    #[serde(default)]
    classification_reason: Option<String>,
    #[serde(default)]
    applies_when: Option<String>,
    #[serde(default)]
    observations: Vec<Observation>,
}

pub(super) struct SkillSources {
    pub operations: Vec<ConfigurationOperation>,
    pub skill_ref: Id,
    pub agent_ref: Id,
    pub digest: String,
}

impl ImprovementPolicy {
    pub(super) fn skill_agent(&self) -> &str {
        self.skill
            .as_ref()
            .and_then(|target| target.agent_ref.as_deref())
            .unwrap_or(&self.proposer_ref)
    }

    pub(super) fn switch_skill(&mut self, agent: Id, skill: Id) {
        let target = self.skill.as_mut().expect("Skill adoption");
        // A dedicated proposal capability is not the capability being improved.
        if target.agent_ref.is_some() {
            target.agent_ref = Some(agent);
        } else {
            for reference in &mut self.required_skill_refs {
                if *reference == target.skill_ref {
                    *reference = skill.clone();
                }
            }
            self.proposer_ref = agent;
        }
        target.skill_ref = skill;
    }

    pub(super) fn require_skill_binding(
        &self,
        state: &ProjectState,
        selection: &ConfigurationRecord,
        agent: &str,
    ) -> Result<()> {
        if self.skill.is_some() {
            let composition = state.resolve_agent(agent)?;
            let role = composition
                .role_ref
                .ok_or_else(|| err("configuration_required", "改进 Agent 缺少角色"))?;
            require(
                selection.data["role_agent_bindings"][&role] == agent,
                "项目角色没有选择待改进的确切 Agent",
            )?;
        }
        Ok(())
    }
}

impl SkillTarget {
    /// Resolve only an unambiguous immutable verifier in the selected root's
    /// namespace. A name is never sufficient: check the complete role, task,
    /// tool effects, source and verifier contract before pinning the revision.
    pub(super) fn package_trial(
        &self,
        snapshot: &ConfigurationCatalogSnapshot,
        state: &ProjectState,
        scope: &Scope,
        base: &ConfigurationRecord,
        subject: &AgentComposition,
    ) -> Result<Id> {
        let namespace = receiver::package(base)
            .ok_or_else(|| err("configuration_required", "改进基线缺少包来源"))?;
        require(
            base.scope.is_global() && base.immutable && !self.failure_evidence_step.is_empty(),
            "包内验证需要正式入口和独立校验器",
        )?;
        let mut found = None;
        let mut template = self.clone();
        // A packaged role trial omits the skill being replaced. Personal
        // learning keeps that role's required skill and adds a separate method.
        // Find the same template and restore the pin before validating it.
        if self.personal.is_some() {
            let doc = state.resolve_workflow_source(base)?;
            let step = doc
                .steps
                .iter()
                .find(|s| s.key == self.evaluation_step)
                .ok_or_else(|| err("invalid_params", "缺少岗位步骤"))?;
            if let [skill] = step.required_skill_refs.as_slice() {
                template.skill_ref = skill.clone();
                template.personal = None;
            }
        }
        for source in snapshot.records("workflow").filter(|s| {
            s.immutable
                && s.scope.is_global()
                && s.id != base.id
                && receiver::package(s) == Some(namespace)
                && snapshot.is_head(s)
                && !configuration_retired(state, s)
                && configuration_visible(state, s, scope.project_id())
        }) {
            let mut trial = template.clone();
            trial.evaluation_workflow_ref = Some(source.id.clone());
            if trial.validate(state, scope, base, subject).is_ok() {
                require(found.is_none(), "多个包内流程满足验证合同，不能自动选择")?;
                found = Some(source.id.clone());
            }
        }
        found.ok_or_else(|| {
            err(
                "configuration_required",
                "包内没有匹配岗位、任务和独立校验器的隔离验证流程",
            )
        })
    }

    pub(super) fn validate(
        &self,
        state: &ProjectState,
        scope: &Scope,
        workflow: &ConfigurationRecord,
        subject: &AgentComposition,
    ) -> Result<()> {
        if self.personal.is_some() && self.skill_ref == personal::EMPTY {
            require(
                subject.capability_ref.is_some(),
                "新增个人方法必须绑定 Capability",
            )?;
        } else {
            let skill = reference(state, &self.skill_ref, "skill", scope)?;
            require(
                subject.skills.contains(&self.skill_ref)
                    && subject.capability_ref.is_some()
                    && skill.data["body"].is_string(),
                "待改进 Skill 必须属于项目岗位的确切 Capability",
            )?;
        }
        let document = state.resolve_workflow_source(workflow)?;
        let step = document
            .steps
            .iter()
            .find(|s| s.key == self.evaluation_step)
            .ok_or_else(|| err("invalid_params", "未找到被评测的岗位步骤"))?;
        require(
            matches!(&step.executor, StepExecutor::Agent {role_ref} if role_ref == &subject.role_ref)
                && step.outputs.contains_key(&self.evaluation_port),
            "岗位产物与待改进的角色不符",
        )?;
        let handler = |id: &str| {
            state
                .configuration(id)
                .ok()
                .and_then(|tool| crate::handler_registry::stored_definition_semantics(&tool.data))
        };
        let evidence = |doc: &WorkflowDefinition| {
            doc.steps
                .iter()
                .find(|s| s.key == self.failure_evidence_step)
                .and_then(|s| match &s.executor {
                    StepExecutor::Tool { tool_ref, .. }
                        if s.outputs.contains_key(&self.failure_evidence_port)
                            && doc.ancestors(s).contains(self.evaluation_step.as_str()) =>
                    {
                        handler(tool_ref)?
                            .verifier
                            .map(|v| (tool_ref.clone(), v.contract()))
                    }
                    _ => None,
                })
        };
        let verifier = evidence(&document);
        let outputs_only =
            self.failure_evidence_step.is_empty() && self.failure_evidence_port.is_empty();
        require(
            verifier.is_some()
                || (outputs_only
                    && self.evaluation_workflow_ref.is_some()
                    && step.access.workspace_input.is_none()
                    && step.access.writable_paths.is_empty()),
            "该岗位需要与其产物相关联的独立校验器",
        )?;
        let Some(id) = &self.evaluation_workflow_ref else {
            return require(
                document.steps.iter().all(|s| match &s.executor {
                    StepExecutor::Workflow { .. } => false,
                    StepExecutor::Tool { tool_ref, .. } => {
                        state
                            .configuration(tool_ref)
                            .is_ok_and(|tool| tool.data["implementation"] == "domain")
                            || handler(tool_ref).is_some_and(|h| {
                                !h.requires_network && h.reconciliation == Default::default()
                            })
                    }
                    _ => true,
                }),
                "含外部交付或子流程的工作需另选独立岗位验收流程",
            );
        };
        let probe = state.resolve_workflow_source(reference(state, id, "workflow", scope)?)?;
        let trial = probe
            .steps
            .iter()
            .find(|s| s.key == step.key)
            .ok_or_else(|| err("invalid_params", "验收流程缺少原岗位步骤"))?;
        // A derived single-step trial can remap upstream deliveries to typed
        // ports. Reconstruct the entire contract instead of trusting its ID.
        if outputs_only
            && self.personal.is_some()
            && let Some(mut isolated) = replay::isolated(&document, step)
        {
            // Compare resolved permissions. They are not authored in the workflow source.
            isolated.steps[0].access.clone_from(&step.access);
            isolated.assign_node_ids(id);
            let mut resolved = probe.clone();
            resolved.assign_node_ids(id);
            if isolated == resolved {
                return Ok(());
            }
        }
        // The evaluator may change workflow topology, never the job itself.
        let mut expected = step.clone();
        expected.node_id.clone_from(&trial.node_id);
        expected.stage.clone_from(&trial.stage);
        expected.dependencies.clone_from(&trial.dependencies);
        expected
            .required_skill_refs
            .retain(|id| *id != self.skill_ref);
        require(
            *trial == expected
                && evidence(&probe) == verifier
                && probe.steps.iter().all(|s| match &s.executor {
                    StepExecutor::Agent { .. } => s.key == step.key,
                    StepExecutor::Tool { tool_ref, .. } => handler(tool_ref).is_some_and(|h| {
                        !h.requires_network
                            && h.reconciliation == Default::default()
                            && (h.read_only_agent_call
                                || h.produces_workspace_snapshot
                                || h.verifier.is_some())
                    }),
                    _ => false,
                }),
            "验收须保留原岗位任务、输入、权限与产物合同，不得启动其他岗位或正式交付",
        )
    }

    pub(super) fn failure_evidence(
        &self,
        engine: &Engine,
        root: &WorkflowHeaderFacts,
        proposer: &str,
    ) -> Result<Option<(Value, ReadSet)>> {
        if self.failure_evidence_step.is_empty()
            || !root.instance.steps.iter().any(|step| {
                step.step == self.evaluation_step
                    && step.agent_revision_id.as_deref() == Some(proposer)
                    && step.status == StepExecutionStatus::Completed
            })
        {
            return Ok(None);
        }
        let Some((mut evidence, reads, decision)) = self.observation(engine, root)? else {
            return Ok(None);
        };
        if decision.outcome != EvaluationOutcome::Failed {
            return Ok(None);
        }
        evidence.as_object_mut().expect("evidence").extend(
            decision
                .observation
                .as_object()
                .ok_or_else(|| err("adapter_contract", "校验器缺少结构化观察"))?
                .clone(),
        );
        Ok(Some((evidence, reads)))
    }

    pub(super) fn observation(
        &self,
        engine: &Engine,
        root: &WorkflowHeaderFacts,
    ) -> Result<Option<(Value, ReadSet, ReceiptAssessment)>> {
        self.observed_call(engine, root, None)
    }

    pub(super) fn observed_call(
        &self,
        engine: &Engine,
        root: &WorkflowHeaderFacts,
        recovering: Option<&str>,
    ) -> Result<Option<(Value, ReadSet, ReceiptAssessment)>> {
        let Some(step) = root.instance.steps.iter().find(|step| {
            step.step == self.failure_evidence_step
                && match recovering {
                    Some(id) => {
                        step.id == id && step.status == StepExecutionStatus::AwaitingAcceptance
                    }
                    None => step.status == StepExecutionStatus::Completed,
                }
                && step.outputs.contains_key(&self.failure_evidence_port)
        }) else {
            return Ok(None);
        };
        let id = &step.outputs[&self.failure_evidence_port];
        let (output, value, reads) = engine.workflow_material_source(
            &root.instance.project_id,
            &root.instance.root_instance_id,
            id,
            "",
        )?;
        let descriptor = root
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|source| source.key == step.step);
        let handler = descriptor
            .and_then(|definition| match &definition.executor {
                StepExecutor::Tool { tool_ref, .. } => root.instance.plan.definitions.get(tool_ref),
                _ => None,
            })
            .and_then(|tool| tool.data["qualified_name"].as_str())
            .ok_or_else(|| err("invalid_evidence", "评价工具未冻结"))?;
        let verifier = crate::handler_semantics(handler)
            .and_then(|s| s.verifier)
            .ok_or_else(|| err("extension_unavailable", "评价扩展未安装"))?;
        let call_id = step
            .tool_call_id
            .as_deref()
            .ok_or_else(|| err("invalid_evidence", "评价工具没有真实调用"))?;
        let source = one(engine.store.as_ref(), "governance", call_id)?;
        let call = restored(engine, &source)?;
        let request = &call.data["request"];
        require(
            output.data["execution_id"] == step.id
                && output.data["input_digest"] == step.input_digest
                && output.data["provenance"]["kind"] == "platform"
                && output.data["provenance"]["tool"] == handler
                && output.data["provenance"]["call_id"] == call_id
                && call.r#type == "platform_call"
                && call.scope == output.scope
                && call.data["status"] == "succeeded"
                && call.data["handler"] == handler
                && request["execution_id"] == step.id
                && request["instance_id"] == root.record.id
                && request["project_id"] == root.instance.project_id
                && call.data["receipt"] == value,
            "评价证据与冻结的实际调用不一致",
        )?;
        let trial = root.record.refs.contains_key("improvement_evaluation");
        let (decision, reads) = if trial || call.data["effect_id"].is_string() {
            let row = one(
                engine.store.as_ref(),
                "governance",
                &text(&call.data, "effect_id")?,
            )?;
            let effect = restored(engine, &row)?;
            let frozen: PlatformToolRequest = serde_json::from_value(request.clone())
                .map_err(|e| err("storage", e.to_string()))?;
            let plan: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
            require(
                effect.r#type == "platform_effect_intent"
                    && effect.immutable
                    && effect.scope == call.scope
                    && effect.definition_id == call.id
                    && effect.data["request_digest"] == configuration_hash(&frozen),
                "评价缺少对应调用的冻结执行计划",
            )?;
            let decision = match plan.action {
                PlatformAction::EngineExtension {
                    handler: actual,
                    plan,
                    ..
                }
                | PlatformAction::Extension {
                    handler: actual,
                    plan,
                    ..
                } => {
                    require(actual == handler, "独立评价工具与原操作不符")?;
                    if trial {
                        verifier.assess_planned(&frozen.arguments, &value, &plan)?
                    } else {
                        verifier.assess_business(&frozen.arguments, &value, &plan)?
                    }
                }
                _ => verifier.assess(&frozen.arguments, &value)?,
            };
            (decision, reads.merge([version(&row)])?)
        } else {
            (verifier.assess(&request["arguments"], &value)?, reads)
        };
        Ok(Some((
            json!({"output_id":id,"execution_id":step.id,"call_id":call_id,"input_digest":step.input_digest,
            "digest":configuration_hash(&value),"verifier":verifier.contract(),"handler":handler}),
            reads.merge([version(&source)])?,
            decision,
        )))
    }

    // A required Skill is part of the immutable Workflow. Rewrite only its
    // declarations on the authorized role, keeping the other steps unchanged.
    pub(super) fn workflow(
        &self,
        base: &ConfigurationRecord,
        role: &str,
        candidate: &str,
        scope: &Scope,
    ) -> Result<Option<SourceDefinition>> {
        let mut document: WorkflowDefinition = base.decode()?;
        document.assign_node_ids(&base.id);
        let mut changed = false;
        for step in &mut document.steps {
            if matches!(&step.executor, StepExecutor::Agent{role_ref:Some(r)} if r == role) {
                for id in &mut step.required_skill_refs {
                    if *id == self.skill_ref {
                        *id = candidate.into();
                        changed = true;
                    }
                }
            }
        }
        let (source, _) = parse_source_reference(candidate)?;
        Ok(changed.then(|| SourceDefinition {
            r#type: "workflow".into(),
            identity: format!("{source}.workflow"),
            revision: 1,
            name: base.name.clone(),
            scope: scope.clone(),
            refs: base.refs.clone(),
            data: json!(document),
        }))
    }

    pub(super) fn candidate(
        &self,
        state: &ProjectState,
        scope: &Scope,
        proposer: &str,
        content: Value,
        identity: &str,
    ) -> Result<SkillSources> {
        let candidate: SkillCandidate = serde_json::from_value(content)
            .map_err(|error| err("invalid_output", error.to_string()))?;
        let skill = if self.personal.is_some() && self.skill_ref == personal::EMPTY {
            None
        } else {
            Some(reference(state, &self.skill_ref, "skill", scope)?)
        };
        if self.personal.is_some() {
            require(
                candidate.observations.len() <= 5
                    && matches!(
                        candidate.classification.as_deref(),
                        Some("general" | "project")
                    )
                    && [&candidate.classification_reason, &candidate.applies_when]
                        .iter()
                        .all(|v| {
                            v.as_deref()
                                .is_some_and(|s| !s.trim().is_empty() && s.len() <= 4000)
                        }),
                "个人方法必须逐条说明分类、理由及适用条件",
            )?;
        }
        require(
            candidate.baseline_ref == self.skill_ref
                && !candidate.body.trim().is_empty()
                && skill.is_none_or(|s| s.data["body"] != candidate.body)
                && !candidate.diagnosis.trim().is_empty()
                && !candidate.expected_behavior.trim().is_empty(),
            "方法候选必须给出同一基线的实质 Skill 修订与可核对的依据",
        )?;
        let agent = reference(state, proposer, "agent", scope)?;
        let cap_ref = text(&json!(agent.refs), "capability_ref")?;
        let capability = reference(state, &cap_ref, "capability", scope)?;
        let fork = |row: &ConfigurationRecord, kind: &str| SourceDefinition {
            r#type: kind.into(),
            identity: format!("{identity}.{kind}"),
            revision: 1,
            name: row.name.clone(),
            scope: scope.clone(),
            refs: row.refs.clone(),
            data: row.data.clone(),
        };
        let mut skill_source = if let Some(existing) = skill {
            fork(existing, "skill")
        } else {
            SourceDefinition {
                r#type: "skill".into(),
                identity: format!("{identity}.skill"),
                revision: 1,
                name: self.personal.as_ref().expect("personal").method_id.clone(),
                scope: scope.clone(),
                refs: References::new(),
                data: json!({}),
            }
        };
        skill_source.data["body"] = json!(candidate.body);
        let mut capability_source = fork(capability, "capability");
        let skill_ref = source_reference(&skill_source.identity, skill_source.revision)?;
        let mut changed = 0;
        let skills = capability_source
            .refs
            .get_mut("skills")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| err("invalid_source", "Capability 缺少 Skill 引用"))?;
        if skill.is_none() {
            skills.push(json!(skill_ref));
            changed += 1;
        }
        for id in skills {
            if *id == self.skill_ref {
                *id = json!(skill_ref);
                changed += 1;
            }
        }
        require(changed == 1, "方法候选只可替换一项 Skill 引用")?;
        let capability_ref =
            source_reference(&capability_source.identity, capability_source.revision)?;
        let mut agent_source = fork(agent, "agent");
        agent_source
            .refs
            .insert("capability_ref".into(), json!(capability_ref));
        let agent_ref = source_reference(&agent_source.identity, agent_source.revision)?;
        let digest = configuration_hash(&skill_source.data);
        Ok(SkillSources {
            operations: [skill_source, capability_source, agent_source]
                .into_iter()
                .map(|source| ConfigurationOperation::Create { source })
                .collect(),
            skill_ref,
            agent_ref,
            digest,
        })
    }
}

impl Engine {
    /// Only the registered trial and its current slot may use evaluation resources.
    /// Verifiers must also bind the exact evidence step.
    pub fn skill_trial_witness(
        &self,
        resources: &WorkflowResources,
        evidence: bool,
    ) -> Result<Option<ResourceVersion>> {
        let Some(id) = resources
            .record
            .refs
            .get("improvement_evaluation")
            .and_then(Value::as_str)
        else {
            return Ok(None);
        };
        let row = one(self.store.as_ref(), "governance", id)?;
        let request = restored(self, &row)?;
        let skill = &request.data["policy"]["skill"];
        if skill["evaluation_workflow_ref"] != resources.instance.workflow_ref
            || (evidence && skill["failure_evidence_step"] != resources.execution.step)
        {
            return Ok(None);
        }
        require(
            request.r#type == REQUEST
                && request.scope == resources.record.scope
                && [
                    ImprovementRun::Baseline,
                    ImprovementRun::Verification,
                    ImprovementRun::Recheck,
                ]
                .iter()
                .any(|run| request.data[run.field()] == resources.record.id),
            "岗位核验不属于当前授权的对照执行",
        )?;
        Ok(Some(version(&row)))
    }

    /// Observe normal work after a bounded evaluation. Never replay the delivery
    /// workflow as a test just to obtain a first-use receipt.
    pub(crate) fn observe_improvement_use(
        &self,
        root: &WorkflowHeaderFacts,
        decision: &str,
        commit: &mut WorkflowCommit<'_>,
    ) -> Result<()> {
        if !self.business_owner(root)? {
            return Ok(());
        }
        let instance = &root.instance;
        for row in self.pending_runtime_records(REQUEST, "using")? {
            let mut request = restored(self, &row)?;
            let data = &request.data;
            let skill = &data["policy"]["skill"];
            let adopted = &data["adoption"];
            if (!skill["evaluation_workflow_ref"].is_string() && adopted["observe_work"] != true)
                || (adopted["recheck_original"] == true
                    && data["recheck_receipt"]["passed"] != true)
                || data["use_execution_id"].is_string()
                || data["policy"]["matching"]["expires_at"]
                    .as_u64()
                    .is_some_and(|until| now() >= until)
                || adopted["workflow_ref"] != sampling::sampled_workflow(root)
                || request.scope != root.record.scope
                || (skill.is_object()
                    && !instance.steps.iter().any(|s| {
                        skill["evaluation_step"] == s.step
                            && s.status == StepExecutionStatus::Completed
                            && s.agent_revision_id.as_deref() == adopted["agent_ref"].as_str()
                    }))
            {
                continue;
            }
            let Some(mut id) = instance.plan.work_configuration_ref.as_deref() else {
                continue;
            };
            let catalog = self.store.configuration_snapshot()?;
            for depth in 0.. {
                if adopted["selection_id"] == id {
                    break;
                }
                let selected = &catalog.state.configuration(id)?.data;
                // The owner’s own dynamic launch freezes an execution-only
                // selection. It may inherit an adoption, but not another trial.
                if depth > 1
                    || (depth > 0
                        && selected["execution_only"] == true
                        && instance.parent_execution_id.is_none())
                {
                    break;
                }
                let Some(parent) = selected["source_configuration_ref"].as_str() else {
                    break;
                };
                id = parent;
            }
            if adopted["selection_id"] != id {
                continue;
            }
            let policy = one(
                self.store.as_ref(),
                "governance",
                &text(data, "policy_ref")?,
            )?;
            if data["policy_revision"] != policy.revision {
                continue;
            }
            let event = ImprovementEvent::Launch(ImprovementRun::Use);
            let command = driving::command_id(&request, event);
            request.data["use_decision_id"] = json!(decision);
            let launch = ImprovementLaunch {
                selected: row,
                policy,
                request,
                workflow_ref: instance.workflow_ref.clone(),
                run: ImprovementRun::Use,
            };
            commit.witness([version(&launch.selected), version(&launch.policy)])?;
            let resource = launch.selected.resource.clone();
            let admitted = launch.admitted(&root.record.id, &command, None)?;
            commit.change(ResourceChange {
                resource,
                value: self.store.encode_runtime_record(&admitted)?,
            })?;
        }
        Ok(())
    }
}
