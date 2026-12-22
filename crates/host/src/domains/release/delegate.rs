//! A decision a manager took under the grant a person gave when submitting in
//! silent mode. It is valid only as long as that grant was, names the person it
//! acts for, and is never read as a person's signature.
use super::*;
use devdesk_domain::StepExecution;

/// The grant of the root workflow, as its JSON record keeps it.
fn grant(engine: &Engine, step: &StepExecution) -> Option<Value> {
    let read = |id: &str| WorkflowHeaderFacts::read(engine, id).ok();
    let own = read(&step.workflow_instance_id)?;
    let root = if own.instance.root_instance_id == own.record.id {
        own
    } else {
        read(&own.instance.root_instance_id)?
    };
    Some(root.record.data["approval_grant"].clone()).filter(Value::is_object)
}

/// Whether a grant authorised a decision taken at `at`.
pub(super) fn authorised(grant: &Value, at: u64) -> bool {
    grant["mode"] == "silent"
        && grant["granted_by"]["subject_id"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        && grant["granted_at"].as_u64().is_some_and(|t| t <= at)
        && grant["revoked_at"].as_u64().is_none_or(|t| at < t)
}

/// The run may act without a person right now.
pub(super) fn live(engine: &Engine, root: &str) -> Result<Option<Value>> {
    let h = WorkflowHeaderFacts::read(engine, root)?;
    Ok(Some(h.record.data["approval_grant"].clone()).filter(|g| authorised(g, now())))
}

fn agent(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(|id| id.rsplit_once(':').map_or(id, |(id, _)| id))
        .filter(|id| !id.is_empty())
}

/// Producer, reviewer and the deciding manager are three identities.
fn separate(decision: &Value, producer: Option<&str>) -> bool {
    let Some(decider) = agent(&decision["actor"]["agent_revision_id"])
        .or_else(|| agent(&decision["actor"]["agent_instance"]))
    else {
        return false;
    };
    producer.is_none_or(|p| agent(&json!(p)) != Some(decider))
        && decision["opinion"]["reviewers"]
            .as_array()
            .is_some_and(|rows| {
                rows.iter()
                    .all(|r| agent(&r["agent_revision_id"]) != Some(decider))
            })
}

fn sound(decision: &Value, grant: &Value, step: &StepExecution) -> bool {
    let opinion = &decision["opinion"];
    let at = decision["at"]
        .as_u64()
        .or_else(|| decision["confirmed_at"].as_u64())
        .or_else(|| opinion["computed_at"].as_u64());
    decision["actor"]["kind"] == "delegate"
        && decision["actor"]["on_behalf_of"] == grant["granted_by"]
        && at.is_some_and(|at| authorised(grant, at))
        && opinion["conclusion"] == "accept"
        && opinion["subject"]["execution_id"] == step.id
        && step
            .outputs
            .get("result")
            .is_some_and(|output| opinion["subject"]["output_id"] == *output)
        && separate(decision, step.agent_revision_id.as_deref())
}

pub(super) fn valid(engine: &Engine, step: &StepExecution, decision: &Value) -> bool {
    decision["actor"]["kind"] == "delegate"
        && grant(engine, step).is_some_and(|grant| sound(decision, &grant, step))
}

/// Whose authority a stored decision carries.
pub(super) fn authority(decision: &Value) -> &Value {
    if decision["actor"]["kind"] == "delegate" {
        &decision["actor"]["on_behalf_of"]
    } else {
        &decision["operator"]
    }
}

/// How every page names the decision: by a person, or by a manager for one.
pub(super) fn shown(proof: &Value) -> Value {
    let data = &proof["data"];
    if data["actor"]["kind"] == "delegate" {
        json!({"kind":"delegate","agent":data["actor"]["agent_instance"],
            "on_behalf_of":data["actor"]["on_behalf_of"]["subject_id"]})
    } else {
        json!({"kind":"human","subject":data["operator"]["subject_id"]})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step() -> StepExecution {
        serde_json::from_value(json!({"id":"run","workflow_instance_id":"root","workflow_revision_id":"w",
            "path":"p","step":"check","round":1,"sequence":1,"status":"completed","input_digest":"d",
            "inputs":{},"outputs":{"result":"out"},"agent_revision_id":"maker:3","session_id":null,
            "turn_id":null,"tool_call_id":null,"started":null,"finished":null,"reason":""}))
        .unwrap()
    }

    fn grant() -> Value {
        json!({"mode":"silent","granted_by":{"subject_id":"local-owner","source":"host"},
            "granted_at":10,"request_id":"r","covers_delegations":true,"revoked_at":null})
    }

    fn decision() -> Value {
        json!({"actor":{"kind":"delegate","agent_instance":"manager:1","session_id":"s",
                "on_behalf_of":grant()["granted_by"]},"at":20,
            "opinion":{"conclusion":"accept","subject":{"execution_id":"run","output_id":"out"},
                "reviewers":[{"role":"r","agent_revision_id":"checker:2","execution_id":"e"}]}})
    }

    #[test]
    fn a_delegated_decision_rests_on_a_live_grant_an_accepting_opinion_and_three_identities() {
        let (step, grant) = (step(), grant());
        assert!(sound(&decision(), &grant, &step));
        for (pointer, value) in [
            ("/actor/kind", json!("human")),
            ("/actor/on_behalf_of/subject_id", json!("other")),
            ("/actor/agent_instance", json!("maker:9")),
            ("/actor/agent_instance", json!("checker:1")),
            ("/actor/agent_instance", json!("")),
            ("/opinion/conclusion", json!("needs_decision")),
            ("/opinion/subject/output_id", json!("older")),
            ("/at", json!(5)),
        ] {
            let mut wrong = decision();
            *wrong.pointer_mut(pointer).unwrap() = value.clone();
            assert!(!sound(&wrong, &grant, &step), "{pointer} {value}");
        }
        assert!(!sound(&decision(), &Value::Null, &step));
    }

    #[test]
    fn revoking_the_grant_stops_later_decisions_and_keeps_earlier_ones() {
        let (step, mut grant) = (step(), grant());
        grant["revoked_at"] = json!(21);
        assert!(sound(&decision(), &grant, &step));
        grant["revoked_at"] = json!(20);
        assert!(!sound(&decision(), &grant, &step));
        assert!(!authorised(&grant, now()));
    }

    #[test]
    fn a_delegated_decision_is_never_shown_as_a_signature_of_a_person() {
        let proof = json!({"data":decision()});
        assert_eq!(shown(&proof)["kind"], "delegate");
        assert_eq!(shown(&proof)["on_behalf_of"], "local-owner");
        assert_eq!(authority(&proof["data"])["subject_id"], "local-owner");
        let person = json!({"data":{"actor":{"kind":"human"},"operator":{"subject_id":"p"}}});
        assert_eq!(shown(&person), json!({"kind":"human","subject":"p"}));
    }
}
