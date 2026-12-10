//! End-to-end verification of the executable L1 Platform Extension SPI.
//! Exercises `PlatformExtension`, `WorkspaceLeaseProvider`, `ExtensionStateStore`,
//! `CoreInputProvider`, `HookDispatcher`, `ProvidedInput`, and `core_adapters`
//! without modifying `devdesk-core`.
#[path = "../../../tests/support/runtime.rs"]
mod runtime;

use devdesk_adapters::{FileArtifacts, SqliteStore, core_adapters};
use devdesk_core::{
    CoreInputProvider, Engine, ExtensionContext, ExtensionDescriptor, ExtensionReconcileOutcome,
    ExtensionStateStore, ExtensionToolPlan, ExtensionToolResult, HookDispatcher, PlatformExtension,
    PlatformToolRequest, RegisteredHandler, ToolSemantics, WorkspaceLeaseProvider,
    concurrency::ReadSet,
    domain_protocol::Capabilities,
    extensions::{Hook, ProvidedInput},
    ports::{DomainReader, FrozenResourceLease},
    provide_core_input, register_core_input_provider, register_platform_extension,
    register_workspace_lease_provider, validate_core_input_selection, workspace_lease_provider,
};
use devdesk_domain::{
    ErrorCode, FrozenResourceHandle, FrozenResourceSource, Result, err_code, require,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

struct MockExtension {
    ticks: AtomicUsize,
}

impl PlatformExtension for MockExtension {
    fn id(&self) -> &'static str {
        "mock.ext"
    }

    fn descriptors(&self) -> Vec<ExtensionDescriptor> {
        vec![ExtensionDescriptor {
            id: "mock.ext",
            version: 1,
            handlers: vec![RegisteredHandler {
                name: "mock.ext.echo",
                semantics: ToolSemantics::standard(),
            }],
            core_inputs: vec!["mock.ext.selection"],
            core_input_selections: vec!["mock.ext.selection"],
            hooks: vec![Hook {
                name: "mock_hook",
                core: None,
            }],
            resources: vec!["mock_templates"],
            provided_inputs: vec![ProvidedInput {
                name: "mock_config",
                source: "mock_config_provider",
            }],
            protected_workspace_paths: vec![".mock-meta"],
            privileged: true,
        }]
    }

    fn prepare_tool(
        &self,
        _ctx: &ExtensionContext<'_>,
        request: &PlatformToolRequest,
    ) -> Result<ExtensionToolPlan> {
        let key = request.arguments["key"]
            .as_str()
            .ok_or_else(|| err_code(ErrorCode::InvalidParams, "missing key"))?;
        Ok(ExtensionToolPlan {
            plan: json!({"key": key, "payload": request.arguments["payload"]}),
            read_set: ReadSet::default(),
            changes: Vec::new(),
        })
    }

    fn execute_tool(
        &self,
        ctx: &ExtensionContext<'_>,
        _request: &PlatformToolRequest,
        plan: &Value,
    ) -> Result<ExtensionToolResult> {
        let key = plan["key"].as_str().unwrap_or("default");
        let saved = ctx
            .state()
            .extension_state_put(self.id(), key, None, &plan["payload"])?;
        Ok(ExtensionToolResult::Completed(json!({
            "key": saved.key,
            "revision": saved.revision,
            "payload": saved.value,
        })))
    }

    fn reconcile_tool(
        &self,
        ctx: &ExtensionContext<'_>,
        _request: &PlatformToolRequest,
        plan: &Value,
    ) -> Result<ExtensionReconcileOutcome> {
        let key = plan["key"].as_str().unwrap_or("default");
        match ctx.state().extension_state_get(self.id(), key)? {
            Some(record) => Ok(ExtensionReconcileOutcome::Completed(json!({
                "key": record.key,
                "revision": record.revision,
                "payload": record.value,
            }))),
            None => Ok(ExtensionReconcileOutcome::Unknown(
                "mock state not observed".into(),
            )),
        }
    }

    fn tick_stage(&self, ctx: &ExtensionContext<'_>) -> Result<bool> {
        let n = self.ticks.fetch_add(1, Ordering::SeqCst) + 1;
        ctx.state()
            .extension_state_put(self.id(), "tick_count", None, &json!(n))?;
        Ok(true)
    }

    fn dispatch_rpc(
        &self,
        ctx: &ExtensionContext<'_>,
        method: &str,
        params: Value,
    ) -> Result<Option<Value>> {
        if method != "mock.ext.ping" {
            return Ok(None);
        }
        let ticks = ctx
            .state()
            .extension_state_get(self.id(), "tick_count")?
            .map(|r| r.value)
            .unwrap_or(json!(0));
        Ok(Some(json!({
            "pong": params["message"],
            "ticks": ticks,
        })))
    }

    fn resolve_provided_input(
        &self,
        _ctx: &ExtensionContext<'_>,
        input_name: &str,
        project_configuration: &Value,
    ) -> Result<Option<Value>> {
        if input_name == "mock_config" {
            Ok(Some(json!({
                "resolved_by": self.id(),
                "override": project_configuration["mock_override"],
            })))
        } else {
            Ok(None)
        }
    }
}

