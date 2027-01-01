//! Bounded projection of actual runtime receipts into their original execution.
//! Business dispatch/acceptance remains an explicit versioned command.
use crate::{
    concurrency::*,
    governance::record,
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_outputs::WorkflowOutputProof,
    workflow_resources::{WorkflowResources, version},
    *,
};

fn awaiting_output_repair_check(root: &WorkflowHeaderFacts, execution: &StepExecution) -> bool {
    !root.instance.paused && crate::workflow_recovery::rejected_agent_output(execution)
}

fn awaiting_project_regression_check(
    root: &WorkflowHeaderFacts,
    execution: &StepExecution,
) -> bool {
    !root.instance.paused
        && execution.status == StepExecutionStatus::AwaitingAcceptance
        && execution.tool_call_id.is_some()
        && root.instance.plan.document.steps.iter().any(|step| {
            step.key == execution.step
                && matches!(&step.executor, StepExecutor::Tool { tool_ref, .. }
                if root.instance.plan.definitions.get(tool_ref).is_some_and(|tool| {
                    crate::handler_registry::stored_definition_semantics(&tool.data)
                        .is_some_and(|s| s.reports_external_verification_failure)
                }))
        })
}

fn project_regression_failure(
    call: &ConfigurationRecord,
    execution: &StepExecution,
    receipt: &Value,
) -> Option<WorkflowFailure> {
    let request = &call.data["request"];
    let handler = call.data["handler"].as_str()?;
    let semantics = crate::handler_semantics(handler)?;
    if !semantics.reports_external_verification_failure
        || call.r#type != "platform_call"
        || call.data["status"] != "succeeded"
        || request["definition"]["qualified_name"] != handler
        || request["execution_id"] != execution.id
        || request["instance_id"] != execution.workflow_instance_id
        || call.scope.project_id() != request["project_id"].as_str()
        || call.data["receipt"] != *receipt
    {
        return None;
    }
    semantics
        .verifier?
        .execution_failure(&call.id, &request["arguments"], receipt)
}

/// Why a turn was cancelled. One that no worker took has done nothing: the step failed
/// without an effect, so it can be retried or cancelled without proof that anything stopped.
fn cancelled_turn(turn: &Value) -> Error {
    if turn["never_worked"] == true {
        let why = turn["error"].as_str().unwrap_or("已被撤下");
        err("agent_interrupted", format!("Agent 轮次没有开始：{why}")).technical_not_applied()
    } else {
        let message = "Agent 轮次意外取消，可重试此步骤";
        err("agent_interrupted", message).technical_unknown()
    }
}

