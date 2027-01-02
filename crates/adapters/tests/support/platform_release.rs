//! Local V08/V09/V16. The package and external observations are deterministic.
//! Request, registration, delivery, review, feedback and cold read use the real engine.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};

const MANAGER: &str = "builtin-devdesk-agent-administrator:4";
const ROLE: &str = "builtin-devdesk-role-administrator:2";
const WORK: &str = "fixture.work:1";
const METHOD: &str = "workflow.improvement.release";

#[derive(Default)]
struct Fixture {
    signed_out: bool,
}
impl ports::DomainReader for Fixture {
    fn check_background_session(
        &self,
        _: &ProjectState,
        _: &AgentComposition,
        _: &VersionedPermissionLock,
    ) -> Result<()> {
        if self.signed_out {
            return Err(err("authentication_required", "请先完成登录"));
        }
        Ok(())
    }
    fn read(&self, _: &str, _: &str, _: Value) -> Result<Value> {
        unreachable!()
    }
    fn entity_type(&self, _: &str, _: &str) -> Result<Option<ports::DomainEntityTypeSpec>> {
        Ok(Some(ports::DomainEntityTypeSpec {
            package_digest: "fixture-digest".into(),
            schema: json!({"type":"object","required":["title"]}),
            relations: BTreeMap::new(),
            indexes: vec![],
            artifact_fields: vec![],
        }))
    }
    fn workflow_binding(&self, _: &str, _: &str, _: &str) -> Result<Option<DomainWorkflowBinding>> {
        Ok(Some(binding()))
    }
}

fn binding() -> DomainWorkflowBinding {
    DomainWorkflowBinding {
        digest: "fixture-digest".into(),
        owner_type: WORK.into(),
        input: "work".into(),
        outputs: BTreeMap::new(),
    }
}

fn sign(key: u8, message: &str) -> String {
    STANDARD.encode(
        SigningKey::from_bytes(&[key; 32])
            .sign(message.as_bytes())
            .to_bytes(),
    )
}
fn artifact(source: &str) -> Value {
    let sha = configuration_hash(&source);
    json!({"source":source,"sha256":sha,"signature":sign(2,&format!("devdesk-artifact-v1\n{source}\n{sha}"))})
}

struct Trial {
    dir: tempfile::TempDir,
    project: Id,
    request: Id,
    operator: InvocationContext,
    engine: Engine,
}

