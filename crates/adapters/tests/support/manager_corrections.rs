//! A manager that does not agree with an offered repeat says so and stops, and a word of the
//! operator reaches the steps a rework has already lined up.
use super::manager_actions::{
    ANALYST, Move, Script, agent_step, call, controller, drive, drive_until, inspect, managed,
    offered, records,
};
use super::*;

const REASON: &str = "核对了执行记录：输入本身缺一张表，重试不会改变结果，需要业务方补交";

#[test]
fn a_manager_that_disputes_a_rework_stops_with_its_reason() {
    let directory = tempfile::tempdir().unwrap();
    let script = Script::new(
        |turn| {
            let refusal = turn
                .replies
                .iter()
                .find_map(|reply| reply.error.as_ref())
                .cloned();
            if turn.replies.last().is_some_and(|reply| {
                let value = reply.structured_content.as_ref();
                value.is_some_and(|value| {
                    value["status"] == "stopped" || value["status"] == "waiting"
                })
            }) {
                return Move::End;
            }
            if let Some(refusal) = refusal {
                // The refusal carries the call that stops with a reason.
                let mut stop = refusal["context"][0]["details"]["stop_and_explain"].clone();
                assert!(stop["waiting_for"][0].is_string(), "{refusal}");
                stop["summary"] = json!(REASON);
                return Move::Call("workflow.controller.wait".into(), stop);
            }
            let actions = offered(turn);
            match actions["available"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["operation"] == "workflow.step.dispatch")
            {
                Some(entry) if turn.replies.is_empty() => {
                    call(entry, json!({"reason":"按清单处理"}))
                }
                _ if turn.replies.len() % 2 == 1 => inspect(turn),
                _ => call(&actions["wait"], json!({"summary":"等待"})),
            }
        },
        |_, _| {
            json!({"status":"needs_manager","summary":"输入不全","recovery":{"diagnosis":"缺一张表","attempted_actions":["查找"]}})
                .to_string()
        },
    );
    let document = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],
        "steps":[agent_step("write", ANALYST, json!({}))]});
    let (e, root, id) = managed(directory.path(), &script, document);
    drive_until(&e, || controller(&e, &id)["run_state"] == "needs_attention");
    let row = controller(&e, &id);
    let calls = records(&e, "controller_tool_call")
        .iter()
        .map(|row| json!([row.data["method"], row.data["status"], row.data["error"]]))
        .collect::<Vec<_>>();
    assert_eq!(row["run_state"], "needs_attention", "{calls:?}");
    assert_eq!(row["reason"], REASON);
    // It stays stopped: nobody wakes it to hear the same answer, and the step is untouched.
    let turns = script.wakeups().len();
    drive(&e, 6);
    assert_eq!(script.wakeups().len(), turns);
    let steps = runtime(&e, &root)["runtime"]["steps"].clone();
    assert_eq!(steps[0]["round"], 1);
    assert_eq!(script.worked.lock().unwrap().len(), 1);
}

#[test]
fn a_later_correction_reaches_steps_that_already_exist() {
    const CORRECTION: &str = "更正：缺的是末行合计，不是表头";
    let directory = tempfile::tempdir().unwrap();
    let script = Script::new(
        |turn| {
            if turn.replies.len() % 2 == 1 {
                return inspect(turn);
            }
            let actions = offered(turn);
            let entries = actions["available"].as_array().unwrap();
            let refuted = entries
                .iter()
                .find(|entry| entry["kind"] == "contradicted_review");
            match refuted.or_else(|| {
                entries
                    .iter()
                    .find(|entry| entry["kind"] != "agent_diagnosis")
            }) {
                None => Move::End,
                Some(entry) => {
                    let cite = entry["evidence"]["execution_id"]
                        .as_str()
                        .unwrap_or_default();
                    call(
                        entry,
                        json!({"reason":format!("{cite} 指出表头缺失，按清单处理")}),
                    )
                }
            }
        },
        |n, task| {
            let checks = task["task"]["step"] == "check"
                || task.to_string().contains("Verify independently.");
            if checks && n < 4 {
                json!({"status":"needs_manager","summary":"发现缺陷","recovery":{"diagnosis":"表头缺失","attempted_actions":["复算"]}})
            } else {
                json!({"status":"completed","summary":"完成","outputs":{"result":{"approve":true}}})
            }
            .to_string()
        },
    );
    let approve = |value: bool| json!({"op":"equals","source":{"step":"review","port":"result","pointer":"/approve"},"value":value});
    let document = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
        agent_step("write", ANALYST, json!({})),
        agent_step("review", "software-development.role-reviewer:2",
            json!({"dependencies":["write"],"completion":approve(true)})),
        agent_step("check", "software-development.role-tester:2",
            json!({"dependencies":["review"],"task_instructions":"Verify independently."}))],
        "review_policies":{"review":{"review_step":"review","rejected_when":approve(false),"rework_policy":"repair","allow_human_approval":false}},
        "rework_policies":{"repair":{"entry_step":"write","allowed_targets":["producer_step"],"max_reworks":2}}});
    let (e, root, id) = managed(directory.path(), &script, document);
    let step = |n: usize| runtime(&e, &root)["runtime"]["steps"][n].clone();
    drive_until(&e, || step(1)["round"] == 2);
    let calls = records(&e, "controller_tool_call")
        .iter()
        .map(|row| json!([row.data["method"], row.data["status"], row.data["error"]]))
        .collect::<Vec<_>>();
    assert_eq!(step(1)["round"], 2, "{calls:?}");
    assert_eq!(step(1)["status"], "queued", "the review waits for the work");
    assert!(step(1)["rework"]["assessment"]["operator_inputs"].is_null());
    let row = controller(&e, &id);
    cmd(
        &e,
        "orchestration.input",
        Some(&id),
        json!({"epoch":row["epoch"],"input":CORRECTION}),
    )
    .unwrap();
    drive_until(&e, || step(1)["status"] == "completed");
    let review = step(1);
    assert_eq!(review["status"], "completed");
    let words = &review["rework"]["assessment"]["operator_inputs"];
    assert_eq!(words[0]["input"], CORRECTION, "{review}");
    assert_eq!(words.as_array().unwrap().len(), 1);
    let worked = script.worked.lock().unwrap();
    assert!(
        worked.last().unwrap().to_string().contains(CORRECTION),
        "the reviewer reads the words themselves"
    );
}

