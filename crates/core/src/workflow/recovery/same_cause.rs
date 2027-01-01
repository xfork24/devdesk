//! A step that reported a gap is not run again on the same basis. Words from the manager
//! may explain once what the step already has; after that only something new counts: a
//! material, a signature, an operator message, a changed delegation, service state or plan.
//! A technical failure is not a report, and a person may always retry.
//!
//! A plan that names an evidence list for its step (`dispatch-evidence:`) is judged by the
//! domain that owns the list. Every other step is judged here, so there is one refusal.
use crate::{
    governance::record,
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::{WorkflowResources, version},
    *,
};

/// Tag prefix of a step whose evidence the domain judges before every dispatch and retry.
pub const DISPATCH_EVIDENCE_TAG: &str = "dispatch-evidence:";
pub(crate) const CODE: &str = "same_cause_unchanged";
const SERVICE_TAG: &str = "service-status:receipt";

/// What the manager may still do about a gap whose basis has not moved.
#[derive(Default)]
pub(crate) struct Limits {
    /// Running the step anew cannot change its finding; its session can still be answered.
    pub retry: bool,
    /// The basis was already explained once: only something new may continue it.
    pub words: bool,
}

fn reported_gap(execution: &StepExecution) -> Option<&WorkflowFailure> {
    execution.failure.as_ref().filter(|failure| {
        execution.status == StepExecutionStatus::Failed
            && matches!(failure.code.as_str(), "needs_manager" | "agent_blocked")
    })
}

fn definition(resources: &WorkflowResources) -> Option<&StepDefinition> {
    resources
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|step| step.node_id == resources.execution.node_id)
}

fn judged_by_the_domain(resources: &WorkflowResources) -> bool {
    definition(resources).is_some_and(|step| {
        step.tags
            .iter()
            .any(|tag| tag.starts_with(DISPATCH_EVIDENCE_TAG))
    })
}

fn basis_id(resources: &WorkflowResources) -> String {
    format!(
        "workflow-gap-basis:{}:{}",
        resources.record.id, resources.execution.node_id
    )
}

/// An event that gives the step something it did not have.
fn new_fact(change: &Value) -> bool {
    match change["kind"].as_str() {
        Some("material.available" | "human.confirmed") => true,
        Some("decision.changed") => {
            matches!(change["status"].as_str(), Some("approved" | "rejected"))
        }
        Some(kind) => kind.starts_with("delegation."),
        None => false,
    }
}

pub(crate) fn refusal(gap: &str) -> String {
    format!(
        "本步骤按同一依据报告过这个缺口，此后没有新材料、新签署、操作员消息或受托方回报，计划和输入也没有变化。原样重做不会得到新的结论。缺口原文：{gap}。先补上它所缺的内容，再用 workflow.step.input 在原会话转交 input_ref。缺陷出自上游就退回产出步骤。只有人能补的由平台通知负责人，登记等待即可"
    )
}

impl Engine {
    /// Everything but the event log that a gap can depend on.
    fn gap_surroundings(&self, resources: &WorkflowResources) -> Result<Value> {
        let root_id = &resources.instance.root_instance_id;
        let service = if definition(resources)
            .is_some_and(|step| step.tags.iter().any(|tag| tag == SERVICE_TAG))
            && let Some(reader) = &self.domain_reader
        {
            let root = WorkflowHeaderFacts::read(self, root_id)?;
            reader
                .workflow_service_status(self, &root)
                .ok()
                .flatten()
                .map(|view| configuration_hash(&view))
        } else {
            None
        };
        Ok(json!({"plan":resources.instance.active_plan_revision_id,
            "delegations":crate::possible_action_delegations::read(self, root_id)?.fingerprint(),
            "service":service}))
    }

    /// Called when a step reports a gap: keeps the basis of the first such report until
    /// something changes.
    pub(crate) fn note_reported_gap(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        next: &StepExecution,
    ) -> Result<()> {
        if reported_gap(next).is_none() || judged_by_the_domain(resources) {
            return Ok(());
        }
        let selected = one(self.store.as_ref(), "governance", &basis_id(resources))?;
        commit.witness([version(&selected)])?;
        let previous = selected
            .value
            .as_ref()
            .map(|_| restored(self, &selected))
            .transpose()?;
        if let Some(previous) = &previous
            && previous.data["renewed"] != true
            && !self.gap_basis_changed(resources, &previous.data)?
        {
            return Ok(());
        }
        let root = &resources.instance.root_instance_id;
        let head = one(self.store.as_ref(), "workflow_root_event", root)?.revision;
        let data = json!({"cursor":head,"at":next.finished.unwrap_or_else(now),"explained":0,
            "surroundings":self.gap_surroundings(resources)?});
        match previous {
            Some(previous) => commit.replace_record(&selected, previous, data),
            None => {
                let mut basis = record(
                    "workflow_gap_basis",
                    resources.record.id.clone(),
                    resources.record.scope.clone(),
                    "步骤报告缺口时的依据".into(),
                    1,
                    None,
                    data,
                    false,
                );
                basis.id = basis_id(resources);
                commit.insert_record(&basis)
            }
        }
    }