impl Trial {
    fn new() -> Self {
        Self::with_mode("rust")
    }
    fn with_mode(mode: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut e = engine(dir.path());
        e.domain_reader = Some(Arc::new(Fixture::default()));
        let project = cmd(&e, "project.create", None, json!({"title":"Audit"})).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let (proposal, feedback, mut rule) = approval_flows(&e, ROLE);
        if mode == "agent-auto" {
            rule["review_workflow_ref"] = json!("@kernel");
        }
        let publish = |name: &str, doc: Value| {
            let draft = cmd(
                &e,
                "workflow.create",
                None,
                json!({"name":name,"document":doc}),
            )
            .unwrap();
            cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap()["id"].clone()
        };
        let mut doc = e
            .store
            .snapshot()
            .unwrap()
            .configuration(&proposal)
            .unwrap()
            .data
            .clone();
        let mut register = json!({"key":"register","name":"Register","stage":"work","dependencies":["propose"],
            "executor":{"type":"tool","tool_ref":"builtin-tool-entities-create:1",
              "arguments":{"type_ref":{"type":"constant","value":WORK},
                "items":{"type":"source","source":{"step":"propose","port":"candidate","pointer":"/items"}}}},
            "condition":{"op":"exists","source":{"step":"propose","port":"candidate","pointer":"/items"}},
            "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}});
        doc["steps"][0]["harness_permission_ref"] = json!("builtin-permission-harness-read-only:2");
        doc["steps"][0]["sandbox_permission_ref"] = json!("builtin-permission-sandbox-read-only:1");
        doc["steps"].as_array_mut().unwrap().push(register.clone());
        let proposal = publish("Platform proposal", doc);
        register["dependencies"] = json!([]);
        register.as_object_mut().unwrap().remove("condition");
        register["executor"]["arguments"]["items"] =
            json!({"type":"constant","value":[{"key":"","title":"invalid"}]});
        let mut doc = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],
            "inputs":{"work":{"delivery_ref":"fixture-delivery-object:1"}},"steps":[register]});
        let baseline = publish("Reproduce failure", doc.clone());
        doc["steps"][0] = json!({"key":"deliver","stage":"work","name":"Deliver",
            "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}},
            "executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
            "arguments":{"revision":{"type":"constant","value":"merged"}}}});
        doc["outputs"] = json!({"result":{"step":"deliver","port":"result"}});
        let planner = "software-development.role-team-manager:2";
        let planner_agent =
            crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager");
        if mode != "rust" {
            doc["orchestrator_role_ref"] = json!(planner);
        }
        let delivery = publish("Delivery", doc);
        cmd(&e,"project.configuration.update",Some(&project),json!({"workflow_ref":baseline,
            "role_agent_bindings":{ROLE:MANAGER,(planner):planner_agent},"orchestrator_role_ref":planner,"harness_permission_ref":"builtin-permission-harness-full-access:2",
            "sandbox_permission_ref":"builtin-permission-sandbox-full-access:2","orchestration":{"mode":mode},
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
        let public = |key| {
            STANDARD.encode(
                SigningKey::from_bytes(&[key; 32])
                    .verifying_key()
                    .to_bytes(),
            )
        };
        let policy = json!({"enabled":true,"baseline_ref":baseline,"proposer_ref":MANAGER,
            "proposal_workflow_ref":proposal,"feedback_workflow_ref":feedback,"required_skill_refs":["builtin-devdesk-skill-platform-improvement:1"],
            "max_attempts":1,"failure_step":"register","failure_code":"invalid_params",
            "platform":{"delivery_workflow_ref":delivery,"entity_type_ref":WORK,
                "release":{"executor_key":public(1),"executor_signature":sign(1,&format!("devdesk-recipe-v1\n{}",configuration_hash(&"plan"))),
                    "limits":{"http_ms":20,"cli_ms":10},"publisher_key":public(2),"source_pointer":"/inputs/revision",
                    "baseline":artifact("previous"),"dataset_digest":configuration_hash(&project),"recipe_digest":configuration_hash(&"plan"),"port":8123}},
            "evaluation":rule,"verification_cases":approval_cases()});
        e.execute_in_context(
            "workflow.improvement.configure",
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(0),
                payload: policy,
            },
            &operator,
        )
        .unwrap();
        let work = id();
        e.write_domain_entity(
            "fixture-digest",
            &BTreeMap::new(),
            &Command {
                command_id: id(),
                target: Some(work.clone()),
                expected_revision: Some(0),
                payload: json!({"type_ref":WORK,"data":{"title":"Probe"},"relations":{}}),
            },
            &InvocationContext::human(Some(project.clone())),
        )
        .unwrap();
        let run = e
            .start_domain_workflow(
                &Command {
                    command_id: id(),
                    target: Some(work),
                    expected_revision: Some(1),
                    payload: json!({"workflow_ref":baseline,"orchestration":{"mode":"rust"}}),
                },
                &binding(),
            )
            .unwrap();
        let root = run["id"].as_str().unwrap();
        for _ in 0..8 {
            drive_manager(&e);
            if runtime(&e, root)["runtime"]["status"] == "failed" {
                break;
            }
        }
        let step = &runtime(&e, root)["runtime"]["steps"][0];
        assert_eq!(step["failure"]["effect"], "not_applied", "{step}");
        assert_eq!(step["failure"]["code"], "invalid_params", "{step}");
        let request = format!(
            "workflow_improvement_request:{}",
            step["id"].as_str().unwrap()
        );
        e.harness = Arc::new(Acknowledgement(request.clone(), Default::default()));
        Self {
            dir,
            project,
            request,
            operator,
            engine: e,
        }
    }
    fn read(&self) -> Value {
        self.query(json!({"project_id":self.project,"id":self.request}))
    }
    fn queue(&self) -> Value {
        self.query(json!({"project_id":self.project,"view":"release_queue"}))["items"].clone()
    }
    fn query(&self, args: Value) -> Value {
        let _scope = devdesk_adapters::feature_read_scope(
            self.dir.path(),
            "query.workflow_improvement",
            &args,
        );
        self.engine
            .query("query.workflow_improvement", &args, 0)
            .unwrap()
    }
    fn command(&self, status: &str, fact: Value) -> Command {
        let row = self.read();
        let request = row.get("restore").unwrap_or(&row);
        let intent = &request["data"]["release"]["intent"];
        let statement=json!({"project_id":self.project,"request_id":self.request,"action":intent["action"],
            "operation_id":intent["operation_id"],"recipe_digest":configuration_hash(&"plan"),"revision":request["revision"],
            "status":status,"observation":fact}).to_string();
        Command {
            command_id: id(),
            target: Some(self.request.clone()),
            expected_revision: request["revision"].as_u64(),
            payload: json!({"statement":statement,"signature":sign(1,&format!("devdesk-release-v1\n{statement}"))}),
        }
    }
    fn send(&self, status: &str, fact: Value) -> Result<Value> {
        self.engine
            .execute_in_context(METHOD, self.command(status, fact), &self.operator)
    }
    fn assess(&self, route: &str) {
        let row = self.read();
        assert_eq!(
            row["data"]["release"]["intent"]["action"], "assess",
            "{row}"
        );
        self.send("claim", Value::Null).unwrap();
        self.send("observed",json!({"origin_digest":row["data"]["release"]["origin_digest"],"route":route,
            "capabilities_digest":configuration_hash(&1),"modules_digest":configuration_hash(&2),"reason":"captured","modules":"engine","capabilities":{"probe":null}})).unwrap();
    }
}

