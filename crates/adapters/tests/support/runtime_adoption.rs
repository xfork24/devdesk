//! A person resumes a run after the project saved another harness and model.
//! The provider is scripted, so the only difference between two runs is the configuration.
use super::*;

const ANALYST: &str = "software-development.role-analyst:2";
pub(crate) const MANAGER: &str = "software-development.role-team-manager:2";
fn manager_agent() -> &'static str {
    crate::runtime::shipped("software-development.agent-gpt-6-2-sol-team-manager")
}
const PI: &str = "builtin-harness-pi-managed:2";
const GLM: &str = "builtin-model-glm-5-3:1";

fn work() -> Value {
    json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
        {"stage":"work","key":"write","name":"Write","executor":{"type":"agent","role_ref":ANALYST},
            "task_instructions":"Write the report.","budget":{"timeout_seconds":600,"max_turns":1,"retry_limit":2},
            "outputs":{"report":{"delivery_ref":"fixture-delivery-object:1"}}},
        {"stage":"work","key":"close","name":"Close","dependencies":["write"],"executor":{"type":"control"}}]})
}

fn open_manager(e: &Engine, root: &str) -> Id {
    let opened = cmd(
        e,
        "orchestration.open",
        Some(root),
        json!({"role_ref":MANAGER,"agent_ref":manager_agent()}),
    )
    .unwrap();
    opened["id"].as_str().unwrap().into()
}

/// A run with a manager the scripted provider plays, and one agent step.
fn managed_work(path: &std::path::Path, provider: &Arc<Provider>, doc: Value) -> (Engine, Id, Id) {
    let mut e = engine(path);
    e.harness = provider.clone();
    let root = start(&e, doc);
    let manager = open_manager(&e, &root);
    cmd(
        &e,
        "workflow.driver.select",
        Some(&root),
        json!({"mode":"agent-workflow"}),
    )
    .unwrap();
    (e, root, manager)
}

/// Saves the project's configuration with `roles` on Pi and GLM, the others on the
/// harness and model of their Agents.
pub(crate) fn save(e: &Engine, roles: &[&str]) -> Id {
    save_with(e, roles, json!({}))
}
fn save_with(e: &Engine, roles: &[&str], extra: Value) -> Id {
    let (project, payload) = selection(e, roles, extra);
    let saved = cmd(e, "project.configuration.update", Some(&project), payload).unwrap();
    saved["id"].as_str().unwrap().into()
}
/// The project and the configuration it would save.
pub(crate) fn selection(e: &Engine, roles: &[&str], extra: Value) -> (Id, Value) {
    let project = e.store.snapshot().unwrap().projects[0].id.clone();
    let mut defaults = e.configuration_defaults(Some(&project)).unwrap();
    defaults["role_agent_bindings"][MANAGER] = json!(manager_agent());
    let runtimes = roles
        .iter()
        .map(|role| (role.to_string(), json!({"harness_ref":PI,"model_ref":GLM})))
        .collect::<BTreeMap<_, _>>();
    let mut payload = json!({"orchestration":{"mode":"manual"},"workflow_ref":defaults["workflow_ref"],
        "role_agent_bindings":defaults["role_agent_bindings"],
        "test_configuration":runtime::fixture_test_configuration(),"role_runtime_bindings":runtimes});
    for (key, value) in extra.as_object().unwrap() {
        payload[key] = value.clone();
    }
    (project, payload)
}
pub(crate) fn takeover(e: &Engine, manager: &str) {
    cmd(e, "orchestration.takeover", Some(manager), json!({})).unwrap();
    drive(e, 2);
}
pub(crate) fn resume(e: &Engine, manager: &str, payload: Value) -> Result<Value> {
    cmd(e, "orchestration.resume", Some(manager), payload)
}
fn shown(e: &Engine, manager: &str) -> Value {
    let query = json!({"id":manager,"view":"runtime"});
    e.query("query.orchestration", &query, 1).unwrap()
}
pub(crate) fn on_glm(binding: &Value) -> bool {
    *binding == json!({"harness_ref":PI,"model_ref":GLM})
}
pub(crate) fn execution(e: &Engine, root: &str, key: &str) -> Value {
    controller(e, root)["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["step"] == key)
        .unwrap()
        .clone()
}
fn plan(e: &Engine, root: &str) -> Value {
    controller(e, root)["active_plan_revision_id"].clone()
}
/// Whether a session really runs on Pi and GLM.
pub(crate) fn session_on_glm(e: &Engine, session: &Value) -> bool {
    let state = e.store.snapshot().unwrap();
    let session = state.sessions.iter().find(|row| json!(row.id) == *session);
    let binding = session.unwrap().runtime_binding.as_ref().unwrap();
    let agent = binding.agent_configuration.as_ref().unwrap();
    (
        agent.harness_revision_id.as_str(),
        agent.model_revision_id.as_str(),
    ) == (PI, GLM)
}
fn records(e: &Engine, kind: &str) -> Vec<ConfigurationRecord> {
    let state = e.store.snapshot().unwrap();
    let rows = state.governance.into_iter();
    rows.filter(|row| row.r#type == kind).collect()
}
fn send(e: &Engine, root: &str) {
    let step = json!({"step":"write"});
    cmd(e, "workflow.step.dispatch", Some(root), step).unwrap();
}
/// Runs what the pending switch waits for, and the switch.
fn settle(e: &Engine) {
    for _ in 0..4 {
        drive(e, 1);
        e.drive_workflow_changes().unwrap();
    }
}

#[test]
fn a_resumed_manager_and_its_steps_use_the_configuration_saved_meanwhile() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root, manager) = managed_work(directory.path(), &provider, work());
        let before = controller(&e, &root);
        takeover(&e, &manager);
        let configuration = save(&e, &[ANALYST, MANAGER]);
        let view = shown(&e, &manager);
        assert_eq!(view["changed"], true, "{view}");
        assert_eq!(view["project_configuration"]["id"], configuration);
        let roles = view["roles"].as_array().unwrap();
        let row = roles.iter().find(|r| r["role_ref"] == MANAGER).unwrap();
        assert_eq!(row["orchestrator"], true);
        assert_eq!(row["to"]["model_ref"], GLM);
        assert_ne!(row["from"]["model_ref"], GLM);

        let state = e.store.snapshot().unwrap();
        let record = state.configuration(&manager).unwrap();
        let command = Command {
            command_id: "resume-on-project".into(),
            target: Some(manager.clone()),
            expected_revision: Some(record.revision),
            payload: json!({"epoch":record.data["epoch"]}),
        };
        let result = e.execute("orchestration.resume", command.clone()).unwrap();
        assert_eq!(result["runtime"]["status"], "applied", "{result}");
        assert_eq!(result["runtime"]["configuration_ref"], configuration);
        let after = controller(&e, &root);
        let resumed = controller(&e, &manager);
        assert_eq!(resumed["status"], "active");
        assert!(resumed["runtime_change"].is_null());
        assert!(on_glm(&resumed["role_runtime_binding"]), "{resumed}");
        assert!(on_glm(&after["plan"]["role_runtime_bindings"][ANALYST]));
        // The same command again is the same resume.
        let again = e.execute("orchestration.resume", command).unwrap();
        assert_eq!(
            again["runtime"]["change_id"],
            result["runtime"]["change_id"]
        );
        assert_eq!(controller(&e, &manager)["epoch"], resumed["epoch"]);
        assert_eq!(records(&e, "workflow_change").len(), 1);

        // Everything but the runtime is the frozen run, and the old plan stays readable.
        assert_eq!(after["role_agent_bindings"], before["role_agent_bindings"]);
        assert_eq!(after["plan"]["document"], before["plan"]["document"]);
        assert_eq!(after["inputs"], before["inputs"]);
        assert_eq!(
            execution(&e, &root, "write")["id"],
            before["steps"][0]["id"]
        );
        let next = controller(&e, after["active_plan_revision_id"].as_str().unwrap());
        assert_eq!(
            next["parent_revision_id"],
            before["active_plan_revision_id"]
        );
        assert_eq!(
            next["runtime_configuration"]["configuration_ref"],
            configuration
        );
        let old = controller(&e, before["active_plan_revision_id"].as_str().unwrap());
        assert!(old["plan"]["role_runtime_bindings"][ANALYST].is_null());

        drive(&e, 3);
        send(&e, &root);
        drive(&e, 6);
        let done = execution(&e, &root, "write");
        assert_eq!(done["status"], "awaiting_acceptance", "{done}");
        assert_eq!(done["plan_revision_id"], after["active_plan_revision_id"]);
        assert!(session_on_glm(&e, &done["session_id"]));
        assert!(session_on_glm(&e, &controller(&e, &manager)["session_id"]));
        let view = shown(&e, &manager);
        assert_eq!(view["changed"], false);
        assert_eq!(view["plan"]["configuration_ref"], configuration);
        assert_eq!(view["plan"]["temporary"], false);
        let used = view["sessions"].as_array().unwrap();
        let kinds = used.iter().map(|row| &row["kind"]).collect::<Vec<_>>();
        assert_eq!(kinds, [&json!("manager"), &json!("step")]);
        for row in used {
            assert_eq!(row["model_ref"], GLM, "{row}");
            assert_eq!(row["source"]["configuration_ref"], configuration);
        }
    });
}

