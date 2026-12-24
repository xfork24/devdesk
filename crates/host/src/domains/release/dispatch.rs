//! Holds a step until its evidence list is complete. The frozen step names its
//! list with a `dispatch-evidence:` tag, so an older plan keeps its behaviour.
//! Core asks before every dispatch and retry and watches a held step for the
//! manager, so arriving evidence wakes it without a poll by an agent.
use super::evidence::{self, Assessment, Gap};
use super::rules::Rule;
use super::*;
use devdesk_core::extension_runtime::WorkflowResources;
use devdesk_domain::{StepDefinition, StepExecution, StepExecutor};

/// Core leaves the steps of this tag to this gate, so a repeat is refused once.
const TAG: &str = devdesk_core::DISPATCH_EVIDENCE_TAG;
const TRUSTED: &str = "acceptance.trust";

pub(super) struct Held {
    pub reason: String,
    gaps: Vec<Gap>,
    /// The completed step whose result cannot be used as it is.
    producer: Option<String>,
}

impl Held {
    fn missing(rule: Rule, gaps: Vec<Gap>, producer: Option<String>) -> Self {
        Self {
            reason: rule.issue(evidence::refusal(&gaps)),
            gaps,
            producer,
        }
    }

    /// What core shows instead of the delegation-authorization hold.
    fn details(&self) -> Value {
        // Waiting for the pilot is a legitimate wait, not a request to the
        // person who runs the workflow.
        let human = self.gaps.iter().any(|gap| gap.id == TRUSTED);
        let guidance = if self.producer.is_some() {
            "本步骤还没有派发。按 upstream_writers 退回所列步骤，reason 照抄缺项原文，不要向测试岗转述或代补凭据"
        } else if self.gaps.is_empty() {
            "凭据没有变化，不要原样重试。有新的事实用 workflow.step.input 在原会话补充，交付物有缺陷就退回产出它的步骤"
        } else {
            "登记 workflow.controller.wait 等待。凭据到齐后平台会唤醒主管，再派发本步骤，不要轮询或代办"
        };
        json!({"block":{"kind":"dispatch_evidence","code":"dispatch_evidence_missing",
                "human_required":human,"guidance":guidance},
            "missing":self.gaps.iter().map(|gap| json!({"id":gap.id,"detail":gap.detail,"owner":gap.owner.id()})).collect::<Vec<_>>()})
    }
}

fn header(resources: &WorkflowResources) -> WorkflowHeaderFacts {
    WorkflowHeaderFacts {
        record: resources.record.clone(),
        instance: resources.instance.clone(),
        header: resources.header.clone(),
    }
}

/// Whether a step of this plan is judged by the named evidence list.
pub(super) fn listed(steps: &[StepDefinition], list: &str) -> bool {
    steps
        .iter()
        .flat_map(|s| &s.tags)
        .any(|t| t.strip_prefix(TAG) == Some(list))
}

fn completed<'a>(h: &'a WorkflowHeaderFacts, key: &str) -> Option<&'a StepExecution> {
    h.instance
        .steps
        .iter()
        .find(|s| s.step == key && s.status == StepExecutionStatus::Completed)
}

/// The finished build this step depends on.
fn build_step<'a>(h: &'a WorkflowHeaderFacts, step: &StepDefinition) -> Option<&'a StepExecution> {
    h.instance
        .plan
        .document
        .steps
        .iter()
        .filter(|s| step.dependencies.contains(&s.key))
        .filter(|s| {
            matches!(&s.executor, StepExecutor::Tool { tool_ref, .. }
                if devdesk_core::tool_selected("package.prepare.managed", Some(tool_ref.as_str()))
                    .unwrap_or(false))
        })
        .find_map(|s| completed(h, &s.key))
}

/// The evidence step a hold concerns, once everything before it has finished.
fn waiting<'a>(h: &'a WorkflowHeaderFacts, key: &str) -> Option<(&'a StepDefinition, &'a str)> {
    let step = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.key == key)?;
    let list = step.tags.iter().find_map(|t| t.strip_prefix(TAG))?;
    let settled = step.dependencies.iter().all(|dependency| {
        h.instance.steps.iter().any(|s| {
            s.step == *dependency
                && matches!(
                    s.status,
                    StepExecutionStatus::Completed | StepExecutionStatus::Skipped
                )
        })
    });
    (settled && lifecycle::managed(h)).then_some((step, list))
}

