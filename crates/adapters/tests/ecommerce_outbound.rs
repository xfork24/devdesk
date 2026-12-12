//! End-to-end verification of the `ecommerce-outbound` domain package (P3 / E-7).
//!
//! Runs completely without `software-development`, without Git/repository connections,
//! without Docker, and without live model credentials:
//! 1. Package installation & capability negotiation (0 extensions, zero engineering tools,
//!    rejection when an unsupported handler or extension is required).
//! 2. Full 3-workflow fulfillment chain (`order -> sales-order -> shipment -> delivery-receipt`)
//!    with real JS domain worker handlers + real `domain.entities` kernel inputs,
//!    manual `needs_input` supplement, Agent domain tool invocation (`order-validate`),
//!    human confirmation gates, evidence verifier rejections + rework recovery,
//!    conditional `exception-review` execution & `Skipped` bypass, and reverse verification.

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
    collections::{BTreeMap, HashMap},
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
    sync::{Arc, Mutex},
};

const ECOMMERCE_ARCHIVE: &[u8] =
    include_bytes!("../../../tests/fixtures/domain-packages/ecommerce-outbound-current.zip");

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

/// Runs the real `plugins/ecommerce-outbound/runtime/worker.mjs` through the SDK
/// worker bootstrap (`sdk/domain/worker/bootstrap.mjs`) and supplies real `domain.entities`
/// kernel inputs directly from the project store — zero Docker required.
struct NodeWorkerReader {
    store: Arc<dyn ProjectStore>,
    handler_inputs: BTreeMap<String, EntitySelection>,
    calls: Mutex<Vec<(String, Value)>>,
}

