use super::*;

#[cfg(test)]
fn tool_binding() -> RuntimeBinding {
    let mut binding: RuntimeBinding = serde_json::from_value(json!({
        "installation":{"id":"fixture","key":{"provider":"codex","version":"fixture","os":"linux","arch":"aarch64"},"artifact":{"kind":"docker_image","image_id":format!("sha256:{}","a".repeat(64))},"source":"fixture","license":"test"},
        "adapter_version":"codex-app-server/v1+build.0000000000000000","model":"fixture",
        "tool_policy":"read_only","work_type":"discussion","configuration_digest":"fixture"
    }))
    .unwrap();
    let schema = json!({"type":"object"});
    binding.agent_configuration = Some(AgentExecutionConfiguration {
        context_protocol: None,
        integration_lock: Some(IntegrationLock {
            domain_tools: vec![serde_json::from_value(json!({
                "id": "shop.order-validate:1", "type": "tool", "definition_id": "shop.order-validate",
                "scope": "global", "name": "Order validation", "version": 1, "supersedes": null,
                "content_hash": "hash", "refs": {}, "immutable": false, "revision": 1, "created_at": 0,
                "data": {"qualified_name": "shop.order-validate", "implementation": "domain",
                         "handler": "shop.order.validate", "input_schema": schema,
                         "output_schema": schema, "capabilities": []}
            }))
            .unwrap()],
            ..Default::default()
        }),
        agent_instance_id: "fixture".into(),
        agent_revision_id: "fixture".into(),
        composition_hash: "fixture".into(),
        model_revision_id: "fixture".into(),
        harness_revision_id: "fixture".into(),
        model_provider: "openai".into(),
        model_parameters: Default::default(),
        tool_revisions: vec![],
    });
    binding
}

#[test]
fn a_domain_tool_is_advertised_to_the_provider_like_a_kernel_tool() {
    let mut binding = tool_binding();
    let schema = json!({"type":"object"});
    let advertised = dynamic_tools(&binding).unwrap();
    assert_eq!(advertised.len(), 1);
    // The provider function name uses portable characters, as for a kernel tool.
    assert_eq!(advertised[0]["name"], "devdesk_shop_order-validate");
    assert_eq!(advertised[0]["inputSchema"], schema);
    // Pi and the Host MCP bridge exclude domain tools in discussion turns, matching platform tools.
    assert!(pi::tool_definitions(&binding).unwrap().is_empty());
    binding.work_type = WorkType::Workflow;
    let workflow_tools = pi::tool_definitions(&binding).unwrap();
    assert_eq!(workflow_tools.len(), 1);
    assert_eq!(workflow_tools[0]["name"], "devdesk_shop_order-validate");

    let lock = binding
        .agent_configuration
        .as_mut()
        .unwrap()
        .integration_lock
        .as_mut()
        .unwrap();
    let mut unbound = lock.domain_tools[0].clone();
    unbound.data["qualified_name"] = json!("unbound_fixture");
    lock.unbound_tools.push(unbound);
    assert_eq!(
        dynamic_tools(&binding).unwrap()[0]["name"],
        "unbound_fixture"
    );
    binding.installation.key.provider = HarnessProvider::Dsh;
    assert_eq!(dynamic_tools(&binding).unwrap(), workflow_tools);
}

