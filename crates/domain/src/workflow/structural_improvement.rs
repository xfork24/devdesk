//! A long-lived workflow improvement may refine explicitly delegated hand-offs.
//! Executor rights, delivery contracts and required approvals stay with the source.
use crate::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuralGrant {
    pub editable_steps: BTreeSet<String>,
    #[serde(default)]
    pub optional_steps: BTreeSet<String>,
    #[serde(default)]
    pub alternative_roles: BTreeMap<String, BTreeSet<Id>>,
    pub max_added_steps: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuralProposal {
    pub evidence_digest: String,
    pub expected_behavior: String,
    pub impact: String,
    pub change: WorkflowChangeSet,
}

fn worker(step: &StepDefinition) -> bool {
    matches!(step.executor, StepExecutor::Agent { role_ref: Some(_) })
        && step.access == StepAccess::default()
        && step.confirmation == ConfirmationPolicy::Automatic
        && step.condition == CompletionRule::Always
        && step.completion == CompletionRule::Always
        && !step.allow_completion_override
}

fn by_key(doc: &WorkflowDefinition) -> BTreeMap<&str, &StepDefinition> {
    doc.steps.iter().map(|s| (s.key.as_str(), s)).collect()
}

impl StructuralGrant {
    pub fn validate(&self, doc: &WorkflowDefinition) -> Result<()> {
        let steps = by_key(doc);
        require((1..=16).contains(&self.editable_steps.len()) && self.max_added_steps<=8
            && self.editable_steps.iter().all(|k|steps.get(k.as_str()).is_some_and(|s|worker(s)))
            && self.optional_steps.is_subset(&self.editable_steps)
            && self.alternative_roles.iter().all(|(key,roles)| self.editable_steps.contains(key)
              && (1..=4).contains(&roles.len()) && roles.iter().all(|role|doc.steps.iter().any(|s|
                worker(s) && matches!(&s.executor,StepExecutor::Agent{role_ref:Some(id)} if id==role)
                && s.harness_permission_ref==steps[key.as_str()].harness_permission_ref
                && s.sandbox_permission_ref==steps[key.as_str()].sandbox_permission_ref))),
            "结构授权只能选择已绑定且没有额外访问权限的普通 Agent 步骤")
    }

    pub fn preview(
        &self,
        original: &WorkflowDefinition,
        base: &str,
        evidence: &str,
        proposal: &StructuralProposal,
    ) -> Result<(WorkflowDefinition, Value)> {
        self.validate(original)?;
        let change = &proposal.change;
        change.validate()?;
        require(
            change.plan_revision_id == base
                && !evidence.is_empty()
                && proposal.evidence_digest == evidence
                && change.operations.len() <= 16
                && [
                    &change.reason,
                    &proposal.expected_behavior,
                    &proposal.impact,
                ]
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 4096),
            "结构候选必须绑定基线、证据、变更原因、预期和影响，最多 16 项操作",
        )?;
        original.validate()?;
        let mut before = original.clone();
        before.assign_node_ids(base);
        let mut after = before.clone();
        for op in &change.operations {
            after.apply_graph_operation(op)?;
        }
        after.assign_node_ids(base);
        after.validate()?;
        let old = by_key(&before);
        let new = by_key(&after);
        let added = new
            .keys()
            .filter(|key| !old.contains_key(**key))
            .copied()
            .collect::<BTreeSet<_>>();
        let removed = old
            .keys()
            .filter(|key| !new.contains_key(**key))
            .copied()
            .collect::<BTreeSet<_>>();
        require(
            added.len() <= self.max_added_steps
                && removed.iter().all(|k| self.optional_steps.contains(*k))
                && after.review_policies == before.review_policies
                && after
                    .rework_policies
                    .keys()
                    .eq(before.rework_policies.keys()),
            "结构候选不可删除必需步骤、替换评审路径或超过授权",
        )?;
        let mut changed: BTreeSet<String> = removed.iter().map(|k| k.to_string()).collect();
        for (key, rule) in &after.rework_policies {
            let prior = &before.rework_policies[key];
            if rule != prior {
                require(
                    added.contains(rule.entry_step.as_str())
                        && new
                            .get(prior.entry_step.as_str())
                            .is_some_and(|s| after.ancestors(s).contains(rule.entry_step.as_str()))
                        && prior.allowed_targets == rule.allowed_targets
                        && prior.max_reworks == rule.max_reworks,
                    "仅可将恢复入口前移至新增核验，原恢复目标及预算必须保留",
                )?;
                changed.insert(prior.entry_step.clone());
            }
        }
        for step in &after.steps {
            let key = step.key.as_str();
            let prior = old.get(key).copied();
            if prior == Some(step) {
                continue;
            }
            changed.insert(step.key.clone());
            let template = if let Some(source) = prior {
                require(
                    self.editable_steps.contains(key) && step.node_id == source.node_id,
                    "结构操作改变了未授权节点或节点身份",
                )?;
                let preserved = after.ancestors(step);
                require(
                    before
                        .ancestors(source)
                        .iter()
                        .all(|dep| removed.contains(dep) || preserved.contains(dep)),
                    "结构操作丢失必需依赖",
                )?;
                source
            } else {
                require(
                    step.node_id == workflow_node_id(parse_source_reference(base)?.0, "step", key)
                        && before.steps.iter().all(|s| s.node_id != step.node_id)
                        && after.steps.iter().any(|s| {
                            old.contains_key(s.key.as_str()) && after.ancestors(s).contains(key)
                        }),
                    "新增步骤必须有独立稳定身份且参与后续交付",
                )?;
                self.editable_steps
                    .iter()
                    .map(|k| old[k.as_str()])
                    .find(|s| {
                        let mut template = (*s).clone();
                        template.key.clone_from(&step.key);
                        template.node_id.clone_from(&step.node_id);
                        template.name.clone_from(&step.name);
                        template
                            .task_instructions
                            .clone_from(&step.task_instructions);
                        template.dependencies.clone_from(&step.dependencies);
                        template.inputs.clone_from(&step.inputs);
                        template == *step
                    })
                    .ok_or_else(|| {
                        err(
                            "permission_denied",
                            "新增步骤需沿用已委托步骤的完整执行与交付约束",
                        )
                    })?
            };
            let mut allowed = template.clone();
            if prior.is_none() {
                allowed.key.clone_from(&step.key);
                allowed.node_id.clone_from(&step.node_id);
                allowed.name.clone_from(&step.name);
            } else if step.executor != allowed.executor {
                require(
                    matches!(&step.executor,StepExecutor::Agent{role_ref:Some(r)}
                    if self.alternative_roles.get(key).is_some_and(|roles|roles.contains(r))),
                    "角色替换未获授权",
                )?;
                allowed.executor.clone_from(&step.executor);
            }
            allowed.dependencies.clone_from(&step.dependencies);
            allowed
                .task_instructions
                .clone_from(&step.task_instructions);
            for (port, binding) in &step.inputs {
                if allowed.inputs.get(port) == Some(binding) {
                    continue;
                }
                let InputBinding::Source { source } = binding else {
                    return Err(err("permission_denied", "不能新增外部材料或常量"));
                };
                let producer = new
                    .get(source.step.as_str())
                    .ok_or_else(|| err("invalid_workflow", "交接缺少来源步骤"))?;
                require(
                    added.contains(source.step.as_str())
                        && source.pointer.is_empty()
                        && step.dependencies.contains(&source.step),
                    "变更的输入必须来自新增的直接上游",
                )?;
                if let Some(previous) = allowed.inputs.get(port) {
                    let InputBinding::Source { source: origin } = previous else {
                        return Err(err("permission_denied", "不能改写冻结材料"));
                    };
                    require(
                        origin.pointer.is_empty()
                            && producer.inputs.values().any(|b| b == previous)
                            && old
                                .get(origin.step.as_str())
                                .and_then(|s| s.outputs.get(&origin.port))
                                .is_some_and(|contract| {
                                    Some(contract) == producer.outputs.get(&source.port)
                                }),
                        "重绑交付必须保留原始输入和交付类型",
                    )?;
                }
                allowed.inputs.insert(port.clone(), binding.clone());
            }
            require(
                allowed == *step,
                "不能改变访问权限、审核、交付合同或其他冻结字段",
            )?;
        }
        require(!changed.is_empty(), "候选没有实际结构变化")?;
        let mut affected = before.impacted_nodes(&changed);
        affected.extend(after.impacted_nodes(&changed));
        let invalidated = before
            .steps
            .iter()
            .filter(|s| affected.contains(&s.key))
            .map(|s| (&s.node_id, s.outputs.keys().collect::<Vec<_>>()))
            .collect::<BTreeMap<_, _>>();
        let gates = after
            .steps
            .iter()
            .filter(|s| affected.contains(&s.key) && s.confirmation == ConfirmationPolicy::Human)
            .map(|s| &s.node_id)
            .collect::<Vec<_>>();
        let resources = after
            .steps
            .iter()
            .filter(|s| affected.contains(&s.key))
            .map(|s| (&s.node_id, (&s.executor, &s.budget, &s.access)))
            .collect::<BTreeMap<_, _>>();
        let summary = json!({"version":1,"rollback_ref":base,"evidence_digest":evidence,"proposal_digest":configuration_hash(proposal),
           "document_digest":configuration_hash(&json!(after)),"added":added,"removed":removed,"changed":changed,
           "affected":affected,"invalidated":invalidated,"human_gates":gates,"resources":resources,"requires_independent_review":true});
        Ok((after, summary))
    }
}
