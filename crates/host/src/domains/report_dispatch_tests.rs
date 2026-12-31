//! Offline controller fixture. It can only send ordinary tool requests.
//! All receipt creation, workbook operations and plan checks use Host services.
use super::*;
use devdesk_core::{id, ports};
use devdesk_domain::{MaterialRef, Result, RuntimeExecution, Session, ToolReceipt};
use ports::ConversationObservation as Observation;
use std::{fs, path::PathBuf, sync::Mutex};

#[derive(Default)]
struct Script {
    active: Mutex<Option<(String, String, Value)>>,
    queue: Mutex<Vec<Observation>>,
    replies: Mutex<Vec<ToolReceipt>>,
}

impl ports::Harness for Script {
    fn identity(&self) -> String {
        "fixture:report-dispatch".into()
    }
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        ports::Harness::open_session(&crate::test_runtime::IdleHarness, r)
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        let turn = r.turn.id.clone();
        *self.active.lock().unwrap() = Some((
            turn.clone(),
            r.session.external_session.clone().unwrap(),
            serde_json::from_str(&r.turn.input).unwrap(),
        ));
        self.queue.lock().unwrap().extend([
            Observation::Admitted {
                turn: turn.clone(),
                message: Some("fixture".into()),
                external_turn: Some(format!("native-{turn}")),
            },
            Observation::Consumed {
                turn,
                message: Some("fixture".into()),
            },
        ]);
        Ok(())
    }
    fn poll_session(&self, _: &Session) -> Result<Vec<Observation>> {
        Ok(std::mem::take(&mut *self.queue.lock().unwrap()))
    }
    fn answer_tool_call(&self, _: &Session, _: &Value, r: &ToolReceipt) -> Result<()> {
        self.replies.lock().unwrap().push(r.clone());
        Ok(())
    }
    fn stop_session(&self, _: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        Ok(ports::WorkerStop {
            operation_id: e.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: true,
        })
    }
    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
    fn session_log(&self, _: &RuntimeExecution) -> Result<Option<String>> {
        Ok(None)
    }
}

struct Run {
    app: App,
    actor: Arc<Script>,
    project: String,
    epoch: u64,
    root: String,
}

