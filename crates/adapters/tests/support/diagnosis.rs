//! Real project configuration, authority, source commands and Agent receipts.
//! The deterministic reader supplies only a proposed diagnosis, never a grant.
use super::*;

#[derive(Default)]
struct Reader(std::sync::Mutex<Vec<ports::ConversationObservation>>);
impl ports::Harness for Reader {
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
        use ports::ConversationObservation as O;
        let request = &r.configured_task.as_ref().unwrap().task["inputs"]["request"];
        assert!(request.get("route").is_none() && request.get("expected").is_none());
        let origin = &request["origin"];
        let message = origin["failure"]["message"].as_str().unwrap();
        let prior = request["prior"].as_array().unwrap();
        let action = match message {
            "Report contains a cached record" => json!({"type":"handoff"}),
            "Review missed the currency rule" | "Pass it back" if prior.is_empty() => {
                json!({"type":"transfer","agent_ref":request["recipients"][0]})
            }
            "Review missed the currency rule" => json!({"type":"method"}),
            "Pass it back" => json!({"type":"transfer","agent_ref":prior[0]["from"]}),
            "Send elsewhere" => json!({"type":"transfer","agent_ref":"other:1"}),
            "Missing capture?" => {
                json!({"type":"capability","operation":"materials.capture","reproduction":"Record the two submissions"})
            }
            "No supported comparison" => {
                json!({"type":"capability","operation":"fixture.compare","reproduction":"Compare the two archived submissions"})
            }
            "Which deadline applies?" => json!({"type":"clarify","question":"Which deadline?",
                "options":[{"answer":"today","impact":"shorten review"},{"answer":"tomorrow","impact":"notify customer"}]}),
            "Unexpected reply" => json!({"type":"unknown"}),
            other => panic!("No assessment should have been requested: {other}"),
        };
        let body = if action["type"] == "clarify"
            && r.configured_task.as_ref().unwrap().task["supplemental_input"].is_null()
        {
            let mut question = action;
            question.as_object_mut().unwrap().remove("type");
            json!({"status":"needs_input","input_kind":"business_decision","summary":question.to_string(),"outputs":{}})
        } else {
            let action = if action["type"] == "clarify" {
                assert_eq!(
                    r.configured_task.as_ref().unwrap().task["supplemental_input"],
                    "tomorrow"
                );
                json!({"type":"clarify"})
            } else {
                action
            };
            let report = json!({"evidence_digest":request["evidence_digest"],"reason":message,"action":action});
            json!({"status":"completed","summary":"Read source","outputs":{"report":report}})
        };
        let turn = r.turn.id.clone();
        self.0.lock().unwrap().extend([
            O::Admitted {
                turn: turn.clone(),
                message: None,
                external_turn: Some(id()),
            },
            O::Consumed {
                turn: turn.clone(),
                message: None,
            },
            O::Message {
                turn: turn.clone(),
                key: id(),
                item: id(),
                kind: ConversationEventKind::Assistant,
                mode: MessageMode::Full,
                content: body.to_string(),
            },
            O::Terminal {
                turn,
                outcome: ports::ProviderTerminal::Completed,
                reason: "read".into(),
                quiescent: true,
            },
        ]);
        Ok(())
    }
    fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
        Ok(std::mem::take(&mut *self.0.lock().unwrap()))
    }
}

fn setup(path: &std::path::Path) -> (Engine, Value) {
    let mut e = engine(path);
    e.harness = Arc::new(Reader::default());
    let rules = policies(&e);
    let definition = |i: usize| {
        let doc = json!({"schema_version":6,"stages":[{"key":"read","name":"Inspect"}],
            "inputs":{"request":{"delivery_ref":"fixture-delivery-object:1"}},
            "steps":[{"key":"diagnose","name":"Read","stage":"read","task_instructions":"Propose a route with cited evidence",
                "harness_permission_ref":"builtin-permission-harness-confined-read:1",
                "sandbox_permission_ref":"builtin-permission-sandbox-read-only:1",
                "inputs":{"request":{"type":"source","source":{"step":"$input","port":"request"}}},
                "outputs":{"report":{"delivery_ref":"fixture-delivery-object:1"}},"executor":{"type":"agent","role_ref":ROLES[i]}}]});
        let draft = cmd(
            &e,
            "workflow.create",
            None,
            json!({"name":format!("Diagnose {i}"),"document":doc}),
        )
        .unwrap();
        cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap()["id"].clone()
    };
    let receiver = rules[1]["proposer_ref"].as_str().unwrap();
    let policy = json!({"enabled":true,"policy_id":"diagnose","baseline_ref":FLOW,"proposer_ref":rules[0]["proposer_ref"],
        "proposal_workflow_ref":definition(0),"required_skill_refs":["builtin-skill-agent-improvement:1"],
        "matching":{"sources":["workflow_failure"],"failure_kind":"technical"},
        "max_attempts":3,"diagnosis":{"delegates":{receiver:definition(1)}}});
    (e, policy)
}

