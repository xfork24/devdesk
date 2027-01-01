use super::*;

pub(super) fn original_preparation(
    data: &Value,
    command: &Command,
    instance: &str,
    execution: &str,
) -> bool {
    data["status"] == "prepared"
        && data.get("call_id").is_none()
        && data["command"] == json!(command)
        && data["fingerprint"] == command_fingerprint("workflow.tool.execute", command)
        && data["request"]["instance_id"] == instance
        && data["request"]["execution_id"] == execution
}

pub(super) fn kernel_observed_not_applied(call: &Value, observation: &str, error: &Error) -> bool {
    call["issuer"] == "kernel_platform"
        && call["status"] == "needs_reconciliation"
        && call["remote_effect"] == "not_applied"
        && call["observation_id"] == observation
        && call["error"] == json!(error)
        && error.execution_failure.is_some_and(|failure| {
            failure.kind == ExecutionFailureKind::Technical
                && failure.effect == ExecutionFailureEffect::NotApplied
        })
}

pub(super) fn proved_unapplied_platform_action(action: &PlatformAction, error: &Error) -> bool {
    let PlatformAction::EngineExtension {
        extension_id,
        handler,
        plan,
        ..
    } = action
    else {
        return false;
    };
    crate::engine_extension_by_id(extension_id)
        .is_some_and(|ext| ext.is_unapplied_platform_error(handler, plan, error))
}

pub(super) fn agent_has_only_read_only_platform_tools(binding: &RuntimeBinding) -> bool {
    agent_calls_can_be_retried(binding, false)
}

/// `after_stop` asks whether a stopped Agent may start over, not whether it changed
/// nothing: its own tools and calls replayed by their receipt are then acceptable.
pub(super) fn agent_calls_can_be_retried(binding: &RuntimeBinding, after_stop: bool) -> bool {
    binding.permissions.is_some()
        && binding
            .agent_configuration
            .as_ref()
            .and_then(|agent| agent.integration_lock.as_ref())
            .is_some_and(|lock| {
                (after_stop || lock.tools.is_empty())
                    && lock.domain_tools.is_empty()
                    && lock.platform_tools.iter().all(|tool| {
                        crate::handler_registry::stored_definition_semantics(&tool.data)
                            .is_some_and(|semantics| {
                                semantics.read_only_agent_call
                                    || (after_stop && semantics.replayed_by_receipt)
                            })
                            || crate::platform_tools::inspection_only_tool(&tool.data)
                    })
            })
}

pub(super) fn stopped_agent_turn(session: &Session, observation: &Value) -> bool {
    let turn = &observation["turn"];
    let stopped = observation["stop_proofs"].as_array().is_some_and(|runs| {
        !runs.is_empty()
            && runs.iter().all(|run| {
                run["turn_id"] == turn["id"]
                    && run["session_id"] == session.id
                    && run["writer_revoked"] == true
            })
    });
    // An unresolved input dispatch has no provider terminal timestamp.
    // Require the exact stopped worker in addition to the dispatch failure.
    let unresolved_dispatch = turn["status"] == "needs_reconciliation"
        && turn["consumed"] == false
        && turn["finished"].is_null()
        && observation["failure"]["code"] == "conversation_dispatch_unresolved"
        && observation["stop_proofs"].as_array().is_some_and(|runs| {
            runs.len() == 1
                && ["execution_id", "operation_id"]
                    .iter()
                    .all(|key| runs[0][*key].as_str().is_some_and(|id| !id.is_empty()))
        });
    turn["session_id"] == session.id
        && (turn["finished"].is_u64() || unresolved_dispatch)
        && stopped
        && session.origin == Origin::External
}

pub(super) fn is_failed_or_cancelled_agent_turn(turn: &Value) -> bool {
    match turn["status"].as_str() {
        Some("failed") => turn["consumed"] == true,
        // Stopping an active turn can revoke the writer without consuming a provider result.
        Some("cancelled") => turn["cancel_requested"] == true,
        _ => false,
    }
}

pub(super) fn stopped_agent_failure_without_effect(session: &Session, observation: &Value) -> bool {
    let turn = &observation["turn"];
    is_failed_or_cancelled_agent_turn(turn)
        && stopped_agent_turn(session, observation)
        && session.runtime_binding.as_ref().is_some_and(|binding| {
            (binding.tool_policy == ToolPolicy::ReadOnly
                || (session.snapshot_id.is_none() && turn["session_has_workspace"] == false))
                && agent_has_only_read_only_platform_tools(binding)
        })
}