    fn gap_basis_changed(&self, resources: &WorkflowResources, basis: &Value) -> Result<bool> {
        if self.gap_surroundings(resources)? != basis["surroundings"] {
            return Ok(true);
        }
        let root = &resources.instance.root_instance_id;
        let driver = one(self.store.as_ref(), "workflow_driver_root", root)?;
        if let Some(controller) = driver
            .value
            .as_ref()
            .and_then(|row| row["data"]["controller_id"].as_str())
        {
            let said = one(
                self.store.as_ref(),
                "controller_user_inputs",
                &json!([controller, basis["at"]]).to_string(),
            )?;
            if said
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|rows| !rows.is_empty())
            {
                return Ok(true);
            }
        }
        let mut cursor = basis["cursor"].as_u64().unwrap_or(0);
        loop {
            let page = one(
                self.store.as_ref(),
                "controller_runtime_events",
                &json!([root, cursor]).to_string(),
            )?;
            let events = page
                .value
                .as_ref()
                .and_then(|page| page["events"].as_array())
                .cloned()
                .unwrap_or_default();
            let Some(last) = events.last().and_then(|event| event["id"].as_u64()) else {
                return Ok(false);
            };
            let found = events.iter().any(|event| {
                event["detail"]
                    .as_str()
                    .and_then(|detail| serde_json::from_str::<Value>(detail).ok())
                    .is_some_and(|detail| new_fact(&detail["change"]))
            });
            if found {
                return Ok(true);
            }
            cursor = last;
        }
    }

    /// What a manager may not repeat about this step now.
    pub(crate) fn same_cause_limits(&self, resources: &WorkflowResources) -> Result<Limits> {
        let execution = &resources.execution;
        if reported_gap(execution).is_none() || judged_by_the_domain(resources) {
            return Ok(Limits::default());
        }
        let selected = one(self.store.as_ref(), "governance", &basis_id(resources))?;
        // Runs that reported before this rule existed keep their behaviour.
        if selected.value.is_none() {
            return Ok(Limits::default());
        }
        let basis = restored(self, &selected)?;
        if self.gap_basis_changed(resources, &basis.data)? {
            return Ok(Limits::default());
        }
        let explained = basis.data["explained"].as_u64().unwrap_or(0) > 0;
        let answerable = execution.session_id.is_some()
            && execution.turn_id.is_some()
            && definition(resources).is_some_and(|step| execution.sequence < step.budget.max_turns);
        Ok(Limits {
            retry: explained || answerable,
            words: explained,
        })
    }

    /// Enforces the limits for a manager and remembers how it used what is left.
    pub(crate) fn require_new_basis(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        same_execution: bool,
    ) -> Result<()> {
        if !matches!(commit.context.actor(), WorkflowActor::Controller { .. })
            || !matches!(commit.method, "workflow.step.retry" | "workflow.step.input")
        {
            return Ok(());
        }
        let Some(failure) = reported_gap(&resources.execution) else {
            return Ok(());
        };
        let selected = one(self.store.as_ref(), "governance", &basis_id(resources))?;
        if selected.value.is_none() || judged_by_the_domain(resources) {
            return Ok(());
        }
        let renewed = !commit.material_inputs.is_empty();
        let limits = self.same_cause_limits(resources)?;
        let refused = if same_execution {
            limits.words && !renewed
        } else {
            limits.retry
        };
        // An operator message after the report already counts as new; an older one does not.
        if refused {
            return Err(err(CODE, refusal(&failure.message)));
        }
        commit.witness([version(&selected)])?;
        let basis = restored(self, &selected)?;
        let mut data = basis.data.clone();
        if renewed {
            data["renewed"] = json!(true);
        } else {
            data["explained"] = json!(data["explained"].as_u64().unwrap_or(0) + 1);
        }
        commit.replace_record(&selected, basis, data)
    }
}

#[test]
fn only_what_the_step_did_not_have_counts_as_new() {
    for change in [
        json!({"kind":"material.available","output_id":"m"}),
        json!({"kind":"human.confirmed"}),
        json!({"kind":"decision.changed","status":"approved"}),
        json!({"kind":"delegation.accepted"}),
    ] {
        assert!(new_fact(&change), "{change}");
    }
    for change in [
        json!({"kind":"decision.changed","status":"pending"}),
        json!({"kind":"workflow.changed","changes":[{"kind":"paused","value":true}]}),
        json!({"kind":"segment.changed"}),
        json!({"kind":"execution.stopped"}),
    ] {
        assert!(!new_fact(&change), "{change}");
    }
    let text = refusal("缺少下载凭据");
    assert!(text.contains("缺少下载凭据") && text.contains("input_ref"));
}
