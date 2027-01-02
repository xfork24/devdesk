use super::*;

// A cancelled, proven non-dispatch closes only the call and step. A saved
// configuration can advance the project revision while the old job is frozen.
// Keep the original project_live and all workspace, writer and business guards.
fn unapplied_basis(
    plan: &PlatformPlan,
    call: &ResourceKey,
    cancelled: bool,
    project_id: &str,
    current: impl FnOnce() -> Result<ResourceVersion>,
) -> Result<ReadSet> {
    let basis = crate::platform_reconciliation::reconciliation_business_basis(plan, call)?;
    let project = ResourceKey::new("project", project_id);
    let live = ResourceKey::new("project_live", project_id);
    if !cancelled
        || !plan.changes.is_empty()
        || plan.head.is_some()
        || plan.fence.is_some()
        || plan.permit.is_some()
        || !plan.domain_checks.is_empty()
        || !basis
            .versions()
            .iter()
            .any(|v| v.resource == live && v.revision > 0)
    {
        return Ok(basis);
    }
    let mut versions = basis.versions().to_vec();
    if let Some(old) = versions
        .iter_mut()
        .find(|v| v.resource == project && v.revision > 0)
    {
        let new = current()?;
        require(
            new.resource == project && new.revision >= old.revision,
            "原项目已不可用",
        )?;
        *old = new;
    }
    ReadSet::new(versions)
}

