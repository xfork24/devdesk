//! Bounded control queries and readiness use actual selected workflow facts.
//! Display eligibility is advisory; every command repeats authoritative CAS.
use crate::{
    concurrency::ResourceSnapshot,
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_facts::FactSelection,
    workflow_resources::{WorkflowResources, version},
    *,
};
use WorkflowActionEligibility as Eligibility;

/// The recovery kind of a step a person stopped: it waits for that person, who was not asked.
pub(crate) const STOPPED_BY_PERSON: &str = "stopped_by_person";

/// A step that may have made the delivered work: it writes files, or its children do.
fn writes_work(step: &StepDefinition) -> bool {
    !step.access.writable_paths.is_empty() || matches!(step.executor, StepExecutor::Workflow { .. })
}

/// What the manager asked a person about this step as it stands now. A request about an
/// earlier plan, control decision or attempt asks for nothing any more.
pub(crate) fn asked_person<'a>(
    decisions: &'a ResourceSnapshot,
    root: &WorkflowHeaderFacts,
    resources: &WorkflowResources,
) -> Option<&'a Value> {
    decisions
        .value
        .as_ref()
        .and_then(Value::as_array)?
        .iter()
        .map(|row| &row["data"])
        .find(|data| {
            let asked = &data["request"]["arguments"];
            data["actor"]["kind"] == "controller"
                && matches!(data["status"].as_str(), Some("pending" | "approved"))
                && data["request"]["operation"] == "workflow.step.input"
                && data["plan_revision_id"] == root.instance.active_plan_revision_id
                && asked["control_version"] == root.instance.control_version
                && asked["expected_step_revision"] == resources.step.revision
        })
        .map(|data| &data["request"])
}

/// What is left for the person in charge once the automatic retries have ended: whether their
/// own retry would be taken, or only an earlier step can change the outcome.
fn what_a_person_can_do(resources: &WorkflowResources, step: &StepDefinition) -> &'static str {
    let refused = crate::step_sessions::guard_tool_retry(resources, step, true).err();
    match refused.as_ref().map(|error| error.code.as_str()) {
        Some("operation_already_applied") => {
            "操作已经生效，不能重试。负责人核对回执后，退回产生输入的步骤重做，或修改计划"
        }
        Some(_) => {
            "参数不变，重试仍会被拒。负责人核对失败原因后，退回产生输入的步骤重做，或修改计划"
        }
        None => "负责人核对失败原因后重试本步骤，或退回产生输入的步骤重做",
    }
}

