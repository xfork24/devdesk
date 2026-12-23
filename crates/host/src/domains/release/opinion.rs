//! The acceptance opinion shown at every decision point before anyone decides.
//! It joins the Host's own checks with what the independent reviewers wrote,
//! names the step that has to fix each blocking item, and is bound to the exact
//! output under decision. One structure serves the onboarding decisions and the
//! implementing side's reviews and merge approval
//! (`schemas/acceptance-opinion.schema.json`).
//!
//! Routing is the same for a person and for a manager deciding on their behalf:
//! `reject` goes back to the responsible step and never reaches a person,
//! `accept` may be decided, `needs_decision` carries the open question.
use super::*;
use devdesk_core::extension_runtime::WorkflowResources;
use devdesk_domain::{ConfirmationPolicy, StepDefinition, StepExecution, StepExecutor};

mod acceptance;
mod definition;
pub(in crate::domains) mod delivery;
mod rollout;

const DECISION: &str = "required-decision:";

/// What the checks and reviews of one decision point found.
#[derive(Debug, Default)]
struct Findings {
    criteria: Vec<Value>,
    blocking: Vec<Value>,
    deferred: Vec<Value>,
    questions: Vec<String>,
    reasons: Vec<String>,
    reviewers: Vec<Value>,
}

impl Findings {
    fn row(&mut self, id: &str, title: &str, verdict: &str, evidence: Vec<String>) {
        let mut row = json!({"id":id,"verdict":verdict,"evidence":evidence});
        if !title.is_empty() {
            row["title"] = json!(title);
        }
        self.criteria.push(row);
    }

    fn pass(&mut self, id: &str, title: &str, evidence: impl Into<String>) {
        self.row(id, title, "passed", vec![evidence.into()]);
    }

    /// A criterion that failed, or that nothing answers, with who fixes it.
    fn block(&mut self, id: &str, title: &str, verdict: &str, reason: &str, step: &str) {
        self.row(id, title, verdict, vec![reason.to_owned()]);
        self.blocking
            .push(json!({"id":id,"reason":reason,"responsible_step":step}));
    }

    /// A check with one outcome.
    fn check(&mut self, id: &str, title: &str, held: Result<()>, evidence: &str, step: &str) {
        match held {
            Ok(()) => self.pass(id, title, evidence),
            Err(error) => self.block(id, title, "failed", &error.message, step),
        }
    }

    fn conclude(self, point: &str, subject: Value) -> Value {
        let (conclusion, reasons) = if !self.blocking.is_empty() {
            let reasons = self
                .blocking
                .iter()
                .filter_map(|b| b["reason"].as_str().map(str::to_owned))
                .collect();
            ("reject", reasons)
        } else if !self.questions.is_empty() {
            ("needs_decision", self.questions)
        } else {
            ("accept", self.reasons)
        };
        json!({"schema_version":1,"decision_point":point,"subject":subject,"criteria":self.criteria,
            "blocking":self.blocking,"deferred":self.deferred,"conclusion":conclusion,"reasons":reasons,
            "reviewers":self.reviewers,"computed_at":now()})
    }
}

/// A refusal text starts with the rule it comes from.
fn cited(message: &str) -> Option<&str> {
    let id = message.strip_prefix('[')?.split_once(']')?.0;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(id)
}

/// The step that carries `tag`, or `fallback` in a plan without it.
fn tagged(steps: &[StepDefinition], tag: &str, fallback: &str) -> String {
    steps
        .iter()
        .find(|s| s.tags.iter().any(|t| t == tag))
        .map_or(fallback, |s| s.key.as_str())
        .to_owned()
}

fn role(steps: &[StepDefinition], key: &str) -> Option<String> {
    steps
        .iter()
        .find(|s| s.key == key)
        .and_then(|s| match &s.executor {
            StepExecutor::Agent { role_ref, .. } => role_ref.clone(),
            _ => None,
        })
}

/// An agent step whose output the opinion rests on.
fn reviewer(h: &WorkflowHeaderFacts, key: &str) -> Option<Value> {
    let role = role(&h.instance.plan.document.steps, key)?;
    let run = h
        .instance
        .steps
        .iter()
        .find(|s| s.step == key && !s.outputs.is_empty())?;
    Some(json!({"role":role,"agent_revision_id":run.agent_revision_id,"execution_id":run.id}))
}

