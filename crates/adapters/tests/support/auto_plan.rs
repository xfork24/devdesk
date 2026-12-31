//! V10–12. Exercise the real start command, native control channel and durable leases.
use super::*;

const ROLE: &str = "software-development.role-team-manager:2";
fn manager_agent() -> &'static str {
    crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")
}

fn request(e: &Engine, preset: bool) -> Command {
    let project = cmd(
        e,
        "project.create",
        None,
        json!({"title":"自动调度","workspace":"/tmp/fixture"}),
    )
    .unwrap();
    let owner = project["id"].as_str().unwrap();
    let mut payload = json!({"orchestration":{"mode":"agent-auto"},"user_request":"按资料整理结论",
        "orchestrator_role_ref":ROLE,"role_agent_bindings":{(ROLE):manager_agent()}});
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
/// A reserved root whose manager still has to plan.
pub(super) fn reserved(e: &Engine) -> Value {
    reserve(e, request(e, false))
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
        // Dynamic compose ignores a selected workflow, so both variants use a free-form plan.
        let proposal = json!({"reason":"形成结论","nodes":[{"key":"report","role_ref":ROLE,"task":"交付分析","dependencies":[]}],"result":"report"});
        let receipt = submit(&mut e, proposal);
        assert!(receipt.success, "{receipt:?}");
        let state = e.store.snapshot().unwrap();
        let root = state.configuration(result["id"].as_str().unwrap()).unwrap();
        let driver = state
            .configuration(&format!("workflow-driver:{}", root.id))
            .unwrap();
        assert_eq!(driver.data["mode"], "agent-auto");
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
        // The plan takes the place of the selected workflow and says so: services granted
        // to that workflow stay available.
        assert_eq!(
            root.data["plan"]["base_workflow_ref"],
            *c.payload
                .get("workflow_ref")
                .unwrap_or(&root.data["workflow_ref"])
        );
        assert!(
            e.store
                .configuration_snapshot()
                .unwrap()
                .state
                .configuration(root.data["workflow_ref"].as_str().unwrap())
                .is_err()
        );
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
fn a_refused_plan_is_corrected_by_node_without_resending_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    reserve(&e, request(&e, false));
    let node = |key: &str, role: &str, after: Value| json!({"key":key,"dependencies":after,"task":"核对资料","role_ref":role});
    let manager = Arc::new(NativeManager {
        plan_change: Some(json!({"reason":"交付结论","result":"note","nodes":[
            node("read", "unassigned:1", json!([])), node("note", "unassigned:2", json!(["read"]))]})),
        // The first correction leaves one node wrong, the second is made to the first.
        corrected_plan: Some(json!({"edits":[
            [{"path":"/nodes/0/role_ref","value":ROLE}],
            [{"path":"/nodes/1/role_ref","value":ROLE}]]})),
        ..Default::default()
    });
    e.harness = manager.clone();
    for _ in 0..32 {
        drive_manager(&e);
        if manager.replies.lock().unwrap().len() >= 3 {
            break;
        }
    }
    let replies = manager.replies.lock().unwrap();
    assert_eq!(replies.len(), 3, "{replies:?}");
    let said = |at: usize| {
        let error = replies[at].error.as_ref().unwrap();
        error["message"].as_str().unwrap().to_owned()
    };
    assert!(said(0).contains("节点 read") && said(0).contains("节点 note"));
    assert!(!said(1).contains("节点 read") && said(1).contains("节点 note"));
    assert!(replies[2].success, "{replies:?}");
    let state = e.store.snapshot().unwrap();
    let mut proofs = state.governance.iter();
    let proof = proofs.find(|row| row.r#type == "workflow_plan_admission");
    let nodes = &proof.unwrap().data["proposal"]["nodes"];
    assert_eq!(nodes[0]["role_ref"], ROLE);
    assert_eq!(nodes[1]["dependencies"], json!(["read"]));
}

/// A correction that does not say what it corrects carries no plan. What the platform then
/// names as the base must still be the plan that was written out, or nothing after it can work.
#[test]
fn a_correction_without_its_base_does_not_spoil_the_next_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    reserve(&e, request(&e, false));
    let fix = json!([{"path":"/nodes/0/role_ref","value":ROLE}]);
    let manager = Arc::new(NativeManager {
        plan_change: Some(json!({"reason":"交付结论","result":"read","nodes":[
            {"key":"read","dependencies":[],"task":"核对资料","role_ref":"unassigned:1"}]})),
        corrected_plan: Some(json!({"forgets_base":1,"edits":[fix, fix]})),
        ..Default::default()
    });
    e.harness = manager.clone();
    for _ in 0..32 {
        drive_manager(&e);
        if manager.replies.lock().unwrap().len() >= 3 {
            break;
        }
    }
    let replies = manager.replies.lock().unwrap();
    assert_eq!(replies.len(), 3, "{replies:?}");
    let forgotten = replies[1].error.as_ref().unwrap();
    let message = forgotten["message"].as_str().unwrap();
    assert!(message.contains("refused_call"), "{message}");
    assert!(replies[2].success, "{replies:?}");
}

#[test]
fn auto_plan_missing_obligation_never_creates_root() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let result = reserve(&e, request(&e, true));
    let receipt = submit(
        &mut e,
        json!({"reason":"omit final delivery","nodes":[{"key":"one","role_ref":ROLE,"task":"执行已确认审核一","dependencies":[]}]}),
    );
    assert!(!receipt.success);
    assert!(
        receipt.error.as_ref().unwrap()["message"]
            .as_str()
            .unwrap()
            .contains("必须选择明确的最终交付节点"),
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
fn stop_reserved_workflow_matches_both_owner_and_unstarted_root() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let initial = request(&e, true);
    let owner = initial.target.as_deref().unwrap();
    let result = reserve(&e, initial.clone());
    let root = result["id"].as_str().unwrap();
    let context = InvocationContext::operator(
        Some(owner.into()),
        "service-subject".into(),
        "domain_service",
    );
    assert!(e.stop_reserved_workflow(owner, &id(), &context).is_err());
    assert!(!e.stop_reserved_workflow(owner, root, &context).unwrap());
    assert!(e.stop_reserved_workflow(owner, root, &context).unwrap());
    assert_eq!(result, e.execute("workflow.start", initial).unwrap());
}

#[test]
fn auto_plan_can_pause_cancel_and_restart_without_stealing_the_reserved_root() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let initial = request(&e, true);
    let result = reserve(&e, initial.clone());
    let controller = result["data"]["controller_id"].as_str();
    let owner = initial.target.as_deref().unwrap();
    let root = result["id"].as_str().unwrap();
    assert_eq!(e.planning(owner, root).unwrap(), Some(false));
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
    assert_eq!(e.planning(owner, root).unwrap(), Some(true));
    assert!(e.planning_requires_recovery(owner, root).unwrap());
    assert_eq!(e.planning(owner, &id()).unwrap(), None);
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
fn auto_plan_reserves_with_the_effective_project_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let mut c = request(&e, true);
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
    // Dynamic compose ignores a selected workflow, so only the project revision is bound.
    reserve(&e, c);
}

