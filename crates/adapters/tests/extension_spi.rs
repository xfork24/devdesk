//! End-to-end verification of the executable L1 Platform Extension SPI.
//! Exercises `PlatformExtension`, `WorkspaceLeaseProvider`, `ExtensionStateStore`,
//! `CoreInputProvider`, `HookDispatcher`, `ProvidedInput`, and `core_adapters`
//! without modifying `devdesk-core`.
#[path = "../../../tests/support/runtime.rs"]
mod runtime;

use devdesk_adapters::{FileArtifacts, SqliteStore, core_adapters};
use devdesk_core::{
    CoreInputProvider, Engine, EntityStore, ExtensionContext, ExtensionDescriptor,
    ExtensionReconcileOutcome, ExtensionStateStore, ExtensionToolPlan, ExtensionToolResult,
    HookDispatcher, PlatformExtension, PlatformToolRequest, RegisteredHandler, ResourceCommitStore,
    RuntimeQueueStore, SchedulingStage, ToolSemantics, WorkflowReadStore, WorkspaceLeaseProvider,
    concurrency::{PreparedChangeSet, ReadSet, ResourceChange, ResourceKey, ResourceVersion},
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

#[test]
fn extension_state_commits_share_revisions_with_the_extension_port() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path()).unwrap();
    let state_key = "活动/\n\u{0001}\u{0000}😀";
    let state = ResourceKey::extension_state("mock.ext", state_key);
    let other = ResourceKey::extension_state("other.ext", state_key);
    let keys = [state.clone(), other.clone()];
    let initial = store
        .extension_state_put("mock.ext", state_key, Some(0), &json!({"n": 1}))
        .unwrap();
    let snapshots = store.read_resources(&keys).unwrap();
    assert_eq!(snapshots[0].revision, initial.revision);
    assert_eq!(
        snapshots[0].value.as_ref().unwrap()["value"],
        json!({"n": 1})
    );
    assert_eq!(snapshots[1].revision, 0);

    let prepared = PreparedChangeSet {
        command_id: "update-extension-state".into(),
        fingerprint: "updates-and-deletes-extension-state".into(),
        read_set: ReadSet::new(vec![
            ResourceVersion {
                resource: state.clone(),
                revision: initial.revision,
            },
            ResourceVersion {
                resource: other.clone(),
                revision: 0,
            },
        ])
        .unwrap(),
        changes: vec![
            ResourceChange {
                resource: other,
                value: json!({"value": {"n": 2}}),
            },
            ResourceChange {
                resource: state,
                value: Value::Null,
            },
        ],
        result: Value::Null,
        time: 123,
    };
    let receipt = store.commit_changes(&prepared).unwrap();
    assert_eq!(
        store.commit_changes(&prepared).unwrap().cursor,
        receipt.cursor
    );
    let snapshots = store.read_resources(&keys).unwrap();
    assert_eq!(snapshots[0].revision, initial.revision + 1);
    assert!(snapshots[0].value.is_none());
    let other_record = store
        .extension_state_get("other.ext", state_key)
        .unwrap()
        .unwrap();
    assert_eq!(other_record.revision, 1);
    assert_eq!(other_record.updated_at, 123);

    let recreated = store
        .extension_state_put("mock.ext", state_key, Some(0), &json!({"n": 3}))
        .unwrap();
    assert_eq!(recreated.revision, initial.revision + 2);
    let mut stale = prepared;
    stale.command_id = "stale-extension-state".into();
    let conflict = store.commit_changes(&stale).unwrap_err();
    assert!(conflict.is(ErrorCode::RevisionConflict));
    assert_eq!(
        store.extension_state_get("mock.ext", state_key).unwrap(),
        Some(recreated)
    );
    assert_eq!(
        store.extension_state_get("other.ext", state_key).unwrap(),
        Some(other_record)
    );
}

impl PlatformExtension for MockExtension {
    fn id(&self) -> &str {
        "mock.ext"
    }

