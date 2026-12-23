//! Work a model provider refused, held by the Host until the provider accepts it again.
//! A step keeps its execution and a manager its record: nothing failed, so no retry,
//! rework or time budget is spent. Pause, cancel and takeover always win over a wake-up.
use crate::{
    concurrency::ResourceChange,
    platform_facts::{one, restored},
    work_owners::WorkOwnerFacts,
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::{WorkflowResources, version},
    *,
};

/// The run state of a manager that waits for its provider.
pub(crate) const CONTROLLER_WAIT: &str = "rate_limited";
/// The run state of a manager whose successor the platform starts at `resume_at`.
pub(crate) const CONTROLLER_RESTART: &str = "timeout_recovery";

/// The command id of one runtime operation of a step. An execution that was sent again
/// after a provider wait opens a new session under the same execution id.
pub fn step_operation(execution: &StepExecution, method: &str, sequence: u64) -> String {
    let resumes = execution
        .provider_wait
        .as_ref()
        .map_or(0, |wait| wait.resumes);
    let key = if resumes == 0 {
        configuration_hash(&(execution.id.as_str(), sequence, method))
    } else {
        configuration_hash(&(execution.id.as_str(), sequence, method, resumes))
    };
    format!("workflow:{key}")
}

/// What a person or a manager reads about a wait.
pub fn provider_wait_view(wait: &ProviderWait) -> Value {
    json!({"kind":wait.limit.kind,"provider":wait.limit.scope.provider,"model":wait.limit.scope.model,
        "since":wait.since,"wake_at":wait.wake_at,"reset_stated":wait.limit.resets_at.is_some(),
        "attempts":wait.attempts,"reason":wait.reason()})
}

fn waiting(wait: &Option<ProviderWait>) -> Option<&ProviderWait> {
    wait.as_ref().filter(|wait| wait.waiting())
}

/// The wait of one step, or none when it is not held.
pub fn step_provider_wait(execution: &StepExecution) -> Option<&ProviderWait> {
    waiting(&execution.provider_wait)
}
/// The wait of one manager, or none when it is not held.
pub fn controller_provider_wait(controller: &WorkflowController) -> Option<&ProviderWait> {
    waiting(&controller.provider_wait).filter(|_| controller.status == "active")
}

/// A wait on the provider inside one workflow root, or in the planning before it.
pub struct ProviderWaitEntry {
    /// The step's instance and execution, or none for the manager itself.
    pub step: Option<(Id, StepExecution)>,
    pub controller_id: Option<Id>,
    pub wait: ProviderWait,
}

