//! Phase 4 acceptance tests:
//! 1. Domain Protocol v3 declarative `integration_template` + mock ERP/WMS HTTP server
//! 2. Unified Intent-First timeout auto-reconcile (read-only GET, never retries POST) + `operation_evidence` witnessing
//! 3. 5,000+ SKU `domain_entity_index` SQL index lookups (exact, prefix, numeric range)
//! 4. OCC-protected atomic `entities.patch` stock deduction + `artifact_fields` validation
//! 5. Built-in non-Git file workspace extension (`core.workspace/1`)
#![cfg(feature = "test-fixtures")]

#[path = "../../../tests/support/control.rs"]
mod control_fixture;
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
#[path = "../../../tests/support/workflow_intents.rs"]
mod workflow_intents;

use devdesk_adapters::{
    ConfigurationBackend, FileArtifacts, SqliteStore, core_workspace,
    domain_packages::DomainPackages, integrations::NativeTools, noop_execution_adapters,
    register_core_extensions,
};
use devdesk_core::{
    Command, Engine, EntityFilter, EntityIndexFilter, EntityQuery, ExtensionContext,
    InvocationContext, PlatformToolRequest, ResourceCommitStore,
    concurrency::{PreparedChangeSet, ReadSet, ResourceChange, ResourceKey, ResourceVersion},
    ports::{ArtifactStore, DomainEntityTypeSpec, DomainReader, FrozenResourceLease, ToolExecutor},
};
use devdesk_domain::{
    BoundTool, ExecutionPermissions, ExecutionScope, ExternalTool, FrozenResourceHandle,
    FrozenResourceSource, IntegrationAuth, IntegrationBinding, IntegrationDefinition,
    IntegrationSource, MaterialOwner, Origin, References, Scope, SourceDefinition, StepExecution,
    StepExecutionStatus, ToolDefinition, ToolImplementation, ToolInvocation, ToolReceipt, WorkType,
    configuration_hash, err, permission_selection, resolve_permission_lock,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

struct MockWmsServer {
    base_url: String,
    post_count: Arc<AtomicUsize>,
    get_count: Arc<AtomicUsize>,
}

impl MockWmsServer {
    /// Spawns a local HTTP/1.1 mock ERP/WMS server:
    /// - `POST /wms/dispatches`: records `order_id` -> `committed` unless `order_id` starts with `"UNAPPLIED-"`;
    ///   simulates a timeout/dropped response for `order_id` starting with `"TIMEOUT-"` or `"UNAPPLIED-"`.
    /// - `GET /wms/dispatches/<order_id>`: read-only lookup returning `{"status":"committed","order_id":...,"wms_ref":...}`
    ///   or `{"status":"not_found","order_id":...}`.
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(HashMap::<String, String>::new()));
        let post_count = Arc::new(AtomicUsize::new(0));
        let get_count = Arc::new(AtomicUsize::new(0));
        let state_bg = state.clone();
        let post_bg = post_count.clone();
        let get_bg = get_count.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("");
                let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                if method == "POST" && path == "/wms/dispatches" {
                    post_bg.fetch_add(1, Ordering::SeqCst);
                    let parsed: Value = serde_json::from_str(body).unwrap_or(json!({}));
                    let order_id = parsed["order_id"].as_str().unwrap_or("").to_owned();
                    if order_id.starts_with("UNAPPLIED-") {
                        // Simulate network drop BEFORE applying side effect.
                        drop(stream);
                        continue;
                    }
                    let wms_ref = format!("WMS-{order_id}");
                    state_bg
                        .lock()
                        .unwrap()
                        .insert(order_id.clone(), wms_ref.clone());
                    if order_id.starts_with("TIMEOUT-") {
                        // Simulate network drop AFTER side effect was committed remotely!
                        drop(stream);
                        continue;
                    }
                    let resp_body =
                        json!({"status": "committed", "order_id": order_id, "wms_ref": wms_ref})
                            .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else if method == "GET" && path.starts_with("/wms/dispatches/") {
                    get_bg.fetch_add(1, Ordering::SeqCst);
                    let order_id = path.trim_start_matches("/wms/dispatches/");
                    let resp_body = match state_bg.lock().unwrap().get(order_id).cloned() {
                        Some(wms_ref) => {
                            json!({"status": "committed", "order_id": order_id, "wms_ref": wms_ref})
                        }
                        None => json!({"status": "not_found", "order_id": order_id}),
                    }
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        });
        Self {
            base_url: format!("http://{addr}"),
            post_count,
            get_count,
        }
    }
}

/// Direct loopback HTTP ToolExecutor for deterministic offline testing of the kernel's
/// `ToolCall` + `reconcile_read_only` + `operation_evidence` pipeline without Docker.
struct DirectHttpToolExecutor {
    validator: NativeTools,
    receipts: Mutex<HashMap<String, ToolReceipt>>,
}

impl DirectHttpToolExecutor {
    fn new(root: &Path) -> Self {
        Self {
            validator: NativeTools::new(root).unwrap(),
            receipts: Mutex::new(HashMap::new()),
        }
    }