/// Two reviews passed. The acceptance step is a review of its own, whose report can only state
/// a pass, so it tells its manager what is wrong and delivers nothing.
#[test]
fn an_acceptance_that_cannot_report_a_refusal_sends_the_reviewed_work_back() {
    let directory = tempfile::tempdir().unwrap();
    let script = Script::new(
        |turn| {
            if turn.replies.len() % 2 == 1 {
                return inspect(turn);
            }
            let actions = offered(turn);
            let entries = actions["available"].as_array().unwrap();
            let refuted = entries.iter().find(|entry| {
                entry["kind"] == "contradicted_review" && entry["arguments"]["step"] == "build"
            });
            match refuted.or_else(|| {
                entries
                    .iter()
                    .find(|entry| entry["kind"] != "agent_diagnosis")
            }) {
                None => Move::End,
                Some(entry) => {
                    let cite = entry["evidence"]["execution_id"]
                        .as_str()
                        .unwrap_or_default();
                    call(
                        entry,
                        json!({"reason":format!("{cite} 指出缺少测试回执，按清单处理")}),
                    )
                }
            }
        },
        |_, task| {
            let accepts = task["task"]["step"] == "accept"
                || task.to_string().contains("Accept independently.");
            if accepts {
                json!({"status":"needs_manager","summary":"不通过","recovery":{"diagnosis":"缺少测试回执","attempted_actions":["核对回执"]}})
            } else {
                json!({"status":"completed","summary":"完成","outputs":{"result":{"approve":true}}})
            }
            .to_string()
        },
    );
    let approve = |step: &str, value: bool| json!({"op":"equals","source":{"step":step,"port":"result","pointer":"/approve"},"value":value});
    const REVIEWER: &str = "software-development.role-reviewer:2";
    const TESTER: &str = "software-development.role-tester:2";
    let document = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
        agent_step("design", ANALYST, json!({})),
        agent_step("review", REVIEWER, json!({"dependencies":["design"],"completion":approve("review", true)})),
        agent_step("build", ANALYST, json!({"dependencies":["review"]})),
        agent_step("verify", REVIEWER, json!({"dependencies":["build"],"completion":approve("verify", true)})),
        agent_step("accept", TESTER, json!({"dependencies":["verify"],"task_instructions":"Accept independently."}))],
        "review_policies":{
            "review":{"review_step":"review","rejected_when":approve("review", false),"rework_policy":"design","allow_human_approval":false},
            "verify":{"review_step":"verify","rejected_when":approve("verify", false),"rework_policy":"build","allow_human_approval":false},
            "accept":{"review_step":"accept","rejected_when":{"op":"exists","source":{"step":"accept","port":"result","pointer":"/remodel"}},"rework_policy":"remodel","allow_human_approval":true}},
        "rework_policies":{
            "design":{"entry_step":"design","allowed_targets":["producer_step"],"max_reworks":2},
            "build":{"entry_step":"build","allowed_targets":["producer_step"],"max_reworks":2},
            "remodel":{"entry_step":"design","allowed_targets":["producer_step"],"max_reworks":2}}});
    let (e, root, _) = managed(directory.path(), &script, document);
    let step = |n: usize| runtime(&e, &root)["runtime"]["steps"][n].clone();
    drive_until(&e, || {
        step(3)["round"] == 2 && step(3)["status"] == "completed"
    });
    let calls = records(&e, "controller_tool_call")
        .iter()
        .map(|row| json!([row.data["method"], row.data["status"], row.data["error"]]))
        .collect::<Vec<_>>();
    assert_eq!(step(2)["round"], 2, "{calls:?}");
    assert_eq!(step(3)["status"], "completed", "{calls:?}");
    let evidence = &step(2)["rework"]["assessment"]["contradicts_review"];
    assert_eq!(evidence["kind"], "independent_recheck");
    assert_eq!(evidence["accepted_review"]["step"], "verify");
    // The signed design and its review were never in question.
    assert_eq!(step(0)["round"], 1);
    assert_eq!(step(1)["round"], 1);
}