impl Engine {
    pub(crate) fn observed_workflow_intent(
        &self,
        resources: &WorkflowResources,
        method: &str,
        sequence: u64,
    ) -> Result<ResourceSnapshot> {
        let row = one(
            self.store.as_ref(),
            "workflow_command_intent",
            &crate::workflow_recovery::step_operation(&resources.execution, method, sequence),
        )?;
        if let Some(raw) = &row.value {
            require(
                raw["type"] == "workflow_intent"
                    && raw["definition_id"] == resources.execution.id
                    && raw["data"]["method"] == method
                    && raw["data"]["execution_authority"]["execution_id"] == resources.execution.id
                    && raw["data"]["execution_authority"]["plan_revision_id"]
                        == resources.execution.plan_revision_id
                    && raw["data"]["execution_authority"]["input_digest"]
                        == resources.execution.input_digest,
                "实际运行回执不属于原步骤意图",
            )?;
        }
        Ok(row)
    }
    // Cancellation can change the header between a test finishing and its
    // receipt being admitted. The ordinary observation path no longer runs
    // after a stop. Inspect the sealed result once through normal recovery,
    // retaining its business guards and never authorizing another dispatch.
    fn reconcile_stopped_test(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<bool> {
        let step = &resources.execution;
        let Some(id) = step.tool_call_id.as_deref() else {
            return Ok(false);
        };
        if !matches!(
            step.status,
            StepExecutionStatus::Running | StepExecutionStatus::NeedsReconciliation
        ) || step.runtime_context["reconciliation_request_id"].is_string()
        {
            return Ok(false);
        }
        let selected = one(self.store.as_ref(), "governance", id)?;
        let Some(raw) = selected.value.as_ref() else {
            return Ok(false);
        };
        let data = &raw["data"];
        if raw["type"] != "platform_call"
            || data["issuer"] != "kernel_platform"
            || data["status"] != "needs_reconciliation"
            || data["cancel_requested"] != true
            || data["error"]["code"] != "receipt_conflict"
            || !data["handler"]
                .as_str()
                .and_then(crate::handler_semantics)
                .is_some_and(|s| s.reports_external_verification_failure)
        {
            return Ok(false);
        }
        let call = restored(self, &selected)?;
        let request = &call.data["request"];
        if request["execution_id"] != step.id
            || request["instance_id"] != root.record.id
            || request["definition"]["qualified_name"] != call.data["handler"]
            || !request["caller"].is_null()
            || call.scope != root.record.scope
        {
            return Ok(false);
        }
        let original = one(
            self.store.as_ref(),
            "governance",
            &text(&call.data, "effect_id")?,
        )?;
        let effect = restored(self, &original)?;
        let Some((proof, Ok(Some(_)))) = self.platform_observed(&effect, "result")? else {
            return Ok(false);
        };
        if effect.definition_id != call.id || proof.resource.id != call.data["observation_id"] {
            return Ok(false);
        }
        commit.witness([version(&selected), version(&original), proof])?;
        if step.status == StepExecutionStatus::Running {
            let mut next = step.clone();
            next.status = StepExecutionStatus::NeedsReconciliation;
            next.reason = "取消时收到测试结果，正在处理原测试回执".into();
            commit.step(resources, &mut next)?;
        } else {
            self.prepare_native_execution_reconciliation(commit, root, resources, false)?;
        }
        Ok(true)
    }

    /// The operation of a stopped step ended without an admitted result. Nothing runs any
    /// more, so the step waits for that result to be checked instead of showing as running.
    fn observe_unresolved_stopped_call(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
    ) -> Result<bool> {
        let execution = &resources.execution;
        if execution.status != StepExecutionStatus::Running
            || execution.session_id.is_some()
            || !resources.instance.plan.document.steps.iter().any(|step| {
                step.key == execution.step && matches!(step.executor, StepExecutor::Tool { .. })
            })
        {
            return Ok(false);
        }
        let intent = self.observed_workflow_intent(resources, "workflow.tool.execute", 1)?;
        let Some(id) = intent
            .value
            .as_ref()
            .filter(|row| row["data"]["status"] == "completed")
            .and_then(|row| row["data"]["result"]["id"].as_str())
        else {
            return Ok(false);
        };
        let selected = one(self.store.as_ref(), "governance", id)?;
        let unresolved = selected
            .value
            .as_ref()
            .is_some_and(|row| row["data"]["status"] == "needs_reconciliation");
        if !unresolved {
            return Ok(false);
        }
        // A finished read changed nothing: it is dropped, and the step ends as stopped.
        commit.discard_stopped_read(resources, &selected)?;
        if commit.has_changes() {
            return Ok(true);
        }
        commit.witness([version(&intent), version(&selected)])?;
        let message = "步骤已停止。停止前发起的操作是否已经完成还没有核对，重试此步骤会先核对";
        let mut next = execution.clone();
        next.tool_call_id = Some(id.into());
        next.status = StepExecutionStatus::NeedsReconciliation;
        next.reason = message.into();
        next.failure = Some(WorkflowFailure {
            code: "result_unknown".into(),
            message: message.into(),
            source_ref: id.into(),
            kind: ExecutionFailureKind::Technical,
            effect: ExecutionFailureEffect::Unknown,
        });
        commit.step(resources, &mut next)?;
        Ok(true)
    }

    fn native_workflow_step_observation(
        &self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<()> {
        let execution = &resources.execution;
        let output_repair = awaiting_output_repair_check(root, execution);
        let project_regression = awaiting_project_regression_check(root, execution);
        let child_failure = execution
            .failure
            .as_ref()
            .is_some_and(|f| f.code == "child_execution_failed")
            && root.instance.plan.document.steps.iter().any(|s| {
                s.key == execution.step && matches!(s.executor, StepExecutor::Workflow { .. })
            });
        let timed = execution.time_budget.is_some()
            && !matches!(
                execution.status,
                StepExecutionStatus::Completed
                    | StepExecutionStatus::Cancelled
                    | StepExecutionStatus::Skipped
                    | StepExecutionStatus::Failed
                    | StepExecutionStatus::NeedsReconciliation
            );
        if !matches!(
            execution.status,
            StepExecutionStatus::Running | StepExecutionStatus::NeedsReconciliation
        ) && !child_failure
            && !output_repair
            && !project_regression
            && !root.instance.cancel_requested
            && !timed
        {
            return Ok(());
        }
        let observation = if project_regression {
            "workflow-regression-observe-v2"
        } else {
            "workflow-observe"
        };
        let command = Command {
            command_id: format!(
                "{observation}:{}:{}:{}",
                execution.id, resources.step.revision, root.header.revision
            ),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({"execution_id":execution.id,"original_step_revision":resources.step.revision,"original_header_revision":root.header.revision}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: root.record.id.clone(),
            },
            Some(root.instance.project_id.clone()),
        );
        let mut commit = WorkflowCommit::new(self, "runtime.workflow.observe", &command, &context)?;
        commit.witness(resources.reads.versions().iter().cloned())?;
        commit.coordinator_origin = Some(
            json!({"kind":"runtime_coordinator","workflow_instance_id":root.record.id,"execution_id":execution.id,"step_revision":resources.step.revision}),
        );
        let mut next = execution.clone();
        let mut files = vec![];
        let mut format_repair = None;
        let (cancelled, paused) = self.workflow_observation_control(&mut commit, root)?;
        let stop = one(self.store.as_ref(), "workflow_stop_source", &execution.id)?;
        commit.witness([version(&stop)])?;
        if !cancelled && !root.instance.paused && stop.value.is_some() {
            if self.observe_output_repair_timeout(&mut commit, resources, &stop, &mut next)? {
                commit.step(resources, &mut next)?;
            }
            if commit.has_changes() {
                let fingerprint = configuration_hash(&(
                    "workflow-output-repair-timeout/v1",
                    &command,
                    &commit.reads,
                ));
                commit.finish(&fingerprint, json!({"id":next.id}))?;
                return Ok(());
            }
        }
        if cancelled || stop.value.is_some() {
            if !matches!(
                execution.status,
                StepExecutionStatus::Completed
                    | StepExecutionStatus::Skipped
                    | StepExecutionStatus::Cancelled
            ) {
                if execution.status == StepExecutionStatus::NeedsReconciliation
                    && (self.observe_unresolved_agent_failure(
                        &mut commit,
                        resources,
                        &mut next,
                        true,
                    )? || (cancelled
                        && self.settle_cut_off_agent(&mut commit, resources, &mut next)?))
                {
                    commit.step(resources, &mut next)?;
                } else if !self.reconcile_stopped_test(&mut commit, root, resources)?
                    && !self.observe_unresolved_stopped_call(&mut commit, resources)?
                {
                    next = commit.stop_execution(resources, "原流程或祖先已请求停止")?;
                }
            }
            if !commit.has_changes() {
                return Ok(());
            }
            let fingerprint =
                configuration_hash(&("workflow-observe-stop/v1", &command, &commit.reads));
            commit.finish(&fingerprint, json!({"id":next.id}))?;
            return Ok(());
        }
        if output_repair {
            let turn = execution.turn_id.as_deref().unwrap();
            let id = format!("workflow-agent-output-repair:{}:{turn}", execution.id);
            if one(self.store.as_ref(), "governance", &id)?.value.is_none() {
                let available = commit.can_repair_agent_output(resources)?
                    && !commit.execution_active(resources)?;
                let mut observed = record(
                    "workflow_agent_output_repair",
                    root.record.id.clone(),
                    root.record.scope.clone(),
                    "核对未接纳交付的原工作区".into(),
                    1,
                    None,
                    json!({"execution_id":execution.id,"turn_id":turn,"available":available}),
                    true,
                );
                observed.id = id;
                commit.insert_record(&observed)?;
                let fingerprint = configuration_hash(&(
                    "workflow-agent-output-repair/v1",
                    &command,
                    &commit.reads,
                ));
                commit.finish(&fingerprint, json!({"id":observed.id}))?;
            }
            return Ok(());
        }
        if project_regression {
            let call_id = execution.tool_call_id.as_deref().unwrap();
            let selected = one(self.store.as_ref(), "governance", call_id)?;
            let call = restored(self, &selected)?;
            let receipt = &call.data["receipt"];
            let mut failure = project_regression_failure(&call, execution, receipt);
            if failure.is_none() {
                return Ok(());
            }
            let checked_id = format!("workflow-regression-observed-v2:{}:{call_id}", execution.id);
            if one(self.store.as_ref(), "governance", &checked_id)?
                .value
                .is_some()
            {
                return Ok(());
            }
            commit.witness([version(&selected)])?;
            if failure.is_some() {
                let mut sealed = false;
                for id in execution.outputs.values() {
                    let selected = one(self.store.as_ref(), "governance", id)?;
                    let output = restored(self, &selected)?;
                    if output.r#type == "workflow_output"
                        && output.immutable
                        && output.definition_id == execution.id
                        && output.data["input_digest"] == execution.input_digest
                        && output.data["provenance"]["kind"] == "platform"
                        && output.data["provenance"]["call_id"] == call_id
                        && output.data["value"] == *receipt
                    {
                        commit.witness([version(&selected)])?;
                        sealed = true;
                        break;
                    }
                }
                if !sealed {
                    failure = None;
                }
            }
            if let Some(failure) = failure {
                next.status = StepExecutionStatus::Failed;
                next.reason = failure.message.clone();
                next.failure = Some(failure);
                commit.step(resources, &mut next)?;
            } else {
                let mut checked = record(
                    "workflow_regression_observation",
                    execution.id.clone(),
                    root.record.scope.clone(),
                    "核对项目回归执行".into(),
                    1,
                    None,
                    json!({"call_id":call_id}),
                    true,
                );
                checked.id = checked_id;
                commit.insert_record(&checked)?;
            }
            let fingerprint = configuration_hash(&(
                "workflow-regression-observation/v2",
                &command,
                &commit.reads,
            ));
            commit.finish(&fingerprint, json!({"id":execution.id}))?;
            return Ok(());
        }
        if execution.status == StepExecutionStatus::NeedsReconciliation && !child_failure {
            if self.observe_unresolved_agent_failure(&mut commit, resources, &mut next, false)? {
                commit.step(resources, &mut next)?;
            }
            if commit.has_changes() {
                let fingerprint = configuration_hash(&(
                    "workflow-observe-stopped-agent/v1",
                    &command,
                    &commit.reads,
                    &next,
                ));
                commit.finish(&fingerprint, json!({"id":next.id}))?;
            }
            return Ok(());
        }
        if crate::workflow_recovery::step_provider_wait(execution).is_some() {
            if paused {
                return Ok(());
            }
            if let Some(mut next) = self.drive_step_provider_wait(&mut commit, root, resources)? {
                commit.step(resources, &mut next)?;
                let fingerprint = configuration_hash(&(
                    "workflow-provider-resend/v1",
                    &command,
                    &commit.reads,
                    &next,
                ));
                commit.finish(&fingerprint, json!({"id":next.id}))?;
            }
            return Ok(());
        }
        if let Err(error) = self.require_execution_time(resources) {
            commit.request_execution_stop(resources, "执行计时期限已到或时钟待核对")?;
            next.status = StepExecutionStatus::NeedsReconciliation;
            next.reason = error.message.clone();
            next.failure = Some(WorkflowFailure {
                code: error.code,
                message: error.message,
                source_ref: next.id.clone(),
                kind: ExecutionFailureKind::Technical,
                effect: ExecutionFailureEffect::Unknown,
            });
            commit.step(resources, &mut next)?;
            let fingerprint =
                configuration_hash(&("workflow-time-limit/v1", &command, &commit.reads, &next));
            commit.finish(&fingerprint, json!({"id":next.id}))?;
            return Ok(());
        }
        if execution.status != StepExecutionStatus::Running && !child_failure {
            return Ok(());
        }
        let step = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == execution.step)
            .ok_or_else(|| err("storage", "原执行步骤定义缺失"))?;
        let mut failure_source = execution.id.clone();
        let mut output_diagnostic = None;
        let mut replied: Option<(Id, String)> = None;
        let mut observed_effect = None;
        let mut input_admission_pending = false;
        let operation = (|| -> Result<()> {
            match &step.executor {
                StepExecutor::Agent { .. } => {
                    if execution.session_id.is_none() {
                        let intent = self.observed_workflow_intent(resources, "session.open", 1)?;
                        commit.witness([version(&intent)])?;
                        if let Some(raw) = &intent.value {
                            if raw["data"]["status"] == "failed" {
                                let error = &raw["data"]["error"];
                                if !commit.hold_for_provider(resources, &mut next, error)? {
                                    self.native_step_failure(
                                        &mut next,
                                        error,
                                        &text(raw, "id")?,
                                        "会话准备失败",
                                        ExecutionFailureKind::Technical,
                                    );
                                }
                            } else if raw["data"]["status"] == "completed" && !paused {
                                let sid = text(&raw["data"]["result"], "id")?;
                                let session = one(self.store.as_ref(), "session", &sid)?;
                                let association =
                                    one(self.store.as_ref(), "configured_session_source", &sid)?;
                                let actual: Session = serde_json::from_value(
                                    self.store.restore_runtime_value(
                                        session
                                            .value
                                            .as_ref()
                                            .ok_or_else(|| err("not_found", "实际正式会话缺失"))?,
                                    )?,
                                )
                                .map_err(|e| err("storage", e.to_string()))?;
                                let (owner, owner_guard) = self.session_work_owner(&actual)?;
                                require(
                                    owner == resources.instance.owner_id
                                        && actual.project_id.as_deref()
                                            == Some(resources.instance.project_id.as_str())
                                        && actual.agent
                                            == execution.agent_revision_id.as_deref().unwrap_or("")
                                        && association.value.as_ref().is_some_and(|r| {
                                            r["data"]["execution_id"] == execution.id
                                                && r["data"]["step_session_id"]
                                                    == json!(execution.step_session_id)
                                                && r["data"]["session_round"]
                                                    == json!(execution.session_round)
                                                && r["data"]["instance_id"] == root.record.id
                                                && r["data"]["plan_revision_id"]
                                                    == execution.plan_revision_id
                                        }),
                                    "正式会话不是原步骤的实际接纳结果",
                                )?;
                                commit.witness([
                                    version(&session),
                                    version(&association),
                                    owner_guard,
                                ])?;
                                failure_source = text(raw, "id")?;
                                observed_effect = Some(ExecutionFailureEffect::NotApplied);
                                next.session_id = Some(sid.clone());
                                let earlier = std::mem::take(&mut next.runtime_context);
                                next.runtime_context = self.native_workflow_runtime_context(
                                    &mut commit,
                                    resources,
                                    &actual,
                                )?;
                                let resent = next.provider_wait.clone();
                                let supplemental = match resent.filter(|w| w.turn_id.is_some()) {
                                    Some(wait) => {
                                        for key in [
                                            "repair_history",
                                            "retry_instruction",
                                            "approved_input_ref",
                                        ] {
                                            if !earlier[key].is_null() {
                                                next.runtime_context[key] = earlier[key].clone();
                                            }
                                        }
                                        self.refused_supplement(&wait)?
                                    }
                                    None => {
                                        self.native_retry_supplement(&mut commit, resources, &next)?
                                    }
                                };
                                let input = render_source_task(
                                    &resources.instance,
                                    step,
                                    &next,
                                    supplemental.as_deref(),
                                )?;
                                commit.runtime_intent(resources,&next,"conversation.send",&sid,Some(session.revision),json!({"client_message_id":format!("{}:{}",next.id,next.sequence),"input":input}))?;
                            }
                        }
                    } else {
                        let input = self.observed_workflow_intent(
                            resources,
                            "conversation.send",
                            execution.sequence,
                        )?;
                        commit.witness([version(&input)])?;
                        if let Some(raw) = &input.value {
                            input_admission_pending =
                                next.turn_id.is_none() && raw["data"]["status"] == "prepared";
                            if raw["data"]["status"] == "failed" {
                                let error = &raw["data"]["error"];
                                if !commit.hold_for_provider(resources, &mut next, error)? {
                                    self.native_step_failure(
                                        &mut next,
                                        error,
                                        &text(raw, "id")?,
                                        "轮次准备失败",
                                        ExecutionFailureKind::Technical,
                                    );
                                }
                            } else if next.turn_id.is_none() && raw["data"]["status"] == "completed"
                            {
                                next.turn_id = Some(text(&raw["data"]["result"], "id")?);
                            }
                        }
                        if next.status == StepExecutionStatus::Running
                            && let Some(tid) = next.turn_id.clone()
                        {
                            let rows = self.store.read_resources(&[
                                ResourceKey::new("workflow_turn_observation", &tid),
                                ResourceKey::new("tool_turn", &tid),
                            ])?;
                            require(rows.len() == 2, "实际轮次观察不完整")?;
                            commit.witness(rows.iter().map(version))?;
                            let observed = rows[0]
                                .value
                                .as_ref()
                                .ok_or_else(|| err("not_found", "实际轮次缺失"))?;
                            let turn = &observed["turn"];
                            require(
                                turn["id"] == tid
                                    && turn["session_id"]
                                        == next.session_id.as_deref().unwrap_or("")
                                    && turn["project_id"] == resources.instance.project_id
                                    && turn["revision"] == rows[1].revision,
                                "实际轮次不属于原步骤会话或同一版本",
                            )?;
                            let source = &observed["task_source"]["data"]["source"];
                            require(
                                source["execution_id"] == execution.id
                                    && source["instance_id"] == root.record.id
                                    && source["step_session_id"]
                                        == json!(execution.step_session_id)
                                    && source["session_round"] == json!(execution.session_round),
                                "实际输入缺少该步骤的冻结任务来源",
                            )?;
                            match turn["status"].as_str() {
                                Some("completed") => {
                                    if commit.execution_active(resources)? {
                                        next.status = StepExecutionStatus::NeedsReconciliation;
                                        next.reason = "本轮已结束，执行器或工具调用尚未停止".into();
                                    } else {
                                        failure_source = tid.clone();
                                        observed_effect = Some(ExecutionFailureEffect::Applied);
                                        if let Some(wait) = next.provider_wait.as_mut() {
                                            wait.attempts = 0;
                                        }
                                        let original = observed["assistant"].as_str().unwrap_or("");
                                        replied = Some((tid.clone(), original.to_owned()));
                                        let completed = self.complete_repair_reply(
                                            &mut commit,
                                            resources,
                                            &next,
                                            original,
                                        )?;
                                        let assistant = completed.as_deref().unwrap_or(original);
                                        let mut result =
                                            match crate::agent_output::agent_output_envelope(
                                                assistant,
                                            ) {
                                                Ok(mut parsed) => {
                                                    // A long result may be submitted
                                                    // by reference to what this step
                                                    // validated with spec.lint.
                                                    crate::agent_output::resolve_step_outputs(
                                                        self,
                                                        execution,
                                                        &resources.instance,
                                                        &mut parsed.value,
                                                    )?;
                                                    parsed
                                                }
                                                Err(error) => {
                                                    if error.code == "output_invalid" {
                                                        output_diagnostic = Some((
                                                            tid.clone(),
                                                            crate::agent_output::failure_diagnostic(
                                                                assistant, &error,
                                                            ),
                                                        ));
                                                    }
                                                    if error.code == "output_invalid"
                                                    && next.step == "propose"
                                                    && self.can_resubmit_improvement(&mut commit, root, &next)?
                                                    && self.schedule_workflow_self_repair(
                                                        &mut commit, resources, &mut next,
                                                        "原提案的 JSON 封套未通过解析，未接纳任何候选。",
                                                        "仅重交原提案，保留原依据、适用范围与建议，不执行其他操作。只返回一个合法 JSON 对象。顶层 status、summary、outputs 各出现一次，候选放入 outputs.candidate。检查重复键和括号配对。",
                                                    )?.is_none()
                                                {
                                                    return Ok(());
                                                }
                                                    return Err(error);
                                                }
                                            };
                                        crate::step_sessions::check_round_output(
                                            &resources.instance,
                                            &next,
                                            assistant,
                                            &mut result,
                                        )?;
                                        self.check_improvement_input(
                                            &mut commit,
                                            root,
                                            &result.value,
                                        )?;
                                        if self.repair_unlinked_review(
                                            &mut commit,
                                            root,
                                            resources,
                                            &mut next,
                                            &result.value,
                                        )? {
                                            return Ok(());
                                        }
                                        if !result.repairs.is_empty() {
                                            format_repair = Some((
                                                tid,
                                                configuration_hash(&assistant),
                                                result.repairs,
                                            ));
                                        }
                                        let runtime =
                                            serde_json::from_value(observed["runtime"].clone())
                                                .map_err(|e| err("storage", e.to_string()))?;
                                        files = self.prepare_native_outputs(
                                            &mut commit,
                                            resources,
                                            &mut next,
                                            &result.value,
                                            &WorkflowOutputProof::Agent { runtime },
                                            turn["finished"].as_u64().ok_or_else(|| {
                                                err("storage", "实际完成轮次缺少终止时间")
                                            })?,
                                        )?;
                                    }
                                }
                                Some("needs_reconciliation") => {
                                    next.status = StepExecutionStatus::NeedsReconciliation;
                                    next.reason = crate::workflow_recovery::CHECKING_STOP.into();
                                }
                                Some("failed") => {
                                    let failure = &observed["failure"];
                                    if failure.is_object() {
                                        if !commit
                                            .hold_for_provider(resources, &mut next, failure)?
                                        {
                                            self.native_step_failure(
                                                &mut next,
                                                failure,
                                                &tid,
                                                "实际 Agent 轮次失败",
                                                ExecutionFailureKind::Unknown,
                                            );
                                        }
                                    } else if !self.settle_failed_agent_turn(
                                        &mut commit,
                                        resources,
                                        &mut next,
                                        observed,
                                    )? {
                                        let message = turn["error"].as_str().map_or_else(
                                            || "实际 Agent 轮次失败".to_owned(),
                                            |detail| format!("实际 Agent 轮次失败：{detail}"),
                                        );
                                        self.native_step_failure(
                                            &mut next,
                                            &json!(err("agent_failed", message)),
                                            &tid,
                                            "实际 Agent 轮次失败",
                                            ExecutionFailureKind::Unknown,
                                        );
                                    }
                                }
                                Some("cancelled") => {
                                    self.native_step_failure(
                                        &mut next,
                                        &json!(cancelled_turn(turn)),
                                        &tid,
                                        "Agent 轮次意外取消",
                                        ExecutionFailureKind::Technical,
                                    );
                                }
                                _ => {}
                            }
                        }
                    }
                }
                StepExecutor::Tool { .. } => {
                    let intent =
                        self.observed_workflow_intent(resources, "workflow.tool.execute", 1)?;
                    commit.witness([version(&intent)])?;
                    if let Some(raw) = &intent.value {
                        if raw["data"]["status"] == "failed" {
                            self.native_step_failure(
                                &mut next,
                                &raw["data"]["error"],
                                &text(raw, "id")?,
                                "工具准备失败",
                                ExecutionFailureKind::Technical,
                            );
                        } else if raw["data"]["status"] == "completed" {
                            let id = text(&raw["data"]["result"], "id")?;
                            let selected = one(self.store.as_ref(), "governance", &id)?;
                            let call = restored(self, &selected)?;
                            commit.witness([version(&selected)])?;
                            next.tool_call_id = Some(id.clone());
                            require(
                                matches!(call.r#type.as_str(), "platform_call" | "tool_call")
                                    && call.scope.project_id()
                                        == Some(resources.instance.project_id.as_str()),
                                "工具实际回执身份或范围不符",
                            )?;
                            match call.data["status"].as_str() {
                                Some("succeeded") => {
                                    failure_source = call.id.clone();
                                    observed_effect = Some(ExecutionFailureEffect::Applied);
                                    let receipt = if call.r#type == "platform_call" {
                                        call.data["receipt"].clone()
                                    } else {
                                        let receipt: ToolReceipt =
                                            serde_json::from_value(call.data["receipt"].clone())
                                                .map_err(|e| {
                                                    err("adapter_contract", e.to_string())
                                                })?;
                                        require(
                                            receipt.invocation_id == call.id
                                                && receipt.success
                                                && call.data["invocation"]["operation_id"]
                                                    == execution.id,
                                            "外部工具实际回执不属于原步骤",
                                        )?;
                                        receipt.structured_content.unwrap_or(json!(receipt.content))
                                    };
                                    let regression_failure =
                                        project_regression_failure(&call, execution, &receipt);
                                    let outputs = crate::configured_runtime::mapped_tool_outputs(
                                        step, &receipt,
                                    )?;
                                    let envelope = json!({"status":"completed","summary":"实际工具执行已完成","outputs":outputs});
                                    let finished = call.data["finished"]
                                        .as_u64()
                                        .or_else(|| call.data["finished_at"].as_u64())
                                        .unwrap_or(call.created_at);
                                    files = self.prepare_native_outputs(
                                        &mut commit,
                                        resources,
                                        &mut next,
                                        &envelope,
                                        &WorkflowOutputProof::Tool {
                                            call: Box::new(call),
                                            receipt,
                                        },
                                        finished,
                                    )?;
                                    if let Some(failure) = regression_failure {
                                        next.status = StepExecutionStatus::Failed;
                                        next.reason = failure.message.clone();
                                        next.failure = Some(failure);
                                    }
                                }
                                Some("needs_reconciliation") => {
                                    next.status = StepExecutionStatus::NeedsReconciliation;
                                    if let Ok(error) =
                                        serde_json::from_value::<Error>(call.data["error"].clone())
                                    {
                                        let mut failure = WorkflowFailure::from_error(
                                            &error,
                                            call.id.clone(),
                                            ExecutionFailureKind::Unknown,
                                        );
                                        failure.effect = ExecutionFailureEffect::Unknown;
                                        next.reason = failure.message.clone();
                                        next.failure = Some(failure);
                                    } else {
                                        next.reason = "工具未返回结果，重试会先读取原回执".into();
                                    }
                                }
                                Some("failed") => {
                                    let error = crate::platform_facts::call_error(&call.data);
                                    self.native_step_failure(
                                        &mut next,
                                        &json!(error),
                                        &call.id,
                                        "实际工具执行失败",
                                        ExecutionFailureKind::Unknown,
                                    );
                                }
                                Some("cancelled") => {
                                    let error = err("tool_interrupted", "工具意外取消");
                                    let error = if call.data["remote_effect"] == "not_applied" {
                                        error.technical_not_applied()
                                    } else {
                                        error.technical_unknown()
                                    };
                                    self.native_step_failure(
                                        &mut next,
                                        &json!(error),
                                        &call.id,
                                        "工具意外取消",
                                        ExecutionFailureKind::Technical,
                                    );
                                }
                                _ => {}
                            }
                        }
                    }
                }
                StepExecutor::Workflow { .. } => {
                    if let Some((outputs, proof, finished)) =
                        self.native_child_outputs(&mut commit, resources, step)?
                    {
                        files=self.prepare_native_outputs(&mut commit,resources,&mut next,&json!({"status":"completed","summary":"本次实际子流程已经完成","outputs":outputs}),&proof,finished)?;
                    } else if child_failure {
                        // This is a projection of the child, not an unknown
                        // operation performed by the parent. Re-read the real
                        // children above before clearing only this projection.
                        next.status = StepExecutionStatus::Running;
                        next.failure = None;
                        next.finished = None;
                        next.reason = "原子流程已恢复，继续等待实际子流程结果".into();
                    }
                }
                StepExecutor::Control => {}
            }
            Ok(())
        })();
        if let Err(mut error) = operation {
            if matches!(
                error.code.as_str(),
                "revision_conflict" | "storage_busy" | "workflow_tool_suspended"
            ) {
                return Err(error);
            }
            commit.clear_changes();
            files.clear();
            next = execution.clone();
            // The turn may have been seen for the first time already finished. Its reply is
            // what a repair starts from, so the failed step keeps naming it.
            if let Some((turn, _)) = &replied {
                next.turn_id = Some(turn.clone());
            }
            if error.execution_failure.is_none() {
                error.execution_failure = Some(ExecutionFailureDisposition {
                    kind: ExecutionFailureKind::Business,
                    effect: observed_effect.unwrap_or(ExecutionFailureEffect::Unknown),
                });
            }
            let repairing = match &replied {
                Some((_, reply)) if error.code == "output_invalid" => {
                    self.request_output_repair(&mut commit, resources, &mut next, &error, reply)?
                }
                _ => false,
            };
            if !repairing {
                self.native_step_failure(
                    &mut next,
                    &json!(error),
                    &failure_source,
                    "实际执行结果未通过原输出合同",
                    ExecutionFailureKind::Business,
                );
            }
        }
        if let Some((turn, diagnostic)) = output_diagnostic {
            commit.record_agent_output_diagnostic(resources, &turn, diagnostic)?;
        }
        if let Some((turn, digest, repairs)) = format_repair {
            commit.record_agent_output_format_repair(resources, &turn, &digest, &repairs)?;
        }
        if next.status == StepExecutionStatus::Running
            && crate::workflow_recovery::step_provider_wait(&next).is_none()
        {
            self.update_native_workflow_budget(&mut commit, root, resources, &mut next)?;
            // An unadmitted turn still witnesses this exact step version.
            // Observe real timeouts, but defer accounting-only changes until
            // the prepared input is admitted or fails.
            if input_admission_pending
                && next.status == StepExecutionStatus::Running
                && !commit.has_changes()
            {
                return Ok(());
            }
        }
        if matches!(
            next.status,
            StepExecutionStatus::Failed | StepExecutionStatus::NeedsReconciliation
        ) && next.failure.is_none()
        {
            next.failure = Some(WorkflowFailure {
                code: if next.status == StepExecutionStatus::NeedsReconciliation {
                    "result_unknown"
                } else {
                    "execution_failed"
                }
                .into(),
                message: next.reason.clone(),
                source_ref: next
                    .tool_call_id
                    .clone()
                    .or_else(|| next.turn_id.clone())
                    .unwrap_or_else(|| next.id.clone()),
                kind: ExecutionFailureKind::Unknown,
                effect: ExecutionFailureEffect::Unknown,
            });
        }
        if json!(next) == json!(execution) && !commit.has_changes() {
            return Ok(());
        }
        self.note_reported_gap(&mut commit, resources, &next)?;
        commit.step(resources, &mut next)?;
        // Target metadata is part of this derived observation's identity. No
        // business command, supplier request or original callback is rebased.
        let fingerprint =
            configuration_hash(&("workflow-step-observe/v1", &command, &commit.reads, &next));
        let prepared = commit.prepare(&fingerprint, json!({"id":next.id}))?;
        if files.is_empty() {
            self.store.commit_changes(&prepared)?;
        } else {
            let borrowed = files
                .iter()
                .map(|(seal, body)| (seal.clone(), body.as_str()))
                .collect::<Vec<_>>();
            self.seal_command_batch_changes(prepared, &borrowed, resources.record.scope.clone())?;
        }
        Ok(())
    }
    fn native_step_failure(
        &self,
        next: &mut StepExecution,
        value: &Value,
        source: &str,
        fallback: &str,
        kind: ExecutionFailureKind,
    ) {
        let error = serde_json::from_value::<Error>(value.clone())
            .unwrap_or_else(|_| err("execution_failed", failure_message(value, fallback)));
        let failure = WorkflowFailure::from_error(&error, source.into(), kind);
        let status = if failure.effect == ExecutionFailureEffect::Unknown {
            StepExecutionStatus::NeedsReconciliation
        } else {
            StepExecutionStatus::Failed
        };
        // Child failures are re-observed so a recovered child can resume its
        // parent. The same retained failure is not a new completion each tick.
        if next.status != status
            || next.failure.as_ref() != Some(&failure)
            || next.finished.is_none()
        {
            next.finished = Some(now());
        }
        next.status = status;
        next.reason = error.message;
        next.failure = Some(failure);
    }
    pub(crate) fn evaluate_native_workflows(&self) -> Result<()> {
        let _span = self.store.observe_query("runtime.evaluate_workflows");
        self.drive_native_workflow_reconciliations()?;
        self.drive_queued_dispatches()?;
        self.drive_workflow_improvements()?;
        self.drive_improvement_observer();
        self.drive_finding_triage();
        let began = std::time::Instant::now();
        observe_pages(
            &self.runtime_callback_cursors,
            || began.elapsed(),
            |status, after| {
                let _page = self.store.observe_query(match status {
                    "queued" => "runtime.observation.page.queued",
                    "running" => "runtime.observation.page.running",
                    "failed" => "runtime.observation.page.failed",
                    _ => "runtime.observation.page.reconciliation",
                });
                Ok(self
                    .store
                    .runtime_record_page_at(
                        "workflow_instance",
                        status,
                        after,
                        &crate::environment::execution_clock(),
                    )?
                    .ids)
            },
            |status, id| {
                let _visit = self.store.observe_query("runtime.observation.visit");
                let _bodies = self.store.observation_bodies();
                let result = (|| -> Result<()> {
                    let root = WorkflowHeaderFacts::read(self, id)?;
                    if json!(root.instance.status) != status {
                        let _filtered = self.store.observe_query("runtime.observation.filtered");
                        return Ok(());
                    }
                    let key = format!("workflow-step-observe:{}", root.record.id);
                    let after = self
                        .runtime_callback_cursors
                        .lock()
                        .get(&key)
                        .cloned()
                        .unwrap_or_default();
                    let mut candidates = root
                        .instance
                        .steps
                        .iter()
                        .filter(|e| {
                            matches!(
                                e.status,
                                StepExecutionStatus::Running
                                    | StepExecutionStatus::NeedsReconciliation
                            ) || awaiting_output_repair_check(&root, e)
                                || awaiting_project_regression_check(&root, e)
                                || e.failure
                                    .as_ref()
                                    .is_some_and(|f| f.code == "child_execution_failed")
                                || (e
                                    .time_budget
                                    .as_ref()
                                    .is_some_and(|b| b.next_deadline_at.is_some())
                                    && !matches!(
                                        e.status,
                                        StepExecutionStatus::Completed
                                            | StepExecutionStatus::Cancelled
                                            | StepExecutionStatus::Skipped
                                            | StepExecutionStatus::Failed
                                            | StepExecutionStatus::NeedsReconciliation
                                    ))
                                || (root.instance.cancel_requested
                                    && !matches!(
                                        e.status,
                                        StepExecutionStatus::Completed
                                            | StepExecutionStatus::Cancelled
                                            | StepExecutionStatus::Skipped
                                    ))
                        })
                        .map(|e| e.id.clone())
                        .collect::<Vec<_>>();
                    candidates.sort();
                    let ordered = candidates
                        .iter()
                        .filter(|id| *id > &after)
                        .chain(candidates.iter().filter(|id| *id <= &after))
                        .cloned()
                        .collect::<Vec<_>>();
                    for (index, id) in ordered.iter().enumerate() {
                        if index > 0 && began.elapsed() >= std::time::Duration::from_millis(25) {
                            break;
                        }
                        self.runtime_callback_cursors
                            .lock()
                            .insert(key.clone(), id.clone());
                        let resources = root.step(self, id)?;
                        self.native_workflow_step_observation(&root, &resources)?;
                        if resources.execution.status == StepExecutionStatus::Running
                            && resources.execution.turn_id.is_none()
                        {
                            self.accept_platform_result(&root.record.id, id);
                        }
                    }
                    // Observations above may have changed these very steps.
                    // Do not feed our own pre-commit view into completion hints.
                    let current = WorkflowHeaderFacts::read(self, &root.record.id)?;
                    self.publish_workflow_rule_hints(&current)?;
                    self.native_workflow_header_observation(&current.record.id)
                })();
                if let Err(error) = result
                    && !matches!(
                        error.code.as_str(),
                        "revision_conflict"
                            | "storage_busy"
                            | "workflow_tool_suspended"
                            | "material_seal_unresolved"
                    )
                {
                    // Purging a work item can remove this root and its steps after
                    // the scheduler selects it. Keep failures for live roots.
                    if one(self.store.as_ref(), "governance", id)?.value.is_none() {
                        return Ok(());
                    }
                    return Err(error);
                }
                Ok(())
            },
        )
    }
}

type ObservationCursors =
    crate::runtime_callbacks::RuntimeCursor<std::collections::BTreeMap<String, Id>>;

/// As many as `runtime_record_page_at` returns at once.
const OBSERVED_PAGE: usize = 16;

fn observe_pages(
    cursors: &ObservationCursors,
    elapsed: impl Fn() -> std::time::Duration,
    mut page: impl FnMut(&str, Option<&str>) -> Result<Vec<Id>>,
    mut observe: impl FnMut(&str, &str) -> Result<()>,
) -> Result<()> {
    const STATUSES: [&str; 4] = ["queued", "running", "failed", "needs_reconciliation"];
    let start = {
        let mut positions = cursors.lock();
        let cursor = positions
            .entry("workflow-observation-status".into())
            .or_default();
        let next = cursor.parse().unwrap_or(0) % STATUSES.len();
        *cursor = ((next + 1) % STATUSES.len()).to_string();
        next
    };
    let mut visited = false;
    let exhausted = || elapsed() >= std::time::Duration::from_millis(25);
    for status in STATUSES
        .into_iter()
        .cycle()
        .skip(start)
        .take(STATUSES.len())
    {
        if visited && exhausted() {
            break;
        }
        let key = format!("workflow-observe:{status}");
        let first = cursors.lock().get(&key).cloned();
        let mut at = first.clone();
        // Once around: the runs behind the cursor, then those before it. A pass that changes
        // nothing is not repeated until the next commit, so time allowing it leaves none out.
        for wrapped in [false, true] {
            let mut after = if wrapped { None } else { first.clone() };
            loop {
                let ids = page(status, after.as_deref())?;
                let more = ids.len() >= OBSERVED_PAGE;
                after = ids.last().cloned();
                for id in ids {
                    if wrapped && first.as_ref().is_some_and(|first| id > *first) {
                        break;
                    }
                    if visited && exhausted() {
                        return Ok(());
                    }
                    visited = true;
                    // A read, even a wrapped or slow one, never advances progress.
                    // Count failed attempts too, so a bad root cannot pin the queue.
                    let result = observe(status, &id);
                    {
                        let mut positions = cursors.lock();
                        if positions.get(&key) != at.as_ref() {
                            return result;
                        }
                        positions.insert(key.clone(), id.clone());
                        at = Some(id);
                    }
                    result?;
                }
                let around = wrapped && after >= first;
                if !more || around || visited && exhausted() {
                    break;
                }
            }
            if first.is_none() || visited && exhausted() {
                break;
            }
        }
    }
    Ok(())
}

// --- Merged from workflow_failure.rs ---
pub(crate) fn failure_message(value: &Value, fallback: &str) -> String {
    value
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| value.as_str())
        .unwrap_or(fallback)
        .to_owned()
}

