//! A retry/rework creates new execution identities and archives each original
//! attempt. A human retry owns recovery and dispatch of its exact successor.
use crate::{
    governance::record,
    material_commands::stable_object_id,
    platform_facts::one,
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_facts::FactSelection,
    workflow_resources::{WorkflowResources, version},
    *,
};
use std::collections::BTreeSet;
fn workspace_source_binding(step: &StepDefinition) -> Option<&PortSource> {
    if let Some(name) = &step.access.workspace_input
        && let Some(InputBinding::Source { source }) = step.inputs.get(name)
    {
        return Some(source);
    }
    if let StepExecutor::Tool { arguments, .. } = &step.executor
        && let Some(InputBinding::Source { source }) = arguments.get("workspace")
    {
        return Some(source);
    }
    None
}

/// A counterexample can trigger one independent re-examination, never a
/// producer change. A prior review or a started successor closes this path.
pub(super) fn fresh_review_challenge(
    execution: &StepExecution,
    steps: &[StepExecution],
    impacted: &BTreeSet<String>,
    reason: &str,
) -> bool {
    execution.status == StepExecutionStatus::AwaitingAcceptance
        && execution.round == 1
        && execution.rework.is_none()
        && execution.outputs.values().any(|id| {
            !id.is_empty()
                && reason.contains(id.as_str())
                && !reason.replace(id.as_str(), "").trim().is_empty()
        })
        && steps.iter().all(|s| {
            s.id == execution.id
                || !impacted.contains(&s.step)
                || !crate::workflow_rework::has_prior_attempt(s)
        })
}

/// Direct upstream recovery has no rejection selection. Keep the original
/// platform evidence even when the assessment starts out null.
fn attach_refusal(mut assessment: Value, verbatim: &Value) -> Value {
    if let Some(evidence) = verbatim.as_object() {
        if assessment.is_null() {
            return verbatim.clone();
        }
        if let Some(target) = assessment.as_object_mut() {
            target.extend(evidence.clone());
        }
    }
    assessment
}

/// A step that depends on `step` failed before any external effect with a
/// code that names an upstream defect.
fn refused_downstream(
    steps: &[StepExecution],
    impacted: &BTreeSet<String>,
    step: &str,
    names_upstream_defect: impl Fn(&str) -> bool,
) -> bool {
    steps.iter().any(|candidate| {
        candidate.step != step
            && impacted.contains(&candidate.step)
            && candidate.status == StepExecutionStatus::Failed
            && candidate.failure.as_ref().is_some_and(|failure| {
                failure.effect == ExecutionFailureEffect::NotApplied
                    && names_upstream_defect(&failure.code)
            })
    })
}

/// Downstream platform checks that refused the work, word for word.
pub(crate) fn platform_refusals(
    steps: &[StepExecution],
    impacted: &BTreeSet<String>,
    step: &str,
    names_upstream_defect: impl Fn(&str) -> bool,
) -> Vec<(Value, u64)> {
    steps
        .iter()
        .filter(|candidate| {
            candidate.step != step
                && impacted.contains(&candidate.step)
                && candidate.status == StepExecutionStatus::Failed
        })
        .filter_map(|candidate| {
            let failure = candidate.failure.as_ref()?;
            (failure.effect == ExecutionFailureEffect::NotApplied
                && names_upstream_defect(&failure.code))
            .then(|| {
                (
                    json!({"step":candidate.step,"code":failure.code,
                        "message":failure.message,"source_ref":failure.source_ref}),
                    candidate.finished.unwrap_or(0),
                )
            })
        })
        .collect()
}

/// A manager's reason can be corrected by the operator until each step is dispatched.
pub(crate) fn rework_corrections(commit: &WorkflowCommit<'_>) -> Option<ReworkCorrections> {
    let WorkflowActor::Controller { controller_id, .. } = commit.context.actor() else {
        return None;
    };
    Some(ReworkCorrections {
        controller_id: controller_id.clone(),
        since: now(),
    })
}

const REWORK_PRECEDENCE: &str = "platform_refusals 与 operator_inputs 是原文；与经理的转述冲突时以原文为准，两者冲突时以较晚的 operator_inputs 为准。退回重做的是 reworked_step，其后的步骤按它的新产出重新判断。";

/// An agent's finished work that waits for the manager. An independent review is left out:
/// whoever reads its verdict may not have it written again until it suits them.
pub(crate) fn returnable(document: &WorkflowDefinition, execution: &StepExecution) -> bool {
    execution.status == StepExecutionStatus::AwaitingAcceptance
        && !execution.outputs.is_empty()
        && !document
            .review_policies
            .values()
            .any(|policy| policy.review_step == execution.step)
        && document.steps.iter().any(|step| {
            step.key == execution.step && matches!(step.executor, StepExecutor::Agent { .. })
        })
}

/// The reason of a rework, with the earlier one this step was given and has not carried out.
///
/// Work sent back twice before it reaches a later step leaves that step with both corrections to
/// make. It sees only its latest rework, so the first would be lost.
fn with_open_rework(reason: &str, current: &StepExecution) -> String {
    let done = matches!(
        current.status,
        StepExecutionStatus::Completed
            | StepExecutionStatus::AwaitingAcceptance
            | StepExecutionStatus::WaitingConfirmation
    );
    match &current.rework {
        Some(open) if !done && !reason.contains(&open.reason) => format!(
            "{reason}\n\n上一次返工的要求尚未完成，仍须一并满足（与本次冲突时以本次为准）：\n{}",
            open.reason
        ),
        _ => reason.into(),
    }
}