struct MockCoreInputProvider;

impl CoreInputProvider for MockCoreInputProvider {
    fn validate_selection(&self, selection: &Value) -> Result<()> {
        require(
            selection["scope"].as_str().is_some(),
            "mock selection requires scope string",
        )
    }

    fn provide(&self, input: &Value, selection: Option<&Value>) -> Result<Value> {
        Ok(json!({
            "input": input,
            "scope": selection.and_then(|s| s["scope"].as_str()),
        }))
    }
}

struct MockWorkspaceProvider;

impl WorkspaceLeaseProvider for MockWorkspaceProvider {
    fn extension_id(&self) -> &'static str {
        "mock.ext/1"
    }

    fn mount_read_only(
        &self,
        _root: &Path,
        lease: &FrozenResourceLease,
        payload: &Value,
        metadata_dir: &Path,
    ) -> Result<PathBuf> {
        let dir = metadata_dir.join("mock-ro");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("version.txt"),
            format!(
                "{}:{}",
                lease.handle.version,
                payload["tag"].as_str().unwrap_or("")
            ),
        )
        .unwrap();
        Ok(dir)
    }

    fn mount_writable(
        &self,
        _root: &Path,
        _lease: &FrozenResourceLease,
        payload: &Value,
    ) -> Result<PathBuf> {
        let path = PathBuf::from(
            payload["path"]
                .as_str()
                .ok_or_else(|| err_code(ErrorCode::InvalidParams, "missing writable path"))?,
        );
        Ok(path)
    }
}

struct MockDomainReader;

impl DomainReader for MockDomainReader {
    fn read(&self, _project: &str, _handler: &str, input: Value) -> Result<Value> {
        Ok(input)
    }

    fn hook(&self, _project: &str, group: &str, hook: &str, input: Value) -> Result<Option<Value>> {
        if group == "mock.ext/1" && hook == "mock_hook" {
            Ok(Some(json!({"hook_echo": input["value"]})))
        } else {
            Ok(None)
        }
    }

    fn resource(
        &self,
        _project: &str,
        group: &str,
        collection: &str,
        key: &str,
    ) -> Result<Option<(String, String)>> {
        if group == "mock.ext/1" && collection == "mock_templates" && key == "default" {
            Ok(Some(("sha256:mock".into(), "template-body".into())))
        } else {
            Ok(None)
        }
    }
}

