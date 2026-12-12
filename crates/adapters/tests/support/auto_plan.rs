//! V10–12. Exercise the real start command, native control channel and durable leases.
use super::*;

const ROLE: &str = "software-development.role-team-manager:2";
const AGENT: &str = "software-development.agent-gpt-6-2-sol-team-manager:11";

fn request(e: &Engine, preset: bool) -> Command {
    let project = cmd(
        e,
        "project.create",
        None,
        json!({"title":"自动调度","workspace":"/tmp/fixture"}),
    )
    .unwrap();
    let owner = project["id"].as_str().unwrap();
    let mut payload = json!({"orchestration":{"mode":"agent_auto"},"user_request":"按资料整理结论",
        "orchestrator_role_ref":ROLE,"role_agent_bindings":{(ROLE):AGENT}});
    if preset {
        let mut doc = document();
        doc["orchestrator_role_ref"] = json!(ROLE);
        doc["steps"][1]["confirmation"] = json!("human");
        let draft = cmd(
            e,
            "workflow.create",
            None,
            json!({"name":"强制审核","document":doc}),
        )
        .unwrap();
        let workflow = cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
        payload["workflow_ref"] = workflow["id"].clone();
    }
    let state = e.store.snapshot().unwrap();
    let revision = state
        .projects
        .iter()
        .find(|p| p.id == owner)
        .unwrap()
        .revision;
    Command {
        command_id: id(),
        target: Some(owner.into()),
        expected_revision: Some(revision),
        payload,
    }
}
fn reserve(e: &Engine, c: Command) -> Value {
    let result = e.execute("workflow.start", c.clone()).unwrap();
    assert_eq!(result["data"]["status"], "planning");
    assert_eq!(result, e.execute("workflow.start", c.clone()).unwrap());
    let mut duplicate = c;
    duplicate.command_id = id();
    assert!(e.execute("workflow.start", duplicate).is_err());
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_controller")
            .count(),
        1
    );
    assert!(!state.governance.iter().any(|r| matches!(
        r.r#type.as_str(),
        "workflow_instance" | "workflow_driver" | "work_configuration"
    )));
    result
}
fn submit(e: &mut Engine, proposal: Value) -> ToolReceipt {
    let manager = Arc::new(NativeManager {
        plan_change: Some(proposal),
        ..Default::default()
    });
    e.harness = manager.clone();
    for _ in 0..32 {
        drive_manager(e);
        if let Some(receipt) = manager.replies.lock().unwrap().first() {
            return receipt.clone();
        }
    }
    let state = e.store.snapshot().unwrap();
    panic!(
        "no reply {:?}",
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_controller")
            .map(|r| (
                &r.data["reason"],
                &r.data["run_state"],
                &r.data["session_id"]
            ))
            .collect::<Vec<_>>()
    );
}

#[test]
fn auto_plan_reserves_then_commits_via_native_manager() {
    for (preset, explicit) in [(true, true), (false, true), (true, false), (false, false)] {
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path());
        let mut c = request(&e, preset);
        if !explicit {
            c.payload.as_object_mut().unwrap().remove("orchestration");
        }
        let result = reserve(&e, c.clone());
        drop(e);
        let mut e = engine(dir.path());
        assert_eq!(result, e.execute("workflow.start", c.clone()).unwrap());
        let proposal = if preset {
            json!({"reason":"执行已确认审核","nodes":[{"key":"one","dependencies":[]},{"key":"two","dependencies":["one"]}]})
        } else {
            json!({"reason":"形成结论","nodes":[{"key":"report","role_ref":ROLE,"task":"交付分析","dependencies":[]}],"result":"report"})
        };
        let receipt = submit(&mut e, proposal);
        assert!(receipt.success, "{receipt:?}");
        let state = e.store.snapshot().unwrap();
        let root = state.configuration(result["id"].as_str().unwrap()).unwrap();
        let driver = state
            .configuration(&format!("workflow-driver:{}", root.id))
            .unwrap();
        assert_eq!(driver.data["mode"], "agent_auto");
        assert_eq!(
            driver.data["controller_id"],
            result["data"]["controller_id"]
        );
        assert!(
            state
                .configuration(&format!("workflow-plan-admission:{}", root.id))
                .is_ok()
        );
        assert!(
            root.data["steps"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["status"] == "queued")
        );
        assert_eq!(root.data["user_request"], c.payload["user_request"]);
        if preset {
            assert_eq!(
                root.data["plan"]["document"]["steps"][1]["confirmation"],
                "human"
            );
        } else {
            assert!(
                e.store
                    .configuration_snapshot()
                    .unwrap()
                    .state
                    .configuration(root.data["workflow_ref"].as_str().unwrap())
                    .is_err()
            );
        }
        assert_eq!(result, e.execute("workflow.start", c).unwrap());
    }
}

