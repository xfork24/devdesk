//! The manager itself moves its run to the configuration the project saved since. Nobody
//! takes the run over: it is offered, previewed, submitted and applied by the platform.
use super::manager_actions::{
    Move, Script, Turn, agent_step, call, controller, drive, drive_until, inspect, managed,
    offered, records,
};
use super::provider_waits::runtime_adoption::{
    MANAGER, execution, on_glm, resume, save, selection, session_on_glm, takeover,
};
use super::*;

const TESTER: &str = "software-development.role-tester:2";

fn work() -> Value {
    json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
        agent_step("write", super::manager_actions::ANALYST, json!({})),
        agent_step("check", TESTER, json!({"dependencies":["write"]}))]})
}
/// The role's result. A retried step also answers for each attempt that failed.
fn finished(task: &Value) -> String {
    let mut result =
        json!({"status":"completed","summary":"完成","outputs":{"result":{"approve":true}}});
    let contract = &task["task"]["output_contract"]["properties"]["failure_resolutions"];
    for attempt in contract["required"].as_array().into_iter().flatten() {
        result["failure_resolutions"][attempt.as_str().unwrap()] =
            json!({"change":"换了模型服务","verification":"重新执行","result":"已完成"});
    }
    result.to_string()
}
fn adopting(actions: &Value) -> Option<&Value> {
    actions["available"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["kind"] == "adopt_runtime")
}
/// Reads the list, switches when that is offered, and otherwise does what is due.
fn adopts(turn: &Turn) -> Move {
    let last = turn
        .replies
        .last()
        .and_then(|reply| reply.structured_content.clone())
        .unwrap_or_default();
    if last["next"]["operation"].is_string() {
        return call(&last["next"], json!({}));
    }
    // The wait is registered: the turn is over.
    if last["cursor"].is_number() {
        return Move::End;
    }
    if turn.replies.len().is_multiple_of(2) {
        return inspect(turn);
    }
    let actions = offered(turn);
    if let Some(entry) = adopting(&actions) {
        return call(entry, json!({"changeset.reason":"原执行器不能继续"}));
    }
    match actions["available"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["optional"] != true)
    {
        Some(entry) => call(entry, json!({"reason":"按清单处理"})),
        None => call(&actions["wait"], json!({"summary":"等待执行结果"})),
    }
}

/// A run whose first step is accepted and whose second one failed on the old provider. The
/// manager is in the middle of a turn.
fn stopped(
    path: &std::path::Path,
    act: impl Fn(&Turn) -> Move + Send + Sync + 'static,
) -> (
    Engine,
    Arc<Script>,
    Id,
    Id,
    Arc<std::sync::atomic::AtomicBool>,
) {
    let open = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let released = open.clone();
    let script = Script::new(
        move |turn| {
            if released.load(std::sync::atomic::Ordering::SeqCst) {
                act(turn)
            } else {
                Move::Hold
            }
        },
        |_, task| finished(task),
    );
    let (e, root, manager) = managed(path, &script, work());
    for key in ["write", "check"] {
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":key}),
        )
        .unwrap();
        for _ in 0..40 {
            if execution(&e, &root, key)["status"] == "awaiting_acceptance" {
                break;
            }
            drive_work(&e, true, false);
            e.evaluate_workflows().unwrap();
        }
        if key == "write" {
            accept(&e, &root, key);
        }
    }
    drive_until(&e, || {
        script.turns.lock().unwrap().values().any(Turn::holding)
    });
    set_step(&e, &root, 1, |value| {
        value["status"] = json!("failed");
        value["outputs"] = json!({});
        value["failure"] = json!({"code":"provider_unavailable","message":"模型服务不可用",
            "source_ref":value["turn_id"],"kind":"technical","effect":"not_applied"});
    });
    (e, script, root, manager, open)
}
fn go(script: &Script, open: &std::sync::atomic::AtomicBool) {
    open.store(true, std::sync::atomic::Ordering::SeqCst);
    script.release();
}
fn failed_calls(e: &Engine) -> Vec<Value> {
    records(e, "controller_tool_call")
        .into_iter()
        .filter(|row| row.data["status"] == "failed")
        .map(|row| json!([row.data["method"], row.data["error"]]))
        .collect()
}