/// The switch seals the handover of the old session before it is admitted. Another change in
/// between is no reason to leave the manager paused.
#[test]
fn a_switch_that_met_another_change_is_tried_again() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (mut e, root, manager) = managed_work(directory.path(), &provider, work());
        drive(&e, 6);
        takeover(&e, &manager);
        save(&e, &[ANALYST, MANAGER]);
        let store = contended_store::Contended::install(&mut e, "workflow-change-activate:");
        resume(&e, &manager, json!({})).unwrap();
        drive(&e, 3);
        assert!(store.met(), "the conflict happened");
        let resumed = controller(&e, &manager);
        assert_eq!(resumed["status"], "active", "{resumed}");
        assert!(on_glm(
            &controller(&e, &root)["plan"]["role_runtime_bindings"][ANALYST]
        ));
    });
}

#[test]
fn a_person_can_keep_the_frozen_model_and_an_automatic_restart_always_does() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root, manager) = managed_work(directory.path(), &provider, work());
        provider.refuse([Turn::Refused(quota(Some(clock.now() + HOUR)))]);
        drive(&e, 12);
        save(&e, &[ANALYST, MANAGER]);
        let before = plan(&e, &root);
        let held = controller(&e, &manager);
        assert_eq!(held["run_state"], "rate_limited", "{held}");
        clock.set(held["resume_at"].as_u64().unwrap());
        drive(&e, 6);
        let woken = controller(&e, &manager);
        assert_eq!(woken["epoch"], held["epoch"].as_u64().unwrap() + 1);
        assert!(woken["role_runtime_binding"].is_null(), "{woken}");
        assert!(!session_on_glm(&e, &woken["session_id"]));

        takeover(&e, &manager);
        let result = resume(&e, &manager, json!({"runtime":"frozen"})).unwrap();
        assert_eq!(result["runtime"]["status"], "frozen");
        drive(&e, 3);
        let kept = controller(&e, &manager);
        assert_eq!(kept["status"], "active");
        assert!(!session_on_glm(&e, &kept["session_id"]));
        assert_eq!(plan(&e, &root), before);
        assert!(resume(&e, &manager, json!({"runtime":"other"})).is_err());
    });
}

#[test]
fn a_run_on_the_saved_configuration_resumes_without_a_plan_change() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root, manager) = managed_work(directory.path(), &provider, work());
        save(&e, &[]);
        let before = plan(&e, &root);
        takeover(&e, &manager);
        let result = resume(&e, &manager, json!({})).unwrap();
        assert_eq!(result["runtime"]["status"], "unchanged");
        assert_eq!(plan(&e, &root), before);
        assert!(records(&e, "workflow_change").is_empty());
    });
}

