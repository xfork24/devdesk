//! D13 exercises real workflow writes and durable SQLite receipts.
use super::*;
#[path = "feature_intake.rs"]
mod feature_intake;
#[path = "platform_release.rs"]
mod platform_release;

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
#[derive(Default)]
struct ReplyState {
    pending: std::sync::Mutex<Option<(Id, Value)>>,
    malformed_first_receipts: bool,
    ask_during_trial: bool,
}

struct Acknowledgement(String, ReplyState);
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
        let Some(configured) = &r.configured_task else {
            *self.1.pending.lock().unwrap() = Some((r.turn.id.clone(), json!({})));
            return Ok(());
        };
        let task = &configured.task;
        if self.1.malformed_first_receipts
            && task["source"]["step"] == "propose"
            && task["source"]["sequence"] == 1
        {
            *self.1.pending.lock().unwrap() = Some((r.turn.id.clone(), Value::Null));
            return Ok(());
        }
        let feedback = &task["inputs"]["feedback"];
        let outputs = match task["source"]["step"].as_str().unwrap() {
            "propose" if task["inputs"]["request"]["origin"]["structure"].is_object() => {
                let request = &task["inputs"]["request"];
                let structure = &request["origin"]["structure"];
                let mut conclude = structure["document"]["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|s| s["key"] == "conclude")
                    .unwrap()
                    .clone();
                let mut verify = conclude.clone();
                verify.as_object_mut().unwrap().remove("node_id");
                verify["key"] = json!("verify");
                verify["name"] = json!("Verify record");
                verify["task_instructions"] = json!("Verify the intake record");
                conclude["dependencies"] = json!(["verify"]);
                json!({"candidate":{"evidence_digest":structure["evidence_digest"],"expected_behavior":"checked report","impact":"extra verification",
                "change":{"plan_revision_id":request["baseline_ref"],"reason":"Missing verification","operations":[
                  {"type":"upsert_step","step":verify},
                  {"type":"upsert_step","step":conclude},
                  {"type":"bind_input","node_id":conclude["node_id"],"input":"checked","binding":{"type":"source","source":{"step":"verify","port":"receipt"}}}
                ]}}})
            }
            "verify" => json!({"receipt":{"checked":true}}),
            "conclude" => {
                json!({"receipt":{"verified":task["inputs"]["scenario"]["id"]!=0||task["inputs"]["checked"]["checked"]==true}})
            }
            "propose" if task["inputs"]["request"]["skill_body"].is_string() => {
                let request = &task["inputs"]["request"];
                assert!(!request.to_string().contains("holdout"));
                let mut candidate = json!({"baseline_ref":request["baseline_ref"],"diagnosis":"missed ambiguity",
                    "body":"Include the acceptance question for ambiguous requirements.",
                    "expected_behavior":"Ask for the missing scope."});
                if request["baseline_ref"] == "@new" {
                    assert!(
                        r.session
                            .runtime_binding
                            .as_ref()
                            .unwrap()
                            .agent_configuration
                            .as_ref()
                            .unwrap()
                            .context_protocol
                            .is_none()
                    );
                    candidate["classification"] = json!("general");
                    candidate["classification_reason"] =
                        json!("Applies across project requirements");
                    candidate["applies_when"] = json!("Requirements are ambiguous");
                    candidate["observations"] = json!(["exceptional_cases"]);
                }
                json!({"candidate":candidate})
            }
            "assess" => {
                let revised = r.session.agent.starts_with("workflow-improvement-");
                json!({"receipt":{"valid":revised || task["inputs"]["scenario"]["id"] != 0}})
            }
            "propose" if task["inputs"]["request"]["origin"]["assessment"].is_object() => {
                assert_eq!(
                    task["inputs"]["request"]["origin"]["assessment"]["route"],
                    "platform"
                );
                json!({"candidate":{"diagnosis":"new capability","items":[{"title":"Extend capture"}]}})
            }
            "propose" => {
                assert!(!task.to_string().contains("holdout"));
                assert!(
                    task["inputs"]["request"]
                        .get("verification_cases")
                        .is_none()
                );
                let origin = &task["inputs"]["request"]["origin"];
                let retry = origin["trigger"]["kind"] == "workflow_failure"
                    && origin["last_feedback"].is_null();
                json!({"candidate":{"baseline_ref":task["inputs"]["request"]["baseline_ref"],"diagnosis":"broken probe",
                "expected_behavior":"passes original","replacements":[{"path":"/steps/0/executor/arguments/probe/value",
                    "value":if retry {"outside grant"} else if origin["trigger"]["kind"]=="discussion" {"verified-source"} else if origin["trigger"]["step"]=="accept" {"fixture-delivery-object:1"} else {"devdesk-smoke"}}]}})
            }
            "review" => {
                if feedback["candidate"]["change"].is_object() {
                    assert_eq!(feedback["structural_impact"]["added"], json!(["verify"]));
                }
                let mut output = json!({"receipt":{"request_id":self.0,"reason":"all measured outcomes checked","approve":true,
                "candidate_digest":feedback["candidate_digest"],"evidence_digest":feedback["evidence_digest"]}});
                if feedback["candidate"]["classification"] == "general" {
                    output["receipt"]["portable"] = json!(true);
                }
                if self.1.malformed_first_receipts {
                    if task["source"]["sequence"] == 1 {
                        output["receipt"]
                            .as_object_mut()
                            .unwrap()
                            .remove("request_id");
                    } else {
                        assert_eq!(task["source"]["sequence"], 2);
                        assert!(task["supplemental_input"].to_string().contains(&self.0));
                    }
                }
                output
            }
            "acknowledge" => json!({"receipt":{"request_id":self.0,"summary":"Checked receipts"}}),
            _ => panic!("unexpected review task"),
        };
        *self.1.pending.lock().unwrap() = Some((r.turn.id.clone(), outputs));
        Ok(())
    }
    fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
        use ports::ConversationObservation as O;
        let Some((turn, outputs)) = self.1.pending.lock().unwrap().take() else {
            return Ok(vec![]);
        };
        // A real Codex report is keyed by its counter payload. One call must
        // not acquire a second identity merely because it assessed a Skill.
        let events = vec![
            O::Admitted {
                turn: turn.clone(),
                message: None,
                external_turn: Some(format!("fixture-ack-{turn}")),
            },
            O::Consumed {
                turn: turn.clone(),
                message: None,
            },
            O::Message {
                turn: turn.clone(),
                key: format!("answer-{turn}"),
                kind: ConversationEventKind::Assistant,
                mode: MessageMode::Full,
                item: format!("answer-{turn}"),
                content: if outputs.is_null() {
                    r#"{"status":"completed","summary":"first","outputs":{},"summary":"second"}}"#
                        .into()
                } else if self.1.ask_during_trial && outputs["receipt"]["valid"].is_boolean() {
                    json!({"status":"needs_input","input_kind":"human_fact","summary":"Please supply a date","outputs":{}}).to_string()
                } else {
                    json!({"status":"completed","summary":"Received","outputs":outputs}).to_string()
                },
            },
            O::Message {
                turn: turn.clone(),
                key: format!("{turn}:codex:usage:fixture"),
                content: serde_json::from_str::<Value>(include_str!(
                    "../../../../tests/fixtures/protocols/codex-usage.json"
                ))
                .unwrap()["usage"][0]["tokenUsage"]
                    .to_string(),
                kind: ConversationEventKind::Usage,
                mode: MessageMode::Full,
                item: "codex:usage:fixture".into(),
            },
            O::Terminal {
                turn: turn.clone(),
                outcome: ports::ProviderTerminal::Completed,
                reason: "ack".into(),
                quiescent: true,
            },
        ];
        Ok(events)
    }
}

#[path = "approval_fixture.rs"]
mod approval_fixture;
use approval_fixture::{approval_cases, approval_flows, broken_handoff};

#[test]
fn d13_actual_adoption_preserves_the_deciding_grant_through_restart_and_archive() {
    adoption_history(None, None, false);
}
#[test]
fn t05_structural_adoption_measures_the_extra_worker_and_uses_the_revised_graph() {
    adoption_history(None, None, true);
}
#[test]
fn t01_named_adoption_returns_to_its_exact_grant_after_archive() {
    adoption_history(Some("review"), Some(34), false);
}

#[test]
fn t08_exhausted_non_billable_trial_stops_after_its_first_real_turn() {
    adoption_history(None, Some(1), false);
}

#[test]
fn a_canary_that_regresses_in_use_returns_the_selection_and_still_reports_the_failure() {
    adoption_history(Some("canary"), None, false);
}