fn fail(e: &Engine, message: &str, effect: &str) -> (Id, Id) {
    let pid = e.store.project_id().unwrap();
    let root = cmd(e, "workflow.start", Some(&pid), json!({})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    cmd(
        e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"capture"}),
    )
    .unwrap();
    let intent = e.pending_workflow_intents().unwrap().pop().unwrap();
    let mut failure:Error=serde_json::from_value(json!({"code":if message=="Retryable interruption" {"retryable_fixture".into()}else{id()},"message":message,
        "execution_failure":{"kind":"technical","effect":effect}})).unwrap();
    if message == "Sign-in required" {
        failure=failure.with_context("execution_preflight", json!({"gap":"credential","owner":"credential_owner","action":"configure_provider","grants_authority":false,"checked_at":12345}));
    }
    e.observe_workflow_intent(&intent, &Err(failure)).unwrap();
    for _ in 0..8 {
        e.evaluate_workflows().unwrap();
        if !e.pending_workflow_intents().unwrap().is_empty() {
            panic!("unexpected repeat");
        }
    }
    let request = requests(e)
        .into_iter()
        .find(|r| r.data["origin"]["instance_id"] == root)
        .unwrap_or_else(|| {
            panic!(
                "missing diagnosis {}",
                runtime(e, &root)["runtime"]["steps"][0]["failure"]
            )
        });
    assert_eq!(request.data["origin"]["failure"]["source_ref"], intent.id);
    (root, request.id)
}
fn answer(e: &Engine, run: &str) {
    let view = runtime(e, run);
    let instance = &view["runtime"];
    let step = &instance["steps"][0];
    if step["status"] != "waiting_input" {
        return;
    }
    let key = concurrency::ResourceKey::new("workflow_step", json!([run, step["id"]]).to_string());
    let revision = e.store.read_resources(&[key]).unwrap()[0].revision;
    let mut args = json!({"instance_id":run,"step":step["step"],"execution_id":step["id"],
        "plan_revision_id":instance["active_plan_revision_id"],"expected_step_revision":revision,
        "control_version":instance["control_version"],"input":"tomorrow"});
    assert!(cmd(e, "workflow.step.input", Some(run), args.clone()).is_err());
    let context = |user: &str, role| {
        InvocationContext::project_principal(
            user.into(),
            ProjectGrant {
                project_id: e.store.project_id().unwrap(),
                role,
                version: 1,
            },
        )
        .unwrap()
    };
    let ask = Command {
        command_id: id(),
        target: Some(run.into()),
        expected_revision: view["record"]["revision"].as_u64(),
        payload: json!({"operation":"workflow.step.input","reason":"Choose the reviewed deadline",
        "plan_revision_id":instance["active_plan_revision_id"],"arguments":args}),
    };
    let request = e
        .execute_in_context(
            "workflow.decision.request",
            ask,
            &context("owner", ProjectRole::Operator),
        )
        .unwrap();
    let target = request["id"].as_str().unwrap();
    let decision = e
        .execute_in_context(
            "workflow.decision.resolve",
            Command {
                command_id: id(),
                target: Some(target.into()),
                expected_revision: Some(
                    e.store
                        .snapshot()
                        .unwrap()
                        .configuration(target)
                        .unwrap()
                        .revision,
                ),
                payload: json!({"approved":true,"reason":"Allow one more day"}),
            },
            &context("reviewer", ProjectRole::Approver),
        )
        .unwrap();
    args["decision_ref"] = decision["decision_ref"].clone();
    let mut changed = args.clone();
    changed["input"] = json!("today");
    assert!(cmd(e, "workflow.step.input", Some(run), changed).is_err());
    cmd(e, "workflow.step.input", Some(run), args).unwrap();
}
fn finish(e: &Engine, request: &str) -> Value {
    for _ in 0..96 {
        drive_manager(e);
        let row = load(e, json!({"id":request}))["data"].clone();
        if row["origin"]["failure"]["message"] == "Which deadline applies?"
            && let Some(run) = row["proposal_execution_id"].as_str()
        {
            answer(e, run);
        }
        assert_eq!(row["lifecycle"]["can_write"], false);
        if row["lifecycle"]["archivable"] == true {
            assert_eq!(
                row["status"], "finished",
                "{} {:?}",
                row["reason"], row["last_feedback"]
            );
            assert!(row["adoption"].is_null());
            return row;
        }
    }
    let row = load(e, json!({"id":request}));
    panic!(
        "no decision {} {}",
        row["data"]["status"], row["data"]["reason"]
    );
}