#[test]
fn a_running_step_finishes_on_its_model_before_the_switch() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root, manager) = managed_work(directory.path(), &provider, work());
        takeover(&e, &manager);
        send(&e, &root);
        provider.refuse([Turn::Running]);
        drive(&e, 6);
        assert_eq!(execution(&e, &root, "write")["status"], "running");
        save(&e, &[ANALYST]);
        let result = resume(&e, &manager, json!({})).unwrap();
        assert_eq!(result["runtime"]["status"], "waiting", "{result}");
        assert_eq!(result["runtime"]["waiting_for"][0]["step"], "write");
        clock.advance(5 * MINUTE);
        for _ in 0..3 {
            e.drive_workflow_changes().unwrap();
        }
        assert_eq!(controller(&e, &manager)["status"], "paused");
        provider.finish();
        settle(&e);
        let resumed = controller(&e, &manager);
        assert_eq!(resumed["status"], "active", "{resumed}");
        let done = execution(&e, &root, "write");
        assert_eq!(done["status"], "awaiting_acceptance");
        assert!(!session_on_glm(&e, &done["session_id"]));
        let after = controller(&e, &root);
        assert!(on_glm(&after["plan"]["role_runtime_bindings"][ANALYST]));
        // Finished work keeps the plan it ran under.
        assert_ne!(done["plan_revision_id"], after["active_plan_revision_id"]);
        let view = shown(&e, &manager);
        let rows = view["sessions"].as_array().unwrap();
        let row = rows.iter().find(|row| row["kind"] == "step").unwrap();
        assert_ne!(row["model_ref"], GLM);
        assert_eq!(row["source"]["plan_revision_id"], done["plan_revision_id"]);
    });
}

#[test]
fn a_takeover_or_the_other_choice_ends_a_switch_that_still_waits() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root, manager) = managed_work(directory.path(), &provider, work());
        takeover(&e, &manager);
        send(&e, &root);
        provider.refuse([Turn::Running]);
        drive(&e, 6);
        save(&e, &[ANALYST]);
        for (method, payload) in [
            ("orchestration.takeover", json!({})),
            ("orchestration.resume", json!({"runtime":"frozen"})),
        ] {
            let waiting = resume(&e, &manager, json!({})).unwrap();
            assert_eq!(waiting["runtime"]["status"], "waiting");
            cmd(&e, method, Some(&manager), payload).unwrap();
            let change = waiting["runtime"]["change_id"].as_str().unwrap();
            assert_eq!(controller(&e, change)["status"], "withdrawn");
            assert!(controller(&e, &manager)["runtime_change"].is_null());
        }
        provider.finish();
        settle(&e);
        let after = controller(&e, &root);
        assert!(after["plan"]["role_runtime_bindings"][ANALYST].is_null());
        assert_eq!(controller(&e, &manager)["status"], "active");
    });
}

#[test]
fn a_manager_in_the_middle_of_a_turn_is_stopped_and_resumed_by_one_command() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, _, manager) = managed_work(directory.path(), &provider, work());
        provider.refuse([Turn::Running]);
        drive(&e, 4);
        let busy = controller(&e, &manager);
        assert_eq!(busy["run_state"], "running", "{busy}");
        save(&e, &[MANAGER]);
        let result = resume(&e, &manager, json!({})).unwrap();
        assert_eq!(result["runtime"]["status"], "waiting", "{result}");
        assert_eq!(result["runtime"]["waiting_for"][0]["kind"], "manager");
        settle(&e);
        let resumed = controller(&e, &manager);
        assert_eq!(resumed["status"], "active", "{resumed}");
        assert!(on_glm(&resumed["role_runtime_binding"]));
        assert_ne!(resumed["session_id"], busy["session_id"]);
        assert!(resumed["event_cursor"].as_u64() >= busy["event_cursor"].as_u64());
        // The stopped epoch has no authority left.
        let late = json!({"epoch":busy["epoch"],"input":"late"});
        let refused = cmd(&e, "orchestration.input", Some(&manager), late).unwrap_err();
        assert_eq!(refused.code, "revision_conflict");
    });
}

#[test]
fn a_failed_step_and_a_step_waiting_for_quota_continue_on_the_new_model() {
    for quota_wait in [false, true] {
        with_clock(|clock| {
            let directory = tempfile::tempdir().unwrap();
            let provider = Arc::new(Provider::default());
            let (e, root, manager) = managed_work(directory.path(), &provider, work());
            takeover(&e, &manager);
            send(&e, &root);
            let reset = clock.now() + 5 * HOUR;
            let login = limit(ProviderLimitKind::Auth, None).error("登录凭据被拒绝");
            provider.refuse([if quota_wait {
                Turn::Refused(quota(Some(reset)))
            } else {
                Turn::Rejected(json!(login))
            }]);
            drive(&e, 6);
            let stopped = execution(&e, &root, "write");
            let status = if quota_wait { "running" } else { "failed" };
            assert_eq!(stopped["status"], status);
            save(&e, &[ANALYST, MANAGER]);
            let result = resume(&e, &manager, json!({})).unwrap();
            assert_eq!(result["runtime"]["status"], "applied", "{result}");
            let freed = execution(&e, &root, "write");
            assert_eq!(freed["id"], stopped["id"]);
            assert_eq!(freed["status"], "failed", "{freed}");
            assert_eq!(freed["failure"]["effect"], "not_applied");
            assert!(e.provider_waits(&root).unwrap().is_empty());
            let sent = provider.requests();
            clock.set(reset + HOUR);
            drive(&e, 2);
            let woken = provider.sent.lock().unwrap()[sent..]
                .iter()
                .flatten()
                .count();
            assert_eq!(woken, 0, "the wait for the old model never wakes up");
            assert_eq!(retries(&e, &root), 0);

            let retry = json!({"execution_id":freed["id"],"reason":"改用项目当前配置"});
            cmd(&e, "workflow.step.retry", Some(&root), retry).unwrap();
            send(&e, &root);
            drive(&e, 6);
            let done = execution(&e, &root, "write");
            assert_eq!(done["status"], "awaiting_acceptance", "{done}");
            assert_eq!(done["input_digest"], stopped["input_digest"]);
            assert!(session_on_glm(&e, &done["session_id"]));
        });
    }
}

/// The provider ends its quota in the middle of the step's turn, after `calls` were made.
fn cut_off_after(
    e: &Engine,
    provider: &Provider,
    root: &str,
    at: u64,
    calls: impl FnOnce(&Value),
) -> Value {
    send(e, root);
    let mut late = limit(ProviderLimitKind::Quota, Some(at));
    late.effect = ProviderLimitEffect::Unknown;
    provider.refuse([Turn::Running]);
    drive(e, 6);
    calls(&execution(e, root, "write"));
    provider.interrupt(json!(late.error("额度已用完")));
    drive(e, 6);
    execution(e, root, "write")
}