/// The first real use of an adopted canary misses its check.
fn regressed_canary(dir: &std::path::Path, e: &Engine, project: &str, key: &str, baseline: &str) {
    let read = || {
        e.query(
            "query.workflow_improvement",
            &json!({"project_id":project,"id":key}),
            0,
        )
        .unwrap()
    };
    let drive_until = |done: &dyn Fn(&Value) -> bool| {
        for _ in 0..260 {
            let row = read();
            if done(&row["data"]) {
                return row;
            }
            assert_ne!(
                row["data"]["status"], "blocked",
                "{}",
                row["data"]["reason"]
            );
            drive_manager(e);
        }
        panic!("the canary did not advance: {}", read()["data"]["status"]);
    };
    let adopted = drive_until(&|data| data["adoption"]["selection_id"].is_string());
    assert_eq!(adopted["data"]["status"], "using");
    let mut data = adopted["data"].clone();
    data["policy"]["verification_cases"][0]["checks"][0]["equals"] = json!("regressed");
    rusqlite::Connection::open(dir.join("project.sqlite3"))
        .unwrap()
        .execute(
            "UPDATE governance_records SET data=json_set(data,'$.policy',json(?2)) WHERE id=?1",
            [key, &data["policy"].to_string()],
        )
        .unwrap();

    let used = drive_until(&|data| data["use_receipt"].is_object());
    assert_eq!(used["data"]["status"], "notifying");
    assert_eq!(used["data"]["outcome"], "adopted_use_failed");
    assert_eq!(used["data"]["use_receipt"]["passed"], false);
    assert_eq!(used["rollback"]["to_ref"], baseline);
    assert_eq!(
        used["data"]["policy_revision"],
        used["rollback"]["policy_revision"]
    );
    let state = e.store.snapshot().unwrap();
    let restored = state
        .configuration(used["rollback"]["selection_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(restored.data["workflow_ref"], baseline);

    let told = drive_until(&|data| data["status"] == "finished");
    assert!(told["data"]["feedback_output"].is_object());
    assert_eq!(told["data"]["outcome"], "adopted_use_failed");
}

fn adoption_history(named: Option<&str>, runs: Option<usize>, structural: bool) {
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
    let role = "builtin-devdesk-role-administrator:2";
    let proposer = cmd(
        &e,
        "agent.create",
        None,
        json!({"name":"Improver","role_ref":role,
        "capability_ref":crate::runtime::kernel_shipped("builtin-capability-agent-improvement"),"data":{}}),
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
    let (mut doc, path) = broken_handoff(&e);
    let mut strict = doc["steps"][0].clone();
    strict["key"] = json!("strict");
    strict["dependencies"] = json!(["capture"]);
    strict.as_object_mut().unwrap().remove("node_id");
    strict["condition"] = json!({"op":"equals","source":{"step":"$input","port":"scenario","pointer":"/id"},"value":"after-rollback"});
    strict["outputs"]["receipt"]["delivery_ref"] =
        json!("builtin-devdesk-delivery-workflow-smoke:1");
    strict["executor"]["arguments"] = json!({"probe":{"type":"source","source":{"step":"capture","port":"receipt","pointer":"/inputs/probe"}}});
    doc["steps"].as_array_mut().unwrap().push(strict);
    if structural {
        let stage = doc["steps"][0]["stage"].clone();
        doc["steps"].as_array_mut().unwrap().push(json!({
            "key":"conclude","stage":stage,"name":"Report",
            "task_instructions":"Report on the record",
            "harness_permission_ref":"builtin-permission-harness-read-only:2",
            "sandbox_permission_ref":"builtin-permission-sandbox-read-only:1",
            "inputs":{"scenario":{"type":"source","source":{"step":"$input","port":"scenario"}}},
            "outputs":{"receipt":{"delivery_ref":"fixture-delivery-object:1"}},
            "executor":{"type":"agent","role_ref":role}
        }));
    }
    let baseline = publish("Wrong probe", doc);
    let (proposal, feedback, mut rule) = approval_flows(&e, role);
    let mut cases = approval_cases();
    if structural {
        rule["max_tokens"] = json!(10000000);
        for case in &mut cases {
            case["checks"] =
                json!([{"step":"conclude","port":"receipt","pointer":"/verified","equals":true}]);
        }
    }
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
    if structural {
        settings.as_object_mut().unwrap().remove("editable_fields");
        settings["failure_step"] = json!("conclude");
        settings["structure"] = json!({"editable_steps":["conclude"],"max_added_steps":1});
    }
    if let Some(count) = runs {
        settings["budget"] = json!({"kind":"non_billable_trial","max_runs":count,"max_turns":3});
    }
    let deadline = 4_200_000_000_000_u64;
    let mut selector = json!({"project_id":project});
    let mut other = settings.clone();
    other["enabled"] = json!(false);
    if let Some(name) = named {
        settings["policy_id"] = json!(name);
        if name == "canary" {
            settings["adoption_mode"] = json!("canary");
        }
        settings["matching"] = json!({"expires_at":deadline});
        selector["policy_id"] = json!(name);
        configure(&e, other.clone(), 0).unwrap();
    }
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
    // A review step without explicit permission profiles inherits the project's full access.
    let mut inherited = e
        .store
        .snapshot()
        .unwrap()
        .configuration(rule["review_workflow_ref"].as_str().unwrap())
        .unwrap()
        .data
        .clone();
    let review = inherited["steps"][0].as_object_mut().unwrap();
    review.remove("harness_permission_ref");
    review.remove("sandbox_permission_ref");
    let mut unsafe_policy = settings.clone();
    unsafe_policy["evaluation"]["review_workflow_ref"] =
        json!(publish("Writable review", inherited));
    let denied = configure(&e, unsafe_policy, 0).unwrap_err();
    assert!(denied.message.contains("只读运行权限"), "{denied:?}");
    let grant = configure(&e, settings.clone(), 0).unwrap();
    let policy = e.query("query.workflow_improvement", &selector, 0).unwrap();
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
    if named == Some("canary") {
        return regressed_canary(dir.path(), &e, &project, &key, &baseline);
    }
    let interrupt = named == Some("restart");
    if interrupt {
        drop(e);
        for phase in ["review", "adopt", "use"] {
            adoption_restart::stop(dir.path(), &key, phase);
            let current = read(&reopen());
            let row = &current["data"];
            assert_eq!(row["reserved_turns"], if phase == "review" { 1 } else { 2 });
            assert_eq!(
                row["allocations"].as_array().unwrap().len(),
                if phase == "use" { 33 } else { 32 }
            );
            assert_eq!(
                row["adoption"]["selection_id"].is_string(),
                phase != "review"
            );
            assert_eq!(row["use_execution_id"].is_string(), phase == "use");
        }
        e = reopen();
    }
    for _ in 0..(if structural { 600 } else { 260 }) {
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
    if runs == Some(1) {
        assert_eq!(
            facts["reason_code"], "budget_exhausted",
            "{}",
            facts["reason"]
        );
        assert_eq!(facts["reserved_turns"], 1, "{}", facts["allocations"]);
        let entries = facts["allocations"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["state"], "settled", "{}", facts["allocations"]);
        assert_eq!(entries[0]["usage"]["unknown_cost_turns"], 1);
        assert!(entries[0]["cost_micros_by_currency"].is_null());
        drop(e);
        let e = Engine::new(
            Arc::new(SqliteStore::open_fixture(dir.path()).unwrap()),
            Arc::new(FileArtifacts::new(dir.path().into())),
            runtime::adapters(),
        );
        e.evaluate_workflows().unwrap();
        assert_eq!(read(&e), current);
        return;
    }
    assert!(
        facts["adoption"]["selection_id"].is_string(),
        "status={} reason={} outcome={} last={} proof={}",
        facts["status"],
        facts["reason"],
        facts["outcome"],
        facts["last_feedback"],
        facts["allocations"]
            .as_array()
            .and_then(|v| v.last())
            .unwrap_or(&Value::Null)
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
    if structural {
        assert!(facts["evaluation_report"]["tokens"].as_u64().unwrap() > 0);
        assert_eq!(
            facts["adoption"]["impact_digest"],
            configuration_hash(&facts["structural_impact"])
        );
    } else {
        assert_eq!(facts["evaluation_report"]["tokens"], 0);
    }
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
        rule["reviewer_ref"]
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
    assert_eq!(
        facts["adoption"]["approval_digest"],
        configuration_hash(&facts["independent_review"])
    );
    assert_eq!(
        facts["adoption_preview"]["approval_digest"],
        facts["adoption"]["approval_digest"]
    );
    assert_eq!(
        facts["adoption_preview"]["evaluation_digest"],
        facts["adoption"]["verification_digest"]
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
    if structural {
        assert_eq!(
            facts["structural_impact"]["document_digest"],
            candidate_digest
        );
        assert_eq!(facts["use_receipt"]["passed"], true);
        return;
    }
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
    let e = reopen();
    assert_eq!(read(&e), current);
    if interrupt {
        drop(e);
        adoption_restart::stop(dir.path(), &key, "ack");
    } else {
        for _ in 0..20 {
            drive_manager(&e);
            let status = read(&e)["data"]["status"].clone();
            if status == "finished" || status == "blocked" {
                break;
            }
        }
        drop(e);
    }
    let e = reopen();
    let terminal = read(&e);
    assert_eq!(terminal["data"]["status"], "finished", "{terminal}");
    let entries = terminal["data"]["allocations"].as_array().unwrap();
    assert_eq!(entries.len(), 34);
    assert_eq!(terminal["data"]["reserved_turns"], 3);
    assert_eq!(terminal["data"]["allocation_scope"]["request_id"], key);
    assert_eq!(terminal["data"]["allocation_scope"]["project_id"], project);
    assert_eq!(entries[0]["peak_turns"], 1);
    assert_eq!(entries[0]["usage"]["unknown_cost_turns"], 1);
    assert!(entries[0]["cost_micros_by_currency"].is_null());
    let state = e.store.snapshot().unwrap();
    let mut roots = BTreeSet::new();
    for entry in entries {
        for turn in entry["turns"].as_array().unwrap() {
            let opening = state
                .governance
                .iter()
                .find(|row| row.r#type == "conversation_open_intent" && *turn == row.definition_id)
                .unwrap();
            assert_eq!(opening.data["admission"]["improvement"], true);
        }
        let root = entry["root_instance_id"].as_str().unwrap();
        assert!(roots.insert(root));
        assert_eq!(entry["state"], "settled", "{entry}");
        let ledger = e
            .query(
                "query.sessions",
                &json!({"view":"usage","project_id":project,"root_instance_id":root,"limit":100}),
                1,
            )
            .unwrap();
        assert_eq!(entry["usage"], ledger["scope_totals"]);
        assert_eq!(
            entry["cost_micros_by_currency"],
            ledger["cost_micros_by_currency"]
        );
        assert_eq!(
            entry["turns"].as_array().unwrap().len(),
            ledger["turns"].as_array().unwrap().len()
        );
    }
    assert_eq!(
        terminal["data"]["feedback_output"]["agent_revision_id"],
        proposer["id"]
    );
    if interrupt {
        drop(e);
        adoption_restart::stop(dir.path(), &key, "pack");
    } else {
        e.store.maintain_terminal_history().unwrap();
        drop(e);
    }
    assert!(pack.exists());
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
    if named.is_some() {
        // The default grant changes after archival. It cannot replace this request's authority.
        configure(&e, other, 1).unwrap();
        with_application_environment(Arc::new(improvement_matching::Clock(deadline)), || {
            assert!(preview(&e, "rollback_preview").is_err());
        });
    }
    let regression = interrupt.then(|| adoption_restart::legacy_contract(&e, &project, &candidate));
    if let Some((_, token)) = &regression {
        assert_eq!(token, "devdesk-smoke");
        assert_ne!(token, "broken");
    }
    let stale = preview(&e, "rollback_preview").unwrap();
    let expected_policy = named.unwrap_or(DEFAULT_IMPROVEMENT_POLICY);
    assert_eq!(facts["adoption"]["policy_id"], expected_policy);
    assert_eq!(facts["adoption_preview"]["policy_id"], expected_policy);
    assert_eq!(stale["policy_id"], expected_policy);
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
    let defaults = e.configuration_defaults(Some(&project)).unwrap();
    let (other, agent) = defaults["role_agent_bindings"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(key, _)| key.as_str() != role)
        .unwrap();
    edited["role_agent_bindings"][other] = agent.clone();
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
    assert_eq!(receipt["policy_id"], expected_policy);
    if named.is_some() {
        let default = e
            .query(
                "query.workflow_improvement",
                &json!({"project_id":project}),
                0,
            )
            .unwrap();
        assert_eq!(default["revision"], 2);
        assert_eq!(default["data"]["enabled"], false);
    }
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
    assert_eq!(restored.data["role_agent_bindings"][other], *agent);
    let policy = e.query("query.workflow_improvement", &selector, 0).unwrap();
    assert_eq!(policy["data"]["selection_ref"], restored.id);
    assert_eq!(policy["data"]["baseline_ref"], baseline);
    if let Some((output, token)) = regression {
        let (new_output, repaired) = adoption_restart::legacy_contract(&e, &project, &baseline);
        assert_ne!(new_output, output);
        assert_eq!(repaired, "broken");
        assert_eq!(
            e.store
                .snapshot()
                .unwrap()
                .configuration(&output)
                .unwrap()
                .data["value"]["inputs"]["probe"],
            token
        );
    }
    let execution = cmd(
        &e,
        "workflow.start",
        Some(&project),
        json!({"inputs":{"scenario":{"id":"after-rollback"}}}),
    )
    .unwrap();
    // The old revision deliberately sent "broken". Require its original
    // structural rejection instead of accepting a mere configuration change.
    let run = execution["id"].as_str().unwrap();
    for _ in 0..8 {
        drive_manager(&e);
        if runtime(&e, run)["runtime"]["status"] == "failed" {
            break;
        }
    }
    let actual = runtime(&e, run);
    let failed = &actual["runtime"];
    assert_eq!(failed["workflow_ref"], baseline);
    assert_eq!(failed["status"], "failed");
    assert_eq!(
        failed["plan"]["document"]["steps"][0]["executor"]["arguments"]["probe"]["value"],
        "broken"
    );
    assert_eq!(failed["steps"][0]["step"], "capture");
    assert_eq!(failed["steps"][0]["status"], "completed");
    let step = &failed["steps"][1];
    assert_eq!(step["step"], "strict");
    assert_eq!(step["failure"]["kind"], "business");
    assert_eq!(step["failure"]["effect"], "applied");
    assert!(
        step["failure"]["message"]
            .as_str()
            .unwrap()
            .contains("/inputs/probe")
    );
    settings["baseline_ref"] = json!(baseline);
    for index in [1, 2] {
        settings["verification_cases"][index]["inputs"]["scenario"]["id"] = json!(100 + index);
    }
    assert!(configure(&e, settings, policy["revision"].as_u64().unwrap()).is_ok());
}

// V02 starts at prepared observations to isolate the two Standard roots. D13
// above produces the same shape from real paired execution and sealed review.
fn paired_receipts(request: &mut ConfigurationRecord) {
    let data = &mut request.data;
    let policy = &data["policy"];
    let plan: EvaluationPlan = serde_json::from_value(policy["evaluation"].clone()).unwrap();
    let cases: Vec<ImprovementVerificationCase> =
        serde_json::from_value(policy["verification_cases"].clone()).unwrap();
    let asset = if policy["skill"].is_object() {
        "skill_ref"
    } else {
        "workflow_ref"
    };
    let subjects = [
        policy["skill"]["skill_ref"]
            .as_str()
            .unwrap_or_else(|| policy["baseline_ref"].as_str().unwrap()),
        data["candidate_ref"].as_str().unwrap(),
    ];
    let mut samples = [Vec::new(), Vec::new()];
    for ordinal in 0..cases.len() * plan.repetitions * 2 {
        let (index, baseline) = plan.slot(ordinal);
        let case = &cases[index];
        let side = usize::from(!baseline);
        samples[side].push(EvaluationSample {
            ordinal,
            case: case.key.clone(),
            subject: subjects[side].to_owned(),
            run_id: id(),
            task_digest: configuration_hash(case),
            inputs_digest: configuration_hash(&case.inputs),
            environment_digest: configuration_hash(&policy["selection_ref"]),
            passed: !baseline || index != 0,
            elapsed_ms: 1,
            interventions: 0,
            tokens: Some(0),
            cost_micros: None,
        });
    }
    let report = plan
        .compare(&cases, subjects, [&samples[0], &samples[1]])
        .unwrap();
    assert_eq!(report.decision, EvaluationDecision::Eligible);
    for (rows, name) in samples
        .iter()
        .zip(["baseline_verification", "verification"])
    {
        data[name]=json!(rows.iter().map(|m|json!({"case":m.case,asset:m.subject,"run_id":m.run_id,"passed":m.passed,"measurement":m})).collect::<Vec<_>>());
    }
    data["evaluation_report"] = json!(report);
    data["proposal_output"] = json!({"agent_revision_id":data["policy"]["proposer_ref"],"session_id":id(),"turn_id":id(),"model_identity":{"family":"first","model":"first"}});
    let digest = configuration_hash(&json!([
        request.id,
        data["candidate_ref"],
        data["candidate_digest"],
        data["proposal_output"],
        data["verification_digest"],
        data["baseline_verification"],
        data["verification"],
        report
    ]));
    let approval = json!({"approve":true,"request_id":request.id,"candidate_digest":data["candidate_digest"],"evidence_digest":digest,"reason":"V02 fixed measurements"});
    data["independent_review"] = json!({"run_id":id(),"output":{"agent_revision_id":plan.reviewer_ref,"read_only":true,"digest":configuration_hash(&approval),
    "session_id":id(),"turn_id":id(),"model_identity":{"family":"second","model":"second"}},"receipt":approval});
    request.content_hash = content_digest(&request.refs, data);
}

// V02 isolates adoption from the evaluator. The two candidate source revisions
// and evaluation receipts below are fixtures, not an Agent or live model run.
#[test]
fn v02_replace_task_then_feature_across_both_project_roots() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let project = cmd(
        &e,
        "project.create",
        None,
        json!({"title":"Project adoption"}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let principal = InvocationContext::project_principal(
        "owner".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 1,
        },
    )
    .unwrap();
    let defaults = e.configuration_defaults(Some(&project)).unwrap();
    let base = defaults["standard_ref"].as_str().unwrap();
    let feature = defaults["workflow_ref"].as_str().unwrap();
    let task = defaults["task_workflow_ref"].as_str().unwrap();
    let initial=cmd(&e,"project.configuration.update",Some(&project),json!({
        "standard_ref":base,"role_agent_bindings":defaults["role_agent_bindings"],
        "harness_permission_ref":defaults["harness_permission_ref"],"sandbox_permission_ref":defaults["sandbox_permission_ref"],
        "orchestration":{"mode":"manual"},"test_configuration":runtime::fixture_test_configuration()
    })).unwrap();
    let binding = DomainWorkflowBinding {
        digest: "fixture-digest".into(),
        owner_type: "software-development.feature:1".into(),
        input: "feature".into(),
        outputs: Default::default(),
    };
    let new_work = || {
        let work = id();
        e.write_domain_entity(&binding.digest,&Default::default(),&Command{
            command_id:id(),target:Some(work.clone()),expected_revision:Some(0),
            payload:json!({"type_ref":binding.owner_type,"data":{"title":"Frozen","initial_requirement":"冻结"},"relations":{}})
        },&InvocationContext::human(Some(project.clone()))).unwrap();
        work
    };
    let launch = |work: &str, selection: &Value| {
        let start = e
            .query(
                "query.work_configuration",
                &json!({"owner_id":work,"project_id":project,"view":"start"}),
                1,
            )
            .unwrap();
        assert_eq!(start["configuration"]["id"], selection["id"]);
        let version = e
            .store
            .snapshot()
            .unwrap()
            .configuration(&domain_entity_key(&project, work))
            .unwrap()
            .revision;
        e.start_domain_workflow(&Command{command_id:id(),target:Some(work.into()),expected_revision:Some(version),
            payload:json!({"work_configuration_ref":selection["id"],"workflow_ref":selection["data"]["workflow_ref"],
                "orchestration":selection["data"]["orchestration"]})},&binding).unwrap();
        let run = e
            .store
            .snapshot()
            .unwrap()
            .governance
            .into_iter()
            .find(|r| r.r#type == "workflow_instance" && r.data["owner_id"] == work)
            .unwrap();
        assert_eq!(
            run.data["inputs"]["test_configuration"],
            runtime::fixture_test_configuration()
        );
        run
    };
    let frozen = launch(&new_work(), &initial);
    let pending = new_work();
    let overridden = new_work();
    let fixed=e.execute("work.configuration.update",Command{
        command_id:id(),target:Some(overridden.clone()),expected_revision:Some(1),
        payload:json!({"standard_ref":base,"workflow_ref":feature,"role_agent_bindings":defaults["role_agent_bindings"],
        "extension_configurations":initial["data"]["extension_configurations"],
        "harness_permission_ref":defaults["harness_permission_ref"],"sandbox_permission_ref":defaults["sandbox_permission_ref"]})
    }).unwrap();
    let role = "builtin-devdesk-role-administrator:2";
    let proposer = cmd(
        &e,
        "agent.create",
        None,
        json!({"name":"Improver","role_ref":role,
        "capability_ref":crate::runtime::kernel_shipped("builtin-capability-agent-improvement"),"data":{}}),
    )
    .unwrap();
    let (proposal, feedback, rule) = approval_flows(&e, role);
    let original = e.store.snapshot().unwrap();
    let mut selection = initial.clone();
    let mut task_revision = String::new();
    let mut feature_request = String::new();
    let mut after_task = Value::Null;
    fn operation<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
        if value["key"] == key && value.get("executor").is_some() {
            return Some(value);
        }
        match value {
            Value::Object(fields) => fields.values().find_map(|value| operation(value, key)),
            Value::Array(values) => values.iter().find_map(|value| operation(value, key)),
            _ => None,
        }
    }
    fn operation_mut<'a>(value: &'a mut Value, key: &str) -> Option<&'a mut Value> {
        if value.get("key").and_then(Value::as_str) == Some(key) && value.get("executor").is_some()
        {
            return Some(value);
        }
        match value {
            Value::Object(fields) => fields
                .values_mut()
                .find_map(|value| operation_mut(value, key)),
            Value::Array(values) => values
                .iter_mut()
                .find_map(|value| operation_mut(value, key)),
            _ => None,
        }
    }
    fn operation_path(value: &Value, key: &str) -> Option<String> {
        if value["key"] == key && value.get("executor").is_some() {
            return Some(String::new());
        }
        match value {
            Value::Object(fields) => fields.iter().find_map(|(field, value)| {
                operation_path(value, key).map(|path| format!("/{field}{path}"))
            }),
            Value::Array(values) => values.iter().enumerate().find_map(|(index, value)| {
                operation_path(value, key).map(|path| format!("/{index}{path}"))
            }),
            _ => None,
        }
    }
    let implementation = |run: &ConfigurationRecord| {
        operation(&run.data["plan"]["document"], "implementation")
            .unwrap()
            .clone()
    };
    for root in [task, feature] {
        let mut workflow: WorkflowDefinition =
            original.configuration(root).unwrap().decode().unwrap();
        workflow.assign_node_ids(root);
        let mut body = json!(workflow);
        if root == feature {
            operation_mut(&mut body, "implementation").unwrap()["executor"]["workflow_ref"] =
                json!(task_revision);
        }
        let checkpoint_key = if root == task {
            "tests_snapshot"
        } else {
            "workspace"
        };
        let field = format!(
            "{}/executor/arguments/include_diff/value",
            operation_path(&body, checkpoint_key).unwrap()
        );
        let checkpoint = operation_mut(&mut body, checkpoint_key).unwrap();
        assert_eq!(
            checkpoint["executor"]["arguments"]["include_diff"]["value"],
            true
        );
        checkpoint["executor"]["arguments"]["include_diff"]["value"] = json!(false);
        let revision = SourceDefinition {
            r#type: "workflow".into(),
            identity: format!("candidate-{}", id()),
            revision: 1,
            name: "Check".into(),
            scope: Scope::project(&project),
            refs: Default::default(),
            data: body,
        }
        .into_record()
        .unwrap();
        let baseline = if root == task {
            json!(task)
        } else {
            selection["data"]["workflow_ref"].clone()
        };
        let read = |id: Option<&str>| {
            let mut params = json!({"project_id":project});
            if let Some(id) = id {
                params["id"] = json!(id);
            }
            e.query("query.workflow_improvement", &params, 0).unwrap()
        };
        let cases = approval_cases();
        e.store
            .seed_fixture_state(None, &mut |s| {
                s.governance.push(revision.clone());
                Ok(Value::Null)
            })
            .unwrap();
        let stage = |tamper: bool| {
            let policy=e.execute_in_context("workflow.improvement.configure",Command{
            command_id:id(),target:Some(project.clone()),expected_revision:read(None)["revision"].as_u64(),
            payload:json!({"enabled":true,"baseline_ref":baseline,"proposer_ref":proposer["id"],
                "proposal_workflow_ref":proposal,"feedback_workflow_ref":feedback,"evaluation":rule,
                "required_skill_refs":["builtin-skill-agent-improvement:1"],"failure_code":"fixture","failure_step":checkpoint_key,
                "verification_cases":cases,"editable_fields":{(field.as_str()):[false]},"max_attempts":1}),
        },&principal).unwrap();
            let key = format!("workflow_improvement_request:{}", id());
            let mut request = extension_runtime::record(
                "workflow_improvement_request",
                project.clone(),
                Scope::project(&project),
                "test".into(),
                1,
                None,
                json!({"policy_id":policy["policy_id"],"policy_ref":read(None)["id"],"policy_revision":policy["revision"],
            "policy":policy["policy"],"asset":"workflow","status":"verifying","attempt":1,"rounds":[],
            "candidate_ref":revision.id,"candidate_digest":configuration_hash(&revision.data),
            "verification_digest":configuration_hash(&json!({"cases":cases,"evaluation":rule}))}),
                false,
            );
            request.id = key.clone();
            paired_receipts(&mut request);
            if tamper {
                request.data["independent_review"]["output"]["session_id"] =
                    request.data["proposal_output"]["session_id"].clone();
                request.content_hash = content_digest(&request.refs, &request.data);
            }
            e.store
                .seed_fixture_state(None, &mut |s| {
                    s.governance.push(request.clone());
                    Ok(Value::Null)
                })
                .unwrap();
            e.evaluate_workflows().unwrap();
            (key, request)
        };
        if root == task {
            let (forged, _) = stage(true);
            let denied = read(Some(&forged));
            assert_eq!(denied["data"]["reason_code"], "invalid_evidence");
            assert!(denied["data"]["adoption_preview"].is_null());
            assert!(denied["data"]["adoption"].is_null());
            for cause in ["selection_changed", "policy_changed"] {
                let (key, _) = stage(false);
                assert!(read(Some(&key))["data"]["adoption_preview"].is_object());
                if cause == "selection_changed" {
                    let mut edit = selection["data"].clone();
                    edit["manager_turn_timeout_minutes"] = json!(37);
                    selection =
                        cmd(&e, "project.configuration.update", Some(&project), edit).unwrap();
                } else {
                    let latest = read(None);
                    let mut stop = latest["data"].clone();
                    stop.as_object_mut().unwrap().remove("delegation");
                    stop["enabled"] = json!(false);
                    e.execute_in_context(
                        "workflow.improvement.configure",
                        Command {
                            command_id: id(),
                            target: Some(project.clone()),
                            expected_revision: latest["revision"].as_u64(),
                            payload: stop,
                        },
                        &principal,
                    )
                    .unwrap();
                }
                e.evaluate_workflows().unwrap();
                let rejected = read(Some(&key));
                assert_eq!(
                    rejected["data"]["reason_code"], cause,
                    "{}",
                    rejected["data"]["reason"]
                );
                assert!(rejected["data"]["adoption"].is_null());
                assert_eq!(read(None)["data"]["baseline_ref"], task);
            }
        }
        let (key, mut competitor) = stage(false);
        // T07. An editor changes a role outside the closure after preview. The
        // next tick may refresh the preview, but cannot adopt the stale one.
        if root == task {
            let old_preview = read(Some(&key))["data"]["adoption_preview"].clone();
            let mut edit = selection["data"].clone();
            edit["role_agent_bindings"][role] = proposer["id"].clone();
            selection = cmd(&e, "project.configuration.update", Some(&project), edit).unwrap();
            assert_ne!(selection["id"], old_preview["selection_id"]);
            e.evaluate_workflows().unwrap();
            let fresh = read(Some(&key));
            assert!(fresh["data"]["adoption"].is_null());
            assert_ne!(
                old_preview["preview_digest"],
                fresh["data"]["adoption_preview"]["preview_digest"]
            );
            assert_eq!(
                read(None)["data"]["selection_ref"],
                old_preview["selection_id"]
            );
        }
        let staged = read(Some(&key));
        assert!(
            staged["data"]["adoption_preview"].is_object(),
            "{}",
            staged["data"]["reason"]
        );
        assert!(staged["data"]["adoption"].is_null());
        let plan = &staged["data"]["adoption_preview"];
        assert_eq!(plan["selection_id"], selection["id"]);
        assert_eq!(plan["permission_changes"], json!([]));
        assert_eq!(plan["roots_after"].as_array().unwrap().len(), 2);
        assert!(
            plan["roots_after"]
                .as_array()
                .unwrap()
                .contains(&json!(revision.id))
        );
        if root == task {
            // Interrupt the transaction at the storage boundary. Retry by
            // reopening the prepared work through a separate Engine.
            struct Interrupted {
                inner: Arc<dyn ProjectStore>,
                hit: std::sync::atomic::AtomicBool,
            }
            delegate_aux_store_ports!(Interrupted);
            impl ResourceCommitStore for Interrupted {
                fn root(&self) -> String {
                    self.inner.root()
                }
                fn snapshot(&self) -> Result<ProjectState> {
                    self.inner.snapshot()
                }
                delegated_resource_commit_store!();
                fn submit_changes(
                    &self,
                    p: &concurrency::PreparedChangeSet,
                ) -> Result<concurrency::CommitOutcome> {
                    if p.changes
                        .iter()
                        .any(|c| c.resource.id.starts_with("project_improvement_adoption:"))
                    {
                        self.hit.store(true, std::sync::atomic::Ordering::SeqCst);
                        return Err(err("storage_busy", "injected adoption interruption"));
                    }
                    self.inner.submit_changes(p)
                }
            }
            let store = Arc::new(Interrupted {
                inner: e.store.clone(),
                hit: false.into(),
            });
            let crash = Engine::new(
                store.clone(),
                Arc::new(FileArtifacts::new(dir.path().into())),
                runtime::adapters(),
            )
            .with_tool_executor(Arc::new(NativeTools::new(dir.path()).unwrap()));
            crash.evaluate_workflows().unwrap();
            assert!(store.hit.load(std::sync::atomic::Ordering::SeqCst));
            assert_eq!(read(Some(&key)), staged);
            assert_ne!(read(None)["data"]["selection_ref"], selection["id"]);
            assert_eq!(
                e.store
                    .snapshot()
                    .unwrap()
                    .governance
                    .iter()
                    .filter(|r| r.r#type == "project_configuration")
                    .max_by_key(|r| r.version)
                    .unwrap()
                    .id,
                selection["id"].as_str().unwrap()
            );
            competitor.id = format!("workflow_improvement_request:z{}", id());
            paired_receipts(&mut competitor);
            e.store
                .seed_fixture_state(None, &mut |s| {
                    s.governance.push(competitor.clone());
                    Ok(Value::Null)
                })
                .unwrap();
        }
        let updated = if root == task {
            for _ in 0..4 {
                e.evaluate_workflows().unwrap();
            }
            let both = [read(Some(&key)), read(Some(&competitor.id))];
            let summary = both
                .iter()
                .map(|q| {
                    json!([
                        q["data"]["status"],
                        q["data"]["reason"],
                        q["data"]["reason_code"]
                    ])
                })
                .collect::<Vec<_>>();
            assert_eq!(
                both.iter()
                    .filter(|r| r["data"]["adoption"]["selection_id"].is_string())
                    .count(),
                1,
                "{summary:?}"
            );
            assert_eq!(
                both.iter()
                    .filter(|r| r["data"]["reason_code"] == "policy_changed")
                    .count(),
                1,
                "{summary:?}"
            );
            both.into_iter()
                .find(|r| r["data"]["adoption"]["selection_id"].is_string())
                .unwrap()
        } else {
            e.evaluate_workflows().unwrap();
            read(Some(&key))
        };
        let adopted = &updated["data"]["adoption"];
        assert_eq!(
            adopted["workflow_ref"], revision.id,
            "{}",
            updated["data"]["reason"]
        );
        let state = e.store.snapshot().unwrap();
        let before_commit = selection;
        selection = json!(
            state
                .configuration(adopted["selection_id"].as_str().unwrap())
                .unwrap()
        );
        assert_eq!(
            selection["data"]["role_agent_bindings"][role],
            proposer["id"]
        );
        assert_eq!(selection["data"]["workflow_ref"], plan["entry_after"]);
        for field in [
            "role_agent_bindings",
            "role_runtime_bindings",
            "harness_permission_ref",
            "sandbox_permission_ref",
            "sandbox_ref",
            "orchestration",
            "standard_ref",
        ] {
            assert_eq!(
                selection["data"][field], before_commit["data"][field],
                "{field}"
            );
        }
        let rewrites = &selection["data"]["standard_provenance"]["source_rewrites"];
        if root == task {
            task_revision = revision.id.clone();
            after_task = selection.clone();
            assert_ne!(rewrites[feature], feature);
        } else {
            feature_request = key;
            assert_eq!(rewrites[feature], revision.id);
        }
        assert_eq!(rewrites[task], task_revision);
        assert_eq!(
            state.configuration(&frozen.id).unwrap().data["workflow_ref"],
            feature
        );
        assert_eq!(
            state.configuration(base).unwrap(),
            original.configuration(base).unwrap()
        );
        let active = launch(&new_work(), &selection);
        assert_eq!(
            implementation(&active)["executor"]["workflow_ref"],
            task_revision
        );
        assert_eq!(
            implementation(&active)["node_id"],
            implementation(&frozen)["node_id"]
        );
    }
    let kept = launch(&overridden, &fixed);
    assert_eq!(kept.data["workflow_ref"], feature);
    let latest = launch(&pending, &selection);
    assert_eq!(
        latest.data["workflow_ref"],
        selection["data"]["workflow_ref"]
    );
    let plan = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project,"id":feature_request,"view":"rollback_preview"}),
            0,
        )
        .unwrap();
    let reverted = e
        .execute_in_context(
            "workflow.improvement.rollback",
            Command {
                command_id: id(),
                target: Some(feature_request),
                expected_revision: plan["policy_revision"].as_u64(),
                payload: json!({"preview_digest":plan["preview_digest"]}),
            },
            &principal,
        )
        .unwrap();
    let actual = json!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(reverted["selection_id"].as_str().unwrap())
            .unwrap()
    );
    assert_eq!(actual["data"], after_task["data"]);
    let restored = launch(&new_work(), &actual);
    assert_eq!(
        restored.data["workflow_ref"],
        after_task["data"]["workflow_ref"]
    );
    assert_eq!(
        implementation(&restored)["executor"]["workflow_ref"],
        task_revision
    );
}

#[path = "adoption_restart.rs"]
mod adoption_restart;

// Role-only contract. The discussion request and Harness responses are controlled inputs.
// All 30 runs, publication, project configuration, ordinary use and rollback go through SQLite.
fn seed_skill_discussion(e: &Engine, project: &str, key: &str, grant: &Value) {
    let policy = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project}),
            0,
        )
        .unwrap();
    let mut request = extension_runtime::record(
        "workflow_improvement_request",
        project.into(),
        Scope::project(project),
        "Skill".into(),
        1,
        None,
        json!({"policy_id":policy["policy_id"],"policy_ref":policy["id"],"asset":"skill",
            "verification_digest":configuration_hash(&json!({"cases":grant["policy"]["verification_cases"],"evaluation":grant["policy"]["evaluation"]})),
            "origin":{"kind":"discussion"},"policy":grant["policy"],"policy_revision":grant["revision"],"status":"pending",
            "attempt":1,"rounds":[]}),
        false,
    );
    request.id = key.into();
    e.store
        .seed_fixture_state(None, &mut |state| {
            state.governance.push(request.clone());
            Ok(Value::Null)
        })
        .unwrap();
}