    fn http_call(
        base_url: &str,
        tool: &ExternalTool,
        arguments: &Value,
        invocation_id: &str,
    ) -> ToolReceipt {
        let ToolImplementation::HttpApi {
            method,
            path,
            parameters,
            body_pointer,
            ..
        } = &tool.implementation
        else {
            panic!("expected http_api");
        };
        let mut resolved_path = path.clone();
        for p in parameters {
            if p.location == "path" {
                let val = arguments
                    .pointer(&p.pointer)
                    .and_then(Value::as_str)
                    .unwrap_or("");
                resolved_path = resolved_path.replace(&format!("{{{}}}", p.name), val);
            }
        }
        let host_port = base_url.trim_start_matches("http://");
        let Ok(mut stream) = std::net::TcpStream::connect(host_port) else {
            return ToolReceipt {
                invocation_id: invocation_id.to_owned(),
                success: false,
                content: vec![json!({"type": "text", "text": "connect_failed"})],
                structured_content: None,
                remote_effect: "unknown".into(),
                error: Some(json!({"code": "connect_failed"})),
                origin: Origin::External,
            };
        };
        let body = body_pointer
            .as_deref()
            .and_then(|ptr| {
                if ptr == "/" {
                    Some(arguments.clone())
                } else {
                    arguments.pointer(ptr).cloned()
                }
            })
            .map(|v| v.to_string())
            .unwrap_or_default();
        let req = format!(
            "{method} {resolved_path} HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(req.as_bytes());
        let mut resp = String::new();
        let _ = stream.read_to_string(&mut resp);
        if let Some(json_body) = resp.split("\r\n\r\n").nth(1)
            && !json_body.is_empty()
            && let Ok(parsed) = serde_json::from_str::<Value>(json_body)
        {
            return ToolReceipt {
                invocation_id: invocation_id.to_owned(),
                success: true,
                content: vec![json!({"type": "text", "text": "ok"})],
                structured_content: Some(parsed),
                remote_effect: if tool.effect == "read_only" {
                    "not_applied"
                } else {
                    "applied"
                }
                .into(),
                error: None,
                origin: Origin::External,
            };
        }
        // Dropped/timed-out connection -> remote effect is UNKNOWN!
        ToolReceipt {
            invocation_id: invocation_id.to_owned(),
            success: false,
            content: vec![json!({"type": "text", "text": "timeout_unknown"})],
            structured_content: None,
            remote_effect: "unknown".into(),
            error: Some(json!({"code": "timeout"})),
            origin: Origin::External,
        }
    }
}

impl ToolExecutor for DirectHttpToolExecutor {
    fn validate_schema(&self, schema: &Value) -> devdesk_domain::Result<()> {
        self.validator.validate_schema(schema)
    }
    fn validate_arguments(&self, schema: &Value, value: &Value) -> devdesk_domain::Result<()> {
        self.validator.validate_arguments(schema, value)
    }
    fn start(&self, invocation: &ToolInvocation) -> devdesk_domain::Result<()> {
        let IntegrationSource::HttpApi { base_url } = &invocation.tool.integration.source else {
            return Err(err("unsupported", "http_api only"));
        };
        let receipt = Self::http_call(
            base_url,
            &invocation.tool.definition,
            &invocation.arguments,
            &invocation.id,
        );
        self.receipts
            .lock()
            .unwrap()
            .insert(invocation.id.clone(), receipt);
        Ok(())
    }
    fn poll(&self, invocation: &ToolInvocation) -> devdesk_domain::Result<Option<ToolReceipt>> {
        Ok(self.receipts.lock().unwrap().get(&invocation.id).cloned())
    }
    fn reconcile_read_only(
        &self,
        invocation: &ToolInvocation,
        reconcile_tool: &ExternalTool,
        reconcile_args: &Value,
    ) -> devdesk_domain::Result<Option<ToolReceipt>> {
        assert_eq!(reconcile_tool.effect, "read_only");
        let IntegrationSource::HttpApi { base_url } = &invocation.tool.integration.source else {
            return Err(err("unsupported", "http_api only"));
        };
        let receipt = Self::http_call(base_url, reconcile_tool, reconcile_args, &invocation.id);
        Ok(Some(receipt))
    }
    fn cancel(&self, _invocation: &ToolInvocation) -> devdesk_domain::Result<()> {
        Ok(())
    }
    fn discover(
        &self,
        _source: &IntegrationDefinition,
        _binding: &IntegrationBinding,
        _image: &str,
        _permissions: &ExecutionPermissions,
    ) -> devdesk_domain::Result<Value> {
        Ok(json!([]))
    }
}

fn build_v3_package(base_url: &str) -> Vec<u8> {
    let entity_types = json!({
        "fixture-inventory.stock-item:1": {
            "name": "SKU 库存",
            "indexes": ["sku", "warehouse", "available_qty"],
            "artifact_fields": ["packing_slip_artifact"],
            "schema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["sku", "warehouse", "available_qty"],
                "properties": {
                    "sku": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "warehouse": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "available_qty": { "type": "integer", "minimum": 0 },
                    "packing_slip_artifact": { "type": ["string", "null"] }
                }
            }
        }
    });
    let integration_templates = json!({
        "fixture-inventory.erp-wms": {
            "name": "ERP / WMS HTTP 网关",
            "description": "出库推单与只读核对接口",
            "kind": "http_api",
            "default_base_url": base_url,
            "auth_slots": [{ "kind": "none" }],
            "operations": {
                "wms_dispatch": {
                    "description": "向 WMS 推送出库单",
                    "effect": "write",
                    "implementation": {
                        "kind": "http_api",
                        "method": "POST",
                        "path": "/wms/dispatches",
                        "body_pointer": "/body"
                    },
                    "input_schema": {
                        "type": "object",
                        "required": ["body"],
                        "properties": {
                            "body": {
                                "type": "object",
                                "required": ["order_id", "sku", "qty"],
                                "properties": {
                                    "order_id": { "type": "string" },
                                    "sku": { "type": "string" },
                                    "qty": { "type": "integer", "minimum": 1 }
                                }
                            }
                        }
                    },
                    "reconcile_operation": {
                        "operation": "wms_get_dispatch",
                        "argument_map": {
                            "order_id": "/arguments/body/order_id"
                        },
                        "applied_when": {
                            "pointer": "/status",
                            "equals": "committed"
                        },
                        "not_applied_when": {
                            "pointer": "/status",
                            "equals": "not_found"
                        }
                    }
                },
                "wms_get_dispatch": {
                    "description": "只读查询 WMS 出库单状态",
                    "effect": "read_only",
                    "implementation": {
                        "kind": "http_api",
                        "method": "GET",
                        "path": "/wms/dispatches/{order_id}",
                        "parameters": [
                            { "pointer": "/order_id", "location": "path", "name": "order_id", "required": true }
                        ]
                    },
                    "input_schema": {
                        "type": "object",
                        "required": ["order_id"],
                        "properties": { "order_id": { "type": "string" } }
                    }
                }
            }
        }
    });
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::from([
        (
            "configurations/entity-types/inventory.json".into(),
            serde_json::to_vec(&entity_types).unwrap(),
        ),
        (
            "configurations/integration-templates/wms.json".into(),
            serde_json::to_vec(&integration_templates).unwrap(),
        ),
    ]);
    let digests: BTreeMap<_, _> = files
        .iter()
        .map(|(path, body)| (path.clone(), format!("{:x}", Sha256::digest(body))))
        .collect();
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec(&json!({
            "format": 2,
            "id": "fixture-inventory",
            "version": "0.2.0",
            "domain_protocol": 3,
            "requires": { "handlers": ["entities.patch"], "extensions": ["core.workspace/1"] },
            "entity_types": "configurations/entity-types/inventory.json",
            "integration_templates": "configurations/integration-templates/wms.json",
            "files": digests,
        }))
        .unwrap(),
    );
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in files {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&body).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

