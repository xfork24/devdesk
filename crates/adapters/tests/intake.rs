//! SDK-built, headless, non-engineering fixture. Exercises real JS, commit conflicts,
//! conditional execution, rework, owner links, immutable inputs and confirmation.
#[path = "../../../tests/support/intake.rs"]
mod intake;
use intake::archive;
#[path = "../../../tests/support/control.rs"]
mod control_fixture;
#[macro_use]
#[path = "../../../tests/support/delegating_store.rs"]
mod delegating_store;
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
#[path = "../../../tests/support/workflow_intents.rs"]
mod workflow_intents;

use devdesk_adapters::{
    FileArtifacts, SqliteStore,
    domain_packages::{DomainPackages, package_catalog_sources},
    integrations::NativeTools,
};
use devdesk_core::{
    Command, DomainOutputBinding, DomainRelation, DomainWorkflowBinding, Engine, EntitySelection,
    InvocationContext, ProjectStore, handler_entities, id, ports,
};
use devdesk_domain::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
    sync::{Arc, Mutex},
};

fn entry(name: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    zip::ZipArchive::new(Cursor::new(archive()))
        .unwrap()
        .by_name(name)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    bytes
}
fn document(name: &str) -> Value {
    serde_json::from_slice(&entry(name)).unwrap()
}
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn mutate_archive_manifest(archive: &[u8], mut mutate: impl FnMut(&mut Value)) -> Vec<u8> {
    let mut reader = zip::ZipArchive::new(Cursor::new(archive)).unwrap();
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        for index in 0..reader.len() {
            let mut file = reader.by_index(index).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut body = Vec::new();
            file.read_to_end(&mut body).unwrap();
            if name == "manifest.json" {
                let mut manifest: Value = serde_json::from_slice(&body).unwrap();
                mutate(&mut manifest);
                body = serde_json::to_vec_pretty(&manifest).unwrap();
            }
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file(name, options).unwrap();
            writer.write_all(&body).unwrap();
        }
        writer.finish().unwrap();
    }
    buffer.into_inner()
}

struct NodeWorkerReader {
    store: Arc<dyn ProjectStore>,
    handler_inputs: BTreeMap<String, EntitySelection>,
    calls: Mutex<Vec<(String, Value)>>,
}

