use super::*;

const ERRORS: &str =
    include_str!("../../../../tests/fixtures/replay/arch-utilities/tool-errors.json");

pub(super) fn permissions(
    provider: HarnessProvider,
    filesystem: FilesystemPermission,
    writable: &[&str],
) -> ExecutionPermissions {
    let layer = |filesystem: FilesystemPermission| ResolvedPermission {
        reference: PermissionRef {
            revision_id: "fixture".into(),
        },
        policy: PermissionPolicy {
            filesystem,
            network: NetworkPermission::Enabled,
            tools: ToolPermission::AllAvailable,
        },
        sources: vec![],
    };
    crate::permissions::compile_resolved_permissions(
        provider,
        ExecutionScope {
            work_type: WorkType::Workflow,
            writable_paths: writable.iter().map(|p| (*p).to_owned()).collect(),
            read_only_paths: vec![],
        },
        layer(filesystem),
        layer(FilesystemPermission::FullAccess),
        ApprovalPolicy::Never,
    )
    .unwrap()
}

fn lease(exclusive_write: bool) -> ports::FrozenResourceLease {
    ports::FrozenResourceLease {
        handle: FrozenResourceHandle {
            project_id: "project".into(),
            owner_id: "task".into(),
            version: "a".repeat(40),
            source: FrozenResourceSource::ExtensionWorkspace {
                extension: "sample.files/1".into(),
                workspace_kind: "tree".into(),
                payload: json!({}),
            },
        },
        operation_id: "operation".into(),
        session_id: "session".into(),
        artifact: None,
        exclusive_write,
    }
}

fn sdk() -> DomainSdkMount {
    DomainSdkMount {
        mounts: vec![
            ("sdk".into(), "/opt/devdesk/toolchain/sdk/domain".into()),
            ("schemas".into(), "/opt/devdesk/toolchain/schemas".into()),
        ],
        sdk_target: "/opt/devdesk/toolchain/sdk/domain".into(),
        launcher: "launcher".into(),
    }
}

fn context(
    provider: HarnessProvider,
    p: &ExecutionPermissions,
    workspace: Option<&ports::FrozenResourceLease>,
    sdk: Option<&DomainSdkMount>,
) -> Value {
    describe(&Environment {
        permissions: p,
        tools: &tool_visibility::derive(provider, p),
        bridged: &[json!({"name":"devdesk_workflow_outputs_read"})],
        workspace,
        history: workspace
            .filter(|lease| lease.exclusive_write)
            .map(|_| "compare with baseline"),
        working_directory: "/work/.",
        sdk,
        private_scratch: None,
    })
}

#[test]
fn the_workspace_statement_follows_the_lease() {
    let p = permissions(HarnessProvider::Pi, FilesystemPermission::ReadOnly, &[]);
    let none = context(HarnessProvider::Pi, &p, None, None);
    assert_eq!(none["workspace"]["mounted"], false);
    assert!(none["workspace"]["path"].is_null());
    assert_eq!(none["domain_sdk"]["available"], false);

    let read = context(HarnessProvider::Pi, &p, Some(&lease(false)), Some(&sdk()));
    assert_eq!(read["workspace"]["path"], "/work");
    assert_eq!(read["workspace"]["access"], "read_only");
    assert_eq!(read["workspace"]["version"], "a".repeat(40));
    assert!(read["workspace"]["writable_paths"].is_null());
    assert!(read["workspace"]["history"].is_null());

    let p = permissions(
        HarnessProvider::Pi,
        FilesystemPermission::FullAccess,
        &["src"],
    );
    let write = context(HarnessProvider::Pi, &p, Some(&lease(true)), Some(&sdk()));
    assert_eq!(write["workspace"]["access"], "write");
    assert_eq!(write["workspace"]["writable_paths"], json!(["src"]));
    assert_eq!(write["workspace"]["history"], "compare with baseline");
    assert_eq!(write["domain_sdk"]["command"], "devdesk-domain");
}

/// Refusals and missing paths recorded in the last run, against the context the
/// same role now starts with.
#[test]
fn recorded_tool_and_path_errors_are_answered_by_the_context() {
    let recorded: Vec<Value> = serde_json::from_str(ERRORS).unwrap();
    let denied: Vec<&Value> = recorded
        .iter()
        .filter(|e| {
            e["message"]
                .as_str()
                .is_some_and(|m| m.contains("frozen DevDesk Permission denies"))
        })
        .collect();
    assert_eq!(denied.len(), 4);
    for error in denied {
        let provider: HarnessProvider = serde_json::from_value(error["harness"].clone()).unwrap();
        let tool = error["tool"].as_str().unwrap();
        let p = permissions(provider, FilesystemPermission::ReadOnly, &[]);
        let view = tool_visibility::derive(provider, &p);
        assert!(!view.allowed.contains(&tool), "{tool}");
        let context = context(provider, &p, Some(&lease(false)), Some(&sdk()));
        let available = context["tools"]["available_native_tools"]
            .as_array()
            .unwrap();
        assert!(!available.iter().any(|name| name == tool), "{tool}");
        let arguments = view.pi_arguments(&[]).join(" ");
        assert!(!arguments.contains(tool), "{arguments}");
    }
    // Paths that do not exist and a private package fetched from a public
    // registry were recorded in the run report, not as tool frames.
    let p = permissions(HarnessProvider::Codex, FilesystemPermission::ReadOnly, &[]);
    let context = context(
        HarnessProvider::Codex,
        &p,
        Some(&lease(false)),
        Some(&sdk()),
    );
    assert_eq!(
        context["domain_sdk"]["schemas"],
        "/opt/devdesk/toolchain/schemas"
    );
    assert!(
        context["domain_sdk"]["rule"]
            .as_str()
            .unwrap()
            .contains("never run npm install")
    );
    assert!(
        context["workspace"]["paths"]
            .as_str()
            .unwrap()
            .contains("List a directory before")
    );
    assert!(
        context["messages"]
            .as_str()
            .unwrap()
            .contains("only after you end this turn")
    );
}
