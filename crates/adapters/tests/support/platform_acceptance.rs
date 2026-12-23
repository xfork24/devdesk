//! What the platform ran itself it also accepts, when its rules hold. The manager is asked
//! for judgement, not to confirm what was already checked.
use super::manager_actions::{
    Move, Script, call, drive, drive_until, inspect, managed, offered, records,
};
use super::*;

/// Dispatches what is offered and accepts nothing.
fn dispatching() -> Arc<Script> {
    Script::new(
        |turn| {
            if turn.replies.len() % 2 == 1 {
                return inspect(turn);
            }
            match offered(turn)["available"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["operation"] == "workflow.step.dispatch")
            {
                Some(entry) => call(entry, json!({"reason":"按清单处理"})),
                None => Move::End,
            }
        },
        |_, _| unreachable!(),
    )
}

/// Two platform steps in a row, each of which must have captured `passed: true`.
fn captures(passed: bool) -> Value {
    let step = |key: &str, dependencies: Value| {
        json!({"key":key,"name":key,"stage":"work","dependencies":dependencies,
            "executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
                "arguments":{"material":{"type":"constant","value":{"passed":passed}}},
                "output_mapping":{"result":"/inputs/material"}},
            "completion":{"op":"equals","source":{"step":key,"port":"result","pointer":"/passed"},"value":true},
            "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}})
    };
    json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],
        "steps":[step("first", json!([])), step("second", json!(["first"]))]})
}

fn accepted_by(e: &Engine) -> Vec<Value> {
    records(e, "workflow_decision")
        .into_iter()
        .filter(|row| row.data["operation"] == "accept")
        .map(|row| row.data["actor"]["kind"].clone())
        .collect()
}

#[test]
fn a_tool_step_that_meets_its_rules_needs_no_manager_turn() {
    let directory = tempfile::tempdir().unwrap();
    let script = dispatching();
    let (e, root, _) = managed(directory.path(), &script, captures(true));
    let steps = || runtime(&e, &root)["runtime"]["steps"].clone();
    drive_until(&e, || steps()[1]["status"] == "completed");
    let done = steps();
    assert_eq!(done[0]["status"], "completed", "{done}");
    assert_eq!(done[1]["status"], "completed", "{done}");
    assert_eq!(accepted_by(&e), ["coordinator", "coordinator"]);
    // No turn was spent on a result the platform had already checked.
    for wakeup in script.wakeups() {
        let entries = wakeup["possible_actions"]["available"].as_array().unwrap();
        assert!(
            entries
                .iter()
                .all(|entry| entry["operation"] != "workflow.step.accept"),
            "{}",
            wakeup["possible_actions"]
        );
    }
}

#[test]
fn a_tool_step_that_misses_a_rule_still_wakes_the_manager() {
    let directory = tempfile::tempdir().unwrap();
    let script = dispatching();
    let (e, root, _) = managed(directory.path(), &script, captures(false));
    let first = || runtime(&e, &root)["runtime"]["steps"][0].clone();
    drive_until(&e, || first()["status"] == "awaiting_acceptance");
    let before = script.wakeups().len();
    drive_until(&e, || script.wakeups().len() > before);
    assert!(script.wakeups().len() > before);
    drive(&e, 4);
    assert_eq!(first()["status"], "awaiting_acceptance");
    assert!(accepted_by(&e).is_empty());
}

#[test]
fn a_person_who_drives_the_workflow_still_decides_alone() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(&e, captures(true));
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"first"}),
    )
    .unwrap();
    for _ in 0..4 {
        drive_manager(&e);
    }
    let first = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(first["status"], "awaiting_acceptance", "{first}");
}