#[test]
fn t03_held_out_failures_reach_authorized_readers_without_preselected_codes() {
    let temp = tempfile::tempdir().unwrap();
    let (e, policy) = setup(temp.path());
    let mut mixed = policy.clone();
    mixed["failure_code"] = json!("known");
    assert!(save(&e, &mixed, 0).is_err());
    save(&e, &policy, 0).unwrap();
    for (message, expected, count) in [
        ("Unexpected reply", "escalate", 1),
        ("Sign-in required", "preflight", 0),
        ("Report contains a cached record", "workflow", 1),
        ("Review missed the currency rule", "skill", 2),
        ("Missing capture?", "verify_existing", 1),
        ("No supported comparison", "platform_review", 1),
        ("Which deadline applies?", "clarify", 1),
    ] {
        let (root, request) = fail(&e, message, "not_applied");
        cmd(
            &e,
            "workflow.cancel",
            Some(&root),
            json!({"reason":"Close isolated source"}),
        )
        .unwrap();
        let facts = finish(&e, &request);
        assert_eq!(facts["diagnosis"]["route"], expected, "{message}");
        let rounds = facts["rounds"].as_array().unwrap();
        assert_eq!(rounds.len(), count);
        for r in rounds {
            assert_eq!(r["receipt"]["read_only"], true);
            assert_eq!(r["receipt"]["agent_revision_id"], r["from"]);
            assert!(r["receipt"]["output_id"].is_string());
        }
        if count == 2 {
            assert_ne!(rounds[0]["from"], rounds[1]["from"]);
        }
        if expected == "preflight" {
            assert_eq!(facts["escalation"]["owner"], "credential_owner");
        }
        if expected == "clarify" {
            let answer = &facts["diagnosis"]["decision"];
            assert_eq!(answer["options"].as_array().unwrap().len(), 2);
            assert_eq!(answer["answer"], "tomorrow");
            assert!(answer["decision_ref"].is_string());
        }
    }
    assert_eq!(requests(&e).len(), 7);
}

#[test]
fn t04_unconfirmed_results_and_excess_handoffs_escalate_just_once() {
    let temp = tempfile::tempdir().unwrap();
    let (e, mut policy) = setup(temp.path());
    save(&e, &policy, 0).unwrap();
    for (message, code) in [
        ("Pass it back", "cycle"),
        ("Send elsewhere", "unauthorized"),
        ("Review missed the currency rule", "limit"),
    ] {
        if code == "limit" {
            policy["max_attempts"] = json!(1);
            save(&e, &policy, 1).unwrap();
        }
        let (root, id) = fail(&e, message, "not_applied");
        cmd(
            &e,
            "workflow.cancel",
            Some(&root),
            json!({"reason":"Close isolated source"}),
        )
        .unwrap();
        let facts = finish(&e, &id);
        assert_eq!(facts["diagnosis"]["code"], code);
        assert!(facts["escalation"]["id"].is_string());
        assert_eq!(
            facts["rounds"].as_array().unwrap().len(),
            if code == "cycle" { 2 } else { 1 }
        );
    }
    let (root, id) = fail(&e, "Lost external response", "unknown");
    let facts = finish(&e, &id);
    assert_eq!(facts["diagnosis"]["route"], "reconcile");
    assert!(facts["rounds"].as_array().unwrap().is_empty());
    for _ in 0..5 {
        drive_manager(&e);
    }
    assert_eq!(load(&e, json!({"id":id}))["data"], facts);
    assert!(e.pending_workflow_intents().unwrap().is_empty());
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["id"],
        facts["origin"]["execution_id"]
    );
}

#[test]
fn t04_only_the_pre_authorized_driver_can_retry_and_report_real_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let (e, mut policy) = setup(temp.path());
    let mut doc = e
        .store
        .snapshot()
        .unwrap()
        .configuration(FLOW)
        .unwrap()
        .data
        .clone();
    doc["scheduling"] = json!({"max_concurrency":1,"max_actions_per_tick":16,"lease_seconds":60,"max_retries":1,"retry_error_codes":["retryable_fixture"]});
    doc["steps"][0]["confirmation"] = json!("automatic");
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"Recover receipt","document":doc}),
    )
    .unwrap();
    let flow = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    policy["baseline_ref"] = flow["id"].clone();
    cmd(&e,"project.configuration.update",e.store.project_id().as_deref(),json!({"workflow_ref":flow["id"],"role_agent_bindings":{},
        "harness_permission_ref":"builtin-permission-harness-full-access:2","sandbox_permission_ref":"builtin-permission-sandbox-full-access:2",
        "orchestration":{"mode":"manual"}})).unwrap();
    save(&e, &policy, 0).unwrap();
    let (root, request) = fail(&e, "Retryable interruption", "not_applied");
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust"}),
    )
    .unwrap();
    let result = finish(&e, &request);
    assert_eq!(result["diagnosis"]["route"], "recovered");
    assert_eq!(
        result["diagnosis"]["retry_of"],
        result["origin"]["execution_id"]
    );
    assert_eq!(
        result["diagnosis"]["input_digest"],
        result["origin"]["input_digest"]
    );
    assert!(result["diagnosis"]["outputs"]["receipt"].is_string());
    assert!(result["rounds"].as_array().unwrap().is_empty());
    assert_eq!(requests(&e).len(), 1);
}
