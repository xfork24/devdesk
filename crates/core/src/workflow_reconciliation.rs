//! An explicit reconciliation is a new, versioned authorization. Its immutable
//! observations never rewrite the old callback's versions. An explicit
//! source-publication rework can only write the original ref at its frozen expected state.
use crate::{
    concurrency::*,
    governance::{record, update_record},
    platform_delivery::{
        DELIVERY_PARENT_REF_NOT_APPLIED, DeliveryAction, PROJECTION_PREFLIGHT_NOT_APPLIED,
        PROJECTION_REF_NOT_APPLIED,
    },
    platform_facts::{PlatformAction, PlatformPlan, one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_outputs::WorkflowOutputProof,
    workflow_resources::{WorkflowResources, version},
    *,
};

fn proved_unapplied_platform_action(action: &PlatformAction, error: &Error) -> bool {
    let delivery = matches!(action, PlatformAction::Delivery(action) if matches!(
        (action.as_ref(), error.code.as_str()),
        (DeliveryAction::Merge { .. }, "stale_target")
            | (DeliveryAction::Open { .. }, "obsolete_protection_preflight" | DELIVERY_PARENT_REF_NOT_APPLIED)
            | (DeliveryAction::OpenSource { projection: None, .. }, DELIVERY_PARENT_REF_NOT_APPLIED | "stale_target" | "delivery_conflict")
            | (DeliveryAction::OpenSource { projection: Some(_), .. }, PROJECTION_PREFLIGHT_NOT_APPLIED | PROJECTION_REF_NOT_APPLIED | "stale_target" | "delivery_conflict")
    ));
    let checkpoint = matches!(action, PlatformAction::Snapshot { operation, .. }
        if matches!(&operation.action, RepositoryAction::Checkpoint { .. })
            && error.code == "checkpoint_not_applied");
    (delivery || checkpoint)
        && error.execution_failure.as_ref().is_some_and(|failure| {
            failure.kind == ExecutionFailureKind::Technical
                && failure.effect == ExecutionFailureEffect::NotApplied
        })
}

fn agent_has_only_read_only_platform_tools(binding: &RuntimeBinding) -> bool {
    agent_calls_can_be_retried(binding, false)
}

fn agent_calls_can_be_retried(binding: &RuntimeBinding, allow_external: bool) -> bool {
    binding.permissions.is_some()
        && binding
            .agent_configuration
            .as_ref()
            .and_then(|agent| agent.integration_lock.as_ref())
            .is_some_and(|lock| {
                (allow_external || lock.tools.is_empty())
                    && lock.domain_tools.is_empty()
                    && lock.platform_tools.iter().all(|tool| {
                        tool.data["qualified_name"]
                            .as_str()
                            .and_then(crate::handler_registry::handler_semantics)
                            .is_some_and(|semantics| semantics.read_only_agent_call)
                    })
            })
}

fn stopped_agent_turn(session: &Session, observation: &Value) -> bool {
    let turn = &observation["turn"];
    let stopped = observation["runtime"].as_array().is_some_and(|runs| {
        !runs.is_empty()
            && runs.iter().all(|run| {
                run["turn_id"] == turn["id"]
                    && run["session_id"] == session.id
                    && run["writer_revoked"] == true
            })
    });
    turn["session_id"] == session.id
        && turn["finished"].is_u64()
        && stopped
        && session.origin == Origin::External
}

fn is_failed_or_cancelled_agent_turn(turn: &Value) -> bool {
    match turn["status"].as_str() {
        Some("failed") => turn["consumed"] == true,
        // Stopping an active turn can revoke the writer without consuming a provider result.
        Some("cancelled") => turn["cancel_requested"] == true,
        _ => false,
    }
}

fn stopped_agent_failure_without_effect(session: &Session, observation: &Value) -> bool {
    let turn = &observation["turn"];
    is_failed_or_cancelled_agent_turn(turn)
        && stopped_agent_turn(session, observation)
        && session.runtime_binding.as_ref().is_some_and(|binding| {
            (binding.tool_policy == ToolPolicy::ReadOnly
                || (session.snapshot_id.is_none() && turn["session_has_workspace"] == false))
                && agent_has_only_read_only_platform_tools(binding)
        })
}

const INTERRUPTED_AGENT: &str = "agent_interrupted_retryable";

fn stopped_agent_can_preserve_workspace(session: &Session, observation: &Value) -> bool {
    let turn = &observation["turn"];
    (is_failed_or_cancelled_agent_turn(turn) || turn["status"] == "needs_reconciliation")
        && stopped_agent_turn(session, observation)
        && session
            .runtime_binding
            .as_ref()
            .is_some_and(|binding| agent_calls_can_be_retried(binding, true))
}

pub(crate) fn interrupted_agent_retry_safe(execution: &StepExecution) -> bool {
    execution.status == StepExecutionStatus::Failed
        && execution.failure.as_ref().is_some_and(|failure| {
            failure.code == INTERRUPTED_AGENT && failure.kind == ExecutionFailureKind::Technical
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_agent_needs_exact_stop_proof_and_no_business_write_access() {
        let mut session: Session = serde_json::from_value(json!({
            "id": "session", "owner_id": "owner", "agent": "reviewer",
            "harness": "opencode", "sandbox": "docker", "origin": "external",
            "runtime_binding": {
                "agent_configuration": {
                    "agent_instance_id": "reviewer-instance", "agent_revision_id": "reviewer:1",
                    "composition_hash": "composition", "model_revision_id": "model:1",
                    "harness_revision_id": "harness:1", "model_provider": "provider",
                    "model_parameters": {}, "tool_revisions": [], "integration_lock": {}
                },
                "permissions": isolated_test_permissions(),
                "installation": {
                    "id": "installation", "key": {"provider": "opencode", "version": "1", "os": "linux", "arch": "aarch64"},
                    "artifact": {"kind": "docker_image", "image_id": "image"}, "source": "test", "license": "test"
                },
                "adapter_version": "1", "model": "model", "configuration_digest": "configuration",
                "work_type": "workflow", "tool_policy": "workspace_write"
            }
        })).unwrap();
        let observation = json!({
            "turn": {"id": "turn", "session_id": "session", "status": "cancelled", "cancel_requested": true,
                "finished": 10, "consumed": false, "session_has_workspace": false},
            "runtime": [{"turn_id": "turn", "session_id": "session", "writer_revoked": true}]
        });
        assert!(stopped_agent_failure_without_effect(&session, &observation));
        let mut interrupted = observation.clone();
        interrupted["turn"]["status"] = json!("needs_reconciliation");
        interrupted["turn"]["cancel_requested"] = json!(false);
        interrupted["turn"]["session_has_workspace"] = json!(true);
        assert!(stopped_agent_can_preserve_workspace(&session, &interrupted));
        let mut live = interrupted.clone();
        live["runtime"][0]["writer_revoked"] = json!(false);
        assert!(!stopped_agent_can_preserve_workspace(&session, &live));
        for (field, value) in [
            ("status", json!("needs_reconciliation")),
            ("cancel_requested", json!(false)),
            ("session_has_workspace", json!(true)),
            ("id", json!("other-turn")),
        ] {
            let mut changed = observation.clone();
            changed["turn"][field] = value;
            assert!(!stopped_agent_failure_without_effect(&session, &changed));
        }
        let lock = session
            .runtime_binding
            .as_mut()
            .unwrap()
            .agent_configuration
            .as_mut()
            .unwrap()
            .integration_lock
            .as_mut()
            .unwrap();
        lock.platform_tools.push(record(
            "tool",
            "publish".into(),
            Scope::global(),
            "Publish".into(),
            1,
            None,
            json!({"qualified_name": "git.source.publish"}),
            true,
        ));
        assert!(!stopped_agent_failure_without_effect(
            &session,
            &observation
        ));
        assert!(!stopped_agent_can_preserve_workspace(
            &session,
            &interrupted
        ));
    }

    #[test]
    fn requested_retry_after_reconciliation_requires_a_proved_unapplied_failure() {
        let mut execution: StepExecution = serde_json::from_value(json!({
            "id": "execution", "workflow_instance_id": "workflow", "workflow_revision_id": "workflow:1",
            "path": "/review", "step": "review", "round": 1, "sequence": 1,
            "status": "needs_reconciliation", "input_digest": "digest", "inputs": {}, "outputs": {}, "reason": ""
        })).unwrap();
        record_stopped_agent_failure(
            &mut execution,
            &json!({"id":"turn","status":"cancelled","finished":10}),
            true,
        )
        .unwrap();
        assert_eq!(execution.status, StepExecutionStatus::Cancelled);
        assert!(can_retry_after_reconciliation(&execution));

        let failure = execution.failure.as_mut().unwrap();
        failure.code = "human_effect_decision".into();
        assert!(can_retry_after_reconciliation(&execution));
        let failure = execution.failure.as_mut().unwrap();
        failure.effect = ExecutionFailureEffect::Unknown;
        assert!(!can_retry_after_reconciliation(&execution));
        let failure = execution.failure.as_mut().unwrap();
        failure.effect = ExecutionFailureEffect::NotApplied;
        failure.code = "unrelated_cancelled_execution".into();
        assert!(!can_retry_after_reconciliation(&execution));
    }
}

fn is_original_agent_turn(resources: &WorkflowResources, observation: &Value) -> bool {
    let turn = &observation["turn"];
    let source = &observation["task_source"]["data"]["source"];
    resources.execution.turn_id.as_deref() == turn["id"].as_str()
        && resources.execution.session_id.as_deref() == turn["session_id"].as_str()
        && turn["project_id"] == resources.instance.project_id
        && source["execution_id"] == resources.execution.id
        && source["instance_id"] == resources.record.id
        && resources.execution.outputs.is_empty()
}

fn record_stopped_agent_failure(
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

fn can_retry_after_reconciliation(execution: &StepExecution) -> bool {
    interrupted_agent_retry_safe(execution)
        || execution.failure.as_ref().is_some_and(|failure| {
            failure.automatic_retry_safe()
                && (execution.status == StepExecutionStatus::Failed
                    || (execution.status == StepExecutionStatus::Cancelled
                        && matches!(
                            failure.code.as_str(),
                            "agent_failed_not_applied" | "human_effect_decision"
                        )))
        })
}

#[derive(Serialize, Deserialize)]
enum ReconciliationFact {
    Pending,
    Platform {
        receipt: Value,
    },
    PlatformNotApplied {
        source: Id,
        error: Error,
    },
    External {
        receipt: ToolReceipt,
    },
    Agent {
        observation: Value,
    },
    ReadOnlyAgentFailed {
        observation: Value,
    },
    InterruptedAgent {
        observation: Value,
    },
    AgentStartNotApplied {
        source: Id,
        error: Error,
    },
    AgentInputNotAdmitted {
        source: Id,
        error: Error,
    },
    WorkspaceContinuation {
        failed_turn_id: Id,
        previous_turn_id: Id,
    },
    NotApplied {
        source: Id,
    },
    HumanEffect {
        resolution: String,
        evidence: String,
    },
}
impl Engine {
    pub(crate) fn unadmitted_workflow_input(
        &self,
        resources: &WorkflowResources,
    ) -> Result<Option<(Error, ResourceVersion, ReadSet)>> {
        let execution = &resources.execution;
        let Some(session) = execution
            .session_id
            .as_deref()
            .filter(|_| execution.turn_id.is_none() && execution.tool_call_id.is_none())
        else {
            return Ok(None);
        };
        let row =
            self.observed_workflow_intent(resources, "conversation.send", execution.sequence)?;
        let Some(raw) = row
            .value
            .as_ref()
            .filter(|raw| raw["data"]["status"] == "failed" && raw["data"]["result"].is_null())
        else {
            return Ok(None);
        };
        // The task renderer depends on execution state. Use the literal
        // request preserved when the seal was prepared, not a new rendering.
        let original = &raw["data"]["command"];
        let command = text(original, "command_id")?;
        let client = text(&original["payload"], "client_message_id")?;
        require(
            original["target"] == session
                && client == format!("{}:{}", execution.id, execution.sequence),
            "补充输入意图不属于当前步骤和会话",
        )?;
        let Some((sealed, record)) = self.sealed_command_record(&command)? else {
            return Ok(None);
        };
        let Some(error) = Self::sealed_admission_error(&record)? else {
            return Ok(None);
        };
        let fingerprint = text(&record.data, "fingerprint")?;
        let (method, target, expected, payload): (String, Option<Id>, Option<u64>, Value) =
            serde_json::from_str(&fingerprint)
                .map_err(|error| err("storage", error.to_string()))?;
        let basis: ReadSet = serde_json::from_value(record.data["read_set"].clone())
            .map_err(|error| err("storage", error.to_string()))?;
        let intent = ResourceKey::new("governance", text(raw, "id")?);
        require(
            method == "conversation.send"
                && target.as_deref() == Some(session)
                && json!(expected) == original["expected_revision"]
                && payload["client_message_id"] == client
                && record.scope == resources.record.scope
                && Some(basis.require(&intent)?) == row.revision.checked_sub(1)
                && record.data["result"]["id"]
                    == crate::material_commands::stable_object_id(
                        self.store.as_ref(),
                        &command,
                        "conversation-turn",
                    )?,
            "未接纳的材料命令与原输入意图不符",
        )?;
        if self.store.replay_commit(&command, &fingerprint)?.is_some() {
            return Ok(None);
        }
        let proof = version(&sealed);
        let admitted = one(
            self.store.as_ref(),
            "conversation_client",
            &json!([session, client]).to_string(),
        )?;
        let workers = one(self.store.as_ref(), "session_live_workers", session)?;
        if admitted.value.is_some()
            || !workers
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
        {
            return Ok(None);
        }
        Ok(Some((
            error,
            proof.clone(),
            ReadSet::new(vec![
                version(&row),
                version(&admitted),
                version(&workers),
                proof,
            ])?,
        )))
    }

    pub(crate) fn unapplied_workflow_agent_start(
        &self,
        resources: &WorkflowResources,
    ) -> Result<Option<(Error, Id, ReadSet)>> {
        let execution = &resources.execution;
        let Some(tid) = execution
            .turn_id
            .as_deref()
            .filter(|_| execution.tool_call_id.is_none())
        else {
            return Ok(None);
        };
        let turn = one(self.store.as_ref(), "workflow_turn_observation", tid)?;
        if !turn
            .value
            .as_ref()
            .is_some_and(|value| is_original_agent_turn(resources, value))
        {
            return Ok(None);
        }
        let Some((error, source, proof)) = self.unapplied_conversation_start(tid)? else {
            return Ok(None);
        };
        let calls = one(self.store.as_ref(), "step_platform_calls", &execution.id)?;
        if !calls
            .value
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        {
            return Ok(None);
        }
        Ok(Some((
            error,
            source,
            proof.merge([version(&turn), version(&calls)])?,
        )))
    }

    pub(crate) fn unadmitted_workflow_operation(
        &self,
        resources: &WorkflowResources,
    ) -> Result<Option<(Id, ReadSet)>> {
        let execution = &resources.execution;
        if execution.session_id.is_some()
            || execution.turn_id.is_some()
            || execution.tool_call_id.is_some()
            || !execution.outputs.is_empty()
        {
            return Ok(None);
        }
        let Some(failure) = &execution.failure else {
            return Ok(None);
        };
        let definition = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|step| step.node_id == execution.node_id)
            .ok_or_else(|| err("storage", "原核对步骤定义缺失"))?;
        let method = match definition.executor {
            StepExecutor::Agent { .. } => "session.open",
            StepExecutor::Tool { .. } if failure.code == "permission_asset_mismatch" => {
                "workflow.tool.execute"
            }
            _ => return Ok(None),
        };
        let intent = self.observed_workflow_intent(resources, method, 1)?;
        if !intent.value.as_ref().is_some_and(|raw| {
            raw["id"] == failure.source_ref
                && raw["data"]["status"] == "failed"
                && raw["data"]["result"].is_null()
        }) {
            return Ok(None);
        }
        let reads = ReadSet::new(vec![version(&intent)])?;
        if method == "session.open" {
            return Ok(Some((failure.source_ref.clone(), reads)));
        }

        // The Host checks these permissions after freezing the request and before
        // committing a call. The original call must still have only that preparation.
        let facts = self
            .store
            .workflow_intent_facts(&failure.source_ref, false)?
            .ok_or_else(|| err("not_found", "原工具意图缺失"))?;
        require(
            facts.row.revision == intent.revision,
            "原工具意图版本已变化",
        )?;
        let command: Command = serde_json::from_value(facts.record.data["command"].clone())
            .map_err(|error| err("storage", error.to_string()))?;
        let preparation = one(
            self.store.as_ref(),
            "governance",
            &format!(
                "platform-preparation:{}",
                configuration_hash(&command.command_id)
            ),
        )?;
        if preparation.value.is_none() {
            return Ok(None);
        }
        let grant = restored(self, &preparation)?;
        if grant.r#type != "platform_call_preparation"
            || grant.definition_id != execution.id
            || grant.data["status"] != "prepared"
            || grant.data["command"] != json!(command)
            || grant.data["request"]["instance_id"] != resources.record.id
            || grant.data["request"]["execution_id"] != execution.id
            || self.replay_workflow_tool(&command)?.is_some()
        {
            return Ok(None);
        }
        Ok(Some((
            failure.source_ref.clone(),
            reads.merge([version(&preparation)])?,
        )))
    }

    pub(crate) fn observe_output_repair_timeout(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        stop: &ResourceSnapshot,
        next: &mut StepExecution,
    ) -> Result<bool> {
        if next.status != StepExecutionStatus::NeedsReconciliation
            || next.time_budget.is_some()
            || next
                .failure
                .as_ref()
                .is_none_or(|failure| failure.code != "execution_timeout")
        {
            return Ok(false);
        }
        let (Some(session_id), Some(turn_id), Some(inspection_id), Some(started), Some(stop_row)) = (
            next.session_id.as_deref(),
            next.turn_id.as_deref(),
            next.runtime_context["reconciliation_request_id"].as_str(),
            next.started,
            &stop.value,
        ) else {
            return Ok(false);
        };
        let repair_id = format!("workflow-agent-output-repair:{}:{turn_id}", next.id);
        let marker = one(self.store.as_ref(), "governance", &repair_id)?;
        if marker.value.is_some() {
            return Ok(false);
        }
        let inspection = one(self.store.as_ref(), "governance", inspection_id)?;
        let Some(inspected) = inspection.value.as_ref() else {
            return Ok(false);
        };
        let inspected_attempt = one(
            self.store.as_ref(),
            "governance",
            &text(&inspected["data"], "attempt_id")?,
        )?;
        let attempt = one(
            self.store.as_ref(),
            "governance",
            &crate::workflow_repair_attempts::repair_attempt_id(next),
        )?;
        let Some(raw) = &attempt.value else {
            return Ok(false);
        };
        let attempt_record = restored(self, &attempt)?;
        let data = &attempt_record.data;
        let Some(previous_turn) = data["source_turn_id"].as_str() else {
            return Ok(false);
        };
        let stop_data = &stop_row["data"];
        if raw["type"] != "workflow_repair_attempt"
            || raw["immutable"] != true
            || data["phase"] != "manager"
            || data["charge_turn"] != true
            || data["source_failure"]["code"] != "output_invalid"
            || data["source_failure"]["source_ref"] != previous_turn
            || data["original_execution_id"] != next.id
            || data["execution_id"] != next.id
            || data["session_id"] != session_id
            || !stop_data["actor"].is_null()
            || stop_data["origin"]["kind"] != "runtime_coordinator"
            || stop_data["origin"]["execution_id"] != next.id
            || !stop_data["reason"]
                .as_str()
                .is_some_and(|r| r.contains("执行时限"))
            || !inspected_attempt.value.as_ref().is_some_and(|row| {
                row["type"] == "workflow_reconciliation_attempt"
                    && row["immutable"] == true
                    && row["definition_id"] == inspection_id
                    && row["data"]["resolution"] == "inspect"
                    && row["data"]["turn_id"] == turn_id
                    && row["data"]["session_id"] == session_id
            })
            || !inspection.value.as_ref().is_some_and(|row| {
                row["type"] == "workflow_reconciliation"
                    && row["data"]["status"] == "unresolved"
                    && row["data"]["resolution"] == "inspect"
                    && row["data"]["execution_id"] == next.id
                    && row["data"]["plan_revision_id"] == next.plan_revision_id
                    && row["data"]["input_digest"] == next.input_digest
                    && row["data"]["contract_digest"] == next.contract_digest
                    && row["data"]["original_step_revision"].as_u64()
                        == resources.step.revision.checked_sub(1)
            })
        {
            return Ok(false);
        }
        let observation = one(self.store.as_ref(), "workflow_turn_observation", turn_id)?;
        let previous = one(self.store.as_ref(), "turn", previous_turn)?;
        let selected = one(self.store.as_ref(), "session", session_id)?;
        let definition = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|step| step.node_id == next.node_id)
            .ok_or_else(|| err("storage", "原补正步骤合同缺失"))?;
        commit.witness([
            version(&marker),
            version(&inspection),
            version(&inspected_attempt),
            version(&attempt),
            version(&observation),
            version(&previous),
            version(&selected),
        ])?;
        commit.require_no_change(&resources.record.id)?;
        let mut evidence = record(
            "workflow_agent_output_repair",
            resources.record.id.clone(),
            resources.record.scope.clone(),
            "核对补正期间的超时停止".into(),
            1,
            None,
            json!({"execution_id":next.id,"turn_id":turn_id,"available":false}),
            true,
        );
        evidence.id = repair_id;
        let checkpoint = (|| -> Result<Option<(ConfigurationRecord, u64)>> {
            let (Some(value), Some(old), Some(raw_session)) =
                (&observation.value, &previous.value, &selected.value)
            else {
                return Ok(None);
            };
            let cancelled = &value["turn"];
            let Some((old_finish, stopped_at)) =
                old["finished"].as_u64().zip(cancelled["finished"].as_u64())
            else {
                return Ok(None);
            };
            let submitted = attempt_record.created_at;
            let session: Session =
                serde_json::from_value(self.store.restore_runtime_value(raw_session)?)
                    .map_err(|error| err("storage", error.to_string()))?;
            if old["session_id"] != session_id
                || old["status"] != "completed"
                || cancelled["status"] != "cancelled"
                || cancelled["consumed"] != true
                || cancelled["client_message_id"] != data["client_message_id"]
                || cancelled["started"]
                    .as_u64()
                    .is_none_or(|clock| clock < submitted)
                || !is_original_agent_turn(resources, value)
                || !stopped_agent_turn(&session, value)
                || !session
                    .runtime_binding
                    .as_ref()
                    .is_some_and(agent_has_only_read_only_platform_tools)
                || !(started <= old_finish && old_finish <= submitted && submitted <= stopped_at)
                || stopped_at - started - (submitted - old_finish)
                    >= definition.budget.timeout_seconds.saturating_mul(1000)
                || commit.execution_active(resources)?
            {
                return Ok(None);
            }
            let Some((checkpoint, reads)) = self.workspace_turn_checkpoint(&session, turn_id)?
            else {
                return Ok(None);
            };
            let writers = one(
                self.store.as_ref(),
                "conversation_writers",
                &resources.instance.project_id,
            )?;
            commit.witness(reads.versions().iter().cloned())?;
            commit.witness([version(&writers)])?;
            if !crate::workspace_continuation::checkpoint_within_scope(&checkpoint.data)
                || !writers
                    .value
                    .as_ref()
                    .and_then(Value::as_array)
                    .is_some_and(|writers| {
                        writers.iter().all(|writer| {
                            writer["worktree"]
                                != checkpoint.data["view"]["context"]["source"]["worktree"]
                        })
                    })
            {
                return Ok(None);
            }
            if reads.require(&ResourceKey::new("governance", &checkpoint.id))? == 0 {
                commit.insert_record(&checkpoint)?;
            }
            commit.record_output_repair_wait(resources, previous_turn, old_finish, submitted)?;
            Ok(Some((checkpoint, stopped_at)))
        })()?;
        let Some((checkpoint, stopped_at)) = checkpoint else {
            commit.insert_record(&evidence)?;
            return Ok(false);
        };
        self.start_native_workflow_wait(commit, resources, stopped_at, "stopped_output_repair")?;
        commit.new_record(
            record(
                "workflow_stop_reconciliation",
                text(stop_row, "id")?,
                resources.record.scope.clone(),
                "扣除已证实的未执行等待后释放原超时停止".into(),
                1,
                None,
                json!({"issuer":"kernel_workspace_reconciliation","execution_id":next.id,
                "checkpoint_id":checkpoint.id,"cancelled_turn_id":turn_id,
                "repair_attempt_id":attempt_record.id}),
                true,
            ),
            "output-repair-timeout-stop",
        )?;
        evidence.data["available"] = json!(true);
        evidence.data["checkpoint_id"] = json!(checkpoint.id);
        evidence.data["repair_attempt_id"] = json!(attempt_record.id);
        evidence.content_hash = content_digest(&evidence.refs, &evidence.data);
        commit.insert_record(&evidence)?;
        next.status = StepExecutionStatus::Failed;
        next.finished = Some(stopped_at);
        next.reason = "输出补正阶段被中断，已保留授权目录中的现有修改，可继续补正或重试".into();
        next.failure = Some(WorkflowFailure {
            code: "agent_output_repair_interrupted".into(),
            message: next.reason.clone(),
            source_ref: turn_id.into(),
            kind: ExecutionFailureKind::Technical,
            effect: ExecutionFailureEffect::Applied,
        });
        Ok(true)
    }

    /// A later local proof may settle an unresolved inspection without reissuing its request.
    pub(crate) fn observe_unresolved_agent_failure(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        next: &mut StepExecution,
        stopped: bool,
    ) -> Result<bool> {
        let (Some(inspection), Some(session), Some(turn)) = (
            next.runtime_context["reconciliation_request_id"].as_str(),
            next.session_id.as_deref(),
            next.turn_id.as_deref(),
        ) else {
            return Ok(false);
        };
        let record = one(self.store.as_ref(), "governance", inspection)?;
        let Some(raw) = &record.value else {
            return Ok(false);
        };
        let inspection = self.store.restore_runtime_value(raw)?;
        let data = &inspection["data"];
        if inspection["type"] != "workflow_reconciliation"
            || data["status"] != "unresolved"
            || data["resolution"] != "inspect"
            || data["error"]["code"] != "needs_reconciliation"
            || data["stopped_agent_terminal_checked"] == true
            || data["original_step_revision"].as_u64() != resources.step.revision.checked_sub(1)
            || data["execution_id"] != next.id
            || data["plan_revision_id"] != next.plan_revision_id
            || data["input_digest"] != next.input_digest
            || data["contract_digest"] != next.contract_digest
        {
            return Ok(false);
        }
        let observed = one(self.store.as_ref(), "workflow_turn_observation", turn)?;
        let Some(value) = &observed.value else {
            return Ok(false);
        };
        let selected = one(self.store.as_ref(), "session", session)?;
        let Some(raw) = &selected.value else {
            return Ok(false);
        };
        let session: Session = serde_json::from_value(self.store.restore_runtime_value(raw)?)
            .map_err(|e| err("storage", e.to_string()))?;
        commit.witness([version(&record), version(&observed), version(&selected)])?;
        if is_original_agent_turn(resources, value)
            && stopped_agent_failure_without_effect(&session, value)
            && !commit.execution_active(resources)?
        {
            record_stopped_agent_failure(next, &value["turn"], stopped)?;
            if let Some(context) = next.runtime_context.as_object_mut() {
                context.remove("reconciliation_request_id");
            }
            return Ok(true);
        }
        let mut checked = data.clone();
        checked["stopped_agent_terminal_checked"] = json!(true);
        commit.replace_record(
            &record,
            ConfigurationRecord::from_storage(inspection)?,
            checked,
        )?;
        Ok(false)
    }

    pub(crate) fn drive_native_workflow_reconciliations(&self) -> Result<()> {
        let began = std::time::Instant::now();
        let mut count = 0;
        for status in ["retry_ready", "prepared", "inspecting"] {
            for selected in self.pending_runtime_records("workflow_reconciliation", status)? {
                if count > 0 && began.elapsed() >= std::time::Duration::from_millis(25) {
                    return Ok(());
                }
                count += 1;
                let result = if status == "retry_ready" {
                    self.resume_reconciled_workflow_step(&selected)
                } else {
                    self.observe_native_workflow_reconciliation(&selected)
                };
                match result {
                    Err(error)
                        if matches!(
                            error.code.as_str(),
                            "storage_busy" | "revision_conflict" | "workflow_tool_suspended"
                        ) =>
                    {
                        continue;
                    }
                    result => result?,
                }
            }
        }
        Ok(())
    }

    fn resume_reconciled_workflow_step(&self, selected: &ResourceSnapshot) -> Result<()> {
        let request = restored(self, selected)?;
        require(
            request.r#type == "workflow_reconciliation"
                && request.data["status"] == "retry_ready"
                && request.data["actor"]["kind"] == "human"
                && request.data["retry_requested"] == true
                && request.data["issuer"] == "kernel_reconciliation",
            "继续执行需要原人工重试请求",
        )?;
        let root = WorkflowHeaderFacts::read(self, &text(&request.data, "instance_id")?)?;
        let execution = text(&request.data, "execution_id")?;
        require(request.definition_id == execution, "重试与原核对目标不符")?;
        let command = Command {
            command_id: format!("workflow-reconciliation-retry:{}", request.id),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({"reconciliation_id":request.id,"execution_id":execution,
                "reason":request.data["command"]["payload"]["reason"]
                    .as_str().unwrap_or("用户请求核对后重试原步骤")}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: request.id.clone(),
            },
            Some(root.instance.project_id.clone()),
        );
        let mut data = request.data.clone();
        data["status"] = json!("completed");
        let method = "runtime.workflow.reconciliation.retry";
        let mut commit = WorkflowCommit::new(self, method, &command, &context)?;
        commit.coordinator_origin = Some(
            json!({"kind":"runtime_coordinator","authorization_id":request.id,"observation_id":request.data["observation_id"]}),
        );
        commit.witness([version(selected), version(&root.header)])?;
        if root.instance.steps.iter().any(|step| step.id == execution) {
            let resources = root.step(self, &execution)?;
            commit.witness(resources.reads.versions().iter().cloned())?;
            if can_retry_after_reconciliation(&resources.execution)
                && resources.execution.plan_revision_id == request.data["plan_revision_id"]
                && resources.execution.input_digest == request.data["input_digest"]
                && resources.execution.contract_digest == request.data["contract_digest"]
                && request.data["retry_step_revision"].as_u64() == Some(resources.step.revision)
            {
                let result = (|| {
                    root.active()?;
                    commit.require_no_change(&root.record.id)?;
                    self.prepare_native_retry(&mut commit, &root, &resources, false)
                })();
                match result {
                    Ok(next) => data["retry_execution_id"] = json!(next.id),
                    Err(error) if error.retryable_conflict() => return Err(error),
                    Err(error) => {
                        commit.clear_changes();
                        data["retry_error"] = json!(error);
                    }
                }
            }
        }
        commit.replace_record(selected, request, data)?;
        let fingerprint = configuration_hash(&(method, &command, version(selected)));
        commit
            .finish(&fingerprint, json!({"id":root.record.id}))
            .map(|_| ())
    }

    fn observe_native_workflow_reconciliation(&self, selected: &ResourceSnapshot) -> Result<()> {
        let mut request = restored(self, selected)?;
        let instance = text(&request.data, "instance_id")?;
        let execution = text(&request.data, "execution_id")?;
        let root = WorkflowHeaderFacts::read(self, &instance)?;
        let resources = root.step(self, &execution)?;
        require(
            request.r#type == "workflow_reconciliation"
                && request.definition_id == execution
                && resources.execution.runtime_context["reconciliation_request_id"] == request.id
                && resources.execution.plan_revision_id == request.data["plan_revision_id"]
                && resources.execution.input_digest == request.data["input_digest"]
                && resources.execution.contract_digest == request.data["contract_digest"],
            "核对不能替换原步骤、计划或任务",
        )?;
        let expected = request.data["original_step_revision"]
            .as_u64()
            .ok_or_else(|| err("storage", "原核对缺少步骤版本"))?
            + 1;
        if resources.step.revision != expected {
            return self.finish_unresolved_reconciliation(
                selected,
                &request,
                None,
                &err("revision_conflict", "核对请求对应的原步骤已变化"),
            );
        }
        let key = ResourceKey::new(
            "governance",
            format!("workflow-reconciliation-attempt:{}", request.id),
        );
        let existing = one(self.store.as_ref(), "governance", &key.id)?;
        let mut guard = version(selected);
        let attempt = if existing.value.is_some() {
            restored(self, &existing)?
        } else {
            let header: ResourceVersion =
                serde_json::from_value(request.data["original_header_version"].clone())
                    .map_err(|e| err("storage", e.to_string()))?;
            let mut basis = ReadSet::new(vec![header, version(&resources.step)])?;
            let session = if let Some(sid) = &resources.execution.session_id {
                let selected = one(self.store.as_ref(), "session", sid)?;
                basis = basis.merge([version(&selected)])?;
                Some(sid.clone())
            } else {
                None
            };
            let call = if let Some(id) = &resources.execution.tool_call_id {
                let selected = one(self.store.as_ref(), "governance", id)?;
                basis = basis.merge([version(&selected)])?;
                Some(id.clone())
            } else {
                None
            };
            if let Some(tid) = &resources.execution.turn_id {
                let turn = one(self.store.as_ref(), "tool_turn", tid)?;
                basis = basis.merge([version(&turn)])?;
            }
            if let Some((_, reads)) = self.unadmitted_workflow_operation(&resources)? {
                basis = basis.merge(reads.versions().iter().cloned())?;
            }
            let mut row = record(
                "workflow_reconciliation_attempt",
                request.id.clone(),
                request.scope.clone(),
                "原执行核对的固定依据".into(),
                1,
                None,
                json!({"basis":basis,"instance_id":instance,"execution_id":execution,"session_id":session,"call_id":call,"turn_id":resources.execution.turn_id,"resolution":request.data["resolution"],"evidence":request.data["evidence"],"actor":request.data["actor"],"issuer":"kernel_reconciliation"}),
                true,
            );
            row.id = key.id.clone();
            let mut data = request.data.clone();
            data["status"] = json!("inspecting");
            data["attempt_id"] = json!(row.id);
            update_record(&mut request, data);
            let outcome = self.store.submit_changes(&PreparedChangeSet {
                command_id: key.id.clone(),
                fingerprint: configuration_hash(&row.data),
                read_set: basis.merge([guard.clone(), version(&existing)])?,
                changes: vec![
                    ResourceChange {
                        resource: key.clone(),
                        value: self.store.encode_runtime_record(&row)?,
                    },
                    ResourceChange {
                        resource: selected.resource.clone(),
                        value: self.store.encode_runtime_record(&request)?,
                    },
                ],
                result: json!({"id":row.id}),
                time: now() as i64,
            })?;
            if !outcome.applied {
                return Ok(());
            }
            guard.revision += 1;
            row
        };
        require(
            attempt.r#type == "workflow_reconciliation_attempt"
                && attempt.definition_id == request.id
                && attempt.data["instance_id"] == instance
                && attempt.data["execution_id"] == execution,
            "核对尝试改变了原来源",
        )?;
        let basis: ReadSet = serde_json::from_value(attempt.data["basis"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let result = self.inspect_workflow_reconciliation(&root, &resources, &attempt, &basis);
        let digest = configuration_hash(&(
            "workflow-reconciliation-observation/v1",
            &attempt.id,
            &result,
        ));
        let observed_key = ResourceKey::new(
            "governance",
            format!("workflow-reconciliation-observation:{digest}"),
        );
        let mut observation = record(
            "workflow_reconciliation_observation",
            attempt.id.clone(),
            request.scope.clone(),
            "原执行的实际核对观察".into(),
            1,
            None,
            json!({"attempt_id":attempt.id,"value":{"result":result},"issuer":"kernel_reconciliation"}),
            true,
        );
        observation.id = observed_key.id.clone();
        self.store.commit_changes(&PreparedChangeSet {
            command_id: observed_key.id.clone(),
            fingerprint: configuration_hash(&observation.data),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: observed_key.clone(),
                revision: 0,
            }])?,
            changes: vec![ResourceChange {
                resource: observed_key.clone(),
                value: observation.to_storage(),
            }],
            result: json!({"id":observation.id}),
            time: now() as i64,
        })?;
        let observed = ResourceVersion {
            resource: observed_key,
            revision: 1,
        };
        match result {
            Ok(ReconciliationFact::Pending) => self.finish_unresolved_reconciliation(
                &ResourceSnapshot {
                    resource: selected.resource.clone(),
                    revision: guard.revision,
                    value: Some(request.to_storage()),
                },
                &request,
                Some(&observed),
                &err(
                    "needs_reconciliation",
                    "尚无外部回执，外部条件恢复后可再次重试原步骤",
                ),
            ),
            Ok(fact) => {
                let current = ResourceSnapshot {
                    resource: selected.resource.clone(),
                    revision: guard.revision,
                    value: Some(request.to_storage()),
                };
                match self.admit_workflow_reconciliation(
                    &root,
                    &resources,
                    (&current, &request),
                    (&attempt, &observed),
                    basis,
                    fact,
                ) {
                    Err(error) => self.finish_unresolved_reconciliation(
                        &current,
                        &request,
                        Some(&observed),
                        &error,
                    ),
                    result => result,
                }
            }
            Err(error) => self.finish_unresolved_reconciliation(
                &ResourceSnapshot {
                    resource: selected.resource.clone(),
                    revision: guard.revision,
                    value: Some(request.to_storage()),
                },
                &request,
                Some(&observed),
                &error,
            ),
        }
    }
    fn inspect_workflow_reconciliation(
        &self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        attempt: &ConfigurationRecord,
        basis: &ReadSet,
    ) -> Result<ReconciliationFact> {
        let authorization = ResourceSnapshot {
            resource: ResourceKey::new("governance", &attempt.id),
            revision: attempt.revision,
            value: Some(attempt.to_storage()),
        };
        if attempt.data["resolution"] == "inspect"
            && let Some((error, proof, _)) = self.unadmitted_workflow_input(resources)?
        {
            return Ok(ReconciliationFact::AgentInputNotAdmitted {
                source: proof.resource.id,
                error,
            });
        }
        if let Some(sid) = attempt.data["session_id"].as_str() {
            let selected = one(self.store.as_ref(), "session", sid)?;
            let session: Session = serde_json::from_value(
                self.store.restore_runtime_value(
                    selected
                        .value
                        .as_ref()
                        .ok_or_else(|| err("not_found", "原会话缺失"))?,
                )?,
            )
            .map_err(|e| err("storage", e.to_string()))?;
            let recovery = self.workspace_recovery_source(&resources.execution)?;
            let tid = attempt.data["turn_id"]
                .as_str()
                .or_else(|| recovery.as_ref().map(|(id, _)| id.as_str()))
                .ok_or_else(|| err("needs_reconciliation", "原会话核对缺少真实轮次来源"))?;
            self.reconcile_authorized_workers(&session, tid, &authorization, basis)?;
            if let Some((failed_turn_id, previous_turn_id)) = recovery {
                return Ok(ReconciliationFact::WorkspaceContinuation {
                    failed_turn_id,
                    previous_turn_id,
                });
            }
            let observed = one(self.store.as_ref(), "workflow_turn_observation", tid)?;
            let value = observed
                .value
                .ok_or_else(|| err("not_found", "原轮次观察缺失"))?;
            if value["turn"]["status"] == "completed" {
                return Ok(ReconciliationFact::Agent { observation: value });
            }
            if let Some((error, source, _)) = self.unapplied_workflow_agent_start(resources)? {
                return Ok(ReconciliationFact::AgentStartNotApplied { source, error });
            }
            let resolution = attempt.data["resolution"].as_str().unwrap_or("inspect");
            if resolution != "inspect" {
                require(
                    attempt.data["actor"]["kind"] == "human",
                    "人工副作用裁定需要真实 Human 签署",
                )?;
                let calls = one(
                    self.store.as_ref(),
                    "step_platform_calls",
                    &resources.execution.id,
                )?;
                require(
                    calls
                        .value
                        .as_ref()
                        .and_then(Value::as_array)
                        .is_some_and(Vec::is_empty),
                    "还有平台工具副作用需要先逐项核对",
                )?;
                require(
                    is_original_agent_turn(resources, &value)
                        && stopped_agent_turn(&session, &value)
                        && is_failed_or_cancelled_agent_turn(&value["turn"]),
                    "原执行还没有确切的停止凭证，暂时无法按此决定恢复",
                )?;
                return Ok(ReconciliationFact::HumanEffect {
                    resolution: resolution.into(),
                    evidence: text(&attempt.data, "evidence")?,
                });
            }
            if is_original_agent_turn(resources, &value)
                && stopped_agent_failure_without_effect(&session, &value)
            {
                return Ok(ReconciliationFact::ReadOnlyAgentFailed { observation: value });
            }
            if is_original_agent_turn(resources, &value)
                && stopped_agent_can_preserve_workspace(&session, &value)
            {
                return Ok(ReconciliationFact::InterruptedAgent { observation: value });
            }
            return Err(err(
                "needs_reconciliation",
                if value["turn"]["status"] == "failed" {
                    "原执行已失败并停止，但内部调用或工作区尚未结算。"
                } else {
                    "DevDesk 还没有可接纳的完整结果，也未能确认所有内部操作已停止。"
                },
            ));
        }
        if let Some((source, reads)) = self.unadmitted_workflow_operation(resources)? {
            require(
                reads
                    .versions()
                    .iter()
                    .all(|version| basis.versions().contains(version)),
                "原启动准备回执已变化",
            )?;
            return Ok(ReconciliationFact::NotApplied { source });
        }
        let id = attempt.data["call_id"]
            .as_str()
            .ok_or_else(|| err("needs_reconciliation", "原执行没有可核对的工具或原生轮次"))?;
        let selected = one(self.store.as_ref(), "governance", id)?;
        let call = restored(self, &selected)?;
        require(
            call.scope.project_id() == Some(root.instance.project_id.as_str()),
            "原工具核对跨项目",
        )?;
        if call.data["remote_effect"] == "not_applied"
            && matches!(call.data["status"].as_str(), Some("failed" | "cancelled"))
        {
            return Ok(ReconciliationFact::NotApplied { source: call.id });
        }
        if call.r#type == "platform_call" {
            if call.data["status"] == "succeeded" {
                return Ok(ReconciliationFact::Platform {
                    receipt: call.data["receipt"].clone(),
                });
            }
            let effect = restored(
                self,
                &one(
                    self.store.as_ref(),
                    "governance",
                    &text(&call.data, "effect_id")?,
                )?,
            )?;
            let plan: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
            if (root.instance.cancel_requested
                || one(
                    self.store.as_ref(),
                    "workflow_stop_source",
                    &resources.execution.id,
                )?
                .value
                .is_some())
                && matches!(&plan.action, PlatformAction::Value(_))
            {
                return Ok(ReconciliationFact::NotApplied { source: effect.id });
            }
            if let Some((_, Ok(Some(receipt)))) = self.platform_observed(&effect, "result")? {
                return Ok(ReconciliationFact::Platform { receipt });
            }
            if crate::delivery_recovery::source_publication_recovery(&attempt.data["resolution"]) {
                let receipt =
                    self.recover_reconciled_source_publication(root, resources, attempt, basis)?;
                return Ok(ReconciliationFact::Platform {
                    receipt: json!(receipt),
                });
            }
            let inspected = (|| {
                if let PlatformAction::Delivery(action) = &plan.action
                    && let Some(receipt) = self
                        .recover_reconciled_delivery_sync(root, &effect, action, attempt, basis)?
                {
                    return Ok(Some(receipt));
                }
                self.inspect_platform_reconciliation(&effect, &plan.action)
            })();
            return match inspected {
                Err(error) if proved_unapplied_platform_action(&plan.action, &error) => {
                    Ok(ReconciliationFact::PlatformNotApplied {
                        source: effect.id,
                        error,
                    })
                }
                result => result.map(|r| {
                    r.map_or(ReconciliationFact::Pending, |receipt| {
                        ReconciliationFact::Platform { receipt }
                    })
                }),
            };
        }
        require(call.r#type == "tool_call", "未知工具核对协议")?;
        let invocation: ToolInvocation = serde_json::from_value(call.data["invocation"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        require(
            invocation.operation_id.as_deref() == Some(resources.execution.id.as_str()),
            "外部工具不属于原执行",
        )?;
        if let Ok(receipt) = serde_json::from_value::<ToolReceipt>(call.data["receipt"].clone()) {
            return Ok(ReconciliationFact::External { receipt });
        }
        self.tool_executor
            .as_ref()
            .ok_or_else(|| err("unsupported", "缺少外部工具执行器"))?
            .inspect(&invocation)
            .map(|r| {
                r.map_or(ReconciliationFact::Pending, |receipt| {
                    ReconciliationFact::External { receipt }
                })
            })
    }
    fn admit_workflow_reconciliation(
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
            let auth = crate::workspace_continuation::WorkspaceRecoveryAuthority {
                request_snapshot,
                request,
                attempt,
                observation: observed,
                basis: &basis,
            };
            let fingerprint =
                configuration_hash(&("workspace-reconciliation-admit/v1", &attempt.id, observed));
            return self
                .recover_workspace_continuation(&command, &fingerprint, &context, Some(&auth))
                .map(|_| ());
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
        let mut next = resources.execution.clone();
        let recheck_output = next.status == StepExecutionStatus::Failed;
        let mut files = vec![];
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
                        && call.data["request"]["execution_id"] == resources.execution.id
                        && proved_unapplied_platform_action(&plan.action, &error),
                    "未应用观察不属于原平台请求",
                )?;
                if error.code == "checkpoint_not_applied"
                    && let PlatformAction::Snapshot { operation, .. } = &plan.action
                {
                    require(
                        self.git
                            .inspect_repository_operation(operation)
                            .is_err_and(|observed| {
                                proved_unapplied_platform_action(&plan.action, &observed)
                            }),
                        "原封存的未应用证明已变化，请重新核对",
                    )?;
                }
                if error.code == "obsolete_protection_preflight"
                    && let PlatformAction::Delivery(action) = &plan.action
                    && let crate::platform_delivery::DeliveryAction::Open { context, .. } =
                        action.as_ref()
                {
                    let (proof, _) = self
                        .legacy_unapplied_pr_preflight(&effect, context)?
                        .ok_or_else(|| {
                            err("revision_conflict", "旧预检的未写入证明已变化，请重新核对")
                        })?;
                    commit.witness(proof.versions().iter().cloned())?;
                }
                if error.code == DELIVERY_PARENT_REF_NOT_APPLIED
                    && let PlatformAction::Delivery(action) = &plan.action
                {
                    let proof = self
                        .unapplied_delivery_parent_ref(&effect, action)?
                        .ok_or_else(|| {
                            err("revision_conflict", "父分支的核对结果已变化，请重新检查")
                        })?;
                    commit.witness(proof.versions().iter().cloned())?;
                }
                if error.code == PROJECTION_PREFLIGHT_NOT_APPLIED {
                    let proof = self
                        .unapplied_projection_preflight(&effect)?
                        .ok_or_else(|| {
                            err(
                                "revision_conflict",
                                "交付投影的未发布证明已变化，请重新核对",
                            )
                        })?;
                    commit.witness(proof.versions().iter().cloned())?;
                }
                if error.code == PROJECTION_REF_NOT_APPLIED
                    && let PlatformAction::Delivery(action) = &plan.action
                    && let DeliveryAction::OpenSource {
                        context, delivery, ..
                    } = action.as_ref()
                {
                    let proof = self
                        .unapplied_projection_ref(&effect, context, delivery)?
                        .ok_or_else(|| {
                            err("revision_conflict", "远端候选分支证明已变化，请重新核对")
                        })?;
                    commit.witness(proof.versions().iter().cloned())?;
                }
                commit.witness([version(&original)])?;
                commit.witness(
                    crate::platform_reconciliation::reconciliation_business_basis(
                        &plan,
                        &selected.resource,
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
                next.status = if stopped {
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
                if stopped {
                    next.status = StepExecutionStatus::Cancelled;
                    next.failure = Some(WorkflowFailure {
                        code: "observed_after_stop".into(),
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
                    files=self.prepare_native_outputs(&mut commit,resources,&mut next,&json!({"status":"completed","summary":"原平台执行结果已通过显式核对","outputs":outputs}),&WorkflowOutputProof::Tool{call:Box::new(self.reconciled_platform_record(&call,request,observed,&receipt)),receipt},now())?;
                }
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
                if stopped {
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
                    files=self.prepare_native_outputs(&mut commit,resources,&mut next,&json!({"status":"completed","summary":"原工具回执已真实核对","outputs":outputs}),&WorkflowOutputProof::Tool{call:Box::new(call),receipt:value},now())?;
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
                let timed_out_with_result = !cancelled
                    && resources
                        .execution
                        .failure
                        .as_ref()
                        .is_some_and(|failure| failure.code == "execution_timeout")
                    && is_original_agent_turn(resources, &observation)
                    && stop.value.as_ref().is_some_and(|row| {
                        row["data"]["actor"].is_null()
                            && row["data"]["origin"]["kind"] == "runtime_coordinator"
                    });
                if stopped && !timed_out_with_result {
                    next.status = StepExecutionStatus::Cancelled;
                } else {
                    let assistant = observation["assistant"].as_str().unwrap_or("");
                    let output = crate::agent_output::agent_output_envelope(assistant)?;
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
                    if !output.repairs.is_empty() {
                        commit.record_agent_output_format_repair(
                            resources,
                            &text(&observation["turn"], "id")?,
                            &configuration_hash(&assistant),
                            &output.repairs,
                        )?;
                    }
                    if timed_out_with_result {
                        let original_stop = stop.value.as_ref().unwrap();
                        commit.new_record(
                            record(
                                "workflow_stop_reconciliation",
                                text(original_stop, "id")?,
                                resources.record.scope.clone(),
                                "保留超时前已完成的原交付".into(),
                                1,
                                None,
                                json!({"issuer":"kernel_workspace_reconciliation",
                                    "execution_id":next.id,"turn_id":next.turn_id,
                                    "observation_id":observed.resource.id}),
                                true,
                            ),
                            "workflow-timeout-result",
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
                record_stopped_agent_failure(&mut next, turn, stopped)?;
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
                commit.witness([version(&selected), version(&current), version(&calls)])?;
                require(
                    !cancelled
                        && current.value.as_ref() == Some(&observation)
                        && is_original_agent_turn(resources, &observation)
                        && stopped_agent_can_preserve_workspace(&session, &observation)
                        && calls
                            .value
                            .as_ref()
                            .and_then(Value::as_array)
                            .is_some_and(Vec::is_empty),
                    "原执行、停止凭证或者内部调用状态已变化，暂不能重试",
                )?;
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
                    Some(commit.preserve_interrupted_workspace(resources, &session, &tid)?)
                };
                let turn = one(self.store.as_ref(), "turn", &tid)?;
                commit.witness([version(&turn)])?;
                if observation["turn"]["status"] == "needs_reconciliation" {
                    let mut terminal = turn.value.ok_or_else(|| err("not_found", "原轮次缺失"))?;
                    terminal["status"] = json!("cancelled");
                    terminal["cancel_requested"] = json!(true);
                    terminal["revision"] = json!(turn.revision + 1);
                    commit.change(ResourceChange {
                        resource: turn.resource,
                        value: terminal,
                    })?;
                }
                next.status = StepExecutionStatus::Failed;
                next.finished = observation["turn"]["finished"].as_u64();
                next.failure = Some(WorkflowFailure {
                    code: INTERRUPTED_AGENT.into(),
                    message: if checkpoint.is_some() {
                        "原执行已停止，工作区改动已保留，可以重试此步骤".into()
                    } else {
                        "原执行已停止，可以重试此步骤".into()
                    },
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
                next.status = if stopped {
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
            ReconciliationFact::AgentInputNotAdmitted { source, error } => {
                let (actual, proof, reads) = self
                    .unadmitted_workflow_input(resources)?
                    .ok_or_else(|| err("revision_conflict", "原补充输入未接纳证明已变化"))?;
                require(
                    proof.resource.id == source && json!(actual) == json!(error),
                    "原补充输入的封存冲突回执已变化",
                )?;
                commit.witness(reads.versions().iter().cloned())?;
                next.status = if stopped {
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
                next.status = if stopped {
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
                next.status = if stopped {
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
                .unwrap_or_else(|| "原执行结果已通过显式核对".into());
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
        if request.data["retry_requested"] == true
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
    fn finish_unresolved_reconciliation(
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