#[test]
fn t11_replan_cannot_generate_work_without_evidence() {
    {
        let preset = false;
        let dir = tempfile::tempdir().unwrap();
        let mut e = engine(dir.path());
        let result = reserve(&e, request(&e, preset));
        let root = result["id"].as_str().unwrap();
        let proposal = if preset {
            json!({"reason":"保留签署","nodes":[{"key":"one","dependencies":[]},{"key":"two","dependencies":["one"]}]})
        } else {
            json!({"reason":"先收集资料再形成结论","nodes":[{"key":"collect","role_ref":ROLE,"task":"整理资料","dependencies":[]},{"key":"report","role_ref":ROLE,"task":"分析","dependencies":["collect"]}],"result":"report"})
        };
        let receipt = submit(&mut e, proposal);
        assert!(receipt.success, "{receipt:?}");
        let before = runtime(&e, root)["runtime"].clone();
        let mut step = before["plan"]["document"]["steps"][1].clone();
        if preset {
            step["confirmation"] = json!("automatic");
        } else {
            step["task_instructions"] = json!("无证据的重复修订");
        }
        let change = json!({"plan_revision_id":before["active_plan_revision_id"],"reason":"临时精简","operations":[{"type":"upsert_step","step":step}]});
        let preview = e.query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":change}),
            4,
        );
        assert!(
            preview.is_err(),
            "unjustified change accepted for preset={preset}"
        );
        assert!(
            cmd(
                &e,
                "workflow.change.apply",
                Some(root),
                json!({"changeset":change,"preview_hash":"stale"})
            )
            .is_err()
        );
        assert_eq!(
            runtime(&e, root)["runtime"]["active_plan_revision_id"],
            before["active_plan_revision_id"]
        );
    }
}