#[test]
fn v08_missing_reproduction_neither_confirms_a_gap_nor_claims_a_configuration_fix() {
    let t = Trial::new();
    t.assess("not_reproduced");
    drive_manager(&t.engine);
    let row = t.read();
    assert_eq!(row["data"]["reason_code"], "not_reproduced");
    assert_eq!(row["data"]["status"], "blocked");
    assert!(row["data"]["proposal_execution_id"].is_null());
    assert!(row["data"]["release"]["intent"].is_null());
}

#[test]
fn v08_existing_capability_prevents_registration() {
    let t = Trial::new();
    t.assess("configuration");
    drive_manager(&t.engine);
    let row = t.read();
    assert_eq!(row["data"]["reason_code"], "existing_capability");
    assert!(row["data"]["proposal_execution_id"].is_null());
}

#[test]
fn a_proposer_that_finds_nothing_to_change_ends_the_request_without_a_person() {
    let mut t = Trial::new();
    t.assess("platform");
    t.engine.harness = Arc::new(Acknowledgement(
        t.request.clone(),
        ReplyState {
            nothing_to_change: true,
            ..Default::default()
        },
    ));
    for _ in 0..30 {
        drive_manager(&t.engine);
        if t.read()["data"]["status"] == "blocked" {
            break;
        }
    }
    let data = &t.read()["data"];
    assert_eq!(data["reason_code"], "existing_capability", "{data}");
    assert_eq!(data["reason"], "现有流程已覆盖");
    assert!(data["proposal_output"]["output_id"].is_string());
    assert!(data["delivery_work"].is_null() && data["registration_receipt"].is_null());
}