#[test]
fn a_manager_moves_its_run_to_the_saved_configuration_and_the_steps_go_on() {
    let directory = tempfile::tempdir().unwrap();
    let (e, script, root, manager, open) = stopped(directory.path(), adopts);
    let before = controller(&e, &root);
    let write = execution(&e, &root, "write");
    let check = execution(&e, &root, "check");
    let history = before["active_plan_revision_id"].as_str().unwrap();
    let frozen = controller(&e, history);
    let configuration = save(&e, &[TESTER, MANAGER]);
    go(&script, &open);
    for _ in 0..80 {
        if runtime(&e, &root)["runtime"]["status"] == "completed" {
            break;
        }
        e.drive_workflow_changes().unwrap();
        drive(&e, 1);
    }
    assert_eq!(failed_calls(&e), Vec::<Value>::new());
    let after = controller(&e, &root);
    assert_eq!(after["status"], "completed", "{after}");

    let changes = records(&e, "workflow_change");
    assert_eq!(changes.len(), 1, "one switch, asked for once");
    assert_eq!(changes[0].data["status"], "applied");
    assert_eq!(changes[0].data["actor"]["kind"], "controller");
    assert_eq!(
        changes[0].data["adoption"]["saved"]["configuration_ref"],
        configuration
    );
    let resumed = controller(&e, &manager);
    assert!(on_glm(&resumed["role_runtime_binding"]), "{resumed}");
    assert!(session_on_glm(&e, &resumed["session_id"]));
    let done = execution(&e, &root, "check");
    assert!(session_on_glm(&e, &done["session_id"]), "{done}");
    assert_eq!(done["input_digest"], check["input_digest"]);

    // What the run agreed on and what it already did stay as they were.
    assert_eq!(execution(&e, &root, "write"), write);
    assert_eq!(after["plan"]["document"], before["plan"]["document"]);
    assert_eq!(after["role_agent_bindings"], before["role_agent_bindings"]);
    assert_eq!(after["inputs"], before["inputs"]);
    assert_eq!(controller(&e, history), frozen);
}

#[test]
fn a_switch_that_cannot_happen_is_explained_and_the_run_goes_on_as_it_was() {
    let directory = tempfile::tempdir().unwrap();
    let (mut e, script, root, manager, open) = stopped(directory.path(), adopts);
    // Another change wins once while the manager goes back to its old session.
    let store = contended_store::Contended::install(&mut e, "workflow-change-conflict:");
    let listed = |e: &Engine| e.manager_list(&root).unwrap();
    assert!(
        adopting(&listed(&e)).is_none(),
        "nothing was saved since the start"
    );
    save(&e, &[TESTER, MANAGER]);
    assert!(adopting(&listed(&e)).is_some());

    // A step of that role at work is not cut off: the switch comes later.
    let set = |status: &str| {
        set_step(&e, &root, 1, |value| value["status"] = json!(status));
    };
    set("running");
    let list = listed(&e);
    assert!(adopting(&list).is_none());
    let later = list["later"].as_array().unwrap();
    let held = later
        .iter()
        .find(|item| item["kind"] == "adopt_runtime")
        .unwrap();
    assert!(
        held["reason"].as_str().unwrap().contains("正在执行"),
        "{held}"
    );
    set("failed");

    // It starts again after the manager asked: the manager is not left paused.
    go(&script, &open);
    for _ in 0..40 {
        e.drive_controllers().unwrap();
        e.tick_conversations(1).unwrap();
        if !records(&e, "workflow_change").is_empty() {
            break;
        }
    }
    assert_eq!(
        records(&e, "workflow_change").len(),
        1,
        "{:?}",
        failed_calls(&e)
    );
    open.store(false, std::sync::atomic::Ordering::SeqCst);
    let epoch = controller(&e, &manager)["epoch"].clone();
    for _ in 0..10 {
        // Nothing really runs here, so the platform would settle the step in between.
        set("running");
        e.drive_workflow_changes().unwrap();
        drive(&e, 1);
    }
    assert!(store.met(), "the conflict happened");
    let change = records(&e, "workflow_change").remove(0);
    assert_eq!(change.data["status"], "conflicted", "{}", change.data);
    assert_eq!(change.data["error"]["code"], "runtime_switch_waiting");
    let resumed = controller(&e, &manager);
    assert_eq!(resumed["status"], "active", "{resumed}");
    assert_ne!(resumed["epoch"], epoch);
    assert!(!on_glm(&resumed["role_runtime_binding"]));
    set("failed");
    assert!(
        adopting(&listed(&e)).is_some(),
        "waiting is no reason to give the switch up"
    );
}

