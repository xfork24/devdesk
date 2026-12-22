//! Isolated Host recovery tests. No provider or running project is used.
use super::*;

// Simulate the projection of an older Host. Do not modify immutable
// conversation events or hide the live worker index or its read version.
struct MissingStopJournal {
    inner: Arc<dyn ProjectStore>,
    turn: String,
}
delegate_aux_store_ports!(MissingStopJournal);
impl ResourceCommitStore for MissingStopJournal {
    fn root(&self) -> String {
        self.inner.root()
    }
    fn snapshot(&self) -> Result<ProjectState> {
        self.inner.snapshot()
    }
    delegated_resource_commit_store!(without_reads);
    fn read_resources(
        &self,
        keys: &[concurrency::ResourceKey],
    ) -> Result<Vec<concurrency::ResourceSnapshot>> {
        let mut result = self.inner.read_resources(keys)?;
        for row in &mut result {
            if row.resource.kind == "workflow_turn_observation"
                && row.resource.id == self.turn
                && let Some(observation) = &mut row.value
            {
                observation["stop_proofs"] = json!([]);
            }
        }
        Ok(result)
    }
    fn submit_changes(
        &self,
        changes: &concurrency::PreparedChangeSet,
    ) -> Result<concurrency::CommitOutcome> {
        self.inner.submit_changes(changes)
    }
}

pub(super) fn lose_stop_journal(e: &mut Engine, step: &Value) {
    e.store = Arc::new(MissingStopJournal {
        inner: e.store.clone(),
        turn: step["turn_id"].as_str().unwrap().to_owned(),
    });
}

fn invalid_turn(e: &mut Engine) -> (Value, Value) {
    let harness = Arc::new(RecordingAgent::default());
    harness
        .responses
        .lock()
        .unwrap()
        .push(json!("{\"status\":\"completed\",\"outputs\":{"));
    e.harness = harness;
    let (role, agent) = research_agent(e);
    let run = launch(
        e,
        &role,
        &agent,
        // One turn: a defective reply ends the step instead of being completed in its session.
        json!({"budget":{"max_turns":1,"timeout_seconds":60,"retry_limit":3},
            "outputs":{"risks":{"delivery_ref":"fixture-delivery-object:1"}}}),
    );
    drive(e, 8);
    let step = instance(e, &run["id"])["steps"][0].clone();
    assert!(
        matches!(
            step["status"].as_str(),
            Some("failed" | "needs_reconciliation")
        ),
        "{step}"
    );
    (run["id"].clone(), step)
}

#[test]
fn truncated_completed_turn_is_not_reparsed_forever() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let (root, step) = invalid_turn(&mut e);
    e.store
        .seed_fixture_state(None, &mut |state| {
            let row = state.governance.iter_mut().find(|r| r.id == root).unwrap();
            row.data["status"] = json!("needs_reconciliation");
            row.data["steps"][0]["status"] = json!("needs_reconciliation");
            row.revision += 1;
            row.content_hash = content_digest(&row.refs, &row.data);
            Ok(Value::Null)
        })
        .unwrap();
    // The provider result survived the crash but its stop journal did not.
    lose_stop_journal(&mut e, &step);
    command(
        &e,
        "workflow.step.retry",
        root.as_str(),
        json!({"execution_id":step["id"]}),
    )
    .unwrap();
    for _ in 0..5 {
        e.evaluate_workflows().unwrap();
    }
    let after = instance(&e, &root);
    assert_eq!(
        after["steps"][0]["retry_of"], step["id"],
        "{}",
        after["steps"][0]["reason"]
    );
    assert_eq!(after["steps"][0]["status"], "running");
    assert_eq!(after["steps"][0]["input_digest"], step["input_digest"]);
}