impl Trial {
    fn advance(&self, status: &str) -> Value {
        for _ in 0..70 {
            let row = self.read();
            if row["data"]["status"] == status {
                return row;
            }
            if row["data"]["status"] == "blocked" {
                break;
            }
            drive_manager(&self.engine);
        }
        let row = self.read();
        panic!(
            "wanted {status}, got {} {} {}",
            row["data"]["status"], row["data"]["reason"], row["data"]["last_feedback"]
        )
    }
    fn restart(mut self) -> Self {
        drop(self.engine);
        self.engine = Engine::new(
            Arc::new(SqliteStore::open_fixture(self.dir.path()).unwrap()),
            Arc::new(FileArtifacts::new(self.dir.path().into())),
            ports::ExecutionAdapters::new(Arc::new(Acknowledgement(
                self.request.clone(),
                Default::default(),
            ))),
        )
        .with_tool_executor(Arc::new(NativeTools::new(self.dir.path()).unwrap()));
        self.engine.domain_reader = Some(Arc::new(Fixture::default()));
        self
    }
}

#[test]
fn v09_only_current_project_executor_may_claim_and_reconcile_the_original_operation() {
    let mut t = Trial::new();
    let before = t.read();
    let claim = t.command("claim", Value::Null);
    let mut forged = claim.clone();
    forged.payload["signature"] = json!(sign(2, "wrong signer"));
    assert!(
        t.engine
            .execute_in_context(METHOD, forged, &t.operator)
            .is_err()
    );
    let mut other = claim.clone();
    let mut statement: Value =
        serde_json::from_str(other.payload["statement"].as_str().unwrap()).unwrap();
    statement["project_id"] = json!(id());
    other.payload = json!({"statement":statement.to_string(),"signature":sign(1,&format!("devdesk-release-v1\n{statement}"))});
    assert!(
        t.engine
            .execute_in_context(METHOD, other, &t.operator)
            .is_err()
    );
    let approver = InvocationContext::project_principal(
        "signer".into(),
        ProjectGrant {
            project_id: t.project.clone(),
            role: ProjectRole::Approver,
            version: 2,
        },
    )
    .unwrap();
    assert!(
        t.engine
            .execute_in_context(METHOD, claim.clone(), &approver)
            .is_err()
    );
    assert_eq!(before, t.read());
    let receipt = t
        .engine
        .execute_in_context(METHOD, claim.clone(), &t.operator)
        .unwrap();
    t = t.restart();
    assert_eq!(
        t.engine
            .execute_in_context(METHOD, claim, &t.operator)
            .unwrap(),
        receipt
    );
    assert!(t.send("claim", Value::Null).is_err());
    t.send("unknown", Value::Null).unwrap();
    assert!(t.send("observed", Value::Null).is_err());
    assert!(t.send("claim", Value::Null).is_err());
    assert_eq!(t.read()["data"]["release"]["intent"]["state"], "unknown");
}

fn probe(original: bool) -> Value {
    json!({"capture":{"receipt":{"inputs":{"probe":if original {"devdesk-smoke"} else {"missing"}}}}})
}

fn evaluated(over_budget: bool) -> Trial {
    let t = Trial::new();
    t.assess("platform");
    evaluate_delivery(t, over_budget)
}

