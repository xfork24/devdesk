#[macro_use]
#[path = "../../../tests/support/delegating_store.rs"]
mod delegating_store;
#[path = "../../../tests/support/configuration.rs"]
mod configuration_fixture;
#[path = "../../../tests/support/workflow_intents.rs"]
mod workflow_intents;
// Explicit Harness control through production commands and SQLite.
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
use devdesk_adapters::integrations::NativeTools;
use devdesk_adapters::{FileArtifacts, SqliteStore};
use devdesk_core::*;
use devdesk_domain::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
#[path = "support/appended_repair.rs"]
mod appended_repair;
#[path = "support/auto_plan.rs"]
mod auto_plan;
#[path = "support/contended_store.rs"]
mod contended_store;
#[path = "support/control_modes.rs"]
mod control_modes;
#[path = "support/decision_principals.rs"]
mod decision_principals;
#[path = "support/header_reuse.rs"]
mod header_reuse;
#[path = "support/improvement_matching.rs"]
mod improvement_matching;
#[path = "support/join_amendment.rs"]
mod join_amendment;
#[path = "support/manager_actions.rs"]
mod manager_actions;
#[path = "support/manager_adoption.rs"]
mod manager_adoption;
#[path = "support/manager_corrections.rs"]
mod manager_corrections;
#[path = "support/manager_replay.rs"]
mod manager_replay;
#[path = "support/parallel_calls.rs"]
mod parallel_calls;
#[path = "support/phase_gate.rs"]
mod phase_gate;
#[path = "support/platform_acceptance.rs"]
mod platform_acceptance;
#[path = "support/provider_waits.rs"]
mod provider_waits;
#[path = "support/review_fields.rs"]
mod review_fields;
#[path = "support/segment_actions.rs"]
mod segment_actions;
#[path = "support/silent_approval.rs"]
mod silent_approval;
#[path = "support/step_context.rs"]
mod step_context;
#[path = "support/step_exits.rs"]
mod step_exits;
#[path = "support/superseded_decisions.rs"]
mod superseded_decisions;

#[test]
fn a_later_human_stop_survives_reconciliation_of_an_earlier_kernel_stop() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(&e, document());
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    let state = e.store.snapshot().unwrap();
    let owner = state.configuration(&root).unwrap().clone();
    let execution = owner.data["steps"][0]["id"].as_str().unwrap().to_owned();
    let mut stopped = owner.clone();
    stopped.id = id();
    stopped.r#type = "workflow_stop".into();
    stopped.definition_id = execution.clone();
    stopped.version = 1;
    stopped.revision = 1;
    stopped.immutable = true;
    stopped.refs.clear();
    stopped.supersedes = None;
    stopped.data = json!({"actor":null,"origin":{"kind":"runtime_coordinator","execution_id":execution},"reason":"fixture: previously reconciled kernel timeout"});
    stopped.content_hash = content_digest(&stopped.refs, &stopped.data);
    let mut resolved = stopped.clone();
    resolved.id = id();
    resolved.r#type = "workflow_stop_reconciliation".into();
    resolved.definition_id = stopped.id.clone();
    resolved.data = json!({"issuer":"kernel_workspace_reconciliation","execution_id":execution});
    resolved.content_hash = content_digest(&resolved.refs, &resolved.data);
    e.store
        .seed_fixture_state(None, &mut |s| {
            s.governance.extend([stopped.clone(), resolved.clone()]);
            Ok(Value::Null)
        })
        .unwrap();
    cmd(
        &e,
        "workflow.execution.stop",
        Some(&root),
        json!({"execution_id":execution,"reason":"实际用户要求停止"}),
    )
    .unwrap();
    let key = devdesk_core::concurrency::ResourceKey::new(
        "workflow_step_authority",
        json!([root, execution]).to_string(),
    );
    assert_eq!(
        e.store.read_resources(&[key]).unwrap()[0]
            .value
            .as_ref()
            .unwrap()["stop_requested"],
        true
    );
    let after = e.store.snapshot().unwrap();
    assert!(after.governance.iter().any(|r| r.id == stopped.id));
    assert!(after.governance.iter().any(|r| r.id == resolved.id));
    assert!(
        after
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_stop_reassertion"
                && r.definition_id == execution
                && r.data["actor"]["kind"] == "human")
    );
}

#[test]
fn sqlite_retains_improvement_evaluation_across_header_changes_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let root = start(&e, document());
    let request = format!("workflow_improvement_request:{}", id());
    let catalog = e.store.configuration_snapshot().unwrap();
    e.store
        .seed_fixture_state(None, &mut |state| {
            let row = state.governance.iter_mut().find(|r| r.id == root).unwrap();
            row.refs
                .insert("improvement_evaluation".into(), json!(request));
            row.content_hash = content_digest(&row.refs, &row.data);
            row.revision += 1;
            let encoded = e.store.encode_configuration_record(&catalog, row)?;
            assert_eq!(encoded["refs"]["improvement_evaluation"], request);
            Ok(Value::Null)
        })
        .unwrap();
    cmd(
        &e,
        "workflow.pause",
        Some(&root),
        json!({"reason":"pause evaluation"}),
    )
    .unwrap();
    drop(e);
    let e = Engine::new(
        Arc::new(SqliteStore::open_fixture(dir.path()).unwrap()),
        Arc::new(FileArtifacts::new(dir.path().into())),
        runtime::adapters(),
    );
    let key = concurrency::ResourceKey::new("governance", &root);
    let records = e.store.read_resources(&[key]).unwrap();
    let stored = records[0].value.as_ref().unwrap();
    assert_eq!(stored["refs"]["improvement_evaluation"], request);
    assert!(stored["data"].get("improvement_evaluation").is_none());
    let restored = e.store.restore_runtime_record(stored).unwrap();
    assert_eq!(restored["improvement_evaluation"], request);
    let row: ConfigurationRecord = serde_json::from_value(restored).unwrap();
    assert_eq!(row.refs["improvement_evaluation"], request);
    assert_eq!(runtime(&e, &root)["runtime"]["paused"], true);
}

fn engine(path: &std::path::Path) -> Engine {
    set_host_build("tested-build".into());
    let e = Engine::new(
        Arc::new(SqliteStore::open_fixture(path).unwrap()),
        Arc::new(FileArtifacts::new(path.into())),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(NativeTools::new(path).unwrap()));
    e.bootstrap().unwrap();
    runtime::retired_configuration::install(&e);
    runtime::bind_default_permissions(&e);
    e
}
fn cmd(e: &Engine, method: &str, target: Option<&str>, mut p: Value) -> Result<Value> {
    if method == "permission.profile.create" {
        return configuration_fixture::create_profile(e, p);
    }
    if method == "orchestration.open"
        && let Some(policy) = p.as_object_mut().and_then(|v| v.remove("policy"))
    {
        let state = e.store.snapshot()?;
        let source = selected_harness_profile(&state).unwrap();
        let mut data = source.data.clone();
        let mut authority = policy.clone();
        let mut budget = serde_json::to_value(AgentSchedulingBudget::default()).unwrap();
        for key in [
            "max_turns_per_wakeup",
            "max_tool_calls_per_turn",
            "timeout_seconds",
        ] {
            if let Some(value) = authority.as_object_mut().unwrap().remove(key) {
                budget[key] = value;
            }
        }
        data["policy"]["platform"] = authority;
        if let Some(target) = target.filter(|id| {
            state
                .configuration(id)
                .is_ok_and(|r| r.r#type == "workflow_instance")
        }) {
            configuration_fixture::scheduling(e, target, &json!({"agent":budget}))?;
        } else {
            p["budget"] = budget;
        }
        let context = configuration_fixture::create_profile(
            e,
            json!({"name":"Fixture controller Profile","data":data}),
        )?;
        // These legacy scenarios deliberately exercise five waiver grants that
        // the stock manager cannot assume. Authorize this fixture explicitly.
        let project = &state.projects[0];
        let root = state.configuration(target.unwrap())?;
        cmd(
            e,
            "project.configuration.update",
            Some(&project.id),
            json!({"orchestration":{"mode":"manual"},"workflow_ref":root.data["workflow_ref"],"role_agent_bindings":root.data["role_agent_bindings"],
                "harness_permission_ref":context["id"]}),
        )?;
        p["harness_permission_ref"] = context["id"].clone();
    }
    if method == "workflow.driver.select" && p["policy_ref"].is_object() {
        let patch = p.as_object_mut().unwrap().remove("policy_ref").unwrap();
        configuration_fixture::scheduling(e, target.unwrap(), &patch)?;
    }
    if method == "workflow.start" && p["orchestration"]["policy_ref"].is_object() {
        let patch = p["orchestration"]
            .as_object_mut()
            .unwrap()
            .remove("policy_ref")
            .unwrap();
        p["workflow_ref"] = json!(configuration_fixture::workflow_with_scheduling(
            e,
            p["workflow_ref"].as_str().unwrap(),
            &patch
        )?);
    }
    let s = e.store.snapshot()?;
    if method == "workflow.driver.select" {
        p["expected_driver_epoch"] = json!(
            s.governance
                .iter()
                .find(|row| row.r#type == "workflow_driver"
                    && Some(row.definition_id.as_str()) == target)
                .and_then(|row| row.data["epoch"].as_u64())
                .unwrap_or(0)
        );
    }
    if let Some(row) = target
        .and_then(|id| s.configuration(id).ok())
        .filter(|r| r.r#type == "workflow_controller")
        && p["epoch"].is_null()
    {
        p["epoch"] = row.data["epoch"].clone();
    }
    let r = target.and_then(|id| {
        s.configuration(id)
            .ok()
            .map(|r| r.revision)
            .or_else(|| s.projects.iter().find(|r| r.id == id).map(|r| r.revision))
    });
    if let Some(row) = target
        .and_then(|id| s.configuration(id).ok())
        .filter(|r| r.r#type == "workflow_instance")
    {
        p["plan_revision_id"] = row.data["active_plan_revision_id"].clone();
        if method.starts_with("workflow.step.")
            && p["execution_id"].is_null()
            && let Some(step) = row.data["steps"]
                .as_array()
                .and_then(|steps| steps.iter().find(|e| e["step"] == p["step"]))
        {
            p["execution_id"] = step["id"].clone();
        }
    }
    let result = e.execute(
        method,
        Command {
            command_id: id(),
            target: target.map(str::to_owned),
            expected_revision: r,
            payload: p,
        },
    )?;
    if method == "workflow.change.apply" {
        for _ in 0..4 {
            e.drive_workflow_changes()?;
        }
        let state = e.store.snapshot()?;
        let row = state.configuration(result["id"].as_str().unwrap())?;
        if row.data["status"] == "conflicted" {
            return Err(err(
                "fixture_change_conflict",
                row.data["error"].to_string(),
            ));
        }
    }
    Ok(result)
}
fn start(e: &Engine, mut doc: Value) -> String {
    if let Ok(existing) = e.store.project_metadata() {
        runtime::configure_project(e, &existing.id);
        let entity_id = id();
        e.write_domain_entity(
            "fixture-digest",
            &BTreeMap::new(),
            &Command {
                command_id: id(),
                target: Some(entity_id.clone()),
                expected_revision: Some(0),
                payload: json!({
                    "type_ref": "fixture.work:1",
                    "data": {"title": "独立工作夹具"},
                    "relations": {},
                }),
            },
            &InvocationContext::human(Some(existing.id.clone())),
        )
        .unwrap();
        let work_delivery = cmd(
            e,
            "delivery_type.create",
            None,
            json!({"name":"work item","spec_refs":["fixture-spec:1"],"data":{"format":"json","content_schema":{"type":"object"}}}),
        )
        .unwrap();
        let inputs = doc
            .as_object_mut()
            .unwrap()
            .entry("inputs")
            .or_insert_with(|| json!({}));
        inputs
            .as_object_mut()
            .unwrap()
            .entry("work")
            .or_insert_with(|| json!({"delivery_ref": work_delivery["id"]}));
        let draft = cmd(
            e,
            "workflow.create",
            None,
            json!({"name":"可控制流程","document":doc}),
        )
        .unwrap();
        let workflow = cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
        let binding = DomainWorkflowBinding {
            digest: "fixture-digest".into(),
            owner_type: "fixture.work:1".into(),
            input: "work".into(),
            outputs: BTreeMap::new(),
        };
        return e
            .start_domain_workflow(
                &Command {
                    command_id: id(),
                    target: Some(entity_id),
                    expected_revision: Some(1),
                    payload: json!({
                        "orchestration":{"mode":"manual"},"workflow_ref": workflow["id"],
                        "role_agent_bindings": e.configuration_defaults(Some(&existing.id)).unwrap()["role_agent_bindings"],
                    }),
                },
                &binding,
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .into();
    }
    let project = cmd(
        e,
        "project.create",
        None,
        json!({"title":"编排合同","workspace":"/tmp/fixture"}),
    )
    .unwrap();
    let draft = cmd(
        e,
        "workflow.create",
        None,
        json!({"name":"可控制流程","document":doc}),
    )
    .unwrap();
    let workflow = cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    cmd(
        e,
        "workflow.start",
        project["id"].as_str(),
        json!({"orchestration":{"mode":"manual"},"workflow_ref":workflow["id"],"role_agent_bindings":e.configuration_defaults(Some(project["id"].as_str().unwrap())).unwrap()["role_agent_bindings"]}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}
fn document() -> Value {
    json!({"schema_version":6,"stages":[{"key":"work","name":"工作"}],"steps":[{"key":"one","name":"第一步","stage":"work","executor":{"type":"control"}},{"key":"two","name":"第二步","stage":"work","dependencies":["one"],"executor":{"type":"control"}}]})
}

#[test]
fn concurrent_driver_changes_require_the_original_control_epoch() {
    let directory = tempfile::tempdir().unwrap();
    let e = Arc::new(engine(directory.path()));
    let root = start(&e, document());
    let before = e.store.snapshot().unwrap();
    let revision = before.configuration(&root).unwrap().revision;
    let epoch = before
        .governance
        .iter()
        .find(|row| row.r#type == "workflow_driver" && row.definition_id == root)
        .and_then(|row| row.data["epoch"].as_u64())
        .unwrap_or(0);
    let unguarded = Command {
        command_id: "missing-driver-epoch".into(),
        target: Some(root.clone()),
        expected_revision: Some(revision),
        payload: json!({"mode":"manual"}),
    };
    assert_eq!(
        e.execute("workflow.driver.select", unguarded)
            .unwrap_err()
            .code,
        "precondition_required"
    );
    let barrier = Arc::new(std::sync::Barrier::new(100));
    let threads = (0..100)
        .map(|n| {
            let e = e.clone();
            let barrier = barrier.clone();
            let command = Command {
                command_id: format!("driver-race-{n}"),
                target: Some(root.clone()),
                expected_revision: Some(revision),
                payload: json!({"mode":"manual","expected_driver_epoch":epoch}),
            };
            std::thread::spawn(move || {
                barrier.wait();
                let result = e.execute("workflow.driver.select", command.clone());
                (command, result)
            })
        })
        .collect::<Vec<_>>();
    let results = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        results.iter().filter(|(_, result)| result.is_ok()).count(),
        1
    );
    assert!(
        results
            .iter()
            .filter_map(|(_, result)| result.as_ref().err())
            .all(|error| error.code == "revision_conflict")
    );
    let (winner, receipt) = results.iter().find(|(_, result)| result.is_ok()).unwrap();
    assert_eq!(
        e.execute("workflow.driver.select", winner.clone()).unwrap(),
        *receipt.as_ref().unwrap()
    );
    let after = e.store.snapshot().unwrap();
    assert_eq!(after.configuration(&root).unwrap().revision, revision);
    assert_eq!(
        after
            .governance
            .iter()
            .find(|row| row.r#type == "workflow_driver" && row.definition_id == root)
            .unwrap()
            .data["epoch"],
        epoch + 1
    );
}
fn runtime(e: &Engine, id: &str) -> Value {
    e.query("workflow.inspect", &json!({"id":id}), 4).unwrap()
}
fn accept(e: &Engine, id: &str, key: &str) {
    let v = runtime(e, id);
    let s = v["runtime"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step"] == key)
        .unwrap();
    cmd(e,"workflow.step.accept",Some(id),json!({"step":key,"execution_id":s["id"],"input_digest":s["input_digest"],"outputs":s["outputs"],"reason":"检查实际结果"})).unwrap();
}

#[test]
fn workflow_status_pages_every_step_without_restoring_aggregate_history() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let steps=(0..73).map(|n|json!({"key":format!("control-{n}"),"name":format!("Control {n}"),"stage":"work","executor":{"type":"control"}})).collect::<Vec<_>>();
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Paged controls"}],"steps":steps}),
    );
    let trace = devdesk_adapters::performance::Trace::start();
    let first = e
        .query(
            "query.workflow_instance",
            &json!({"id":root,"view":"status","step_offset":0}),
            4,
        )
        .unwrap();
    let mut offset = 0;
    let mut identities = std::collections::BTreeSet::new();
    loop {
        let view = e
            .query(
                "query.workflow_instance",
                &json!({"id":root,"view":"status","step_offset":offset}),
                4,
            )
            .unwrap();
        if offset == 0 {
            assert_eq!(view, first);
        }
        assert_eq!(view["step_total"], 73);
        assert!(view.to_string().len() < 64 * 1024);
        let executions = view["runtime"]["steps"].as_array().unwrap();
        assert!(executions.len() <= 20);
        assert_eq!(
            view["plan"]["steps"].as_array().unwrap().len(),
            executions.len()
        );
        for execution in executions {
            assert!(identities.insert(execution["id"].as_str().unwrap().to_owned()));
        }
        match view["next_step_offset"].as_u64() {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(identities.len(), 73);
    let measurement = trace.finish();
    assert_eq!(measurement["counters"]["display.page_hit"], 1);
    for stage in [
        "catalog.read",
        "catalog.build",
        "project.full_snapshot",
        "project.transaction",
        "source.restore_records",
    ] {
        assert!(measurement["spans"][stage].is_null(), "{measurement}");
    }
}

#[test]
fn observing_unstarted_and_waiting_steps_does_not_clone_rollback_snapshots() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(&e, document());
    let trace = devdesk_adapters::performance::Trace::start();
    e.evaluate_workflows().unwrap();
    let measurement = trace.finish();
    assert_eq!(
        measurement["spans"]["runtime.evaluate_workflows"]["calls"],
        1
    );
    assert!(measurement["spans"]["runtime.step_checkpoint"].is_null());
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    let trace = devdesk_adapters::performance::Trace::start();
    e.evaluate_workflows().unwrap();
    let measurement = trace.finish();
    assert_eq!(
        measurement["spans"]["runtime.evaluate_workflows"]["calls"],
        1
    );
    assert!(measurement["spans"]["runtime.step_checkpoint"].is_null());
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "awaiting_acceptance"
    );
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][1]["status"],
        "queued"
    );
}

#[test]
fn observations_never_dispatch_or_accept_without_an_explicit_command() {
    let d = tempfile::tempdir().unwrap();
    let e = engine(d.path());
    let id = start(&e, document());
    for _ in 0..3 {
        e.evaluate_workflows().unwrap();
    }
    assert_eq!(runtime(&e, &id)["runtime"]["steps"][0]["status"], "queued");
    assert!(
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&id),
            json!({"step":"two"})
        )
        .is_err()
    );
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&id),
        json!({"step":"one"}),
    )
    .unwrap();
    e.evaluate_workflows().unwrap();
    assert_eq!(
        runtime(&e, &id)["runtime"]["steps"][0]["status"],
        "awaiting_acceptance"
    );
    accept(&e, &id, "one");
    e.evaluate_workflows().unwrap();
    assert_eq!(runtime(&e, &id)["runtime"]["steps"][1]["status"], "queued");
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&id),
        json!({"step":"two"}),
    )
    .unwrap();
    accept(&e, &id, "two");
    e.evaluate_workflows().unwrap();
    assert_ne!(runtime(&e, &id)["runtime"]["status"], "completed");
    cmd(
        &e,
        "workflow.complete",
        Some(&id),
        json!({"reason":"全部交付已核对"}),
    )
    .unwrap();
    assert_eq!(runtime(&e, &id)["runtime"]["status"], "completed");
}

#[test]
fn regrouping_tools_preserves_receipts_and_queued_execution_contracts() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let tool = |key: &str, dependencies: Vec<&str>| {
        json!({
            "key":key,"name":key,"stage":"integration","dependencies":dependencies,
            "executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
                "arguments":{"material":{"type":"constant","value":{"data":key}}}}
        })
    };
    let root = start(
        &e,
        json!({"schema_version":6,
        "stages":[{"key":"review","name":"独立评审"},{"key":"integration","name":"接纳发布"}],
        "steps":[tool("candidate",vec![]),tool("candidate_tests",vec!["candidate"]),
            {"key":"review","name":"独立评审","stage":"review","dependencies":["candidate_tests"],"executor":{"type":"control"}},
            tool("publish",vec!["review"])]}),
    );
    let run_tool = |key: &str| {
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":key}),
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
        let result = e.enqueue_prepared_platform_tool(&command, prepared.request(), &prepared);
        e.observe_workflow_intent(&intent, &result).unwrap();
        result.unwrap();
        e.drive_platform_tools().unwrap();
        e.evaluate_workflows().unwrap();
        accept(&e, &root, key);
    };
    run_tool("candidate");
    let before = runtime(&e, &root);
    let frozen_plan = || {
        let rows = e
            .store
            .read_resources(&[concurrency::ResourceKey::new("governance", &root)])
            .unwrap();
        let record = e
            .store
            .restore_runtime_record(rows[0].value.as_ref().unwrap())
            .unwrap();
        record["data"]["plan"].clone()
    };
    let original_plan = frozen_plan();
    let mut doc = before["runtime"]["plan"]["document"].clone();
    doc["stages"]
        .as_array_mut()
        .unwrap()
        .insert(0, json!({"key":"candidate_preparation","name":"候选准备"}));
    for step in doc["steps"].as_array_mut().unwrap() {
        if matches!(step["key"].as_str(), Some("candidate" | "candidate_tests")) {
            step["stage"] = json!("candidate_preparation");
        }
    }
    let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],
        "reason":"仅把候选准备移到评审之前，保留执行与回执",
        "operations":[{"type":"replace_plan","document":doc}]});
    let trace = devdesk_adapters::performance::Trace::start();
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            4,
        )
        .unwrap();
    assert!(trace.finish()["spans"]["workflow.compile"].is_null());
    assert_eq!(preview["affected"], json!([]));
    assert_eq!(preview["must_stop"], json!([]));
    cmd(
        &e,
        "workflow.change.apply",
        Some(&root),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    let after = runtime(&e, &root);
    let current_plan = frozen_plan();
    assert_eq!(after["runtime"]["steps"], before["runtime"]["steps"]);
    for key in [
        "roles",
        "permission_locks",
        "tool_bindings",
        "integration_locks",
    ] {
        assert_eq!(current_plan[key], original_plan[key]);
    }
    for (id, definition) in original_plan["definitions"].as_object().unwrap() {
        if !matches!(
            definition["type"].as_str(),
            Some("workflow" | "runtime_workflow" | "standard")
        ) {
            assert_eq!(&current_plan["definitions"][id], definition);
        }
    }
    let frozen = e
        .query(
            "workflow.execution.inspect",
            &json!({"id":root,
        "execution_id":before["runtime"]["steps"][0]["id"],"part":"contract"}),
            4,
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(frozen["value_chunk"].as_str().unwrap()).unwrap()["stage"],
        "integration"
    );
    assert_ne!(
        after["runtime"]["active_plan_revision_id"],
        before["runtime"]["active_plan_revision_id"]
    );
    assert_eq!(
        after["runtime"]["plan"]["document"]["stages"][0]["key"],
        "candidate_preparation"
    );
    assert!(e.pending_workflow_intents().unwrap().is_empty());
    // Keeping the original queued identity must still allow its real dispatch.
    run_tool("candidate_tests");
    let latest = runtime(&e, &root);
    assert_eq!(
        latest["runtime"]["steps"][1]["id"],
        before["runtime"]["steps"][1]["id"]
    );
    assert_eq!(latest["runtime"]["steps"][1]["status"], "completed");
    assert!(
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":"publish"})
        )
        .is_err()
    );
    // A change to actual arguments still invalidates this tool and its consumers.
    let mut changed = latest["runtime"]["plan"]["document"]["steps"][0].clone();
    changed["executor"]["arguments"]["material"]["value"]["data"] = json!("different input");
    let changes = json!({"plan_revision_id":latest["runtime"]["active_plan_revision_id"],"reason":"实际输入变化必须返工","operations":[{"type":"upsert_step","step":changed}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            4,
        )
        .unwrap();
    assert!(
        preview["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("candidate_tests"))
    );
    assert!(
        preview["affected"]
            .as_array()
            .unwrap()
            .contains(&json!("review"))
    );
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .all(|r| r.r#type != "workflow_execution_history")
    );
}

#[test]
fn runtime_change_preserves_an_accepted_contract_and_rejects_stale_preview() {
    let d = tempfile::tempdir().unwrap();
    let e = engine(d.path());
    let id = start(&e, document());
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&id),
        json!({"step":"one"}),
    )
    .unwrap();
    accept(&e, &id, "one");
    let before = runtime(&e, &id);
    let old = before["runtime"]["steps"][0].clone();
    let mut doc = before["runtime"]["plan"]["document"].clone();
    doc["steps"][1]["name"] = json!("调整后的工作");
    let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"调整后续任务","operations":[{"type":"replace_plan","document":doc}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":id,"changeset":changes}),
            4,
        )
        .unwrap();
    assert_eq!(before, runtime(&e, &id));
    cmd(
        &e,
        "workflow.change.apply",
        Some(&id),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    let after = runtime(&e, &id);
    assert_eq!(after["runtime"]["steps"][0], old);
    assert_ne!(
        after["runtime"]["active_plan_revision_id"],
        before["runtime"]["active_plan_revision_id"]
    );
    assert!(
        cmd(
            &e,
            "workflow.change.apply",
            Some(&id),
            json!({"changeset":changes,"preview_hash":preview["preview_hash"]})
        )
        .is_err()
    );
    drop(e);
    let e = engine(d.path());
    assert_eq!(runtime(&e, &id)["runtime"]["steps"][0], old);
}

#[test]
fn inserting_a_node_and_rewiring_dependencies_preserves_the_accepted_predecessor() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(&e, document());
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    accept(&e, &root, "one");
    let before = runtime(&e, &root);
    let mut second = before["runtime"]["plan"]["document"]["steps"][1].clone();
    second["dependencies"] = json!(["inserted"]);
    let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"新增核对并改变后续依赖","operations":[{"type":"upsert_step","step":{"key":"inserted","name":"新增核对","stage":"work","dependencies":["one"],"executor":{"type":"control"}}},{"type":"upsert_step","step":second}]});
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
    let after = runtime(&e, &root);
    assert_eq!(after["runtime"]["steps"][0], before["runtime"]["steps"][0]);
    assert!(
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":"two"})
        )
        .is_err()
    );
    for key in ["inserted", "two"] {
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":key}),
        )
        .unwrap();
        accept(&e, &root, key);
    }
    cmd(
        &e,
        "workflow.complete",
        Some(&root),
        json!({"reason":"按修订后的顺序完成"}),
    )
    .unwrap();
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
}

#[test]
fn bypass_keeps_a_distinct_decision_and_cannot_hide_a_missing_final_output() {
    let d = tempfile::tempdir().unwrap();
    let e = engine(d.path());
    let id = start(&e, document());
    let before = runtime(&e, &id);
    let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"用户要求跳过此阶段","operations":[{"type":"bypass_stage","stage":"work"}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":id,"changeset":changes}),
            4,
        )
        .unwrap();
    cmd(
        &e,
        "workflow.change.apply",
        Some(&id),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    let after = runtime(&e, &id);
    assert!(
        after["runtime"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["status"] == "skipped")
    );
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_decision" && r.data["operation"] == "change")
    );
}

#[test]
fn a_plan_cannot_be_mutated_by_direct_storage_writes() {
    let d = tempfile::tempdir().unwrap();
    let e = engine(d.path());
    let id = start(&e, document());
    assert!(
        e.store
            .seed_fixture_state(None, &mut |state| {
                let r = state.governance.iter_mut().find(|r| r.id == id).unwrap();
                r.data["plan"]["document"]["steps"][0]["name"] = json!("篡改");
                r.content_hash = content_digest(&r.refs, &r.data);
                Ok(Value::Null)
            })
            .is_err()
    );
}

#[test]
fn published_steps_cannot_share_a_stable_node_identity() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"][0]["node_id"] = json!("same-node");
    doc["steps"][1]["node_id"] = json!("same-node");
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"拒绝重复节点","document":doc}),
    )
    .unwrap();
    assert!(cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).is_err());
}

#[test]
fn bypass_requires_typed_replacement_and_preserves_the_imported_content() {
    let d = tempfile::tempdir().unwrap();
    let e = engine(d.path());
    let material_type = cmd(&e,"delivery_type.create",None,json!({"name":"fixture markdown","spec_refs":["fixture-spec:1"],"data":{"format":"markdown"}})).unwrap();
    let doc = json!({"schema_version":6,"stages":[{"key":"design","name":"设计"},{"key":"delivery","name":"交付"}],"steps":[
        {"key":"design","name":"编写设计","stage":"design","executor":{"type":"agent","role_ref":"software-development.role-architect:2"},"task_instructions":"分析设计","outputs":{"result":{"delivery_ref":material_type["id"]}}},
        {"key":"consume","name":"采用设计","stage":"delivery","executor":{"type":"control"},"dependencies":["design"],"inputs":{"design":{"type":"source","source":{"step":"design","port":"result"}}}}]});
    let id = start(&e, doc);
    let initial = runtime(&e, &id);
    let plan = initial["runtime"]["active_plan_revision_id"].clone();
    let missing = json!({"plan_revision_id":plan,"reason":"已有设计","operations":[{"type":"bypass_stage","stage":"design"}]});
    assert!(
        e.query(
            "workflow.change.preview",
            &json!({"id":id,"changeset":missing}),
            4
        )
        .unwrap_err()
        .message
        .contains("替代输入")
    );
    let material=cmd(&e,"workflow.materials.import",Some(&id),json!({"delivery_ref":material_type["id"],"value":"用户在线下完成的接口和失败处理设计","source":"用户提供的设计"})).unwrap();
    let changes = json!({"plan_revision_id":plan,"reason":"采用用户设计并绕过重复编写","operations":[{"type":"bypass_stage","stage":"design","substitutions":{"design.result":{"type":"material","material_ref":material["id"]}}}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":id,"changeset":changes}),
            4,
        )
        .unwrap();
    cmd(
        &e,
        "workflow.change.apply",
        Some(&id),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&id),
        json!({"step":"consume"}),
    )
    .unwrap();
    let after = runtime(&e, &id);
    assert_eq!(after["runtime"]["steps"][0]["status"], "skipped");
    assert_eq!(
        after["runtime"]["steps"][1]["inputs"]["design"],
        material["material"]["value"]
    );
    assert!(
        after["runtime"]["steps"][0]["outputs"]
            .as_object()
            .unwrap()
            .is_empty()
    );
    assert!(after["runtime"]["steps"][0]["session_id"].is_null());
}

#[test]
fn bypass_cannot_supply_a_missing_final_output_or_change_a_different_root() {
    let d = tempfile::tempdir().unwrap();
    let e = engine(d.path());
    let doc = json!({"schema_version":6,"stages":[{"key":"design","name":"设计"}],"steps":[{"key":"design","name":"编写设计","stage":"design","executor":{"type":"agent","role_ref":"software-development.role-architect:2"},"task_instructions":"设计接口","outputs":{"result":{"delivery_ref":"builtin-delivery-design:3"}}}],"outputs":{"result":{"step":"design","port":"result"}}});
    let id = start(&e, doc);
    let view = runtime(&e, &id);
    let changes = json!({"plan_revision_id":view["runtime"]["active_plan_revision_id"],"reason":"绕过","operations":[{"type":"bypass_stage","stage":"design"}]});
    assert!(
        e.query(
            "workflow.change.preview",
            &json!({"id":id,"changeset":changes}),
            4
        )
        .is_err()
    );
    let wrong_plan = json!({"plan_revision_id":"another-root-plan","reason":"跨根修改","operations":[{"type":"bypass_stage","stage":"design"}]});
    assert!(
        e.query(
            "workflow.change.preview",
            &json!({"id":id,"changeset":wrong_plan}),
            4
        )
        .is_err()
    );
    assert_eq!(runtime(&e, &id), view);
}

#[test]
fn bounded_segment_requires_explicit_authorization_and_stops_at_plan_change() {
    let d = tempfile::tempdir().unwrap();
    let e = engine(d.path());
    let id = start(&e, document());
    cmd(
        &e,
        "workflow.segment.dispatch",
        Some(&id),
        json!({"steps":["one","two"],"reason":"委托这两个无副作用步骤"}),
    )
    .unwrap();
    for _ in 0..5 {
        e.tick(1).unwrap();
    }
    let view = runtime(&e, &id);
    assert!(
        view["runtime"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["status"] == "completed")
    );
    assert_ne!(view["runtime"]["status"], "completed");
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_segment" && r.data["status"] == "completed")
    );
}

#[test]
fn plan_changes_do_not_publish_sources_but_external_catalog_changes_still_conflict() {
    for external_change in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let e = engine(directory.path());
        let root = start(&e, document());
        let before = runtime(&e, &root);
        let shared = e.store.configuration_snapshot().unwrap();
        let mut step = before["runtime"]["plan"]["document"]["steps"][1].clone();
        step["key"] = json!("extra");
        step["node_id"] = json!("");
        let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"Add a bounded handoff","operations":[{"type":"upsert_step","step":step}]});
        let preview = e
            .query(
                "workflow.change.preview",
                &json!({"id":root,"changeset":changes}),
                4,
            )
            .unwrap();
        let prepared = e.execute("workflow.change.apply", Command {
            command_id:id(), target:Some(root.clone()), expected_revision:before["record"]["revision"].as_u64(),
            payload:json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"changeset":changes,"preview_hash":preview["preview_hash"]}),
        }).unwrap();
        let published = e.store.configuration_snapshot().unwrap();
        assert_eq!(published.revision, shared.revision);
        let mut synchronized = published.state.as_ref().clone();
        copy_template_catalog(&shared.state, &mut synchronized).unwrap();
        let synchronized = ConfigurationCatalogSnapshot::new(
            synchronized,
            published.revision,
            published.repository_ready,
        )
        .unwrap();
        assert!(
            prepare_configuration_publication(e.store.as_ref(), &published, &synchronized)
                .unwrap()
                .changes
                .is_empty(),
            "Host catalog synchronization must not insert missing members between preparation and activation"
        );
        if external_change {
            cmd(
                &e,
                "workflow.create",
                None,
                json!({"name":"Concurrent actual catalog edit","document":document()}),
            )
            .unwrap();
        }
        e.drive_workflow_changes().unwrap();
        let state = e.store.snapshot().unwrap();
        let status = &state
            .configuration(prepared["id"].as_str().unwrap())
            .unwrap()
            .data["status"];
        assert_eq!(
            status,
            if external_change {
                "conflicted"
            } else {
                "applied"
            }
        );
        assert_eq!(
            runtime(&e, &root)["runtime"]["active_plan_revision_id"]
                == before["runtime"]["active_plan_revision_id"],
            external_change
        );
        if !external_change {
            assert_eq!(
                e.store.configuration_snapshot().unwrap().revision,
                shared.revision
            );
            assert_eq!(
                runtime(&e, &root)["runtime"]["workflow_ref"],
                before["runtime"]["workflow_ref"]
            );
        }
    }
}