#[test]
fn pending_service_keeps_its_original_target_until_adoption_then_dispatches_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let (root, step) = invalid_turn(&mut e);
    let ns = "devdesk.workflow.delegation.v1";
    let key = format!("root:{}", root.as_str().unwrap());
    let mut gate = json!({"pending":["original"],"latest_by_key":{"study":{"id":"original","node":step["node_id"],"member":root,"revision":1}}});
    let report = json!({"status":"completed","result":{"source":"original"},"files":[]});
    let mut ticket = json!({"status":"reported","root":root,"member":root,"execution":step["id"],
        "id":"original","request":{"request_key":"study","revision":1},"node":step["node_id"],"service_origin":{"service":"fixture"},
        "report":report,"report_digest":configuration_hash(&report)});
    e.store
        .extension_state_put(ns, &key, Some(0), &gate)
        .unwrap();
    e.store
        .extension_state_put(ns, "out:original", Some(0), &ticket)
        .unwrap();
    for _ in 0..2 {
        let response = command(
            &e,
            "workflow.step.retry",
            root.as_str(),
            json!({"execution_id":step["id"]}),
        )
        .unwrap();
        assert_eq!(response["dispatch_scheduled"], true);
        e.evaluate_workflows().unwrap();
        assert_eq!(instance(&e, &root)["steps"][0]["id"], step["id"]);
    }
    drop(e);
    let e = engine(dir.path());
    ticket["status"] = json!("accepted");
    gate["pending"] = json!([]);
    e.store
        .extension_state_put(ns, "out:original", Some(1), &ticket)
        .unwrap();
    e.store
        .extension_state_put(ns, &key, Some(1), &gate)
        .unwrap();
    for _ in 0..5 {
        e.evaluate_workflows().unwrap();
    }
    let after = instance(&e, &root);
    assert_eq!(after["steps"][0]["retry_of"], step["id"]);
    assert_eq!(after["steps"][0]["status"], "running");
    // The service result is attached when the runtime session is opened.
    drive(&e, 1);
    e.evaluate_workflows().unwrap();
    let opened = instance(&e, &root);
    schemas::SCHEMAS.assert_valid("rpc.schema.json#/$defs/StepExecution", &opened["steps"][0]);
    assert_eq!(
        opened["steps"][0]["runtime_context"]["service_results"][0]["result"],
        report["result"]
    );
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .filter(
                |r| r.r#type == "workflow_dispatch" && r.definition_id == after["steps"][0]["id"]
            )
            .count(),
        1
    );
}

#[test]
fn capacity_release_after_restart_dispatches_the_same_request_once() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let (role, agent) = research_agent(&e);
    let step = |key: &str| {
        json!({"key":key,"name":key,"stage":"work",
        "executor":{"type":"agent","role_ref":role["id"]},"task_instructions":"调查当前任务",
        "outputs":{"risks":{"delivery_ref":"fixture-delivery-object:1"}}})
    };
    let mut scheduling = json!(WorkflowScheduling::default());
    scheduling["max_concurrency"] = json!(1);
    let workflow = publish(
        &e,
        json!({"schema_version":6,"scheduling":scheduling,
        "stages":[{"key":"work","name":"调查"}],"steps":[step("first"),step("second")]}),
    );
    let project = command(&e, "project.create", None, json!({"title":"排队重试"})).unwrap();
    let run = command(
        &e,
        "workflow.start",
        project["id"].as_str(),
        json!({"workflow_ref":workflow["id"],
        "role_agent_bindings":{role["id"].as_str().unwrap():agent["id"]}}),
    )
    .unwrap();
    let root = &run["id"];
    command(
        &e,
        "workflow.step.dispatch",
        root.as_str(),
        json!({"step":"first"}),
    )
    .unwrap();
    let running = instance(&e, root)["steps"][0]["id"].clone();
    e.store.seed_fixture_state(None,&mut |state|{
        let row=state.governance.iter_mut().find(|r|r.id==*root).unwrap();
        row.data["steps"][1]["status"]=json!("failed");
        row.data["steps"][1]["failure"]=json!({"code":"blocked","source_ref":"fixture","message":"interrupted","kind":"technical","effect":"not_applied"});
        row.revision+=1;
        row.content_hash=content_digest(&row.refs,&row.data);
        Ok(Value::Null)
    }).unwrap();
    let response = command(
        &e,
        "workflow.step.retry",
        root.as_str(),
        json!({"step":"second"}),
    )
    .unwrap();
    let successor = &response["execution"]["id"];
    for _ in 0..2 {
        e.evaluate_workflows().unwrap();
    }
    assert_eq!(instance(&e, root)["steps"][1]["status"], "queued");
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_reconciliation"
                && r.data["retry_execution_id"] == *successor
                && r.data["status"] == "retry_ready")
    );
    drop(e);
    let e = engine(dir.path());
    command(
        &e,
        "workflow.execution.stop",
        root.as_str(),
        json!({"execution_id":running}),
    )
    .unwrap();
    for _ in 0..4 {
        e.evaluate_workflows().unwrap();
    }
    let state = instance(&e, root);
    assert_eq!(state["steps"][1]["id"], *successor);
    assert_eq!(
        state["steps"][1]["status"], "running",
        "{}",
        state["steps"][0]["status"]
    );
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_dispatch" && r.definition_id == *successor)
            .count(),
        1
    );
}

#[path = "../../../../tests/support/permissions.rs"]
mod permissions;