#[test]
fn an_unknown_effect_is_reconciled_before_any_switch() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root, manager) = managed_work(directory.path(), &provider, work());
        takeover(&e, &manager);
        let stopped = cut_off_after(&e, &provider, &root, clock.now() + HOUR, |step| {
            let step = step["id"].as_str().unwrap();
            called(
                &e,
                step,
                "workflow.delegation.offer",
                "needs_reconciliation",
            );
        });
        assert_eq!(stopped["status"], "needs_reconciliation", "{stopped}");
        save(&e, &[ANALYST, MANAGER]);
        let paused = controller(&e, &manager);
        let refused = resume(&e, &manager, json!({})).unwrap_err();
        assert_eq!(refused.code, "runtime_switch_refused");
        assert!(refused.message.contains("Write"), "{refused:?}");
        assert!(refused.message.contains("结果未知"));
        assert_eq!(controller(&e, &manager), paused);
        assert_eq!(execution(&e, &root, "write"), stopped);
        // The person can still go on with the frozen model.
        resume(&e, &manager, json!({"runtime":"frozen"})).unwrap();
        assert_eq!(controller(&e, &manager)["status"], "active");
    });
}

/// Its quota ended after the Agent had only read: nothing holds the new model back.
#[test]
fn a_step_cut_off_after_reading_continues_on_the_new_model() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root, manager) = managed_work(directory.path(), &provider, work());
        takeover(&e, &manager);
        let stopped = cut_off_after(&e, &provider, &root, clock.now() + 5 * HOUR, |step| {
            let step = step["id"].as_str().unwrap();
            called(&e, step, "workflow.outputs.read", "succeeded");
        });
        assert_eq!(stopped["provider_wait"]["state"], "waiting", "{stopped}");
        save(&e, &[ANALYST, MANAGER]);
        let result = resume(&e, &manager, json!({})).unwrap();
        assert_eq!(result["runtime"]["status"], "applied", "{result}");
        let retry = json!({"execution_id":stopped["id"],"reason":"改用项目当前配置"});
        cmd(&e, "workflow.step.retry", Some(&root), retry).unwrap();
        for _ in 0..4 {
            drive_manager_cycle(&e, true, true);
            e.evaluate_workflows().unwrap();
        }
        if execution(&e, &root, "write")["status"] == "queued" {
            send(&e, &root);
        }
        drive(&e, 6);
        let done = execution(&e, &root, "write");
        assert_eq!(done["previous_execution_id"], stopped["id"], "{done}");
        assert!(session_on_glm(&e, &done["session_id"]));
    });
}

#[test]
fn an_open_request_for_a_signature_moves_to_the_new_plan_and_is_signed_once() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let mut doc = work();
        doc["steps"][0]["confirmation"] = json!("human");
        let (e, root, manager) = managed_work(directory.path(), &provider, doc);
        takeover(&e, &manager);
        send(&e, &root);
        drive(&e, 6);
        let waiting = execution(&e, &root, "write");
        assert_eq!(waiting["status"], "waiting_confirmation", "{waiting}");
        let view = runtime(&e, &root);
        let arguments = json!({"instance_id":root,"expected_revision":view["record"]["revision"],
            "plan_revision_id":view["runtime"]["active_plan_revision_id"],
            "control_version":view["runtime"]["control_version"],"step":"write",
            "execution_id":waiting["id"],"input_digest":waiting["input_digest"],
            "outputs":waiting["outputs"]});
        let request = json!({"operation":"workflow.step.confirm","reason":"请核对报告",
            "arguments":arguments});
        let request = cmd(&e, "workflow.decision.request", Some(&root), request).unwrap();
        let request = request["id"].as_str().unwrap();
        save(&e, &[ANALYST, MANAGER]);
        let result = resume(&e, &manager, json!({})).unwrap();
        assert_eq!(result["runtime"]["status"], "applied", "{result}");
        assert_eq!(execution(&e, &root, "write"), waiting);
        let pending = controller(&e, request);
        assert_eq!(pending["status"], "pending", "{pending}");
        assert_eq!(pending["plan_revision_id"], plan(&e, &root));
        let answer = json!({"approved":true,"reason":"报告正确"});
        cmd(&e, "workflow.decision.resolve", Some(request), answer).unwrap();
        accept(&e, &root, "write");
        assert_eq!(execution(&e, &root, "write")["status"], "completed");
        assert_eq!(records(&e, "workflow_confirmation").len(), 1);
        assert_eq!(records(&e, "workflow_human_decision").len(), 1);
        assert_eq!(records(&e, "workflow_pending_decision").len(), 1);
    });
}

