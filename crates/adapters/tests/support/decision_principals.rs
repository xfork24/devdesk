//! D13 exercises real workflow writes and durable SQLite receipts.
use super::*;

#[test]
fn d13_two_principals_sign_one_exact_revision_without_impersonation_or_replay() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    let root = start(&e, doc);
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    let view = runtime(&e, &root);
    let step = &view["runtime"]["steps"][0];
    let project = e.store.project_id().unwrap();
    let principal = |id: &str, role| {
        InvocationContext::project_principal(
            id.into(),
            ProjectGrant {
                project_id: project.clone(),
                role,
                version: 3,
            },
        )
        .unwrap()
    };
    let submitter = principal("alice", ProjectRole::Operator);
    let approver = principal("bob", ProjectRole::Approver);
    let request = Command {
        command_id: id(),
        target: Some(root.clone()),
        expected_revision: view["record"]["revision"].as_u64(),
        payload: json!({
            "operation":"workflow.step.confirm","reason":"Review the exact result",
            "plan_revision_id":view["runtime"]["active_plan_revision_id"],
            "arguments":{"instance_id":root,"plan_revision_id":view["runtime"]["active_plan_revision_id"],
                "step":"one","execution_id":step["id"],"input_digest":step["input_digest"],"outputs":step["outputs"]}}),
    };
    let pending = e
        .execute_in_context("workflow.decision.request", request.clone(), &submitter)
        .unwrap();
    let target = pending["id"].as_str().unwrap();
    let revision = e
        .store
        .snapshot()
        .unwrap()
        .configuration(target)
        .unwrap()
        .revision;
    let sign = Command {
        command_id: id(),
        target: Some(target.into()),
        expected_revision: Some(revision),
        payload: json!({"approved":true,"reason":"Verified the exact result"}),
    };
    let resolve = |context: &InvocationContext, command| {
        e.execute_in_context("workflow.decision.resolve", command, context)
    };
    for denied in [
        submitter,
        principal("alice", ProjectRole::Approver),
        principal("auditor", ProjectRole::Auditor),
        principal("service", ProjectRole::Service),
        InvocationContext::human(Some(project.clone())),
        InvocationContext::domain_frame(Some(project.clone()), "domain".into()),
        InvocationContext::operator(Some(project.clone()), "shared".into(), "configured_token"),
    ] {
        assert_eq!(
            resolve(&denied, sign.clone()).unwrap_err().code,
            "permission_denied"
        );
    }
    assert!(
        e.execute("workflow.decision.resolve", sign.clone())
            .is_err()
    );
    let other_project = InvocationContext::project_principal(
        "bob".into(),
        ProjectGrant {
            project_id: "other".into(),
            role: ProjectRole::Approver,
            version: 3,
        },
    )
    .unwrap();
    assert_eq!(
        resolve(&other_project, sign.clone()).unwrap_err().code,
        "invalid_scope"
    );
    let mut stale = sign.clone();
    stale.expected_revision = Some(revision + 1);
    assert_eq!(
        resolve(&approver, stale).unwrap_err().code,
        "revision_conflict"
    );
    let mut forged = sign.clone();
    forged.payload["operator"] = json!({"subject_id":"someone-else"});
    assert_eq!(
        resolve(&approver, forged).unwrap_err().code,
        "permission_denied"
    );
    let signed = resolve(&approver, sign.clone()).unwrap();
    assert_eq!(signed, resolve(&approver, sign.clone()).unwrap());
    assert!(resolve(&principal("carol", ProjectRole::Approver), sign.clone()).is_err());
    assert!(
        resolve(
            &approver,
            Command {
                command_id: id(),
                ..sign
            }
        )
        .is_err()
    );
    drop(e);
    let reopened = SqliteStore::open_fixture(dir.path()).unwrap();
    let state = reopened.snapshot().unwrap();
    let decision = &state
        .configuration(signed["decision_ref"].as_str().unwrap())
        .unwrap()
        .data;
    assert_eq!(decision["operator"]["subject_id"], "bob");
    assert_eq!(decision["operator"]["source"], "local_principal");
    assert_eq!(decision["operator"]["grant"]["version"], 3);
    assert_eq!(decision["binding"]["project_id"], project);
    assert_eq!(decision["binding"]["requester"]["subject_id"], "alice");
    assert_eq!(decision["binding"]["request_revision"], revision);
    assert_eq!(decision["binding"]["same_subject"], false);
    assert_eq!(
        decision["binding"]["request_digest"],
        configuration_hash(&decision["request"])
    );
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_human_decision")
            .count(),
        1
    );
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_confirmation")
            .count(),
        1
    );
}