#[derive(Default)]
struct NativeManager {
    stopped: std::sync::Mutex<Vec<ports::WorkerStop>>,
    automated_segment: bool,
    plan_change: Option<Value>,
    initial_plan: Option<Value>,
    corrected_plan: Option<Value>,
    segment: bool,
    segment_wait: bool,
    human: bool,
    wait_after_invocation: bool,
    delegate_children_before_waiting: bool,
    wait_for_execution: bool,
    wait_target: Option<String>,
    /// Register a wait on every delivery instead of acting, as a manager does when
    /// nothing it may do now is possible.
    wait_without_acting: bool,
    delivery_log: std::sync::Mutex<Vec<Value>>,
    deliveries: std::sync::Mutex<std::collections::HashMap<String, Value>>,
    observed: std::sync::Mutex<std::collections::HashMap<String, Value>>,
    reject_replies: std::sync::atomic::AtomicBool,
    pending:
        std::sync::Mutex<std::collections::HashMap<String, Vec<ports::ConversationObservation>>>,
    turns: std::sync::Mutex<std::collections::HashMap<String, String>>,
    replies: std::sync::Mutex<Vec<ToolReceipt>>,
    /// The next turn is refused by the provider for its usage cap.
    rate_limit_once: std::sync::atomic::AtomicBool,
}

#[test]
fn signed_native_plan_change_survives_own_reply_but_not_controller_revocation() {
    for revoke in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut e = engine(directory.path());
        let root = start(&e, document());
        let opened = cmd(&e, "orchestration.open", Some(&root), json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
        cmd(
            &e,
            "workflow.driver.select",
            Some(&root),
            json!({"mode":"agent-workflow"}),
        )
        .unwrap();
        let before = runtime(&e, &root);
        let mut step = before["runtime"]["plan"]["document"]["steps"][1].clone();
        step["name"] = json!("Changed by the native manager");
        let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"Update exact plan","operations":[{"type":"upsert_step","step":step}]});
        let preview = e
            .query(
                "workflow.change.preview",
                &json!({"id":root,"changeset":changes}),
                1,
            )
            .unwrap();
        let mut args = json!({"instance_id":root,"expected_revision":before["record"]["revision"],"plan_revision_id":before["runtime"]["active_plan_revision_id"],"control_version":before["runtime"]["control_version"],"changeset":changes,"preview_hash":preview["preview_hash"]});
        let pending = cmd(&e, "workflow.decision.request", Some(&root), json!({"operation":"workflow.change.apply","arguments":args,"reason":"Review exact plan change"})).unwrap();
        cmd(
            &e,
            "workflow.decision.resolve",
            pending["id"].as_str(),
            json!({"approved":true,"reason":"Approve exact fixture plan"}),
        )
        .unwrap();
        args["decision_ref"] = e
            .store
            .snapshot()
            .unwrap()
            .configuration(pending["id"].as_str().unwrap())
            .unwrap()
            .data["decision_ref"]
            .clone();
        e.harness = Arc::new(NativeManager {
            plan_change: Some(args),
            ..Default::default()
        });
        for _ in 0..40 {
            drive_manager_cycle(&e, true, false);
            if e.store
                .snapshot()
                .unwrap()
                .governance
                .iter()
                .any(|r| r.r#type == "controller_tool_reply" && r.data["status"] == "delivered")
            {
                break;
            }
        }
        let state = e.store.snapshot().unwrap();
        let change = state
            .governance
            .iter()
            .find(|r| r.r#type == "workflow_change")
            .unwrap_or_else(|| {
                panic!(
                    "real native apply must prepare the change: {:?}",
                    state
                        .governance
                        .iter()
                        .filter(|r| r.r#type == "controller_tool_call"
                            || r.r#type == "controller_tool_reply")
                        .map(|r| (&r.r#type, &r.data))
                        .collect::<Vec<_>>()
                )
            });
        assert_eq!(change.data["status"], "prepared");
        assert!(
            state
                .governance
                .iter()
                .any(|r| r.r#type == "controller_tool_call"
                    && r.data["method"] == "workflow.change.apply"
                    && r.data["status"] == "succeeded")
        );
        let change_id = change.id.clone();
        if revoke {
            cmd(
                &e,
                "orchestration.takeover",
                opened["id"].as_str(),
                json!({"reason":"Revoke original manager"}),
            )
            .unwrap();
        }
        e.drive_workflow_changes().unwrap();
        let state = e.store.snapshot().unwrap();
        assert_eq!(
            state.configuration(&change_id).unwrap().data["status"],
            if revoke { "conflicted" } else { "applied" }
        );
        assert!(
            state
                .events
                .iter()
                .filter(|e| e.kind == "workflow.runtime")
                .any(|e| {
                    let value: Value = serde_json::from_str(&e.detail).unwrap();
                    value["change"]["kind"] == "plan.change"
                        && value["change"]["change_id"] == change_id
                        && value["change"]["status"]
                            == if revoke { "conflicted" } else { "applied" }
                })
        );
    }
}
impl ports::Harness for NativeManager {
    fn identity(&self) -> String {
        "fixture:workflow-controller".into()
    }
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        assert!(r.configured_task.is_none());
        assert!(
            r.code_view.is_none(),
            "a controller must not mount the owner's code workspace"
        );
        assert_eq!(
            r.session.runtime_binding.as_ref().unwrap().work_type,
            WorkType::Orchestration
        );
        Ok(ports::SessionReceipt {
            external_session: format!("native-{}", r.session.id),
            container_id: "fixture-container".into(),
            image_digest: r.execution.image_digest.clone(),
            operation_id: r.execution.operation_id.clone(),
        })
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        assert!(r.turn.code_view.is_none());
        use ports::ConversationObservation as O;
        let input: Value = serde_json::from_str(&r.turn.input).unwrap();
        assert_eq!(input["renderer_version"], "orchestration-task/v2");
        self.deliveries
            .lock()
            .unwrap()
            .insert(r.session.id.clone(), input.clone());
        assert!(
            input["instructions"].is_null(),
            "runtime events cannot contain orchestration instructions"
        );
        let mut observed = self.observed.lock().unwrap();
        if input["bootstrap"] == true {
            observed.insert(r.session.id.clone(), input["instances"][0].clone());
        } else {
            assert!(
                input["instances"].is_null(),
                "subsequent turns receive events, not repeated graph snapshots"
            );
        }
        self.delivery_log.lock().unwrap().push(input.clone());
        let instance = observed.get_mut(&r.session.id).unwrap();
        for event in input["events"].as_array().into_iter().flatten() {
            if event["source"]["source_revision"].is_number() {
                instance["revision"] = event["source"]["source_revision"].clone();
            }
            if self.segment_wait
                && event["source"]["change"]["kind"] == "segment.changed"
                && event["source"]["change"]["status"] == "completed"
            {
                for step in instance["steps"].as_array_mut().unwrap() {
                    step["status"] = json!("completed");
                }
            }
            if event["source"]["change"]["kind"] == "human.confirmed" {
                for step in instance["steps"].as_array_mut().unwrap() {
                    if step["id"] == event["source"]["change"]["execution_id"] {
                        step["human_satisfied"] = json!(true);
                    }
                }
            }
            for change in event["source"]["change"]["changes"]
                .as_array()
                .into_iter()
                .flatten()
            {
                if change["kind"] == "control_version" {
                    instance["control_version"] = change["value"].clone();
                }
                if change["kind"] == "active_plan_revision_id" {
                    instance["plan"] = change["value"].clone();
                }
                if change["kind"] == "execution" {
                    let execution = &change["execution"];
                    if let Some(step) = instance["steps"]
                        .as_array_mut()
                        .unwrap()
                        .iter_mut()
                        .find(|s| s["step"] == execution["step"])
                    {
                        *step = execution.clone();
                        step["id"] = execution["execution_id"].clone();
                    }
                }
            }
        }
        let root = instance["id"].clone();
        let plan = instance["plan"].clone();
        if self.wait_without_acting {
            let action = O::ToolCall {
                turn: r.turn.id.clone(),
                request: json!(18),
                thread: r.session.external_session.clone().unwrap(),
                external_turn: format!("native-turn-{}", r.turn.id),
                call: format!("wait-{}", r.turn.id),
                tool: "devdesk_workflow_controller_wait".into(),
                arguments: json!({"instance_id":root,"plan_revision_id":plan,"delivery_id":input["delivery_id"],
                    "summary":"没有可以派发的步骤，等待",
                    "waiting_for":[self.wait_target.as_ref().map_or(root, |id| json!(id))]}),
                workspace_dir: String::new(),
            };
            self.turns
                .lock()
                .unwrap()
                .insert(r.session.id.clone(), r.turn.id.clone());
            self.pending.lock().unwrap().insert(
                r.session.id.clone(),
                vec![
                    O::Admitted {
                        turn: r.turn.id.clone(),
                        message: Some("manager-message".into()),
                        external_turn: Some(format!("native-turn-{}", r.turn.id)),
                    },
                    O::Consumed {
                        turn: r.turn.id.clone(),
                        message: Some("manager-message".into()),
                    },
                    action,
                ],
            );
            return Ok(());
        }
        let execution = instance["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| s["status"] != "completed");
        let (method, mut args) = if let Some(request) = input["planning"].as_object() {
            let proposal = self
                .initial_plan
                .as_ref()
                .or(self.plan_change.as_ref())
                .expect("fixture proposal");
            (
                "workflow_start",
                json!({"expected_revision":request["expected_revision"],"workflow_ref":request["workflow_ref"],
                "role_agent_bindings":request["role_agent_bindings"],"inputs":{"plan":proposal}}),
            )
        } else if let Some(change) = &self.plan_change {
            ("workflow_change_apply", change.clone())
        } else if self.delegate_children_before_waiting {
            (
                "workflow_segment_dispatch",
                child_delegation_arguments(&input["pending_dispatch"][0]),
            )
        } else if self.segment && (!self.segment_wait || execution.is_some()) {
            (
                "workflow_segment_dispatch",
                json!({"instance_id":root,"plan_revision_id":plan,"steps":["one","two"],"reason":"明确委托两个自动节点"}),
            )
        } else if let Some(e) = execution {
            if self.human && e["status"] == "waiting_confirmation" && e["human_satisfied"] != true {
                (
                    "workflow_decision_request",
                    json!({"instance_id":root,"plan_revision_id":plan,"operation":"workflow.step.confirm","reason":"Fixture Human must decide the exact Control result","arguments":{"instance_id":root,"plan_revision_id":plan,"step":e["step"],"execution_id":e["id"],"input_digest":e["input_digest"],"outputs":e["outputs"]},"interaction":{"title":"确认夹具控制结果","background":"当前明确配置了人工门禁","requested_action":"确认当前结果或拒绝","completed_work":"已实际派发 Control 并读取其结果","review_summary":"此夹具不要求独立 Agent 评审","materials":[],"evidence":[{"label":"真实 Control 执行","purpose":"核对确切执行状态","instance_id":root,"execution_id":e["id"]}]}}),
                )
            } else if e["status"] == "queued" {
                (
                    "workflow_step_dispatch",
                    json!({"instance_id":root,"plan_revision_id":plan,"step":e["step"]}),
                )
            } else {
                (
                    "workflow_step_accept",
                    json!({"instance_id":root,"plan_revision_id":plan,"step":e["step"],"execution_id":e["id"],"input_digest":e["input_digest"],"outputs":e["outputs"]}),
                )
            }
        } else {
            (
                "workflow_complete",
                json!({"instance_id":root,"plan_revision_id":plan}),
            )
        };
        if method != "workflow_start" && !self.delegate_children_before_waiting {
            args["expected_revision"] = instance["revision"].clone();
            args["control_version"] = instance["control_version"].clone();
        }
        if self.automated_segment && method == "workflow_segment_dispatch" {
            args["include_human"] = json!(true);
            args["prepare_human_requests"] = json!(true);
            args["complete_instance"] = json!(true);
        }
        if method.starts_with("workflow_step_")
            && let Some(execution) = execution
        {
            args["expected_step_revision"] = execution["step_revision"].clone();
            args["execution_id"] = execution["id"].clone();
        }
        self.turns
            .lock()
            .unwrap()
            .insert(r.session.id.clone(), r.turn.id.clone());
        let action = if self
            .rate_limit_once
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            O::Terminal {
                turn: r.turn.id.clone(),
                outcome: ports::ProviderTerminal::Failed,
                reason: "rate_limited：模型服务拒绝了本轮请求（429: 已达到 5 小时的使用上限）"
                    .into(),
                quiescent: true,
            }
        } else if self.wait_after_invocation && input["bootstrap"] != true {
            O::Terminal {
                turn: r.turn.id.clone(),
                outcome: ports::ProviderTerminal::Completed,
                reason: "fixture received the child invocation events".into(),
                quiescent: true,
            }
        } else {
            O::ToolCall {
                turn: r.turn.id.clone(),
                request: json!(17),
                thread: r.session.external_session.clone().unwrap(),
                external_turn: format!("native-turn-{}", r.turn.id),
                call: format!("call-{}", r.turn.id),
                tool: format!("devdesk_{method}"),
                arguments: args,
                workspace_dir: String::new(),
            }
        };
        self.pending.lock().unwrap().insert(
            r.session.id.clone(),
            vec![
                O::Admitted {
                    turn: r.turn.id.clone(),
                    message: Some("manager-message".into()),
                    external_turn: Some(format!("native-turn-{}", r.turn.id)),
                },
                O::Consumed {
                    turn: r.turn.id.clone(),
                    message: Some("manager-message".into()),
                },
                action,
            ],
        );
        Ok(())
    }
    fn poll_session(&self, s: &Session) -> Result<Vec<ports::ConversationObservation>> {
        Ok(self
            .pending
            .lock()
            .unwrap()
            .remove(&s.id)
            .unwrap_or_default())
    }
    fn answer_tool_call(&self, s: &Session, _: &Value, r: &ToolReceipt) -> Result<()> {
        if self
            .reject_replies
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(err(
                "provider_failure",
                "fixture interrupted native reply transport",
            ));
        }
        assert!(
            r.structured_content.is_none() || r.content.is_empty(),
            "native controller results must be sent once"
        );
        self.replies.lock().unwrap().push(r.clone());
        let turn = self.turns.lock().unwrap()[&s.id].clone();
        if !r.success
            && let Some(proposal) = &self.corrected_plan
            && self.replies.lock().unwrap().len() <= 4
        {
            let attempt = self.replies.lock().unwrap().len();
            let input = self.deliveries.lock().unwrap();
            let request = &input[&s.id]["planning"];
            let mut inputs = json!({"plan":proposal});
            if proposal["edits"].is_array() {
                // Follows the platform's own instructions for the refused call.
                inputs = r.error.as_ref().unwrap()["context"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|note| note["operation"] == "correct this plan")
                    .unwrap()["details"]["inputs"]
                    .clone();
                inputs["plan_edits"]["edits"] = proposal["edits"][attempt - 1].clone();
                if proposal["forgets_base"] == attempt {
                    let correction = inputs["plan_edits"].as_object_mut().unwrap();
                    correction.remove("refused_call");
                }
            }
            self.pending.lock().unwrap().insert(
                s.id.clone(),
                vec![ports::ConversationObservation::ToolCall {
                    turn: turn.clone(), request: json!(17+attempt),
                    thread: s.external_session.clone().unwrap(),
                    external_turn: format!("native-turn-{turn}"),
                    call: format!("correct-{turn}-{attempt}"),
                    tool: "devdesk_workflow_start".into(),
                    workspace_dir: String::new(),
                    arguments: json!({"expected_revision":request["expected_revision"],"workflow_ref":request["workflow_ref"],
                         "role_agent_bindings":request["role_agent_bindings"],"inputs":inputs}),
                }],
            );
            return Ok(());
        }
        if self.delegate_children_before_waiting
            && let Some(receipt) = r.structured_content.as_ref()
            && receipt["status"] == "pending_dispatch"
        {
            self.pending.lock().unwrap().insert(
                s.id.clone(),
                vec![ports::ConversationObservation::ToolCall {
                    turn: turn.clone(),
                    request: json!(19),
                    thread: s.external_session.clone().unwrap(),
                    external_turn: format!("native-turn-{turn}"),
                    call: format!("sibling-{turn}"),
                    tool: "devdesk_workflow_segment_dispatch".into(),
                    workspace_dir: String::new(),
                    arguments: child_delegation_arguments(&receipt["pending_dispatch"][0]),
                }],
            );
            return Ok(());
        }
        let segment_wait = self.segment_wait
            && r.structured_content
                .as_ref()
                .is_some_and(|v| v["status"] == "active");
        let invocation_wait = self.wait_after_invocation
            && r.structured_content
                .as_ref()
                .is_some_and(|v| v["execution"]["status"] == "running");
        if invocation_wait
            || segment_wait
            || (self.human
                && r.structured_content
                    .as_ref()
                    .is_some_and(|v| v["status"] == "pending"))
        {
            let delivery = self.deliveries.lock().unwrap()[&s.id].clone();
            let instance = self.observed.lock().unwrap()[&s.id].clone();
            let waiting_for = if invocation_wait {
                r.structured_content.as_ref().unwrap()["execution"]["id"].clone()
            } else if segment_wait {
                r.structured_content.as_ref().unwrap()["id"].clone()
            } else {
                self.wait_target.as_ref().map_or_else(
                    || {
                        if self.wait_for_execution {
                            instance["steps"][0]["id"].clone()
                        } else {
                            instance["id"].clone()
                        }
                    },
                    |target| json!(target),
                )
            };
            let summary = if invocation_wait {
                "已派发父步骤，等待子流程创建通知"
            } else {
                "已准备材料并请求人类决定，等待实际签署"
            };
            let (request, call) = if self.delegate_children_before_waiting {
                (
                    json!(format!("wait-{waiting_for}")),
                    format!("wait-{turn}-{waiting_for}"),
                )
            } else {
                (json!(18), format!("wait-{turn}"))
            };
            self.pending.lock().unwrap().insert(s.id.clone(),vec![ports::ConversationObservation::ToolCall {
                turn:turn.clone(),request,thread:s.external_session.clone().unwrap(),
                external_turn:format!("native-turn-{turn}"),call,
                tool:"devdesk_workflow_controller_wait".into(),workspace_dir:String::new(),
                arguments:json!({"instance_id":instance["id"],"plan_revision_id":instance["plan"],"delivery_id":delivery["delivery_id"],"summary":summary,"waiting_for":[waiting_for]})
            }]);
            return Ok(());
        }
        self.pending.lock().unwrap().insert(
            s.id.clone(),
            vec![ports::ConversationObservation::Terminal {
                turn,
                outcome: ports::ProviderTerminal::Completed,
                reason: "native manager tool round".into(),
                quiescent: true,
            }],
        );
        Ok(())
    }
    fn stop_session(&self, s: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        self.pending.lock().unwrap().remove(&s.id);
        let receipt = ports::WorkerStop {
            operation_id: e.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: false,
        };
        self.stopped.lock().unwrap().push(receipt.clone());
        Ok(receipt)
    }
    fn inspect_worker_stop(
        &self,
        _: &Session,
        e: &RuntimeExecution,
    ) -> Result<Option<ports::WorkerStop>> {
        Ok(self
            .stopped
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.operation_id == e.operation_id)
            .cloned())
    }
    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
}

fn child_delegation_arguments(candidate: &Value) -> Value {
    let steps = candidate["steps"].as_array().unwrap();
    json!({"instance_id":candidate["instance_id"],"expected_revision":candidate["expected_revision"],
        "plan_revision_id":candidate["plan_revision_id"],"control_version":candidate["control_version"],
        "steps":steps.iter().map(|step| &step["execution_id"]).collect::<Vec<_>>(),"reason":"delegate ready child nodes"})
}

#[test]
fn a_manager_cannot_sleep_with_a_ready_undelegated_sibling() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let harness = Arc::new(NativeManager {
        delegate_children_before_waiting: true,
        segment_wait: true,
        ..Default::default()
    });
    e.harness = Arc::new(NativeManager {
        delegate_children_before_waiting: true,
        segment_wait: true,
        ..Default::default()
    });
    let child = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"Child branch","document":document()}),
    )
    .unwrap();
    let child = cmd(&e, "workflow.publish", child["id"].as_str(), json!({})).unwrap();
    let doc = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
        {"key":"first","name":"First child","stage":"work","executor":{"type":"workflow","workflow_ref":child["id"]}},
        {"key":"second","name":"Second child","stage":"work","executor":{"type":"workflow","workflow_ref":child["id"]}}
    ]});
    let root = start(&e, doc);
    for step in ["first", "second"] {
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":step}),
        )
        .unwrap();
    }
    let opened = cmd(&e, "orchestration.open", Some(&root), json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    let controller_id = opened["id"].as_str().unwrap();
    let original = (0..32)
        .find_map(|_| {
            drive_manager_cycle(&e, true, false);
            e.store
                .snapshot()
                .unwrap()
                .governance
                .into_iter()
                .find(|row| row.r#type == "workflow_segment" && row.data["status"] == "active")
        })
        .expect("original manager signs the first delegation");
    let old_epoch = original.data["actor"]["epoch"].clone();
    cmd(&e, "orchestration.takeover", Some(controller_id), json!({})).unwrap();
    for _ in 0..6 {
        e.tick_conversations(1).unwrap();
    }
    e.harness = harness.clone();
    cmd(&e, "orchestration.resume", Some(controller_id), json!({})).unwrap();
    for _ in 0..32 {
        drive_manager_cycle(&e, true, false);
        if e.store
            .snapshot()
            .unwrap()
            .configuration(controller_id)
            .unwrap()
            .data["run_state"]
            == "waiting"
        {
            break;
        }
    }
    let state = e.store.snapshot().unwrap();
    let deliveries = harness.deliveries.lock().unwrap();
    let bootstrap = deliveries
        .values()
        .find(|input| input["bootstrap"] == true)
        .unwrap();
    let candidates = bootstrap["pending_dispatch"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    assert_eq!(bootstrap["workflow_tree"].as_array().unwrap().len(), 3);
    assert_eq!(bootstrap["pending_recovery"], json!([]));
    let replies = harness.replies.lock().unwrap();
    let after_first = replies
        .iter()
        .filter_map(|reply| reply.structured_content.as_ref())
        .find(|result| result["status"] == "pending_dispatch")
        .unwrap();
    assert_eq!(after_first["pending_dispatch"], json!([candidates[1]]));
    let grants = state
        .governance
        .iter()
        .filter(|row| {
            row.r#type == "workflow_segment"
                && row.data["status"] == "active"
                && row.data["actor"]["epoch"] != old_epoch
        })
        .collect::<Vec<_>>();
    assert_eq!(grants.len(), 2);
    assert_ne!(grants[0].definition_id, grants[1].definition_id);
    assert_eq!(
        grants[0].data["actor"]["turn_id"],
        grants[1].data["actor"]["turn_id"]
    );
    assert_eq!(
        state.configuration(controller_id).unwrap().data["run_state"],
        "waiting"
    );
    for _ in 0..8 {
        e.drive_workflow_segments().unwrap();
        let stopped = e.store.snapshot().unwrap();
        if stopped.configuration(&original.id).unwrap().data["status"] == "stopped" {
            return;
        }
    }
    panic!("the previous epoch's delegation must remain revoked");
}

/// The recipient cannot act on work it never received, so the reason has to reach the side
/// that waits for it, and only once for the same reason.
#[test]
fn a_manager_waiting_for_a_delegation_learns_why_it_could_not_be_handed_over() {
    use devdesk_core::workflow_delegation::{self as ledger, NAMESPACE};
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.domain_reader = Some(Arc::new(HeldStep(std::sync::atomic::AtomicBool::new(true))));
    let ticket = "issued-delegation";
    let harness = Arc::new(NativeManager {
        wait_without_acting: true,
        wait_target: Some(ticket.into()),
        ..Default::default()
    });
    e.harness = harness.clone();
    let root = start(&e, document());
    let put = |key: String, value: Value| {
        e.store
            .extension_state_put(NAMESPACE, &key, Some(0), &value)
            .unwrap()
    };
    let issued = put(
        format!("out:{ticket}"),
        json!({"id":ticket,"root":root,"member":root,"status":"offered","deadline":null,
            "execution":runtime(&e, &root)["runtime"]["steps"][0]["id"],"events":[],
            "request":{"request_key":"build","revision":1}}),
    );
    put(format!("root:{root}"), json!({"pending":[ticket]}));
    let opened = cmd(&e, "orchestration.open", Some(&root), json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    let settle = || {
        for _ in 0..32 {
            drive_manager_cycle(&e, true, false);
        }
        let state = e.store.snapshot().unwrap();
        let manager = state.configuration(opened["id"].as_str().unwrap()).unwrap();
        assert_eq!(manager.data["run_state"], "waiting");
        assert_eq!(manager.data["checkpoint"]["waiting_for"], json!([ticket]));
        harness.delivery_log.lock().unwrap().len()
    };
    let before = settle();
    let held = ledger::report_held_up(&e, &issued, "blocked", "原票已失效").unwrap();
    assert_eq!(held.value["status"], "offered");
    let told = settle();
    assert_eq!(told, before + 1);
    let update =
        harness.delivery_log.lock().unwrap().last().unwrap()["delegation_update"].to_string();
    assert!(update.contains("原票已失效"), "{update}");

    // The same reason again is no news, and it is gone once the ticket moves on.
    let again = ledger::report_held_up(&e, &held, "blocked", "原票已失效").unwrap();
    assert_eq!(again.revision, held.revision);
    assert_eq!(settle(), told);
    let received = ledger::update(&e, &again, "running", json!({})).unwrap();
    assert!(received.value.get("held_up").is_none());
}

/// A step held for a prerequisite outside the workflow (an operator publishes an entry).
struct HeldStep(std::sync::atomic::AtomicBool);
impl ports::DomainReader for HeldStep {
    fn read(&self, _: &str, _: &str, _: Value) -> Result<Value> {
        Err(err("unsupported", "this fixture has no handler"))
    }
    fn step_external_block_reason(
        &self,
        _: &Engine,
        _: &extension_runtime::WorkflowResources,
    ) -> Option<String> {
        self.0
            .load(std::sync::atomic::Ordering::Relaxed)
            .then(|| "等待运营方发布委托接单入口".to_owned())
    }
}

#[test]
fn a_waiting_manager_is_woken_once_a_held_step_becomes_dispatchable_without_any_event() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let held = Arc::new(HeldStep(std::sync::atomic::AtomicBool::new(true)));
    e.domain_reader = Some(held.clone());
    let harness = Arc::new(NativeManager {
        wait_without_acting: true,
        ..Default::default()
    });
    e.harness = harness.clone();
    let root = start(&e, document());
    let opened = cmd(&e, "orchestration.open", Some(&root), json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    let controller_id = opened["id"].as_str().unwrap();
    let waiting = |e: &Engine| {
        e.store
            .snapshot()
            .unwrap()
            .configuration(controller_id)
            .unwrap()
            .data["run_state"]
            == "waiting"
    };
    for _ in 0..32 {
        drive_manager_cycle(&e, true, false);
        if waiting(&e) {
            break;
        }
    }
    assert!(
        waiting(&e),
        "the manager registers a wait for the held step"
    );
    // The step is held, so the wait registered nothing dispatchable and nothing wakes it.
    std::thread::sleep(std::time::Duration::from_millis(3200));
    let before = harness.delivery_log.lock().unwrap().len();
    for _ in 0..8 {
        drive_manager_cycle(&e, true, false);
    }
    assert_eq!(harness.delivery_log.lock().unwrap().len(), before);
    assert!(
        harness
            .delivery_log
            .lock()
            .unwrap()
            .iter()
            .all(|delivery| delivery["pending_dispatch"].is_null())
    );

    // The prerequisite is met outside the workflow: no workflow event is produced.
    held.0.store(false, std::sync::atomic::Ordering::Relaxed);
    std::thread::sleep(std::time::Duration::from_millis(3200));
    for _ in 0..16 {
        drive_manager_cycle(&e, true, false);
        if harness.delivery_log.lock().unwrap().len() > before {
            break;
        }
    }
    let log = harness.delivery_log.lock().unwrap();
    let woken = log[before..]
        .iter()
        .find(|delivery| delivery["pending_dispatch"].is_array())
        .expect("the manager is woken with the step it may now dispatch");
    assert_eq!(woken["pending_dispatch"][0]["steps"][0]["step"], "one");
    assert!(
        !woken["external_prerequisite_met"]["steps"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // The watch is spent: the manager is not woken again for the same step.
    let delivered = log.len();
    drop(log);
    std::thread::sleep(std::time::Duration::from_millis(2200));
    for _ in 0..8 {
        drive_manager_cycle(&e, true, false);
    }
    let again = harness
        .delivery_log
        .lock()
        .unwrap()
        .iter()
        .skip(delivered)
        .filter(|delivery| !delivery["external_prerequisite_met"].is_null())
        .count();
    assert_eq!(again, 0);
}

/// Puts one step into a state no fixture can reach by itself.
fn set_step(e: &Engine, root: &str, index: usize, change: impl FnOnce(&mut Value)) {
    let execution = runtime(e, root)["runtime"]["steps"][index]["id"].clone();
    set_execution(e, root, &execution, change);
}
fn set_execution(e: &Engine, root: &str, execution: &Value, change: impl FnOnce(&mut Value)) {
    use devdesk_core::concurrency::*;
    let key = ResourceKey::new("workflow_step", json!([root, execution]).to_string());
    let snapshot = e
        .store
        .read_resources(std::slice::from_ref(&key))
        .unwrap()
        .remove(0);
    let before = snapshot.value.unwrap();
    let mut value = before.clone();
    change(&mut value);
    if value == before {
        return;
    }
    e.store
        .commit_changes(&PreparedChangeSet {
            command_id: id(),
            fingerprint: id(),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: key.clone(),
                revision: snapshot.revision,
            }])
            .unwrap(),
            changes: vec![ResourceChange {
                resource: key,
                value,
            }],
            result: Value::Null,
            time: 1,
        })
        .unwrap();
}

#[test]
fn a_manager_may_not_wait_while_only_the_end_of_the_workflow_is_left() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let harness = Arc::new(NativeManager {
        wait_without_acting: true,
        ..Default::default()
    });
    e.harness = harness.clone();
    let root = start(&e, document());
    let steps = runtime(&e, &root)["runtime"]["steps"]
        .as_array()
        .unwrap()
        .len();
    for index in 0..steps {
        set_step(&e, &root, index, |value| {
            value["status"] = json!("completed")
        });
    }
    cmd(&e, "orchestration.open", Some(&root), json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    for _ in 0..16 {
        drive_manager_cycle(&e, true, false);
        if !harness.replies.lock().unwrap().is_empty() {
            break;
        }
    }
    let replies = harness.replies.lock().unwrap();
    let reply = replies[0].structured_content.as_ref().unwrap();
    assert_eq!(reply["status"], "pending_dispatch", "{reply}");
    assert_eq!(
        reply["pending_dispatch"][0]["operation"],
        "workflow.complete"
    );
}

#[test]
fn a_new_host_build_wakes_a_manager_waiting_at_a_failed_or_unresolved_step_once() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.domain_reader = Some(Arc::new(HeldStep(std::sync::atomic::AtomicBool::new(true))));
    let harness = Arc::new(NativeManager {
        wait_without_acting: true,
        ..Default::default()
    });
    e.harness = harness.clone();
    let root = start(&e, document());
    let opened = cmd(&e, "orchestration.open", Some(&root), json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    let controller = opened["id"].as_str().unwrap();
    let state = |e: &Engine| {
        e.store
            .snapshot()
            .unwrap()
            .configuration(controller)
            .unwrap()
            .data["run_state"]
            .clone()
    };
    let settle = |e: &Engine| {
        for _ in 0..32 {
            drive_manager_cycle(e, true, false);
            if state(e) == "waiting" {
                return;
            }
        }
        panic!("the manager registers a wait: {}", state(e));
    };
    let updates = || {
        let log = harness.delivery_log.lock().unwrap();
        log.iter()
            .filter(|delivery| delivery["platform_updated"].is_object())
            .count()
    };
    settle(&e);
    // Nothing has failed, so an update has nothing to tell this manager.
    e.wake_managers_for("first").unwrap();
    for _ in 0..4 {
        drive_manager_cycle(&e, true, false);
    }
    assert_eq!(updates(), 0);

    set_step(&e, &root, 0, |value| {
        value["status"] = json!("failed");
        value["failure"] = json!({"code":"needs_manager","message":"缺少依据",
            "kind":"business","effect":"applied","source_ref":value["id"]});
    });
    e.wake_managers_for("second").unwrap();
    for _ in 0..16 {
        drive_manager_cycle(&e, true, false);
        if updates() > 0 {
            break;
        }
    }
    assert_eq!(updates(), 1);
    // The build the manager waited under, started again, is no news.
    settle(&e);
    e.wake_managers_for("tested-build").unwrap();
    for _ in 0..8 {
        drive_manager_cycle(&e, true, false);
    }
    assert_eq!(updates(), 1);
    // A step whose result is still unknown may be readable for the next build.
    set_step(&e, &root, 0, |value| {
        value["status"] = json!("needs_reconciliation");
        value["failure"]["effect"] = json!("unknown");
    });
    e.wake_managers_for("third").unwrap();
    for _ in 0..16 {
        drive_manager_cycle(&e, true, false);
        if updates() > 1 {
            break;
        }
    }
    assert_eq!(updates(), 2);
}

#[test]
fn native_manager_wait_delivers_children_created_by_its_own_dispatch() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let harness = Arc::new(NativeManager {
        wait_after_invocation: true,
        ..Default::default()
    });
    e.harness = harness.clone();
    let project = cmd(
        &e,
        "project.create",
        None,
        json!({"title":"invocation wakeup","workspace":"/tmp/fixture"}),
    )
    .unwrap();
    let item = cmd(
        &e,
        "delivery_type.create",
        None,
        json!({"name":"item","spec_refs":["fixture-spec:1"],"data":{"format":"text"}}),
    )
    .unwrap();
    let items = cmd(&e, "delivery_type.create", None, json!({"name":"items","spec_refs":["fixture-spec:1"],"data":{"format":"json","content_schema":{"type":"array","items":{"type":"string"}}}})).unwrap();
    let mut child = document();
    child["inputs"] = json!({"item":{"delivery_ref":item["id"]}});
    // Each child creation spans two workflow.changed event batches.
    child["steps"].as_array_mut().unwrap().extend((3..=14).map(|n| {
        json!({"key":format!("step_{n}"),"name":format!("Step {n}"),"stage":"work","executor":{"type":"control"}})
    }));
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"child","document":child}),
    )
    .unwrap();
    let child = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let parent = json!({"schema_version":6,"stages":[{"key":"work","name":"Parent"}],"inputs":{"items":{"delivery_ref":items["id"]}},"steps":[{"key":"members","name":"Invoke children","stage":"work","executor":{"type":"workflow","workflow_ref":child["id"],"foreach":{"source":{"step":"$input","port":"items"},"item_input":"item","max_concurrency":2,"min_items":2}}}]});
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"parent","document":parent}),
    )
    .unwrap();
    let workflow = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let root = cmd(&e, "workflow.start", project["id"].as_str(), json!({"orchestration":{"mode":"manual"},"workflow_ref":workflow["id"],"role_agent_bindings":{},"inputs":{"items":["A","B"]}})).unwrap();
    let root = root["id"].as_str().unwrap();
    cmd(&e, "orchestration.open", Some(root), json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    for _ in 0..40 {
        drive_manager(&e);
        if harness
            .deliveries
            .lock()
            .unwrap()
            .values()
            .any(|v| v["bootstrap"] == false)
        {
            break;
        }
    }
    let state = e.store.snapshot().unwrap();
    let children: BTreeSet<_> = state
        .governance
        .iter()
        .filter(|r| {
            r.r#type == "workflow_instance" && r.data["root_instance_id"] == root && r.id != root
        })
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(children.len(), 2);
    let wait = state
        .governance
        .iter()
        .find(|r| {
            r.r#type == "controller_tool_call" && r.data["method"] == "workflow.controller.wait"
        })
        .unwrap();
    assert_eq!(wait.data["status"], "succeeded", "{}", wait.data);
    assert_eq!(
        wait.data["receipt"]["status"], "pending_events",
        "{}",
        wait.data["receipt"]
    );
    let guidance = wait.data["receipt"]["guidance"].as_str().unwrap();
    assert!(guidance.contains("结束本轮") && guidance.contains("workflow.events.read"));
    let deliveries = harness.deliveries.lock().unwrap();
    let delivery = deliveries
        .values()
        .find(|v| v["bootstrap"] == false)
        .expect("child creation must wake another manager turn without input or a deadline");
    let received: Vec<_> = delivery["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| {
            item["source"]["origin_turn_id"] == wait.data["turn_id"]
                && item["source"]["source_revision"] == 1
        })
        .filter_map(|item| item["source"]["instance_id"].as_str())
        .filter(|id| children.contains(id))
        .collect();
    assert_eq!(
        received.len(),
        4,
        "both creation batches for each child must be delivered"
    );
    assert_eq!(received.into_iter().collect::<BTreeSet<_>>(), children);
}

