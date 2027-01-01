//! A09. The model asks for evidence and echoes only the files actually supplied
//! in its continuation. The policy, published proposal, registration tool,
//! Feature schema, storage and delivery launch are the production paths.
use super::*;
use std::sync::Mutex;

const FEATURE: &str = "software-development.feature:1";
fn proposal_workflow() -> &'static str {
    crate::runtime::shipped("software-development.workflow-platform-improvement-proposal")
}
const ADMIN: &str = "builtin-devdesk-agent-administrator:4";

/// The Feature workflow the package ships as its default.
fn default_delivery() -> &'static str {
    let (_, defaults) = crate::runtime::software_package_sources();
    defaults["workflow_ref"].as_str().unwrap()
}

#[derive(Default)]
struct Catalog {
    signed_out: std::sync::atomic::AtomicBool,
    /// The source of the findings is in another project.
    elsewhere: std::sync::atomic::AtomicBool,
}
impl ports::DomainReader for Catalog {
    fn check_source_project(&self, _: &str, _: &str) -> Result<()> {
        if self.elsewhere.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(err("configuration_required", "源码在项目 平台源码 里"));
        }
        Ok(())
    }
    fn check_background_session(
        &self,
        _: &ProjectState,
        _: &AgentComposition,
        _: &VersionedPermissionLock,
    ) -> Result<()> {
        if self.signed_out.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(err(
                "authentication_required",
                "请先完成 Codex 官方网页登录",
            ));
        }
        Ok(())
    }
    fn read(&self, _: &str, _: &str, _: Value) -> Result<Value> {
        unreachable!()
    }
    fn entity_type(&self, _: &str, kind: &str) -> Result<Option<ports::DomainEntityTypeSpec>> {
        if kind != FEATURE {
            return Ok(None);
        }
        let types: Value = serde_json::from_str(include_str!(
            "../../../../plugins/software-development/entity-types/engineering.json"
        ))
        .unwrap();
        Ok(Some(ports::DomainEntityTypeSpec {
            package_digest: "fixture-digest".into(),
            schema: types[kind]["schema"].clone(),
            relations: BTreeMap::new(),
            indexes: vec![],
            artifact_fields: vec![],
        }))
    }
    fn extension_enabled(&self, _: &str, group: &str) -> Result<bool> {
        Ok(group.starts_with("engineering."))
    }
    fn workflow_binding(
        &self,
        _: &str,
        kind: &str,
        workflow: &str,
    ) -> Result<Option<DomainWorkflowBinding>> {
        assert_eq!(kind, FEATURE);
        if workflow != default_delivery() {
            return Ok(None);
        }
        Ok(Some(DomainWorkflowBinding {
            digest: "fixture-digest".into(),
            owner_type: FEATURE.into(),
            input: "feature".into(),
            outputs: BTreeMap::new(),
        }))
    }
}

#[derive(Default)]
struct Intake {
    planner: Mutex<Option<Id>>,
    pending: Mutex<BTreeMap<Id, (Id, Value)>>,
    dispatches: Mutex<Vec<Value>>,
}
impl ports::Harness for Intake {
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        runtime::IdleHarness.open_session(r)
    }
    fn stop_session(&self, _: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        Ok(ports::WorkerStop {
            operation_id: e.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: false,
        })
    }
    fn inspect_worker_stop(
        &self,
        s: &Session,
        e: &RuntimeExecution,
    ) -> Result<Option<ports::WorkerStop>> {
        self.stop_session(s, e).map(Some)
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        let Some(work) = &r.configured_task else {
            assert!(r.turn.client_message_id.starts_with("controller:"));
            *self.planner.lock().unwrap() = Some(r.turn.id.clone());
            return Ok(());
        };
        let task = &work.task;
        self.dispatches.lock().unwrap().push(task.clone());
        let output = match task["source"]["step"].as_str().unwrap() {
            "propose" if task["supplemental_input"].is_null() => {
                json!({"status":"needs_input","summary":"请提供两个可公开的复现文件","input_kind":"human_fact","outputs":{}})
            }
            "propose" => {
                let supplied: Value =
                    serde_json::from_str(task["supplemental_input"].as_str().unwrap()).unwrap();
                assert_eq!(supplied["materials"].as_array().unwrap().len(), 2);
                let item = feature(&supplied["materials"]);
                json!({"status":"completed","summary":"收到两份公开附件","outputs":{"candidate":{"diagnosis":"领域工作台未显示批量创建的错误行","layer":"L3","items":[item]}}})
            }
            "requirements" => {
                json!({"status":"needs_input","summary":"请核对字段范围","input_kind":"human_fact","outputs":{}})
            }
            key => panic!("unexpected assignment {key}"),
        };
        self.pending
            .lock()
            .unwrap()
            .insert(r.session.id.clone(), (r.turn.id.clone(), output));
        Ok(())
    }
    fn poll_session(&self, session: &Session) -> Result<Vec<ports::ConversationObservation>> {
        use ports::ConversationObservation as O;
        let Some((turn, body)) = self.pending.lock().unwrap().remove(&session.id) else {
            return Ok(vec![]);
        };
        Ok(vec![
            O::Admitted {
                turn: turn.clone(),
                message: None,
                external_turn: Some(format!("fixture-intake-{turn}")),
            },
            O::Consumed {
                turn: turn.clone(),
                message: None,
            },
            O::Message {
                turn: turn.clone(),
                key: format!("{turn}:reply"),
                kind: ConversationEventKind::Assistant,
                mode: MessageMode::Full,
                item: "reply".into(),
                content: body.to_string(),
            },
            O::Terminal {
                turn,
                outcome: ports::ProviderTerminal::Completed,
                reason: "answered".into(),
                quiescent: true,
            },
        ])
    }
}
fn feature(files: &Value) -> Value {
    json!({"title":"批量创建时定位错误项","initial_requirement":"空键时提示对应行，保留原输入格式。","request_revision":1,"origin":{"kind":"improvement"},"materials":files,"summary":"原始失败回执",
        "target_branch":"main","scope":"批量导入","objectives":"显示失败项","constraints":"禁止写入未通过校验的行","decisions":"一次提交整体拒绝","examples":"第二行键为空","model_ref":"batch-v1","acceptance":"拒绝并定位第二行","deliverables":"代码和独立测试","implementation_context":{"package_path":"."}})
}

