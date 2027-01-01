use super::*;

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
        let mut unapplied = None;
        for ext in crate::registered_engine_extensions() {
            if let Some(found) = ext.unapplied_conversation_start(self, tid)? {
                unapplied = Some(found);
                break;
            }
        }
        let Some((error, source, proof)) = unapplied else {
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
            StepExecutor::Tool { .. } => "workflow.tool.execute",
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

        // Admission consumes the grant atomically with the call. A failed intent
        // alone (or a particular error code) cannot prove absence of side effects.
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
            || !original_preparation(&grant.data, &command, &resources.record.id, &execution.id)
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
            &crate::workflow_recovery::repair_attempt_id(next),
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
            let mut cp = None;
            for ext in crate::registered_engine_extensions() {
                if let Some(found) = ext.on_turn_completed_checkpoint(self, &session, turn_id)? {
                    cp = Some(found);
                    break;
                }
            }
            let Some((checkpoint, reads)) = cp else {
                return Ok(None);
            };
            let writers = one(
                self.store.as_ref(),
                "conversation_writers",
                &resources.instance.project_id,
            )?;
            commit.witness(reads.versions().iter().cloned())?;
            commit.witness([version(&writers)])?;
            let target_path = crate::registered_engine_extensions()
                .iter()
                .find_map(|ext| ext.workspace_view_path(&checkpoint.data["view"]))
                .or_else(|| {
                    checkpoint.data["view"]["workspace_path"]
                        .as_str()
                        .map(str::to_owned)
                });
            let in_scope = crate::registered_engine_extensions()
                .iter()
                .any(|ext| ext.checkpoint_within_scope(&checkpoint.data));
            if !in_scope
                || target_path.as_deref().is_none_or(|path| {
                    !writers
                        .value
                        .as_ref()
                        .and_then(Value::as_array)
                        .is_some_and(|writers| {
                            writers
                                .iter()
                                .all(|writer| writer["workspace_path"] != path)
                        })
                })
            {
                return Ok(None);
            }
            if reads.require(&ResourceKey::new("governance", &checkpoint.id))? == 0 {
                commit.insert_record(&checkpoint)?;
            }
            for ext in crate::registered_engine_extensions() {
                ext.record_output_repair_wait(
                    commit,
                    resources,
                    previous_turn,
                    old_finish,
                    submitted,
                )?;
            }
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

    /// A failed turn whose executor stopped before it could change anything is a plain failure:
    /// one retry is enough, and nobody has to find out first what it did.
    pub(crate) fn settle_failed_agent_turn(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        next: &mut StepExecution,
        observed: &Value,
    ) -> Result<bool> {
        let Some(session) = next.session_id.as_deref() else {
            return Ok(false);
        };
        let selected = one(self.store.as_ref(), "session", session)?;
        let Some(raw) = &selected.value else {
            return Ok(false);
        };
        let session: Session = serde_json::from_value(self.store.restore_runtime_value(raw)?)
            .map_err(|e| err("storage", e.to_string()))?;
        if !is_original_agent_turn(resources, observed)
            || !stopped_agent_failure_without_effect(&session, observed)
            || commit.execution_active(resources)?
        {
            return Ok(false);
        }
        commit.witness([version(&selected)])?;
        record_stopped_agent_failure(next, &observed["turn"], false)?;
        Ok(true)
    }

    /// A turn was cut off and its flow cancelled before anybody asked how the turn ended.
    /// Nobody asks any more then. An Agent that could start over without a person left
    /// nothing outside the flow, so its step ends with the flow.
    pub(crate) fn settle_cut_off_agent(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        next: &mut StepExecution,
    ) -> Result<bool> {
        let (Some(session), Some(turn)) = (next.session_id.as_deref(), next.turn_id.as_deref())
        else {
            return Ok(false);
        };
        let read = |kind, id| one(self.store.as_ref(), kind, id);
        let checking = read("workflow_reconciliation_active", &next.id)?;
        let observed = read("workflow_turn_observation", turn)?;
        let selected = read("session", session)?;
        let calls = read("step_platform_calls", &next.id)?;
        let made = read("step_platform_effects", &next.id)?;
        let reason = read("turn_status_reason", turn)?;
        let (None, Some(value), Some(raw)) = (&checking.value, &observed.value, &selected.value)
        else {
            return Ok(false);
        };
        let session: Session = serde_json::from_value(self.store.restore_runtime_value(raw)?)
            .map_err(|e| err("storage", e.to_string()))?;
        // A start that broke for a reason of its own has to prove itself what it did.
        let ended = value["turn"]["consumed"] == true
            || end_of_turn(reason.value.as_ref()).is_some_and(|why| why.ends_with(HOST_ENDED));
        if !ended
            || !is_original_agent_turn(resources, value)
            || !stopped_agent_may_start_over(&session, value, &calls, &made)
            || commit.execution_active(resources)?
        {
            return Ok(false);
        }
        commit.witness([&checking, &observed, &selected, &calls, &made, &reason].map(version))?;
        next.status = StepExecutionStatus::Cancelled;
        next.finished = Some(now());
        next.reason = "流程已取消。这一步的原执行已停止，没有留下外部操作".into();
        next.failure = Some(WorkflowFailure {
            code: INTERRUPTED_AGENT.into(),
            message: next.reason.clone(),
            source_ref: turn.into(),
            kind: ExecutionFailureKind::Technical,
            effect: ExecutionFailureEffect::NotApplied,
        });
        if let Some(context) = next.runtime_context.as_object_mut() {
            context.remove("reconciliation_request_id");
        }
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
}
