//! A decision a manager took under the grant a person gave when submitting in
//! silent mode. It is valid only as long as that grant was, names the person it
//! acts for, and is never read as a person's signature.
use super::*;
use devdesk_domain::StepExecution;

/// The run may act without a person right now.
pub(super) fn live(engine: &Engine, root: &str) -> Result<Option<Value>> {
    if !engine.silent_run(root)? {
        return Ok(None);
    }
    Ok(engine.effective_approval_grant(root)?.map(|g| json!(g)))
}

/// Whether the kernel still recognises a stored confirmation as a decision taken
/// under a grant. The rule itself is `devdesk_domain::delegate_signature`.
pub(super) fn valid(engine: &Engine, step: &StepExecution, decision: &Value) -> bool {
    decision["actor"]["kind"] == "delegate"
        && WorkflowHeaderFacts::read(engine, &step.workflow_instance_id)
            .and_then(|h| engine.confirmation_stands(&h.instance.root_instance_id, decision, step))
            .unwrap_or(false)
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

    fn decision() -> Value {
        json!({"actor":{"kind":"delegate","agent_instance":"manager:1","session_id":"s",
                "on_behalf_of":{"subject_id":"local-owner","source":"host"}},"at":20,
            "opinion":{"conclusion":"accept","subject":{"execution_id":"run","output_id":"out"},
                "reviewers":[{"role":"r","agent_revision_id":"checker:2","execution_id":"e"}]}})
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