#[test]
fn native_delegation_wait_batches_progress_and_survives_store_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let harness = Arc::new(NativeManager {
        segment: true,
        segment_wait: true,
        ..Default::default()
    });
    e.harness = harness.clone();
    let root = start(&e, document());
    cmd(&e, "orchestration.open", Some(&root), json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    for _ in 0..30 {
        drive_manager_cycle(&e, true, false);
        if e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_controller" && r.data["run_state"] == "waiting")
        {
            break;
        }
    }
    let before = e.store.snapshot().unwrap();
    assert!(
        before
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_segment" && r.data["status"] == "active")
    );
    assert!(
        before
            .governance
            .iter()
            .any(|r| r.r#type == "controller_tool_call"
                && r.data["method"] == "workflow.controller.wait"
                && r.data["status"] == "succeeded")
    );
    drop(e);
    let mut e = engine(directory.path());
    e.harness = harness;
    for _ in 0..60 {
        drive_manager(&e);
        if runtime(&e, &root)["runtime"]["status"] == "completed" {
            break;
        }
    }
    let state = e.store.snapshot().unwrap();
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
    let controller = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_controller")
        .unwrap();
    let turns = state
        .turns
        .iter()
        .filter(|t| json!(t.session_id) == controller.data["session_id"])
        .count();
    assert_eq!(
        turns,
        2,
        "one grant turn and one terminal decision, with no per-step model wakeups: {:?}",
        state.turns.iter().map(|t| &t.input).collect::<Vec<_>>()
    );
    assert!(
        state
            .events
            .iter()
            .filter(|e| e.kind == "workflow.runtime" && e.detail.contains("delegated_progress"))
            .count()
            >= 4
    );
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "controller_tool_call" && r.data["status"] == "failed")
    );
}

fn drive_manager(e: &Engine) {
    drive_manager_with_send(e, true)
}
fn drive_manager_with_send(e: &Engine, allow_send: bool) {
    drive_manager_cycle(e, allow_send, true)
}
fn drive_manager_cycle(e: &Engine, allow_send: bool, full_tick: bool) {
    e.drive_controllers().unwrap();
    drive_work(e, allow_send, full_tick);
}
/// The same cycle without waking any manager.
fn drive_work(e: &Engine, allow_send: bool, full_tick: bool) {
    for intent in e.pending_workflow_intents().unwrap() {
        let method = intent.data["method"].as_str().unwrap();
        if method == "conversation.send" && !allow_send {
            continue;
        }
        let c: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
        let original_fingerprint = devdesk_core::command_fingerprint(method, &c);
        let result = if method == "workflow.tool.execute" {
            let prepared = e.prepare_configured_platform(&c).unwrap().unwrap();
            e.enqueue_prepared_platform_tool(&c, prepared.request(), &prepared)
        } else {
            workflow_intents::execute(e, method, c, &original_fingerprint)
        };
        e.observe_workflow_intent(&intent, &result).unwrap();
        result.unwrap();
    }
    e.drive_platform_tools().unwrap();
    if full_tick {
        e.tick(1).unwrap();
    } else {
        e.tick_conversations(1).unwrap();
    }
}

#[test]
fn adding_agent_assets_preserves_completed_steps_and_legacy_invalidation_can_be_reconciled() {
    use concurrency::*;
    for (legacy, started) in [(false, false), (true, false), (true, true)] {
        let directory = tempfile::tempdir().unwrap();
        let e = engine(directory.path());
        let root = start(&e, document());
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":"one"}),
        )
        .unwrap();
        accept(&e, &root, "one");
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":"two"}),
        )
        .unwrap();
        let before = runtime(&e, &root);
        let mut document = before["runtime"]["plan"]["document"].clone();
        document["steps"][1]["dependencies"] = json!(["repair"]);
        document["steps"].as_array_mut().unwrap().insert(1, json!({"key":"repair","name":"修复环境","stage":"work","dependencies":["one"],"task_instructions":"仅修复验收环境","executor":{"type":"agent","role_ref":"software-development.role-analyst:2"}}));
        let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"在已完成步骤后加入 Agent 修复","operations":[{"type":"replace_plan","document":document}]});
        let preview = e
            .query(
                "workflow.change.preview",
                &json!({"id":root,"changeset":changes}),
                4,
            )
            .unwrap();
        assert_eq!(preview["affected"], json!(["repair", "two"]));
        for kind in ["roles", "permissions", "integrations"] {
            assert_eq!(preview["invalidation_causes"][kind], json!([]));
        }
        let revision = e
            .store
            .snapshot()
            .unwrap()
            .configuration(&root)
            .unwrap()
            .revision;
        let result = e
            .execute(
                "workflow.change.apply",
                Command {
                    command_id: id(),
                    target: Some(root.clone()),
                    expected_revision: Some(revision),
                    payload: json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
                },
            )
            .unwrap();
        if legacy {
            // Reproduce an already persisted pre-fix preparation. Only the
            // historical impact is inflated; the approved document is intact.
            let state = e.store.snapshot().unwrap();
            let mut row = state
                .configuration(result["id"].as_str().unwrap())
                .unwrap()
                .clone();
            let original_revision = row.revision;
            row.data["preview"]["affected"] = json!(["one", "repair", "two"]);
            row.data["preview"]["footprint"]["executions"] = before["runtime"]["steps"].clone();
            row.revision += 1;
            row.content_hash = content_digest(&row.refs, &row.data);
            let key = ResourceKey::new("governance", &row.id);
            let catalog = e.store.configuration_snapshot().unwrap();
            e.store
                .commit_changes(&PreparedChangeSet {
                    command_id: id(),
                    fingerprint: id(),
                    read_set: ReadSet::new(vec![ResourceVersion {
                        resource: key.clone(),
                        revision: original_revision,
                    }])
                    .unwrap(),
                    changes: vec![ResourceChange {
                        resource: key,
                        value: e.store.encode_configuration_record(&catalog, &row).unwrap(),
                    }],
                    result: Value::Null,
                    time: 1,
                })
                .unwrap();
        }
        for _ in 0..4 {
            e.drive_workflow_changes().unwrap();
        }
        let applied = runtime(&e, &root);
        if !legacy {
            assert_eq!(
                applied["runtime"]["steps"][0],
                before["runtime"]["steps"][0]
            );
            let mut repair = applied["runtime"]["plan"]["document"]["steps"][1].clone();
            repair["harness_permission_ref"] = json!("builtin-permission-harness-full-access:2");
            let changes = json!({"plan_revision_id":applied["runtime"]["active_plan_revision_id"],"reason":"实际修改已有权限仍需失效","operations":[{"type":"upsert_step","step":repair}]});
            let preview = e
                .query(
                    "workflow.change.preview",
                    &json!({"id":root,"changeset":changes}),
                    4,
                )
                .unwrap();
            assert!(
                preview["affected"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("one"))
            );
            continue;
        }
        assert_eq!(applied["runtime"]["steps"][0]["status"], "queued");
        if started {
            cmd(
                &e,
                "workflow.step.dispatch",
                Some(&root),
                json!({"step":"one"}),
            )
            .unwrap();
        }
        let state = e.store.snapshot().unwrap();
        let command = Command {
            command_id: id(),
            target: Some(root.clone()),
            expected_revision: Some(state.configuration(&root).unwrap().revision),
            payload: json!({"change_id":result["id"],"plan_revision_id":applied["runtime"]["active_plan_revision_id"],"control_version":applied["runtime"]["control_version"]}),
        };
        let receipt = e.execute("workflow.change.reconcile", command.clone());
        if started {
            assert!(receipt.is_err());
            continue;
        }
        let receipt = receipt.unwrap();
        assert_eq!(
            receipt["restored_execution_ids"],
            json!([before["runtime"]["steps"][0]["id"]])
        );
        let restored = runtime(&e, &root);
        assert_eq!(
            restored["runtime"]["steps"][0],
            before["runtime"]["steps"][0]
        );
        assert_eq!(
            restored["runtime"]["steps"].as_array().unwrap()[1..],
            applied["runtime"]["steps"].as_array().unwrap()[1..]
        );
        assert_eq!(
            restored["runtime"]["active_plan_revision_id"],
            applied["runtime"]["active_plan_revision_id"]
        );
        assert_eq!(
            e.execute("workflow.change.reconcile", command).unwrap(),
            receipt
        );
        let after = e.store.snapshot().unwrap();
        assert_eq!(
            after.configuration(result["id"].as_str().unwrap()).unwrap(),
            state.configuration(result["id"].as_str().unwrap()).unwrap()
        );
        assert!(
            cmd(
                &e,
                "workflow.change.reconcile",
                Some(&root),
                json!({"change_id":result["id"]})
            )
            .is_err()
        );
    }
}

#[test]
fn native_plan_change_outlives_its_call_but_retains_takeover_and_control_fences() {
    for intervention in ["none", "takeover", "pause"] {
        let directory = tempfile::tempdir().unwrap();
        let mut e = engine(directory.path());
        let root = start(&e, document());
        let before = runtime(&e, &root);
        let mut document = before["runtime"]["plan"]["document"].clone();
        document["steps"][1]["name"] = json!("经理批准的后续步骤");
        let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"调整后续阶段名称","operations":[{"type":"replace_plan","document":document}]});
        let preview = e
            .query(
                "workflow.change.preview",
                &json!({"id":root,"changeset":changes}),
                4,
            )
            .unwrap();
        let original = e
            .store
            .snapshot()
            .unwrap()
            .configuration(&root)
            .unwrap()
            .clone();
        let mut arguments = json!({"changeset":changes,"preview_hash":preview["preview_hash"],"instance_id":root,"plan_revision_id":before["runtime"]["active_plan_revision_id"],"expected_revision":original.revision,"control_version":before["runtime"]["control_version"]});
        let pending = cmd(&e,"workflow.decision.request",Some(&root),json!({"operation":"workflow.change.apply","reason":"请人类批准此确切调整","arguments":arguments})).unwrap();
        let signed = cmd(
            &e,
            "workflow.decision.resolve",
            pending["id"].as_str(),
            json!({"approved":true,"reason":"批准当前确切计划变更"}),
        )
        .unwrap();
        arguments["decision_ref"] = signed["decision_ref"].clone();
        e.harness = Arc::new(NativeManager {
            plan_change: Some(arguments),
            ..Default::default()
        });
        let opened = cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
        cmd(
            &e,
            "workflow.driver.select",
            Some(&root),
            json!({"mode":"agent-workflow"}),
        )
        .unwrap();
        let mut change_id = None;
        for _ in 0..16 {
            drive_manager_cycle(&e, true, false);
            let state = e.store.snapshot().unwrap();
            if let Some(change) = state
                .governance
                .iter()
                .find(|row| row.r#type == "workflow_change")
            {
                change_id = Some(change.id.clone());
                assert_eq!(change.data["status"], "prepared");
                break;
            }
        }
        let change_id = change_id.expect("the real native manager must prepare its plan change");
        for _ in 0..3 {
            drive_manager_cycle(&e, false, false);
        }
        let state = e.store.snapshot().unwrap();
        assert!(
            state
                .governance
                .iter()
                .any(|row| row.r#type == "controller_tool_call"
                    && row.data["method"] == "workflow.change.apply"
                    && row.data["status"] == "succeeded"
                    && row.revision > 1)
        );
        assert!(
            state
                .turns
                .iter()
                .any(|turn| turn.status == TurnStatus::Completed)
        );
        assert!(state.executions.iter().all(|worker| worker.writer_revoked));
        match intervention {
            "takeover" => {
                cmd(
                    &e,
                    "orchestration.takeover",
                    opened["id"].as_str(),
                    json!({}),
                )
                .unwrap();
            }
            "pause" => {
                cmd(
                    &e,
                    "workflow.pause",
                    Some(&root),
                    json!({"reason":"人类暂停原计划"}),
                )
                .unwrap();
            }
            _ => {}
        }
        for _ in 0..3 {
            e.drive_workflow_changes().unwrap();
        }
        let state = e.store.snapshot().unwrap();
        let change = state.configuration(&change_id).unwrap();
        if intervention == "none" {
            assert_eq!(change.data["status"], "applied", "{}", change.data["error"]);
            let after = runtime(&e, &root);
            assert_ne!(
                after["runtime"]["active_plan_revision_id"],
                before["runtime"]["active_plan_revision_id"]
            );
            assert_eq!(
                after["runtime"]["plan"]["document"]["steps"][1]["name"],
                "经理批准的后续步骤"
            );
            e.drive_workflow_changes().unwrap();
            assert_eq!(
                runtime(&e, &root)["runtime"]["active_plan_revision_id"],
                after["runtime"]["active_plan_revision_id"]
            );
        } else {
            assert_eq!(change.data["status"], "conflicted");
            assert_eq!(
                runtime(&e, &root)["runtime"]["active_plan_revision_id"],
                before["runtime"]["active_plan_revision_id"]
            );
        }
    }
}

struct RejectedManager;
impl ports::Harness for RejectedManager {
    fn open_session(&self, _: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        Err(err("provider_failure", "worker 未启动，输入未发送").technical_not_applied())
    }
    fn stop_session(&self, _: &Session, execution: &RuntimeExecution) -> Result<ports::WorkerStop> {
        Ok(ports::WorkerStop {
            operation_id: execution.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture_absent_container".into(),
            requires_successor: true,
        })
    }
}

#[test]
fn manager_starts_without_extra_input_and_surfaces_rejected_startup_until_resumed() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(RejectedManager);
    let root = start(&e, document());
    assert!(!e.workflow_controller_requires_recovery(&root).unwrap());
    cmd(&e, "orchestration.open", Some(&root), json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    for _ in 0..8 {
        drive_manager_cycle(&e, true, false);
    }
    let state = e.store.snapshot().unwrap();
    let controller = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_controller")
        .unwrap();
    assert_eq!(controller.data["status"], "failed");
    assert!(e.workflow_controller_requires_recovery(&root).unwrap());
    assert!(
        controller.data["reason"]
            .as_str()
            .unwrap()
            .contains("worker 未启动")
    );
    assert_eq!(
        state.turns.len(),
        1,
        "must not silently replay the rejected input"
    );
    assert!(!state.turns[0].consumed);
    assert_eq!(state.turns[0].status, TurnStatus::Failed);
    assert!(state.executions.iter().all(|e| e.writer_revoked));
    let input: Value = serde_json::from_str(&state.turns[0].input).unwrap();
    assert_eq!(input["user_messages"], json!([]));
    assert_eq!(
        input["instances"][0]["steps"][0]["confirmation_policy"],
        "automatic"
    );
    assert!(input["instructions"].is_null());
    assert_eq!(input["bootstrap"], true);
    let previous_session = controller.data["session_id"].clone();
    cmd(
        &e,
        "orchestration.resume",
        Some(&controller.id),
        json!({"epoch":controller.data["epoch"]}),
    )
    .unwrap();
    assert!(!e.workflow_controller_requires_recovery(&root).unwrap());
    for _ in 0..8 {
        drive_manager_cycle(&e, true, false);
    }
    let resumed = e.store.snapshot().unwrap();
    assert_eq!(resumed.turns.len(), 2);
    assert_ne!(
        resumed.configuration(&controller.id).unwrap().data["session_id"],
        previous_session
    );
    assert_eq!(resumed.turns[0].id, state.turns[0].id);
}

#[test]
fn a_controller_does_not_inherit_a_live_owners_code_view() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(NativeManager::default());
    let root = start(&e, document());
    let project = runtime(&e, &root)["runtime"]["project_id"]
        .as_str()
        .unwrap()
        .to_owned();
    e.store
        .seed_fixture_state(None, &mut |state| {
            let path = directory.path().to_string_lossy().to_string();
            let base = "a".repeat(40);
            let p = state.projects.iter_mut().find(|p| p.id == project).unwrap();
            p.execution_mode = "live".into();
            p.workspace = path.clone();
            p.workspace_definition = Some(Workspace {
                repository: "fixture/local".into(),
                path: path.clone(),
                mainline: "main".into(),
            });
            let operation = id();
            let worktree = devdesk_engineering::RepositoryWorktree {
                id: id(),
                project_id: project.clone(),
                owner_id: project.clone(),
                kind: devdesk_engineering::WorkspaceSlotKind::Mainline,
                branch: "main".into(),
                path,
                base: base.clone(),
                operation_id: operation.clone(),
            };
            devdesk_engineering::push_extension_row(
                state,
                "operation",
                &devdesk_engineering::RepositoryOperation {
                    id: operation,
                    project_id: project.clone(),
                    action: devdesk_engineering::RepositoryAction::CreateWorktree {
                        owner: project.clone(),
                        worktree_kind: devdesk_engineering::WorkspaceSlotKind::Mainline,
                        base: base.clone(),
                        branch: None,
                    },
                    status: devdesk_engineering::RepositoryOperationStatus::Completed,
                    receipt: Some(devdesk_engineering::RepositoryReceipt::WorkspaceSlot {
                        worktree: worktree.clone(),
                    }),
                    reason: "Explicit Git-context fixture".into(),
                    revision: 1,
                },
            )?;
            devdesk_engineering::push_extension_row(state, "workspace", &worktree)?;
            devdesk_engineering::push_extension_row(
                state,
                "revision",
                &devdesk_engineering::GitHead {
                    id: format!("main:{project}"),
                    project_id: project.clone(),
                    revision: base,
                },
            )?;
            Ok(Value::Null)
        })
        .unwrap();
    let controller = cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    for _ in 0..50 {
        drive_manager(&e);
        if runtime(&e, &root)["runtime"]["status"] == "completed" {
            break;
        }
    }
    let state = e.store.snapshot().unwrap();
    let sid = state
        .configuration(controller["id"].as_str().unwrap())
        .unwrap()
        .data["session_id"]
        .as_str()
        .unwrap();
    let turns: Vec<_> = state
        .turns
        .iter()
        .filter(|turn| turn.session_id == sid)
        .collect();
    assert!(!turns.is_empty() && turns.iter().all(|turn| turn.code_view.is_none()));
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
}

#[test]
fn a_native_manager_controls_without_a_running_step_and_persists_its_real_call_chain() {
    let d = tempfile::tempdir().unwrap();
    let mut e = engine(d.path());
    runtime::bind_default_permissions(&e);
    let harness = Arc::new(NativeManager::default());
    e.harness = harness.clone();
    let id = start(&e, document());
    cmd(&e,"orchestration.open",Some(&id),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    for _ in 0..60 {
        drive_manager(&e);
        if runtime(&e, &id)["runtime"]["status"] == "completed" {
            break;
        }
    }
    drive_manager(&e);
    let s = e.store.snapshot().unwrap();
    assert_eq!(
        runtime(&e, &id)["runtime"]["status"],
        "completed",
        "controller facts: {:?}",
        s.governance
            .iter()
            .filter(|r| matches!(
                r.r#type.as_str(),
                "workflow_controller" | "workflow_intent" | "controller_tool_call"
            ))
            .map(|r| (&r.id, &r.data))
            .collect::<Vec<_>>()
    );
    assert_eq!(harness.replies.lock().unwrap().len(), 5);
    assert!(harness.replies.lock().unwrap().iter().all(|r| r.success));
    assert!(
        !s.governance
            .iter()
            .any(|r| r.r#type == "configured_session")
    );
    assert!(
        s.orchestration_wakeups
            .iter()
            .any(|w| w.status == "consumed")
    );
    assert_eq!(
        s.governance
            .iter()
            .filter(|r| r.r#type == "controller_tool_reply")
            .count(),
        5
    );
    assert_eq!(
        s.governance
            .iter()
            .filter(|r| r.r#type == "workflow_decision" && r.data["actor"]["kind"] == "controller")
            .count(),
        5
    );
}

#[test]
fn committed_native_action_recovers_its_receipt_after_host_interruption_and_takeover() {
    struct InterruptedAction {
        inner: Arc<dyn ProjectStore>,
        armed: std::sync::atomic::AtomicBool,
    }
    delegate_aux_store_ports!(InterruptedAction);
    impl ResourceCommitStore for InterruptedAction {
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
        fn submit_changes(
            &self,
            prepared: &devdesk_core::concurrency::PreparedChangeSet,
        ) -> Result<devdesk_core::concurrency::CommitOutcome> {
            let result = self.inner.submit_changes(prepared)?;
            if prepared.command_id.ends_with(":action")
                && self.armed.swap(false, std::sync::atomic::Ordering::Relaxed)
            {
                panic!("fixture Host exits after durable action, before native result");
            }
            Ok(result)
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(NativeManager::default());
    let root = start(&e, document());
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    for _ in 0..20 {
        drive_manager_cycle(&e, true, false);
        if e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|row| row.r#type == "controller_tool_call" && row.data["status"] == "prepared")
        {
            break;
        }
    }
    let inner = e.store.clone();
    e.store = Arc::new(InterruptedAction {
        inner,
        armed: std::sync::atomic::AtomicBool::new(true),
    });
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| e.drive_controllers())).is_err()
    );
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state
            .governance
            .iter()
            .find(|row| row.r#type == "controller_tool_call")
            .unwrap()
            .data["status"],
        "prepared"
    );
    let turn = state
        .turns
        .iter()
        .find(|turn| turn.status.active())
        .unwrap();
    e.execute(
        "conversation.cancel",
        Command {
            command_id: id(),
            target: Some(turn.id.clone()),
            expected_revision: Some(turn.revision),
            payload: json!({}),
        },
    )
    .unwrap();
    e.tick_conversations(1).unwrap();
    e.drive_controllers().unwrap();
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state
            .governance
            .iter()
            .find(|row| row.r#type == "controller_tool_call")
            .unwrap()
            .data["status"],
        "succeeded"
    );
    assert_eq!(
        state
            .governance
            .iter()
            .find(|row| row.r#type == "controller_tool_reply")
            .unwrap()
            .data["status"],
        "worker_unavailable"
    );
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|row| row.r#type == "workflow_decision" && row.data["operation"] == "dispatch")
            .count(),
        1
    );
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "awaiting_acceptance"
    );
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][1]["status"],
        "queued"
    );
}

#[test]
fn a_manager_timeout_stops_the_original_turn_before_one_automatic_successor() {
    a_manager_cut_off_once_gets_one_successor(false, |state, turn, _| {
        let source = state.turns.iter_mut().find(|item| item.id == turn).unwrap();
        source.started = Some(1);
    });
}

/// A Host that stops takes the running worker with it. What the turn did is unknown then, and
/// it can do nothing more: its manager must not wait for a person to say so.
#[test]
fn a_manager_whose_worker_died_with_the_host_gets_one_automatic_successor() {
    a_manager_cut_off_once_gets_one_successor(false, |state, _, session| {
        for worker in state
            .executions
            .iter_mut()
            .filter(|worker| worker.session_id == session)
        {
            worker.writer_revoked = true;
        }
    });
}

/// The first attempt seals the handover of the old session and then meets another change, such
/// as a configuration that was published in between. The next pass tries again.
#[test]
fn a_manager_restart_that_met_another_change_is_tried_again() {
    a_manager_cut_off_once_gets_one_successor(true, |state, turn, _| {
        let source = state.turns.iter_mut().find(|item| item.id == turn).unwrap();
        source.started = Some(1);
    });
}

fn a_manager_cut_off_once_gets_one_successor(
    contended: bool,
    cut_off: fn(&mut ProjectState, &str, &str),
) {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(NativeManager::default());
    let root = start(&e, document());
    let open = cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    let controller = open["id"].as_str().unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    let mut source = None;
    for _ in 0..20 {
        drive_manager_cycle(&e, true, false);
        let state = e.store.snapshot().unwrap();
        if let Some(turn) = state
            .turns
            .iter()
            .find(|turn| turn.status.active() && turn.started.is_some())
        {
            source = Some((turn.id.clone(), turn.session_id.clone()));
            break;
        }
    }
    let (turn, session) = source.expect("a real provider turn");
    e.store
        .seed_fixture_state(None, &mut |state| {
            cut_off(state, &turn, &session);
            Ok(Value::Null)
        })
        .unwrap();
    if e.store
        .snapshot()
        .unwrap()
        .executions
        .iter()
        .all(|w| w.writer_revoked)
    {
        // The Host first notices the dead worker.
        e.tick_conversations(1).unwrap();
        assert!(
            e.store
                .snapshot()
                .unwrap()
                .turns
                .iter()
                .any(|item| { item.id == turn && item.status == TurnStatus::NeedsReconciliation })
        );
    }
    e.drive_controllers().unwrap();
    let state = e.store.snapshot().unwrap();
    let old = &state.configuration(controller).unwrap().data;
    assert_eq!(old["status"], "failed");
    assert_eq!(old["run_state"], "timeout_recovery");
    assert_eq!(
        e.stopped_manager_reason(old["owner_id"].as_str().unwrap(), &root)
            .unwrap(),
        None,
        "the platform goes on by itself, so a delegator is not told of a stop"
    );
    e.drive_controllers().unwrap();
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(controller)
            .unwrap()
            .data["epoch"],
        1
    );
    for _ in 0..6 {
        e.tick_conversations(1).unwrap();
        let state = e.store.snapshot().unwrap();
        if state
            .turns
            .iter()
            .any(|item| item.id == turn && item.status == TurnStatus::Cancelled)
        {
            break;
        }
    }
    assert!(
        e.scheduling_hints()
            .unwrap()
            .stages
            .contains(&SchedulingStage::Controllers),
        "Once the timed-out worker has stopped, the Host must schedule controller recovery"
    );
    if contended {
        let store = contended_store::Contended::install(&mut e, "controller-timeout-restart:");
        e.run_scheduling_stage(SchedulingStage::Controllers, 1, &|| false)
            .unwrap();
        assert!(store.met(), "the conflict happened");
    }
    e.run_scheduling_stage(SchedulingStage::Controllers, 1, &|| false)
        .unwrap();
    let state = e.store.snapshot().unwrap();
    let next = &state.configuration(controller).unwrap().data;
    assert_eq!(next["epoch"], 2);
    assert_eq!(next["timeout_restarts"], 1);
    assert_eq!(next["root_instance_id"], root);
    assert_eq!(next["agent_revision_id"], old["agent_revision_id"]);
    assert_eq!(next["predecessor_session_id"], session);
    assert!(
        state
            .executions
            .iter()
            .filter(|writer| writer.session_id == session)
            .all(|writer| writer.writer_revoked)
    );
    assert!(
        state
            .turns
            .iter()
            .any(|item| item.id == turn && item.status == TurnStatus::Cancelled)
    );
    assert!(
        !state
            .governance
            .iter()
            .any(|row| row.r#type == "workflow_confirmation")
    );
}

#[test]
fn a_manager_an_older_host_stopped_for_a_rate_limit_still_restarts() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let manager = Arc::new(NativeManager::default());
    e.harness = manager.clone();
    let root = start(&e, document());
    let open = cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    let controller = open["id"].as_str().unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    manager
        .rate_limit_once
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut stopped = None;
    for _ in 0..30 {
        drive_manager_cycle(&e, true, false);
        let data = e
            .store
            .snapshot()
            .unwrap()
            .configuration(controller)
            .unwrap()
            .data
            .clone();
        if data["status"] == "failed" {
            stopped = Some(data);
            break;
        }
    }
    let stopped = stopped.expect("words alone do not make a provider wait");
    // That Host kept the time beside the failure and no limit.
    e.run_scheduling_stage(SchedulingStage::Controllers, 1, &|| false)
        .unwrap();
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(controller)
            .unwrap()
            .data["epoch"],
        stopped["epoch"]
    );
    e.store
        .seed_fixture_state(None, &mut |state| {
            let row = state
                .governance
                .iter_mut()
                .find(|row| row.id == controller)
                .unwrap();
            row.data["run_state"] = json!("rate_limited");
            row.data["resume_at"] = json!(1);
            row.content_hash = content_digest(&row.refs, &row.data);
            row.revision += 1;
            Ok(Value::Null)
        })
        .unwrap();
    assert!(
        e.scheduling_hints()
            .unwrap()
            .stages
            .contains(&SchedulingStage::Controllers)
    );
    e.run_scheduling_stage(SchedulingStage::Controllers, 1, &|| false)
        .unwrap();
    let next = e
        .store
        .snapshot()
        .unwrap()
        .configuration(controller)
        .unwrap()
        .data
        .clone();
    assert_eq!(next["epoch"], stopped["epoch"].as_u64().unwrap() + 1);
    assert!(next.get("resume_at").is_none_or(Value::is_null));
    assert_eq!(next["timeout_restarts"], stopped["timeout_restarts"]);
}

#[test]
fn cancelling_manager_turn_revokes_prepared_calls_before_any_business_dispatch() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(NativeManager::default());
    let root = start(&e, document());
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    for _ in 0..20 {
        drive_manager_cycle(&e, true, false);
        if e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|row| row.r#type == "controller_tool_call" && row.data["status"] == "prepared")
        {
            break;
        }
    }
    let state = e.store.snapshot().unwrap();
    let turn = state
        .turns
        .iter()
        .find(|turn| turn.status.active())
        .unwrap();
    e.execute(
        "conversation.cancel",
        Command {
            command_id: id(),
            target: Some(turn.id.clone()),
            expected_revision: Some(turn.revision),
            payload: json!({}),
        },
    )
    .unwrap();
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .find(|row| row.r#type == "workflow_controller")
            .unwrap()
            .data["status"],
        "paused"
    );
    e.tick_conversations(1).unwrap();
    e.drive_controllers().unwrap();
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state.turns.len(),
        1,
        "cancel cannot silently create another manager Turn"
    );
    assert!(
        state
            .executions
            .iter()
            .all(|execution| execution.writer_revoked)
    );
    assert!(
        !state
            .governance
            .iter()
            .any(|row| row.r#type == "workflow_decision"
                && row.data["actor"]["kind"] == "controller")
    );
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "queued"
    );
}

#[test]
fn native_result_is_delivered_in_the_same_drive_and_never_redispatched() {
    let directory = tempfile::tempdir().unwrap();
    let harness = Arc::new(NativeManager::default());
    let mut e = engine(directory.path());
    e.harness = harness.clone();
    let root = start(&e, document());
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    for _ in 0..20 {
        drive_manager_cycle(&e, true, false);
        if e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "controller_tool_call" && r.data["status"] == "prepared")
        {
            break;
        }
    }
    let call = e
        .store
        .snapshot()
        .unwrap()
        .governance
        .into_iter()
        .find(|r| r.r#type == "controller_tool_call")
        .unwrap();
    assert_eq!(call.data["status"], "prepared");
    assert!(
        e.store
            .seed_fixture_state(None, &mut |s| {
                let r = s.governance.iter_mut().find(|r| r.id == call.id).unwrap();
                r.data["epoch"] = json!(99);
                Ok(Value::Null)
            })
            .is_err()
    );
    e.drive_controller_actions().unwrap();
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(&call.id)
            .unwrap()
            .data["status"],
        "succeeded"
    );
    assert!(harness.replies.lock().unwrap().is_empty());
    drop(e);
    let mut e = engine(directory.path());
    e.harness = harness.clone();
    harness
        .reject_replies
        .store(false, std::sync::atomic::Ordering::Relaxed);
    for _ in 0..3 {
        e.drive_controllers().unwrap();
    }
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "awaiting_acceptance"
    );
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][1]["status"],
        "queued"
    );
    assert!(harness.replies.lock().unwrap().len() <= 1);
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "controller_tool_reply" && r.definition_id == call.id)
            .count(),
        1
    );
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_decision" && r.data["operation"] == "dispatch")
            .count(),
        1
    );
}

#[test]
fn human_takeover_revokes_an_already_authorized_native_segment() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(NativeManager {
        segment: true,
        ..Default::default()
    });
    let root = start(&e, document());
    let opened=cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    for _ in 0..20 {
        drive_manager_cycle(&e, true, false);
        if e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "controller_tool_call" && r.data["status"] == "prepared")
        {
            break;
        }
    }
    e.drive_controllers().unwrap();
    let calls = e
        .store
        .snapshot()
        .unwrap()
        .governance
        .into_iter()
        .filter(|r| r.r#type == "controller_tool_call")
        .collect::<Vec<_>>();
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_segment" && r.data["status"] == "active"),
        "{calls:?}"
    );
    cmd(
        &e,
        "orchestration.takeover",
        opened["id"].as_str(),
        json!({"epoch":1}),
    )
    .unwrap();
    e.drive_workflow_segments().unwrap();
    let state = e.store.snapshot().unwrap();
    assert!(
        state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_segment" && r.data["status"] == "stopped")
    );
    assert!(
        runtime(&e, &root)["runtime"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["status"] == "queued")
    );
}