#[test]
fn t10_receipt_opens_two_branches_and_join_without_repeating_the_probe() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let mut c = request(&e, false);
    let doc = json!({"schema_version":6,"orchestrator_role_ref":ROLE,
        "stages":[{"key":"work","name":"整理"}],"steps":[
          {"key":"discover","name":"收集","stage":"work","executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
            "arguments":{"checks":{"type":"constant","value":["cost","date"]}},"output_mapping":{"receipt":""}},
            "outputs":{"receipt":{"delivery_ref":"fixture-delivery-object:1"}}},
          {"key":"report","name":"整理","stage":"work","executor":{"type":"agent","role_ref":ROLE},"task_instructions":"依据收件整理",
            "inputs":{"observed":{"type":"source","source":{"step":"discover","port":"receipt"}}},"dependencies":["discover"],
            "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}}
        ],"outputs":{"result":{"step":"report","port":"result"}}});
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"收件后规划","document":doc}),
    )
    .unwrap();
    let source = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    c.payload["workflow_ref"] = source["id"].clone();
    let result = reserve(&e, c);
    let root = result["id"].as_str().unwrap();
    let submitted = submit(
        &mut e,
        json!({"reason":"根据登记结果执行核对","nodes":[{"key":"discover","tool_ref":"builtin-tool-materials-capture:2","inputs":{"checks":{"type":"constant","value":["cost","date"]}},"dependencies":[]},{"key":"report","role_ref":ROLE,"dependencies":["discover"],"task":"覆盖需要的核对项"}],"result":"report"}),
    );
    assert!(submitted.success, "{submitted:?}");
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(root),
        json!({"step":"discover"}),
    )
    .unwrap();
    let intent = e
        .pending_workflow_intents()
        .unwrap()
        .into_iter()
        .find(|r| r.data["method"] == "workflow.tool.execute")
        .unwrap();
    let command: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
    let prepared = e.prepare_configured_platform(&command).unwrap().unwrap();
    let dispatch = e.enqueue_prepared_platform_tool(&command, prepared.request(), &prepared);
    e.observe_workflow_intent(&intent, &dispatch).unwrap();
    dispatch.unwrap();
    e.drive_platform_tools().unwrap();
    e.evaluate_workflows().unwrap();
    // Its rules hold, so the platform accepted it already.
    let before = runtime(&e, root)["runtime"].clone();
    let proof = &before["steps"][0];
    assert_eq!(proof["status"], "completed");
    let template = &before["plan"]["document"]["steps"][1];
    let mut join = template.clone();
    let mut ops = vec![];
    for key in ["cost", "date"] {
        let mut branch = template.clone();
        branch["key"] = json!(key);
        branch["name"] = json!(key);
        branch["node_id"] = json!("");
        branch["task_instructions"] = json!(format!("核对 {key}"));
        ops.push(json!({"type":"upsert_step","step":branch}));
        join["dependencies"]
            .as_array_mut()
            .unwrap()
            .push(json!(key));
        join["inputs"][key] = json!({"type":"source","source":{"step":key,"port":"result"}});
    }
    ops.push(json!({"type":"upsert_step","step":join}));
    let changes = json!({"plan_revision_id":before["active_plan_revision_id"],"reason":"收件要求核对成本和日期","operations":ops});
    let preview = |e: &Engine| {
        e.query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            4,
        )
        .unwrap()
    };
    let old = preview(&e);
    let audit = &old["replanning"];
    assert_eq!(audit["added"], json!(["cost", "date"]));
    assert_eq!(
        audit["evidence"][proof["id"].as_str().unwrap()]["outputs"],
        proof["outputs"]
    );
    assert_eq!(audit["iteration"], 1);
    drop(e);
    let e = engine(dir.path());
    assert_eq!(preview(&e)["preview_hash"], old["preview_hash"]);
    let payload = json!({"changeset":changes,"preview_hash":old["preview_hash"]});
    cmd(&e, "workflow.change.apply", Some(root), payload.clone()).unwrap();
    assert!(cmd(&e, "workflow.change.apply", Some(root), payload).is_err());
    let current = runtime(&e, root)["runtime"].clone();
    assert_ne!(
        current["active_plan_revision_id"],
        before["active_plan_revision_id"]
    );
    assert_eq!(current["steps"][0]["id"], proof["id"]);
    assert_eq!(current["steps"][0]["outputs"], proof["outputs"]);
    assert_eq!(current["steps"].as_array().unwrap().len(), 4);
    let history = || {
        e.query(
            "query.orchestration",
            &json!({"id":result["data"]["controller_id"],"view":"current"}),
            4,
        )
        .unwrap()["admission"]["revisions"]
            .clone()
    };
    let revisions = history();
    assert_eq!(revisions.as_array().unwrap().len(), 1);
    assert_eq!(revisions[0]["preview_hash"], old["preview_hash"]);
    assert_eq!(revisions[0]["sources"][0]["outputs"], proof["outputs"]);
    assert_eq!(revisions[0]["graph"].as_array().unwrap().len(), 4);
    assert_eq!(history(), revisions);
    for key in ["cost", "date"] {
        let branch = current["plan"]["document"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["key"] == key)
            .unwrap();
        assert_eq!(branch["dependencies"], json!(["discover"]));
    }
    let mut again = current["plan"]["document"]["steps"][1].clone();
    again["task_instructions"] = json!("原地重复");
    let retry = json!({"plan_revision_id":current["active_plan_revision_id"],"reason":"尚无新证据","operations":[{"type":"upsert_step","step":again}]});
    let rejected = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":retry}),
            4,
        )
        .unwrap_err();
    assert!(rejected.message.contains("新交付"), "{rejected:?}");
}