#[test]
fn auto_plan_rejected_role_can_be_corrected_in_the_same_turn() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let reservation = reserve(&e, request(&e, false));
    let proposal = |role: &str| json!({"reason":"交付结论","nodes":[{"key":"note","dependencies":[],"task":"核对资料","role_ref":role}],"result":"note"});
    let manager = Arc::new(NativeManager {
        plan_change: Some(proposal("unassigned:1")),
        corrected_plan: Some(proposal(ROLE)),
        ..Default::default()
    });
    e.harness = manager.clone();
    for _ in 0..32 {
        drive_manager(&e);
        if manager.replies.lock().unwrap().len() >= 2 {
            break;
        }
    }
    let replies = manager.replies.lock().unwrap();
    assert_eq!(replies.len(), 2, "{replies:?}");
    assert!(
        !replies[0].success
            && replies[0].error.as_ref().unwrap()["message"]
                .as_str()
                .unwrap()
                .contains("执行角色不在冻结授权中")
    );
    assert!(replies[1].success, "{replies:?}");
    let state = e.store.snapshot().unwrap();
    let exactly_one = |kind: &str| {
        let rows = state
            .governance
            .iter()
            .filter(|r| r.r#type == kind)
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 1, "{kind}");
        rows[0]
    };
    assert_eq!(exactly_one("workflow_instance").id, reservation["id"]);
    let proof = &exactly_one("workflow_plan_admission").data;
    assert_eq!(proof["proposal"]["nodes"][0]["role_ref"], ROLE);
    assert_eq!(proof["request"]["instance_id"], reservation["id"]);
}

#[test]
fn auto_plan_missing_obligation_never_creates_root() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let result = reserve(&e, request(&e, true));
    let receipt = submit(
        &mut e,
        json!({"reason":"omit approval","nodes":[{"key":"one","dependencies":[]}]}),
    );
    assert!(!receipt.success);
    assert!(
        receipt.error.as_ref().unwrap()["message"]
            .as_str()
            .unwrap()
            .contains("必须完整覆盖"),
        "{receipt:?}"
    );
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(result["id"].as_str().unwrap())
            .is_err()
    );
}

#[test]
fn auto_plan_can_pause_cancel_and_restart_without_stealing_the_reserved_root() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let initial = request(&e, true);
    let result = reserve(&e, initial.clone());
    let controller = result["data"]["controller_id"].as_str();
    let query = || {
        e.query(
            "query.orchestration",
            &json!({"owner_id":initial.target,"view":"current","workspace_only":false}),
            1,
        )
        .unwrap()
    };
    assert_eq!(
        query()["record"]["data"]["planning_instance_id"],
        result["id"]
    );
    let mut other = initial.clone();
    other.command_id = id();
    other.payload["orchestration"]["mode"] = json!("manual");
    assert!(e.execute("workflow.start", other.clone()).is_err());
    cmd(&e, "orchestration.takeover", controller, json!({})).unwrap();
    assert_eq!(query()["record"]["data"]["status"], "paused");
    cmd(
        &e,
        "orchestration.takeover",
        controller,
        json!({"cancel_planning":true}),
    )
    .unwrap();
    assert_eq!(query()["record"]["data"]["status"], "closed");
    assert!(cmd(&e, "orchestration.resume", controller, json!({})).is_err());
    other.command_id = id();
    assert_ne!(
        e.execute("workflow.start", other).unwrap()["id"],
        result["id"]
    );
    assert_eq!(result, e.execute("workflow.start", initial).unwrap());
}

#[test]
fn auto_plan_rechecks_project_authority_before_commit() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let c = request(&e, true);
    let reservation = reserve(&e, c.clone());
    cmd(
        &e,
        "project.configuration.update",
        c.target.as_deref(),
        json!({"workflow_ref":c.payload["workflow_ref"],
        "role_agent_bindings":c.payload["role_agent_bindings"],"orchestration":{"mode":"manual"}}),
    )
    .unwrap();
    let r = submit(
        &mut e,
        json!({"reason":"合法候选但授权已变化","nodes":[{"key":"one","dependencies":[]},{"key":"two","dependencies":["one"]}]}),
    );
    assert!(
        !r.success
            && r.error
                .as_ref()
                .is_some_and(|err| err["code"] == "revision_conflict"),
        "{r:?}"
    );
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(reservation["id"].as_str().unwrap())
            .is_err()
    );
}
#[test]
fn auto_plan_rejects_missing_goal_and_unknown_role() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let mut c = request(&e, false);
    c.payload["user_request"] = json!(" ");
    assert!(
        e.execute("workflow.start", c.clone())
            .unwrap_err()
            .message
            .contains("目标")
    );
    c.command_id = id();
    c.payload["user_request"] = json!("交付调研");
    c.payload["role_agent_bindings"][ROLE] = json!("missing:1");
    assert!(e.execute("workflow.start", c).is_err());
    assert!(
        !e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_controller")
    );
}