#[test]
fn revising_child_ignores_unused_parent_roles_and_resource_locks() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"子流程","document":document()}),
    )
    .unwrap();
    let child = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"工作"}],"steps":[
            {"key":"call","name":"调用","stage":"work","executor":{"type":"workflow","workflow_ref":child["id"]}},
            {"key":"parent_only","name":"父流程独有职责","stage":"work","task_instructions":"读取父流程需求","executor":{"type":"agent","role_ref":"software-development.role-analyst:2"}}
        ]}),
    );
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"call"}),
    )
    .unwrap();
    let state = e.store.snapshot().unwrap();
    let child = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_instance" && r.id != root)
        .unwrap()
        .id
        .clone();
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&child),
        json!({"step":"one"}),
    )
    .unwrap();
    accept(&e, &child, "one");
    let before = runtime(&e, &child);
    assert!(
        before["runtime"]["plan"]["roles"]
            .as_object()
            .unwrap()
            .is_empty()
    );
    let mut step = before["runtime"]["plan"]["document"]["steps"][1].clone();
    step["name"] = json!("新的尾部交付说明");
    let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"仅修订尾部","operations":[{"type":"upsert_step","step":step}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":child,"changeset":changes}),
            4,
        )
        .unwrap();
    assert_eq!(preview["affected"], json!(["two"]));
    cmd(
        &e,
        "workflow.change.apply",
        Some(&child),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    let after = runtime(&e, &child);
    assert_eq!(after["runtime"]["steps"][0], before["runtime"]["steps"][0]);
    assert!(
        after["runtime"]["plan"]["roles"]
            .as_object()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn reverting_unstarted_step_revision_restores_exact_receipts_and_rejects_started_or_foreign_changes()
 {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(&e, document());
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    accept(&e, &root, "one");
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"two"}),
    )
    .unwrap();
    let before = runtime(&e, &root);
    let operations = before["runtime"]["plan"]["document"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let mut step = s.clone();
            step["name"] = json!("修订合同");
            json!({"type":"upsert_step","step":step})
        })
        .collect::<Vec<_>>();
    let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"修订全部合同","operations":operations});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            4,
        )
        .unwrap();
    let applied = cmd(
        &e,
        "workflow.change.apply",
        Some(&root),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    let changed = runtime(&e, &root);
    assert!(
        changed["runtime"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["status"] == "queued")
    );
    let revert = json!({"plan_revision_id":changed["runtime"]["active_plan_revision_id"],"reason":"撤回尚未启动的修订","operations":[{"type":"revert_change","change_id":applied["id"]}]});
    let foreign = start(&e, document());
    let mut foreign_revert = revert.clone();
    foreign_revert["plan_revision_id"] =
        runtime(&e, &foreign)["runtime"]["active_plan_revision_id"].clone();
    assert!(
        e.query(
            "workflow.change.preview",
            &json!({"id":foreign,"changeset":foreign_revert}),
            4
        )
        .is_err()
    );
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":revert}),
            4,
        )
        .unwrap();
    cmd(
        &e,
        "workflow.change.apply",
        Some(&root),
        json!({"changeset":revert,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    let restored = runtime(&e, &root);
    assert_eq!(restored["runtime"]["steps"], before["runtime"]["steps"]);
    assert_eq!(restored["runtime"]["plan"], before["runtime"]["plan"]);
    assert_ne!(
        restored["runtime"]["active_plan_revision_id"],
        before["runtime"]["active_plan_revision_id"]
    );
    assert!(
        e.query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":revert}),
            4
        )
        .is_err()
    );
    accept(&e, &root, "two");
    let mut changes = changes;
    changes["plan_revision_id"] = runtime(&e, &root)["runtime"]["active_plan_revision_id"].clone();
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            4,
        )
        .unwrap();
    let applied = cmd(
        &e,
        "workflow.change.apply",
        Some(&root),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    let revert = json!({"plan_revision_id":runtime(&e,&root)["runtime"]["active_plan_revision_id"],"reason":"禁止丢弃已启动的替代执行","operations":[{"type":"revert_change","change_id":applied["id"]}]});
    assert!(
        e.query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":revert}),
            4
        )
        .is_err()
    );
}

#[test]
fn revising_one_child_preserves_its_sibling_and_parent_output_contract() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"兄弟子流程","document":document()}),
    )
    .unwrap();
    let child = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"calls","name":"两次调用"}],"steps":[{"key":"left","name":"左调用","stage":"calls","executor":{"type":"workflow","workflow_ref":child["id"]}},{"key":"right","name":"右调用","stage":"calls","executor":{"type":"workflow","workflow_ref":child["id"]}}]}),
    );
    for key in ["left", "right"] {
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":key}),
        )
        .unwrap();
    }
    let s = e.store.snapshot().unwrap();
    let parent: ConfiguredWorkflowInstance = s.configuration(&root).unwrap().decode().unwrap();
    let find = |key: &str| {
        s.governance
            .iter()
            .find(|r| {
                r.r#type == "workflow_instance"
                    && r.data["parent_execution_id"]
                        == parent.steps.iter().find(|e| e.step == key).unwrap().id
            })
            .unwrap()
            .id
            .clone()
    };
    let left = find("left");
    let right = find("right");
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&left),
        json!({"step":"one"}),
    )
    .unwrap();
    accept(&e, &left, "one");
    for key in ["one", "two"] {
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&right),
            json!({"step":key}),
        )
        .unwrap();
        accept(&e, &right, key);
    }
    cmd(
        &e,
        "workflow.complete",
        Some(&right),
        json!({"reason":"右调用完成"}),
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while runtime(&e, &root)["runtime"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step"] == "right")
        .unwrap()["status"]
        == "running"
        && std::time::Instant::now() < deadline
    {
        e.evaluate_workflows().unwrap();
    }
    accept(&e, &root, "right");
    let before = runtime(&e, &left);
    let sibling = runtime(&e, &right);
    let preserved = before["runtime"]["steps"][0].clone();
    let mut step = before["runtime"]["plan"]["document"]["steps"][1].clone();
    step["name"] = json!("左调用新的交接要求");
    let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"只改变左调用","operations":[{"type":"upsert_step","step":step}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":left,"changeset":changes}),
            4,
        )
        .unwrap();
    cmd(
        &e,
        "workflow.change.apply",
        Some(&left),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    assert_eq!(runtime(&e, &right)["runtime"], sibling["runtime"]);
    assert_eq!(runtime(&e, &left)["runtime"]["steps"][0], preserved);
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_child_override" && r.data["child_instance_id"] == left)
    );
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&left),
        json!({"step":"two"}),
    )
    .unwrap();
    accept(&e, &left, "two");
    cmd(
        &e,
        "workflow.complete",
        Some(&left),
        json!({"reason":"左调用新计划完成"}),
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while runtime(&e, &root)["runtime"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step"] == "left")
        .unwrap()["status"]
        == "running"
        && std::time::Instant::now() < deadline
    {
        e.evaluate_workflows().unwrap();
    }
    accept(&e, &root, "left");
    cmd(
        &e,
        "workflow.complete",
        Some(&root),
        json!({"reason":"两次确切调用都完成"}),
    )
    .unwrap();
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
}

#[test]
fn accepting_a_proven_legacy_result_clears_the_resolved_unknown_effect() {
    use devdesk_core::concurrency::*;
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"].as_array_mut().unwrap().truncate(1);
    let root = start(&e, doc);
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    let view = runtime(&e, &root);
    let driver = e
        .query("query.workflow_driver", &json!({"id":root}), 4)
        .unwrap();
    let waiting = driver["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["execution_id"] == view["runtime"]["steps"][0]["id"])
        .unwrap();
    assert_eq!(waiting["actions"]["accept"]["allowed"], true);
    assert_eq!(
        waiting["input_digest"],
        view["runtime"]["steps"][0]["input_digest"]
    );
    assert_eq!(waiting["outputs"], view["runtime"]["steps"][0]["outputs"]);
    let key = ResourceKey::new(
        "workflow_step",
        json!([root, view["runtime"]["steps"][0]["id"]]).to_string(),
    );
    let row = e
        .store
        .read_resources(std::slice::from_ref(&key))
        .unwrap()
        .remove(0);
    let mut value = row.value.unwrap();
    assert_eq!(value["status"], "awaiting_acceptance");
    value["reason"] = json!("原工具副作用需要核对");
    value["failure"] = json!({"code":"result_unknown","kind":"unknown","effect":"unknown","message":"原工具副作用需要核对","source_ref":"legacy"});
    e.store
        .commit_changes(&PreparedChangeSet {
            command_id: id(),
            fingerprint: id(),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: key.clone(),
                revision: row.revision,
            }])
            .unwrap(),
            changes: vec![ResourceChange {
                resource: key,
                value,
            }],
            result: Value::Null,
            time: 1,
        })
        .unwrap();
    accept(&e, &root, "one");
    let state = e.store.snapshot().unwrap();
    let step = &state.configuration(&root).unwrap().data["steps"][0];
    assert_eq!(step["status"], "completed");
    assert!(step["failure"].is_null());
    assert_ne!(step["reason"], "原工具副作用需要核对");
}

#[test]
fn a_confirmed_external_auth_failure_reports_the_required_user_action() {
    use devdesk_core::concurrency::*;
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(&e, document());
    let current = runtime(&e, &root);
    let execution = current["runtime"]["steps"][0]["id"].as_str().unwrap();
    let key = ResourceKey::new("workflow_step", json!([root, execution]).to_string());
    let snapshot = e
        .store
        .read_resources(std::slice::from_ref(&key))
        .unwrap()
        .remove(0);
    let mut value = snapshot.value.unwrap();
    let detail = "GitHub 钥匙串需要用户显式授权";
    value["status"] = json!("failed");
    value["failure"] = json!({"code":"authentication_required","message":detail,
        "kind":"technical","effect":"not_applied","source_ref":execution});
    e.store
        .commit_changes(&PreparedChangeSet {
            command_id: id(),
            fingerprint: id(),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: key.clone(),
                revision: snapshot.revision,
            }])
            .unwrap(),
            changes: vec![ResourceChange {
                resource: key,
                value,
            }],
            result: Value::Null,
            time: 1,
        })
        .unwrap();
    let view = e
        .query("workflow.inspect", &json!({"id":root,"view":"summary"}), 4)
        .unwrap();
    let recovery = &view["steps"][0]["recovery"];
    assert_eq!(recovery["status"], "external_blocked");
    assert_eq!(recovery["human_required"], true);
    assert_eq!(recovery["reason"], detail);
    assert!(recovery["operation"].is_null());
}

#[test]
fn workflow_status_includes_the_latest_exact_reconciliation_failure() {
    use devdesk_core::concurrency::*;
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"].as_array_mut().unwrap().truncate(1);
    let root = start(&e, doc);
    let state = e.store.snapshot().unwrap();
    let record = state.configuration(&root).unwrap();
    let execution = record.data["steps"][0]["id"].as_str().unwrap();
    let key = ResourceKey::new("workflow_step", json!([root, execution]).to_string());
    let selected = e
        .store
        .read_resources(std::slice::from_ref(&key))
        .unwrap()
        .remove(0);
    let mut value = selected.value.unwrap();
    value["status"] = json!("needs_reconciliation");
    value["reason"] = json!("git ls-remote 启动前失败。GitHub 凭据检查失败，请升级签名助手。");
    value["failure"] = json!({"code":"credential_helper_upgrade_required","message":value["reason"],"kind":"unknown","effect":"unknown","source_ref":execution});
    let cursor = e.store.event_cursor().unwrap();
    let mut reconciliation = record.clone();
    reconciliation.id = id();
    reconciliation.r#type = "workflow_reconciliation".into();
    reconciliation.definition_id = execution.into();
    reconciliation.revision = 1;
    reconciliation.refs.clear();
    reconciliation.data = json!({"instance_id":root,"execution_id":execution,"status":"unresolved","error":{"code":"git_output_limit","message":"Git diff 输出超过 1 MiB"}});
    reconciliation.content_hash = content_digest(&reconciliation.refs, &reconciliation.data);
    let request = ResourceKey::new("governance", &reconciliation.id);
    e.store
        .commit_changes(&PreparedChangeSet {
            command_id: id(),
            fingerprint: id(),
            read_set: ReadSet::new(vec![
                ResourceVersion {
                    resource: key.clone(),
                    revision: selected.revision,
                },
                ResourceVersion {
                    resource: request.clone(),
                    revision: 0,
                },
            ])
            .unwrap(),
            changes: vec![
                ResourceChange {
                    resource: key,
                    value,
                },
                ResourceChange {
                    resource: request,
                    value: reconciliation.to_storage(),
                },
            ],
            result: Value::Null,
            time: 1,
        })
        .unwrap();
    let view = e
        .query(
            "query.workflow_instance",
            &json!({"id":root,"view":"status"}),
            4,
        )
        .unwrap();
    let latest = &view["runtime"]["steps"][0]["reconciliation"];
    assert_eq!(
        view["runtime"]["steps"][0]["failure_code"],
        "credential_helper_upgrade_required"
    );
    assert_eq!(latest["id"], reconciliation.id);
    assert_eq!(latest["status"], "unresolved");
    assert_eq!(latest["error"]["code"], "git_output_limit");
    assert_eq!(latest["error"]["message"], "Git diff 输出超过 1 MiB");
    let events = e.store.events_after(cursor, 100).unwrap();
    let diagnostic = events
        .iter()
        .filter(|event| event.kind == "workflow.runtime")
        .filter_map(|event| serde_json::from_str::<Value>(&event.detail).ok())
        .flat_map(|event| {
            event["change"]["changes"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .find(|fact| fact["execution"]["execution_id"] == execution)
        .unwrap();
    assert_eq!(
        diagnostic["execution"]["failure_code"],
        "credential_helper_upgrade_required"
    );
    assert_eq!(diagnostic["execution"]["failure_effect"], "unknown");
    assert!(
        diagnostic["execution"]["reason"]
            .as_str()
            .unwrap()
            .contains("升级签名助手")
    );
}

#[test]
fn delegated_progress_racing_with_rule_facts_is_retryable_and_completes_once() {
    use devdesk_core::concurrency::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Commit real automatic progress precisely between the instance snapshot
    // and its rule-fact read. No Human command or external effect runs here.
    struct ProgressRace {
        inner: Arc<dyn ProjectStore>,
        writer: Engine,
        key: ResourceKey,
        reads: AtomicUsize,
    }
    impl ResourceCommitStore for ProgressRace {
        fn root(&self) -> String {
            self.inner.root()
        }
        fn project_id(&self) -> Option<String> {
            self.inner.project_id()
        }
        fn snapshot(&self) -> Result<ProjectState> {
            panic!("a scheduling stage must use bounded resource reads")
        }
        fn read_resources(&self, keys: &[ResourceKey]) -> Result<Vec<ResourceSnapshot>> {
            if keys == std::slice::from_ref(&self.key)
                && self.reads.fetch_add(1, Ordering::SeqCst) == 1
            {
                self.writer
                    .run_scheduling_stage(SchedulingStage::Segments, 0, &|| false)?;
            }
            self.inner.read_resources(keys)
        }
    }
    impl CatalogStore for ProgressRace {
        fn configuration_snapshot(&self) -> Result<Arc<ConfigurationCatalogSnapshot>> {
            self.inner.configuration_snapshot()
        }
        fn restore_runtime_record(&self, value: &Value) -> Result<Value> {
            self.inner.restore_runtime_record(value)
        }
        fn encode_runtime_value(&self, value: &Value) -> Result<Value> {
            self.inner.encode_runtime_value(value)
        }
    }
    impl EntityStore for ProgressRace {}
    impl WorkflowReadStore for ProgressRace {}
    impl RuntimeQueueStore for ProgressRace {
        fn runtime_record_page_at(
            &self,
            kind: &str,
            status: &str,
            after: Option<&str>,
            clock: &ExecutionClockAnchor,
        ) -> Result<devdesk_core::tool_calls::ToolCallPage> {
            self.inner
                .runtime_record_page_at(kind, status, after, clock)
        }
    }
    impl ExtensionStateStore for ProgressRace {}

    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let mut doc = document();
    doc["steps"].as_array_mut().unwrap().truncate(1);
    let root = start(&e, doc);
    let grant = cmd(
        &e,
        "workflow.segment.dispatch",
        Some(&root),
        json!({"steps":["one"],"reason":"自动推进单个控制节点"}),
    )
    .unwrap();
    let execution = runtime(&e, &root)["runtime"]["steps"][0]["id"].clone();
    let inner = e.store.clone();
    let writer = Engine::new(
        inner.clone(),
        Arc::new(FileArtifacts::new(directory.path().into())),
        runtime::adapters(),
    );
    e.store = Arc::new(ProgressRace {
        inner: inner.clone(),
        writer,
        key: ResourceKey::new("workflow_step", json!([root, execution]).to_string()),
        reads: AtomicUsize::new(0),
    });
    let error = e
        .run_scheduling_stage(SchedulingStage::Segments, 0, &|| false)
        .unwrap_err();
    assert!(error.retryable_conflict(), "{error:?}");
    let details = &error.context[0].details;
    assert_eq!(details["workflow_instance_id"], root);
    assert_eq!(details["referenced_execution_id"], execution);
    assert_eq!(details["changed_fields"]["status"]["expected"], "queued");
    assert_eq!(
        details["changed_fields"]["status"]["actual"],
        "awaiting_acceptance"
    );
    assert_eq!(
        inner
            .snapshot()
            .unwrap()
            .configuration(grant["id"].as_str().unwrap())
            .unwrap()
            .data["status"],
        "active"
    );

    // The next scheduling attempt rereads current facts. It keeps the same
    // grant and execution and does not repeat the already committed dispatch.
    e.store = inner;
    for _ in 0..4 {
        e.run_scheduling_stage(SchedulingStage::Segments, 0, &|| false)
            .unwrap();
    }
    let state = e.store.snapshot().unwrap();
    let instance = state.configuration(&root).unwrap();
    assert_eq!(instance.data["steps"][0]["id"], execution);
    assert_eq!(instance.data["steps"][0]["status"], "completed");
    assert_eq!(
        state
            .configuration(grant["id"].as_str().unwrap())
            .unwrap()
            .data["status"],
        "completed"
    );
    for kind in ["workflow.step.dispatch", "workflow.step.accept"] {
        assert_eq!(
            state
                .events
                .iter()
                .filter(|event| event.kind == kind && event.target == root)
                .count(),
            1,
            "automatic recovery must not duplicate {kind}"
        );
    }
}

#[test]
fn delegated_human_execution_waits_for_an_exact_signature_across_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    doc["steps"].as_array_mut().unwrap().push(
        json!({"key":"unrelated","name":"独立节点","stage":"work","executor":{"type":"control"}}),
    );
    let root = start(&e, doc);
    assert!(
        cmd(
            &e,
            "workflow.segment.dispatch",
            Some(&root),
            json!({"steps":["one","two"],"reason":"未显式允许 Human 执行"})
        )
        .is_err()
    );
    let grant = cmd(&e, "workflow.segment.dispatch", Some(&root), json!({"steps":["one","two","unrelated"],"include_human":true,"reason":"执行人审节点，但不授予签署权"})).unwrap();
    for _ in 0..12 {
        e.tick(1).unwrap();
    }
    let view = runtime(&e, &root);
    assert_eq!(
        view["runtime"]["steps"][0]["status"],
        "waiting_confirmation"
    );
    assert_eq!(view["runtime"]["steps"][1]["status"], "queued");
    assert_eq!(view["runtime"]["steps"][2]["status"], "completed");
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state
            .configuration(grant["id"].as_str().unwrap())
            .unwrap()
            .data["status"],
        "active"
    );
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_confirmation")
    );
    let mut arguments = json!({"step":"one","execution_id":view["runtime"]["steps"][0]["id"],"input_digest":view["runtime"]["steps"][0]["input_digest"],"outputs":view["runtime"]["steps"][0]["outputs"],"accept_result":false});
    let signed_outputs = arguments["outputs"].clone();
    arguments["outputs"] = json!({"forged":"output"});
    assert!(cmd(&e, "workflow.step.confirm", Some(&root), arguments.clone()).is_err());
    drop(e);
    let e = engine(directory.path());
    for _ in 0..3 {
        e.tick(1).unwrap();
    }
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][1]["status"],
        "queued"
    );
    arguments["outputs"] = signed_outputs;
    cmd(&e, "workflow.step.confirm", Some(&root), arguments).unwrap();
    for _ in 0..12 {
        e.tick(1).unwrap();
    }
    let view = runtime(&e, &root);
    assert!(
        view["runtime"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["status"] == "completed")
    );
    assert_ne!(
        view["runtime"]["status"], "completed",
        "A finite step grant never completes its root"
    );
    let state = e.store.snapshot().unwrap();
    let confirmation = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_confirmation")
        .unwrap();
    assert_eq!(confirmation.data["actor"]["kind"], "human");
    assert_eq!(
        state
            .configuration(grant["id"].as_str().unwrap())
            .unwrap()
            .data["status"],
        "completed"
    );
}

#[test]
fn a_waiting_human_grant_cannot_resume_after_driver_revocation() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    let root = start(&e, doc);
    let grant = cmd(
        &e,
        "workflow.segment.dispatch",
        Some(&root),
        json!({"steps":["one","two"],"include_human":true,"reason":"显式执行授权"}),
    )
    .unwrap();
    for _ in 0..5 {
        e.tick(1).unwrap();
    }
    let view = runtime(&e, &root);
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"manual"}),
    )
    .unwrap();
    let s = &view["runtime"]["steps"][0];
    cmd(&e,"workflow.step.confirm",Some(&root),json!({"step":"one","execution_id":s["id"],"input_digest":s["input_digest"],"outputs":s["outputs"],"accept_result":false})).unwrap();
    for _ in 0..5 {
        e.tick(1).unwrap();
    }
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][1]["status"],
        "queued"
    );
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(grant["id"].as_str().unwrap())
            .unwrap()
            .data["status"],
        "stopped"
    );
}

#[test]
fn a_delegated_human_review_stops_when_completion_is_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    doc["steps"][0]["completion"] = json!({"op":"equals","source":{"step":"$input","port":"assessment","pointer":"/approve"},"value":true});
    doc["inputs"] =
        json!({"assessment":{"delivery_ref":"fixture-delivery-object:1","required":false}});
    let root = start(&e, doc);
    let grant = cmd(
        &e,
        "workflow.segment.dispatch",
        Some(&root),
        json!({"steps":["one","two"],"include_human":true,"reason":"失败条件不能因人审委托而绕过"}),
    )
    .unwrap();
    for _ in 0..5 {
        e.tick(1).unwrap();
    }
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][1]["status"],
        "queued"
    );
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state
            .configuration(grant["id"].as_str().unwrap())
            .unwrap()
            .data["status"],
        "stopped"
    );
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_confirmation")
    );
}

#[test]
fn native_summary_preserves_readiness_without_repeating_full_contracts() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"][0]["executor"] =
        json!({"type":"agent","role_ref":"software-development.role-developer:2"});
    let instructions = "exact contract details ".repeat(1000);
    doc["steps"][0]["task_instructions"] = json!(instructions);
    let root = start(&e, doc);
    let full = runtime(&e, &root);
    let brief = e
        .query("workflow.inspect", &json!({"id":root,"view":"summary"}), 4)
        .unwrap();
    assert_eq!(brief["allowed_actions"], full["allowed_actions"]);
    assert_eq!(brief["human_gates"], full["human_gates"]);
    assert_eq!(brief["record"], full["record"]);
    assert_eq!(
        brief["runtime"]["active_plan_revision_id"],
        full["runtime"]["active_plan_revision_id"]
    );
    assert!(!brief.to_string().contains("exact contract details"));
    assert!(brief.to_string().len() * 2 < full.to_string().len());
    assert_eq!(brief["page"]["document_complete"], false);
    for (actual, expected) in brief["steps"]
        .as_array()
        .unwrap()
        .iter()
        .zip(full["steps"].as_array().unwrap())
    {
        for key in [
            "actions",
            "step_revision",
            "completion_satisfied",
            "human_satisfied",
        ] {
            assert_eq!(actual[key], expected[key]);
        }
        for key in ["id", "input_digest", "outputs", "plan_revision_id"] {
            assert_eq!(actual["execution"][key], expected["execution"][key]);
        }
        assert!(actual["execution"].get("inputs").is_none());
    }
    let contract=e.query("workflow.execution.inspect",&json!({"id":root,"execution_id":full["steps"][0]["execution"]["id"],"part":"contract","max_bytes":65536}),4).unwrap();
    assert!(contract.to_string().contains("exact contract details"));
    assert_eq!(
        runtime(&e, &root),
        full,
        "Summary reads cannot change authoritative facts"
    );
}

#[test]
fn delegated_segment_stops_on_a_rejected_condition_and_keeps_the_report() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"][0]["completion"] = json!({"op":"equals","source":{"step":"$input","port":"assessment","pointer":"/approve"},"value":true});
    doc["inputs"] =
        json!({"assessment":{"delivery_ref":"fixture-delivery-object:1","required":false}});
    let root = start(&e, doc);
    cmd(
        &e,
        "workflow.segment.dispatch",
        Some(&root),
        json!({"steps":["one","two"],"reason":"只委托当前两个节点"}),
    )
    .unwrap();
    for _ in 0..5 {
        e.tick(1).unwrap();
    }
    let view = runtime(&e, &root);
    assert_eq!(view["runtime"]["steps"][0]["status"], "awaiting_acceptance");
    assert_eq!(view["runtime"]["steps"][1]["status"], "queued");
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_segment"
                && r.data["status"] == "stopped"
                && r.data["reason"].as_str().unwrap_or("").contains("完成条件"))
    );
}

#[test]
fn a_parent_does_not_spend_execution_budget_while_children_wait_for_controller_commands() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"子任务预算","document":document()}),
    )
    .unwrap();
    let child = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"父流程"}],"steps":[{"key":"call","name":"显式子调用","stage":"work","executor":{"type":"workflow","workflow_ref":child["id"]}}]}),
    );
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"call"}),
    )
    .unwrap();
    e.evaluate_workflows().unwrap();
    assert!(runtime(&e, &root)["runtime"]["steps"][0]["budget_wait_started"].is_number());
    let state = e.store.snapshot().unwrap();
    let invocation = state
        .governance
        .iter()
        .find(|r| {
            r.r#type == "workflow_instance" && r.id != root && r.data["root_instance_id"] == root
        })
        .unwrap();
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&invocation.id),
        json!({"step":"one"}),
    )
    .unwrap();
    e.evaluate_workflows().unwrap();
    assert_eq!(
        runtime(&e, &invocation.id)["runtime"]["steps"][0]["status"],
        "awaiting_acceptance"
    );
    assert!(runtime(&e, &root)["runtime"]["steps"][0]["budget_wait_started"].is_number());
}

#[test]
fn a_waiting_parent_reads_a_large_step_of_its_child_once_per_visit() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut large = document();
    large["steps"][0]["inputs"] =
        json!({"diff":{"type":"constant","value":"x".repeat(256 * 1024)}});
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"改动很大的子任务","document":large}),
    )
    .unwrap();
    let child = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"父流程"}],"steps":[{"key":"call","name":"显式子调用","stage":"work","executor":{"type":"workflow","workflow_ref":child["id"]}}]}),
    );
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"call"}),
    )
    .unwrap();
    let state = e.store.snapshot().unwrap();
    let invocation = state
        .governance
        .iter()
        .find(|r| {
            r.r#type == "workflow_instance" && r.id != root && r.data["root_instance_id"] == root
        })
        .unwrap();
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&invocation.id),
        json!({"step":"one"}),
    )
    .unwrap();
    e.evaluate_workflows().unwrap();
    let trace = devdesk_adapters::performance::Trace::start();
    for _ in 0..4 {
        e.evaluate_workflows().unwrap();
    }
    let report = trace.finish();
    let calls = |name: &str| report["spans"][name]["calls"].as_u64().unwrap_or(0);
    let visits = calls("runtime.observation.visit");
    let reads = calls("payload.verify");
    // The first evaluation already checked the body; these visits find it in memory.
    assert!(visits > 0 && reads == 0, "visits={visits} reads={reads}");
}

#[test]
fn extending_an_invocation_timeout_keeps_its_children_and_original_execution_contract() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"预算后继","document":document()}),
    )
    .unwrap();
    let child = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"父流程"}],"steps":[{"key":"call","name":"持续子调用","stage":"work","executor":{"type":"workflow","workflow_ref":child["id"]},"budget":{"max_turns":4,"timeout_seconds":60,"retry_limit":1}}]}),
    );
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"call"}),
    )
    .unwrap();
    let before = runtime(&e, &root);
    let execution = before["runtime"]["steps"][0].clone();
    let state = e.store.snapshot().unwrap();
    let invocation = state
        .governance
        .iter()
        .find(|r| {
            r.r#type == "workflow_instance" && r.data["parent_execution_id"] == execution["id"]
        })
        .unwrap();
    let original_child = runtime(&e, &invocation.id);
    let mut step = before["runtime"]["plan"]["document"]["steps"][0].clone();
    step["budget"]["timeout_seconds"] = json!(7200);
    let change = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"授权延长整个子调用，业务合同和输入不变","operations":[{"type":"upsert_step","step":step}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":change}),
            1,
        )
        .unwrap();
    assert_eq!(preview["budget_updates"], json!(["call"]));
    assert_eq!(preview["affected"], json!([]));
    cmd(
        &e,
        "workflow.change.apply",
        Some(&root),
        json!({"changeset":change,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    let after = runtime(&e, &root);
    assert_eq!(after["runtime"]["steps"][0], execution);
    assert_eq!(
        runtime(&e, &invocation.id)["runtime"],
        original_child["runtime"]
    );
    assert_eq!(
        after["runtime"]["plan"]["document"]["steps"][0]["budget"]["timeout_seconds"],
        7200
    );
    let frozen = e
        .query(
            "workflow.execution.inspect",
            &json!({"id":root,"execution_id":execution["id"],"part":"contract"}),
            1,
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(frozen["value_chunk"].as_str().unwrap()).unwrap()["budget"]["timeout_seconds"],
        60
    );
}

#[test]
fn a_waiver_keeps_the_rejected_value_and_the_human_signature_separate() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"][0]["inputs"] =
        json!({"assessment":{"type":"constant","value":{"approve":false,"reason":"未解决的风险"}}});
    doc["steps"][0]["completion"] =
        json!({"op":"equals","source":{"step":"one","port":"unused"},"value":true});
    // The input is read via $input so the rejected fact has no invented delivery producer.
    doc["inputs"] =
        json!({"assessment":{"delivery_ref":"fixture-delivery-object:1","required":false}});
    doc["steps"][0]["completion"] =
        json!({"op":"exists","source":{"step":"$input","port":"assessment"}});
    let root = start(&e, doc);
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    let before = runtime(&e, &root);
    let execution = before["runtime"]["steps"][0].clone();
    assert!(cmd(&e,"workflow.step.accept",Some(&root),json!({"step":"one","execution_id":execution["id"],"input_digest":execution["input_digest"],"outputs":execution["outputs"]})).is_err());
    let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"用户接受尚未解决的风险","operations":[{"type":"waive","node_id":execution["node_id"],"requirement":"completion"}]});
    let preview = e
        .query(
            "workflow.change.preview",
            &json!({"id":root,"changeset":changes}),
            4,
        )
        .unwrap();
    cmd(
        &e,
        "workflow.change.apply",
        Some(&root),
        json!({"changeset":changes,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    accept(&e, &root, "one");
    let after = runtime(&e, &root);
    assert_eq!(
        after["runtime"]["steps"][0]["inputs"]["assessment"]["approve"],
        false
    );
    assert_eq!(after["runtime"]["steps"][0]["id"], execution["id"]);
    let state = e.store.snapshot().unwrap();
    assert!(
        state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_waiver" && r.data["requirement"] == "completion")
    );
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_confirmation" || r.r#type == "workflow_human_decision")
    );
}

#[test]
fn output_reads_are_root_scoped_and_large_unicode_materials_are_chunked() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let material_type = cmd(&e,"delivery_type.create",None,json!({"name":"fixture markdown","spec_refs":["fixture-spec:1"],"data":{"format":"markdown"}})).unwrap();
    let root = start(&e, document());
    let value = "材料🙂".repeat(2000);
    let material = cmd(
        &e,
        "workflow.materials.import",
        Some(&root),
        json!({"delivery_ref":material_type["id"],"value":value,"source":"用户长文档"}),
    )
    .unwrap();
    let facts: Vec<Value> = e
        .store
        .snapshot()
        .unwrap()
        .events
        .iter()
        .filter(|event| event.kind == "workflow.runtime")
        .filter_map(|event| serde_json::from_str::<Value>(&event.detail).ok())
        .filter(|fact| fact["change"]["kind"] == "material.available")
        .collect();
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0]["root_instance_id"], root);
    assert_eq!(facts[0]["change"]["output_id"], material["id"]);
    assert_eq!(facts[0]["change"]["read_tool"], "workflow.outputs.read");
    assert_eq!(facts[0]["change"]["delivery_ref"], material_type["id"]);
    assert!(facts[0]["change"].get("value").is_none());
    let mut offset = 0;
    let mut combined = String::new();
    loop {
        let page = e
            .query(
                "workflow.outputs.read",
                &json!({"id":root,"ids":[material["id"]],"offset":offset,"max_bytes":4096}),
                4,
            )
            .unwrap();
        let output = &page["outputs"][0];
        combined.push_str(output["value_chunk"].as_str().unwrap());
        if let Some(next) = output["next_offset"].as_u64() {
            offset = next;
        } else {
            break;
        }
    }
    assert_eq!(
        serde_json::from_str::<Value>(&combined).unwrap(),
        json!(value)
    );
    e.store
        .seed_fixture_state(None, &mut |s| {
            let mut foreign = s.configuration(material["id"].as_str().unwrap())?.clone();
            foreign.id = id();
            foreign.data["root_instance_id"] = json!("another-root");
            foreign.content_hash = content_digest(&foreign.refs, &foreign.data);
            s.governance.push(foreign);
            Ok(Value::Null)
        })
        .unwrap();
    let foreign = e
        .store
        .snapshot()
        .unwrap()
        .governance
        .iter()
        .find(|r| r.r#type == "typed_material" && r.data["root_instance_id"] == "another-root")
        .unwrap()
        .id
        .clone();
    assert!(
        e.query(
            "workflow.outputs.read",
            &json!({"id":root,"ids":[foreign]}),
            4
        )
        .is_err()
    );
}

#[test]
fn takeover_fences_a_late_native_command_without_advancing_the_next_node() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let harness = Arc::new(NativeManager::default());
    e.harness = harness;
    let root = start(&e, document());
    let controller=cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap()["id"].as_str().unwrap().to_owned();
    for _ in 0..8 {
        drive_manager(&e);
        if e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "controller_tool_call" && r.data["status"] == "succeeded")
        {
            break;
        }
    }
    let before = runtime(&e, &root);
    let state = e.store.snapshot().unwrap();
    let mut late = state
        .governance
        .iter()
        .find(|r| r.r#type == "controller_tool_call" && r.data["status"] == "succeeded")
        .unwrap()
        .clone();
    cmd(&e, "orchestration.takeover", Some(&controller), json!({})).unwrap();
    late.id = id();
    late.data["status"] = json!("prepared");
    late.data["arguments"]["step"] = json!("two");
    late.content_hash = content_digest(&late.refs, &late.data);
    let late_id = late.id.clone();
    e.store
        .seed_fixture_state(None, &mut |s| {
            s.governance.push(late.clone());
            Ok(Value::Null)
        })
        .unwrap();
    e.drive_controllers().unwrap();
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state.configuration(&late_id).unwrap().data["status"],
        "failed"
    );
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"],
        before["runtime"]["steps"]
    );
    assert_eq!(
        state.configuration(&controller).unwrap().data["status"],
        "paused"
    );
}

#[test]
fn a_large_plan_is_inspected_in_explicit_bounded_pages() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    doc["steps"]=json!((0..75).map(|i|json!({"key":format!("node_{i}"),"name":format!("材料节点 {i}"),"stage":"work","executor":{"type":"control"}})).collect::<Vec<_>>());
    let root = start(&e, doc);
    let before = configuration_hash(&e.store.snapshot().unwrap());
    let mut ids = std::collections::BTreeSet::new();
    let mut offset = 0;
    loop {
        let page = e
            .query(
                "workflow.inspect",
                &json!({"id":root,"offset":offset,"limit":16}),
                1,
            )
            .unwrap();
        assert!(page["runtime"]["steps"].as_array().unwrap().len() <= 16);
        let keys: Vec<_> = page["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["step"].clone())
            .collect();
        assert_eq!(
            keys,
            page["runtime"]["plan"]["document"]["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["key"].clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(page["page"]["total"], 75);
        for step in page["steps"].as_array().unwrap() {
            ids.insert(step["node_id"].as_str().unwrap().to_owned());
        }
        if let Some(next) = page["page"]["next_offset"].as_u64() {
            offset = next;
        } else {
            break;
        }
    }
    assert_eq!(ids.len(), 75);
    assert_eq!(before, configuration_hash(&e.store.snapshot().unwrap()));
    assert!(e.store.snapshot().unwrap().turns.is_empty());
}

#[test]
fn changes_before_send_admission_are_coalesced_into_one_pending_wakeup() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(NativeManager::default());
    let root = start(&e, document());
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    for _ in 0..3 {
        drive_manager_with_send(&e, false);
    }
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    for _ in 0..3 {
        e.drive_controllers().unwrap();
    }
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_intent"
                && r.data["method"] == "conversation.send"
                && r.data["status"] == "prepared")
            .count(),
        1
    );
    assert_eq!(state.orchestration_wakeups.len(), 1);
    assert!(state.turns.is_empty());
}

