//! What people decided stays decided while other steps go on, and when a run is switched to
//! another harness or model.
//! An approved change or rework records what it does and which work it gives up. It is used
//! as long as it still does that and would give up nothing else.
//! A switch changes none of the things a signature names, so the request moves to the next
//! plan revision in the commit of the switch. The signature itself is never written again:
//! the request records which plan and which exact text it was signed under.
//! Only a decision that still holds at that moment moves. Any other change ends it as before.
use crate::{
    concurrency::*,
    platform_facts::one,
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::version,
    *,
};
use std::collections::{BTreeMap, BTreeSet};

/// The two operations whose arguments name a preview. Its hash covers the plan revision and
/// the progress of every step, so the consequences are compared instead of the hash.
fn previews(operation: &str) -> bool {
    matches!(operation, "workflow.change.apply" | "workflow.step.rework")
}

/// What an approval of a change or rework covers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct DecisionEffect {
    /// A digest of what it does, without revisions and without the progress of steps.
    consequence: String,
    /// The work it gives up, by execution.
    at_stake: BTreeMap<Id, WorkAtStake>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct WorkAtStake {
    step: String,
    outputs: Value,
}

impl DecisionEffect {
    /// Whether what would happen now is still what was approved.
    fn require_covers(&self, now: &Self) -> Result<()> {
        require(
            self.consequence == now.consequence,
            "批准之后，这份变更的影响范围已经不同。请重新预演并重新请求决定",
        )?;
        let unseen = now
            .at_stake
            .iter()
            .filter(|(id, work)| {
                // Whoever approved to stop a running step also gave up what it delivers.
                self.at_stake.get(*id).is_none_or(|approved| {
                    has_outputs(&approved.outputs) && approved.outputs != work.outputs
                })
            })
            .map(|(_, work)| work.step.as_str())
            .collect::<Vec<_>>();
        require(
            unseen.is_empty(),
            format!(
                "批准之后，{} 已经开始执行或有了新结果，执行这份变更会丢弃它们。请重新预演并重新请求决定",
                unseen.join("、")
            ),
        )
    }
}

fn has_outputs(outputs: &Value) -> bool {
    outputs.as_object().is_some_and(|ports| !ports.is_empty())
}

/// The work of a step that a change would give up. A step that waits, failed or was
/// cancelled has none.
fn work_of(step: &StepExecution) -> Option<WorkAtStake> {
    let live = matches!(
        step.status,
        StepExecutionStatus::Running
            | StepExecutionStatus::WaitingInput
            | StepExecutionStatus::WaitingConfirmation
            | StepExecutionStatus::AwaitingAcceptance
    );
    (live || !step.outputs.is_empty()).then(|| WorkAtStake {
        step: step.step.clone(),
        outputs: json!(step.outputs),
    })
}

/// What a preview says it does, without what other steps and a runtime switch renew: the
/// progress of steps, the ready-made calls, and revisions with the hashes over them.
fn consequence(preview: &Value) -> Value {
    const PROGRESS: [&str; 6] = [
        "replanning",
        "must_stop",
        "invalidated",
        "retained",
        "approval",
        "next",
    ];
    let mut lasting = preview.clone();
    if let Some(fields) = lasting.as_object_mut() {
        fields.retain(|key, _| !PROGRESS.contains(&key.as_str()));
    }
    without_revisions(&lasting)
}

