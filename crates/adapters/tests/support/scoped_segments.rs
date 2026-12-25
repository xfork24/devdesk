//! Real bilateral Agent turns, durable grants, original commands and SQLite.
use super::*;
#[path = "../../../../tests/support/workflow_intents.rs"]
mod workflow_intents;
const DISPATCH: &str = "workflow.segment.dispatch";

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn start(e: &Engine) -> Id {
    start_mode(e, None)
}
fn start_mode(e: &Engine, planning: Option<&Peers>) -> Id {
    let project = e
        .execute(
            "project.create",
            cmd(json!({"title":"Concurrent planners"})),
        )
        .unwrap();
    let project = project["id"].as_str().unwrap();
    let mut doc = e
        .store
        .snapshot()
        .unwrap()
        .configuration("builtin-devdesk-workflow-smoke:1")
        .unwrap()
        .data
        .clone();
    let mut step = doc["steps"][0].clone();
    step["confirmation"] = json!("automatic");
    let mut steps = Vec::new();
    for key in ["one", "two", "three", "four"] {
        let mut item = step.clone();
        item["key"] = json!(key);
        item["name"] = json!(key);
        item.as_object_mut().unwrap().remove("node_id");
        doc["outputs"][key] = json!({"step":key,"port":"receipt"});
        steps.push(item);
    }
    steps.push(json!({"key":"join","stage":"check","name":"Combine","executor":{"type":"control"},"dependencies":["one","two","three","four"]}));
    doc["steps"] = json!(steps);
    doc.as_object_mut().unwrap().remove("orchestrator_role_ref");
    let mut payload = json!({"role_agent_bindings":{},"orchestration":{"mode":"manual"}});
    if let Some(agent) = planning {
        let role = "software-development.role-team-manager:2";
        doc["orchestrator_role_ref"] = json!(role);
        payload = json!({"orchestration":{"mode":"agent_auto"},"user_request":"Obtain all four reviewed receipts",
           "orchestrator_role_ref":role,"role_agent_bindings":{role:crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")}});
        // Dynamic compose: every node is an explicit Agent task and the join is the final delivery.
        let nodes=doc["steps"].as_array().unwrap().iter().map(|step|{
            let dependencies=step.get("dependencies").cloned().unwrap_or(json!([]));
            match step["executor"]["tool_ref"].as_str() {
                Some(tool)=>json!({"key":step["key"],"tool_ref":tool,"inputs":step["executor"].get("arguments").cloned().unwrap_or(json!({})),"dependencies":dependencies}),
                None=>json!({"key":step["key"],"role_ref":role,"task":"Combine the four receipts","dependencies":dependencies}),
            }
        }).collect::<Vec<_>>();
        *agent.root_plan.lock().unwrap() = Some(
            json!({"nodes":nodes,"result":"join","reason":"Collect independent receipts and join on all four"}),
        );
    }
    let draft = e
        .execute(
            "workflow.create",
            cmd(json!({"name":"Subgraphs","document":doc})),
        )
        .unwrap();
    let workflow = e
        .execute(
            "workflow.publish",
            Command {
                target: Some(draft["id"].as_str().unwrap().into()),
                expected_revision: draft["revision"].as_u64(),
                ..cmd(json!({}))
            },
        )
        .unwrap();
    let rev = e.store.project_metadata().unwrap().revision;
    payload["workflow_ref"] = workflow["id"].clone();
    let result = e
        .execute(
            "workflow.start",
            Command {
                target: Some(project.into()),
                expected_revision: Some(rev),
                ..cmd(payload)
            },
        )
        .unwrap();
    let root = result["id"].as_str().unwrap().to_owned();
    if let Some(agent) = planning {
        assert_eq!(result["data"]["status"], "planning");
        for _ in 0..24 {
            e.drive_controllers().unwrap();
            for intent in e.pending_workflow_intents().unwrap() {
                let method = intent.data["method"].as_str().unwrap();
                let c = serde_json::from_value(intent.data["command"].clone()).unwrap();
                let fingerprint = command_fingerprint(method, &c);
                let outcome = workflow_intents::execute(e, method, c, &fingerprint);
                e.observe_workflow_intent(&intent, &outcome).unwrap();
                outcome.unwrap();
            }
            e.drive_platform_tools().unwrap();
            e.tick(2).unwrap();
            if !agent.replies.lock().unwrap().is_empty() {
                break;
            }
        }
        let replies = agent.replies.lock().unwrap();
        assert!(replies.first().is_some_and(|r| r.success), "{replies:?}");
        let s = e.store.snapshot().unwrap();
        assert_eq!(
            s.configuration(&format!("workflow-driver:{root}"))
                .unwrap()
                .data["mode"],
            "agent_auto"
        );
        assert!(
            s.configuration(&format!("workflow-plan-admission:{root}"))
                .is_ok()
        );
    }
    root
}

fn pair(e: &Engine) -> (Id, Id) {
    named_pair(e, "architect")
}
fn named_pair(e: &Engine, recipient: &str) -> (Id, Id) {
    let project = e.store.project_id().unwrap();
    let (a, b) = role_pair(e, &project, recipient);
    settle(e);
    open(e, &project, &a, &b);
    (a, b)
}
fn action(e: &Engine, root: &str, mut payload: Value) -> Command {
    let s = e.store.snapshot().unwrap();
    let current = s.configuration(root).unwrap();
    payload["plan_revision_id"] = current.data["active_plan_revision_id"].clone();
    payload["control_version"] = current.data["control_version"].clone();
    Command {
        target: Some(root.into()),
        expected_revision: Some(current.revision),
        ..cmd(payload)
    }
}
fn reserve(e: &Engine, root: &str, team: &(Id, Id), steps: &[&str]) -> Command {
    action(
        e,
        root,
        json!({"steps":steps,"reason":"Capture these records", "planner":{"session_id":team.0,"expires_at":now_ms()+900000,"max_operations":steps.len()*2}}),
    )
}
fn read(e: &Engine, id: &Value) -> Value {
    let project = e.store.project_id().unwrap();
    e.query(
        "query.workflow_record",
        &json!({"project_id":project,"owner_id":project,"record_id":id}),
        0,
    )
    .unwrap()["record"]
        .clone()
}
fn invite(
    peers: &Peers,
    e: &Engine,
    team: &(Id, Id),
    grant: &Value,
    revision: u64,
    order: &[&str],
) {
    peers.schedules.lock().unwrap().insert(
        team.1.clone(),
        json!({"revision":revision,"order":order,"reason":"Inspect the most recent source first"}),
    );
    say(
        e,
        &team.0,
        json!({"message":{"message_id":id(),"kind":"delegate","text":grant["invitation"].to_string()}}),
    );
}
fn advance(e: &Engine) {
    e.drive_workflow_segments().unwrap();
    for intent in e.pending_workflow_intents().unwrap() {
        if intent.data["method"] != "workflow.tool.execute" {
            // The composed join is an Agent node; only the tool segments are driven here.
            continue;
        }
        let c = serde_json::from_value(intent.data["command"].clone()).unwrap();
        let prepared = e.prepare_configured_platform(&c).unwrap().unwrap();
        let outcome = e.enqueue_prepared_platform_tool(&c, prepared.request(), &prepared);
        e.observe_workflow_intent(&intent, &outcome).unwrap();
        outcome.unwrap();
    }
    e.drive_platform_tools().unwrap();
    e.evaluate_workflows().unwrap();
}

#[test]
fn t17_two_planners_order_and_deliver_independent_original_steps() {
    let dir = tempfile::tempdir().unwrap();
    let peers = Arc::new(Peers::default());
    let e = create(dir.path(), &peers);
    let root = start_mode(&e, Some(&peers));
    let a = pair(&e);
    let b = named_pair(&e, "developer");
    let left = reserve(&e, &root, &a, &["one", "two"]);
    let right = reserve(&e, &root, &b, &["three", "four"]);
    let ga = e.execute(DISPATCH, left.clone()).unwrap();
    let gb = e.execute(DISPATCH, right).unwrap();
    assert_eq!(e.execute(DISPATCH, left).unwrap(), ga);
    assert!(
        e.execute(
            "workflow.step.dispatch",
            action(&e, &root, json!({"step":"one"}))
        )
        .is_err()
    );
    e.drive_workflow_segments().unwrap();
    assert!(e.pending_workflow_intents().unwrap().is_empty());
    // No result may leave either native session until both planners have started.
    peers
        .planning_barrier
        .lock()
        .unwrap()
        .extend([a.1.clone(), b.1.clone()]);
    invite(&peers, &e, &a, &ga, 1, &["two", "one"]);
    invite(&peers, &e, &b, &gb, 1, &["three", "four"]);
    settle(&e);
    let mut running = Vec::<String>::new();
    for _ in 0..10 {
        e.drive_workflow_segments().unwrap();
        let state = e.store.snapshot().unwrap();
        let instance = state.configuration(&root).unwrap();
        for step in instance.data["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["status"] == "running")
        {
            let key = step["step"].as_str().unwrap().to_owned();
            if !running.contains(&key) {
                running.push(key);
            }
        }
        if running.len() == 4 {
            break;
        }
    }
    assert!(peers.planning_barrier.lock().unwrap().is_empty());
    let left = read(&e, &ga["id"]);
    let right = read(&e, &gb["id"]);
    let state = e.store.snapshot().unwrap();
    let turns = [&left, &right].map(|g| {
        let result = &g["data"]["scope"]["versions"][0]["turns"][2];
        let t = state.turns.iter().find(|t| result == &t.id).unwrap();
        (t.started.unwrap(), t.finished.unwrap())
    });
    assert!(
        turns[0].0.max(turns[1].0) < turns[0].1.min(turns[1].1),
        "{turns:?}"
    );
    let position = |key: &str| running.iter().position(|s| s == key).unwrap();
    assert!(
        position("two") < position("one") && position("three") < position("four"),
        "{running:?}"
    );
    assert_eq!(e.pending_workflow_intents().unwrap().len(), 4);
    assert!(
        e.execute(
            "workflow.step.dispatch",
            action(&e, &root, json!({"step":"join"}))
        )
        .is_err()
    );
    let audit = named_pair(&e, "reviewer");
    say(
        &e,
        &audit.0,
        json!({"message":{"message_id":"ask","kind":"question","text":"Confirm receipt format"}}),
    );
    settle(&e);
    let project = e.store.project_id().unwrap();
    let reply = e
        .query_agent_messages(
            &json!({"project_id":project,"session_id":audit.0}),
            &InvocationContext::operator(
                Some(project.clone()),
                "local-engine".into(),
                "local_engine",
            ),
        )
        .unwrap();
    assert_eq!(
        reply["data"]["channel"]["messages"][1]["message"]["kind"],
        "answer"
    );
    for _ in 0..18 {
        advance(&e);
    }
    let mut output = vec![];
    let state = e.store.snapshot().unwrap();
    let instance = state.configuration(&root).unwrap();
    for (g, names) in [(&ga, ["one", "two"]), (&gb, ["three", "four"])] {
        let after = read(&e, &g["id"]);
        assert_eq!(
            after["data"]["status"], "completed",
            "{}",
            after["data"]["reason"]
        );
        // A live scoped segment owns dispatch and acceptance, including tool steps.
        assert_eq!(after["data"]["operations"], 4);
        let scope = &after["data"]["scope"];
        for name in names {
            let step = instance.data["steps"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["step"] == name)
                .unwrap();
            let decision = state
                .governance
                .iter()
                .find(|r| {
                    r.r#type == "workflow_decision"
                        && r.data["execution_id"] == step["id"]
                        && r.data["operation"] == "dispatch"
                })
                .unwrap();
            assert_eq!(decision.data["actor"]["authorization_id"], g["id"]);
            let mut acceptances = state.governance.iter().filter(|r| {
                r.r#type == "workflow_decision"
                    && r.data["execution_id"] == step["id"]
                    && r.data["operation"] == "accept"
            });
            let accepted = acceptances.next().unwrap();
            assert_eq!(accepted.data["actor"]["authorization_id"], g["id"]);
            assert!(acceptances.next().is_none());
            // Composed tool nodes publish their value on the `result` port.
            assert!(step["outputs"]["result"].is_string());
            output.push(json!({"step":name,"agent":scope["recipient"]["agent_instance_id"],"segment":g["id"],"execution":step["id"],"decision":decision.id,"output":step["outputs"]["result"]}));
        }
    }
    let join = e
        .execute(
            DISPATCH,
            action(
                &e,
                &root,
                json!({"steps":["join"],"reason":"Check and join both deliveries"}),
            ),
        )
        .unwrap();
    for _ in 0..4 {
        advance(&e);
    }
    // The composed join is an Agent node, so it stays open until its own session replies;
    // the dispatched segment must still be recorded against the root.
    assert!(join.is_object());
    assert_ne!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(&root)
            .unwrap()
            .data["status"],
        "failed"
    );
    eprintln!(
        "parallel-proof {}",
        json!({"root":root,"mode":state.configuration(&format!("workflow-driver:{root}")).unwrap().data["mode"],"admission":state.configuration(&format!("workflow-plan-admission:{root}")).unwrap().id,"turns":turns,"first":running,"results":output,"join":join["id"],"reply_turn":reply["data"]["channel"]["messages"][1]["turn_id"]})
    );
}

#[test]
fn t17_concurrent_planners_contend_for_one_step_once() {
    let dir = tempfile::tempdir().unwrap();
    let peers = Arc::new(Peers::default());
    let e = create(dir.path(), &peers);
    let root = start(&e);
    let a = pair(&e);
    let b = named_pair(&e, "developer");
    let barrier = std::sync::Barrier::new(2);
    let contend = |t: &(Id, Id)| {
        let request = reserve(&e, &root, t, &["one"]);
        barrier.wait();
        e.execute(DISPATCH, request)
    };
    let results = std::thread::scope(|s| {
        let task = s.spawn(|| contend(&a));
        let right = contend(&b);
        [task.join().unwrap(), right]
    });
    assert_eq!(
        results.iter().filter(|r| r.is_ok()).count(),
        1,
        "{results:?}"
    );
    let winner = results.iter().position(|r| r.is_ok()).unwrap();
    let team = [&a, &b][winner];
    let grant = results[winner].as_ref().unwrap();
    invite(&peers, &e, team, grant, 1, &["one"]);
    settle(&e);
    for _ in 0..8 {
        advance(&e);
    }
    let row = read(&e, &grant["id"]);
    assert_eq!(row["data"]["status"], "completed");
    assert_eq!(row["data"]["operations"], 2);
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .filter(|r| r.r#type == "platform_call" && r.data["request"]["instance_id"] == root)
            .count(),
        1
    );
    eprintln!(
        "competition-proof {}",
        json!({"root":root,"winner":grant["id"],"loser":results[1-winner].as_ref().unwrap_err().code,"operations":row["data"]["operations"]})
    );
}

fn transfer(e: &Engine, root: &str, grant: &Value, team: Option<&(Id, Id)>) -> Command {
    let g = read(e, &grant["id"]);
    let mut payload = json!({"steps":grant["invitation"]["steps"],"reason":"Reassign just these pending steps",
        "handoff":{"id":g["id"],"revision":g["revision"],"epoch":g["data"]["scope"]["epoch"]}});
    if let Some(team) = team {
        payload["planner"] = json!({"session_id":team.0,"expires_at":now_ms()+900000,"max_operations":g["data"]["max_operations"]});
    }
    action(e, root, payload)
}

#[test]
fn t18_one_timeout_only_stops_its_scope_and_old_epoch_cannot_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let peers = Arc::new(Peers::default());
    let e = create(dir.path(), &peers);
    let root = start(&e);
    let a = pair(&e);
    let b = named_pair(&e, "developer");
    let mut expiring = reserve(&e, &root, &a, &["one"]);
    expiring.payload["planner"]["expires_at"] = json!(now_ms() + 2000);
    let ga = e.execute(DISPATCH, expiring).unwrap();
    let gb = e
        .execute(DISPATCH, reserve(&e, &root, &b, &["three"]))
        .unwrap();
    invite(&peers, &e, &b, &gb, 1, &["three"]);
    settle(&e);
    let until = ga["invitation"]["expires_at"].as_u64().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(
        until.saturating_sub(now_ms()) + 10,
    ));
    for _ in 0..8 {
        advance(&e);
    }
    let first = read(&e, &ga["id"]);
    assert_eq!(first["data"]["status"], "stopped");
    assert!(first["data"]["reason"].as_str().unwrap().contains("到期"));
    assert_eq!(first["data"]["operations"], 0);
    let other = read(&e, &gb["id"]);
    assert_eq!(other["data"]["status"], "completed");
    let command = transfer(&e, &root, &ga, Some(&b));
    let successor = e.execute(DISPATCH, command.clone()).unwrap();
    assert_eq!(successor["invitation"]["epoch"], 2);
    assert_eq!(e.execute(DISPATCH, command.clone()).unwrap(), successor);
    let old = InvocationContext::workflow(
        WorkflowActor::Segment {
            authorization_id: ga["id"].as_str().unwrap().into(),
        },
        e.store.project_id(),
    );
    assert!(
        e.execute_in_context(
            "workflow.step.dispatch",
            action(&e, &root, json!({"step":"one"})),
            &old
        )
        .is_err()
    );
    invite(&peers, &e, &a, &ga, 1, &["one"]);
    settle(&e);
    e.drive_workflow_segments().unwrap();
    assert!(e.pending_workflow_intents().unwrap().is_empty());
    invite(&peers, &e, &b, &successor, 1, &["one"]);
    settle(&e);
    drop(e);
    let e = create(dir.path(), &peers);
    for _ in 0..8 {
        advance(&e);
    }
    assert_eq!(e.execute(DISPATCH, command).unwrap(), successor);
    assert_eq!(read(&e, &successor["id"])["data"]["operations"], 2);
    assert_eq!(read(&e, &ga["id"])["data"]["status"], "released");
    assert_eq!(read(&e, &gb["id"]), other);
    eprintln!(
        "transfer-proof {}",
        json!({"old":ga["id"],"new":successor["id"],"epoch":2,"unaffected":gb["id"]})
    );
}

#[test]
fn t18_unauthorized_cross_graph_waits_and_duplicate_requests_cannot_gain_scope() {
    let dir = tempfile::tempdir().unwrap();
    let peers = Arc::new(Peers::default());
    let e = create(dir.path(), &peers);
    let root = start(&e);
    let a = pair(&e);
    let b = named_pair(&e, "developer");
    let mut expanded = reserve(&e, &root, &a, &["one"]);
    expanded.payload["include_human"] = json!(true);
    assert!(e.execute(DISPATCH, expanded).is_err());
    let ga = e
        .execute(DISPATCH, reserve(&e, &root, &a, &["one"]))
        .unwrap();
    let gb = e
        .execute(DISPATCH, reserve(&e, &root, &b, &["two"]))
        .unwrap();
    for (team, grant, key, other) in [(&a, &ga, "one", "two"), (&b, &gb, "two", "one")] {
        invite(&peers, &e, team, grant, 1, &[key]);
        peers.schedules.lock().unwrap().get_mut(&team.1).unwrap()["wait_for"] = json!(other);
    }
    settle(&e);
    for _ in 0..5 {
        e.drive_workflow_segments().unwrap();
    }
    for g in [&ga, &gb] {
        let row = read(&e, &g["id"]);
        assert_eq!(row["data"]["status"], "stopped");
        assert!(row["data"]["reason"].as_str().unwrap().contains("等待"));
        assert_eq!(row["data"]["operations"], 0);
    }
    assert!(e.pending_workflow_intents().unwrap().is_empty());
    let mut handoff = transfer(&e, &root, &ga, Some(&b));
    handoff.payload["planner"]["max_operations"] = json!(3);
    assert!(e.execute(DISPATCH, handoff).is_err());
    let release = transfer(&e, &root, &ga, None);
    assert_eq!(e.execute(DISPATCH, release).unwrap()["status"], "released");
    let next = e
        .execute(DISPATCH, reserve(&e, &root, &a, &["one"]))
        .unwrap();
    invite(&peers, &e, &a, &next, 1, &["two"]);
    settle(&e);
    e.drive_workflow_segments().unwrap();
    assert_eq!(read(&e, &next["id"])["data"]["status"], "stopped");
    assert!(e.pending_workflow_intents().unwrap().is_empty());
}

fn change(e: &Engine, root: &str, key: &str) -> Result<Value> {
    let state = e.store.snapshot()?;
    let current = state.configuration(root)?;
    let mut step = current.data["plan"]["document"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == key)
        .unwrap()
        .clone();
    step["confirmation"] = json!("human");
    let changes = json!({"plan_revision_id":current.data["active_plan_revision_id"],"reason":"Require independent final review","operations":[{"type":"upsert_step","step":step}]});
    let preview = e.query(
        "workflow.change.preview",
        &json!({"id":root,"changeset":changes}),
        0,
    )?;
    e.execute(
        "workflow.change.apply",
        action(
            e,
            root,
            json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
        ),
    )
}

#[test]
fn t18_cross_scope_change_replans_only_after_affected_owner_releases() {
    let dir = tempfile::tempdir().unwrap();
    let peers = Arc::new(Peers::default());
    let e = create(dir.path(), &peers);
    let root = start(&e);
    let a = pair(&e);
    let b = named_pair(&e, "developer");
    let ga = e
        .execute(DISPATCH, reserve(&e, &root, &a, &["one"]))
        .unwrap();
    let gb = e
        .execute(DISPATCH, reserve(&e, &root, &b, &["two", "three"]))
        .unwrap();
    assert!(
        change(&e, &root, "one")
            .unwrap_err()
            .message
            .contains("收回对应子图")
    );
    let release = transfer(&e, &root, &ga, None);
    assert_eq!(e.execute(DISPATCH, release).unwrap()["status"], "released");
    let original = read(&e, &gb["id"]);
    let applied = change(&e, &root, "one").unwrap();
    for _ in 0..5 {
        e.drive_workflow_changes().unwrap();
    }
    let changed = read(&e, &applied["id"]);
    assert_eq!(
        changed["data"]["status"], "applied",
        "{}",
        changed["data"]["error"]
    );
    assert_eq!(read(&e, &gb["id"]), original);
    invite(&peers, &e, &b, &gb, 1, &["two", "three"]);
    settle(&e);
    e.drive_workflow_segments().unwrap();
    let first = read(&e, &gb["id"]);
    assert_eq!(first["data"]["scope"]["versions"][0]["revision"], 1);
    assert_eq!(first["data"]["operations"], 0);
    // A replacement manager must not redispatch nodes still held across a plan change.
    let coverage = concurrency::ResourceKey::new(
        "workflow_delegated_nodes",
        json!([
            root,
            "new-driver",
            changed["data"]["new_plan_revision_id"],
            "new-controller",
            2,
            2
        ])
        .to_string(),
    );
    let covered = e
        .store
        .read_resources(&[coverage])
        .unwrap()
        .remove(0)
        .value
        .unwrap();
    let held = first["data"]["node_ids"].as_array().unwrap();
    assert_eq!(covered.as_array().unwrap().len(), held.len());
    assert!(held.iter().all(|n| covered.as_array().unwrap().contains(n)));
    let current = e.store.snapshot().unwrap();
    let foreign = current.configuration(&root).unwrap().data["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step"] == "four")
        .unwrap();
    let actor = InvocationContext::workflow(
        WorkflowActor::Segment {
            authorization_id: gb["id"].as_str().unwrap().into(),
        },
        e.store.project_id(),
    );
    let mismatch = action(
        &e,
        &root,
        json!({"step":"two", "execution_id":foreign["id"],
        "scope_cursor":first["data"]["scope"]["cursor"]}),
    );
    assert!(
        e.execute_in_context("workflow.step.dispatch", mismatch, &actor)
            .unwrap_err()
            .message
            .contains("原委托步骤和执行")
    );
    assert!(e.pending_workflow_intents().unwrap().is_empty());
    invite(&peers, &e, &b, &gb, 2, &["three", "two"]);
    settle(&e);
    e.drive_workflow_segments().unwrap();
    let next = read(&e, &gb["id"]);
    assert_eq!(next["data"]["scope"]["versions"][1]["revision"], 2);
    assert_eq!(next["data"]["operations"], 0);
    e.drive_workflow_segments().unwrap();
    let pending = e.pending_workflow_intents().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        pending[0].definition_id,
        next["data"]["scope"]["bindings"]["three"]["execution_id"]
    );
    assert!(e.execute(DISPATCH, transfer(&e, &root, &gb, None)).is_err());
    for _ in 0..9 {
        advance(&e);
    }
    let done = read(&e, &gb["id"]);
    assert_eq!(done["data"]["operations"], 4);
    assert_eq!(done["data"]["status"], "completed");
    eprintln!(
        "change-proof {}",
        json!({"from":gb["invitation"]["plan_revision_id"],"to":changed["data"]["new_plan_revision_id"],"versions":next["data"]["scope"]["versions"],"operations":done["data"]["operations"]})
    );
}