#[cfg(test)]
mod observation_tests {
    use super::*;
    use std::{cell::Cell, time::Duration};

    #[test]
    fn a_turn_no_worker_took_has_no_effect_to_reconcile() {
        let judged = |never_worked: bool| {
            let turn =
                json!({"status":"cancelled","error":"模型轮次已用尽","never_worked":never_worked});
            WorkflowFailure::from_error(
                &cancelled_turn(&turn),
                "turn".into(),
                ExecutionFailureKind::Technical,
            )
        };
        let withdrawn = judged(true);
        assert_eq!(withdrawn.effect, ExecutionFailureEffect::NotApplied);
        assert_eq!(withdrawn.message, "Agent 轮次没有开始：模型轮次已用尽");
        assert_eq!(judged(false).effect, ExecutionFailureEffect::Unknown);
    }

    #[test]
    fn a_slow_read_does_not_consume_the_next_entry() {
        let cursors = ObservationCursors::default();
        let ms = Cell::new(0);
        observe_pages(
            &cursors,
            || Duration::from_millis(ms.get()),
            |status, _| {
                if status == "running" {
                    ms.set(25);
                }
                Ok(vec![status.to_owned()])
            },
            |status, _| {
                assert_eq!(status, "queued");
                Ok(())
            },
        )
        .unwrap();
        assert!(!cursors.lock().contains_key("workflow-observe:running"));
        let result = observe_pages(
            &cursors,
            Duration::default,
            |_, _| Ok(vec!["bad".into()]),
            |_, _| Err(err("storage", "failure")),
        );
        assert!(result.is_err());
        assert_eq!(cursors.lock()["workflow-observe:running"], "bad");
    }

