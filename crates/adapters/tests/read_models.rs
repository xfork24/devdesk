//! SQL projection fixtures deliberately contain an unreadable historical plan.
//! They do not represent a dispatched worker or a workflow acceptance run.
use devdesk_adapters::{FileArtifacts, SqliteStore, performance};
use devdesk_core::{
    CatalogStore, Command, Engine, EntityStore, ResourceCommitStore, RuntimeQueueStore,
    WorkflowReadStore, read_models::*,
};
use std::sync::Arc;
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
use devdesk_domain::{References, content_digest};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

const PROJECT: &str = "c8516249-60a3-444a-988d-e5bf0e257611";
const OTHER: &str = "f62ddc57-2b83-4c67-b8d6-a7dbbfaaeea8";
fn record(conn: &Connection, project: &str, id: &str, kind: &str, definition: &str, data: Value) {
    record_in_scope(
        conn,
        &format!("project:{project}"),
        id,
        kind,
        definition,
        data,
    );
}
fn record_in_scope(
    conn: &Connection,
    scope: &str,
    id: &str,
    kind: &str,
    definition: &str,
    mut data: Value,
) {
    if kind == "workflow_instance"
        && let Some(project) = scope.split(':').nth(1)
    {
        data["project_id"] = json!(project);
    }
    conn.execute("INSERT INTO governance_records(id,type,definition_id,scope,name,version,supersedes,content_hash,refs,data,immutable,revision,created_at) VALUES(?1,?2,?3,?4,?1,1,NULL,?5,'{}',?6,0,7,1)",
        params![id,kind,definition,json!(scope).to_string(),content_digest(&References::new(),&data),data.to_string()]).unwrap();
    if kind == "workflow_instance" {
        // Direct SQL fault fixtures must seed the transactional display rows
        // too; production resource commits maintain them atomically.
        conn.execute(
            "INSERT INTO workflow_display_headers(instance_id,record) VALUES(?1,?2)",
            params![id, json!({"id":id,"revision":7,"data":data}).to_string()],
        )
        .unwrap();
        for step in data["steps"].as_array().into_iter().flatten() {
            conn.execute("INSERT INTO workflow_display_steps(instance_id,execution_id,data,step_revision) VALUES(?1,?2,?3,1)",params![id,step["id"].as_str().unwrap(),step.to_string()]).unwrap();
        }
    }
}
fn fixture(
    root: &std::path::Path,
    project: &str,
    text: &str,
) -> (Arc<SqliteStore>, Connection, Value) {
    let store = Arc::new(SqliteStore::open_project(root, project).unwrap());
    let engine = Engine::new(
        store.clone(),
        Arc::new(FileArtifacts::new(std::path::PathBuf::from(store.root()))),
        runtime::adapters(),
    );
    engine.bootstrap().unwrap();
    engine
        .execute(
            "project.create",
            Command {
                command_id: "fixture-project".into(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"Fixture"}),
            },
        )
        .unwrap();
    let (session, turn) = runtime::queue_conversation(&engine, project);
    let conn = Connection::open(
        SqliteStore::project_path(root, project)
            .unwrap()
            .join("project.sqlite3"),
    )
    .unwrap();
    // Runtime rows below are projection/fault fixtures, not accepted worker receipts.
    let steps=(0..30).map(|n|json!({"id":format!("execution-{n}"),"step":format!("step-{n}"),"path":format!("work/{n}"),"status":"waiting_input","reason":"需补充输入"})).collect::<Vec<_>>();
    record(
        &conn,
        project,
        "root",
        "workflow_instance",
        "root",
        json!({"owner_id":project,"root_instance_id":"root","active_plan_revision_id":"frozen-plan","control_version":3,"status":"running","steps":steps,"plan":{"$source":"not-a-restorable-plan","large_history":"x".repeat(100_000)}}),
    );
    record(
        &conn,
        project,
        "controller",
        "workflow_controller",
        "root",
        json!({"project_id":project,"owner_id":project,"root_instance_id":"root","role_ref":"role:1","agent_revision_id":"agent:1","harness_permission_ref":"permission:1","session_id":session,"epoch":3,"status":"active","reason":text}),
    );
    record(
        &conn,
        project,
        "driver",
        "workflow_driver",
        "root",
        json!({"mode":"rust","epoch":4,"reason":text}),
    );
    for n in 0..35 {
        conn.execute("INSERT INTO conversation_events(id,session_id,turn_id,sequence,deduplication_key,kind,content,time) VALUES(?1,?2,?3,?4,?1,'assistant',?5,1)",params![format!("message-{n}"),session,turn,n,text]).unwrap();
        record(
            &conn,
            project,
            &format!("call-{n}"),
            "controller_tool_call",
            "controller",
            json!({"method":"workflow.inspect","status":"succeeded","receipt":{"status":"applied","body":"x".repeat(10_000)}}),
        );
    }
    let request = json!({"operation":"apply","arguments":{"exact_content":"原始内容".repeat(10_000),"wide_integer":u64::MAX},"reason":"需要明确决定"});
    for n in 0..15 {
        record(
            &conn,
            project,
            &format!("decision-{n}"),
            "workflow_pending_decision",
            "root",
            json!({"status":"pending","plan_revision_id":"plan:1","request":request}),
        );
    }
    for n in 0..25 {
        record(
            &conn,
            project,
            &format!("child-{n}"),
            "workflow_instance",
            "child",
            json!({"owner_id":project,"root_instance_id":"root","parent_execution_id":"execution-0","status":"running"}),
        );
    }
    conn.execute(
        "INSERT INTO events(target,kind,detail,time) VALUES('root','fixture','',1)",
        [],
    )
    .unwrap();
    (store, conn, request)
}

#[test]
fn workflow_reason_reads_exact_text_without_unpacking_the_plan() {
    let directory = tempfile::tempdir().unwrap();
    let reason = format!("{}\n第 3 项必须回答。", "需要补充原始材料。".repeat(100));
    let (store, conn, _) = fixture(directory.path(), PROJECT, &reason);
    record(
        &conn,
        PROJECT,
        "blocked-child",
        "workflow_instance",
        "child",
        json!({"owner_id":PROJECT,"root_instance_id":"root","parent_execution_id":"execution-0",
            "status":"running","steps":[{"id":"blocked-execution","status":"waiting_input","reason":reason}],
            "plan":{"$source":"not-a-restorable-plan"}}),
    );
    let error = "核对失败，需要原始证据。".repeat(300);
    record(
        &conn,
        PROJECT,
        "reconciliation",
        "workflow_reconciliation",
        "blocked-execution",
        json!({"instance_id":"blocked-child","status":"unresolved","error":{"message":error}}),
    );
    let selected = store
        .workflow_reason("blocked-child", Some("blocked-execution"))
        .unwrap();
    assert_eq!(selected["reason"], reason);
    assert_eq!(selected["revision"], 1);
    assert_eq!(selected["reconciliation_message"], error);
    assert_eq!(selected["reconciliation_revision"], 7);
    assert_eq!(
        store.workflow_reason("blocked-child", None).unwrap()["reason"],
        reason
    );
    assert!(
        store
            .workflow_reason("root", Some("blocked-execution"))
            .is_err()
    );
    record(
        &conn,
        OTHER,
        "outside",
        "workflow_instance",
        "outside",
        json!({"owner_id":OTHER,"root_instance_id":"outside","steps":[{"id":"outside-step","reason":"另一个项目"}]}),
    );
    assert!(
        store
            .workflow_reason("outside", Some("outside-step"))
            .is_err()
    );
}

#[test]
fn summaries_are_bounded_and_never_restore_unreadable_history_or_authorize_actions() {
    let directory = tempfile::tempdir().unwrap();
    let (store, conn, original) = fixture(directory.path(), PROJECT, &"甲".repeat(5000));
    let query = ControllerQuery::parse(&json!({"root_instance_id":"root"})).unwrap();
    let trace = performance::Trace::start();
    let controller = store.orchestration_summary(&query).unwrap();
    let driver = store.workflow_driver_summary("root").unwrap();
    let management = store.workflow_management_summary("root", 0).unwrap();
    let measurement = trace.finish();
    for stage in [
        "project.full_snapshot",
        "project.transaction",
        "source.restore_reference",
        "source.restore_records",
    ] {
        assert!(
            measurement["spans"][stage].is_null(),
            "{stage}: {measurement}"
        );
    }
    assert_eq!(controller.cursor, conn.last_insert_rowid() as u64);
    assert_eq!(controller.messages.len(), 10);
    assert!(
        controller
            .messages
            .iter()
            .all(|m| m.truncated && m.content_excerpt.chars().count() == 512)
    );
    assert!(controller.more.messages && controller.more.calls && controller.more.decisions);
    assert_eq!(controller.calls.len(), 5);
    assert_eq!(controller.decisions.len(), 10);
    let older=store.orchestration_summary(&ControllerQuery::parse(&json!({"root_instance_id":"root","decision_before":controller.next_decision_before})).unwrap()).unwrap();
    assert_eq!(older.decisions.len(), 5);
    assert!(!older.more.decisions);
    assert!(
        older
            .decisions
            .iter()
            .all(|row| !controller.decisions.iter().any(|newer| newer.id == row.id))
    );
    assert!(serde_json::to_vec(&controller).unwrap().len() <= 64 * 1024);
    assert!(serde_json::to_vec(&driver).unwrap().len() <= 64 * 1024);
    assert!(driver.observed_only && driver.waiting_more);
    assert_eq!(driver.waiting.len(), 20);
    assert_eq!(driver.instance_revision, 7);
    for step in &driver.waiting {
        assert_eq!(step.revision, 7);
        assert_eq!(step.plan_revision_id, "frozen-plan");
        assert_eq!(step.control_version, 3);
        assert_eq!(step.step_revision, 1);
    }
    assert_eq!(management.record.revision, 7);
    assert!(management.observed_only && management.children_more);
    assert_eq!(management.children.len(), 20);
    assert!(serde_json::to_vec(&management).unwrap().len() <= 64 * 1024);
    let older = store
        .workflow_management_summary("root", management.next_child_offset.unwrap())
        .unwrap();
    assert_eq!(older.children.len(), 5);
    assert!(!older.children_more);
    let detail = store
        .workflow_decision(&controller.decisions[0].id)
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&detail.data.request_json).unwrap(),
        original
    );
    assert_eq!(detail.revision, controller.decisions[0].revision);
}