#[test]
fn child_workflows_of_the_root_are_switched_with_it() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let mut e = engine(directory.path());
        e.harness = provider.clone();
        let publish = |doc: Value| {
            let draft = json!({"name":"child","document":doc});
            let draft = cmd(&e, "workflow.create", None, draft).unwrap();
            cmd(&e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap()["id"].clone()
        };
        let child = publish(work());
        let mut later = work();
        later["steps"][0]["key"] = json!("later");
        later["steps"][1]["dependencies"] = json!(["later"]);
        let later = publish(later);
        let root = start(
            &e,
            json!({"schema_version":6,"stages":[{"key":"work","name":"parent"}],"steps":[
                {"key":"call","name":"now","stage":"work","executor":{"type":"workflow","workflow_ref":child}},
                {"key":"then","name":"later","stage":"work","dependencies":["call"],"executor":{"type":"workflow","workflow_ref":later}}]}),
        );
        let step = json!({"step":"call"});
        cmd(&e, "workflow.step.dispatch", Some(&root), step).unwrap();
        let instances = records(&e, "workflow_instance");
        let member = instances
            .iter()
            .find(|row| row.id != root)
            .unwrap()
            .id
            .clone();
        let before = controller(&e, &member);
        let configuration = save(&e, &[ANALYST]);
        let mut change = json!({"plan_revision_id":plan(&e, &root),"reason":"改用项目当前配置",
            "operations":[{"type":"adopt_project_runtime","configuration_ref":configuration}]});
        let preview = |change: &Value| {
            let query = json!({"id":root,"changeset":change});
            e.query("workflow.change.preview", &query, 1)
        };
        let proof = preview(&change).unwrap();
        assert_eq!(proof["runtime"]["changed"], true, "{proof}");
        let apply = json!({"changeset":change,"preview_hash":proof["preview_hash"]});
        cmd(&e, "workflow.change.apply", Some(&root), apply).unwrap();
        for id in [&root, &member] {
            let now = controller(&e, id);
            assert!(on_glm(&now["plan"]["role_runtime_bindings"][ANALYST]));
        }
        let after = controller(&e, &member);
        assert_eq!(after["steps"][0]["id"], before["steps"][0]["id"]);
        assert_ne!(
            after["active_plan_revision_id"],
            before["active_plan_revision_id"]
        );
        assert_eq!(records(&e, "workflow_instance").len(), 2);
        send(&e, &member);
        drive(&e, 6);
        let done = execution(&e, &member, "write");
        assert_eq!(done["status"], "awaiting_acceptance", "{done}");
        assert!(session_on_glm(&e, &done["session_id"]));
        // A child that starts later inherits the switched plan with its permissions.
        let switched = controller(&e, &root)["plan"].clone();
        let locks = switched["permission_locks"].as_object().unwrap();
        let lock = locks.iter().find(|(key, _)| key.ends_with(":later"));
        let lock = lock.unwrap().1;
        assert_eq!(lock["harness"]["binding"]["target"]["revision_id"], PI);
        // Only the configuration saved now can be named.
        change["plan_revision_id"] = plan(&e, &root);
        change["operations"][0]["configuration_ref"] = json!("project-configuration:0");
        assert!(preview(&change).is_err());
    });
}

/// A planning request of a project that has saved its configuration.
fn planning(e: &Engine) -> Value {
    planning_with(e, json!({}))
}
fn planning_with(e: &Engine, project: Value) -> Value {
    let planned = auto_plan::reserved(e);
    // That request was made before the project saved anything.
    let manager = planned["data"]["controller_id"].as_str();
    let cancel = json!({"cancel_planning":true});
    cmd(e, "orchestration.takeover", manager, cancel).unwrap();
    save_with(e, &[], project);
    let state = e.store.snapshot().unwrap();
    let project = &state.projects[0];
    let command = Command {
        command_id: id(),
        target: Some(project.id.clone()),
        expected_revision: Some(project.revision),
        payload: json!({"orchestration":{"mode":"agent-auto"},"user_request":"整理结论"}),
    };
    e.execute("workflow.start", command).unwrap()
}

/// The plan is admitted and its workflow starts on the runtime chosen while planning.
#[test]
fn a_plan_made_after_the_switch_launches_on_the_new_model() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let mut e = engine(directory.path());
        let planned = planning(&e);
        let manager = planned["data"]["controller_id"].as_str().unwrap();
        let role = controller(&e, manager)["role_ref"].clone();
        save(&e, &[role.as_str().unwrap(), ANALYST]);
        let result = resume(&e, manager, json!({})).unwrap();
        assert_eq!(result["runtime"]["status"], "applied", "{result}");
        e.harness = Arc::new(NativeManager {
            plan_change: Some(json!({"reason":"形成结论","result":"report","nodes":[
                {"key":"report","role_ref":ANALYST,"task":"整理结论","dependencies":[]}]})),
            ..Default::default()
        });
        let root = planned["id"].as_str().unwrap();
        for _ in 0..20 {
            drive(&e, 1);
            if !records(&e, "workflow_plan_admission").is_empty() {
                break;
            }
        }
        let calls = records(&e, "controller_tool_call");
        let calls = calls.iter().map(|row| &row.data).collect::<Vec<_>>();
        assert_eq!(records(&e, "workflow_plan_admission").len(), 1, "{calls:?}");
        let launched = controller(&e, root);
        assert!(on_glm(&launched["plan"]["role_runtime_bindings"][ANALYST]));
        assert_eq!(controller(&e, manager)["root_instance_id"], root);
        assert_eq!(shown(&e, manager)["changed"], false);
    });
}

#[test]
fn a_planning_manager_without_a_workflow_adopts_the_new_configuration() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let mut e = engine(directory.path());
        e.harness = provider.clone();
        let planned = planning(&e);
        let manager = planned["data"]["controller_id"].as_str().unwrap();
        let original = controller(&e, manager);
        let role = original["role_ref"].as_str().unwrap();
        provider.refuse(vec![Turn::Running; 4]);
        drive(&e, 4);
        save(&e, &[role, ANALYST]);
        let view = shown(&e, manager);
        assert_eq!(view["changed"], true, "{view}");
        assert_eq!(view["refusals"], json!([]));
        // Keeping the old model still lets the request be admitted under the new
        // configuration, because only the runtime selection moved.
        takeover(&e, manager);
        resume(&e, manager, json!({"runtime":"frozen"})).unwrap();
        let kept = controller(&e, manager);
        assert!(kept["role_runtime_binding"].is_null());
        assert_eq!(kept["planning"]["role_runtime_bindings"], json!({}));
        assert_ne!(
            kept["planning"]["authority_digest"],
            original["planning"]["authority_digest"]
        );
        drive(&e, 4);
        assert_eq!(shown(&e, manager)["changed"], true);
        let waiting = resume(&e, manager, json!({})).unwrap();
        assert_eq!(waiting["runtime"]["status"], "waiting", "{waiting}");
        settle(&e);
        let resumed = controller(&e, manager);
        assert_eq!(resumed["status"], "active", "{resumed}");
        assert!(on_glm(&resumed["role_runtime_binding"]));
        let planning = &resumed["planning"];
        assert!(on_glm(&planning["role_runtime_bindings"][ANALYST]));
        for key in ["request_id", "instance_id", "role_agent_bindings", "goal"] {
            assert_eq!(planning[key], original["planning"][key], "{key}");
        }
        assert_ne!(
            planning["authority_digest"],
            original["planning"]["authority_digest"]
        );
        drive(&e, 3);
        assert!(session_on_glm(&e, &controller(&e, manager)["session_id"]));

        // Another change of the project ends nothing either: the person who resumes the
        // manager goes on with the project as it is now.
        let before = controller(&e, manager)["planning"]["authority_digest"].clone();
        save_with(&e, &[], json!({"manager_turn_timeout_minutes":7}));
        takeover(&e, manager);
        resume(&e, manager, json!({})).unwrap();
        settle(&e);
        let after = controller(&e, manager);
        assert_eq!(after["status"], "active", "{after}");
        assert_ne!(after["planning"]["authority_digest"], before);
        assert_eq!(after["planning"]["goal"], original["planning"]["goal"]);
    });
}

