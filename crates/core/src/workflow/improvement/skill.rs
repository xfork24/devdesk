//! A method candidate can replace one Skill body while preserving the Agent's execution authority.
use super::*;
use crate::handler_registry::{EvaluationOutcome, ReceiptAssessment};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillCandidate {
    baseline_ref: Id,
    body: String,
    diagnosis: String,
    expected_behavior: String,
}

pub(super) struct SkillSources {
    pub operations: Vec<ConfigurationOperation>,
    pub skill_ref: Id,
    pub agent_ref: Id,
    pub digest: String,
}

impl ImprovementPolicy {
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
                selection.data["role_agent_bindings"][&role] == agent
                    && selection.data["role_runtime_bindings"][&role].is_null(),
                "请选择确切的方法改进 Agent，试点的 Model 和 Harness 由 Agent 版本固定",
            )?;
            require(
                selection.data["orchestration"]["mode"] == "rust",
                "方法验证要求独立的 Rust 流程调度",
            )?;
        }
        Ok(())
    }
}

impl SkillTarget {
    pub(super) fn validate(
        &self,
        state: &ProjectState,
        scope: &Scope,
        workflow: &ConfigurationRecord,
        proposer: &AgentComposition,
    ) -> Result<()> {
        let skill = reference(state, &self.skill_ref, "skill", scope)?;
        require(
            proposer.skills.contains(&self.skill_ref)
                && proposer.capability_ref.is_some()
                && proposer.runtime_override.is_none()
                && skill.data["body"].is_string(),
            "待改进 Skill 必须属于提案 Agent 的确切 Capability",
        )?;
        let has_step = |key: &str, port: &str, executor: &str| {
            workflow.data["steps"].as_array().is_some_and(|steps| {
                steps.iter().any(|step| {
                    step["key"] == key
                        && step["outputs"][port]["delivery_ref"].is_string()
                        && step["executor"]["type"] == executor
                        && (executor != "agent"
                            || step["executor"]["role_ref"].as_str()
                                == proposer.role_ref.as_deref())
                })
            })
        };
        let runner = workflow.data["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|step| step["key"] == self.failure_evidence_step)
            .and_then(|step| step["executor"]["tool_ref"].as_str())
            .and_then(|id| state.configuration(id).ok())
            .and_then(|tool| tool.data["qualified_name"].as_str())
            .and_then(crate::handler_semantics);
        require(
            runner.is_some_and(|tool| tool.verifier.is_some())
                && has_step(&self.evaluation_step, &self.evaluation_port, "agent")
                && has_step(
                    &self.failure_evidence_step,
                    &self.failure_evidence_port,
                    "tool",
                ),
            "Skill 验收必须同时绑定角色产物和独立工具证据",
        )
    }

    pub(super) fn failure_evidence(
        &self,
        engine: &Engine,
        root: &WorkflowHeaderFacts,
        proposer: &str,
    ) -> Result<Option<(Value, ReadSet)>> {
        if !root.instance.steps.iter().any(|step| {
            step.step == self.evaluation_step
                && step.agent_revision_id.as_deref() == Some(proposer)
                && step.status == StepExecutionStatus::Completed
        }) {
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
        let Some(step) = root.instance.steps.iter().find(|step| {
            step.step == self.failure_evidence_step
                && step.status == StepExecutionStatus::Completed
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
        let decision = verifier.assess(&request["arguments"], &value)?;
        Ok(Some((
            json!({"output_id":id,"execution_id":step.id,"call_id":call_id,"input_digest":step.input_digest,
            "digest":configuration_hash(&value),"verifier":verifier.contract(),"handler":handler}),
            reads.merge([version(&source)])?,
            decision,
        )))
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
        let skill = reference(state, &self.skill_ref, "skill", scope)?;
        require(
            candidate.baseline_ref == skill.id
                && !candidate.body.trim().is_empty()
                && candidate.body.len() <= 32768
                && skill.data["body"] != candidate.body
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
        let mut skill_source = fork(skill, "skill");
        skill_source.data["body"] = json!(candidate.body);
        let mut capability_source = fork(capability, "capability");
        let skill_ref = source_reference(&skill_source.identity, skill_source.revision)?;
        let mut changed = 0;
        for id in capability_source
            .refs
            .get_mut("skills")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| err("invalid_source", "Capability 缺少 Skill 引用"))?
        {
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