#[test]
fn manager_notices_show_original_human_feedback_after_consumption_and_restart() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(&e, document());
    let opened = cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    let controller = opened["id"].as_str().unwrap();
    let notify = |controller: &str, instance: &str, title: &str, execution: Option<&str>| {
        let notice_id = id();
        e.store
            .seed_fixture_state(None, &mut |state| {
                let mut notice = state.configuration(controller)?.clone();
                notice.id = notice_id.clone();
                notice.r#type = "controller_interaction".into();
                notice.definition_id = controller.into();
                notice.name = title.into();
                let evidence = execution.map(|execution| json!({"instance_id":instance,"execution_id":execution})).into_iter().collect::<Vec<_>>();
                notice.data = json!({"instance_id":instance,"plan_revision_id":state.configuration(instance)?.data["active_plan_revision_id"],"interaction":{"title":title,"materials":[],"evidence":evidence}});
                notice.immutable = true;
                notice.content_hash = content_digest(&notice.refs, &notice.data);
                state.governance.push(notice);
                Ok(Value::Null)
            })
            .unwrap();
        notice_id
    };
    cmd(
        &e,
        "orchestration.input",
        Some(controller),
        json!({"input":"请求之前的指令"}),
    )
    .unwrap();
    let first = notify(controller, &root, "请明确测试范围", None);
    let original = "选择 B：包含最小实际断言。\n保留 **原始格式** 和 <页面> 文字。";
    cmd(
        &e,
        "orchestration.input",
        Some(controller),
        json!({"input":original}),
    )
    .unwrap();
    cmd(
        &e,
        "orchestration.input",
        Some(controller),
        json!({"input":"补充：验证欢迎文字"}),
    )
    .unwrap();
    let second = notify(controller, &root, "请明确页面文案", None);
    cmd(
        &e,
        "orchestration.input",
        Some(controller),
        json!({"input":"页面使用：欢迎使用 DevDesk"}),
    )
    .unwrap();

    let third = notify(
        controller,
        &root,
        "请补充步骤输入",
        Some("supplemental-step"),
    );
    let direct_id = id();
    {
        use devdesk_core::concurrency::*;
        let state = e.store.snapshot().unwrap();
        let task = json!({"source":{"workflow_instance_id":root,"execution_id":"supplemental-step","plan_revision_id":state.configuration(&root).unwrap().data["active_plan_revision_id"]},"agent":{"id":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst")},"inputs":{},"input_sources":{},"supplemental_input":"选择B\n保留七项断言"});
        let mut changes = Vec::new();
        let mut guards = Vec::new();
        for (kind, definition, record_id, data) in [
            (
                "workflow_intent",
                "supplemental-step",
                direct_id.clone(),
                json!({"configured":true,"method":"conversation.send","command":{"payload":{"input":task.to_string()}}}),
            ),
            (
                "workflow_decision",
                root.as_str(),
                id(),
                json!({"operation":"input","execution_id":"supplemental-step","actor":{"kind":"human"}}),
            ),
        ] {
            let mut record = state.configuration(controller).unwrap().clone();
            record.id = record_id;
            record.r#type = kind.into();
            record.definition_id = definition.into();
            record.data = data;
            record.content_hash = content_digest(&record.refs, &record.data);
            record.revision = 1;
            let resource = ResourceKey::new("governance", &record.id);
            let value = record.to_storage();
            guards.push(ResourceVersion {
                resource: resource.clone(),
                revision: 0,
            });
            changes.push(ResourceChange { resource, value });
        }
        e.store
            .commit_changes(&PreparedChangeSet {
                command_id: id(),
                fingerprint: id(),
                read_set: ReadSet::new(guards).unwrap(),
                changes,
                result: Value::Null,
                time: 1,
            })
            .unwrap();
    }

    let foreign_root = start(&e, document());
    let foreign = cmd(&e,"orchestration.open",Some(&foreign_root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    let foreign_controller = foreign["id"].as_str().unwrap();
    notify(foreign_controller, &foreign_root, "其他流程的问题", None);
    cmd(
        &e,
        "orchestration.input",
        Some(foreign_controller),
        json!({"input":"其他流程的反馈"}),
    )
    .unwrap();

    let read = |e: &Engine| {
        e.query("query.orchestration", &json!({"root_instance_id":root}), 1)
            .unwrap()
    };
    let before = read(&e);
    let first_feedback = &before["interactions"][0]["feedback"];
    assert_eq!(before["interactions"][0]["id"], first);
    assert_eq!(first_feedback.as_array().unwrap().len(), 2);
    assert_eq!(first_feedback[0]["input"], original);
    assert_eq!(first_feedback[1]["input"], "补充：验证欢迎文字");
    assert_eq!(before["interactions"][1]["id"], second);
    assert_eq!(
        before["interactions"][1]["feedback"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        before["interactions"][1]["feedback"][0]["input"],
        "页面使用：欢迎使用 DevDesk"
    );
    assert_eq!(before["interactions"][2]["id"], third);
    assert_eq!(
        before["interactions"][2]["feedback"],
        json!([{"id":direct_id,"input":"选择B\n保留七项断言"}])
    );
    e.store
        .seed_fixture_state(None, &mut |state| {
            for input in state
                .governance
                .iter_mut()
                .filter(|row| row.r#type == "controller_input")
            {
                input.data["consumed"] = json!(true);
                input.revision += 1;
                input.content_hash = content_digest(&input.refs, &input.data);
            }
            Ok(Value::Null)
        })
        .unwrap();
    assert_eq!(read(&e)["interactions"], before["interactions"]);
    drop(e);
    let reopened = engine(directory.path());
    assert_eq!(read(&reopened)["interactions"], before["interactions"]);
}

#[test]
fn human_input_follows_the_controller_epoch_across_background_revision_updates() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(NativeManager::default());
    let root = start(&e, document());
    let opened=cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    let controller = opened["id"].as_str().unwrap();
    let original = e
        .store
        .snapshot()
        .unwrap()
        .configuration(controller)
        .unwrap()
        .revision;
    for _ in 0..3 {
        drive_manager_with_send(&e, false);
    }
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(controller)
            .unwrap()
            .revision
            > original
    );
    let conflict = e
        .execute(
            "orchestration.input",
            Command {
                command_id: id(),
                target: Some(controller.into()),
                expected_revision: Some(original),
                payload: json!({"epoch":1,"input":"后台推进不应丢失用户指令"}),
            },
        )
        .unwrap_err();
    assert_eq!(conflict.code, "revision_conflict");
    cmd(
        &e,
        "orchestration.input",
        Some(controller),
        json!({"epoch":1,"input":"后台推进不应丢失用户指令"}),
    )
    .unwrap();
    cmd(
        &e,
        "orchestration.takeover",
        Some(controller),
        json!({"epoch":1}),
    )
    .unwrap();
    assert!(
        cmd(
            &e,
            "orchestration.input",
            Some(controller),
            json!({"epoch":1,"input":"过期输入不得越过人工接管"})
        )
        .is_err()
    );
}

#[test]
fn signing_a_delegation_wakes_an_idle_manager_without_a_registered_watch_once() {
    use devdesk_core::workflow_delegation::{self as ledger, NAMESPACE};
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let harness = Arc::new(NativeManager::default());
    e.harness = harness.clone();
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
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    for _ in 0..20 {
        drive_manager(&e);
    }
    let before = e.store.snapshot().unwrap();
    assert_eq!(before.orchestration_wakeups.len(), 1);
    assert!(
        before
            .turns
            .iter()
            .all(|t| t.status == TurnStatus::Completed)
    );
    let run = runtime(&e, &root);
    let execution = &run["runtime"]["steps"][0]["id"];
    let ticket = "test-handoff";
    let report = json!({"status":"completed","outputs":{"private":"held by the receiver"}});
    let digest = configuration_hash(&report);
    let row = e
        .store
        .extension_state_put(
            NAMESPACE,
            &format!("out:{ticket}"),
            Some(0),
            &json!({"id":ticket,"root":root,"member":root,"execution":execution,
            "plan_revision":run["runtime"]["active_plan_revision_id"],"status":"reported",
            "report":report,"report_digest":digest,"deadline":u64::MAX}),
        )
        .unwrap();
    e.store
        .extension_state_put(
            NAMESPACE,
            &format!("root:{root}"),
            Some(0),
            &json!({"pending":[ticket]}),
        )
        .unwrap();
    let sign = || ledger::review(&e, ticket, row.revision, "test-reviewer", &digest).unwrap();
    let accepted = sign();
    for _ in 0..12 {
        drive_manager(&e);
    }
    assert_eq!(accepted, sign());
    for _ in 0..8 {
        drive_manager(&e);
    }
    let after = e.store.snapshot().unwrap();
    assert_eq!(after.orchestration_wakeups.len(), 2);
    let deliveries = harness.deliveries.lock().unwrap();
    let latest = deliveries.values().next().unwrap();
    assert!(
        latest["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["source"]["change"]
                == json!({"kind":"delegation.accepted","execution_id":execution,
            "delegation_id":ticket,"report_digest":digest}))
    );
    assert!(!latest.to_string().contains("held by the receiver"));
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "waiting_confirmation"
    );
}

#[test]
fn adopting_a_delegation_accepts_same_round_technical_retry_and_rejects_rework_round() {
    use devdesk_core::workflow_delegation::{self as ledger, NAMESPACE};
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(&e, document());
    let run0 = runtime(&e, &root);
    let plan_rev = run0["runtime"]["active_plan_revision_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let e0_id = run0["runtime"]["steps"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Simulate a technical failure on E0 and a same-round technical retry producing E1 (retry_of = Some(E0)).
    e.store
        .seed_fixture_state(None, &mut |state| {
            let row = state.governance.iter_mut().find(|r| r.id == root).unwrap();
            let mut inst: ConfiguredWorkflowInstance =
                serde_json::from_value(row.data.clone()).unwrap();
            let mut old = inst.steps[0].clone();
            old.status = StepExecutionStatus::Failed;
            let e1_id = "retry-exec-1".to_owned();
            let mut next = old.clone();
            next.id = e1_id;
            next.status = StepExecutionStatus::Completed;
            next.retry_of = Some(old.id.clone());
            next.previous_execution_id = Some(old.id.clone());
            inst.steps[0] = next;
            row.data = serde_json::to_value(&inst).unwrap();
            row.revision += 1;
            row.content_hash = content_digest(&row.refs, &row.data);
            let mut hist = row.clone();
            hist.id = format!("workflow-history:{}", old.id);
            hist.r#type = "workflow_execution_history".into();
            hist.definition_id = old.id.clone();
            hist.name = "技术重试历史".into();
            hist.version = 1;
            hist.revision = 1;
            hist.supersedes = None;
            hist.immutable = true;
            hist.refs.clear();
            hist.data = serde_json::to_value(&old).unwrap();
            hist.content_hash = content_digest(&hist.refs, &hist.data);
            state.governance.push(hist);
            Ok(json!({}))
        })
        .unwrap();

    let ticket1 = "ticket-same-round-retry";
    let report = json!({"status":"completed","outputs":{"result":{"ok":true}}});
    let digest = configuration_hash(&report);
    let row1 = e
        .store
        .extension_state_put(
            NAMESPACE,
            &format!("out:{ticket1}"),
            Some(0),
            &json!({
                "id": ticket1, "root": root, "member": root, "execution": e0_id,
                "plan_revision": plan_rev, "status": "reported",
                "report": report, "report_digest": digest, "deadline": u64::MAX
            }),
        )
        .unwrap();
    e.store
        .extension_state_put(
            NAMESPACE,
            &format!("root:{root}"),
            Some(0),
            &json!({"pending": [ticket1]}),
        )
        .unwrap();

    let accepted = ledger::review(&e, ticket1, row1.revision, "test-reviewer", &digest).unwrap();
    assert_eq!(accepted["status"], "accepted");

    // Now simulate a rework to round 2 (retry_of = None) -> adopting a ticket from round 1 MUST be rejected.
    e.store
        .seed_fixture_state(None, &mut |state| {
            let row = state.governance.iter_mut().find(|r| r.id == root).unwrap();
            let mut inst: ConfiguredWorkflowInstance =
                serde_json::from_value(row.data.clone()).unwrap();
            let mut prev = inst.steps[0].clone();
            prev.status = StepExecutionStatus::Completed;
            let mut reworked = prev.clone();
            reworked.id = "rework-exec-2".to_owned();
            reworked.round += 1;
            reworked.retry_of = None;
            reworked.previous_execution_id = Some(prev.id.clone());
            inst.steps[0] = reworked;
            row.data = serde_json::to_value(&inst).unwrap();
            row.revision += 1;
            row.content_hash = content_digest(&row.refs, &row.data);
            let mut hist = row.clone();
            hist.id = format!("workflow-history:{}", prev.id);
            hist.r#type = "workflow_execution_history".into();
            hist.definition_id = prev.id.clone();
            hist.name = "返工历史".into();
            hist.version = 1;
            hist.revision = 1;
            hist.supersedes = None;
            hist.immutable = true;
            hist.refs.clear();
            hist.data = serde_json::to_value(&prev).unwrap();
            hist.content_hash = content_digest(&hist.refs, &hist.data);
            state.governance.push(hist);
            Ok(json!({}))
        })
        .unwrap();

    let ticket2 = "ticket-prior-rework-round";
    let row2 = e
        .store
        .extension_state_put(
            NAMESPACE,
            &format!("out:{ticket2}"),
            Some(0),
            &json!({
                "id": ticket2, "root": root, "member": root, "execution": "retry-exec-1",
                "plan_revision": plan_rev, "status": "reported",
                "report": report, "report_digest": digest, "deadline": u64::MAX
            }),
        )
        .unwrap();
    let root_row = e
        .store
        .extension_state_get(NAMESPACE, &format!("root:{root}"))
        .unwrap()
        .unwrap();
    e.store
        .extension_state_put(
            NAMESPACE,
            &format!("root:{root}"),
            Some(root_row.revision),
            &json!({"pending": [ticket2]}),
        )
        .unwrap();
    let err = ledger::review(&e, ticket2, row2.revision, "test-reviewer", &digest).unwrap_err();
    assert!(
        err.message.contains("原工作已修订或暂停，不能采用"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn signing_an_unchanged_waiting_gate_wakes_the_idle_manager() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(NativeManager::default());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    for n in 0..16 {
        doc["steps"].as_array_mut().unwrap().insert(n, json!({"key":format!("history{n}"),"name":"已完成记录","stage":"work","executor":{"type":"control"}}));
    }
    let root = start(&e, doc);
    for n in 0..16 {
        let key = format!("history{n}");
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":key}),
        )
        .unwrap();
        accept(&e, &root, &key);
    }
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    for _ in 0..20 {
        drive_manager(&e);
    }
    let before = e.store.snapshot().unwrap();
    let count = before.orchestration_wakeups.len();
    assert_eq!(count, 1);
    assert!(
        before
            .turns
            .iter()
            .all(|t| t.status == TurnStatus::Completed)
    );
    let envelope = |state: &ProjectState| -> Value {
        serde_json::from_str(
            state
                .governance
                .iter()
                .rev()
                .find(|r| r.r#type == "workflow_intent" && r.data["method"] == "conversation.send")
                .unwrap()
                .data["command"]["payload"]["input"]
                .as_str()
                .unwrap(),
        )
        .unwrap()
    };
    let initial = envelope(&before);
    let projected = initial["instances"][0]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step"] == "one")
        .unwrap();
    assert_eq!(initial["instances"][0]["step_total"], 18);
    assert_eq!(
        initial["instances"][0]["steps"].as_array().unwrap().len(),
        16
    );
    assert_eq!(projected["human_satisfied"], false);
    assert_eq!(projected["confirmation_status"], "pending");
    let gate = &initial["human_gates"]["items"][0];
    assert_eq!(gate["operation"], "workflow.step.confirm");
    assert_eq!(gate["arguments"]["instance_id"], root);
    assert_eq!(gate["arguments"]["execution_id"], projected["id"]);
    assert_eq!(gate["arguments"]["outputs"], projected["outputs"]);
    assert_eq!(gate["arguments"]["input_digest"], projected["input_digest"]);
    assert!(gate["arguments"]["expected_revision"].as_u64().unwrap() > 0);
    assert_eq!(
        gate["interaction"]["evidence"][0]["execution_id"],
        projected["id"]
    );
    let view = runtime(&e, &root);
    let execution = view["runtime"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["step"] == "one")
        .unwrap();
    cmd(&e,"workflow.step.confirm",Some(&root),json!({"step":"one","input_digest":execution["input_digest"],"outputs":execution["outputs"]})).unwrap();
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][16]["status"],
        "waiting_confirmation"
    );
    drive_manager_with_send(&e, false);
    assert_eq!(
        e.store.snapshot().unwrap().orchestration_wakeups.len(),
        count + 1
    );
    let state = e.store.snapshot().unwrap();
    let updated = envelope(&state);
    assert!(updated["instances"].is_null());
    assert!(updated["instructions"].is_null());
    let confirmation = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_confirmation" && r.definition_id == execution["id"])
        .unwrap();
    assert!(
        updated["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["source"]["change"]["confirmation_ref"] == confirmation.id)
    );
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][16]["status"],
        "waiting_confirmation"
    );
    for _ in 0..30 {
        drive_manager(&e);
        if runtime(&e, &root)["runtime"]["status"] == "completed" {
            break;
        }
    }
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
}

#[test]
fn control_version_fences_commands_while_budget_observations_change_row_revisions() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(&e, document());
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    let view = runtime(&e, &root);
    let revision = view["record"]["revision"].as_u64().unwrap();
    e.store
        .seed_fixture_state(None, &mut |s| {
            let row = s.governance.iter_mut().find(|r| r.id == root).unwrap();
            row.data["steps"][0]["budget_waited_ms"] = json!(1);
            row.revision += 1;
            row.content_hash = content_digest(&row.refs, &row.data);
            Ok(Value::Null)
        })
        .unwrap();
    let payload = json!({"control_version":view["runtime"]["control_version"],"plan_revision_id":view["runtime"]["active_plan_revision_id"]});
    e.execute(
        "workflow.pause",
        Command {
            command_id: id(),
            target: Some(root.clone()),
            expected_revision: Some(revision),
            payload: payload.clone(),
        },
    )
    .unwrap();
    assert!(
        e.execute(
            "workflow.resume",
            Command {
                command_id: id(),
                target: Some(root.clone()),
                expected_revision: Some(revision),
                payload
            }
        )
        .is_err()
    );
    assert_eq!(runtime(&e, &root)["runtime"]["paused"], true);
}

#[test]
fn a_signed_step_rejection_reaches_the_manager_once_with_its_actual_reason() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(NativeManager::default());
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
    cmd(&e, "orchestration.open", Some(&root), json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    let before = runtime(&e, &root);
    let step = &before["runtime"]["steps"][0];
    let task = json!({"instance_id":root,"plan_revision_id":before["runtime"]["active_plan_revision_id"],"step":"one",
        "execution_id":step["id"],"input_digest":step["input_digest"],"outputs":step["outputs"]});
    let pending = cmd(&e, "workflow.decision.request", Some(&root), json!({"operation":"workflow.step.confirm","arguments":task,"reason":"Review the exact result"})).unwrap();
    for _ in 0..16 {
        drive_manager(&e);
    }
    let reason = "The independently authored plan conflicts with the permitted test directory.";
    let target = pending["id"].as_str().unwrap();
    let current = e.store.snapshot().unwrap();
    let command = Command {
        command_id: id(),
        target: Some(target.into()),
        expected_revision: Some(current.configuration(target).unwrap().revision),
        payload: json!({"approved":false,"reason":reason}),
    };
    let project = e.store.project_id();
    let frame = InvocationContext::domain_frame(project.clone(), "fixture-domain".into());
    let operator =
        InvocationContext::operator(project, "fixture-operator".into(), "local_bootstrap");
    assert_eq!(
        e.execute_in_context("workflow.decision.resolve", command.clone(), &frame)
            .unwrap_err()
            .code,
        "permission_denied",
    );
    let signed = e
        .execute_in_context("workflow.decision.resolve", command, &operator)
        .unwrap();
    for _ in 0..16 {
        drive_manager(&e);
    }
    let state = e.store.snapshot().unwrap();
    let decision = state
        .configuration(signed["decision_ref"].as_str().unwrap())
        .unwrap();
    assert_eq!(decision.data["actor"]["kind"], "human");
    assert_eq!(
        decision.data["operator"],
        json!({"subject_id":"fixture-operator","source":"local_bootstrap"})
    );
    let deliveries = state
        .turns
        .iter()
        .filter_map(|turn| serde_json::from_str::<Value>(&turn.input).ok())
        .flat_map(|envelope| {
            envelope["signed_review_feedback"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0]["decision_ref"], signed["decision_ref"]);
    assert_eq!(deliveries[0]["execution_id"], step["id"]);
    assert_eq!(deliveries[0]["reason"], reason);
    assert_eq!(deliveries[0]["approved"], false);
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "waiting_confirmation"
    );
}

#[test]
fn a_pending_human_decision_signs_only_the_exact_current_business_gate() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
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
    let before = runtime(&e, &root);
    let execution = &before["runtime"]["steps"][0];
    let args = json!({"instance_id":root,"plan_revision_id":before["runtime"]["active_plan_revision_id"],"step":"one","execution_id":execution["id"],"input_digest":execution["input_digest"],"outputs":execution["outputs"]});
    let pending=cmd(&e,"workflow.decision.request",Some(&root),json!({"operation":"workflow.step.accept","arguments":args,"reason":"请人类核对当前确切版本"})).unwrap();
    assert!(
        !e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_confirmation")
    );
    cmd(
        &e,
        "workflow.decision.resolve",
        pending["id"].as_str(),
        json!({"approved":true,"reason":"人类核对后批准本版本"}),
    )
    .unwrap();
    let state = e.store.snapshot().unwrap();
    let signed = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_confirmation")
        .unwrap();
    assert_eq!(signed.data["actor"]["kind"], "human");
    assert_eq!(signed.definition_id, execution["id"]);
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "completed"
    );
    let decision = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_human_decision")
        .unwrap();
    let chunk = e
        .query(
            "workflow.inspect",
            &json!({"id":root,"decision_ref":decision.id}),
            1,
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(chunk["value_chunk"].as_str().unwrap()).unwrap()["arguments"],
        args
    );
    assert!(
        cmd(
            &e,
            "workflow.decision.resolve",
            pending["id"].as_str(),
            json!({"approved":true,"reason":"不可重复签署"})
        )
        .is_err()
    );
}

#[test]
fn a_signed_rejection_of_a_passing_review_enters_bounded_producer_rework() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut doc = document();
    // A step beside the review, whose progress no rework touches.
    let mut aside = doc["steps"][0].clone();
    aside["key"] = json!("aside");
    aside["name"] = json!("aside");
    aside.as_object_mut().unwrap().remove("node_id");
    doc["steps"].as_array_mut().unwrap().push(aside);
    for (index, step) in doc["steps"].as_array_mut().unwrap().iter_mut().enumerate() {
        step["executor"] = json!({"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
            "arguments":{"material":{"type":"constant","value":{"approve":index == 1}}}});
        step["outputs"] = json!({"result":{"delivery_ref":"fixture-delivery-object:1"}});
    }
    let approval = json!({"step":"two","port":"result","pointer":"/inputs/material/approve"});
    doc["steps"][1]["completion"] = json!({"op":"equals","source":approval,"value":true});
    doc["steps"][1]["confirmation"] = json!("human");
    doc["review_policies"] = json!({"review":{"review_step":"two","rework_policy":"repair",
        "rejected_when":{"op":"equals","source":approval,"value":false},"allow_human_approval":true}});
    doc["rework_policies"] =
        json!({"repair":{"entry_step":"one","max_reworks":1,"allowed_targets":["producer_step"]}});
    let root = start(&e, doc);
    let run = |key: &str| {
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":key}),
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
        let result = e.enqueue_prepared_platform_tool(&command, prepared.request(), &prepared);
        e.observe_workflow_intent(&intent, &result).unwrap();
        result.unwrap();
        e.drive_platform_tools().unwrap();
        e.evaluate_workflows().unwrap();
    };
    run("one");
    accept(&e, &root, "one");
    run("two");
    cmd(&e, "orchestration.open", Some(&root), json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    let current = runtime(&e, &root);
    let producer = &current["runtime"]["steps"][0];
    let review = &current["runtime"]["steps"][1];
    let plan = &current["runtime"]["active_plan_revision_id"];
    assert_eq!(current["steps"][1]["completion_satisfied"], true);
    let args = json!({"instance_id":root,"plan_revision_id":plan,"step":"two",
        "execution_id":review["id"],"input_digest":review["input_digest"],"outputs":review["outputs"]});
    let selection = json!({"policy":"repair","target":"producer_step","review_instance_id":root,
        "review_execution_id":review["id"],"report_output_id":review["outputs"]["result"],
        "producer_output_id":producer["outputs"]["result"],"assessment":"The approved scope needs revision",
        "acceptance_requirements":"Deliver one independently testable task"});
    let params = json!({"instance_id":root,"plan_revision_id":plan,"rework":selection});
    assert!(e.query("workflow.rework.preview", &params, 4).is_err());
    let pending = cmd(
        &e,
        "workflow.decision.request",
        Some(&root),
        json!({
        "operation":"workflow.step.confirm","arguments":args,"reason":"Review the exact result"}),
    )
    .unwrap();
    let signed = cmd(&e, "workflow.decision.resolve", pending["id"].as_str(),
        json!({"approved":false,"reason":"The deliverable needs a single independent test boundary"})).unwrap();
    let readiness = runtime(&e, &root);
    assert_eq!(
        readiness["steps"][1]["actions"]["accept"]["code"],
        "review_rework_required"
    );
    let recovery = &readiness["steps"][1]["recovery"];
    assert_eq!(recovery["kind"], "review_rework");
    assert_eq!(recovery["human_decision_ref"], signed["decision_ref"]);
    assert_eq!(recovery["human_required"], false);
    assert!(cmd(&e, "workflow.step.confirm", Some(&root), args).is_err());
    let preview = e.query("workflow.rework.preview", &params, 4).unwrap();
    assert_eq!(preview["human_decision_ref"], signed["decision_ref"]);
    // A person signs the rework, and another step goes on before it is submitted.
    let mut rework = preview["next"]["arguments"].clone();
    rework["reason"] = json!("Revise the exact rejected deliverable");
    let ask = |arguments: &Value| {
        cmd(
            &e,
            "workflow.decision.request",
            Some(&root),
            json!({"operation":"workflow.step.rework","arguments":arguments,"reason":"Approve this rework"}),
        )
    };
    let mut outdated = rework.clone();
    outdated["preview_hash"] = json!("0");
    let error = ask(&outdated).unwrap_err();
    assert!(error.message.contains("preview_hash"), "{error:?}");
    let pending = ask(&rework).unwrap();
    let approved = cmd(
        &e,
        "workflow.decision.resolve",
        pending["id"].as_str(),
        json!({"approved":true,"reason":"Yes"}),
    )
    .unwrap();
    run("aside");
    let error = cmd(&e, "workflow.step.rework", Some(&root), rework.clone()).unwrap_err();
    assert!(error.message.contains("返工预演已过期"), "{error:?}");
    rework["decision_ref"] = approved["decision_ref"].clone();
    cmd(&e, "workflow.step.rework", Some(&root), rework).unwrap();
    let revised = runtime(&e, &root);
    assert_ne!(revised["runtime"]["steps"][0]["id"], producer["id"]);
    assert_ne!(revised["runtime"]["steps"][1]["id"], review["id"]);
    assert_eq!(revised["rework_budgets"][0]["remaining"], 0);
}

fn pending_business_gate(e: &Engine, root: &str) -> Value {
    let current = runtime(e, root);
    let execution = &current["runtime"]["steps"][0];
    cmd(e, "workflow.decision.request", Some(root), json!({
        "operation":"workflow.step.accept", "reason":"请核对当前PRD",
        "arguments":{"instance_id":root,"plan_revision_id":current["runtime"]["active_plan_revision_id"],"step":"one","execution_id":execution["id"],"input_digest":execution["input_digest"],"outputs":execution["outputs"]},
        "interaction":{"title":"确认PRD","background":"当前需求已整理","requested_action":"确认当前版本","completed_work":"已产生当前结果","review_summary":"当前检查通过","materials":[],"evidence":[{"label":"当前执行","purpose":"核对执行结果","instance_id":root,"execution_id":execution["id"]}]}
    })).unwrap()
}

#[test]
fn manager_chat_cannot_sign_required_decisions_even_with_exact_observed_gate() {
    for kind in ["requirements", "acceptance", "release"] {
        let directory = tempfile::tempdir().unwrap();
        let e = engine(directory.path());
        let mut doc = document();
        doc["steps"][0]["confirmation"] = json!("human");
        doc["steps"][0]["tags"] = json!([format!("required-decision:{kind}")]);
        let root = start(&e, doc);
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":"one"}),
        )
        .unwrap();
        let opened = cmd(
            &e,
            "orchestration.open",
            Some(&root),
            json!({
                "role_ref":"software-development.role-team-manager:2",
                "agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),
                "policy":WorkflowControlPolicy::default()
            }),
        )
        .unwrap();
        let pending = pending_business_gate(&e, &root);
        let rejected = cmd(
            &e,
            "orchestration.input",
            opened["id"].as_str(),
            json!({
                "epoch":1, "input":"确认PRD，继续执行后续步骤",
                "approval_context":[{"id":pending["id"],"revision":1}]
            }),
        )
        .unwrap_err();
        assert!(rejected.message.contains("聊天内容不能替代人工签署"));
        assert_eq!(
            runtime(&e, &root)["runtime"]["steps"][0]["status"],
            "waiting_confirmation"
        );
        assert!(
            !e.store
                .snapshot()
                .unwrap()
                .governance
                .iter()
                .any(|r| r.r#type == "workflow_confirmation")
        );
    }
}

#[test]
fn manager_chat_signs_only_one_observed_gate_and_never_conditional_or_stale_approval() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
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
    let opened = cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    let controller = opened["id"].as_str().unwrap();
    let pending = pending_business_gate(&e, &root);
    let context = json!([{"id":pending["id"],"revision":1}]);
    for input in [
        "不要确认PRD",
        "确认PRD前先修改标题",
        "确认PRD，如果测试通过",
        "如果通过就批准",
        "确认是否符合要求",
        "确认PRD，但先不要继续",
    ] {
        cmd(
            &e,
            "orchestration.input",
            Some(controller),
            json!({"epoch":1,"input":input,"approval_context":context}),
        )
        .unwrap();
        assert_eq!(
            runtime(&e, &root)["runtime"]["steps"][0]["status"],
            "waiting_confirmation",
            "{input}"
        );
    }
    assert!(cmd(&e,"orchestration.input",Some(controller),json!({"epoch":1,"input":"确认PRD","approval_context":[{"id":pending["id"],"revision":99}]})).is_err());
    cmd(
        &e,
        "orchestration.input",
        Some(controller),
        json!({"epoch":1,"input":"确认PRD"}),
    )
    .unwrap();
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "waiting_confirmation"
    );
    let approved = cmd(
        &e,
        "orchestration.input",
        Some(controller),
        json!({"epoch":1,"input":"确认PRD，继续执行后续步骤","approval_context":context}),
    )
    .unwrap();
    assert_eq!(approved["approval"]["status"], "approved");
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "completed"
    );
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_confirmation" && r.data["actor"]["kind"] == "human")
    );
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"two"}),
    )
    .unwrap();
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][1]["status"],
        "awaiting_acceptance"
    );
}

#[test]
fn native_decision_read_preserves_signed_feedback_for_pending_and_human_references() {
    for approved in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let e = engine(directory.path());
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
        let pending = pending_business_gate(&e, &root);
        let reason = "请补充可核对的审核来源；业务标准不变。\n保留人类原始意见，不得以摘要替代。";
        cmd(
            &e,
            "workflow.decision.resolve",
            pending["id"].as_str(),
            json!({"approved":approved,"reason":reason}),
        )
        .unwrap();
        let state = e.store.snapshot().unwrap();
        let pending = state
            .configuration(pending["id"].as_str().unwrap())
            .unwrap();
        let human = state
            .configuration(pending.data["decision_ref"].as_str().unwrap())
            .unwrap();
        for reference in [&pending.id, &human.id] {
            let view = e
                .query(
                    "workflow.inspect",
                    &json!({"id":root,"decision_ref":reference}),
                    1,
                )
                .unwrap();
            assert_eq!(view["approved"], approved);
            assert_eq!(view["reason"], reason);
            assert_eq!(view["actor"]["kind"], "human");
            assert_eq!(view["human_decision_ref"], human.id);
            assert_eq!(view["request_ref"], pending.id);
            if reference == &human.id {
                let body: Value =
                    serde_json::from_str(view["value_chunk"].as_str().unwrap()).unwrap();
                assert_eq!(body["reason"], reason);
                assert_eq!(body["approved"], approved);
            }
        }
    }
}