impl Run {
    fn workspace(&self) -> Arc<Workspace> {
        self.app.workspace().unwrap()
    }
    fn domain(&self, name: &str, mut data: Value) -> Value {
        data["project_id"] = json!(self.project);
        data["epoch"] = json!(self.epoch);
        dispatch(&self.app, name, data, workspace::RequestOrigin::Fixture).unwrap()
    }
    fn rpc(&self, name: &str, mut data: Value) -> Value {
        data["project_id"] = json!(self.project);
        data["domain_epoch"] = json!(self.epoch);
        self.workspace()
            .dispatch_public_rpc(name, data)
            .unwrap()
            .value
    }
    fn read(&self) -> Value {
        self.domain("query.domain.workflow", json!({"execution_id":self.root}))
    }
    fn tick(&self) {
        let engine = self
            .workspace()
            .project_engine(Some(&self.project))
            .unwrap();
        for intent in engine.pending_workflow_intents().unwrap() {
            let method = intent.data["method"].as_str().unwrap();
            let mut command: Command =
                serde_json::from_value(intent.data["command"].clone()).unwrap();
            let result = match method {
                "session.open" => {
                    command.payload.as_object_mut().unwrap().remove("binding");
                    engine.open_prepared_session(
                        &crate::test_runtime::ResourceFixture {
                            store: engine.store.as_ref(),
                        },
                        command,
                    )
                }
                "workflow.tool.execute" => {
                    let prepared = engine
                        .prepare_configured_platform(&command)
                        .unwrap()
                        .unwrap();
                    engine.enqueue_prepared_platform_tool(&command, prepared.request(), &prepared)
                }
                _ => engine.execute(method, command),
            };
            engine.observe_workflow_intent(&intent, &result).unwrap();
            result.unwrap();
        }
        engine.tick(1).unwrap();
    }
    fn command(&self, name: &str, args: Value) -> ToolReceipt {
        let reply = self.propose(name, args);
        assert!(
            reply.success,
            "rejected {name}: {:?} {:?}",
            reply.error, reply.content
        );
        reply
    }
    fn propose(&self, name: &str, args: Value) -> ToolReceipt {
        let (turn, thread, _) = self.actor.active.lock().unwrap().clone().unwrap();
        let count = self.actor.replies.lock().unwrap().len();
        self.actor
            .queue
            .lock()
            .unwrap()
            .push(Observation::ToolCall {
                turn: turn.clone(),
                thread,
                external_turn: format!("native-{turn}"),
                request: json!(count + 1),
                call: format!("command-{count}"),
                tool: format!("devdesk_{}", name.replace('.', "_")),
                arguments: args,
                workspace_dir: String::new(),
            });
        for _ in 0..50 {
            self.tick();
            if let Some(reply) = self.actor.replies.lock().unwrap().get(count).cloned() {
                eprintln!("received {name} success={}", reply.success);
                return reply;
            }
        }
        panic!("response timeout {name}")
    }
    fn change_checks(&self, mode: &str) -> Value {
        let runtime = &self.read()["runtime"];
        let original = &runtime["plan"]["document"]["steps"][0];
        let change = |kind: &str, op: Value| {
            let args = json!({"project_id":self.project,"domain_epoch":self.epoch,
                "id":self.root,"changeset":{"plan_revision_id":runtime["active_plan_revision_id"],
                "reason":"fixture checks receipt provenance","operations":[op]}});
            match self
                .workspace()
                .dispatch_public_rpc("query.workflow_change_preview", args)
            {
                Ok(_) => {
                    eprintln!("preview {mode} {kind} allowed");
                    Value::Null
                }
                Err(e) => {
                    eprintln!("preview {mode} {kind} rejected {}", e.message);
                    json!({"code":e.code,"message":e.message})
                }
            }
        };
        let mutate = |kind: &str, pointer: &str, value: Value| {
            let mut altered = original.clone();
            *altered.pointer_mut(pointer).unwrap() = value;
            change(kind, json!({"type":"upsert_step","step":altered}))
        };
        let mut extra = original.clone();
        extra["key"] = json!("duplicate");
        extra["node_id"] = json!("");
        let mut inputs = runtime["inputs"].clone();
        inputs["request"]["day"] = json!("2026-12-15");
        if mode != "agent-auto" {
            let mut schedule = original.clone();
            schedule["budget"]["timeout_seconds"] = json!(420);
            assert!(change("schedule", json!({"type":"upsert_step","step":schedule})).is_null());
        }
        let mut redirect = runtime["plan"]["document"].clone();
        redirect["outputs"]["result"]["pointer"] = json!("/samples/0");
        json!({
            "scale":mutate("scale","/executor/arguments/plan/value/compute/scale",json!(1)),
            "operation":mutate("operation","/executor/arguments/operation/value",json!("preview")),
            "origin":mutate("origin","/executor/arguments/day",json!({"type":"constant","value":"2026-12-14"})),
            "extra":change("extra",json!({"type":"upsert_step","step":extra})),
            "replace_input":change("replace_input",json!({"type":"set_inputs","inputs":inputs})),
            "redirect":change("redirect",json!({"type":"replace_plan","document":redirect})),
            "remove":change("remove",json!({"type":"remove_step","node_id":original["node_id"]}))
        })
    }
    fn launch(&mut self, mode: &str, defaults: &Value, materials: &Value) -> Value {
        let rev = self.rpc("query.workspace", json!({}))["active_project"]["revision"].clone();
        let cfg = json!({"workflow_ref":defaults["workflow_ref"],"standard_ref":defaults["standard_ref"],
            "role_agent_bindings":defaults["role_agent_bindings"],"orchestration":{"mode":mode},
            "orchestrator_role_ref":defaults["orchestrator_role_ref"]});
        self.rpc(
            "project.configuration.update",
            json!({"target":self.project,"command_id":id(),"expected_revision":rev,"payload":cfg}),
        );
        let entity=self.domain("domain.entity.put",json!({"entity_id":id(),"type_ref":"construction-daily.batch:1","expected_revision":0,"command_id":id(),
            "data":{"day":"2026-12-14","materials":materials,"revision":1}}));
        let work = self.rpc(
            "query.work_configuration",
            json!({"owner_id":entity["id"],"view":"start"}),
        )["configuration"]
            .clone();
        assert_eq!(work["data"]["orchestration"]["mode"], mode);
        let start=self.domain("domain.workflow.start",json!({"entity_id":entity["id"],"expected_revision":entity["revision"],"work_configuration_ref":work["id"],"command_id":id()}));
        self.root = start["execution_id"].as_str().unwrap().into();
        eprintln!("started {mode} {}", self.root);
        json!({"work":work["id"],"entity":entity["id"],"root":self.root})
    }
}

