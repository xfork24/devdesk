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

// Only the proposal and the final Agent reply are fixtures. Control, execution,
// material capture, evaluation and adoption are handled by the production Engine.
struct Acknowledgement(String, std::sync::Mutex<Option<Id>>);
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
        *self.1.lock().unwrap() = Some(r.turn.id.clone());
        Ok(())
    }
    fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
        use ports::ConversationObservation as O;
        let Some(turn) = self.1.lock().unwrap().take() else {
            return Ok(vec![]);
        };
        Ok(vec![
            O::Admitted {turn:turn.clone(),message:None,external_turn:Some("fixture-ack".into())},
            O::Consumed {turn:turn.clone(),message:None},
            O::Message {turn:turn.clone(),key:"answer".into(),kind:ConversationEventKind::Assistant,
                mode:MessageMode::Full,item:"answer".into(),
                content:json!({"status":"completed","summary":"Received","outputs":{"receipt":{"request_id":self.0}}}).to_string()},
            O::Terminal{turn,outcome:ports::ProviderTerminal::Completed,reason:"ack".into(),quiescent:true}
        ])
    }
}

#[test]
fn d13_actual_adoption_preserves_the_deciding_grant_through_restart_and_archive() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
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
    let candidate = publish("Correct probe", doc.clone());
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
    let review = publish(
        "Review",
        json!({"schema_version":6,"stages":[{"key":"work","name":"Review"}],
       "inputs":{"feedback":{"delivery_ref":delivery["id"]}},
       "steps":[{"key":"acknowledge","stage":"work","name":"Review","task_instructions":"Review evidence",
        "outputs":{"receipt":{"delivery_ref":delivery["id"]}},
        "executor":{"type":"agent","role_ref":role}}]}),
    );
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
    let cases=["original","holdout"].map(|case|json!({"key":case,"inputs":{},
        "checks":[{"step":"capture","port":"receipt","pointer":"/inputs/probe","equals":"devdesk-smoke"}]}));
    let grant = e
        .execute_in_context(
            "workflow.improvement.configure",
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(0),
                payload: json!({
        "enabled":true,"baseline_ref":baseline,"proposer_ref":proposer["id"],
        "proposal_workflow_ref":review,"required_skill_refs":["builtin-skill-agent-improvement:1"],
        "feedback_workflow_ref":review,"failure_code":"invalid_output","failure_step":"capture",
        "verification_cases":cases,"editable_fields":{path:["devdesk-smoke"]},"max_attempts":1}),
            },
            &operator,
        )
        .unwrap();
    let policy = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project}),
            0,
        )
        .unwrap();
    let key = format!("workflow_improvement_request:{}", id());
    let candidate_digest = configuration_hash(
        &e.store
            .snapshot()
            .unwrap()
            .configuration(&candidate)
            .unwrap()
            .data,
    );
    // The fixture supplies a proposed revision. Both evaluator workflows, automatic
    // selection and first use must execute through the production engine.
    let mut request = extension_runtime::record(
        "workflow_improvement_request",
        project.clone(),
        Scope::project(&project),
        "verify".into(),
        1,
        None,
        json!({
            "policy_id":policy["policy_id"],"policy_ref":policy["id"],"asset":"workflow",
            "verification_digest":configuration_hash(&cases),
            "origin":{"instance_id":source},"policy":grant["policy"],"policy_revision":grant["revision"],"status":"verifying",
            "candidate_ref":candidate,"candidate_digest":candidate_digest,"verification":[],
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
    for _ in 0..24 {
        let row = read(&e);
        if row["data"]["use_receipt"].is_object() || row["data"]["status"] == "blocked" {
            break;
        }
        drive_manager(&e);
    }
    let current = read(&e);
    let facts = &current["data"];
    assert!(facts["adoption"]["selection_id"].is_string(), "{facts}");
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
    assert_eq!(runs.len(), 2);
    assert_ne!(runs[0]["run_id"], runs[1]["run_id"]);
    for (row, case) in runs.iter().zip(cases) {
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

    // V03. The request is cold. The immutable adoption proof authorizes
    // lookup of the exact previous selection, never a stale project write.
    let preview = |e: &Engine, view: &str| {
        let args = json!({"project_id":project,"id":key,"view":view});
        let _scope =
            devdesk_adapters::feature_read_scope(dir.path(), "query.workflow_improvement", &args);
        e.query("query.workflow_improvement", &args, 0)
    };
    assert_eq!(
        preview(&e, "adoption_preview").unwrap(),
        facts["adoption_preview"]
    );
    let rollback = |plan: &Value| Command {
        command_id: id(),
        target: Some(key.clone()),
        expected_revision: plan["policy_revision"].as_u64(),
        payload: json!({"preview_digest":plan["preview_digest"]}),
    };
    let method = "workflow.improvement.rollback";
    let stale = preview(&e, "rollback_preview").unwrap();
    assert_eq!(stale["from_ref"], candidate);
    assert_eq!(stale["to_ref"], baseline);
    let auditor = InvocationContext::project_principal(
        "observer".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Auditor,
            version: 1,
        },
    )
    .unwrap();
    assert!(
        e.execute_in_context(method, rollback(&stale), &auditor)
            .is_err()
    );
    let mut edited = selected.data.clone();
    edited["manager_turn_timeout_minutes"] = json!(51);
    let saved = cmd(&e, "project.configuration.update", Some(&project), edited).unwrap();
    assert!(
        e.execute_in_context(method, rollback(&stale), &operator)
            .is_err()
    );
    let valid = preview(&e, "rollback_preview").unwrap();
    assert_eq!(valid["selection_id"], saved["id"]);
    assert_ne!(valid["preview_digest"], stale["preview_digest"]);
    let command = rollback(&valid);
    let receipt = e
        .execute_in_context(method, command.clone(), &operator)
        .unwrap();
    assert_eq!(receipt["actor"]["subject_id"], "operator-a");
    assert!(
        e.execute_in_context(method, rollback(&valid), &operator)
            .is_err()
    );
    drop(e);
    let e = reopen();
    assert_eq!(
        e.execute_in_context(method, command, &operator).unwrap(),
        receipt
    );
    let history = read(&e);
    assert_eq!(history["rollback"], receipt);
    assert_eq!(history["data"]["use_receipt"], facts["use_receipt"]);
    assert!(preview(&e, "rollback_preview").is_err());
    let now = e.store.snapshot().unwrap();
    let restored = now
        .configuration(receipt["selection_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(restored.data["workflow_ref"], baseline);
    assert_eq!(restored.data["manager_turn_timeout_minutes"], 51);
    let policy = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project}),
            0,
        )
        .unwrap();
    assert_eq!(policy["data"]["selection_ref"], restored.id);
    assert_eq!(policy["data"]["baseline_ref"], baseline);
    let execution = cmd(&e, "workflow.start", Some(&project), json!({"inputs":{}})).unwrap();
    let actual = runtime(&e, execution["id"].as_str().unwrap());
    assert_eq!(actual["runtime"]["workflow_ref"], baseline, "{actual}");
}