/// A manager that stays in one turn and makes each call the test gives it.
struct Acting {
    script: Arc<manager_actions::Script>,
    next: Arc<std::sync::Mutex<Option<(String, Value)>>>,
}
impl Acting {
    fn new() -> Self {
        let next = Arc::new(std::sync::Mutex::new(None::<(String, Value)>));
        let queued = next.clone();
        let script = manager_actions::Script::new(
            move |_| match queued.lock().unwrap().take() {
                Some((method, arguments)) => manager_actions::Move::Call(method, arguments),
                None => manager_actions::Move::Hold,
            },
            |_, _| unreachable!("no worker runs here"),
        );
        Self { script, next }
    }
    fn replies(&self) -> Vec<ToolReceipt> {
        let turns = self.script.turns.lock().unwrap();
        turns
            .values()
            .flat_map(|turn| turn.replies.clone())
            .collect()
    }
    fn call(&self, e: &Engine, method: &str, arguments: Value) -> ToolReceipt {
        let known = self.replies().len();
        *self.next.lock().unwrap() = Some((method.into(), arguments));
        self.script.release();
        manager_actions::drive_until(e, || self.replies().len() > known);
        self.replies()
            .get(known)
            .expect("the call is answered")
            .clone()
    }
}

/// Runs one tool step to its end.
fn run_tool_step(e: &Engine, root: &str, step: &str) {
    cmd(
        e,
        "workflow.step.dispatch",
        Some(root),
        json!({"step":step}),
    )
    .unwrap();
    let intent = e
        .pending_workflow_intents()
        .unwrap()
        .into_iter()
        .find(|r| r.data["method"] == "workflow.tool.execute")
        .unwrap();
    let command: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
    let prepared = e.prepare_configured_platform(&command).unwrap().unwrap();
    let dispatch = e.enqueue_prepared_platform_tool(&command, prepared.request(), &prepared);
    e.observe_workflow_intent(&intent, &dispatch).unwrap();
    dispatch.unwrap();
    e.drive_platform_tools().unwrap();
    e.evaluate_workflows().unwrap();
}

/// A plan the manager wrote and whose first step is done, so its evidence allows a revision.
/// `aside` is a second tool step that has not started.
fn planned_with_evidence(e: &mut Engine, manager: &Acting) -> (String, Value) {
    e.harness = manager.script.clone();
    let mut c = request(e, false);
    let step = |key: &str, dependencies: Value| {
        json!({"key":key,"name":key,"stage":"work","executor":{"type":"agent","role_ref":ROLE},
            "task_instructions":"整理","dependencies":dependencies,
            "outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}})
    };
    let tool = |key: &str| {
        json!({"key":key,"name":key,"stage":"work","executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
            "arguments":{"checks":{"type":"constant","value":["cost"]}},"output_mapping":{"receipt":""}},
            "outputs":{"receipt":{"delivery_ref":"fixture-delivery-object:1"}}})
    };
    let before_report = json!(["discover", "probe", "aside"]);
    let doc = json!({"schema_version":6,"orchestrator_role_ref":ROLE,"stages":[{"key":"work","name":"整理"}],"steps":[
        tool("discover"), step("probe", json!(["discover"])), step("report", before_report.clone()), tool("aside")],
        "outputs":{"result":{"step":"report","port":"result"}}});
    let draft = cmd(
        e,
        "workflow.create",
        None,
        json!({"name":"先探测再整理","document":doc}),
    )
    .unwrap();
    c.payload["workflow_ref"] =
        cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap()["id"].clone();
    let root = reserve(e, c)["id"].as_str().unwrap().to_owned();
    manager_actions::drive_until(e, || !manager.script.wakeups().is_empty());
    let planning = manager.script.wakeups()[0]["planning"].clone();
    let capture = |key: &str| {
        json!({"key":key,"tool_ref":"builtin-tool-materials-capture:2",
            "inputs":{"checks":{"type":"constant","value":["cost"]}},"dependencies":[]})
    };
    let plan = json!({"reason":"先探测再整理","nodes":[
        capture("discover"),
        {"key":"probe","role_ref":ROLE,"dependencies":["discover"],"task":"探测"},
        {"key":"report","role_ref":ROLE,"dependencies":before_report,"task":"整理"},
        capture("aside")],"result":"report"});
    let submitted = manager.call(
        e,
        "workflow.start",
        json!({"expected_revision":planning["expected_revision"],"workflow_ref":planning["workflow_ref"],
            "role_agent_bindings":planning["role_agent_bindings"],"inputs":{"plan":plan}}),
    );
    assert!(submitted.success, "{submitted:?}");
    run_tool_step(e, &root, "discover");
    let before = runtime(e, &root)["runtime"].clone();
    assert_eq!(status(&before, "discover"), "completed");
    (root, before)
}

fn status(run: &Value, key: &str) -> Value {
    let steps = run["steps"].as_array().unwrap();
    steps.iter().find(|step| step["step"] == key).unwrap()["status"].clone()
}

/// The step nobody needs leaves, and the one behind it no longer waits for it.
fn without(before: &Value, key: &str) -> Value {
    let steps = before["plan"]["document"]["steps"].as_array().unwrap();
    let find = |key: &str| steps.iter().find(|step| step["key"] == key).unwrap();
    let mut report = find("report").clone();
    if let Some(dependencies) = report["dependencies"].as_array_mut() {
        dependencies.retain(|dependency| dependency != key);
    }
    if let Some(inputs) = report["inputs"].as_object_mut() {
        inputs.retain(|_, binding| binding["source"]["step"] != key);
    }
    json!({"plan_revision_id":before["active_plan_revision_id"],"reason":"这个步骤的参数写错，绕过它",
        "operations":[{"type":"upsert_step","step":report},{"type":"remove_step","node_id":find(key)["node_id"]}]})
}

/// Asks a person for a change and approves it. Returns what the manager submits afterwards.
fn approved(e: &Engine, root: &str, changes: &Value) -> Value {
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            4,
        )
        .unwrap();
    let approval = &preview["approval"];
    let mut arguments = approval["arguments"].clone();
    let pending = cmd(
        e,
        "workflow.decision.request",
        Some(root),
        json!({"operation":approval["operation"],"arguments":arguments,"reason":"请批准绕过"}),
    )
    .unwrap();
    let signed = cmd(
        e,
        "workflow.decision.resolve",
        pending["id"].as_str(),
        json!({"approved":true,"reason":"同意绕过"}),
    )
    .unwrap();
    arguments["decision_ref"] = signed["decision_ref"].clone();
    arguments
}