impl Engine {
    /// What the operator told this manager after `since`, word for word.
    pub(super) fn operator_words(
        &self,
        commit: &mut WorkflowCommit<'_>,
        controller: &str,
        since: u64,
    ) -> Result<Vec<Value>> {
        let selected = one(
            self.store.as_ref(),
            "controller_user_inputs",
            &json!([controller, since]).to_string(),
        )?;
        commit.witness([version(&selected)])?;
        selected
            .value
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|row| {
                let row = self.store.restore_runtime_record(row)?;
                let input = ConfigurationRecord::from_storage(row)?;
                Ok(json!({"input":input.data["input"],"at":input.created_at}))
            })
            .collect()
    }

    /// A step may wait long after the rework that created it. What the operator said until it
    /// is dispatched goes along, so it never acts on a reason that was taken back.
    pub(crate) fn correct_rework(
        &self,
        commit: &mut WorkflowCommit<'_>,
        next: &mut StepExecution,
    ) -> Result<()> {
        let Some(rework) = next.rework.as_mut() else {
            return Ok(());
        };
        let Some(source) = &rework.corrections else {
            return Ok(());
        };
        let words = self.operator_words(commit, &source.controller_id, source.since)?;
        if words.is_empty() || !(rework.assessment.is_null() || rework.assessment.is_object()) {
            return Ok(());
        }
        // Those since the refusal are attached already; these came after the rework.
        let mut all = rework.assessment["operator_inputs"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        all.extend(words);
        rework.assessment["operator_inputs"] = json!(all);
        if rework.assessment["precedence"].is_null() {
            rework.assessment["precedence"] = json!(REWORK_PRECEDENCE);
        }
        Ok(())
    }

    /// What refused the work and what the operator told the manager since, word
    /// for word, attached to a manager's rework so a paraphrase cannot drop it.
    /// Every impacted step that is told the reason receives it.
    fn verbatim_rework_evidence(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        impacted: &BTreeSet<String>,
        step: &str,
    ) -> Result<Value> {
        if let Some((_, words)) = &commit.review_supplement {
            return Ok(json!({"operator_inputs":words,"reworked_step":step,
                "precedence":REWORK_PRECEDENCE}));
        }
        let WorkflowActor::Controller { controller_id, .. } = commit.context.actor() else {
            return Ok(Value::Null);
        };
        let refusals = platform_refusals(
            &root.instance.steps,
            impacted,
            step,
            crate::names_upstream_defect,
        );
        if refusals.is_empty() {
            return Ok(Value::Null);
        }
        let since = refusals.iter().map(|(_, at)| *at).max().unwrap_or(0);
        let mut evidence = json!({
            "platform_refusals": refusals.into_iter().map(|(refusal, _)| refusal).collect::<Vec<_>>(),
            "reworked_step": step,
            "precedence": REWORK_PRECEDENCE,
        });
        let words = self.operator_words(commit, controller_id, since)?;
        if !words.is_empty() {
            evidence["operator_inputs"] = json!(words);
        }
        Ok(evidence)
    }

    pub(crate) fn rust_retry_count(
        &self,
        resources: &WorkflowResources,
    ) -> Result<(crate::concurrency::ResourceSnapshot, u64)> {
        let record = one(
            self.store.as_ref(),
            "workflow_rust_retries",
            &json!([
                resources.instance.project_id,
                resources.record.id,
                resources.execution.node_id
            ])
            .to_string(),
        )?;
        let count = record
            .value
            .as_ref()
            .and_then(|v| v["count"].as_u64())
            .unwrap_or(0);
        Ok((record, count))
    }

    pub fn logical_retries(
        &self,
        resources: &WorkflowResources,
    ) -> Result<(crate::concurrency::ResourceSnapshot, u64)> {
        let execution = &resources.execution;
        let attempts = one(
            self.store.as_ref(),
            "workflow_logical_retries",
            &json!([
                resources.instance.project_id,
                resources.record.id,
                execution.node_id,
                execution.id
            ])
            .to_string(),
        )?;
        let used = attempts
            .value
            .as_ref()
            .and_then(|v| v["count"].as_u64())
            .unwrap_or(0);
        Ok((attempts, used))
    }

    pub(crate) fn require_logical_retry_budget(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        definition: &StepDefinition,
    ) -> Result<crate::concurrency::ResourceSnapshot> {
        let (attempts, used) = self.logical_retries(resources)?;
        let started = attempts
            .value
            .as_ref()
            .and_then(|v| v["started"].as_u64())
            .unwrap_or(0);
        if started != 0
            && used >= definition.budget.retry_limit
            && !commit.is_human_driven_in_root(&resources.instance.root_instance_id)?
        {
            return Err(err("retry_budget_exhausted", "步骤自动重试额度已用尽"));
        }
        commit.witness([version(&attempts)])?;
        Ok(attempts)
    }

    pub(crate) fn prepare_native_retry(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        rework: bool,
    ) -> Result<StepExecution> {
        require(
            !resources.execution.failure.as_ref().is_some_and(|f| {
                crate::registered_engine_extensions()
                    .iter()
                    .any(|ext| ext.is_conflict_failure_code(&f.code))
            }),
            "真实冲突需要架构师判断影响后安排返工",
        )?;
        if !rework
            && resources
                .execution
                .failure
                .as_ref()
                .is_some_and(WorkflowFailure::requires_delivery_refresh)
        {
            return self.prepare_delivery_refresh(commit, root, resources);
        }
        // The plan's retry budget is for steps that failed. One that was only cut off counts
        // against the budget of the step itself.
        if !rework
            && matches!(commit.context.actor(), WorkflowActor::Driver { .. })
            && !crate::workflow_recovery::interrupted_agent_retry_safe(&resources.execution)
        {
            let (attempts, count) = self.rust_retry_count(resources)?;
            if count >= root.instance.plan.document.scheduling.max_retries {
                return Err(err("retry_budget_exhausted", "Rust 自动调度重试额度已用尽"));
            }
            commit.witness([version(&attempts)])?;
        }
        self.prepare_native_retry_scope(commit, root, resources, rework, None)
    }
    fn prepare_delivery_refresh(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        failed: &WorkflowResources,
    ) -> Result<StepExecution> {
        let document = &root.instance.plan.document;
        let candidate_check = crate::require_delivery_evidence_step(
            document,
            crate::EvidencePurpose::CandidateCheck,
        )?;
        let publication_key =
            crate::require_delivery_evidence_step(document, crate::EvidencePurpose::Publication)?;
        let source_regression = crate::require_delivery_evidence_step(
            document,
            crate::EvidencePurpose::PostPublicationCheck,
        )?;
        let review =
            crate::require_delivery_evidence_step(document, crate::EvidencePurpose::Review)?;
        require(
            matches!(
                failed.execution.status,
                StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
            ) && !commit.execution_active(failed)?,
            "原操作尚未停止，暂时不能刷新目标",
        )?;
        for ext in crate::registered_engine_extensions() {
            ext.on_retry_failed_step(self, commit, failed)?;
        }
        let regression = document
            .steps
            .iter()
            .find(|s| s.key == candidate_check)
            .ok_or_else(|| err("storage", "合并回归步骤缺失"))?;
        let StepExecutor::Tool { arguments, .. } = &regression.executor else {
            return Err(err("configuration_required", "合并回归必须为平台工具"));
        };
        let Some(InputBinding::Source { source }) = arguments.get("workspace") else {
            return Err(err("configuration_required", "合并回归缺少确切 PR 来源"));
        };
        let publication = document
            .steps
            .iter()
            .find(|s| s.key == source.step)
            .ok_or_else(|| err("storage", "PR 步骤缺失"))?;
        let StepExecutor::Tool {
            tool_ref,
            arguments,
            ..
        } = &publication.executor
        else {
            return Err(err("configuration_required", "PR 创建必须为平台工具"));
        };
        require(
            root.instance
                .plan
                .definitions
                .get(tool_ref)
                .and_then(|r| crate::handler_registry::stored_definition_semantics(&r.data))
                .is_some_and(|s| s.reconciliation == crate::ReconciliationKind::DeliveryStart),
            "刷新不能改变发布合同",
        )?;
        let Some(InputBinding::Source { source }) = arguments.get("target") else {
            return Err(err("configuration_required", "PR 缺少目标读取来源"));
        };
        let target = root.step(self, &source.step)?;
        let affected = document.impacted_nodes(&BTreeSet::from([target.execution.step.clone()]));
        require(
            affected.contains(&failed.execution.step)
                && !affected.contains(review)
                && !affected.contains(source_regression)
                && affected.iter().all(|key| {
                    document
                        .steps
                        .iter()
                        .any(|s| &s.key == key && root.instance.plan.can_refresh_delivery_step(s))
                }),
            "目标刷新只能重做后续平台验证、发布意见及人工审核",
        )?;
        let state = one(
            self.store.as_ref(),
            "governance",
            &format!("workflow-delivery:{}", root.record.id),
        )?;
        let published = root.step(self, publication_key)?;
        require(
            published.execution.status == StepExecutionStatus::Completed,
            "目标刷新必须保留已接纳的源发布",
        )?;
        let reviewed = root.step(self, review)?;
        require(
            reviewed.execution.status == StepExecutionStatus::Completed,
            "目标刷新必须保留已接纳的代码评审",
        )?;
        let source_revision = text(&reviewed.execution.inputs["workspace"], "revision")?;
        if state.value.is_some() {
            let saved = crate::platform_facts::restored(self, &state)?;
            require(saved.data["synchronized"] != true, "已完成合入不能重新刷新")?;
        }
        commit.witness([
            version(&state),
            version(&published.step),
            version(&reviewed.step),
        ])?;
        let key = format!("delivery-refresh:{}:{source_revision}", root.record.id);
        let budget = one(self.store.as_ref(), "governance", &key)?;
        commit.witness([version(&budget)])?;
        let used = budget
            .value
            .as_ref()
            .and_then(|r| r["data"]["used"].as_u64())
            .unwrap_or(0);
        let definition = document
            .steps
            .iter()
            .find(|s| s.key == failed.execution.step)
            .ok_or_else(|| err("storage", "目标刷新步骤合同缺失"))?;
        self.require_logical_retry_budget(commit, failed, definition)?;
        if !commit.is_human_driven(root)? {
            require(
                used < definition.budget.retry_limit,
                "当前源版本的目标刷新额度已耗尽",
            )?;
        }
        let mut row = if budget.value.is_some() {
            crate::platform_facts::restored(self, &budget)?
        } else {
            let mut r = record(
                "workflow_delivery_refresh_budget",
                root.record.id.clone(),
                root.record.scope.clone(),
                "目标版本刷新额度".into(),
                1,
                None,
                json!({}),
                false,
            );
            r.id = key;
            r
        };
        let data = json!({"used":used+1,"source_revision":source_revision,"failed_execution":failed.execution.id});
        if budget.value.is_some() {
            crate::governance::update_record(&mut row, data);
        } else {
            row.data = data;
            row.content_hash = content_digest(&row.refs, &row.data);
        }
        commit.change(crate::concurrency::ResourceChange {
            resource: budget.resource,
            value: row.to_storage(),
        })?;
        self.prepare_native_retry_scope(commit, root, &target, true, Some(&affected))
    }
    pub fn prepare_native_retry_scope(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        rework: bool,
        scope: Option<&BTreeSet<String>>,
    ) -> Result<StepExecution> {
        self.prepare_native_retry_with_assessment(commit, root, resources, rework, scope, None)
    }

    pub fn prepare_native_retry_with_assessment(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        rework: bool,
        scope: Option<&BTreeSet<String>>,
        assessment: Option<&Value>,
    ) -> Result<StepExecution> {
        let execution = &resources.execution;
        let manual_technical_retry = !rework
            && (matches!(commit.context.actor(), WorkflowActor::Human)
                || commit.method == "runtime.workflow.reconciliation.retry");
        let impacted = if let Some(scope) = scope {
            scope.clone()
        } else if rework {
            root.instance
                .plan
                .document
                .impacted_nodes(&BTreeSet::from([execution.step.clone()]))
        } else {
            BTreeSet::new()
        };
        if rework
            && let Some(reader) = &self.domain_reader
            && let Some(reason) = reader.rework_block_reason(self, resources)?
        {
            return Err(err("blocked", reason));
        }
        if rework
            && scope.is_none()
            && matches!(commit.context.actor(), WorkflowActor::Controller { .. })
            && execution.failure.as_ref().is_some_and(|f| {
                f.effect == ExecutionFailureEffect::NotApplied
                    && crate::names_upstream_defect(&f.code)
            })
        {
            return Err(err(
                "blocked",
                "上游产物有缺陷。当前为失败的检查步骤，不能在此返工。读取 recovery.upstream_writers，定位生成缺陷的步骤，使用该步骤的 execution_id、expected_step_revision 和具体 reason 调用 workflow.step.rework。无需评审预演。",
            ));
        }
        let confirmation_blocked_rework = rework
            && scope.is_none()
            && matches!(commit.context.actor(), WorkflowActor::Controller { .. })
            && self.domain_reader.as_ref().is_some_and(|reader| {
                root.instance.steps.iter().any(|candidate| {
                    impacted.contains(&candidate.step)
                        && matches!(
                            candidate.status,
                            StepExecutionStatus::Queued
                                | StepExecutionStatus::WaitingConfirmation
                                | StepExecutionStatus::Failed
                        )
                        && root.step(self, &candidate.id).ok().is_some_and(|res| {
                            if let Some(producer) = reader.blocked_decision_producer(self, &res) {
                                return producer == execution.id;
                            }
                            candidate.status == StepExecutionStatus::WaitingConfirmation
                                && reader.confirmation_block_reason(self, &res).is_some()
                        })
                })
            });
        // A downstream check refused the work before any effect: nobody
        // rejected it in a review, so the manager sends the producing step
        // back on its own stated finding.
        let upstream_defect_rework = rework
            && scope.is_none()
            && matches!(commit.context.actor(), WorkflowActor::Controller { .. })
            && refused_downstream(
                &root.instance.steps,
                &impacted,
                &execution.step,
                crate::names_upstream_defect,
            );
        let doc = &root.instance.plan.document;
        // Nobody has taken this result yet, so the manager who checks it before accepting
        // may send it back to its author instead. A result that misses its own rule is not
        // the manager's to accept or to have repeated.
        let unaccepted_rework = rework
            && scope.is_none()
            && matches!(commit.context.actor(), WorkflowActor::Controller { .. })
            && returnable(doc, execution)
            && self.native_step_readiness(root, resources)?["actions"]["accept"]["allowed"] == true;
        let supplement = if rework
            && scope.is_none()
            && matches!(commit.context.actor(), WorkflowActor::Controller { .. })
            && commit.command.payload["reason"]
                .as_str()
                .is_some_and(|s| s.starts_with(super::supplements::SUPPLEMENT_REASON))
        {
            let (reason, words) = self
                .completion_supplement(commit, root, resources)?
                .ok_or_else(|| err("blocked", "本轮没有可复核的补件"))?;
            require(
                commit.command.payload["reason"] == reason,
                "补件已变化，请重新读取当前步骤",
            )?;
            Some(words)
        } else {
            None
        };
        // Keep the workflow paused until the manager resumes it. The reviewer
        // sees the previous report and counterexample through normal rework.
        let review_challenge = if rework
            && scope.is_none()
            && root.instance.paused
            && matches!(commit.context.actor(), WorkflowActor::Controller { .. })
            && fresh_review_challenge(
                execution,
                &root.instance.steps,
                &impacted,
                commit.command.payload["reason"]
                    .as_str()
                    .unwrap_or_default(),
            )
            && let Some(review) = doc
                .review_policies
                .values()
                .find(|p| p.review_step == execution.step)
            && let Some(node) = doc.steps.iter().find(|s| s.key == execution.step)
            && node.confirmation == ConfirmationPolicy::Automatic
            && matches!(node.executor, StepExecutor::Agent { .. })
            && node.access.writable_paths.is_empty()
        {
            let mut selection = FactSelection::default();
            selection.rule(&review.rejected_when);
            selection.rule(&node.completion);
            let selected = resources.selected_facts(self.store.as_ref(), &selection)?;
            commit.witness(selected.reads.versions().iter().cloned())?;
            node.completion.evaluate(&selected.facts)
                && !review.rejected_when.evaluate(&selected.facts)
        } else {
            false
        };
        if confirmation_blocked_rework || upstream_defect_rework || unaccepted_rework {
            let reason = commit.command.payload["reason"]
                .as_str()
                .filter(|reason| !reason.trim().is_empty());
            require(reason.is_some(), "主管退回产物需要写明核查结论与修订要求")?;
        }
        // The review passed, and a machine or another role has since shown otherwise.
        let contradiction = if rework
            && scope.is_none()
            && !confirmation_blocked_rework
            && !upstream_defect_rework
            && !unaccepted_rework
            && matches!(commit.context.actor(), WorkflowActor::Controller { .. })
        {
            let reason = commit.command.payload["reason"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            self.contradicting_evidence(commit, root, execution, &impacted, &reason)?
        } else {
            None
        };
        if contradiction.is_some() {
            require(
                commit.command.payload["reason"]
                    .as_str()
                    .is_some_and(|reason| !reason.trim().is_empty()),
                "依据反证返工需要写明反例、预期、实际和可保留的内容",
            )?;
        }
        // The delegation this step issued stopped without a delivery: run the
        // issuing step again under the same signed requirements and grant.
        let delegation_stopped = rework
            && scope.is_none()
            && matches!(commit.context.actor(), WorkflowActor::Controller { .. })
            && match crate::workflow_delegation::stopped_origin(
                self,
                &root.instance.root_instance_id,
                &execution.id,
            )? {
                Some(reads) => {
                    commit.witness(reads)?;
                    true
                }
                None => false,
            };
        require(
            !rework
                || scope.is_some()
                || confirmation_blocked_rework
                || upstream_defect_rework
                || unaccepted_rework
                || review_challenge
                || supplement.is_some()
                || contradiction.is_some()
                || delegation_stopped
                || root.instance.plan.document.rework_policies.is_empty()
                || matches!(commit.context.actor(), WorkflowActor::Human),
            "此 Workflow 的业务返工需要评审驳回及其确切预演，或能推翻已通过评审的反证。反证是运行后失败的验证工具，或另一岗位的否定结论，后者须在 reason 引用其执行或产物编号。若评审交付失败，先按评审步骤的 recovery 修正原报告。已有拒绝依据时，用 workflow.rework.preview 的原选择及 preview_hash 返工",
        )?;
        if !manual_technical_retry {
            self.require_execution_time(resources)?;
        }
        let definition = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == execution.step)
            .ok_or_else(|| err("storage", "原重试步骤定义缺失"))?;
        require(
            rework
                || matches!(
                    execution.status,
                    StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
                )
                || (manual_technical_retry
                    && execution.status == StepExecutionStatus::NeedsReconciliation
                    && matches!(
                        definition.executor,
                        StepExecutor::Control | StepExecutor::Workflow { .. }
                    )),
            "此执行不能技术重试",
        )?;
        require(
            !commit.execution_active(resources)?,
            "原执行器或工具调用尚未停止，请稍后重试",
        )?;
        if !rework {
            let group = one(
                self.store.as_ref(),
                "workflow_children_source",
                &execution.id,
            )?;
            commit.witness([version(&group)])?;
            for id in group
                .value
                .as_ref()
                .and_then(|r| r["data"]["children"].as_array())
                .into_iter()
                .flatten()
            {
                let child = WorkflowHeaderFacts::read(
                    self,
                    id.as_str()
                        .ok_or_else(|| err("storage", "子流程身份无效"))?,
                )?;
                commit.witness([version(&child.header)])?;
                if manual_technical_retry {
                    // A failed descendant was selected before reaching this
                    // branch. Rebuilding is only for an empty/cancelled tree.
                    require(
                        !child.instance.steps.iter().any(|s| {
                            matches!(
                                s.status,
                                StepExecutionStatus::Completed
                                    | StepExecutionStatus::WaitingConfirmation
                                    | StepExecutionStatus::AwaitingAcceptance
                            )
                        }),
                        "子流程已有交付，不能重复执行",
                    )?;
                }
                require(
                    (manual_technical_retry
                        && child.instance.status == StepExecutionStatus::Cancelled)
                        || child.instance.plan.document.rework_policies.is_empty()
                        || !child.instance.steps.iter().any(|e| e.started.is_some()),
                    "已开始的子流程不能通过技术重试重建；请重试原子执行或使用共享额度的业务返工",
                )?;
            }
            if !manual_technical_retry
                && execution
                    .failure
                    .as_ref()
                    .is_some_and(|f| f.effect == ExecutionFailureEffect::Unknown)
            {
                return Err(err(
                    "needs_reconciliation",
                    "原操作缺少执行回执，暂时无法重复提交",
                ));
            }
            crate::step_sessions::guard_tool_retry(resources, definition, manual_technical_retry)?;
            if !manual_technical_retry {
                self.require_logical_retry_budget(commit, resources, definition)?;
            }
        }
        if rework {
            self.reopen_rework_owner(commit, root)?;
            if assessment.is_none() && commit.method != "workflow.delivery.republish" {
                self.consume_native_rework_budgets(commit, root, &impacted)?;
            }
            if matches!(commit.context.actor(), WorkflowActor::Human)
                && root.record.id == root.instance.root_instance_id
            {
                let driver = one(self.store.as_ref(), "workflow_driver_root", &root.record.id)?;
                commit.witness([version(&driver)])?;
                if let Some(driver) = driver
                    .value
                    .filter(|row| agent_driver(&row["data"]["mode"]))
                    && let Some(blocked) = root.instance.steps.iter().find(|step| {
                        impacted.contains(&step.step)
                            && driver["data"]["recovery_execution_id"] == step.id
                    })
                {
                    let blocked = root.step(self, &blocked.id)?;
                    let ready = self.native_step_readiness(root, &blocked)?;
                    if ready["recovery"]["status"] == "external_blocked" {
                        commit.witness(blocked.reads.versions().iter().cloned())?;
                        self.return_external_recovery_to_rust(commit, root, &blocked.execution.id)?;
                    }
                }
            }
        }
        let checkpoint = if rework {
            self.native_rework_checkpoint(commit, resources, definition)?
        } else {
            execution.rework_workspace.clone()
        };
        // Refuse a new attempt before archiving executions or consuming retries.
        // A genuine sealed checkpoint is the next writer's effective base.
        if rework && let Some(checkpoint) = &checkpoint {
            commit.require_sealed_rework_workspace(resources, definition, &checkpoint.workspace)?;
        } else if !manual_technical_retry
            && let Some(name) = &definition.access.workspace_input
            && let Some(workspace) = checkpoint
                .as_ref()
                .map(|c| &c.workspace)
                .or_else(|| execution.inputs.get(name))
        {
            let mut effective = execution.clone();
            effective.inputs.insert(name.clone(), workspace.clone());
            commit.require_writer_workspace(resources, definition, &effective)?;
        }
        // The reason goes to every impacted step, so what corrects it goes along:
        // a reviewer who reads only the reason would still act on a refusal the
        // operator has since withdrawn.
        let verbatim = if let Some(words) = supplement {
            json!({"operator_inputs":words,"reworked_step":execution.step,"precedence":REWORK_PRECEDENCE})
        } else if rework {
            self.verbatim_rework_evidence(commit, root, &impacted, &execution.step)?
        } else {
            Value::Null
        };
        let corrections = rework_corrections(commit);
        let mut result = None;
        for previous in root
            .instance
            .steps
            .iter()
            .filter(|e| e.id == execution.id || (rework && impacted.contains(&e.step)))
        {
            let selected = root.step(self, &previous.id)?;
            require(
                !commit.execution_active(&selected)?,
                "受影响的执行或子流程仍有活动写者或未完成的调用",
            )?;
            self.cancel_quiescent_native_children(commit, &selected.execution)?;
            let current = &selected.execution;
            let physical = root
                .instance
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.key == current.step)
                .is_some_and(|s| {
                    matches!(
                        s.executor,
                        StepExecutor::Agent { .. } | StepExecutor::Tool { .. }
                    )
                });
            if physical
                && !manual_technical_retry
                && current
                    .failure
                    .as_ref()
                    .is_some_and(|f| f.effect == ExecutionFailureEffect::Unknown)
            {
                return Err(err(
                    "needs_reconciliation",
                    "原操作缺少执行回执，请重试原步骤",
                ));
            }
            let (attempts, _) = self.logical_retries(&selected)?;
            commit.witness([version(&attempts)])?;
            let mut history = record(
                "workflow_execution_history",
                current.id.clone(),
                root.record.scope.clone(),
                current.step.clone(),
                1,
                None,
                json!(current),
                true,
            );
            history.refs.insert(
                "physically_started".into(),
                json!(
                    attempts
                        .value
                        .as_ref()
                        .is_some_and(|v| v["current_started"] == true)
                ),
            );
            history.content_hash = content_digest(&history.refs, &history.data);
            commit.new_record(history, &format!("workflow-history:{}", current.id))?;
            commit.withdraw_superseded_requests(&selected)?;
            let mut next = current.clone();
            // A new operator request starts its own clock on physical dispatch.
            // Automatic attempts and business rework retain their time limits.
            if manual_technical_retry {
                next.time_budget = None;
            }
            next.provider_wait = None;
            next.id = stable_object_id(
                self.store.as_ref(),
                &commit.command.command_id,
                &format!("replacement:{}", current.id),
            )?;
            let target_definition = definition;
            let definition = root
                .instance
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.key == current.step)
                .ok_or_else(|| err("storage", "后继步骤定义缺失"))?;
            next.plan_revision_id = root.instance.active_plan_revision_id.clone();
            next.workflow_revision_id = root.instance.workflow_ref.clone();
            next.node_id = definition.node_id.clone();
            next.contract_digest = configuration_hash(definition);
            let inherits_checkpoint = current.id == execution.id
                || workspace_source_binding(target_definition)
                    .is_some_and(|src| workspace_source_binding(definition) == Some(src));
            next.rework_workspace = if inherits_checkpoint {
                checkpoint.clone()
            } else {
                None
            };
            if rework {
                let outputs = if current.outputs.is_empty() {
                    let history = one(
                        self.store.as_ref(),
                        "workflow_last_outputs",
                        &json!([root.record.id, current.node_id]).to_string(),
                    )?;
                    commit.witness([version(&history)])?;
                    history
                        .value
                        .as_ref()
                        .map(|r| {
                            serde_json::from_value(r["data"]["outputs"].clone())
                                .map_err(|e| err("storage", e.to_string()))
                        })
                        .transpose()?
                        .unwrap_or_default()
                } else {
                    current.outputs.clone()
                };
                next.inputs.clear();
                next.input_digest.clear();
                let mut verbatim = verbatim.clone();
                if current.id == execution.id
                    && let Some(evidence) = &contradiction
                {
                    if !verbatim.is_object() {
                        verbatim = json!({});
                    }
                    verbatim["contradicts_review"] = evidence.clone();
                }
                next.rework = (current.id == execution.id
                    || crate::workflow_rework::has_prior_attempt(current)
                    || !outputs.is_empty())
                .then(|| StepReworkContext {
                    assessment: if let Some(assessment) = assessment {
                        let assessment = if current.id == execution.id {
                            assessment.clone()
                        } else {
                            Value::Null
                        };
                        attach_refusal(assessment, &verbatim)
                    } else {
                        let mut assessment = commit.command.payload["rework"].clone();
                        if let Some(history) = &commit.review_repair_history {
                            assessment["repair_history"] = history.clone();
                        }
                        attach_refusal(assessment, &verbatim)
                    },
                    previous_execution_id: current.id.clone(),
                    reason: with_open_rework(
                        commit.command.payload["reason"]
                            .as_str()
                            .unwrap_or("workflow.step.rework"),
                        current,
                    ),
                    outputs,
                    corrections: corrections.clone(),
                });
                if current.started.is_some() || current.status != StepExecutionStatus::Queued {
                    next.round += 1;
                }
                next.retry_of = None;
            } else {
                next.inputs = execution.inputs.clone();
                next.input_digest = execution.input_digest.clone();
                next.retry_of = Some(current.id.clone());
                if !definition.access.writable_paths.is_empty()
                    && crate::workflow_recovery::interrupted_agent_retry_safe(current)
                {
                    // A runtime switch gives the plan a new revision and leaves the step,
                    // its contract and its permissions as they were.
                    let switched = next.plan_revision_id != current.plan_revision_id
                        && self.runtime_successor(
                            &root.record.id,
                            &current.plan_revision_id,
                            &next.plan_revision_id,
                        )?;
                    require(
                        (switched || next.plan_revision_id == current.plan_revision_id)
                            && next.node_id == current.node_id
                            && next.contract_digest == current.contract_digest,
                        "含工作区改动的重试必须沿用原冻结步骤",
                    )?;
                    let mut kept = json!({"previous_execution_id":current.id,
                        "checkpoint_id":current.failure.as_ref().unwrap().source_ref});
                    if switched {
                        kept["amendment"] = json!({"kind":"runtime_switch",
                            "from_plan_revision_id":current.plan_revision_id,
                            "to_plan_revision_id":next.plan_revision_id,
                            "from_contract_digest":current.contract_digest,
                            "to_contract_digest":next.contract_digest});
                    }
                    let mut handoff = record(
                        "workflow_retry_workspace",
                        next.id.clone(),
                        root.record.scope.clone(),
                        "重试保留原工作区".into(),
                        1,
                        None,
                        kept,
                        true,
                    );
                    handoff.id = format!("workflow-retry-workspace:{}", next.id);
                    commit.insert_record(&handoff)?;
                }
                if let Some(failure) = &current.failure
                    && failure.code == "needs_manager"
                {
                    let reason = commit.command.payload["reason"].as_str().unwrap_or("");
                    let mut directive = record(
                        "workflow_manager_retry",
                        next.id.clone(),
                        root.record.scope.clone(),
                        "经理重试指令".into(),
                        1,
                        None,
                        json!({"source_execution_id":current.id,"diagnosis_source_ref":failure.source_ref,
                            "diagnosis":failure.message.chars().take(4096).collect::<String>(),"reason":reason}),
                        true,
                    );
                    directive.id = format!("workflow-manager-retry:{}", next.id);
                    commit.insert_record(&directive)?;
                }
            }
            next.failure = None;
            next.agent_revision_id = None;
            next.sequence = 1;
            next.status = StepExecutionStatus::Queued;
            crate::step_sessions::link_successor(current, &mut next, true);
            next.session_id = None;
            next.turn_id = None;
            next.tool_call_id = None;
            next.outputs.clear();
            next.started = None;
            next.finished = None;
            next.budget_wait_started = None;
            next.budget_waited_ms = 0;
            next.reason.clear();
            next.runtime_context = Value::Null;
            if rework && current.failure.is_some() && next.rework.is_some() {
                next.runtime_context =
                    json!({"rework_failure":crate::workflow_recovery::failure_evidence(current)});
            }
            if rework
                && current.id == execution.id
                && let Some(context) = &next.rework
            {
                if !next.runtime_context.is_object() {
                    next.runtime_context = json!({});
                }
                next.runtime_context["rework_scope"] = super::contradiction::rework_scope(
                    &root.instance,
                    &impacted,
                    &current.step,
                    &context.outputs,
                );
            }
            if !rework && current.id == execution.id {
                super::retry_drafts::freeze(
                    self,
                    commit,
                    resources,
                    current,
                    target_definition,
                    &mut next,
                    definition,
                )?;
            }
            if current.id == execution.id
                && (assessment.is_some()
                    || confirmation_blocked_rework
                    || review_challenge
                    || (!rework
                        && (current.runtime_context["repair_protocol"] == 1
                            || matches!(definition.executor, StepExecutor::Tool { .. })
                            || current
                                .failure
                                .as_ref()
                                .is_some_and(|failure| failure.code == "needs_manager"))))
            {
                let reason = commit.command.payload["reason"]
                    .as_str()
                    .filter(|reason| !reason.trim().is_empty());
                if !rework && matches!(commit.context.actor(), WorkflowActor::Controller { .. }) {
                    require(reason.is_some(), "经理重试需要基于原诊断的具体修复动作")?;
                }
                let default = assessment
                    .and_then(|value| value["instructions"].as_str())
                    .unwrap_or_else(|| {
                        current
                            .failure
                            .as_ref()
                            .map(|failure| failure.message.as_str())
                            .unwrap_or("按原执行证据重跑")
                    });
                let action = reason.unwrap_or(default).to_owned();
                let phase = if manual_technical_retry {
                    "human"
                } else if matches!(commit.context.actor(), WorkflowActor::Driver { .. }) {
                    "driver"
                } else {
                    "manager"
                };
                self.prepare_workflow_repair_attempt(
                    commit, &selected, &next, &action, phase, None,
                )?;
            }
            commit.replace_step(&selected, &mut next)?;
            if current.id == execution.id {
                result = Some(next);
            }
        }
        if root.instance.status != StepExecutionStatus::Running {
            let mut header = root.instance.as_ref().clone();
            header.status = StepExecutionStatus::Running;
            commit.header(root, &header)?;
        }
        self.reopen_native_ancestors(commit, root)?;
        result.ok_or_else(|| err("storage", "未生成原执行的后继"))
    }
    pub(crate) fn cancel_quiescent_native_children(
        &self,
        commit: &mut WorkflowCommit<'_>,
        execution: &StepExecution,
    ) -> Result<()> {
        let selected = one(
            self.store.as_ref(),
            "workflow_children_source",
            &execution.id,
        )?;
        commit.witness([version(&selected)])?;
        if let Some(raw) = &selected.value {
            let ids = raw["data"]["children"]
                .as_array()
                .ok_or_else(|| err("storage", "子流程集合缺失"))?;
            for id in ids {
                let child = WorkflowHeaderFacts::read(
                    self,
                    id.as_str()
                        .ok_or_else(|| err("storage", "子流程身份无效"))?,
                )?;
                self.reopen_rework_owner(commit, &child)?;
                for execution in &child.instance.steps {
                    let physical = child
                        .instance
                        .plan
                        .document
                        .steps
                        .iter()
                        .find(|s| s.key == execution.step)
                        .is_some_and(|s| {
                            matches!(
                                s.executor,
                                StepExecutor::Agent { .. } | StepExecutor::Tool { .. }
                            )
                        });
                    if physical
                        && commit.method == "workflow.step.retry"
                        && matches!(commit.context.actor(), WorkflowActor::Human)
                    {
                        let actual = child.step(self, &execution.id)?;
                        commit.witness(actual.reads.versions().iter().cloned())?;
                        require(
                            !matches!(
                                actual.execution.status,
                                StepExecutionStatus::Completed
                                    | StepExecutionStatus::WaitingConfirmation
                                    | StepExecutionStatus::AwaitingAcceptance
                            ),
                            "子流程已有交付，不能重复执行",
                        )?;
                        if let Some(step) = child
                            .instance
                            .plan
                            .document
                            .steps
                            .iter()
                            .find(|s| s.key == actual.execution.step)
                        {
                            crate::step_sessions::guard_tool_retry(&actual, step, true)?;
                        }
                    } else if physical
                        && execution
                            .failure
                            .as_ref()
                            .is_some_and(|f| f.effect == ExecutionFailureEffect::Unknown)
                    {
                        return Err(err(
                            "needs_reconciliation",
                            "子流程仍有未知副作用，不能取消并返工",
                        ));
                    }
                    self.cancel_quiescent_native_children(commit, execution)?;
                    commit.withdraw_superseded_requests(&child.step(self, &execution.id)?)?;
                }
                if !matches!(
                    child.instance.status,
                    StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
                ) {
                    let mut next = child.instance.as_ref().clone();
                    next.cancel_requested = true;
                    next.paused = false;
                    next.status = StepExecutionStatus::Cancelled;
                    commit.header(&child, &next)?;
                } else {
                    commit.witness([version(&child.header)])?;
                }
            }
        }
        Ok(())
    }
    fn native_rework_checkpoint(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        definition: &StepDefinition,
    ) -> Result<Option<ReworkWorkspaceCheckpoint>> {
        if definition.access.writable_paths.is_empty() {
            return Ok(None);
        }
        let upstream_workspace = if let Some(source) = workspace_source_binding(definition)
            && source.step != "$input"
            && let Some(upstream) = resources
                .instance
                .steps
                .iter()
                .find(|s| s.step == source.step)
            && let Some(output_id) = upstream.outputs.get(&source.port)
        {
            let record = one(self.store.as_ref(), "governance", output_id)?;
            commit.witness([version(&record)])?;
            if record.value.is_some() {
                let row = crate::platform_facts::restored(self, &record)?;
                let value = if source.pointer.is_empty() {
                    Some(row.data["value"].clone())
                } else {
                    row.data["value"].pointer(&source.pointer).cloned()
                };
                value.filter(|v| v.is_object())
            } else {
                None
            }
        } else {
            None
        };
        let input_workspace = definition
            .access
            .workspace_input
            .as_ref()
            .and_then(|n| resources.execution.inputs.get(n));
        let previous_owned;
        let previous = if let Some(upstream) = upstream_workspace {
            previous_owned = upstream;
            &previous_owned
        } else if let Some(found) = resources
            .execution
            .rework_workspace
            .as_ref()
            .filter(|checkpoint| {
                input_workspace.is_none_or(|input| {
                    ["workspace_id", "owner_id", "revision"].iter().all(|key| {
                        input.get(key).is_some() && input.get(key) == checkpoint.workspace.get(key)
                    })
                })
            })
            .map(|c| &c.previous_workspace)
            .or(input_workspace)
        {
            found
        } else {
            return Ok(None);
        };
        require(
            previous["owner_id"] == resources.instance.owner_id,
            "写入返工检查点必须属于当前工作",
        )?;
        let revision = crate::extension_spi::workspace_revision(self, &resources.instance)?
            .ok_or_else(|| err("configuration_required", "返工工作空间代码头未登记"))?;
        commit.witness([version(&revision)])?;
        let actual = revision
            .value
            .as_ref()
            .ok_or_else(|| err("configuration_required", "返工工作空间代码头未登记"))?;
        if previous["revision"] == actual["revision"] {
            return Ok(None);
        }
        let checkpoint = self.sealed_checkpoint(commit, resources, previous, actual)?;
        require(checkpoint.is_some(), "当前代码头缺少该实例的真实平台快照")?;
        Ok(checkpoint)
    }

    /// A rework of an earlier step restarts the writers after it. The input of
    /// such a writer still names the version the plan started from, while its
    /// workspace holds what this run sealed since. Without a sealed version the
    /// dispatch check decides, as for any other difference.
    pub(crate) fn restarted_writer_checkpoint(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        workspace: &Value,
    ) -> Result<Option<ReworkWorkspaceCheckpoint>> {
        if workspace["owner_id"] != resources.instance.owner_id {
            return Ok(None);
        }
        let Some(head) = crate::extension_spi::workspace_revision(self, &resources.instance)?
        else {
            return Ok(None);
        };
        commit.witness([version(&head)])?;
        match &head.value {
            Some(actual) if actual["revision"] != workspace["revision"] => {
                self.sealed_checkpoint(commit, resources, workspace, actual)
            }
            _ => Ok(None),
        }
    }

    /// The snapshot this run took of the registered code head, if it took one.
    fn sealed_checkpoint(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        previous: &Value,
        actual: &Value,
    ) -> Result<Option<ReworkWorkspaceCheckpoint>> {
        let output = one(
            self.store.as_ref(),
            "workflow_snapshot_checkpoint",
            &json!([
                resources.record.id,
                resources.instance.owner_id,
                previous["workspace_id"],
                actual["revision"],
                crate::platform_handlers()
                    .into_iter()
                    .filter(|name| crate::handler_semantics(name)
                        .is_some_and(|s| s.produces_workspace_snapshot))
                    .collect::<Vec<_>>(),
            ])
            .to_string(),
        )?;
        commit.witness([version(&output)])?;
        if output.value.is_none() {
            return Ok(None);
        }
        let row = crate::platform_facts::restored(self, &output)?;
        let call = one(
            self.store.as_ref(),
            "governance",
            &text(&row.data["provenance"], "call_id")?,
        )?;
        commit.witness([version(&call)])?;
        let call = crate::platform_facts::restored(self, &call)?;
        require(
            row.r#type == "workflow_output"
                && row.immutable
                && row.data["provenance"]["kind"] == "platform"
                && row.data["provenance"]["tool"]
                    .as_str()
                    .and_then(crate::handler_registry::handler_semantics)
                    .is_some_and(|s| s.produces_workspace_snapshot)
                && row.data["provenance"]["pointer"] == ""
                && call.r#type == "platform_call"
                && call.data["status"] == "succeeded"
                && call.data["request"]["instance_id"] == resources.record.id
                && call.data["receipt"] == row.data["value"],
            "返工检查点缺少原平台执行回执",
        )?;
        Ok(Some(ReworkWorkspaceCheckpoint {
            previous_workspace: previous.clone(),
            output_id: row.id,
            workspace: row.data["value"].clone(),
        }))
    }
    pub(crate) fn reopen_native_ancestors(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
    ) -> Result<()> {
        let mut parent = root.instance.parent_execution_id.clone();
        let mut seen = BTreeSet::new();
        while let Some(id) = parent {
            require(seen.insert(id.clone()), "实际祖先存在环")?;
            let owner = one(self.store.as_ref(), "workflow_execution_owner", &id)?;
            commit.witness([version(&owner)])?;
            let ancestor = WorkflowHeaderFacts::read(
                self,
                &text(
                    owner
                        .value
                        .as_ref()
                        .ok_or_else(|| err("not_found", "原祖先归属缺失"))?,
                    "instance_id",
                )?,
            )?;
            if ancestor.instance.cancel_requested
                || ancestor.instance.status == StepExecutionStatus::Cancelled
            {
                break;
            }
            let resources = ancestor.step(self, &id)?;
            if matches!(
                resources.execution.status,
                StepExecutionStatus::Completed
                    | StepExecutionStatus::AwaitingAcceptance
                    | StepExecutionStatus::WaitingConfirmation
            ) {
                self.invalidate_rework_ancestors(commit, &ancestor, &resources.execution)?;
                return Ok(());
            }
            if matches!(
                resources.execution.status,
                StepExecutionStatus::Failed | StepExecutionStatus::NeedsReconciliation
            ) {
                let mut next = resources.execution.clone();
                next.status = StepExecutionStatus::Running;
                next.reason.clear();
                next.failure = None;
                next.finished = None;
                commit.step(&resources, &mut next)?;
                if ancestor.instance.status != StepExecutionStatus::Running {
                    let mut next = ancestor.instance.as_ref().clone();
                    next.status = StepExecutionStatus::Running;
                    commit.header(&ancestor, &next)?;
                }
            } else {
                commit.witness(resources.reads.versions().iter().cloned())?;
            }
            parent = ancestor.instance.parent_execution_id.clone();
        }
        Ok(())
    }
    pub(crate) fn prepare_native_execution_reconciliation(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        human_retry: bool,
    ) -> Result<StepExecution> {
        let execution = &resources.execution;
        let recheck_output = matches!(
            commit.method,
            "workflow.step.reconcile" | "workflow.execution.reconcile"
        ) && commit.command.payload["resolution"]
            .as_str()
            .unwrap_or("inspect")
            == "inspect"
            && commit.command.payload["execution_id"] == execution.id
            && !root.instance.cancel_requested
            && (crate::workflow_recovery::rejected_agent_output(execution)
                || self.unsettled_negative_call(commit, execution)?);
        require(
            execution.status == StepExecutionStatus::NeedsReconciliation
                || recheck_output
                || (human_retry
                    && matches!(
                        execution.status,
                        StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
                    )),
            "原执行无需核对",
        )?;
        let previous = one(
            self.store.as_ref(),
            "workflow_reconciliation_active",
            &resources.execution.id,
        )?;
        require(previous.value.is_none(), "该步骤正在恢复，请稍后查看")?;
        commit.witness([version(&previous)])?;
        let mut ext_resolution = None;
        let retry = commit.method == "workflow.step.retry";
        if !root.instance.cancel_requested && (retry || commit.method == "workflow.step.rework") {
            for ext in crate::registered_engine_extensions() {
                if let Some(res) = ext.retry_target_resolution(self, commit, root, resources)? {
                    ext_resolution = Some(res);
                    break;
                }
            }
        }
        let source_recovery = ext_resolution.is_some();
        let resolution = if let Some(res) = ext_resolution {
            res
        } else if commit.method == "workflow.step.rework" {
            return Err(err("execution_interrupted", "执行中断，请重试此步骤"));
        } else if retry {
            // The caller cannot convert a retry into a signed effect decision.
            "inspect"
        } else {
            commit.command.payload["resolution"]
                .as_str()
                .unwrap_or("inspect")
        };
        require(
            source_recovery || ["inspect", "not_applied", "applied"].contains(&resolution),
            "未知核对处置",
        )?;
        if resolution != "inspect" && !source_recovery {
            require(
                matches!(commit.context.actor(), WorkflowActor::Human),
                "副作用人工裁定需要实际 Human 签署",
            )?;
            let evidence = text(&commit.command.payload, "evidence")?;
            require(
                !evidence.trim().is_empty() && evidence.chars().count() <= 4096,
                "请提供此次核对的具体依据，最多 4096 字",
            )?;
            if !root.instance.cancel_requested
                && self.workflow_has_recovery_manager(commit, root, &execution.id)?
                && self.workflow_reconciliation_recovery(commit, resources)?["human_required"]
                    != true
            {
                return Err(err(
                    "technical_recovery_pending",
                    "请等待调度 Agent 核对原执行，再按外部证据裁定副作用",
                ));
            }
        }
        let inspection_attempts = if !source_recovery && resolution == "inspect" {
            let recovery = self.workflow_reconciliation_recovery(commit, resources)?;
            require(
                !matches!(commit.context.actor(), WorkflowActor::Controller { .. })
                    || recovery["status"] == "needs_manager",
                "自动恢复已结束，可手动重试此步骤",
            )?;
            recovery["attempts"].as_u64().unwrap_or(0).saturating_add(1)
        } else {
            0
        };
        let mut next = resources.execution.clone();
        // Only the authenticated retry command can grant a single follow-up
        // dispatch. A controller inspection or arbitrary payload cannot opt in.
        let retry_operator = if human_retry {
            require(
                commit.method == "workflow.step.retry" && commit.context.can_sign_human_decision(),
                "步骤重试需要操作员权限",
            )?;
            commit
                .context
                .authorize_method("workflow.step.dispatch", self.store.project_id().as_deref())?;
            commit.context.operator_identity()
        } else {
            None
        };
        let data = json!({
            "status":"prepared", "instance_id":root.record.id, "node_id":next.node_id,
            "execution_id":next.id, "plan_revision_id":next.plan_revision_id,
            "control_version":root.instance.control_version, "input_digest":next.input_digest,
            "contract_digest":next.contract_digest, "original_step_revision":resources.step.revision,
            "original_header_version":version(&root.header), "command":commit.command,
            "actor":commit.context.actor(), "resolution":resolution, "evidence":commit.command.payload["evidence"],
            "issuer":"kernel_reconciliation","inspection_attempts":inspection_attempts,
            "host_build":crate::controller_updates::host_build(),
            "retry_requested":human_retry,"retry_operator":retry_operator
        });
        let id = commit.new_record(
            record(
                "workflow_reconciliation",
                next.id.clone(),
                root.record.scope.clone(),
                "处理原执行结果".into(),
                1,
                None,
                data,
                false,
            ),
            "workflow-reconciliation",
        )?;
        if !next.runtime_context.is_object() {
            next.runtime_context = json!({});
        }
        next.runtime_context["reconciliation_request_id"] = json!(id);
        commit.step(resources, &mut next)?;
        Ok(next)
    }
}