#[test]
fn mock_extension_exercises_full_l1_spi_without_core_changes() {
    let ext = Arc::new(MockExtension {
        ticks: AtomicUsize::new(0),
    });
    register_platform_extension(ext.clone()).unwrap();
    register_core_input_provider("mock.ext.selection", Arc::new(MockCoreInputProvider));
    register_workspace_lease_provider(Arc::new(MockWorkspaceProvider));

    // 1. Capabilities and protected workspace paths automatically reflect the registered extension.
    let caps = Capabilities::current();
    let published = caps
        .extensions
        .iter()
        .find(|e| e.id == "mock.ext")
        .expect("mock.ext published in capabilities");
    assert_eq!(published.reference(), "mock.ext/1");
    assert!(published.handlers.contains(&"mock.ext.echo"));
    assert!(published.core_inputs.contains(&"mock.ext.selection"));
    assert!(published.hooks.contains(&"mock_hook"));
    assert_eq!(published.provided_inputs, ["mock_config"]);
    assert_eq!(
        devdesk_core::protected_workspace_paths(&[".codex"], Some(&["mock.ext/1"])),
        vec![".mock-meta", ".codex"]
    );

    // 2. CoreInputProvider validates and resolves extension-specific core_selection.
    assert!(validate_core_input_selection("mock.ext.selection", &json!({})).is_err());
    validate_core_input_selection("mock.ext.selection", &json!({"scope": "warehouse"})).unwrap();
    let core_value = provide_core_input(
        "mock.ext.selection",
        &json!({"sku": "A1"}),
        Some(&json!({"scope": "warehouse"})),
    )
    .unwrap();
    assert_eq!(core_value["scope"], "warehouse");

    // 3. Domain-neutral core_adapters constructs Harness + ToolExecutor without engineering adapters.
    let dir = tempfile::tempdir().unwrap();
    let core = core_adapters(dir.path()).unwrap();
    const PROJECT: &str = "550e8400-e29b-41d4-a716-446655440000";
    let store = Arc::new(SqliteStore::open_project(dir.path(), PROJECT).unwrap());
    let artifacts = Arc::new(FileArtifacts::new(dir.path().to_path_buf()));
    let mut adapters = runtime::adapters();
    adapters.harness = core.harness;
    let mut engine = Engine::new(store.clone(), artifacts.clone(), adapters)
        .with_tool_executor(core.tool_executor);
    engine.domain_reader = Some(Arc::new(MockDomainReader));

    // 4. ExtensionStateStore OCC + tick_extensions + dispatch_extension_rpc.
    assert!(engine.tick_extensions().unwrap());
    let rpc = engine
        .dispatch_extension_rpc("mock.ext.ping", json!({"message": "hello"}))
        .unwrap()
        .expect("mock.ext claims mock.ext.ping");
    assert_eq!(rpc["pong"], "hello");
    assert!(rpc["ticks"].as_u64().unwrap() >= 1);
    assert!(
        engine
            .dispatch_extension_rpc("unknown.method", json!({}))
            .unwrap()
            .is_none()
    );

    // 5. prepare_tool -> execute_tool -> reconcile_tool through extension_for_handler.
    let handler_ext = devdesk_core::extension_for_handler("mock.ext.echo").unwrap();
    let ctx = engine.extension_context(Some(PROJECT));
    let request: PlatformToolRequest = serde_json::from_value(json!({
        "execution_id": "exec-1",
        "instance_id": "wf-1",
        "project_id": PROJECT,
        "owner_id": "owner-1",
        "definition": {
            "qualified_name": "mock.ext.echo",
            "implementation": "platform",
            "handler": "mock.ext.echo",
            "input_schema": {"type": "object"},
            "output_schema": {"type": "object"}
        },
        "arguments": {"key": "order-42", "payload": {"status": "shipped"}},
        "runtime": null,
        "permissions": null
    }))
    .unwrap();
    let prepared = handler_ext.prepare_tool(&ctx, &request).unwrap();
    let executed = handler_ext
        .execute_tool(&ctx, &request, &prepared.plan)
        .unwrap();
    assert_eq!(
        executed,
        ExtensionToolResult::Completed(json!({
            "key": "order-42",
            "revision": 1,
            "payload": {"status": "shipped"}
        }))
    );
    let reconciled = handler_ext
        .reconcile_tool(&ctx, &request, &prepared.plan)
        .unwrap();
    assert_eq!(
        reconciled,
        ExtensionReconcileOutcome::Completed(json!({
            "key": "order-42",
            "revision": 1,
            "payload": {"status": "shipped"}
        }))
    );

    // 6. ProvidedInput resolution via extension_for_group.
    let provided = devdesk_core::extension_for_group("mock.ext/1")
        .unwrap()
        .resolve_provided_input(&ctx, "mock_config", &json!({"mock_override": "fast"}))
        .unwrap()
        .unwrap();
    assert_eq!(
        provided,
        json!({"resolved_by": "mock.ext", "override": "fast"})
    );

    // 7. HookDispatcher invokes package hook & reads resource collection.
    let hooks = HookDispatcher::new(&MockDomainReader);
    assert_eq!(
        hooks
            .invoke("mock-project", "mock_hook", json!({"value": 99}))
            .unwrap(),
        Some(json!({"hook_echo": 99}))
    );
    assert_eq!(
        hooks
            .resource("mock-project", "mock_templates", "default")
            .unwrap(),
        Some(("sha256:mock".into(), "template-body".into()))
    );

    // 8. Multi-slot WorkspaceLeaseProvider materializes ExtensionWorkspace leases cleanly.
    let lease_provider = workspace_lease_provider("mock.ext/1").unwrap();
    let writable_dir = dir.path().join("mock-write");
    fs::create_dir_all(&writable_dir).unwrap();
    let payload = json!({"tag": "v7", "path": writable_dir});
    let lease = FrozenResourceLease {
        handle: FrozenResourceHandle {
            project_id: "mock-project".into(),
            owner_id: "owner-1".into(),
            version: "rev-1".into(),
            source: FrozenResourceSource::ExtensionWorkspace {
                extension: "mock.ext/1".into(),
                workspace_kind: "mock_dir".into(),
                payload: payload.clone(),
            },
        },
        operation_id: "op-1".into(),
        session_id: "sess-1".into(),
        artifact: None,
        exclusive_write: false,
    };
    let ro_mount = lease_provider
        .mount_read_only(dir.path(), &lease, &payload, dir.path())
        .unwrap();
    assert_eq!(
        fs::read_to_string(ro_mount.join("version.txt")).unwrap(),
        "rev-1:v7"
    );
    let rw_mount = lease_provider
        .mount_writable(dir.path(), &lease, &payload)
        .unwrap();
    assert_eq!(rw_mount, writable_dir);

    // 9. ExtensionStateStore rejects stale OCC revisions with ErrorCode::RevisionConflict.
    let conflict = store
        .extension_state_put("mock.ext", "order-42", Some(0), &json!({"stale": true}))
        .unwrap_err();
    assert!(conflict.is(ErrorCode::RevisionConflict));

    // 10. Metadata-driven privilege flag works generically for any L1 extension without prefix checks.
    devdesk_adapters::register_core_extensions();
    assert!(devdesk_core::extension_is_privileged("mock.ext/1"));
    assert!(!devdesk_core::extension_is_privileged("core.workspace/1"));
}
