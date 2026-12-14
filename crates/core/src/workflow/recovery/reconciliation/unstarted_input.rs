//! A timed-out input can be unadmitted only before sealing or provider work.
//! Missing correlation alone never proves that an external operation did not run.
use super::*;

impl Engine {
    pub(super) fn unstarted_workflow_input(
        &self,
        resources: &WorkflowResources,
    ) -> Result<Option<(ResourceVersion, ReadSet)>> {
        let execution = &resources.execution;
        let Some(session) = execution.session_id.as_deref().filter(|_| {
            execution.status == StepExecutionStatus::NeedsReconciliation
                && execution.turn_id.is_none()
                && execution.tool_call_id.is_none()
                && execution.outputs.is_empty()
                && execution
                    .failure
                    .as_ref()
                    .is_some_and(|failure| failure.code == "execution_timeout")
        }) else {
            return Ok(None);
        };
        if !resources.instance.plan.document.steps.iter().any(|step| {
            step.node_id == execution.node_id && matches!(step.executor, StepExecutor::Agent { .. })
        }) {
            return Ok(None);
        }
        // An original checkpoint can restore the same unfinished execution.
        // Keep that stronger continuation proof ahead of classifying this
        // particular supplemental input as never started.
        for extension in crate::registered_engine_extensions() {
            if extension
                .workspace_recovery_source(self, execution)?
                .is_some()
            {
                return Ok(None);
            }
        }
        let input =
            self.observed_workflow_intent(resources, "conversation.send", execution.sequence)?;
        if !input.value.as_ref().is_some_and(|raw| {
            raw["data"]["result"].is_null()
                && (raw["data"]["status"] == "prepared"
                    || (raw["data"]["status"] == "failed"
                        && raw["data"]["error"]["code"] == "blocked"))
        }) {
            return Ok(None);
        }
        // Only the frozen routing header is needed. Expanding the configured
        // task would reconstruct execution material against a later lifecycle.
        let intent = ConfigurationRecord::from_storage(input.value.as_ref().unwrap().clone())?;
        let command: Command = serde_json::from_value(intent.data["command"].clone())
            .map_err(|error| err("storage", error.to_string()))?;
        let client = format!("{}:{}", execution.id, execution.sequence);
        require(
            intent.scope == resources.record.scope
                && intent.data["configured"] == true
                && intent.data["owner_id"] == resources.instance.owner_id
                && intent.data["execution_authority"]["contract_digest"]
                    == execution.contract_digest
                && intent.data["execution_authority"]["node_id"] == execution.node_id
                && intent.data["execution_authority"]["session_id"] == session
                && command.command_id == input.resource.id
                && command.expected_revision.is_some()
                && command.target.as_deref() == Some(session)
                && command.payload["client_message_id"] == client,
            "待核对输入不属于原执行、会话或冻结合同",
        )?;
        // A worker may have fetched the intent just before timeout and
        // recorded rejection after revocation. Require the immutable observation
        // as well as the same negative seal, admission and live-worker proofs.
        let mut guards = Vec::new();
        if intent.data["status"] == "failed" {
            let id = text(&intent.data, "observation_id")?;
            let row = one(self.store.as_ref(), "governance", &id)?;
            let rejected = restored(self, &row)?;
            if rejected.r#type != "workflow_intent_observation"
                || !rejected.immutable
                || rejected.scope != intent.scope
                || rejected.definition_id != intent.id
                || rejected.data["intent_id"] != intent.id
                || rejected.data["intent_revision"]
                    .as_u64()
                    .and_then(|r| r.checked_add(1))
                    != Some(intent.revision)
                || rejected.data["original_command_id"] != command.command_id
                || rejected.data["value"]["status"] != "failed"
                || rejected.data["value"]["error"] != intent.data["error"]
            {
                return Ok(None);
            }
            guards.push(version(&row));
        }
        let seal = self.sealed_command_snapshot(&command.command_id)?;
        if seal.revision != 0 || seal.value.is_some() {
            return Ok(None);
        }
        let admitted = one(
            self.store.as_ref(),
            "conversation_client",
            &json!([session, client]).to_string(),
        )?;
        let turn = one(
            self.store.as_ref(),
            "turn",
            &crate::material_commands::stable_object_id(
                self.store.as_ref(),
                &command.command_id,
                "conversation-turn",
            )?,
        )?;
        if admitted.revision != 0
            || admitted.value.is_some()
            || turn.revision != 0
            || turn.value.is_some()
        {
            return Ok(None);
        }
        let workers = one(self.store.as_ref(), "session_live_workers", session)?;
        let state = one(self.store.as_ref(), "session_input_state", session)?;
        let calls = one(self.store.as_ref(), "step_platform_calls", &execution.id)?;
        let stop = one(self.store.as_ref(), "workflow_stop_source", &execution.id)?;
        if !workers
            .value
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
            || !state
                .value
                .as_ref()
                .is_some_and(|state| state["active"] == false)
            || !calls
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
            || stop.value.is_none()
        {
            return Ok(None);
        }
        let stopped = restored(self, &stop)?;
        require(
            matches!(
                stopped.r#type.as_str(),
                "workflow_stop" | "workflow_stop_reassertion"
            ) && stopped.immutable
                && stopped.definition_id == execution.id
                && stopped.scope == resources.record.scope,
            "待核对输入缺少原执行的停止资格",
        )?;
        let proof = version(&input);
        guards.extend([
            proof.clone(),
            version(&resources.step),
            version(&seal),
            version(&admitted),
            version(&turn),
            version(&workers),
            version(&state),
            version(&calls),
            version(&stop),
        ]);
        Ok(Some((proof, ReadSet::new(guards)?)))
    }
}
