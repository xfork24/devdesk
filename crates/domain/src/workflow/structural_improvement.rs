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

/// A tool step the coordinator may amend with more argument references, never retarget.
/// Steps that carry a human decision stay with their owners.
pub fn amendable_tool(step: &StepDefinition) -> bool {
    matches!(step.executor, StepExecutor::Tool { .. })
        && step.access == StepAccess::default()
        && step.confirmation == ConfirmationPolicy::Automatic
        && step.condition == CompletionRule::Always
        && step.completion == CompletionRule::Always
        && !step.allow_completion_override
        && !step
            .tags
            .iter()
            .any(|t| t.starts_with("required-decision:") || t.starts_with("business-decision:"))
}

/// The argument references `next` adds to `prior`, when it changes nothing else about the
/// tool call: same tool, same output mapping, every existing argument untouched.
pub fn appended_arguments<'a>(
    prior: &'a StepExecutor,
    next: &'a StepExecutor,
) -> Option<Vec<(&'a String, &'a InputBinding)>> {
    let (
        StepExecutor::Tool {
            tool_ref: tool,
            arguments: before,
            output_mapping: mapping,
        },
        StepExecutor::Tool {
            tool_ref: next_tool,
            arguments: after,
            output_mapping: next_mapping,
        },
    ) = (prior, next)
    else {
        return None;
    };
    (tool == next_tool
        && mapping == next_mapping
        && before
            .iter()
            .all(|(name, binding)| after.get(name) == Some(binding)))
    .then(|| {
        after
            .iter()
            .filter(|(name, _)| !before.contains_key(*name))
            .collect()
    })
}

fn keeps_access(original: &WorkflowDefinition, change: &WorkflowChangeSet) -> Result<()> {
    let widened = change
        .operations
        .iter()
        .filter_map(|op| match op {
            WorkflowChangeOperation::UpsertStep { step } => Some(step),
            _ => None,
        })
        .filter(|step| {
            step.access != StepAccess::default()
                && !original
                    .steps
                    .iter()
                    .any(|prior| prior.executor == step.executor && prior.access == step.access)
        })
        .map(|step| step.key.as_str())
        .collect::<Vec<_>>();
    require(
        widened.is_empty(),
        format!(
            "计划变更不能自定工具列表或资源范围，由人批准也不行：{}。请删去这些步骤的 access，或照抄计划中执行者相同的步骤。收到工作区快照的新增 Agent 步骤由平台自动挂载",
            widened.join("、")
        ),
    )
}

/// Names every input a revision gives a value or material of its own instead of a delivery.
fn unlinked_inputs(after: &WorkflowDefinition, old: &BTreeMap<&str, &StepDefinition>) -> String {
    let mut found = Vec::new();
    for step in &after.steps {
        let prior = old.get(step.key.as_str());
        for (port, binding) in &step.inputs {
            let kind = match binding {
                InputBinding::Constant { .. } => "constant",
                InputBinding::Material { .. } => "material",
                _ => continue,
            };
            if prior.and_then(|prior| prior.inputs.get(port)) != Some(binding) {
                found.push(format!("步骤 {} 的输入 {port}（{kind}）", step.key));
            }
        }
    }
    format!(
        "不能新增外部材料或常量：{}。自动修订中新增的绑定只接受 type=source，且来自本次新增并写入 dependencies 的上游步骤。补充说明写进 task_instructions",
        found.join("、")
    )
}

fn by_key(doc: &WorkflowDefinition) -> BTreeMap<&str, &StepDefinition> {
    doc.steps.iter().map(|s| (s.key.as_str(), s)).collect()
}

impl StructuralGrant {
    /// Minimal authority for one existing automatic consumer. No new role,
    /// removed node, permission change or replacement of frozen arguments.
    pub fn handoff(doc: &WorkflowDefinition, consumer: &str) -> Result<Self> {
        let step = doc
            .steps
            .iter()
            .find(|s| s.key == consumer)
            .ok_or_else(|| err("invalid_params", "授权的交接步骤不在当前流程"))?;
        require(
            amendable_tool(step) && !step.dependencies.is_empty(),
            "只允许已有上游交付且没有人审或额外权限的工具交接",
        )?;
        let grant = Self {
            editable_steps: BTreeSet::from([consumer.into()]),
            optional_steps: BTreeSet::new(),
            alternative_roles: BTreeMap::new(),
            max_added_steps: 0,
        };
        grant.validate(doc)?;
        Ok(grant)
    }

