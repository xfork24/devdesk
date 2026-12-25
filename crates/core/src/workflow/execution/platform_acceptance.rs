//! Accepts what the platform itself produced. A manager judges the work of others; a step
//! the platform ran has only the rules it declares, and those are read, not weighed.
//!
//! This happens right after the result is recorded. Whatever keeps it from happening then
//! leaves the step waiting for the manager, who can always accept it.
use crate::{
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_facts::FactSelection,
    workflow_resources::{WorkflowResources, version},
    *,
};

const REASON: &str = "平台执行的步骤已满足全部完成规则，由平台接纳";
/// A concurrent write only means reading once more.
const ATTEMPTS: usize = 3;

/// A step the platform ends itself, waiting with a result nobody else has to look at.
fn decidable(root: &WorkflowHeaderFacts, execution: &StepExecution) -> bool {
    let document = &root.instance.plan.document;
    !root.instance.paused
        && !root.instance.cancel_requested
        && execution.status == StepExecutionStatus::AwaitingAcceptance
        && !document
            .review_policies
            .values()
            .any(|policy| policy.review_step == execution.step)
        && document.steps.iter().any(|step| {
            step.key == execution.step
                && step.confirmation == ConfirmationPolicy::Automatic
                && match step.executor {
                    StepExecutor::Tool { .. } => true,
                    // The project's services decided it instead of an agent.
                    StepExecutor::Agent { .. } => execution.turn_id.is_none(),
                    _ => false,
                }
        })
}

impl Engine {
    /// Completes the step when an agent drives this workflow, may accept results without a
    /// person, and every rule of the step holds. A person who drives it decides alone. The
    /// result is recorded already, so a failure here is not one of the caller: the manager
    /// is offered the step and sees the reason when accepting it.
    pub(crate) fn accept_platform_result(&self, instance: &str, execution: &str) {
        for _ in 0..ATTEMPTS {
            match self.try_accept_platform_result(instance, execution) {
                Err(error) if error.retryable_conflict() => {}
                _ => return,
            }
        }
    }

    fn try_accept_platform_result(&self, instance: &str, execution: &str) -> Result<()> {
        let root = WorkflowHeaderFacts::read(self, instance)?;
        if !root
            .instance
            .steps
            .iter()
            .any(|step| step.id == execution && decidable(&root, step))
        {
            return Ok(());
        }
        let driver = one(
            self.store.as_ref(),
            "workflow_driver_root",
            &root.instance.root_instance_id,
        )?;
        let Some(manager) = driver
            .value
            .as_ref()
            .filter(|row| agent_driver(&row["data"]["mode"]))
            .and_then(|row| row["data"]["controller_id"].as_str())
        else {
            return Ok(());
        };
        let manager_id = manager;
        let manager = one(self.store.as_ref(), "governance", manager_id)?;
        let controller: WorkflowController = restored(self, &manager)?.decode()?;
        if controller.policy.permits("accept").is_err()
            || controller.policy.human_operations.contains("accept")
        {
            return Ok(());
        }
        let resources = root.step(self, execution)?;
        let coverage = self.segment_coverage(
            &root,
            driver.value.as_ref().unwrap(),
            manager_id,
            controller.epoch,
        )?;
        if coverage
            .value
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|nodes| nodes.contains(&json!(resources.execution.node_id)))
        {
            return Ok(());
        }
        let ready = self.native_step_readiness(&root, &resources)?;
        if ready["actions"]["accept"]["allowed"] != true || ready["completion_satisfied"] != true {
            return Ok(());
        }
        self.commit_platform_acceptance(
            &root,
            &resources,
            [version(&driver), version(&manager), version(&coverage)],
        )
    }

    fn commit_platform_acceptance(
        &self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        authority: [concurrency::ResourceVersion; 3],
    ) -> Result<()> {
        let execution = &resources.execution;
        let command = Command {
            command_id: format!(
                "platform-accept:{}:{}",
                execution.id, resources.step.revision
            ),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({"execution_id":execution.id,"input_digest":execution.input_digest,
                "outputs":execution.outputs}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: root.record.id.clone(),
            },
            Some(root.instance.project_id.clone()),
        );
        let mut commit = WorkflowCommit::new(self, "runtime.workflow.accept", &command, &context)?;
        commit.witness([version(&root.header)])?;
        commit.witness(authority)?;
        commit.witness(resources.reads.versions().iter().cloned())?;
        commit.require_no_change(&root.record.id)?;
        let definition = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|step| step.key == execution.step)
            .ok_or_else(|| err("storage", "原步骤定义缺失"))?;
        let mut selected = FactSelection::default();
        selected.rule(&definition.completion);
        selected.approval(&definition.key);
        let facts = resources.selected_facts(self.store.as_ref(), &selected)?;
        commit.witness(facts.reads.versions().iter().cloned())?;
        let (next, decision) =
            self.accept_result(&mut commit, root, resources, &facts.facts, REASON)?;
        let fingerprint = configuration_hash(&("workflow-platform-accept/v1", &command));
        commit.finish(&fingerprint, json!({"id":next.id,"decision_id":decision}))?;
        Ok(())
    }
}