fn without_revisions(value: &Value) -> Value {
    match value {
        Value::Array(items) => items.iter().map(without_revisions).collect(),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .filter(|(key, _)| {
                    !matches!(
                        key.as_str(),
                        "preview_hash"
                            | "plan_revision_id"
                            | "control_version"
                            | "header_revision"
                            | "step_revision"
                    )
                })
                .map(|(key, value)| (key.clone(), without_revisions(value)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Points every plan reference of a request at the next revision.
fn moved(value: &Value, from: &str, to: &str) -> Value {
    match value {
        Value::Array(items) => items.iter().map(|item| moved(item, from, to)).collect(),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| {
                    let value = if key == "plan_revision_id" && value == from {
                        json!(to)
                    } else {
                        moved(value, from, to)
                    };
                    (key.clone(), value)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Whether a signed record belongs to its request, also after the request moved.
pub(crate) fn signed_request_matches(signed: &Value, pending: &Value) -> bool {
    let carried = &pending["carried"];
    (signed["plan_revision_id"] == pending["plan_revision_id"]
        && signed["request"] == pending["request"])
        || (carried.is_object()
            && signed["plan_revision_id"] == carried["signed_plan_revision_id"]
            && json!(configuration_hash(&signed["request"])) == carried["signed_request_digest"])
}

impl Engine {
    /// What an approval of this change or rework would cover now.
    pub(crate) fn decision_effect(
        &self,
        root: &WorkflowHeaderFacts,
        operation: &str,
        arguments: &Value,
    ) -> Result<DecisionEffect> {
        let mut query = arguments.clone();
        query["id"] = json!(root.record.id);
        query["instance_id"] = json!(root.record.id);
        if operation == "workflow.change.apply" {
            let preview = self.preview_native_workflow_change(&query)?;
            return Ok(DecisionEffect {
                consequence: configuration_hash(&consequence(&preview)),
                at_stake: self.work_beneath(root, &preview["affected"])?,
            });
        }
        self.rework_effect(&self.preview_native_rework(&query)?)
    }

    fn rework_effect(&self, preview: &Value) -> Result<DecisionEffect> {
        let steps = preview["invalidated"].as_array().into_iter().flatten();
        // The steps it redoes are part of what a rework does.
        let redone = steps
            .clone()
            .map(|step| (&step["instance_id"], &step["execution_id"]))
            .collect::<Vec<_>>();
        Ok(DecisionEffect {
            consequence: configuration_hash(&(consequence(preview), redone)),
            at_stake: steps
                .filter(|step| step["must_stop"] == true || has_outputs(&step["outputs"]))
                .map(|step| {
                    let work = WorkAtStake {
                        step: text(step, "step")?,
                        outputs: step["outputs"].clone(),
                    };
                    Ok((text(step, "execution_id")?, work))
                })
                .collect::<Result<_>>()?,
        })
    }

    /// The work of the given steps of a run and of the child workflows beneath them.
    fn work_beneath(
        &self,
        root: &WorkflowHeaderFacts,
        affected: &Value,
    ) -> Result<BTreeMap<Id, WorkAtStake>> {
        let mut replaced = BTreeSet::new();
        let mut work = BTreeMap::new();
        // A member always follows the one that called it.
        for member in self.live_members(WorkflowHeaderFacts::read(self, &root.record.id)?)? {
            let whole = member
                .instance
                .parent_execution_id
                .as_ref()
                .is_some_and(|id| replaced.contains(id));
            let named = |step: &StepExecution| {
                member.record.id == root.record.id
                    && affected
                        .as_array()
                        .is_some_and(|steps| steps.iter().any(|key| *key == step.step))
            };
            for step in member.instance.steps.iter().filter(|s| whole || named(s)) {
                replaced.insert(step.id.clone());
                if let Some(found) = work_of(step) {
                    work.insert(step.id.clone(), found);
                }
            }
        }
        Ok(work)
    }

    /// What a person is asked to approve, kept with the request. None for operations without
    /// a preview and for a change of the runtime, which only a person submits.
    pub(crate) fn requested_effect(
        &self,
        root: &WorkflowHeaderFacts,
        operation: &str,
        arguments: &Value,
    ) -> Result<Option<DecisionEffect>> {
        let runtime = arguments["changeset"]["operations"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|op| {
                matches!(
                    op["type"].as_str(),
                    Some("set_runtime" | "adopt_project_runtime")
                )
            });
        if !previews(operation) || !arguments["preview_hash"].is_string() || runtime {
            return Ok(None);
        }
        if operation == "workflow.change.apply" {
            return self.decision_effect(root, operation, arguments).map(Some);
        }
        let mut query = arguments.clone();
        query["instance_id"] = json!(root.record.id);
        let preview = self.preview_native_rework(&query)?;
        // Nobody should read and approve a rework that cannot be submitted as it is.
        require(
            preview["preview_hash"] == arguments["preview_hash"],
            "请求批准返工前先重新预演：arguments.preview_hash 不是当前预演的结果。批准后原样提交，只补 decision_ref",
        )?;
        self.rework_effect(&preview).map(Some)
    }
}

impl WorkflowCommit<'_> {
    /// Moves the decisions of one instance that still hold to its next plan revision.
    pub(crate) fn carry_decisions(
        &mut self,
        root: &WorkflowHeaderFacts,
        plan: &str,
        control_version: u64,
        change: &str,
    ) -> Result<()> {
        let from = &root.instance.active_plan_revision_id;
        let selected = one(
            self.engine.store.as_ref(),
            "workflow_plan_decisions",
            &json!([root.record.id, from]).to_string(),
        )?;
        self.witness([version(&selected)])?;
        for raw in selected
            .value
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let pending = ConfigurationRecord::from_storage(raw.clone())?;
            let Some(held) = self.holds(root, &pending)? else {
                continue;
            };
            let mut data = pending.data.clone();
            data["plan_revision_id"] = json!(plan);
            data["request"] = moved(&pending.data["request"], from, plan);
            let arguments = &mut data["request"]["arguments"];
            arguments["control_version"] = json!(control_version);
            if held.requeued && arguments["expected_step_revision"].is_number() {
                arguments["expected_step_revision"] = json!(held.step_revision + 1);
            }
            if held.previewed
                && let Some(fields) = arguments.as_object_mut()
            {
                fields.remove("preview_hash");
            }
            let mut carried = pending.data["carried"].clone();
            if !carried.is_object() {
                carried = json!({"signed_plan_revision_id":from,"changes":[],
                    "signed_request_digest":configuration_hash(&pending.data["request"])});
            }
            if let Some(changes) = carried["changes"].as_array_mut() {
                changes.push(json!(change));
            }
            if held.previewed {
                carried["instruction"] = json!(
                    "只更换了模型或 Harness，这个决定仍然有效。使用前重新预演，提交新的 preview_hash"
                );
            }
            data["carried"] = carried;
            let original = ResourceSnapshot {
                resource: ResourceKey::new("governance", &pending.id),
                revision: pending.revision,
                value: Some(raw.clone()),
            };
            self.replace_record(&original, pending, data)?;
        }
        Ok(())
    }

    /// Checks a decision against the instance as it is right before the switch.
    fn holds(
        &self,
        root: &WorkflowHeaderFacts,
        pending: &ConfigurationRecord,
    ) -> Result<Option<Held>> {
        let request = &pending.data["request"];
        let arguments = &request["arguments"];
        let operation = request["operation"].as_str().unwrap_or_default();
        let same_control = match arguments["control_version"].as_u64() {
            Some(version) => version == root.instance.control_version,
            None => {
                arguments["execution_id"].is_string()
                    || arguments["expected_revision"].as_u64() == Some(root.record.revision)
            }
        };
        if !same_control {
            return Ok(None);
        }
        let mut held = Held::default();
        if let Some(id) = arguments["execution_id"].as_str() {
            let Some(step) = root.instance.steps.iter().find(|step| step.id == id) else {
                return Ok(None);
            };
            let resources = root.step(self.engine, id)?;
            let names =
                |key: &str, actual: Value| arguments.get(key).is_none_or(|value| *value == actual);
            if !names("expected_step_revision", json!(resources.step.revision))
                || !names("input_digest", json!(step.input_digest))
                || !names("outputs", json!(step.outputs))
                || step_provider_wait(step).is_some()
            {
                return Ok(None);
            }
            held.step_revision = resources.step.revision;
            held.requeued = step.status == StepExecutionStatus::Queued;
        }
        let approved = recorded_effect(&pending.data)?;
        // A decision that cannot be used any more ends here.
        if approved.is_none() && previews(operation) && arguments["preview_hash"].is_string() {
            return Ok(None);
        }
        if let Some(approved) = approved {
            let covered = self
                .engine
                .decision_effect(root, operation, arguments)
                .and_then(|now| approved.require_covers(&now));
            if covered.is_err() {
                return Ok(None);
            }
            held.previewed = true;
        }
        Ok(Some(held))
    }

    /// The arguments a signature allows, and for a change or rework also that it would still
    /// do what was approved.
    pub(crate) fn require_signed_arguments(
        &self,
        root: &WorkflowHeaderFacts,
        pending: &Value,
        arguments: &Value,
    ) -> Result<()> {
        let request = &pending["request"];
        let approved = recorded_effect(pending)?;
        require(
            approved.is_some()
                || !previews(self.method)
                || !request["arguments"]["preview_hash"].is_string(),
            "这份批准没有记录变更的影响，无法核对它是否仍然有效。请重新预演并重新请求决定",
        )?;
        // Other steps and a switch write the instance, so its version from the day of the
        // signature is gone. The plan revision and the control version, which such a request
        // always names, guard the write.
        let mut free = vec![];
        if pending["carried"].is_object() || approved.is_some() {
            free.push("expected_revision");
        }
        if approved.is_some() {
            free.push("preview_hash");
        }
        require(
            request["operation"] == self.method,
            "人类签署不属于该确切请求",
        )?;
        let different = different_fields(&request["arguments"], arguments, &free);
        require(
            different.is_empty(),
            format!(
                "人类签署不属于该确切请求。与批准的内容不同的字段：{}。请原样提交已批准的 arguments，只补 decision_ref",
                different.join("、")
            ),
        )?;
        if let Some(approved) = approved {
            let now = self.engine.decision_effect(root, self.method, arguments)?;
            approved.require_covers(&now)?;
        }
        Ok(())
    }
}

fn recorded_effect(pending: &Value) -> Result<Option<DecisionEffect>> {
    serde_json::from_value(pending["effect"].clone()).map_err(|e| err("storage", e.to_string()))
}

/// The fields that differ, except those that may.
fn different_fields<'a>(approved: &'a Value, given: &'a Value, free: &[&str]) -> Vec<&'a str> {
    [approved, given]
        .into_iter()
        .filter_map(Value::as_object)
        .flat_map(|fields| fields.keys().map(String::as_str))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|key| !free.contains(key) && approved.get(key) != given.get(key))
        .collect()
}

#[derive(Default)]
struct Held {
    step_revision: u64,
    /// The switch writes this step, which moves its revision by one.
    requeued: bool,
    /// It names a preview, which the switch makes out of date.
    previewed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_plan_references_of_a_request_move() {
        let request = json!({"arguments":{"plan_revision_id":"a","changeset":{
            "plan_revision_id":"a","reason":"a"},"other":{"plan_revision_id":"b"}}});
        assert_eq!(
            moved(&request, "a", "c"),
            json!({"arguments":{"plan_revision_id":"c","changeset":{
                "plan_revision_id":"c","reason":"a"},"other":{"plan_revision_id":"b"}}})
        );
    }

    #[test]
    fn an_approval_covers_the_work_it_named_and_no_other() {
        let effect = |work: Value| DecisionEffect {
            consequence: "same".into(),
            at_stake: serde_json::from_value(work).unwrap(),
        };
        let running = json!({"a":{"step":"write","outputs":{}}});
        let delivered = json!({"a":{"step":"write","outputs":{"text":"1"}}});
        let again = json!({"a":{"step":"write","outputs":{"text":"2"}}});
        let covers = |approved: &Value, now: &Value| {
            effect(approved.clone())
                .require_covers(&effect(now.clone()))
                .is_ok()
        };
        assert!(covers(&running, &delivered));
        assert!(covers(&delivered, &delivered));
        assert!(covers(&delivered, &json!({})));
        assert!(!covers(&delivered, &again));
        assert!(!covers(&json!({}), &running));
        let mut wider = effect(running.clone());
        wider.consequence = "other".into();
        assert!(effect(running).require_covers(&wider).is_err());
    }

    #[test]
    fn a_consequence_ignores_progress_but_not_the_document() {
        let preview = json!({"document":{"outputs":{"next":1}},"must_stop":["a"],
            "next":{"arguments":{}},"header_revision":3});
        assert_eq!(
            consequence(&preview),
            json!({"document":{"outputs":{"next":1}}})
        );
    }

    #[test]
    fn a_refusal_names_the_fields_that_differ() {
        let approved = json!({"changeset":{"reason":"a"},"preview_hash":"1","expected_revision":1});
        let given =
            json!({"changeset":{"reason":"b"},"preview_hash":"2","expected_revision":2,"x":1});
        let free = ["preview_hash", "expected_revision"];
        assert_eq!(
            different_fields(&approved, &given, &free),
            ["changeset", "x"]
        );
        assert!(different_fields(&approved, &approved, &[]).is_empty());
    }

    #[test]
    fn a_moved_request_still_names_its_exact_signature() {
        let request = json!({"operation":"x","arguments":{"plan_revision_id":"a"}});
        let signed = json!({"plan_revision_id":"a","request":request});
        let mut pending = json!({"plan_revision_id":"b","request":moved(&request, "a", "b"),
            "carried":{"signed_plan_revision_id":"a",
                "signed_request_digest":configuration_hash(&request)}});
        assert!(signed_request_matches(&signed, &pending));
        let mut forged = signed.clone();
        forged["request"]["operation"] = json!("y");
        assert!(!signed_request_matches(&forged, &pending));
        pending["carried"] = Value::Null;
        assert!(!signed_request_matches(&signed, &pending));
    }
}