fn evaluate_delivery(mut t: Trial, over_budget: bool) -> Trial {
    let delivery = t.advance("awaiting_release");
    let data = &delivery["data"];
    assert_eq!(data["proposal_output"]["agent_revision_id"], MANAGER);
    assert_eq!(
        data["delivery_receipt"]["result"]["inputs"]["revision"],
        "merged"
    );
    let build = |candidate: Value| json!({"delivery_digest":data["release"]["delivery_digest"],"candidate":candidate});
    t.send("claim", Value::Null).unwrap();
    assert!(t.send("observed", build(artifact("unrelated"))).is_err());
    let mut bad = artifact("merged");
    bad["sha256"] = json!(configuration_hash(&3));
    assert!(t.send("observed", build(bad)).is_err());
    t.send("observed", build(artifact("merged"))).unwrap();
    t.send("claim", Value::Null).unwrap();
    let rule: EvaluationPlan =
        serde_json::from_value(data["policy"]["evaluation"].clone()).unwrap();
    let operation = t.read()["data"]["release"]["intent"]["operation_id"].clone();
    let rows:Vec<_>=(0..30).map(|ordinal|{
        let (case,baseline)=rule.slot(ordinal);
        let test=&data["policy"]["verification_cases"][case];
        json!({"ordinal":ordinal,"subject":artifact(if baseline {"previous"}else{"merged"})["sha256"],
         "case":test["key"],"inputs_digest":configuration_hash(&test["inputs"]),"environment_digest":configuration_hash(&4),
         "run_id":configuration_hash(&(&operation,ordinal)),"metrics":{"http_ms":1,"cli_ms":1},"outputs":if case==0 {probe(!baseline)}else{json!({"capture":{"receipt":{"inputs":test["inputs"]}}})},
         "elapsed_ms":2,"interventions":0,"tokens":0})
    }).collect();
    t.send("unknown", Value::Null).unwrap();
    t = t.restart();
    assert!(t.send("reconciled", json!({"samples":&rows[1..]})).is_err());
    let mut bad = rows.clone();
    bad[0]["metrics"]["http_ms"] = Value::Null;
    assert!(t.send("reconciled", json!({"samples":bad})).is_err());
    let mut stale = rows.clone();
    stale[0]["run_id"] = json!(id());
    assert!(t.send("reconciled", json!({"samples":stale})).is_err());
    let mut rows = rows;
    if over_budget {
        rows[0]["metrics"]["http_ms"] = json!(21);
    }
    t.send("reconciled", json!({"samples":rows})).unwrap();
    t
}

#[test]
fn v09_budget_stop_and_foreign_ack_leave_authority_unspent() {
    let mut t = evaluated(true);
    t.engine.harness = Arc::new(Acknowledgement(id(), Default::default()));
    let current = t.advance("blocked");
    let data = &current["data"];
    assert_eq!(data["evaluation_report"]["reason"], "budget_exceeded");
    assert_eq!(data["reason_code"], "invalid_evidence");
    assert_eq!(data["reason"], "blocked · 反馈回执未绑定原改进请求");
    assert!(
        data["release"]["adoption"].is_null()
            && data["feedback_output"].is_null()
            && current["restore"].is_null()
    );
}

#[test]
fn rejected_platform_candidate_never_enters_switch_or_restore() {
    let t = evaluated(false);
    let pending = t.advance("awaiting_decision");
    let decision = Command {
        command_id: id(),
        target: Some(t.request.clone()),
        expected_revision: pending["revision"].as_u64(),
        payload: json!({"decision":"reject",
        "preview_digest":pending["data"]["adoption_preview"]["preview_digest"]}),
    };
    t.engine
        .execute_in_context("workflow.improvement.decide", decision, &t.operator)
        .unwrap();
    let ack = t.restart().advance("finished");
    assert_eq!(ack["data"]["outcome"], "rejected");
    assert_eq!(ack["data"]["feedback_output"]["agent_revision_id"], MANAGER);
    assert!(ack["data"]["release"]["adoption"].is_null() && ack["restore"].is_null());
}

#[test]
fn v08_v16_one_request_to_review_adoption_rerun_acknowledgement_and_restore() {
    verify_release_cycle(evaluated(false));
}