    fn descriptors(&self) -> Vec<ExtensionDescriptor> {
        vec![ExtensionDescriptor {
            id: "mock.ext".into(),
            version: 1,
            handlers: vec![RegisteredHandler {
                name: "mock.ext.echo".into(),
                semantics: ToolSemantics::standard(),
            }],
            core_inputs: vec!["mock.ext.selection".into()],
            core_input_selections: vec!["mock.ext.selection".into()],
            hooks: vec![Hook {
                name: "mock_hook".into(),
                core: None,
            }],
            resources: vec!["mock_templates".into()],
            provided_inputs: vec![ProvidedInput {
                name: "mock_config".into(),
                source: "mock_config_provider".into(),
            }],
            protected_workspace_paths: vec![".mock-meta".into()],
            privileged: true,
            satisfies: Vec::new(),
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
    fn extension_id(&self) -> &str {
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
    assert!(published.handlers.contains(&"mock.ext.echo".into()));
    assert!(published.core_inputs.contains(&"mock.ext.selection".into()));
    assert!(published.hooks.contains(&"mock_hook".into()));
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

#[test]
fn extension_ledger_scopes_operations_resources_and_predicates() {
    let dir = tempfile::tempdir().unwrap();
    let project = "b699fb42-bc1e-45e6-9c08-34e059ac411d";
    let store = Arc::new(SqliteStore::open_project(dir.path(), project).unwrap());
    let apply = |command: &str, changes: Vec<(ResourceKey, u64, Value)>| {
        let versions = changes
            .iter()
            .map(|(resource, revision, _)| ResourceVersion {
                resource: resource.clone(),
                revision: *revision,
            })
            .collect();
        store.commit_changes(&PreparedChangeSet {
            command_id: command.into(),
            fingerprint: command.into(),
            read_set: ReadSet::new(versions).unwrap(),
            changes: changes
                .into_iter()
                .map(|(resource, _, value)| ResourceChange { resource, value })
                .collect(),
            result: Value::Null,
            time: 1,
        })
    };
    apply("project", vec![(ResourceKey::new("project", project), 0, json!({
        "id":project,"title":"Extension ledger","workspace":"unused","execution_mode":"live",
        "concurrency":4,"revision":1,"workspace_definition":null
    }))]).unwrap();
    let operation_key = |extension| {
        ResourceKey::new(
            "extension_operation",
            json!([extension, project, "operation"]).to_string(),
        )
    };
    let resource_key = |extension| {
        ResourceKey::new(
            "extension_resource",
            json!([extension, project, "resource"]).to_string(),
        )
    };
    let operation = |extension, runnable, blocking, revision| {
        json!({
            "id":"operation","extension_id":extension,"project_id":project,"owner_id":"owner",
            "kind":"prepare","dedup_key":"same-dedup-key","action":{"data":extension},
            "status":"extension_defined","runnable":runnable,"blocking":blocking,"reason":"","revision":revision
        })
    };
    let resource = |extension| {
        json!({
            "id":"resource","extension_id":extension,"project_id":project,"owner_id":"owner",
            "resource_type":"slot","unique_key":"same-resource-key","operation_id":"operation",
            "affects_catalog":false,"immutable_delete":true,"data":{"marker":extension},"revision":1
        })
    };
    let first = "example.first";
    let second = "mock.ext";
    let doomed_id = "d3d85093-4a0c-4d3e-8f18-9cb4a3859337";
    let entity_key = devdesk_domain::domain_entity_key(project, doomed_id);
    let type_ref = "example.second/item@1";
    let payload = json!({
        "id": doomed_id, "project_id": project, "type_ref": type_ref, "revision": 1, "relations": {}
    });
    let owned_state = ResourceKey::extension_state(second, "owned-state");
    let mut second_operation = operation(second, false, true, 1);
    second_operation["owner_id"] = json!(doomed_id);
    let mut second_resource = resource(second);
    second_resource["owner_id"] = json!(doomed_id);
    apply(
        "prepare",
        vec![
            (operation_key(first), 0, operation(first, true, false, 1)),
            (operation_key(second), 0, second_operation.clone()),
            (resource_key(first), 0, resource(first)),
            (resource_key(second), 0, second_resource),
            (
                owned_state.clone(),
                0,
                json!({"value":{"marker":"owned"},"project_id":project,"owner_id":doomed_id}),
            ),
            (
                ResourceKey::new("governance", &entity_key),
                0,
                json!({
                    "id": entity_key, "type": "domain_entity", "definition_id": doomed_id,
                    "scope": format!("project:{project}"), "name": "Purge test", "version": 1,
                    "content_hash": "fixture", "refs": {}, "data": {"payload": payload.to_string()},
                    "immutable": false, "revision": 1, "created_at": 1
                }),
            ),
        ],
    )
    .unwrap();
    assert!(
        store
            .scheduling_hints()
            .unwrap()
            .stages
            .contains(&SchedulingStage::Extensions)
    );
    let keys = [
        ResourceKey::new(
            "extension_ops_runnable_page",
            json!([first, project, ""]).to_string(),
        ),
        ResourceKey::new(
            "extension_ops_runnable_page",
            json!([second, project, ""]).to_string(),
        ),
        ResourceKey::new(
            "extension_op_by_dedup",
            json!([first, project, "same-dedup-key"]).to_string(),
        ),
        ResourceKey::new(
            "extension_resource_by_owner",
            json!([second, project, "slot", doomed_id]).to_string(),
        ),
        ResourceKey::new("domain_project_busy", project),
    ];
    let facts = store.read_resources(&keys).unwrap();
    assert_eq!(facts[0].value, Some(json!(["operation"])));
    assert_eq!(facts[1].value, Some(json!([])));
    assert_eq!(facts[2].value.as_ref().unwrap()["action"]["data"], first);
    assert_eq!(facts[3].value.as_ref().unwrap()["data"]["marker"], second);
    assert_eq!(
        facts[4].value.as_ref().unwrap()["package_change_blocked"],
        true
    );

    apply(
        "finish-first",
        vec![(operation_key(first), 1, operation(first, false, false, 2))],
    )
    .unwrap();
    let facts_after = store.read_resources(&keys).unwrap();
    assert_eq!(facts_after[0].value, Some(json!([])));
    assert_eq!(facts_after[0].revision, facts[0].revision + 1);
    assert_eq!(facts_after[1].revision, facts[1].revision);
    assert_eq!(facts_after[4].value, facts[4].value);
    assert!(
        !store
            .scheduling_hints()
            .unwrap()
            .stages
            .contains(&SchedulingStage::Extensions)
    );
    let stale = apply(
        "stale-first",
        vec![(operation_key(first), 1, operation(first, true, true, 2))],
    )
    .unwrap_err();
    assert!(stale.is(ErrorCode::RevisionConflict));
    let purge = json!({"id": doomed_id, "revision": 1, "type_ref": type_ref});
    let busy = store.purge_domain_work(&purge, &|_| Ok(())).unwrap_err();
    assert_eq!(busy.code, "domain_entity_busy");
    second_operation["blocking"] = json!(false);
    second_operation["revision"] = json!(2);
    apply(
        "finish-second",
        vec![(operation_key(second), 1, second_operation.clone())],
    )
    .unwrap();
    assert_eq!(
        store.read_resources(&keys).unwrap()[4]
            .value
            .as_ref()
            .unwrap()["package_change_blocked"],
        false
    );
    devdesk_engineering::register();
    let engine = Engine::new(
        store.clone(),
        Arc::new(FileArtifacts::new(dir.path().into())),
        runtime::adapters(),
    );
    let mock = MockExtension {
        ticks: AtomicUsize::new(0),
    };
    let ctx = engine.extension_context(Some(project));
    let connection = std::thread::scope(|scope| {
        let tick = scope.spawn(|| mock.tick_stage(&ctx).unwrap());
        let command = devdesk_core::Command {
            command_id: "engineering-connect".into(),
            target: Some(project.into()),
            expected_revision: Some(1),
            payload: json!({"repository":"fixture/repo","mainline":"main"}),
        };
        let result = engine.execute("repository.connect", command).unwrap();
        assert!(tick.join().unwrap());
        result
    });
    let engineering_id = connection["operation_id"].as_str().unwrap();
    let engineering = devdesk_engineering::operation_key(project, engineering_id);
    let before = store
        .read_resources(std::slice::from_ref(&engineering))
        .unwrap()
        .remove(0);
    assert_eq!(before.value.as_ref().unwrap()["runnable"], true);
    assert!(
        store
            .scheduling_hints()
            .unwrap()
            .stages
            .contains(&SchedulingStage::Extensions)
    );
    let retained = devdesk_core::id();
    let engineering_extension = devdesk_engineering::STORAGE_EXTENSION;
    let mut engineering_operation = operation(engineering_extension, true, true, 1);
    let mut engineering_resource = resource(engineering_extension);
    engineering_operation["owner_id"] = json!(retained);
    engineering_resource["owner_id"] = json!(retained);
    let root_record = |owner: &str| {
        let id = devdesk_core::id();
        let value = json!({
            "id": id, "type": "workflow_instance", "definition_id": id,
            "scope": format!("project:{project}"), "name": "Terminal workflow", "version": 1,
            "content_hash": "fixture", "refs": {},
            "data": {"owner_id":owner,"root_instance_id":id,"status":"completed","steps":[]},
            "immutable": false, "revision": 1, "created_at": 1
        });
        (ResourceKey::new("governance", id), 0, value)
    };
    apply(
        "terminal-work-items",
        vec![
            root_record(&retained),
            root_record(doomed_id),
            (
                operation_key(engineering_extension),
                0,
                engineering_operation.clone(),
            ),
            (resource_key(engineering_extension), 0, engineering_resource),
            (
                ResourceKey::extension_state(engineering_extension, "owned-state"),
                0,
                json!({"value":{"marker":"owned"},"project_id":project,"owner_id":retained}),
            ),
        ],
    )
    .unwrap();
    let store_root = PathBuf::from(store.root());
    let pack_path = |owner: &str| store_root.join("workflows").join(format!("{owner}.pack"));
    store.maintain_terminal_history().unwrap();
    assert!(pack_path(doomed_id).is_file());
    assert!(
        !pack_path(&retained).exists(),
        "the engineering operation still blocks its own archive"
    );

    engineering_operation["runnable"] = json!(false);
    engineering_operation["blocking"] = json!(false);
    engineering_operation["revision"] = json!(2);
    apply(
        "complete-engineering-work",
        vec![(
            operation_key(engineering_extension),
            1,
            engineering_operation,
        )],
    )
    .unwrap();
    store.maintain_terminal_history().unwrap();
    let assert_pack = |owner: &str, extension: &str| {
        let input = fs::File::open(pack_path(owner)).unwrap();
        let mut archive = zip::ZipArchive::new(input).unwrap();
        let database = dir.path().join(format!("{owner}-archived.sqlite3"));
        std::io::copy(
            &mut archive.by_name("feature.sqlite3").unwrap(),
            &mut fs::File::create(&database).unwrap(),
        )
        .unwrap();
        let conn = rusqlite::Connection::open(database).unwrap();
        for table in [
            "extension_operations",
            "extension_resources",
            "extension_state",
        ] {
            let facts = conn
                .prepare(&format!("SELECT extension_id, owner_id FROM {table}"))
                .unwrap()
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(facts, [(extension.to_owned(), owner.to_owned())]);
        }
        let revisions: i64 = conn
            .query_row(
                "SELECT count(*) FROM resource_versions WHERE kind IN ('extension_operation', 'extension_resource', 'extension_state')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(revisions, 3);
    };
    assert_pack(doomed_id, second);
    assert_pack(&retained, engineering_extension);
    let retained_pack = fs::read(pack_path(&retained)).unwrap();

    let receipt = store.purge_domain_work(&purge, &|_| Ok(())).unwrap();
    assert_eq!(receipt, json!({"id":doomed_id,"deleted":true}));
    assert!(!pack_path(doomed_id).exists());
    assert_eq!(fs::read(pack_path(&retained)).unwrap(), retained_pack);
    let records = store
        .read_resources(&[
            operation_key(first),
            operation_key(second),
            resource_key(first),
            resource_key(second),
        ])
        .unwrap();
    assert!(records[0].value.is_some());
    assert!(records[1].value.is_none());
    assert!(records[2].value.is_some());
    assert!(records[3].value.is_none());
    assert!(
        store.read_resources(&[owned_state]).unwrap()[0]
            .value
            .is_none()
    );
    assert!(
        store
            .extension_state_get(second, "tick_count")
            .unwrap()
            .is_some()
    );
    let after = store.read_resources(&[engineering]).unwrap().remove(0);
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.value, before.value);
    second_operation["revision"] = json!(1);
    assert_eq!(
        apply(
            "restore-purged",
            vec![(operation_key(second), 0, second_operation)]
        )
        .unwrap_err()
        .code,
        "not_found"
    );
}