/// Not a finding about the output: read again later.
fn unreadable(error: &Error) -> bool {
    error.retryable_conflict() || matches!(error.code.as_str(), "storage" | "storage_busy")
}

/// The signing gate itself, so an accepted opinion can always be signed. Only
/// what the named criteria did not already say is added.
fn gate(findings: &mut Findings, held: Result<()>, step: &str) -> Result<()> {
    match held {
        Ok(()) => Ok(()),
        Err(error) if unreadable(&error) => Err(error),
        Err(_) if !findings.blocking.is_empty() || !findings.questions.is_empty() => Ok(()),
        Err(error) => {
            let id = cited(&error.message).unwrap_or("gate").to_owned();
            findings
                .blocking
                .push(json!({"id":id,"reason":error.message,"responsible_step":step}));
            Ok(())
        }
    }
}

/// What the Host already checked for a step that prepares a decision.
pub(in crate::domains) fn step_facts(
    workspace: &Workspace,
    engine: &Engine,
    h: &WorkflowHeaderFacts,
    step: &StepDefinition,
) -> Result<Option<Value>> {
    if !lifecycle::managed(h) || !step.tags.iter().any(|t| t == "required-decision:release") {
        return Ok(None);
    }
    rollout::facts(workspace, engine, h, &step.key).map(Some)
}

/// The opinion on the output of `execution`, or `None` when nothing is being
/// decided there. `Err` means it cannot be formed now and nobody may decide.
pub(crate) fn current(
    workspace: &Workspace,
    engine: &Engine,
    root: &str,
    execution: &str,
) -> Result<Option<Value>> {
    let resources = WorkflowResources::read(engine.store.as_ref(), root, execution)?;
    of(workspace, engine, &resources)
}

/// The same from the short-lived answer that repeated reads share.
pub(in crate::domains) fn repeated(
    workspace: &Workspace,
    engine: &Engine,
    root: &str,
    execution: &str,
) -> Result<Option<Value>> {
    let resources = WorkflowResources::read(engine.store.as_ref(), root, execution)?;
    recent(workspace, engine, &resources)
}

pub(super) fn of(
    workspace: &Workspace,
    engine: &Engine,
    resources: &WorkflowResources,
) -> Result<Option<Value>> {
    let h = WorkflowHeaderFacts {
        record: resources.record.clone(),
        instance: resources.instance.clone(),
        header: resources.header.clone(),
    };
    let step = &resources.execution;
    if step.status != StepExecutionStatus::WaitingConfirmation {
        return Ok(None);
    }
    let Some(def) = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.key == step.step && s.confirmation == ConfirmationPolicy::Human)
    else {
        return Ok(None);
    };
    let Some(output) = step.outputs.get("result") else {
        return Ok(None);
    };
    require_active(&h)?;
    let document = restored(engine, &one(engine.store.as_ref(), "governance", output)?)?;
    require(
        document.immutable
            && document.r#type == "workflow_output"
            && document.data["execution_id"] == step.id,
        "待决定的交付来源不符",
    )?;
    let value = &document.data["value"];
    let tag = def.tags.iter().find_map(|t| t.strip_prefix(DECISION));
    let findings = match tag {
        None => match delivery::judge(workspace, engine, resources, &h, def, value)? {
            Some(found) => found,
            None => return Ok(None),
        },
        Some(tag) => {
            let managed = lifecycle::managed(&h);
            let mut found = match tag {
                "definition" => definition::judge(workspace, &h, step, value)?,
                "acceptance" if managed => acceptance::judge(engine, &h, step, value)?,
                "release" if managed => rollout::judge(workspace, engine, &h, step, value)?,
                _ => Findings::default(),
            };
            let payload = json!({"outputs":step.outputs,"input_digest":step.input_digest});
            let held = preconfirm(workspace, engine, resources, &payload).map(|_| ());
            gate(&mut found, held, &step.step)?;
            if found.criteria.is_empty() && found.blocking.is_empty() {
                found.pass("gate", "签署前检查", "平台签署前检查全部通过");
            }
            found
        }
    };
    let subject = json!({"root_instance_id":h.instance.root_instance_id,"execution_id":step.id,
        "output_id":output,"revision":document.version});
    Ok(Some(findings.conclude(tag.unwrap_or(&def.key), subject)))
}