    /// A pass that stopped at the last run would call the stage idle with the first ones unseen.
    #[test]
    fn a_pass_with_time_left_looks_at_every_run_once_from_any_offset() {
        for size in [1, 2, 4, 16, 17, 32, 40] {
            for offset in 0..size {
                let cursors = ObservationCursors::default();
                cursors
                    .lock()
                    .insert("workflow-observe:running".into(), format!("{offset:02}"));
                let mut seen = vec![0; size];
                observe_pages(
                    &cursors,
                    Duration::default,
                    |status, after| {
                        Ok((0..if status == "running" { size } else { 0 })
                            .map(|i| format!("{i:02}"))
                            .filter(|i| i.as_str() > after.unwrap_or(""))
                            .take(OBSERVED_PAGE)
                            .collect())
                    },
                    |_, id| {
                        seen[id.parse::<usize>().unwrap()] += 1;
                        Ok(())
                    },
                )
                .unwrap();
                assert!(seen.iter().all(|n| *n == 1), "{size} {offset}: {seen:?}");
            }
        }
    }

    #[test]
    fn slow_pages_cannot_starve_workflows_at_any_start_offset() {
        for size in [1, 8, 16, 17, 18] {
            for offset in 0..size {
                for start in 0..4 {
                    for cost in [24, 25, 26] {
                        let cursors = ObservationCursors::default();
                        cursors
                            .lock()
                            .insert("workflow-observation-status".into(), start.to_string());
                        cursors
                            .lock()
                            .insert("workflow-observe:running".into(), format!("{offset:02}"));
                        let mut counts = vec![0; size];
                        let mut other = 0;
                        for tick in 1..=64.max(4 * size) {
                            let ms = Cell::new(0);
                            observe_pages(
                                &cursors,
                                || Duration::from_millis(ms.get()),
                                |status, after| {
                                    let n = match status {
                                        "running" => size,
                                        "needs_reconciliation" => 1,
                                        _ => 0,
                                    };
                                    Ok((0..n)
                                        .map(|i| format!("{i:02}"))
                                        .filter(|i| i.as_str() > after.unwrap_or(""))
                                        .take(16)
                                        .collect())
                                },
                                |status, id| {
                                    if status == "running" {
                                        counts[id.parse::<usize>().unwrap()] += 1;
                                    } else {
                                        other += 1;
                                    }
                                    ms.set(ms.get() + cost);
                                    Ok(())
                                },
                            )
                            .unwrap();
                            if tick == 4 * size {
                                assert!(
                                    other > 0 && counts.iter().all(|n| *n > 0),
                                    "{size} {offset} {start} {cost}: {counts:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