/// The container of an Agent reached its memory limit and was ended by the system.
pub const WORKER_OUT_OF_MEMORY: &str = "worker_out_of_memory";
/// Said while the platform finds out how a broken turn ended. It settles that by itself.
pub(crate) const CHECKING_STOP: &str =
    "执行中断，平台正在核对原执行是否已停止。核对完成前不能重试，原输入与回执已保留";
/// Said of a turn that ended because the Host did. Nobody's work is in question then.
pub(super) const HOST_ENDED: &str = "中断原因：平台停机或重启";
/// Why the turn ended, for whoever decides what comes next.
pub(super) fn end_of_turn(reason: Option<&Value>) -> Option<String> {
    let said = reason?["content"].as_str()?;
    if matches!(
        said,
        "host_shutdown_stopped_writer_outcome_unknown" | "recovery_stopped_writer_outcome_unknown"
    ) {
        return Some(HOST_ENDED.into());
    }
    let error: Error = serde_json::from_str(said).ok()?;
    let advice = if error.code == WORKER_OUT_OF_MEMORY {
        "。重试时把占内存的检查分开运行，不要同时进行"
    } else {
        ""
    };
    Some(format!("中断原因：{}{advice}", error.message))
}
/// Whether a step only failed because the Host went away under it.
pub(crate) fn ended_with_host(code: &str, message: &str) -> bool {
    cut_off(code) && message.ends_with(HOST_ENDED)
}

pub(crate) const INTERRUPTED_AGENT: &str = "agent_interrupted_retryable";
/// As [`INTERRUPTED_AGENT`], without a checkpoint of the workspace the turn could write to.
pub(super) const RESTART_IN_WORKSPACE: &str = "agent_workspace_restart";

/// The turn was cut off from outside. That says nothing about the work of the Agent.
pub(crate) fn cut_off(code: &str) -> bool {
    matches!(code, INTERRUPTED_AGENT | RESTART_IN_WORKSPACE)
}

pub(super) fn stopped_agent_can_preserve_workspace(session: &Session, observation: &Value) -> bool {
    let turn = &observation["turn"];
    (is_failed_or_cancelled_agent_turn(turn) || turn["status"] == "needs_reconciliation")
        && stopped_agent_turn(session, observation)
        && session
            .runtime_binding
            .as_ref()
            .is_some_and(|binding| agent_calls_can_be_retried(binding, true))
}

/// The Agent could have called something with an outside effect, and did not: every
/// platform or domain call it made reads, or is answered by its receipt when made again.
/// Both kinds are recorded with their handler; an unknown handler counts as an effect.
fn stopped_agent_made_repeatable_calls(
    session: &Session,
    observation: &Value,
    made: &ResourceSnapshot,
) -> bool {
    let turn = &observation["turn"];
    (is_failed_or_cancelled_agent_turn(turn) || turn["status"] == "needs_reconciliation")
        && stopped_agent_turn(session, observation)
        && session.runtime_binding.as_ref().is_some_and(|binding| {
            binding.permissions.is_some()
                && binding
                    .agent_configuration
                    .as_ref()
                    .is_some_and(|agent| agent.integration_lock.is_some())
        })
        && made
            .value
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|handlers| {
                handlers.iter().all(|handler| {
                    handler
                        .as_str()
                        .and_then(crate::handler_registry::handler_semantics)
                        .is_some_and(|semantics| {
                            semantics.read_only_agent_call || semantics.replayed_by_receipt
                        })
                })
            })
}

/// A user's retry accepts the risk of repeating a stopped attempt. It
/// does not certify that nothing happened or change an automatic inspection.
/// Admission verifies ownership, empty outputs and a quiescent executor.
pub(super) fn can_restart_interrupted_agent(
    session: &Session,
    observation: &Value,
    calls: &ResourceSnapshot,
    made: &ResourceSnapshot,
    attempt: &ConfigurationRecord,
) -> bool {
    let turn = &observation["turn"];
    // For a human retry, the admission transaction independently fences
    // the live writer index and retires unresolved calls from this turn.
    if manual_inspection(attempt)
        && attempt.data["session_id"] == session.id
        && attempt.data["turn_id"] == turn["id"]
        && turn["session_id"] == session.id
        && session.origin == Origin::External
        && matches!(
            turn["status"].as_str(),
            Some("failed" | "cancelled" | "needs_reconciliation" | "completed")
        )
        && (turn["finished"].is_u64() || turn["status"] == "needs_reconciliation")
    {
        return true;
    }
    stopped_agent_may_start_over(session, observation, calls, made)
}

/// Whether a stopped Agent may do its step again without a person, judged by what it may
/// call and otherwise by what it really called.
pub(super) fn stopped_agent_may_start_over(
    session: &Session,
    observation: &Value,
    calls: &ResourceSnapshot,
    made: &ResourceSnapshot,
) -> bool {
    calls
        .value
        .as_ref()
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
        && (stopped_agent_can_preserve_workspace(session, observation)
            || stopped_agent_made_repeatable_calls(session, observation, made)
            || stopped_read_only_turn_without_calls(session, observation, calls.revision))
}