#[test]
fn rsi_auto_plan_settles_planner_and_reaches_feedback_in_the_original_request() {
    let t = automatic_delivery();
    let delivered = t.advance("awaiting_release");
    let d = &delivered["data"];
    let entry = &d["allocations"][1];
    assert_eq!(
        entry["root_instance_id"],
        d["delivery_planning"]["instance_id"]
    );
    assert_eq!(entry["state"], "settled");
    assert!(!entry["turns"].as_array().unwrap().is_empty());
    assert_eq!(
        entry["turns"].as_array().unwrap().len(),
        entry["observations"].as_array().unwrap().len()
    );
    assert!(
        entry["observations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|o| o["finished_at"].is_u64())
    );
    verify_release_cycle(evaluate_delivery(t.restart(), false));
}

fn verify_release_cycle(mut t: Trial) {
    let pending = t.advance("awaiting_decision");
    assert_eq!(t.queue(), json!([]));
    let preview = &pending["data"]["adoption_preview"];
    assert_eq!(preview["port"], 8123);
    assert_eq!(preview["to_ref"], artifact("merged")["sha256"]);
    assert_eq!(preview["dataset_digest"], configuration_hash(&t.project));
    assert!(pending["data"]["release"]["intent"].is_null());
    t = t.restart();
    let mut decision = Command {
        command_id: id(),
        target: Some(t.request.clone()),
        expected_revision: pending["revision"].as_u64(),
        payload: json!({"decision":"accept","preview_digest":"wrong"}),
    };
    assert!(
        t.engine
            .execute_in_context("workflow.improvement.decide", decision.clone(), &t.operator)
            .is_err()
    );
    assert_eq!(t.read(), pending);
    decision.payload["preview_digest"] = preview["preview_digest"].clone();
    let submit = || {
        t.engine
            .execute_in_context("workflow.improvement.decide", decision.clone(), &t.operator)
            .unwrap()
    };
    let receipt = submit();
    assert_eq!(receipt, submit());
    assert_eq!(receipt["candidate_digest"], preview["to_ref"]);
    let approved = t.advance("awaiting_release");
    let data = &approved["data"];
    assert_eq!(data["evaluation_report"]["decision"], "eligible");
    assert_eq!(data["evaluation_report"]["elapsed_ms"], 60);
    assert_eq!(data["independent_review"]["receipt"]["approve"], true);
    for action in ["adopt", "rerun", "rollback"] {
        let restore = action == "rollback";
        let row = t.read();
        let state = row.get("restore").unwrap_or(&row);
        let intent = &state["data"]["release"]["intent"];
        assert_eq!(intent["action"], action);
        let executor = InvocationContext::project_principal(
            "release-worker".into(),
            ProjectGrant {
                project_id: t.project.clone(),
                role: ProjectRole::ReleaseExecutor,
                version: 1,
            },
        )
        .unwrap();
        if restore {
            assert_eq!(t.queue(), json!([]));
            assert!(
                t.engine
                    .execute_in_context(METHOD, t.command("claim", Value::Null), &executor)
                    .is_err()
            );
        } else {
            let limited =
                t.query(json!({"project_id":t.project,"view":"release_work","id":t.request}));
            assert_eq!(limited["revision"], row["revision"]);
            assert_eq!(limited["data"]["release"]["intent"], *intent);
            assert!(limited["data"]["independent_review"].is_null());
            let cases = &limited["data"]["policy"]["verification_cases"];
            assert_eq!(cases.as_array().unwrap().len(), 1);
            assert!(cases[0]["checks"].is_null());
            assert_eq!(
                cases[0]["inputs"],
                row["data"]["policy"]["verification_cases"][0]["inputs"]
            );
            assert_eq!(
                t.queue(),
                json!([{"id":t.request,"revision":row["revision"],
              "recipe_digest":configuration_hash(&"plan"),"state":"ready","action":action,
              "operation_id":intent["operation_id"]}])
            );
        }
        let mut fact = json!({"subject":artifact(if restore{"previous"}else{"merged"})["sha256"],
            "dataset_digest":configuration_hash(&t.project),"port":8123,"pid":901,"project_id":t.project,
            "request_id":t.request,"challenge":intent["operation_id"],"probe_digest":configuration_hash(&5),
            "origin_digest":data["release"]["origin_digest"],"outputs":probe(!restore)});
        if restore {
            fact["history_digest"] = json!(configuration_hash(&row["data"]));
            assert_eq!(fact["history_digest"], state["data"]["history_digest"]);
        }
        if restore {
            t.send("claim", Value::Null).unwrap();
        } else {
            t.engine
                .execute_in_context(METHOD, t.command("claim", Value::Null), &executor)
                .unwrap();
        }
        let mut wrong = fact.clone();
        wrong["subject"] = json!(configuration_hash(&6));
        assert!(t.send("observed", wrong).is_err());
        if action == "adopt" {
            t.send("unknown", Value::Null).unwrap();
            t = t.restart();
            assert!(t.send("claim", Value::Null).is_err());
            t.send("reconciled", fact).unwrap();
        } else {
            t.send("observed", fact).unwrap();
        }
        if action == "rerun" {
            // The feedback waits for a login like the proposal does, and says so.
            t.engine.domain_reader = Some(Arc::new(Fixture { signed_out: true }));
            t.advance("notifying");
            for _ in 0..6 {
                drive_manager(&t.engine);
            }
            let held = t.read();
            assert_eq!(held["data"]["status"], "notifying", "{held}");
            assert!(held["data"]["feedback_execution_id"].is_null(), "{held}");
            assert_eq!(held["wait"]["state"], "waiting_credentials");
            t.engine.domain_reader = Some(Arc::new(Fixture::default()));
            let ack = t.advance("finished");
            assert_eq!(ack["data"]["feedback_output"]["agent_revision_id"], MANAGER);
            assert_eq!(ack["data"]["use_receipt"]["passed"], true);
            assert_eq!(
                ack["data"]["release"]["delivery_digest"],
                configuration_hash(&ack["data"]["delivery_receipt"])
            );
            assert!(t.send("claim", Value::Null).is_err());
            t.engine.store.maintain_terminal_history().unwrap();
            let db = rusqlite::Connection::open(t.dir.path().join("project.sqlite3")).unwrap();
            let work = ack["data"]["delivery_work"]["id"].as_str().unwrap();
            let cut: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM feature_cuts WHERE feature_id=?1)",
                    [work],
                    |r| r.get(0),
                )
                .unwrap();
            let hot: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM main.governance_records WHERE id=?1)",
                    [&t.request],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(cut && !hot);
            drop(db);
            t = t.restart();
            assert_eq!(t.read(), ack);
        }
    }
    let restored = t.read();
    assert_eq!(
        restored["restore"]["data"]["rollback"]["subject"],
        artifact("previous")["sha256"]
    );
    assert_eq!(
        restored["data"]["release"]["rerun"]["subject"],
        artifact("merged")["sha256"]
    );
    assert!(t.send("claim", Value::Null).is_err());
}