/// A planning turn may take as long as the project allows its manager, also after a renewal.
#[test]
fn planning_uses_the_projects_turn_limit_and_can_still_be_renewed() {
    with_clock(|clock| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let mut e = engine(directory.path());
        e.harness = provider.clone();
        let planned = planning_with(&e, json!({"manager_turn_timeout_minutes":25}));
        let manager = planned["data"]["controller_id"].as_str().unwrap();
        assert_eq!(
            controller(&e, manager)["policy"]["timeout_seconds"],
            25 * 60
        );
        provider.refuse([Turn::Broken("connection reset")]);
        let stopped = until_stopped(&e, manager);
        clock.set(stopped["resume_at"].as_u64().unwrap());
        e.drive_controllers().unwrap();
        let next = controller(&e, manager);
        assert_eq!(next["epoch"], 2, "{next}");
        assert_eq!(next["policy"], stopped["policy"]);
        assert_eq!(next["planning"]["goal"], stopped["planning"]["goal"]);
    });
}

#[test]
fn a_refusal_names_every_role_and_leaves_the_run_as_it_was() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root, manager) = managed_work(directory.path(), &provider, work());
        takeover(&e, &manager);
        let saved = save(&e, &[ANALYST, MANAGER]);
        // The project now selects a harness that no adapter can drive.
        e.store
            .seed_fixture_state(None, &mut |state| {
                let mut harness = state.configuration(PI)?.clone();
                harness.definition_id = "fixture-harness-unlisted".into();
                harness.id = "fixture-harness-unlisted:1".into();
                harness.version = 1;
                harness.data["provider"] = json!("unlisted");
                harness.content_hash = content_digest(&harness.refs, &harness.data);
                let mut next = state.configuration(&saved)?.clone();
                next.version += 1;
                let (identity, _) = saved.rsplit_once(':').unwrap();
                next.id = format!("{identity}:{}", next.version);
                for role in [ANALYST, MANAGER] {
                    next.data["role_runtime_bindings"][role]["harness_ref"] = json!(harness.id);
                }
                next.content_hash = content_digest(&next.refs, &next.data);
                state.governance.extend([harness, next]);
                Ok(Value::Null)
            })
            .unwrap();
        let before = (controller(&e, &root), controller(&e, &manager));
        let refused = resume(&e, &manager, json!({})).unwrap_err();
        assert_eq!(refused.code, "runtime_switch_refused", "{refused:?}");
        let listed = refused.context[0].details["refusals"].as_array().unwrap();
        for role in [ANALYST, MANAGER] {
            let named = listed.iter().any(|item| item["role_ref"] == role);
            assert!(named, "{listed:?}");
        }
        assert_eq!((controller(&e, &root), controller(&e, &manager)), before);
        resume(&e, &manager, json!({"runtime":"frozen"})).unwrap();
        assert_eq!(controller(&e, &manager)["status"], "active");
    });
}

/// Two projects of one Host, with a delegation between them. Each follows its own
/// configuration, and the ticket is the same one before and after.
#[test]
fn each_project_follows_its_own_configuration_while_a_delegation_is_in_flight() {
    use workflow_delegation::{NAMESPACE, issuer_alive, item};
    for (first, second) in [(true, false), (false, true), (true, true)] {
        with_clock(|_| {
            let provider = Arc::new(Provider::default());
            let (sender, receiver) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let source = managed_work(sender.path(), &provider, work());
            let target = managed_work(receiver.path(), &provider, work());
            let step = execution(&source.0, &source.1, "write");
            let id = "b".repeat(64);
            let ticket = json!({"id":id,"status":"running","root":source.1,"member":source.1,
                "node":step["node_id"],"execution":step["id"],"plan_revision":plan(&source.0, &source.1),
                "deadline":9_000_000_000_000u64,"target_root":target.1,"target_owner":"owner","events":[]});
            let keys = [format!("out:{id}"), format!("in:{id}")];
            for (e, key) in [&source.0, &target.0].into_iter().zip(&keys) {
                let store = &e.store;
                store
                    .extension_state_put(NAMESPACE, key, None, &ticket)
                    .unwrap();
            }
            for (switch, (e, root, manager)) in [(first, &source), (second, &target)] {
                if switch {
                    save(e, &[ANALYST, MANAGER]);
                }
                let before = plan(e, root);
                takeover(e, manager);
                let result = resume(e, manager, json!({})).unwrap();
                let status = if switch { "applied" } else { "unchanged" };
                assert_eq!(result["runtime"]["status"], status);
                assert_eq!(plan(e, root) != before, switch);
                let now = controller(e, manager);
                assert_eq!(on_glm(&now["role_runtime_binding"]), switch);
                assert_eq!(records(e, "workflow_instance").len(), 1);
            }
            for (e, key) in [&source.0, &target.0].into_iter().zip(&keys) {
                assert_eq!(item(e, key).unwrap().value, ticket);
            }
            // The step that issued the ticket is still the one the plan names.
            let instance = controller(&source.0, &source.1);
            let instance: ConfiguredWorkflowInstance = serde_json::from_value(instance).unwrap();
            assert!(issuer_alive(&instance, &ticket));
        });
    }
}

