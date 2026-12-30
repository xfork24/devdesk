//! Work was sent back that can no longer be redone, and nothing came of it.
//! The step and everything after it get their earlier executions back, with
//! the same identity, so outputs, signatures and receipts keep their meaning.
use crate::{
    concurrency::{ResourceChange, ResourceKey, ResourceVersion},
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::{WorkflowResources, version},
    *,
};
use std::collections::BTreeSet;

/// A step as it is now and the execution it had before the rework.
pub(crate) type Earlier = (WorkflowResources, StepExecution);

impl Engine {
    /// The executions to put back when retrying `resources` can only mean that,
    /// or `None`. The domain says that the work is closed; the records say that
    /// the rework produced nothing and that nothing after it has started.
    pub(crate) fn closed_rework(
        &self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<Option<Vec<Earlier>>> {
        let target = &resources.execution;
        if target.rework.is_none() || !fruitless(target) {
            return Ok(None);
        }
        let Some(reader) = &self.domain_reader else {
            return Ok(None);
        };
        if reader.rework_block_reason(self, resources)?.is_none() {
            return Ok(None);
        }
        let document = &root.instance.plan.document;
        let impacted = document.impacted_nodes(&BTreeSet::from([target.step.clone()]));
        let mut earlier = vec![];
        for step in &root.instance.steps {
            if !impacted.contains(&step.step) {
                continue;
            }
            let now = root.step(self, &step.id)?;
            if step.id != target.id && !untouched(&now.execution) {
                return Ok(None);
            }
            let Some(rework) = &now.execution.rework else {
                // It had not run before the rework either.
                continue;
            };
            let row = one(
                self.store.as_ref(),
                "workflow_history_source",
                &rework.previous_execution_id,
            )?;
            let before: StepExecution = restored(self, &row)?.decode()?;
            let same_contract = document
                .steps
                .iter()
                .find(|s| s.key == step.step)
                .is_some_and(|s| configuration_hash(s) == before.contract_digest);
            if before.id != rework.previous_execution_id
                || before.workflow_instance_id != root.record.id
                || before.step != step.step
                || !same_contract
                || (step.id == target.id && before.status != StepExecutionStatus::Completed)
            {
                return Ok(None);
            }
            earlier.push((now, before));
        }
        Ok(Some(earlier))
    }

    /// Commit what `closed_rework` found. Returns the step that was sent back.
    pub(crate) fn restore_closed_rework(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        earlier: &[Earlier],
    ) -> Result<StepExecution> {
        for (now, before) in earlier {
            require(
                !commit.execution_active(now)? && !commit.archived_execution_active(before)?,
                "步骤仍有执行中的调用，结束后才能恢复退回前的结果",
            )?;
            self.restore_execution(commit, root, now, before)?;
        }
        if root.instance.status != StepExecutionStatus::Running {
            let mut header = root.instance.as_ref().clone();
            header.status = StepExecutionStatus::Running;
            commit.header(root, &header)?;
        }
        self.reopen_native_ancestors(commit, root)?;
        earlier
            .iter()
            .find(|(now, _)| now.execution.id == resources.execution.id)
            .map(|(_, before)| before.clone())
            .ok_or_else(|| err("storage", "缺少退回前的执行记录"))
    }

    /// Put an archived execution back in place of the current one, which is
    /// archived in turn.
    pub(crate) fn restore_execution(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        now: &WorkflowResources,
        before: &StepExecution,
    ) -> Result<()> {
        let archived = one(
            self.store.as_ref(),
            "workflow_step",
            &json!([root.record.id, before.id]).to_string(),
        )?;
        require(
            archived.value.is_none() && archived.revision > 0,
            "原执行已不属于可接续的归档执行",
        )?;
        let key = ResourceKey::new("workflow_step_restore", now.step.resource.id.clone());
        let (attempts, _) = self.logical_retries(now)?;
        commit.witness(now.reads.versions().iter().cloned())?;
        commit.witness([
            version(&attempts),
            version(&archived),
            ResourceVersion {
                resource: key.clone(),
                revision: now.step.revision,
            },
        ])?;
        commit.change(ResourceChange {
            resource: key,
            value: self.store.encode_runtime_value(&json!(before))?,
        })?;
        let current = &now.execution;
        let mut history = crate::governance::record(
            "workflow_execution_history",
            current.id.clone(),
            root.record.scope.clone(),
            current.step.clone(),
            1,
            None,
            json!(current),
            true,
        );
        let started = attempts
            .value
            .as_ref()
            .is_some_and(|v| v["current_started"] == true);
        history
            .refs
            .insert("physically_started".into(), json!(started));
        history.content_hash = content_digest(&history.refs, &history.data);
        commit.new_record(history, &format!("workflow-history:{}", current.id))?;
        commit.withdraw_superseded_requests(now)
    }
}

/// It ended without a result, and nothing it did outside is still in doubt.
fn fruitless(e: &StepExecution) -> bool {
    matches!(
        e.status,
        StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
    ) && e.outputs.is_empty()
        && e.failure
            .as_ref()
            .is_none_or(|f| f.effect != ExecutionFailureEffect::Unknown)
}

fn untouched(e: &StepExecution) -> bool {
    e.status == StepExecutionStatus::Queued && e.started.is_none() && e.outputs.is_empty()
}