/// Other steps go on while a person reads the request. That takes nothing away from what
/// was approved, so the manager need not ask again.
#[test]
fn an_approved_change_survives_the_progress_of_other_steps() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let manager = Acting::new();
    let (root, before) = planned_with_evidence(&mut e, &manager);
    let arguments = approved(&e, &root, &without(&before, "probe"));
    run_tool_step(&e, &root, "aside");
    let later = runtime(&e, &root)["runtime"].clone();
    assert_eq!(status(&later, "aside"), "completed");

    // Only the text that was approved.
    let mut other = arguments.clone();
    other["changeset"]["reason"] = json!("换一个理由");
    let refused = manager.call(&e, "workflow.change.apply", other);
    assert!(!refused.success);
    let refused = refused.error.unwrap();
    let message = refused["message"].as_str().unwrap();
    assert!(message.contains("changeset"), "{message}");

    // Without the signature a preview that is out of date stays refused.
    let mut unsigned = arguments.clone();
    unsigned.as_object_mut().unwrap().remove("decision_ref");
    let refused = manager.call(&e, "workflow.change.apply", unsigned);
    assert!(!refused.success);

    let applied = manager.call(&e, "workflow.change.apply", arguments);
    assert!(applied.success, "{applied:?}");
    e.drive_workflow_changes().unwrap();
    let after = runtime(&e, &root)["runtime"].clone();
    let steps = after["plan"]["document"]["steps"].as_array().unwrap();
    assert!(steps.iter().all(|step| step["key"] != "probe"));
    assert_eq!(status(&after, "aside"), "completed");
}

/// The person never saw the result the step delivered after the request.
#[test]
fn an_approved_change_does_not_discard_work_delivered_after_the_request() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let manager = Acting::new();
    let (root, before) = planned_with_evidence(&mut e, &manager);
    let arguments = approved(&e, &root, &without(&before, "aside"));
    run_tool_step(&e, &root, "aside");

    let refused = manager.call(&e, "workflow.change.apply", arguments);
    assert!(!refused.success);
    let refused = refused.error.unwrap();
    let message = refused["message"].as_str().unwrap();
    assert!(message.contains("aside"), "{message}");
    assert!(message.contains("重新请求"), "{message}");
    let after = runtime(&e, &root)["runtime"].clone();
    assert_eq!(
        after["active_plan_revision_id"],
        before["active_plan_revision_id"]
    );
    assert_eq!(status(&after, "aside"), "completed");
}