#[test]
fn a_temporary_override_is_shown_and_replaced_by_the_project_configuration() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root, manager) = managed_work(directory.path(), &provider, work());
        takeover(&e, &manager);
        let changes = json!({"plan_revision_id":plan(&e, &root),"reason":"仅此流程",
            "operations":[{"type":"set_runtime","harness_ref":PI,"model_ref":GLM}]});
        let query = json!({"id":root,"changeset":changes});
        let preview = e.query("workflow.change.preview", &query, 1).unwrap();
        let apply = json!({"changeset":changes,"preview_hash":preview["preview_hash"]});
        cmd(&e, "workflow.change.apply", Some(&root), apply).unwrap();
        assert_eq!(shown(&e, &manager)["plan"]["temporary"], true);
        let configuration = save(&e, &[]);
        assert_eq!(shown(&e, &manager)["changed"], true);
        let result = resume(&e, &manager, json!({})).unwrap();
        assert_eq!(result["runtime"]["status"], "applied", "{result}");
        let after = controller(&e, &root);
        assert!(!on_glm(&after["plan"]["role_runtime_bindings"][ANALYST]));
        let source = &shown(&e, &manager)["plan"];
        assert_eq!(source["temporary"], false);
        assert_eq!(source["configuration_ref"], configuration);
    });
}

#[test]
fn a_switch_that_fails_does_not_stop_its_neighbour_and_can_be_repeated() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, first, one) = managed_work(directory.path(), &provider, work());
        let second = start(&e, work());
        let two = open_manager(&e, &second);
        provider.refuse([Turn::Running, Turn::Running]);
        for (root, manager) in [(&first, &one), (&second, &two)] {
            takeover(&e, manager);
            send(&e, root);
        }
        drive(&e, 4);
        save(&e, &[ANALYST]);
        let changes = [&one, &two].map(|manager| {
            let waiting = resume(&e, manager, json!({})).unwrap();
            assert_eq!(waiting["runtime"]["status"], "waiting", "{waiting}");
            waiting["runtime"]["change_id"].as_str().unwrap().to_owned()
        });
        // The first one can no longer be applied to the plan it was made for.
        e.store
            .seed_fixture_state(None, &mut |state| {
                let row = state.governance.iter_mut().find(|row| row.id == changes[0]);
                let row = row.unwrap();
                row.data["control_version"] = json!(99);
                row.content_hash = content_digest(&row.refs, &row.data);
                row.revision += 1;
                Ok(Value::Null)
            })
            .unwrap();
        // One conversation slot: the second step runs after the first.
        for _ in 0..2 {
            provider.finish();
            settle(&e);
        }
        assert_eq!(controller(&e, &changes[0])["status"], "conflicted");
        assert_eq!(controller(&e, &changes[1])["status"], "applied");
        assert_eq!(controller(&e, &two)["status"], "active");
        let failed = controller(&e, &one);
        assert_eq!(failed["status"], "paused");
        assert!(failed["reason"].as_str().unwrap().contains("恢复失败"));
        let result = resume(&e, &one, json!({})).unwrap();
        assert_eq!(result["runtime"]["status"], "applied", "{result}");
    });
}

/// A stopped writer keeps its files. The retry on the new model continues them, and the
/// handoff names the plan revisions the kept work moves between.
#[test]
fn work_kept_by_a_stopped_step_moves_to_the_switched_plan() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root, manager) = managed_work(directory.path(), &provider, work());
        takeover(&e, &manager);
        send(&e, &root);
        let login = limit(ProviderLimitKind::Auth, None).error("登录凭据被拒绝");
        provider.refuse([Turn::Rejected(json!(login))]);
        drive(&e, 6);
        e.store
            .seed_fixture_state(None, &mut |state| {
                let row = state.governance.iter_mut().find(|row| row.id == root);
                let row = row.unwrap();
                let failure = &mut row.data["steps"][0]["failure"];
                failure["code"] = json!("agent_interrupted_retryable");
                failure["effect"] = json!("applied");
                failure["source_ref"] = json!("checkpoint");
                row.content_hash = content_digest(&row.refs, &row.data);
                row.revision += 1;
                Ok(Value::Null)
            })
            .unwrap();
        let stopped = execution(&e, &root, "write");
        for roles in [&[ANALYST][..], &[ANALYST, MANAGER]] {
            save(&e, roles);
            let result = resume(&e, &manager, json!({})).unwrap();
            assert_eq!(result["runtime"]["status"], "applied", "{result}");
            takeover(&e, &manager);
        }
        let retry = json!({"execution_id":stopped["id"],"reason":"改用项目当前配置"});
        cmd(&e, "workflow.step.retry", Some(&root), retry).unwrap();
        let next = execution(&e, &root, "write");
        assert_eq!(next["retry_of"], stopped["id"]);
        let kept = records(&e, "workflow_retry_workspace");
        assert_eq!(kept.len(), 1);
        let amendment = &kept[0].data["amendment"];
        assert_eq!(amendment["kind"], "runtime_switch", "{amendment}");
        assert_eq!(
            amendment["from_plan_revision_id"],
            stopped["plan_revision_id"]
        );
        assert_eq!(amendment["to_plan_revision_id"], plan(&e, &root));
        assert_eq!(kept[0].data["checkpoint_id"], "checkpoint");
    });
}

/// A person approves the exact arguments of `operation`. Returns the request.
fn approve(e: &Engine, root: &str, operation: &str, mut arguments: Value) -> Id {
    let view = runtime(e, root);
    arguments["instance_id"] = json!(root);
    arguments["expected_revision"] = view["record"]["revision"].clone();
    for key in ["plan_revision_id", "control_version"] {
        let source = key.replace("plan", "active_plan");
        arguments[key] = view["runtime"][source].clone();
    }
    let request = json!({"operation":operation,"reason":"请核对","arguments":arguments});
    let request = cmd(e, "workflow.decision.request", Some(root), request).unwrap();
    let request = request["id"].as_str().unwrap().to_owned();
    let answer = json!({"approved":true,"reason":"同意"});
    cmd(e, "workflow.decision.resolve", Some(&request), answer).unwrap();
    request
}
fn renamed(e: &Engine, root: &str, name: &str) -> Value {
    let now = controller(e, root);
    let mut step = now["plan"]["document"]["steps"][1].clone();
    step["name"] = json!(name);
    json!({"plan_revision_id":now["active_plan_revision_id"],"reason":name,
        "operations":[{"type":"upsert_step","step":step}]})
}
fn preview_hash(e: &Engine, root: &str, changeset: &Value) -> Value {
    let query = json!({"id":root,"changeset":changeset});
    e.query("workflow.change.preview", &query, 1).unwrap()["preview_hash"].clone()
}
/// The manager uses an approval with the arguments its request shows now, and a fresh
/// preview. Returns what the platform answered.
fn use_approval(e: &mut Engine, root: &str, request: &str) -> ToolReceipt {
    let pending = controller(e, request);
    let mut arguments = pending["request"]["arguments"].clone();
    let query = json!({"id":root,"changeset":arguments["changeset"]});
    if let Ok(preview) = e.query("workflow.change.preview", &query, 1) {
        arguments["preview_hash"] = preview["preview_hash"].clone();
    }
    arguments["decision_ref"] = pending["decision_ref"].clone();
    let manager = Arc::new(NativeManager {
        plan_change: Some(arguments),
        ..Default::default()
    });
    e.harness = manager.clone();
    for _ in 0..12 {
        drive_manager_cycle(e, true, false);
        if let Some(receipt) = manager.replies.lock().unwrap().first() {
            return receipt.clone();
        }
    }
    panic!("no reply: {:?}", records(e, "controller_tool_call"));
}