impl Engine {
    pub(super) fn admit_workflow_reconciliation(
        &self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        (request_snapshot, request): (&ResourceSnapshot, &ConfigurationRecord),
        (attempt, observed): (&ConfigurationRecord, &ResourceVersion),
        basis: ReadSet,
        fact: ReconciliationFact,
    ) -> Result<()> {
        if let ReconciliationFact::WorkspaceContinuation {
            failed_turn_id,
            previous_turn_id,
        } = fact
        {
            let command = Command {
                command_id: format!("workspace-reconciliation-admit:{}", attempt.id),
                target: Some(root.record.id.clone()),
                expected_revision: Some(root.record.revision),
                payload: json!({"execution_id":resources.execution.id,"expected_step_revision":resources.step.revision,"plan_revision_id":root.instance.active_plan_revision_id,"control_version":root.instance.control_version,"failed_turn_id":failed_turn_id,"previous_turn_id":previous_turn_id,"reason":"按已授权的执行核对，验证原检查点、未发送证明和原始拒绝时间，恢复同一执行"}),
            };
            let context = InvocationContext::workflow(
                WorkflowActor::Coordinator {
                    source_id: request.id.clone(),
                },
                Some(root.instance.project_id.clone()),
            );
            let auth = crate::WorkspaceRecoveryAuthority {
                request_snapshot,
                request,
                attempt,
                observation: observed,
                basis: &basis,
            };
            let fingerprint =
                configuration_hash(&("workspace-reconciliation-admit/v1", &attempt.id, observed));
            for ext in crate::registered_engine_extensions() {
                if ext
                    .recover_workspace_continuation(
                        self,
                        &command,
                        &fingerprint,
                        &context,
                        Some(&auth),
                    )?
                    .is_some()
                {
                    return Ok(());
                }
            }
            return Err(err("extension_unavailable", "缺少工作区续接恢复扩展"));
        }
        let command = Command {
            command_id: format!("workflow-reconciliation-admit:{}", attempt.id),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({"attempt_id":attempt.id,"observation_id":observed.resource.id}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: request.id.clone(),
            },
            Some(root.instance.project_id.clone()),
        );
        let mut commit =
            WorkflowCommit::new(self, "runtime.workflow.reconciliation", &command, &context)?;
        commit.coordinator_origin = Some(
            json!({"kind":"runtime_coordinator","authorization_id":request.id,"observation_id":observed.resource.id}),
        );
        commit.witness(basis.versions().iter().cloned())?;
        commit.witness([
            version(request_snapshot),
            ResourceVersion {
                resource: ResourceKey::new("governance", &attempt.id),
                revision: attempt.revision,
            },
            observed.clone(),
        ])?;
        let stop = one(
            self.store.as_ref(),
            "workflow_stop_source",
            &resources.execution.id,
        )?;
        commit.witness([version(&stop)])?;
        let cancelled = self.native_workflow_cancelled(&mut commit, root, resources)?;
        let stopped = cancelled || stop.value.is_some();
        // The time limit only gives up waiting. A result that was finished anyway belongs
        // to this step, and so does one a person asks for by retrying a stopped step.
        let timed_out = !cancelled
            && resources
                .execution
                .failure
                .as_ref()
                .is_some_and(|failure| failure.code == "execution_timeout")
            && stop.value.as_ref().is_some_and(|row| {
                row["data"]["actor"].is_null()
                    && row["data"]["origin"]["kind"] == "runtime_coordinator"
            });
        let keeps_result = !stopped || timed_out || (!cancelled && manual_inspection(request));
        // A cancelled step is one that somebody stopped, and nothing starts it again by itself. The
        // time limit is a technical failure: the driver retries the step or the flow ends with it.
        let halted = stopped && !timed_out;
        let mut next = resources.execution.clone();
        let recheck_output = next.status == StepExecutionStatus::Failed;
        let mut files = vec![];
        let mut kept = false;
        match fact {
            ReconciliationFact::PlatformNotApplied { source, error } => {
                let selected = one(
                    self.store.as_ref(),
                    "governance",
                    attempt.data["call_id"].as_str().unwrap_or(""),
                )?;
                let call = restored(self, &selected)?;
                let original = one(self.store.as_ref(), "governance", &source)?;
                let effect = restored(self, &original)?;
                let plan: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
                    .map_err(|e| err("storage", e.to_string()))?;
                require(
                    effect.r#type == "platform_effect_intent"
                        && effect.immutable
                        && effect.definition_id == call.id
                        && call.r#type == "platform_call"
                        && call.data["request"]["instance_id"] == resources.record.id
                        && call.data["request"]["execution_id"] == resources.execution.id,
                    "未应用观察不属于原平台请求",
                )?;
                if let PlatformAction::ProjectService { request: frozen } = &plan.action {
                    require(
                        call.data["request"] == json!(frozen),
                        "项目服务请求与原调用不同",
                    )?;
                    let Some((
                        ReconciliationFact::PlatformNotApplied {
                            source: id,
                            error: original_error,
                        },
                        reads,
                    )) = self.project_service_outcome(&effect, &plan.action)?
                    else {
                        return Err(err("revision_conflict", "项目服务原回执已变化"));
                    };
                    require(
                        id == source && json!(original_error) == json!(error),
                        "项目服务核对依据已变化",
                    )?;
                    commit.witness(reads)?;
                } else {
                    require(
                        proved_unapplied_platform_action(&plan.action, &error),
                        "未应用观察不属于原平台操作",
                    )?;
                }
                let mut verified_extension = false;
                if let PlatformAction::EngineExtension {
                    extension_id,
                    handler,
                    plan: action_plan,
                    ..
                } = &plan.action
                    && let Some(ext) = crate::engine_extension_by_id(extension_id)
                {
                    let proof = ext.verify_unapplied_platform_action(
                        self,
                        &effect,
                        handler,
                        action_plan,
                        &error,
                    )?;
                    commit.witness(proof.versions().iter().cloned())?;
                    verified_extension = ext.non_dispatch_independent_of_configuration(&error);
                }
                commit.witness([version(&original)])?;
                commit.witness(
                    unapplied_basis(
                        &plan,
                        &selected.resource,
                        cancelled && verified_extension && root.instance.cancel_requested,
                        &root.instance.project_id,
                        || {
                            Ok(version(&one(
                                self.store.as_ref(),
                                "project",
                                &root.instance.project_id,
                            )?))
                        },
                    )?
                    .versions()
                    .iter()
                    .cloned(),
                )?;
                if let Some(fence) = &plan.fence {
                    let mut closed = fence.clone();
                    let mut data = closed.data.clone();
                    data["status"] = json!("closed");
                    data["reconciliation_id"] = json!(request.id);
                    data["observation_id"] = json!(observed.resource.id);
                    update_record(&mut closed, data);
                    commit.change(ResourceChange {
                        resource: ResourceKey::new("governance", &closed.id),
                        value: closed.to_storage(),
                    })?;
                }
                let mut data = call.data.clone();
                data["status"] = json!("failed");
                data["remote_effect"] = json!("not_applied");
                data["error"] = json!(error);
                data["reconciliation_id"] = json!(request.id);
                data["reconciliation_observation_id"] = json!(observed.resource.id);
                commit.replace_record(&selected, call, data)?;
                next.status = if halted {
                    StepExecutionStatus::Cancelled
                } else {
                    StepExecutionStatus::Failed
                };
                next.failure = Some(WorkflowFailure {
                    code: error.code,
                    message: error.message,
                    source_ref: observed.resource.id.clone(),
                    kind: ExecutionFailureKind::Technical,
                    effect: ExecutionFailureEffect::NotApplied,
                });
            }
            ReconciliationFact::Platform { receipt } => {
                let selected = one(
                    self.store.as_ref(),
                    "governance",
                    attempt.data["call_id"].as_str().unwrap_or(""),
                )?;
                let call = restored(self, &selected)?;
                self.prepare_platform_reconciliation_admission(
                    &mut commit,
                    &selected,
                    &call,
                    request,
                    observed,
                    &receipt,
                )?;
                if !keeps_result {
                    next.status = StepExecutionStatus::Cancelled;
                    next.failure = Some(WorkflowFailure {
                        code: OBSERVED_AFTER_STOP.into(),
                        message: "停止前发起的外部操作已确认完成；保持当前停止状态，不会重复执行"
                            .into(),
                        source_ref: observed.resource.id.clone(),
                        kind: ExecutionFailureKind::Technical,
                        effect: ExecutionFailureEffect::Applied,
                    });
                } else {
                    let step = resources
                        .instance
                        .plan
                        .document
                        .steps
                        .iter()
                        .find(|s| s.key == next.step)
                        .ok_or_else(|| err("storage", "原步骤定义缺失"))?;
                    let outputs = crate::configured_runtime::mapped_tool_outputs(step, &receipt)?;
                    files=self.prepare_native_outputs(&mut commit,resources,&mut next,&json!({"status":"completed","summary":"已恢复原平台执行结果","outputs":outputs}),&WorkflowOutputProof::Tool{call:Box::new(self.reconciled_platform_record(&call,request,observed,&receipt)),receipt},now())?;
                    kept = true;
                }
            }
            ReconciliationFact::InterruptedTool { receipt } => {
                let id = text(&attempt.data, "call_id")?;
                let selected = one(self.store.as_ref(), "governance", &id)?;
                let call = restored(self, &selected)?;
                commit.witness([version(&selected)])?;
                require(
                    !cancelled
                        && manual_inspection(attempt)
                        && manual_inspection(request)
                        && next.tool_call_id.as_deref() == Some(&id)
                        && call.r#type == "tool_call"
                        && call.scope == resources.record.scope
                        && call.data["invocation"]["operation_id"] == next.id
                        && call.data["status"] == "needs_reconciliation"
                        && call.data["remote_effect"] != "applied"
                        && receipt.as_ref().is_none_or(|r| {
                            !r.success
                                && r.invocation_id == id
                                && r.origin == Origin::External
                                && r.remote_effect == "unknown"
                        }),
                    "工具调用已变化，不能撤销原执行",
                )?;
                let mut data = call.data.clone();
                if let Some(receipt) = receipt {
                    data["receipt"] = json!(receipt);
                }
                data["status"] = json!("cancelled");
                data["finished_at"] = json!(now());
                data["retry_abandoned_by"] = json!(request.id);
                commit.replace_record(&selected, call, data)?;
                next.status = StepExecutionStatus::Failed;
                next.finished = Some(now());
                next.failure = Some(WorkflowFailure {
                    code: "tool_interrupted_retryable".into(),
                    message: "原工具已停止，按用户请求重试".into(),
                    source_ref: observed.resource.id.clone(),
                    kind: ExecutionFailureKind::Technical,
                    effect: ExecutionFailureEffect::Unknown,
                });
            }
            ReconciliationFact::External { receipt } => {
                let selected = one(
                    self.store.as_ref(),
                    "governance",
                    attempt.data["call_id"].as_str().unwrap_or(""),
                )?;
                let mut call = restored(self, &selected)?;
                require(
                    receipt.invocation_id == call.id && receipt.origin == Origin::External,
                    "原执行器回执身份不符",
                )?;
                if call.data["receipt"] != json!(receipt) {
                    let mut data = call.data.clone();
                    data["receipt"] = json!(receipt);
                    data["status"] = json!(if receipt.success {
                        "succeeded"
                    } else if receipt.remote_effect == "unknown" {
                        "needs_reconciliation"
                    } else {
                        "failed"
                    });
                    data["reconciliation_id"] = json!(request.id);
                    commit.replace_record(&selected, call.clone(), data.clone())?;
                    update_record(&mut call, data);
                }
                if receipt.remote_effect == "unknown" {
                    return Err(err("needs_reconciliation", "执行器回执仍声明未知副作用"));
                }
                if stopped && !(keeps_result && receipt.success) {
                    next.status = StepExecutionStatus::Cancelled;
                } else if receipt.success {
                    let step = resources
                        .instance
                        .plan
                        .document
                        .steps
                        .iter()
                        .find(|s| s.key == next.step)
                        .ok_or_else(|| err("storage", "原工具步骤缺失"))?;
                    let value = receipt
                        .structured_content
                        .clone()
                        .unwrap_or(json!(receipt.content));
                    let outputs = crate::configured_runtime::mapped_tool_outputs(step, &value)?;
                    files=self.prepare_native_outputs(&mut commit,resources,&mut next,&json!({"status":"completed","summary":"已恢复原工具回执","outputs":outputs}),&WorkflowOutputProof::Tool{call:Box::new(call),receipt:value},now())?;
                    kept = true;
                } else {
                    next.status = StepExecutionStatus::Failed;
                    let tool_detail = receipt
                        .content
                        .iter()
                        .filter_map(|item| {
                            item.get("text")
                                .and_then(Value::as_str)
                                .or_else(|| item.as_str())
                        })
                        .flat_map(str::lines)
                        .map(str::trim)
                        .find(|line| !line.is_empty())
                        .map(|line| line.chars().take(240).collect::<String>());
                    next.failure = Some(WorkflowFailure {
                        code: "tool_failed".into(),
                        message: match tool_detail {
                            Some(detail) => format!("外部工具执行失败：{detail}"),
                            None => "外部工具执行失败，请查看执行记录中的工具输出".into(),
                        },
                        source_ref: observed.resource.id.clone(),
                        kind: ExecutionFailureKind::Technical,
                        effect: if receipt.remote_effect == "not_applied" {
                            ExecutionFailureEffect::NotApplied
                        } else {
                            ExecutionFailureEffect::Applied
                        },
                    });
                }
            }
            ReconciliationFact::Agent { observation } => {
                require(
                    observation["turn"]["id"] == attempt.data["turn_id"]
                        && observation["turn"]["status"] == "completed",
                    "实际原生终态不属于原核对",
                )?;
                let timed_out_with_result =
                    timed_out && is_original_agent_turn(resources, &observation);
                if stopped && !timed_out_with_result {
                    if !cancelled && manual_inspection(attempt) {
                        return Err(err("execution_interrupted", "原轮次已停止，重新执行"));
                    }
                    next.status = StepExecutionStatus::Cancelled;
                } else {
                    let assistant = observation["assistant"].as_str().unwrap_or("");
                    let mut output = crate::agent_output::agent_output_envelope(assistant)?;
                    // The reply may name a value this step checked instead of repeating
                    // it, exactly as at an undisturbed end of the turn.
                    crate::agent_output::resolve_step_outputs(
                        self,
                        &next,
                        &resources.instance,
                        &mut output.value,
                    )?;
                    crate::step_sessions::check_round_output(
                        &resources.instance,
                        &next,
                        assistant,
                        &mut output,
                    )?;
                    if recheck_output {
                        require(
                            observation["turn"]["session_id"] == attempt.data["session_id"]
                                && observation["turn"]["project_id"] == root.instance.project_id
                                && observation["task_source"]["data"]["source"]["execution_id"]
                                    == next.id
                                && observation["task_source"]["data"]["source"]["instance_id"]
                                    == root.record.id
                                && output.value["status"] == "completed",
                            "重新核对需保留原会话、步骤与实际完成结论",
                        )?;
                    }
                    let runtime = serde_json::from_value(observation["runtime"].clone())
                        .map_err(|e| err("storage", e.to_string()))?;
                    files = self.prepare_native_outputs(
                        &mut commit,
                        resources,
                        &mut next,
                        &output.value,
                        &WorkflowOutputProof::Agent { runtime },
                        observation["turn"]["finished"]
                            .as_u64()
                            .ok_or_else(|| err("storage", "原实际终态缺少时间"))?,
                    )?;
                    kept = true;
                    if !output.repairs.is_empty() {
                        commit.record_agent_output_format_repair(
                            resources,
                            &text(&observation["turn"], "id")?,
                            &configuration_hash(&assistant),
                            &output.repairs,
                        )?;
                    }
                }
            }
            ReconciliationFact::ReadOnlyAgentFailed { observation } => {
                let turn = &observation["turn"];
                require(
                    is_original_agent_turn(resources, &observation)
                        && turn["id"] == attempt.data["turn_id"]
                        && turn["session_id"] == attempt.data["session_id"]
                        && !commit.execution_active(resources)?,
                    "原轮次、终态或活动执行已变化，不能核对失败",
                )?;
                record_stopped_agent_failure(&mut next, turn, halted)?;
            }
            ReconciliationFact::InterruptedAgent { observation } => {
                let sid = text(&observation["turn"], "session_id")?;
                let tid = text(&observation["turn"], "id")?;
                let selected = one(self.store.as_ref(), "session", &sid)?;
                let session: Session = serde_json::from_value(
                    self.store.restore_runtime_value(
                        selected
                            .value
                            .as_ref()
                            .ok_or_else(|| err("not_found", "原会话缺失"))?,
                    )?,
                )
                .map_err(|error| err("storage", error.to_string()))?;
                let current = one(self.store.as_ref(), "workflow_turn_observation", &tid)?;
                let calls = one(self.store.as_ref(), "step_platform_calls", &next.id)?;
                let made = one(self.store.as_ref(), "step_platform_effects", &next.id)?;
                let end = end_of_turn(
                    one(self.store.as_ref(), "turn_status_reason", &tid)?
                        .value
                        .as_ref(),
                );
                commit.witness([
                    version(&selected),
                    version(&current),
                    version(&calls),
                    version(&made),
                ])?;
                require(
                    !cancelled
                        && current.value.as_ref() == Some(&observation)
                        && is_original_agent_turn(resources, &observation)
                        && can_restart_interrupted_agent(
                            &session,
                            &observation,
                            &calls,
                            &made,
                            attempt,
                        )
                        && (attempt.data["retry_requested"] != true
                            || (request.data["retry_requested"] == true
                                && request.data["actor"]["kind"] == "human")),
                    "原执行、停止凭证或者内部调用状态已变化，暂不能重试",
                )?;
                if manual_inspection(attempt) {
                    commit.retire_interrupted_calls(resources, &calls, &sid, &tid, &request.id)?;
                }
                let definition = resources
                    .instance
                    .plan
                    .document
                    .steps
                    .iter()
                    .find(|step| step.node_id == next.node_id)
                    .ok_or_else(|| err("storage", "原步骤定义缺失"))?;
                let checkpoint = if definition.access.writable_paths.is_empty() {
                    None
                } else {
                    let mut saved = None;
                    for ext in crate::registered_engine_extensions() {
                        match ext.preserve_interrupted_workspace(
                            &mut commit,
                            resources,
                            &session,
                            &tid,
                        ) {
                            Ok(Some(cp)) => {
                                saved = Some(cp);
                                break;
                            }
                            Ok(None) => (),
                            Err(error)
                                if manual_inspection(attempt)
                                    && matches!(
                                        error.code.as_str(),
                                        "workspace_recovery_required"
                                            | "blocked"
                                            | "not_found"
                                            | "git"
                                    ) =>
                            {
                                break;
                            }
                            Err(error) => return Err(error),
                        }
                    }
                    saved
                };
                commit.settle_stopped_turn(&tid)?;
                next.status = StepExecutionStatus::Failed;
                next.finished = Some(observation["turn"]["finished"].as_u64().unwrap_or_else(now));
                next.failure = Some(WorkflowFailure {
                    code: if checkpoint.is_none() && !definition.access.writable_paths.is_empty() {
                        RESTART_IN_WORKSPACE
                    } else {
                        INTERRUPTED_AGENT
                    }
                    .into(),
                    message: format!(
                        "{}{}",
                        if checkpoint.is_some() {
                            "原执行已停止，工作区改动已保留，可以重试此步骤"
                        } else {
                            "原执行已停止，可以重试此步骤"
                        },
                        end.map(|end| format!("。{end}")).unwrap_or_default()
                    ),
                    source_ref: checkpoint.unwrap_or(tid),
                    kind: ExecutionFailureKind::Technical,
                    effect: ExecutionFailureEffect::Applied,
                });
                if let Some(original_stop) = &stop.value {
                    commit.new_record(
                        record(
                            "workflow_stop_reconciliation",
                            text(original_stop, "id")?,
                            resources.record.scope.clone(),
                            "结算已停止的原执行".into(),
                            1,
                            None,
                            json!({"issuer":"kernel_workspace_reconciliation",
                                "execution_id":next.id,"turn_id":next.turn_id,
                                "observation_id":observed.resource.id}),
                            true,
                        ),
                        "workflow-interrupted-stop",
                    )?;
                }
            }
            ReconciliationFact::AgentStartNotApplied { source, error } => {
                let tid = text(&attempt.data, "turn_id")?;
                let (actual, proof, reads) = self
                    .unapplied_workflow_agent_start(resources)?
                    .ok_or_else(|| err("revision_conflict", "原启动未执行证明已变化"))?;
                require(
                    proof == source && json!(actual) == json!(error),
                    "原启动观察不匹配",
                )?;
                commit.witness(reads.versions().iter().cloned())?;
                let turn = one(self.store.as_ref(), "turn", &tid)?;
                let mut raw = turn
                    .value
                    .clone()
                    .ok_or_else(|| err("not_found", "原轮次缺失"))?;
                raw["status"] = json!(if stopped { "cancelled" } else { "failed" });
                raw["finished"] = json!(now());
                raw["revision"] = json!(turn.revision + 1);
                commit.change(ResourceChange {
                    resource: turn.resource,
                    value: raw,
                })?;
                next.status = if halted {
                    StepExecutionStatus::Cancelled
                } else {
                    StepExecutionStatus::Failed
                };
                let failure = error.execution_failure.as_ref().unwrap();
                next.failure = Some(WorkflowFailure {
                    code: error.code,
                    message: error.message,
                    source_ref: source,
                    kind: failure.kind,
                    effect: failure.effect,
                });
            }
            ReconciliationFact::AgentInputNotStarted { source } => {
                let (actual, reads) = self
                    .unstarted_workflow_input(resources)?
                    .ok_or_else(|| err("revision_conflict", "原输入未启动的确切证明已变化"))?;
                require(
                    actual == source && !commit.execution_active(resources)?,
                    "原输入意图、写者或副作用已变化",
                )?;
                commit.witness(reads.versions().iter().cloned())?;
                next.status = if halted {
                    StepExecutionStatus::Cancelled
                } else {
                    StepExecutionStatus::Failed
                };
                next.failure = Some(WorkflowFailure {
                    code: "input_not_started".into(),
                    message: "原输入在封存和轮次接纳前已超时停止；未发送该次输入，保留此前执行历史及原预算，按正常政策重试".into(),
                    source_ref: source.resource.id,
                    kind: ExecutionFailureKind::Technical,
                    effect: ExecutionFailureEffect::NotApplied,
                });
            }
            ReconciliationFact::AgentInputNotAdmitted { source, error } => {
                let (actual, proof, reads) = self
                    .unadmitted_workflow_input(resources)?
                    .ok_or_else(|| err("revision_conflict", "原补充输入未接纳证明已变化"))?;
                require(
                    proof.resource.id == source && json!(actual) == json!(error),
                    "原补充输入的封存冲突回执已变化",
                )?;
                commit.witness(reads.versions().iter().cloned())?;
                next.status = if halted {
                    StepExecutionStatus::Cancelled
                } else {
                    StepExecutionStatus::Failed
                };
                next.failure = Some(WorkflowFailure::from_error(
                    &error,
                    source,
                    ExecutionFailureKind::Technical,
                ));
            }
            ReconciliationFact::NotApplied { source } => {
                if attempt.data["call_id"] == source {
                    let selected = one(self.store.as_ref(), "governance", &source)?;
                    let call = restored(self, &selected)?;
                    if call.r#type == "platform_call"
                        && call.data["status"] == "needs_reconciliation"
                    {
                        // The attempt pins this call revision and the kernel
                        // verified the original, immutable rejection. Settle
                        // both records together so retry still checks activity.
                        let error: Error = serde_json::from_value(call.data["error"].clone())
                            .map_err(|e| err("storage", e.to_string()))?;
                        require(
                            kernel_observed_not_applied(
                                &call.data,
                                &text(&call.data, "observation_id")?,
                                &error,
                            ) && call.data["request"]["instance_id"] == root.record.id
                                && call.data["request"]["execution_id"] == resources.execution.id,
                            "未应用核对不属于原平台调用",
                        )?;
                        let mut data = call.data.clone();
                        data["status"] = json!("failed");
                        data["reconciliation_id"] = json!(request.id);
                        data["reconciliation_observation_id"] = json!(observed.resource.id);
                        commit.replace_record(&selected, call, data)?;
                    }
                }
                next.status = if halted {
                    StepExecutionStatus::Cancelled
                } else {
                    StepExecutionStatus::Failed
                };
                if let Some(failure) = next.failure.as_mut()
                    && failure.code == "authentication_required"
                    && failure.source_ref == source
                {
                    failure.effect = ExecutionFailureEffect::NotApplied;
                } else {
                    let prior_message = next
                        .failure
                        .as_ref()
                        .map(|f| f.message.trim())
                        .filter(|m| !m.is_empty())
                        .or_else(|| {
                            let r = next.reason.trim();
                            (!r.is_empty()).then_some(r)
                        })
                        .map(str::to_owned);
                    let prior_code = next
                        .failure
                        .as_ref()
                        .map(|f| f.code.as_str())
                        .filter(|c| {
                            !c.is_empty()
                                && !matches!(*c, "result_unknown" | "observed_not_applied")
                        })
                        .map(str::to_owned);
                    let message = match prior_message {
                        Some(msg) if msg.contains("未产生副作用") => msg,
                        Some(msg) => {
                            format!("{msg}（已核实本次执行未生效、未产生副作用，可直接重试）")
                        }
                        None => {
                            "本次执行在生效前已中断，已核实未产生副作用，不会自动重复派发，可直接重试"
                                .into()
                        }
                    };
                    next.failure = Some(WorkflowFailure {
                        code: prior_code.unwrap_or_else(|| "observed_not_applied".into()),
                        message,
                        source_ref: source,
                        kind: ExecutionFailureKind::Technical,
                        effect: ExecutionFailureEffect::NotApplied,
                    });
                }
            }
            ReconciliationFact::HumanEffect {
                resolution,
                evidence,
            } => {
                require(
                    request.data["actor"]["kind"] == "human",
                    "副作用裁定不是实际人类签署",
                )?;
                if resolution == "not_applied" {
                    let definition = resources
                        .instance
                        .plan
                        .document
                        .steps
                        .iter()
                        .find(|step| step.node_id == resources.execution.node_id)
                        .ok_or_else(|| err("storage", "原步骤定义缺失"))?;
                    commit.require_writer_workspace(resources, definition, &next)?;
                }
                let decision=commit.new_record(record("workflow_manual_effect_decision",request.id.clone(),request.scope.clone(),"人类核对原副作用".into(),1,None,json!({"actor":request.data["actor"],"execution_id":next.id,"classification":resolution,"evidence":evidence,"observation_id":observed.resource.id,"issuer":"human_decision"}),true),"human-effect-decision")?;
                if let Some(id) = attempt.data["call_id"].as_str() {
                    self.settle_ruled_platform_call(
                        &mut commit,
                        id,
                        &resolution,
                        &request.id,
                        &observed.resource.id,
                    )?;
                }
                if let Some(tid) = &next.turn_id {
                    let turn = one(self.store.as_ref(), "turn", tid)?;
                    let mut raw = turn
                        .value
                        .clone()
                        .ok_or_else(|| err("not_found", "原轮次缺失"))?;
                    require(
                        raw["session_id"] == next.session_id.as_deref().unwrap_or(""),
                        "原裁定轮次不属于执行",
                    )?;
                    raw["status"] = json!("cancelled");
                    raw["cancel_requested"] = json!(true);
                    raw["finished"] = json!(now());
                    raw["revision"] = json!(turn.revision + 1);
                    commit.witness([version(&turn)])?;
                    commit.change(ResourceChange {
                        resource: turn.resource,
                        value: raw,
                    })?;
                }
                next.status = if halted {
                    StepExecutionStatus::Cancelled
                } else {
                    StepExecutionStatus::Failed
                };
                next.failure = Some(WorkflowFailure {
                    code: "human_effect_decision".into(),
                    message: if resolution == "not_applied" {
                        "已按人工核对结果确认为「未产生副作用」，可直接重试".into()
                    } else {
                        "已按人工核对结果确认为「已产生实际变更」，请按返工处理".into()
                    },
                    source_ref: decision,
                    kind: if resolution == "not_applied" {
                        ExecutionFailureKind::Technical
                    } else {
                        ExecutionFailureKind::Business
                    },
                    effect: if resolution == "not_applied" {
                        ExecutionFailureEffect::NotApplied
                    } else {
                        ExecutionFailureEffect::Applied
                    },
                });
            }
            ReconciliationFact::Pending => return Ok(()),
            ReconciliationFact::WorkspaceContinuation { .. } => unreachable!(),
        }
        if next.status != StepExecutionStatus::NeedsReconciliation {
            if !matches!(
                next.status,
                StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
            ) {
                // Positive, provenance-checked results resolve the old unknown
                // effect. Retaining it would block rework after recovery.
                next.failure = None;
            }
            next.runtime_context
                .as_object_mut()
                .map(|o| o.remove("reconciliation_request_id"));
            next.reason = next
                .failure
                .as_ref()
                .map(|f| f.message.clone())
                .unwrap_or_else(|| "已恢复原执行结果".into());
        }
        if kept && let Some(original_stop) = &stop.value {
            commit.new_record(
                record(
                    "workflow_stop_reconciliation",
                    text(original_stop, "id")?,
                    resources.record.scope.clone(),
                    "保留停止前已完成的原交付".into(),
                    1,
                    None,
                    json!({"issuer":"kernel_workspace_reconciliation",
                        "execution_id":next.id,"turn_id":next.turn_id,
                        "observation_id":observed.resource.id}),
                    true,
                ),
                "workflow-stopped-result",
            )?;
        }
        commit.step(resources, &mut next)?;
        if (recheck_output || stopped && !cancelled)
            && matches!(
                next.status,
                StepExecutionStatus::AwaitingAcceptance | StepExecutionStatus::WaitingConfirmation
            )
        {
            if root.instance.status != StepExecutionStatus::Running {
                let mut header = root.instance.as_ref().clone();
                header.status = StepExecutionStatus::Running;
                commit.header(root, &header)?;
            }
            self.reopen_native_ancestors(&mut commit, root)?;
        }
        let mut data = request.data.clone();
        if !cancelled
            && request.data["retry_requested"] == true
            && request.data["actor"]["kind"] == "human"
            && can_retry_after_reconciliation(&next)
        {
            data["status"] = json!("retry_ready");
            data["retry_step_revision"] = json!(resources.step.revision + 1);
        } else {
            data["status"] = json!("completed");
        }
        data["observation_id"] = json!(observed.resource.id);
        commit.replace_record(request_snapshot, request.clone(), data)?;
        let fingerprint =
            configuration_hash(&("workflow-reconciliation-admit/v1", &attempt.id, observed));
        let prepared = commit.prepare(&fingerprint, json!({"id":request.id}))?;
        if files.is_empty() {
            self.store.commit_changes(&prepared)?;
        } else {
            let borrowed = files
                .iter()
                .map(|(seal, body)| (seal.clone(), body.as_str()))
                .collect::<Vec<_>>();
            self.seal_command_batch_changes(prepared, &borrowed, request.scope.clone())?;
        }
        Ok(())
    }
    /// Closes the platform call a person ruled on, with the write it still held, so that the
    /// next attempt is not held back by an unknown effect.
    fn settle_ruled_platform_call(
        &self,
        commit: &mut WorkflowCommit<'_>,
        id: &str,
        resolution: &str,
        request_id: &str,
        observation_id: &str,
    ) -> Result<()> {
        let selected = one(self.store.as_ref(), "governance", id)?;
        let call = restored(self, &selected)?;
        if call.r#type != "platform_call" {
            return Ok(());
        }
        require(
            call.data["status"] == "needs_reconciliation",
            "原平台操作已有结果，请刷新后查看",
        )?;
        let effect = one(
            self.store.as_ref(),
            "governance",
            &text(&call.data, "effect_id")?,
        )?;
        let plan: PlatformPlan =
            serde_json::from_value(restored(self, &effect)?.data["plan"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        commit.witness([version(&effect)])?;
        if let Some(fence) = &plan.fence {
            let held = one(self.store.as_ref(), "governance", &fence.id)?;
            let fence = restored(self, &held)?;
            if fence.data["status"] != "closed" {
                let mut data = fence.data.clone();
                data["status"] = json!("closed");
                data["reconciliation_id"] = json!(request_id);
                data["observation_id"] = json!(observation_id);
                commit.replace_record(&held, fence, data)?;
            }
        }
        let mut data = call.data.clone();
        data["status"] = json!("failed");
        data["remote_effect"] = json!(resolution);
        data["error"] = json!(err("human_effect_decision", "已按人工核对结果结束"));
        data["reconciliation_id"] = json!(request_id);
        data["reconciliation_observation_id"] = json!(observation_id);
        commit.replace_record(&selected, call, data)
    }

    pub(super) fn finish_unresolved_reconciliation(
        &self,
        snapshot: &ResourceSnapshot,
        request: &ConfigurationRecord,
        observation: Option<&ResourceVersion>,
        error: &Error,
    ) -> Result<()> {
        let mut row = request.clone();
        let mut data = row.data.clone();
        data["status"] = json!(if error.code == "revision_conflict" {
            "conflicted"
        } else {
            "unresolved"
        });
        data["error"] = json!(error);
        data["observation_id"] = json!(observation.map(|o| &o.resource.id));
        data["stopped_agent_terminal_checked"] = json!(true);
        update_record(&mut row, data);
        let mut reads = ReadSet::new(vec![version(snapshot)])?;
        if let Some(observed) = observation {
            reads = reads.merge([observed.clone()])?;
        }
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!(
                "workflow-reconciliation-unresolved:{}:{}",
                row.id, snapshot.revision
            ),
            fingerprint: configuration_hash(&row.data),
            read_set: reads,
            changes: vec![ResourceChange {
                resource: snapshot.resource.clone(),
                value: self.store.encode_runtime_record(&row)?,
            }],
            result: json!({"id":row.id}),
            time: now() as i64,
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_non_dispatch_only_renews_the_same_live_project() {
        let v = |kind, id, revision| ResourceVersion {
            resource: ResourceKey::new(kind, id),
            revision,
        };
        let call = ResourceKey::new("governance", "original");
        let mut plan = PlatformPlan {
            domain_checks: vec![],
            action: PlatformAction::Value(Value::Null),
            basis: ReadSet::new(vec![
                v("project", "a", 3),
                v("project", "b", 2),
                v("project_live", "a", 1),
                v("head", "work", 4),
            ])
            .unwrap(),
            changes: vec![],
            head: None,
            fence: None,
            permit: None,
        };
        let strict = |plan: &PlatformPlan, cancelled| {
            assert_eq!(
                unapplied_basis(plan, &call, cancelled, "a", || panic!()).unwrap(),
                plan.basis
            );
        };
        strict(&plan, false);
        let read = |id, rev| unapplied_basis(&plan, &call, true, "a", || Ok(v("project", id, rev)));
        assert!(read("b", 4).is_err());
        assert!(read("a", 0).is_err());
        let basis = read("a", 4).unwrap();
        assert!(basis.merge([v("project", "a", 4)]).is_ok());
        for changed in [
            v("project", "a", 5),
            v("project", "b", 3),
            v("project_live", "a", 2),
            v("head", "work", 5),
        ] {
            assert!(basis.merge([changed]).is_err());
        }
        plan.head = Some(ResourceSnapshot {
            resource: call.clone(),
            revision: 1,
            value: None,
        });
        strict(&plan, true);
        plan.head = None;
        plan.basis = ReadSet::new(vec![v("project", "a", 3)]).unwrap();
        strict(&plan, true);
    }
}
