//! T01/T02. Real project grants, publication, admission, replay and scoped SQLite reads.
use super::*;

const CONFIGURE: &str = "workflow.improvement.configure";
const QUERY: &str = "query.workflow_improvement";
const ROLES: [&str; 3] = [
    "software-development.role-team-manager:2",
    "software-development.role-analyst:2",
    "software-development.role-developer:2",
];
const FLOW: &str = "builtin-devdesk-workflow-smoke:1";

fn policies(e: &Engine) -> Vec<Value> {
    let project = cmd(e, "project.create", None, json!({"title":"Policy intake"})).unwrap();
    let pid = project["id"].as_str().unwrap();
    let delivery = cmd(
        e,
        "delivery_type.create",
        None,
        json!({"name":"Request","spec_refs":["fixture-spec:1"],
        "data":{"format":"json","content_schema":{"type":"object"}}}),
    )
    .unwrap();
    let mut bindings = json!({});
    let mut policies = vec![];
    for (index, role) in ROLES.into_iter().enumerate() {
        let proposer = cmd(
            e,
            "agent.create",
            None,
            json!({"name":format!("Reviewer {index}"),"role_ref":role,
            "capability_ref":crate::runtime::kernel_shipped("builtin-capability-agent-improvement"),"data":{}}),
        )
        .unwrap();
        bindings[role] = proposer["id"].clone();
        let draft=cmd(e,"workflow.create",None,json!({"name":format!("Review {index}"),
            "document":{"schema_version":6,"stages":[{"key":"work","name":"Review"}],
            "inputs":{"request":{"delivery_ref":delivery["id"]}},
            "steps":[{"key":"review","stage":"work","name":"Review","task_instructions":"Inspect evidence",
            "inputs":{"request":{"type":"source","source":{"step":"$input","port":"request"}}},
            "executor":{"type":"agent","role_ref":role}}]}})).unwrap();
        let review = cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
        let cases=["original","holdout"].map(|case|json!({"key":case,"inputs":{},
            "checks":[{"step":"capture","port":"receipt","pointer":"/inputs/probe","equals":"devdesk-smoke"}]}));
        policies.push(json!({
            "enabled":true,"baseline_ref":FLOW,"proposer_ref":proposer["id"],
            "proposal_workflow_ref":review["id"],"required_skill_refs":["builtin-skill-agent-improvement:1"],
            "feedback_workflow_ref":review["id"],"failure_code":"invalid_output","failure_step":"capture",
            "verification_cases":cases,"editable_fields":{"/steps/0/executor/arguments/probe/value":["ok"]},"max_attempts":2,
            "policy_id":(["team","role","asset"][index]),
            "matching":{"scope":(["team","role","asset"][index]),"priority":10,
                "sources":["workflow_failure","discussion"],"threshold":1,"cooldown_ms":1000}
        }));
    }
    bindings["builtin-devdesk-role-administrator:2"] =
        json!("builtin-devdesk-agent-administrator-pi-glm-5-3-flash:1");
    cmd(e,"project.configuration.update",Some(pid),json!({"workflow_ref":FLOW,
        "role_agent_bindings":bindings,"harness_permission_ref":"builtin-permission-harness-full-access:2",
        "sandbox_permission_ref":"builtin-permission-sandbox-full-access:2","orchestration":{"mode":"manual"},
        "test_configuration":runtime::fixture_test_configuration()})).unwrap();
    policies[1]["matching"]["role_ref"] = json!(ROLES[1]);
    policies
}
fn save(e: &Engine, policy: &Value, revision: u64) -> Result<Value> {
    e.execute(
        CONFIGURE,
        Command {
            command_id: id(),
            target: e.store.project_id(),
            expected_revision: Some(revision),
            payload: policy.clone(),
        },
    )
}
fn load(e: &Engine, mut params: Value) -> Value {
    params["project_id"] = json!(e.store.project_id());
    e.query(QUERY, &params, 0).unwrap()
}
#[test]
fn t01_matching_explains_precedence_pagination_conflicts_and_isolates_grants() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let rules = policies(&e);
    let mut wrong = rules[1].clone();
    wrong["matching"]["role_ref"] = json!(ROLES[2]);
    assert!(save(&e, &wrong, 0).is_err());
    for rule in &rules {
        let saved = save(&e, rule, 0).unwrap();
        assert_eq!(saved["policy_id"], rule["policy_id"]);
        assert_eq!(saved["revision"], 1);
    }
    let first = load(&e, json!({"view":"policies","limit":2}));
    assert_eq!(first["items"].as_array().unwrap().len(), 2);
    let second = load(
        &e,
        json!({"view":"policies","limit":2,"after":first["next_after"]}),
    );
    assert_eq!(second["items"].as_array().unwrap().len(), 1);
    assert!(second["next_after"].is_null());
    let snapshot = || {
        load(&e,json!({"view":"match","trigger":{"source":"workflow_failure",
        "workflow_ref":FLOW,"step":"capture","code":"invalid_output","kind":"technical","role_ref":ROLES[1]}}))["groups"][0].clone()
    };
    assert_eq!(
        load(
            &e,
            json!({"view":"match","trigger":{"source":"workflow_failure",
        "workflow_ref":FLOW,"step":"capture","code":"other","kind":"technical"}})
        )["groups"],
        json!([])
    );
    assert_eq!(
        load(
            &e,
            json!({"view":"match","trigger":{"source":"discussion",
        "proposer_ref":rules[1]["proposer_ref"],"role_ref":ROLES[2]}})
        )["groups"],
        json!([])
    );
    let group = snapshot();
    assert_eq!(group["selected"], "asset");
    let matches = group["matches"].as_array().unwrap();
    assert_eq!(
        matches
            .iter()
            .map(|row| row["policy_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["asset", "role", "team"]
    );
    assert!(
        matches
            .iter()
            .all(|m| m["priority"] == 10 && m["reason"].is_string())
    );
    assert!(group["dedup_fields"].is_array());
    let mut tie = rules[2].clone();
    tie["policy_id"] = json!("second");
    save(&e, &tie, 0).unwrap();
    let group = snapshot();
    assert!(group["selected"].is_null());
    assert_eq!(group["decision_required"], json!(["asset", "second"]));
    tie["matching"]["priority"] = json!(11);
    save(&e, &tie, 1).unwrap();
    assert_eq!(snapshot()["selected"], "second");
    tie["enabled"] = json!(false);
    assert_eq!(save(&e, &tie, 1).unwrap_err().code, "revision_conflict");
    save(&e, &tie, 2).unwrap();
    assert_eq!(snapshot()["selected"], "asset");
    assert_eq!(load(&e, json!({"policy_id":"asset"}))["revision"], 1);
    let other = tempfile::tempdir().unwrap();
    let foreign = engine(other.path());
    let other_id =
        cmd(&foreign, "project.create", None, json!({"title":"Other"})).unwrap()["id"].clone();
    assert!(
        e.query(QUERY, &json!({"project_id":other_id,"view":"policies"}), 0)
            .is_err()
    );
    assert!(
        e.execute(
            CONFIGURE,
            Command {
                command_id: id(),
                target: other_id.as_str().map(str::to_owned),
                expected_revision: Some(3),
                payload: tie.clone()
            }
        )
        .is_err()
    );
    assert_eq!(load(&foreign, json!({"policy_id":"asset"}))["revision"], 0);
    tie["policy_id"] = json!("other:default");
    assert!(save(&e, &tie, 0).is_err());
}

// Isolate the same trusted execution observation used by the coordinator. No provider call.
fn failed(e: &Engine, root: &str, run: &str, effect: &str) {
    e.store.seed_fixture_state(None,&mut|state|{
        let row=state.governance.iter_mut().find(|r|r.id==root).unwrap();
        row.revision+=1;
        if run == "trial" {
            row.refs.insert("improvement_evaluation".into(), json!("workflow_improvement_request:fixture"));
        } else {
            row.refs.remove("improvement_evaluation");
        }
        row.data["status"]=json!("running");
        let step=&mut row.data["steps"][0];
        step["id"]=json!(run);
        step["status"]=json!("failed");
        step["failure"]=json!({"code":"invalid_output","message":"bad result","source_ref":format!("event-{run}"),
            "kind":"technical","effect":effect});
        row.content_hash=content_digest(&row.refs,&row.data);
        Ok(Value::Null)
    }).unwrap();
}
fn parallel(f: impl Fn() + Sync) {
    let start = std::sync::Barrier::new(10);
    std::thread::scope(|scope| {
        for _ in 0..10 {
            scope.spawn(|| {
                start.wait();
                f();
            });
        }
    });
}
fn requests(e: &Engine) -> Vec<ConfigurationRecord> {
    e.store
        .snapshot()
        .unwrap()
        .governance
        .into_iter()
        .filter(|r| r.r#type == "workflow_improvement_request")
        .collect()
}
#[test]
fn t02_ten_observers_register_once_and_keep_distinct_executions() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let mut rule = policies(&e).remove(2);
    rule["matching"]["threshold"] = json!(2);
    rule["matching"]["cooldown_ms"] = json!(86_400_000);
    save(&e, &rule, 0).unwrap();
    let root = cmd(
        &e,
        "workflow.start",
        e.store.project_id().as_deref(),
        json!({"workflow_ref":FLOW}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    failed(&e, &root, "unknown", "unknown");
    e.evaluate_workflows().unwrap();
    failed(&e, &root, "one", "not_applied");
    parallel(|| e.evaluate_workflows().unwrap());
    assert!(requests(&e).is_empty());
    for n in ["one", "two", "three"] {
        failed(&e, &root, n, "not_applied");
        e.evaluate_workflows().unwrap();
    }
    let rows = requests(&e);
    assert_eq!(rows.len(), 1);
    let request = &rows[0];
    assert_eq!(request.data["policy_id"], "asset");
    assert_eq!(request.data["attempt"], 1);
    assert_eq!(request.data["policy"]["max_attempts"], 2);
    assert_eq!(request.data["granted_policy_revision"], 1);
    let sources = load(&e, json!({"view":"sources","id":request.id}));
    let origins = sources["items"].as_array().unwrap();
    assert_eq!(
        origins
            .iter()
            .map(|r| r["origin"]["execution_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["three", "two", "one"]
    );
    assert_eq!(
        request.data["status"], "proposing",
        "{}",
        request.data["reason"]
    );
    assert!(request.data["proposal_execution_id"].is_string());
    let page = load(&e, json!({"view":"sources","id":request.id,"limit":1}));
    assert_eq!(page["items"][0], origins[0]);
    let more = load(
        &e,
        json!({"view":"sources","id":request.id,"after":page["next_after"]}),
    );
    assert_eq!(more["items"], json!(origins[1..]));
    assert!(more["next_after"].is_null());
    // Close the request without running the proposer and re-observe within the cooldown window.
    e.store
        .seed_fixture_state(None, &mut |state| {
            let row = state
                .governance
                .iter_mut()
                .find(|r| r.id == request.id)
                .unwrap();
            row.revision += 1;
            row.data["status"] = json!(ImprovementStatus::Finished);
            row.data["lifecycle"] = json!(ImprovementStatus::Finished.lifecycle(&row.data));
            row.content_hash = content_digest(&row.refs, &row.data);
            Ok(Value::Null)
        })
        .unwrap();
    for run in ["four", "five"] {
        failed(&e, &root, run, "not_applied");
        e.evaluate_workflows().unwrap();
    }
    assert_eq!(requests(&e).len(), 1);
    let sources = load(&e, json!({"view":"sources","id":request.id}));
    assert_eq!(sources["items"][0]["status"], "cooldown");
    assert_eq!(sources["items"][1]["status"], "collecting");
}

// Only the archived experience lookup is a fixture. The session, turn and receipt are real.
struct Experience;
impl ports::AgentContextReader for Experience {
    fn experience(&self, _: &str, _: Option<&str>, _: &Value) -> Result<Value> {
        unreachable!()
    }
    fn workflow_outputs(&self, _: &str, _: Option<&str>, _: &Value) -> Result<Value> {
        unreachable!()
    }
    fn role_experience_reference(
        &self,
        project: &str,
        role: &str,
        snapshot: &str,
    ) -> Result<Value> {
        assert_eq!(snapshot, "verified");
        let entry = json!({"project_id":project,"role":role,"snapshot_id":snapshot});
        Ok(
            json!({"entry":entry,"integrity":"verified","content_digest":configuration_hash(&entry)}),
        )
    }
}
#[test]
fn t02_ten_feedback_submissions_share_the_real_turn_and_request() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).with_context_reader(Arc::new(Experience));
    let rule = policies(&e).remove(2);
    save(&e, &rule, 0).unwrap();
    let project = e.store.project_id().unwrap();
    let revision = e
        .store
        .snapshot()
        .unwrap()
        .projects
        .iter()
        .find(|p| p.id == project)
        .unwrap()
        .revision;
    let sid = e
        .open_prepared_session(
            &runtime::ResourceFixture {
                store: e.store.as_ref(),
            },
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(revision),
                payload: json!({"agent":rule["proposer_ref"]}),
            },
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let input = Command {
        command_id: id(),
        target: Some(sid),
        expected_revision: Some(1),
        payload: json!({"client_message_id":"same","input":"Check the signed case","workflow_improvement":true,
            "experience_refs":[{"source_project_id":project,"snapshot_id":"verified"}]}),
    };
    let mut wrong = input.clone();
    wrong.payload["experience_refs"][0]["source_project_id"] = json!("another");
    assert!(e.execute("conversation.send", wrong).is_err());
    let results = std::sync::Mutex::new(vec![]);
    parallel(|| {
        let cmd = Command {
            command_id: id(),
            ..input.clone()
        };
        let first = e.execute("conversation.send", cmd.clone());
        results.lock().unwrap().push((cmd, first));
    });
    let rows = requests(&e);
    assert_eq!(rows.len(), 1);
    let request = &rows[0];
    let state = e.store.snapshot().unwrap();
    assert_eq!(state.turns.len(), 1);
    let usage = e
        .query(
            "query.session",
            &json!({"project_id":project, "id":input.target,
        "view":"usage", "improvement_request_id":request.id}),
            1,
        )
        .unwrap();
    assert_eq!(usage["turns"].as_array().unwrap().len(), 1);
    assert_eq!(
        usage["turns"][0]["turn_id"],
        request.data["origin"]["turn_id"]
    );
    assert_eq!(
        usage["turns"][0]["improvement_request_ids"],
        json!([request.id])
    );
    let results = results.into_inner().unwrap();
    assert_eq!(results.len(), 10);
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "sealed_command_intent"
                && r.data["status"] == "completed"
                && results
                    .iter()
                    .any(|(cmd, _)| r.definition_id == cmd.command_id))
            .count(),
        1
    );
    assert_eq!(
        request.data["origin"]["experience"][0]["entry"]["snapshot_id"],
        "verified"
    );
    assert_eq!(request.data["attempt"], 1);
    for (mut command, reply) in results {
        if let Err(error) = reply {
            assert!(
                error.retryable_conflict() || error.code == "storage_busy",
                "{error:?}"
            );
            // A sealed OCC conflict is final for that command. Retry the original client message.
            command.command_id = id();
        }
        let receipt = e.execute("conversation.send", command).unwrap();
        assert_eq!(receipt["workflow_improvement_id"], request.id);
        assert_eq!(receipt["id"], request.data["origin"]["turn_id"]);
    }
    assert_eq!(
        load(&e, json!({"view":"sources","id":request.id}))["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(requests(&e).len(), 1);
}

#[test]
fn t01_tie_defers_the_exact_failure_without_observing_trial_failures() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let mut a = policies(&e).remove(2);
    save(&e, &a, 0).unwrap();
    a["policy_id"] = json!("alternative");
    save(&e, &a, 0).unwrap();
    let root = cmd(
        &e,
        "workflow.start",
        e.store.project_id().as_deref(),
        json!({"workflow_ref":FLOW}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    failed(&e, &root, "trial", "not_applied");
    e.evaluate_workflows().unwrap();
    assert!(
        load(&e, json!({"view":"decisions"}))["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    failed(&e, &root, "first", "not_applied");
    e.evaluate_workflows().unwrap();
    assert!(requests(&e).is_empty());
    let pending = load(&e, json!({"view":"decisions"}))["items"].clone();
    assert_eq!(pending.as_array().unwrap().len(), 1);
    let source = &pending[0]["data"];
    assert_eq!(source["status"], "decision_required");
    assert_eq!(
        source["match"]["decision_required"],
        json!(["alternative", "asset"])
    );
    assert_eq!(source["origin"]["execution_id"], "first");
    a["enabled"] = json!(false);
    save(&e, &a, 1).unwrap();
    failed(&e, &root, "first", "not_applied");
    e.evaluate_workflows().unwrap();
    assert!(requests(&e).is_empty());
    failed(&e, &root, "next", "not_applied");
    e.evaluate_workflows().unwrap();
    let request = requests(&e).pop().unwrap();
    assert_eq!(request.data["policy_id"], "asset");
    assert_eq!(request.data["origin"]["execution_id"], "next");
    drop(e);
    let e = Engine::new(
        Arc::new(SqliteStore::open_fixture(dir.path()).unwrap()),
        Arc::new(FileArtifacts::new(dir.path().into())),
        runtime::adapters(),
    );
    assert_eq!(load(&e, json!({"id":request.id}))["data"], request.data);
    assert_eq!(
        load(&e, json!({"view":"source","id":pending[0]["id"]})),
        *source
    );
}

pub(super) struct Clock(pub(super) u64);
impl ports::ApplicationEnvironment for Clock {
    fn allocate_id(&self) -> String {
        uuid::Uuid::new_v4().to_string()
    }
    fn unix_millis(&self) -> u64 {
        self.0
    }
}
#[test]
fn t01_expiry_and_revocation_stop_only_the_named_request() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let mut rules = policies(&e);
    rules[2]["matching"]["expires_at"] = json!(4_200_000_000_000u64);
    save(&e, &rules[2], 0).unwrap();
    let root = cmd(
        &e,
        "workflow.start",
        e.store.project_id().as_deref(),
        json!({"workflow_ref":FLOW}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    failed(&e, &root, "target", "not_applied");
    e.evaluate_workflows().unwrap();
    e.evaluate_workflows().unwrap();
    let request = requests(&e).pop().unwrap();
    save(&e, &rules[0], 0).unwrap();
    rules[0]["enabled"] = json!(false);
    save(&e, &rules[0], 1).unwrap();
    e.evaluate_workflows().unwrap();
    assert_eq!(requests(&e)[0].data, request.data);
    with_application_environment(Arc::new(Clock(4_200_000_000_000)), || {
        e.evaluate_workflows().unwrap();
        let stopped = load(&e, json!({"id":request.id}));
        assert_eq!(stopped["data"]["status"], "blocked");
        assert_eq!(stopped["data"]["reason_code"], "policy_expired");
        assert_eq!(stopped["data"]["policy"], request.data["policy"]);
        assert!(save(&e, &rules[2], 1).is_err());
    });
}

#[test]
fn t07_trial_roots_are_exclusive_per_request_and_do_not_take_the_business_root() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let mut rules = policies(&e);
    let project = e.store.project_id().unwrap();
    // Real distinct roots share one project Standard and the same project owner.
    let state = e.store.snapshot().unwrap();
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"Second root","document":state.configuration(FLOW).unwrap().data}),
    )
    .unwrap();
    let second = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    assert_ne!(second["id"], FLOW);
    let standard=cmd(&e,"standard.capture",None,json!({"name":"Trial roots","root_workflow_refs":[FLOW,second["id"]],"default_workflow_ref":FLOW})).unwrap();
    let mut selection = state
        .governance
        .iter()
        .find(|r| r.r#type == "project_configuration" && r.definition_id == project)
        .unwrap()
        .data
        .clone();
    selection["standard_ref"] = standard["id"].clone();
    cmd(
        &e,
        "project.configuration.update",
        Some(&project),
        selection,
    )
    .unwrap();
    rules[1]["baseline_ref"] = second["id"].clone();
    rules[1]["budget"] = json!({"kind":"non_billable_trial","max_runs":0,"max_turns":1});
    assert!(save(&e, &rules[1], 0).is_err());
    rules[1]["budget"]["max_runs"] = json!(1);
    rules[2]["budget"] = json!({"kind":"hard_cost","currency":"USD","max_micros":20});
    for rule in &rules {
        let grant = save(&e, rule, 0).unwrap();
        let policy = load(&e, json!({"policy_id":rule["policy_id"]}));
        let mut row = extension_runtime::record(
            "workflow_improvement_request",
            project.clone(),
            Scope::project(&project),
            "trial".into(),
            1,
            None,
            json!({"policy_id":rule["policy_id"],"policy_ref":policy["id"],"asset":"workflow",
                "policy":grant["policy"],"policy_revision":grant["revision"],"status":"pending","attempt":1,"rounds":[]}),
            false,
        );
        row.id = format!("workflow_improvement_request:{}", id());
        e.store
            .seed_fixture_state(None, &mut |s| {
                s.governance.push(row.clone());
                Ok(Value::Null)
            })
            .unwrap();
    }
    for _ in 0..3 {
        e.evaluate_workflows().unwrap();
    }
    let state = e.store.snapshot().unwrap();
    let trials: Vec<_> = state
        .governance
        .iter()
        .filter(|row| row.r#type == "workflow_instance")
        .collect();
    assert_eq!(
        trials.len(),
        2,
        "{:?}",
        requests(&e)
            .iter()
            .map(|r| &r.data["reason"])
            .collect::<Vec<_>>()
    );
    let rows = requests(&e);
    assert_eq!(rows.len(), 3);
    for row in rows {
        if row.data["policy_id"] == "asset" {
            assert_eq!(row.data["reason_code"], "budget_exhausted");
            assert!(row.data["allocations"].is_null());
            assert!(row.data["proposal_execution_id"].is_null());
            continue;
        }
        assert_eq!(row.data["allocations"][0]["state"], "reserved");
        assert_eq!(row.data["status"], "proposing");
        assert_eq!(
            trials
                .iter()
                .filter(|t| t.refs["improvement_evaluation"] == row.id
                    && row.data["proposal_execution_id"] == t.id)
                .count(),
            1
        );
    }
    let start = || {
        cmd(
            &e,
            "workflow.start",
            Some(&project),
            json!({"workflow_ref":FLOW}),
        )
    };
    start().unwrap();
    assert!(start().is_err());
}

#[path = "diagnosis.rs"]
mod diagnosis;
#[path = "finding_triage.rs"]
mod finding_triage;