#[test]
fn an_approval_given_before_the_switch_is_used_once_after_it() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (mut e, root, manager) = managed_work(directory.path(), &provider, work());
        takeover(&e, &manager);
        let changeset = renamed(&e, &root, "Approved name");
        let hash = preview_hash(&e, &root, &changeset);
        let arguments = json!({"changeset":changeset,"preview_hash":hash});
        let request = approve(&e, &root, "workflow.change.apply", arguments);
        let signed = controller(&e, &request);
        let signature = controller(&e, signed["decision_ref"].as_str().unwrap());

        // Two switches in a row: the approval follows both.
        for roles in [&[ANALYST][..], &[ANALYST, MANAGER]] {
            save(&e, roles);
            let result = resume(&e, &manager, json!({})).unwrap();
            assert_eq!(result["runtime"]["status"], "applied", "{result}");
        }
        let moved = controller(&e, &request);
        assert_eq!(moved["status"], "approved");
        assert_eq!(moved["plan_revision_id"], plan(&e, &root));
        let carried = &moved["carried"];
        assert_eq!(
            carried["signed_plan_revision_id"],
            signed["plan_revision_id"]
        );
        assert_eq!(carried["changes"].as_array().unwrap().len(), 2);
        assert_eq!(moved["decision_ref"], signed["decision_ref"]);
        // What the person signed is untouched.
        assert_eq!(
            controller(&e, signed["decision_ref"].as_str().unwrap()),
            signature
        );

        let receipt = use_approval(&mut e, &root, &request);
        assert!(receipt.success, "{receipt:?}");
        for _ in 0..4 {
            e.drive_workflow_changes().unwrap();
        }
        let after = controller(&e, &root);
        let step = &after["plan"]["document"]["steps"][1];
        assert_eq!(step["name"], "Approved name");
        assert!(on_glm(&after["plan"]["role_runtime_bindings"][ANALYST]));
        // The next session of the manager cannot use it a second time.
        takeover(&e, &manager);
        resume(&e, &manager, json!({"runtime":"frozen"})).unwrap();
        let again = use_approval(&mut e, &root, &request);
        assert!(!again.success, "{again:?}");
        assert_eq!(records(&e, "workflow_human_decision").len(), 1);
    });
}

#[test]
fn an_approval_lapses_when_anything_but_the_model_changed() {
    for before_switch in [true, false] {
        with_clock(|_| {
            let directory = tempfile::tempdir().unwrap();
            let provider = Arc::new(Provider::default());
            let (mut e, root, manager) = managed_work(directory.path(), &provider, work());
            takeover(&e, &manager);
            let changeset = renamed(&e, &root, "Approved name");
            let hash = preview_hash(&e, &root, &changeset);
            let arguments = json!({"changeset":changeset,"preview_hash":hash});
            let request = approve(&e, &root, "workflow.change.apply", arguments);
            let other = |e: &Engine| {
                let changeset = renamed(e, &root, "Another name");
                let hash = preview_hash(e, &root, &changeset);
                let apply = json!({"changeset":changeset,"preview_hash":hash});
                cmd(e, "workflow.change.apply", Some(&root), apply).unwrap();
            };
            if before_switch {
                other(&e);
            }
            save(&e, &[ANALYST]);
            let result = resume(&e, &manager, json!({})).unwrap();
            assert_eq!(result["runtime"]["status"], "applied", "{result}");
            if !before_switch {
                other(&e);
            }
            let stale = controller(&e, &request);
            assert_ne!(stale["plan_revision_id"], plan(&e, &root));
            assert_eq!(stale["carried"].is_null(), before_switch);
            let receipt = use_approval(&mut e, &root, &request);
            assert!(!receipt.success, "{receipt:?}");
            let after = controller(&e, &root);
            let step = &after["plan"]["document"]["steps"][1];
            assert_eq!(step["name"], "Another name");
        });
    }
}

/// The switch writes a queued step, so an approval that names its version moves with it.
/// An approval for work that went on in the meantime does not.
#[test]
fn an_approval_for_a_step_names_the_version_the_switch_left() {
    with_clock(|_| {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(Provider::default());
        let (e, root, manager) = managed_work(directory.path(), &provider, work());
        takeover(&e, &manager);
        let revision = |key: &str| {
            let header = extension_runtime::WorkflowHeaderFacts::read(&e, &root).unwrap();
            header.step(&e, key).unwrap().step.revision
        };
        let requests = ["write", "close"].map(|key| {
            let arguments = json!({"execution_id":execution(&e, &root, key)["id"],"step":key,
                "expected_step_revision":revision(key)});
            assert!(
                arguments["expected_step_revision"].is_number(),
                "{arguments}"
            );
            approve(&e, &root, "workflow.step.dispatch", arguments)
        });
        send(&e, &root);
        drive(&e, 6);
        save(&e, &[ANALYST]);
        let result = resume(&e, &manager, json!({})).unwrap();
        assert_eq!(result["runtime"]["status"], "applied", "{result}");
        let [used, open] = requests.map(|request| controller(&e, &request));
        assert_ne!(used["plan_revision_id"], plan(&e, &root));
        assert_eq!(open["plan_revision_id"], plan(&e, &root));
        assert_eq!(
            open["request"]["arguments"]["expected_step_revision"],
            revision("close")
        );
    });
}