impl NodeWorkerReader {
    fn new(store: Arc<dyn ProjectStore>) -> Self {
        let manifest = document("manifest.json");
        let mut handler_inputs = BTreeMap::new();
        for (name, spec) in manifest["runtime"]["handlers"].as_object().unwrap() {
            if spec.get("core").and_then(Value::as_str) == Some("domain.entities")
                && let Some(entities) = spec.get("entities")
            {
                let selection: EntitySelection = serde_json::from_value(entities.clone()).unwrap();
                handler_inputs.insert(name.clone(), selection);
            }
        }
        assert!(
            !handler_inputs.is_empty(),
            "expected domain.entities core input declarations in domain.json"
        );
        Self {
            store,
            handler_inputs,
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl ports::DomainReader for NodeWorkerReader {
    fn read(&self, project: &str, handler: &str, input: Value) -> Result<Value> {
        self.calls
            .lock()
            .unwrap()
            .push((handler.to_owned(), input.clone()));
        let core = if let Some(selection) = self.handler_inputs.get(handler) {
            handler_entities(self.store.as_ref(), project, selection)?
        } else {
            Value::Null
        };
        let root = repo_root();
        let temp = tempfile::tempdir().unwrap();
        let worker = temp.path().join("worker.mjs");
        std::fs::write(&worker, entry("runtime/worker.mjs")).unwrap();
        let mut child = Process::new("node")
            .arg(root.join("sdk/domain/worker/bootstrap.mjs"))
            .arg(worker)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| err("runtime_unavailable", format!("启动 node 失败：{error}")))?;
        let request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "invoke",
            "params": {
                "handler": handler,
                "input": input,
                "core": core,
            }
        });
        {
            let mut stdin = child.stdin.take().unwrap();
            writeln!(stdin, "{}", serde_json::to_string(&request).unwrap()).unwrap();
        }
        let output = child.wait_with_output().unwrap();
        if !output.status.success() {
            return Err(err(
                "domain_worker_failed",
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        let stdout = String::from_utf8(output.stdout).unwrap();
        let line = stdout.lines().next().unwrap_or_default();
        let response: Value = serde_json::from_str(line)
            .map_err(|error| err("domain_worker_protocol", error.to_string()))?;
        if let Some(error_obj) = response.get("error") {
            let code = error_obj["data"]["code"]
                .as_str()
                .unwrap_or("domain_handler_rejected");
            let message = error_obj["message"].as_str().unwrap_or("领域处理器拒绝");
            return Err(err(code, message));
        }
        Ok(response["result"].clone())
    }
}

fn drive(engine: &Engine, rounds: usize) {
    let mut idle_rounds = 0;
    for _ in 0..rounds {
        let before = engine.store.event_cursor().unwrap();
        control_fixture::evaluate(engine).unwrap();
        let intents = engine.pending_workflow_intents().unwrap();
        let had_intents = !intents.is_empty();
        for intent in intents {
            let method = intent.data["method"].as_str().unwrap();
            let c: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
            let original_fingerprint = devdesk_core::command_fingerprint(method, &c);
            let result = if method == "workflow.tool.execute" {
                let request = engine.configured_platform_request(&c).unwrap().unwrap();
                engine.enqueue_platform_tool(&c, &request)
            } else {
                workflow_intents::execute(engine, method, c, &original_fingerprint)
            };
            engine.observe_workflow_intent(&intent, &result).unwrap();
            result.unwrap();
        }
        engine.drive_platform_tools().unwrap();
        engine.tick_conversations(4).unwrap();
        let after = engine.store.event_cursor().unwrap();
        if !had_intents && after == before {
            idle_rounds += 1;
            if idle_rounds >= 2 {
                break;
            }
        } else {
            idle_rounds = 0;
        }
    }
}

fn instance(engine: &Engine, root_id: &str) -> Value {
    let state = engine.store.snapshot().unwrap();
    state.configuration(root_id).unwrap().data.clone()
}

fn step_of(inst: &Value, key: &str) -> Value {
    inst["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["step"] == key)
        .unwrap()
        .clone()
}

fn entity_types_map() -> Value {
    document("configurations/entity-types/model.json")
}
fn workflow_binding(owner_type: &str, workflow_ref: &str) -> DomainWorkflowBinding {
    let types = entity_types_map();
    let wf = &types[owner_type]["workflows"][workflow_ref];
    let mut outputs = BTreeMap::new();
    for (port, target_type) in wf["outputs"].as_object().unwrap() {
        let type_ref = target_type.as_str().unwrap().to_owned();
        let owner_relations = wf["owner_relations"]
            .get(port)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| item.as_str().unwrap().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        outputs.insert(
            port.clone(),
            DomainOutputBinding {
                schema: types[&type_ref]["schema"].clone(),
                type_ref,
                owner_relations,
                indexes: Vec::new(),
            },
        );
    }
    DomainWorkflowBinding {
        digest: "intake-register-test-digest".into(),
        owner_type: owner_type.into(),
        input: wf["input"].as_str().unwrap().into(),
        outputs,
    }
}

fn relation_rules(type_ref: &str) -> BTreeMap<String, DomainRelation> {
    let types = entity_types_map();
    types[type_ref]
        .get("relations")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

fn write_entity(
    engine: &Engine,
    project: &str,
    entity_id: &str,
    type_ref: &str,
    data: Value,
    relations: Value,
) -> Value {
    engine
        .write_domain_entity(
            "intake-register-test-digest",
            &relation_rules(type_ref),
            &Command {
                command_id: id(),
                target: Some(entity_id.into()),
                expected_revision: Some(0),
                payload: json!({
                    "type_ref": type_ref,
                    "data": data,
                    "relations": relations,
                }),
            },
            &InvocationContext::human(Some(project.into())),
        )
        .unwrap()
}

fn confirm_human_step(engine: &Engine, root_id: &str, step_key: &str) {
    let state = engine.store.snapshot().unwrap();
    let row = state.configuration(root_id).unwrap();
    let step = step_of(&row.data, step_key);
    assert_eq!(
        step["status"], "waiting_confirmation",
        "step {step_key} must wait for human confirmation before confirming"
    );
    engine
        .execute(
            "workflow.step.confirm",
            Command {
                command_id: id(),
                target: Some(root_id.into()),
                expected_revision: Some(row.revision),
                payload: json!({
                    "step": step_key,
                    "execution_id": step["id"],
                    "input_digest": step["input_digest"],
                    "outputs": step["outputs"],
                    "plan_revision_id": row.data["active_plan_revision_id"],
                    "control_version": row.data["control_version"],
                    "reason": "人工核对通过"
                }),
            },
        )
        .unwrap();
}

#[test]
fn intake_package_installs_with_zero_extensions_and_rejects_missing_capabilities() {
    let dir = tempfile::tempdir().unwrap();
    let packages = DomainPackages::open(dir.path(), dir.path()).unwrap();

    // 1. Valid package installs cleanly with ZERO extensions.
    let summary = packages.install(archive()).unwrap();
    assert_eq!(summary["id"], "intake-register");

    let manifest = document("manifest.json");
    assert!(manifest.get("ui").is_none());
    assert_eq!(summary["version"], manifest["version"]);
    assert!(
        manifest["requires"]
            .get("extensions")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty),
        "intake-register must declare zero required extensions"
    );

    // 2. Catalog sources contain ZERO engineering tools.
    let (sources, defaults) = package_catalog_sources(archive()).unwrap();
    let source = |id: &str| sources.iter().find(|record| record.id == id).unwrap();
    let standard = source(defaults["standard_ref"].as_str().unwrap());

    assert_eq!(
        standard.refs["root_workflow_refs"],
        json!(["intake-register.register:1"])
    );
    assert!(
        sources
            .iter()
            .all(|record| !record.id.starts_with("engineering-tool-")),
        "intake-register catalog must not declare any engineering tools"
    );
    for cap in sources
        .iter()
        .filter(|record| record.r#type == "capability")
    {
        let tools = cap.refs.get("tools").and_then(Value::as_array).unwrap();
        assert!(
            tools
                .iter()
                .all(|tool| !tool.as_str().unwrap_or("").starts_with("engineering-tool-")),
            "capability {} must not depend on engineering tools",
            cap.id
        );
    }

    let missing_handler_zip = mutate_archive_manifest(archive(), |manifest| {
        manifest["version"] = json!("0.1.1");
        manifest["requires"]["handlers"] = json!(["intake-register.nonexistent.handler"]);
    });
    let err = packages.install(&missing_handler_zip).unwrap_err();
    assert!(
        err.message.contains("intake-register.nonexistent.handler"),
        "expected missing handler name in error: {err}"
    );

    // A handler outside the package's own domain id is refused by name, so the
    // Agent that wrote it can correct the exact handler.
    let foreign_handler_zip = mutate_archive_manifest(archive(), |manifest| {
        manifest["version"] = json!("0.1.3");
        manifest["runtime"]["handlers"]["other-domain.report.process"] = json!({});
    });
    let err = packages.install(&foreign_handler_zip).unwrap_err();
    assert!(
        err.message.contains("other-domain.report.process")
            && err.message.contains("domain.json 顶层 id"),
        "expected the offending handler and the rule in the error: {err}"
    );

    // 4. Negotiation rejection: requiring a missing extension group must fail naming it.
    let missing_ext_zip = mutate_archive_manifest(archive(), |manifest| {
        manifest["version"] = json!("0.1.2");
        manifest["requires"]["extensions"] = json!(["nonexistent-ext/1"]);
    });
    let err = packages.install(&missing_ext_zip).unwrap_err();
    assert!(
        err.message.contains("nonexistent-ext/1"),
        "expected missing extension name in error: {err}"
    );
}

#[test]
fn register_with_real_worker_confirmation_conditional_step_and_concurrent_publication() {
    let dir = tempfile::tempdir().unwrap();
    let project_id = id();
    let store = Arc::new(SqliteStore::open_project(dir.path(), &project_id).unwrap());
    let reader = Arc::new(NodeWorkerReader::new(store.clone()));
    let mut engine = Engine::new(
        store,
        Arc::new(FileArtifacts::new(dir.path().into())),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(NativeTools::new(dir.path()).unwrap()));

    engine.domain_reader = Some(reader);
    engine.bootstrap().unwrap();
    let (sources, _) = package_catalog_sources(archive()).unwrap();
    engine.adopt_domain_sources(&sources).unwrap();
    let created = engine
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"注册表"}),
            },
        )
        .unwrap();
    let project = created["id"].as_str().unwrap();
    let letter_id = id();
    write_entity(
        &engine,
        project,
        &letter_id,
        "intake-register.letter:1",
        json!({"title":"first","category":"normal","confirmed":true}),
        json!({}),
    );
    assert_eq!(
        engine
            .domain_reader
            .as_ref()
            .unwrap()
            .read(
                project,
                "intake-register.save",
                json!({"title":"absent","category":"normal","confirmed":true})
            )
            .unwrap_err()
            .code,
        "unknown_letter"
    );
    use devdesk_core::ResourceCommitStore;
    use devdesk_core::concurrency::{CommitOutcome, PreparedChangeSet};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ConcurrentPublication {
        inner: Arc<dyn ProjectStore>,
        writer: Engine,
        publication: Command,
        attempts: AtomicUsize,
    }
    delegate_aux_store_ports!(ConcurrentPublication);
    impl ResourceCommitStore for ConcurrentPublication {
        fn root(&self) -> String {
            self.inner.root()
        }
        fn snapshot(&self) -> Result<ProjectState> {
            self.inner.snapshot()
        }
        delegated_resource_commit_store!();
        fn submit_changes(&self, changes: &PreparedChangeSet) -> Result<CommitOutcome> {
            if self.attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                // Change the same catalog clock while the delivery start is preparing its commit.
                self.writer
                    .execute("spec.create", self.publication.clone())?;
            }
            self.inner.submit_changes(changes)
        }
    }