pub(super) fn held(
    workspace: &Workspace,
    engine: &Engine,
    resources: &WorkflowResources,
) -> Option<Held> {
    let execution = &resources.execution;
    if !matches!(
        execution.status,
        StepExecutionStatus::Queued | StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
    ) {
        return None;
    }
    let h = header(resources);
    let (step, list) = waiting(&h, &execution.step)?;
    let (rule, found) = match list {
        "acceptance" => (Rule::E8, acceptance(workspace, engine, &h, step)),
        "handover" => (Rule::E9, handover(engine, &h)),
        // A list this Host does not know cannot be answered by it.
        _ => return Some(unknown(list)),
    };
    decide(execution, rule, found)
}

/// Nothing is dispatched on evidence that is missing, cannot be read, or was
/// already reported on without a change since.
fn decide(execution: &StepExecution, rule: Rule, found: Result<Found>) -> Option<Held> {
    let hold = |reason: String| Held {
        reason: rule.issue(reason),
        gaps: Vec::new(),
        producer: None,
    };
    let (assessment, changed_at, producer) = match found {
        Ok(found) => found,
        Err(error) => return Some(hold(format!("凭据暂时无法核对：{}", error.message))),
    };
    if !assessment.gaps.is_empty() {
        return Some(Held::missing(rule, assessment.gaps, producer));
    }
    unchanged(execution, changed_at).then(|| {
        hold("本步骤已按同一份凭据报告过缺口，凭据此后没有变化，原样重试不会得到新的结论。有新的事实请在原会话补充，交付物有缺陷请退回产出它的步骤".into())
    })
}

fn unknown(list: &str) -> Held {
    Held {
        reason: Rule::E8.issue(format!(
            "流程要求的凭据清单 {list} 当前 Host 不支持，请升级 Host"
        )),
        gaps: Vec::new(),
        producer: None,
    }
}

/// The examiner reported a gap itself, and nothing it judges by moved since. A
/// technical failure (a lost session, a model limit) is not such a report, and a
/// Host that started later may state the same evidence differently.
fn unchanged(execution: &StepExecution, changed_at: u64) -> bool {
    execution.status == StepExecutionStatus::Failed
        && execution
            .failure
            .as_ref()
            .is_some_and(|f| f.code == "needs_manager")
        && execution.finished.is_none_or(|at| {
            changed_at <= at && devdesk_core::host_started().is_none_or(|started| started <= at)
        })
}

pub(super) type Found = (Assessment, u64, Option<String>);

fn acceptance(
    workspace: &Workspace,
    engine: &Engine,
    h: &WorkflowHeaderFacts,
    step: &StepDefinition,
) -> Result<Found> {
    let build = build_step(h, step).ok_or_else(|| err("blocked", "没有已完成的受管构建"))?;
    let row = engine
        .store
        .extension_state_get(NS, &format!("build:{}:{}", h.record.id, build.id))?
        .ok_or_else(|| err("blocked", "缺少受管构建的封存记录"))?;
    let candidate = &row.value;
    let signed = match signed_output(engine, h, lifecycle::decision_tag(true)) {
        Err(error) if error.code == "storage" => return Err(error),
        other => other,
    };
    let basis = signed.and_then(|(proof, definition)| {
        standing(&proof, candidate)?;
        super::super::handoff::require_current(engine, &h.record.id, &candidate["implementation"])?;
        Ok(definition)
    });
    let found = match basis {
        Err(error) => stale(error.message),
        Ok(definition) => lifecycle::assess(engine, candidate, &definition)?,
    };
    // The trust store may have changed since the build.
    let trust = service_trial::trusted_now(workspace, engine, candidate);
    Ok(attribute(h, found, trust, build, changed(&row)))
}

fn standing(proof: &str, candidate: &Value) -> Result<()> {
    require(
        candidate["requirements"] == proof,
        "候选依据的是另一次 H1 签署",
    )
}