#[test]
fn d13_improvement_delegation_can_only_be_issued_by_the_authenticated_project_operator() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let _root = start(&e, document());
    let project = e.store.project_id().unwrap();
    let method = "workflow.improvement.configure";
    let operator = InvocationContext::project_principal(
        "alice".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 1,
        },
    )
    .unwrap();
    let mut command = Command {
        command_id: id(),
        target: Some(project.clone()),
        expected_revision: Some(0),
        payload: json!({
            "enabled":false,"baseline_ref":"test","proposer_ref":"test","proposal_workflow_ref":"test",
            "required_skill_refs":[],"failure_step":"test","failure_code":"test","feedback_workflow_ref":"test",
            "verification_cases":[],"max_attempts":1
        }),
    };
    command.payload["delegation"] = json!({"delegator":{"subject_id":"other"}});
    assert!(
        e.execute_in_context(method, command.clone(), &operator)
            .is_err()
    );
    command
        .payload
        .as_object_mut()
        .unwrap()
        .remove("delegation");
    let configured = e
        .execute_in_context(method, command.clone(), &operator)
        .unwrap();
    let delegation = &configured["policy"]["delegation"];
    assert_eq!(delegation["delegator"]["subject_id"], "alice");
    assert_eq!(delegation["project_id"], project);
    assert_eq!(delegation["configured_revision"], 1);
    let state = e.store.snapshot().unwrap();
    let source = state
        .configuration(delegation["command_context"].as_str().unwrap())
        .unwrap();
    assert_eq!(source.data["operator"], delegation["delegator"]);
    assert_eq!(source.data["request_digest"], delegation["request_digest"]);
}

// Only the model replies are fixtures. Proposal, 30 measurements, independent
// review, publication and first use go through the production engine.
struct Acknowledgement(String, std::sync::Mutex<Option<(Id, Value)>>);
impl ports::Harness for Acknowledgement {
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
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        runtime::IdleHarness.open_session(r)
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        let task = &r
            .configured_task
            .as_ref()
            .expect("original sealed task")
            .task;
        let feedback = &task["inputs"]["feedback"];
        let outputs = match task["source"]["step"].as_str().unwrap() {
            "propose" => {
                assert!(!task.to_string().contains("holdout"));
                assert!(
                    task["inputs"]["request"]
                        .get("verification_cases")
                        .is_none()
                );
                json!({"candidate":{"baseline_ref":task["inputs"]["request"]["baseline_ref"],"diagnosis":"broken probe",
                "expected_behavior":"passes original","replacements":[{"path":"/steps/0/executor/arguments/probe/value","value":"devdesk-smoke"}]}})
            }
            "review" => {
                json!({"receipt":{"request_id":self.0,"reason":"all measured outcomes checked","approve":true,
                "candidate_digest":feedback["candidate_digest"],"evidence_digest":feedback["evidence_digest"]}})
            }
            "acknowledge" => json!({"receipt":{"request_id":self.0}}),
            _ => panic!("unexpected review task"),
        };
        *self.1.lock().unwrap() = Some((r.turn.id.clone(), outputs));
        Ok(())
    }
    fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
        use ports::ConversationObservation as O;
        let Some((turn, outputs)) = self.1.lock().unwrap().take() else {
            return Ok(vec![]);
        };
        Ok(vec![
            O::Admitted {
                turn: turn.clone(),
                message: None,
                external_turn: Some("fixture-ack".into()),
            },
            O::Consumed {
                turn: turn.clone(),
                message: None,
            },
            O::Message {
                turn: turn.clone(),
                key: "answer".into(),
                kind: ConversationEventKind::Assistant,
                mode: MessageMode::Full,
                item: "answer".into(),
                content: json!({"status":"completed","summary":"Received","outputs":outputs})
                    .to_string(),
            },
            O::Terminal {
                turn,
                outcome: ports::ProviderTerminal::Completed,
                reason: "ack".into(),
                quiescent: true,
            },
        ])
    }
}

