//! Business rework uses immutable previews and a shared logical-work CAS budget.
use crate::{
    concurrency::*,
    governance::record,
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_facts::FactSelection,
    workflow_resources::{WorkflowResources, version},
    workflow_start::queued_execution,
    *,
};
use std::collections::{BTreeMap, BTreeSet};

// A dependency can invalidate a queued step's future inputs before that step
// has ever run. A fresh assignee must not receive the producer's repair task.
pub(crate) fn has_prior_attempt(step: &StepExecution) -> bool {
    step.started.is_some()
        || step.status != StepExecutionStatus::Queued
        || step.round > 1
        || step.retry_of.is_some()
        || !step.outputs.is_empty()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReworkSelection {
    policy: String,
    target: ReworkTarget,
    review_instance_id: Id,
    review_execution_id: Id,
    report_output_id: Id,
    #[serde(default)]
    producer_output_id: Option<Id>,
    #[serde(default)]
    checkpoint_ref: Option<Id>,
    #[serde(default)]
    baseline_output_id: Option<Id>,
    assessment: String,
    acceptance_requirements: String,
}

/// The selection names a policy the plan declares and a target that policy allows.
fn require_declared_policy(
    document: &WorkflowDefinition,
    selection: &ReworkSelection,
) -> Result<()> {
    let mut problems = Problems::default();
    problems.check(require(
        !selection.assessment.trim().is_empty()
            && !selection.acceptance_requirements.trim().is_empty(),
        "rework.assessment 和 rework.acceptance_requirements 须为非空文本，写明根因、影响范围、选择理由及验收要求",
    ));
    let targets = |policy: &ReworkPolicy| {
        policy
            .allowed_targets
            .iter()
            .filter_map(|target| json!(target).as_str().map(str::to_owned))
            .collect::<Vec<_>>()
            .join(" 或 ")
    };
    match document.rework_policies.get(&selection.policy) {
        Some(policy) => {
            problems.check(require(
                policy.allowed_targets.contains(&selection.target),
                format!(
                    "Workflow 未允许所选返工方式：策略 {} 的 rework.target 只能是 {}",
                    selection.policy,
                    targets(policy)
                ),
            ));
        }
        None => {
            let declared = document
                .rework_policies
                .iter()
                .map(|(name, policy)| {
                    let reviews = document
                        .review_policies
                        .values()
                        .filter(|review| &review.rework_policy == name)
                        .map(|review| review.review_step.as_str())
                        .collect::<Vec<_>>();
                    format!(
                        "{name}（评审步骤 {}，target 可填 {}）",
                        reviews.join("、"),
                        targets(policy)
                    )
                })
                .collect::<Vec<_>>();
            let choices = if declared.is_empty() {
                "本流程没有声明返工策略，不能用本工具，请按 workflow.inspect 的 possible_actions 办理"
                    .to_owned()
            } else {
                format!("本流程声明的策略：{}", declared.join("；"))
            };
            problems.add(err(
                "invalid_params",
                format!(
                    "未声明的返工策略 {}。rework.policy 填驳回本次交付的评审步骤所绑定的策略名。{choices}",
                    selection.policy
                ),
            ));
        }
    }
    problems.settle()
}

#[test]
fn an_undeclared_rework_policy_lists_the_declared_ones() {
    let document: WorkflowDefinition = serde_json::from_value(json!({"schema_version":6,
        "steps":[],
        "rework_policies":{"redo":{"entry_step":"build","allowed_targets":["producer_step"],"max_reworks":2}},
        "review_policies":{"r":{"review_step":"check","rework_policy":"redo",
            "rejected_when":{"op":"always"},"allow_human_approval":false}}}))
    .unwrap();
    let selection = |policy: &str, target: &str| -> ReworkSelection {
        serde_json::from_value(
            json!({"policy":policy,"target":target,"review_instance_id":"i",
            "review_execution_id":"e","report_output_id":"o","assessment":"a",
            "acceptance_requirements":"b"}),
        )
        .unwrap()
    };
    require_declared_policy(&document, &selection("redo", "producer_step")).unwrap();
    let refused =
        require_declared_policy(&document, &selection("standard", "producer_step")).unwrap_err();
    assert_eq!(refused.code, "invalid_params");
    for part in [
        "未声明的返工策略 standard",
        "redo（评审步骤 check，target 可填 producer_step）",
    ] {
        assert!(refused.message.contains(part), "{part}: {refused:?}");
    }
    let refused =
        require_declared_policy(&document, &selection("redo", "child_workflow")).unwrap_err();
    assert!(
        refused.message.contains("只能是 producer_step"),
        "{refused:?}"
    );
}

pub(crate) fn budget_id(instance: &ConfiguredWorkflowInstance, policy: &str) -> Id {
    format!(
        "rework-budget:{}",
        configuration_hash(&json!([
            instance.root_instance_id,
            instance.owner_id,
            policy
        ]))
    )
}

fn compact_review_history(mut row: Value) -> Value {
    for field in ["assessment", "acceptance_requirements"] {
        row["record"]["action"][field] = json!(
            row["record"]["action"][field]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(256)
                .collect::<String>()
        );
    }
    row
}

/// Where a rejection report says its rework starts.
pub(crate) struct RejectionEntry {
    pub step: String,
    /// The other steps this review can send work back to. Starting at one of them repeats work
    /// the report does not ask for, or leaves out work it does ask for.
    pub others: BTreeSet<String>,
    reads: ReadSet,
}

impl RejectionEntry {
    fn require(&self, instance: &ConfiguredWorkflowInstance, chosen: &str) -> Result<()> {
        if !self.others.contains(chosen) {
            return Ok(());
        }
        let output = instance
            .steps
            .iter()
            .find(|step| step.step == self.step)
            .and_then(|step| step.outputs.values().next())
            .map_or("", String::as_str);
        Err(err(
            "invalid_params",
            format!(
                "评审报告已写明本次返工从步骤 {} 开始，不能从 {chosen} 开始。producer_output_id 改填 {output}",
                self.step
            ),
        ))
    }
}

impl Engine {
    /// What the step produced last. A failed or stopped attempt holds nothing itself, but its
    /// successor still has to see the work that attempt was to correct.
    pub(crate) fn last_step_outputs(
        &self,
        commit: &mut WorkflowCommit<'_>,
        instance: &str,
        step: &StepExecution,
    ) -> Result<BTreeMap<String, Id>> {
        if !step.outputs.is_empty() {
            return Ok(step.outputs.clone());
        }
        let history = one(
            self.store.as_ref(),
            "workflow_last_outputs",
            &json!([instance, step.node_id]).to_string(),
        )?;
        commit.witness([version(&history)])?;
        Ok(history
            .value
            .as_ref()
            .map(|row| {
                serde_json::from_value(row["data"]["outputs"].clone())
                    .map_err(|e| err("storage", e.to_string()))
            })
            .transpose()?
            .unwrap_or_default())
    }
    /// The step the rejecting report names. A policy without `rework_from` names none.
    pub(crate) fn rejection_entry(
        &self,
        review: &WorkflowResources,
        policy: &ReviewPolicy,
    ) -> Result<Option<RejectionEntry>> {
        if policy.rework_from.is_empty() {
            return Ok(None);
        }
        let document = &review.instance.plan.document;
        let default = &document
            .rework_policies
            .get(&policy.rework_policy)
            .ok_or_else(|| err("storage", "评审的返工策略缺失"))?
            .entry_step;
        let default = document
            .authoring_step(default)
            .map_or(default, |step| &step.key);
        let mut selection = FactSelection::default();
        for entry in &policy.rework_from {
            selection.rule(&entry.when);
        }
        let facts = review.selected_facts(self.store.as_ref(), &selection)?;
        let step = policy
            .rework_from
            .iter()
            .find(|entry| entry.when.evaluate(&facts.facts))
            .map_or(default, |entry| &entry.step)
            .clone();
        let others = policy
            .rework_from
            .iter()
            .map(|entry| &entry.step)
            .chain([default])
            .filter(|key| **key != step)
            .cloned()
            .collect();
        Ok(Some(RejectionEntry {
            step,
            others,
            reads: facts.reads,
        }))
    }

    pub(crate) fn review_repair_history(
        &self,
        root: &WorkflowHeaderFacts,
        policy: &str,
    ) -> Result<ResourceSnapshot> {
        let mut snapshot = one(
            self.store.as_ref(),
            "workflow_repair_history",
            &json!([root.instance.project_id, budget_id(&root.instance, policy)]).to_string(),
        )?;
        if let Some(Value::Array(rows)) = snapshot.value.take() {
            snapshot.value = Some(Value::Array(
                rows.into_iter().map(compact_review_history).collect(),
            ));
        }
        Ok(snapshot)
    }

    pub(crate) fn reopen_rework_owner(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
    ) -> Result<()> {
        let owner =
            crate::work_owners::WorkOwnerFacts::read(self.store.as_ref(), &root.instance.owner_id)?;
        commit.witness(owner.read_set.versions().iter().cloned())?;
        Ok(())
    }
    fn policy_repair_steps(root: &WorkflowHeaderFacts, key: &str) -> BTreeSet<String> {
        let doc = &root.instance.plan.document;
        let area = doc.impacted_nodes(&BTreeSet::from([doc.rework_policies[key]
            .entry_step
            .clone()]));
        let review_steps = doc
            .review_policies
            .values()
            .map(|p| p.review_step.as_str())
            .collect::<BTreeSet<_>>();
        doc.review_policies
            .values()
            .filter(|p| p.rework_policy == key)
            .filter_map(|p| doc.steps.iter().find(|s| s.key == p.review_step))
            .flat_map(|s| doc.ancestors(s))
            .filter(|s| area.contains(*s) && !review_steps.contains(*s))
            .map(str::to_owned)
            .collect()
    }
    /// The policies whose budget a rework of `affected` uses. A rejection uses
    /// the budget of the review that gave it. A rework nobody rejected uses the
    /// budgets of the reviews that already judged these steps, or else of the
    /// next one. A later review that never ran has sent nothing back.
    fn charged_policies(
        member: &WorkflowHeaderFacts,
        affected: &BTreeSet<String>,
        rejected_by: Option<&str>,
    ) -> Vec<String> {
        let doc = &member.instance.plan.document;
        let overlapping: Vec<&String> = doc
            .rework_policies
            .keys()
            .filter(|key| !Self::policy_repair_steps(member, key).is_disjoint(affected))
            .collect();
        if let Some(policy) = rejected_by {
            return overlapping
                .into_iter()
                .filter(|key| *key == policy)
                .cloned()
                .collect();
        }
        let reviews = |key: &str| -> Vec<&StepDefinition> {
            doc.review_policies
                .values()
                .filter(|p| p.rework_policy == key)
                .filter_map(|p| doc.steps.iter().find(|s| s.key == p.review_step))
                .collect()
        };
        let ran = |step: &StepDefinition| {
            member.instance.steps.iter().any(|e| {
                e.step == step.key
                    && (e.started.is_some()
                        || e.round > 1
                        || e.sequence > 1
                        || e.status != StepExecutionStatus::Queued)
            })
        };
        let comes_after_another = |key: &String| {
            reviews(key).iter().all(|review| {
                let before = doc.ancestors(review);
                overlapping
                    .iter()
                    .filter(|other| **other != key)
                    .flat_map(|other| reviews(other))
                    .any(|other| before.contains(other.key.as_str()))
            })
        };
        overlapping
            .iter()
            .filter(|key| reviews(key).into_iter().any(ran) || !comes_after_another(key))
            .map(|key| (*key).clone())
            .collect()
    }

    pub(crate) fn rework_budget_view(
        &self,
        root: &WorkflowHeaderFacts,
        key: &str,
    ) -> Result<(ResourceSnapshot, Value)> {
        let policy = &root.instance.plan.document.rework_policies[key];
        // Stable through execution, child and plan replacement, and step renames.
        let id = budget_id(&root.instance, key);
        let selected = one(self.store.as_ref(), "governance", &id)?;
        let used = selected
            .value
            .as_ref()
            .and_then(|r| r["data"]["used"].as_u64())
            .unwrap_or(0);
        let adopted = selected.value.is_some();
        let revision = selected.revision;
        Ok((
            selected,
            json!({"id":id,"policy":key,"used":used,"limit":policy.max_reworks,
            "remaining":policy.max_reworks.saturating_sub(used),"history_baseline_known":adopted,"revision":revision}),
        ))
    }

    /// Finalized effects are append-only. This also applies to descendants
    /// invalidated through an invocation, not just the selected workflow.
    pub(crate) fn preserve_finalized_effects(
        instance: &ConfiguredWorkflowInstance,
        affected: impl Fn(&StepExecution) -> bool,
    ) -> Result<()> {
        for execution in instance.steps.iter().filter(|e| affected(e)) {
            if matches!(
                execution.status,
                StepExecutionStatus::Queued
                    | StepExecutionStatus::Skipped
                    | StepExecutionStatus::Failed
                    | StepExecutionStatus::Cancelled
            ) {
                continue;
            }
            let Some(StepExecutor::Tool { tool_ref, .. }) = instance
                .plan
                .document
                .steps
                .iter()
                .find(|step| step.key == execution.step)
                .map(|step| &step.executor)
            else {
                continue;
            };
            if instance
                .plan
                .definitions
                .get(tool_ref)
                .and_then(|r| crate::handler_registry::stored_definition_semantics(&r.data))
                .is_some_and(|s| s.reconciliation == crate::ReconciliationKind::DeliveryFinalize)
            {
                let reason = if matches!(
                    execution.status,
                    StepExecutionStatus::Running | StepExecutionStatus::NeedsReconciliation
                ) {
                    "交付结果尚未确认，请先核对外部状态"
                } else {
                    "已合入工作不能重复执行。原回执保留，缺陷用追加修复处理：workflow.change.preview 的 append_repair，参数见 possible_actions"
                };
                return Err(err(
                    "protected_delivery",
                    format!("{reason}（{}）", execution.id),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn rework_budget_scopes(
        &self,
        root: &WorkflowHeaderFacts,
        impacted: &BTreeSet<String>,
    ) -> Result<Vec<(WorkflowHeaderFacts, BTreeSet<String>)>> {
        let mut scopes = Vec::new();
        let mut todo = vec![(root.record.id.clone(), impacted.clone(), 0)];
        let mut seen = BTreeSet::new();
        while let Some((id, affected, depth)) = todo.pop() {
            require(seen.insert(id.clone()), "实际子树存在环")?;
            let member = WorkflowHeaderFacts::read(self, &id)?;
            Self::preserve_finalized_effects(&member.instance, |e| affected.contains(&e.step))?;
            for e in member
                .instance
                .steps
                .iter()
                .filter(|e| affected.contains(&e.step))
            {
                let children = one(self.store.as_ref(), "workflow_children_source", &e.id)?;
                for child in children
                    .value
                    .as_ref()
                    .and_then(|r| r["data"]["children"].as_array())
                    .into_iter()
                    .flatten()
                {
                    let child = WorkflowHeaderFacts::read(
                        self,
                        child
                            .as_str()
                            .ok_or_else(|| err("storage", "子流程身份无效"))?,
                    )?;
                    todo.push((
                        child.record.id.clone(),
                        child
                            .instance
                            .plan
                            .document
                            .steps
                            .iter()
                            .map(|s| s.key.clone())
                            .collect(),
                        depth + 1,
                    ));
                }
            }
            scopes.push((member, affected));
        }
        Ok(scopes)
    }

    pub fn consume_native_rework_budgets(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        impacted: &BTreeSet<String>,
    ) -> Result<()> {
        let mut charged = BTreeSet::new();
        for (member, affected) in self.rework_budget_scopes(root, impacted)? {
            commit.witness([version(&member.header)])?;
            let own = member.record.id == root.record.id;
            let uses = Self::charged_policies(
                &member,
                &affected,
                commit.rework_policy.as_deref().filter(|_| own),
            );
            for (key, policy) in &member.instance.plan.document.rework_policies {
                let supplement = own
                    && commit
                        .review_supplement
                        .as_ref()
                        .is_some_and(|(policy, _)| policy == key);
                if (!supplement && !uses.contains(key))
                    || !member.instance.steps.iter().any(|e| {
                        e.step == policy.entry_step
                            && (e.started.is_some() || e.status != StepExecutionStatus::Queued)
                    })
                {
                    continue;
                }
                let (selected, budget) = self.rework_budget_view(&member, key)?;
                if !charged.insert(selected.resource.id.clone())
                    || commit.contains_change(&selected.resource)
                {
                    continue;
                }
                require(
                    budget["history_baseline_known"] == true,
                    "采用返工策略前需要明确历史额度基准，不能把历史轮次当成零次",
                )?;
                let used = budget["used"].as_u64().unwrap();
                let human_driven = commit.is_human_driven(root)?;
                if !human_driven && used >= policy.max_reworks {
                    return Err(err(
                        "rework_budget_exhausted",
                        format!(
                            "业务返工额度已耗尽：used={used}, limit={}, remaining=0",
                            policy.max_reworks
                        ),
                    ));
                }
                let mut data = budget.clone();
                data["used"] = json!(used + 1);
                data["remaining"] = json!(policy.max_reworks.saturating_sub(used + 1));
                data["command_id"] = json!(commit.command.command_id);
                if selected.value.is_some() {
                    let row = restored(self, &selected)?;
                    commit.replace_record(&selected, row, data)?;
                } else {
                    let mut row = record(
                        "workflow_rework_budget",
                        member.instance.owner_id.clone(),
                        member.record.scope.clone(),
                        key.clone(),
                        1,
                        None,
                        data,
                        false,
                    );
                    row.id = selected.resource.id.clone();
                    commit.insert_record(&row)?;
                }
                commit.new_record(record("workflow_rework_consumption",selected.resource.id.clone(),member.record.scope.clone(),key.clone(),1,None,
                    json!({"used":used+1,"limit":policy.max_reworks,"human_driven":human_driven,"instance_id":member.record.id,"plan_revision_id":member.instance.active_plan_revision_id,"command_id":commit.command.command_id,"rework":commit.command.payload["rework"],"reason":commit.command.payload["reason"]}),true), &format!("rework-consumption:{}",selected.resource.id))?;
            }
        }
        Ok(())
    }

    pub(crate) fn preview_native_rework(&self, p: &Value) -> Result<Value> {
        let root = WorkflowHeaderFacts::read(
            self,
            p["instance_id"]
                .as_str()
                .or_else(|| p["id"].as_str())
                .ok_or_else(|| err("invalid_params", "缺少返工实例"))?,
        )?;
        if let Some(project) = p["project_id"].as_str() {
            require(project == root.instance.project_id, "返工跨项目")?;
        }
        let c = Command {
            command_id: "rework-preview".into(),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: p.clone(),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: root.record.id.clone(),
            },
            Some(root.instance.project_id.clone()),
        );
        let mut commit = WorkflowCommit::new(self, "workflow.rework.preview", &c, &context)?;
        let (mut preview, _, _) = self.prepare_rework_preview(&mut commit, &root)?;
        if let Some(call) = Self::rework_call(&root, &preview, &p["rework"]) {
            preview["next"] = call;
        }
        Ok(preview)
    }

    /// The submission of a preview with every version it is checked against. It starts at the
    /// first step the rework redoes.
    fn rework_call(
        root: &WorkflowHeaderFacts,
        preview: &Value,
        selection: &Value,
    ) -> Option<Value> {
        let first = preview["invalidated"]
            .as_array()?
            .iter()
            .find(|step| step["instance_id"] == root.record.id)?;
        Some(json!({"operation":"workflow.step.rework",
            "arguments":{"instance_id":root.record.id,"plan_revision_id":preview["plan_revision_id"],
                "expected_revision":root.record.revision,"control_version":preview["control_version"],
                "step":first["step"],"execution_id":first["execution_id"],
                "expected_step_revision":first["step_revision"],
                "rework":selection,"preview_hash":preview["preview_hash"]},
            "fill":{"reason":"一句话说明根因和要改什么"}}))
    }

    fn prepare_rework_preview(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
    ) -> Result<(Value, ReworkSelection, BTreeSet<String>)> {
        let p = &commit.command.payload;
        require(
            p["plan_revision_id"] == root.instance.active_plan_revision_id,
            "返工预演需要当前计划",
        )?;
        let selection: ReworkSelection = serde_json::from_value(p["rework"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        require_declared_policy(&root.instance.plan.document, &selection)?;
        let review = WorkflowHeaderFacts::read(self, &selection.review_instance_id)?;
        require(
            review.instance.root_instance_id == root.instance.root_instance_id,
            "评审与返工目标不属于同一流程根",
        )?;
        let resources = review.step(self, &selection.review_execution_id)?;
        let e = &resources.execution;
        require(
            matches!(
                e.status,
                StepExecutionStatus::AwaitingAcceptance | StepExecutionStatus::WaitingConfirmation
            ),
            "评审不在待处置状态。已接纳的评审不能作为预演的驳回依据。若是 confirmation_blocked，请按该门禁给出的 recovery 操作处理。",
        )?;
        let review_policy = review
            .instance
            .plan
            .document
            .review_policies
            .values()
            .find(|p| p.review_step == e.step)
            .ok_or_else(|| err("invalid_params", "评审未声明拒绝处理策略"))?;
        if review.record.id == root.record.id {
            require(
                review_policy.rework_policy == selection.policy,
                format!(
                    "评审与返工策略不匹配：评审步骤 {} 的 rework.policy 须为 {}，实际为 {}",
                    e.step, review_policy.rework_policy, selection.policy
                ),
            )?;
        }
        let human_rejection = self.exact_human_review_rejection(commit, &resources)?;
        if human_rejection.is_none() {
            let mut facts = FactSelection::default();
            facts.rule(&review_policy.rejected_when);
            let facts = resources.selected_facts(self.store.as_ref(), &facts)?;
            commit.witness(facts.reads.versions().iter().cloned())?;
            require(
                review_policy.rejected_when.evaluate(&facts.facts),
                "评审未被拒绝",
            )?;
        }
        require(
            e.outputs
                .values()
                .any(|id| id == &selection.report_output_id),
            "拒绝报告不属于本轮评审",
        )?;
        let report = one(
            self.store.as_ref(),
            "governance",
            &selection.report_output_id,
        )?;
        commit.witness([version(&report)])?;
        let report = restored(self, &report)?;
        require(
            report.r#type == "workflow_output"
                && report.immutable
                && report.data["input_digest"] == e.input_digest,
            "拒绝报告来源无效",
        )?;
        let affected = match selection.target {
            ReworkTarget::ProducerStep => {
                let id = selection
                    .producer_output_id
                    .as_deref()
                    .ok_or_else(|| err("invalid_params", "责任步骤返工需要具体文档 output ID"))?;
                let output = one(self.store.as_ref(), "governance", id)?;
                commit.witness([version(&output)])?;
                let output = restored(self, &output)?;
                let producer = root.step(self, &text(&output.data, "execution_id")?)?;
                require(
                    output.r#type == "workflow_output"
                        && output.immutable
                        && producer.execution.outputs.values().any(|o| o == id)
                        && output.data["input_digest"] == producer.execution.input_digest,
                    "文档不是当前责任执行的确切产物",
                )?;
                commit.witness(producer.reads.versions().iter().cloned())?;
                let document = &root.instance.plan.document;
                if let Some(author) = document.authoring_step(&producer.execution.step)
                    && author.key != producer.execution.step
                {
                    return Err(err(
                        "invalid_params",
                        format!(
                            "步骤 {} 不产出内容，重做只会得到同样的结果。请退回产出内容的步骤 {}（producer_output_id 用它的 output ID），其后的工具步骤会随之重做",
                            producer.execution.step, author.key
                        ),
                    ));
                }
                if root.record.id == review.record.id
                    && human_rejection.is_none()
                    && id != selection.report_output_id
                    && let Some(entry) = self.rejection_entry(&resources, review_policy)?
                {
                    commit.witness(entry.reads.versions().iter().cloned())?;
                    entry.require(&root.instance, &producer.execution.step)?;
                }
                root.instance
                    .plan
                    .document
                    .impacted_nodes(&BTreeSet::from([producer.execution.step.clone()]))
            }
            ReworkTarget::AfterConfirmedCheckpoint => {
                let id = selection
                    .checkpoint_ref
                    .as_deref()
                    .ok_or_else(|| err("invalid_params", "需要实际确认锚点"))?;
                let row = one(self.store.as_ref(), "governance", id)?;
                commit.witness([version(&row)])?;
                let confirmation = restored(self, &row)?;
                let anchor = root.step(self, &text(&confirmation.data, "execution_id")?)?;
                require(
                    confirmation.r#type == "workflow_confirmation"
                        && confirmation.immutable
                        && self.confirmation_stands(
                            &root.instance.root_instance_id,
                            &confirmation.data,
                            &anchor.execution,
                        )?
                        && anchor.execution.status == StepExecutionStatus::Completed
                        && confirmation.data["input_digest"] == anchor.execution.input_digest
                        && confirmation.data["outputs"] == json!(anchor.execution.outputs),
                    "确认锚点已过期，或并非有效的人工确认或受托决定",
                )?;
                commit.witness(anchor.reads.versions().iter().cloned())?;
                let mut affected = root
                    .instance
                    .plan
                    .document
                    .impacted_nodes(&BTreeSet::from([anchor.execution.step.clone()]));
                affected.remove(&anchor.execution.step);
                affected
            }
            ReworkTarget::ChildWorkflow => {
                require(
                    root.instance.parent_execution_id.is_some(),
                    "仅允许重建对应子工作流",
                )?;
                let id = selection
                    .baseline_output_id
                    .as_deref()
                    .ok_or_else(|| err("invalid_params", "子流程重执行必须指定封存代码基线"))?;
                let output = one(self.store.as_ref(), "governance", id)?;
                commit.witness([version(&output)])?;
                let output = restored(self, &output)?;
                let workspace = &output.data["value"];
                let call = one(
                    self.store.as_ref(),
                    "governance",
                    &text(&output.data["provenance"], "call_id")?,
                )?;
                commit.witness([version(&call)])?;
                let call = restored(self, &call)?;
                let source =
                    WorkflowHeaderFacts::read(self, &text(&call.data["request"], "instance_id")?)?;
                commit.witness([version(&source.header)])?;
                require(
                    call.r#type == "platform_call"
                        && call.data["status"] == "succeeded"
                        && call.data["receipt"] == *workspace
                        && source.instance.root_instance_id == root.instance.root_instance_id
                        && output.data["provenance"]["pointer"] == "",
                    "代码基线缺少同一根流程的真实平台回执",
                )?;
                let revision = crate::extension_spi::workspace_revision(self, &root.instance)?
                    .ok_or_else(|| err("configuration_required", "子流程工作区版本未登记"))?;
                commit.witness([version(&revision)])?;
                require(
                    output.r#type == "workflow_output"
                        && output.immutable
                        && output.data["provenance"]["kind"] == "platform"
                        && output.data["provenance"]["tool"]
                            .as_str()
                            .and_then(crate::handler_registry::handler_semantics)
                            .is_some_and(|s| s.produces_workspace_snapshot)
                        && workspace["owner_id"] == root.instance.owner_id
                        && revision
                            .value
                            .as_ref()
                            .is_some_and(|h| h["revision"] == workspace["revision"]),
                    "代码基线必须已通过真实平台封存并匹配当前受保护代码头",
                )?;
                for step in root
                    .instance
                    .plan
                    .document
                    .steps
                    .iter()
                    .filter(|s| !s.access.writable_paths.is_empty())
                {
                    let selected = root.step(self, &step.key)?;
                    commit.require_sealed_rework_workspace(&selected, step, workspace)?;
                }
                root.instance
                    .plan
                    .document
                    .steps
                    .iter()
                    .map(|s| s.key.clone())
                    .collect()
            }
        };
        if selection.target == ReworkTarget::ProducerStep
            && selection.producer_output_id.as_ref() == Some(&selection.report_output_id)
            && root.record.id == review.record.id
            && human_rejection.is_none()
        {
            let words = self.review_supplement(commit, root, e, &report, &affected)?;
            commit.review_supplement = Some((selection.policy.clone(), words));
        } else {
            require(
                !Self::policy_repair_steps(root, &selection.policy).is_disjoint(&affected),
                "所选范围未覆盖责任入口，不能仅重复评审",
            )?;
        }
        if root.record.id == review.record.id {
            require(affected.contains(&e.step), "返工范围未覆盖拒绝评审")?;
        }
        let mut steps = Vec::new();
        let mut budgets = Vec::new();
        let mut retained = Vec::new();
        let mut scopes = self.rework_budget_scopes(root, &affected)?;
        let mut parent_id = root.instance.parent_execution_id.clone();
        let mut withdrawn_calls = Vec::new();
        for depth in 0.. {
            let Some(id) = parent_id else { break };
            let owner = one(self.store.as_ref(), "workflow_execution_owner", &id)?;
            commit.witness([version(&owner)])?;
            let parent = WorkflowHeaderFacts::read(
                self,
                &text(
                    owner
                        .value
                        .as_ref()
                        .ok_or_else(|| err("storage", "父调用归属缺失"))?,
                    "instance_id",
                )?,
            )?;
            let call = parent.step(self, &id)?;
            commit.witness(call.reads.versions().iter().cloned())?;
            if (depth == 0 && selection.target == ReworkTarget::ChildWorkflow)
                || matches!(
                    call.execution.status,
                    StepExecutionStatus::Completed
                        | StepExecutionStatus::AwaitingAcceptance
                        | StepExecutionStatus::WaitingConfirmation
                )
            {
                withdrawn_calls.push(json!({"instance_id":parent.record.id,"execution_id":id,"outputs":call.execution.outputs,"header_revision":parent.header.revision}));
                let mut downstream = parent
                    .instance
                    .plan
                    .document
                    .impacted_nodes(&BTreeSet::from([call.execution.step.clone()]));
                downstream.remove(&call.execution.step);
                scopes.extend(self.rework_budget_scopes(&parent, &downstream)?);
            }
            parent_id = parent.instance.parent_execution_id.clone();
        }
        let mut instances = Vec::new();
        for (member, scope) in scopes {
            commit.witness([version(&member.header)])?;
            instances.push(json!({"id":member.record.id,"header_revision":member.header.revision}));
            for execution in &member.instance.steps {
                let resources = member.step(self, &execution.id)?;
                commit.witness(resources.reads.versions().iter().cloned())?;
                if scope.contains(&execution.step) {
                    let active = commit.execution_active(&resources)?;
                    steps.push(json!({"instance_id":member.record.id,"execution_id":execution.id,"step_revision":resources.step.revision,"step":execution.step,"outputs":execution.outputs,"must_stop":active,"input_digest":execution.input_digest}));
                } else {
                    retained.push(json!({"instance_id":member.record.id,"execution_id":execution.id,"outputs":execution.outputs}));
                }
            }
            let own = member.record.id == root.record.id;
            let uses =
                Self::charged_policies(&member, &scope, own.then_some(selection.policy.as_str()));
            for key in member.instance.plan.document.rework_policies.keys() {
                if uses.contains(key)
                    || (own && key == &selection.policy && commit.review_supplement.is_some())
                {
                    let (row, budget) = self.rework_budget_view(&member, key)?;
                    commit.witness([version(&row)])?;
                    budgets.push(budget);
                }
            }
        }
        let mut value = json!({"instance_id":root.record.id,"plan_revision_id":root.instance.active_plan_revision_id,"control_version":root.instance.control_version,
            "rework":selection,"review_input_digest":e.input_digest,"report_output_id":selection.report_output_id,"report_digest":configuration_hash(&report.data),
            "invalidated":steps,"retained":retained,"budgets":budgets,"withdrawn_parent_results":withdrawn_calls,"instances":instances,"parent_execution_id":root.instance.parent_execution_id,"header_revision":root.header.revision});
        if let Some((_, words)) = &commit.review_supplement {
            value["supplement_digest"] = json!(configuration_hash(words));
        }
        if let Some(signed) = human_rejection {
            value["human_decision_ref"] = json!(signed.id);
        }
        let history = self.review_repair_history(root, &selection.policy)?;
        commit.witness([version(&history)])?;
        if let Some(items) = history
            .value
            .filter(|items| items.as_array().is_some_and(|rows| !rows.is_empty()))
        {
            value["repair_history"] = items;
        }
        value["preview_hash"] = json!(configuration_hash(&value));
        Ok((value, selection, affected))
    }

    pub(crate) fn prepare_selected_rework(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
    ) -> Result<StepExecution> {
        let (preview, selection, affected) = self.prepare_rework_preview(commit, root)?;
        if commit.command.payload["preview_hash"] != preview["preview_hash"] {
            require(
                commit.command.payload["decision_ref"].is_string(),
                "返工预演已过期，请保留原决定并重新预演",
            )?;
            commit.require_signed_request(root)?;
        }
        let human_driven = commit.is_human_driven(root)?;
        let policy_budget = budget_id(&root.instance, &selection.policy);
        if !human_driven
            && let Some(budget) =
                preview["budgets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|budget| {
                        budget["id"] == policy_budget
                            && budget["history_baseline_known"] == true
                            && budget["remaining"] == 0
                    })
        {
            return Err(err(
                "rework_budget_exhausted",
                format!(
                    "业务返工额度已耗尽：used={}, limit={}, remaining=0",
                    budget["used"], budget["limit"]
                ),
            ));
        }
        let mut action = json!({"target":selection.target,"assessment":selection.assessment,"acceptance_requirements":selection.acceptance_requirements});
        if let Some(reference) = preview.get("human_decision_ref") {
            action["human_decision_ref"] = reference.clone();
        }
        let digest = configuration_hash(&(
            &preview["review_input_digest"],
            &selection.target,
            crate::workflow_recovery::action_digest("", &selection.assessment),
            crate::workflow_recovery::action_digest("", &selection.acceptance_requirements),
        ));
        if !human_driven
            && preview["repair_history"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|item| {
                    item["started"].is_number() && item["record"]["action_digest"] == digest
                })
        {
            return Err(err(
                "duplicate_repair_action",
                "当前评审依据已实际执行过相同返工方案",
            ));
        }
        commit.review_repair_history = preview.get("repair_history").cloned();
        commit.rework_policy = Some(selection.policy.clone());
        let next = if selection.target == ReworkTarget::ChildWorkflow {
            self.prepare_child_rework(commit, root, &selection, &affected)?
        } else {
            let key = root
                .instance
                .steps
                .iter()
                .find(|e| affected.contains(&e.step))
                .ok_or_else(|| err("invalid_params", "没有受影响步骤"))?;
            let selected = root.step(self, &key.id)?;
            self.prepare_native_retry_scope(commit, root, &selected, true, Some(&affected))?
        };
        let mut attempt = record(
            "workflow_repair_attempt",
            policy_budget,
            root.record.scope.clone(),
            "评审返工尝试".into(),
            1,
            None,
            json!({"phase":"review","original_execution_id":selection.review_execution_id,"report_id":selection.report_output_id,
                "execution_id":next.id,"client_message_id":format!("{}:{}",next.id,next.sequence),"action":action,"action_digest":digest,"charge_turn":false}),
            true,
        );
        attempt.id = crate::workflow_recovery::repair_attempt_id(&next);
        commit.insert_record(&attempt)?;
        Ok(next)
    }

    fn prepare_child_rework(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        selection: &ReworkSelection,
        affected: &BTreeSet<String>,
    ) -> Result<StepExecution> {
        self.reopen_rework_owner(commit, root)?;
        for e in &root.instance.steps {
            let physical = root
                .instance
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.key == e.step)
                .is_some_and(|s| {
                    matches!(
                        s.executor,
                        StepExecutor::Agent { .. } | StepExecutor::Tool { .. }
                    )
                });
            if physical
                && e.failure
                    .as_ref()
                    .is_some_and(|f| f.effect == ExecutionFailureEffect::Unknown)
            {
                return Err(err(
                    "needs_reconciliation",
                    "子流程仍有未知副作用，必须先核对",
                ));
            }
            let resources = root.step(self, &e.id)?;
            require(
                !commit.execution_active(&resources)?,
                "子流程仍有活动执行者或未知副作用",
            )?;
            self.cancel_quiescent_native_children(commit, e)?;
            commit.new_record(
                record(
                    "workflow_execution_history",
                    e.id.clone(),
                    root.record.scope.clone(),
                    e.step.clone(),
                    1,
                    None,
                    json!(e),
                    true,
                ),
                &format!("workflow-history:{}", e.id),
            )?;
            commit.withdraw_superseded_requests(&resources)?;
        }
        self.consume_native_rework_budgets(commit, root, affected)?;
        let parent_id = root.instance.parent_execution_id.as_deref().unwrap();
        let owner = one(self.store.as_ref(), "workflow_execution_owner", parent_id)?;
        commit.witness([version(&owner)])?;
        let parent = WorkflowHeaderFacts::read(
            self,
            &text(
                owner
                    .value
                    .as_ref()
                    .ok_or_else(|| err("not_found", "父调用缺失"))?,
                "instance_id",
            )?,
        )?;
        let call = parent.step(self, parent_id)?;
        require(
            parent.instance.root_instance_id == root.instance.root_instance_id
                && !parent.instance.cancel_requested,
            "原父调用已失效",
        )?;
        let group = one(self.store.as_ref(), "workflow_children_source", parent_id)?;
        commit.witness([version(&group)])?;
        let original = restored(self, &group)?;
        let mut group_data = original.data.clone();
        let children = group_data["children"]
            .as_array_mut()
            .ok_or_else(|| err("storage", "父调用子集合缺失"))?;
        let index = children
            .iter()
            .position(|v| v == root.record.id.as_str())
            .ok_or_else(|| err("invalid_params", "子实例不属于当前实际调用集合"))?;
        let id = commit.object_id("rework-child-instance")?;
        children[index] = json!(id);
        let mut next = root.instance.as_ref().clone();
        next.control_version = 1;
        next.status = StepExecutionStatus::Queued;
        next.cancel_requested = false;
        next.paused = false;
        let baseline = restored(
            self,
            &one(
                self.store.as_ref(),
                "governance",
                selection.baseline_output_id.as_deref().unwrap(),
            )?,
        )?;
        for value in next.inputs.values_mut() {
            if value["owner_id"] == next.owner_id && value.get("workspace_id").is_some() {
                *value = baseline.data["value"].clone();
            }
        }
        next.steps = next
            .plan
            .document
            .steps
            .iter()
            .map(|s| {
                let old = root
                    .instance
                    .steps
                    .iter()
                    .find(|e| e.step == s.key)
                    .unwrap();
                let mut e = queued_execution(
                    &id,
                    &next.workflow_ref,
                    s,
                    commit.object_id(&format!("rework-child-step:{}", s.node_id))?,
                    old.path.clone(),
                );
                e.round = if old.started.is_some() || old.status != StepExecutionStatus::Queued {
                    old.round + 1
                } else {
                    old.round
                };
                e.time_budget = old
                    .time_budget
                    .as_ref()
                    .zip(s.budget.time_limits.as_ref())
                    .map(|(budget, limits)| budget.for_successor(limits));
                // A replacement child has its own invocation and authority.
                crate::step_sessions::link_successor(old, &mut e, false);
                let outputs = self.last_step_outputs(commit, &root.record.id, old)?;
                e.rework = has_prior_attempt(old).then(|| StepReworkContext {
                    previous_execution_id: old.id.clone(),
                    reason: commit.command.payload["reason"]
                        .as_str()
                        .unwrap_or("子流程返工")
                        .into(),
                    outputs,
                    assessment: {
                        let mut assessment = json!(selection);
                        if let Some(history) = &commit.review_repair_history {
                            assessment["repair_history"] = history.clone();
                        }
                        assessment
                    },
                    corrections: crate::workflow_recovery::rework_corrections(commit),
                });
                Ok(e)
            })
            .collect::<Result<Vec<_>>>()?;
        let mut frozen = record(
            "workflow_plan_revision",
            next.root_instance_id.clone(),
            root.record.scope.clone(),
            "子流程返工".into(),
            1,
            None,
            json!({"instance_id":id,"parent_revision_id":root.instance.active_plan_revision_id,"plan":next.plan,"inputs":next.inputs,"role_agent_bindings":next.role_agent_bindings,"owner_id":next.owner_id}),
            true,
        );
        frozen.id = commit.object_id("rework-child-plan")?;
        next.active_plan_revision_id = frozen.id.clone();
        for e in &mut next.steps {
            e.plan_revision_id = frozen.id.clone();
        }
        commit.insert_record(&frozen)?;
        let mut row = record(
            "workflow_instance",
            next.owner_id.clone(),
            root.record.scope.clone(),
            root.record.name.clone(),
            1,
            None,
            json!(next),
            false,
        );
        row.id = id.clone();
        commit.insert_record(&row)?;
        commit.new_record(record("workflow_invocation",parent_id.into(),root.record.scope.clone(),"子流程返工后继".into(),1,None,
            json!({"parent_execution_id":parent_id,"parent_plan_revision_id":call.execution.plan_revision_id,"child_instance_id":id,"initial_plan_revision_id":next.active_plan_revision_id,"owner_id":next.owner_id,"member_identity":next.owner_id,"predecessor_instance_id":root.record.id,"input_digest":configuration_hash(&next.inputs),"baseline_output_id":selection.baseline_output_id}),true),"rework-child-invocation")?;
        commit.new_record(
            record(
                "workflow_children",
                parent_id.into(),
                original.scope.clone(),
                original.name.clone(),
                1,
                None,
                group_data,
                true,
            ),
            "rework-child-group",
        )?;
        let mut cancelled = root.instance.as_ref().clone();
        cancelled.status = StepExecutionStatus::Cancelled;
        cancelled.cancel_requested = true;
        commit.header(root, &cancelled)?;
        self.invalidate_rework_ancestors(commit, &parent, &call.execution)?;
        Ok(next.steps[0].clone())
    }

    pub(crate) fn invalidate_rework_ancestors(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        call: &StepExecution,
    ) -> Result<()> {
        let mut affected = root
            .instance
            .plan
            .document
            .impacted_nodes(&BTreeSet::from([call.step.clone()]));
        affected.remove(&call.step);
        // Parent result no longer describes its current children. Keep the call
        // identity (and unaffected siblings) while withdrawing its old outputs.
        let resources = root.step(self, &call.id)?;
        commit.new_record(
            record(
                "workflow_parent_result_withdrawal",
                call.id.clone(),
                root.record.scope.clone(),
                "子结果返工，撤回原父调用结果".into(),
                1,
                None,
                json!({"execution":call,"reason":commit.command.payload["reason"]}),
                true,
            ),
            &format!("rework-parent-result:{}", call.id),
        )?;
        commit.withdraw_superseded_requests(&resources)?;
        let mut next = call.clone();
        next.status = StepExecutionStatus::Running;
        next.outputs.clear();
        next.input_digest = configuration_hash(&next.inputs);
        next.finished = None;
        next.failure = None;
        if json!(next) != json!(call) {
            commit.step(&resources, &mut next)?;
        } else {
            commit.witness(resources.reads.versions().iter().cloned())?;
        }
        if let Some(e) = root
            .instance
            .steps
            .iter()
            .find(|e| affected.contains(&e.step))
        {
            let selected = root.step(self, &e.id)?;
            self.prepare_native_retry_scope(commit, root, &selected, true, Some(&affected))?;
        } else if root.instance.status != StepExecutionStatus::Running {
            let mut next = root.instance.as_ref().clone();
            next.status = StepExecutionStatus::Running;
            commit.header(root, &next)?;
            self.reopen_native_ancestors(commit, root)?;
        }
        Ok(())
    }
}

impl WorkflowCommit<'_> {
    pub(crate) fn initialize_rework_budgets(
        &mut self,
        instance: &ConfiguredWorkflowInstance,
        scope: &Scope,
        before: Option<&WorkflowDefinition>,
    ) -> Result<()> {
        // 计划变更只为新步骤带来的策略建零次基准，原策略的历史次数不能当成零。
        let fresh = |policy: &ReworkPolicy| {
            before.is_none_or(|doc| !doc.steps.iter().any(|s| s.key == policy.entry_step))
        };
        for (key, _) in instance
            .plan
            .document
            .rework_policies
            .iter()
            .filter(|(_, policy)| fresh(policy))
        {
            let id = budget_id(instance, key);
            let resource = ResourceKey::new("governance", &id);
            if self.contains_change(&resource) {
                continue;
            }
            let selected = one(self.engine.store.as_ref(), "governance", &id)?;
            self.witness([version(&selected)])?;
            if selected.value.is_none() {
                let mut row = record(
                    "workflow_rework_budget",
                    instance.owner_id.clone(),
                    scope.clone(),
                    key.clone(),
                    1,
                    None,
                    json!({"used":0,"history_baseline_known":true,"initial_plan_revision_id":instance.active_plan_revision_id}),
                    false,
                );
                row.id = id;
                self.insert_record(&row)?;
            }
        }
        Ok(())
    }
}