#[test]
fn a_person_may_approve_the_exact_change_a_manager_cannot_make_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let manager = Acting::new();
    let (root, before) = planned_with_evidence(&mut e, &manager);
    let changes = without(&before, "probe");
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            4,
        )
        .unwrap();
    assert_eq!(preview["replanning"]["authority"], "human");
    assert_eq!(preview["replanning"]["removed"], json!(["probe"]));
    let approval = &preview["approval"];
    let mut arguments = approval["arguments"].clone();

    // Alone the manager is refused and the plan stays.
    let refused = manager.call(&e, "workflow.change.apply", arguments.clone());
    assert!(!refused.success);
    assert_eq!(
        refused.error.unwrap()["code"],
        "human_decision_required",
        "the change needs a signature"
    );
    let current = runtime(&e, &root);
    assert_eq!(
        current["runtime"]["active_plan_revision_id"],
        before["active_plan_revision_id"]
    );

    // A request that could not be applied after the approval is refused at once.
    let ask = |arguments: &Value| {
        cmd(
            &e,
            "workflow.decision.request",
            Some(&root),
            json!({"operation":approval["operation"],"arguments":arguments,"reason":"请批准绕过探测"}),
        )
    };
    let incomplete =
        json!({"plan_revision_id":before["active_plan_revision_id"],"changeset":changes});
    let error = ask(&incomplete).unwrap_err();
    assert!(error.message.contains("preview_hash"), "{error:?}");

    let pending = ask(&arguments).unwrap();
    let signed = cmd(
        &e,
        "workflow.decision.resolve",
        pending["id"].as_str(),
        json!({"approved":true,"reason":"同意绕过"}),
    )
    .unwrap();
    arguments["decision_ref"] = signed["decision_ref"].clone();
    let applied = manager.call(&e, "workflow.change.apply", arguments);
    assert!(applied.success, "{applied:?}");
    e.drive_workflow_changes().unwrap();
    let change = manager_actions::records(&e, "workflow_change")
        .pop()
        .unwrap();
    assert_eq!(
        change.data["status"],
        "applied",
        "{}",
        json!(change.data)["reason"]
    );
    let after = runtime(&e, &root)["runtime"].clone();
    let keys = after["plan"]["document"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["key"].clone())
        .collect::<Vec<_>>();
    assert_eq!(json!(keys), json!(["discover", "report", "aside"]));
    assert_eq!(after["steps"][0]["id"], before["steps"][0]["id"]);
}

#[test]
fn t13_repeated_invalid_plan_pauses_and_keeps_the_unresolved_goal_on_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let r = reserve(&e, request(&e, false));
    let plan = json!({"reason":"未知岗位","nodes":[{"key":"invalid","dependencies":[],"role_ref":"unavailable:1","task":"核验"}],"result":"invalid"});
    let manager = Arc::new(NativeManager {
        plan_change: Some(plan.clone()),
        corrected_plan: Some(plan),
        ..Default::default()
    });
    e.harness = manager.clone();
    let id = r["data"]["controller_id"].as_str().unwrap();
    let read = |e: &Engine| {
        e.store
            .snapshot()
            .unwrap()
            .configuration(id)
            .unwrap()
            .data
            .clone()
    };
    for _ in 0..32 {
        drive_manager(&e);
        if read(&e)["status"] == "paused" {
            break;
        }
    }
    let paused = read(&e);
    assert_eq!(paused["status"], "paused", "{}", paused["reason"]);
    assert_eq!(paused["plan_rejections"].as_array().unwrap().len(), 3);
    assert!(paused["planning"]["goal"].is_string());
    assert!(paused["root_instance_id"].is_null());
    assert_eq!(paused["epoch"], 2);
    drop(e);
    let mut e = engine(dir.path());
    e.harness = manager;
    for _ in 0..3 {
        drive_manager(&e);
    }
    assert_eq!(read(&e)["plan_rejections"], paused["plan_rejections"]);
    assert_eq!(read(&e)["status"], "paused");
    assert!(
        !e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|row| row.r#type == "workflow_instance")
    );
}

#[test]
fn a_manager_that_corrects_what_it_is_told_is_not_paused_for_the_refusal_before() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let r = reserve(&e, request(&e, false));
    let node = |role: &str, dependency: Value| json!({"reason":"核验","nodes":[{"key":"check","dependencies":dependency,"role_ref":role,"task":"核验"}],"result":"check"});
    e.harness = Arc::new(NativeManager {
        // The first refusal is dealt with; the plan then keeps failing for another reason.
        plan_change: Some(node("unavailable:1", json!([]))),
        corrected_plan: Some(node(ROLE, json!(["missing"]))),
        ..Default::default()
    });
    let id = r["data"]["controller_id"].as_str().unwrap();
    let read = |e: &Engine| {
        e.store
            .snapshot()
            .unwrap()
            .configuration(id)
            .unwrap()
            .data
            .clone()
    };
    for _ in 0..32 {
        drive_manager(&e);
        if read(&e)["status"] == "paused" {
            break;
        }
    }
    assert_eq!(read(&e)["status"], "paused");
    assert_eq!(read(&e)["plan_rejections"].as_array().unwrap().len(), 3);
    let refused = e
        .store
        .snapshot()
        .unwrap()
        .governance
        .iter()
        .filter(|row| row.data["method"] == "workflow.start" && row.data["status"] == "failed")
        .count();
    assert_eq!(refused, 4, "the corrected refusal does not count");
}

