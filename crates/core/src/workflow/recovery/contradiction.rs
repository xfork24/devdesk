//! A review that passed is an opinion. A machine that ran and failed, or another role's
//! check whose own verdict is negative, is evidence against it. Either lets the manager
//! send the producer back within the rework budget, without an invented signature or a
//! rewritten review.
use crate::{
    platform_facts::one,
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_facts::FactSelection,
    workflow_resources::{WorkflowResources, version},
    *,
};
use std::collections::BTreeSet;

/// What contradicts an accepted review, and the steps whose work it speaks about.
pub(crate) struct Contradiction {
    pub evidence: Value,
    pub producers: Vec<Value>,
    /// The manager has to cite this check; a machine receipt speaks for itself.
    pub cited_as: Vec<Id>,
}

/// A verification tool that ran against the work and found it wrong. An environment that
/// could not run it proves nothing about the work.
fn machine_failure(instance: &ConfiguredWorkflowInstance, checker: &StepExecution) -> bool {
    let (Some(failure), Some(StepExecutor::Tool { tool_ref, .. })) = (
        &checker.failure,
        instance
            .plan
            .document
            .steps
            .iter()
            .find(|step| step.key == checker.step)
            .map(|step| &step.executor),
    ) else {
        return false;
    };
    checker.status == StepExecutionStatus::Failed
        && (crate::names_upstream_defect(&failure.code)
            // The verifier calls a rejected assertion business and a broken runtime technical.
            || (failure.kind == ExecutionFailureKind::Business
                && instance
                    .plan
                    .definitions
                    .get(tool_ref)
                    .and_then(|tool| {
                        crate::handler_registry::stored_definition_semantics(&tool.data)
                    })
                    .is_some_and(|semantics| semantics.reports_external_verification_failure)))
}

impl Engine {
    /// Whether `checker` speaks against a review this plan already accepted.
    pub(crate) fn review_contradiction(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        checker: &WorkflowResources,
    ) -> Result<Option<Contradiction>> {
        let instance = &root.instance;
        let document = &instance.plan.document;
        let execution = &checker.execution;
        let step = |key: &str| document.steps.iter().find(|step| step.key == key);
        let Some(definition) = step(&execution.step) else {
            return Ok(None);
        };
        let reviews = |key: &str| {
            document
                .review_policies
                .values()
                .any(|policy| policy.review_step == key)
        };
        // A delivered review rejects the work by its own policy. One that stopped without a
        // report has no such verdict, and what it told its manager stands as a recheck.
        if reviews(&execution.step) && execution.status != StepExecutionStatus::Failed {
            return Ok(None);
        }
        // The role of a child workflow reads the same accepted plan. When it stops and says
        // what is missing, its report is about that plan as well as about its own task.
        let child = self.child_report(commit, checker, definition)?;
        let judged = child.as_ref().unwrap_or(execution);
        let before = document.ancestors(definition);
        let accepted = instance
            .steps
            .iter()
            .filter(|review| {
                review.status == StepExecutionStatus::Completed
                    && review.finished <= judged.finished
                    && reviews(&review.step)
                    && before.contains(review.step.as_str())
            })
            .filter_map(|review| Some((review, document.ancestors(step(&review.step)?))))
            .collect::<Vec<_>>();
        let Some((review, _)) = accepted.iter().max_by_key(|(review, _)| review.finished) else {
            return Ok(None);
        };
        let machine = machine_failure(instance, execution);
        if !machine
            && child.is_none()
            && !self.negative_recheck(commit, root, checker, definition)?
        {
            return Ok(None);
        }
        let checker_role = document.role(definition);
        let producers = instance
            .steps
            .iter()
            .filter(|producer| {
                producer.status == StepExecutionStatus::Completed
                    && !reviews(&producer.step)
                    && accepted
                        .iter()
                        .any(|(_, reviewed)| reviewed.contains(producer.step.as_str()))
                    && step(&producer.step).is_some_and(|producer| {
                        matches!(producer.executor, StepExecutor::Agent { .. })
                            && (machine || document.role(producer) != checker_role)
                    })
            })
            .map(|producer| json!({"step":producer.step,"execution_id":producer.id}))
            .collect::<Vec<_>>();
        if producers.is_empty() {
            return Ok(None);
        }
        let mut cited_as = vec![];
        if !machine {
            cited_as.push(judged.id.clone());
            cited_as.extend(judged.outputs.values().cloned());
        }
        Ok(Some(Contradiction {
            evidence: json!({"kind":if machine {"machine_failure"} else {"independent_recheck"},
                "step":judged.step,"execution_id":judged.id,"outputs":judged.outputs,
                "child_of":child.as_ref().map(|_| &execution.step),
                "code":judged.failure.as_ref().map(|failure| &failure.code),
                "message":judged.failure.as_ref().map_or(&judged.reason, |failure| &failure.message),
                "source_ref":judged.failure.as_ref().map(|failure| &failure.source_ref),
                "accepted_review":{"step":review.step,"execution_id":review.id,"outputs":review.outputs}}),
            producers,
            cited_as,
        }))
    }