#[test]
fn manager_cards_use_exact_display_facts_without_rebuilding_historical_plans() {
    let directory = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(directory.path(), PROJECT, "经理摘要");
    let update = |id: &str, data: Value| {
        conn.execute(
            "UPDATE governance_records SET data=?2,content_hash=?3 WHERE id=?1",
            params![
                id,
                data.to_string(),
                content_digest(&References::new(), &data)
            ],
        )
        .unwrap();
        if data["steps"].is_array() {
            conn.execute(
                "UPDATE workflow_display_headers SET record=json_set(record,'$.data',json(?2)) WHERE instance_id=?1",
                params![id, data.to_string()],
            )
            .unwrap();
            for step in data["steps"].as_array().unwrap() {
                conn.execute(
                    "UPDATE workflow_display_steps SET data=?3 WHERE instance_id=?1 AND execution_id=?2",
                    params![id, step["id"].as_str().unwrap(), step.to_string()],
                )
                .unwrap();
            }
        }
    };
    let mut root: Value = conn
        .query_row(
            "SELECT data FROM governance_records WHERE id='root'",
            [],
            |row| row.get::<_, String>(0),
        )
        .map(|text| serde_json::from_str(&text).unwrap())
        .unwrap();
    root["active_plan_revision_id"] = json!("plan:1");
    root["steps"][0]["status"] = json!("waiting_confirmation");
    root["steps"][0]["input_digest"] = json!("original-input");
    root["steps"][0]["outputs"] = json!({"result":"original-output"});
    update("root", root.clone());
    let request = json!({"operation":"workflow.step.confirm","arguments":{"execution_id":"execution-0","input_digest":"original-input","outputs":{"result":"original-output"}},"interaction":{"title":"真实人类请求"}});
    for n in 0..15 {
        update(
            &format!("decision-{n}"),
            json!({"status":"pending","plan_revision_id":"plan:1","request":request}),
        );
    }
    update(
        "child-0",
        json!({"project_id":PROJECT,"owner_id":PROJECT,"root_instance_id":"root","parent_execution_id":"execution-0","active_plan_revision_id":"child-plan:1","status":"running"}),
    );
    record(
        &conn,
        PROJECT,
        "signed-child-decision",
        "workflow_pending_decision",
        "child-0",
        json!({"status":"approved","plan_revision_id":"child-plan:1","request":{"operation":"inspect","arguments":{}},"decision_ref":"exact-human-decision","reason":"人类原始意见"}),
    );
    let engine = Engine::new(
        store.clone(),
        Arc::new(FileArtifacts::new(std::path::PathBuf::from(store.root()))),
        runtime::adapters(),
    );
    // Measure the ordinary refresh path separately from the initial immutable
    // catalog load; the unreadable historical plan must never be expanded.
    engine.store.configuration_snapshot().unwrap();
    let trace = performance::Trace::start();
    let view = engine
        .query(
            "query.orchestration",
            &json!({"root_instance_id":"root"}),
            1,
        )
        .unwrap();
    let measurement = trace.finish();
    for stage in [
        "project.full_snapshot",
        "source.restore_reference",
        "source.restore_records",
    ] {
        assert!(measurement["spans"][stage].is_null(), "{measurement}");
    }
    let cards = view["decisions"].as_array().unwrap();
    assert_eq!(cards.len(), 11);
    assert!(cards.iter().all(|card| card["current"] == true));
    let signed = cards
        .iter()
        .find(|card| card["id"] == "signed-child-decision")
        .unwrap();
    assert_eq!(signed["ancestor_instance_ids"], json!(["root"]));
    assert_eq!(signed["data"]["decision_ref"], "exact-human-decision");
    assert_eq!(signed["data"]["reason"], "人类原始意见");
    assert!(serde_json::to_vec(&view).unwrap().len() < 32 * 1024);
    root["steps"][0]["outputs"] = json!({"result":"different-output"});
    update("root", root.clone());
    let changed = engine
        .query(
            "query.orchestration",
            &json!({"root_instance_id":"root"}),
            1,
        )
        .unwrap();
    assert!(
        changed["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|card| card["definition_id"] == "root")
            .all(|card| card["current"] == false)
    );
    root["steps"][0]["outputs"] = json!({"result":"original-output"});
    root["steps"][0]["status"] = json!("completed");
    update("root", root.clone());
    let context = store
        .workflow_decision_context("root", Some("execution-0"))
        .unwrap();
    assert_eq!(
        context.execution.unwrap().status,
        devdesk_domain::StepExecutionStatus::Completed
    );
    assert!(
        store
            .workflow_decision_context("root", Some("not-current-execution"))
            .unwrap()
            .execution
            .is_none()
    );
    let other = SqliteStore::open_project(directory.path(), OTHER).unwrap();
    assert!(other.workflow_decision_context("root", None).is_err());
    root["parent_execution_id"] = json!("execution-0");
    update("root", root);
    assert!(
        store
            .workflow_decision_context("root", None)
            .unwrap_err()
            .message
            .contains("循环")
    );
}

#[test]
fn identities_are_scoped_and_a_global_session_cannot_leak_through_a_controller_reference() {
    let directory = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(directory.path(), PROJECT, "Project A");
    let (other, _other_conn, _) = fixture(directory.path(), OTHER, "Project B");
    let query = ControllerQuery::parse(&json!({"id":"controller"})).unwrap();
    assert_eq!(
        store.orchestration_summary(&query).unwrap().messages[0].content_excerpt,
        "Project A"
    );
    assert_eq!(
        other.orchestration_summary(&query).unwrap().messages[0].content_excerpt,
        "Project B"
    );
    record(
        &conn,
        OTHER,
        "foreign-controller",
        "workflow_controller",
        "root",
        json!({"project_id":PROJECT,"owner_id":PROJECT,"epoch":1}),
    );
    assert!(
        store
            .orchestration_summary(
                &ControllerQuery::parse(&json!({"id":"foreign-controller"})).unwrap()
            )
            .unwrap()
            .record
            .is_none()
    );
    record(
        &conn,
        OTHER,
        "foreign-decision",
        "workflow_pending_decision",
        "root",
        json!({"status":"pending","plan_revision_id":"plan:1","request":{}}),
    );
    assert_eq!(
        store
            .workflow_decision("foreign-decision")
            .unwrap_err()
            .code,
        "not_found"
    );
    conn.execute("INSERT INTO sessions(id,owner_id,agent,harness,sandbox,origin,project_id,runtime_binding,scope) VALUES('global-session','global',?1,'fixture','fixture','external','00000000-0000-4000-8000-000000000000','{}','global')",[runtime::shipped("software-development.agent-gpt-6-2-sol-analyst")]).unwrap();
    conn.execute("INSERT INTO turns(id,project_id,session_id,client_message_id,input,input_digest,status,consumed,revision) VALUES('global-turn','00000000-0000-4000-8000-000000000000','global-session','global-message','fixture','digest','queued',0,1)",[]).unwrap();
    conn.execute("INSERT INTO conversation_events(id,session_id,turn_id,sequence,deduplication_key,kind,content,time) VALUES('global-event','global-session','global-turn',1,'global-event','assistant','Global secret',1)",[]).unwrap();
    conn.execute("UPDATE governance_records SET data=json_set(data,'$.session_id','global-session') WHERE id='controller'",[]).unwrap();
    assert!(
        store
            .orchestration_summary(&query)
            .unwrap()
            .messages
            .is_empty()
    );
}

#[test]
fn owner_lookup_prefers_the_newer_controller_after_archive_reordering() {
    let directory = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(directory.path(), PROJECT, "Current");
    conn.execute(
        "UPDATE governance_records SET created_at=2 WHERE id='controller'",
        [],
    )
    .unwrap();
    // A former run can have a higher rowid in the reconstructed archive.
    record(
        &conn,
        PROJECT,
        "previous",
        "workflow_controller",
        "old-root",
        json!({"project_id":PROJECT,"owner_id":PROJECT,"root_instance_id":"old-root",
            "role_ref":"role:1","agent_revision_id":"agent:1","harness_permission_ref":"permission:1",
            "epoch":7,"status":"closed"}),
    );
    for (selector, expected) in [
        (
            json!({"owner_id":PROJECT,"workspace_only":false}),
            "controller",
        ),
        (json!({"root_instance_id":"old-root"}), "previous"),
    ] {
        let query = ControllerQuery::parse(&selector).unwrap();
        assert_eq!(
            store
                .orchestration_summary(&query)
                .unwrap()
                .record
                .unwrap()
                .id,
            expected
        );
    }
}

#[test]
fn an_uncommitted_writer_does_not_hold_up_committed_summary_reads() {
    let directory = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(directory.path(), PROJECT, "Committed");
    conn.execute_batch("BEGIN IMMEDIATE; UPDATE governance_records SET revision=8,data=json_set(data,'$.status','closed') WHERE id='controller';").unwrap();
    let view = store
        .orchestration_summary(&ControllerQuery::parse(&json!({"owner_id":PROJECT})).unwrap())
        .unwrap();
    assert_eq!(view.record.as_ref().unwrap().revision, 7);
    assert_eq!(view.record.as_ref().unwrap().data.status, "active");
    conn.execute_batch("ROLLBACK;").unwrap();
    assert!(ControllerQuery::parse(&json!({"id":"controller","owner_id":PROJECT})).is_err());
    assert!(ControllerQuery::parse(&json!({"owner_id":PROJECT,"workspace_only":"false"})).is_err());
    assert!(ControllerQuery::parse(&json!({"id":"controller","decision_before":null})).is_err());
    assert!(ControllerQuery::parse(&json!({"id":"controller","owner_id":null})).is_err());
    assert!(ControllerQuery::parse(&json!({"id":"controller","other_project":OTHER})).is_err());
}

#[test]
fn large_configuration_bindings_are_marked_without_expanding_the_plan() {
    let directory = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(directory.path(), PROJECT, "Committed");
    let bindings = json!({"long-role":"x".repeat(9000)});
    conn.execute("UPDATE governance_records SET data=json_set(data,'$.role_agent_bindings',json(?1)) WHERE id='root'",[bindings.to_string()]).unwrap();
    let view = store.workflow_management_summary("root", 0).unwrap();
    assert!(view.record.data.configuration_truncated);
    assert!(view.record.data.role_agent_bindings.is_empty());
    assert!(serde_json::to_vec(&view).unwrap().len() <= 64 * 1024);
}

#[test]
fn a_real_feature_root_and_its_driver_are_read_without_restoring_the_plan() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(SqliteStore::open_project(root.path(), PROJECT).unwrap());
    let engine = Engine::new(
        store.clone(),
        Arc::new(FileArtifacts::new(std::path::PathBuf::from(store.root()))),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(
        devdesk_adapters::integrations::NativeTools::new(root.path()).unwrap(),
    ));
    engine.bootstrap().unwrap();
    let command = |key: &str,
                   target: Option<String>,
                   expected_revision: Option<u64>,
                   payload: Value| Command {
        command_id: key.into(),
        target,
        expected_revision,
        payload,
    };
    engine
        .execute(
            "project.create",
            command(
                "project",
                None,
                None,
                json!({"title":"Real feature source scope"}),
            ),
        )
        .unwrap();
    runtime::bind_default_permissions(&engine);
    runtime::configure_project(&engine, PROJECT);
    let defaults = engine.configuration_defaults(Some(PROJECT)).unwrap();
    let project_rev = engine.store.project_metadata().unwrap().revision;
    let started = engine
        .execute(
            "workflow.start",
            command(
                "start-root",
                Some(PROJECT.into()),
                Some(project_rev),
                json!({
                    "workflow_ref": defaults["workflow_ref"],
                    "inputs": {"feature":{"title":"Real feature source scope","initial_requirement":"Read the original feature and driver."}},
                    "role_agent_bindings": defaults["role_agent_bindings"],
                }),
            ),
        )
        .unwrap();
    let root_id = started["id"].as_str().unwrap();
    let state = store.snapshot().unwrap();
    let instance = state
        .governance
        .iter()
        .find(|row| row.r#type == "workflow_instance" && row.id == root_id)
        .unwrap()
        .clone();
    let id = instance.id.as_str();
    assert_eq!(instance.scope, devdesk_domain::Scope::project(PROJECT));
    let epoch = state
        .governance
        .iter()
        .find(|row| row.r#type == "workflow_driver" && row.definition_id == id)
        .and_then(|row| row.data["epoch"].as_u64())
        .unwrap_or(0);
    engine
        .execute(
            "workflow.driver.select",
            command(
                "driver",
                Some(id.into()),
                Some(instance.revision),
                json!({"mode":"rust","expected_driver_epoch":epoch}),
            ),
        )
        .unwrap();
    // Read projection fixture, not a signed decision or worker acceptance.
    let conn = Connection::open(
        SqliteStore::project_path(root.path(), PROJECT)
            .unwrap()
            .join("project.sqlite3"),
    )
    .unwrap();
    record_in_scope(
        &conn,
        &instance.scope.0,
        "feature-decision",
        "workflow_pending_decision",
        id,
        json!({"status":"pending","plan_revision_id":instance.data["active_plan_revision_id"],"request":{"operation":"pause","arguments":{}}}),
    );
    let trace = performance::Trace::start();
    let management = store.workflow_management_summary(id, 0).unwrap();
    let driver = store.workflow_driver_summary(id).unwrap();
    let decision = store.workflow_decision("feature-decision").unwrap();
    let measurement = trace.finish();
    assert_eq!(management.record.data.owner_id, PROJECT);
    assert_eq!(management.record.data.project_id, PROJECT);
    assert_eq!(driver.root_instance_id, id);
    assert_eq!(driver.driver.unwrap().data.mode, "rust");
    assert_eq!(decision.revision, 7);
    assert!(measurement["spans"]["project.full_snapshot"].is_null());
    assert!(measurement["spans"]["source.restore_reference"].is_null());
}

#[test]
fn d08_delivery_receipts_are_bound_to_project_owner_run_and_candidate() {
    let root = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(root.path(), PROJECT, "receipts");
    let owner = "ad000000-0000-4000-8000-000000000001";
    let key = devdesk_domain::domain_entity_key(PROJECT, owner);
    let payload = json!({"id":owner,"project_id":PROJECT,"type_ref":"sample.item:1","revision":1,"data":{},"relations":{}});
    record(
        &conn,
        PROJECT,
        &key,
        "domain_entity",
        &key,
        json!({"digest":"sample","payload":payload.to_string()}),
    );
    let start = |run: &str| {
        record(
            &conn,
            PROJECT,
            run,
            "workflow_instance",
            owner,
            json!({"owner_id":owner,"status":"completed","root_instance_id":run,"steps":[]}),
        )
    };
    let selection = serde_json::from_value(json!({"types":["sample.item:1"],
        "scope":{"key":"/owner","workflow_receipts":true}}))
    .unwrap();
    let delivery = || {
        devdesk_core::handler_entities_for(
            store.as_ref(),
            PROJECT,
            &selection,
            &json!({"owner":owner}),
            ("sample", 1),
        )
        .unwrap()["entities"][0]["workflow"]["delivery"]
            .clone()
    };
    let write = |data: Value| {
        assert_eq!(conn.execute(
            "UPDATE governance_records SET data=?1,content_hash=?2,revision=revision+1 WHERE id='workflow-delivery:run'",
            params![data.to_string(),content_digest(&References::new(),&data)]
        ).unwrap(),1);
    };
    start("foreign");
    assert!(delivery().is_null());
    let candidate = "1".repeat(40);
    let pr = json!({"number":13,"url":"https://github.com/fixture/example/pull/13","merged":false,
        "head_branch":"candidate","base_branch":"main","head":candidate,"base":"2".repeat(40),
        "marker":format!("<!-- devdesk:project={PROJECT}:merge=run -->"),"repository":"fixture/example"});
    let publication = json!({"source_revision":"3".repeat(40),"source_branch":"shared-name","revision":candidate,
        "workspace_id":"workspace","operation_id":"op","tree":"7".repeat(40),
        "owner_id":owner,"pull_request":pr,"target_revision":"2".repeat(40)});
    let mut data = json!({"publication":publication,"synchronized":false});
    let mut foreign = data.clone();
    foreign["publication"]["pull_request"]["marker"] =
        json!(format!("<!-- devdesk:project={PROJECT}:merge=foreign -->"));
    record(
        &conn,
        OTHER,
        "workflow-delivery:foreign",
        "workflow_delivery",
        "foreign",
        foreign,
    );
    assert!(delivery().is_null());
    start("run");
    record(
        &conn,
        PROJECT,
        "workflow-delivery:run",
        "workflow_delivery",
        "run",
        json!({}),
    );
    assert!(delivery().is_null());
    for (path, foreign) in [
        ("/publication/owner_id", OTHER),
        ("/publication/pull_request/head", "stale"),
        ("/publication/pull_request/marker", "foreign"),
    ] {
        let mut bad = data.clone();
        *bad.pointer_mut(path).unwrap() = json!(foreign);
        write(bad);
        assert!(delivery().is_null(), "{path}");
    }
    write(data.clone());
    assert_eq!(delivery()["candidate_revision"], candidate);
    data["publication"]["revision"] = json!("4".repeat(40));
    data["publication"]["pull_request"]["head"] = json!("4".repeat(40));
    data["synchronized"] = json!(true);
    data["completion"] = json!({"publication":publication,"pull_request":pr,"synchronized":true,
        "sync":{"synchronized":true,"revision":"5".repeat(40)}});
    data["completion"]["pull_request"]["merged"] = json!(true);
    write(data.clone());
    assert!(delivery().is_null());
    data["completion"]["publication"] = data["publication"].clone();
    data["completion"]["pull_request"]["head"] = json!("4".repeat(40));
    data["completion"]["revision"] = json!("5".repeat(40));
    write(data.clone());
    assert!(delivery().is_null());
    data["completion"]["pull_request"]["merge_commit"] = json!("5".repeat(40));
    for field in [
        "repository",
        "marker",
        "base",
        "head",
        "head_branch",
        "base_branch",
        "merge_commit",
        "merged",
        "number",
    ] {
        let mut bad = data.clone();
        bad["completion"]["pull_request"][field] = json!("foreign");
        write(bad);
        assert!(delivery().is_null(), "{field}");
    }
    let mut bad = data.clone();
    bad["completion"]["sync"]["revision"] = json!("6".repeat(40));
    write(bad);
    assert!(delivery().is_null());
    write(data);
    assert_eq!(delivery()["merged_revision"], "5".repeat(40));
    assert_eq!(delivery()["merged"], true);
    start("newer-run");
    assert!(delivery().is_null());
}

#[test]
fn d05_scoped_queues_match_sqlite_membership_and_their_last_page() {
    let root = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(root.path(), PROJECT, "scoped");
    let save = |id: &str, kind: &str, relations: Value| {
        let key = devdesk_domain::domain_entity_key(PROJECT, id);
        let payload = json!({"id":id,"project_id":PROJECT,"type_ref":kind,"revision":1,
                          "data":{"title":id},"relations":relations});
        record(
            &conn,
            PROJECT,
            &key,
            "domain_entity",
            &key,
            json!({"digest":"sample","payload":payload.to_string()}),
        );
    };
    let selection = serde_json::from_value(json!({
        "types":["sample.child:1"],"max_items":50,"scope":{"key":"/id","relation":"parent",
        "target_type":"sample.parent:1","page_after":"/after","workflow_receipts":true}
    }))
    .unwrap();
    let read = |id: &str, after: Value| {
        devdesk_core::handler_entities_for(
            store.as_ref(),
            PROJECT,
            &selection,
            &json!({"id":id,"after":after}),
            ("sample", 2),
        )
    };
    let parent = "ad000000-0000-4000-8000-000000000001";
    assert_eq!(read(parent, Value::Null).unwrap_err().code, "not_found");
    conn.execute_batch("BEGIN").unwrap();
    save(OTHER, "sample.parent:1", json!({}));
    for n in 0..205 {
        save(
            &format!("0d000000-0000-4000-8000-{n:012}"),
            "sample.child:1",
            json!({"parent":[OTHER]}),
        );
    }
    save(parent, "sample.parent:1", json!({}));
    conn.execute_batch("COMMIT").unwrap();
    let mut count = 0;
    for size in [0, 1, 49, 50, 51, 199, 200, 201, 1000] {
        conn.execute_batch("BEGIN").unwrap();
        for n in count..size {
            save(
                &format!("ad000000-0000-4000-a000-{n:012}"),
                "sample.child:1",
                json!({"parent":[parent]}),
            );
        }
        conn.execute_batch("COMMIT").unwrap();
        count = size;
        let expected:Vec<String>=conn.prepare("SELECT json_extract(json_extract(data,'$.payload'),'$.id')
            FROM governance_records WHERE type='domain_entity' AND owner_project=?1
            AND json_extract(json_extract(data,'$.payload'),'$.relations.parent[0]')=?2 ORDER BY id")
            .unwrap().query_map(params![PROJECT,parent],|row|row.get(0)).unwrap()
            .collect::<rusqlite::Result<_>>().unwrap();
        assert_eq!(expected.len(), size);
        let mut received = vec![];
        let mut after = Value::Null;
        loop {
            let page = read(parent, after).unwrap();
            assert_eq!(page["target"]["id"], parent);
            let items = page["entities"].as_array().unwrap();
            assert_eq!(items.len(), 50.min(size - received.len()));
            received.extend(items.iter().map(|v| v["id"].as_str().unwrap().to_owned()));
            after = page["next_after"].clone();
            assert_eq!(page["truncated"], received.len() < size);
            assert_eq!(after.is_string(), received.len() < size);
            if after.is_null() {
                break;
            }
        }
        assert_eq!(received, expected);
    }
    let first = read(parent, Value::Null).unwrap();
    let key =
        devdesk_domain::domain_entity_key(PROJECT, first["entities"][0]["id"].as_str().unwrap());
    conn.execute(
        "UPDATE governance_records SET data=json_set(data,'$.deleted',1) WHERE id=?1",
        [key],
    )
    .unwrap();
    let changed = read(parent, Value::Null).unwrap();
    assert_eq!(changed["entities"][0]["id"], first["entities"][1]["id"]);
}

#[test]
fn scoped_entities_find_the_last_of_201_and_resume_after_the_page() {
    let root = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(root.path(), PROJECT, "scoped");
    let mut rows: Vec<_> = (0..201)
        .map(|i| {
            let id = format!("10000000-0000-4000-8000-{i:012}");
            (devdesk_domain::domain_entity_key(PROJECT, &id), id)
        })
        .collect();
    rows.sort();
    for (n, (key, id)) in rows.iter().enumerate() {
        let payload = json!({"id":id, "project_id":PROJECT, "type_ref":"sample.item:1",
            "revision":1, "data":{"body":"界".repeat(1400)},
            "relations":{"batch":[OTHER],"owner":[if n == 200 { OTHER } else { PROJECT }]}});
        record(
            &conn,
            PROJECT,
            key,
            "domain_entity",
            key,
            json!({"digest":"sample","payload":payload.to_string()}),
        );
    }
    let lookup = |scope: Value, input: Value| {
        let selection = serde_json::from_value(json!({
            "types":["sample.item:1"],"max_items":200,"scope":scope
        }))
        .unwrap();
        devdesk_core::handler_entities_for(
            store.as_ref(),
            PROJECT,
            &selection,
            &input,
            ("sample", 7),
        )
    };
    let last = &rows[200].1;
    conn.execute("INSERT INTO domain_entity_index(entity_key, project_id, type_ref, field, text_value) VALUES(?1,?2,'sample.item:1','label','chosen')",params![rows[200].0,PROJECT]).unwrap();
    for phase in ["first", "repeat"] {
        let start = std::time::Instant::now();
        let indexed = lookup(
            json!({"key":"/value","index":"label"}),
            json!({"value":"chosen"}),
        )
        .unwrap();
        let elapsed = start.elapsed();
        assert_eq!(indexed["entities"].as_array().unwrap().len(), 1);
        assert_eq!(indexed["entities"][0]["id"], *last);
        eprintln!(
            "D12 {phase} indexed 1/201 in {}us, {} returned bytes",
            elapsed.as_micros(),
            indexed["entities"].to_string().len()
        );
    }
    let by_owner = |phase: &str| {
        let start = std::time::Instant::now();
        let found = lookup(json!({"key":"/id","relation":"owner"}), json!({"id":OTHER})).unwrap();
        eprintln!(
            "D12 {phase} related 1/201 in {}us, {} returned bytes",
            start.elapsed().as_micros(),
            found["entities"].to_string().len()
        );
        found
    };
    let owner = by_owner("first");
    assert_eq!(by_owner("repeat"), owner);
    assert_eq!(owner["entities"].as_array().unwrap().len(), 1);
    assert_eq!(owner["entities"][0]["id"], *last);
    let direct = lookup(json!({"key":"/id"}), json!({"id":last})).unwrap();
    assert_eq!(direct["entities"], owner["entities"]);
    let all = json!({"key":"/id","relation":"batch","page_after":"/after"});
    let first = lookup(all.clone(), json!({"id":OTHER})).unwrap();
    let another = tempfile::tempdir().unwrap();
    let (other, _, _) = fixture(another.path(), OTHER, "other");
    let selection = serde_json::from_value(json!({
        "types":["sample.item:1"], "max_items":200,"scope":all
    }))
    .unwrap();
    let resume = json!({"id":OTHER,"after":first["next_after"]});
    for (db, project, binding) in [
        (&other, OTHER, ("sample", 7)),
        (&store, PROJECT, ("another", 7)),
        (&store, PROJECT, ("sample", 8)),
    ] {
        assert_eq!(
            devdesk_core::handler_entities_for(db.as_ref(), project, &selection, &resume, binding)
                .unwrap_err()
                .code,
            "entity_cursor_stale"
        );
    }
    // No total byte limit: the page is cut only by `max_items`, and the next page resumes after it.
    let page = first["entities"].as_array().unwrap();
    assert_eq!(page.len(), 200);
    let second = lookup(all, json!({"id":OTHER,"after":first["next_after"]})).unwrap();
    assert_eq!(second["entities"].as_array().unwrap().len(), 1);
    assert_eq!(second["truncated"], false);
    let ids = page
        .iter()
        .chain(second["entities"].as_array().unwrap())
        .map(|entity| entity["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        rows.iter().map(|row| row.1.as_str()).collect::<Vec<_>>()
    );
}

#[test]
fn execution_workspace_pages_native_facts_and_excludes_unrelated_history() {
    let root = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(root.path(), PROJECT, "excerpt");
    // SQL-only large-history/fault fixtures; no worker or external action is claimed.
    for n in 0..101 {
        let entity_id = format!("f-{n:03}");
        let key = devdesk_domain::domain_entity_key(PROJECT, &entity_id);
        let payload = json!({
            "id": entity_id,
            "project_id": PROJECT,
            "type_ref": "software-development.feature:1",
            "revision": 1,
            "data": {"title": "title".repeat(20)},
            "relations": {},
        });
        record(
            &conn,
            PROJECT,
            &key,
            "domain_entity",
            &key,
            json!({"digest": "fixture", "payload": payload.to_string()}),
        );
    }
    let data = |owner: &str, parent: Option<&str>| json!({"owner_id":owner,"root_instance_id":"feature-root","parent_execution_id":parent,"status":"running","steps":[{"id":"invoke","status":"running"}],"plan":{"$source":"cannot-be-restored","standard_ref":"standard:1"},"role_agent_bindings":{"enormous":"x".repeat(100_000)}});
    record(
        &conn,
        PROJECT,
        "feature-root",
        "workflow_instance",
        "f-000",
        data("f-000", None),
    );
    record(
        &conn,
        PROJECT,
        "task-root",
        "workflow_instance",
        "task-0",
        data("task-0", Some("invoke")),
    );
    record(
        &conn,
        PROJECT,
        "invocation",
        "workflow_invocation",
        "invoke",
        json!({"child_instance_id":"task-root","member_identity":"task-0"}),
    );
    record_in_scope(
        &conn,
        "global",
        "leak",
        "workflow_instance",
        "task-0",
        data("task-0", None),
    );
    record(
        &conn,
        OTHER,
        "other",
        "workflow_instance",
        "f-000",
        data("f-000", None),
    );
    let request =
        ExecutionWorkspaceQuery::parse(&json!({"project_id":PROJECT,"limit":50})).unwrap();
    let trace = performance::Trace::start();
    let first = store.execution_workspace(&request).unwrap();
    let trace = trace.finish();
    assert!(serde_json::to_vec(&first).unwrap().len() < 64 * 1024);
    for name in [
        "project.full_snapshot",
        "source.restore_records",
        "catalog.build",
        "project.transaction",
    ] {
        assert!(trace["spans"][name].is_null(), "{trace}");
    }
    let page1 = store
        .domain_entity_page(&devdesk_core::read_models::DomainEntityQuery {
            types: vec!["software-development.feature:1".into()],
            after: None,
            limit: 50,
            filter: Default::default(),
        })
        .unwrap();
    assert_eq!(page1.records.len(), 50);
    assert!(page1.more);
    let last_id =
        serde_json::from_str::<Value>(&page1.records.last().unwrap().payload).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
    let page2 = store
        .domain_entity_page(&devdesk_core::read_models::DomainEntityQuery {
            types: vec!["software-development.feature:1".into()],
            after: Some(devdesk_domain::domain_entity_key(PROJECT, &last_id)),
            limit: 50,
            filter: Default::default(),
        })
        .unwrap();
    assert_eq!(page2.records.len(), 50);
    assert!(page2.more);
    let last_id_2 = serde_json::from_str::<Value>(&page2.records.last().unwrap().payload).unwrap()
        ["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let page3 = store
        .domain_entity_page(&devdesk_core::read_models::DomainEntityQuery {
            types: vec!["software-development.feature:1".into()],
            after: Some(devdesk_domain::domain_entity_key(PROJECT, &last_id_2)),
            limit: 50,
            filter: Default::default(),
        })
        .unwrap();
    assert_eq!(page3.records.len(), 1);
    assert!(!page3.more);
    let window = |filter| {
        store
            .domain_entity_page(&devdesk_core::read_models::DomainEntityQuery {
                types: vec!["software-development.feature:1".into()],
                after: None,
                limit: 2,
                filter: serde_json::from_value(filter).unwrap(),
            })
            .unwrap()
    };
    let newest = window(json!({"window":{"offset":2}}));
    assert_eq!(
        serde_json::from_str::<Value>(&newest.records[0].payload).unwrap()["id"],
        "f-098"
    );
    assert!(newest.more);
    assert_eq!(newest.summary.as_ref().unwrap()["total"], 101);
    let running = window(json!({"window":{"offset":0,"activity":"running"}}));
    assert_eq!(running.records.len(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(&running.records[0].payload).unwrap()["id"],
        "f-000"
    );
    assert_eq!(
        running.summary.unwrap(),
        json!({"total":101,"running":1,"blocked":0,"waiting_confirmation":0,"matching":1})
    );
    let selected = ExecutionWorkspaceQuery::parse(
        &json!({"project_id":PROJECT,"feature_id":"f-000","limit":50}),
    )
    .unwrap();
    let selected = store.execution_workspace(&selected).unwrap();
    assert_eq!(selected.workflow_roots.len(), 1);
    assert_eq!(selected.workflow_roots[0].id, "feature-root");
}

#[test]
fn scheduling_counts_active_turns_once_and_reads_committed_facts_without_restoration() {
    let root = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(root.path(), PROJECT, "excerpt");
    let session: String = conn
        .query_row("SELECT id FROM sessions LIMIT 1", [], |row| row.get(0))
        .unwrap();
    for n in 0..2 {
        conn.execute("INSERT INTO executions(id,session_id,operation_id,image_digest,status,writer_revoked) VALUES(?1,?2,?1,'fixture','running',0)",params![format!("count-execution-{n}"),session]).unwrap();
    }
    for (status, expected) in [
        ("queued", 0),
        ("dispatching", 1),
        ("running", 1),
        ("waiting_interaction", 1),
        ("needs_reconciliation", 1),
        ("completed", 0),
        ("failed", 0),
        ("cancelled", 0),
    ] {
        conn.execute("UPDATE turns SET status=?1", [status])
            .unwrap();
        assert_eq!(
            store.active_conversation_count().unwrap(),
            expected,
            "{status}"
        );
        assert_eq!(
            store.scheduling_hints().unwrap().running_conversations,
            expected,
            "{status}"
        );
    }
    conn.execute("UPDATE turns SET status='running'", [])
        .unwrap();
    conn.execute_batch("BEGIN IMMEDIATE; UPDATE executions SET writer_revoked=1;")
        .unwrap();
    let trace = performance::Trace::start();
    let hints = store.scheduling_hints().unwrap();
    assert!(hints.live && hints.pending);
    assert_eq!(hints.running_conversations, 1);
    assert_eq!(store.active_conversation_count().unwrap(), 1);
    let trace = trace.finish();
    for name in [
        "project.full_snapshot",
        "source.restore_records",
        "project.transaction",
        "catalog.build",
    ] {
        assert!(trace["spans"][name].is_null(), "{trace}");
    }
    conn.execute_batch("COMMIT;").unwrap();
    assert_eq!(store.active_conversation_count().unwrap(), 0);
}

#[test]
fn event_tails_mark_large_events_for_reset_without_copying_their_bodies() {
    let root = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(root.path(), PROJECT, "excerpt");
    let cursor = store.event_cursor().unwrap();
    conn.execute(
        "INSERT INTO events(target,kind,detail,time) VALUES('root','large',?1,1)",
        ["x".repeat(1_000_000)],
    )
    .unwrap();
    conn.execute("INSERT INTO events(target,kind,detail,time) VALUES('root','small','exact persisted detail',1)",[]).unwrap();
    let hints = store.event_hints_after(cursor, 100).unwrap();
    assert_eq!(hints.len(), 2);
    assert!(hints[0].omitted && hints[0].event.detail.is_empty());
    assert!(!hints[1].omitted);
    assert_eq!(hints[1].event.detail, "exact persisted detail");
    let exact = store.events_after(cursor, 100).unwrap();
    assert_eq!(exact[0].detail.len(), 1_000_000);
    assert_eq!(exact[1].id, hints[1].event.id);
}

#[test]
fn operational_tool_filter_recognizes_compacted_bound_tool_references() {
    let root = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(root.path(), PROJECT, "excerpt");
    let data = json!({"status":"succeeded","remote_effect":"applied","invocation":{"tool":{"$source":"bound_tool","tool_ref":"original-tool:1","binding_ref":"original-binding:1"}}});
    conn.execute("INSERT INTO governance_records(id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at) VALUES('compacted-call','tool_call','compacted-call',?1,'Compacted external call',1,'fixture','{}',?2,0,1,1)",params![json!(format!("project:{PROJECT}")).to_string(),data.to_string()]).unwrap();
    store.configuration_snapshot().unwrap();
    let trace = performance::Trace::start();
    let value = store
        .operational_read(
            "query.tool_calls",
            &json!({"tool_ref":"original-tool:1","view":"summary"}),
        )
        .unwrap();
    assert_eq!(value["total"], 1);
    assert_eq!(value["records"][0]["id"], "compacted-call");
    assert_eq!(value["records"][0]["data"]["status"], "succeeded");
    assert_eq!(value["records"][0]["metadata_only"], true);
    assert_eq!(
        store
            .operational_read(
                "query.tool_calls",
                &json!({"tool_ref":"different-tool:1","view":"summary"})
            )
            .unwrap()["total"],
        0
    );
    let mixed = store
        .operational_read(
            "query.history",
            &json!({"include_tool_calls":true,"view":"summary","limit":100}),
        )
        .unwrap();
    assert!(
        mixed["records"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["call"]["id"] == "compacted-call"
                && item["call"]["metadata_only"] == true)
    );
    store
        .operational_read("query.history", &json!({"view":"summary"}))
        .unwrap();
    let measured = trace.finish();
    for stage in [
        "catalog.read",
        "catalog.build",
        "project.full_snapshot",
        "project.transaction",
        "source.restore_records",
        "workflow.compile",
    ] {
        assert!(measured["spans"][stage].is_null(), "{measured}");
    }
}

#[test]
fn exact_material_link_reads_an_imported_delivery_in_its_workflow_scope() {
    use devdesk_core::read_models::WorkflowReadingView;

    let directory = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(directory.path(), PROJECT, "Material");
    for (id, instance) in [("imported", "root"), ("unrelated", "another-root")] {
        record(
            &conn,
            PROJECT,
            id,
            "typed_material",
            instance,
            json!({"root_instance_id":instance,"project_id":PROJECT,
                "delivery_ref":"fixture-delivery:1","value":{"body":"Recorded input"}}),
        );
    }
    conn.execute(
        "UPDATE governance_records SET immutable=1 WHERE type='typed_material'",
        [],
    )
    .unwrap();
    let read = |id| {
        store.workflow_reading(
            WorkflowReadingView::Materials,
            &json!({"owner_id":PROJECT,"output_id":id}),
        )
    };
    let value = read("imported").unwrap();
    assert_eq!(value["record"]["id"], "imported");
    assert_eq!(value["output"]["value"]["body"], "Recorded input");
    assert_eq!(read("unrelated").unwrap_err().code, "not_found");
}

#[test]
fn carried_forward_reports_appear_once_without_hiding_older_reports() {
    let directory = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(directory.path(), PROJECT, "Material");
    let execution = |id, output, round| {
        json!({
            "id":id,"workflow_instance_id":"retained-root","node_id":"report-node",
            "plan_revision_id":"report-plan","step":"report","status":"completed",
            "round":round,"outputs":{"result":output}
        })
    };
    let current = execution("retained-execution", "retained-report", 2);
    record(
        &conn,
        PROJECT,
        "retained-root",
        "workflow_instance",
        "retained-root",
        json!({"owner_id":PROJECT,"root_instance_id":"retained-root","status":"running",
            "workflow_ref":"fixture-workflow:1","steps":[current]}),
    );
    record(
        &conn,
        PROJECT,
        "report-plan",
        "workflow_plan_revision",
        "retained-root",
        json!({"instance_id":"retained-root","plan":{"workflow_ref":"fixture-workflow:1","document":{
            "schema_version":4,
            "steps":[{"key":"report","node_id":"report-node","name":"Produce Report",
                      "stage":"report","executor":{"type":"control"}}]
        }}}),
    );
    for (id, output, round, archived) in [
        (
            "retained-execution",
            "retained-report",
            2,
            "archive-retained",
        ),
        ("earlier-execution", "earlier-report", 1, "archive-earlier"),
    ] {
        record(
            &conn,
            PROJECT,
            archived,
            "workflow_execution_history",
            id,
            execution(id, output, round),
        );
        record(
            &conn,
            PROJECT,
            output,
            "workflow_output",
            id,
            json!({"execution_id":id,"port":"result","delivery_ref":"fixture-report:1","value":{"summary":output}}),
        );
    }
    let read = |params| {
        store
            .workflow_reading(WorkflowReadingView::Materials, &params)
            .unwrap()
    };
    let exact = read(json!({"owner_id":PROJECT,"execution_id":"retained-execution"}));
    assert_eq!(exact["total"], 1);
    assert_eq!(exact["records"][0]["id"], "retained-report");
    assert_eq!(exact["records"][0]["historical"], false);
    let directory = read(json!({"owner_id":PROJECT,"view":"directory"}));
    assert_eq!(directory["total"], 2);
    assert_eq!(directory["groups"][0]["group_size"], 2);
    assert!(directory.get("selected").is_none());
    let search = read(json!({"owner_id":PROJECT,"view":"directory","search":"produce report"}));
    assert_eq!(search, directory);
    let default = || read(json!({"owner_id":PROJECT,"view":"directory","include_default":true}));
    let preview = default();
    let earlier = read(json!({"owner_id":PROJECT,"output_id":"earlier-report"}));
    assert_eq!(preview["groups"], directory["groups"]);
    assert_eq!(preview["selected"], earlier);
    assert_eq!(
        read(
            json!({"owner_id":PROJECT,"output_id":"earlier-report","execution_id":"earlier-execution"})
        ),
        earlier
    );
    let mismatched_execution = store
        .workflow_reading(
            WorkflowReadingView::Materials,
            &json!({"owner_id":PROJECT,"output_id":"earlier-report","execution_id":"retained-execution"}),
        )
        .unwrap_err();
    assert_eq!(mismatched_execution.code, "not_found");
    let group = &directory["groups"][0]["group_id"];
    let group_page = read(json!({"owner_id":PROJECT,"group_id":group,"offset":1,"limit":1}));
    assert_eq!(group_page["total"], 2);
    assert_eq!(group_page["records"][0]["id"], "retained-report");
    let beyond_group = read(json!({"owner_id":PROJECT,"group_id":group,"offset":2,"limit":1}));
    assert_eq!(beyond_group["total"], 2);
    assert_eq!(beyond_group["records"], json!([]));
    conn.execute(
        "UPDATE governance_records SET data=json_set(data,'$.value',?1) WHERE id='earlier-report'",
        ["x".repeat(65_537)],
    )
    .unwrap();
    let large = default();
    assert_eq!(large["total"], 2);
    assert!(large.get("selected").is_none());
    let first = read(json!({"owner_id":PROJECT,"limit":1}));
    let second = read(json!({"owner_id":PROJECT,"offset":1,"limit":1}));
    assert_eq!(first["records"][0]["id"], "earlier-report");
    assert_eq!(second["records"][0]["id"], "retained-report");
    assert_eq!(second["total"], 2);

    let execute = |params| {
        store
            .workflow_reading(WorkflowReadingView::Executions, &params)
            .unwrap()
    };
    let page = execute(
        json!({"owner_id":PROJECT,"instance_id":"retained-root","include_default":true,"view":"directory"}),
    );
    let exact = execute(json!({"owner_id":PROJECT,"instance_id":"retained-root",
                              "execution_id":"retained-execution","view":"without_facts"}));
    assert_eq!(page["selected"], exact);
    assert_eq!(page["selected"]["record"]["id"], "retained-execution");
    assert!(page["selected"].get("facts").is_none());
}

#[test]
fn exact_control_reads_do_not_restore_an_unrelated_plan_and_expose_original_pr_creation() {
    let directory = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(directory.path(), PROJECT, "Control");
    let engine = Engine::new(
        store.clone(),
        Arc::new(FileArtifacts::new(store.root().into())),
        runtime::adapters(),
    );
    let execution = json!({"id":"publish-execution","workflow_instance_id":"root","workflow_revision_id":"missing:1","plan_revision_id":"missing-plan","node_id":"node","contract_digest":"digest","path":"/publish","step":"publish","round":1,"sequence":1,"status":"running","input_digest":"inputs","inputs":{"document":"exact input"},"outputs":{},"agent_revision_id":null,"session_id":null,"turn_id":null,"tool_call_id":"publish-execution","started":1,"finished":null,"reason":""});
    conn.execute(
        "UPDATE governance_records SET data=json_set(data,'$.steps',json(?1)) WHERE id='root'",
        [json!([execution]).to_string()],
    )
    .unwrap();
    record(
        &conn,
        PROJECT,
        "material",
        "typed_material",
        "material",
        json!({"root_instance_id":"root","value":{"body":"exact output"}}),
    );
    record(
        &conn,
        PROJECT,
        "publish-execution",
        "platform_call",
        "publish-execution",
        json!({"handler":"git.publish","issuer":"kernel_platform","root_instance_id":"root","status":"dispatched","effect_id":"effect","request":{"execution_id":"publish-execution","instance_id":"root","project_id":PROJECT,"arguments":{"candidate":{"revision":"candidate"}}}}),
    );
    let request = devdesk_engineering::ChangeRequestParams {
        repository: "fixture/repo".into(),
        project: PROJECT.into(),
        merge: "physical".into(),
        head_branch: "candidate-branch".into(),
        base_branch: "main".into(),
        candidate: "candidate".into(),
        expected_target: "parent".into(),
        number: None,
        projection: None,
    };
    let stage = "platform-publish-stage:effect:pull_request";
    record(
        &conn,
        PROJECT,
        stage,
        "platform_publish_stage",
        "effect",
        json!({"issuer":"kernel_platform","action":{"PublishChange":request}}),
    );
    let receipt = json!({"repository":"fixture/repo","number":7,"url":"https://example.test/7","head":"candidate","base":"parent","head_branch":"candidate-branch","base_branch":"main","merged":false,"merge_commit":null,"marker":request.marker()});
    record(
        &conn,
        PROJECT,
        "pr-observation",
        "platform_effect_observation",
        stage,
        json!({"issuer":"kernel_platform","effect_id":stage,"phase":"result","result":{"Ok":receipt}}),
    );
    conn.execute(
        "UPDATE governance_records SET immutable=1 WHERE id IN ('material',?1,'pr-observation')",
        [stage],
    )
    .unwrap();
    store.configuration_snapshot().unwrap();
    let trace = performance::Trace::start();
    let input = engine
        .query(
            "workflow.execution.inspect",
            &json!({"id":"root","execution_id":"publish-execution","part":"inputs"}),
            4,
        )
        .unwrap();
    assert_eq!(input["value_chunk"], "{\"document\":\"exact input\"}");
    let outputs = engine
        .query(
            "workflow.outputs.read",
            &json!({"id":"root","ids":["material"]}),
            4,
        )
        .unwrap();
    assert_eq!(
        outputs["outputs"][0]["data"]["value"]["body"],
        "exact output"
    );
    let observed = engine
        .query(
            "workflow.execution.inspect",
            &json!({"id":"root","execution_id":"publish-execution"}),
            4,
        )
        .unwrap();
    assert_eq!(observed["publication"]["creation_receipt"], receipt);
    assert_eq!(observed["publication"]["advisory"], true);
    assert_eq!(observed["publication"]["observation_id"], "pr-observation");
    let mut feature_step = execution.clone();
    feature_step["workflow_instance_id"] = json!("feature-read");
    feature_step["tool_call_id"] = Value::Null;
    record(
        &conn,
        PROJECT,
        "feature-read",
        "workflow_instance",
        "fixture-feature",
        json!({"project_id":PROJECT,"root_instance_id":"feature-read","plan":{"$source":"unreadable"},"steps":[feature_step]}),
    );
    let feature_input = engine
        .query(
            "workflow.execution.inspect",
            &json!({"id":"feature-read","execution_id":"publish-execution","part":"inputs"}),
            4,
        )
        .unwrap();
    assert_eq!(feature_input["value_chunk"], input["value_chunk"]);
    let trace = trace.finish();
    for span in [
        "project.full_snapshot",
        "source.restore_reference",
        "project.transaction",
    ] {
        assert!(trace["spans"][span].is_null(), "{trace}");
    }
    assert!(
        engine
            .query(
                "workflow.execution.inspect",
                &json!({"id":"root","project_id":OTHER,"execution_id":"publish-execution"}),
                4
            )
            .is_err()
    );
    record(
        &conn,
        PROJECT,
        "foreign-material",
        "typed_material",
        "foreign-material",
        json!({"root_instance_id":"foreign","value":"foreign"}),
    );
    conn.execute(
        "UPDATE governance_records SET immutable=1 WHERE id='foreign-material'",
        [],
    )
    .unwrap();
    assert!(
        engine
            .query(
                "workflow.outputs.read",
                &json!({"id":"root","ids":["foreign-material"]}),
                4
            )
            .is_err()
    );
    conn.execute("UPDATE governance_records SET data=json_set(data,'$.root_instance_id','foreign') WHERE id='publish-execution'", []).unwrap();
    assert!(
        engine
            .query(
                "workflow.execution.inspect",
                &json!({"id":"root","execution_id":"publish-execution"}),
                4
            )
            .is_err()
    );
}

#[test]
fn selected_predicate_reads_reuse_the_payload_but_commit_checks_a_fresh_epoch() {
    use devdesk_core::concurrency::*;
    let directory = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(directory.path(), PROJECT, "Epoch");
    record(
        &conn,
        PROJECT,
        "waiver",
        "workflow_waiver",
        "plan",
        json!({"plan_revision_id":"plan","node_id":"node","requirement":"confirmation"}),
    );
    let key = ResourceKey::new(
        "workflow_waiver",
        json!(["plan", "node", "confirmation"]).to_string(),
    );
    let trace = performance::Trace::start();
    let original = store
        .read_resources(std::slice::from_ref(&key))
        .unwrap()
        .remove(0);
    let measured = trace.finish();
    assert_eq!(original.revision, 7);
    assert_eq!(
        measured["spans"]["sqlite.table_read_decode"]["calls"], 1,
        "{measured}"
    );
    conn.execute(
        "UPDATE governance_records SET revision=8 WHERE id='waiver'",
        [],
    )
    .unwrap();
    let setting = ResourceKey::new("context", "predicate-fixture");
    let change = PreparedChangeSet {
        command_id: "stale-predicate".into(),
        fingerprint: "predicate-test".into(),
        read_set: ReadSet::new(vec![
            ResourceVersion {
                resource: key.clone(),
                revision: original.revision,
            },
            ResourceVersion {
                resource: setting.clone(),
                revision: 0,
            },
        ])
        .unwrap(),
        changes: vec![ResourceChange {
            resource: setting.clone(),
            value: json!({"id":"predicate-fixture","owner_id":PROJECT,"content":"accepted with a fresh predicate","revision":1}),
        }],
        result: Value::Null,
        time: 1,
    };
    assert_eq!(
        store.commit_changes(&change).unwrap_err().code,
        "revision_conflict"
    );
    let fresh = store.read_resources(&[key]).unwrap().remove(0);
    assert_eq!(fresh.revision, 8);
    let mut change = change;
    change.command_id = "fresh-predicate".into();
    change.read_set = ReadSet::new(vec![
        ResourceVersion {
            resource: fresh.resource,
            revision: fresh.revision,
        },
        ResourceVersion {
            resource: setting,
            revision: 0,
        },
    ])
    .unwrap();
    store.commit_changes(&change).unwrap();
}

#[test]
fn operations_uses_single_root_deduplicated_wait_time_and_scope() {
    let dir = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(dir.path(), PROJECT, "not-for-operators");
    let query = |p: &Value| store.operational_read("query.project_workflow_summary", p);
    let mut p = json!({"project_id":PROJECT,"view":"operations","root_instance_id":"root"});
    for (key, start, stop) in [("a", 50, 100), ("b", 75, 120)] {
        record(
            &conn,
            PROJECT,
            key,
            "workflow_wait_interval",
            "execution-0",
            json!({"started":start,"finished":stop}),
        );
    }
    conn.execute("UPDATE governance_records SET data=json_set(data,'$.plan_revision_id','frozen-plan') WHERE type='workflow_pending_decision'", []).unwrap();
    let val = query(&p).unwrap();
    let task = &val["tasks"][0];
    assert_eq!(val["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(task["mode"], "rust");
    assert_eq!(task["wait_ms"], 70);
    assert_eq!(task["pending"], 15);
    assert_eq!(task["usage"]["complete"], false);
    assert!(task["usage"]["cost_micros_by_currency"].is_null());
    assert!(!val.to_string().contains("not-for-operators"));
    assert!(!val.to_string().contains("not-a-restorable-plan"));
    p["snapshot"] = json!(0);
    assert!(query(&p).is_err());
    p["snapshot"] = Value::Null;
    p["project_id"] = json!(OTHER);
    assert!(query(&p).is_err());
}

#[test]
fn operations_only_counts_decisions_that_can_still_be_answered() {
    let dir = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(dir.path(), PROJECT, "");
    conn.execute(
        "UPDATE governance_records SET data=json_set(data,'$.status','approved') WHERE type='workflow_pending_decision'",
        [],
    )
    .unwrap();
    let request = |plan: &str, execution: &str| json!({"status":"pending","plan_revision_id":plan,"request":{"operation":"workflow.step.confirm","arguments":{"execution_id":execution}}});
    for (key, data) in [
        (
            "replaced-execution",
            request("frozen-plan", "execution-of-the-first-round"),
        ),
        ("replaced-plan", request("earlier-plan", "execution-0")),
        ("open", request("frozen-plan", "execution-0")),
        (
            "plan-change",
            json!({"status":"pending","plan_revision_id":"frozen-plan","request":{"operation":"workflow.change.apply","arguments":{}}}),
        ),
    ] {
        record(
            &conn,
            PROJECT,
            key,
            "workflow_pending_decision",
            "root",
            data,
        );
    }
    let task = || {
        store
            .operational_read(
                "query.project_workflow_summary",
                &json!({"project_id":PROJECT,"view":"operations","root_instance_id":"root"}),
            )
            .unwrap()["tasks"][0]
            .clone()
    };
    let statuses = |task: &Value| {
        task["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                (
                    d["id"].as_str().unwrap().to_owned(),
                    d["status"].as_str().unwrap().to_owned(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let running = task();
    assert_eq!(running["pending"], 2);
    let seen = statuses(&running);
    assert_eq!(seen["open"], "pending");
    assert_eq!(seen["plan-change"], "pending");
    assert_eq!(seen["replaced-execution"], "withdrawn");
    assert_eq!(seen["replaced-plan"], "withdrawn");
    for status in ["completed", "cancelled"] {
        conn.execute(
            "UPDATE governance_records SET data=json_set(data,'$.status',?1) WHERE id='root'",
            [status],
        )
        .unwrap();
        let finished = task();
        assert_eq!(finished["pending"], 0, "{status}");
        assert!(statuses(&finished).values().all(|s| s != "pending"));
    }
}

#[test]
fn operations_reads_persisted_driver_and_reconciliation_state() {
    let dir = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(dir.path(), PROJECT, "");
    let query = || {
        let p = json!({"project_id":PROJECT,"view":"operations","root_instance_id":"root"});
        store
            .operational_read("query.project_workflow_summary", &p)
            .unwrap()["tasks"][0]
            .clone()
    };
    for mode in ["rust", "agent-workflow", "agent-auto", "manual"] {
        conn.execute(
            "UPDATE governance_records SET data=json_set(data,'$.mode',?1) WHERE id='driver'",
            [mode],
        )
        .unwrap();
        let item = query();
        assert_eq!(item["mode"], mode);
        assert_eq!(item["driver_epoch"], 4);
    }
    conn.execute("UPDATE workflow_display_steps SET data=json_set(data,'$.status','needs_reconciliation') WHERE execution_id='execution-0'", []).unwrap();
    let item = query();
    assert_eq!(item["mode"], "manual");
    assert_eq!(item["driver_id"], "driver");
    assert_eq!(item["alerts"][0], "effect_unknown");
    assert_eq!(query()["actions"], item["actions"]);
    assert_eq!(item["cancel_requested"], false);
    conn.execute(
        "UPDATE governance_records SET data=json_set(data,'$.cancel_requested',json('true')) WHERE id='root'",
        [],
    )
    .unwrap();
    assert_eq!(query()["cancel_requested"], true);
}

#[test]
fn operations_projects_only_local_immutable_joint_plan_references() {
    let dir = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(dir.path(), PROJECT, "");
    let query = || {
        store
            .operational_read(
                "query.project_workflow_summary",
                &json!({"project_id":PROJECT,"view":"operations","root_instance_id":"root"}),
            )
            .unwrap()["tasks"][0]
            .clone()
    };
    let proof = json!({"binding":"channel","delegation_id":"requested","acceptance_id":"accepted","message_id":"requested","digest":"frozen","kind":"delegate"});
    let mut peer = proof.clone();
    peer["contract"] = json!({"goal":"private-goal"});
    peer["session_id"] = json!("private-sid");
    record(
        &conn,
        PROJECT,
        "workflow-plan-admission:root",
        "workflow_plan_admission",
        "root",
        json!({"proposal_digest":"immutable","request":{"peer":{"digest":"wrong"},"rules":{"peer":peer}}}),
    );
    assert!(query()["peer"].is_null());
    conn.execute(
        "UPDATE governance_records SET immutable=1 WHERE id='workflow-plan-admission:root'",
        [],
    )
    .unwrap();
    let task = query();
    assert_eq!(task["peer"], proof);
    assert_eq!(task["proposal_digest"], "immutable");
    assert!(!task.to_string().contains("private-"));
}

#[test]
fn execution_list_omits_the_plan_and_step_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _conn, _) = fixture(dir.path(), PROJECT, "");
    let list = store
        .operational_read(
            "query.project_workflow_summary",
            &json!({"project_id":PROJECT,"view":"execution","limit":10}),
        )
        .unwrap();
    let root = list["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "root")
        .expect("root listed");
    assert_eq!(root["data"]["status"], "running");
    assert!(root["data"].get("plan").is_none(), "{root}");
    assert!(root["data"].get("steps").is_none(), "{root}");
}

#[test]
fn improvement_pages_keep_failed_attempts_and_exclude_observed_business() {
    let temp = tempfile::tempdir().unwrap();
    let (store, conn, _) = fixture(temp.path(), PROJECT, "ok");
    record(
        &conn,
        PROJECT,
        "finding",
        "improvement_finding",
        PROJECT,
        json!({"status":"classified","place":"tool:x","request_id":"req-4"}),
    );
    record(
        &conn,
        PROJECT,
        "sample-controller",
        "workflow_controller",
        PROJECT,
        json!({"root_instance_id":"root"}),
    );
    record(
        &conn,
        PROJECT,
        "sample-call",
        "controller_tool_call",
        "sample-controller",
        json!({}),
    );
    for n in 0..5 {
        let root = format!("run-{n}");
        let req = format!("req-{n}");
        record(
            &conn,
            PROJECT,
            &req,
            "workflow_improvement_request",
            PROJECT,
            json!({
                "origin":{"bundle":{"evidence":[{"record":"sample-call"}]}},"policy_id":"finding-diagnosis","cause_id":"finding",
                "status":if n==4{"finished"}else{"blocked"},
                "allocations":[{"root_instance_id":root,"phase":"proposal_execution_id"}]
            }),
        );
        record(
            &conn,
            PROJECT,
            &root,
            "workflow_instance",
            PROJECT,
            json!({"root_instance_id":root,"status":"completed"}),
        );
        conn.execute("UPDATE governance_records SET refs=json_object('improvement_request',?1,'improvement_evaluation',?1) WHERE id=?2",params![req,root]).unwrap();
    }
    conn.execute("UPDATE governance_records SET refs=json_object('improvement_request','req-4') WHERE id='root'",[]).unwrap();
    for (kind, total, first) in [("business", 1, "root"), ("improvement", 5, "run-4")] {
        let page = store
            .operational_read(
                "query.project_workflow_summary",
                &json!({"project_id":PROJECT,"view":"execution","work_kind":kind,
                    "include_history":true,"limit":1}),
            )
            .unwrap();
        assert_eq!(page["total"], total);
        assert_eq!(page["records"][0]["id"], first);
    }
    let operations = |kind: &str| {
        store
            .operational_read(
                "query.project_workflow_summary",
                &json!({"project_id":PROJECT,"view":"operations","work_kind":kind,"limit":1}),
            )
            .unwrap()
    };
    assert_eq!(
        operations("business")["tasks"][0]["root_instance_id"],
        "root"
    );
    assert_eq!(
        operations("improvement")["tasks"][0]["root_instance_id"],
        "run-4"
    );
    let query = |p: Value| store.operational_read("query.workflow_improvement", &p);
    let mut p = json!({"project_id":PROJECT,"view":"executions","limit":2,"finding_id":"finding"});
    let page = query(p.clone()).unwrap();
    assert_eq!(page["counts"]["executions"], 5);
    assert_eq!(page["counts"]["waiting"], 1);
    assert_eq!(page["items"][0]["attempt"], 5);
    p["offset"] = page["next_offset"].clone();
    p["snapshot"] = page["snapshot"].clone();
    let page = query(p.clone()).unwrap();
    assert_eq!(page["items"][0]["root_instance_id"], "run-2");
    p["offset"] = page["next_offset"].clone();
    let page = query(p.clone()).unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["successor"], "run-1");
    assert_eq!(page["items"][0]["origin_root_id"], "root");
    p["snapshot"] = json!(99999999);
    assert!(query(p).is_err());
    assert!(
        query(json!({"project_id":OTHER,"view":"execution","root_instance_id":"run-4"})).is_err()
    );
    assert!(
        query(json!({"project_id":PROJECT,"view":"execution","root_instance_id":"root"})).is_err()
    );
}