#[cfg(test)]
mod upstream_defect_tests {
    use super::*;

    fn step(
        name: &str,
        status: StepExecutionStatus,
        failure: Option<(&str, ExecutionFailureEffect)>,
    ) -> StepExecution {
        let mut execution: StepExecution = serde_json::from_value(json!({
            "id": format!("e-{name}"), "workflow_instance_id": "w", "workflow_revision_id": "r",
            "path": name, "step": name, "node_id": name, "round": 1, "sequence": 1,
            "status": "queued", "plan_revision_id": "p", "input_digest": "i",
            "contract_digest": "c", "inputs": {}, "outputs": {}, "agent_revision_id": null,
            "session_id": null, "turn_id": null, "tool_call_id": null, "started": null,
            "finished": null, "reason": ""
        }))
        .expect("minimal execution");
        execution.status = status;
        execution.failure = failure.map(|(code, effect)| WorkflowFailure {
            code: code.into(),
            message: String::new(),
            source_ref: "s".into(),
            kind: ExecutionFailureKind::Technical,
            effect,
        });
        execution
    }

    fn impacted(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn challenge_references_the_pending_report_once_and_cannot_invalidate_started_work() {
        use StepExecutionStatus::*;
        let mut review = step("review", AwaitingAcceptance, None);
        review.outputs.insert("result".into(), "report-123".into());
        let mut later = step("publish", Queued, None);
        let scope = impacted(&["review", "publish"]);
        let check = |r: &StepExecution, next: &StepExecution, reason: &str| {
            fresh_review_challenge(r, &[r.clone(), next.clone()], &scope, reason)
        };
        let example = "report-123: empty pages disappear";
        assert!(check(&review, &later, example));
        assert!(!check(&review, &later, "report-123"));
        assert!(!check(&review, &later, "other report"));
        later.status = Running;
        assert!(!check(&review, &later, example));
        later.status = Queued;
        review.round = 2;
        assert!(!check(&review, &later, example));
        review.round = 1;
        for status in [WaitingConfirmation, Completed, Failed] {
            review.status = status;
            assert!(!check(&review, &later, example));
        }
    }

    #[test]
    fn direct_rework_without_selection_keeps_operator_corrections() {
        let original = json!({"platform_refusals":[{"message":"bad reference"}],"operator_inputs":[{"input":"full reference"}]});
        assert_eq!(attach_refusal(Value::Null, &original), original);
        assert_eq!(attach_refusal(Value::Null, &Value::Null), Value::Null);
        let selected = attach_refusal(json!({"policy":"delivery"}), &original);
        assert_eq!(selected["policy"], "delivery");
        assert_eq!(selected["operator_inputs"], original["operator_inputs"]);
    }

    #[test]
    fn a_refusal_is_carried_word_for_word_with_its_step_and_time() {
        let mut refused = step(
            "publication",
            StepExecutionStatus::Failed,
            Some(("candidate_check_failed", ExecutionFailureEffect::NotApplied)),
        );
        refused.failure.as_mut().unwrap().message =
            "第 1 条用例（positive）：字段 rows 期望 [..]，实际 [..]".into();
        refused.finished = Some(42);
        let steps = [
            step("implementation", StepExecutionStatus::Completed, None),
            refused,
            step(
                "review",
                StepExecutionStatus::Failed,
                Some(("candidate_check_failed", ExecutionFailureEffect::Unknown)),
            ),
        ];
        let named = |code: &str| code == "candidate_check_failed";
        let found = platform_refusals(
            &steps,
            &impacted(&["implementation", "publication", "review"]),
            "implementation",
            named,
        );
        assert_eq!(found.len(), 1, "only a refusal without effect counts");
        assert_eq!(found[0].0["step"], "publication");
        assert_eq!(found[0].0["code"], "candidate_check_failed");
        assert!(
            found[0].0["message"]
                .as_str()
                .unwrap()
                .contains("字段 rows")
        );
        assert_eq!(found[0].1, 42);
        assert!(
            platform_refusals(
                &steps,
                &impacted(&["implementation"]),
                "implementation",
                named
            )
            .is_empty()
        );
    }

    #[test]
    fn only_a_downstream_not_applied_failure_with_a_named_code_counts() {
        let named = |code: &str| code == "candidate_check_failed";
        let steps = [
            step("implementation", StepExecutionStatus::Completed, None),
            step(
                "publication",
                StepExecutionStatus::Failed,
                Some(("candidate_check_failed", ExecutionFailureEffect::NotApplied)),
            ),
        ];
        let downstream = impacted(&["implementation", "publication"]);
        assert!(refused_downstream(
            &steps,
            &downstream,
            "implementation",
            named
        ));
        // The failure belongs to another code, or may have had an effect.
        assert!(!refused_downstream(
            &steps,
            &downstream,
            "implementation",
            |_| false
        ));
        let applied = [
            step("implementation", StepExecutionStatus::Completed, None),
            step(
                "publication",
                StepExecutionStatus::Failed,
                Some(("candidate_check_failed", ExecutionFailureEffect::Unknown)),
            ),
        ];
        assert!(!refused_downstream(
            &applied,
            &downstream,
            "implementation",
            named
        ));
        // A step outside the impacted set, or the step itself, never counts.
        assert!(!refused_downstream(
            &steps,
            &impacted(&["implementation"]),
            "implementation",
            named
        ));
        assert!(!refused_downstream(
            &steps,
            &downstream,
            "publication",
            named
        ));
    }

    #[test]
    fn a_step_that_refuses_the_delivery_with_the_generic_code_sends_the_producer_back() {
        let steps = [
            step("implement", StepExecutionStatus::Completed, None),
            step(
                "build",
                StepExecutionStatus::Failed,
                Some((
                    crate::UPSTREAM_DEFECT_CODE,
                    ExecutionFailureEffect::NotApplied,
                )),
            ),
        ];
        let downstream = impacted(&["implement", "build"]);
        assert!(refused_downstream(
            &steps,
            &downstream,
            "implement",
            crate::names_upstream_defect
        ));
        // An ordinary blocked step is not an upstream defect.
        let blocked = [
            step("implement", StepExecutionStatus::Completed, None),
            step(
                "build",
                StepExecutionStatus::Failed,
                Some(("blocked", ExecutionFailureEffect::NotApplied)),
            ),
        ];
        assert!(!refused_downstream(
            &blocked,
            &downstream,
            "implement",
            crate::names_upstream_defect
        ));
    }
}
