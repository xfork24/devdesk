//! Built-in software engineering extension module (`engineering.git/1` and `engineering.tests/1`).
//!
//! Registers engineering platform handlers, domain-neutral `ToolSemantics`, kernel inputs,
//! extension hooks, and `.git` workspace metadata protection into `devdesk-core`'s dynamic
//! platform registry (P4 / M-3).
use devdesk_core::{
    ExtensionDescriptor, ReconciliationKind, RegisteredHandler, ToolSemantics,
    extensions::{Hook, ProvidedInput, ProvidedSource},
};
use devdesk_domain::{Result, err};
use serde_json::Value;
use std::sync::OnceLock;

pub const ENGINEERING_GIT: &str = "engineering.git/1";
pub const ENGINEERING_TESTS: &str = "engineering.tests/1";

/// Descriptor for the `engineering.git/1` extension group.
pub fn git_extension() -> ExtensionDescriptor {
    ExtensionDescriptor {
        id: "engineering.git",
        version: 1,
        handlers: vec![
            RegisteredHandler {
                name: "workspace.current",
                semantics: ToolSemantics::read_only(),
            },
            RegisteredHandler {
                name: "workspace.snapshot",
                semantics: ToolSemantics {
                    produces_workspace_snapshot: true,
                    ..ToolSemantics::standard()
                },
            },
            RegisteredHandler {
                name: "workspace.checkpoint",
                semantics: ToolSemantics {
                    produces_workspace_snapshot: true,
                    is_workspace_checkpoint: true,
                    ..ToolSemantics::standard()
                },
            },
            RegisteredHandler {
                name: "workspace.target",
                semantics: ToolSemantics::standard(),
            },
            RegisteredHandler {
                name: "git.source.publish",
                semantics: ToolSemantics {
                    reconciliation: ReconciliationKind::SourcePublication,
                    ..ToolSemantics::standard()
                },
            },
            RegisteredHandler {
                name: "git.delivery.open",
                semantics: ToolSemantics {
                    reconciliation: ReconciliationKind::DeliveryOpen,
                    ..ToolSemantics::standard()
                },
            },
            RegisteredHandler {
                name: "git.delivery.merge",
                semantics: ToolSemantics {
                    reconciliation: ReconciliationKind::DeliveryMerge,
                    ..ToolSemantics::standard()
                },
            },
            RegisteredHandler {
                name: "git.candidate",
                semantics: ToolSemantics::standard(),
            },
            RegisteredHandler {
                name: "git.advance",
                semantics: ToolSemantics::standard(),
            },
            RegisteredHandler {
                name: "git.publish",
                semantics: ToolSemantics {
                    requires_network: true,
                    reconciliation: ReconciliationKind::RemotePublish,
                    ..ToolSemantics::standard()
                },
            },
        ],
        core_inputs: vec!["engineering.git.head", "engineering.git.snapshot"],
        core_input_selections: vec!["engineering.git.snapshot"],
        hooks: vec![
            Hook {
                name: "worktree_branch",
                core: None,
            },
            Hook {
                name: "pull_request_creation",
                core: None,
            },
        ],
        resources: vec![],
        provided_inputs: vec![],
        protected_workspace_paths: vec![".git"],
    }
}

/// Descriptor for the `engineering.tests/1` extension group.
pub fn tests_extension() -> ExtensionDescriptor {
    ExtensionDescriptor {
        id: "engineering.tests",
        version: 1,
        handlers: vec![
            RegisteredHandler {
                name: "tests.run",
                semantics: ToolSemantics {
                    read_only_agent_call: true,
                    requires_runtime_lease: true,
                    supports_test_recovery: true,
                    ..ToolSemantics::standard()
                },
            },
            RegisteredHandler {
                name: "tests.project",
                semantics: ToolSemantics {
                    optional_when_input_field_null: Some(("test_configuration", "regression")),
                    ..ToolSemantics::standard()
                },
            },
        ],
        core_inputs: vec![],
        core_input_selections: vec![],
        hooks: vec![Hook {
            name: "test_discovery",
            core: Some("engineering.git.snapshot"),
        }],
        resources: vec!["reporters", "authoring_guidance"],
        provided_inputs: vec![ProvidedInput {
            name: "test_configuration",
            source: ProvidedSource::VerificationConfiguration,
        }],
        protected_workspace_paths: vec![],
    }
}

/// All built-in engineering extension descriptors.
pub fn descriptors() -> Vec<ExtensionDescriptor> {
    vec![git_extension(), tests_extension()]
}

static REGISTERED: OnceLock<()> = OnceLock::new();

/// Registers the engineering extension groups with `devdesk-core` (idempotent).
pub fn register() {
    REGISTERED.get_or_init(|| {
        for descriptor in descriptors() {
            let reference = descriptor.reference();
            if devdesk_core::extensions::extension_group(&reference).is_none() {
                devdesk_core::register_extension(descriptor)
                    .expect("engineering extension descriptors must register cleanly");
            }
        }
    });
}

/// Interprets an opaque project connection payload for packages requiring `engineering.git/1`.
pub fn git_connection(connection: &Value) -> Result<(String, String)> {
    let field = |name: &str, missing: &str| {
        connection[name]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| err("domain_contract", missing))
    };
    Ok((
        field("repository", "连接缺少仓库")?,
        field("mainline", "连接缺少目标分支")?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engineering_descriptors_register_and_protect_git_only_when_enabled() {
        let mut registry = devdesk_core::PlatformRegistry::kernel_only();
        assert!(!registry.handler_known("git.publish"));
        assert!(!registry.handler_known("tests.run"));
        for descriptor in descriptors() {
            registry.register_extension(descriptor).unwrap();
        }
        assert!(registry.handler_known("git.publish"));
        assert!(registry.handler_known("tests.run"));
        assert_eq!(
            registry
                .protected_workspace_paths(&[".codex", ".agents"], Some(&["engineering.git/1"])),
            vec![".git", ".codex", ".agents"]
        );
        assert_eq!(
            registry.protected_workspace_paths(&[".codex", ".agents"], Some(&[])),
            vec![".codex", ".agents"]
        );
    }

    #[test]
    fn process_registration_is_idempotent() {
        register();
        register();
        assert!(devdesk_core::handler_known("workspace.snapshot"));
        assert!(devdesk_core::handler_known("tests.run"));
    }
}