#[test]
fn t18_revoked_sender_stops_and_transferred_budget_accounts_for_the_original_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let peers = Arc::new(Peers::default());
    let e = create(dir.path(), &peers);
    let root = start(&e);
    let a = pair(&e);
    let b = named_pair(&e, "developer");
    let g = e
        .execute(DISPATCH, reserve(&e, &root, &a, &["one"]))
        .unwrap();
    peers.planning_barrier.lock().unwrap().insert("hold".into());
    invite(&peers, &e, &a, &g, 1, &["one"]);
    let drafting = || {
        peers.pending.lock().unwrap().get(&a.1).is_some_and(|batch|batch.iter().any(|event|matches!(event,ConversationObservation::ToolCall{arguments,..} if arguments["message"]["kind"]=="result")))
    };
    for _ in 0..25 {
        step(&e);
        if drafting() {
            break;
        }
    }
    assert!(drafting());
    let premature = e
        .execute(DISPATCH, transfer(&e, &root, &g, Some(&b)))
        .unwrap_err();
    assert!(premature.message.contains("调度者未停止"), "{premature}");
    peers.planning_barrier.lock().unwrap().clear();
    settle(&e);
    e.drive_workflow_segments().unwrap();
    advance(&e);
    let before = read(&e, &g["id"]);
    assert_eq!(before["data"]["operations"], 1);
    let project = e.store.project_id().unwrap();
    let operator =
        InvocationContext::operator(Some(project.clone()), "local-engine".into(), "local_engine");
    let channel = e
        .query_agent_messages(&json!({"project_id":project,"session_id":a.0}), &operator)
        .unwrap();
    e.execute(
        "agent.channel.configure",
        Command {
            target: Some(a.0.clone()),
            expected_revision: channel["revision"].as_u64(),
            ..cmd(json!({"revoke":true}))
        },
    )
    .unwrap();
    for _ in 0..3 {
        advance(&e);
    }
    let stopped = read(&e, &g["id"]);
    assert_eq!(stopped["data"]["status"], "stopped");
    assert_eq!(stopped["data"]["operations"], 1);
    let replacement = e
        .execute(DISPATCH, transfer(&e, &root, &g, Some(&b)))
        .unwrap();
    assert_eq!(replacement["invitation"]["remaining"], 1);
    invite(&peers, &e, &b, &replacement, 1, &["one"]);
    settle(&e);
    for _ in 0..6 {
        advance(&e);
    }
    let after = read(&e, &replacement["id"]);
    assert_eq!(after["data"]["status"], "completed");
    assert_eq!(after["data"]["operations"], 2);
    let first = &before["data"]["scope"]["actions"][0];
    let last = &after["data"]["scope"]["actions"][0];
    assert_eq!(first["method"], "workflow.step.dispatch");
    assert_eq!(last["method"], "workflow.step.accept");
    assert_eq!(first["execution_id"], last["execution_id"]);
    assert_ne!(first["result_id"], last["result_id"]);
    eprintln!(
        "budget-proof {}",
        json!({"first":first,"last":last,"remaining":replacement["invitation"]["remaining"],"total":after["data"]["operations"]})
    );
}
