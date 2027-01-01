//! Typed changes and impact analysis; no external actions or state mutations.
use crate::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
// Serialized change payloads, not hot-path values; boxing the large variants
// would churn every construction site for no measured benefit.
#[allow(clippy::large_enum_variant)]
pub enum WorkflowChangeOperation {
    SetReviewPolicies {
        rework_policies: BTreeMap<String, ReworkPolicy>,
        review_policies: BTreeMap<String, ReviewPolicy>,
    },
    AdoptReworkBaseline {
        policy: String,
        used: u64,
        evidence: String,
    },
    AdoptStandard {
        standard_ref: Id,
        workflow_ref: Id,
        #[serde(default)]
        harness_permission_ref: Option<Id>,
    },
    RevertChange {
        change_id: Id,
    },
    ReplacePlan {
        document: WorkflowDefinition,
    },
    UpsertStep {
        step: StepDefinition,
    },
    RemoveStep {
        node_id: Id,
    },
    UpsertStage {
        stage: StageDefinition,
    },
    BypassStage {
        stage: String,
        #[serde(default)]
        substitutions: BTreeMap<String, InputBinding>,
    },
    BindInput {
        node_id: Id,
        input: String,
        binding: InputBinding,
    },
    /// Operator-only, instance-local change. No graph or Agent substitution.
    SetRuntime {
        harness_ref: Id,
        model_ref: Id,
    },
    /// Every role takes the harness and model this saved project configuration
    /// selects, in the root and its live child workflows. Agents, skills,
    /// permissions, inputs, decisions and deliveries stay as frozen. A person saved
    /// the configuration, so the manager of the run may apply it as well.
    AdoptProjectRuntime {
        configuration_ref: Id,
    },
    SetBindings {
        bindings: BTreeMap<Id, Id>,
    },
    SetInputs {
        inputs: BTreeMap<String, serde_json::Value>,
    },
    Waive {
        node_id: Id,
        requirement: String,
    },
    /// 已合入的工作不能重做时，照返工策略的 `repair_steps` 追加一轮修复。
    AppendRepair {
        policy: String,
        /// 指出缺陷的执行：被驳回的评审，或报告上游缺陷的步骤。主管自行追加时必填。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        execution_id: Option<Id>,
        assessment: String,
        acceptance_requirements: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowChangeSet {
    pub plan_revision_id: Id,
    pub operations: Vec<WorkflowChangeOperation>,
    pub reason: String,
}
impl StepDefinition {
    pub fn clear_compiled_access(&mut self) {
        self.access.writable_paths.clear();
        self.access.read_only_paths.clear();
        self.access.tool_refs.clear();
    }
}

impl WorkflowChangeSet {
    /// 依据本流程内一次执行的结论追加修复：返工策略和执行编号。
    pub fn cited_repair(&self) -> Option<(&str, &str)> {
        match self.operations.as_slice() {
            [
                WorkflowChangeOperation::AppendRepair {
                    policy,
                    execution_id: Some(execution),
                    ..
                },
            ] => Some((policy, execution)),
            _ => None,
        }
    }

    /// The saved project configuration a change adopts, when it does nothing else.
    pub fn saved_runtime(&self) -> Option<&str> {
        match self.operations.as_slice() {
            [WorkflowChangeOperation::AdoptProjectRuntime { configuration_ref }] => {
                Some(configuration_ref)
            }
            _ => None,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.operations.iter().any(|op| {
            matches!(
                op,
                WorkflowChangeOperation::SetRuntime { .. }
                    | WorkflowChangeOperation::AdoptProjectRuntime { .. }
            )
        }) {
            require(self.operations.len() == 1, "实例运行环境只能单独变更")?;
        }
        for op in &self.operations {
            if let WorkflowChangeOperation::AppendRepair {
                assessment,
                acceptance_requirements,
                ..
            } = op
            {
                require(self.operations.len() == 1, "追加修复只能单独变更")?;
                require(
                    !assessment.trim().is_empty() && !acceptance_requirements.trim().is_empty(),
                    "追加修复须写明 assessment 和 acceptance_requirements",
                )?;
            }
        }
        require(
            !self.plan_revision_id.is_empty()
                && !self.reason.trim().is_empty()
                && !self.operations.is_empty(),
            "变更需要计划、理由以及至少一项类型化操作",
        )
    }
}

impl WorkflowDefinition {
    /// Pure graph edit shared by execution revisions and isolated improvement candidates.
    /// Callers validate the result and enforce their own grants before committing it.
    pub fn apply_graph_operation(&mut self, op: &WorkflowChangeOperation) -> Result<()> {
        match op {
            WorkflowChangeOperation::SetReviewPolicies {
                rework_policies,
                review_policies,
            } => {
                self.rework_policies = rework_policies.clone();
                self.review_policies = review_policies.clone();
            }
            WorkflowChangeOperation::UpsertStep { step } => {
                if let Some(slot) = self.steps.iter_mut().find(|s| {
                    (!step.node_id.is_empty() && s.node_id == step.node_id) || s.key == step.key
                }) {
                    let mut next = step.clone();
                    if next.node_id.is_empty() {
                        next.node_id = slot.node_id.clone();
                    }
                    *slot = next;
                } else {
                    let mut added = step.clone();
                    self.mount_for_added(&mut added)?;
                    self.steps.push(added);
                }
            }
            WorkflowChangeOperation::RemoveStep { node_id } => {
                require(
                    self.steps.iter().any(|s| &s.node_id == node_id),
                    "删除的节点不存在",
                )?;
                self.steps.retain(|s| &s.node_id != node_id);
            }
            WorkflowChangeOperation::BindInput {
                node_id,
                input,
                binding,
            } => {
                let s = self
                    .steps
                    .iter_mut()
                    .find(|s| &s.node_id == node_id)
                    .ok_or_else(|| err("not_found", "输入绑定节点不存在"))?;
                s.inputs.insert(input.clone(), binding.clone());
            }
            _ => return Err(err("invalid_workflow", "不支持的结构变更操作")),
        }
        Ok(())
    }

    pub fn assign_node_ids(&mut self, definition: &str) {
        let definition = parse_source_reference(definition)
            .map(|(identity, _)| identity)
            .unwrap_or(definition);
        for stage in &mut self.stages {
            if stage.node_id.is_empty() {
                stage.node_id = workflow_node_id(definition, "stage", &stage.key);
            }
        }
        for step in &mut self.steps {
            if step.node_id.is_empty() {
                step.node_id = workflow_node_id(definition, "step", &step.key);
            }
        }
    }

    /// Includes scheduling edges and value/rule references. Conservative invalidation is safe.
    pub fn impacted_nodes(&self, seeds: &BTreeSet<String>) -> BTreeSet<String> {
        let mut affected = seeds.clone();
        loop {
            let before = affected.len();
            for step in &self.steps {
                let dependencies = step.dependencies.iter().any(|k| affected.contains(k));
                let values = serde_json::to_value(step).unwrap_or_default();
                fn refers(v: &serde_json::Value, keys: &BTreeSet<String>) -> bool {
                    match v {
                        // A constant is content. A step it names is not one it reads.
                        serde_json::Value::Object(map)
                            if map.get("type").is_some_and(|t| t == "constant") =>
                        {
                            false
                        }
                        serde_json::Value::Object(map) => map.iter().any(|(k, v)| {
                            (["step", "first", "second", "author", "reviewer"]
                                .contains(&k.as_str())
                                && v.as_str().is_some_and(|s| keys.contains(s)))
                                || refers(v, keys)
                        }),
                        serde_json::Value::Array(a) => a.iter().any(|v| refers(v, keys)),
                        _ => false,
                    }
                }
                if dependencies || refers(&values, &affected) {
                    affected.insert(step.key.clone());
                }
            }
            if affected.len() == before {
                return affected;
            }
        }
    }
}
