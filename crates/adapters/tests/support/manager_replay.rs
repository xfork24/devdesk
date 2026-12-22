//! The recorded misuse of the last pilot, one entry at a time. The tests run over the
//! files, so a record added later is replayed without a new test.
use super::manager_actions::{
    ANALYST, Move, Script, agent_step, assert_callable, call, corpus, drive_until, inspect,
    managed, offered, tool_schemas,
};
use super::*;
use std::sync::Mutex;

/// Refusals a worker or a package check gave. Each is replayed over the same file where
/// its rule lives; a new kind of tool has to be placed here or be a manager tool.
const REPLAYED_ELSEWHERE: &[(&str, &str)] = &[
    ("bash", "devdesk-adapters harness::environment"),
    ("write", "devdesk-adapters harness::environment"),
    ("devdesk_material_process", "devdesk-core step_inputs"),
    (
        "devdesk_spec_lint",
        "the message names the field, checked below",
    ),
    (
        "devdesk_workflow_delegation_offer",
        "devdesk-adapters domain_packages::manifest",
    ),
];

/// A reviewed root whose later check stopped with a gap: it has a completed producer, an
/// accepted review, a failure to recover and a step that cannot start.
fn scene() -> Value {
    let approve = |value: bool| json!({"op":"equals","source":{"step":"review","port":"result","pointer":"/approve"},"value":value});
    json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
        agent_step("write", ANALYST, json!({})),
        agent_step("review", "software-development.role-reviewer:2", json!({"dependencies":["write"],"completion":approve(true)})),
        agent_step("check", "software-development.role-tester:2", json!({"dependencies":["review"],"task_instructions":"Verify independently."})),
        {"key":"finish","name":"finish","stage":"work","executor":{"type":"control"},"dependencies":["check"],"confirmation":"human"}],
        "review_policies":{"review":{"review_step":"review","rejected_when":approve(false),"rework_policy":"repair","allow_human_approval":false}},
        "rework_policies":{"repair":{"entry_step":"write","allowed_targets":["producer_step"],"max_reworks":2}}})
}
fn gap(text: &str) -> String {
    json!({"status":"needs_manager","summary":text,"recovery":{"diagnosis":text,"attempted_actions":["核对已有材料"]}}).to_string()
}
fn worker(task: &Value, finding: &str) -> String {
    if task.to_string().contains("Verify independently.") {
        gap(finding)
    } else {
        json!({"status":"completed","summary":"完成","outputs":{"result":{"approve":true}}})
            .to_string()
    }
}

/// The replies of the turn that is open now, as the provider received them.
fn replies(script: &Script) -> Vec<Value> {
    let turns = script.turns.lock().unwrap();
    turns
        .values()
        .flat_map(|turn| &turn.replies)
        .map(|reply| json!(reply))
        .collect()
}

/// The wrong call of one record, against the scene. `None` when the record carries no hint
/// beyond its tool: then the tool is called without what it requires.
fn wrong_call(record: &Value, method: &str, root: &Value) -> Value {
    let steps = &root["steps"];
    let step = |index: usize| {
        let execution = &steps[index]["execution"];
        json!({"instance_id":root["record"]["id"],"plan_revision_id":root["runtime"]["active_plan_revision_id"],
            "expected_revision":root["record"]["revision"],"control_version":root["runtime"]["control_version"],
            "step":execution["step"],"execution_id":execution["id"],"expected_step_revision":steps[index]["step_revision"]})
    };
    let mut arguments = match method {
        "workflow.step.rework" => step(0),
        "workflow.step.input" | "workflow.step.retry" => step(1),
        _ => {
            json!({"instance_id":root["record"]["id"],"plan_revision_id":root["runtime"]["active_plan_revision_id"]})
        }
    };
    match (method, record["code"].as_str().unwrap_or_default()) {
        ("workflow.step.rework", "human_decision_required") => {
            arguments["decision_ref"] = json!("manager-made-this-up");
            arguments["reason"] = json!("按意见返工");
        }
        ("workflow.step.rework", _) => arguments["reason"] = json!("建议再完善"),
        ("workflow.step.input", _) => arguments["input"] = json!("我来替业务方回答"),
        ("workflow.rework.preview", _) => {
            arguments["rework"] = json!({"policy":"repair","target":"producer_step","review_instance_id":root["record"]["id"],
                "review_execution_id":steps[1]["execution"]["id"],"report_output_id":steps[1]["execution"]["outputs"]["result"],
                "producer_output_id":steps[0]["execution"]["outputs"]["result"],"assessment":"a","acceptance_requirements":"b"});
        }
        ("workflow.change.preview", _) => {
            arguments["changeset"] = json!({"plan_revision_id":arguments["plan_revision_id"],"reason":"评审建议",
                "operations":[{"type":"remove_step","node_id":steps[1]["execution"]["node_id"]}]});
        }
        ("workflow.controller.wait", _) => {
            arguments["delivery_id"] = root["delivery_id"].clone();
            arguments["summary"] = json!("等待结果");
        }
        ("workflow.inspect", _) => arguments = json!({"instance_id":"another-root"}),
        ("workflow.outputs.read", "invalid_params") => {
            arguments["ids"] = json!([steps[0]["execution"]["outputs"]["result"]]);
            arguments["pointer"] = steps[0]["execution"]["outputs"]["result"].clone();
        }
        ("workflow.outputs.read", _) => arguments["ids"] = json!(["not-an-output"]),
        _ => {}
    }
    arguments
}