impl WorkflowCommit<'_> {
    fn close_provider_wait_interval(&mut self, execution: &StepExecution) -> Result<()> {
        let (reads, changes) = self.engine.resume_native_workflow_wait(execution)?;
        self.witness(reads.versions().iter().cloned())?;
        for change in changes {
            self.change(change)?;
        }
        Ok(())
    }

    /// Holds `next` when its provider refused or dropped it and sending it again repeats
    /// nothing: it was refused before any output, or the stopped Agent only made calls that
    /// read or are answered by their receipt. Files it changed in its own workspace are kept
    /// for the resent step. Returns false for every other failure, which keeps its ordinary
    /// handling.
    pub(crate) fn hold_for_provider(
        &mut self,
        resources: &WorkflowResources,
        next: &mut StepExecution,
        failure: &Value,
    ) -> Result<bool> {
        let Some(limit) = serde_json::from_value::<Error>(failure.clone())
            .ok()
            .and_then(|error| error.provider_limit)
            .filter(|limit| limit.waitable())
        else {
            return Ok(false);
        };
        if !limit.holds_work() && self.has_unknown_call(&next.id)? {
            return Ok(false);
        }
        if self.execution_active(resources)? {
            // The refused worker is still being stopped; the next observation holds it.
            return Ok(true);
        }
        let mut kept = None;
        if !limit.holds_work() {
            match self.repeatable_interruption(resources)? {
                Some(checkpoint) => kept = checkpoint,
                None => return Ok(false),
            }
            if let Some(turn) = &next.turn_id {
                self.settle_stopped_turn(turn)?;
            }
        }
        let at = now();
        let mut wait = ProviderWait::begin(
            next.provider_wait.as_ref(),
            *limit,
            next.turn_id.clone(),
            at,
            &next.id,
        );
        if kept.is_some() {
            wait.checkpoint_id = kept;
        }
        self.engine
            .provider_gate
            .refused(&wait.limit.key(), wait.wake_at, at);
        next.reason = wait.reason();
        next.provider_wait = Some(wait);
        next.failure = None;
        self.engine
            .start_native_workflow_wait(self, resources, at, "provider_limit")?;
        Ok(true)
    }

    /// Whether the step made a call whose outcome has to be looked up before anything else.
    fn has_unknown_call(&mut self, execution: &str) -> Result<bool> {
        let store = self.engine.store.as_ref();
        let calls = one(store, "step_platform_calls", execution)?;
        self.witness([version(&calls)])?;
        let calls = calls.value.as_ref().and_then(Value::as_array);
        Ok(calls.is_some_and(|calls| {
            calls
                .iter()
                .any(|call| call["data"]["status"] == "needs_reconciliation")
        }))
    }

    /// Closes a turn whose worker is proved stopped, so that nobody waits for its result.
    pub(crate) fn settle_stopped_turn(&mut self, turn: &str) -> Result<()> {
        let turn = one(self.engine.store.as_ref(), "turn", turn)?;
        self.witness([version(&turn)])?;
        let mut terminal = turn.value.ok_or_else(|| err("not_found", "原轮次缺失"))?;
        if terminal["status"] != "needs_reconciliation" {
            return Ok(());
        }
        terminal["status"] = json!("cancelled");
        if terminal["finished"].is_null() {
            terminal["finished"] = json!(now());
        }
        terminal["cancel_requested"] = json!(true);
        terminal["revision"] = json!(turn.revision + 1);
        self.change(ResourceChange {
            resource: turn.resource,
            value: terminal,
        })
    }

    /// Whether the stopped Agent may be sent again by the Host alone, and what a writing step
    /// left in its workspace. `None` means somebody has to look at it first.
    fn repeatable_interruption(
        &mut self,
        resources: &WorkflowResources,
    ) -> Result<Option<Option<Id>>> {
        let execution = &resources.execution;
        let (Some(session), Some(turn)) = (&execution.session_id, &execution.turn_id) else {
            return Ok(None);
        };
        if !self
            .engine
            .unresolved_agent_may_start_over(self, resources)?
        {
            return Ok(None);
        }
        let selected = one(self.engine.store.as_ref(), "session", session)?;
        self.witness([version(&selected)])?;
        let session = selected
            .value
            .as_ref()
            .ok_or_else(|| err("not_found", "原会话缺失"))?;
        let session: Session =
            serde_json::from_value(self.engine.store.restore_runtime_value(session)?)
                .map_err(|error| err("storage", error.to_string()))?;
        // The Host cannot tell what a connected external tool did.
        let external = session
            .runtime_binding
            .as_ref()
            .and_then(|binding| binding.agent_configuration.as_ref())
            .and_then(|agent| agent.integration_lock.as_ref())
            .is_none_or(|lock| !lock.tools.is_empty());
        if external {
            return Ok(None);
        }
        let plan = &resources.instance.plan.document;
        let may_write = plan.steps.iter().any(|step| {
            step.node_id == execution.node_id && !step.access.writable_paths.is_empty()
        });
        let observed = one(
            self.engine.store.as_ref(),
            "workflow_turn_observation",
            turn,
        )?;
        self.witness([version(&observed)])?;
        let mounted = observed
            .value
            .is_none_or(|row| row["turn"]["session_has_workspace"] != false);
        if !may_write || !mounted {
            return Ok(Some(None));
        }
        for extension in crate::registered_engine_extensions() {
            match extension.preserve_interrupted_workspace(self, resources, &session, turn) {
                Ok(None) => {}
                Ok(kept) => return Ok(Some(kept)),
                // The files cannot be carried over as they are; that needs a decision.
                Err(error)
                    if matches!(
                        error.code.as_str(),
                        "workspace_recovery_required" | "blocked" | "git"
                    ) =>
                {
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }

    /// Sends a held step again under the same execution, in a new session. The caller has
    /// decided that the provider may be tried; `next` still has to be committed.
    pub(crate) fn resend_after_provider_wait(
        &mut self,
        resources: &WorkflowResources,
        next: &mut StepExecution,
    ) -> Result<()> {
        let wait = step_provider_wait(next)
            .cloned()
            .ok_or_else(|| err("blocked", "步骤没有等待中的模型服务额度"))?;
        let agent = next
            .agent_revision_id
            .clone()
            .ok_or_else(|| err("storage", "等待额度的步骤缺少原 Agent"))?;
        self.close_provider_wait_interval(&resources.execution)?;
        if let Some(budget) = next.time_budget.as_mut() {
            budget.started_at = budget
                .started_at
                .saturating_add(now().saturating_sub(wait.since));
        }
        next.provider_wait = Some(wait.resumed());
        next.session_id = None;
        next.turn_id = None;
        next.reason = "模型服务额度等待结束，正在重试原执行".into();
        let owner = WorkOwnerFacts::read(self.engine.store.as_ref(), &resources.instance.owner_id)?;
        self.witness(owner.read_set.versions().iter().cloned())?;
        self.runtime_intent(
            resources,
            next,
            "session.open",
            &resources.instance.owner_id,
            Some(owner.owner.revision),
            json!({"agent":agent,"work_type":"workflow","configured_execution_id":next.id,
                "step_session_id":next.step_session_id,"session_round":next.session_round}),
        )?;
        Ok(())
    }

    /// Ends a wait without sending anything, for a caller that replaces the model or the
    /// step. The step becomes a failure that is always safe to retry.
    pub fn cancel_provider_wait(
        &mut self,
        resources: &WorkflowResources,
        next: &mut StepExecution,
        reason: &str,
    ) -> Result<()> {
        let wait = step_provider_wait(next)
            .cloned()
            .ok_or_else(|| err("blocked", "步骤没有等待中的模型服务额度"))?;
        self.close_provider_wait_interval(&resources.execution)?;
        let turn = wait.turn_id.unwrap_or_else(|| next.id.clone());
        next.provider_wait = None;
        next.status = StepExecutionStatus::Failed;
        next.finished = Some(now());
        next.reason = reason.into();
        next.failure = Some(if wait.limit.holds_work() {
            let error = wait.limit.error(reason);
            WorkflowFailure::from_error(&error, turn, ExecutionFailureKind::Technical)
        } else {
            // Cut off midway: a retry goes on from the files that were kept.
            WorkflowFailure {
                code: super::reconciliation::INTERRUPTED_AGENT.into(),
                message: reason.into(),
                source_ref: wait.checkpoint_id.unwrap_or(turn),
                kind: ExecutionFailureKind::Technical,
                effect: ExecutionFailureEffect::Applied,
            }
        });
        Ok(())
    }
}

/// Puts a manager into the wait. Its status stays `active`: messages queue up for it and
/// takeover works as usual.
pub(crate) fn hold_controller(
    engine: &Engine,
    controller: &mut WorkflowController,
    id: &str,
    limit: ProviderLimit,
    turn: Option<Id>,
) {
    let at = now();
    let wait = ProviderWait::begin(controller.provider_wait.as_ref(), limit, turn, at, id);
    engine
        .provider_gate
        .refused(&wait.limit.key(), wait.wake_at, at);
    controller.run_state = CONTROLLER_WAIT.into();
    controller.resume_at = Some(wait.wake_at);
    controller.reason = wait.reason();
    if let Some(planning) = controller.planning.as_mut() {
        planning["expires_at"] = json!(wait.wake_at + controller.policy.timeout_seconds * 3000);
    }
    controller.provider_wait = Some(wait);
}

/// Ends a manager's wait, or its pending restart, without waking it.
pub(crate) fn release_controller(controller: &mut WorkflowController) {
    controller.provider_wait = None;
    controller.resume_at = None;
    if matches!(
        controller.run_state.as_str(),
        CONTROLLER_WAIT | CONTROLLER_RESTART
    ) {
        controller.run_state = "runnable".into();
    }
}

impl Engine {
    /// Resends a held step once its limit may have lifted and nobody stopped it.
    pub(crate) fn drive_step_provider_wait(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<Option<StepExecution>> {
        let at = now();
        let Some(wait) = step_provider_wait(&resources.execution).filter(|wait| wait.due(at))
        else {
            return Ok(None);
        };
        let held = crate::workflow_resources::live_workflow_chain(
            self.store.as_ref(),
            &root.record.id,
            &resources.execution.id,
            StepExecutionStatus::Running,
        )
        .map(|_| ())
        .and_then(|()| commit.require_no_change(&root.record.id));
        match held {
            Err(error) if matches!(error.code.as_str(), "blocked" | "change_pending") => {
                return Ok(None);
            }
            other => other?,
        }
        if !self
            .provider_gate
            .admit(&wait.limit.key(), &resources.execution.id, at)
        {
            return Ok(None);
        }
        let mut next = resources.execution.clone();
        commit.resend_after_provider_wait(resources, &mut next)?;
        Ok(Some(next))
    }

    /// The supplement of the turn the provider refused, so a resent step gets the same
    /// input it was about to work on.
    pub(crate) fn refused_supplement(&self, wait: &ProviderWait) -> Result<Option<String>> {
        let Some(turn) = &wait.turn_id else {
            return Ok(None);
        };
        Ok(self.store.execution_task_detail(turn)?.and_then(|task| {
            task["task"]["task"]["supplemental_input"]
                .as_str()
                .map(str::to_owned)
        }))
    }

    /// Everything of one root that waits for a model provider now: held steps in every
    /// member workflow, and the manager.
    pub fn provider_waits(&self, root: &str) -> Result<Vec<ProviderWaitEntry>> {
        let mut found = Vec::new();
        let driver = one(self.store.as_ref(), "workflow_driver_root", root)?;
        if let Some(id) = driver
            .value
            .as_ref()
            .filter(|row| agent_driver(&row["data"]["mode"]))
            .and_then(|row| row["data"]["controller_id"].as_str())
        {
            let row = one(self.store.as_ref(), "governance", id)?;
            let controller: WorkflowController = restored(self, &row)?.decode()?;
            if let Some(wait) = controller_provider_wait(&controller) {
                found.push(ProviderWaitEntry {
                    step: None,
                    controller_id: Some(id.into()),
                    wait: wait.clone(),
                });
            }
        }
        let mut cursor = String::new();
        loop {
            let page = self.native_workflow_members(root, &cursor)?;
            let Some(last) = page.last() else { break };
            cursor = last.clone();
            for id in page {
                let member = WorkflowHeaderFacts::read(self, &id)?;
                for step in &member.instance.steps {
                    if let Some(wait) = step_provider_wait(step) {
                        found.push(ProviderWaitEntry {
                            step: Some((id.clone(), step.clone())),
                            controller_id: None,
                            wait: wait.clone(),
                        });
                    }
                }
            }
        }
        Ok(found)
    }

    /// The wait of the manager that is still planning a root for `owner`.
    pub fn planning_provider_wait(&self, owner: &str) -> Result<Option<ProviderWait>> {
        let selected = one(
            self.store.as_ref(),
            "controller_owner_source",
            &json!([owner, false]).to_string(),
        )?;
        if selected.value.is_none() {
            return Ok(None);
        }
        let controller: WorkflowController = restored(self, &selected)?.decode()?;
        Ok(controller_provider_wait(&controller)
            .filter(|_| controller.planning.is_some() && controller.root_instance_id.is_none())
            .cloned())
    }

    /// Ends one step's wait and leaves it as an effect-free failure, ready to be retried
    /// with another model. Held work is never resent by this.
    pub fn cancel_step_provider_wait(
        &self,
        instance: &str,
        execution: &str,
        context: &InvocationContext,
        reason: &str,
    ) -> Result<()> {
        let root = WorkflowHeaderFacts::read(self, instance)?;
        let resources = root.step(self, execution)?;
        let command = Command {
            command_id: format!(
                "provider-wait-cancel:{execution}:{}",
                resources.step.revision
            ),
            target: Some(instance.into()),
            expected_revision: Some(root.record.revision),
            payload: json!({"execution_id":execution,"reason":reason}),
        };
        let mut commit =
            WorkflowCommit::new(self, "workflow.provider_wait.cancel", &command, context)?;
        commit.authorize(&root)?;
        commit.witness([version(&root.header)])?;
        let mut next = resources.execution.clone();
        commit.cancel_provider_wait(&resources, &mut next, reason)?;
        commit.step(&resources, &mut next)?;
        commit.finish(&configuration_hash(&command), json!({"id":execution}))?;
        Ok(())
    }
}
