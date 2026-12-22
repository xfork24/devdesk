//! What this extension tells an Agent about its container: whether version
//! control works there, and how a local test run differs from the managed one.
use devdesk_core::extension_spi::EnvironmentFacts;
use serde_json::{Value, json};

/// The reporter the managed runner mounts for itself, see `execution/command_tests.rs`.
const MANAGED_REPORTER: &str = "/run/devdesk/test-reporter.mjs";

fn version_control(facts: &EnvironmentFacts<'_>) -> Value {
    let mut described = json!({
        "metadata_available":false,
        "rule":"Git metadata is masked or absent in this container, so git status, log, diff, show and rev-parse all fail. Do not run them. The checked-out commit is workspace.version; compare files against the frozen inputs, and take revision and diff evidence from the platform snapshots and receipts in your inputs. Commits, branches and pushes are platform operations.",
    });
    if facts.workspace.is_none() {
        described["rule"] = json!(
            "No repository is mounted here. Git commands have nothing to work on; use the receipts and snapshots in your inputs as repository evidence."
        );
    }
    if let Some(scratch) = facts.private_scratch {
        described["private_scratch"] = json!(scratch);
    }
    described
}

fn tests(facts: &EnvironmentFacts<'_>) -> Value {
    let local = if !facts.shell {
        json!({"available":false,
            "instead":"This session has no command shell. Read the source and the platform's test and acceptance reports for the exact revision, and list what you could not verify."})
    } else if !facts.temporary_files {
        json!({"available":false,
            "instead":"Nothing can be written here, not even under /tmp. Do not run SDK check, test or build, or bundled tests that need temporary files. Read the platform's test and acceptance reports for the exact revision, use only in-memory checks, and list what you could not verify."})
    } else {
        json!({"available":true,
            "entry":"Run the project's own test files with the runner's built-in reporter, for a Node project: node --test --test-reporter=tap <test files>.",
            "evidence":"A local run is your own check. It issues no platform receipt."})
    };
    json!({
        "local":local,
        "managed":{
            "run_by":"The platform runs the registered test command after your step and issues the receipt.",
            "reporter":MANAGED_REPORTER,
            "rule":"That reporter exists only inside the managed run. Do not pass it to a local command or copy the managed command line.",
        },
    })
}

pub(crate) fn describe(facts: &EnvironmentFacts<'_>) -> Vec<(&'static str, Value)> {
    vec![
        ("version_control", version_control(facts)),
        ("tests", tests(facts)),
    ]
}

#[cfg(test)]
mod tests_of_statements {
    use super::*;

    fn facts(shell: bool, temporary_files: bool) -> EnvironmentFacts<'static> {
        EnvironmentFacts {
            workspace: None,
            shell,
            temporary_files,
            private_scratch: None,
        }
    }

    #[test]
    fn the_local_entry_is_offered_only_where_it_can_run() {
        assert_eq!(tests(&facts(true, true))["local"]["available"], true);
        for (shell, temporary) in [(true, false), (false, true), (false, false)] {
            let local = &tests(&facts(shell, temporary))["local"];
            assert_eq!(local["available"], false);
            assert!(local["entry"].is_null() && local["instead"].is_string());
        }
        // The path that failed four times locally is named as the managed run's own.
        let managed = &tests(&facts(true, true))["managed"];
        assert_eq!(managed["reporter"], MANAGED_REPORTER);
        assert!(
            managed["rule"]
                .as_str()
                .unwrap()
                .contains("only inside the managed run")
        );
    }

    #[test]
    fn version_control_is_absent_and_an_approved_scratch_is_the_only_exception() {
        let plain = version_control(&facts(true, true));
        assert_eq!(plain["metadata_available"], false);
        assert!(plain["private_scratch"].is_null());
        let scratch = version_control(&EnvironmentFacts {
            private_scratch: Some("rebase in the supplied bundle"),
            ..facts(true, true)
        });
        assert_eq!(scratch["private_scratch"], "rebase in the supplied bundle");
    }
}