#[test]
fn d09_confirmation_guard_reads_the_actual_output_before_spending_the_signature() {
    struct Verifier;
    impl ports::DomainReader for Verifier {
        fn read(&self, _: &str, handler: &str, input: Value) -> Result<Value> {
            assert_eq!(handler, "fixture.validate");
            assert_eq!(input["operation"], "$confirmation");
            let fact = &input["facts"]["item"];
            assert_eq!(fact["result"]["inputs"]["material"]["version"], "v1");
            assert_eq!(fact["output_digest"], configuration_hash(&fact["result"]));
            assert!(fact["human_confirmation"].is_null());
            let proposed = &fact["human_acknowledgements"];
            Ok(
                json!({"allowed": proposed["items"] == json!([{"version":"v1"}])
                && proposed["subject_id"] == "local-engine" && proposed["reason"] == "checked"}),
            )
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let mut doc = document();
    let step = &mut doc["steps"][0];
    step["confirmation"] = json!("human");
    step["executor"] = json!({"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
        "arguments":{"material":{"type":"constant","value":{"version":"v1"}}}});
    step["outputs"] = json!({"result":{"delivery_ref":"fixture-delivery-object:1"}});
    doc["operation_evidence"] = json!({"fixture.signature":{
        "verifier":"fixture.validate","checks":{"$confirmation":["item"]},
        "sources":{"item":{"source":{"step":"one","port":"result","pointer":""},"human_confirmation":true}}
    }});
    let root = start(&e, doc);
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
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
    let result = e.enqueue_prepared_platform_tool(&command, prepared.request(), &prepared);
    e.observe_workflow_intent(&intent, &result).unwrap();
    result.unwrap();
    e.drive_platform_tools().unwrap();
    e.evaluate_workflows().unwrap();
    let inbox = e.workflow_driver_query(&json!({"id":root})).unwrap();
    let mut args = inbox["approvals"][0]["arguments"].clone();
    args["reason"] = json!("checked");
    let sign =
        |e: &Engine, args: &Value| cmd(e, "workflow.step.confirm", Some(&root), args.clone());
    assert_eq!(sign(&e, &args).unwrap_err().code, "domain_inactive");
    e.domain_reader = Some(Arc::new(Verifier));
    for wrong in [Value::Null, json!([]), json!([{"version":"v0"}])] {
        args["acknowledgements"] = wrong;
        assert_eq!(
            sign(&e, &args).unwrap_err().code,
            "domain_evidence_rejected"
        );
    }
    assert!(
        !e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_confirmation")
    );
    args["acknowledgements"] = json!([{"version":"v1"}]);
    sign(&e, &args).unwrap();
    assert!(sign(&e, &args).is_err());
    let snapshot = e.store.snapshot().unwrap();
    let confirmations: Vec<_> = snapshot
        .governance
        .iter()
        .filter(|r| r.r#type == "workflow_confirmation")
        .collect();
    assert_eq!(confirmations.len(), 1);
    assert_eq!(
        confirmations[0].data["acknowledgements"],
        args["acknowledgements"]
    );
}

#[test]
fn workflow_confirmation_settles_the_same_request_and_accepts_the_exact_result() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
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
    let inbox = e.workflow_driver_query(&json!({"id":root})).unwrap();
    assert_eq!(inbox["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(inbox["approvals"][0]["operation"], "workflow.step.confirm");
    let pending = pending_business_gate(&e, &root);
    let without_manager = e
        .query("query.orchestration", &json!({"root_instance_id":root}), 1)
        .unwrap();
    assert!(without_manager["record"].is_null());
    assert_eq!(without_manager["decisions"][0]["id"], pending["id"]);
    let mut args = inbox["approvals"][0]["arguments"].clone();
    args["reason"] = json!("已核对材料");
    cmd(&e, "workflow.step.confirm", Some(&root), args).unwrap();
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "completed"
    );
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(pending["id"].as_str().unwrap())
            .unwrap()
            .data["status"],
        "approved"
    );
    assert!(
        e.workflow_driver_query(&json!({"id":root})).unwrap()["approvals"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn manager_sees_and_signs_a_deep_child_gate_before_any_model_decision_request() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let mut leaf_doc = document();
    leaf_doc["steps"][0]["name"] = json!("子流程人工验收");
    leaf_doc["steps"][0]["confirmation"] = json!("human");
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"叶子流程","document":leaf_doc}),
    )
    .unwrap();
    let leaf = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let middle_doc = json!({"schema_version":6,"stages":[{"key":"work","name":"Task执行"}],"steps":[{"key":"call","name":"运行任务子流程","stage":"work","executor":{"type":"workflow","workflow_ref":leaf["id"]}}]});
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"中间流程","document":middle_doc}),
    )
    .unwrap();
    let middle = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Feature"}],"steps":[{"key":"call","name":"执行Task","stage":"work","executor":{"type":"workflow","workflow_ref":middle["id"]}}]}),
    );
    let opened = cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"call"}),
    )
    .unwrap();
    let mid = e
        .query("query.workflow_instance", &json!({"id":root}), 1)
        .unwrap()["children"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&mid),
        json!({"step":"call"}),
    )
    .unwrap();
    let child = e
        .query("query.workflow_instance", &json!({"id":mid}), 1)
        .unwrap()["children"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&child),
        json!({"step":"one"}),
    )
    .unwrap();
    let inbox = e.workflow_driver_query(&json!({"id":root})).unwrap();
    assert_eq!(inbox["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(inbox["approvals"][0]["instance_id"], child);
    assert_eq!(inbox["approvals"][0]["human_required"], true);
    assert_eq!(
        runtime(&e, &root)["human_gates"]["items"][0]["instance_id"],
        child
    );
    assert!(
        !e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_pending_decision")
    );
    for _ in 0..4 {
        drive_manager_with_send(&e, false);
    }
    let state = e.store.snapshot().unwrap();
    let send = state
        .governance
        .iter()
        .rev()
        .find(|r| r.r#type == "workflow_intent" && r.data["method"] == "conversation.send")
        .unwrap();
    let input: Value =
        serde_json::from_str(send.data["command"]["payload"]["input"].as_str().unwrap()).unwrap();
    assert_eq!(input["human_gates"]["items"][0]["instance_id"], child);
    let controller = state.configuration(opened["id"].as_str().unwrap()).unwrap();
    let session = controller.data["session_id"].as_str().unwrap();
    let detail = e.query("query.session", &json!({"id":session}), 1).unwrap();
    let context = &detail["approval_context"][0];
    assert_eq!(context["approval_source"], "workflow_step");
    assert_eq!(context["definition_id"], child);
    let result = cmd(&e,"orchestration.input",Some(&controller.id),json!({"epoch":controller.data["epoch"],"input":"确认，继续执行后续步骤","approval_context":[{"id":context["id"],"revision":context["revision"]}]})).unwrap();
    assert_eq!(result["approval"]["status"], "approved");
    assert_eq!(
        runtime(&e, &child)["runtime"]["steps"][0]["status"],
        "completed"
    );
    assert_eq!(
        e.workflow_driver_query(&json!({"id":root})).unwrap()["approvals"],
        json!([])
    );
    let policy = rust_policy(&e, 32);
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy}),
    )
    .unwrap();
    for _ in 0..40 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
        if runtime(&e, &root)["runtime"]["status"] == "completed" {
            break;
        }
    }
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
}

#[test]
fn manager_chat_does_not_approve_multiple_pending_requests() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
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
    let opened = cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    let one = pending_business_gate(&e, &root);
    let two = pending_business_gate(&e, &root);
    let result = cmd(&e,"orchestration.input",opened["id"].as_str(),json!({"epoch":1,"input":"确认PRD，继续执行后续步骤","approval_context":[{"id":one["id"],"revision":1},{"id":two["id"],"revision":1}]})).unwrap();
    assert!(result["approval"].is_null());
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "waiting_confirmation"
    );
}

#[test]
fn an_instance_can_revise_its_plan_after_the_template_directory_is_reset() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"原模板阶段"}],"steps":[{"key":"study","name":"原调查任务","stage":"work","executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},"task_instructions":"调查原材料","outputs":{"result":{"delivery_ref":"fixture-delivery-object:1"}}}]}),
    );
    let before = runtime(&e, &root);
    e.store
        .seed_fixture_state(None, &mut |s| {
            restore_template_catalog(s, "scope-reset-regression")?;
            Ok(Value::Null)
        })
        .unwrap();
    let mut step = before["runtime"]["plan"]["document"]["steps"][0].clone();
    step["task_instructions"] = json!("使用原冻结角色调查新的目标");
    let changes = json!({"plan_revision_id":before["runtime"]["active_plan_revision_id"],"reason":"重置模板后调整当前实例","operations":[{"type":"upsert_step","step":step}]});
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
    assert_eq!(
        runtime(&e, &root)["runtime"]["plan"]["roles"],
        before["runtime"]["plan"]["roles"]
    );
}

#[test]
fn source_control_policy_is_canonical_after_reload_without_changing_authorization() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let root = start(&e, document());
    let opened=cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    let controller = opened["id"].as_str().unwrap().to_owned();
    let before = e
        .store
        .snapshot()
        .unwrap()
        .configuration(&controller)
        .unwrap()
        .data
        .clone();
    cmd(
        &e,
        "orchestration.input",
        Some(&controller),
        json!({"epoch":1,"input":"按既有授权核对当前工作"}),
    )
    .unwrap();
    drop(e);
    let e = engine(dir.path());
    cmd(
        &e,
        "orchestration.input",
        Some(&controller),
        json!({"epoch":1,"input":"继续核对既有授权"}),
    )
    .unwrap();
    let after = e
        .store
        .snapshot()
        .unwrap()
        .configuration(&controller)
        .unwrap()
        .data
        .clone();
    assert_eq!(before["policy"], after["policy"]);
    assert_eq!(before["policy_digest"], after["policy_digest"]);
}

#[test]
fn handback_to_rust_recovers_from_concurrent_manager_progress() {
    use devdesk_core::concurrency::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ManagerProgress {
        inner: Arc<dyn ProjectStore>,
        manager: String,
        attempts: AtomicUsize,
    }
    delegate_aux_store_ports!(ManagerProgress);
    impl ResourceCommitStore for ManagerProgress {
        fn root(&self) -> String {
            self.inner.root()
        }
        fn snapshot(&self) -> Result<ProjectState> {
            self.inner.snapshot()
        }
        delegated_resource_commit_store!();
        fn submit_changes(&self, changes: &PreparedChangeSet) -> Result<CommitOutcome> {
            if self.attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                let resource = ResourceKey::new("governance", &self.manager);
                let mut manager = self.inner.snapshot()?.configuration(&self.manager)?.clone();
                let expected = manager.revision;
                manager.revision += 1;
                manager.data["reason"] = json!("经理在交回调度时更新了检查进度");
                manager.content_hash = content_digest(&manager.refs, &manager.data);
                self.inner.commit_changes(&PreparedChangeSet {
                    command_id: "observed-manager-progress".into(),
                    fingerprint: "observed-manager-progress".into(),
                    read_set: ReadSet::new(vec![ResourceVersion {
                        resource: resource.clone(),
                        revision: expected,
                    }])?,
                    changes: vec![ResourceChange {
                        resource,
                        value: manager.to_storage(),
                    }],
                    result: Value::Null,
                    time: 1,
                })?;
            }
            self.inner.submit_changes(changes)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let mut engine = engine(dir.path());
    let root = start(&engine, document());
    let selected = cmd(
        &engine,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    let manager = selected["driver"]["controller_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let view = engine.store.snapshot().unwrap();
    let row = view.configuration(&root).unwrap();
    let command = Command {
        command_id: id(),
        target: Some(root),
        expected_revision: Some(row.revision),
        payload: json!({"mode":"rust", "expected_driver_epoch": selected["driver"]["epoch"],
            "control_version": row.data["control_version"], "plan_revision_id": row.data["active_plan_revision_id"]}),
    };
    let racing = Arc::new(ManagerProgress {
        inner: engine.store.clone(),
        manager: manager.clone(),
        attempts: AtomicUsize::new(0),
    });
    engine.store = racing.clone();
    let handback = engine
        .execute("workflow.driver.select", command.clone())
        .unwrap();
    assert_eq!(handback["driver"]["mode"], "rust");
    assert_eq!(
        handback["driver"]["epoch"],
        selected["driver"]["epoch"].as_u64().unwrap() + 1
    );
    assert_eq!(
        engine.execute("workflow.driver.select", command).unwrap(),
        handback
    );
    assert_eq!(racing.attempts.load(Ordering::SeqCst), 2);
    assert_eq!(
        engine
            .store
            .snapshot()
            .unwrap()
            .configuration(&manager)
            .unwrap()
            .data["status"],
        "paused"
    );
}

#[test]
fn selecting_agent_again_hands_off_the_stopped_manager_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = engine(dir.path());
    engine.harness = Arc::new(NativeManager::default());
    let root = start(&engine, document());
    let selected = cmd(
        &engine,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    let manager = selected["driver"]["controller_id"].as_str().unwrap();
    for _ in 0..20 {
        drive_manager_cycle(&engine, true, false);
        if engine
            .store
            .snapshot()
            .unwrap()
            .executions
            .iter()
            .any(|execution| !execution.writer_revoked)
        {
            break;
        }
    }
    let before = engine.store.snapshot().unwrap();
    let old = before.configuration(manager).unwrap();
    let old_session = old.data["session_id"].as_str().unwrap();
    assert!(
        before
            .executions
            .iter()
            .any(|execution| execution.session_id == old_session && !execution.writer_revoked)
    );
    cmd(
        &engine,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust"}),
    )
    .unwrap();
    assert!(
        cmd(
            &engine,
            "workflow.driver.select",
            Some(&root),
            json!({"mode":"agent-workflow"})
        )
        .is_err()
    );
    for _ in 0..5 {
        engine.tick_conversations(4).unwrap();
    }
    let resumed = cmd(
        &engine,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    assert_eq!(resumed["driver"]["controller_id"], manager);
    let after = engine.store.snapshot().unwrap();
    let next = after.configuration(manager).unwrap();
    assert_eq!(next.data["status"], "active");
    assert_eq!(next.data["epoch"], old.data["epoch"].as_u64().unwrap() + 2);
    assert_eq!(next.data["predecessor_session_id"], old_session);
    assert!(next.data["snapshot_id"].is_string());
    assert!(next.data["session_id"].is_null());
}

#[test]
fn human_adopts_root_manager_sources_only_after_the_old_writer_is_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = engine(dir.path());
    e.harness = Arc::new(NativeManager::default());
    let root = start(&e, document());
    let state = e.store.snapshot().unwrap();
    let original = state
        .configuration(crate::runtime::shipped(
            "software-development.agent-gpt-6-2-sol-team-manager",
        ))
        .unwrap();
    let mut successor = original.source();
    successor.identity = format!("selected-manager-{}", id());
    successor.revision = 1;
    successor.scope = Scope::project(e.store.project_id().as_ref().unwrap());
    successor.name = "Selected successor".into();
    let next_agent = source_reference(&successor.identity, successor.revision).unwrap();
    let change = ConfigurationChangeSet {
        operations: vec![ConfigurationOperation::Create { source: successor }],
    };
    let preview = e.preview_configuration_change(&change).unwrap();
    cmd(
        &e,
        "configuration.change.apply",
        None,
        json!({"changeset":change,"preview_hash":preview["preview_hash"]}),
    )
    .unwrap();
    let context = selected_harness_profile(&state).unwrap();
    let data = context.data.clone();
    configuration_fixture::scheduling(&e,&root,&json!({"agent":{"max_turns_per_wakeup":8,"max_tool_calls_per_turn":64,"timeout_seconds":1800}})).unwrap();
    let mut payload = json!({"name":"Selected longer budget","scope":"global","data":data});
    for (k, v) in &context.refs {
        payload[k] = v.clone();
    }
    let next_context = cmd(&e, "permission.profile.create", None, payload).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let controller = cmd(
        &e,
        "orchestration.open",
        Some(&root),
        json!({"role_ref":"software-development.role-team-manager:2","agent_ref":original.id}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    for _ in 0..20 {
        drive_manager_cycle(&e, true, false);
        if e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "controller_tool_call" && r.data["status"] == "prepared")
        {
            break;
        }
    }
    let before = e.store.snapshot().unwrap();
    let old = before.configuration(&controller).unwrap().data.clone();
    let old_sid = old["session_id"].as_str().unwrap().to_owned();
    assert!(
        before
            .executions
            .iter()
            .any(|x| x.session_id == old_sid && !x.writer_revoked)
    );
    assert!(
        cmd(
            &e,
            "orchestration.resume",
            Some(&controller),
            json!({"agent_ref":next_agent,"harness_permission_ref":next_context})
        )
        .is_err()
    );
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(&controller)
            .unwrap()
            .data,
        old
    );
    cmd(&e, "orchestration.takeover", Some(&controller), json!({})).unwrap();
    for _ in 0..5 {
        e.tick_conversations(4).unwrap();
    }
    let stopped = e.store.snapshot().unwrap();
    assert!(
        stopped
            .executions
            .iter()
            .filter(|x| x.session_id == old_sid)
            .all(|x| x.writer_revoked)
    );
    let reply = cmd(
        &e,
        "orchestration.resume",
        Some(&controller),
        json!({"agent_ref":next_agent,"harness_permission_ref":next_context}),
    )
    .unwrap();
    assert_eq!(reply["controller"]["agent_revision_id"], next_agent);
    assert_eq!(reply["controller"]["harness_permission_ref"], next_context);
    assert_eq!(reply["controller"]["policy"]["timeout_seconds"], 1800);
    assert_eq!(reply["controller"]["predecessor_session_id"], old_sid);
    let successor = reply["id"].as_str().unwrap().to_owned();
    assert_ne!(successor, controller);
    e.drive_controllers().unwrap();
    let after = e.store.snapshot().unwrap();
    assert_eq!(
        after.configuration(&controller).unwrap().data["status"],
        "closed"
    );
    assert_eq!(
        after.configuration(&controller).unwrap().data["policy"],
        old["policy"]
    );
    assert_eq!(
        after
            .configuration(&format!("workflow-driver:{root}"))
            .unwrap()
            .data["controller_id"],
        successor
    );
    assert!(
        runtime(&e, &root)["runtime"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["status"] == "queued")
    );
    assert_eq!(
        after
            .sessions
            .iter()
            .find(|x| x.id == old_sid)
            .unwrap()
            .agent,
        original.id
    );
    assert!(
        after
            .governance
            .iter()
            .any(|r| r.r#type == "controller_selection" && r.definition_id == successor)
    );
    assert!(
        after
            .governance
            .iter()
            .any(|r| r.r#type == "controller_tool_call" && r.data["epoch"] == old["epoch"])
    );
    assert!(cmd(&e, "orchestration.resume", Some(&controller), json!({})).is_err());
    for _ in 0..20 {
        drive_manager_cycle(&e, true, true);
        if runtime(&e, &root)["runtime"]["steps"][0]["status"] != "queued" {
            break;
        }
    }
    let effective = e.store.snapshot().unwrap();
    assert!(
        effective
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_decision"
                && r.data["operation"] == "dispatch"
                && r.data["actor"]["controller_id"] == successor)
    );
    drop(e);
    let e = engine(dir.path());
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(&successor)
            .unwrap()
            .data["policy"]["timeout_seconds"],
        1800
    );
}

fn rust_policy(_e: &Engine, max_actions: usize) -> Value {
    json!({"id":{"max_concurrency":2,"max_actions_per_tick":max_actions,"lease_seconds":60,"max_retries":0,"retry_error_codes":[]}})["id"].clone()
}

#[test]
fn three_business_checkpoints_block_successors_and_rework_requires_a_new_confirmation() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let keys = ["prd_review", "design_review", "tasks_review", "implement"];
    let steps: Vec<_> = keys
        .iter()
        .enumerate()
        .map(|(index, key)| {
            json!({"key":key,"name":key,"stage":"work","executor":{"type":"control"},
            "dependencies":if index == 0 {vec![]} else {vec![keys[index-1]]},
            "confirmation":if index < 3 {"human"} else {"automatic"}})
        })
        .collect();
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"关键业务阶段"}],"steps":steps}),
    );
    let policy = rust_policy(&e, 16);
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy}),
    )
    .unwrap();
    let mut first_confirmation = Value::Null;
    for (index, key) in keys[..3].iter().enumerate() {
        for _ in 0..5 {
            e.drive_rust_workflows().unwrap();
            e.evaluate_workflows().unwrap();
        }
        let view = runtime(&e, &root);
        let execution = &view["runtime"]["steps"][index];
        assert_eq!(execution["status"], "waiting_confirmation");
        assert_eq!(view["runtime"]["steps"][index + 1]["status"], "queued");
        let args = json!({"step":key,"execution_id":execution["id"],"input_digest":execution["input_digest"],"outputs":execution["outputs"]});
        assert!(cmd(&e, "workflow.step.accept", Some(&root), args.clone()).is_err());
        cmd(&e, "workflow.step.confirm", Some(&root), args.clone()).unwrap();
        if index == 0 {
            first_confirmation = args;
        }
    }
    // Before implementation is dispatched, rework the PRD and invalidate all later decisions.
    cmd(
        &e,
        "workflow.step.rework",
        Some(&root),
        json!({"step":keys[0]}),
    )
    .unwrap();
    for _ in 0..5 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    let view = runtime(&e, &root);
    assert_eq!(
        view["runtime"]["steps"][0]["status"],
        "waiting_confirmation"
    );
    assert_ne!(
        view["runtime"]["steps"][0]["id"],
        first_confirmation["execution_id"]
    );
    assert_eq!(view["steps"][0]["human_satisfied"], false);
    assert!(
        view["runtime"]["steps"].as_array().unwrap()[1..]
            .iter()
            .all(|step| step["status"] == "queued")
    );
    assert!(
        cmd(
            &e,
            "workflow.step.confirm",
            Some(&root),
            first_confirmation.clone()
        )
        .is_err()
    );
    assert!(cmd(&e, "workflow.step.accept", Some(&root), first_confirmation).is_err());
    // The guard survives reopening the actual SQLite dataset.
    drop(e);
    let e = engine(directory.path());
    e.drive_rust_workflows().unwrap();
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "waiting_confirmation"
    );
}
#[test]
fn a_second_rework_keeps_what_a_later_step_has_not_carried_out_yet() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"返工"}],"steps":[
            {"key":"tests","name":"测试","stage":"work","executor":{"type":"control"},"confirmation":"human"},
            {"key":"implementation","name":"实现","stage":"work","executor":{"type":"control"},
             "dependencies":["tests"],"confirmation":"human"}]}),
    );
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":rust_policy(&e, 16)}),
    )
    .unwrap();
    let settle = |index: usize, step: &str| {
        for _ in 0..5 {
            e.drive_rust_workflows().unwrap();
            e.evaluate_workflows().unwrap();
        }
        let execution = runtime(&e, &root)["runtime"]["steps"][index].clone();
        assert_eq!(execution["status"], "waiting_confirmation", "{execution}");
        let args = json!({"step":step,"execution_id":execution["id"],
            "input_digest":execution["input_digest"],"outputs":execution["outputs"]});
        cmd(&e, "workflow.step.confirm", Some(&root), args).unwrap();
    };
    let rework = |reason: &str| {
        cmd(
            &e,
            "workflow.step.rework",
            Some(&root),
            json!({"step":"tests","reason":reason}),
        )
        .unwrap();
        runtime(&e, &root)["runtime"]["steps"][1]["rework"]["reason"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    settle(0, "tests");
    settle(1, "implementation");

    let review = "评审：错绑的原件仍被放行";
    assert_eq!(rework(review), review);
    settle(0, "tests");
    // The implementation has not run since the review, so it still owes that correction.
    let wording = "只改测试的诊断写法";
    let both = rework(wording);
    assert!(both.starts_with(wording) && both.contains(review), "{both}");

    settle(0, "tests");
    settle(1, "implementation");
    assert_eq!(
        rework("下一处"),
        "下一处",
        "what was carried out is not repeated"
    );
}
/// Acceptance and the dispatch of the only successor are one step of the run. However long the
/// acceptance took, the successor does not go back to the queue behind every other run.
#[test]
fn a_visit_dispatches_the_successor_of_the_step_it_accepted_unless_the_host_drains() {
    for drain in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let e = engine(d.path());
        let root = start(&e, document());
        cmd(
            &e,
            "workflow.driver.select",
            Some(&root),
            json!({"mode":"rust","policy_ref":rust_policy(&e, 16)}),
        )
        .unwrap();
        let driver = format!("workflow-driver:{root}");
        let state = || {
            e.store
                .snapshot()
                .unwrap()
                .configuration(&root)
                .unwrap()
                .data["steps"]
                .clone()
        };
        e.drive_rust_visit(&driver, || Ok(true)).unwrap();
        assert_eq!(state()[0]["status"], "awaiting_acceptance");
        let checks = std::cell::Cell::new(0);
        e.drive_rust_visit(&driver, || {
            checks.set(checks.get() + 1);
            // Longer than any visit of a loaded machine was ever allowed to take.
            std::thread::sleep(std::time::Duration::from_millis(60));
            Ok(!drain || checks.get() == 1)
        })
        .unwrap();
        let steps = state();
        assert_eq!(steps[0]["status"], "completed");
        assert_eq!(
            steps[1]["status"],
            if drain {
                "queued"
            } else {
                "awaiting_acceptance"
            }
        );
        if drain {
            e.drive_rust_visit(&driver, || Ok(true)).unwrap();
            assert_eq!(state()[1]["status"], "awaiting_acceptance");
        }
    }
}

/// A refusal that lasts is written once. Written on every visit it would wake the scheduler, which
/// visits the root again, and so on.
#[test]
fn a_refused_step_does_not_hold_back_the_others_and_is_noted_once() {
    let d = tempfile::tempdir().unwrap();
    let e = engine(d.path());
    let step = |key: &str| {
        json!({"key":key,"name":key,"stage":"work","executor":{"type":"control"},
            "confirmation":"human"})
    };
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"工作"}],
            "steps":[step("one"), step("two"), step("three")]}),
    );
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":rust_policy(&e, 16)}),
    )
    .unwrap();
    let row = |id: &str| {
        let state = e.store.snapshot().unwrap();
        state.configuration(id).unwrap().data.clone()
    };
    let execution = row(&root)["steps"][0]["id"].as_str().unwrap().to_owned();
    rusqlite::Connection::open(d.path().join("project.sqlite3"))
        .unwrap()
        .execute_batch(&format!(
            "CREATE TRIGGER refuse_one BEFORE INSERT ON governance_records
             WHEN NEW.type='workflow_decision' AND json_extract(NEW.data,'$.execution_id')='{execution}'
             BEGIN SELECT RAISE(ABORT,'refused for good'); END"
        ))
        .unwrap();
    let driver = format!("workflow-driver:{root}");
    // A visit takes one step of a run further. Neither of the two is spent on the refused one.
    for _ in 0..2 {
        e.drive_rust_visit(&driver, || Ok(true)).unwrap();
    }
    let steps = row(&root)["steps"].clone();
    assert_eq!(steps[0]["status"], "queued");
    for other in [1, 2] {
        assert_eq!(steps[other]["status"], "waiting_confirmation", "{steps}");
    }
    // What the finished steps left to do is done once. After that nothing is written. Steps take
    // turns by their random ids, so the refused one is reached by the third visit at the latest.
    e.drive_rust_visit(&driver, || Ok(true)).unwrap();
    let reason = row(&driver)["reason"].clone();
    assert!(reason["message"].as_str().is_some(), "{reason}");
    let written = e.store.work_generation();
    for _ in 0..3 {
        e.drive_rust_visit(&driver, || Ok(true)).unwrap();
    }
    assert_eq!(e.store.work_generation(), written);
    assert_eq!(row(&driver)["reason"], reason);
}

#[test]
fn rust_driver_discards_a_follow_after_control_changes_between_commits() {
    let d = tempfile::tempdir().unwrap();
    let e = engine(d.path());
    let root = start(&e, document());
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":rust_policy(&e,16)}),
    )
    .unwrap();
    let driver = format!("workflow-driver:{root}");
    e.drive_rust_visit(&driver, || Ok(true)).unwrap();
    let entered = std::cell::Cell::new(false);
    let trace = devdesk_adapters::performance::Trace::start();
    e.drive_rust_visit(&driver, || {
        if entered.replace(true) {
            cmd(
                &e,
                "workflow.pause",
                Some(&root),
                json!({"reason":"pause between commits"}),
            )
            .unwrap();
        }
        Ok(true)
    })
    .unwrap();
    let measurement = trace.finish();
    assert_eq!(measurement["spans"]["driver.stale_hint"]["calls"], 1);
    let data = runtime(&e, &root);
    assert_eq!(data["runtime"]["steps"][0]["status"], "completed");
    assert_eq!(data["runtime"]["steps"][1]["status"], "queued");
}

#[test]
fn rust_driver_completes_control_graph_and_idle_ticks_have_no_business_writes() {
    let d = tempfile::tempdir().unwrap();
    let e = engine(d.path());
    let root = start(&e, document());
    let policy = rust_policy(&e, 16);
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy}),
    )
    .unwrap();
    for _ in 0..8 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    let s = e.store.snapshot().unwrap();
    assert_eq!(s.configuration(&root).unwrap().data["status"], "completed");
    assert!(
        s.governance
            .iter()
            .any(|r| r.r#type == "workflow_decision" && r.data["actor"]["kind"] == "driver")
    );
    let retired = format!("workflow-driver:{root}");
    assert!(s.governance.iter().any(|r| r.id == retired));
    assert!(
        e.store
            .runtime_record_page("workflow_driver", "rust", None)
            .unwrap()
            .ids
            .is_empty(),
        "retained history must not occupy the runnable driver page"
    );
    let before = serde_json::to_value(&s).unwrap();
    e.drive_rust_workflows().unwrap();
    let after = serde_json::to_value(e.store.snapshot().unwrap()).unwrap();
    assert_eq!(before, after);
    drop(e);
    let e = engine(d.path());
    e.drive_rust_workflows().unwrap();
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(&root)
            .unwrap()
            .data["status"],
        "completed"
    );
}
#[test]
fn rust_driver_waits_for_human_confirmation_and_switch_preserves_execution() {
    let d = tempfile::tempdir().unwrap();
    let e = engine(d.path());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    let root = start(&e, doc);
    let policy = rust_policy(&e, 1);
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy}),
    )
    .unwrap();
    e.drive_rust_workflows().unwrap();
    e.evaluate_workflows().unwrap();
    for _ in 0..3 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    let before = runtime(&e, &root);
    let execution = &before["runtime"]["steps"][0];
    assert!(
        ["waiting_confirmation", "awaiting_acceptance"]
            .contains(&execution["status"].as_str().unwrap())
    );
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"manual"}),
    )
    .unwrap();
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"],
        before["runtime"]["steps"]
    );
    e.drive_rust_workflows().unwrap();
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"],
        before["runtime"]["steps"]
    );
    cmd(&e,"workflow.step.confirm",Some(&root),json!({"step":"one","execution_id":execution["id"],"input_digest":execution["input_digest"],"outputs":execution["outputs"]})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy}),
    )
    .unwrap();
    for _ in 0..8 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
}
#[test]
fn rust_driver_drives_child_instances_and_does_not_dispatch_while_paused() {
    let d = tempfile::tempdir().unwrap();
    let e = engine(d.path());
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"child","document":document()}),
    )
    .unwrap();
    let child = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"parent"}],"steps":[{"key":"call","name":"child invocation","stage":"work","executor":{"type":"workflow","workflow_ref":child["id"]}}]}),
    );
    let policy = rust_policy(&e, 16);
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy}),
    )
    .unwrap();
    cmd(&e, "workflow.pause", Some(&root), json!({})).unwrap();
    e.drive_rust_workflows().unwrap();
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["status"],
        "queued"
    );
    cmd(&e, "workflow.resume", Some(&root), json!({})).unwrap();
    for _ in 0..20 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
    let s = e.store.snapshot().unwrap();
    let children: Vec<_> = s
        .governance
        .iter()
        .filter(|r| {
            r.r#type == "workflow_instance" && r.id != root && r.data["root_instance_id"] == root
        })
        .collect();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].data["status"], "completed");
    assert_eq!(
        s.governance
            .iter()
            .filter(|r| r.r#type == "workflow_driver")
            .count(),
        1
    );
}

#[test]
fn child_agent_retry_preserves_document_inputs_and_delivers_the_exact_repair_action() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let paired_documents =
        json!({"requirements":{"body":"approved scope"},"design":{"body":"approved design"}});
    let delivery = json!({"delivery_ref":"fixture-delivery-object:1"});
    let child = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"child with typed documents","document":{
            "schema_version":6, "stages":[{"key":"work","name":"work"}],
            "inputs":{"requirements":delivery,"design":delivery},
            "steps":[{"key":"tests","name":"Tests","stage":"work",
                "executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},
                "task_instructions":"Write independent tests for the frozen requirements.",
                "inputs":{
                    "requirements":{"type":"source","source":{"step":"$input","port":"requirements"}},
                    "design":{"type":"source","source":{"step":"$input","port":"design"}}
                },
                "outputs":{"result":delivery}
            }]
        }}),
    ).unwrap();
    let child = cmd(&e, "workflow.publish", child["id"].as_str(), json!({})).unwrap();
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"work"}],"steps":[
            {"key":"documents","name":"Freeze documents","stage":"work",
                "executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2",
                    "arguments":{"material":{"type":"constant","value":paired_documents}},
                    "output_mapping":{"result":"/inputs/material"}},
                "outputs":{"result":delivery}},
            {"key":"call","name":"Call child","stage":"work","dependencies":["documents"],
                "executor":{"type":"workflow","workflow_ref":child["id"]},
                "inputs":{
                    "requirements":{"type":"source","source":{"step":"documents","port":"result","pointer":"/requirements"}},
                    "design":{"type":"source","source":{"step":"documents","port":"result","pointer":"/design"}}
                }}
        ]}),
    );
    let dispatch = |instance: &str, step: &str| {
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(instance),
            json!({"step":step}),
        )
        .unwrap();
    };
    dispatch(&root, "documents");
    for _ in 0..3 {
        drive_manager(&e);
    }
    accept(&e, &root, "documents");
    let parent = runtime(&e, &root);
    let output = &parent["runtime"]["steps"][0]["outputs"]["result"];
    assert!(output.is_string());
    dispatch(&root, "call");
    let state = e.store.snapshot().unwrap();
    let child = &state
        .governance
        .iter()
        .find(|row| {
            row.r#type == "workflow_instance"
                && row.id != root
                && row.data["root_instance_id"] == root
        })
        .unwrap()
        .id;
    let prepare_send = || {
        dispatch(child, "tests");
        for _ in 0..6 {
            drive_manager_with_send(&e, false);
            if let Some(intent) = e
                .pending_workflow_intents()
                .unwrap()
                .into_iter()
                .find(|row| row.data["method"] == "conversation.send")
            {
                let task: Value = serde_json::from_str(
                    intent.data["command"]["payload"]["input"].as_str().unwrap(),
                )
                .unwrap();
                return (intent, task);
            }
        }
        panic!("child agent did not receive a task");
    };
    let (first_intent, first) = prepare_send();
    assert_eq!(first["inputs"], paired_documents);
    let output_contract = &first["output_contract"];
    assert_eq!(first["renderer_version"], "agent-task/v10");
    let summary = &output_contract["properties"]["summary"];
    assert_eq!(summary["minLength"], 1);
    assert_eq!(summary["pattern"], r"\S");
    assert_eq!(
        output_contract["properties"]["outputs"]["properties"]["result"],
        json!({"type":"object"})
    );
    assert!(
        output_contract["instructions"]
            .as_str()
            .unwrap()
            .contains("using its frozen schema in `output_contract.properties.outputs.properties`")
    );
    for port in ["requirements", "design"] {
        let source = &first["input_sources"][port];
        assert_eq!(&source["source_output_id"], output);
        assert_eq!(source["source_owner_id"], parent["runtime"]["owner_id"]);
        assert_eq!(source["source_pointer"], format!("/{port}"));
        assert_eq!(
            source["value_digest"],
            configuration_hash(&first["inputs"][port])
        );
    }
    assert!(first["runtime_context"]["retry_instruction"].is_null());
    let failure = err(
        "fixture_send_failed",
        "The first response could not be started",
    )
    .technical_not_applied();
    e.observe_workflow_intent(&first_intent, &Err(failure))
        .unwrap();
    let mut failed = Value::Null;
    for _ in 0..8 {
        e.evaluate_workflows().unwrap();
        failed = runtime(&e, child)["runtime"]["steps"][0].clone();
        if failed["status"] == "failed" {
            break;
        }
    }
    assert_eq!(failed["failure"]["source_ref"], first_intent.id);
    let reason = "Retry using the preserved files and the minimal fixture";
    cmd(
        &e,
        "workflow.step.retry",
        Some(child),
        json!({"step":"tests","reason":reason}),
    )
    .unwrap();
    let (intent, second) = prepare_send();
    assert_eq!(first["inputs"], second["inputs"]);
    assert!(first["source"]["step_session_id"].is_string());
    assert_eq!(
        first["source"]["step_session_id"],
        second["source"]["step_session_id"]
    );
    assert_eq!(first["source"]["session_round"], 1);
    assert_eq!(second["source"]["session_round"], 2);
    assert_eq!(second["source"]["round"], first["source"]["round"]);
    assert_eq!(second["source"]["previous_execution_id"], failed["id"]);
    assert_eq!(
        second["runtime_context"]["step_session"]["prior_rounds"][0]["failure"]["code"],
        "fixture_send_failed"
    );
    assert_eq!(
        second["runtime_context"]["step_session"]["parent"]["instance_id"],
        root
    );
    assert!(
        second["output_contract"]["instructions"]
            .as_str()
            .unwrap()
            .contains("submit that JSON value directly without encoding it as a string")
    );
    let retry = &second["runtime_context"]["retry_instruction"];
    assert_eq!(retry["original_execution_id"], failed["id"]);
    assert_eq!(retry["source_failure"]["source_ref"], first_intent.id);
    assert_eq!(retry["source_failure"]["code"], "fixture_send_failed");
    assert_eq!(retry["source_failure"]["effect"], "not_applied");
    assert_eq!(
        retry["source_failure"]["message"],
        failed["failure"]["message"]
    );
    assert_eq!(retry["action"], reason);
    assert!(second["supplemental_input"].is_null());
    let command: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
    let fingerprint = devdesk_core::command_fingerprint("conversation.send", &command);
    let result = workflow_intents::execute(&e, "conversation.send", command, &fingerprint);
    e.observe_workflow_intent(&intent, &result).unwrap();
    result.unwrap();
    let admitted = e.store.snapshot().unwrap();
    let second_id = &second["source"]["execution_id"];
    assert!(admitted.turns.iter().any(|turn| {
        serde_json::from_str::<Value>(&turn.input)
            .is_ok_and(|task| &task["source"]["execution_id"] == second_id && task == second)
    }));
}
#[test]
fn pending_seal_observer_does_not_invalidate_the_original_controller_send() {
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;
    // Hold the actual file publication after the durable seal has been
    // prepared. A second scheduler sees the same command in this interval.
    struct Gate {
        files: Arc<dyn ports::ArtifactStore>,
        entered: mpsc::Sender<()>,
        resume: Mutex<Option<mpsc::Receiver<()>>>,
    }
    impl ports::ArtifactStore for Gate {
        fn seal_prepared(&self, seal: &ArtifactSeal, body: &str) -> Result<Artifact> {
            let wait = self.resume.lock().unwrap().take();
            if let Some(wait) = wait {
                self.entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(30)).unwrap();
            }
            self.files.seal_prepared(seal, body)
        }
        fn inspect_prepared(&self, seal: &ArtifactSeal) -> Result<Option<Artifact>> {
            self.files.inspect_prepared(seal)
        }
        fn read(&self, artifact: &Artifact) -> Result<Vec<u8>> {
            self.files.read(artifact)
        }
        fn seal(&self, f: &str, t: Option<&str>, k: &str, v: &str) -> Result<Artifact> {
            self.files.seal(f, t, k, v)
        }
    }
    let d = tempfile::tempdir().unwrap();
    let mut e = engine(d.path());
    e.harness = Arc::new(NativeManager::default());
    let root = start(&e, document());
    cmd(
        &e,
        "orchestration.open",
        Some(&root),
        json!({
            "role_ref":"software-development.role-team-manager:2",
            "agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),
            "policy":WorkflowControlPolicy::default()
        }),
    )
    .unwrap();
    let send = (0..20)
        .find_map(|_| {
            drive_manager_with_send(&e, false);
            e.pending_workflow_intents()
                .unwrap()
                .into_iter()
                .find(|i| i.data["method"] == "conversation.send")
        })
        .expect("controller send");
    let cmd: Command = serde_json::from_value(send.data["command"].clone()).unwrap();
    let fp = devdesk_core::command_fingerprint("conversation.send", &cmd);
    let (entered, ready) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    e.artifacts = Arc::new(Gate {
        files: e.artifacts.clone(),
        entered,
        resume: Mutex::new(Some(wait)),
    });
    let execute = || workflow_intents::execute(&e, "conversation.send", cmd.clone(), &fp);
    let (first, late, still_prepared) = std::thread::scope(|s| {
        let original = s.spawn(execute);
        ready.recv_timeout(Duration::from_secs(30)).unwrap();
        let contender = e.prepare_workflow_intent(&send.id).unwrap();
        let pending = execute();
        assert_eq!(pending.as_ref().unwrap_err().code, "resource_pending");
        e.observe_workflow_intent(&contender, &pending).unwrap();
        let pending_still_present = e
            .pending_workflow_intents()
            .unwrap()
            .iter()
            .any(|i| i.id == send.id && i.revision == send.revision);
        resume.send(()).unwrap();
        (original.join().unwrap(), pending, pending_still_present)
    });
    assert!(
        still_prepared,
        "the contending observer consumed an in-flight send: {first:?}"
    );
    let committed = first.unwrap();
    // A late report of contention must yield to the exact committed receipt.
    e.observe_workflow_intent(&send, &late).unwrap();
    assert_eq!(execute().unwrap(), committed);
    drop(e);
    let reopened = engine(d.path());
    let state = reopened.store.snapshot().unwrap();
    let row = state.configuration(&send.id).unwrap();
    assert_eq!(row.data["status"], "completed");
    assert_eq!(row.data["result"]["id"], committed["id"]);
    let observation = state
        .configuration(row.data["observation_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        observation.data["value"]["reported"]["error"]["code"],
        "resource_pending"
    );
    assert_eq!(
        state
            .turns
            .iter()
            .filter(|t| Some(&t.session_id) == cmd.target.as_ref())
            .count(),
        1
    );
    assert!(
        !reopened
            .pending_workflow_intents()
            .unwrap()
            .iter()
            .any(|i| i.id == send.id)
    );
}