#[test]
fn missing_external_receipt_waits_for_writer_then_restarts_with_unknown_effect() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let executor = Arc::new(ReceiptRace {
        inner: NativeTools::new(dir.path()).unwrap(),
        store: e.store.clone(),
        change: "missing-receipt",
        calls: Default::default(),
    });
    e.tool_executor = Some(executor.clone());
    let workflow = publish(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Capture"}],"steps":[{
        "key":"capture","name":"Capture","stage":"work","executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
        "arguments":{"material":{"type":"constant","value":{"source":"immutable input"}}}},
        "outputs":{"receipt":{"delivery_ref":"fixture-delivery-object:1"}}}]}),
    );
    let project = command(&e, "project.create", None, json!({"title":"工具回执丢失"})).unwrap();
    let run = command(
        &e,
        "workflow.start",
        project["id"].as_str(),
        json!({"workflow_ref":workflow["id"],"role_agent_bindings":{}}),
    )
    .unwrap();
    let root = &run["id"];
    let step = instance(&e, root)["steps"][0].clone();
    let call = id();
    let mut catalog = e.store.snapshot().unwrap();
    let lock = permissions::prepare(
        &mut catalog,
        HarnessProvider::Codex,
        PermissionPolicy::full_access(),
    );
    let permissions = devdesk_adapters::permission_profiles::compile_permission_profiles(
        &catalog,
        &lock,
        Some(ExecutionScope {
            work_type: WorkType::Workflow,
            writable_paths: vec![],
            read_only_paths: vec![],
        }),
    )
    .unwrap();
    let invocation = json!({"id":call,"project_id":project["id"],"operation_id":step["id"],"call_id":"fixture",
        "tool":{"revision_id":"test-tool","content_hash":"test","definition":{
            "schema_version":2,"qualified_name":"lookup","description":"Offline test","integration_ref":"source",
            "implementation":{"kind":"http_api","method":"GET","path":"/receipt","parameters":[]},
            "input_schema":{"type":"object","properties":{}},"effect":"read_only"},
            "integration":{"source":{"kind":"http_api","base_url":"https://service.example.test"},"description":"fixture"},
            "integration_hash":"source","binding_ref":"fixture","binding_hash":"fixture",
            "binding":{"integration_ref":"source","auth":IntegrationAuth::None,"harness_ref":DEFAULT_HARNESS_ID,
                "sandbox_ref":DEFAULT_PERMISSION_SANDBOX,"allowed_origins":[],"allow_private_network":false,
                "allowed_tools":["test-tool"],"timeout_ms":5000,"max_result_bytes":65536}},
        "arguments":{},"permissions":permissions,"image_id":"fixture","workspace_dir":"","input_hash":"fixture"});
    serde_json::from_value::<ToolInvocation>(invocation.clone()).unwrap();
    e.store.seed_fixture_state(None,&mut |state|{
        let row=state.governance.iter_mut().find(|r|r.id==*root).unwrap();
        row.data["status"]=json!("needs_reconciliation");
        row.data["steps"][0]["status"]=json!("needs_reconciliation");
        row.data["steps"][0]["tool_call_id"]=json!(call);
        row.revision+=1;
        row.content_hash=content_digest(&row.refs,&row.data);
        let mut record=row.clone();
        record.id=call.clone();
        record.r#type="tool_call".into();
        record.definition_id=step["id"].as_str().unwrap().to_owned();
        record.data=json!({"invocation":invocation,"status":"needs_reconciliation","remote_effect":"unknown"});
        record.refs.clear();
        record.content_hash=content_digest(&record.refs,&record.data);
        record.revision=1;
        state.governance.extend(catalog.governance.iter().filter(|r| r.id.starts_with("fixture-binding-")).cloned());
        state.governance.push(record);
        Ok(Value::Null)
    }).unwrap();
    command(
        &e,
        "workflow.step.retry",
        root.as_str(),
        json!({"execution_id":step["id"]}),
    )
    .unwrap();
    e.evaluate_workflows().unwrap();
    assert_eq!(instance(&e, root)["steps"][0]["id"], step["id"]);
    for _ in 0..5 {
        e.evaluate_workflows().unwrap();
    }
    let after = instance(&e, root);
    assert_eq!(after["steps"][0]["retry_of"], step["id"]);
    assert_eq!(after["steps"][0]["status"], "running");
    let state = e.store.snapshot().unwrap();
    let old = state.configuration(&call).unwrap();
    assert_eq!(old.data["remote_effect"], "unknown");
    assert_eq!(old.data["status"], "cancelled");
    assert_eq!(executor.calls.load(Ordering::SeqCst), 2);
}