fn upload(
    e: &Engine,
    project: &str,
    name: &str,
    parent: Option<&MaterialRef>,
    bytes: &[u8],
) -> MaterialRef {
    let pending = MaterialRef {
        project_id: project.into(),
        material_id: id(),
        revision: 1,
        sha256: MaterialRef::digest(bytes),
        name: name.into(),
        size: bytes.len() as u64,
        media_type: String::new(),
        purpose: "input".into(),
    };
    e.upload_material(&id(), "fixture-operator", &pending, parent, bytes)
        .unwrap()
}

#[test]
fn platform_proposal_preserves_feature_attachments() {
    check_feature_delivery("rust");
}

#[test]
fn rsi_automatic_reservation_keeps_the_feature_from_the_package() {
    check_feature_delivery("agent-auto");
}

fn check_feature_delivery(mode: &str) {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    e.domain_reader = Some(Arc::new(Catalog::default()));
    let intake = Arc::new(Intake::default());
    e.harness = intake.clone();
    let project = cmd(&e, "project.create", None, json!({"title":"改进提案附件"})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let doc = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],
        "steps":[{"key":"register","stage":"work","name":"Reproduce invalid item","executor":{"type":"tool","tool_ref":"builtin-tool-entities-create:1",
         "arguments":{"type_ref":{"type":"constant","value":FEATURE},"items":{"type":"constant","value":[{"key":"","title":"invalid"}]}}},
         "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}}]});
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"Reproduce invalid batch","document":doc}),
    )
    .unwrap();
    let baseline =
        cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap()["id"].clone();
    // The engine holds the frozen package fixture, so bind that package's own agents.
    let defaults = runtime::software_package_sources().1.clone();
    cmd(&e,"project.configuration.update",Some(&project),json!({"workflow_ref":baseline,
        "role_agent_bindings":defaults["role_agent_bindings"],"harness_permission_ref":defaults["harness_permission_ref"],
        "sandbox_permission_ref":defaults["sandbox_permission_ref"],"orchestration":{"mode":mode},
        "test_configuration":runtime::fixture_test_configuration()})).unwrap();
    let operator = InvocationContext::project_principal(
        "operator".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 2,
        },
    )
    .unwrap();
    let policy = json!({"enabled":true,"baseline_ref":baseline,"proposer_ref":ADMIN,
        "proposal_workflow_ref":proposal_workflow(),"feedback_workflow_ref":crate::runtime::shipped("software-development.workflow-platform-improvement-feedback"),
        "required_skill_refs":["builtin-devdesk-skill-platform-improvement:1"],"max_attempts":1,"failure_step":"register","failure_code":"invalid_params",
        "platform":{"delivery_workflow_ref":default_delivery(),"entity_type_ref":FEATURE},"verification_cases":[]});
    e.execute_in_context(
        "workflow.improvement.configure",
        Command {
            command_id: id(),
            target: Some(project.clone()),
            expected_revision: Some(0),
            payload: policy.clone(),
        },
        &operator,
    )
    .unwrap();
    let run = cmd(
        &e,
        "workflow.start",
        Some(&project),
        json!({"workflow_ref":baseline,"orchestration":{"mode":"rust"}}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for _ in 0..8 {
        drive_manager(&e);
        if runtime(&e, &run)["runtime"]["status"] == "failed" {
            break;
        }
    }
    let step = runtime(&e, &run)["runtime"]["steps"][0].clone();
    assert_eq!(step["failure"]["code"], "invalid_params", "{step}");
    let request = format!(
        "workflow_improvement_request:{}",
        step["id"].as_str().unwrap()
    );
    let read = || {
        let args = json!({"project_id":project,"id":request});
        let _scope =
            devdesk_adapters::feature_read_scope(dir.path(), "query.workflow_improvement", &args);
        e.query("query.workflow_improvement", &args, 0).unwrap()["data"].clone()
    };
    for _ in 0..20 {
        drive_manager(&e);
        if let Some(root) = read()["proposal_execution_id"].as_str()
            && runtime(&e, root)["runtime"]["steps"][0]["status"] == "waiting_input"
        {
            break;
        }
    }
    let row = read();
    let submit = row["proposal_execution_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{} {}", row["status"], row["reason"]));
    let source = runtime(&e, submit);
    let workflow = &source["runtime"];
    assert_eq!(workflow["workflow_ref"], proposal_workflow());
    assert_eq!(
        workflow["steps"][0]["status"], "waiting_input",
        "{}",
        workflow["steps"][0]["reason"]
    );
    let original = upload(&e, &project, "batch.csv", None, b"key,title\na,good\n");
    let first = upload(
        &e,
        &project,
        "batch.csv",
        Some(&original),
        b"key,title\n,broken\n",
    );
    let other = upload(
        &e,
        &project,
        "expected.txt",
        None,
        b"batch rejected at row 2",
    );
    assert_eq!(
        (original.revision, first.revision, other.revision),
        (1, 2, 1)
    );
    assert_ne!(first.material_id, original.material_id);
    let private = e
        .seal_material(&project, "private.txt", "holdout:batch", b"private verdict")
        .unwrap();
    let files = json!([first, other]);
    let answer = |materials: Value| {
        cmd(
            &e,
            "workflow.step.input",
            Some(submit),
            json!({"step":"propose","input":"这是可公开的复现文件和验收预期。","materials":materials}),
        )
    };
    let mut forged = files.clone();
    forged[1]["sha256"] = json!("0".repeat(64));
    assert!(answer(forged).unwrap_err().message.contains("材料引用"));
    assert!(
        answer(json!([first, first]))
            .unwrap_err()
            .message
            .contains("重复")
    );
    assert!(
        answer(json!([first, private]))
            .unwrap_err()
            .message
            .contains("留验")
    );
    assert_eq!(intake.dispatches.lock().unwrap().len(), 1);
    answer(files.clone()).unwrap();
    for _ in 0..30 {
        drive_manager(&e);
        if mode == "agent-auto" && read()["delivery_planning"].is_object() {
            break;
        }
        if intake
            .dispatches
            .lock()
            .unwrap()
            .iter()
            .any(|task| task["source"]["step"] == "requirements")
        {
            break;
        }
    }
    let row = read();
    let final_proposal = runtime(&e, submit);
    assert_eq!(final_proposal["runtime"]["status"], "completed");
    for (index, port, key) in [
        (0, "candidate", "proposal_output"),
        (1, "result", "registration_receipt"),
    ] {
        let step = &final_proposal["runtime"]["steps"][index];
        assert_eq!(step["status"], "completed");
        assert_eq!(step["id"], row[key]["execution_id"]);
        assert_eq!(step["outputs"][port], row[key]["output_id"]);
    }
    assert_eq!(
        configuration_hash(&row["candidate"]),
        row["proposal_output"]["digest"]
    );
    assert_eq!(row["candidate"]["layer"], "L3");
    assert_eq!(
        row["candidate"]["items"],
        json!([feature(&files)]),
        "{} {} {}",
        row["status"],
        row["reason"],
        row["last_feedback"]
    );
    let work = row["delivery_work"]["id"].as_str().unwrap();
    let entity = e.read_domain_entity(work).unwrap();
    assert_eq!(entity["data"], feature(&files));
    assert_eq!(entity["type_ref"], FEATURE);
    assert_eq!(
        entity["origin"]["execution_id"],
        row["registration_receipt"]["execution_id"]
    );
    if mode == "agent-auto" {
        let reservation = &row["delivery_planning"];
        assert_eq!(
            reservation["baseline_ref"],
            default_delivery(),
            "{} {} {}",
            row["status"],
            row["reason"],
            row["last_feedback"]
        );
        assert!(row["delivery_execution_id"].is_null());
        let charge = row["allocations"].as_array().unwrap().last().unwrap();
        assert_eq!(charge["phase"], "delivery_execution_id");
        assert_eq!(charge["state"], "reserved");
        assert_eq!(charge["root_instance_id"], reservation["instance_id"]);
        for _ in 0..8 {
            drive_manager(&e);
            if intake.planner.lock().unwrap().is_some() {
                break;
            }
        }
        let turn = intake.planner.lock().unwrap().clone().unwrap();
        assert_eq!(read()["allocations"][1]["turns"], json!([turn]));
        let state = e.store.snapshot().unwrap();
        let planner = state
            .configuration(reservation["controller_id"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            planner.data["planning"]["request_id"],
            reservation["request_id"]
        );
        assert!(
            planner.data["planning"]["compose_contract"]["required_outputs"]["result"].is_string()
        );
        let request = state
            .configuration(reservation["request_id"].as_str().unwrap())
            .unwrap();
        assert_eq!(request.definition_id, work);
        return;
    }
    let delivery = row["delivery_execution_id"].as_str().unwrap();
    let dest = runtime(&e, delivery);
    let shipment = &dest["runtime"];
    assert_eq!(shipment["owner_id"], work);
    assert_eq!(shipment["workflow_ref"], default_delivery());
    assert_eq!(shipment["inputs"]["feature"], feature(&files));
    assert_eq!(
        shipment["plan"]["document"]["inputs"]["feature"]["delivery_ref"],
        crate::runtime::shipped("software-development.delivery-feature-request")
    );
    let jobs = intake.dispatches.lock().unwrap();
    assert_eq!(jobs.len(), 3);
    assert_eq!(jobs[0]["inputs"]["request"]["request_id"], request);
    assert_eq!(
        jobs[0]["inputs"]["request"]["origin"]["trigger"]["execution_id"],
        step["id"]
    );
    assert_eq!(jobs[1]["inputs"], jobs[0]["inputs"]);
    assert_eq!(jobs[2]["source"]["step"], "requirements");
    assert_eq!(jobs[2]["inputs"]["feature"], feature(&files));
    assert!(!json!(&*jobs).to_string().contains(&private.material_id));
    drop(jobs);
    assert_eq!(e.read_material(&original).unwrap(), b"key,title\na,good\n");
    assert_eq!(e.read_material(&first).unwrap(), b"key,title\n,broken\n");
    assert_eq!(e.read_material(&other).unwrap(), b"batch rejected at row 2");
    eprintln!(
        "A09 improvement={request} proposal={submit} entity={work} delivery={delivery} sha256={} {}",
        first.sha256, other.sha256
    );
    eprintln!(
        "proposal_output={} registration_receipt={} dispatch=propose,propose,requirements revisions=2,1 refused=forged,duplicate,holdout",
        row["proposal_output"]["output_id"], row["registration_receipt"]["output_id"]
    );

    // A failure that another policy takes is a request of its own. Who proposes for it is told of
    // the repair under way, and can leave it to that one.
    cmd(
        &e,
        "workflow.cancel",
        Some(&run),
        json!({"reason":"run again"}),
    )
    .unwrap();
    for _ in 0..8 {
        drive_manager(&e);
        if runtime(&e, &run)["runtime"]["status"] == "cancelled" {
            break;
        }
    }
    let mut later = policy;
    later["policy_id"] = json!("second");
    later["matching"] = json!({"priority":1});
    e.execute_in_context(
        "workflow.improvement.configure",
        Command {
            command_id: id(),
            target: Some(project.clone()),
            expected_revision: Some(0),
            payload: later,
        },
        &operator,
    )
    .unwrap();
    cmd(
        &e,
        "workflow.start",
        Some(&project),
        json!({"workflow_ref":baseline,"orchestration":{"mode":"rust"}}),
    )
    .unwrap();
    let proposed = || {
        let state = e.store.snapshot().unwrap();
        let mut rows = state.governance.iter();
        let next = rows.find(|row| {
            row.r#type == "workflow_improvement_request"
                && row.id != request
                && row.data["proposal_execution_id"].is_string()
        })?;
        let root = next.data["proposal_execution_id"].as_str().unwrap();
        Some(runtime(&e, root)["runtime"]["inputs"]["request"].clone())
    };
    for _ in 0..30 {
        drive_manager(&e);
        if proposed().is_some() {
            break;
        }
    }
    let input = proposed().expect("a second proposal");
    let under_way = &input["origin"]["in_progress"];
    assert_eq!(under_way.as_array().unwrap().len(), 1, "{under_way}");
    assert_eq!(under_way[0]["request_id"], request);
    assert_eq!(under_way[0]["title"], feature(&files)["title"]);
}

#[test]
fn previous_request_and_edited_files_dispatch_on_the_current_feature() {
    use devdesk_core::ports::DomainReader;
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    e.domain_reader = Some(Arc::new(Catalog::default()));
    let intake = Arc::new(Intake::default());
    e.harness = intake.clone();
    let project = cmd(
        &e,
        "project.create",
        None,
        json!({"title":"Feature 请求换版"}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let defaults = &runtime::software_package_sources().1;
    assert_eq!(defaults["workflow_ref"], default_delivery());
    cmd(&e,"project.configuration.update",Some(&project),json!({"workflow_ref":default_delivery(),
        "role_agent_bindings":defaults["role_agent_bindings"],"harness_permission_ref":defaults["harness_permission_ref"],
        "sandbox_permission_ref":defaults["sandbox_permission_ref"],"orchestration":{"mode":"rust"},
        "test_configuration":runtime::fixture_test_configuration()})).unwrap();
    let binding = Catalog::default()
        .workflow_binding(&project, FEATURE, default_delivery())
        .unwrap()
        .unwrap();
    let schema = Catalog::default()
        .entity_type(&project, FEATURE)
        .unwrap()
        .unwrap()
        .schema;
    let put = |work: &str, version: u64, data: &Value| {
        jsonschema::validate(&schema, data).unwrap();
        e.write_domain_entity(&binding.digest,&BTreeMap::new(),&Command{
            command_id:id(),target:Some(work.into()),expected_revision:Some(version),
            payload:json!({"type_ref":FEATURE,"data":data,"relations":{},"public_origin":schema["x-devdesk-delegated-origin"],"material_list":schema["x-devdesk-material-list"]})
        },&InvocationContext::human(Some(project.clone())))
    };
    let initial = upload(&e, &project, "batch.csv", None, b"key,title\na,good\n");
    let note = upload(&e, &project, "expected.txt", None, b"reject blank keys");
    let revised = upload(
        &e,
        &project,
        "batch.csv",
        Some(&initial),
        b"key,title\n,bad\n",
    );
    let before = feature(&json!([initial, note]));
    let legacy = json!({"title":"旧版请求","initial_requirement":"保留原输入","summary":"legacy","target_branch":"main"});
    let previous_schema = json!({
        "type": "object",
        "required": ["title", "initial_requirement"],
        "properties": {
            "title": { "type": "string" },
            "initial_requirement": { "type": "string" },
            "summary": { "type": "string" },
            "target_branch": { "type": "string" }
        }
    });
    jsonschema::validate(&previous_schema, &legacy).unwrap();
    let first = id();
    put(&first, 0, &legacy).unwrap();
    let second = id();
    assert!(
        put(&second, 0, &before)
            .unwrap_err()
            .message
            .contains("自动立项")
    );
    let mut manual = before.clone();
    manual["origin"]["kind"] = json!("manual");
    put(&second, 0, &manual).unwrap();
    assert_eq!(e.read_domain_entity(&second).unwrap()["data"], manual);
    assert!(
        put(&second, 1, &manual)
            .unwrap_err()
            .message
            .contains("递增")
    );
    manual["request_revision"] = json!(2);
    manual["materials"] = json!([revised, note]);
    put(&second, 1, &manual).unwrap();
    assert_eq!(e.read_domain_entity(&second).unwrap()["data"], manual);
    assert!(put(&second, 1, &manual).is_err());
    let mut runs = Vec::new();
    for (work, revision) in [(&first, 1), (&second, 2)] {
        let run = e
            .start_domain_workflow(
                &Command {
                    command_id: id(),
                    target: Some(work.clone()),
                    expected_revision: Some(revision),
                    payload: json!({"workflow_ref":default_delivery(),"orchestration":{"mode":"rust"}}),
                },
                &binding,
            )
            .unwrap();
        runs.push(run["id"].as_str().unwrap().to_owned());
        for _ in 0..15 {
            drive_manager(&e);
            if intake.dispatches.lock().unwrap().len() == runs.len() {
                break;
            }
        }
    }
    let jobs = intake.dispatches.lock().unwrap();
    assert_eq!(jobs.len(), 2);
    for (i, expected) in [&legacy, &manual].into_iter().enumerate() {
        let frozen = runtime(&e, &runs[i]);
        assert_eq!(frozen["runtime"]["inputs"]["feature"], *expected);
        assert_eq!(jobs[i]["source"]["step"], "requirements");
        assert_eq!(jobs[i]["inputs"]["feature"], *expected);
    }
    assert_eq!(e.read_material(&initial).unwrap(), b"key,title\na,good\n");
    assert_eq!(e.read_material(&revised).unwrap(), b"key,title\n,bad\n");
    eprintln!(
        "A09 legacy={} edited={} request_revision=2 material_revisions=2,1 refused=forged_origin,old_request,stale_entity",
        runs[0], runs[1]
    );
}

/// A finding of another project, accepted by an operator, starts one request of the chosen
/// policy. The proposer reads the redacted issue and what every repair has to respect.
#[test]
fn an_accepted_finding_starts_one_repair_under_the_chosen_policy() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let reader = Arc::new(Catalog::default());
    e.domain_reader = Some(reader.clone());
    e.harness = Arc::new(Intake::default());
    let project = cmd(&e, "project.create", None, json!({"title":"平台改进"})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let baseline = "builtin-devdesk-workflow-smoke:1";
    let defaults = runtime::software_package_sources().1.clone();
    cmd(&e,"project.configuration.update",Some(&project),json!({"workflow_ref":baseline,
        "role_agent_bindings":defaults["role_agent_bindings"],"harness_permission_ref":defaults["harness_permission_ref"],
        "sandbox_permission_ref":defaults["sandbox_permission_ref"],"orchestration":{"mode":"rust"},
        "test_configuration":runtime::fixture_test_configuration()})).unwrap();
    let operator = InvocationContext::project_principal(
        "operator".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 2,
        },
    )
    .unwrap();
    let send = |method: &str, target: &str, revision: u64, payload: Value| {
        e.execute_in_context(
            method,
            Command {
                command_id: id(),
                target: Some(target.into()),
                expected_revision: Some(revision),
                payload,
            },
            &operator,
        )
    };
    const ACCEPT: &str = "workflow.improvement.experience";
    let policy = |id: &str, sources: Value| {
        json!({"policy_id":id,"enabled":true,"baseline_ref":baseline,"proposer_ref":ADMIN,
        "proposal_workflow_ref":proposal_workflow(),
        "feedback_workflow_ref":crate::runtime::shipped("software-development.workflow-platform-improvement-feedback"),
        "required_skill_refs":["builtin-devdesk-skill-platform-improvement:1"],"max_attempts":1,
        "matching":{"sources":sources},
        "platform":{"delivery_workflow_ref":default_delivery(),"entity_type_ref":FEATURE},"verification_cases":[]})
    };
    let configure = "workflow.improvement.configure";
    send(
        configure,
        &project,
        0,
        policy("repairs", json!(["finding"])),
    )
    .unwrap();
    // Without the finding source a policy still has to name the failure it waits for.
    assert!(
        send(
            configure,
            &project,
            0,
            policy("other", json!(["discussion"]))
        )
        .is_err()
    );
    let mut other = policy("other", json!(["discussion"]));
    other["failure_step"] = json!("capture");
    other["failure_code"] = json!("invalid_output");
    send(configure, &project, 0, other).unwrap();

    let issue = json!({"schema_version":1,
        "source":{"project_id":"elsewhere","finding_id":"improvement_finding:f","round":1},
        "category":"process","signal":"rework","place":"step:implement","form":"rework · E3",
        "count":3,"cause":"字段填写规则没有写明","proposal":"写明来源并在提交前自检",
        "judged_by":"diagnosis","evidence":{"evidence":[]}});
    let digest = |issue: &Value| devdesk_domain::configuration_hash(issue);
    let accept = |issue: &Value| json!({"repair":{"issue":issue,"digest":digest(issue)}});
    let refused = |target: &str, revision: u64, payload: Value| {
        send(ACCEPT, target, revision, payload).unwrap_err().code
    };
    let mut changed = accept(&issue);
    changed["repair"]["issue"]["cause"] = json!("别的内容");
    assert_eq!(refused("repairs", 1, changed), "blocked");
    assert_eq!(refused("repairs", 7, accept(&issue)), "revision_conflict");
    assert_eq!(refused("missing", 1, accept(&issue)), "revision_conflict");
    assert_eq!(refused("other", 1, accept(&issue)), "blocked");
    let mut outside = issue.clone();
    outside["category"] = json!("external");
    assert_eq!(refused("repairs", 1, accept(&outside)), "blocked");

    let first = send(ACCEPT, "repairs", 1, accept(&issue)).unwrap();
    assert_eq!(first["created"], true);
    let again = send(ACCEPT, "repairs", 1, accept(&issue)).unwrap();
    assert_eq!(again["created"], false);
    assert_eq!(again["request_id"], first["request_id"]);
    assert_eq!(again["digest"], first["digest"]);
    let mut amended = issue.clone();
    amended["cause"] = json!("相同轮次但诊断依据已经改变");
    // The first acceptance stands: the answer names it, so that a source which never recorded
    // it can, and the later content is not taken as accepted.
    let earlier = send(ACCEPT, "repairs", 1, accept(&amended)).unwrap();
    assert_eq!(earlier["created"], false);
    assert_eq!(earlier["request_id"], first["request_id"]);
    assert_eq!(earlier["digest"], first["digest"]);
    send(configure, &project, 0, policy("second", json!(["finding"]))).unwrap();
    assert_eq!(refused("second", 1, accept(&issue)), "revision_conflict");
    let read = || {
        let args = json!({"project_id":project,"id":first["request_id"]});
        e.query("query.workflow_improvement", &args, 0).unwrap()["data"].clone()
    };
    // Without a login the request waits and says why. No other model takes it over.
    let signed_out = |out: bool| {
        reader
            .signed_out
            .store(out, std::sync::atomic::Ordering::Relaxed);
    };
    signed_out(true);
    for _ in 0..6 {
        drive_manager(&e);
    }
    let args = json!({"project_id":project,"id":first["request_id"]});
    let held = e.query("query.workflow_improvement", &args, 0).unwrap();
    assert_eq!(held["data"]["status"], "pending", "{held}");
    assert!(held["data"]["proposal_execution_id"].is_null());
    assert_eq!(held["wait"]["state"], "waiting_credentials");
    assert!(held["wait"]["reason"].as_str().unwrap().contains("登录"));
    signed_out(false);
    for _ in 0..20 {
        drive_manager(&e);
        if read()["proposal_execution_id"].is_string() {
            break;
        }
    }
    let row = read();
    let run = row["proposal_execution_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{} {}", row["status"], row["reason"]));
    assert_eq!(
        runtime(&e, run)["runtime"]["workflow_ref"],
        proposal_workflow()
    );
    let origin = &row["origin"];
    assert_eq!(origin["issue"], issue);
    assert!(
        origin["requirements"]
            .to_string()
            .contains("生产方和检查方")
    );
    assert!(
        origin["requirements"]
            .to_string()
            .contains("由该流程自己的批准步骤决定")
    );
}

/// Nobody names a revision: the policy comes from what the project already uses, and it is
/// offered again when the project changes what it uses.
#[test]
fn a_project_that_delivers_source_can_receive_findings_without_a_hand_written_policy() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    e.domain_reader = Some(Arc::new(Catalog::default()));
    let project = cmd(&e, "project.create", None, json!({"title":"平台源码"})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let read = || {
        let args = json!({"project_id":project,"view":"receiver"});
        e.query("query.workflow_improvement", &args, 0).unwrap()
    };
    let before = read();
    assert_eq!(before["ready"], false);
    assert_eq!(before["reason"], "请先保存项目的工作流选择");
    assert!(before["policy"].is_null());

    let select = |workflow: &str| {
        let defaults = runtime::software_package_sources().1.clone();
        cmd(
            &e,
            "project.configuration.update",
            Some(&project),
            json!({"workflow_ref":workflow,
                "role_agent_bindings":defaults["role_agent_bindings"],
                "harness_permission_ref":defaults["harness_permission_ref"],
                "sandbox_permission_ref":defaults["sandbox_permission_ref"],
                "orchestration":{"mode":"rust"},
                "test_configuration":runtime::fixture_test_configuration()}),
        )
        .unwrap();
    };
    select("builtin-devdesk-workflow-smoke:1");
    let other = read();
    assert_eq!(other["ready"], false);
    assert!(
        other["reason"]
            .as_str()
            .unwrap()
            .contains("不能承接平台改进"),
        "{other}"
    );

    select(default_delivery());
    let offered = read();
    assert_eq!(offered["ready"], false, "{offered}");
    assert_eq!(offered["revision"], 0);
    let policy = &offered["policy"];
    assert_eq!(policy["baseline_ref"], default_delivery());
    assert_eq!(
        policy["platform"]["delivery_workflow_ref"],
        default_delivery()
    );
    assert_eq!(policy["platform"]["entity_type_ref"], FEATURE);
    assert_eq!(policy["proposal_workflow_ref"], proposal_workflow());
    // The project bound another runtime to its manager. The repairs of the platform keep theirs.
    let bound = runtime::software_package_sources().1["role_agent_bindings"]
        ["builtin-devdesk-role-administrator:2"]
        .as_str()
        .unwrap();
    let fixed = runtime::kernel_shipped("builtin-devdesk-agent-administrator-codex-gpt-6-3-astra");
    assert_ne!(bound, fixed);
    assert_eq!(policy["proposer_ref"], fixed);

    let operator = InvocationContext::project_principal(
        "operator".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 2,
        },
    )
    .unwrap();
    let configured = e
        .execute_in_context(
            "workflow.improvement.configure",
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(0),
                payload: policy.clone(),
            },
            &operator,
        )
        .unwrap();
    assert_eq!(configured["policy_id"], offered["policy_id"]);
    let saved = read();
    assert_eq!(saved["ready"], true, "{saved}");
    assert_eq!(saved["revision"], 1);

    // What the operator set stays; the sources follow a new selection of the project.
    let save = |revision: u64, edit: &dyn Fn(&mut Value)| {
        let mut payload = policy.clone();
        edit(&mut payload);
        e.execute_in_context(
            "workflow.improvement.configure",
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(revision),
                payload,
            },
            &operator,
        )
        .unwrap();
    };
    save(1, &|_| {});
    assert_eq!(read()["revision"], 1);
    let budget = json!({"kind":"non_billable_trial","max_runs":5,"max_turns":40});
    save(1, &|policy| policy["budget"] = budget.clone());
    assert_eq!(read()["ready"], true);
    select(default_delivery());
    let changed = read();
    assert_eq!(changed["ready"], false, "{changed}");
    assert_eq!(changed["title"], "平台源码");
    let mut kept = policy.clone();
    kept["budget"] = budget.clone();
    assert_eq!(changed["policy"], kept);
    assert_ne!(
        changed["selection_ref"],
        changed["authorized_selection_ref"]
    );
    kept["selection_ref"] = changed["authorized_selection_ref"].clone();
    assert_eq!(
        e.execute_in_context(
            "workflow.improvement.configure",
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(2),
                payload: kept,
            },
            &operator
        )
        .unwrap_err()
        .code,
        "revision_conflict"
    );
    assert_eq!(read()["revision"], 2);

    // Switched off by the operator, it is not offered again behind their back.
    save(2, &|policy| policy["enabled"] = json!(false));
    let off = read();
    assert_eq!(off["ready"], false);
    assert!(off["reason"].as_str().unwrap().contains("已停用"), "{off}");
    assert!(off["policy"].is_null());

    // Saved while the proposer still followed the project: the fixed one is offered instead.
    select(default_delivery());
    let current = read()["selection_ref"].clone();
    save(3, &|policy| {
        policy["proposer_ref"] = json!(bound);
        policy["selection_ref"] = current.clone();
    });
    let older = read();
    assert_eq!(older["ready"], false, "{older}");
    assert_eq!(older["policy"]["proposer_ref"], fixed);
}

