//! A dispatch that finds every slot taken waits here instead of failing. The
//! entry keeps the caller's own decision, and the platform starts the step with
//! it as soon as a slot is free. Whoever asked has nothing to repeat.
use crate::{
    concurrency::*,
    governance::record,
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::{WorkflowResources, version},
    *,
};

const QUEUE: &str = "workflow_dispatch_queue";
const WAITING: &str = "waiting";
const CLOSED: &str = "closed";
const METHOD: &str = "runtime.workflow.dispatch.queued";

/// Whether a refusal only means that the step's turn has not come.
pub(crate) fn queues(error: &Error) -> bool {
    matches!(error.code.as_str(), "capacity" | "foreach_capacity")
}

impl WorkflowCommit<'_> {
    /// The caller has authorized the command and holds the refusal of `queues`.
    pub(crate) fn queue_dispatch(
        mut self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        reason: &str,
        fingerprint: &str,
    ) -> Result<Value> {
        let execution = &resources.execution;
        let id = format!("workflow-dispatch-queue:{}", execution.id);
        self.witness([version(&root.header)])?;
        self.witness(resources.reads.versions().iter().cloned())?;
        let result = json!({"id":root.record.id,"status":"queued","execution":execution,
            "plan_revision_id":root.instance.active_plan_revision_id,
            "control_version":root.instance.control_version,
            "message":"并发额度已满，此步骤已排队，有空位时平台自动启动，不需要再次分派"});
        let existing = one(self.engine.store.as_ref(), "governance", &id)?;
        let same_flow = |data: &Value| {
            data["plan_revision_id"] == root.instance.active_plan_revision_id
                && data["control_version"] == root.instance.control_version
        };
        if let Some(row) = &existing.value
            && row["data"]["status"] == WAITING
            && same_flow(&row["data"])
        {
            self.witness([version(&existing)])?;
            return self.finish(fingerprint, result);
        }
        let decision = self.decision(root, Some(execution), "dispatch", reason)?;
        let data = json!({"status":WAITING,"instance_id":root.record.id,
            "execution_id":execution.id,"decision_id":decision,"reason":reason,
            "plan_revision_id":root.instance.active_plan_revision_id,
            "control_version":root.instance.control_version,"queued_at":now()});
        if existing.value.is_some() {
            let row = restored(self.engine, &existing)?;
            self.replace_record(&existing, row, data)?;
        } else {
            let mut row = record(
                QUEUE,
                execution.id.clone(),
                resources.record.scope.clone(),
                "等待并发空位".into(),
                1,
                None,
                data,
                false,
            );
            row.id = id;
            self.insert_record(&row)?;
        }
        self.finish(fingerprint, result)
    }
}

impl Engine {
    /// Starts what waits for a slot, longest wait first.
    pub(crate) fn drive_queued_dispatches(&self) -> Result<()> {
        let mut waiting = self
            .pending_runtime_records(QUEUE, WAITING)?
            .into_iter()
            .map(|selected| restored(self, &selected).map(|row| (selected, row)))
            .collect::<Result<Vec<_>>>()?;
        waiting.sort_by_key(|(_, row)| row.data["queued_at"].as_u64());
        for (selected, row) in waiting {
            match self.start_queued_dispatch(&selected, row) {
                Err(error) if error.retryable_conflict() => {}
                result => result?,
            }
        }
        Ok(())
    }

    fn start_queued_dispatch(
        &self,
        selected: &ResourceSnapshot,
        row: ConfigurationRecord,
    ) -> Result<()> {
        let execution = text(&row.data, "execution_id")?;
        let root = WorkflowHeaderFacts::read(self, &text(&row.data, "instance_id")?)?;
        if !root.instance.cancel_requested
            && (root.instance.paused
                || WorkflowHeaderFacts::read(self, &root.instance.root_instance_id)?
                    .instance
                    .paused)
        {
            return Ok(());
        }
        let command = Command {
            command_id: format!("{}:{}", row.id, row.revision),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({"execution_id":execution,"queue_id":row.id}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: row.id.clone(),
            },
            Some(root.instance.project_id.clone()),
        );
        let mut commit = WorkflowCommit::new(self, METHOD, &command, &context)?;
        commit.coordinator_origin = Some(json!({"kind":"runtime_coordinator",
            "authorization_id":row.id,"decision_id":row.data["decision_id"]}));
        commit.queued_decision = Some(text(&row.data, "decision_id")?);
        commit.witness([version(selected), version(&root.header)])?;
        let mut data = row.data.clone();
        data["status"] = json!(CLOSED);
        let mut finished = false;
        let still_queued = root
            .instance
            .steps
            .iter()
            .any(|step| step.id == execution && step.status == StepExecutionStatus::Queued);
        if still_queued {
            let started = (|| {
                require(
                    root.instance.active_plan_revision_id == row.data["plan_revision_id"]
                        && root.instance.control_version == row.data["control_version"],
                    "排队期间流程已变化，请从最新步骤重新分派",
                )?;
                root.active()?;
                commit.require_no_change(&root.record.id)?;
                let resources = root.step(self, &execution)?;
                commit.witness(resources.reads.versions().iter().cloned())?;
                commit.dispatch_step(&root, &resources, &text(&row.data, "reason")?)
            })();
            match started {
                Ok(step) => {
                    finished = step.status == StepExecutionStatus::AwaitingAcceptance;
                    data["dispatched"] = json!(true);
                }
                Err(error) if error.retryable_conflict() => return Err(error),
                // Its turn has not come. The entry stays, across Host restarts too.
                Err(error) if crate::workflow_recovery::retry_pending(&error) => {
                    return Ok(());
                }
                Err(error) => {
                    commit.clear_changes();
                    data["error"] = json!(error);
                }
            }
        }
        commit.replace_record(selected, row, data)?;
        let fingerprint = configuration_hash(&(METHOD, &command, version(selected)));
        commit.finish(&fingerprint, json!({"id":root.record.id}))?;
        if finished {
            self.accept_platform_result(&root.record.id, &execution);
        }
        Ok(())
    }
}