#[test]
fn switching_agent_to_rust_rejects_already_prepared_native_calls() {
    let d = tempfile::tempdir().unwrap();
    let mut e = engine(d.path());
    let harness = Arc::new(NativeManager::default());
    e.harness = harness;
    let root = start(&e, document());
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":WorkflowControlPolicy::default()})).unwrap();
    for _ in 0..20 {
        drive_manager_cycle(&e, true, false);
        if e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "controller_tool_call" && r.data["status"] == "prepared")
        {
            break;
        }
    }
    let call = e
        .store
        .snapshot()
        .unwrap()
        .governance
        .into_iter()
        .find(|r| r.r#type == "controller_tool_call" && r.data["status"] == "prepared")
        .unwrap();
    let policy = rust_policy(&e, 16);
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy}),
    )
    .unwrap();
    e.drive_controllers().unwrap();
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(&call.id)
            .unwrap()
            .data["status"],
        "failed"
    );
    for _ in 0..8 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
    let s = e.store.snapshot().unwrap();
    assert_eq!(
        s.governance
            .iter()
            .filter(|r| r.r#type == "workflow_dispatch")
            .count(),
        2
    );
}

#[test]
fn completing_with_rust_closes_the_replaced_paused_manager() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(&e, document());
    cmd(
        &e,
        "orchestration.open",
        Some(&root),
        json!({
            "role_ref":"software-development.role-team-manager:2",
            "agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),
            "policy":WorkflowControlPolicy::default(),
        }),
    )
    .unwrap();
    let controller = cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap()["driver"]["controller_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let policy = rust_policy(&e, 16);
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy}),
    )
    .unwrap();
    let manager_status = || {
        e.store
            .snapshot()
            .unwrap()
            .configuration(&controller)
            .unwrap()
            .data["status"]
            .clone()
    };
    e.drive_controllers().unwrap();
    assert_eq!(manager_status(), "paused");

    for _ in 0..8 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
    e.drive_controllers().unwrap();
    assert_eq!(manager_status(), "closed");
}

/// A retried child counts as running before its step is dispatched again. When more children
/// are retried than may run together, each one sees the others, so the earliest has to go on.
#[test]
fn children_retried_beyond_the_limit_go_on_one_after_another() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let run = |method: &str, target: Option<&str>, payload: Value| {
        cmd(&e, method, target, payload).unwrap()
    };
    let published = |name: &str, document: Value| {
        let draft = run(
            "workflow.create",
            None,
            json!({"name":name,"document":document}),
        );
        run("workflow.publish", draft["id"].as_str(), json!({}))["id"].clone()
    };
    let item = run(
        "delivery_type.create",
        None,
        json!({"name":"item","spec_refs":["fixture-spec:1"],"data":{"format":"text"}}),
    );
    let items = run(
        "delivery_type.create",
        None,
        json!({"name":"items","spec_refs":["fixture-spec:1"],"data":{"format":"json","content_schema":{"type":"array","items":{"type":"string"}}}}),
    );
    let child = published(
        "child",
        json!({"schema_version":6,"stages":[{"key":"work","name":"work"}],"inputs":{"item":{"delivery_ref":item["id"]}},"steps":[{"key":"capture","name":"capture","stage":"work","executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2","arguments":{"material":{"type":"constant","value":{"data":"frozen input"}}}}}]}),
    );
    let parent = published(
        "parent",
        json!({"schema_version":6,"stages":[{"key":"work","name":"work"}],"inputs":{"items":{"delivery_ref":items["id"]}},"steps":[{"key":"members","name":"members","stage":"work","executor":{"type":"workflow","workflow_ref":child,"foreach":{"source":{"step":"$input","port":"items"},"item_input":"item","max_concurrency":1,"min_items":2}}}]}),
    );
    let project = run(
        "project.create",
        None,
        json!({"title":"retried children","workspace":"/tmp/fixture"}),
    );
    let root = run(
        "workflow.start",
        project["id"].as_str(),
        json!({"orchestration":{"mode":"manual"},"workflow_ref":parent,"role_agent_bindings":{},"inputs":{"items":["A","B"]}}),
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    run(
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"members"}),
    );
    e.evaluate_workflows().unwrap();
    // The parent step fails with its first failed child, so the last one fails first.
    let children = e
        .store
        .snapshot()
        .unwrap()
        .governance
        .iter()
        .find_map(|r| {
            r.data["children"]
                .as_array()
                .filter(|ids| ids.len() == 2)
                .cloned()
        })
        .unwrap()
        .iter()
        .rev()
        .map(|id| id.as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let dispatch = |child: &str| {
        run(
            "workflow.step.dispatch",
            Some(child),
            json!({"step":"capture"}),
        );
        runtime(&e, child)["runtime"]["steps"][0]["status"].clone()
    };
    let refuse = || {
        let intent = e
            .pending_workflow_intents()
            .unwrap()
            .into_iter()
            .find(|r| r.data["method"] == "workflow.tool.execute")
            .unwrap();
        let error = err("fixture_refused", "refused before enqueue").technical_not_applied();
        e.observe_workflow_intent(&intent, &Err(error)).unwrap();
        e.evaluate_workflows().unwrap();
    };
    // A round stops at its time limit, so a slow machine may need more than one to reach a child.
    let until = |child: &str, field: &str, status: &str| {
        for _ in 0..32 {
            if runtime(&e, child).pointer(field) == Some(&json!(status)) {
                break;
            }
            e.evaluate_workflows().unwrap();
        }
    };
    for child in &children {
        assert_eq!(dispatch(child), "running");
        refuse();
        until(child, "/runtime/status", "failed");
        assert_eq!(runtime(&e, child)["runtime"]["status"], "failed");
    }
    for child in &children {
        run(
            "workflow.step.retry",
            Some(child),
            json!({"step":"capture","reason":"again"}),
        );
        assert_eq!(runtime(&e, child)["runtime"]["status"], "running");
    }
    let started = children
        .iter()
        .map(|child| dispatch(child))
        .collect::<Vec<_>>();
    assert_eq!(started, ["queued", "running"]);
    // The one that waits starts by itself when the other gives its place back.
    let intent = e
        .pending_workflow_intents()
        .unwrap()
        .into_iter()
        .find(|r| r.data["method"] == "workflow.tool.execute")
        .unwrap();
    let command: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
    let prepared = e.prepare_configured_platform(&command).unwrap().unwrap();
    let result = e.enqueue_prepared_platform_tool(&command, prepared.request(), &prepared);
    e.observe_workflow_intent(&intent, &result).unwrap();
    e.drive_platform_tools().unwrap();
    until(
        &children[1],
        "/runtime/steps/0/status",
        "awaiting_acceptance",
    );
    accept(&e, &children[1], "capture");
    run(
        "workflow.complete",
        Some(&children[1]),
        json!({"reason":"done"}),
    );
    until(&children[0], "/runtime/steps/0/status", "running");
    assert_eq!(runtime(&e, &children[1])["runtime"]["status"], "completed");
    let waited = runtime(&e, &children[0]);
    assert_eq!(
        waited["runtime"]["steps"][0]["status"], "running",
        "{waited}"
    );
}

#[test]
fn foreach_capacity_is_shared_by_inspection_admission_and_rust_selection() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let item = cmd(
        &e,
        "delivery_type.create",
        None,
        json!({"name":"item","spec_refs":["fixture-spec:1"],"data":{"format":"text"}}),
    )
    .unwrap();
    let items = cmd(&e, "delivery_type.create", None, json!({"name":"items","spec_refs":["fixture-spec:1"],"data":{"format":"json","content_schema":{"type":"array","items":{"type":"string"}}}})).unwrap();
    let mut child_doc = document();
    child_doc["inputs"] = json!({"item":{"delivery_ref":item["id"]}});
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"child","document":child_doc}),
    )
    .unwrap();
    let child = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let parent = json!({"schema_version":6,"stages":[{"key":"work","name":"work"}],"inputs":{"items":{"delivery_ref":items["id"]}},"steps":[{"key":"members","name":"members","stage":"work","executor":{"type":"workflow","workflow_ref":child["id"],"foreach":{"source":{"step":"$input","port":"items"},"item_input":"item","max_concurrency":1,"min_items":2}}}]});
    let project = cmd(
        &e,
        "project.create",
        None,
        json!({"title":"capacity","workspace":"/tmp/fixture"}),
    )
    .unwrap();
    let draft = cmd(
        &e,
        "workflow.create",
        None,
        json!({"name":"parent","document":parent}),
    )
    .unwrap();
    let workflow = cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let root = cmd(&e,"workflow.start",project["id"].as_str(),json!({"orchestration":{"mode":"manual"},"workflow_ref":workflow["id"],"role_agent_bindings":{},"inputs":{"items":["A","B"]}})).unwrap()["id"].as_str().unwrap().to_owned();
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"members"}),
    )
    .unwrap();
    e.evaluate_workflows().unwrap();
    let state = e.store.snapshot().unwrap();
    let mut children: Vec<_> = state
        .governance
        .iter()
        .filter(|r| {
            r.r#type == "workflow_instance" && r.id != root && r.data["root_instance_id"] == root
        })
        .map(|r| r.id.clone())
        .collect();
    children.sort();
    assert_eq!(children.len(), 2);
    let blocked = &children[0];
    let running = &children[1];
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(running),
        json!({"step":"one"}),
    )
    .unwrap();
    e.evaluate_workflows().unwrap();
    let observed = runtime(&e, blocked);
    assert_eq!(observed["steps"][0]["dispatchable"], false);
    assert_eq!(
        observed["steps"][0]["actions"]["dispatch"]["code"],
        "foreach_capacity"
    );
    assert!(
        !observed["allowed_actions"]
            .as_array()
            .unwrap()
            .contains(&json!("dispatch"))
    );
    let queued = cmd(
        &e,
        "workflow.step.dispatch",
        Some(blocked),
        json!({"step":"one"}),
    )
    .unwrap();
    assert_eq!(queued["status"], "queued");
    e.evaluate_workflows().unwrap();
    assert_eq!(
        runtime(&e, blocked)["runtime"]["steps"][0]["status"],
        "queued"
    );
    let policy = rust_policy(&e, 16);
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy}),
    )
    .unwrap();
    for _ in 0..96 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
        if runtime(&e, &root)["runtime"]["status"] == "completed" {
            break;
        }
    }
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
    for child in &children {
        assert_eq!(runtime(&e, child)["runtime"]["status"], "completed");
    }
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_dispatch")
            .count(),
        5
    );
    drop(e);
    let e = engine(dir.path());
    e.drive_rust_workflows().unwrap();
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_dispatch")
            .count(),
        5
    );
}

#[test]
fn an_independent_result_progresses_while_another_step_waits_for_a_human() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    doc["steps"][1]["dependencies"] = json!([]);
    let root = start(&e, doc);
    let policy = rust_policy(&e, 16);
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy}),
    )
    .unwrap();
    for _ in 0..8 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    let view = runtime(&e, &root);
    assert_ne!(view["runtime"]["steps"][0]["status"], "completed");
    assert_eq!(view["runtime"]["steps"][1]["status"], "completed");
    assert_eq!(
        view["steps"][0]["actions"]["accept"]["code"],
        "human_confirmation"
    );
    let state = e.store.snapshot().unwrap();
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_confirmation")
    );
    let before = state
        .governance
        .iter()
        .filter(|r| r.r#type == "workflow_dispatch" || r.r#type == "workflow_decision")
        .count();
    for _ in 0..3 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        before,
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_dispatch" || r.r#type == "workflow_decision")
            .count()
    );
}

fn recovery_root(e: &Engine, effect: &str) -> (String, String) {
    let mut doc = document();
    doc["stages"][0]["default_role_ref"] = json!("software-development.role-analyst:2");
    doc["steps"][0]["executor"] = json!({"type":"agent"});
    doc["steps"][0]["task_instructions"] = json!("Return the declared result for the frozen input");
    doc["scheduling"] = json!({"max_concurrency":2,"max_actions_per_tick":16,"lease_seconds":60,"max_retries":1,"retry_error_codes":["fixture_transient"]});
    let root = start(e, doc);
    cmd(
        e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust"}),
    )
    .unwrap();
    for _ in 0..8 {
        e.drive_rust_workflows().unwrap();
        if !e.pending_workflow_intents().unwrap().is_empty() {
            break;
        }
    }
    let pending = e.pending_workflow_intents().unwrap();
    let intent = pending
        .iter()
        .find(|r| r.data["method"] == "session.open")
        .unwrap();
    let failure: Error=serde_json::from_value(json!({"code":"fixture_transient","message":"Explicit port failure; no input applied","execution_failure":{"kind":"technical","effect":effect}})).unwrap();
    e.observe_workflow_intent(intent, &Err(failure)).unwrap();
    e.evaluate_workflows().unwrap();
    (root, intent.id.clone())
}
#[test]
fn rust_retries_only_known_technical_failures_with_a_durable_source_and_budget() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let (root, source) = recovery_root(&e, "not_applied");
    let before = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(before["failure"]["code"], "fixture_transient");
    assert_eq!(before["failure"]["source_ref"], source);
    for _ in 0..16 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
        if runtime(&e, &root)["runtime"]["steps"][0]["id"] != before["id"] {
            break;
        }
    }
    let after = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_ne!(before["id"], after["id"]);
    assert_eq!(before["inputs"], after["inputs"]);
    assert_eq!(before["input_digest"], after["input_digest"]);
    assert_eq!(after["sequence"], 1);
    e.drive_rust_workflows().unwrap();
    let next = e
        .pending_workflow_intents()
        .unwrap()
        .into_iter()
        .find(|r| r.data["method"] == "session.open")
        .unwrap();
    let failure:Error=serde_json::from_value(json!({"code":"fixture_transient","message":"again","execution_failure":{"kind":"technical","effect":"not_applied"}})).unwrap();
    e.observe_workflow_intent(&next, &Err(failure)).unwrap();
    e.evaluate_workflows().unwrap();
    e.drive_rust_workflows().unwrap();
    let failed = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(failed["id"], after["id"]);
    drop(e);
    let e = engine(dir.path());
    e.drive_rust_workflows().unwrap();
    assert_eq!(runtime(&e, &root)["runtime"]["steps"][0]["id"], after["id"]);
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_execution_history" && r.data["step"] == "one")
            .count(),
        1
    );
    assert_eq!(
        state.configuration(&source).unwrap().data["error"]["code"],
        "fixture_transient"
    );
}
#[test]
fn an_unknown_effect_is_not_retried_even_when_its_code_is_in_policy() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let (root, _) = recovery_root(&e, "unknown");
    let before = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(before["failure"]["effect"], "unknown");
    for _ in 0..4 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    assert_eq!(
        runtime(&e, &root)["runtime"]["steps"][0]["id"],
        before["id"]
    );
    assert!(e.pending_workflow_intents().unwrap().is_empty());
}

#[test]
fn tool_preparation_recovers_through_the_same_known_failure_policy() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"work"}],"steps":[{"key":"capture","name":"capture","stage":"work","executor":{"type":"tool","tool_ref":"builtin-tool-materials-capture:2","arguments":{"material":{"type":"constant","value":{"data":"frozen input"}}}}}]}),
    );
    let policy = json!({"id":{"max_concurrency":2,"max_actions_per_tick":16,"lease_seconds":60,"max_retries":1,"retry_error_codes":["fixture_preparation_failed"]}});
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy["id"]}),
    )
    .unwrap();
    e.drive_rust_workflows().unwrap();
    let failed = e
        .pending_workflow_intents()
        .unwrap()
        .into_iter()
        .find(|r| r.data["method"] == "workflow.tool.execute")
        .unwrap();
    let error = err(
        "fixture_preparation_failed",
        "explicit preparation port rejected before enqueue",
    )
    .technical_not_applied();
    e.observe_workflow_intent(&failed, &Err(error.clone()))
        .unwrap();
    e.evaluate_workflows().unwrap();
    let before = runtime(&e, &root)["runtime"]["steps"][0].clone();
    e.drive_rust_workflows().unwrap();
    e.drive_rust_workflows().unwrap();
    let next = e
        .pending_workflow_intents()
        .unwrap()
        .into_iter()
        .find(|r| r.data["method"] == "workflow.tool.execute")
        .unwrap();
    assert_ne!(failed.definition_id, next.definition_id);
    let command: Command = serde_json::from_value(next.data["command"].clone()).unwrap();
    let request = e.configured_platform_request(&command).unwrap().unwrap();
    let result = e.enqueue_platform_tool(&command, &request);
    e.observe_workflow_intent(&next, &result).unwrap();
    e.drive_platform_tools().unwrap();
    for _ in 0..4 {
        e.evaluate_workflows().unwrap();
        e.drive_rust_workflows().unwrap();
    }
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
    let state = e.store.snapshot().unwrap();
    assert_eq!(
        state.configuration(&failed.id).unwrap().data["error"],
        json!(error)
    );
    let history = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_execution_history" && r.definition_id == before["id"])
        .unwrap();
    assert_eq!(history.data["failure"]["source_ref"], failed.id);
    assert_eq!(history.data["session_round"], 1);
    let final_step = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(final_step["session_round"], 2);
    assert_eq!(
        final_step["step_session_id"],
        history.data["step_session_id"]
    );
    assert_eq!(final_step["previous_execution_id"], history.data["id"]);
    let budget = runtime(&e, &root);
    let key = devdesk_core::concurrency::ResourceKey::new(
        "workflow_repair_history",
        json!([
            budget["runtime"]["project_id"],
            format!("{root}:{}", before["node_id"].as_str().unwrap())
        ])
        .to_string(),
    );
    let retries = e
        .store
        .read_resources(&[key])
        .unwrap()
        .remove(0)
        .value
        .unwrap();
    assert_eq!(retries[0]["record"]["phase"], "driver");
    assert_eq!(
        retries[0]["record"]["source_failure"]["source_ref"],
        failed.id
    );
    assert!(retries[0]["started"].is_number());
    assert_eq!(retries[0]["result"]["status"], "succeeded");
    assert!(
        e.observe_workflow_intent(&failed, &Ok(json!({"id":"late-fabricated-result"})))
            .is_err()
    );
}

#[test]
fn an_unknown_worker_reserves_its_root_capacity_until_reconciliation() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let mut doc = document();
    doc["stages"][0]["default_role_ref"] = json!("software-development.role-analyst:2");
    for step in doc["steps"].as_array_mut().unwrap() {
        step["executor"] = json!({"type":"agent"});
        step["task_instructions"] = json!("Respect the frozen task");
        step["dependencies"] = json!([]);
    }
    let root = start(&e, doc);
    let policy = json!({"id":{"max_concurrency":1,"max_actions_per_tick":16,"lease_seconds":60,"max_retries":1,"retry_error_codes":["fixture_unknown"]}});
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy["id"]}),
    )
    .unwrap();
    e.drive_rust_workflows().unwrap();
    let first = e.pending_workflow_intents().unwrap();
    assert_eq!(first.len(), 1);
    e.observe_workflow_intent(
        &first[0],
        &Err(err("fixture_unknown", "outcome unavailable").technical_unknown()),
    )
    .unwrap();
    e.evaluate_workflows().unwrap();
    for _ in 0..3 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    let view = runtime(&e, &root);
    let granted = first[0].definition_id.as_str();
    let steps = view["runtime"]["steps"].as_array().unwrap();
    let status_by_step = steps
        .iter()
        .map(|step| (&step["step"], &step["status"]))
        .collect::<Vec<_>>();
    assert_eq!(
        steps.iter().find(|s| s["id"] == granted).unwrap()["status"],
        "needs_reconciliation"
    );
    assert!(
        steps
            .iter()
            .filter(|s| s["id"] != granted)
            .all(|s| s["status"] == "queued"),
        "{status_by_step:?}"
    );
    assert!(e.pending_workflow_intents().unwrap().is_empty());
}

fn agent_steps(count: usize, max_concurrency: usize) -> Value {
    let steps = (0..count)
        .map(|n| {
            json!({"key":format!("s{n}"),"name":format!("步骤 {n}"),"stage":"work",
                "executor":{"type":"agent"},"task_instructions":"Respect the frozen task"})
        })
        .collect::<Vec<_>>();
    json!({"schema_version":6,
        "stages":[{"key":"work","name":"工作","default_role_ref":"software-development.role-analyst:2"}],
        "steps":steps,
        "scheduling":{"max_concurrency":max_concurrency,"max_actions_per_tick":16,"lease_seconds":60}})
}

fn step_status(e: &Engine, root: &str, key: &str) -> String {
    runtime(e, root)["runtime"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["step"] == key)
        .unwrap()["status"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn a_dispatch_without_a_free_slot_waits_and_starts_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let root = start(&e, agent_steps(3, 1));
    let dispatch = |key: &str| {
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":key}),
        )
    };
    dispatch("s0").unwrap();
    let queued = dispatch("s1").unwrap();
    assert_eq!(queued["status"], "queued");
    // Asking again joins the same place in the queue.
    assert_eq!(dispatch("s1").unwrap()["status"], "queued");
    dispatch("s2").unwrap();
    e.evaluate_workflows().unwrap();
    assert_eq!(step_status(&e, &root, "s0"), "running");
    assert_eq!(step_status(&e, &root, "s1"), "queued");
    let entries = || {
        e.store
            .snapshot()
            .unwrap()
            .governance
            .into_iter()
            .filter(|row| row.r#type == "workflow_dispatch_queue")
            .collect::<Vec<_>>()
    };
    assert_eq!(entries().len(), 2);

    // The slot is released; nobody dispatches again.
    let intent = e.pending_workflow_intents().unwrap().remove(0);
    e.observe_workflow_intent(
        &intent,
        &Err(err("fixture_failed", "stopped").technical_not_applied()),
    )
    .unwrap();
    e.evaluate_workflows().unwrap();
    e.evaluate_workflows().unwrap();
    assert_ne!(step_status(&e, &root, "s0"), "running");
    assert_eq!(step_status(&e, &root, "s1"), "running");
    assert_eq!(step_status(&e, &root, "s2"), "queued");
    let started = entries()
        .into_iter()
        .find(|row| row.data["status"] == "closed")
        .unwrap();
    assert_eq!(started.data["dispatched"], true);
    // The decision that starts the step is the caller's own.
    let state = e.store.snapshot().unwrap();
    let decision = state
        .configuration(started.data["decision_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(decision.data["actor"]["kind"], "human");
    let source = state
        .governance
        .iter()
        .find(|row| row.r#type == "workflow_dispatch" && row.definition_id == started.definition_id)
        .unwrap();
    assert_eq!(source.data["decision_id"], decision.id);
    assert_eq!(e.pending_workflow_intents().unwrap().len(), 1);
}

#[test]
fn a_queued_dispatch_ends_with_its_workflow() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let root = start(&e, agent_steps(2, 1));
    for key in ["s0", "s1"] {
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":key}),
        )
        .unwrap();
    }
    cmd(&e, "workflow.cancel", Some(&root), json!({"reason":"stop"})).unwrap();
    e.evaluate_workflows().unwrap();
    let state = e.store.snapshot().unwrap();
    let entry = state
        .governance
        .iter()
        .find(|row| row.r#type == "workflow_dispatch_queue")
        .unwrap();
    assert_eq!(entry.data["status"], "closed");
    assert!(entry.data["dispatched"].is_null());
}

#[test]
fn parallel_dispatches_do_not_fail_on_versions_the_caller_never_stated() {
    let dir = tempfile::tempdir().unwrap();
    let e = Arc::new(engine(dir.path()));
    let root = start(&e, agent_steps(6, 8));
    let view = runtime(&e, &root)["runtime"].clone();
    let revision = e
        .store
        .snapshot()
        .unwrap()
        .configuration(&root)
        .unwrap()
        .revision;
    let barrier = Arc::new(std::sync::Barrier::new(6));
    let threads = view["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| {
            let (e, barrier) = (e.clone(), barrier.clone());
            let command = Command {
                command_id: id(),
                target: Some(root.clone()),
                expected_revision: Some(revision),
                payload: json!({"execution_id":step["id"],"expected_step_revision":1,
                    "plan_revision_id":view["active_plan_revision_id"],
                    "control_version":view["control_version"]}),
            };
            std::thread::spawn(move || {
                barrier.wait();
                e.execute("workflow.step.dispatch", command)
            })
        })
        .collect::<Vec<_>>();
    for thread in threads {
        thread.join().unwrap().unwrap();
    }
    assert_eq!(e.pending_workflow_intents().unwrap().len(), 6);
    // A version the caller did state still comes back at once.
    let stale = Command {
        command_id: id(),
        target: Some(root.clone()),
        expected_revision: Some(revision),
        payload: json!({"execution_id":view["steps"][0]["id"],"expected_step_revision":1,
            "plan_revision_id":view["active_plan_revision_id"],
            "control_version":view["control_version"]}),
    };
    assert_eq!(
        e.execute("workflow.step.dispatch", stale).unwrap_err().code,
        "revision_conflict"
    );
}

/// A running root with three bound works, at most two at a time. A waits for a person. Each
/// member carries `data` as the domain registered it.
fn three_bound_works(e: &Engine, data: [Value; 3]) -> (Id, [Id; 3], Vec<Id>) {
    let anchor = start(e, document());
    let project = runtime(e, &anchor)["runtime"]["project_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let parent_entity = id();
    e.write_domain_entity(
        "fixture-digest",
        &BTreeMap::new(),
        &Command {
            command_id: id(),
            target: Some(parent_entity.clone()),
            expected_revision: Some(0),
            payload: json!({
                "type_ref": "fixture.feature:1",
                "data": {"title": "bound entities"},
                "relations": {},
            }),
        },
        &InvocationContext::human(Some(project.clone())),
    )
    .unwrap();
    let members_ids = [id(), id(), id()];
    for (index, member_id) in members_ids.iter().enumerate() {
        e.write_domain_entity(
            "fixture-digest",
            &BTreeMap::new(),
            &Command {
                command_id: id(),
                target: Some(member_id.clone()),
                expected_revision: Some(0),
                payload: json!({
                    "type_ref": "fixture.task:1",
                    "data": {"title": format!("Item {index}")},
                    "relations": {},
                }),
            },
            &InvocationContext::human(Some(project.clone())),
        )
        .unwrap();
    }
    let item = cmd(e, "delivery_type.create", None, json!({"name":"bound item","spec_refs":["fixture-spec:1"],"data":{"format":"json","content_schema":{"type":"object"}}})).unwrap();
    let items = cmd(e, "delivery_type.create", None, json!({"name":"bound items","spec_refs":["fixture-spec:1"],"data":{"format":"json","content_schema":{"type":"array","items":{"type":"object"}}}})).unwrap();
    let draft = cmd(e, "workflow.create", None, json!({"name":"bound child","document":{"schema_version":900,"stages":[{"key":"work","name":"work"}],"inputs":{"item":{"delivery_ref":item["id"]}},"steps":[
        {"key":"gate","name":"A waits for a Human","stage":"work","executor":{"type":"control"},"condition":{"op":"equals","source":{"step":"$input","port":"item","pointer":"/key"},"value":"A"},"confirmation":"human"},
        {"key":"finish","name":"complete item","stage":"work","dependencies":["gate"],"executor":{"type":"control"}}
    ]}})).unwrap();
    let child = cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let draft = cmd(e, "workflow.create", None, json!({"name":"three bound entities","document":{"schema_version":901,"stages":[{"key":"work","name":"work"}],"inputs":{"owner":{"delivery_ref":item["id"]},"items":{"delivery_ref":items["id"]}},"steps":[{"key":"members","name":"members","stage":"work","executor":{"type":"workflow","workflow_ref":child["id"],"work_binding":{"input":"item","pointer":"/work_ref"},"foreach":{"source":{"step":"$input","port":"items"},"item_input":"item","max_concurrency":2,"min_items":3}}}]}})).unwrap();
    let parent = cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let members: Vec<_> = [0, 1, 2]
        .into_iter()
        .map(|index| {
            json!({
                "key": (["A", "B", "C"][index]),
                "id": members_ids[index],
                "data": data[index],
                "work_ref": {"kind": "entity", "id": members_ids[index], "project": project},
            })
        })
        .collect();
    let binding = DomainWorkflowBinding {
        digest: "fixture-digest".into(),
        owner_type: "fixture.feature:1".into(),
        input: "owner".into(),
        outputs: BTreeMap::new(),
    };
    let root = e
        .start_domain_workflow(
            &Command {
                command_id: id(),
                target: Some(parent_entity.clone()),
                expected_revision: Some(1),
                payload: json!({
                    "orchestration":{"mode":"manual"},"workflow_ref": parent["id"],
                    "role_agent_bindings": {},
                    "inputs": {"items": members},
                }),
            },
            &binding,
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    cmd(
        e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"members"}),
    )
    .unwrap();
    e.evaluate_workflows().unwrap();
    let state = e.store.snapshot().unwrap();
    let children: Vec<_> = members_ids
        .iter()
        .map(|member| {
            state
                .governance
                .iter()
                .find(|row| {
                    row.r#type == "workflow_instance"
                        && row.data["root_instance_id"] == root
                        && row.data["owner_id"] == *member
                })
                .unwrap()
                .id
                .clone()
        })
        .collect();
    let policy = rust_policy(e, 16);
    cmd(
        e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust","policy_ref":policy}),
    )
    .unwrap();
    (root, members_ids, children)
}

#[test]
fn one_root_schedules_three_bound_entities_with_concurrency_and_human_gate() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let (root, members_ids, children) = three_bound_works(&e, [json!({}), json!({}), json!({})]);
    let tick = || {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    };
    for _ in 0..96 {
        tick();
        if runtime(&e, &children[0])["runtime"]["steps"][0]["status"] == "waiting_confirmation"
            && runtime(&e, &children[2])["runtime"]["status"] == "completed"
        {
            break;
        }
    }
    let view = runtime(&e, &children[0]);
    assert_eq!(
        view["runtime"]["steps"][0]["status"],
        "waiting_confirmation"
    );
    let inbox = e.workflow_driver_query(&json!({"id":root})).unwrap();
    assert!(
        inbox["approvals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["instance_id"] == children[0] && a["owner_id"] == members_ids[0])
    );
    let gate = &view["runtime"]["steps"][0];
    cmd(&e, "workflow.step.confirm", Some(&children[0]), json!({"step":"gate","input_digest":gate["input_digest"],"outputs":gate["outputs"],"reason":"Fixture Human signs the exact waiting gate"})).unwrap();
    for _ in 0..128 {
        tick();
        if runtime(&e, &root)["runtime"]["status"] == "completed" {
            break;
        }
    }
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
    for child in &children {
        assert_eq!(runtime(&e, child)["runtime"]["status"], "completed");
    }
}

/// C comes after A, which waits for a person. The free slot goes to B and stays empty then.
#[test]
fn a_bound_work_starts_after_the_ones_it_depends_on() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let member = |key: &str, after: &[&str]| json!({"key":key,"dependencies":after});
    // A name from outside the collection was dealt with earlier.
    let (root, _, children) = three_bound_works(
        &e,
        [
            member("A", &[]),
            member("B", &["earlier"]),
            member("C", &["A", "B"]),
        ],
    );
    let status = |child: &Id| runtime(&e, child)["runtime"]["status"].clone();
    let untouched = |child: &Id| {
        let view = runtime(&e, child);
        view["runtime"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|step| step["status"] == "queued" || step["status"] == "pending")
    };
    for _ in 0..96 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
    }
    let view = runtime(&e, &children[0]);
    let gate = &view["runtime"]["steps"][0];
    assert_eq!(gate["status"], "waiting_confirmation");
    assert_eq!(status(&children[1]), "completed");
    assert!(untouched(&children[2]), "{}", runtime(&e, &children[2]));
    // A manager that asks for it is told that it waits in the queue.
    let first = runtime(&e, &children[2])["runtime"]["steps"][0]["step"].clone();
    let asked = cmd(
        &e,
        "workflow.step.dispatch",
        Some(&children[2]),
        json!({"step":first}),
    );
    assert!(
        asked
            .as_ref()
            .is_ok_and(|reply| reply["status"] == "queued")
            || asked
                .as_ref()
                .is_err_and(|error| error.code == "foreach_capacity"),
        "{asked:?}"
    );
    assert!(untouched(&children[2]));
    cmd(&e, "workflow.step.confirm", Some(&children[0]), json!({"step":"gate","input_digest":gate["input_digest"],"outputs":gate["outputs"],"reason":"Fixture Human signs the exact waiting gate"})).unwrap();
    for _ in 0..128 {
        e.drive_rust_workflows().unwrap();
        e.evaluate_workflows().unwrap();
        if status(&root) == "completed" {
            break;
        }
    }
    assert_eq!(status(&children[2]), "completed");
    assert_eq!(status(&root), "completed");
}

