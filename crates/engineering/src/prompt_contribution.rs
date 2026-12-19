//! Engineering-owned prompt text: workspace hygiene, test execution and
//! private-rebase recovery instructions. The kernel only names the prompt slot.
use devdesk_core::{PromptFacts, PromptSlot};
use devdesk_domain::WORKSPACE_RUNTIME_DIRECTORY;
use serde_json::{Value, json};

pub(crate) fn contribute(slot: PromptSlot, facts: &PromptFacts<'_>, target: &mut Value) {
    match slot {
        PromptSlot::StepObservation => observation(facts, target),
        PromptSlot::StepInput => step_input(facts, target),
    }
}

fn observation(facts: &PromptFacts<'_>, context: &mut Value) {
    context["workspace_policy"] = json!({
        "source_directory":"/work",
        "runtime_directory":WORKSPACE_RUNTIME_DIRECTORY,
        "dependency_cache_directory":format!("{WORKSPACE_RUNTIME_DIRECTORY}/shared"),
        "cache_scope":"dataset-wide dependency downloads and fixed-image tools; active session installations are private",
        "runtime_environment_variable":"DEVDESK_RUNTIME_DIR",
        "instructions":"Keep downloaded browsers, package installations, virtual environments, caches, model weights and build output outside /work, including evidence directories. Use DEVDESK_RUNTIME_DIR and the configured package-manager paths; for npm use npm install --prefix \"$DEVDESK_RUNTIME_DIR/node\" instead of installing into the source directory. Keep only project source, dependency manifests/lockfiles, tests and final acceptance reports/screenshots in /work. Do not copy installed dependencies into Git or evidence. Large intentional project assets must be explicitly declared in snapshot allowed_paths."
    });
    context["test_execution_policy"] = json!({
        "instructions":"Read the repository's existing test instructions and reuse its maintained acceptance entry points before writing a new browser script. Keep formal project regression tests in the repository's normal test locations; they are different from the frozen independent workflow assertions, which the implementation must not modify. Unless the frozen plan assigns another authorized writer, the implementation role maintains formal project regression tests and reusable acceptance entry points; the independent test author stays within its declared validation directory. Independent tests run in a fresh isolated container with read-only source. A dependency installed in the authoring session's runtime directory is unavailable in the independent run. Use dependencies declared by the frozen recipe or files and built-ins available to that run, and write temporary files under the system temp directory. Diagnose dependency, import and startup faults before treating any Red as a business assertion. Browser and server checks must have bounded timeouts and close pages, browsers and child processes in finally blocks. Finish and close one browser run before starting another. Use actual project files or a correctly awaited local server. Verify libraries and fonts before launching. Preserve the actual command observation and source identity for review."
    });
    if facts.authors_independent_check
        && let Some((digest, instructions)) = &facts.check_authoring_guidance
    {
        context["test_execution_policy"]["independent_test_self_check"] =
            json!({"sha256":digest,"instructions":instructions});
    }
}

fn step_input(facts: &PromptFacts<'_>, input: &mut Value) {
    if facts
        .execution
        .rework
        .as_ref()
        .is_some_and(|rework| rework.assessment["private_rebase"].is_object())
    {
        input["private_rebase_instructions"] = json!({
            "bundle":format!("{WORKSPACE_RUNTIME_DIRECTORY}/delivery-rebase/frozen.bundle"),
            "git":format!("{WORKSPACE_RUNTIME_DIRECTORY}/delivery-rebase/git"),
            "instructions":"The approved recovery plan authorizes Git rebase in a private scratch repository only. Use the supplied git executable via its absolute path, or prepend its directory to PATH for this command group. Clone the local bundle into a fresh directory outside /work. The bundle contains refs/heads/source and refs/heads/target; verify both SHAs and the common ancestor from rework.assessment.private_rebase. Rebase source onto the exact target, resolving any conflicts according to the architect's instructions. Verify the scratch HEAD descends from the frozen target. Transfer the resolved files within the approved conflict scope back into /work. Preserve frozen tests and other files. Record the actual rebase and resulting Git identities in the implementation report. The Host verifies, snapshots, tests and publishes. Never run Git ref changes or push from /work."
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devdesk_domain::StepExecution;

    fn execution(rework: Option<Value>) -> StepExecution {
        let mut value = json!({
            "id":"e1","workflow_instance_id":"w1","workflow_revision_id":"r1","path":"p",
            "step":"s","round":1,"sequence":1,"status":"queued","input_digest":"d",
            "inputs":{},"outputs":{},"agent_revision_id":null,"session_id":null,
            "turn_id":null,"tool_call_id":null,"started":null,"finished":null,"reason":""
        });
        if let Some(rework) = rework {
            value["rework"] = rework;
        }
        serde_json::from_value(value).unwrap()
    }

    fn facts(
        execution: &StepExecution,
        authors_independent_check: bool,
        guidance: Option<(String, String)>,
    ) -> PromptFacts<'_> {
        PromptFacts {
            execution,
            authors_independent_check,
            check_authoring_guidance: guidance,
        }
    }

    #[test]
    fn observation_carries_workspace_and_test_policy() {
        let execution = execution(None);
        let mut context = json!({});
        contribute(
            PromptSlot::StepObservation,
            &facts(&execution, false, None),
            &mut context,
        );
        assert_eq!(context["workspace_policy"]["source_directory"], "/work");
        assert!(context["test_execution_policy"]["instructions"].is_string());
        assert!(context["test_execution_policy"]["independent_test_self_check"].is_null());
    }

    #[test]
    fn self_check_guidance_needs_both_an_authoring_step_and_guidance() {
        let execution = execution(None);
        let guidance = Some(("abc".to_owned(), "check it".to_owned()));
        let mut with = json!({});
        contribute(
            PromptSlot::StepObservation,
            &facts(&execution, true, guidance.clone()),
            &mut with,
        );
        assert_eq!(
            with["test_execution_policy"]["independent_test_self_check"]["sha256"],
            "abc"
        );
        let mut without = json!({});
        contribute(
            PromptSlot::StepObservation,
            &facts(&execution, false, guidance),
            &mut without,
        );
        assert!(without["test_execution_policy"]["independent_test_self_check"].is_null());
    }

    #[test]
    fn private_rebase_instructions_follow_the_rework_assessment() {
        let plain = execution(None);
        let mut input = json!({});
        contribute(
            PromptSlot::StepInput,
            &facts(&plain, false, None),
            &mut input,
        );
        assert!(input["private_rebase_instructions"].is_null());

        let rebase = execution(Some(json!({
            "previous_execution_id":"e0","reason":"x","outputs":{},
            "assessment":{"private_rebase":{"source":"a","target":"b"}}
        })));
        contribute(
            PromptSlot::StepInput,
            &facts(&rebase, false, None),
            &mut input,
        );
        assert!(
            input["private_rebase_instructions"]["bundle"]
                .as_str()
                .unwrap()
                .ends_with("frozen.bundle")
        );
    }
}