impl NodeWorkerReader {
    fn new(store: Arc<dyn ProjectStore>) -> Self {
        let manifest: Value = serde_json::from_str(include_str!(
            "../../../plugins/ecommerce-outbound/domain.json"
        ))
        .unwrap();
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
        let mut child = Process::new("node")
            .arg(root.join("sdk/domain/worker/bootstrap.mjs"))
            .arg(root.join("plugins/ecommerce-outbound/runtime/worker.mjs"))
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

/// Deterministic protocol-level Harness double for the 6 Agent steps across the 3 workflows.
#[derive(Default)]
struct OutboundProtocolHarness {
    step_by_session: Mutex<HashMap<Id, String>>,
    inputs_by_session: Mutex<HashMap<Id, Value>>,
    turn_by_session: Mutex<HashMap<Id, Id>>,
    pending: Mutex<HashMap<Id, Vec<ports::ConversationObservation>>>,
    review_stage: Mutex<u32>,
    pick_plan_round: Mutex<u32>,
    scan_stage: Mutex<u32>,
    domain_tool_receipts: Mutex<Vec<ToolReceipt>>,
    exception_review_runs: Mutex<u32>,
}

impl OutboundProtocolHarness {
    fn queue_message(&self, session_id: &str, turn_id: &str, body: Value) {
        use ports::ConversationObservation as Event;
        self.pending.lock().unwrap().insert(
            session_id.to_owned(),
            vec![
                Event::Admitted {
                    turn: turn_id.to_owned(),
                    message: Some("outbound-fixture".into()),
                    external_turn: Some(format!("fixture-{turn_id}")),
                },
                Event::Consumed {
                    turn: turn_id.to_owned(),
                    message: Some("outbound-fixture".into()),
                },
                Event::Message {
                    turn: turn_id.to_owned(),
                    key: format!("fixture-msg-{turn_id}"),
                    content: body.to_string(),
                    kind: ConversationEventKind::Assistant,
                    mode: MessageMode::Full,
                    item: format!("fixture-item-{turn_id}"),
                },
                Event::Terminal {
                    turn: turn_id.to_owned(),
                    outcome: ports::ProviderTerminal::Completed,
                    reason: "outbound protocol fixture".into(),
                    quiescent: true,
                },
            ],
        );
    }
}

impl ports::Harness for OutboundProtocolHarness {
    fn identity(&self) -> String {
        "fixture:ecommerce-outbound-protocol:v1".into()
    }

    fn open_session(&self, request: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        let task = request
            .configured_task
            .as_ref()
            .expect("agent step must include configured_task");
        task.validate()?;
        let step_key = task.source["step"]
            .as_str()
            .or_else(|| task.task["step"]["key"].as_str())
            .expect("configured_task must carry step key")
            .to_owned();
        self.step_by_session
            .lock()
            .unwrap()
            .insert(request.session.id.clone(), step_key);
        self.inputs_by_session
            .lock()
            .unwrap()
            .insert(request.session.id.clone(), task.task["inputs"].clone());
        Ok(ports::SessionReceipt {
            external_session: format!("fixture-{}", request.session.id),
            container_id: "fixture-container".into(),
            image_digest: request.execution.image_digest.clone(),
            operation_id: request.execution.operation_id.clone(),
        })
    }

    fn dispatch_turn(&self, request: &ports::TurnDispatch) -> Result<()> {
        let step_key = self
            .step_by_session
            .lock()
            .unwrap()
            .get(&request.session.id)
            .cloned()
            .unwrap_or_default();
        self.turn_by_session
            .lock()
            .unwrap()
            .insert(request.session.id.clone(), request.turn.id.clone());

        match step_key.as_str() {
            "review" => {
                let mut stage = self.review_stage.lock().unwrap();
                *stage += 1;
                if *stage == 1 {
                    // Ask human to supply the missing district.
                    self.queue_message(
                        &request.session.id,
                        &request.turn.id,
                        json!({
                            "status": "needs_input",
                            "input_kind": "human_fact",
                            "summary": "收货地址缺少区县，请人工补充准确区县信息。",
                            "outputs": {}
                        }),
                    );
                } else {
                    // After human supplement, invoke the real domain tool `ecommerce-outbound.order-validate`
                    // to re-verify the corrected order before submitting the review report.
                    let order = self
                        .inputs_by_session
                        .lock()
                        .unwrap()
                        .get(&request.session.id)
                        .and_then(|inputs| inputs.get("order"))
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    use ports::ConversationObservation as Event;
                    let events = vec![
                        Event::Admitted {
                            turn: request.turn.id.clone(),
                            message: Some("outbound-fixture".into()),
                            external_turn: Some(format!("fixture-{}", request.turn.id)),
                        },
                        Event::Consumed {
                            turn: request.turn.id.clone(),
                            message: Some("outbound-fixture".into()),
                        },
                        Event::ToolCall {
                            turn: request.turn.id.clone(),
                            request: json!(id()),
                            thread: request.session.external_session.clone().unwrap(),
                            external_turn: format!("fixture-{}", request.turn.id),
                            call: id(),
                            tool: "devdesk_ecommerce-outbound_order-validate".into(),
                            arguments: json!({
                                "order": order,
                                "corrected_order": {
                                    "changed": true,
                                    "address": { "district": "西湖区" }
                                }
                            }),
                            workspace_dir: String::new(),
                        },
                    ];
                    self.pending
                        .lock()
                        .unwrap()
                        .insert(request.session.id.clone(), events);
                }
            }
            "pick-plan" => {
                let mut round = self.pick_plan_round.lock().unwrap();
                *round += 1;
                let short_picks = if *round == 1 {
                    // Round 1 intentionally reports a short pick so warehouse.authorize rejects handover.
                    json!({
                        "items": [{
                            "sku": "SKU-MUG-01",
                            "ordered": 2,
                            "picked": 1,
                            "short_qty": 1,
                            "reason": "货架尾箱不足"
                        }]
                    })
                } else {
                    // Round 2 after rework has zero short picks.
                    json!({ "items": [] })
                };
                self.queue_message(
                    &request.session.id,
                    &request.turn.id,
                    json!({
                        "status": "completed",
                        "summary": format!("已完成第 {} 轮拣货单编制", *round),
                        "outputs": {
                            "pick_list": "# 拣货单\n\n- 库位 A-01-02：SKU-MUG-01 × 2\n",
                            "short_picks": short_picks
                        }
                    }),
                );
            }
            "inspect" => {
                self.queue_message(
                    &request.session.id,
                    &request.turn.id,
                    json!({
                        "status": "completed",
                        "summary": "已完成独立出库质检",
                        "outputs": {
                            "qc_report": "# 出库质检报告\n\n核对品名、数量、易碎包装与面单一致。\n\n结论：通过\n"
                        }
                    }),
                );
            }
            "dispatch-plan" => {
                self.queue_message(
                    &request.session.id,
                    &request.turn.id,
                    json!({
                        "status": "completed",
                        "summary": "已完成发运计划",
                        "outputs": {
                            "dispatch_plan": "# 发运计划\n\n顺丰标快杭州直发，预计 24 小时内送达。\n"
                        }
                    }),
                );
            }
            "scan" => {
                let mut stage = self.scan_stage.lock().unwrap();
                *stage += 1;
                match *stage {
                    1 => {
                        // First attempt: ask human for scan events.
                        self.queue_message(
                            &request.session.id,
                            &request.turn.id,
                            json!({
                                "status": "needs_input",
                                "input_kind": "human_fact",
                                "summary": "请提供承运商实际揽收与中转扫描记录。",
                                "outputs": {}
                            }),
                        );
                    }
                    2 => {
                        // First attempt after human supplement: returns an exception scan
                        // so `track` marks `has_exception: true` and `exception-review` executes.
                        self.queue_message(
                            &request.session.id,
                            &request.turn.id,
                            json!({
                                "status": "completed",
                                "summary": "已整理扫描事件（含异常节点）",
                                "outputs": {
                                    "scan_events": {
                                        "events": [
                                            {
                                                "timestamp": "2026-11-29T10:00:00Z",
                                                "location": "杭州转运中心",
                                                "status": "in_transit",
                                                "note": "已揽收发出"
                                            },
                                            {
                                                "timestamp": "2026-11-29T15:00:00Z",
                                                "location": "杭州萧山分拨",
                                                "status": "exception",
                                                "note": "外箱受潮滞留待复检"
                                            }
                                        ]
                                    }
                                }
                            }),
                        );
                    }
                    3 => {
                        // Rework round: ask human for updated clean scan events.
                        self.queue_message(
                            &request.session.id,
                            &request.turn.id,
                            json!({
                                "status": "needs_input",
                                "input_kind": "human_fact",
                                "summary": "请提供复检换箱后的最新在途与派送扫描记录。",
                                "outputs": {}
                            }),
                        );
                    }
                    _ => {
                        // Rework round after human supplement: clean on-time delivery scans
                        // so `track` marks `has_exception: false` and `exception-review` is Skipped.
                        self.queue_message(
                            &request.session.id,
                            &request.turn.id,
                            json!({
                                "status": "completed",
                                "summary": "已整理最新正常签收扫描事件",
                                "outputs": {
                                    "scan_events": {
                                        "events": [
                                            {
                                                "timestamp": "2026-11-29T10:00:00Z",
                                                "location": "杭州转运中心",
                                                "status": "in_transit",
                                                "note": "已揽收发出"
                                            },
                                            {
                                                "timestamp": "2026-11-29T18:00:00Z",
                                                "location": "杭州西湖营业点",
                                                "status": "signed",
                                                "note": "客户本人签收"
                                            }
                                        ]
                                    }
                                }
                            }),
                        );
                    }
                }
            }
            "exception-review" => {
                *self.exception_review_runs.lock().unwrap() += 1;
                // Output blocking conclusion so logistics.authorize refuses deliver until rework.
                self.queue_message(
                    &request.session.id,
                    &request.turn.id,
                    json!({
                        "status": "completed",
                        "summary": "外箱受潮需重新复检换箱，当前阻塞签收",
                        "outputs": {
                            "exception_report": "# 异常处理报告\n\n外箱受潮尚未完成换箱复核，暂不放行签收。\n\n结论：阻塞\n"
                        }
                    }),
                );
            }
            other => panic!("unexpected agent step: {other}"),
        }
        Ok(())
    }

    fn answer_tool_call(&self, session: &Session, _: &Value, receipt: &ToolReceipt) -> Result<()> {
        self.domain_tool_receipts
            .lock()
            .unwrap()
            .push(receipt.clone());
        assert!(
            receipt.success,
            "domain tool call must succeed: {receipt:?}"
        );
        let output = receipt
            .structured_content
            .as_ref()
            .expect("domain tool receipt must include structured_content");
        assert_eq!(output["valid"], true, "order-validate output: {output}");
        let turn_id = self
            .turn_by_session
            .lock()
            .unwrap()
            .get(&session.id)
            .cloned()
            .unwrap();
        use ports::ConversationObservation as Event;
        self.pending.lock().unwrap().insert(
            session.id.clone(),
            vec![
                Event::Message {
                    turn: turn_id.clone(),
                    key: format!("fixture-msg-{turn_id}"),
                    content: json!({
                        "status": "completed",
                        "summary": "已根据人工补充复验订单并通过审核",
                        "outputs": {
                            "order_review": "# 订单审核报告\n\n已补全收货区县为西湖区并经 order-validate 复验通过。\n\n结论：通过\n",
                            "corrected_order": {
                                "changed": true,
                                "address": { "district": "西湖区" }
                            }
                        }
                    })
                    .to_string(),
                    kind: ConversationEventKind::Assistant,
                    mode: MessageMode::Full,
                    item: format!("fixture-item-{turn_id}"),
                },
                Event::Terminal {
                    turn: turn_id,
                    outcome: ports::ProviderTerminal::Completed,
                    reason: "outbound protocol fixture".into(),
                    quiescent: true,
                },
            ],
        );
        Ok(())
    }

    fn poll_session(&self, session: &Session) -> Result<Vec<ports::ConversationObservation>> {
        Ok(self
            .pending
            .lock()
            .unwrap()
            .remove(&session.id)
            .unwrap_or_default())
    }

    fn stop_session(&self, _: &Session, execution: &RuntimeExecution) -> Result<ports::WorkerStop> {
        Ok(ports::WorkerStop {
            operation_id: execution.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: false,
        })
    }

    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
}

fn fixture_binding_for_platform_agent(e: &Engine, c: &Command) -> RuntimeBinding {
    let configured = e.configured_agent_request(c).unwrap().unwrap();
    let state = e.store.snapshot().unwrap();
    let selected = state
        .configuration(c.payload["agent"].as_str().unwrap())
        .unwrap();
    let composition = state.resolve_agent(&selected.id).unwrap();
    let mut binding: RuntimeBinding = serde_json::from_value(json!({
        "installation": {
            "id": "fixture-runtime",
            "key": { "provider": "codex", "version": "fixture", "os": "linux", "arch": "aarch64" },
            "artifact": { "kind": "docker_image", "image_id": format!("sha256:{}", "a".repeat(64)) },
            "source": "explicit native port fixture",
            "license": "test"
        },
        "adapter_version": "fixture/v1",
        "model": "fixture-model",
        "tool_policy": "read_only",
        "work_type": "workflow",
        "configuration_digest": "a".repeat(64)
    }))
    .unwrap();
    binding.agent_configuration = Some(AgentExecutionConfiguration {
        context_protocol: None,
        integration_lock: Some(configured.integration_lock),
        agent_instance_id: "fixture-outbound-agent".into(),
        agent_revision_id: selected.id.clone(),
        composition_hash: selected.content_hash.clone(),
        model_revision_id: composition.model_ref,
        harness_revision_id: composition.harness_ref,
        model_provider: "openai".into(),
        model_parameters: Default::default(),
        tool_revisions: composition.tools,
    });
    let permissions = devdesk_adapters::permission_profiles::compile_permission_profiles(
        &state,
        &configured.permissions,
        Some(ExecutionScope {
            work_type: WorkType::Workflow,
            writable_paths: vec![],
            read_only_paths: vec![],
        }),
    )
    .unwrap();
    runtime::set_permissions(&mut binding, permissions);
    binding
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
            let mut c: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
            let original_fingerprint = devdesk_core::command_fingerprint(method, &c);
            let result = if method == "session.open" {
                c.payload["binding"] = json!(fixture_binding_for_platform_agent(engine, &c));
                workflow_intents::execute(engine, method, c, &original_fingerprint)
            } else if method == "workflow.tool.execute" {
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
    serde_json::from_str(include_str!(
        "../../../plugins/ecommerce-outbound/entity-types/outbound.json"
    ))
    .unwrap()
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
        digest: "ecommerce-outbound-test-digest".into(),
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
            "ecommerce-outbound-test-digest",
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
fn ecommerce_outbound_package_installs_with_zero_extensions_and_rejects_missing_capabilities() {
    let dir = tempfile::tempdir().unwrap();
    let packages = DomainPackages::open(dir.path(), dir.path()).unwrap();

    // 1. Valid package installs cleanly with ZERO extensions.
    let summary = packages.install(ECOMMERCE_ARCHIVE).unwrap();
    assert_eq!(summary["id"], "ecommerce-outbound");
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../plugins/ecommerce-outbound/domain.json"
    ))
    .unwrap();
    assert_eq!(summary["version"], manifest["version"]);
    assert!(
        manifest["requires"]
            .get("extensions")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty),
        "ecommerce-outbound must declare zero required extensions"
    );

    // 2. Catalog sources contain ZERO engineering tools.
    let (sources, defaults) = package_catalog_sources(ECOMMERCE_ARCHIVE).unwrap();
    let source = |id: &str| sources.iter().find(|record| record.id == id).unwrap();
    let standard = source(defaults["standard_ref"].as_str().unwrap());
    assert_eq!(
        standard.refs["root_workflow_refs"],
        json!([
            "ecommerce-outbound.workflow-order-placement:3",
            "ecommerce-outbound.workflow-warehouse-operations:4",
            "ecommerce-outbound.workflow-logistics-delivery:4",
        ])
    );
    let warehouse = source("ecommerce-outbound.workflow-warehouse-operations:4");
    let qc = warehouse.data["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["key"] == "inspect")
        .unwrap();
    assert_eq!(
        qc["inputs"]["allocation_plan"]["source"]["step"],
        "allocate"
    );
    assert!(
        sources
            .iter()
            .all(|record| !record.id.starts_with("engineering-tool-")),
        "ecommerce-outbound catalog must not declare any engineering tools"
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
    assert!(defaults["role_agent_bindings"].is_object());

    // 3. Negotiation rejection: requiring an unsupported platform handler must fail naming it.
    let missing_handler_zip = mutate_archive_manifest(ECOMMERCE_ARCHIVE, |manifest| {
        manifest["version"] = json!("0.1.1");
        let handlers = manifest["requires"]["handlers"]
            .as_array_mut()
            .expect("manifest must declare requires.handlers");
        handlers.push(json!("ecommerce-outbound.nonexistent.handler"));
    });
    let err = packages.install(&missing_handler_zip).unwrap_err();
    assert!(
        err.message
            .contains("ecommerce-outbound.nonexistent.handler"),
        "expected missing handler name in error: {err}"
    );

    // 4. Negotiation rejection: requiring a missing extension group must fail naming it.
    let missing_ext_zip = mutate_archive_manifest(ECOMMERCE_ARCHIVE, |manifest| {
        manifest["version"] = json!("0.1.2");
        manifest["requires"]["extensions"] = json!(["nonexistent-ext/1"]);
    });
    let err = packages.install(&missing_ext_zip).unwrap_err();
    assert!(
        err.message.contains("nonexistent-ext/1"),
        "expected missing extension name in error: {err}"
    );
}

fn bind_builtin_permissions(engine: &Engine) {
    let state = engine.store.snapshot().unwrap();
    let mut bindings = Vec::new();
    for (kind, target_id, profile) in [
        (
            PermissionTargetKind::Harness,
            "builtin-harness-codex-managed:2",
            "builtin-permission-harness-full-access:2",
        ),
        (
            PermissionTargetKind::Sandbox,
            "builtin-sandbox-docker:2",
            "builtin-permission-sandbox-full-access:2",
        ),
    ] {
        if state.configuration(target_id).is_err() {
            continue;
        }
        let target = permission_target(&state, kind, target_id).unwrap();
        if active_permission_binding(&state, &target).is_none() {
            bindings.push(json!({
                "target": target,
                "permission_revision_id": profile,
                "expected_revision": 0,
                "enforcement_contract": devdesk_adapters::permission_profiles::permission_contract(&state, &target).unwrap(),
            }));
        }
    }
    if !bindings.is_empty() {
        engine
            .execute(
                "permission.bindings.apply",
                Command {
                    command_id: id(),
                    target: None,
                    expected_revision: None,
                    payload: json!({ "bindings": bindings }),
                },
            )
            .unwrap();
    }
}

#[test]
fn ecommerce_outbound_three_workflows_end_to_end_with_gates_rework_and_conditional_skip() {
    let dir = tempfile::tempdir().unwrap();
    let project_id = id();
    let store = Arc::new(SqliteStore::open_project(dir.path(), &project_id).unwrap());
    let reader = Arc::new(NodeWorkerReader::new(store.clone()));
    let harness = Arc::new(OutboundProtocolHarness::default());

    let mut engine = Engine::new(
        store,
        Arc::new(FileArtifacts::new(dir.path().into())),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(NativeTools::new(dir.path()).unwrap()));
    engine.harness = harness.clone();
    engine.domain_reader = Some(reader.clone());
    engine.bootstrap().unwrap();
    bind_builtin_permissions(&engine);

    // Adopt ONLY ecommerce-outbound sources (no software-development installed).
    let (sources, defaults) = package_catalog_sources(ECOMMERCE_ARCHIVE).unwrap();
    let role_agent_bindings = defaults["role_agent_bindings"].clone();
    engine.adopt_domain_sources(&sources).unwrap();

    // Create a title-only shop project (no repository, no project_connection).
    engine
        .execute(
            "project.create",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({ "title": "华东自营店" }),
            },
        )
        .unwrap();

    // Seed master data: warehouse, carrier, stock-item.
    let warehouse_id = id();
    write_entity(
        &engine,
        &project_id,
        &warehouse_id,
        "ecommerce-outbound.warehouse:1",
        json!({
            "code": "WH-HZ-01",
            "name": "杭州一号仓",
            "province": "浙江省",
            "city": "杭州市",
            "active": true
        }),
        json!({}),
    );
    let carrier_id = id();
    write_entity(
        &engine,
        &project_id,
        &carrier_id,
        "ecommerce-outbound.carrier:1",
        json!({
            "code": "SF-EXP",
            "name": "顺丰速运",
            "active": true,
            "provinces": ["浙江省", "上海市", "江苏省"],
            "max_weight_kg": 50.0,
            "services": [
                { "level": "express", "transit_hours": 24, "max_weight_kg": 30.0 },
                { "level": "standard", "transit_hours": 48, "max_weight_kg": 50.0 }
            ]
        }),
        json!({}),
    );
    let stock_id = id();
    write_entity(
        &engine,
        &project_id,
        &stock_id,
        "ecommerce-outbound.stock-item:1",
        json!({
            "sku": "SKU-MUG-01",
            "name": "陶瓷保温杯",
            "unit_price": 120.0,
            "weight_kg": 0.45,
            "volume_cm3": 1200.0,
            "fragile": true,
            "warehouses": [{
                "warehouse_code": "WH-HZ-01",
                "available_qty": 50,
                "bin_location": "A-01-02"
            }]
        }),
        json!({ "warehouse": [warehouse_id] }),
    );

    // Create an initial order with missing address.district to trigger needs_input + correction.
    let order_id = id();
    let order_data = json!({
        "order_number": "ORD-20261129-001",
        "customer_name": "林青",
        "customer_phone": "13800138000",
        "service_level": "express",
        "address": {
            "province": "浙江省",
            "city": "杭州市",
            "district": "",
            "street": "文一西路 969 号"
        },
        "items": [{
            "sku": "SKU-MUG-01",
            "name": "陶瓷保温杯",
            "quantity": 2,
            "unit_price": 120.0
        }],
        "discount": 0.0,
        "shipping_fee": 12.0,
        "total_amount": 252.0,
        "payment_status": "paid",
        "created_at": "2026-11-29T09:00:00Z"
    });
    write_entity(
        &engine,
        &project_id,
        &order_id,
        "ecommerce-outbound.order:1",
        order_data.clone(),
        json!({}),
    );

    // Structured rejection test: order.accept must reject invalid corrected_order directly.
    let bad_accept = ports::DomainReader::read(
        reader.as_ref(),
        &project_id,
        "ecommerce-outbound.order.accept",
        json!({
            "order": order_data,
            "corrected_order": { "changed": false }
        }),
    )
    .unwrap_err();
    assert_eq!(bad_accept.code, "corrected_order_invalid");

    // =========================================================================
    // Workflow 1: Order Placement (order -> sales-order)
    // =========================================================================
    let wf1 = engine
        .start_domain_workflow(
            &Command {
                command_id: id(),
                target: Some(order_id.clone()),
                expected_revision: Some(1),
                payload: json!({
                    "workflow_ref": "ecommerce-outbound.workflow-order-placement:3",
                    "orchestration": { "mode": "rust" },
                    "role_agent_bindings": role_agent_bindings,
                    "inputs": {}
                }),
            },
            &workflow_binding(
                "ecommerce-outbound.order:1",
                "ecommerce-outbound.workflow-order-placement:3",
            ),
        )
        .unwrap();
    let wf1_id = wf1["id"].as_str().unwrap().to_owned();
    drive(&engine, 12);

    // validate completed (found missing district); review asked needs_input.
    let inst1 = instance(&engine, &wf1_id);
    assert_eq!(step_of(&inst1, "validate")["status"], "completed");
    assert_eq!(step_of(&inst1, "review")["status"], "waiting_input");

    // Human supplies the missing district.
    engine
        .execute(
            "workflow.step.input",
            Command {
                command_id: id(),
                target: Some(wf1_id.clone()),
                expected_revision: Some(
                    engine
                        .store
                        .snapshot()
                        .unwrap()
                        .configuration(&wf1_id)
                        .unwrap()
                        .revision,
                ),
                payload: json!({
                    "step": "review",
                    "input": "收货区县确认为西湖区"
                }),
            },
        )
        .unwrap();
    drive(&engine, 12);

    // Agent called real domain tool `ecommerce-outbound.order-validate` and paused for human confirmation.
    assert_eq!(harness.domain_tool_receipts.lock().unwrap().len(), 1);
    confirm_human_step(&engine, &wf1_id, "review");
    drive(&engine, 12);

    let inst1 = instance(&engine, &wf1_id);
    assert_eq!(inst1["status"], "completed");
    let sub1 = engine.read_domain_submission(&wf1_id).unwrap().unwrap();
    let sales_order_id = sub1["entities"]["sales_order"].as_str().unwrap().to_owned();
    let sales_order = engine.read_domain_entity(&sales_order_id).unwrap();
    assert_eq!(sales_order["type_ref"], "ecommerce-outbound.sales-order:1");
    assert_eq!(sales_order["relations"]["order"], json!([order_id]));
    assert_eq!(sales_order["data"]["address"]["district"], "西湖区");

    // =========================================================================
    // Workflow 2: Warehouse Operations (sales-order -> shipment)
    // Round 1: short pick -> handover rejected by warehouse.authorize gate
    // Rework -> Round 2: clean pick -> handover succeeds -> shipment created
    // =========================================================================
    let wf2 = engine
        .start_domain_workflow(
            &Command {
                command_id: id(),
                target: Some(sales_order_id.clone()),
                expected_revision: Some(1),
                payload: json!({
                    "workflow_ref": "ecommerce-outbound.workflow-warehouse-operations:4",
                    "orchestration": { "mode": "rust" },
                    "role_agent_bindings": role_agent_bindings,
                    "inputs": {}
                }),
            },
            &workflow_binding(
                "ecommerce-outbound.sales-order:1",
                "ecommerce-outbound.workflow-warehouse-operations:4",
            ),
        )
        .unwrap();
    let wf2_id = wf2["id"].as_str().unwrap().to_owned();
    drive(&engine, 20);

    // Round 1: allocate, pick-plan (with short_picks), pick, pack done; inspect awaits human confirmation.
    confirm_human_step(&engine, &wf2_id, "inspect");
    drive(&engine, 12);

    // Evidence gate `warehouse.authorize` must reject handover because `pick_record.has_short_pick == true`!
    let inst2 = instance(&engine, &wf2_id);
    let handover_r1 = step_of(&inst2, "handover");
    assert_eq!(handover_r1["status"], "failed");
    assert!(
        handover_r1["failure"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("短拣"),
        "expected short-pick gate refusal, got: {:?}",
        handover_r1["failure"]
    );
    assert_ne!(inst2["status"], "completed");

    // Trigger rework back to `allocate` so round 2 picks cleanly with zero short picks.
    let wf2_row = engine
        .store
        .snapshot()
        .unwrap()
        .configuration(&wf2_id)
        .unwrap()
        .clone();
    engine
        .execute(
            "workflow.step.rework",
            Command {
                command_id: id(),
                target: Some(wf2_id.clone()),
                expected_revision: Some(wf2_row.revision),
                payload: json!({
                    "step": "allocate",
                    "plan_revision_id": wf2_row.data["active_plan_revision_id"],
                    "control_version": wf2_row.data["control_version"],
                    "reason": "补货后重新分配并全量拣货"
                }),
            },
        )
        .unwrap();
    drive(&engine, 20);

    confirm_human_step(&engine, &wf2_id, "inspect");
    drive(&engine, 12);

    let inst2 = instance(&engine, &wf2_id);
    assert_eq!(inst2["status"], "completed");
    let sub2 = engine.read_domain_submission(&wf2_id).unwrap().unwrap();
    let shipment_id = sub2["entities"]["shipment"].as_str().unwrap().to_owned();
    let shipment = engine.read_domain_entity(&shipment_id).unwrap();
    assert_eq!(shipment["type_ref"], "ecommerce-outbound.shipment:1");
    assert_eq!(
        shipment["relations"]["sales_order"],
        json!([sales_order_id])
    );
    assert_eq!(shipment["data"]["warehouse_code"], "WH-HZ-01");

    // =========================================================================
    // Workflow 3: Logistics Delivery (shipment -> delivery-receipt)
    // Round 1: exception scan -> exception-review executes (blocking) -> deliver rejected
    // Rework -> Round 2: clean scan -> exception-review Skipped -> deliver + human confirm -> receipt
    // =========================================================================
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

    let logistics = "ecommerce-outbound.workflow-logistics-delivery:4";
    let binding = workflow_binding("ecommerce-outbound.shipment:1", logistics);
    let spec = sources
        .iter()
        .find(|row| row.id == "ecommerce-outbound.spec-shipment:1")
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
            payload: json!({"name":"Concurrent shipment specification", "data":spec.data}),
        },
        attempts: AtomicUsize::new(0),
    });
    engine.store = racing.clone();
    let command = Command {
        command_id: id(),
        target: Some(shipment_id.clone()),
        expected_revision: Some(1),
        payload: json!({"workflow_ref": logistics, "orchestration": {"mode": "rust"},
            "role_agent_bindings": role_agent_bindings, "inputs": {}}),
    };
    let wf3 = engine.start_domain_workflow(&command, &binding).unwrap();
    assert_eq!(
        engine.start_domain_workflow(&command, &binding).unwrap()["id"],
        wf3["id"]
    );
    assert_eq!(racing.attempts.load(Ordering::SeqCst), 2);
    engine.store = underlying;
    let wf3_id = wf3["id"].as_str().unwrap().to_owned();
    drive(&engine, 16);