#[test]
fn scheduling_adoption_updates_driver_and_budget_from_the_new_workflow_revision() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let root = start(&e, document());
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"rust"}),
    )
    .unwrap();
    configuration_fixture::scheduling(&e,&root,&json!({"max_concurrency":1,"max_actions_per_tick":2,"agent":{"max_turns_per_wakeup":3,"max_tool_calls_per_turn":12,"timeout_seconds":90}})).unwrap();
    let view = e.workflow_driver_query(&json!({"id":root})).unwrap();
    assert_eq!(view["driver"]["data"]["policy"]["max_actions_per_tick"], 2);
    assert_eq!(
        view["driver"]["data"]["policy"]["agent"]["max_turns_per_wakeup"],
        3
    );
}

#[test]
fn native_manager_prepares_human_request_waits_and_resumes_from_the_decision_alone() {
    assert_native_human_gate(false);
}

#[test]
fn native_manager_can_wait_for_the_exact_execution_before_human_signature() {
    assert_native_human_gate(true);
}

#[test]
fn native_manager_can_wait_for_a_platform_execution_with_a_same_id_call() {
    assert_native_human_gate_with_platform(true, true);
}

/// Managers name steps, prefix IDs and list event names. None of it changes what
/// wakes them, so none of it may cost them another call.
#[test]
fn native_wait_takes_step_names_and_leaves_out_unknown_words() {
    for given in ["instance", "step", "word"] {
        let directory = tempfile::tempdir().unwrap();
        let mut e = engine(directory.path());
        let mut doc = document();
        doc["steps"][0]["confirmation"] = json!("human");
        let key = doc["steps"][0]["key"].as_str().unwrap().to_owned();
        let root = start(&e, doc);
        let target = match given {
            "instance" => format!("instance:{root}"),
            "step" => key.clone(),
            _ => "human_decision_request".into(),
        };
        e.harness = Arc::new(NativeManager {
            human: true,
            wait_target: Some(target.clone()),
            ..Default::default()
        });
        cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
        cmd(
            &e,
            "workflow.driver.select",
            Some(&root),
            json!({"mode":"agent-workflow"}),
        )
        .unwrap();
        let settled = (0..30).find_map(|_| {
            drive_manager(&e);
            let state = e.store.snapshot().unwrap();
            let call = state.governance.iter().find(|record| {
                record.r#type == "controller_tool_call"
                    && record.data["method"] == "workflow.controller.wait"
                    && ["succeeded", "failed"]
                        .iter()
                        .any(|s| record.data["status"] == *s)
            })?;
            let manager = state
                .governance
                .iter()
                .find(|record| record.r#type == "workflow_controller")?;
            Some((call.data.clone(), manager.data["checkpoint"].clone()))
        });
        let (call, checkpoint) = settled.unwrap_or_else(|| panic!("{given}: no wait"));
        assert_eq!(call["status"], "succeeded", "{given}: {}", call["error"]);
        let noted = checkpoint["waiting_for"].as_array().unwrap();
        match given {
            "instance" => assert_eq!(noted, &[json!(root)]),
            "step" => assert!(noted.len() == 1 && noted[0] != json!(key)),
            _ => {
                assert!(noted.is_empty());
                assert!(call.to_string().contains("waiting_for_ignored"));
            }
        }
    }
}

#[test]
fn native_manager_cannot_wait_for_another_roots_platform_execution() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let mut doc = document();
    doc["steps"][0]["executor"] = json!({"type":"tool","tool_ref":"builtin-tool-materials-capture:2","arguments":{"material":{"type":"constant","value":{"data":"foreign root input"}}}});
    let foreign = start(&e, doc);
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&foreign),
        json!({"step":"one"}),
    )
    .unwrap();
    for _ in 0..3 {
        drive_manager(&e);
    }
    let execution = runtime(&e, &foreign)["runtime"]["steps"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "platform_call" && r.id == execution)
    );
    e.harness = Arc::new(NativeManager {
        human: true,
        wait_target: Some(execution),
        ..Default::default()
    });
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    let root = start(&e, doc);
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    for _ in 0..30 {
        drive_manager(&e);
        let state = e.store.snapshot().unwrap();
        if let Some(call) = state.governance.iter().find(|r| {
            r.r#type == "controller_tool_call"
                && r.data["method"] == "workflow.controller.wait"
                && r.data["status"] == "failed"
        }) {
            assert_eq!(call.data["error"]["message"], "等待对象不属于当前根实例");
            return;
        }
    }
    panic!("foreign-root execution wait was not explicitly rejected");
}

fn assert_native_human_gate(wait_for_execution: bool) {
    assert_native_human_gate_with_platform(wait_for_execution, false);
}

fn assert_native_human_gate_with_platform(wait_for_execution: bool, platform: bool) {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    e.harness = Arc::new(NativeManager {
        human: true,
        wait_for_execution,
        ..Default::default()
    });
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    if platform {
        doc["steps"][0]["executor"] = json!({"type":"tool","tool_ref":"builtin-tool-materials-capture:2","arguments":{"material":{"type":"constant","value":{"data":"frozen input"}}}});
    }
    let root = start(&e, doc);
    cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    for _ in 0..30 {
        drive_manager(&e);
        if e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_controller" && r.data["run_state"] == "waiting")
        {
            break;
        }
    }
    let state = e.store.snapshot().unwrap();
    if platform {
        let view = runtime(&e, &root);
        let execution = view["runtime"]["steps"][0]["id"].as_str().unwrap();
        assert!(
            state
                .governance
                .iter()
                .any(|r| r.r#type == "platform_call" && r.id == execution)
        );
    }
    assert!(
        state
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_controller" && r.data["run_state"] == "waiting")
    );
    let request = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_pending_decision")
        .unwrap();
    assert_eq!(request.data["actor"]["kind"], "controller");
    assert_eq!(
        request.data["request"]["interaction"]["title"],
        "确认夹具控制结果"
    );
    let waiting = runtime(&e, &root);
    assert_eq!(
        waiting["runtime"]["steps"][0]["status"],
        "waiting_confirmation"
    );
    assert_eq!(waiting["runtime"]["steps"][1]["status"], "queued");
    assert!(
        !state
            .governance
            .iter()
            .any(|r| r.r#type == "controller_input")
    );
    cmd(
        &e,
        "workflow.decision.resolve",
        Some(&request.id),
        json!({"approved":true,"reason":"Explicit fixture Human signs this exact result"}),
    )
    .unwrap();
    let signed = runtime(&e, &root);
    assert_eq!(
        signed["runtime"]["steps"][0]["status"], "waiting_confirmation",
        "a Human decision must leave business acceptance to the manager"
    );
    assert!(
        !e.store.snapshot().unwrap().governance.iter().any(|row| {
            row.r#type == "workflow_decision"
                && row.data["operation"] == "accept"
                && row.data["execution_id"] == waiting["runtime"]["steps"][0]["id"]
        }),
        "signing must not create an acceptance decision"
    );
    for _ in 0..40 {
        drive_manager(&e);
        if runtime(&e, &root)["runtime"]["status"] == "completed" {
            break;
        }
    }
    assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
    let final_state = e.store.snapshot().unwrap();
    assert!(
        !final_state
            .governance
            .iter()
            .any(|r| r.r#type == "controller_input")
    );
    assert!(
        final_state
            .governance
            .iter()
            .any(|r| r.r#type == "controller_tool_call"
                && r.data["method"] == "workflow.controller.wait"
                && r.data["status"] == "succeeded")
    );
    for row in final_state
        .governance
        .iter()
        .filter(|r| r.r#type == "workflow_decision")
    {
        if row.data["operation"] == "start" {
            assert_eq!(row.data["actor"]["kind"], "human");
            continue;
        }
        assert_eq!(row.data["actor"]["kind"], "controller");
    }
}

#[test]
fn wait_registration_rechecks_concurrent_events_without_replaying_business_actions() {
    use devdesk_core::concurrency::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct WaitRace {
        inner: Arc<dyn ProjectStore>,
        root: String,
        budget: usize,
        attempts: AtomicUsize,
        revoke: bool,
    }
    delegate_aux_store_ports!(WaitRace);
    impl ResourceCommitStore for WaitRace {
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
            if prepared.command_id.ends_with(":action")
                && matches!(
                    prepared.result["status"].as_str(),
                    Some("waiting" | "pending_events")
                )
            {
                let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
                if attempt < self.budget {
                    let identity = format!("fixture-wait-event-{attempt}");
                    let event = ResourceKey::new("event_entry", &identity);
                    self.inner.submit_changes(&PreparedChangeSet { command_id:identity.clone(), fingerprint:identity, read_set:ReadSet::new(vec![ResourceVersion { resource:event.clone(), revision:0 }])?, changes:vec![ResourceChange {resource:event,value:json!({"target":self.root,"kind":"workflow.runtime","detail":json!({"root_instance_id":self.root,"instance_id":self.root,"change":{"kind":"fixture.concurrent_observation"}}).to_string(),"time":1})}], result:Value::Null,time:1 })?;
                    if self.revoke {
                        self.inner.seed_fixture_state(None, &mut |state| {
                            let row = state
                                .governance
                                .iter_mut()
                                .find(|r| {
                                    r.r#type == "workflow_controller"
                                        && r.data["root_instance_id"] == self.root
                                })
                                .unwrap();
                            row.data["epoch"] = json!(row.data["epoch"].as_u64().unwrap() + 1);
                            row.revision += 1;
                            row.content_hash = content_digest(&row.refs, &row.data);
                            Ok(Value::Null)
                        })?;
                    }
                }
            }
            self.inner.submit_changes(prepared)
        }
    }
    for (budget, revoke, expected_attempts, success) in [
        (1, false, 2, true),
        (15, false, 16, true),
        (99, false, 16, false),
        (1, true, 1, false),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let mut e = engine(directory.path());
        e.harness = Arc::new(NativeManager {
            human: true,
            ..Default::default()
        });
        let mut doc = document();
        doc["steps"][0]["confirmation"] = json!("human");
        let root = start(&e, doc);
        cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
        cmd(
            &e,
            "workflow.driver.select",
            Some(&root),
            json!({"mode":"agent-workflow"}),
        )
        .unwrap();
        let race = Arc::new(WaitRace {
            inner: e.store.clone(),
            root: root.clone(),
            budget,
            attempts: AtomicUsize::new(0),
            revoke,
        });
        e.store = race.clone();
        let mut result = None;
        for _ in 0..35 {
            e.drive_controllers().unwrap();
            for intent in e.pending_workflow_intents().unwrap() {
                let method = intent.data["method"].as_str().unwrap();
                let command: Command =
                    serde_json::from_value(intent.data["command"].clone()).unwrap();
                let fingerprint = command_fingerprint(method, &command);
                let result = workflow_intents::execute(&e, method, command, &fingerprint);
                e.observe_workflow_intent(&intent, &result).unwrap();
                result.unwrap();
            }
            e.drive_platform_tools().unwrap();
            if let Err(error) = e.tick(1) {
                assert!(
                    revoke && race.attempts.load(Ordering::SeqCst) > 0 && error.code == "blocked",
                    "{error}"
                );
            }
            let state = e.store.snapshot().unwrap();
            if let Some(call) = state.governance.iter().find(|r| {
                r.r#type == "controller_tool_call"
                    && r.data["method"] == "workflow.controller.wait"
                    && ["succeeded", "failed"].contains(&r.data["status"].as_str().unwrap_or(""))
            }) {
                result = Some(call.clone());
                break;
            }
        }
        let call = result.expect("fixture manager issued its actual wait request");
        assert_eq!(race.attempts.load(Ordering::SeqCst), expected_attempts);
        if success {
            assert_eq!(call.data["status"], "succeeded", "{}", call.data);
            assert_eq!(call.data["receipt"]["status"], "pending_events");
            assert!(call.data["receipt"]["pending"].as_u64().unwrap() > 0);
        } else {
            assert_eq!(call.data["status"], "failed", "{}", call.data);
            assert_eq!(
                call.data["error"]["code"],
                if revoke {
                    "blocked"
                } else {
                    "revision_conflict"
                }
            );
        }
        let state = e.store.snapshot().unwrap();
        assert_eq!(
            state
                .governance
                .iter()
                .filter(|r| r.r#type == "workflow_decision" && r.data["operation"] == "dispatch")
                .count(),
            1,
            "wait retry must not perform another business dispatch"
        );
    }
}

#[test]
fn managers_do_not_exhaust_wakeup_or_tool_call_counts_and_keep_human_gates() {
    for legacy_exhausted in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut e = engine(directory.path());
        let harness = Arc::new(NativeManager {
            human: true,
            ..Default::default()
        });
        e.harness = harness.clone();
        let mut doc = document();
        doc["steps"][0]["confirmation"] = json!("human");
        let root = start(&e, doc);
        let mut policy = serde_json::to_value(WorkflowControlPolicy::default()).unwrap();
        policy["max_turns_per_wakeup"] = json!(1);
        policy["max_tool_calls_per_turn"] = json!(1);
        let opened = cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager"),"policy":policy})).unwrap();
        let controller_id = opened["id"].as_str().unwrap().to_owned();
        cmd(
            &e,
            "workflow.driver.select",
            Some(&root),
            json!({"mode":"agent-workflow"}),
        )
        .unwrap();
        e.store
            .seed_fixture_state(None, &mut |s| {
                let row = s
                    .governance
                    .iter_mut()
                    .find(|r| r.id == controller_id)
                    .unwrap();
                let mut data = row.data.clone();
                data["wakeup_turns"] = json!(u64::MAX);
                if legacy_exhausted {
                    data["status"] = json!("budget_exhausted");
                    data["run_state"] = json!("waiting");
                    data["reason"] = json!("编排唤醒预算已耗尽，请恢复或补充指令");
                }
                row.revision += 1;
                row.data = data;
                row.content_hash = content_digest(&row.refs, &row.data);
                Ok(Value::Null)
            })
            .unwrap();
        assert!(
            e.scheduling_hints()
                .unwrap()
                .stages
                .contains(&SchedulingStage::Controllers)
        );
        for _ in 0..40 {
            drive_manager(&e);
            let state = e.store.snapshot().unwrap();
            if state
                .governance
                .iter()
                .any(|r| r.r#type == "workflow_pending_decision")
                && state.configuration(&controller_id).unwrap().data["run_state"] == "waiting"
                && state.turns.iter().all(|t| !t.status.active())
            {
                break;
            }
        }
        let state = e.store.snapshot().unwrap();
        let manager = state.configuration(&controller_id).unwrap();
        assert_eq!(manager.data["status"], "active");
        assert_eq!(manager.data["epoch"], 1);
        assert_eq!(
            runtime(&e, &root)["runtime"]["steps"][0]["status"],
            "waiting_confirmation"
        );
        let decision = state
            .governance
            .iter()
            .find(|r| r.r#type == "workflow_pending_decision")
            .unwrap();
        assert_eq!(decision.data["status"], "pending");
        assert!(
            !state
                .governance
                .iter()
                .any(|r| r.r#type == "workflow_confirmation")
        );
        assert!(harness.replies.lock().unwrap().len() > 1);
        let deliveries = harness.deliveries.lock().unwrap();
        let delivered = deliveries.values().next().unwrap();
        if delivered["bootstrap"] == true {
            assert!(delivered["policy"].get("max_turns_per_wakeup").is_none());
            assert!(delivered["policy"].get("max_tool_calls_per_turn").is_none());
        }
        drop(deliveries);
        cmd(&e,"workflow.decision.resolve",Some(&decision.id),json!({"approved":true,"reason":"Fixture Human explicitly confirms the unchanged exact result"})).unwrap();
        for _ in 0..40 {
            drive_manager(&e);
            if runtime(&e, &root)["runtime"]["status"] == "completed" {
                break;
            }
        }
        assert_eq!(runtime(&e, &root)["runtime"]["status"], "completed");
    }
}

#[test]
fn a_legacy_manager_suspension_recovers_its_original_delegation_after_restart() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let harness = Arc::new(NativeManager {
        segment: true,
        ..Default::default()
    });
    e.harness = harness.clone();
    let root = start(&e, document());
    let opened = cmd(&e,"orchestration.open",Some(&root),json!({"role_ref":"software-development.role-team-manager:2","agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")})).unwrap();
    let controller_id = opened["id"].as_str().unwrap().to_owned();
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    for _ in 0..20 {
        drive_manager_cycle(&e, true, false);
        if e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "controller_tool_call" && r.data["status"] == "prepared")
        {
            break;
        }
    }
    e.drive_controllers().unwrap();
    let state = e.store.snapshot().unwrap();
    let original = state
        .governance
        .iter()
        .find(|r| r.r#type == "workflow_segment" && r.data["status"] == "active")
        .unwrap()
        .clone();
    let session = state.configuration(&controller_id).unwrap().data["session_id"].clone();
    for _ in 0..3 {
        e.tick_conversations(1).unwrap();
    }
    e.store
        .seed_fixture_state(None, &mut |s| {
            for row in s
                .governance
                .iter_mut()
                .filter(|r| r.id == controller_id || r.id == original.id)
            {
                let mut data = row.data.clone();
                if row.id == controller_id {
                    data["status"] = json!("budget_exhausted");
                    data["run_state"] = json!("waiting");
                    data["wakeup_turns"] = json!(8);
                    data["reason"] = json!("编排唤醒预算已耗尽，请恢复或补充指令");
                } else {
                    data["status"] = json!("stopped");
                    data["reason"] = json!("blocked: 原委托决定者已撤权");
                }
                row.revision += 1;
                row.data = data;
                row.content_hash = content_digest(&row.refs, &row.data);
            }
            Ok(Value::Null)
        })
        .unwrap();
    drop(e);
    let mut e = engine(directory.path());
    e.harness = harness;
    e.drive_controllers().unwrap();
    let recovered = e.store.snapshot().unwrap();
    assert!(
        e.scheduling_hints()
            .unwrap()
            .stages
            .contains(&SchedulingStage::Segments),
        "manager={:?}, segment={:?}, driver={:?}, root={:?}",
        recovered.configuration(&controller_id).unwrap().data,
        recovered.configuration(&original.id).unwrap().data,
        recovered
            .governance
            .iter()
            .find(|r| r.r#type == "workflow_driver")
            .unwrap()
            .data,
        recovered.configuration(&root).unwrap().data["status"]
    );
    for _ in 0..20 {
        e.drive_workflow_segments().unwrap();
        if e.store
            .snapshot()
            .unwrap()
            .configuration(&original.id)
            .unwrap()
            .data["status"]
            == "completed"
        {
            break;
        }
    }
    let state = e.store.snapshot().unwrap();
    let segment = state.configuration(&original.id).unwrap();
    assert_eq!(segment.data["status"], "completed");
    assert_eq!(segment.data["actor"], original.data["actor"]);
    assert!(segment.data["operations"].as_u64().unwrap() > 0);
    assert_eq!(
        state.configuration(&controller_id).unwrap().data["session_id"],
        session
    );
    assert_eq!(
        state.configuration(&controller_id).unwrap().data["epoch"],
        1
    );
    assert!(state.events.iter().any(|e| e.kind == "workflow.runtime"
        && e.detail.contains("segment.changed")
        && e.detail.contains(&original.id)));
}

use std::sync::atomic::{AtomicUsize, Ordering};
struct BusyObservation {
    inner: Arc<dyn ProjectStore>,
    remaining: AtomicUsize,
}
delegate_aux_store_ports!(BusyObservation);
impl ResourceCommitStore for BusyObservation {
    fn root(&self) -> String {
        self.inner.root()
    }
    fn snapshot(&self) -> Result<ProjectState> {
        self.inner.snapshot()
    }
    delegated_resource_commit_store!();
    fn submit_changes(
        &self,
        prepared: &concurrency::PreparedChangeSet,
    ) -> Result<concurrency::CommitOutcome> {
        if prepared.command_id.starts_with("platform-observe:")
            && prepared
                .changes
                .iter()
                .any(|change| change.value["type"] == "platform_effect_observation")
            && self
                .remaining
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
        {
            let snapshot = self.inner.snapshot()?;
            assert!(
                snapshot
                    .governance
                    .iter()
                    .any(|r| r.r#type == "platform_effect_intent" && r.data["status"] == "granted")
            );
            return Err(err(
                "storage_busy",
                "Original platform result exists in this caller; its local proof is contended",
            ));
        }
        self.inner.submit_changes(prepared)
    }
}

struct CountingRead(AtomicUsize);
impl ports::DomainReader for CountingRead {
    fn read(&self, _: &str, handler: &str, input: Value) -> Result<Value> {
        assert_eq!(handler, "fixture.recipe");
        assert_eq!(input["material"]["body"], "Original exact Unicode 材料");
        Ok(json!({"sequence": self.0.fetch_add(1, Ordering::SeqCst) + 1, "original":input}))
    }
}

fn pending_domain_read(path: &std::path::Path) -> (Engine, Arc<CountingRead>, String) {
    pending_domain_read_within(path, None)
}

fn pending_domain_read_within(
    path: &std::path::Path,
    seconds: Option<u64>,
) -> (Engine, Arc<CountingRead>, String) {
    let mut e = engine(path);
    let reads = Arc::new(CountingRead(AtomicUsize::new(0)));
    e.domain_reader = Some(reads.clone());
    let tool: SourceDefinition = serde_json::from_value(json!({
        "type":"tool", "identity":"fixture.original-read", "revision":1, "scope":"global", "name":"Original read",
        "data":{"qualified_name":"fixture.original-read","handler":"fixture.recipe","implementation":"domain",
            "input_schema":{"type":"object"},"output_schema":{"type":"object"}}
    })).unwrap();
    e.store
        .seed_fixture_state(None, &mut |state| {
            state.governance.push(tool.clone().into_record()?);
            Ok(Value::Null)
        })
        .unwrap();
    let mut doc = document();
    doc["steps"].as_array_mut().unwrap().truncate(1);
    doc["steps"][0]["executor"] = json!({"type":"tool","tool_ref":"fixture.original-read:1","arguments":{"material":{"type":"constant","value":{"body":"Original exact Unicode 材料"}}}});
    doc["steps"][0]["outputs"] = json!({"result":{"delivery_ref":"fixture-delivery-object:1"}});
    if let Some(seconds) = seconds {
        doc["steps"][0]["budget"] =
            json!({"max_turns":4,"timeout_seconds":seconds,"retry_limit":1});
    }
    let root = start(&e, doc);
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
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
    let result = e.enqueue_prepared_platform_tool(&command, prepared.request(), &prepared);
    e.observe_workflow_intent(&intent, &result).unwrap();
    result.unwrap();
    let busy = Arc::new(BusyObservation {
        inner: e.store.clone(),
        remaining: AtomicUsize::new(17),
    });
    e.store = busy.clone();

    e.drive_platform_tools().unwrap();
    assert_eq!(reads.0.load(Ordering::SeqCst), 1);
    assert!(busy.remaining.load(Ordering::SeqCst) > 0);
    (e, reads, root)
}

#[test]
fn domain_read_never_invents_an_observation_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (e, reads, _) = pending_domain_read(dir.path());
    drop(e);
    let mut reopened = engine(dir.path());
    reopened.domain_reader = Some(reads.clone());
    reopened.drive_platform_tools().unwrap();
    let state = reopened.store.snapshot().unwrap();
    let call = state
        .governance
        .iter()
        .find(|r| r.r#type == "platform_call")
        .unwrap();
    assert_eq!(call.data["status"], "needs_reconciliation");
    assert_eq!(call.data["error"]["code"], "needs_reconciliation");
    assert_eq!(reads.0.load(Ordering::SeqCst), 1);
}

/// Nothing recorded whether the read took effect, and looking again finds no more. The person
/// who found out says so, and the step goes on.
#[test]
fn a_platform_step_without_a_receipt_goes_on_with_what_a_person_found_out() {
    for resolution in ["not_applied", "applied"] {
        let dir = tempfile::tempdir().unwrap();
        let (e, reads, root) = pending_domain_read(dir.path());
        drop(e);
        let mut e = engine(dir.path());
        e.domain_reader = Some(reads.clone());
        settle(&e);
        let stuck = runtime(&e, &root)["runtime"]["steps"][0].clone();
        assert_eq!(stuck["status"], "needs_reconciliation", "{stuck}");
        let rule = |payload: Value| {
            let mut data = json!({"step":"one","execution_id":stuck["id"],"reason":"人工核对"});
            for (key, value) in payload.as_object().unwrap() {
                data[key] = value.clone();
            }
            let sent = cmd(&e, "workflow.step.reconcile", Some(&root), data);
            settle(&e);
            sent
        };
        rule(json!({})).unwrap();
        let again = runtime(&e, &root)["runtime"]["steps"][0].clone();
        assert_eq!(again["status"], "needs_reconciliation", "{again}");
        assert!(rule(json!({"resolution":resolution})).is_err(), "没有依据");
        rule(json!({"resolution":resolution,"evidence":"目标系统里没有这条记录"})).unwrap();
        let ruled = runtime(&e, &root)["runtime"]["steps"][0].clone();
        assert_eq!(ruled["status"], "failed", "{ruled}");
        assert_eq!(ruled["failure"]["code"], "human_effect_decision");
        assert_eq!(ruled["failure"]["effect"], resolution);
        let retried = cmd(
            &e,
            "workflow.step.retry",
            Some(&root),
            json!({"step":"one","execution_id":stuck["id"],"reason":"重做"}),
        );
        settle(&e);
        if resolution == "applied" {
            assert!(retried.is_err(), "已生效的操作不能重做");
            continue;
        }
        retried.unwrap();
        let steps = runtime(&e, &root)["runtime"]["steps"].clone();
        let last = steps.as_array().unwrap().last().unwrap().clone();
        assert_ne!(last["id"], stuck["id"], "{steps}");
    }
}

#[test]
fn domain_read_journal_is_scoped_to_its_original_store() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let (mut e, reads, _) = pending_domain_read(dir.path());
    // The copy has the same project, call id, input and immutable grant.
    // Only its storage root differs. It has never observed the actual read.
    drop(SqliteStore::open_fixture(other.path()).unwrap());
    let db = rusqlite::Connection::open(dir.path().join("project.sqlite3")).unwrap();
    db.backup(
        rusqlite::MAIN_DB,
        other.path().join("project.sqlite3"),
        None::<fn(rusqlite::backup::Progress)>,
    )
    .unwrap();
    drop(db);
    fn copy_files(src: &std::path::Path, dst: &std::path::Path) {
        if !src.is_dir() {
            return;
        }
        std::fs::create_dir_all(dst).unwrap();
        for entry in std::fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let target = dst.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_files(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }
    copy_files(&dir.path().join("payloads"), &other.path().join("payloads"));
    let original = e.store.clone();
    e.store = Arc::new(SqliteStore::open_fixture(other.path()).unwrap());
    e.drive_platform_tools().unwrap();
    let status = |e: &Engine| {
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .find(|r| r.r#type == "platform_call")
            .unwrap()
            .data["status"]
            .clone()
    };
    assert_eq!(status(&e), "needs_reconciliation");
    e.store = original;
    for _ in 0..6 {
        e.drive_platform_tools().unwrap();
    }
    assert_eq!(status(&e), "succeeded");
    assert_eq!(reads.0.load(Ordering::SeqCst), 1);
}

#[test]
fn domain_read_retained_before_stop_does_not_authorize_acceptance() {
    let dir = tempfile::tempdir().unwrap();
    let (e, reads, root) = pending_domain_read(dir.path());
    let execution = runtime(&e, &root)["runtime"]["steps"][0]["id"].clone();
    cmd(
        &e,
        "workflow.execution.stop",
        Some(&root),
        json!({"execution_id":execution,"reason":"stop before durable admission"}),
    )
    .unwrap();
    for _ in 0..6 {
        e.drive_platform_tools().unwrap();
    }
    let state = e.store.snapshot().unwrap();
    let call = state
        .governance
        .iter()
        .find(|r| r.r#type == "platform_call")
        .unwrap();
    assert_eq!(call.data["status"], "needs_reconciliation");
    assert!(
        state
            .governance
            .iter()
            .any(|r| r.r#type == "platform_receipt_rejection")
    );
    assert!(
        state
            .governance
            .iter()
            .any(|r| r.r#type == "platform_effect_observation"
                && r.data["result"]["Ok"]["sequence"] == 1)
    );
    assert_eq!(reads.0.load(Ordering::SeqCst), 1);
}

fn settle(e: &Engine) {
    for _ in 0..24 {
        e.drive_platform_tools().unwrap();
        e.evaluate_workflows().unwrap();
    }
}

#[test]
fn a_result_finished_when_the_time_limit_stopped_the_step_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (e, reads, root) = pending_domain_read_within(dir.path(), Some(1));
    std::thread::sleep(std::time::Duration::from_millis(1200));
    settle(&e);
    let execution = runtime(&e, &root)["runtime"]["steps"][0]["id"].clone();
    cmd(
        &e,
        "workflow.step.reconcile",
        Some(&root),
        json!({"step":"one","execution_id":execution,"reason":"核对原执行"}),
    )
    .unwrap();
    settle(&e);
    let step = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(step["status"], "awaiting_acceptance", "{step}");
    assert!(step["failure"].is_null(), "{step}");
    let state = e.store.snapshot().unwrap();
    let kinds = |kind: &str| state.governance.iter().filter(|r| r.r#type == kind).count();
    assert_eq!(kinds("workflow_stop"), 1);
    assert_eq!(kinds("workflow_stop_reconciliation"), 1);
    assert_eq!(reads.0.load(Ordering::SeqCst), 1);
}

#[test]
fn retrying_a_step_stopped_by_a_person_takes_over_its_finished_result() {
    let dir = tempfile::tempdir().unwrap();
    let (e, reads, root) = pending_domain_read(dir.path());
    let execution = runtime(&e, &root)["runtime"]["steps"][0]["id"].clone();
    cmd(
        &e,
        "workflow.execution.stop",
        Some(&root),
        json!({"execution_id":execution,"reason":"人先停下"}),
    )
    .unwrap();
    settle(&e);
    let seen = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(seen["status"], "needs_reconciliation", "{seen}");
    cmd(
        &e,
        "workflow.step.reconcile",
        Some(&root),
        json!({"step":"one","execution_id":execution,"reason":"核对原执行"}),
    )
    .unwrap();
    settle(&e);
    let stopped = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(stopped["status"], "cancelled", "{stopped}");
    assert_eq!(stopped["failure"]["code"], "observed_after_stop");
    cmd(
        &e,
        "workflow.step.retry",
        Some(&root),
        json!({"step":"one","execution_id":execution,"reason":"继续使用原结果"}),
    )
    .unwrap();
    settle(&e);
    let step = runtime(&e, &root)["runtime"]["steps"][0].clone();
    assert_eq!(step["id"], execution);
    assert_eq!(step["status"], "awaiting_acceptance", "{step}");
    assert_eq!(reads.0.load(Ordering::SeqCst), 1);
}

#[test]
fn domain_read_preserves_the_first_result_across_busy_scheduler_turns() {
    let dir = tempfile::tempdir().unwrap();
    let (e, reads, _) = pending_domain_read(dir.path());
    for _ in 0..6 {
        e.drive_platform_tools().unwrap();
    }
    let state = e.store.snapshot().unwrap();
    let call = state
        .governance
        .iter()
        .find(|r| r.r#type == "platform_call")
        .unwrap();
    assert_eq!(call.data["status"], "succeeded", "{}", call.data["error"]);
    assert_eq!(reads.0.load(Ordering::SeqCst), 1);
    assert_eq!(call.data["receipt"]["sequence"], 1);
    assert_eq!(
        call.data["receipt"]["original"]["material"]["body"],
        "Original exact Unicode 材料"
    );
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "platform_effect_observation")
            .count(),
        1
    );
}

#[test]
fn local_platform_observation_contention_retains_the_granted_result() {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    let mut doc = document();
    doc["steps"].as_array_mut().unwrap().truncate(1);
    doc["steps"][0]["executor"] = json!({"type":"tool","tool_ref":"builtin-tool-materials-capture:2","arguments":{"material":{"type":"constant","value":{"body":"Original exact Unicode 材料"}}}});
    doc["steps"][0]["outputs"] = json!({"result":{"delivery_ref":"fixture-delivery-object:1"}});
    let root = start(&e, doc);
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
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
    let result = e.enqueue_prepared_platform_tool(&command, prepared.request(), &prepared);
    e.observe_workflow_intent(&intent, &result).unwrap();
    result.unwrap();
    let busy = Arc::new(BusyObservation {
        inner: e.store.clone(),
        remaining: AtomicUsize::new(3),
    });
    e.store = busy.clone();
    e.drive_platform_tools().unwrap();
    assert_eq!(busy.remaining.load(Ordering::SeqCst), 0);
    e.evaluate_workflows().unwrap();
    let state = e.store.snapshot().unwrap();
    let call = state
        .governance
        .iter()
        .find(|r| r.r#type == "platform_call")
        .unwrap();
    assert_eq!(call.data["status"], "succeeded");
    let effect = state
        .configuration(call.data["effect_id"].as_str().unwrap())
        .unwrap();
    let call_id = call.id.clone();
    let expected = effect.data["plan"]["action"]["Value"].clone();
    assert_eq!(
        expected["inputs"]["material"]["body"],
        "Original exact Unicode 材料"
    );
    let observations: Vec<_> = state
        .governance
        .iter()
        .filter(|r| r.r#type == "platform_effect_observation" && r.definition_id == effect.id)
        .collect();
    assert_eq!(observations.len(), 1);
    assert_eq!(observations[0].data["result"]["Ok"], expected);
    let step = &runtime(&e, &root)["runtime"]["steps"][0];
    assert_eq!(step["status"], "awaiting_acceptance");
    e.drive_platform_tools().unwrap();
    let after = e.store.snapshot().unwrap();
    assert_eq!(
        after
            .governance
            .iter()
            .filter(|r| r.r#type == "platform_effect_intent")
            .count(),
        1
    );
    assert_eq!(
        after
            .governance
            .iter()
            .filter(|r| r.r#type == "platform_effect_observation" && r.definition_id == effect.id)
            .count(),
        1
    );
    drop(state);
    drop(after);
    drop(e);
    drop(busy);
    let reopened = engine(directory.path());
    reopened.drive_platform_tools().unwrap();
    let state = reopened.store.snapshot().unwrap();
    assert_eq!(
        state
            .governance
            .iter()
            .find(|r| r.id == call_id)
            .unwrap()
            .data["status"],
        "succeeded"
    );
}