fn automatic_delivery() -> Trial {
    let mut t = Trial::with_mode("agent-auto");
    t.assess("platform");
    t.advance("delivering");
    for _ in 0..5 {
        drive_manager(&t.engine);
        if t.read()["data"]["delivery_planning"].is_object() {
            break;
        }
    }
    let initial = t.read();
    let data = &initial["data"];
    let reserved = &data["delivery_planning"];
    assert!(
        reserved.is_object(),
        "{} {} {}",
        data["status"],
        data["reason"],
        data["last_feedback"]
    );
    assert!(data["delivery_execution_id"].is_null());
    // The plan may wait for a person longer than its first deadline; the request waits with it.
    rusqlite::Connection::open(t.dir.path().join("project.sqlite3"))
        .unwrap()
        .execute(
            "UPDATE governance_records SET data=json_set(data,'$.delivery_planning.expires_at',1) WHERE id=?1",
            [&t.request],
        )
        .unwrap();
    t = t.restart();
    let proposal = json!({"reason":"交付已登记的任务","nodes":[{"key":"deliver","tool_ref":"builtin-tool-materials-capture:2",
        "inputs":{"revision":{"type":"constant","value":"merged"}},"dependencies":[]}],"result":"deliver"});
    let manager = Arc::new(NativeManager {
        initial_plan: Some(proposal),
        ..Default::default()
    });
    t.engine.harness = manager.clone();
    for _ in 0..32 {
        drive_manager(&t.engine);
        if let Some(reply) = manager.replies.lock().unwrap().first() {
            assert!(reply.success, "{reply:?}");
            break;
        }
    }
    let launched = t.read();
    assert_eq!(
        launched["data"]["delivery_execution_id"], reserved["instance_id"],
        "{} {}",
        launched["data"]["status"], launched["data"]["reason"]
    );
    assert_eq!(
        launched["data"]["delivery_scheduling"]["mode"],
        "agent-auto"
    );
    let root = reserved["instance_id"].as_str().unwrap();
    let state = t.engine.store.snapshot().unwrap();
    let instance = state.configuration(root).unwrap();
    assert_eq!(instance.refs["improvement_request"], t.request);
    assert_eq!(instance.data["owner_id"], data["delivery_work"]["id"]);
    assert_ne!(instance.data["workflow_ref"], reserved["baseline_ref"]);
    assert_eq!(
        state
            .configuration(&format!("workflow-driver:{root}"))
            .unwrap()
            .data["mode"],
        "agent-auto"
    );
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_plan_request"
                && r.definition_id == instance.definition_id)
            .count(),
        1
    );

    t
}