#[test]
fn new_local_faults_are_routed_once_under_an_explicit_receiver_grant() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let reader = Arc::new(Catalog::default());
    e.domain_reader = Some(reader.clone());
    let set = |flag: &std::sync::atomic::AtomicBool, on: bool| {
        flag.store(on, std::sync::atomic::Ordering::Relaxed);
    };
    let project = cmd(&e, "project.create", None, json!({"title":"source"})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let defaults = runtime::software_package_sources().1.clone();
    cmd(&e,"project.configuration.update",Some(&project),json!({
        "workflow_ref":default_delivery(),"role_agent_bindings":defaults["role_agent_bindings"],
        "harness_permission_ref":defaults["harness_permission_ref"],"sandbox_permission_ref":defaults["sandbox_permission_ref"],
        "orchestration":{"mode":"agent-auto"},"test_configuration":runtime::fixture_test_configuration()
    })).unwrap();
    let view = |params: Value| e.query("query.workflow_improvement", &params, 0).unwrap();
    let held = || view(json!({"view":"findings","status":"classified","project_id":project}));
    let routed = || view(json!({"view":"findings","status":"repairing","project_id":project}));
    let fault = |place: &str| {
        e.note_platform_fault(place, &err("internal", "scheduler fault"))
            .unwrap();
        for _ in 0..3 {
            e.improve_while_idle();
        }
    };
    fault("before");
    assert_eq!(held()["items"].as_array().unwrap().len(), 1);
    let operator = InvocationContext::project_principal(
        "operator".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 1,
        },
    )
    .unwrap();
    let grant = |enabled: bool, proposer: Option<&str>| {
        let offer = view(json!({"project_id":project,"view":"receiver"}));
        let mut payload = offer["policy"].clone();
        payload["matching"]["auto_route"] = json!(enabled);
        if let Some(agent) = proposer {
            payload["proposer_ref"] = json!(agent);
        }
        payload["selection_ref"] = offer["selection_ref"].clone();
        e.execute_in_context(
            "workflow.improvement.configure",
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: offer["revision"].as_u64(),
                payload,
            },
            &operator,
        )
        .unwrap();
    };
    let authorize = |enabled: bool| grant(enabled, None);
    let reason = |place: &str| {
        let page = held();
        let all = page["items"].as_array().unwrap();
        let row = all
            .iter()
            .find(|row| row["data"]["place"].as_str().unwrap().contains(place));
        row.unwrap()["source_block"]["reason"].to_string()
    };
    // A grant from before the platform fixed its proposer has to be confirmed anew.
    let bound = defaults["role_agent_bindings"]["builtin-devdesk-role-administrator:2"].as_str();
    grant(true, bound);
    std::thread::sleep(std::time::Duration::from_millis(3));
    fault("outdated");
    assert_eq!(routed()["items"], json!([]));
    assert!(reason("outdated").contains("已过期"));
    authorize(true);
    std::thread::sleep(std::time::Duration::from_millis(3));
    set(&reader.elsewhere, true);
    fault("elsewhere");
    assert_eq!(routed()["items"], json!([]));
    assert!(reason("elsewhere").contains("平台源码"));
    // Switched off, so that finding does not follow once the source is here.
    authorize(false);
    set(&reader.elsewhere, false);
    authorize(true);
    let coverage = view(json!({"project_id":project,"view":"coverage"}));
    let receiver = coverage["grants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["policy_id"] == "finding-repairs")
        .unwrap();
    assert_eq!(receiver["automatic_source"], true);
    assert_eq!(receiver["release_configured"], false);
    assert!(
        receiver["reason"]
            .as_str()
            .unwrap()
            .contains("仅授权源码交付")
    );
    assert!(receiver.get("verification_cases").is_none());
    std::thread::sleep(std::time::Duration::from_millis(3));
    fault("after");
    let first = routed();
    assert_eq!(
        first["items"].as_array().unwrap().len(),
        1,
        "{first} {}",
        held()
    );
    let current = &first["items"][0];
    let repair = &current["data"]["repair"];
    let waiting = view(json!({"view":"findings","status":"waiting","project_id":project}));
    assert!(
        waiting["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["id"] != current["id"])
    );
    let fake = e
        .execute_in_context(
            "workflow.improvement.experience",
            Command {
                command_id: id(),
                target: current["id"].as_str().map(str::to_owned),
                expected_revision: current["revision"].as_u64(),
                payload: json!({"finding":{"action":"deployed","version":"manual"}}),
            },
            &operator,
        )
        .unwrap_err();
    assert!(fake.message.contains("使用和反馈回执"), "{fake:?}");
    let request = view(json!({"project_id":project,"id":repair["request_id"]}));
    assert_eq!(request["data"]["origin"]["automatic"], true, "{request}");
    assert_eq!(request["data"]["origin"]["digest"], repair["digest"]);
    assert_eq!(
        request["data"]["origin"]["issue"]["source"]["finding_id"],
        first["items"][0]["id"]
    );
    fault("after");
    assert_eq!(routed()["items"][0]["data"]["repair"], *repair);
    // The proposal waits for a login. Revoking the grant ends it all the same.
    set(&reader.signed_out, true);
    let state = || view(json!({"project_id":project,"id":repair["request_id"]}))["data"].clone();
    drive_manager(&e);
    assert_eq!(state()["status"], "pending");
    authorize(false);
    drive_manager(&e);
    let ended = state();
    assert_eq!(ended["status"], "blocked", "{ended}");
    assert_eq!(ended["reason_code"], "policy_changed");
    fault("revoked");
    assert_eq!(held()["items"].as_array().unwrap().len(), 4);
}

/// The Host carries the issue, the receipt and the outcome between two projects that never
/// commit together.
#[test]
fn a_fault_of_a_business_project_is_repaired_in_the_project_that_holds_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let project = |name: &str, elsewhere: bool| {
        let mut e = engine(&dir.path().join(name));
        let reader = Catalog::default();
        reader
            .elsewhere
            .store(elsewhere, std::sync::atomic::Ordering::Relaxed);
        e.domain_reader = Some(Arc::new(reader));
        let project = cmd(&e, "project.create", None, json!({"title":name})).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let defaults = runtime::software_package_sources().1.clone();
        cmd(&e, "project.configuration.update", Some(&project), json!({
            "workflow_ref":default_delivery(),"role_agent_bindings":defaults["role_agent_bindings"],
            "harness_permission_ref":defaults["harness_permission_ref"],"sandbox_permission_ref":defaults["sandbox_permission_ref"],
            "orchestration":{"mode":"agent-auto"},"test_configuration":runtime::fixture_test_configuration()
        }))
        .unwrap();
        (e, project)
    };
    let (source, source_id) = project("source", false);
    let (business, business_id) = project("business", true);
    let fault = |place: &str| {
        std::thread::sleep(std::time::Duration::from_millis(3));
        business
            .note_platform_fault(place, &err("internal", "scheduler fault"))
            .unwrap();
        for _ in 0..3 {
            business.improve_while_idle();
        }
    };
    let findings = |status: &str| {
        let query = json!({"view":"findings","status":status,"project_id":business_id});
        business
            .query("query.workflow_improvement", &query, 0)
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .clone()
    };
    let offers = || {
        business
            .outgoing_findings(&|_| source.takes_findings_since())
            .unwrap()
    };
    fault("before");
    assert_eq!(findings("classified").len(), 1);
    assert_eq!(source.takes_findings_since().unwrap(), None);
    assert!(offers().is_empty(), "nobody takes it yet");

    let operator = InvocationContext::project_principal(
        "operator".into(),
        ProjectGrant {
            project_id: source_id.clone(),
            role: ProjectRole::Operator,
            version: 1,
        },
    )
    .unwrap();
    let seen = |params: Value| {
        source
            .query("query.workflow_improvement", &params, 0)
            .unwrap()
    };
    let authorize = |enabled: bool| {
        let offer = seen(json!({"project_id":source_id,"view":"receiver"}));
        let mut payload = offer["policy"].clone();
        payload["matching"]["auto_route"] = json!(enabled);
        payload["selection_ref"] = offer["selection_ref"].clone();
        let command = Command {
            command_id: id(),
            target: Some(source_id.clone()),
            expected_revision: offer["revision"].as_u64(),
            payload,
        };
        source
            .execute_in_context("workflow.improvement.configure", command, &operator)
            .unwrap();
    };
    authorize(true);
    assert!(offers().is_empty(), "older than the grant");
    fault("after");
    let rewrite = |finding: &Value, field: &str, value: Value| {
        let key = concurrency::ResourceKey::new("governance", finding.as_str().unwrap());
        let stored = business
            .store
            .read_resources(std::slice::from_ref(&key))
            .unwrap();
        let mut row = stored[0].value.clone().unwrap();
        row["data"][field] = value;
        row["revision"] = json!(stored[0].revision + 1);
        let name = id();
        business
            .store
            .commit_changes(&concurrency::PreparedChangeSet {
                command_id: name.clone(),
                fingerprint: name,
                read_set: concurrency::ReadSet::new(vec![concurrency::ResourceVersion {
                    resource: key.clone(),
                    revision: stored[0].revision,
                }])
                .unwrap(),
                changes: vec![concurrency::ResourceChange {
                    resource: key,
                    value: row,
                }],
                result: json!({}),
                time: 1,
            })
            .unwrap();
    };
    // Two findings of one cause ask for one repair, whichever is read first.
    fault("twin");
    let both = offers();
    assert_eq!(both.len(), 2, "two causes, two repairs");
    let (one, twin) = (&both[0]["finding_id"], &both[1]["finding_id"]);
    rewrite(one, "same_cause", json!([twin]));
    rewrite(twin, "same_cause", json!([one]));
    let asked = offers();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["issue"]["members"].as_array().unwrap().len(), 1);
    assert_eq!(asked[0]["finding_id"], offers()[0]["finding_id"]);
    rewrite(one, "same_cause", json!([]));
    rewrite(twin, "same_cause", json!([]));
    rewrite(twin, "status", json!("closed"));
    let offer = offers().remove(0);
    assert_eq!(offer["issue"]["source"]["project_id"], business_id);
    let mut changed = offer.clone();
    changed["issue"]["cause"] = json!("另一个原因");
    assert!(source.take_finding(&changed).is_err(), "not what was sent");

    // Cut off between the two projects, it is done again and nothing starts twice.
    let receipt = source.take_finding(&offer).unwrap().unwrap();
    assert_eq!(source.take_finding(&offer).unwrap().unwrap(), receipt);
    business.finding_taken(&offer, &receipt).unwrap();
    business.finding_taken(&offer, &receipt).unwrap();
    assert!(offers().is_empty());
    let request = seen(json!({"project_id":source_id,"id":receipt["request_id"]}));
    assert_eq!(request["data"]["origin"]["automatic"], true);
    assert_eq!(request["data"]["origin"]["issue"], offer["issue"]);
    let held = findings("repairing").remove(0);
    assert_eq!(held["data"]["repair"]["by"]["kind"], "source_grant");
    assert_eq!(held["data"]["repair"]["request_id"], receipt["request_id"]);
    assert!(
        findings("waiting")
            .iter()
            .all(|row| row["id"] != held["id"]),
        "no person has to act on it"
    );

    // Its end is told to the finding it came from.
    let follow = || {
        business
            .follow_handed_over(&|project, request| {
                assert_eq!(project, source_id);
                source.finding_outcome(request)
            })
            .unwrap()
    };
    follow();
    assert_eq!(findings("repairing").len(), 1);
    authorize(false);
    drive_manager(&source);
    follow();
    let ended = findings("repair_blocked").remove(0);
    assert_eq!(ended["id"], held["id"]);
    assert_eq!(
        ended["data"]["repair"]["stop"]["reason_code"],
        "policy_changed"
    );
}