struct StaticEntityReader {
    specs: BTreeMap<String, DomainEntityTypeSpec>,
}

impl DomainReader for StaticEntityReader {
    fn read(&self, _project: &str, handler: &str, _input: Value) -> devdesk_domain::Result<Value> {
        Err(err("not_found", format!("unexpected handler {handler}")))
    }

    fn entity_type(
        &self,
        _project: &str,
        type_ref: &str,
    ) -> devdesk_domain::Result<Option<DomainEntityTypeSpec>> {
        Ok(self.specs.get(type_ref).cloned())
    }
}

fn setup_project(
    dir: &Path,
    executor: Arc<dyn ToolExecutor>,
) -> (Arc<SqliteStore>, Arc<FileArtifacts>, Engine, String) {
    register_core_extensions();
    let project_id = devdesk_core::id();
    let store = Arc::new(SqliteStore::open_project(dir, &project_id).unwrap());
    let artifacts = Arc::new(FileArtifacts::new(store.root().into()));
    let adapters = noop_execution_adapters(dir).unwrap();
    let mut engine = Engine::new(store.clone(), artifacts.clone(), adapters)
        .with_tool_executor(executor)
        .with_configuration_backend(Arc::new(ConfigurationBackend));
    engine.domain_reader = Some(Arc::new(StaticEntityReader {
        specs: BTreeMap::from([(
            "fixture-inventory.stock-item:1".into(),
            DomainEntityTypeSpec {
                package_digest: "v3-digest".into(),
                schema: json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["sku", "warehouse", "available_qty"],
                    "properties": {
                        "sku": { "type": "string", "minLength": 1, "maxLength": 64 },
                        "warehouse": { "type": "string", "minLength": 1, "maxLength": 64 },
                        "available_qty": { "type": "integer", "minimum": 0 },
                        "packing_slip_artifact": { "type": ["string", "null"] }
                    }
                }),
                relations: BTreeMap::new(),
                indexes: vec!["sku".into(), "warehouse".into(), "available_qty".into()],
                artifact_fields: vec!["packing_slip_artifact".into()],
            },
        )]),
    }));
    engine.bootstrap().unwrap();
    engine
        .execute(
            "project.create",
            Command {
                command_id: devdesk_core::id(),
                target: None,
                expected_revision: None,
                payload: json!({"title": "WMS 验收项目"}),
            },
        )
        .unwrap();
    (store, artifacts, engine, project_id)
}