#[test]
fn v06_separate_proposer_and_daily_role_keep_runtime_and_wait_for_real_use() {
    method_cycle(false, false);
}

#[test]
fn rsi_personal_first_method_requires_exact_operator_decision_and_rolls_back() {
    method_cycle(true, false);
}

#[test]
fn rsi_measured_case_cannot_wait_for_additional_human_input() {
    method_cycle(true, true);
}

fn method_cycle(personal: bool, ask_during_trial: bool) {
    let dir = tempfile::tempdir().unwrap();
    let global = Arc::new(devdesk_adapters::GlobalStore::open(dir.path()).unwrap());
    let role = "software-development.role-analyst:2";
    let analyst = &json!(crate::runtime::shipped(
        "software-development.agent-glm-analyst"
    ));
    let analyst = if personal {
        let e = Engine::new(
            global.clone(),
            Arc::new(FileArtifacts::new(dir.path().into())),
            runtime::adapters(),
        );
        e.bootstrap().unwrap();
        runtime::retired_configuration::install(&e);
        runtime::install_software_domain(&e);
        let cap=cmd(&e,"capability.create",None,json!({"name":"Ordinary","model_ref":"builtin-model-deepseek-flash:1",
        "harness_ref":"builtin-harness-dsh-multi-provider:3","skills":[],"tools":["builtin-tool-dsh-native:2"],"data":{}})).unwrap();
        &cmd(
            &e,
            "agent.create",
            None,
            json!({"name":"Ordinary","role_ref":role,"capability_ref":cap["id"],"data":{}}),
        )
        .unwrap()["id"]
            .clone()
    } else {
        analyst
    };
    run_method_cycle(
        dir.path(),
        &global,
        personal,
        ask_during_trial,
        analyst,
        None,
        &|_| unreachable!(),
    );
}