#[test]
fn d13_actual_adoption_preserves_the_deciding_grant_through_restart_and_archive() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let key = format!("workflow_improvement_request:{}", id());
    e.harness = Arc::new(Acknowledgement(key.clone(), Default::default()));
    let project = cmd(
        &e,
        "project.create",
        None,
        json!({"title":"Adoption audit"}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let source = start(&e, document());
    let work = runtime(&e, &source)["runtime"]["owner_id"]
        .as_str()
        .unwrap()
        .to_owned();
    for step in ["one", "two"] {
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&source),
            json!({"step":step}),
        )
        .unwrap();
        e.evaluate_workflows().unwrap();
        accept(&e, &source, step);
    }
    e.evaluate_workflows().unwrap();
    cmd(
        &e,
        "workflow.complete",
        Some(&source),
        json!({"reason":"Accepted control output"}),
    )
    .unwrap();
    let role = "builtin-devdesk-role-administrator:1";
    let proposer = cmd(
        &e,
        "agent.create",
        None,
        json!({"name":"Improver","role_ref":role,
        "capability_ref":"builtin-capability-agent-improvement:1","data":{}}),
    )
    .unwrap();
    let publish = |name: &str, doc: Value| {
        let draft = cmd(
            &e,
            "workflow.create",
            None,
            json!({"name":name,"document":doc}),
        )
        .unwrap();
        cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let mut doc = e
        .store
        .snapshot()
        .unwrap()
        .configuration("builtin-devdesk-workflow-smoke:1")
        .unwrap()
        .data
        .clone();
    doc["steps"][0]
        .as_object_mut()
        .unwrap()
        .remove("confirmation");
    let path = "/steps/0/executor/arguments/probe/value";
    doc["inputs"] = json!({"scenario":{"delivery_ref":"fixture-delivery-object:1"}});
    doc["steps"][0]["outputs"]["receipt"]["delivery_ref"] = json!("fixture-delivery-object:1");
    doc["steps"][0]["executor"]["arguments"]["scenario"] =
        json!({"type":"source","source":{"step":"$input","port":"scenario"}});
    *doc.pointer_mut(path).unwrap() = json!("broken");
    let baseline = publish("Wrong probe", doc);
    let delivery = cmd(
        &e,
        "delivery_type.create",
        None,
        json!({"name":"Feedback","spec_refs":["fixture-spec:1"],
        "data":{"format":"json","content_schema":{"type":"object"}}}),
    )
    .unwrap();
    let reviewer_role=cmd(&e,"role.create",None,json!({"name":"Independent reviewer","data":{"instructions":"Inspect paired observations"}})).unwrap();
    let capability=cmd(&e,"capability.create",None,json!({"name":"Reviewer capability","model_ref":"builtin-model-deepseek-flash:1",
        "harness_ref":"builtin-harness-dsh-multi-provider:2","skills":[],"tools":["builtin-tool-dsh-native:2"],"data":{}})).unwrap();
    let reviewer=cmd(&e,"agent.create",None,json!({"name":"Reviewer","role_ref":reviewer_role["id"],"capability_ref":capability["id"],"data":{}})).unwrap();
    let agent_workflow = |step: &str, role: &str, input: &str, output: &str| {
        publish(
            step,
            json!({"schema_version":6,"stages":[{"key":"work","name":"Review"}],
       "inputs":{input:{"delivery_ref":delivery["id"]}},
       "steps":[{"key":step,"stage":"work","name":step,"task_instructions":"Review evidence",
        "harness_permission_ref":(step=="review").then_some("builtin-permission-harness-read-only:2"),
        "sandbox_permission_ref":(step=="review").then_some("builtin-permission-sandbox-read-only:1"),
        "inputs":{input:{"type":"source","source":{"step":"$input","port":input}}},
        "outputs":{output:{"delivery_ref":delivery["id"]}},
        "executor":{"type":"agent","role_ref":role}}]}),
        )
    };
    let proposal = agent_workflow("propose", role, "request", "candidate");
    let review = agent_workflow(
        "review",
        reviewer_role["id"].as_str().unwrap(),
        "feedback",
        "receipt",
    );
    let feedback = agent_workflow("acknowledge", role, "feedback", "receipt");
    cmd(&e,"project.configuration.update",Some(&project),json!({"workflow_ref":baseline,
        "role_agent_bindings":{role:proposer["id"]},
        "harness_permission_ref":"builtin-permission-harness-full-access:2",
        "sandbox_permission_ref":"builtin-permission-sandbox-full-access:2",
        "orchestration":{"mode":"rust"},"test_configuration":runtime::fixture_test_configuration()})).unwrap();
    let operator = InvocationContext::project_principal(
        "operator-a".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 2,
        },
    )
    .unwrap();
    let cases:Vec<_>=(0..5).map(|index|json!({"key":format!("task-{index}"),"inputs":{"scenario":{"id":index}},
        "class":match index {0=>"original",1|2=>"holdout",_=>"retained"},"baseline_passes":index!=0,
        "checks":[{"step":"capture","port":"receipt","pointer":if index==0{"/inputs/probe"}else{"/inputs/scenario/id"},
            "equals":if index==0{json!("devdesk-smoke")}else{json!(index)}}]})).collect();
    let rule = json!({"reviewer_ref":reviewer["id"],"review_workflow_ref":review,"repetitions":3,"max_tokens":0,"max_elapsed_ms":240000});
    let configure = |engine: &Engine, payload: Value, revision| {
        engine.execute_in_context(
            "workflow.improvement.configure",
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(revision),
                payload,
            },
            &operator,
        )
    };
    let mut settings = json!({
        "enabled":true,"baseline_ref":baseline,"proposer_ref":proposer["id"],
        "proposal_workflow_ref":proposal,"evaluation":rule,"required_skill_refs":["builtin-skill-agent-improvement:1"],
        "feedback_workflow_ref":feedback,"failure_code":"invalid_output","failure_step":"capture",
        "verification_cases":cases,"editable_fields":{path:["devdesk-smoke"]},"max_attempts":1});
    let mut forged = settings.clone();
    forged["delegation"] = json!({"delegator":"self"});
    assert!(
        configure(&e, forged, 0)
            .unwrap_err()
            .message
            .contains("已认证")
    );
    let mut same = settings.clone();
    same["evaluation"]["reviewer_ref"] = proposer["id"].clone();
    assert!(
        configure(&e, same, 0)
            .unwrap_err()
            .message
            .contains("独立只读")
    );
    let grant = configure(&e, settings.clone(), 0).unwrap();
    let policy = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project}),
            0,
        )
        .unwrap();
    let mut request = extension_runtime::record(
        "workflow_improvement_request",
        project.clone(),
        Scope::project(&project),
        "verify".into(),
        1,
        None,
        json!({
            "policy_id":policy["policy_id"],"policy_ref":policy["id"],"asset":"workflow",
            "verification_digest":configuration_hash(&json!({"cases":cases,"evaluation":rule})),
            "origin":{"instance_id":source},"policy":grant["policy"],"policy_revision":grant["revision"],"status":"pending",
            "attempt":1,"rounds":[]}),
        false,
    );
    request.id = key.clone();
    e.store
        .seed_fixture_state(None, &mut |state| {
            state.governance.push(request.clone());
            Ok(Value::Null)
        })
        .unwrap();
    let read = |e: &Engine| {
        let args = json!({"project_id":project,"id":key});
        let _scope =
            devdesk_adapters::feature_read_scope(dir.path(), "query.workflow_improvement", &args);
        e.query("query.workflow_improvement", &args, 0).unwrap()
    };
    for _ in 0..260 {
        let row = read(&e);
        if row["data"]["use_receipt"].is_object()
            || matches!(
                row["data"]["status"].as_str(),
                Some("blocked" | "notifying" | "finished")
            )
        {
            break;
        }
        drive_manager(&e);
    }
    let current = read(&e);
    let facts = &current["data"];
    assert!(
        facts["adoption"]["selection_id"].is_string(),
        "status={} reason={} outcome={} last={}",
        facts["status"],
        facts["reason"],
        facts["outcome"],
        facts["last_feedback"]
    );
    let candidate = facts["candidate_ref"].as_str().unwrap().to_owned();
    let candidate_digest = configuration_hash(
        &e.store
            .snapshot()
            .unwrap()
            .configuration(&candidate)
            .unwrap()
            .data,
    );
    assert_eq!(facts["evaluation_report"]["decision"], "eligible");
    assert_eq!(facts["evaluation_report"]["tokens"], 0);
    assert!(facts["evaluation_report"]["cost_micros"].is_null());
    assert_eq!(facts["independent_review"]["output"]["read_only"], true);
    assert_eq!(
        facts["independent_review"]["receipt"]["candidate_digest"],
        candidate_digest
    );
    assert_ne!(
        facts["proposal_output"]["turn_id"],
        facts["independent_review"]["output"]["turn_id"]
    );
    assert_eq!(
        facts["independent_review"]["output"]["agent_revision_id"],
        reviewer["id"]
    );
    assert_ne!(
        facts["proposal_output"]["session_id"],
        facts["independent_review"]["output"]["session_id"]
    );
    assert_eq!(
        facts["adoption"]["delegation"],
        grant["policy"]["delegation"]
    );
    assert_eq!(facts["adoption"]["workflow_ref"], candidate);
    assert_eq!(facts["adoption"]["candidate_digest"], candidate_digest);
    assert_eq!(
        facts["adoption"]["verification_digest"],
        configuration_hash(&facts["verification"])
    );
    assert_eq!(facts["use_receipt"]["passed"], true, "{facts}");
    assert_eq!(
        facts["adoption"]["actor"],
        json!({"kind":"coordinator","source_id":key})
    );
    let runs = facts["verification"].as_array().unwrap();
    assert_eq!(runs.len(), 15);
    assert_eq!(facts["baseline_verification"].as_array().unwrap().len(), 15);
    assert_ne!(runs[0]["run_id"], runs[1]["run_id"]);
    for (index, row) in runs.iter().enumerate() {
        let case = &cases[index / 3];
        let old = &facts["baseline_verification"][index];
        assert_eq!(old["measurement"]["ordinal"], 2 * index + index % 2);
        assert_eq!(row["measurement"]["ordinal"], 2 * index + 1 - index % 2);
        assert_eq!(
            row["measurement"]["environment_digest"],
            old["measurement"]["environment_digest"]
        );
        assert_eq!(
            row["measurement"]["inputs_digest"],
            old["measurement"]["inputs_digest"]
        );
        assert_eq!(old["passed"], index >= 3);
        assert_eq!(row["case"], case["key"]);
        assert_eq!(row["workflow_ref"], candidate);
        assert_eq!(row["passed"], true);
    }
    let selection = e.store.snapshot().unwrap();
    let selected = selection
        .configuration(facts["adoption"]["selection_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(selected.data["workflow_ref"], candidate);
    assert!(
        !selection
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_human_decision")
    );
    let pack = dir.path().join("workflows").join(format!("{work}.pack"));
    assert_eq!(facts["status"], "notifying", "{facts}");
    e.store.maintain_terminal_history().unwrap();
    assert!(!pack.exists());
    drop(e);
    let reopen = || {
        Engine::new(
            Arc::new(SqliteStore::open_fixture(dir.path()).unwrap()),
            Arc::new(FileArtifacts::new(dir.path().into())),
            ports::ExecutionAdapters::new(Arc::new(Acknowledgement(
                key.clone(),
                Default::default(),
            ))),
        )
        .with_tool_executor(Arc::new(NativeTools::new(dir.path()).unwrap()))
    };
    let e = reopen();
    assert_eq!(read(&e), current);
    for _ in 0..20 {
        drive_manager(&e);
        let status = read(&e)["data"]["status"].clone();
        if status == "finished" || status == "blocked" {
            break;
        }
    }
    let terminal = read(&e);
    assert_eq!(terminal["data"]["status"], "finished", "{terminal}");
    assert_eq!(
        terminal["data"]["feedback_output"]["agent_revision_id"],
        proposer["id"]
    );
    e.store.maintain_terminal_history().unwrap();
    assert!(pack.exists());
    drop(e);
    let db = rusqlite::Connection::open(dir.path().join("project.sqlite3")).unwrap();
    assert!(
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM feature_cuts WHERE feature_id=?1)",
            [&work],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
    assert!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.governance_records WHERE id=?1)",
            [&key],
            |r| r.get::<_, bool>(0)
        )
        .unwrap()
    );
    drop(db);
    let e = reopen();
    let archived = read(&e);
    assert_eq!(archived, terminal);
    assert_eq!(archived["data"]["adoption"], facts["adoption"]);
    let source = &archived["data"]["adoption"]["delegation"];
    let command =
        concurrency::ResourceKey::new("governance", source["command_context"].as_str().unwrap());
    let stored = e.store.read_resources(&[command]).unwrap();
    let provenance = &stored[0].value.as_ref().unwrap()["data"];
    assert_eq!(provenance["operator"], source["delegator"]);
    assert_eq!(provenance["request_digest"], source["request_digest"]);
    // Renaming a task or re-opening after archival must not make its inputs unseen again.
    settings["baseline_ref"] = json!(candidate);
    settings["verification_cases"][1]["key"] = json!("renamed");
    assert!(
        configure(&e, settings.clone(), 2)
            .unwrap_err()
            .message
            .contains("已暴露")
    );
    for index in [1, 2] {
        settings["verification_cases"][index]["inputs"]["scenario"]["id"] = json!(100 + index);
    }
    assert!(configure(&e, settings, 2).is_ok());
}