    let flow = "intake-register.register:1";
    let binding = workflow_binding("intake-register.letter:1", flow);
    let spec = sources
        .iter()
        .find(|row| row.id == "intake-register.spec.request:1")
        .unwrap();
    let underlying = engine.store.clone();
    let racing = Arc::new(ConcurrentPublication {
        inner: underlying.clone(),
        writer: Engine::new(
            underlying.clone(),
            engine.artifacts.clone(),
            runtime::adapters(),
        )
        .with_tool_executor(engine.tool_executor.as_ref().unwrap().clone()),
        publication: Command {
            command_id: id(),
            target: None,
            expected_revision: None,
            payload: json!({"name":"Concurrent letter specification", "data":spec.data}),
        },
        attempts: AtomicUsize::new(0),
    });
    engine.store = racing.clone();
    let command = Command {
        command_id: id(),
        target: Some(letter_id.clone()),
        expected_revision: Some(1),
        payload: json!({"workflow_ref": flow, "orchestration": {"mode": "rust"},
            "role_agent_bindings": {}, "inputs": {}}),
    };
    let run = engine.start_domain_workflow(&command, &binding).unwrap();
    assert_eq!(
        engine.start_domain_workflow(&command, &binding).unwrap()["id"],
        run["id"]
    );
    assert_eq!(racing.attempts.load(Ordering::SeqCst), 2);
    engine.store = underlying;