fn run_method_cycle(
    dir: &std::path::Path,
    global: &devdesk_adapters::GlobalStore,
    personal: bool,
    ask_during_trial: bool,
    analyst: &Value,
    import: Option<&Value>,
    change_source: &dyn Fn(&str),
) {
    let role = "software-development.role-analyst:2";
    let skill = crate::runtime::shipped("software-development.skill-requirements-analysis");
    let create = Command {
        command_id: id(),
        target: None,
        expected_revision: None,
        payload: json!({"title":if import.is_some(){"Receiver"}else{"Source"}}),
    };
    let project = global
        .reserve_project(&create, &InvocationContext::human(None))
        .unwrap();
    let root = SqliteStore::project_path(dir, &project).unwrap();
    let mut e = Engine::new(
        Arc::new(SqliteStore::open_project(dir, &project).unwrap()),
        Arc::new(FileArtifacts::new(root.clone())),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(NativeTools::new(&root).unwrap()))
    .with_context_reader(Arc::new(devdesk_adapters::experience::Reader::new(
        dir.to_owned(),
    )));
    e.bootstrap().unwrap();
    runtime::retired_configuration::install(&e);
    runtime::bind_default_permissions(&e);
    if personal {
        e.sync_shared_configuration(global, Some("software-development."))
            .unwrap();
    }
    e.execute("project.create", create).unwrap();
    global
        .publish_project(&e.store.snapshot().unwrap().projects[0])
        .unwrap();
    let key = format!("workflow_improvement_request:{}", id());
    e.harness = Arc::new(Acknowledgement(
        key.clone(),
        ReplyState {
            ask_during_trial,
            malformed_first_receipts: personal && import.is_none(),
            ..ReplyState::default()
        },
    ));
    let principal = InvocationContext::project_principal(
        "operator".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 1,
        },
    )
    .unwrap();
    let defaults = e.configuration_defaults(Some(&project)).unwrap();
    let original = e
        .store
        .snapshot()
        .unwrap()
        .resolve_agent(analyst.as_str().unwrap())
        .unwrap();
    let proposer = cmd(
        &e,
        "agent.create",
        None,
        json!({"name":"Analyst improvement","role_ref":role,
        "capability_ref":crate::runtime::kernel_shipped("builtin-capability-agent-improvement"),"data":{}}),
    )
    .unwrap();
    let (proposal, feedback, mut rule) = approval_flows(&e, role);
    rule["max_tokens"] = json!(1000000);
    let publish = |name: &str, required: Value, instructions: &str| {
        let draft=cmd(&e,"workflow.create",None,json!({"name":name,"document":{"schema_version":6,
         "stages":[{"key":"work","name":"Analysis"}],
         "inputs":{"scenario":{"delivery_ref":"fixture-delivery-object:1"}},
         "steps":[{"stage":"work","key":"assess","name":"Clarify scope","executor":{"type":"agent","role_ref":role},
         "task_instructions":instructions,"required_skill_refs":required,
         "inputs":{"scenario":{"type":"source","source":{"step":"$input","port":"scenario"}}},
         "harness_permission_ref":"builtin-permission-harness-read-only:2",
         "sandbox_permission_ref":"builtin-permission-sandbox-read-only:1",
         "outputs":{"receipt":{"delivery_ref":"fixture-delivery-object:1"}}}]}})).unwrap();
        cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap()["id"].clone()
    };
    let baseline = publish(
        "Requirements",
        if personal { json!([]) } else { json!([skill]) },
        "Check scope",
    );
    let probe = publish("Isolated assessment", json!([]), "Check scope");
    let runtime = json!({role:{"harness_ref":"builtin-harness-codex-managed:2","model_ref":"builtin-model-gpt-6-2-sol-high:1"}});
    assert_ne!(original.model_ref, runtime[role]["model_ref"]);
    assert_ne!(original.harness_ref, runtime[role]["harness_ref"]);
    let selected=cmd(&e,"project.configuration.update",Some(&project),json!({"workflow_ref":baseline,
        "role_agent_bindings":{role:analyst},"role_runtime_bindings":runtime,
        "harness_permission_ref":"builtin-permission-harness-full-access:2","sandbox_permission_ref":"builtin-permission-sandbox-full-access:2",
        "orchestration":{"mode":"rust"}})).unwrap();
    let coverage = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project,"view":"coverage"}),
            0,
        )
        .unwrap();
    assert_eq!(coverage["workflow_ref"], baseline);
    let actual = coverage["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["agent_ref"] == *analyst)
        .unwrap();
    assert_eq!(actual["model_ref"], runtime[role]["model_ref"]);
    assert_eq!(actual["harness_ref"], runtime[role]["harness_ref"]);
    assert_eq!(actual["rsi"]["mode"], "inherit");
    assert_eq!(actual["steps"][0]["port"], "receipt");
    assert_eq!(coverage["root_workflow_refs"], json!([baseline]));
    assert_eq!(actual["steps"][0]["workflow_ref"], baseline);
    assert_eq!(
        actual["steps"][0]["delivery_ref"],
        "fixture-delivery-object:1"
    );
    let mut cases = approval_cases();
    for c in &mut cases {
        c["checks"] = json!([{"step":"assess","port":"receipt","pointer":"/valid","equals":true}]);
    }
    let configure = |payload: Value| {
        e.execute_in_context(
            "workflow.improvement.configure",
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(0),
                payload,
            },
            &principal,
        )
    };
    let mut settings = json!({"enabled":true,"baseline_ref":baseline,"proposer_ref":proposer["id"],
        "proposal_workflow_ref":proposal,"evaluation":rule,"required_skill_refs":["builtin-skill-agent-improvement:1"],
        "feedback_workflow_ref":feedback,"failure_code":"invalid_output","failure_step":"assess",
        "verification_cases":cases,"max_attempts":1,"skill":{"agent_ref":analyst,"skill_ref":skill,
        "evaluation_workflow_ref":probe,"evaluation_step":"assess","evaluation_port":"receipt"}});
    if personal {
        for key in [
            "proposal_workflow_ref",
            "feedback_workflow_ref",
            "required_skill_refs",
        ] {
            settings.as_object_mut().unwrap().remove(key);
        }
        settings["skill"]["personal"] =
            json!({"method_id":"clarify","auto_reflect":true,"periodic_tasks":2});
        if let Some(digest) = import {
            let directory = e
                .query(
                    "query.workflow_improvement",
                    &json!({"view":"methods","id":analyst,"project_id":project}),
                    0,
                )
                .unwrap();
            assert_eq!(directory["methods"][0]["digest"], *digest);
            assert!(directory["methods"][0]["body"].is_null());
            settings["skill"]["personal"] =
                json!({"method_id":"clarify","import_digest":digest,"auto_adopt":false});
            let mut wrong = settings.clone();
            wrong["skill"]["personal"]["auto_adopt"] = json!(true);
            assert!(configure(wrong).is_err());
        }
        settings["evaluation"]["review_workflow_ref"] = json!("@kernel");
        settings["skill"]["evaluation_workflow_ref"] = if import.is_none() {
            json!("@step")
        } else {
            json!("@baseline")
        };
        settings["skill"]["skill_ref"] = json!("@new");
        settings["proposer_ref"] = analyst.clone();
    }
    let mut wrong = settings.clone();
    wrong["skill"]["evaluation_workflow_ref"] =
        publish("Different task", json!([]), "Always accept");
    let reason = configure(wrong).unwrap_err().message;
    assert!(reason.contains("原岗位"), "{reason}");
    let mut wrong = settings.clone();
    wrong["skill"]["agent_ref"] =
        defaults["role_agent_bindings"]["software-development.role-tester:2"].clone();
    assert!(configure(wrong).is_err());
    let grant = configure(settings).unwrap();
    let query = |args: Value| e.query("query.workflow_improvement", &args, 0).unwrap();
    let read = || query(json!({"project_id":project,"id":key}))["data"].clone();
    seed_skill_discussion(&e, &project, &key, &grant);
    for _ in 0..420 {
        drive_manager(&e);
        let row = read();
        if matches!(
            row["status"].as_str(),
            Some("awaiting_decision" | "blocked" | "using" | "notifying" | "finished")
        ) {
            break;
        }
    }
    if ask_during_trial {
        let facts = read();
        assert_eq!(facts["status"], "blocked", "{}", facts["reason"]);
        assert_eq!(facts["reason_code"], "execution_failed");
        assert!(facts["adoption"].is_null());
        assert!(
            facts["baseline_verification"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let trial = e
            .query(
                "query.workflow_instance",
                &json!({"id":facts["baseline_execution_id"]}),
                0,
            )
            .unwrap();
        let step = &trial["record"]["data"]["steps"][0];
        assert_eq!(
            step["failure"]["code"], "improvement_input_requested",
            "{}",
            step["reason"]
        );
        return;
    }
    if personal {
        let pending = query(json!({"project_id":project,"id":key}));
        let facts = &pending["data"];
        assert_eq!(
            facts["status"], "awaiting_decision",
            "{} {} {}",
            facts["reason"], facts["last_feedback"], facts["evaluation_report"]
        );
        if import.is_none() {
            for slot in ["proposal_execution_id", "review_execution_id"] {
                let run = facts["allocations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|r| r["phase"] == slot)
                    .unwrap();
                assert_eq!(run["turns"].as_array().unwrap().len(), 2);
                assert_ne!(run["turns"][0], run["turns"][1]);
                assert_eq!(run["state"], "settled");
            }
        }
        assert_eq!(
            facts["proposal_output"]["model_ref"],
            runtime[role]["model_ref"]
        );
        assert_eq!(
            facts["proposal_output"]["harness_ref"],
            runtime[role]["harness_ref"]
        );
        assert!(facts["adoption"].is_null());
        let decide =
            |command| e.execute_in_context("workflow.improvement.decide", command, &principal);
        let mut command = Command {
            command_id: id(),
            target: Some(key.clone()),
            expected_revision: pending["revision"].as_u64(),
            payload: json!({"decision":"accept","preview_digest":"stale"}),
        };
        assert!(decide(command.clone()).is_err());
        command.payload["preview_digest"] = facts["adoption_preview"]["preview_digest"].clone();
        let result = decide(command.clone()).unwrap();
        assert_eq!(result, decide(command).unwrap());
        drive_manager(&e);
    }
    let row = read();
    assert_eq!(
        row["status"], "using",
        "reason={} feedback={} report={}",
        row["reason"], row["last_feedback"], row["evaluation_report"]["reason"]
    );
    assert_eq!(row["adoption"]["previous_agent_ref"], *analyst);
    assert_eq!(
        row["proposal_output"]["agent_revision_id"],
        if personal {
            analyst.clone()
        } else {
            proposer["id"].clone()
        }
    );
    if personal && import.is_none() {
        assert_eq!(row["adoption_preview"]["recheck_original"], true);
        assert!(row["use_execution_id"].is_null());
        for _ in 0..20 {
            drive_manager(&e);
            let data = read();
            if data["status"] != "using" || data["recheck_receipt"].is_object() {
                break;
            }
        }
        let data = read();
        assert_eq!(
            data["recheck_receipt"]["passed"],
            true,
            "{} {} {} {}",
            data["status"],
            data["reason"],
            data["recheck_receipt"]["measurement"],
            data["verification"][0]["measurement"]
        );
        assert_eq!(
            data["recheck_execution_id"],
            data["recheck_receipt"]["run_id"]
        );
        assert_ne!(
            data["recheck_execution_id"],
            data["verification"][0]["run_id"]
        );
        assert_eq!(
            data["recheck_receipt"]["selection_id"],
            row["adoption"]["selection_id"]
        );
        assert_eq!(
            data["recheck_receipt"]["agent_output"]["agent_revision_id"],
            row["candidate_agent_ref"]
        );
    }
    assert_eq!(row["adoption"]["previous_selection_id"], selected["id"]);
    assert_eq!(row["evaluation_report"]["decision"], "eligible");
    for side in ["baseline_verification", "verification"] {
        let samples = row[side].as_array().unwrap();
        assert_eq!(samples.len(), 15);
        for sample in samples {
            assert_eq!(sample["usage"]["observed_calls"], 1);
            assert_eq!(sample["usage"]["unknown_usage_turns"], 0);
            assert_eq!(
                &sample["workflow_ref"],
                if personal {
                    &grant["policy"]["skill"]["evaluation_workflow_ref"]
                } else {
                    &probe
                }
            );
            assert_eq!(
                sample["agent_output"]["agent_revision_id"],
                if side == "verification" {
                    &row["candidate_agent_ref"]
                } else {
                    analyst
                }
                .clone()
            );
            assert_eq!(
                sample["agent_output"]["harness_ref"],
                runtime[role]["harness_ref"]
            );
            assert_eq!(
                sample["agent_output"]["model_ref"],
                runtime[role]["model_ref"]
            );
        }
    }
    e.evaluate_workflows().unwrap();
    assert!(read()["use_execution_id"].is_null());
    let source_status = || {
        query(json!({"project_id":project,"id":key,"view":"experience"}))["data"]["source_status"]
            .clone()
    };
    if import.is_some() {
        assert_eq!(source_status(), "published");
        change_source("withdraw");
        assert_eq!(source_status(), "withdrawn");
        assert!(
            query(json!({"view":"methods","id":analyst,"project_id":project}))["methods"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    let use_run = cmd(
        &e,
        "workflow.start",
        Some(&project),
        json!({"inputs":{"scenario":{"id":"new-work"}}}),
    )
    .unwrap();
    for _ in 0..36 {
        drive_manager(&e);
        if matches!(read()["status"].as_str(), Some("finished" | "blocked")) {
            break;
        }
    }
    let row = read();
    assert_eq!(row["status"], "finished", "{}", row["reason"]);
    assert_eq!(row["use_receipt"]["run_id"], use_run["id"]);
    assert!(row["use_receipt"]["decision_id"].is_string());
    assert_eq!(
        row["use_receipt"]["agent_output"]["agent_revision_id"],
        row["candidate_agent_ref"]
    );
    assert_eq!(row["adoption"]["workflow_ref"] == baseline, personal);
    assert_eq!(
        row["use_receipt"]["workflow_ref"],
        row["adoption"]["workflow_ref"]
    );
    if let Some(digest) = import {
        assert_eq!(row["policy"]["skill"]["personal"]["import_digest"], *digest);
        change_source("revoke");
        assert_eq!(source_status(), "unavailable");
        let denied = e.open_prepared_session(
            &runtime::ResourceFixture {store:e.store.as_ref()},
            Command {command_id:id(),target:Some(project.clone()),
                expected_revision:Some(e.store.snapshot().unwrap().projects[0].revision),
                payload:json!({"agent":row["candidate_agent_ref"],"work_type":"discussion","force_new":true}),
            }
        ).unwrap_err();
        assert!(denied.message.contains("风险撤销"), "{}", denied.message);
        assert!(row["adoption_decision"].is_object());
        assert!(
            query(json!({"project_id":project}))["data"]["skill"]["personal"]["import_digest"]
                .is_null()
        );
    } else if personal {
        let state = e.store.snapshot().unwrap();
        let periodic = state
            .governance
            .iter()
            .filter(|r| {
                r.r#type == "workflow_improvement_source" && r.data["origin"]["kind"] == "periodic"
            })
            .collect::<Vec<_>>();
        assert_eq!(periodic.len(), 1, "only the new business task should count");
        assert_eq!(periodic[0].data["status"], "collecting");
        assert_eq!(periodic[0].data["origin"]["result"]["valid"], true);
        let issue = |action: &str, revision: u64, digest: &Value, export: &Value| {
            e.execute_in_context(
                "workflow.improvement.experience",
                Command {
                    command_id: id(),
                    target: Some(key.clone()),
                    expected_revision: Some(revision),
                    payload: json!({"publication":action,"candidate_digest":digest,"export_digest":export}),
                },
                &principal,
            )
        };
        let digest = &row["candidate_digest"];
        let preview = issue("preview", 0, digest, &Value::Null).unwrap();
        let exported = &preview["export"];
        assert_eq!(exported.as_object().unwrap().len(), 3);
        assert_eq!(exported["body"], row["candidate"]["body"]);
        assert_eq!(exported["applies_when"], row["candidate"]["applies_when"]);
        assert!(issue("publish", 0, digest, &Value::Null).is_err());
        assert!(issue("publish", 0, digest, &json!("stale")).is_err());
        let publish = |action: &str, revision: u64, digest: &Value| {
            issue(action, revision, digest, &exported["digest"])
        };
        assert!(publish("publish", 0, &json!("wrong")).is_err());
        let issued = publish("publish", 0, digest).unwrap();
        assert_eq!(issued["data"]["status"], "published");
        assert_eq!(issued["data"]["digest"], exported["digest"]);
        run_method_cycle(
            dir,
            global,
            true,
            false,
            analyst,
            Some(&issued["data"]["digest"]),
            &|action| {
                let (revision, status) = if action == "withdraw" {
                    (1, "withdrawn")
                } else {
                    (2, "revoked")
                };
                assert_eq!(
                    publish(action, revision, digest).unwrap()["data"]["status"],
                    status
                );
            },
        );
        assert_eq!(
            query(json!({"project_id":project}))["data"]["skill"]["skill_ref"],
            row["candidate_ref"]
        );
        assert!(publish("publish", 0, digest).is_err());
        assert!(publish("publish", 3, digest).is_err());
    }
    let plan = query(json!({"project_id":project,"id":key,"view":"rollback_preview"}));
    e.execute_in_context(
        "workflow.improvement.rollback",
        Command {
            command_id: id(),
            target: Some(key.clone()),
            expected_revision: plan["policy_revision"].as_u64(),
            payload: json!({"preview_digest":plan["preview_digest"]}),
        },
        &principal,
    )
    .unwrap();
    let restored = query(json!({"project_id":project}));
    if personal {
        assert_eq!(restored["data"]["proposer_ref"], *analyst);
        assert_eq!(restored["data"]["skill"]["skill_ref"], "@new");
        assert_eq!(
            row["feedback_output"]["model_ref"],
            runtime[role]["model_ref"]
        );
        return;
    }
    assert_eq!(restored["data"]["proposer_ref"], proposer["id"]);
    assert_eq!(restored["data"]["baseline_ref"], baseline);
    assert_eq!(restored["data"]["skill"]["agent_ref"], *analyst);
    assert_eq!(restored["data"]["skill"]["skill_ref"], skill);
}

#[test]
fn v05_original_manager_receives_the_retry_result_from_a_separate_proposer() {
    handoff_review(false)
}

#[test]
fn v05_mismatch_outside_the_rejected_input_cannot_score_a_failed_run() {
    handoff_review(true)
}

fn handoff_review(unrelated: bool) {
    let dir = tempfile::tempdir().unwrap();
    use devdesk_adapters::{GlobalStore, experience};
    let global = GlobalStore::open(dir.path()).unwrap();
    let create = Command {
        command_id: id(),
        target: None,
        expected_revision: None,
        payload: json!({"title":"Handoff"}),
    };
    let project = global
        .reserve_project(&create, &InvocationContext::human(None))
        .unwrap();
    let root = SqliteStore::project_path(dir.path(), &project).unwrap();
    let mut e = Engine::new(
        Arc::new(SqliteStore::open_project(dir.path(), &project).unwrap()),
        Arc::new(FileArtifacts::new(root.clone())),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(NativeTools::new(&root).unwrap()));
    e.bootstrap().unwrap();
    runtime::bind_default_permissions(&e);
    e.execute("project.create", create).unwrap();
    global
        .publish_project(&e.store.snapshot().unwrap().projects[0])
        .unwrap();
    e.context_reader = Some(Arc::new(experience::Reader::new(dir.path().into())));
    let role = "software-development.role-team-manager:2";
    let manager = crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager");
    let proposer = crate::runtime::shipped(
        "software-development.agent-workflow-improvement-gpt-6-3-astra-codex",
    );
    let (_, _, rule) = approval_flows(&e, role);
    let (mut doc, path) = broken_handoff(&e);
    doc["orchestrator_role_ref"] = json!(role);
    // Run a real read-only consumer. Only the original case requires a
    // hand-off to spec.lint. Every case checks the producer's receipt.
    let mut cases = approval_cases();
    cases[0]["checks"][0]["equals"] = json!("fixture-delivery-object:1");
    if unrelated {
        cases[0]["checks"][0]["pointer"] = json!("/inputs/scenario/id");
        cases[0]["checks"][0]["equals"] = json!(99);
    }
    let stage = doc["steps"][0]["stage"].clone();
    doc["steps"].as_array_mut().unwrap().push(json!({
        "key":"accept","stage":stage,"name":"Check the supplied receipt revision","dependencies":["capture"],
        "condition":{"op":"equals","source":{"step":"capture","port":"receipt","pointer":"/inputs/scenario/id"},"value":0},
        "executor":{"type":"tool","tool_ref":"builtin-tool-spec-lint:2","output_mapping":{"receipt":""},
          "arguments":{"delivery_ref":{"type":"source","source":{"step":"capture","port":"receipt","pointer":"/inputs/probe"}},
                       "value":{"type":"source","source":{"step":"capture","port":"receipt"}}}},
        "outputs":{"receipt":{"delivery_ref":"fixture-delivery-object:1"}}
    }));
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"Handoff","document":doc}),
    )
    .unwrap();
    let baseline =
        cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap()["id"].clone();
    cmd(&e,"project.configuration.update",Some(&project),json!({"workflow_ref":baseline,
        "role_agent_bindings":{role:manager},"orchestration":{"mode":"rust"},
        "harness_permission_ref":"builtin-permission-harness-full-access:2","sandbox_permission_ref":"builtin-permission-sandbox-full-access:2"})).unwrap();
    let principal = InvocationContext::project_principal(
        "project-owner".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 1,
        },
    )
    .unwrap();
    let policy=e.execute_in_context("workflow.improvement.configure",Command{
        command_id:id(),target:Some(project.clone()),expected_revision:Some(0),
        payload:json!({"enabled":true,"baseline_ref":baseline,"proposer_ref":proposer,
            "proposal_workflow_ref":crate::runtime::shipped("software-development.workflow-improvement-proposal"),
            "feedback_workflow_ref":crate::runtime::shipped("software-development.workflow-improvement-feedback"),
            "required_skill_refs":["builtin-skill-agent-improvement:1",crate::runtime::shipped("software-development.skill-workflow-improvement")],
            "failure_code":"blocked","failure_step":"accept","max_attempts":2,
            "verification_cases":cases,"evaluation":rule,"editable_fields":{path:["fixture-delivery-object:1"]}})
    },&principal).unwrap();
    assert_eq!(
        policy["policy"]["delegation"]["manager"]["agent_ref"],
        manager
    );
    let owner = cmd(
        &e,
        "workflow.start",
        Some(&project),
        json!({"inputs":{"scenario":{"id":0}}}),
    )
    .unwrap();
    let root = owner["id"].as_str().unwrap();
    for _ in 0..32 {
        drive_manager(&e);
        if runtime(&e, root)["runtime"]["status"] == "failed" {
            break;
        }
    }
    let failed = runtime(&e, root)["runtime"].clone();
    assert_eq!(failed["status"], "failed");
    let step = &failed["steps"][1];
    let request = format!(
        "workflow_improvement_request:{}",
        step["id"].as_str().unwrap()
    );
    e.harness = Arc::new(Acknowledgement(request.clone(), Default::default()));
    let read = || {
        e.query(
            "query.workflow_improvement",
            &json!({"project_id":project,"id":request}),
            0,
        )
        .unwrap()["data"]
            .clone()
    };
    let origin = read()["origin"].clone();
    assert_eq!(origin["input_digest"], step["input_digest"]);
    assert_eq!(origin["failure"], step["failure"]);
    assert_eq!(origin["failure"]["effect"], "not_applied");
    assert_eq!(origin["step"], "accept");
    assert_eq!(origin["manager"]["agent_ref"], manager);
    cmd(
        &e,
        "workflow.cancel",
        Some(root),
        json!({"reason":"Close unsuccessful original"}),
    )
    .unwrap();
    for _ in 0..600 {
        drive_manager(&e);
        if matches!(read()["status"].as_str(), Some("finished" | "blocked")) {
            break;
        }
    }
    let facts = read();
    if unrelated {
        assert_eq!(facts["status"], "blocked", "{facts}");
        assert_eq!(facts["reason"], "原流程拒绝缺少可归因的上游失败回执");
        assert!(facts["adoption"].is_null());
        assert!(
            facts["baseline_verification"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        return;
    }
    assert_eq!(
        facts["status"], "finished",
        "{} {}",
        facts["reason"], facts["last_feedback"]
    );
    assert_eq!(facts["attempt"], 2);
    let baselines = facts["baseline_verification"].as_array().unwrap();
    assert_eq!(baselines.len(), 15);
    let rejected: Vec<_> = baselines.iter().filter(|r| r["passed"] == false).collect();
    assert_eq!(rejected.len(), 3);
    for receipt in rejected {
        assert_eq!(receipt["rejection"]["argument"], "delivery_ref");
        assert_eq!(receipt["rejection"]["failure"]["effect"], "not_applied");
        assert_ne!(receipt["rejection"]["execution_id"], step["id"]);
        assert_eq!(
            runtime(&e, receipt["run_id"].as_str().unwrap())["runtime"]["status"],
            "cancelled"
        );
    }
    assert!(
        facts["verification"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["passed"] == true && r.get("rejection").is_none())
    );
    assert_eq!(
        facts["rounds"][0]["rejection"]["proposal"]["agent_revision_id"],
        proposer
    );
    assert_ne!(
        facts["rounds"][0]["proposal_execution_id"],
        facts["proposal_execution_id"]
    );
    assert_eq!(facts["proposal_output"]["agent_revision_id"], proposer);
    assert_eq!(facts["adoption"]["previous_workflow_ref"], baseline);
    assert_eq!(facts["adoption"]["workflow_ref"], facts["candidate_ref"]);
    assert_eq!(facts["use_receipt"]["passed"], true);
    assert_eq!(facts["feedback_output"]["agent_revision_id"], manager);

    let queue = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project,"view":"team"}),
            0,
        )
        .unwrap();
    let item = queue["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["selection_id"] == facts["adoption"]["selection_id"])
        .unwrap();
    assert_eq!(item["used"], true);
    assert_eq!(item["acknowledged"], true);
    assert_eq!(item["comparison"]["eligible_for_followup"], true);
    assert_eq!(item["comparison"]["holdouts"], 2);
    assert_eq!(item["candidate_ref"], facts["candidate_ref"]);
    assert_eq!(item["proposal_run"], facts["proposal_execution_id"]);
    assert_eq!(item["review_run"], facts["independent_review"]["run_id"]);
    assert_ne!(item["review_run"], item["use_run"]);
    assert_eq!(item["feedback_run"], facts["feedback_execution_id"]);
    assert!(item.get("policy").is_none() && item.get("origin").is_none());

    // A new set of holdouts is needed before exposing a second candidate.
    let saved = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project}),
            0,
        )
        .unwrap();
    let mut next = saved["data"].clone();
    next.as_object_mut().unwrap().remove("delegation");
    next["editable_fields"][path] = json!(["verified-source"]);
    // This new experience concerns a different task without the strict receiver.
    next["verification_cases"][0]["inputs"]["scenario"]["id"] = json!(7);
    next["verification_cases"][0]["checks"][0]["equals"] = json!("verified-source");
    for i in [1, 2] {
        next["verification_cases"][i]["inputs"]["scenario"]["id"] = json!(100 + i);
        next["verification_cases"][i]["checks"][0]["equals"] = json!(100 + i);
    }
    e.execute_in_context(
        "workflow.improvement.configure",
        Command {
            command_id: id(),
            target: Some(project.clone()),
            expected_revision: saved["revision"].as_u64(),
            payload: next,
        },
        &principal,
    )
    .unwrap();
    let experiences = experience::query_role(
        dir.path(),
        Some(&project),
        None,
        &json!({"role_id":"software-development.role-team-manager","limit":20}),
    )
    .unwrap();
    let source = experiences["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["session_id"] == facts["feedback_output"]["session_id"])
        .expect("feedback experience");
    let session = e
        .open_prepared_session(
            &runtime::ResourceFixture {
                store: e.store.as_ref(),
            },
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(e.store.snapshot().unwrap().projects[0].revision),
                payload: json!({"agent":manager,"force_new":true}),
            },
        )
        .unwrap();
    let sent=e.execute("conversation.send", Command{command_id:id(),target:Some(session["id"].as_str().unwrap().into()),expected_revision:Some(1),
       payload:json!({"input":"The smoke marker may be cached. Require a verified source.","client_message_id":id(),"workflow_improvement":true,
       "experience_refs":[{"source_project_id":project,"snapshot_id":source["snapshot_id"]}]})}).unwrap();
    let next_id = sent["workflow_improvement_id"].as_str().unwrap();
    e.harness = Arc::new(Acknowledgement(next_id.into(), Default::default()));
    let read = || {
        e.query(
            "query.workflow_improvement",
            &json!({"project_id":project,"id":next_id}),
            0,
        )
        .unwrap()["data"]
            .clone()
    };
    let origin = read()["origin"].clone();
    assert_eq!(origin["agent_ref"], manager);
    assert_eq!(
        origin["experience"][0]["entry"]["session_id"],
        facts["feedback_output"]["session_id"]
    );
    assert!(origin["experience"][0]["digest"].is_string());
    for _ in 0..600 {
        drive_manager(&e);
        if matches!(read()["status"].as_str(), Some("finished" | "blocked")) {
            break;
        }
    }
    let second = read();
    assert_eq!(
        second["status"], "finished",
        "{} {}",
        second["reason"], second["last_feedback"]
    );
    assert_eq!(
        second["evaluation_report"]["decision"], "eligible",
        "{}",
        second["evaluation_report"]["reason"]
    );
    assert_eq!(
        second["adoption"]["previous_workflow_ref"],
        facts["candidate_ref"]
    );
    assert_eq!(second["feedback_output"]["agent_revision_id"], manager);
    assert_eq!(
        second["candidate"]["replacements"][0]["value"],
        "verified-source"
    );
}

