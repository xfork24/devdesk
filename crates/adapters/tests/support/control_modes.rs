//! V17. Compare identical public control requests without ticking the selected driver.
use super::*;

fn checked(
    e: &Engine,
    root: &str,
    mode: &str,
    method: &str,
    target: &str,
    payload: Value,
) -> Value {
    let before = e.store.snapshot().unwrap();
    let revision = before.configuration(target).unwrap().revision;
    let current = Command {
        command_id: id(),
        target: Some(target.into()),
        expected_revision: Some(revision),
        payload,
    };
    let principal = |name: &str, role| {
        let grant = ProjectGrant {
            project_id: e.store.project_id().unwrap(),
            role,
            version: 1,
        };
        InvocationContext::project_principal(name.into(), grant).unwrap()
    };
    let auditor = principal("reader", ProjectRole::Auditor);
    let denied = e
        .execute_in_context(method, current.clone(), &auditor)
        .unwrap_err();
    assert_eq!(denied.code, "permission_denied", "{mode} {method}");
    let (subject, role) = match method {
        "workflow.pause" | "workflow.resume" | "workflow.decision.request" => {
            ("alice", Some(ProjectRole::Operator))
        }
        "workflow.decision.resolve" => ("bob", Some(ProjectRole::Approver)),
        _ => ("local-engine", None),
    };
    let signer = role.map(|role| principal(subject, role));
    let issue = |cmd| match &signer {
        Some(ctx) => e.execute_in_context(method, cmd, ctx),
        None => e.execute(method, cmd),
    };
    let mut old = current.clone();
    old.expected_revision = Some(revision - 1);
    let stale = issue(old).unwrap_err();
    assert_eq!(stale.code, "revision_conflict", "{mode} {method}");
    assert_eq!(
        e.store.snapshot().unwrap().events.len(),
        before.events.len()
    );
    let receipt = issue(current.clone()).unwrap_or_else(|err| panic!("{mode} {method}: {err:?}"));
    assert_eq!(issue(current.clone()).unwrap(), receipt);
    let mut changed = current.clone();
    changed.payload["reason"] = json!("different request");
    let conflict = issue(changed).unwrap_err();
    assert_eq!(conflict.code, "invalid_params", "{mode} {method}");
    let after = e.store.snapshot().unwrap();
    let appended = &after.events[before.events.len()..];
    // A command also emits runtime and resource notifications.
    let mut commits = appended.iter().filter(|v| v.kind == method);
    let event = commits.next().unwrap();
    assert!(commits.next().is_none());
    assert_eq!(event.target, target);
    let detail = serde_json::from_str::<Value>(&event.detail).unwrap();
    assert_eq!(detail["command_id"], current.command_id);
    assert_eq!(detail["actor"]["kind"], "human");
    let mut contexts = after
        .governance
        .iter()
        .filter(|r| r.r#type == "command_context" && r.definition_id == current.command_id);
    let context = contexts.next().unwrap();
    assert!(contexts.next().is_none());
    assert_eq!(context.name, method);
    assert_eq!(context.data["target"], target);
    let operator = &context.data["operator"];
    assert_eq!(operator["subject_id"], subject);
    let run = &after.configuration(root).unwrap().data;
    let steps = run["steps"].as_array().unwrap();
    let statuses = steps.iter().map(|s| &s["status"]).collect::<Vec<_>>();
    let events = appended.iter().map(|e| &e.kind).collect::<Vec<_>>();
    println!(
        "V17 {}",
        json!({
            "mode":mode,"command":method,"events":events,
            "denied":denied.code,"conflict":stale.code,"reuse":conflict.code,
            "actor":detail["actor"]["kind"],"subject":operator["subject_id"],"role":operator["grant"]["role"],
            "accepted":receipt["accepted"],"result":receipt["status"],"completed":receipt["completed"],
            "status":run["status"],"cancel_requested":run["cancel_requested"],
            "control_version":run["control_version"],"paused":run["paused"],"steps":statuses
        })
    );
    receipt
}

#[test]
fn v17_control_commands_commit_once_across_existing_modes() {
    for mode in ["manual", "rust", "agent-workflow"] {
        controls(mode, "workflow.resume");
        controls(mode, "workflow.cancel");
    }
}

fn controls(mode: &str, next: &str) {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    doc["steps"][1]["confirmation"] = json!("human");
    doc["inputs"] =
        json!({"assessment":{"delivery_ref":"fixture-delivery-object:1","required":false}});
    doc["steps"].as_array_mut().unwrap().push(json!({
        "key":"three","name":"例外","stage":"work","dependencies":["two"],"executor":{"type":"control"},
        "completion":{"op":"exists","source":{"step":"$input","port":"assessment"}}
    }));
    let root = start(&e, doc);
    let call = |method: &str, payload: Value| cmd(&e, method, Some(&root), payload);
    if mode == "agent-workflow" {
        call(
            "orchestration.open",
            json!({
                "role_ref":"software-development.role-team-manager:2",
                "agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")
            }),
        )
        .unwrap();
    }
    let driver = call("workflow.driver.select", json!({"mode":mode})).unwrap();
    assert_eq!(driver["driver"]["mode"], mode);
    let apply = |method: &str, payload: Value| checked(&e, &root, mode, method, &root, payload);
    let run = || runtime(&e, &root)["runtime"].clone();
    let plan = run()["active_plan_revision_id"].clone();
    let header = json!({"plan_revision_id":plan,"reason":"current plan"});
    let reject = |method: &str, payload: Value, code: &str| {
        let error = call(method, payload).unwrap_err();
        assert_eq!(error.code, code, "{mode} {method}");
    };
    let before = run()["control_version"].as_u64().unwrap();
    let pause = apply("workflow.pause", header.clone());
    assert_eq!(pause["control_version"], before + 1);
    assert_eq!(run()["paused"], true);
    assert_eq!(apply(next, header.clone())["control_version"], before + 2);
    assert_eq!(run()["paused"], false);
    if next == "workflow.cancel" {
        assert_eq!(run()["cancel_requested"], true);
        reject("workflow.resume", header, "blocked");
        return;
    }
    reject("workflow.complete", json!({}), "blocked");
    let steps = [
        ("one", "workflow.decision.request", "human_confirmation"),
        ("two", "workflow.step.confirm", "human_confirmation"),
        ("three", "workflow.step.approve", "completion"),
    ];
    for (i, (key, method, expected)) in steps.into_iter().enumerate() {
        call("workflow.step.dispatch", json!({"step":key})).unwrap();
        let step = run()["steps"][i].clone();
        let args = json!({
            "instance_id":root,"step":key,"plan_revision_id":plan,"execution_id":step["id"],
            "input_digest":step["input_digest"],"outputs":step["outputs"],"reason":"verified exact result"
        });
        reject("workflow.step.accept", args.clone(), expected);
        if method == "workflow.decision.request" {
            // Signing also accepts in manual/Rust mode. Agent needs a separate acceptance.
            for approve in [false, true] {
                let request = apply(
                    method,
                    json!({
                        "operation":"workflow.step.confirm","plan_revision_id":plan,
                        "arguments":args,"reason":"sign exact result"
                    }),
                );
                assert_eq!(request["status"], "pending");
                let answer = checked(
                    &e,
                    &root,
                    mode,
                    "workflow.decision.resolve",
                    request["id"].as_str().unwrap(),
                    json!({"approved":approve,"reason":"operator decision"}),
                );
                assert_eq!(
                    answer["status"],
                    if approve { "approved" } else { "rejected" }
                );
                assert_eq!(
                    run()["steps"][i]["status"] == "completed",
                    approve && mode != "agent-workflow"
                );
            }
            if mode != "agent-workflow" {
                continue;
            }
        } else {
            let mut wrong = args.clone();
            wrong["input_digest"] = json!("stale");
            reject(method, wrong, "blocked");
            let mut invalid = args.clone();
            if method == "workflow.step.approve" {
                reject("workflow.step.confirm", args.clone(), "blocked");
                invalid["reason"] = json!(" ");
                reject(method, invalid, "invalid_params");
            } else if mode == "agent-workflow" {
                invalid["accept_result"] = json!(true);
                reject(method, invalid, "blocked");
            }
            apply(method, args.clone());
        }
        apply("workflow.step.accept", args);
        assert_eq!(run()["steps"][i]["status"], "completed");
    }
    assert_eq!(apply("workflow.complete", header)["completed"], true);
    reject("workflow.pause", json!({}), "blocked");
    drop(e);
    let state = SqliteStore::open_fixture(dir.path())
        .unwrap()
        .snapshot()
        .unwrap();
    assert_eq!(
        state.configuration(&root).unwrap().data["status"],
        "completed"
    );
    let records = |kind: &str| {
        state
            .governance
            .iter()
            .filter(|r| r.r#type == kind)
            .collect::<Vec<_>>()
    };
    assert_eq!(records("workflow_completion").len(), 1);
    assert_eq!(records("workflow_human_decision").len(), 2);
    assert_eq!(records("workflow_confirmation").len(), 3);
    assert_eq!(
        records("workflow_confirmation")
            .iter()
            .filter(|r| r.data["manual_approval"] == true && r.data["override_completion"] == true)
            .count(),
        1
    );
    let intervals = records("workflow_pause_interval");
    assert_eq!(intervals.len(), 1);
    assert!(intervals[0].data["finished"].is_number());
}