#[test]
fn auto_plan_t22_saved_project_work_override_and_frozen_driver_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let c = request(&e, true);
    let owner = c.target.as_deref();
    let base = json!({"workflow_ref":c.payload["workflow_ref"],"role_agent_bindings":{(ROLE):manager_agent()}});
    let save = |payload| cmd(&e, "project.configuration.update", owner, payload).unwrap();
    assert_eq!(
        save(base.clone())["data"]["orchestration"]["mode"],
        "agent-auto"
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
    new_default["orchestration"] = json!({"mode":"agent-workflow"});
    assert_eq!(
        save(new_default)["data"]["orchestration"]["mode"],
        "agent-workflow"
    );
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

#[test]
fn committed_native_plan_start_restores_its_record_before_replaying_the_action() {
    use devdesk_core::concurrency::{CommitOutcome, PreparedChangeSet};
    use std::sync::atomic::{AtomicBool, Ordering};
    struct BusyAfterStart {
        inner: Arc<dyn ProjectStore>,
        armed: AtomicBool,
    }
    delegate_aux_store_ports!(BusyAfterStart);
    impl ResourceCommitStore for BusyAfterStart {
        fn root(&self) -> String {
            self.inner.root()
        }
        fn snapshot(&self) -> Result<ProjectState> {
            self.inner.snapshot()
        }
        fn replay(&self, id: &str, fp: &str) -> Result<Option<Value>> {
            self.inner.replay(id, fp)
        }
        delegated_resource_commit_store!();
        fn submit_changes(&self, prepared: &PreparedChangeSet) -> Result<CommitOutcome> {
            let result = self.inner.submit_changes(prepared)?;
            if prepared.command_id.ends_with(":action")
                && prepared.result["type"] == "workflow_instance"
                && self.armed.swap(false, Ordering::SeqCst)
            {
                return Err(err(
                    "storage_busy",
                    "response read contended after durable plan admission",
                ));
            }
            Ok(result)
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let command = request(&e, false);
    let reserved = reserve(&e, command);
    let store = Arc::new(BusyAfterStart {
        inner: e.store.clone(),
        armed: AtomicBool::new(true),
    });
    e.store = store.clone();
    let manager = Arc::new(NativeManager {
        plan_change: Some(json!({"reason":"Preserve the exact reviewed plan",
            "nodes":[{"key":"report","role_ref":ROLE,"dependencies":[],"task":"Read the frozen evidence. ".repeat(20)}],"result":"report"})),
        ..Default::default()
    });
    e.harness = manager.clone();
    for _ in 0..40 {
        drive_manager(&e);
        if !manager.replies.lock().unwrap().is_empty() {
            break;
        }
    }
    assert!(
        !store.armed.load(Ordering::SeqCst),
        "the committed-start interruption was exercised; replies: {:?}",
        manager.replies.lock().unwrap()
    );
    let replies = manager.replies.lock().unwrap();
    assert_eq!(replies.len(), 1);
    assert!(replies[0].success, "{:?}", replies[0]);
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_instance")
            .count(),
        1
    );
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_plan_admission")
            .count(),
        1
    );
    let root = state
        .configuration(reserved["id"].as_str().unwrap())
        .unwrap();
    assert!(root.data["plan"]["document_override"].as_bool().unwrap());
    assert_eq!(
        root.data["plan"]["document"]["steps"][0]["task_instructions"],
        "Read the frozen evidence. ".repeat(20)
    );
    assert!(
        state
            .governance
            .iter()
            .any(|r| r.r#type == "controller_tool_call"
                && r.data["method"] == "workflow.start"
                && r.data["status"] == "succeeded")
    );
}

#[test]
fn auto_plan_human_reserved_successor_keeps_its_own_gate_after_a_governed_run() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let mut next = request(&e, true);
    let mut first = next.clone();
    first.command_id = id();
    first.payload["orchestration"]["mode"] = json!("manual");
    let prior = e.execute("workflow.start", first).unwrap();
    assert_eq!(prior["data"]["human_governance"], true);
    cmd(
        &e,
        "workflow.cancel",
        prior["id"].as_str(),
        json!({"reason":"改用新材料"}),
    )
    .unwrap();
    for _ in 0..16 {
        e.tick(1).unwrap();
        let state = e.store.snapshot().unwrap();
        if state
            .configuration(prior["id"].as_str().unwrap())
            .unwrap()
            .data["status"]
            == "cancelled"
        {
            break;
        }
    }
    next.expected_revision = Some(e.store.snapshot().unwrap().projects[0].revision);
    let reserved = e.execute("workflow.start", next.clone()).unwrap();
    let proposal = json!({"reason":"按新材料执行原审核","nodes":[{"key":"one","role_ref":ROLE,"task":"执行审核一","dependencies":[]},{"key":"two","role_ref":ROLE,"task":"执行审核二","confirmation":"human","dependencies":["one"]}],"result":"two"});
    let receipt = submit(&mut e, proposal);
    assert!(receipt.success, "{receipt:?}");
    let state = e.store.snapshot().unwrap();
    let root = state
        .configuration(reserved["id"].as_str().unwrap())
        .unwrap();
    assert_ne!(root.id, prior["id"]);
    assert_eq!(root.data["human_governance"], true);
    assert_eq!(
        root.data["plan"]["document"]["steps"][1]["confirmation"],
        "human"
    );
    assert_eq!(reserved, e.execute("workflow.start", next).unwrap());
}

