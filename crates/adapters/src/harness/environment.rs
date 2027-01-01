//! The environment block of the first-turn context: what is mounted, which tools
//! work and where the offline SDK is. It is built from the values the container
//! is started with, never from what a skill remembers about them.
use super::*;
use devdesk_core::extension_spi::EnvironmentFacts;

/// When a message sent to a running Agent reaches it. The only statement of
/// this rule: change it here when delivery during a turn becomes possible.
const MESSAGE_DELIVERY: &str = "Messages from an operator or another Agent sent while you work are queued. They reach you only after you end this turn, as the input of the next one. If you wait for an answer, end the turn; polling or repeating a request inside it cannot deliver the answer.";

const PATH_RULE: &str = "Paths quoted in inputs, receipts or skills may belong to another tree or to files still to be written. List a directory before opening a file you have not seen, and treat a missing file as absent instead of trying variants.";

pub(super) struct Environment<'a> {
    pub permissions: &'a ExecutionPermissions,
    pub tools: &'a tool_visibility::ToolView,
    /// The Host tools this provider is given.
    pub bridged: &'a [Value],
    pub workspace: Option<&'a ports::FrozenResourceLease>,
    /// How the writer can compare its work with what the task started from.
    pub history: Option<&'a str>,
    pub working_directory: &'a str,
    pub sdk: Option<&'a DomainSdkMount>,
    pub private_scratch: Option<&'a str>,
}

fn workspace(e: &Environment<'_>) -> Value {
    let Some(lease) = e.workspace else {
        return json!({
            "mounted":false,
            "meaning":"No project files were supplied to this session. /work holds only this context. A workspace reference in an input is an identifier and does not make files readable. If the task needs files, report the missing mount instead of guessing their content.",
        });
    };
    let mut described = match &lease.handle.source {
        FrozenResourceSource::Artifact { .. } => json!({
            "path":"/work/artifact","kind":"sealed_file","access":"read_only",
        }),
        FrozenResourceSource::ExtensionWorkspace { .. } => json!({
            "path":"/work","kind":"file_tree",
            "access":if lease.exclusive_write {"write"} else {"read_only"},
        }),
    };
    described["mounted"] = json!(true);
    described["version"] = json!(lease.handle.version);
    described["working_directory"] = json!(e.working_directory);
    if lease.exclusive_write {
        described["writable_paths"] = json!(e.permissions.scope.writable_paths);
        described["read_only_paths"] = json!(e.permissions.scope.read_only_paths);
    }
    if let Some(history) = e.history {
        described["history"] = json!(history);
    }
    described["paths"] = json!(PATH_RULE);
    described
}

pub(super) fn describe(e: &Environment<'_>) -> Value {
    let policy = &e.permissions.harness.policy;
    let facts = EnvironmentFacts {
        workspace: e.workspace,
        shell: e.tools.allows_shell(),
        // A provider sandbox in read-only mode covers /tmp as well.
        temporary_files: policy.filesystem != FilesystemPermission::ReadOnly,
        private_scratch: e.private_scratch,
    };
    let mut environment = json!({
        "workspace":workspace(e),
        "tools":e.tools.describe(e.permissions, e.bridged),
        "domain_sdk":toolchain::describe(e.sdk, facts.shell),
        "messages":MESSAGE_DELIVERY,
    });
    for extension in devdesk_core::registered_platform_extensions() {
        for (subject, statement) in extension.describe_environment(&facts) {
            environment[subject] = statement;
        }
    }
    environment
}

#[cfg(test)]
#[path = "environment_tests.rs"]
mod tests;
