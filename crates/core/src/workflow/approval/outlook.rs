//! What a waiting decision step means for a run nobody attends: the manager can decide
//! it now, the platform is not ready, or only a person can answer and the run stops.
use crate::{
    platform_facts::{one, restored},
    workflow_commits::WorkflowHeaderFacts,
    workflow_resources::WorkflowResources,
    *,
};
use std::collections::BTreeSet;

pub(crate) enum SilentOutlook {
    /// No live grant: a person decides, as always.
    Interactive,
    /// The manager may decide on this opinion.
    Ready { opinion: Value },
    /// Rework or a later look settles it.
    Pending(String),
    /// Only a person can settle it; the text is the reason the run stops with.
    Person(String),
}

impl Engine {
    /// `fresh` asks the Host to check everything again; readers that repeat often do not.
    pub(crate) fn silent_outlook(
        &self,
        member: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        fresh: bool,
    ) -> Result<SilentOutlook> {
        let execution = &resources.execution;
        let step = member
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|step| step.key == execution.step)
            .ok_or_else(|| err("storage", "原步骤合同缺失"))?;
        if execution.status != StepExecutionStatus::WaitingConfirmation
            || step.confirmation != ConfirmationPolicy::Human
            || !self.silent_run(&member.instance.root_instance_id)?
        {
            return Ok(SilentOutlook::Interactive);
        }
        let name = &step.name;
        if let Some(rule) = human_only(&step.tags) {
            return Ok(SilentOutlook::Person(format!(
                "「{name}」只能由人决定：{rule}。静默授权不覆盖本步骤"
            )));
        }
        if self.names_deciders(resources)? {
            return Ok(SilentOutlook::Person(format!(
                "「{name}」已指定审批人或会签规则，须由他们决定。静默授权不覆盖本步骤"
            )));
        }
        let opinion = match &self.domain_reader {
            Some(reader) => {
                match reader.acceptance_opinion(self, &member.record.id, &execution.id, fresh) {
                    Ok(opinion) => opinion,
                    Err(error) => {
                        return Ok(SilentOutlook::Pending(format!(
                            "验收意见暂时无法生成，请稍后重新读取，不要返工：{}",
                            error.message
                        )));
                    }
                }
            }
            None => None,
        };
        let Some(opinion) = opinion else {
            return Ok(SilentOutlook::Person(format!(
                "平台不能为「{name}」形成验收意见，需要人决定"
            )));
        };
        let reasons = opinion_reasons(&opinion).join("；");
        match opinion["conclusion"].as_str() {
            Some("reject") => {
                return Ok(SilentOutlook::Pending(format!(
                    "验收意见为不接纳，先从责任步骤返工：{reasons}"
                )));
            }
            Some("needs_decision") => {
                return Ok(SilentOutlook::Person(format!(
                    "「{name}」有待决问题，需要人答复：{reasons}"
                )));
            }
            _ => {}
        }
        if let Some(refusal) = self.opinion_gap(member, execution, &opinion)? {
            return Ok(SilentOutlook::Person(format!(
                "「{name}」的验收意见不足以作出受托决定，需要人决定：{refusal}"
            )));
        }
        if let Some(conflict) = self.duties_conflict(member, execution, &opinion)? {
            return Ok(SilentOutlook::Person(format!(
                "「{name}」需要人决定：静默决定要求产出、评审和决定三方是不同的 Agent，{conflict}"
            )));
        }
        Ok(SilentOutlook::Ready { opinion })
    }

    /// Whether the manager of this run may decide on what these parties made and checked.
    fn duties_conflict(
        &self,
        member: &WorkflowHeaderFacts,
        execution: &StepExecution,
        opinion: &Value,
    ) -> Result<Option<&'static str>> {
        let root = &member.instance.root_instance_id;
        let driver = one(self.store.as_ref(), "workflow_driver_root", root)?;
        let Some(manager) = driver
            .value
            .as_ref()
            .and_then(|row| row["data"]["controller_id"].as_str())
        else {
            return Ok(Some("本流程没有主管"));
        };
        let controller = one(self.store.as_ref(), "governance", manager)?;
        let controller: WorkflowController = restored(self, &controller)?.decode()?;
        Ok(self
            .decision_parties(member, execution, opinion, &controller)?
            .conflict())
    }

    /// Whether the opinion covers exactly this output and leaves nothing unanswered.
    fn opinion_gap(
        &self,
        member: &WorkflowHeaderFacts,
        execution: &StepExecution,
        opinion: &Value,
    ) -> Result<Option<String>> {
        let Some(output) = opinion["subject"]["output_id"]
            .as_str()
            .filter(|id| execution.outputs.values().any(|own| own == id))
        else {
            return Ok(Some("验收意见不属于当前交付版本".into()));
        };
        let row = restored(self, &one(self.store.as_ref(), "governance", output)?)?;
        let subject = json!({"root_instance_id":member.instance.root_instance_id,
            "execution_id":execution.id,"output_id":row.id,"revision":row.version});
        let delegated = self
            .effective_approval_grant(&member.instance.root_instance_id)?
            .is_some_and(|grant| grant.inherited_from.is_some());
        Ok(opinion_refusal(opinion, &subject, |owner| {
            // Whoever delegated this work accepts it and checks what it left open.
            (delegated && !owner.is_empty())
                || member.instance.steps.iter().any(|step| {
                    step.step == owner
                        && step.id != execution.id
                        && step.status == StepExecutionStatus::Queued
                })
        }))
    }

    /// The three identities behind a decision on this output.
    fn decision_parties(
        &self,
        member: &WorkflowHeaderFacts,
        execution: &StepExecution,
        opinion: &Value,
        controller: &WorkflowController,
    ) -> Result<DecisionParties> {
        let catalog = self.store.configuration_snapshot()?;
        let identity = |agent: &str| catalog.state.agent_identity(agent);
        let steps = &member.instance.steps;
        let reviewing: BTreeSet<&str> = opinion["reviewers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["execution_id"].as_str())
            .collect();
        // The reviewers' identities come from the executions themselves, never from
        // what the opinion says about them.
        let reviewers = steps
            .iter()
            .filter(|step| reviewing.contains(step.id.as_str()))
            .filter_map(|step| step.agent_revision_id.as_deref())
            .map(identity)
            .collect::<Result<BTreeSet<_>>>()?;
        let document = &member.instance.plan.document;
        // An earlier review found something out about the work. It made none of it.
        let reviews = |step: &StepExecution| {
            reviewing.contains(step.id.as_str())
                || document
                    .review_policies
                    .values()
                    .any(|policy| policy.review_step == step.step)
        };
        let mut producers = BTreeSet::new();
        let mut open = vec![execution];
        let mut seen = BTreeSet::new();
        while let Some(step) = open.pop() {
            if !seen.insert(step.id.as_str()) {
                continue;
            }
            if let Some(agent) = &step.agent_revision_id
                && !reviews(step)
            {
                producers.insert(identity(agent)?);
                continue;
            }
            if let Some(definition) = document.steps.iter().find(|s| s.key == step.step) {
                open.extend(
                    steps
                        .iter()
                        .filter(|earlier| definition.dependencies.contains(&earlier.step)),
                );
            }
        }
        Ok(DecisionParties {
            producers,
            reviewers,
            decider: identity(&controller.agent_revision_id)?,
        })
    }
}