    let execution = run["id"].as_str().unwrap();
    drive(&engine, 16);
    let original = instance(&engine, execution);
    assert_eq!(step_of(&original, "priority")["status"], "skipped");
    assert_eq!(
        step_of(&original, "submit")["status"],
        "waiting_confirmation"
    );
    assert!(engine.read_domain_submission(execution).unwrap().is_none());
    let row = engine
        .store
        .snapshot()
        .unwrap()
        .configuration(execution)
        .unwrap()
        .clone();
    engine
        .execute(
            "workflow.step.rework",
            Command {
                command_id: id(),
                target: Some(execution.into()),
                expected_revision: Some(row.revision),
                payload: json!({
                    "step":"submit",
                    "plan_revision_id": row.data["active_plan_revision_id"],
                    "control_version": row.data["control_version"],
                    "reason":"核对来件依据"
                }),
            },
        )
        .unwrap();
    drive(&engine, 16);
    let current = instance(&engine, execution);
    assert_ne!(
        step_of(&current, "submit")["id"],
        step_of(&original, "submit")["id"]
    );
    confirm_human_step(&engine, execution, "submit");
    drive(&engine, 16);
    assert_eq!(instance(&engine, execution)["status"], "completed");
    let delivery = engine.read_domain_submission(execution).unwrap().unwrap();
    let receipt = engine
        .read_domain_entity(delivery["entities"]["result"].as_str().unwrap())
        .unwrap();
    assert_eq!(receipt["type_ref"], "intake-register.receipt:1");
    assert_eq!(receipt["relations"]["original"], json!([letter_id]));
    assert_eq!(receipt["data"]["title"], "first");
    let state = engine.store.snapshot().unwrap();
    assert!(
        state
            .projects
            .iter()
            .all(|p| p.workspace.is_empty() && p.connection.is_none()),
        "intake-register project must not carry workspace or repository connection"
    );
    assert!(
        state
            .governance
            .iter()
            .all(|r| !r.id.starts_with("software-development.")),
        "project store must not contain any software-development records"
    );
}
#[test]
fn intake_package_preserves_catalog_directory_layout() {
    let mut reader = zip::ZipArchive::new(Cursor::new(archive())).unwrap();
    let mut manifest_bytes = Vec::new();
    reader
        .by_name("configurations/manifest.json")
        .unwrap()
        .read_to_end(&mut manifest_bytes)
        .unwrap();
    let bundle: Value = serde_json::from_slice(&manifest_bytes).unwrap();

    for kind in [
        "role",
        "spec",
        "delivery_type",
        "workflow",
        "standard",
        "tool",
    ] {
        let prefix = format!("{kind}/");
        let entries = bundle["types"][kind].as_array().unwrap();
        assert!(!entries.is_empty(), "expected entries for {kind}");
        for entry in entries {
            let relative = entry.as_str().unwrap();
            assert!(
                relative.starts_with(&prefix),
                "{kind} entry {relative} should start with {prefix}"
            );
            assert!(
                reader
                    .by_name(&format!("configurations/{relative}"))
                    .is_ok(),
                "missing packaged file configurations/{relative}"
            );
        }
    }
}
