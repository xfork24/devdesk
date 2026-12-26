//! Evidence addressed to a pending read-only report may cause a single
//! re-evaluation. It never authorizes acceptance or invalidates a delivery.
use super::retries::fresh_review_challenge;
use crate::{
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_facts::FactSelection,
    workflow_resources::{WorkflowResources, version},
    *,
};
use std::collections::BTreeSet;

fn addressed_supplement(word: &Value, report: &str, since: u64) -> bool {
    !report.is_empty()
        && word["at"].as_u64().is_some_and(|time| time > since)
        && word["input"].as_str().is_some_and(|text| {
            text.split(|c: char| c != '-' && !c.is_ascii_alphanumeric())
                .any(|id| id == report)
                && !text.replace(report, "").trim().is_empty()
        })
}

pub(super) const SUPPLEMENT_REASON: &str = "复核未满足完成条件的报告及操作员补件";

impl Engine {
    /// Some independent assessments use a completion predicate without a review
    /// policy. They can be re-evaluated once, without accepting the old result.
    pub(crate) fn completion_supplement(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<Option<(String, Vec<Value>)>> {
        let e = &resources.execution;
        let doc = &root.instance.plan.document;
        if e.status != StepExecutionStatus::AwaitingAcceptance
            || e.round != 1
            || e.outputs.len() != 1
            || root.instance.parent_execution_id.is_some()
            || doc
                .review_policies
                .values()
                .any(|p| p.review_step == e.step)
        {
            return Ok(None);
        }
        let Some(node) = doc.steps.iter().find(|s| s.key == e.step) else {
            return Ok(None);
        };
        if !matches!(node.executor, StepExecutor::Agent { .. })
            || node.confirmation != ConfirmationPolicy::Automatic
            || !node.access.writable_paths.is_empty()
        {
            return Ok(None);
        }
        let mut selection = FactSelection::default();
        selection.rule(&node.completion);
        let facts = resources.selected_facts(self.store.as_ref(), &selection)?;
        commit.witness(facts.reads.versions().iter().cloned())?;
        if node.completion.evaluate(&facts.facts) {
            return Ok(None);
        }
        for kind in ["workflow_step_decisions", "workflow_confirmations"] {
            let prior = one(self.store.as_ref(), kind, &e.id)?;
            commit.witness([version(&prior)])?;
            if prior
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|r| !r.is_empty())
            {
                return Ok(None);
            }
        }
        let Some(id) = e.outputs.values().next() else {
            return Ok(None);
        };
        let output = one(self.store.as_ref(), "governance", id)?;
        commit.witness([version(&output)])?;
        let report = restored(self, &output)?;
        require(
            report.immutable
                && report.r#type == "workflow_output"
                && report.data["execution_id"] == e.id
                && report.data["input_digest"] == e.input_digest,
            "补件目标与本轮报告不符",
        )?;
        let affected = doc.impacted_nodes(&BTreeSet::from([e.step.clone()]));
        match self.review_supplement(commit, root, e, &report, &affected) {
            Ok(words) => Ok(Some((
                format!("{SUPPLEMENT_REASON} {id} / {}", configuration_hash(&words)),
                words,
            ))),
            Err(error) if error.code == "blocked" => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// A rejected report may itself be the disputed output. Only the current
    /// manager can resubmit it, with new evidence addressed to that exact report.
    pub(crate) fn review_supplement(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        review: &StepExecution,
        report: &ConfigurationRecord,
        affected: &BTreeSet<String>,
    ) -> Result<Vec<Value>> {
        let node = root
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == review.step);
        require(
            root.instance.parent_execution_id.is_none()
                && node.is_some_and(|s| {
                    s.confirmation == ConfirmationPolicy::Automatic
                        && matches!(s.executor, StepExecutor::Agent { .. })
                        && s.access.writable_paths.is_empty()
                }),
            "仅允许根流程的自动确认只读评审补充证据",
        )?;
        let driver = one(self.store.as_ref(), "workflow_driver_root", &root.record.id)?;
        commit.witness([version(&driver)])?;
        let controller = driver
            .value
            .as_ref()
            .and_then(|row| row["data"]["controller_id"].as_str())
            .ok_or_else(|| err("blocked", "补件复审需要原流程主管"))?;
        require(
            matches!(
                commit.method,
                "workflow.rework.preview" | "query.workflow.readiness"
            ) || matches!(commit.context.actor(), WorkflowActor::Controller { controller_id, .. }
                    if controller_id == controller),
            "补件复审需要原流程主管提交预演",
        )?;
        let mut words = self.operator_words(commit, controller, report.created_at)?;
        words.retain(|word| {
            addressed_supplement(word, &report.id, report.created_at)
                && word["input"].as_str().is_some_and(|text| {
                    fresh_review_challenge(review, &root.instance.steps, affected, text)
                })
        });
        require(
            !words.is_empty(),
            "仅限首轮待接纳评审，需操作员在报告后引用完整报告 ID 补交证据，后续步骤不能已执行",
        )?;
        Ok(words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supplemental_evidence_must_postdate_and_address_the_exact_report() {
        let cited =
            |at, input| addressed_supplement(&json!({"at":at,"input":input}), "report-123", 9);
        assert!(cited(10, "复核 report-123 的制品回执"));
        assert!(!cited(9, "复核 report-123 的制品回执"));
        assert!(!cited(11, "report-123"));
        assert!(!cited(11, "复核 report-1234"));
        assert!(!cited(11, "复核 other-report-123"));
    }
}