/// The same for the kernel's readiness reads, which repeat many times a second.
/// A signature always checks the live state again.
pub(super) fn recent(
    workspace: &Workspace,
    engine: &Engine,
    resources: &WorkflowResources,
) -> Result<Option<Value>> {
    const FRESH_MS: u64 = 2_000;
    type Seen = std::collections::HashMap<String, (u64, Option<Value>)>;
    static SEEN: std::sync::LazyLock<std::sync::Mutex<Seen>> =
        std::sync::LazyLock::new(Default::default);
    let step = &resources.execution;
    let key = configuration_hash(&(
        workspace.global.root(),
        &step.id,
        resources.record.revision,
        &step.input_digest,
        &step.outputs,
    ));
    let lock = || SEEN.lock().map_err(|_| storage("验收意见缓存不可用"));
    let at = now();
    if let Some((seen, judged)) = lock()?.get(&key)
        && at.saturating_sub(*seen) < FRESH_MS
    {
        return Ok(judged.clone());
    }
    let judged = of(workspace, engine, resources)?;
    let mut entries = lock()?;
    entries.retain(|_, (seen, _)| at.saturating_sub(*seen) < FRESH_MS);
    entries.insert(key, (at, judged.clone()));
    Ok(judged)
}

/// The finished execution to send back first: the earliest responsible step
/// other than the one that is waiting.
pub(super) fn producer(
    opinion: &Value,
    instance: &devdesk_core::ConfiguredWorkflowInstance,
) -> Option<String> {
    let waiting = opinion["subject"]["execution_id"].as_str()?;
    let named: Vec<&str> = opinion["blocking"]
        .as_array()?
        .iter()
        .filter_map(|item| item["responsible_step"].as_str())
        .collect();
    let key = &instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| named.contains(&s.key.as_str()))?
        .key;
    instance
        .steps
        .iter()
        .find(|s| s.step == *key && s.id != waiting && s.status == StepExecutionStatus::Completed)
        .map(|s| s.id.clone())
}

pub(crate) fn rejects(opinion: &Value) -> bool {
    opinion["conclusion"] == "reject"
}

/// What the manager is told instead of a person: each item with the step that
/// has to deliver again.
pub(super) fn rework(opinion: &Value) -> String {
    let lines: Vec<String> = opinion["blocking"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            let reason = item["reason"]
                .as_str()
                .unwrap_or_default()
                .trim_end_matches('。');
            match item["responsible_step"].as_str().filter(|s| !s.is_empty()) {
                Some(step) => format!("{reason}（责任步骤 {step}）"),
                None => reason.to_owned(),
            }
        })
        .collect();
    lines.join("；")
}

/// The part of an opinion a decision is bound to. When it was computed is not.
pub(crate) fn basis(opinion: &Value) -> Value {
    let mut basis = opinion.clone();
    if let Some(object) = basis.as_object_mut() {
        object.remove("computed_at");
    }
    basis
}

/// An opinion a requester outside the project may read: reviewers quote
/// internal tools, test answers and file ids, so their words stay inside.
pub(crate) fn public(opinion: &Value) -> Value {
    let mut out = basis(opinion);
    if out["decision_point"] != "definition" {
        for row in out["criteria"].as_array_mut().into_iter().flatten() {
            let platform = row["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("acceptance.") || id.starts_with("release."));
            row["evidence"] = json!([match (platform, row["verdict"].as_str()) {
                (true, Some("passed")) => "平台回执已核对",
                (false, Some("passed")) => "独立评审已核对",
                _ => "未通过，由主管处理",
            }]);
        }
    }
    if let Some(object) = out.as_object_mut() {
        object.remove("reviewers");
        object.remove("subject");
    }
    out
}

#[cfg(test)]
#[path = "opinion/tests.rs"]
mod tests;