#[test]
fn every_recorded_wrong_call_is_off_the_list_or_answered_with_one_that_works() {
    let schemas = tool_schemas();
    let recorded: Vec<Value> = serde_json::from_str(&corpus("tool-errors.json")).unwrap();
    let mut wrong = vec![];
    for (index, record) in recorded.iter().enumerate() {
        let tool = record["tool"].as_str().unwrap();
        let method = schemas
            .keys()
            .find(|name| tool == format!("devdesk_{}", name.replace('.', "_")));
        match method.filter(|name| devdesk_core::is_control_tool(name)) {
            Some(method) => wrong.push((index, record.clone(), method.clone())),
            None => {
                let (_, place) = REPLAYED_ELSEWHERE
                    .iter()
                    .find(|(known, _)| *known == tool)
                    .unwrap_or_else(|| panic!("record {index}: say where {tool} is replayed"));
                if tool == "devdesk_spec_lint" {
                    let message = record["message"].as_str().unwrap();
                    assert!(
                        message.contains("cases[")
                            || message.contains("缺少")
                            || message.contains("service"),
                        "record {index} ({place}): {message}"
                    );
                }
            }
        }
    }
    assert!(wrong.len() >= 20, "the pilot recorded more than that");

    let directory = tempfile::tempdir().unwrap();
    let next = Arc::new(Mutex::new(None::<(String, Value)>));
    let queued = next.clone();
    let script = Script::new(
        move |turn| {
            if let Some((method, arguments)) = queued.lock().unwrap().take() {
                return Move::Call(method, arguments);
            }
            // Until the scene stands the manager follows its list; then it is told what to do.
            let actions = offered(turn);
            let ready = actions["available"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| matches!(entry["kind"].as_str(), Some("dispatch" | "accept")))
                .cloned();
            match ready {
                Some(_) if turn.replies.len() % 2 == 1 => inspect(turn),
                Some(entry) => call(&entry, json!({"reason":"按清单处理"})),
                None if actions["available"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["kind"] == "continue") =>
                {
                    Move::Hold
                }
                // The worker needs the slot; its result wakes the manager.
                None => Move::End,
            }
        },
        |_, task| worker(task, "缺少下载凭据"),
    );
    let (e, root, _) = managed(directory.path(), &script, scene());
    let view = || {
        let mut view = e
            .query("workflow.inspect", &json!({"id":root,"limit":8}), 1)
            .unwrap();
        view["delivery_id"] = script.wakeups().last().unwrap()["delivery_id"].clone();
        view
    };
    drive_until(&e, || {
        runtime(&e, &root)["runtime"]["steps"][2]["status"] == "failed"
    });
    drive_until(&e, || {
        script
            .turns
            .lock()
            .unwrap()
            .values()
            .any(|turn| turn.holding())
    });
    for (index, record, method) in wrong {
        let before = replies(&script).len();
        let arguments = wrong_call(&record, &method, &view());
        *next.lock().unwrap() = Some((method.clone(), arguments));
        script.release();
        drive_until(&e, || replies(&script).len() > before);
        let receipt = replies(&script)
            .pop()
            .filter(|_| replies(&script).len() > before)
            .unwrap_or_else(|| panic!("record {index}: {method} not answered"));
        let label = format!("record {index} {method} {}: {receipt}", record["code"]);
        assert_eq!(receipt["success"], false, "{label}");
        let instead = &receipt["error"]["alternatives"];
        if method == "workflow.outputs.read" {
            assert!(
                instead["readable"][0]["output_ids"][0].is_string(),
                "{label}"
            );
            continue;
        }
        let works = instead["available"]
            .as_array()
            .unwrap_or_else(|| panic!("{label}"));
        assert!(
            !works.is_empty() || !instead["waiting"].as_array().unwrap().is_empty(),
            "{label}"
        );
        for entry in works {
            assert_callable(&schemas, entry, &root);
        }
        // Advice and plan changes stay apart, and a passed review is not up for rejection.
        assert!(works.iter().all(|entry| {
            !matches!(
                entry["operation"].as_str(),
                Some("workflow.change.preview" | "workflow.rework.preview")
            )
        }));
        drive_until(&e, || {
            script
                .turns
                .lock()
                .unwrap()
                .values()
                .any(|turn| turn.holding())
        });
    }
}