#[test]
fn operator_runtime_selection_preserves_auto_admission_across_restart_and_resume() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    let c = request(&e, false);
    let result = reserve(&e, c);
    let controller = result["data"]["controller_id"].as_str();
    let root = result["id"].as_str().unwrap();
    let receipt = submit(
        &mut e,
        json!({"reason":"形成结论","nodes":[{"key":"report","role_ref":ROLE,"task":"交付分析","dependencies":[]}],"result":"report"}),
    );
    assert!(receipt.success, "{receipt:?}");
    cmd(&e, "orchestration.takeover", controller, json!({})).unwrap();
    for _ in 0..5 {
        e.tick_conversations(4).unwrap();
    }
    let before = runtime(&e, root)["runtime"].clone();
    let selection = json!({"model_ref":"builtin-model-gpt-6-2-sol-high:1","harness_ref":"builtin-harness-codex-managed:2"});
    let mut operation = selection.clone();
    operation["type"] = json!("set_runtime");
    let changes = json!({"plan_revision_id":before["active_plan_revision_id"],"reason":"授权临时切换运行环境","operations":[operation]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            1,
        )
        .unwrap();
    assert_eq!(preview["affected"], json!([]));
    assert_eq!(preview["replanning"]["iteration"], 0);
    cmd(
        &e,
        "workflow.change.apply",
        Some(root),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    drop(e);
    let e = engine(dir.path());
    let after = runtime(&e, root)["runtime"].clone();
    assert_eq!(after["steps"][0]["id"], before["steps"][0]["id"]);
    assert_ne!(
        before["active_plan_revision_id"],
        after["active_plan_revision_id"]
    );
    let contents = e.store.snapshot().unwrap();
    let current = &contents.configuration(root).unwrap().data;
    assert_eq!(
        current["plan"]["role_runtime_bindings"][ROLE],
        selection,
        "keys: {:?}, bindings: {:?}",
        current["plan"]
            .as_object()
            .map(|m| m.keys().collect::<Vec<_>>()),
        current["plan"]["role_runtime_bindings"]
    );
    let query = || {
        e.query(
            "query.orchestration",
            &json!({"id":controller,"view":"current"}),
            4,
        )
        .unwrap()
    };
    let view = query();
    assert_eq!(view["record"]["data"]["status"], "paused");
    assert_eq!(view["admission"]["revisions"][0]["iteration"], 0);
    assert_eq!(
        view["admission"]["revisions"][0]["parent"],
        before["active_plan_revision_id"]
    );
    let change_id = view["admission"]["revisions"][0]["id"].as_str().unwrap();
    // Only alter the history read. Never edit the immutable authorization.
    struct HistoryView {
        inner: Arc<dyn ports::ProjectStore>,
        trace: Value,
    }
    impl ResourceCommitStore for HistoryView {
        fn root(&self) -> String {
            self.inner.root()
        }
        fn snapshot(&self) -> Result<ProjectState> {
            self.inner.snapshot()
        }
        delegated_resource_commit_store!(without_reads);
        fn read_resources(
            &self,
            keys: &[concurrency::ResourceKey],
        ) -> Result<Vec<concurrency::ResourceSnapshot>> {
            let mut rows = self.inner.read_resources(keys)?;
            for row in &mut rows {
                if row.resource.kind == "workflow_change_for_plan"
                    && let Some(encoded) = row.value.as_mut()
                {
                    let mut item = self.inner.restore_runtime_record(encoded)?;
                    item["data"]["preview"]["footprint"]["replanning"] = self.trace.clone();
                    *encoded = item;
                }
            }
            Ok(rows)
        }
    }
    delegate_aux_store_ports!(HistoryView);
    let fixture = |trace: Value| {
        let reader = Engine::new(
            Arc::new(HistoryView {
                inner: e.store.clone(),
                trace,
            }),
            Arc::new(FileArtifacts::new(dir.path().into())),
            runtime::adapters(),
        );
        reader
            .query(
                "query.orchestration",
                &json!({"id":controller,"view":"current"}),
                4,
            )
            .unwrap()
    };
    let legacy = fixture(json!({"iteration":0,"added_total":0,"evidence":{}}));
    assert_eq!(
        legacy["admission"]["revisions"][0]["id"], change_id,
        "{:?}",
        legacy["history_warnings"]
    );
    let degraded = fixture(json!({"admission_id":"unverified"}));
    assert_eq!(degraded["record"]["data"]["status"], "paused");
    assert_eq!(degraded["admission"]["revisions"], json!([]));
    assert_eq!(
        degraded["history_warnings"][0]["plan"],
        after["active_plan_revision_id"]
    );
    let reply = cmd(&e, "orchestration.resume", controller, json!({})).unwrap();
    assert_eq!(reply["controller"]["role_runtime_binding"], selection);
    assert_eq!(query()["record"]["data"]["status"], "active");
    let persisted = e.store.snapshot().unwrap();
    let manager = persisted.configuration(controller.unwrap()).unwrap();
    assert_eq!(manager.data["role_runtime_binding"], selection);
    assert_eq!(manager.data["root_instance_id"], root);
}