#[test]
fn phase4_wms_reconcile_5000_sku_index_atomic_patch_and_core_workspace() {
    register_core_extensions();
    let wms = MockWmsServer::start();
    let temp = tempfile::tempdir().unwrap();

    // === 1. Domain Protocol v3 package with integration_template & entity indexes ===
    let packages = DomainPackages::open(temp.path(), temp.path()).unwrap();
    let archive = build_v3_package(&wms.base_url);
    let (_digest, epoch) = packages.activate_for_test(&archive).unwrap();
    let status = packages.status().unwrap();
    assert!(
        status["integration_templates"]["fixture-inventory.erp-wms"].is_object(),
        "status must publish integration_templates"
    );
    let template = packages
        .integration_template(
            Some("fixture-inventory"),
            epoch,
            "fixture-inventory.erp-wms",
        )
        .unwrap();
    let materialized = template.build_external_tools("integration-wms:1").unwrap();
    let dispatch_tool = materialized
        .iter()
        .find(|t| t.qualified_name == "wms_dispatch")
        .unwrap()
        .clone();
    assert!(
        dispatch_tool
            .reconcile_operation
            .as_ref()
            .and_then(|r| r.implementation.as_ref())
            .is_some(),
        "materialized tool must freeze read-only reconcile implementation"
    );

    // === 2. Mock ERP/WMS HTTP timeout -> automatic read-only Reconcile + operation_evidence ===
    let executor = Arc::new(DirectHttpToolExecutor::new(temp.path()));
    let (store, artifacts, engine, project_id) = setup_project(temp.path(), executor.clone());
    let integration_def = IntegrationDefinition {
        source: IntegrationSource::HttpApi {
            base_url: wms.base_url.clone(),
        },
        description: "Mock WMS".into(),
        oauth: None,
    };
    const HARNESS_REF: &str = "builtin-harness-codex-managed:2";
    // The sandbox the default permissions bind, so the frozen lock matches at execution.
    const SANDBOX_REF: &str = runtime::DEFAULT_PERMISSION_SANDBOX;
    let binding_def = IntegrationBinding {
        integration_ref: "integration-wms:1".into(),
        auth: IntegrationAuth::None,
        harness_ref: HARNESS_REF.into(),
        sandbox_ref: SANDBOX_REF.into(),
        allowed_origins: vec![wms.base_url.clone()],
        allow_private_network: true,
        allowed_tools: vec!["wms-dispatch:1".into()],
        timeout_ms: 5000,
        max_result_bytes: 65536,
    };
    let integration_rec = SourceDefinition {
        r#type: "integration".into(),
        identity: "integration-wms".into(),
        revision: 1,
        name: "Mock WMS".into(),
        scope: Scope::global(),
        refs: References::new(),
        data: serde_json::to_value(&integration_def).unwrap(),
    }
    .into_record()
    .unwrap();
    let tool_rec = SourceDefinition {
        r#type: "tool".into(),
        identity: "wms-dispatch".into(),
        revision: 1,
        name: "WMS Dispatch".into(),
        scope: Scope::global(),
        refs: References::new(),
        data: serde_json::to_value(&dispatch_tool).unwrap(),
    }
    .into_record()
    .unwrap();
    let binding_rec = SourceDefinition {
        r#type: "integration_binding".into(),
        identity: "binding-wms".into(),
        revision: 1,
        name: "WMS Binding".into(),
        scope: Scope::global(),
        refs: References::new(),
        data: serde_json::to_value(&binding_def).unwrap(),
    }
    .into_record()
    .unwrap();
    engine
        .adopt_domain_sources(&[
            integration_rec.clone(),
            tool_rec.clone(),
            binding_rec.clone(),
        ])
        .unwrap();
    runtime::bind_default_permissions(&engine);
    let perm_state = engine.store.snapshot().unwrap();
    let perm_lock = resolve_permission_lock(
        &perm_state,
        HARNESS_REF,
        &permission_selection(&perm_state).unwrap(),
    )
    .unwrap();
    let test_permissions = devdesk_adapters::permission_profiles::compile_permission_profiles(
        &perm_state,
        &perm_lock,
        Some(ExecutionScope {
            work_type: WorkType::Discussion,
            writable_paths: vec![],
            read_only_paths: vec![],
        }),
    )
    .unwrap();
    let bound = BoundTool {
        revision_id: tool_rec.id.clone(),
        content_hash: tool_rec.content_hash.clone(),
        definition: dispatch_tool.clone(),
        integration: integration_def,
        integration_hash: integration_rec.content_hash.clone(),
        binding_ref: binding_rec.id.clone(),
        binding: binding_def,
        binding_hash: binding_rec.content_hash.clone(),
    };

    // Case A: POST commits remotely, then drops connection -> automatic GET reconciles to succeeded!
    let args_applied =
        json!({"body": {"order_id": "TIMEOUT-ORD-1001", "sku": "SKU-04999", "qty": 5}});
    let call_a_id = devdesk_core::id();
    let inv_a = ToolInvocation {
        id: call_a_id.clone(),
        project_id: Some(project_id.clone()),
        agent_instance_id: None,
        session_id: None,
        turn_id: None,
        operation_id: None,
        request_id: None,
        call_id: "call-a".into(),
        tool: bound.clone(),
        arguments: args_applied.clone(),
        permissions: test_permissions.clone(),
        image_id: format!("sha256:{}", "a".repeat(64)),
        workspace_dir: String::new(),
        input_hash: configuration_hash(&args_applied),
    };
    engine
        .enqueue_tool_test(
            &Command {
                command_id: devdesk_core::id(),
                target: None,
                expected_revision: Some(0),
                payload: json!({
                    "binding_ref": "binding-wms:1",
                    "tool_ref": "wms-dispatch:1",
                    "arguments": &args_applied,
                }),
            },
            &inv_a,
            &InvocationContext::human(Some(project_id.clone())),
        )
        .unwrap();
    // Tick 1: claims & dispatches POST (drops connection after remote commit).
    engine.drive_tool_calls().unwrap();
    // Tick 2: polls timeout receipt -> transitions to needs_reconciliation.
    engine.drive_tool_calls().unwrap();
    let mid = store
        .read_resources(&[ResourceKey::new("governance", &call_a_id)])
        .unwrap()
        .remove(0)
        .value
        .unwrap();
    assert_eq!(mid["data"]["status"], "needs_reconciliation");
    assert_eq!(wms.post_count.load(Ordering::SeqCst), 1);

    // Tick 3: unified Intent-First reconcile runs read-only GET -> proves Applied without retrying POST!
    engine.drive_tool_calls().unwrap();
    let final_a = store
        .read_resources(&[ResourceKey::new("governance", &call_a_id)])
        .unwrap()
        .remove(0)
        .value
        .unwrap();
    assert_eq!(final_a["data"]["status"], "succeeded");
    assert_eq!(final_a["data"]["remote_effect"], "applied");
    assert_eq!(final_a["data"]["reconciled"], true);
    assert_eq!(
        final_a["data"]["receipt"]["structured_content"]["wms_ref"],
        "WMS-TIMEOUT-ORD-1001"
    );
    assert_eq!(
        wms.post_count.load(Ordering::SeqCst),
        1,
        "POST write must NEVER be retried during reconciliation"
    );
    assert_eq!(wms.get_count.load(Ordering::SeqCst), 1);

    // Verify operation_evidence gate accepts this reconciled external tool_call as witnessed evidence!
    let step_exec = StepExecution {
        time_budget: None,
        plan_revision_id: String::new(),
        node_id: String::new(),
        contract_digest: String::new(),
        id: "exec-wms-1".into(),
        workflow_instance_id: "inst-1".into(),
        workflow_revision_id: "wf:1".into(),
        path: "dispatch".into(),
        step: "dispatch".into(),
        round: 1,
        sequence: 1,
        failure: None,
        retry_of: None,
        provider_wait: None,
        status: StepExecutionStatus::Completed,
        input_digest: "d".into(),
        budget_wait_started: None,
        budget_waited_ms: 0,
        rework_workspace: None,
        rework: None,
        inputs: BTreeMap::new(),
        runtime_context: Value::Null,
        outputs: BTreeMap::new(),
        agent_revision_id: None,
        step_session_id: None,
        session_round: None,
        previous_execution_id: None,
        session_id: None,
        turn_id: None,
        tool_call_id: Some(call_a_id.clone()),
        started: None,
        finished: None,
        reason: String::new(),
    };
    let expected_evidence = json!({"status": "committed", "order_id": "TIMEOUT-ORD-1001", "wms_ref": "WMS-TIMEOUT-ORD-1001"});
    engine
        .witnessed_platform_evidence(
            "inst-1",
            "root-1",
            &step_exec,
            "wms_dispatch",
            &expected_evidence,
        )
        .unwrap();

    // Case B: POST drops BEFORE applying -> automatic GET proves NotApplied -> failed/not_applied!
    let args_unapplied =
        json!({"body": {"order_id": "UNAPPLIED-ORD-1002", "sku": "SKU-04999", "qty": 3}});
    let call_b_id = devdesk_core::id();
    let inv_b = ToolInvocation {
        id: call_b_id.clone(),
        project_id: Some(project_id.clone()),
        agent_instance_id: None,
        session_id: None,
        turn_id: None,
        operation_id: None,
        request_id: None,
        call_id: "call-b".into(),
        tool: bound,
        arguments: args_unapplied.clone(),
        permissions: test_permissions,
        image_id: format!("sha256:{}", "a".repeat(64)),
        workspace_dir: String::new(),
        input_hash: configuration_hash(&args_unapplied),
    };
    engine
        .enqueue_tool_test(
            &Command {
                command_id: devdesk_core::id(),
                target: None,
                expected_revision: Some(0),
                payload: json!({
                    "binding_ref": "binding-wms:1",
                    "tool_ref": "wms-dispatch:1",
                    "arguments": &args_unapplied,
                }),
            },
            &inv_b,
            &InvocationContext::human(Some(project_id.clone())),
        )
        .unwrap();
    engine.drive_tool_calls().unwrap();
    engine.drive_tool_calls().unwrap();
    engine.drive_tool_calls().unwrap();
    let final_b = store
        .read_resources(&[ResourceKey::new("governance", &call_b_id)])
        .unwrap()
        .remove(0)
        .value
        .unwrap();
    assert_eq!(final_b["data"]["status"], "failed");
    assert_eq!(final_b["data"]["remote_effect"], "not_applied");
    assert_eq!(final_b["data"]["reconciled"], true);
    assert_eq!(wms.post_count.load(Ordering::SeqCst), 2);
    assert_eq!(wms.get_count.load(Ordering::SeqCst), 2);

    // === 3. 5,100 SKU entities -> SQL covering index lookup (< 100ms) ===
    let project_db_path = Path::new(&store.root()).join("project.sqlite3");
    let total_skus = 5_100usize;
    let mut target_sku_entity_id = String::new();
    let mut second_sku_entity_id = String::new();
    {
        let mut conn = Connection::open(&project_db_path).unwrap();
        let tx = conn.transaction().unwrap();
        let mut insert_gov = tx
            .prepare(
                "INSERT INTO governance_records(id,type,definition_id,scope,name,version,supersedes,content_hash,refs,data,immutable,revision,created_at)
                 VALUES(?1,'domain_entity',?1,?2,'fixture-inventory.stock-item:1',1,NULL,'h','{}',?3,0,1,1)",
            )
            .unwrap();
        let mut insert_ver = tx
            .prepare("INSERT INTO resource_versions(kind,resource_id,revision) VALUES('governance',?1,1)")
            .unwrap();
        let mut insert_idx = tx
            .prepare(
                "INSERT INTO domain_entity_index(entity_key,project_id,type_ref,field,text_value,num_value)
                 VALUES(?1,?2,'fixture-inventory.stock-item:1',?3,?4,?5)",
            )
            .unwrap();
        let scope_json = json!(Scope::project(&project_id)).to_string();
        for i in 0..total_skus {
            let eid = devdesk_core::id();
            let sku = format!("SKU-{i:05}");
            let warehouse = if i % 2 == 0 { "WH-EAST" } else { "WH-WEST" };
            let qty = (i % 1000) as i64;
            if i == 4999 {
                target_sku_entity_id = eid.clone();
            }
            if i == 4998 {
                second_sku_entity_id = eid.clone();
            }
            let key = devdesk_domain::domain_entity_key(&project_id, &eid);
            let entity = json!({
                "id": &eid,
                "project_id": &project_id,
                "type_ref": "fixture-inventory.stock-item:1",
                "revision": 1,
                "data": {"sku": &sku, "warehouse": warehouse, "available_qty": qty},
                "relations": {},
            });
            let data_col = json!({
                "digest": "v3-digest",
                "payload": entity.to_string(),
                "index": {"sku": &sku, "warehouse": warehouse, "available_qty": qty},
            })
            .to_string();
            insert_gov
                .execute(rusqlite::params![&key, &scope_json, &data_col])
                .unwrap();
            insert_ver.execute(rusqlite::params![&key]).unwrap();
            insert_idx
                .execute(rusqlite::params![
                    &key,
                    &project_id,
                    "sku",
                    Some(sku.as_str()),
                    Option::<f64>::None
                ])
                .unwrap();
            insert_idx
                .execute(rusqlite::params![
                    &key,
                    &project_id,
                    "warehouse",
                    Some(warehouse),
                    Option::<f64>::None
                ])
                .unwrap();
            insert_idx
                .execute(rusqlite::params![
                    &key,
                    &project_id,
                    "available_qty",
                    Option::<&str>::None,
                    Some(qty as f64)
                ])
                .unwrap();
        }
        drop(insert_gov);
        drop(insert_ver);
        drop(insert_idx);
        tx.commit().unwrap();
    }

    let started = Instant::now();
    let exact = engine
        .domain_entities_filtered(
            EntityQuery {
                types: vec!["fixture-inventory.stock-item:1".into()],
                after: None,
                limit: 10,
            },
            EntityFilter {
                index: Some(EntityIndexFilter {
                    field: "sku".into(),
                    equals: Some(json!("SKU-04999")),
                    prefix: None,
                    min: None,
                    max: None,
                }),
                ..Default::default()
            },
        )
        .unwrap();
    let elapsed_exact = started.elapsed();
    assert_eq!(exact["records"].as_array().unwrap().len(), 1);
    assert_eq!(exact["records"][0]["id"], target_sku_entity_id);
    assert!(
        elapsed_exact.as_millis() < 250,
        "exact index lookup on 5100 SKUs should be fast, took {elapsed_exact:?}"
    );

    let prefixed = engine
        .domain_entities_filtered(
            EntityQuery {
                types: vec!["fixture-inventory.stock-item:1".into()],
                after: None,
                limit: 20,
            },
            EntityFilter {
                index: Some(EntityIndexFilter {
                    field: "sku".into(),
                    equals: None,
                    prefix: Some("SKU-0499".into()),
                    min: None,
                    max: None,
                }),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(prefixed["records"].as_array().unwrap().len(), 10);

    let ranged = engine
        .domain_entities_filtered(
            EntityQuery {
                types: vec!["fixture-inventory.stock-item:1".into()],
                after: None,
                limit: 50,
            },
            EntityFilter {
                index: Some(EntityIndexFilter {
                    field: "available_qty".into(),
                    equals: None,
                    prefix: None,
                    min: Some(998.0),
                    max: Some(999.0),
                }),
                ..Default::default()
            },
        )
        .unwrap();
    // 5 full 0..1000 cycles (0..5000) have 2 matches each (998, 999) = 10 matches!
    assert_eq!(ranged["records"].as_array().unwrap().len(), 10);

    // === 4. Built-in `core.workspace/1` file workspace + artifact export + atomic `entities.patch` ===
    let ws_ext = devdesk_core::extension_for_handler("core.workspace.prepare")
        .expect("core.workspace/1 must be registered");
    let ctx = ExtensionContext {
        materials: None,
        store: store.as_ref(),
        artifacts: artifacts.as_ref(),
        domain_reader: engine.domain_reader.as_deref(),
        project_id: Some(&project_id),
        host_root: Some(temp.path()),
    };
    let make_ws_req = |handler: &str, args: Value| PlatformToolRequest {
        definition_ref: None,
        execution_id: devdesk_core::id(),
        instance_id: "inst-ws".into(),
        owner_id: "ws-owner-1".into(),
        project_id: project_id.clone(),
        definition: ToolDefinition {
            description: None,
            runtime: None,
            harness_provider: None,
            qualified_name: handler.into(),
            implementation: "platform".into(),
            handler: None,
            input_schema: json!({"type": "object"}),
            output_schema: json!({"type": "object"}),
            capabilities: vec![],
            ..Default::default()
        },
        arguments: args,
        runtime: None,
        permissions: None,
        caller: None,
    };
    let prep_req = make_ws_req(
        "core.workspace.prepare",
        json!({"workspace_id": "order-1001", "files": {"packing-slip.txt": "Order 1001\nSKU-04999 x 5"}}),
    );
    let prep_plan = ws_ext.prepare_tool(&ctx, &prep_req).unwrap();
    let devdesk_core::ExtensionToolResult::Completed(prep_out) = ws_ext
        .execute_tool(&ctx, &prep_req, &prep_plan.plan)
        .unwrap()
    else {
        panic!("expected Completed");
    };
    let rev1 = prep_out["revision"].as_str().unwrap().to_owned();
    let ws_path = prep_out["path"].as_str().unwrap().to_owned();

    // Verify WorkspaceLeaseProvider mounts read-only and writable cleanly without Git.
    let lease_provider = devdesk_core::workspace_lease_provider(core_workspace::EXTENSION_REF)
        .expect("core.workspace/1 lease provider must be registered");
    let lease = FrozenResourceLease {
        handle: FrozenResourceHandle {
            project_id: project_id.clone(),
            owner_id: "ws-owner-1".into(),
            version: rev1.clone(),
            source: FrozenResourceSource::ExtensionWorkspace {
                extension: core_workspace::EXTENSION_REF.into(),
                workspace_kind: "files".into(),
                payload: json!({"workspace_id": "order-1001", "revision": rev1}),
            },
        },
        operation_id: "op-1".into(),
        session_id: "sess-1".into(),
        artifact: None,
        exclusive_write: false,
    };
    let ro_meta = tempfile::tempdir().unwrap();
    let ro_mount = lease_provider
        .mount_read_only(
            Path::new(&store.root()),
            &lease,
            &json!({"workspace_id": "order-1001", "revision": rev1}),
            ro_meta.path(),
        )
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(ro_mount.join("packing-slip.txt")).unwrap(),
        "Order 1001\nSKU-04999 x 5"
    );
    let rw_mount = lease_provider
        .mount_writable(
            Path::new(&store.root()),
            &lease,
            &json!({"workspace_id": "order-1001"}),
        )
        .unwrap();
    assert!(rw_mount.is_dir());

    // Verify core.workspace.snapshot CoreInputProvider works for L2 handlers.
    let snap = devdesk_core::provide_core_input(
        core_workspace::SNAPSHOT_INPUT,
        &json!({"workspace_path": ws_path}),
        Some(&json!({"files": ["packing-slip.txt"]})),
    )
    .unwrap();
    assert_eq!(
        snap["contents"]["packing-slip.txt"],
        "Order 1001\nSKU-04999 x 5"
    );

    // Export packing slip file to a Project Artifact and register it in `artifacts` table.
    let export_req = make_ws_req(
        "core.workspace.export",
        json!({"workspace_id": "order-1001", "path": "packing-slip.txt"}),
    );
    let export_plan = ws_ext.prepare_tool(&ctx, &export_req).unwrap();
    let devdesk_core::ExtensionToolResult::Completed(export_out) = ws_ext
        .execute_tool(&ctx, &export_req, &export_plan.plan)
        .unwrap()
    else {
        panic!("expected Completed");
    };
    let artifact_id = export_out["artifact_id"].as_str().unwrap().to_owned();
    let sealed_art = artifacts
        .seal_scoped(
            &MaterialOwner::Project {
                id: project_id.clone(),
            },
            "packing-slip",
            "Order 1001\nSKU-04999 x 5",
        )
        .unwrap();
    // Register artifact row in SQLite so `artifact_fields` OCC validation passes.
    store
        .commit_changes(&PreparedChangeSet {
            command_id: devdesk_core::id(),
            fingerprint: devdesk_core::id(),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: ResourceKey::new("artifact", &sealed_art.id),
                revision: 0,
            }])
            .unwrap(),
            changes: vec![ResourceChange {
                resource: ResourceKey::new("artifact", &sealed_art.id),
                value: json!(sealed_art),
            }],
            result: Value::Null,
            time: 1,
        })
        .unwrap();
    assert!(!artifact_id.is_empty());

    // Atomic `entities.patch`: deduct stock on 2 SKUs AND attach `packing_slip_artifact`!
    // First confirm missing artifact_id is rejected atomically (no entity mutated).
    let bad_patch = engine.write_domain_entity(
        "v3-digest",
        &BTreeMap::new(),
        &Command {
            command_id: devdesk_core::id(),
            target: Some(target_sku_entity_id.clone()),
            expected_revision: Some(1),
            payload: json!({
                "type_ref": "fixture-inventory.stock-item:1",
                "data": {"sku": "SKU-04999", "warehouse": "WH-WEST", "available_qty": 994, "packing_slip_artifact": "non-existent-artifact"},
                "relations": {},
                "index": {"sku": "SKU-04999", "warehouse": "WH-WEST", "available_qty": 994},
                "artifact_fields": ["packing_slip_artifact"],
            }),
        },
        &InvocationContext::human(Some(project_id.clone())),
    );
    assert!(bad_patch.is_err(), "missing artifact_ref must be rejected");

    // Now test atomic `entities.patch` tool directly via a workflow step!
    let wf = SourceDefinition {
        r#type: "workflow".into(),
        identity: "test.deduct-stock".into(),
        revision: 1,
        name: "Deduct Stock".into(),
        scope: Scope::global(),
        refs: References::new(),
        data: json!({
            "schema_version": 6,
            "inputs": {},
            "stages": [{ "key": "deduct", "name": "Deduct" }],
            "steps": [{
                "key": "patch",
                "name": "Atomic Stock Patch",
                "stage": "deduct",
                "executor": {
                    "type": "tool",
                    "tool_ref": "builtin-tool-entities-patch:1",
                    "arguments": {
                        "items": {
                            "type": "constant",
                            "value": [
                                {
                                    "id": &target_sku_entity_id,
                                    "expected_revision": 1,
                                    "set": {
                                        "available_qty": 994,
                                        "packing_slip_artifact": &sealed_art.id
                                    }
                                },
                                {
                                    "id": &second_sku_entity_id,
                                    "expected_revision": 1,
                                    "set": {
                                        "available_qty": 990
                                    }
                                }
                            ]
                        }
                    }
                },
                "outputs": {
                    "result": { "delivery_ref": "test-patch-delivery:1" }
                }
            }],
            "outputs": {
                "result": { "step": "patch", "port": "result" }
            },
            "completion": { "op": "outcome", "step": "patch", "outcome": "succeeded" }
        }),
    }
    .into_record()
    .unwrap();
    let spec = SourceDefinition {
        r#type: "spec".into(),
        identity: "test-patch-spec".into(),
        revision: 1,
        name: "Patch Spec".into(),
        scope: Scope::global(),
        refs: References::new(),
        data: json!({
            "schema_version": 3,
            "body": "# Stock patch spec\n",
            "checks": [{
                "key": "patched",
                "name": "Patched list present",
                "instructions": "Must return patched entities.",
                "evidence_required": true
            }]
        }),
    }
    .into_record()
    .unwrap();
    let mut delivery_refs = References::new();
    delivery_refs.insert("spec_refs".into(), json!(["test-patch-spec:1"]));
    let delivery = SourceDefinition {
        r#type: "delivery_type".into(),
        identity: "test-patch-delivery".into(),
        revision: 1,
        name: "Patch Result".into(),
        scope: Scope::global(),
        refs: delivery_refs,
        data: json!({
            "body": "json",
            "format": "json",
            "content_schema": { "type": "object" }
        }),
    }
    .into_record()
    .unwrap();
    engine.adopt_domain_sources(&[spec, delivery, wf]).unwrap();
    let started = engine
        .execute(
            "workflow.start",
            Command {
                command_id: devdesk_core::id(),
                target: Some(project_id.clone()),
                expected_revision: Some(1),
                payload: json!({
                    "workflow_ref": "test.deduct-stock:1",
                    "orchestration": { "mode": "rust" },
                    "inputs": {}
                }),
            },
        )
        .unwrap();
    let exec_id = started["id"].as_str().unwrap().to_owned();
    for _ in 0..12 {
        control_fixture::evaluate(&engine).unwrap();
        for intent in engine.pending_workflow_intents().unwrap() {
            let method = intent.data["method"].as_str().unwrap();
            let c: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
            let original_fingerprint = devdesk_core::command_fingerprint(method, &c);
            let result = if method == "workflow.tool.execute" {
                let request = engine.configured_platform_request(&c).unwrap().unwrap();
                engine.enqueue_platform_tool(&c, &request)
            } else {
                workflow_intents::execute(&engine, method, c, &original_fingerprint)
            };
            engine.observe_workflow_intent(&intent, &result).unwrap();
            result.unwrap();
        }
        engine.drive_platform_tools().unwrap();
        let inst = engine
            .store
            .snapshot()
            .unwrap()
            .configuration(&exec_id)
            .unwrap()
            .data
            .clone();
        if matches!(
            inst["status"].as_str(),
            Some("completed" | "failed" | "cancelled")
        ) {
            break;
        }
    }
    let final_wf = engine
        .store
        .snapshot()
        .unwrap()
        .configuration(&exec_id)
        .unwrap()
        .data
        .clone();
    assert_eq!(
        final_wf["status"], "completed",
        "workflow must succeed: {final_wf}"
    );

    // Verify BOTH entities updated atomically AND their SQL indexes reflect new `available_qty`!
    let updated_a = engine.read_domain_entity(&target_sku_entity_id).unwrap();
    assert_eq!(updated_a["revision"], 2);
    assert_eq!(updated_a["data"]["available_qty"], 994);
    assert_eq!(updated_a["data"]["packing_slip_artifact"], sealed_art.id);
    let updated_b = engine.read_domain_entity(&second_sku_entity_id).unwrap();
    assert_eq!(updated_b["revision"], 2);
    assert_eq!(updated_b["data"]["available_qty"], 990);

    // Index check: querying available_qty in [998, 999] must now return 8 (2 fewer after deduction!).
    let ranged_after = engine
        .domain_entities_filtered(
            EntityQuery {
                types: vec!["fixture-inventory.stock-item:1".into()],
                after: None,
                limit: 50,
            },
            EntityFilter {
                index: Some(EntityIndexFilter {
                    field: "available_qty".into(),
                    equals: None,
                    prefix: None,
                    min: Some(998.0),
                    max: Some(999.0),
                }),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(ranged_after["records"].as_array().unwrap().len(), 8);

    // OCC atomicity check: one stale expected_revision in a multi-SKU patch must reject the whole batch
    // and leave EVERY entity unchanged!
    let wf_stale = SourceDefinition {
        r#type: "workflow".into(),
        identity: "test.deduct-stock-stale".into(),
        revision: 1,
        name: "Deduct Stock Stale".into(),
        scope: Scope::global(),
        refs: References::new(),
        data: json!({
            "schema_version": 6,
            "inputs": {},
            "stages": [{ "key": "deduct", "name": "Deduct" }],
            "steps": [{
                "key": "patch",
                "name": "Atomic Stock Patch Stale",
                "stage": "deduct",
                "executor": {
                    "type": "tool",
                    "tool_ref": "builtin-tool-entities-patch:1",
                    "arguments": {
                        "items": {
                            "type": "constant",
                            "value": [
                                {
                                    "id": &target_sku_entity_id,
                                    "expected_revision": 2,
                                    "set": { "available_qty": 900 }
                                },
                                {
                                    "id": &second_sku_entity_id,
                                    "expected_revision": 1,
                                    "set": { "available_qty": 900 }
                                }
                            ]
                        }
                    }
                },
                "outputs": {
                    "result": { "delivery_ref": "test-patch-delivery:1" }
                }
            }],
            "outputs": {
                "result": { "step": "patch", "port": "result" }
            },
            "completion": { "op": "outcome", "step": "patch", "outcome": "succeeded" }
        }),
    }
    .into_record()
    .unwrap();
    engine.adopt_domain_sources(&[wf_stale]).unwrap();
    let started_stale = engine
        .execute(
            "workflow.start",
            Command {
                command_id: devdesk_core::id(),
                target: Some(project_id.clone()),
                expected_revision: Some(1),
                payload: json!({
                    "workflow_ref": "test.deduct-stock-stale:1",
                    "orchestration": { "mode": "rust" },
                    "inputs": {}
                }),
            },
        )
        .unwrap();
    let stale_exec_id = started_stale["id"].as_str().unwrap().to_owned();
    for _ in 0..12 {
        control_fixture::evaluate(&engine).unwrap();
        for intent in engine.pending_workflow_intents().unwrap() {
            let method = intent.data["method"].as_str().unwrap();
            let c: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
            let original_fingerprint = devdesk_core::command_fingerprint(method, &c);
            let result = if method == "workflow.tool.execute" {
                let request = engine.configured_platform_request(&c).unwrap().unwrap();
                engine.enqueue_platform_tool(&c, &request)
            } else {
                workflow_intents::execute(&engine, method, c, &original_fingerprint)
            };
            engine.observe_workflow_intent(&intent, &result).unwrap();
            result.unwrap();
        }
        engine.drive_platform_tools().unwrap();
        let inst = engine
            .store
            .snapshot()
            .unwrap()
            .configuration(&stale_exec_id)
            .unwrap()
            .data
            .clone();
        if matches!(
            inst["status"].as_str(),
            Some("completed" | "failed" | "cancelled")
        ) {
            break;
        }
    }
    let stale_wf = engine
        .store
        .snapshot()
        .unwrap()
        .configuration(&stale_exec_id)
        .unwrap()
        .data
        .clone();
    assert_eq!(stale_wf["status"], "failed", "stale OCC patch must fail");
    assert_eq!(
        stale_wf["steps"][0]["failure"]["code"],
        "precondition_failed"
    );
    // Confirm the first item (which had valid revision=2) was NOT mutated either!
    let unchanged_a = engine.read_domain_entity(&target_sku_entity_id).unwrap();
    assert_eq!(unchanged_a["revision"], 2);
    assert_eq!(unchanged_a["data"]["available_qty"], 994);
}