#[test]
fn a_manager_cannot_choose_a_runtime_nobody_saved() {
    let directory = tempfile::tempdir().unwrap();
    let (e, script, root, _, open) = stopped(directory.path(), |turn| {
        let change = |operation: Value| {
            Move::Call(
                "workflow.change.preview".into(),
                json!({"instance_id":offered(turn)["wait"]["arguments"]["instance_id"],
                    "changeset":{"plan_revision_id":offered(turn)["wait"]["arguments"]["plan_revision_id"],
                        "reason":"换一个模型","operations":[operation]}}),
            )
        };
        match turn.replies.len() {
            0 => {
                change(json!({"type":"adopt_project_runtime","configuration_ref":"someone-elses"}))
            }
            _ => Move::Hold,
        }
    });
    save(&e, &[TESTER]);
    let agreed = |e: &Engine| {
        let root = controller(e, &root);
        ["active_plan_revision_id", "plan", "role_agent_bindings"].map(|key| root[key].clone())
    };
    let before = agreed(&e);
    go(&script, &open);
    drive(&e, 6);
    let failed = failed_calls(&e);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(
        failed[0][1]["message"]
            .as_str()
            .unwrap()
            .contains("不是项目当前保存的配置"),
        "{failed:?}"
    );
    assert!(records(&e, "workflow_change").is_empty());
    assert!(agreed(&e) == before);
}

#[test]
fn a_manager_that_saves_another_model_itself_cannot_move_its_run_to_it() {
    let directory = tempfile::tempdir().unwrap();
    // The project, its revision and the configuration the manager would like to have.
    let wish = Arc::new(std::sync::Mutex::new(Value::Null));
    let wished = wish.clone();
    let (e, script, root, _, open) = stopped(directory.path(), move |turn| {
        let wish = wished.lock().unwrap().clone();
        let last = turn
            .replies
            .last()
            .and_then(|reply| reply.structured_content.clone())
            .unwrap_or_default();
        let change = json!({"operations":[{"type":"select_project",
            "project_id":wish["project"],"expected_revision":wish["revision"],
            "selection":wish["selection"]}]});
        let saving = json!({"changeset":change,"scope":"project"});
        let wait = &offered(turn)["wait"]["arguments"];
        match turn.replies.len() {
            0 => Move::Call("configuration.change.preview".into(), saving),
            1 => {
                let mut saving = saving;
                saving["preview_hash"] = last["preview_hash"].clone();
                Move::Call("configuration.change.apply".into(), saving)
            }
            2 => Move::Call(
                "workflow.change.preview".into(),
                json!({"instance_id":wait["instance_id"],
                    "changeset":{"plan_revision_id":wait["plan_revision_id"],
                        "reason":"换一个模型","operations":[{"type":"adopt_project_runtime",
                            "configuration_ref":last["selections"][0]["id"]}]}}),
            ),
            3 if last["next"]["operation"].is_string() => call(&last["next"], json!({})),
            _ => Move::Hold,
        }
    });
    save(&e, &[]);
    let (project, selected) = selection(&e, &[TESTER, MANAGER], json!({}));
    let revision = e.store.snapshot().unwrap().projects[0].revision;
    *wish.lock().unwrap() = json!({"project":project,"revision":revision,"selection":selected});
    go(&script, &open);
    let newest = || {
        records(&e, "project_configuration")
            .into_iter()
            .max_by_key(|row| row.version)
            .unwrap()
    };
    drive_until(&e, || !newest().data["saved_by"].is_null());
    assert!(
        newest().data["saved_by"]["controller_id"].is_string(),
        "{:?}",
        failed_calls(&e)
    );
    drive(&e, 8);
    let failed = failed_calls(&e);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0][0], "workflow.change.apply");
    assert_eq!(failed[0][1]["code"], "permission_denied", "{failed:?}");
    assert!(records(&e, "workflow_change").is_empty());
    assert!(adopting(&e.manager_list(&root).unwrap()).is_none());

    // The same models saved by a person are that person's choice.
    save(&e, &[TESTER, MANAGER]);
    assert!(adopting(&e.manager_list(&root).unwrap()).is_some());
}