#[test]
fn workflow_lint_advertises_only_the_frozen_draft_contract_to_pi_and_dsh() {
    crate::factory_bundle::initialize().unwrap();
    let mut binding = tool_binding();
    let source: Value = serde_json::from_str(include_str!(
        "../../../../kernel/core/tools/builtin-tool-spec-lint-v2.json"
    ))
    .unwrap();
    let lock = binding
        .agent_configuration
        .as_mut()
        .unwrap()
        .integration_lock
        .as_mut()
        .unwrap();
    let mut record = lock.domain_tools.pop().unwrap();
    record.data = source["data"].clone();
    record.id = "builtin-tool-spec-lint:2".to_string();
    record.name = "Validate Specification".into();
    lock.platform_tools.push(record);
    let frozen = binding.agent_configuration.clone();
    for provider in [HarnessProvider::Pi, HarnessProvider::Dsh] {
        binding.installation.key.provider = provider;
        binding.work_type = WorkType::Workflow;
        let tools = if provider == HarnessProvider::Pi {
            pi::tool_definitions(&binding).unwrap()
        } else {
            dynamic_tools(&binding).unwrap()
        };
        let tool = &tools[0];
        assert_eq!(tool["name"], "devdesk_spec_lint");
        assert!(
            tool["description"]
                .as_str()
                .unwrap()
                .contains("delivery_ref")
        );
        let schema = &tool["inputSchema"];
        // A whole draft, or edits of the one already checked: which of the two is the
        // handler's to refuse, since providers do not take a top-level alternative.
        assert_eq!(schema["required"], json!(["delivery_ref"]));
        assert!(schema.get("oneOf").is_none());
        assert_eq!(schema["properties"].as_object().unwrap().len(), 3);
        assert_eq!(schema["additionalProperties"], false);
        for given in ["value", "edits"] {
            assert!(schema["properties"][given]["description"].is_string());
        }
        for role in [WorkType::Orchestration, WorkType::Discussion] {
            binding.work_type = role;
            assert_eq!(
                dynamic_tools(&binding).unwrap()[0]["inputSchema"],
                source["data"]["input_schema"]
            );
        }
    }
    assert_eq!(json!(binding.agent_configuration), json!(frozen));
}

#[cfg(test)]
#[test]
fn managed_binding_survives_a_compatible_rebuild_and_checks_frozen_permission_assets() {
    let provider = HarnessProvider::Codex;
    let mut binding: RuntimeBinding = serde_json::from_value(json!({
        "installation":{"id":"fixture","key":{"provider":"codex","version":"fixture","os":"linux","arch":"aarch64"},"artifact":{"kind":"docker_image","image_id":format!("sha256:{}","a".repeat(64))},"source":"fixture","license":"test"},
        "adapter_version":"codex-app-server/v1+build.0000000000000000","model":"fixture",
        "tool_policy":"read_only","work_type":"discussion","configuration_digest":"fixture"
    })).unwrap();
    let layer = ResolvedPermission {
        reference: PermissionRef {
            revision_id: "fixture".into(),
        },
        policy: PermissionPolicy {
            filesystem: FilesystemPermission::FullAccess,
            network: NetworkPermission::Enabled,
            tools: ToolPermission::AllAvailable,
        },
        sources: vec![],
    };
    binding.permissions = Some(
        permissions::compile_resolved_permissions(
            provider,
            ExecutionScope {
                work_type: WorkType::Discussion,
                writable_paths: vec![],
                read_only_paths: vec![],
            },
            layer.clone(),
            layer,
            ApprovalPolicy::Never,
        )
        .unwrap(),
    );
    assert_ne!(binding.adapter_version, managed_adapter_identity(provider));
    validate_managed_adapter(&binding).unwrap();
    let mut without_assets = binding.clone();
    without_assets.permissions = None;
    assert_eq!(
        validate_managed_adapter(&without_assets).unwrap_err().code,
        "permission_asset_mismatch"
    );
    for incompatible in [
        "dsh-sdk/v1+build.0000000000000000",
        "codex-app-server/v2+build.0000000000000000",
        "codex-app-server/v1+build.0000",
    ] {
        let mut changed = binding.clone();
        changed.adapter_version = incompatible.into();
        assert_eq!(
            validate_managed_adapter(&changed).unwrap_err().code,
            "runtime_adapter_incompatible"
        );
    }
    binding
        .permissions
        .as_mut()
        .unwrap()
        .enforcement
        .asset_digests
        .clear();
    assert_eq!(
        validate_managed_adapter(&binding).unwrap_err().code,
        "permission_asset_mismatch"
    );
}