impl Engine {
    /// The refusal for a step the domain holds, under the domain's own code if it has one.
    pub(crate) fn external_block_error(
        &self,
        resources: &WorkflowResources,
        reason: String,
    ) -> Error {
        let details = self
            .domain_reader
            .as_ref()
            .and_then(|reader| reader.step_external_block_details(self, resources))
            .unwrap_or_default();
        err(
            details["block"]["code"]
                .as_str()
                .unwrap_or("delegation_authorization_required"),
            reason,
        )
    }
    /// Who moves a failed or stopped step on when no rule above names anybody. The steps behind
    /// it wait for good, so it is the manager's to restart or a person's to decide, never
    /// nobody's.
    fn ended_step_recovery(
        &self,
        selected: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        step: &StepDefinition,
        retry: &Eligibility,
    ) -> Result<Option<Value>> {
        let execution = &resources.execution;
        let stopped = execution.status == StepExecutionStatus::Cancelled;
        if !stopped && execution.status != StepExecutionStatus::Failed {
            return Ok(None);
        }
        // The steps of the child workflow carry what happened and who moves it.
        if !stopped
            && matches!(step.executor, StepExecutor::Workflow { .. })
            && execution
                .failure
                .as_ref()
                .is_some_and(|failure| failure.code == "child_execution_failed")
        {
            return Ok(None);
        }
        if stopped {
            let stop = one(self.store.as_ref(), "workflow_stop_source", &execution.id)?;
            selected.witness([version(&stop)])?;
            let data = stop.value.as_ref().map(|row| &row["data"]);
            if data.is_some_and(|data| data["actor"]["kind"] == "human") {
                let reason = data
                    .and_then(|data| data["reason"].as_str())
                    .filter(|reason| !reason.trim().is_empty())
                    .map_or_else(String::new, |reason| format!("：{reason}"));
                return Ok(Some(
                    json!({"status":"external_blocked","kind":STOPPED_BY_PERSON,
                    "operation":null,"human_required":true,
                    "reason":format!("人停止了本步骤{reason}"),
                    "guidance":"停止本步骤的人重试它，或修改计划"}),
                ));
            }
            if retry.allowed {
                return Ok(Some(json!({"status":"needs_manager","kind":"stopped_step",
                    "operation":"workflow.step.retry","human_required":false,
                    "reason":"本步骤已停止，后面的步骤在等它的结果",
                    "guidance":"仍需要这个结果时重试。不再需要时修改计划"})));
            }
        }
        // A worker that has not let go yet is checked again until it has.
        if retry.allowed
            || retry.code == "retry_in_progress"
            || selected.execution_active(resources)?
        {
            return Ok(None);
        }
        let exhausted = matches!(
            retry.code.as_str(),
            "retry_budget" | "execution_wall_timeout"
        );
        Ok(Some(json!({
            "status":if exhausted {"exhausted"} else {"external_blocked"},
            "kind":"ended_step","operation":null,"human_required":true,"reason":retry.reason,
            "guidance":what_a_person_can_do(resources, step),
        })))
    }
    pub(crate) fn native_step_readiness(
        &self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<Value> {
        let c = Command {
            command_id: "readiness-only".into(),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: root.record.id.clone(),
            },
            Some(root.instance.project_id.clone()),
        );
        let mut selected = WorkflowCommit::new(self, "query.workflow.readiness", &c, &context)?;
        let e = &resources.execution;
        let step = root
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.node_id == e.node_id)
            .ok_or_else(|| err("storage", "原步骤合同缺失"))?;
        let pending = one(
            self.store.as_ref(),
            "workflow_change_pending",
            &root.record.id,
        )?;
        let common = if root.instance.cancel_requested
            || matches!(
                root.instance.status,
                StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
            ) {
            Some(Eligibility::blocked("terminal", "流程已结束或取消"))
        } else if pending.value.is_some() {
            Some(Eligibility::blocked("change_pending", "运行计划正在变更"))
        } else if let Err(error) = self.require_execution_time(resources) {
            Some(Eligibility::blocked(&error.code, error.message))
        } else {
            None
        };
        let mut selection = FactSelection::default();
        selection.rule(&step.condition);
        selection.rule(&step.completion);
        selection.approval(&step.key);
        for binding in step.inputs.values() {
            selection.binding(binding);
        }
        let facts = resources.selected_facts(self.store.as_ref(), &selection)?;
        let (attempts, retry_count) = self.logical_retries(resources)?;
        let advisory = |result: Result<()>| match result {
            Ok(()) => Eligibility::ready(),
            Err(error) => Eligibility::blocked(&error.code, error.message),
        };
        let external_block_reason = self
            .domain_reader
            .as_ref()
            .and_then(|reader| reader.step_external_block_reason(self, resources));
        let external_block_details = if external_block_reason.is_some() {
            self.domain_reader
                .as_ref()
                .and_then(|reader| reader.step_external_block_details(self, resources))
        } else {
            None
        };
        // The domain names a hold that is not a missing delegation authorization.
        let block = external_block_details
            .as_ref()
            .map(|details| &details["block"])
            .filter(|block| block.is_object());
        let block_code = block
            .and_then(|block| block["code"].as_str())
            .unwrap_or("delegation_authorization_required");
        let block_kind = block
            .and_then(|block| block["kind"].as_str())
            .unwrap_or("delegation_authorization");
        let block_needs_human =
            block.is_none_or(|block| block["human_required"].as_bool().unwrap_or(true));
        let mut input_gap = None;
        let dispatch = if let Some(blocked) = &common {
            blocked.clone()
        } else if e.status != StepExecutionStatus::Queued {
            Eligibility::blocked("execution_state", "步骤已派发或结束")
        } else if let Some(reason) = &external_block_reason {
            Eligibility::blocked(block_code, reason.clone())
        } else {
            advisory((|| {
                selected.require_dispatch(root, resources)?;
                if step.condition.evaluate(&facts.facts)
                    && let Err(error) =
                        crate::configured_runtime::material_inputs(step, &facts.facts)
                {
                    input_gap = Some(error.message.clone());
                    return Err(error);
                }
                Ok(())
            })())
        };
        let accept = if let Some(blocked) = &common {
            blocked.clone()
        } else {
            advisory(selected.require_acceptance(resources, &facts.facts))
        };
        let closed_rework = common.is_none() && self.closed_rework(root, resources)?.is_some();
        let mut retry = if let Some(blocked) = &common {
            blocked.clone()
        } else if closed_rework {
            Eligibility::ready()
        } else if e.status == StepExecutionStatus::NeedsReconciliation {
            let recovery = self.workflow_reconciliation_recovery(&mut selected, resources)?;
            if recovery["status"] == "in_flight" {
                Eligibility::blocked("retry_in_progress", "正在恢复此步骤")
            } else {
                Eligibility::ready()
            }
        } else if !matches!(
            e.status,
            StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
        ) {
            Eligibility::blocked("execution_state", "步骤不在技术失败或取消状态")
        } else if let Some(reason) = &external_block_reason {
            Eligibility::blocked(block_code, reason.clone())
        } else if attempts
            .value
            .as_ref()
            .is_some_and(|v| v["started"].as_u64().unwrap_or(0) > 0)
            && retry_count >= step.budget.retry_limit
        {
            Eligibility::blocked("retry_budget", "技术重试额度已满")
        } else if e
            .failure
            .as_ref()
            .is_some_and(|f| f.effect == ExecutionFailureEffect::Unknown)
        {
            Eligibility::blocked("needs_reconciliation", "执行中断，请重试此步骤")
        } else {
            advisory((|| {
                crate::step_sessions::guard_tool_retry(resources, step, false)?;
                require(
                    !selected.execution_active(resources)?,
                    "原执行器或工具调用尚未停止",
                )
            })())
        };
        let completion = selected.rule(
            &root.instance,
            &step.node_id,
            &step.completion,
            &facts.facts,
        )?;
        let approvals = one(self.store.as_ref(), "workflow_confirmations", &e.id)?;
        let matching = approvals
            .value
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|r| {
                r["data"]["input_digest"] == e.input_digest
                    && r["data"]["outputs"] == json!(e.outputs)
            })
            .collect::<Vec<_>>();
        let overridden = matching
            .iter()
            .any(|r| r["data"]["override_completion"] == true);
        let waiver = one(
            self.store.as_ref(),
            "workflow_waiver",
            &json!([
                root.instance.active_plan_revision_id,
                step.node_id,
                "confirmation"
            ])
            .to_string(),
        )?;
        let waived = selected.waiver(&root.instance, &step.node_id, "confirmation")?;
        let confirmation = matching.first().map(|row| &row["id"]);
        let human =
            step.confirmation != ConfirmationPolicy::Human || confirmation.is_some() || waived;
        let disposition = if confirmation.is_some() {
            "confirmed"
        } else if waived {
            "waived"
        } else if step.confirmation == ConfirmationPolicy::Human {
            "pending"
        } else {
            "not_required"
        };
        let mut delivery_refresh = Value::Null;
        let document = &root.instance.plan.document;
        if let Some(publication_step) =
            crate::delivery_evidence_step(document, crate::EvidencePurpose::Publication)
            && e.failure
                .as_ref()
                .is_some_and(WorkflowFailure::requires_delivery_refresh)
        {
            let published = root.step(self, publication_step)?;
            if published.execution.status == StepExecutionStatus::Completed {
                let reviewed = root.step(
                    self,
                    crate::require_delivery_evidence_step(
                        document,
                        crate::EvidencePurpose::Review,
                    )?,
                )?;
                let source = text(&reviewed.execution.inputs["workspace"], "revision")?;
                let budget = one(
                    self.store.as_ref(),
                    "governance",
                    &format!("delivery-refresh:{}:{source}", root.record.id),
                )?;
                let used = budget
                    .value
                    .as_ref()
                    .and_then(|r| r["data"]["used"].as_u64())
                    .unwrap_or(0);
                let remaining = step
                    .budget
                    .retry_limit
                    .saturating_sub(used.max(retry_count));
                if remaining == 0 {
                    retry = Eligibility::blocked(
                        "delivery_refresh_budget",
                        "当前源版本的目标刷新额度已耗尽",
                    );
                }
                delivery_refresh = json!({"operation":"workflow.step.retry","source_revision":source,"remaining":remaining,"retains_source_review":true,"renews_merge_regression_and_confirmation":true});
            }
        }
        let mut ext_conflict = None;
        let mut ext_readiness = json!({});
        for ext in crate::registered_engine_extensions() {
            if let Some(code) = ext.inspect_step_readiness(
                self,
                root,
                resources,
                &mut selected.reads,
                &mut ext_readiness,
            )? {
                ext_conflict = Some(code);
                break;
            }
        }
        if let Some(code) = ext_conflict {
            retry = Eligibility::blocked(code, "代码冲突需要架构师确定返工范围");
        }
        let actions = WorkflowStepActions {
            dispatch,
            accept,
            retry,
        };
        let confirmation_blocked_reason =
            if e.status == StepExecutionStatus::WaitingConfirmation && !human {
                self.domain_reader
                    .as_ref()
                    .and_then(|reader| reader.confirmation_block_reason(self, resources))
            } else {
                None
            };
        let mut result = json!({"step":step.key,"node_id":step.node_id,"execution":e,"step_revision":resources.step.revision,"dispatchable":actions.dispatch.allowed,"actions":actions,"retry_count":retry_count,"input_gap":input_gap,"completion_satisfied":completion,"completion_overridden":overridden,"human_satisfied":human,"confirmation_status":disposition,"confirmation_ref":confirmation,"confirmation_waiver_ref":if waived{waiver.value.as_ref().map(|r|&r["id"])}else{None},"confirmation_blocked_reason":confirmation_blocked_reason});
        result["retry_limit"] = json!(step.budget.retry_limit);
        if let Some(wait) = step_provider_wait(e) {
            result["provider_wait"] = provider_wait_view(wait);
        }
        if !completion && !overridden {
            result["recovery"] = self.check_recovery_view(&mut selected, root, resources)?;
            if result["recovery"].is_null()
                && let Some((reason, _)) =
                    self.completion_supplement(&mut selected, root, resources)?
            {
                result["recovery"] = json!({"kind":"completion_supplement","status":"needs_manager",
                    "operation":"workflow.step.rework","reason":reason});
            }
        }
        if ((!completion && !overridden) || actions.accept.code == "review_rework_required")
            && result["recovery"].is_null()
            && matches!(
                e.status,
                StepExecutionStatus::AwaitingAcceptance | StepExecutionStatus::WaitingConfirmation
            )
            && root
                .instance
                .plan
                .document
                .review_policies
                .values()
                .any(|p| p.review_step == e.step)
            && self.workflow_has_recovery_manager(&mut selected, root, &e.id)?
        {
            result["recovery"] = self.review_recovery(&mut selected, root, resources)?;
        }
        if let Some(blocked_reason) = &confirmation_blocked_reason
            && result["recovery"].is_null()
            && self.workflow_has_recovery_manager(&mut selected, root, &e.id)?
        {
            let covering_policy = root
                .instance
                .plan
                .document
                .rework_policies
                .iter()
                .find(|(_, policy)| {
                    root.instance
                        .plan
                        .document
                        .impacted_nodes(&std::collections::BTreeSet::from([policy
                            .entry_step
                            .clone()]))
                        .contains(&e.step)
                })
                .map(|(key, _)| key.clone());
            let (budget, remaining, exhausted) = if let Some(policy_key) = covering_policy {
                let (budget_snapshot, budget_view) = self.rework_budget_view(root, &policy_key)?;
                selected.witness([version(&budget_snapshot)])?;
                let exhausted =
                    budget_view["history_baseline_known"] == true && budget_view["remaining"] == 0;
                let remaining = budget_view["remaining"].clone();
                (budget_view, remaining, exhausted)
            } else {
                (Value::Null, Value::Null, false)
            };
            result["recovery"] = json!({
                "status": if exhausted { "exhausted" } else { "needs_manager" },
                "kind": "confirmation_blocked",
                "guidance": if exhausted {None} else {Some("直接对缺陷源步骤调用 workflow.step.rework，使用源步骤的执行编号和当前版本，reason 说明具体修订。省略 decision_ref、rework、preview_hash。无需对已完成的评审做驳回预演。")},
                "operation": if exhausted { None } else { Some("workflow.step.rework") },
                "budget": budget,
                "remaining": remaining,
                "human_required": exhausted,
                "reason": blocked_reason,
            });
        }
        if e.status == StepExecutionStatus::Failed
            && e.failure.as_ref().is_some_and(|failure| {
                failure.effect != ExecutionFailureEffect::Unknown
                    && ((failure.kind == ExecutionFailureKind::Technical
                        && !matches!(
                            failure.code.as_str(),
                            "domain_evidence_rejected" | "child_execution_failed"
                        ))
                        || matches!(step.executor, StepExecutor::Agent { .. }))
            })
        {
            let fixture = self.test_fixture_recovery(&mut selected, root, resources)?;
            let fixture_remaining = fixture
                .as_ref()
                .map(|recovery| self.check_recovery_remaining(root, resources, recovery))
                .transpose()?;
            let fixture_available = fixture_remaining.is_some_and(|remaining| remaining > 0);
            // New facts may still reach a session that asked its manager for them.
            let open_diagnosis = e
                .failure
                .as_ref()
                .is_some_and(|failure| failure.code == "needs_manager")
                && e.session_id.is_some()
                && e.turn_id.is_some()
                && e.sequence < step.budget.max_turns;
            let external_reason = external_block_reason.as_deref().or_else(|| {
                e.failure
                    .as_ref()
                    .filter(|failure| {
                        matches!(
                            failure.code.as_str(),
                            "authentication_required"
                                | "provider_balance"
                                | "configuration_required"
                                | "permission_denied"
                        ) && failure.effect == ExecutionFailureEffect::NotApplied
                    })
                    .map(|failure| failure.message.as_str())
            });
            let exhausted = (actions.retry.code == "retry_budget" && !fixture_available)
                || actions.retry.code == "execution_wall_timeout";
            // A check refused the delivered work before any effect: retrying
            // this step cannot change that, the producing step must be sent back.
            let defect = external_reason
                .is_none()
                .then_some(())
                .and(e.failure.as_ref())
                .filter(|failure| {
                    failure.effect == ExecutionFailureEffect::NotApplied
                        && crate::names_upstream_defect(&failure.code)
                });
            result["recovery"] = json!({
                "status":if external_reason.is_some() {"external_blocked"} else if defect.is_some() || actions.retry.allowed || fixture_available {"needs_manager"} else if exhausted {"exhausted"} else {"blocked"},
                "kind":if external_block_reason.is_some() {block_kind} else if defect.is_some() {"upstream_defect"} else if e.failure.as_ref().is_some_and(|failure| failure.code=="needs_manager") {"agent_diagnosis"} else {"technical_failure"},
                "operation":if defect.is_some() {Some("workflow.step.rework")} else if external_reason.is_some() || exhausted {None} else if !actions.retry.allowed && fixture_available {Some("workflow.step.rework")} else {Some("workflow.step.retry")},
                "remaining":step.budget.retry_limit.saturating_sub(retry_count),
                "human_required":defect.is_none() && (exhausted || (external_reason.is_some() && (external_block_reason.is_none() || block_needs_human))),
                "reason":defect.map(|failure| failure.message.as_str()).or(external_reason),
                "guidance":defect.map(|_| "应在生成缺陷产物的上游步骤调用 workflow.step.rework。用该步骤当前 execution_id 和 expected_step_revision，reason 写明反例和修复要求。不能用失败检查本身的执行编号。不要预演已接纳评审，不传 decision_ref、rework、preview_hash。").or_else(|| block.and_then(|block| block["guidance"].as_str()))
                    .or_else(|| (external_reason.is_none() && exhausted).then(|| what_a_person_can_do(resources, step))),
                "upstream_writers":defect.map(|_| {
                    let doc=&root.instance.plan.document;
                    let ancestors=doc.ancestors(step);
                    doc.steps.iter().filter(|s| ancestors.contains(s.key.as_str()) && writes_work(s))
                      .filter_map(|s|root.instance.steps.iter().find(|e|e.step==s.key && e.status==StepExecutionStatus::Completed))
                      .map(|e| json!({"step":e.step,"execution_id":e.id})).collect::<Vec<_>>()
                }),
                "delegation":external_block_details,
                "continue_operation":if (external_reason.is_none() && actions.retry.allowed && open_diagnosis) || (block.is_some() && open_diagnosis) {Some("workflow.step.input")} else {None},
                "fixture_repair":if external_reason.is_none() && fixture.is_some() {Some("workflow.step.rework")} else {None},
            });
        }
        // The same report on the same basis: what it lacks has to come first.
        if result["recovery"]["kind"] == "agent_diagnosis"
            && result["recovery"]["status"] == "needs_manager"
            && let Some(failure) = &e.failure
            && self.same_cause_limits(resources)?.words
        {
            result["recovery"]["status"] = json!("external_blocked");
            result["recovery"]["kind"] = json!("same_cause");
            result["recovery"]["operation"] = Value::Null;
            result["recovery"]["human_required"] = json!(true);
            result["recovery"]["reason"] = json!(crate::workflow_recovery::same_cause_refusal(
                &failure.message
            ));
        }
        if matches!(
            e.status,
            StepExecutionStatus::Queued | StepExecutionStatus::Failed
        ) && let Some(reason) = &external_block_reason
            && result["recovery"].is_null()
        {
            result["recovery"] = json!({
                "status": "external_blocked",
                "kind": block_kind,
                "operation": Value::Null,
                "remaining": step.budget.retry_limit.saturating_sub(retry_count),
                "human_required": block_needs_human,
                "reason": reason,
                "delegation": external_block_details,
            });
            if let Some(block) = block {
                result["recovery"]["guidance"] = block["guidance"].clone();
            }
        }
        if common.is_none()
            && (actions.retry.allowed || actions.retry.code == "retry_budget")
            && selected.can_repair_agent_output(resources)?
        {
            let exhausted = !actions.retry.allowed || e.sequence >= step.budget.max_turns;
            result["recovery"] = json!({
                "status": if exhausted {"exhausted"} else {"needs_manager"},
                "kind":"agent_output_repair",
                "operation":if exhausted {None} else {Some("workflow.step.input")},
                "continue_operation":if exhausted {None} else {Some("workflow.step.input")},
                "remaining":if exhausted {0} else {step.budget.retry_limit.saturating_sub(retry_count)},
                "human_required":exhausted,
                "turn_id":e.turn_id,
            });
        }
        if closed_rework {
            result["recovery"] = json!({"status":"needs_manager","kind":"closed_rework",
                "operation":"workflow.step.retry","human_required":false,
                "reason":"这次退回无法执行，也没有产生任何结果",
                "guidance":"本步骤的结果已经生效，不能重做。重试会撤回这次退回，恢复本步骤和它之后各步退回前的结果，不会重新执行。恢复后回到提出退回的步骤，补充它缺少的依据再处理"});
        } else if let Some(recovery) = ext_readiness.get("recovery")
            && !recovery.is_null()
        {
            result["recovery"] = recovery.clone();
        } else if !delivery_refresh.is_null() && e.status == StepExecutionStatus::Failed {
            let available = actions.retry.allowed;
            result["recovery"] = json!({"kind":"delivery_target_refresh",
                "status":if available {"needs_manager"} else {"exhausted"},
                "operation":available.then_some("workflow.step.retry"),
                "remaining":delivery_refresh["remaining"],"human_required":!available});
        }
        if common.is_none()
            && matches!(
                e.status,
                StepExecutionStatus::Failed
                    | StepExecutionStatus::AwaitingAcceptance
                    | StepExecutionStatus::WaitingConfirmation
            )
            && result["recovery"]["kind"] != "upstream_defect"
            && let Some(found) = self.review_contradiction(&mut selected, root, resources)?
        {
            result["contradicts_review"] = json!({"evidence":found.evidence,
                "producers":found.producers,"cite":found.cited_as.first()});
        }
        if e.status == StepExecutionStatus::Failed && result["recovery"].is_object() {
            result["recovery"]["correction"] = crate::workflow_recovery::correction_hint(
                step,
                &crate::workflow_recovery::failure_evidence(e),
            );
        }
        if matches!(
            e.status,
            StepExecutionStatus::Queued
                | StepExecutionStatus::Failed
                | StepExecutionStatus::WaitingConfirmation
        ) && let Some(id) = self
            .domain_reader
            .as_ref()
            .and_then(|reader| reader.blocked_decision_producer(self, resources))
            && let Some(source) = root.instance.steps.iter().find(|s| s.id == id)
            && self.workflow_has_recovery_manager(&mut selected, root, &e.id)?
        {
            let exhausted = result["recovery"]["status"] == "exhausted";
            result["recovery"] = json!({"kind":"confirmation_blocked","status":if exhausted {"exhausted"}else{"needs_manager"},
                "operation":(!exhausted).then_some("workflow.step.rework"),"human_required":exhausted,
                "upstream_writers":[{"step":source.step,"execution_id":id}],
                "reason":"上游交付未通过独立验收，须更新对应凭据。",
                "guidance":"查清失败原因。确认已修复后，仅向 upstream_writers 所列的原步骤发送 workflow.step.rework，带当前版本及具体 reason。无需评审预演。不得转发私有验收数据或重做已签部分。"});
        }
        if e.status == StepExecutionStatus::WaitingInput
            && e.failure
                .as_ref()
                .is_some_and(|failure| failure.code == "platform_material_needed")
        {
            let exhausted = e.sequence >= step.budget.max_turns;
            result["recovery"] = json!({"status":if exhausted {"exhausted"} else {"needs_manager"},
            "kind":"platform_material","operation":"workflow.outputs.read",
            "continue_operation":(!exhausted).then_some("workflow.step.input"),
            "human_required":exhausted,"reason":if exhausted {
                "岗位还缺一份平台已有的材料，本步骤的对话次数已用完，由人答复后继续"
            } else {
                "调度 Agent 需定位并转交已存在的平台材料"
            }});
        }
        if e.status == StepExecutionStatus::WaitingInput
            && result["recovery"].is_null()
            && self.workflow_has_recovery_manager(&mut selected, root, &e.id)?
        {
            let decisions = one(self.store.as_ref(), "workflow_step_decisions", &e.id)?;
            selected.witness([version(&decisions)])?;
            let reviewed = asked_person(&decisions, root, resources).is_some();
            result["human_input_requested"] = json!(reviewed);
            if !reviewed {
                result["recovery"] = json!({"kind":"input_review","status":"needs_manager",
                    "operation":"workflow.inspect","continue_operation":"workflow.step.input",
                    "human_required":false,"reason":"调度 Agent 需先核对现有材料及是否确实需要人类输入"});
            }
        }
        if e.status == StepExecutionStatus::NeedsReconciliation && pending.value.is_some() {
            // The change inspects this step itself; only what it cannot settle needs a person.
            let recovery = self.workflow_reconciliation_recovery(&mut selected, resources)?;
            if recovery["human_required"] == true {
                result["recovery"] = recovery;
            }
        }
        let mut publishing = false;
        if e.status == StepExecutionStatus::NeedsReconciliation
            && pending.value.is_none()
            && !e
                .failure
                .as_ref()
                .is_some_and(|failure| failure.code == "child_execution_failed")
        {
            let mut publication = Value::Null;
            for ext in crate::registered_engine_extensions() {
                if let Some(found) = ext.inspect_step_detail_recovery(self, root, resources)? {
                    publication = found;
                    break;
                }
            }
            if publication.is_null()
                || (publication["retry_allowed"] != true
                    && publication["pending"] != true
                    && publication["human_required"] != true)
            {
                result["recovery"] =
                    self.workflow_reconciliation_recovery(&mut selected, resources)?;
            }
            publishing = publication["pending"] == true;
            result["source_publication_recovery"] = publication;
        }
        if common
            .as_ref()
            .is_none_or(|blocked| blocked.code == "execution_wall_timeout")
            && (result["recovery"].is_null() || result["recovery"]["status"] == "blocked")
            && !publishing
            && let Some(recovery) =
                self.ended_step_recovery(&mut selected, resources, step, &actions.retry)?
        {
            result["recovery"] = recovery;
            result["recovery"]["remaining"] =
                json!(step.budget.retry_limit.saturating_sub(retry_count));
        }
        // What a page may offer a person. The same checks run again when they retry.
        if result["recovery"]["human_required"] == true
            && matches!(
                e.status,
                StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
            )
        {
            result["recovery"]["human_retry"] = json!(
                external_block_reason.is_none()
                    && crate::step_sessions::guard_tool_retry(resources, step, true).is_ok()
            );
        }
        if !result["recovery"].is_null() && result["recovery"].get("history").is_none() {
            let history = self.workflow_repair_history(resources)?;
            result["recovery"]["history"] = json!(
                history
                    .value
                    .as_ref()
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(16)
                    .collect::<Vec<_>>()
            );
        }
        if !result["recovery"].is_null() {
            result["manager_assigned"] =
                json!(self.workflow_has_recovery_manager(&mut selected, root, &e.id)?);
        }
        result["delivery_refresh"] = delivery_refresh;
        if matches!(
            e.status,
            StepExecutionStatus::Running | StepExecutionStatus::NeedsReconciliation
        ) && let Some(progress) = self.publication_read_progress(
            &root.instance.project_id,
            &root.instance.root_instance_id,
            e,
        )? {
            result["publication"] = progress;
        }
        Ok(result)
    }
    pub(crate) fn native_completion_ready(&self, root: &WorkflowHeaderFacts) -> Result<bool> {
        if root.instance.cancel_requested
            || matches!(
                root.instance.status,
                StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
            )
            || root.instance.steps.iter().any(|e| {
                !matches!(
                    e.status,
                    StepExecutionStatus::Completed | StepExecutionStatus::Skipped
                )
            })
        {
            return Ok(false);
        }
        if one(
            self.store.as_ref(),
            "workflow_change_pending",
            &root.record.id,
        )?
        .value
        .is_some()
        {
            return Ok(false);
        }
        let first = root
            .instance
            .steps
            .first()
            .ok_or_else(|| err("storage", "流程没有步骤"))?;
        let resources = root.step(self, &first.id)?;
        let mut selection = FactSelection::default();
        selection.rule(&root.instance.plan.document.completion);
        for source in root.instance.plan.document.outputs.values() {
            selection.source(source);
        }
        let facts = resources.selected_facts(self.store.as_ref(), &selection)?;
        let c = Command {
            command_id: "completion-readiness".into(),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: root.record.id.clone(),
            },
            Some(root.instance.project_id.clone()),
        );
        let mut selected = WorkflowCommit::new(self, "query.workflow.completion", &c, &context)?;
        Ok(selected.rule(
            &root.instance,
            "$workflow",
            &root.instance.plan.document.completion,
            &facts.facts,
        )? && root
            .instance
            .plan
            .document
            .outputs
            .values()
            .all(|s| facts.facts.value(s).is_some()))
    }
    pub(crate) fn native_workflow_control_query(&self, method: &str, p: &Value) -> Result<Value> {
        if let Some(result) = self.finite_workflow_control_read(method, p) {
            return result;
        }
        let _scope = self.store.advisory_read_scope();
        let root = WorkflowHeaderFacts::read(
            self,
            p["id"]
                .as_str()
                .or_else(|| p["instance_id"].as_str())
                .ok_or_else(|| err("invalid_params", "缺少流程"))?,
        )?;
        if let Some(project) = p["project_id"].as_str() {
            require(project == root.instance.project_id, "项目不匹配")?;
        }
        if method == "workflow.outputs.read" {
            return self.native_root_outputs(
                &root.instance.project_id,
                &root.instance.root_instance_id,
                p,
            );
        }
        if method == "workflow.events.read" {
            let cursor = p["cursor"].as_u64().unwrap_or(0);
            let limit = p["limit"].as_u64().unwrap_or(100).clamp(1, 100) as usize;
            let rows = self.store.events_after(cursor, limit)?;
            let mut out = vec![];
            for row in &rows {
                let actual = one(self.store.as_ref(), "workflow_run_authority", &row.target)?;
                if row.target == root.instance.root_instance_id
                    || actual
                        .value
                        .as_ref()
                        .is_some_and(|v| v["root_instance_id"] == root.instance.root_instance_id)
                {
                    out.push(row);
                }
            }
            return Ok(
                json!({"events":out,"next_cursor":rows.last().map(|e|e.id).unwrap_or(cursor)}),
            );
        }
        if let Some(id) = p["decision_ref"].as_str() {
            let selected = one(self.store.as_ref(), "governance", id)?;
            let decision = restored(self, &selected)?;
            let pending = if decision.r#type == "workflow_human_decision" {
                restored(
                    self,
                    &one(self.store.as_ref(), "governance", &decision.definition_id)?,
                )?
            } else {
                decision.clone()
            };
            require(
                pending.r#type == "workflow_pending_decision",
                "不是决定请求",
            )?;
            let owner = WorkflowHeaderFacts::read(self, &pending.definition_id)?;
            require(
                owner.instance.root_instance_id == root.instance.root_instance_id,
                "决定不属于当前流程根",
            )?;
            let human = if decision.r#type == "workflow_human_decision" {
                Some(decision.clone())
            } else if let Some(reference) = pending.data["decision_ref"].as_str() {
                Some(restored(
                    self,
                    &one(self.store.as_ref(), "governance", reference)?,
                )?)
            } else {
                None
            };
            if let Some(human) = &human {
                require(
                    human.r#type == "workflow_human_decision"
                        && human.immutable
                        && human.definition_id == pending.id
                        && human.scope == pending.scope
                        && human.data["actor"]["kind"] == "human",
                    "人类决定与原申请不符",
                )?;
            }
            // A Human record contains the actual signed reason, not a request
            // field. Both reference forms expose the signature and preserve
            // chunked access to its complete immutable text.
            let body = if decision.r#type == "workflow_human_decision" {
                let mut signed = decision.data.clone();
                // Preserve the legacy request fields while exposing the actual
                // signature. Its reason/actor always win over request prose.
                for (key, value) in pending.data["request"].as_object().into_iter().flatten() {
                    signed
                        .as_object_mut()
                        .unwrap()
                        .entry(key.clone())
                        .or_insert_with(|| value.clone());
                }
                signed
            } else {
                pending.data["request"].clone()
            };
            let mut out = crate::orchestration::read_chunk(&body, p)?;
            out["decision_ref"] = json!(decision.id);
            out["request_ref"] = json!(pending.id);
            out["status"] = pending.data["status"].clone();
            out["human_decision_ref"] = json!(human.as_ref().map(|r| &r.id));
            out["approved"] = human
                .as_ref()
                .map(|r| r.data["approved"].clone())
                .unwrap_or(Value::Null);
            if let Some(human) = human {
                let reason = human.data["reason"].as_str().unwrap_or("");
                out["reason"] = json!(reason.chars().take(1024).collect::<String>());
                out["reason_truncated"] = json!(reason.chars().count() > 1024);
                out["actor"] = human.data["actor"].clone();
                if let Some(operator) = human
                    .data
                    .get("operator")
                    .filter(|identity| identity.is_object())
                {
                    out["operator"] = operator.clone();
                }
            }
            return Ok(out);
        }
        if method == "workflow.execution.inspect" {
            let id = text(p, "execution_id")?;
            let e = if let Some(e) = root.instance.steps.iter().find(|e| e.id == id) {
                e.clone()
            } else {
                let source = one(self.store.as_ref(), "workflow_history_source", &id)?;
                let row = restored(self, &source)?;
                require(
                    row.r#type == "workflow_execution_history"
                        && row.data["workflow_instance_id"] == root.record.id,
                    "原执行历史不属于当前流程",
                )?;
                row.decode()?
            };
            if let Some(part) = p["part"].as_str() {
                let value = match part {
                    "inputs" => json!(e.inputs),
                    "contract" => {
                        let row = restored(
                            self,
                            &one(self.store.as_ref(), "governance", &e.plan_revision_id)?,
                        )?;
                        row.data["plan"]["document"]["steps"]
                            .as_array()
                            .and_then(|steps| steps.iter().find(|s| s["node_id"] == e.node_id))
                            .cloned()
                            .ok_or_else(|| err("not_found", "原合同缺失"))?
                    }
                    _ => return Err(err("invalid_params", "未知执行读取部分")),
                };
                let mut out = crate::orchestration::read_chunk(&value, p)?;
                out["execution_id"] = json!(id);
                out["plan_revision_id"] = json!(e.plan_revision_id);
                out["part"] = json!(part);
                return Ok(out);
            }
            return Ok(json!(e));
        }
        let offset = p["offset"].as_u64().unwrap_or(0) as usize;
        let limit = p["limit"].as_u64().unwrap_or(32).clamp(1, 64) as usize;
        let mut steps = vec![];
        // Select this page's native executions in one committed read. The
        // advisory scope may reuse these rows during rule/action projection;
        // command admission never uses this scope or its disposable values.
        let keys = root
            .instance
            .steps
            .iter()
            .skip(offset)
            .take(limit)
            .map(|e| {
                crate::concurrency::ResourceKey::new(
                    "workflow_step",
                    json!([root.record.id, e.id]).to_string(),
                )
            })
            .collect::<Vec<_>>();
        self.store.read_resources(&keys)?;
        for e in root.instance.steps.iter().skip(offset).take(limit) {
            steps.push(self.native_step_readiness(&root, &root.step(self, &e.id)?)?);
        }
        let terminal = root.instance.cancel_requested
            || matches!(
                root.instance.status,
                StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
            );
        let mut allowed = vec!["inspect"];
        if !terminal {
            allowed.extend([
                "preview",
                "apply",
                "stop",
                "cancel",
                if root.instance.paused {
                    "resume"
                } else {
                    "pause"
                },
            ]);
            if steps.iter().any(|s| s["dispatchable"] == true) {
                allowed.push("dispatch");
            }
            if steps
                .iter()
                .any(|s| s["actions"]["accept"]["allowed"] == true)
            {
                allowed.push("accept");
            }
            if self.native_completion_ready(&root)? {
                allowed.push("complete");
            }
        }
        // Select display fields before serialization. Serializing the complete
        // compiled plan merely to replace it copies every frozen definition
        // and off-page execution on each lightweight native inspection.
        let mut runtime = Value::Object(
            root.record
                .data
                .as_object()
                .ok_or_else(|| err("storage", "流程头不是对象"))?
                .iter()
                .filter(|(key, _)| !matches!(key.as_str(), "plan" | "steps"))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        );
        if p["view"] == "summary" {
            for item in &mut steps {
                let execution = item["execution"].as_object_mut().unwrap();
                execution.remove("inputs");
                execution.remove("runtime_context");
            }
            runtime["steps"] = json!(steps.iter().map(|s| &s["execution"]).collect::<Vec<_>>());
            let contracts = root.instance.plan.document.steps.iter().skip(offset).take(limit).map(|s| json!({"key":s.key,"node_id":s.node_id,"name":s.name,"dependencies":s.dependencies,"executor":s.executor,"confirmation":s.confirmation})).collect::<Vec<_>>();
            runtime["plan"] = json!({"workflow_revision_id":root.instance.plan.workflow_revision_id,"standard_ref":root.instance.plan.standard_ref,"document":{"steps":contracts},"summary":true,"contract_parts":"workflow.execution.inspect: part=contract"});
            let detail = self
                .store
                .workflow_detail(&crate::read_models::WorkflowDetailQuery::parse(
                    &json!({"id":root.record.id,"view":"status","child_offset":offset}),
                )?)?
                .ok_or_else(|| err("not_found", "流程摘要缺失"))?;
            let total = root.instance.steps.len();
            return Ok(
                json!({"record":{"id":root.record.id,"revision":root.record.revision},"runtime":runtime,"steps":steps,"allowed_actions":allowed,"human_gates":self.controller_human_gates(&root.instance.root_instance_id)?,"page":{"offset":offset,"limit":limit,"total":total,"next_offset":if offset+limit<total{Some(offset+limit)}else{None},"document_complete":false,"summary":true},"children":detail.children,"children_page":{"offset":offset,"more":detail.children_more,"next_offset":detail.next_child_offset}}),
            );
        }
        let mut document = Value::Object(
            root.record.data["plan"]["document"]
                .as_object()
                .ok_or_else(|| err("storage", "冻结计划正文缺失"))?
                .iter()
                .filter(|(key, _)| key.as_str() != "steps")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        );
        document["steps"] = json!(
            root.instance
                .plan
                .document
                .steps
                .iter()
                .skip(offset)
                .take(limit)
                .collect::<Vec<_>>()
        );
        runtime["plan"] = json!({"workflow_revision_id":root.instance.plan.workflow_revision_id,"standard_ref":root.instance.plan.standard_ref,"work_configuration_ref":root.instance.plan.work_configuration_ref,"harness_permission_ref":root.instance.plan.harness_permission_ref,"document":document,"roles":root.instance.plan.roles});
        runtime["steps"] = json!(
            root.instance
                .steps
                .iter()
                .skip(offset)
                .take(limit)
                .collect::<Vec<_>>()
        );
        let detail = self
            .store
            .workflow_detail(&crate::read_models::WorkflowDetailQuery::parse(
                &json!({"id":root.record.id,"view":"status","child_offset":offset}),
            )?)?
            .ok_or_else(|| err("not_found", "流程摘要缺失"))?;
        let total = root.instance.steps.len();
        let budgets = root
            .instance
            .plan
            .document
            .rework_policies
            .keys()
            .map(|key| self.rework_budget_view(&root, key).map(|(_, value)| value))
            .collect::<Result<Vec<_>>>()?;
        Ok(
            json!({"rework_budgets":budgets,"human_gates":self.controller_human_gates(&root.instance.root_instance_id)?,"record":{"id":root.record.id,"revision":root.record.revision},"page":{"offset":offset,"limit":limit,"total":total,"next_offset":if offset+limit<total{Some(offset+limit)}else{None},"document_complete":offset==0&&limit>=total},"runtime":runtime,"steps":steps,"allowed_actions":allowed,"children_page":{"offset":offset,"more":detail.children_more,"next_offset":detail.next_child_offset},"delivery_types":root.instance.plan.definitions.values().filter(|r|r.r#type=="delivery_type").collect::<Vec<_>>(),"children":detail.children}),
        )
    }
}

// --- Merged from workflow_eligibility.rs ---
#[derive(Debug, Clone, Serialize)]
pub struct WorkflowActionEligibility {
    pub allowed: bool,
    pub code: String,
    pub reason: String,
}
impl WorkflowActionEligibility {
    pub(crate) fn ready() -> Self {
        Self {
            allowed: true,
            code: "ready".into(),
            reason: String::new(),
        }
    }
    pub(crate) fn blocked(code: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            allowed: false,
            code: code.into(),
            reason: reason.into(),
        }
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct WorkflowStepActions {
    pub dispatch: WorkflowActionEligibility,
    pub accept: WorkflowActionEligibility,
    pub retry: WorkflowActionEligibility,
}
