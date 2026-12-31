#[path = "../../../tests/support/configuration.rs"]
mod configuration_fixture;
#[path = "../../../tests/support/workflow_intents.rs"]
mod workflow_intents;
// Real native-call admission/receipts with an explicit scripted Harness; no model calls.
use devdesk_adapters::*;
use devdesk_core::*;
use devdesk_domain::*;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
#[derive(Default)]
struct Scripted {
    actions: Mutex<VecDeque<(String, Value)>>,
    pending: Mutex<HashMap<Id, Vec<ports::ConversationObservation>>>,
    turns: Mutex<HashMap<Id, Id>>,
    replies: Mutex<Vec<ToolReceipt>>,
}
impl Scripted {
    fn next(&self, s: &Session, turn: &str) -> ports::ConversationObservation {
        if let Some((method, mut arguments)) = self.actions.lock().unwrap().pop_front() {
            if arguments["preview_hash"] == "$previous" {
                arguments["preview_hash"] = self
                    .replies
                    .lock()
                    .unwrap()
                    .last()
                    .unwrap()
                    .structured_content
                    .as_ref()
                    .unwrap()["preview_hash"]
                    .clone();
            }
            if arguments["id"] == "$previous_transfer" {
                let replies = self.replies.lock().unwrap();
                let staged = replies.last().unwrap().structured_content.as_ref().unwrap();
                arguments["id"] = staged["id"].clone();
                arguments["expected_revision"] = staged["revision"].clone();
            }
            let reply_count = self.replies.lock().unwrap().len();
            ports::ConversationObservation::ToolCall {
                turn: turn.into(),
                request: json!(reply_count + 1),
                thread: s.external_session.clone().unwrap(),
                external_turn: format!("native-{turn}"),
                call: format!("call-{turn}-{reply_count}"),
                tool: format!("devdesk_{}", method.replace('.', "_")),
                arguments,
                workspace_dir: String::new(),
            }
        } else {
            ports::ConversationObservation::Terminal {
                turn: turn.into(),
                outcome: ports::ProviderTerminal::Completed,
                reason: "script finished".into(),
                quiescent: true,
            }
        }
    }
    fn change(&self, change: ConfigurationChangeSet, scope: &str) {
        let mut actions = self.actions.lock().unwrap();
        actions.push_back((
            "configuration.change.preview".into(),
            json!({"changeset":change,"scope":scope}),
        ));
        actions.push_back((
            "configuration.change.apply".into(),
            json!({"changeset":change,"scope":scope,"preview_hash":"$previous"}),
        ));
    }
}
impl ports::Harness for Scripted {
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        Ok(ports::SessionReceipt {
            external_session: format!("native-{}", r.session.id),
            container_id: "explicit-fixture".into(),
            image_digest: r.execution.image_digest.clone(),
            operation_id: r.execution.operation_id.clone(),
        })
    }
    fn dispatch_turn(&self, r: &ports::TurnDispatch) -> Result<()> {
        use ports::ConversationObservation as O;
        self.turns
            .lock()
            .unwrap()
            .insert(r.session.id.clone(), r.turn.id.clone());
        self.pending.lock().unwrap().insert(
            r.session.id.clone(),
            vec![
                O::Admitted {
                    turn: r.turn.id.clone(),
                    message: Some("input".into()),
                    external_turn: Some(format!("native-{}", r.turn.id)),
                },
                O::Consumed {
                    turn: r.turn.id.clone(),
                    message: Some("input".into()),
                },
                self.next(&r.session, &r.turn.id),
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
        self.replies.lock().unwrap().push(r.clone());
        let turn = self.turns.lock().unwrap()[&s.id].clone();
        self.pending
            .lock()
            .unwrap()
            .insert(s.id.clone(), vec![self.next(s, &turn)]);
        Ok(())
    }
    fn stop_session(&self, _: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        Ok(ports::WorkerStop {
            operation_id: e.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: true,
        })
    }
    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
}
fn cmd(e: &Engine, method: &str, target: Option<&str>, mut payload: Value) -> Value {
    if method == "permission.profile.create" {
        return configuration_fixture::create_profile(e, payload).unwrap();
    }
    let s = e.store.snapshot().unwrap();
    if let Some(row) = target
        .and_then(|id| s.configuration(id).ok())
        .filter(|r| r.r#type == "workflow_controller")
        && payload["epoch"].is_null()
    {
        payload["epoch"] = row.data["epoch"].clone();
    }
    let revision = target.and_then(|id| {
        s.configuration(id)
            .ok()
            .map(|r| r.revision)
            .or_else(|| s.projects.iter().find(|p| p.id == id).map(|p| p.revision))
    });
    e.execute(
        method,
        Command {
            command_id: id(),
            target: target.map(str::to_owned),
            expected_revision: revision,
            payload,
        },
    )
    .unwrap()
}
fn setup(path: &std::path::Path) -> (Engine, Arc<Scripted>, String) {
    let global = Arc::new(GlobalStore::open(path).unwrap());
    let shared = Arc::new(
        Engine::new(
            global.clone(),
            Arc::new(FileArtifacts::new(path.into())),
            runtime::adapters(),
        )
        .with_tool_executor(Arc::new(integrations::NativeTools::new(path).unwrap()))
        .with_configuration_backend(Arc::new(ConfigurationBackend)),
    );
    shared.bootstrap().unwrap();
    shared
        .ensure_default_permissions(&permission_profiles::permission_contract)
        .unwrap();
    runtime::install_software_domain(&shared);
    let creation = Command {
        command_id: id(),
        target: None,
        expected_revision: None,
        payload: json!({"title":"Manager workspace"}),
    };
    let project = global
        .reserve_project(&creation, &devdesk_core::InvocationContext::human(None))
        .unwrap();
    let store = Arc::new(SqliteStore::open_project(path, &project).unwrap());
    let harness = Arc::new(Scripted::default());
    let mut adapters = runtime::adapters();
    adapters.harness = harness.clone();
    let e = Engine::new(
        store.clone(),
        Arc::new(FileArtifacts::new(store.root().into())),
        adapters,
    )
    .with_tool_executor(Arc::new(integrations::NativeTools::new(path).unwrap()))
    .with_configuration_backend(Arc::new(ConfigurationBackend))
    .with_manager_services(ManagerServices {
        shared,
        inventory: global.clone(),
    });
    e.sync_shared_configuration(global.as_ref(), Some("software-development."))
        .unwrap();
    e.bootstrap().unwrap();
    e.execute("project.create", creation).unwrap();
    global
        .publish_project(&e.store.snapshot().unwrap().projects[0])
        .unwrap();
    (e, harness, project)
}
fn drive(e: &Engine, rounds: usize) {
    for _ in 0..rounds {
        e.drive_controllers().unwrap();
        for intent in e.pending_workflow_intents().unwrap() {
            let method = intent.data["method"].as_str().unwrap();
            let c: Command = serde_json::from_value(intent.data["command"].clone()).unwrap();
            let original_fingerprint = devdesk_core::command_fingerprint(method, &c);
            let result = workflow_intents::execute(e, method, c, &original_fingerprint);
            e.observe_workflow_intent(&intent, &result).unwrap();
            result.unwrap();
        }
        e.tick_conversations(2).unwrap();
    }
}

#[test]
fn legacy_controller_messages_use_exact_inputs_and_preserve_the_original_event() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _, project) = setup(dir.path());
    let manager = cmd(&e, "manager.open", Some(&project), json!({}));
    let controller = manager["id"].as_str().unwrap().to_owned();
    let original_command_id = id();
    let input = "Compare the candidate against the frozen test.";
    for command_id in [&original_command_id, &id()] {
        let version = e
            .store
            .snapshot()
            .unwrap()
            .configuration(&controller)
            .unwrap()
            .revision;
        e.execute(
            "orchestration.input",
            Command {
                command_id: command_id.clone(),
                target: Some(controller.clone()),
                expected_revision: Some(version),
                payload: json!({"epoch":1,"input":input}),
            },
        )
        .unwrap();
    }
    // Reproduce the legacy record shape before the actual controller dispatch.
    let state = e.store.snapshot().unwrap();
    let mut inputs = state
        .governance
        .into_iter()
        .filter(|row| row.r#type == "controller_input" && row.definition_id == controller)
        .collect::<Vec<_>>();
    assert_eq!(inputs.len(), 2);
    assert!(
        inputs
            .iter()
            .all(|row| row.data["message_source"]["kind"] == "user")
    );
    let db =
        rusqlite::Connection::open(std::path::Path::new(&e.store.root()).join("project.sqlite3"))
            .unwrap();
    for row in &mut inputs {
        row.data.as_object_mut().unwrap().remove("message_source");
        db.execute(
            "UPDATE governance_records SET data=?1,content_hash=?2 WHERE id=?3",
            rusqlite::params![
                row.data.to_string(),
                content_digest(&row.refs, &row.data),
                row.id
            ],
        )
        .unwrap();
    }
    drop(db);
    drive(&e, 12);
    let state = e.store.snapshot().unwrap();
    let session = state.configuration(&controller).unwrap().data["session_id"].clone();
    let read = || {
        e.query("query.session", &json!({"id":session}), 20)
            .unwrap()
    };
    let event = read()["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["kind"] == "user")
        .unwrap()
        .clone();
    let messages = event["controller_messages"].as_array().unwrap();
    assert_eq!(messages.len(), inputs.len());
    for (message, row) in messages.iter().zip(&inputs) {
        assert_eq!(message["text"], input);
        assert_eq!(message["sender"]["kind"], "user");
        assert_eq!(message["id"], format!("controller-input:{}", row.id));
        assert_eq!(message["time"], row.created_at);
        assert!(row.created_at <= event["time"].as_u64().unwrap());
    }
    let attribute = |row: &ConfigurationRecord, original: &str| {
        e.execute(
        "orchestration.input.attribute",
        Command {
            command_id: id(),
            target: Some(row.id.clone()),
            expected_revision: Some(row.revision),
            payload: json!({"original_command_id":original,"message_source":{"kind":"agent","name":"Codex"},"evidence":"Original tool call receipt"}),
        },
    )
    };
    let mut input_rows = inputs
        .iter()
        .map(|row| state.configuration(&row.id).unwrap());
    let first = input_rows.next().unwrap();
    let second = input_rows.next().unwrap();
    assert!(attribute(first, "unrelated-command").is_err());
    let attribution = attribute(first, &original_command_id)
        .or_else(|_| attribute(second, &original_command_id))
        .unwrap();
    let original_input = state
        .configuration(attribution["input_id"].as_str().unwrap())
        .unwrap();
    e.execute(
        "orchestration.input.attribute",
        Command {
            command_id: id(),
            target: Some(original_input.id.clone()),
            expected_revision: Some(original_input.revision),
            payload: json!({"original_command_id":original_command_id,"supersedes":attribution["id"],"message_source":{"kind":"agent","name":"外部验收 Agent"},"evidence":"External review role verified against the original tool call"}),
        },
    ).unwrap();
    let history = read();
    let updated = history["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|next| next["id"] == event["id"])
        .unwrap();
    assert_eq!(updated["content"], event["content"]);
    let mut messages = messages.clone();
    messages[0]["sender"] = json!({"kind":"agent","name":"外部验收 Agent"});
    assert_eq!(updated["controller_messages"], json!(messages));
}

fn source(kind: &str, identity: &str, project: &str, data: Value) -> SourceDefinition {
    SourceDefinition {
        r#type: kind.into(),
        identity: identity.into(),
        revision: 1,
        name: identity.into(),
        scope: Scope::project(project),
        refs: References::new(),
        data,
    }
}
fn create(source: SourceDefinition) -> ConfigurationOperation {
    ConfigurationOperation::Create { source }
}
fn apply(e: &Engine, operations: Vec<ConfigurationOperation>) {
    let change = ConfigurationChangeSet { operations };
    let preview = e.preview_configuration_change(&change).unwrap();
    cmd(
        e,
        "configuration.change.apply",
        None,
        json!({"changeset":change,"preview_hash":preview["preview_hash"]}),
    );
}
fn revise(mut source: SourceDefinition) -> ConfigurationOperation {
    let base_ref = source_reference(&source.identity, source.revision).unwrap();
    source.revision += 1;
    ConfigurationOperation::Revise {
        base_ref,
        expected_revision: 1,
        source,
    }
}
#[test]
fn manager_five_configuration_scenarios_have_native_receipts_without_feature_or_task() {
    let dir = tempfile::tempdir().unwrap();
    let (e, h, project) = setup(dir.path());
    let spec = source(
        "spec",
        "local-spec",
        &project,
        json!({"schema_version":3,"body":"Specific checks","checks":[{"key":"shape","name":"Shape","instructions":"Check the exact content"}]}),
    );
    let mut delivery = source(
        "delivery_type",
        "local-delivery",
        &project,
        json!({"format":"json","content_schema":{"type":"object"}}),
    );
    delivery
        .refs
        .insert("spec_refs".into(), json!(["local-spec:1"]));
    let workflow = source(
        "workflow",
        "local-workflow",
        &project,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[{"key":"first","name":"first","stage":"work","executor":{"type":"control"}}]}),
    );
    let skill = source(
        "skill",
        "local-skill",
        &project,
        json!({"body":"Original skill","rules":[]}),
    );
    let mut cap = source("capability", "local-capability", &project, json!({}));
    cap.refs = References::from([
        (
            "model_ref".into(),
            json!("builtin-model-gpt-6-2-sol-high:1"),
        ),
        (
            "harness_ref".into(),
            json!("builtin-harness-codex-managed:2"),
        ),
        ("skills".into(), json!(["local-skill:1"])),
        ("tools".into(), json!(["builtin-tool-codex-native:2"])),
    ]);
    let mut agent = source("agent", "local-agent", &project, json!({}));
    agent.refs = References::from([
        (
            "role_ref".into(),
            json!("software-development.role-analyst:2"),
        ),
        ("capability_ref".into(), json!("local-capability:1")),
    ]);
    let unused = source(
        "skill",
        "unused-skill",
        &project,
        json!({"body":"Unused","rules":[]}),
    );
    apply(
        &e,
        vec![
            create(agent.clone()),
            create(cap.clone()),
            create(skill.clone()),
            create(delivery.clone()),
            create(spec.clone()),
            create(workflow.clone()),
            create(unused),
        ],
    );
    h.actions
        .lock()
        .unwrap()
        .push_back(("project.overview".into(), json!({})));
    let mut changed = workflow.clone();
    changed.data["steps"].as_array_mut().unwrap().push(json!({"key":"review","name":"review","stage":"work","dependencies":["first"],"executor":{"type":"control"}}));
    h.change(
        ConfigurationChangeSet {
            operations: vec![revise(changed)],
        },
        "project",
    );
    h.change(
        ConfigurationChangeSet {
            operations: vec![ConfigurationOperation::ManageInstance {
                action: "create".into(),
                reference: None,
                expected_revision: None,
                name: Some("New project specialist".into()),
                agent_ref: Some("local-agent:1".into()),
            }],
        },
        "project",
    );
    let mut new_spec = spec.clone();
    new_spec.data["body"] = json!("Revised specification");
    let mut new_delivery = delivery.clone();
    new_delivery
        .refs
        .insert("spec_refs".into(), json!(["local-spec:2"]));
    h.change(
        ConfigurationChangeSet {
            operations: vec![revise(new_delivery), revise(new_spec)],
        },
        "project",
    );
    let mut new_skill = skill.clone();
    new_skill.data["body"] = json!("Revised method");
    let mut new_cap = cap.clone();
    new_cap
        .refs
        .insert("skills".into(), json!(["local-skill:2"]));
    let mut new_agent = agent.clone();
    new_agent
        .refs
        .insert("capability_ref".into(), json!("local-capability:2"));
    h.change(
        ConfigurationChangeSet {
            operations: vec![revise(new_agent), revise(new_cap), revise(new_skill)],
        },
        "project",
    );
    h.change(
        ConfigurationChangeSet {
            operations: vec![ConfigurationOperation::Retire {
                reference: "unused-skill:1".into(),
                expected_revision: 1,
                reason: "No active consumer".into(),
            }],
        },
        "project",
    );
    let manager = cmd(&e, "manager.open", Some(&project), json!({}));
    cmd(
        &e,
        "orchestration.input",
        manager["id"].as_str(),
        json!({"input":"Execute the five explicit future-configuration changes."}),
    );
    drive(&e, 65);
    let replies = h.replies.lock().unwrap();
    assert_eq!(
        replies.len(),
        11,
        "runtime facts: {:?}",
        e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .filter(|r| matches!(r.r#type.as_str(), "workflow_controller" | "workflow_intent"))
            .map(|r| (&r.id, &r.data))
            .collect::<Vec<_>>()
    );
    assert!(replies.iter().all(|r| r.success), "{:?}", *replies);
    let s = e.store.snapshot().unwrap();
    assert_eq!(
        s.configuration("local-workflow:2").unwrap().data["steps"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        s.configuration("local-delivery:1").unwrap().refs["spec_refs"],
        json!(["local-spec:1"])
    );
    assert_eq!(
        s.configuration("local-delivery:2").unwrap().refs["spec_refs"],
        json!(["local-spec:2"])
    );
    assert_eq!(
        s.configuration("local-capability:1").unwrap().refs["skills"],
        json!(["local-skill:1"])
    );
    assert!(s.configuration("local-agent:2").is_ok());
    assert!(configuration_retired(
        &s,
        s.configuration("unused-skill:1").unwrap()
    ));
    assert!(
        s.governance
            .iter()
            .any(|r| r.r#type == "agent_instance" && r.name == "New project specialist")
    );
    let controller = s.configuration(manager["id"].as_str().unwrap()).unwrap();
    assert_eq!(controller.data["workspace_only"], true);
    assert!(controller.data["root_instance_id"].is_null());
    assert_eq!(
        s.governance
            .iter()
            .filter(|r| r.r#type == "manager_write_authorization")
            .count(),
        5
    );
}
#[test]
fn non_manager_agents_cannot_open_project_management_controllers() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _, project) = setup(dir.path());
    for method in ["manager.open", "orchestration.open"] {
        let error = e
            .execute(
                method,
                Command {
                    command_id: id(),
                    target: Some(project.clone()),
                    expected_revision: Some(e.store.snapshot().unwrap().projects[0].revision),
                    payload: json!({
                        "role_ref": "software-development.role-analyst:2",
                        "agent_ref": crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst"),
                    }),
                },
            )
            .unwrap_err();
        assert!(
            error.message.contains("只有团队主管角色"),
            "{method}: {error}"
        );
    }
    let error = e
        .execute(
            "manager.open",
            Command {
                command_id: id(),
                target: Some(project.clone()),
                expected_revision: Some(e.store.snapshot().unwrap().projects[0].revision),
                payload: json!({"agent_ref":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst")}),
            },
        )
        .unwrap_err();
    assert!(error.message.contains("只有团队主管角色"), "{error}");
    assert!(
        !e.store
            .snapshot()
            .unwrap()
            .governance
            .iter()
            .any(|r| r.r#type == "workflow_controller")
    );
    let manager = cmd(&e, "manager.open", Some(&project), json!({}));
    assert_eq!(
        manager["controller"]["role_ref"],
        crate::runtime::shipped("software-development.role-team-manager")
    );
}

#[test]
fn native_manager_read_tools_finish_with_durable_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let (e, h, project) = setup(dir.path());
    h.actions.lock().unwrap().extend([
        (
            "configuration.read".into(),
            json!({"id":"software-development.role-team-manager:2","pointer":"/data"}),
        ),
        ("project.overview".into(), json!({})),
    ]);
    let manager = cmd(&e, "manager.open", Some(&project), json!({}));
    cmd(
        &e,
        "orchestration.input",
        manager["id"].as_str(),
        json!({"input":"Read-only context probe"}),
    );
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        let engine = &e;
        scope.spawn(move || {
            drive(engine, 12);
            tx.send(()).unwrap();
        });
        let completed = rx.recv_timeout(std::time::Duration::from_secs(10));
        assert!(
            completed.is_ok(),
            "native manager read tools did not finish within their bounded fixture timeout"
        );
    });
    assert_eq!(h.replies.lock().unwrap().len(), 2);
    assert!(h.replies.lock().unwrap().iter().all(|r| r.success));
}

#[test]
fn project_records_are_paginated_chunked_and_cross_project_queries_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _, project) = setup(dir.path());
    let body = "可续读的规范正文\n".repeat(10000);
    apply(
        &e,
        vec![create(source(
            "skill",
            "large-skill",
            &project,
            json!({"body":body,"rules":[]}),
        ))],
    );
    let first = e
        .manager_knowledge("configuration.catalog", &project, &json!({"limit":2}))
        .unwrap();
    assert_eq!(first["records"].as_array().unwrap().len(), 2);
    assert!(first["next_offset"].is_number());
    let next=e.manager_knowledge("configuration.catalog",&project,&json!({"limit":2,"offset":first["next_offset"],"snapshot_digest":first["snapshot_digest"]})).unwrap();
    assert_ne!(first["records"][0]["id"], next["records"][0]["id"]);
    let mut text = String::new();
    let mut offset = json!(0);
    let mut digest = Value::Null;
    loop {
        let mut p =
            json!({"id":"large-skill:1","pointer":"/data/body","offset":offset,"max_bytes":1024});
        if !digest.is_null() {
            p["value_digest"] = digest.clone();
        }
        let page = e
            .manager_knowledge("configuration.read", &project, &p)
            .unwrap();
        text.push_str(page["value_chunk"].as_str().unwrap());
        digest = page["value_digest"].clone();
        offset = page["next_offset"].clone();
        if offset.is_null() {
            break;
        }
    }
    assert_eq!(serde_json::from_str::<String>(&text).unwrap(), body);
    assert!(
        e.manager_knowledge(
            "project.overview",
            &project,
            &json!({"project_id":"another-project"})
        )
        .is_err()
    );
}
#[test]
fn manager_global_scope_requires_frozen_grant_and_stale_native_calls_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (e, h, project) = setup(dir.path());
    let mut shared = source(
        "skill",
        "unauthorized-shared",
        &project,
        json!({"body":"shared source","rules":[]}),
    );
    shared.scope = Scope::global();
    h.actions.lock().unwrap().push_back((
        "configuration.change.preview".into(),
        json!({"scope":"global","changeset":{"operations":[{"type":"create","source":shared}]}}),
    ));
    let manager = cmd(&e, "manager.open", Some(&project), json!({}));
    cmd(
        &e,
        "orchestration.input",
        manager["id"].as_str(),
        json!({"input":"Attempt an explicitly ungranted shared write"}),
    );
    drive(&e, 12);
    assert_eq!(h.replies.lock().unwrap().len(), 1);
    assert!(!h.replies.lock().unwrap()[0].success);
    assert!(
        e.manager_services
            .as_ref()
            .unwrap()
            .shared
            .store
            .snapshot()
            .unwrap()
            .configuration("unauthorized-shared:1")
            .is_err()
    );
    h.actions
        .lock()
        .unwrap()
        .push_back(("project.overview".into(), json!({})));
    cmd(
        &e,
        "orchestration.input",
        manager["id"].as_str(),
        json!({"input":"Read current project"}),
    );
    let mut queued = None;
    for _ in 0..10 {
        drive(&e, 1);
        queued = e
            .store
            .snapshot()
            .unwrap()
            .governance
            .into_iter()
            .find(|r| r.r#type == "controller_tool_call" && r.data["status"] == "prepared");
        if queued.is_some() {
            break;
        }
    }
    let queued = queued.unwrap();
    cmd(
        &e,
        "orchestration.takeover",
        manager["id"].as_str(),
        json!({}),
    );
    e.drive_controllers().unwrap();
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(&queued.id)
            .unwrap()
            .data["status"],
        "failed"
    );
}
fn grant_shared_scope(e: &Engine, project: &str) -> Value {
    let s = e.store.snapshot().unwrap();
    // Keep the package's project ceiling, including its networked test role.
    // The global Harness binding can select a narrower profile.
    let defaults = e.configuration_defaults(Some(project)).unwrap();
    let old = s
        .configuration(defaults["harness_permission_ref"].as_str().unwrap())
        .unwrap();
    let mut data = old.data.clone();
    data["policy"]["platform"]["allowed_operations"]
        .as_array_mut()
        .unwrap()
        .push(json!("configuration.global.write"));
    let mut payload =
        json!({"name":"Human-granted shared editor","scope":Scope::project(project),"data":data});
    for (k, v) in &old.refs {
        payload[k] = v.clone();
    }
    let permission = cmd(e, "permission.profile.create", None, payload);
    // A manager override cannot widen the project ceiling, even if a profile exists.
    let denied = e
        .execute(
            "manager.open",
            Command {
                command_id: id(),
                target: Some(project.into()),
                expected_revision: Some(e.store.snapshot().unwrap().projects[0].revision),
                payload: json!({"harness_permission_ref":permission["id"]}),
            },
        )
        .unwrap_err();
    assert_eq!(denied.code, "permission_denied");
    cmd(
        e,
        "project.configuration.update",
        Some(project),
        json!({
            "workflow_ref":defaults["workflow_ref"],"role_agent_bindings":defaults["role_agent_bindings"],
            "harness_permission_ref":permission["id"], "sandbox_permission_ref":defaults["sandbox_permission_ref"],
            "test_configuration":runtime::fixture_test_configuration()
        }),
    );
    permission
}

#[test]
fn explicitly_granted_shared_publication_keeps_actor_and_does_not_change_current_policy() {
    let dir = tempfile::tempdir().unwrap();
    let (e, h, project) = setup(dir.path());
    let permission = grant_shared_scope(&e, &project);
    let mut shared = source(
        "skill",
        "authorized-shared",
        &project,
        json!({"body":"shared source","rules":[]}),
    );
    shared.scope = Scope::global();
    h.change(
        ConfigurationChangeSet {
            operations: vec![create(shared)],
        },
        "global",
    );
    let manager = cmd(
        &e,
        "manager.open",
        Some(&project),
        json!({"harness_permission_ref":permission["id"]}),
    );
    cmd(
        &e,
        "orchestration.input",
        manager["id"].as_str(),
        json!({"input":"Publish this future shared skill"}),
    );
    drive(&e, 18);
    assert_eq!(h.replies.lock().unwrap().len(), 2);
    assert!(h.replies.lock().unwrap().iter().all(|r| r.success));
    let shared = e
        .manager_services
        .as_ref()
        .unwrap()
        .shared
        .store
        .snapshot()
        .unwrap();
    assert!(shared.configuration("authorized-shared:1").is_ok());
    assert!(shared.governance.iter().any(
        |r| r.r#type == "command_context" && r.data["context"]["actor"]["kind"] == "controller"
    ));
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(manager["id"].as_str().unwrap())
            .unwrap()
            .data["harness_permission_ref"],
        permission["id"]
    );
}
#[test]
fn instance_changes_preview_stably_and_keep_old_sessions_and_revisions_readable() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _, project) = setup(dir.path());
    let agent=e.configuration_defaults(Some(&project)).unwrap()["role_agent_bindings"]["software-development.role-analyst:2"].as_str().unwrap().to_owned();
    let change = ConfigurationChangeSet {
        operations: vec![ConfigurationOperation::ManageInstance {
            action: "create".into(),
            reference: None,
            expected_revision: None,
            name: Some("Stable instance".into()),
            agent_ref: Some(agent.clone()),
        }],
    };
    let a = e.preview_configuration_change(&change).unwrap();
    let b = e.preview_configuration_change(&change).unwrap();
    assert_eq!(a["preview_hash"], b["preview_hash"]);
    apply(&e, change.operations);
    let original = e
        .store
        .snapshot()
        .unwrap()
        .governance
        .into_iter()
        .find(|r| r.r#type == "agent_instance" && r.name == "Stable instance")
        .unwrap();
    apply(
        &e,
        vec![ConfigurationOperation::ManageInstance {
            action: "rebind".into(),
            reference: Some(original.id.clone()),
            expected_revision: Some(original.revision),
            name: None,
            agent_ref: Some(agent),
        }],
    );
    let s = e.store.snapshot().unwrap();
    let next = s
        .governance
        .iter()
        .find(|r| {
            r.r#type == "agent_instance"
                && r.definition_id == original.definition_id
                && r.version == 2
        })
        .unwrap();
    assert_eq!(s.configuration(&original.id).unwrap().data, original.data);
    apply(
        &e,
        vec![ConfigurationOperation::ManageInstance {
            action: "remove".into(),
            reference: Some(next.id.clone()),
            expected_revision: Some(next.revision),
            name: None,
            agent_ref: None,
        }],
    );
    let s = e.store.snapshot().unwrap();
    assert!(configuration_retired(
        &s,
        s.configuration(&original.id).unwrap()
    ));
    assert!(s.configuration(&next.id).is_ok());
}
#[test]
fn manager_workspace_edits_future_configuration_while_rust_owns_root() {
    let dir = tempfile::tempdir().unwrap();
    let (e, h, project) = setup(dir.path());
    let workflow = source(
        "workflow",
        "rust-work",
        &project,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[{"key":"one","name":"one","stage":"work","executor":{"type":"control"}}]}),
    );
    apply(&e, vec![create(workflow)]);
    let manager = cmd(&e, "manager.open", Some(&project), json!({}));
    let root = cmd(
        &e,
        "workflow.start",
        Some(&project),
        json!({"workflow_ref":"rust-work:1","role_agent_bindings":{},"orchestration":{"mode":"rust"}}),
    );
    assert_eq!(
        e.store
            .snapshot()
            .unwrap()
            .configuration(manager["id"].as_str().unwrap())
            .unwrap()
            .data["status"],
        "active"
    );
    h.change(
        ConfigurationChangeSet {
            operations: vec![create(source(
                "skill",
                "future-skill",
                &project,
                json!({"body":"future","rules":[]}),
            ))],
        },
        "project",
    );
    cmd(
        &e,
        "orchestration.input",
        manager["id"].as_str(),
        json!({"input":"Edit future configuration while Rust retains root control"}),
    );
    drive(&e, 18);
    assert!(h.replies.lock().unwrap().iter().all(|r| r.success));
    let s = e.store.snapshot().unwrap();
    assert!(s.configuration("future-skill:1").is_ok());
    assert_eq!(
        e.workflow_driver_query(&json!({"id":root["id"]})).unwrap()["driver"]["data"]["mode"],
        "rust"
    );
    assert!(
        s.configuration(manager["id"].as_str().unwrap())
            .unwrap()
            .data["root_instance_id"]
            .is_null()
    );
}
#[test]
fn authorized_manager_cross_store_adoption_preserves_staged_actor() {
    let dir = tempfile::tempdir().unwrap();
    let (e, h, project) = setup(dir.path());
    let permission = grant_shared_scope(&e, &project);
    let mut spec = source(
        "spec",
        "transferred-spec",
        &project,
        json!({"schema_version":3,"body":"Transferred","checks":[{"key":"shape","name":"Shape","instructions":"Verify structure"}]}),
    );
    spec.scope = Scope::global();
    let mut delivery = source(
        "delivery_type",
        "adopted-delivery",
        &project,
        json!({"format":"json","content_schema":{"type":"object"}}),
    );
    delivery
        .refs
        .insert("spec_refs".into(), json!(["transferred-spec:1"]));
    h.actions.lock().unwrap().push_back(("configuration.transfer.stage".into(),json!({"global_changeset":{"operations":[{"type":"create","source":spec}]},"project_changeset":{"operations":[{"type":"create","source":delivery}]}})));
    h.actions.lock().unwrap().push_back((
        "configuration.transfer.apply".into(),
        json!({"id":"$previous_transfer"}),
    ));
    let manager = cmd(
        &e,
        "manager.open",
        Some(&project),
        json!({"harness_permission_ref":permission["id"]}),
    );
    cmd(
        &e,
        "orchestration.input",
        manager["id"].as_str(),
        json!({"input":"Publish and adopt the exact staged configuration"}),
    );
    drive(&e, 18);
    let replies = h.replies.lock().unwrap();
    assert_eq!(replies.len(), 2);
    assert!(replies.iter().all(|r| r.success), "{:?}", *replies);
    let s = e.store.snapshot().unwrap();
    assert_eq!(
        s.configuration("adopted-delivery:1").unwrap().refs["spec_refs"],
        json!(["transferred-spec:1"])
    );
    let shared = e
        .manager_services
        .as_ref()
        .unwrap()
        .shared
        .store
        .snapshot()
        .unwrap();
    assert!(shared.configuration("transferred-spec:1").is_ok());
    let transfer = shared
        .governance
        .iter()
        .find(|r| r.r#type == "configuration_transfer")
        .unwrap();
    assert_eq!(transfer.data["status"], "completed");
    assert_eq!(transfer.data["actor"]["kind"], "controller");
}
#[test]
fn skill_package_and_permission_binding_share_preview_validation_without_execution() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _, project) = setup(dir.path());
    let import = ConfigurationChangeSet {
        operations: vec![ConfigurationOperation::ImportSkill {
            name: "Packaged skill".into(),
            package: SkillPackage {
                body: "Use the declared tool".into(),
                description: "fixture package".into(),
                files: vec![SkillFile {
                    path: "notes.md".into(),
                    content: "inert package asset".into(),
                }],
                requires_tools: vec!["builtin-tool-codex-native:2".into()],
                source: "inline fixture".into(),
                scripts_disabled: true,
            },
            source_revision_id: None,
        }],
    };
    let a = e.preview_configuration_change(&import).unwrap();
    let b = e.preview_configuration_change(&import).unwrap();
    assert_eq!(a["preview_hash"], b["preview_hash"]);
    apply(&e, import.operations);
    let s = e.store.snapshot().unwrap();
    assert!(
        s.governance
            .iter()
            .any(|r| r.r#type == "skill_package" && r.name == "Packaged skill")
    );
    let mut harness = s
        .configuration("builtin-harness-codex-managed:2")
        .unwrap()
        .source();
    harness.identity = "project-harness".into();
    harness.revision = 1;
    harness.scope = Scope::project(&project);
    apply(&e, vec![create(harness)]);
    let s = e.store.snapshot().unwrap();
    let target = permission_target(&s, PermissionTargetKind::Harness, "project-harness:1").unwrap();
    let change = ConfigurationChangeSet {
        operations: vec![ConfigurationOperation::PermissionBindings {
            bindings: vec![
                json!({"target":target,"permission_revision_id":"builtin-permission-harness-read-only:2","expected_revision":0}),
            ],
        }],
    };
    let a = e.preview_configuration_change(&change).unwrap();
    assert_eq!(
        a["preview_hash"],
        e.preview_configuration_change(&change).unwrap()["preview_hash"]
    );
    apply(&e, change.operations);
    assert!(active_permission_binding(&e.store.snapshot().unwrap(), &target).is_some());
}