#[test]
#[ignore = "requires SDK inputs generated by tests/entrypoints/report_dispatch.py"]
fn report_dispatch_same_entity() {
    let source = PathBuf::from(std::env::var_os("DEVDESK_TEST_REPORT_DISPATCH").unwrap());
    let plan: Value = serde_json::from_slice(&fs::read(source.join("plan.json")).unwrap()).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let actor = Arc::new(Script::default());
    let mut adapters = crate::test_runtime::adapters();
    adapters.harness = actor.clone();
    let w = Workspace::open_with_adapters(directory.path(), adapters).unwrap();
    let app = App {
        lifecycle: lifecycle::Lifecycle::new(true),
        workspace: RwLock::new(Some(w.clone())),
        sessions: sessions::Sessions::new(
            4321,
            false,
            "fixture-token".repeat(3),
            "fixture".into(),
            "test",
            None,
        )
        .unwrap(),
        authority: "127.0.0.1:4321".into(),
        origin: "http://127.0.0.1:4321".into(),
        web_root: None,
        require_startup_credentials: false,
        domain_epoch: tokio::sync::watch::channel(0).0,
        event_admission: Default::default(),
        sandboxes: Default::default(),
        service_wake: Default::default(),
        stopping: AtomicBool::new(false),
        shutdown: tokio::sync::Notify::new(),
    };
    let domain =
        |name: &str, data| dispatch(&app, name, data, workspace::RequestOrigin::Fixture).unwrap();
    let bytes = fs::read(source.join("daily.zip")).unwrap();
    let archive = STANDARD.encode(bytes);
    let review = domain("domain.review", json!({"archive":archive}));
    let install = domain(
        "domain.install",
        json!({"archive":archive,"approved_review_digest":review["review_digest"]}),
    );
    let before = domain("query.domain.active", json!({}));
    let activated = domain(
        "domain.activate",
        json!({"digest":install["digest"],"epoch":before["epoch"]}),
    );
    let epoch = activated["epoch"].as_u64().unwrap();
    let defaults = domain("query.domain.active", json!({}))["defaults"].clone();
    let project = domain(
        "domain.project.create",
        json!({"command_id":id(),"epoch":epoch,"title":"Daily dispatch"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let engine = w.project_engine(Some(&project)).unwrap();
    let refs = json!(["工程量.xlsx", "人工.xlsx"].map(|n| {
        engine
            .seal_material(&project, n, "input", &fs::read(source.join(n)).unwrap())
            .unwrap()
    }));
    let note = engine
        .seal_material(
            &project,
            "说明.txt",
            "attachment",
            "日报已完成，工效为 2.50".as_bytes(),
        )
        .unwrap();
    let process = |operation: &str, day: &str| {
        crate::material_processor::process(
            &engine,
            &project,
            &json!({"command_id":id(),"operation":operation,"plan":plan,"day":day,"materials":refs}),
        )
    };
    let preview = process("preview", "2026-12-14").unwrap();
    let rejected = ["preview", "render"].map(|name| process(name, "2026-12-15").unwrap_err());
    assert_eq!(rejected[0].message, rejected[1].message);
    assert!(rejected[0].message.contains("业务日期"));
    assert_eq!(
        rejected[0].context[0].details,
        rejected[1].context[0].details
    );
    let mut run = Run {
        app,
        project,
        epoch,
        actor,
        root: String::new(),
    };
    let mut evidence = json!({"project":run.project,"preview":preview,"bad_day":rejected,"materials":refs,"note":note});
    for mode in ["rust", "agent-workflow", "agent-auto"] {
        *run.actor.active.lock().unwrap() = None;
        let mut receipt = run.launch(mode, &defaults, &refs);
        if mode != "rust" {
            for _ in 0..60 {
                run.tick();
                if run.actor.active.lock().unwrap().is_some() {
                    break;
                }
            }
            let input = run.actor.active.lock().unwrap().clone().unwrap().2;
            if mode == "agent-auto" {
                let p = &input["planning"];
                assert!(p["required"].is_null());
                assert!(
                    p["workflow_ref"]
                        .as_str()
                        .is_some_and(|w| w.starts_with("runtime-plan-"))
                );
                let args = json!({
                    "expected_revision": p["expected_revision"],
                    "workflow_ref": p["workflow_ref"],
                    "role_agent_bindings": p["role_agent_bindings"],
                    "inputs": {
                        "plan": {
                            "reason": "按业务日校验两份原件并动态编排制表",
                            "nodes": [{
                                "key": "render",
                                "dependencies": [],
                                "tool_ref": "builtin-tool-material-process:4",
                                "inputs": {
                                    "operation": {"type": "constant", "value": "render"},
                                    "plan": {"type": "constant", "value": plan},
                                    "day": {"type": "source", "source": {"step": "$workflow", "port": "request", "pointer": "/day"}},
                                    "materials": {"type": "source", "source": {"step": "$workflow", "port": "request", "pointer": "/materials"}}
                                }
                            }],
                            "result": "render"
                        }
                    }
                });
                let mut omit = args.clone();
                omit["inputs"]["plan"]
                    .as_object_mut()
                    .unwrap()
                    .remove("result");
                let refused = run.propose("workflow.start", omit);
                assert!(!refused.success);
                assert!(
                    refused.error.as_ref().unwrap()["message"]
                        .as_str()
                        .unwrap()
                        .contains("领域输出端口")
                );
                let mut bad_tool = args.clone();
                bad_tool["inputs"]["plan"]["nodes"][0]["tool_ref"] = json!("unauthorized-tool:1");
                let refused_tool = run.propose("workflow.start", bad_tool);
                assert!(!refused_tool.success);
                assert!(
                    refused_tool.error.as_ref().unwrap()["message"]
                        .as_str()
                        .unwrap()
                        .contains("白名单")
                );
                receipt["omission"] = json!(refused);
                run.command("workflow.start", args);
            }
        }
        receipt["reject"] = run.change_checks(mode);
        for _ in 0..50 {
            let view = run.read();
            let runtime = &view["runtime"];
            if runtime["status"] == "completed" {
                break;
            }
            let step = &runtime["steps"][0];
            if mode != "rust" {
                let mut args = json!({"instance_id":run.root,"plan_revision_id":runtime["active_plan_revision_id"],"expected_revision":view["record"]["revision"],"control_version":runtime["control_version"]});
                if step["status"] == "completed" {
                    run.command("workflow.complete", args);
                } else if matches!(
                    step["status"].as_str(),
                    Some("queued" | "awaiting_acceptance")
                ) {
                    args["step"] = step["step"].clone();
                    args["execution_id"] = step["id"].clone();
                    args["expected_step_revision"] =
                        view["step_revisions"][step["id"].as_str().unwrap()].clone();
                    if step["status"] == "queued" {
                        run.command("workflow.step.dispatch", args);
                    } else {
                        args["input_digest"] = step["input_digest"].clone();
                        args["outputs"] = step["outputs"].clone();
                        let mut forged = args.clone();
                        forged["outputs"]["result"] = json!(note.material_id);
                        let refused = run.propose("workflow.step.accept", forged);
                        assert!(!refused.success);
                        assert!(
                            refused.error.as_ref().unwrap()["message"]
                                .as_str()
                                .unwrap()
                                .contains("原产物")
                        );
                        receipt["forged_output"] = json!(refused);
                        run.command("workflow.step.accept", args);
                    }
                }
            }
            run.tick();
        }
        let view = run.read();
        let runtime = &view["runtime"];
        let step = &runtime["steps"][0];
        let op = &runtime["plan"]["document"]["steps"][0]["executor"];
        assert_eq!(op["tool_ref"], "builtin-tool-material-process:4");
        assert_eq!(op["arguments"]["operation"]["value"], "render");
        assert_eq!(op["arguments"]["plan"]["value"], plan);
        assert_eq!(runtime["inputs"]["request"]["materials"], refs);
        assert_eq!(runtime["inputs"]["request"]["day"], "2026-12-14");
        assert_eq!(
            runtime["plan"]["document_override"] == true,
            mode == "agent-auto"
        );
        receipt["input"] = runtime["inputs"]["request"].clone();
        receipt["executor"] = op.clone();
        receipt["role_agent_bindings"] = runtime["role_agent_bindings"].clone();
        receipt["mode"] = json!(mode);
        assert_eq!(
            runtime["status"], "completed",
            "{mode} {:?} {:?}",
            step["status"], step["reason"]
        );
        let business = run.domain(
            "query.domain.entities",
            json!({"types":["construction-daily.workbook:1"]}),
        );
        let book = business["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["origin"]["root_id"] == run.root)
            .unwrap();
        assert_eq!(book["origin"]["owner_id"], receipt["entity"]);
        assert_eq!(book["origin"]["producer"]["tool"], "material.process");
        assert_eq!(book["origin"]["producer"]["call_id"], step["tool_call_id"]);
        assert_eq!(book["origin"]["output_id"], step["outputs"]["result"]);
        assert_eq!(book["data"]["plan_digest"], preview["plan_digest"]);
        assert_eq!(book["data"]["samples"], preview["samples"]);
        let reference: MaterialRef =
            serde_json::from_value(book["data"]["output"].clone()).unwrap();
        fs::write(
            source.join(format!("{mode}.xlsx")),
            engine.read_material(&reference).unwrap(),
        )
        .unwrap();
        receipt["result"] = book["data"].clone();
        receipt["origin"] = book["origin"].clone();
        receipt["step"] = step.clone();
        receipt["standard"] = runtime["plan"]["standard_ref"].clone();
        receipt["workflow"] = runtime["workflow_ref"].clone();
        receipt["configuration"] = runtime["plan"]["work_configuration_ref"].clone();
        evidence[mode] = receipt;
        fs::write(
            source.join("evidence.json"),
            serde_json::to_vec_pretty(&evidence).unwrap(),
        )
        .unwrap();
        if let Some((turn, _, _)) = run.actor.active.lock().unwrap().clone() {
            run.actor.queue.lock().unwrap().push(Observation::Terminal {
                turn,
                outcome: ports::ProviderTerminal::Completed,
                reason: "fixture completed".into(),
                quiescent: true,
            });
        }
        for _ in 0..5 {
            run.tick();
        }
    }
    for mode in ["rust", "agent-workflow", "agent-auto"] {
        assert!(
            evidence[mode]["reject"]
                .as_object()
                .unwrap()
                .values()
                .all(Value::is_object),
            "{mode} {:?}",
            evidence[mode]["reject"]
        );
    }
}