    /// The latest role of a child workflow that stopped and reported to its manager.
    fn child_report(
        &self,
        commit: &mut WorkflowCommit<'_>,
        checker: &WorkflowResources,
        definition: &StepDefinition,
    ) -> Result<Option<StepExecution>> {
        if !matches!(definition.executor, StepExecutor::Workflow { .. })
            || !matches!(
                checker.execution.status,
                StepExecutionStatus::Running | StepExecutionStatus::Failed
            )
        {
            return Ok(None);
        }
        let group = one(
            self.store.as_ref(),
            "workflow_children_source",
            &checker.execution.id,
        )?;
        commit.witness([version(&group)])?;
        let mut latest: Option<StepExecution> = None;
        for id in group
            .value
            .as_ref()
            .and_then(|row| row["data"]["children"].as_array())
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let child = WorkflowHeaderFacts::read(self, id)?;
            commit.witness([version(&child.header)])?;
            for step in &child.instance.steps {
                if step.status == StepExecutionStatus::Failed
                    && step
                        .failure
                        .as_ref()
                        .is_some_and(|failure| failure.code == "needs_manager")
                    && latest
                        .as_ref()
                        .is_none_or(|earlier| earlier.finished < step.finished)
                {
                    latest = Some(step.clone());
                }
            }
        }
        Ok(latest)
    }

    /// The same finding outside a commit, for the list of what the manager may do.
    pub(crate) fn child_contradiction(
        &self,
        root: &WorkflowHeaderFacts,
        checker: &WorkflowResources,
    ) -> Result<Option<Contradiction>> {
        let command = Command {
            command_id: "readiness-only".into(),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: root.record.id.clone(),
            },
            Some(root.instance.project_id.clone()),
        );
        let mut selected =
            WorkflowCommit::new(self, "query.workflow.readiness", &command, &context)?;
        self.review_contradiction(&mut selected, root, checker)
    }

    /// Another role's finished check whose own completion rule rejects the work, or which
    /// stopped and reported the defect to its manager.
    fn negative_recheck(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        checker: &WorkflowResources,
        definition: &StepDefinition,
    ) -> Result<bool> {
        let execution = &checker.execution;
        if !matches!(definition.executor, StepExecutor::Agent { .. }) {
            return Ok(false);
        }
        if execution.status == StepExecutionStatus::Failed {
            return Ok(execution
                .failure
                .as_ref()
                .is_some_and(|failure| failure.code == "needs_manager"));
        }
        if !matches!(
            execution.status,
            StepExecutionStatus::AwaitingAcceptance | StepExecutionStatus::WaitingConfirmation
        ) {
            return Ok(false);
        }
        let mut selection = FactSelection::default();
        selection.rule(&definition.completion);
        let facts = checker.selected_facts(self.store.as_ref(), &selection)?;
        commit.witness(facts.reads.versions().iter().cloned())?;
        Ok(!commit.rule(
            &root.instance,
            &definition.node_id,
            &definition.completion,
            &facts.facts,
        )?)
    }

    /// The evidence behind a manager's rework of `producer` when its review had passed.
    pub(crate) fn contradicting_evidence(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        producer: &StepExecution,
        impacted: &BTreeSet<String>,
        reason: &str,
    ) -> Result<Option<Value>> {
        for checker in &root.instance.steps {
            if checker.id == producer.id || !impacted.contains(&checker.step) {
                continue;
            }
            let resources = root.step(self, &checker.id)?;
            let Some(found) = self.review_contradiction(commit, root, &resources)? else {
                continue;
            };
            let speaks = found
                .producers
                .iter()
                .any(|item| item["execution_id"] == producer.id);
            let cited = found.cited_as.is_empty()
                || found.cited_as.iter().any(|id| reason.contains(id.as_str()));
            if speaks && cited {
                commit.witness(resources.reads.versions().iter().cloned())?;
                return Ok(Some(found.evidence));
            }
        }
        Ok(None)
    }
}

/// What a producer sent back starts from, and what its change will be measured by.
pub(crate) fn rework_scope(
    instance: &ConfiguredWorkflowInstance,
    impacted: &BTreeSet<String>,
    producer: &str,
    outputs: &std::collections::BTreeMap<String, Id>,
) -> Value {
    let names = |affected: bool| {
        instance
            .steps
            .iter()
            .filter(|step| {
                step.step != producer
                    && impacted.contains(&step.step) == affected
                    && (affected || step.status == StepExecutionStatus::Completed)
            })
            .map(|step| step.step.as_str())
            .collect::<Vec<_>>()
    };
    json!({"start_from":outputs,"affected_checks":names(true),"kept_steps":names(false),
        "instructions":"从 start_from 的最近有效产物改起，只改反例涉及的部分。affected_checks 会重新执行，kept_steps 的结论继续有效。"})
}