/// A person stopped the step while its external operation was finishing. The receipt is
/// kept, and retrying the step takes it over instead of doing the operation again.
pub(crate) const OBSERVED_AFTER_STOP: &str = "observed_after_stop";

pub(crate) fn result_kept_after_stop(execution: &StepExecution) -> bool {
    execution.status == StepExecutionStatus::Cancelled
        && execution
            .failure
            .as_ref()
            .is_some_and(|failure| failure.code == OBSERVED_AFTER_STOP)
}

pub(super) fn manual_inspection(attempt: &ConfigurationRecord) -> bool {
    attempt.data["retry_requested"] == true
        && attempt.data["actor"]["kind"] == "human"
        && attempt.data["resolution"] == "inspect"
        && attempt.data["issuer"] == "kernel_reconciliation"
}

pub fn interrupted_agent_retry_safe(execution: &StepExecution) -> bool {
    execution.status == StepExecutionStatus::Failed
        && execution.failure.as_ref().is_some_and(|failure| {
            failure.code == INTERRUPTED_AGENT && failure.kind == ExecutionFailureKind::Technical
        })
}
/// A confined interview may declare a mixed-purpose platform tool. If the
/// original executor was stopped and no platform call ever committed for the
/// step, the declaration alone is not evidence of an effect.
pub(super) fn stopped_read_only_turn_without_calls(
    session: &Session,
    observation: &Value,
    platform_call_revision: u64,
) -> bool {
    let turn = &observation["turn"];
    platform_call_revision == 0
        && turn["status"] == "needs_reconciliation"
        && turn["session_has_workspace"] == false
        && session.snapshot_id.is_none()
        && stopped_agent_turn(session, observation)
        && session.runtime_binding.as_ref().is_some_and(|binding| {
            binding.tool_policy == ToolPolicy::ReadOnly
                && binding.permissions.is_some()
                && binding
                    .agent_configuration
                    .as_ref()
                    .and_then(|agent| agent.integration_lock.as_ref())
                    .is_some_and(|lock| lock.tools.is_empty() && lock.domain_tools.is_empty())
        })
}

pub(super) fn is_original_agent_turn(resources: &WorkflowResources, observation: &Value) -> bool {
    let turn = &observation["turn"];
    let source = &observation["task_source"]["data"]["source"];
    resources.execution.turn_id.as_deref() == turn["id"].as_str()
        && resources.execution.session_id.as_deref() == turn["session_id"].as_str()
        && turn["project_id"] == resources.instance.project_id
        && source["execution_id"] == resources.execution.id
        && source["instance_id"] == resources.record.id
        && resources.execution.outputs.is_empty()
}

pub(super) fn record_stopped_agent_failure(
    next: &mut StepExecution,
    turn: &Value,
    stopped: bool,
) -> Result<()> {
    next.status = if stopped {
        StepExecutionStatus::Cancelled
    } else {
        StepExecutionStatus::Failed
    };
    next.finished = turn["finished"].as_u64();
    let detail = turn["error"]
        .as_str()
        .or_else(|| turn["error_message"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    next.reason = match detail {
        _ if turn["status"] == "cancelled" => {
            "已核对原 Agent 轮次取消及 worker 停止证明，未提交业务结果，可直接重试".into()
        }
        Some(detail) => {
            format!("原 Agent 轮次已失败并停止（{detail}）；未提交业务结果，可直接重试")
        }
        None => "原 Agent 轮次已失败并停止（未提交业务结果，可直接重试）".into(),
    };
    next.failure = Some(WorkflowFailure {
        code: "agent_failed_not_applied".into(),
        message: next.reason.clone(),
        source_ref: text(turn, "id")?,
        kind: ExecutionFailureKind::Technical,
        effect: ExecutionFailureEffect::NotApplied,
    });
    Ok(())
}

pub(super) fn can_retry_after_reconciliation(execution: &StepExecution) -> bool {
    interrupted_agent_retry_safe(execution)
        || (execution.status == StepExecutionStatus::Failed
            && execution.failure.as_ref().is_some_and(|f| {
                (f.code == "tool_interrupted_retryable"
                    && f.effect == ExecutionFailureEffect::Unknown)
                    || (f.code == RESTART_IN_WORKSPACE && f.kind == ExecutionFailureKind::Technical)
            }))
        || execution.failure.as_ref().is_some_and(|failure| {
            matches!(
                execution.status,
                StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
            ) && failure.automatic_retry_safe()
        })
}