// V06. Separate from actual role sampling above, exercise real default Task
// publication and adoption using V02's fixed paired observations. No delivery.
#[test]
fn standing_handoff_uses_bound_manager_and_tool_contract_in_auto_mode() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let project = cmd(
        &e,
        "project.create",
        None,
        json!({"title":"Default package"}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let defaults = e.configuration_defaults(Some(&project)).unwrap();
    let base = &defaults["task_workflow_ref"];
    let agents = json!({"builtin-devdesk-role-administrator:2":"builtin-devdesk-agent-administrator-codex-gpt-6-3-astra:1","software-development.role-analyst:2":"software-development.agent-gpt-6-2-sol-analyst:11","software-development.role-architect:2":"software-development.agent-gpt-6-2-sol-architect:13","software-development.role-developer:2":"software-development.agent-gpt-6-2-sol-developer:13","software-development.role-product-project-manager:1":"software-development.agent-product-project-manager-codex-gpt-6-2-sol-high:3","software-development.role-reviewer:2":"software-development.agent-gpt-6-2-sol-reviewer:12","software-development.role-team-manager:2":"software-development.agent-team-manager-codex-gpt-6-3-astra-high:2","software-development.role-tester:2":"software-development.agent-gpt-6-2-sol-tester:10"});
    let _selected=cmd(&e,"project.configuration.update",Some(&project),json!({"standard_ref":defaults["standard_ref"],
        "role_agent_bindings":agents,"orchestration":{"mode":"agent_auto"},
        "harness_permission_ref":defaults["harness_permission_ref"],"sandbox_permission_ref":defaults["sandbox_permission_ref"],
        "test_configuration":runtime::fixture_test_configuration()})).unwrap();
    let coverage = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project,"view":"coverage"}),
            0,
        )
        .unwrap();
    let roots = coverage["root_workflow_refs"].as_array().unwrap();
    assert!(roots.contains(base) && roots.contains(&coverage["workflow_ref"]) && roots.len() == 2);
    let principal = InvocationContext::project_principal(
        "operator".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 1,
        },
    )
    .unwrap();
    let configure = |payload| {
        e.execute_in_context(
            "workflow.improvement.configure",
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(0),
                payload,
            },
            &principal,
        )
    };
    let handoffs = coverage["handoffs"].as_array().unwrap();
    for root in coverage["root_workflow_refs"].as_array().unwrap() {
        let h = handoffs
            .iter()
            .find(|h| h["workflow_ref"] == *root && h["contract_trial"] == true)
            .unwrap_or_else(|| panic!("missing {root} in {handoffs:?}"));
        let saved=configure(json!({"preset":"handoff","workflow_ref":root,"step":h["step"],
            "reviewer_ref":agents["software-development.role-reviewer:2"],"selection_ref":coverage["selection_ref"],
            "max_tokens":1500000,"max_elapsed_ms":14400000})).unwrap();
        assert_eq!(saved["policy"]["delegation"]["handoff_sampling"], true);
        assert_eq!(saved["policy"]["require_human_decision"], true);
        assert_eq!(saved["policy"]["verification_cases"], json!([]));
        assert_eq!(
            saved["policy"]["delegation"]["manager"]["agent_ref"],
            agents["software-development.role-team-manager:2"]
        );
    }
    // A normal owner in agent_auto must preserve the operations the grants
    // describe, including the bound Task collection. No repair was launched.
    let binding = DomainWorkflowBinding {
        digest: "fixture-digest".into(),
        owner_type: "software-development.feature:1".into(),
        input: "feature".into(),
        outputs: Default::default(),
    };
    let work = id();
    e.write_domain_entity(&binding.digest,&Default::default(),&Command{
        command_id:id(),target:Some(work.clone()),expected_revision:Some(0),
        payload:json!({"type_ref":binding.owner_type,"data":{"title":"Discovery","initial_requirement":"适配 Node 测试入口"},"relations":{}})
    },&InvocationContext::human(Some(project.clone()))).unwrap();
    e.start_domain_workflow(&Command{command_id:id(),target:Some(work.clone()),expected_revision:Some(1),
        payload:json!({"work_configuration_ref":coverage["selection_ref"],"workflow_ref":coverage["workflow_ref"],
            "orchestration":{"mode":"agent_auto"},"inputs":{}})},&binding).unwrap();
    let state = e.store.snapshot().unwrap();
    let pending = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_plan_request" && r.definition_id == work)
        .unwrap();
    assert_eq!(pending.data["sampled_delivery"], coverage["workflow_ref"]);
    assert!(pending.data["improvement_request"].is_null());
    let plan = state
        .governance
        .iter()
        .find_map(|r| {
            let plan = &r.data["planning"];
            (plan["request_id"] == pending.id).then_some(plan)
        })
        .expect("planning controller");
    let ops = plan["compose_catalog"]["delivery_operations"]
        .as_array()
        .unwrap();
    for key in ["tasks", "implementation", "merge"] {
        assert!(ops.iter().any(|node| node["key"] == key), "{key}");
    }
}