/// Every recorded failure that was a report by the step itself, in order: the manager tries
/// to run it again on the same basis, is refused, explains once, and the next report on the
/// same basis leaves only a new fact, a person or the producing step.
#[test]
fn a_recorded_gap_is_not_run_again_on_the_same_basis() {
    let rows: Vec<Value> = serde_json::from_str(&corpus("failures.json")).unwrap();
    let gaps = rows
        .iter()
        .filter(|row| row["code"] == "needs_manager")
        .map(|row| row["message"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert!(gaps.len() >= 9);
    // A step may be retried ten times at most, and each gap here takes two.
    for part in gaps.chunks(4) {
        replay_gaps(part);
    }
}

fn replay_gaps(gaps: &[String]) {
    let directory = tempfile::tempdir().unwrap();
    let next = Arc::new(Mutex::new(None::<(String, Value)>));
    let queued = next.clone();
    let findings = gaps.to_vec();
    let script = Script::new(
        move |turn| match queued.lock().unwrap().take() {
            Some((method, arguments)) => Move::Call(method, arguments),
            // The worker needs the slot once a call was accepted.
            None if turn.replies.last().is_some_and(|reply| reply.success) => Move::End,
            None => Move::Hold,
        },
        // Two reports per recorded gap: the first one, and the one after an explanation.
        move |nth, _| gap(&findings[(nth / 2) % findings.len()]),
    );
    let step = agent_step(
        "check",
        ANALYST,
        json!({"budget":{"timeout_seconds":600,"max_turns":32,"retry_limit":10}}),
    );
    let (e, root, id) = managed(
        directory.path(),
        &script,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[step]}),
    );
    let holding = || {
        script
            .turns
            .lock()
            .unwrap()
            .values()
            .any(|turn| turn.holding())
    };
    let try_call = |method: &str, extra: (&str, &str)| -> Value {
        let view = e.query("workflow.inspect", &json!({"id":root}), 1).unwrap();
        let execution = &view["steps"][0]["execution"];
        let mut arguments = json!({"instance_id":root,"plan_revision_id":view["runtime"]["active_plan_revision_id"],
            "expected_revision":view["record"]["revision"],"control_version":view["runtime"]["control_version"],
            "step":"check","execution_id":execution["id"],"expected_step_revision":view["steps"][0]["step_revision"]});
        arguments[extra.0] = json!(extra.1);
        drive_until(&e, holding);
        let before = replies(&script).len();
        *next.lock().unwrap() = Some((method.into(), arguments));
        script.release();
        drive_until(&e, || replies(&script).len() > before);
        replies(&script).pop().unwrap()
    };
    let reported = |count: usize| {
        script.worked.lock().unwrap().len() == count
            && runtime(&e, &root)["runtime"]["steps"][0]["status"] == "failed"
    };
    let started = try_call("workflow.step.dispatch", ("reason", "开始核对"));
    assert_eq!(started["success"], true, "{}", started["error"]);
    for (index, gap) in gaps.iter().enumerate() {
        let turn = 2 * index;
        drive_until(&e, || reported(turn + 1));
        assert!(reported(turn + 1), "row {index}");
        let again = try_call("workflow.step.retry", ("reason", "原样再跑一次"));
        assert_eq!(again["success"], false, "row {index}");
        assert_eq!(
            again["error"]["code"], "same_cause_unchanged",
            "row {index}: {}",
            again["error"]
        );
        let message = again["error"]["message"].as_str().unwrap();
        assert!(
            message.contains(gap.as_str()),
            "the refusal names what is missing"
        );
        let explained = try_call(
            "workflow.step.input",
            ("input", &format!("第 {index} 项的已签依据")),
        );
        assert_eq!(
            explained["success"], true,
            "row {index}: {}",
            explained["error"]
        );
        drive_until(&e, || reported(turn + 2));
        let words = try_call(
            "workflow.step.input",
            ("input", &format!("第 {index} 项换个说法")),
        );
        assert_eq!(
            words["error"]["code"], "same_cause_unchanged",
            "row {index}: {words}"
        );
        let view = e.query("workflow.inspect", &json!({"id":root}), 1).unwrap();
        assert_eq!(view["steps"][0]["recovery"]["kind"], "same_cause");
        assert_eq!(
            view["steps"][0]["actions"]["retry"]["allowed"], true,
            "a person may always retry"
        );
        // Something new was said: the step may go on.
        let epoch = super::manager_actions::controller(&e, &id)["epoch"].clone();
        cmd(
            &e,
            "orchestration.input",
            Some(&id),
            json!({"epoch":epoch,"input":format!("第 {index} 项的新事实")}),
        )
        .unwrap();
        let after = try_call(
            "workflow.step.input",
            ("input", &format!("第 {index} 项的新事实已到")),
        );
        assert_eq!(after["success"], true, "row {index}: {}", after["error"]);
    }
}

#[test]
fn an_unavailable_dependency_stays_retryable() {
    let rows: Vec<Value> = serde_json::from_str(&corpus("failures.json")).unwrap();
    let technical = rows
        .iter()
        .filter(|row| row["kind"] == "technical" && row["code"] == "blocked")
        .collect::<Vec<_>>();
    assert!(!technical.is_empty());
    for row in technical {
        let failure = WorkflowFailure {
            code: "runtime_image_unavailable".into(),
            message: row["message"].as_str().unwrap().into(),
            source_ref: "call".into(),
            kind: ExecutionFailureKind::Technical,
            effect: ExecutionFailureEffect::NotApplied,
        };
        assert!(failure.automatic_retry_safe(), "{row}");
    }
}