    pub fn validate(&self, doc: &WorkflowDefinition) -> Result<()> {
        let steps = by_key(doc);
        require(!self.editable_steps.is_empty()
            && self.editable_steps.iter().all(|k|steps.get(k.as_str()).is_some_and(|s|worker(s)||amendable_tool(s)))
            && self.optional_steps.is_subset(&self.editable_steps)
            && self.alternative_roles.iter().all(|(key,roles)| self.editable_steps.contains(key)
              && !roles.is_empty() && roles.iter().all(|role|doc.steps.iter().any(|s|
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
                && [
                    &change.reason,
                    &proposal.expected_behavior,
                    &proposal.impact,
                ]
                .iter()
                .all(|s| !s.trim().is_empty()),
            "结构候选必须绑定基线、证据、变更原因、预期和影响",
        )?;
        let (after, mut summary) = self.analyze(original, base, change)?;
        summary["evidence_digest"] = json!(evidence);
        summary["proposal_digest"] = json!(configuration_hash(proposal));
        Ok((after, summary))
    }

    /// Reuse the structural checks for a single run. Nodes from the admitted
    /// graph remain mandatory and we never grant optional steps or new roles.
    pub fn runtime_revision(
        original: &WorkflowDefinition,
        workflow_ref: &str,
        change: &WorkflowChangeSet,
    ) -> Result<Value> {
        change.validate()?;
        require(
            change.operations.iter().all(|op| {
                matches!(
                    op,
                    WorkflowChangeOperation::UpsertStep { .. }
                        | WorkflowChangeOperation::BindInput { .. }
                )
            }),
            "自动修订仅允许补充执行步骤、依赖与交接，原授权和审核保持不变",
        )?;
        keeps_access(original, change)?;
        // Compare source contracts. The compiler derives tool lists and path
        // access again, and the caller must compare the resolved locks too.
        let mut document = original.clone();
        for step in &mut document.steps {
            step.clear_compiled_access();
        }
        let mut operations = change.clone();
        for op in &mut operations.operations {
            if let WorkflowChangeOperation::UpsertStep { step } = op {
                step.clear_compiled_access();
            }
        }
        let grant = Self {
            editable_steps: document
                .steps
                .iter()
                .filter(|s| worker(s) || amendable_tool(s))
                .map(|s| s.key.clone())
                .collect(),
            optional_steps: BTreeSet::new(),
            alternative_roles: BTreeMap::new(),
            // The caller demands new evidence for every revision; that ends a loop.
            max_added_steps: usize::MAX,
        };
        grant.validate(&document)?;
        let (_, summary) = grant.analyze(&document, workflow_ref, &operations)?;
        Ok(summary)
    }

    /// What a change does that a manager may not make on its own. A person who approves
    /// the exact change may remove a step or replace a frozen argument, never widen access.
    pub fn signed_revision(
        original: &WorkflowDefinition,
        after: &WorkflowDefinition,
        change: &WorkflowChangeSet,
    ) -> Result<Value> {
        keeps_access(original, change)?;
        let old = by_key(original);
        let new = by_key(after);
        let added = new
            .keys()
            .filter(|key| !old.contains_key(**key))
            .collect::<Vec<_>>();
        let removed = old
            .keys()
            .filter(|key| !new.contains_key(**key))
            .collect::<Vec<_>>();
        let changed = new
            .iter()
            .filter(|(key, step)| old.get(**key) != Some(*step))
            .map(|(key, _)| key)
            .chain(removed.iter().copied())
            .collect::<BTreeSet<_>>();
        require(!changed.is_empty(), "候选没有实际结构变化")?;
        let gates = after
            .steps
            .iter()
            .filter(|step| step.confirmation == ConfirmationPolicy::Human)
            .map(|step| &step.node_id)
            .collect::<Vec<_>>();
        Ok(json!({"added":added,"removed":removed,"changed":changed,"human_gates":gates}))
    }

    fn analyze(
        &self,
        original: &WorkflowDefinition,
        base: &str,
        change: &WorkflowChangeSet,
    ) -> Result<(WorkflowDefinition, Value)> {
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
        // A single preview can touch multiple frozen steps. Report all of
        // them together so the manager does not retry one subset at a time.
        let locked = after
            .steps
            .iter()
            .filter(|step| {
                !self.editable_steps.contains(&step.key)
                    && old
                        .get(step.key.as_str())
                        .is_some_and(|source| *source != *step)
            })
            .map(|step| step.key.as_str())
            .take(12)
            .collect::<Vec<_>>();
        require(
            locked.is_empty(),
            format!(
                "当前计划不允许改写这些步骤：{}。不要对这些节点重复预演。验收建议可在核对交付时使用，保留已签范围。",
                locked.join("、")
            ),
        )?;
        for step in &after.steps {
            let key = step.key.as_str();
            let prior = old.get(key).copied();
            if prior == Some(step) {
                continue;
            }
            changed.insert(step.key.clone());
            let preserved = after.ancestors(step);
            let check = |template: &StepDefinition| -> Result<()> {
                // A split inherits the prerequisites of the same template that
                // authorizes its inputs and execution, including indirect reviews.
                require(
                    before
                        .ancestors(template)
                        .iter()
                        .all(|dep| removed.contains(dep) || preserved.contains(dep)),
                    "结构操作丢失必需依赖",
                )?;
                let mut allowed = template.clone();
                if prior.is_none() {
                    allowed.key.clone_from(&step.key);
                    allowed.node_id.clone_from(&step.node_id);
                    allowed.name.clone_from(&step.name);
                } else if step.executor != allowed.executor {
                    if let Some(added) = appended_arguments(&allowed.executor, &step.executor) {
                        // An existing step may take more references to data it can already
                        // reach: the workflow's own input or an upstream step. Nothing else.
                        for (name, binding) in added {
                            let InputBinding::Source { source } = binding else {
                                return Err(err(
                                    "permission_denied",
                                    "新增参数只能引用输入或上游交付",
                                ));
                            };
                            require(
                                if source.step == "$input" {
                                    after.inputs.contains_key(&source.port)
                                } else {
                                    old.contains_key(source.step.as_str())
                                        && preserved.contains(source.step.as_str())
                                },
                                format!("参数 {name} 只能引用流程输入或本步骤的上游交付"),
                            )?;
                        }
                    } else {
                        require(
                            matches!(&step.executor,StepExecutor::Agent{role_ref:Some(r)}
                        if self.alternative_roles.get(key).is_some_and(|roles|roles.contains(r))),
                            "角色替换未获授权",
                        )?;
                    }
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
                        return Err(err("permission_denied", unlinked_inputs(&after, &old)));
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
                Ok(())
            };
            if let Some(source) = prior {
                require(
                    step.node_id == source.node_id,
                    format!("步骤 {key} 的 node_id 必须与原节点一致"),
                )?;
                check(source)?;
            } else {
                require(
                    step.node_id == workflow_node_id(parse_source_reference(base)?.0, "step", key)
                        && before.steps.iter().all(|s| s.node_id != step.node_id)
                        && after.steps.iter().any(|s| {
                            old.contains_key(s.key.as_str()) && after.ancestors(s).contains(key)
                        }),
                    "新增步骤必须有独立稳定身份且参与后续交付",
                )?;
                // Match the complete delegation, including its inputs. Choosing a
                // shape first makes acceptance depend on unrelated step names.
                require(
                    // A new step may copy a delegated Agent step, never a tool call.
                    self.editable_steps.iter().any(|k| {
                        !amendable_tool(old[k.as_str()]) && check(old[k.as_str()]).is_ok()
                    }),
                    "新增步骤需沿用同一已委托步骤的完整输入、执行与交付约束",
                )?;
            }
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
        let summary = json!({"version":1,"rollback_ref":base,
           "document_digest":configuration_hash(&json!(after)),"added":added,"removed":removed,"changed":changed,
           "affected":affected,"invalidated":invalidated,"human_gates":gates,"resources":resources,"requires_independent_review":true});
        Ok((after, summary))
    }
}