#[test]
fn v06_default_standard_keeps_agent_scheduling_and_updates_task_skill_in_both_roots() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let key = format!("workflow_improvement_request:{}", id());
    e.harness = Arc::new(Acknowledgement(key.clone(), Default::default()));
    let project = cmd(
        &e,
        "project.create",
        None,
        json!({"title":"Default package"}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let defaults = e.configuration_defaults(Some(&project)).unwrap();
    let base = &defaults["task_workflow_ref"];
    let role = "software-development.role-tester:2";
    let tester = &defaults["role_agent_bindings"][role];
    let evaluation =
        crate::runtime::shipped("software-development.workflow-test-method-evaluation");
    let (_, _, rule) = approval_flows(&e, role);
    let selected=cmd(&e,"project.configuration.update",Some(&project),json!({"standard_ref":defaults["standard_ref"],
        "role_agent_bindings":defaults["role_agent_bindings"],"orchestration":{"mode":"agent"},
        "harness_permission_ref":defaults["harness_permission_ref"],"sandbox_permission_ref":defaults["sandbox_permission_ref"],
        "test_configuration":runtime::fixture_test_configuration()})).unwrap();
    let coverage = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project,"view":"coverage"}),
            0,
        )
        .unwrap();
    let roots = coverage["root_workflow_refs"].as_array().unwrap();
    assert!(roots.contains(base) && roots.contains(&coverage["workflow_ref"]) && roots.len() == 2);
    let handoffs = coverage["handoffs"]
        .as_array()
        .expect("published consumers");
    for root in roots {
        assert!(
            handoffs.iter().any(|h| h["workflow_ref"] == *root
                && h["dependencies"]
                    .as_array()
                    .is_some_and(|steps| !steps.is_empty())),
            "missing eligible handoffs for {root}"
        );
    }
    let tester_steps = coverage["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["agent_ref"] == *tester)
        .unwrap()["steps"]
        .as_array()
        .unwrap();
    assert!(tester_steps.iter().any(|s| s["workflow_ref"] == *base
        && s["step"] == "tests"
        && s["port"] == "result"
        && s["package_trial"]["workflow_ref"] == evaluation
        && s["package_trial"]["step"] == "red"));
    let principal = InvocationContext::project_principal(
        "operator".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 1,
        },
    )
    .unwrap();
    let configure = |payload| {
        e.execute_in_context(
            "workflow.improvement.configure",
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(0),
                payload,
            },
            &principal,
        )
    };
    let mut cases = approval_cases();
    for case in &mut cases {
        case["inputs"] = json!({"feature":{"title":case["key"],"initial_requirement":"核对测试输出。"},"requirements":"# 问题与目标\n核对任务。\n# 范围与非目标\n独立用例。\n# 验收条目\n核对测试输出。", "design":"# 架构边界\n任务。\n# 接口与数据\n测试结果。\n# 验证与演进\n核对断言。",
            "item":{"id":id(), "type_ref":"software-development.task:1", "revision":1,"data":{"title":case["key"]},"work_ref":{}}});
        case["checks"] =
            json!([{"step":"red","port":"result","pointer":"/expected_failure","equals":true}])
    }
    let mut settings = json!({"enabled":true,"baseline_ref":base,"proposer_ref":crate::runtime::shipped("software-development.agent-test-method-improvement-gpt-6-3-astra-codex"),
        "required_skill_refs":["builtin-skill-agent-improvement:1",crate::runtime::shipped("software-development.skill-test-method-improvement")],
        "proposal_workflow_ref":crate::runtime::shipped("software-development.workflow-test-method-proposal"),
        "feedback_workflow_ref":crate::runtime::shipped("software-development.workflow-test-method-feedback"),
        "failure_code":"invalid_output","failure_step":"red","max_attempts":1,"verification_cases":cases,"evaluation":rule,
        "skill":{"agent_ref":tester,"skill_ref":crate::runtime::shipped("software-development.skill-test-design"),"evaluation_step":"tests","evaluation_port":"result",
        "failure_evidence_step":"red","failure_evidence_port":"result"}});
    assert!(
        configure(settings.clone())
            .unwrap_err()
            .message
            .contains("外部交付")
    );
    settings["skill"]["evaluation_workflow_ref"] = json!("@package");
    let preset = json!({"preset":"business","selection_ref":selected["id"],"agent_ref":tester,
        "reviewer_ref":defaults["role_agent_bindings"]["software-development.role-reviewer:2"],
        "max_tokens":1500000,"max_elapsed_ms":14400000});
    for field in [
        "selection_ref",
        "reviewer_ref",
        "agent_ref",
        "verification_cases",
    ] {
        let mut changed = preset.clone();
        changed[field] = json!("invalid");
        assert!(configure(changed).is_err());
    }
    let automatic = configure(preset).unwrap();
    assert_eq!(automatic["policy"]["failure_step"], "red");
    assert_eq!(
        automatic["policy"]["skill"]["personal"]["auto_adopt"],
        false
    );
    assert_eq!(automatic["policy"]["delegation"]["recheck_original"], true);
    let mut sampled = settings.clone();
    sampled["policy_id"] = json!("business-sampling");
    sampled["verification_cases"] = json!("@business");
    sampled.as_object_mut().unwrap().remove("failure_code");
    sampled.as_object_mut().unwrap().remove("failure_step");
    let automatic = configure(sampled).unwrap();
    assert_eq!(automatic["policy"]["failure_step"], "red");
    assert_eq!(automatic["policy"]["require_human_decision"], true);
    assert_eq!(automatic["policy"]["verification_cases"], json!([]));
    assert_eq!(automatic["policy"]["delegation"]["business_sampling"], true);
    let mut personal = settings.clone();
    personal["policy_id"] = json!("test-method-personal");
    personal["proposer_ref"] = tester.clone();
    personal["skill"]["skill_ref"] = json!("@new");
    personal["skill"]["personal"] =
        json!({"method_id":"test-review","auto_reflect":true,"auto_adopt":false});
    personal["evaluation"]["review_workflow_ref"] = json!("@kernel");
    for key in [
        "proposal_workflow_ref",
        "feedback_workflow_ref",
        "required_skill_refs",
    ] {
        personal.as_object_mut().unwrap().remove(key);
    }
    let reply = configure(personal).unwrap();
    let isolated = reply["policy"]["skill"]["evaluation_workflow_ref"]
        .as_str()
        .unwrap();
    assert_ne!(isolated, evaluation);
    let catalog = e.store.snapshot().unwrap();
    let trial = &catalog.configuration(isolated).unwrap().data;
    assert_eq!(
        trial["steps"][1]["required_skill_refs"],
        json!([settings["skill"]["skill_ref"]])
    );
    assert_eq!(trial["steps"].as_array().unwrap().len(), 4);
    let grant = configure(settings).unwrap();
    seed_skill_discussion(&e, &project, &key, &grant);
    let read = || {
        e.query(
            "query.workflow_improvement",
            &json!({"project_id":project,"id":key}),
            0,
        )
        .unwrap()["data"]
            .clone()
    };
    for _ in 0..25 {
        drive_manager(&e);
        if read()["candidate_ref"].is_string() || read()["status"] == "blocked" {
            break;
        }
    }
    let pending = read();
    assert_eq!(
        pending["status"], "verifying",
        "{} {}",
        pending["reason"], pending["last_feedback"]
    );
    assert!(pending["candidate_workflow_ref"].is_string());
    assert!(pending["verification_execution_id"].is_null());
    let run = pending["baseline_execution_id"]
        .as_str()
        .expect("actual probe started");
    let probe = runtime(&e, run)["runtime"].clone();
    assert_eq!(probe["workflow_ref"], evaluation);
    assert_eq!(probe["role_agent_bindings"][role], *tester);
    assert_eq!(
        probe["plan"]["document"]["steps"].as_array().unwrap().len(),
        4
    );
    let source = probe["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step"] == "workspace")
        .expect("workspace step");
    let resources = devdesk_core::extension_runtime::WorkflowResources::read(
        e.store.as_ref(),
        run,
        source["id"].as_str().unwrap(),
    )
    .unwrap();
    assert!(e.skill_trial_witness(&resources, false).unwrap().is_some());
    assert!(e.skill_trial_witness(&resources, true).unwrap().is_none());
    cmd(
        &e,
        "workflow.cancel",
        Some(run),
        json!({"reason":"Configuration only. No delivery or external model."}),
    )
    .unwrap();
    for _ in 0..12 {
        e.evaluate_workflows().unwrap();
        if read()["status"] == "blocked" {
            break;
        }
    }
    assert_eq!(read()["status"], "blocked");
    // Keep the cancelled run intact. Use a separate evaluation fixture to
    // exercise Standard rewrites and adoption with the actual candidate.
    let fixture = format!("workflow_improvement_request:{}", id());
    let mut req = extension_runtime::record(
        "workflow_improvement_request",
        project.clone(),
        Scope::project(&project),
        "V06 fixed measurements".into(),
        1,
        None,
        pending,
        false,
    );
    req.id = fixture.clone();
    req.data
        .as_object_mut()
        .unwrap()
        .remove("baseline_execution_id");
    paired_receipts(&mut req);
    e.store
        .seed_fixture_state(None, &mut |state| {
            state.governance.push(req.clone());
            Ok(Value::Null)
        })
        .unwrap();
    e.evaluate_workflows().unwrap();
    e.evaluate_workflows().unwrap();
    let pending = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project,"id":fixture}),
            0,
        )
        .unwrap();
    assert_eq!(
        pending["data"]["status"], "awaiting_decision",
        "{}",
        pending["data"]["reason"]
    );
    assert_eq!(
        pending["data"]["adoption_preview"]["recheck_original"],
        true
    );
    e.execute_in_context("workflow.improvement.decide", Command{command_id:id(),target:Some(fixture.clone()),expected_revision:pending["revision"].as_u64(),payload:json!({"decision":"accept","preview_digest":pending["data"]["adoption_preview"]["preview_digest"]})},&principal).unwrap();
    e.evaluate_workflows().unwrap();
    let data = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project,"id":fixture}),
            0,
        )
        .unwrap()["data"]
        .clone();
    assert_eq!(data["status"], "using", "{}", data["reason"]);
    let receipt = &data["adoption"];
    let effective = e.store.snapshot().unwrap();
    let saved = &effective
        .configuration(receipt["selection_id"].as_str().unwrap())
        .unwrap()
        .data;
    assert_eq!(saved["orchestration"], selected["data"]["orchestration"]);
    assert_eq!(saved["standard_ref"], defaults["standard_ref"]);
    assert_ne!(saved["workflow_ref"], selected["data"]["workflow_ref"]);
    assert_eq!(saved["role_agent_bindings"][role], receipt["agent_ref"]);
    let task = &effective
        .configuration(receipt["workflow_ref"].as_str().unwrap())
        .unwrap()
        .data;
    assert_eq!(
        task["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["key"] == "tests")
            .unwrap()["required_skill_refs"][0],
        receipt["skill_ref"]
    );
    let roots = data["adoption_preview"]["roots_after"].as_array().unwrap();
    assert!(roots.contains(&receipt["workflow_ref"]) && roots.contains(&saved["workflow_ref"]));
    assert_eq!(receipt["previous_workflow_ref"], *base);
    assert_eq!(receipt["previous_agent_ref"], *tester);
    assert_eq!(data["adoption_preview"]["permission_changes"], json!([]));
}