    // `scan` pauses for human scan events.
    let inst3 = instance(&engine, &wf3_id);
    assert_eq!(step_of(&inst3, "scan")["status"], "waiting_input");

    // Round 1 human supplement: triggers exception scan -> exception-review runs (blocking) -> deliver rejected!
    engine
        .execute(
            "workflow.step.input",
            Command {
                command_id: id(),
                target: Some(wf3_id.clone()),
                expected_revision: Some(
                    engine
                        .store
                        .snapshot()
                        .unwrap()
                        .configuration(&wf3_id)
                        .unwrap()
                        .revision,
                ),
                payload: json!({
                    "step": "scan",
                    "input": "杭州萧山分拨外箱受潮滞留待复检"
                }),
            },
        )
        .unwrap();
    drive(&engine, 20);

    let inst3 = instance(&engine, &wf3_id);
    assert_eq!(*harness.exception_review_runs.lock().unwrap(), 1);
    assert_eq!(step_of(&inst3, "exception-review")["status"], "completed");
    let deliver_r1 = step_of(&inst3, "deliver");
    assert_eq!(deliver_r1["status"], "failed");
    assert!(
        deliver_r1["failure"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("异常"),
        "expected logistics exception gate refusal, got: {:?}",
        deliver_r1["failure"]
    );

    // Rework back to `scan` to supply clean on-time delivery scans.
    let wf3_row = engine
        .store
        .snapshot()
        .unwrap()
        .configuration(&wf3_id)
        .unwrap()
        .clone();
    engine
        .execute(
            "workflow.step.rework",
            Command {
                command_id: id(),
                target: Some(wf3_id.clone()),
                expected_revision: Some(wf3_row.revision),
                payload: json!({
                    "step": "scan",
                    "plan_revision_id": wf3_row.data["active_plan_revision_id"],
                    "control_version": wf3_row.data["control_version"],
                    "reason": "换箱复检后补充最新在途签收记录"
                }),
            },
        )
        .unwrap();
    drive(&engine, 12);

    assert_eq!(
        step_of(&instance(&engine, &wf3_id), "scan")["status"],
        "waiting_input"
    );
    engine
        .execute(
            "workflow.step.input",
            Command {
                command_id: id(),
                target: Some(wf3_id.clone()),
                expected_revision: Some(
                    engine
                        .store
                        .snapshot()
                        .unwrap()
                        .configuration(&wf3_id)
                        .unwrap()
                        .revision,
                ),
                payload: json!({
                    "step": "scan",
                    "input": "杭州西湖营业点已由客户本人正常签收"
                }),
            },
        )
        .unwrap();
    drive(&engine, 20);

    // Conditional step `exception-review` must now be Skipped, and `deliver` must pass
    // the evidence gate (proving skipped conditional sources do not block) and pause for confirmation!
    let inst3 = instance(&engine, &wf3_id);
    assert_eq!(step_of(&inst3, "exception-review")["status"], "skipped");
    assert_eq!(step_of(&inst3, "deliver")["status"], "waiting_confirmation");
    confirm_human_step(&engine, &wf3_id, "deliver");
    drive(&engine, 12);

    let inst3 = instance(&engine, &wf3_id);
    assert_eq!(inst3["status"], "completed");
    let sub3 = engine.read_domain_submission(&wf3_id).unwrap().unwrap();
    let receipt_id = sub3["entities"]["delivery_receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    let receipt = engine.read_domain_entity(&receipt_id).unwrap();
    assert_eq!(receipt["type_ref"], "ecommerce-outbound.delivery-receipt:1");
    assert_eq!(receipt["relations"]["shipment"], json!([shipment_id]));
    assert_eq!(receipt["data"]["status"], "signed");
    assert_eq!(receipt["data"]["had_exception"], false);

    // =========================================================================
    // Reverse verification: zero engineering / software-development artifacts
    // =========================================================================
    let state = engine.store.snapshot().unwrap();
    assert!(
        state
            .projects
            .iter()
            .all(|p| p.workspace.is_empty() && p.connection.is_none()),
        "ecommerce-outbound project must not carry workspace or repository connection"
    );
    assert!(
        state
            .governance
            .iter()
            .all(|r| !r.id.starts_with("software-development.")),
        "project store must not contain any software-development records"
    );
    let called_handlers: Vec<String> = reader
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|(handler, _)| handler.clone())
        .collect();
    for expected_handler in [
        "ecommerce-outbound.order.validate",
        "ecommerce-outbound.order.accept",
        "ecommerce-outbound.order.authorize",
        "ecommerce-outbound.warehouse.allocate",
        "ecommerce-outbound.warehouse.pick",
        "ecommerce-outbound.warehouse.pack",
        "ecommerce-outbound.warehouse.handover",
        "ecommerce-outbound.warehouse.authorize",
        "ecommerce-outbound.logistics.select-carrier",
        "ecommerce-outbound.logistics.dispatch",
        "ecommerce-outbound.logistics.track",
        "ecommerce-outbound.logistics.deliver",
        "ecommerce-outbound.logistics.authorize",
    ] {
        assert!(
            called_handlers.iter().any(|h| h == expected_handler),
            "expected all 13 domain handlers to execute; missing {expected_handler}"
        );
    }
}

#[test]
fn ecommerce_outbound_package_preserves_catalog_directory_layout() {
    let mut reader = zip::ZipArchive::new(Cursor::new(ECOMMERCE_ARCHIVE)).unwrap();
    let mut manifest_bytes = Vec::new();
    reader
        .by_name("configurations/manifest.json")
        .unwrap()
        .read_to_end(&mut manifest_bytes)
        .unwrap();
    let bundle: Value = serde_json::from_slice(&manifest_bytes).unwrap();
    for (kind, prefix) in [
        ("role", "roles/"),
        ("skill", "skills/"),
        ("spec", "specs/"),
        ("delivery_type", "deliveries/"),
        ("workflow", "workflows/"),
        ("standard", "standards/"),
        ("capability", "capabilities/"),
        ("agent", "agents/"),
        ("tool", "tools/"),
        ("permission_profile", "permissions/profiles/"),
    ] {
        let entries = bundle["types"][kind].as_array().unwrap();
        assert!(!entries.is_empty(), "expected entries for {kind}");
        for entry in entries {
            let relative = entry.as_str().unwrap();
            assert!(
                relative.starts_with(prefix),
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