#[test]
fn a_workflow_declared_role_owns_its_controller_but_not_the_manager_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, harness, project) = setup(dir.path());
    let role = source(
        "role",
        "editor-controller",
        &project,
        json!({"instructions":"Coordinate this workflow."}),
    );
    let catalog = engine.store.configuration_snapshot().unwrap();
    let defaults = current_template_defaults(&catalog.state).unwrap();
    let default_role = defaults["orchestrator_role_ref"].as_str().unwrap();
    let default_agent = defaults["role_agent_bindings"][default_role]
        .as_str()
        .unwrap();
    let manager = catalog.state.configuration(default_agent).unwrap();
    let mut agent = source("agent", "editor-agent", &project, json!({}));
    agent
        .refs
        .insert("role_ref".into(), json!("editor-controller:1"));
    agent.refs.insert(
        "capability_ref".into(),
        manager.refs["capability_ref"].clone(),
    );
    apply(&engine, vec![create(role), create(agent)]);

    let draft = cmd(
        &engine,
        "workflow.create",
        None,
        json!({
            "scope": format!("project:{project}"),
            "name":"Editorial controller",
            "document":{
                "schema_version":6,"orchestrator_role_ref":"editor-controller:1",
                "stages":[{"key":"work","name":"Work"}],
                "steps":[{
                    "key":"one","name":"One","stage":"work",
                    "executor":{"type":"control"},"confirmation":"human"
                }]
            }
        }),
    );
    let workflow = cmd(&engine, "workflow.publish", draft["id"].as_str(), json!({}));
    let root = cmd(
        &engine,
        "workflow.start",
        Some(&project),
        json!({
            "workflow_ref":workflow["id"],"orchestration":{"mode":"agent-workflow"},
            "role_agent_bindings":{"editor-controller:1":"editor-agent:1"}
        }),
    );
    let state = engine.store.snapshot().unwrap();
    let controller = state
        .governance
        .iter()
        .find(|row| {
            row.r#type == "workflow_controller" && row.data["root_instance_id"] == root["id"]
        })
        .expect("initial controller belongs to this workflow");
    assert_eq!(controller.data["role_ref"], "editor-controller:1");
    assert_eq!(controller.data["agent_revision_id"], "editor-agent:1");
    let root_id = root["id"].as_str().unwrap();
    let view = engine
        .query("query.workflow_control", &json!({"id":root_id}), 0)
        .unwrap();
    let execution_id = view["runtime"]["steps"][0]["id"].as_str().unwrap();
    let dispatch = json!({
        "instance_id":root_id, "expected_revision":view["record"]["revision"],
        "plan_revision_id":view["runtime"]["active_plan_revision_id"],
        "control_version":view["runtime"]["control_version"],
        "expected_step_revision":view["steps"][0]["step_revision"],
        "execution_id":execution_id, "step":"one",
    });
    harness.actions.lock().unwrap().extend([
        (
            "workflow.inspect".into(),
            json!({"id":root_id,"view":"summary"}),
        ),
        ("workflow.step.dispatch".into(), dispatch),
    ]);
    drive(&engine, 18);
    let replies = harness.replies.lock().unwrap();
    assert_eq!(replies.len(), 2);
    for reply in replies.iter() {
        assert!(reply.success, "{:?}", reply.error);
    }
    drop(replies);
    let view = engine
        .query("query.workflow_control", &json!({"id":root_id}), 0)
        .unwrap();
    let step = &view["runtime"]["steps"][0];
    let decision = json!({
        "execution_id":execution_id,"step":"one",
        "input_digest":step["input_digest"],"outputs":step["outputs"],
        "reason":"Reviewed the exact editorial output",
    });
    cmd(
        &engine,
        "workflow.step.confirm",
        Some(root_id),
        decision.clone(),
    );
    cmd(&engine, "workflow.step.accept", Some(root_id), decision);
    cmd(&engine, "workflow.complete", Some(root_id), json!({}));
    let finished = engine.store.snapshot().unwrap();
    assert_eq!(
        finished.configuration(root_id).unwrap().data["status"],
        "completed"
    );
    assert!(finished.governance.iter().any(|row| {
        row.r#type == "workflow_confirmation"
            && row.definition_id == execution_id
            && row.data["actor"]["kind"] == "human"
    }));
    let error = engine
        .execute(
            "manager.open",
            Command {
                command_id: id(),
                target: Some(project),
                expected_revision: Some(state.projects[0].revision),
                payload: json!({"role_ref":"editor-controller:1","agent_ref":"editor-agent:1"}),
            },
        )
        .unwrap_err();
    assert!(error.message.contains("只有团队主管角色"), "{error}");
}