#[test]
fn rsi_auto_plan_survives_restart_and_uses_the_registered_delivery_once() {
    let t = automatic_delivery();
    let original = t.read();
    let data = &original["data"];
    let state = t.engine.store.snapshot().unwrap();
    let instance = state
        .configuration(data["delivery_execution_id"].as_str().unwrap())
        .unwrap();
    // A change of project defaults after admission must not replace
    // the active driver, its grant or the registered work.
    let mut policy = data["policy"].clone();
    let planner = "software-development.role-team-manager:2";
    let planner_agent =
        crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager");
    cmd(&t.engine,"project.configuration.update",Some(&t.project),json!({"workflow_ref":policy["baseline_ref"],
        "role_agent_bindings":{ROLE:MANAGER,(planner):planner_agent},"orchestrator_role_ref":planner,"harness_permission_ref":"builtin-permission-harness-full-access:2",
        "sandbox_permission_ref":"builtin-permission-sandbox-full-access:2","orchestration":{"mode":"manual"},
        "test_configuration":runtime::fixture_test_configuration()})).unwrap();
    policy.as_object_mut().unwrap().remove("delegation");
    policy.as_object_mut().unwrap().remove("selection_ref");
    policy["platform"]
        .as_object_mut()
        .unwrap()
        .remove("package_digest");
    t.engine
        .execute_in_context(
            "workflow.improvement.configure",
            Command {
                command_id: id(),
                target: Some(t.project.clone()),
                expected_revision: Some(1),
                payload: policy,
            },
            &t.operator,
        )
        .unwrap();
    let completed = t.advance("awaiting_release");
    assert_eq!(completed["data"]["policy_revision"], 1);
    assert_eq!(
        completed["data"]["delivery_scheduling"]["mode"],
        "agent-auto"
    );
    let receipt = &completed["data"]["delivery_receipt"];
    assert_eq!(
        receipt["actual_workflow_ref"],
        instance.data["workflow_ref"]
    );
    assert_eq!(receipt["result"]["inputs"]["revision"], "merged");
}

#[test]
fn rsi_fixed_modes_use_the_project_choice_without_creating_a_planner() {
    for mode in ["manual", "agent-workflow", "rust"] {
        let t = Trial::with_mode(mode);
        t.assess("platform");
        t.advance("delivering");
        for _ in 0..5 {
            drive_manager(&t.engine);
            if t.read()["data"]["delivery_execution_id"].is_string() {
                break;
            }
        }
        let row = t.read();
        let data = &row["data"];
        let root = data["delivery_execution_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{mode}: {} {}", data["status"], data["reason"]));
        assert!(data["delivery_planning"].is_null());
        assert_eq!(data["delivery_scheduling"]["mode"], mode);
        assert_eq!(
            data["delivery_scheduling"]["selection_ref"],
            data["policy"]["selection_ref"]
        );
        let state = t.engine.store.snapshot().unwrap();
        let instance = state.configuration(root).unwrap();
        assert_eq!(
            instance.data["workflow_ref"],
            data["policy"]["platform"]["delivery_workflow_ref"]
        );
        let driver = state.configuration(&format!("workflow-driver:{root}"));
        if mode == "manual" {
            assert!(driver.is_err());
            assert_eq!(instance.data["steps"][0]["status"], "queued");
        } else {
            assert_eq!(driver.unwrap().data["mode"], mode);
        }
    }
}