#[cfg(test)]
#[test]
fn prompt_snapshot_preserves_handoffs_but_reuses_only_the_same_provider_history() {
    let mut snapshot = Snapshot {
        id: "snapshot".into(),
        project_id: Some("project".into()),
        kind: "conversation_input".into(),
        content: json!({
            "source_session":"session",
            "messages":[{"content":"human requirements".repeat(4096)}],
            "turns":[{"id":"previous-turn"}],
            "context_references":[{"snapshot_id":"inherited-material"}]
        })
        .to_string(),
        documents: vec!["document".into()],
        inherited_from: Some("inherited".into()),
        capture: SnapshotCapture::default(),
        runtime_bindings: vec![],
        execution_instances: vec!["execution".into()],
    };
    let original = serde_json::to_value(&snapshot).unwrap();
    for resumed in [None, Some("another-session")] {
        let prompt = prompt_snapshot(&snapshot, resumed).unwrap();
        assert!(prompt["content"]["messages"][0]["content"].is_string());
        assert_eq!(prompt["content"]["turns"][0]["id"], "previous-turn");
    }
    let prompt = prompt_snapshot(&snapshot, Some("session")).unwrap();
    assert!(prompt["content"]["messages"].is_null());
    assert!(prompt["content"]["turns"].is_null());
    assert_eq!(
        prompt["content"]["history_in_provider_thread"]["messages"]["count"],
        1
    );
    assert_eq!(prompt["documents"], original["documents"]);
    assert_eq!(
        prompt["execution_instances"],
        original["execution_instances"]
    );
    assert_eq!(prompt["inherited_from"], original["inherited_from"]);
    assert_eq!(
        prompt["content"]["context_references"][0]["snapshot_id"],
        "inherited-material"
    );
    assert!(prompt.get("runtime_bindings").is_none());
    assert!(prompt.to_string().len() < 1024);
    assert_eq!(serde_json::to_value(&snapshot).unwrap(), original);
    snapshot.content = "Unstructured inherited requirements".into();
    assert_eq!(
        prompt_snapshot(&snapshot, Some("session")).unwrap()["content"],
        snapshot.content
    );
}

#[cfg(test)]
#[test]
fn failed_preparation_keeps_missing_protocol_distinct_from_an_actual_journal() {
    let root = tempfile::tempdir().unwrap();
    let project = id();
    let session = id();
    let operation = id();
    let coordinator = root
        .path()
        .join("projects")
        .join(project)
        .join("execution/sessions")
        .join(&session)
        .join("coordinator");
    fs::create_dir_all(&coordinator).unwrap();
    let lookup = SessionPath { session: &session };
    assert!(lookup.log(root.path(), &operation).unwrap().is_none());
    let path = coordinator.join(format!("{operation}.jsonl"));
    fs::write(&path, "{\"direction\":\"send\"}\n").unwrap();
    assert_eq!(lookup.log(root.path(), &operation).unwrap(), Some(path));
    assert!(lookup.log(root.path(), "../unknown").is_err());
}
#[cfg(test)]
#[test]
fn detached_session_journal_does_not_require_a_project_directory() {
    let root = tempfile::tempdir().unwrap();
    let session = id();
    let operation = id();
    let lookup = SessionPath { session: &session };
    assert!(lookup.log(root.path(), &operation).unwrap().is_none());
    let coordinator = SqliteStore::global_discussion_path(root.path())
        .unwrap()
        .join("execution/sessions")
        .join(&session)
        .join("coordinator");
    fs::create_dir_all(&coordinator).unwrap();
    let journal = coordinator.join(format!("{operation}.jsonl"));
    fs::write(&journal, "{\"direction\":\"receive\"}\n").unwrap();
    assert_eq!(lookup.log(root.path(), &operation).unwrap(), Some(journal));
    assert!(!root.path().join("projects").exists());
}