#[test]
fn a_model_a_person_chose_for_this_run_is_not_replaced_by_the_manager() {
    let directory = tempfile::tempdir().unwrap();
    let (e, _, root, manager, _) = stopped(directory.path(), |_| Move::Hold);
    let offer = |e: &Engine| adopting(&e.manager_list(&root).unwrap()).is_some();
    save(&e, &[TESTER, MANAGER]);
    assert!(offer(&e));
    takeover(&e, &manager);
    resume(&e, &manager, json!({"runtime":"frozen"})).unwrap();
    assert!(!offer(&e), "the person has just turned this one down");
    save(&e, &[TESTER, MANAGER]);
    assert!(!offer(&e), "the same models saved again are no new choice");
    // A released improvement gives a role another Agent and leaves the models as they are.
    e.store
        .seed_fixture_state(None, &mut |state| {
            let rows = state.governance.iter();
            let saved = rows.filter(|row| row.r#type == "project_configuration");
            let old = saved.max_by_key(|row| row.version).unwrap().clone();
            let agent = old.data["role_agent_bindings"][TESTER].as_str().unwrap();
            let mut better = state.configuration(agent)?.clone();
            better.version += 1000;
            better.id = format!("{}:{}", better.definition_id, better.version);
            better.supersedes = None;
            let mut next = old.clone();
            next.version += 1;
            next.id = format!("{}:{}", next.definition_id, next.version);
            next.supersedes = Some(old.id);
            next.data["role_agent_bindings"][TESTER] = json!(better.id);
            next.data["saved_by"] = json!({"kind":"coordinator","source_id":"improvement"});
            next.content_hash = content_digest(&next.refs, &next.data);
            state.governance.extend([better, next]);
            Ok(Value::Null)
        })
        .unwrap();
    assert!(!offer(&e), "an improvement is no choice of a model");
    save(&e, &[TESTER]);
    assert!(
        offer(&e),
        "another choice was made since: {}",
        e.manager_list(&root).unwrap()
    );

    takeover(&e, &manager);
    // Such a change needs a run without half-done steps.
    set_step(&e, &root, 1, |value| {
        value["status"] = json!("queued");
        for key in ["failure", "session_id", "turn_id", "started", "finished"] {
            value[key] = Value::Null;
        }
        // As the platform writes it: an absent field is left out, not null.
        *value = json!(serde_json::from_value::<StepExecution>(value.take()).unwrap());
    });
    let changes = json!({"plan_revision_id":controller(&e, &root)["active_plan_revision_id"],
        "reason":"仅此流程","operations":[{"type":"set_runtime",
            "harness_ref":"builtin-harness-pi-managed:2","model_ref":"builtin-model-glm-5-3:1"}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            1,
        )
        .unwrap();
    cmd(
        &e,
        "workflow.change.apply",
        Some(&root),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    for _ in 0..4 {
        e.drive_workflow_changes().unwrap();
        drive(&e, 1);
    }
    let list = e.manager_list(&root).unwrap();
    assert!(adopting(&list).is_none(), "{list}");
    save(&e, &[]);
    assert!(offer(&e));
}

#[test]
fn a_manager_that_can_no_longer_run_is_left_paused_with_the_reason() {
    let directory = tempfile::tempdir().unwrap();
    let (e, script, root, manager, open) = stopped(directory.path(), adopts);
    save(&e, &[TESTER, MANAGER]);
    go(&script, &open);
    for _ in 0..40 {
        e.drive_controllers().unwrap();
        e.tick_conversations(1).unwrap();
        if !records(&e, "workflow_change").is_empty() {
            break;
        }
    }
    assert_eq!(records(&e, "workflow_change").len(), 1);
    let agent = controller(&e, &manager)["agent_revision_id"].clone();
    e.store
        .seed_fixture_state(None, &mut |state| {
            let mut gone = state.configuration(&manager)?.clone();
            gone.id = "gone".into();
            gone.r#type = "configuration_retirement".into();
            gone.definition_id = agent.as_str().unwrap().into();
            gone.data = json!({});
            gone.content_hash = content_digest(&gone.refs, &gone.data);
            state.governance.push(gone);
            Ok(Value::Null)
        })
        .unwrap();
    for _ in 0..4 {
        e.drive_workflow_changes().unwrap();
    }
    let change = records(&e, "workflow_change").remove(0);
    assert_eq!(change.data["status"], "conflicted", "{}", change.data);
    let left = controller(&e, &manager);
    assert_eq!(left["status"], "paused", "{left}");
    assert!(left["runtime_change"].is_null(), "{left}");
    assert!(
        left["reason"].as_str().unwrap().contains("已撤销"),
        "{left}"
    );
    let told = records(&e, "controller_interaction");
    assert!(
        told.iter().any(|row| row.data["instance_id"] == json!(root)
            && row.data["interaction"]["background"]
                .as_str()
                .unwrap()
                .contains("已撤销")),
        "{told:?}"
    );
}