#[test]
fn auto_plan_never_replaces_the_effective_entry() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let mut c = request(&e, true);
    let mut doc = document();
    doc["orchestrator_role_ref"] = json!(ROLE);
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"另一个流程","document":doc}),
    )
    .unwrap();
    let workflow = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    cmd(&e,"project.configuration.update",c.target.as_deref(),json!({
        "workflow_ref":c.payload["workflow_ref"],"role_agent_bindings":c.payload["role_agent_bindings"],"orchestration":{"mode":"manual"}
    })).unwrap();
    c.expected_revision = Some(
        e.store
            .snapshot()
            .unwrap()
            .projects
            .iter()
            .find(|p| Some(&p.id) == c.target.as_ref())
            .unwrap()
            .revision,
    );
    let mut alternate = c.clone();
    alternate.command_id = id();
    alternate.payload["workflow_ref"] = workflow["id"].clone();
    let err = e.execute("workflow.start", alternate).unwrap_err();
    assert_eq!(err.code, "revision_conflict");
    reserve(&e, c);
}

#[test]
fn auto_plan_t22_saved_project_work_override_and_frozen_driver_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let c = request(&e, true);
    let owner = c.target.as_deref();
    let base =
        json!({"workflow_ref":c.payload["workflow_ref"],"role_agent_bindings":{(ROLE):AGENT}});
    let save = |payload| cmd(&e, "project.configuration.update", owner, payload).unwrap();
    assert_eq!(
        save(base.clone())["data"]["orchestration"]["mode"],
        "agent_auto"
    );
    let mut changed = base.clone();
    changed["orchestration"] = json!({"mode":"manual"});
    save(changed);
    let project = save(base.clone());
    assert_eq!(project["data"]["orchestration"]["mode"], "manual");
    let work = cmd(
        &e,
        "work.configuration.update",
        owner,
        json!({"orchestration":{"mode":"rust"}}),
    )
    .unwrap();
    assert_eq!(work["data"]["source_configuration_ref"], project["id"]);
    assert_eq!(
        work["data"]["workflow_ref"],
        project["data"]["workflow_ref"]
    );
    let started = cmd(&e, "workflow.start", owner, json!({})).unwrap();
    let mut new_default = base;
    new_default["orchestration"] = json!({"mode":"agent"});
    assert_eq!(save(new_default)["data"]["orchestration"]["mode"], "agent");
    drop(e);
    let e = engine(dir.path());
    let snapshot = e.store.snapshot().unwrap();
    let root = snapshot
        .configuration(started["id"].as_str().unwrap())
        .unwrap();
    let driver = snapshot
        .configuration(&format!("workflow-driver:{}", root.id))
        .unwrap();
    assert_eq!(driver.data["mode"], "rust");
    let frozen = snapshot
        .configuration(
            root.data["plan"]["work_configuration_ref"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(frozen.data["orchestration"]["mode"], "rust");
    assert_eq!(frozen.data["source_configuration_ref"], work["id"]);
}

#[test]
fn auto_plan_t22_missing_planner_requires_explicit_alternative() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let c = request(&e, true);
    let mut selection = json!({"workflow_ref":c.payload["workflow_ref"],"role_agent_bindings":{}});
    let error = cmd(
        &e,
        "project.configuration.update",
        c.target.as_deref(),
        selection.clone(),
    )
    .unwrap_err();
    assert!(error.message.contains("未绑定 Agent"), "{error}");
    assert!(
        !e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| matches!(
                r.r#type.as_str(),
                "workflow_controller" | "workflow_driver" | "project_configuration"
            ))
    );
    selection["orchestration"] = json!({"mode":"manual"});
    assert_eq!(
        cmd(
            &e,
            "project.configuration.update",
            c.target.as_deref(),
            selection
        )
        .unwrap()["data"]["orchestration"]["mode"],
        "manual"
    );
}
