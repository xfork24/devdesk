//! Business rules consume explicit facts. Activity and waivers contribute
//! their actual resource witnesses to the same optimistic commit.
use crate::{
    concurrency::*,
    governance::{record, update_record},
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_facts::FactSelection,
    workflow_resources::{WorkflowResources, version},
    *,
};
impl WorkflowCommit<'_> {
    pub fn waiver(
        &mut self,
        instance: &ConfiguredWorkflowInstance,
        node: &str,
        requirement: &str,
    ) -> Result<bool> {
        if instance.plan.document.steps.iter().any(|step| {
            step.node_id == node
                && step
                    .tags
                    .iter()
                    .any(|tag| tag.starts_with("required-decision:"))
        }) {
            return Ok(false);
        }
        let row = one(
            self.engine.store.as_ref(),
            "workflow_waiver",
            &json!([instance.active_plan_revision_id, node, requirement]).to_string(),
        )?;
        self.witness([version(&row)])?;
        Ok(row.value.as_ref().is_some_and(|v| {
            v["type"] == "workflow_waiver"
                && v["immutable"] == true
                && v["data"]["plan_revision_id"] == instance.active_plan_revision_id
                && v["data"]["node_id"] == node
                && v["data"]["requirement"] == requirement
        }))
    }
    pub fn rule(
        &mut self,
        instance: &ConfiguredWorkflowInstance,
        node: &str,
        rule: &CompletionRule,
        facts: &WorkflowFacts,
    ) -> Result<bool> {
        if self.waiver(instance, node, "completion")? {
            return Ok(true);
        }
        match rule {
            CompletionRule::All { rules } => {
                for rule in rules {
                    if !self.rule(instance, node, rule, facts)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            CompletionRule::Any { rules } => {
                for rule in rules {
                    if self.rule(instance, node, rule, facts)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            CompletionRule::Independent { .. } => {
                Ok(self.waiver(instance, node, "independence")? || rule.evaluate(facts))
            }
            CompletionRule::Covers { .. } => {
                Ok(self.waiver(instance, node, "coverage")? || rule.evaluate(facts))
            }
            _ => Ok(rule.evaluate(facts)),
        }
    }
    pub fn execution_active(&mut self, resources: &WorkflowResources) -> Result<bool> {
        self.execution_activity(&resources.execution)
    }
    pub fn archived_execution_active(&mut self, execution: &StepExecution) -> Result<bool> {
        self.execution_activity(execution)
    }
    fn execution_activity(&mut self, execution: &StepExecution) -> Result<bool> {
        let mut active = false;
        if let Some(session) = &execution.session_id {
            let workers = one(self.engine.store.as_ref(), "session_live_workers", session)?;
            let state = one(self.engine.store.as_ref(), "session_input_state", session)?;
            active |= workers
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|w| !w.is_empty())
                || state.value.as_ref().is_some_and(|s| s["active"] == true);
            self.witness([version(&workers), version(&state)])?;
        }
        if let Some(id) = &execution.tool_call_id {
            let call = one(self.engine.store.as_ref(), "governance", id)?;
            active |= call.value.as_ref().is_some_and(|r| {
                !matches!(
                    r["data"]["status"].as_str(),
                    Some("succeeded" | "failed" | "cancelled")
                )
            });
            self.witness([version(&call)])?;
        }
        let calls = one(
            self.engine.store.as_ref(),
            "step_platform_calls",
            &execution.id,
        )?;
        active |= calls
            .value
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|c| !c.is_empty());
        self.witness([version(&calls)])?;
        let children = one(
            self.engine.store.as_ref(),
            "workflow_children_source",
            &execution.id,
        )?;
        self.witness([version(&children)])?;
        if let Some(raw) = &children.value {
            let ids = raw["data"]["children"]
                .as_array()
                .ok_or_else(|| err("storage", "子流程集合缺失"))?;
            for id in ids {
                let child = crate::workflow_commits::WorkflowHeaderFacts::read(
                    self.engine,
                    id.as_str()
                        .ok_or_else(|| err("storage", "子流程身份无效"))?,
                )?;
                require(
                    child.instance.parent_execution_id.as_deref() == Some(execution.id.as_str()),
                    "子流程不属于原父执行",
                )?;
                self.witness([version(&child.header)])?;
                for actual in &child.instance.steps {
                    let selected = one(
                        self.engine.store.as_ref(),
                        "workflow_step",
                        &json!([child.record.id, actual.id]).to_string(),
                    )?;
                    let step: StepExecution =
                        serde_json::from_value(self.engine.store.restore_runtime_value(
                            selected.value.as_ref().ok_or_else(|| {
                                err("revision_conflict", "原子执行在准备期间已替换")
                            })?,
                        )?)
                        .map_err(|e| err("storage", e.to_string()))?;
                    require(
                        step.id == actual.id && step.workflow_instance_id == child.record.id,
                        "原子执行归属不符",
                    )?;
                    self.witness([version(&selected)])?;
                    active |= self.execution_activity(&step)?;
                }
            }
        }
        Ok(active)
    }
    pub fn require_acceptance(
        &mut self,
        resources: &WorkflowResources,
        facts: &WorkflowFacts,
    ) -> Result<()> {
        let execution = &resources.execution;
        let instance = &resources.instance;
        let step = instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == execution.step)
            .ok_or_else(|| err("storage", "原接纳步骤定义缺失"))?;
        require_result(execution)?;
        require(
            !self.execution_active(resources)?,
            "原执行器或工具调用尚未停止，请稍后重试",
        )?;
        self.verify_output_files(resources, step)?;
        let engine = self.engine;
        if engine
            .exact_human_review_rejection(self, resources)?
            .is_some()
        {
            return Err(err("review_rework_required", "本轮评审产物已被人工退回"));
        }
        let approvals = one(
            self.engine.store.as_ref(),
            "workflow_confirmations",
            &execution.id,
        )?;
        self.witness([version(&approvals)])?;
        let matching = approvals
            .value
            .as_ref()
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter(|r| {
                        r["data"]["input_digest"] == execution.input_digest
                            && r["data"]["outputs"] == json!(execution.outputs)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut standing = false;
        for row in &matching {
            standing |= row["data"]["actor"]["kind"] != "delegate"
                || self.engine.confirmation_stands(
                    &instance.root_instance_id,
                    &row["data"],
                    execution,
                )?;
        }
        let overridden = matching
            .iter()
            .any(|r| r["data"]["override_completion"] == true);
        if overridden
            && instance
                .plan
                .document
                .review_policies
                .values()
                .any(|p| p.review_step == execution.step)
        {
            crate::workflow_review::require_exception_hard_rules(&step.completion, facts)?;
        }
        if !overridden && !self.rule(instance, &step.node_id, &step.completion, facts)? {
            return Err(err("completion", "步骤完成条件尚未满足"));
        }
        if step.confirmation == ConfirmationPolicy::Human
            && !standing
            && !self.waiver(instance, &step.node_id, "confirmation")?
        {
            return Err(err(
                "human_confirmation",
                format!(
                    "等待实际人类决定：步骤「{}」须由人确认后才能签收。没有待处理的请求时用 workflow.decision.request 请人决定（operation 填 workflow.step.confirm）",
                    execution.step
                ),
            ));
        }
        Ok(())
    }
}

/// Only a result that waits for acceptance can be accepted. Says what the step is doing and
/// what comes next instead.
fn require_result(execution: &StepExecution) -> Result<()> {
    let next = match execution.status {
        StepExecutionStatus::AwaitingAcceptance | StepExecutionStatus::WaitingConfirmation => {
            return Ok(());
        }
        StepExecutionStatus::Completed => {
            "它已经签收，不要重复提交，请重新读取 workflow.inspect 并处理后续步骤"
        }
        StepExecutionStatus::Skipped => "它已跳过，没有结果需要签收",
        StepExecutionStatus::Queued => "它还没有执行，先用 workflow.step.dispatch 派发",
        StepExecutionStatus::Running => "它还在执行，用 workflow.controller.wait 等待结果",
        StepExecutionStatus::WaitingInput => {
            "它在等待输入，用 workflow.step.input 转交平台材料，或请人回答"
        }
        _ => "它没有成功，按 workflow.inspect 中该步骤的 recovery 处理",
    };
    Err(err(
        "blocked",
        format!(
            "步骤没有可接纳的结果：步骤「{}」的执行 {} 当前状态为 {}，只有 awaiting_acceptance 或 waiting_confirmation 能签收。{next}",
            execution.step,
            execution.id,
            execution.status.name()
        ),
    ))
}

#[test]
fn a_refused_acceptance_names_the_status_and_the_next_step() {
    let step = |status: &str| crate::workflow_recovery::example_step("publish", status);
    require_result(&step("awaiting_acceptance")).unwrap();
    for (status, next) in [
        ("completed", "已经签收"),
        ("queued", "workflow.step.dispatch"),
        ("running", "workflow.controller.wait"),
        ("failed", "recovery"),
    ] {
        let refused = require_result(&step(status)).unwrap_err();
        assert_eq!(refused.code, "blocked");
        for part in ["步骤「publish」的执行 e", status, next] {
            assert!(refused.message.contains(part), "{part}: {refused:?}");
        }
    }
}

// --- Merged from workflow_rule_hints.rs ---
impl Engine {
    pub(crate) fn publish_workflow_rule_hints(&self, root: &WorkflowHeaderFacts) -> Result<()> {
        let key = format!("rule-hints:{}", root.record.id);
        let after = self
            .runtime_callback_cursors
            .lock()
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let mut ids = root
            .instance
            .steps
            .iter()
            .filter(|e| {
                matches!(
                    e.status,
                    StepExecutionStatus::WaitingConfirmation
                        | StepExecutionStatus::AwaitingAcceptance
                        | StepExecutionStatus::Completed
                )
            })
            .map(|e| e.id.clone())
            .collect::<Vec<_>>();
        ids.sort();
        let order = ids
            .iter()
            .filter(|id| *id > &after)
            .chain(ids.iter().filter(|id| *id <= &after))
            .take(16)
            .cloned()
            .collect::<Vec<_>>();
        let began = std::time::Instant::now();
        for (n, id) in order.iter().enumerate() {
            if n > 0 && began.elapsed() >= std::time::Duration::from_millis(25) {
                break;
            }
            self.runtime_callback_cursors
                .lock()
                .insert(key.clone(), id.clone());
            let selected = one(
                self.store.as_ref(),
                "governance",
                &format!("workflow-rule-hint:{id}"),
            )?;
            let resources = root.step(self, id)?;
            if selected.value.is_some() {
                let hint = restored(self, &selected)?;
                let reads: ReadSet = serde_json::from_value(hint.data["basis"].clone())
                    .map_err(|e| err("storage", e.to_string()))?;
                let keys = reads
                    .versions()
                    .iter()
                    .map(|v| v.resource.clone())
                    .collect::<Vec<_>>();
                if self
                    .store
                    .read_resources(&keys)?
                    .iter()
                    .map(version)
                    .eq(reads.versions().iter().cloned())
                {
                    continue;
                }
            }
            let c = Command {
                command_id: format!("workflow-rule-hint:{id}:{}", resources.step.revision),
                target: Some(root.record.id.clone()),
                expected_revision: Some(root.record.revision),
                payload: json!({}),
            };
            let context = InvocationContext::workflow(
                WorkflowActor::Coordinator {
                    source_id: id.clone(),
                },
                Some(root.instance.project_id.clone()),
            );
            let mut selection =
                WorkflowCommit::new(self, "runtime.workflow.rule_hint", &c, &context)?;
            let step = root
                .instance
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.node_id == resources.execution.node_id)
                .ok_or_else(|| err("storage", "原步骤合同缺失"))?;
            let mut requested = FactSelection::default();
            requested.rule(&step.completion);
            let actual = resources.selected_facts(self.store.as_ref(), &requested)?;
            selection.witness(actual.reads.versions().iter().cloned())?;
            let satisfied = selection.rule(
                &root.instance,
                &step.node_id,
                &step.completion,
                &actual.facts,
            )?;
            let data = json!({"execution_id":id,"plan_revision_id":root.instance.active_plan_revision_id,"basis":selection.reads,"satisfied":satisfied,"issuer":"kernel_read_projection"});
            let mut row = if selected.value.is_some() {
                let mut row = restored(self, &selected)?;
                update_record(&mut row, data);
                row
            } else {
                record(
                    "workflow_rule_hint",
                    id.clone(),
                    root.record.scope.clone(),
                    "完成条件显示提示".into(),
                    1,
                    None,
                    data,
                    false,
                )
            };
            row.id = selected.resource.id.clone();
            let fingerprint = configuration_hash(&row.data);
            let result = self.store.commit_changes(&PreparedChangeSet {
                command_id: format!("workflow-rule-hint-admit:{id}:{fingerprint}"),
                fingerprint,
                read_set: selection.reads.merge([version(&selected)])?,
                changes: vec![ResourceChange {
                    resource: selected.resource,
                    value: self.store.encode_runtime_record(&row)?,
                }],
                result: json!({"id":id}),
                time: now() as i64,
            });
            if let Err(error) = result
                && !matches!(error.code.as_str(), "revision_conflict" | "storage_busy")
            {
                return Err(error);
            }
        }
        Ok(())
    }
}