/// Adds what only the current trust store can say and names the step whose
/// result has to be replaced.
fn attribute(
    h: &WorkflowHeaderFacts,
    mut found: Assessment,
    trust: Result<()>,
    build: &StepExecution,
    changed_at: u64,
) -> Found {
    if found.missing(TRUSTED).is_none()
        && let Err(error) = trust
    {
        found
            .gaps
            .extend(Gap::stated("acceptance", TRUSTED, error.message));
    }
    let producer = if found.missing("acceptance.holdout").is_some() {
        implementing(
            &h.instance.plan.document.steps,
            h.instance
                .steps
                .iter()
                .map(|s| (s.id.as_str(), s.step.as_str(), &s.status)),
        )
    } else {
        // Trust is restored by configuration; everything else by a new build.
        found
            .gaps
            .iter()
            .any(|gap| gap.id != TRUSTED)
            .then(|| build.id.clone())
    };
    (found, changed_at, producer)
}

fn changed(row: &ExtensionRecord) -> u64 {
    u64::try_from(row.updated_at).unwrap_or(0)
}

/// The candidate no longer rests on a valid signature or delivery.
fn stale(detail: String) -> Assessment {
    Assessment {
        receipts: Vec::new(),
        gaps: Gap::stated("acceptance", "acceptance.build", detail)
            .into_iter()
            .collect(),
    }
}

pub(super) fn handover(engine: &Engine, h: &WorkflowHeaderFacts) -> Result<Found> {
    let (output, status) = match controller_status(engine, h) {
        Ok(Some(view)) => (view["release_id"].clone(), Ok(view)),
        Ok(None) => (Value::Null, Err("没有本次发布的记录".to_owned())),
        Err(error) if error.code == "storage" => return Err(error),
        Err(error) => (Value::Null, Err(error.message)),
    };
    let job = output
        .as_str()
        .map(|id| engine.store.extension_state_get(NS, &format!("job:{id}")))
        .transpose()?
        .flatten();
    let plan = job
        .as_ref()
        .map(|row| row.value["candidate"]["plan"].clone())
        .unwrap_or_default();
    let trial = job
        .as_ref()
        .map(|row| row.value["candidate"]["trial"].clone())
        .unwrap_or_default();
    let found = evidence::handover(&evidence::Handover {
        release_id: &output,
        service: plan["kind"] == "service",
        signed_files: !signed_first_files(&plan, &trial)?.is_empty(),
        status,
    });
    Ok((found, job.as_ref().map_or(0, changed), None))
}

/// The files the signed first order delivers, by result field.
pub(super) fn signed_first_files(plan: &Value, trial: &Value) -> Result<Vec<Value>> {
    if plan["kind"] != "service" || !plan["first"]["expected"].is_object() {
        return Ok(Vec::new());
    }
    Ok(
        crate::services::release::first_fields(&plan["first"], &trial["first_files"])?
            .iter()
            .filter_map(|(field, value)| {
                Some(json!({"field":field,"sha256":value.get("$sha256")?}))
            })
            .collect(),
    )
}

pub(super) fn details(
    workspace: &Workspace,
    engine: &Engine,
    resources: &WorkflowResources,
) -> Option<Value> {
    held(workspace, engine, resources).map(|held| held.details())
}

/// The producer to send back while the step it blocks was never dispatched.
pub(super) fn producer(
    workspace: &Workspace,
    engine: &Engine,
    resources: &WorkflowResources,
) -> Option<String> {
    held(workspace, engine, resources)?.producer
}

/// E10 on the examiner's report, at `spec.lint`, at delivery and at signature.
pub(super) fn check_report(
    steps: &[StepDefinition],
    step: &str,
    candidate: &Value,
    report: &Value,
) -> Result<()> {
    let judged = steps.iter().any(|s| {
        s.key == step
            && s.tags
                .iter()
                .any(|t| t.strip_prefix(TAG) == Some("acceptance"))
    });
    if judged {
        evidence::check_opinions(report, candidate)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "dispatch_scene.rs"]
pub(in crate::domains) mod scene;
#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod tests;
