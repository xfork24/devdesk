//! What people decided stays decided when a run is switched to another harness or model.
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

/// The two operations whose arguments name a preview. Its hash covers the plan revision, so
/// after a switch the same consequences are compared instead of the same hash.
fn previews(operation: &str) -> bool {
    matches!(operation, "workflow.change.apply" | "workflow.step.rework")
}

/// Drops what a runtime switch renews: revisions and the hashes over them.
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
                            | "replanning"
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
    /// The hash of a fresh preview of an approved change or rework, and a digest of what it
    /// would do that does not depend on the plan revision.
    fn decision_effect(
        &self,
        root: &WorkflowHeaderFacts,
        operation: &str,
        arguments: &Value,
    ) -> Result<(Value, String)> {
        let mut query = arguments.clone();
        query["id"] = json!(root.record.id);
        query["instance_id"] = json!(root.record.id);
        let preview = if operation == "workflow.change.apply" {
            self.preview_native_workflow_change(&query)?
        } else {
            self.preview_native_rework(&query)?
        };
        // The work a change replaces, and all work of the child workflows, as the hash of
        // a preview covers them. A rework preview lists its steps itself.
        let affected = &preview["affected"];
        let members = self.live_members(WorkflowHeaderFacts::read(self, &root.record.id)?)?;
        let work = members
            .iter()
            .flat_map(|member| member.instance.steps.iter())
            .filter(|step| {
                step.workflow_instance_id != root.record.id
                    || affected
                        .as_array()
                        .is_some_and(|steps| steps.iter().any(|key| *key == step.step))
            })
            .map(|step| (&step.id, &step.status, &step.input_digest, &step.outputs))
            .collect::<Vec<_>>();
        let effect = configuration_hash(&(without_revisions(&preview), work));
        Ok((preview["preview_hash"].clone(), effect))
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
            if held.effect.is_some()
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
            if let Some(effect) = held.effect {
                carried["effect"] = json!(effect);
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
        let signed = pending.data["carried"]["effect"].as_str();
        let hash = &arguments["preview_hash"];
        if previews(operation) && (signed.is_some() || hash.is_string()) {
            // A decision whose preview is outdated already cannot be used either way.
            let Ok((now, effect)) = self.engine.decision_effect(root, operation, arguments) else {
                return Ok(None);
            };
            if signed.map_or(now != *hash, |signed| signed != effect) {
                return Ok(None);
            }
            held.effect = Some(effect);
        }
        Ok(Some(held))
    }

    /// The arguments a signature allows, and for a moved change or rework also that it would
    /// still do exactly what was approved.
    pub(crate) fn require_signed_arguments(
        &self,
        root: &WorkflowHeaderFacts,
        pending: &Value,
        arguments: &Value,
    ) -> Result<()> {
        let request = &pending["request"];
        let mut allowed = request["arguments"].clone();
        let mut given = arguments.clone();
        let effect = pending["carried"]["effect"].as_str();
        if pending["carried"].is_object() {
            // The switch wrote the instance, so its version from the day of the signature
            // is gone. The plan revision and the control version, which a moved request
            // always names, guard the write.
            for arguments in [&mut allowed, &mut given] {
                if let Some(fields) = arguments.as_object_mut() {
                    fields.remove("expected_revision");
                    if effect.is_some() {
                        fields.remove("preview_hash");
                    }
                }
            }
        }
        require(
            request["operation"] == self.method && allowed == given,
            "人类签署不属于该确切请求",
        )?;
        if let Some(effect) = effect {
            let (_, now) = self.engine.decision_effect(root, self.method, arguments)?;
            require(now == effect, "批准之后流程已有其他变化，请重新请求决定")?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Held {
    step_revision: u64,
    /// The switch writes this step, which moves its revision by one.
    requeued: bool,
    effect: Option<String>,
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
