//! The improvement observer on a real project database: what it raises, that reading the same
//! events again changes nothing, and that it leaves business records alone.
use devdesk_adapters::{FileArtifacts, SqliteStore};
use devdesk_core::{
    Command, Engine, InvocationContext, ResourceCommitStore,
    concurrency::{PreparedChangeSet, ReadSet, ResourceChange, ResourceKey, ResourceVersion},
    extension_runtime::{record, update_record},
    project_creation::create,
};
use devdesk_domain::{ConfigurationRecord, Scope, err};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

#[path = "../../../tests/support/runtime.rs"]
mod runtime;

const PROJECT: &str = "1920ec0a-e036-4fe3-8f6b-4ad059a2f515";

fn engine(root: &Path) -> Engine {
    let store = Arc::new(SqliteStore::open_project(root, PROJECT).unwrap());
    let artifacts = Arc::new(FileArtifacts::new(store.root().into()));
    Engine::new(store, artifacts, runtime::adapters())
}

fn project(root: &Path) -> Engine {
    let engine = engine(root);
    let command = Command {
        command_id: "create".into(),
        target: None,
        expected_revision: None,
        payload: json!({"title":"Observed"}),
    };
    create(
        engine.store.as_ref(),
        &command,
        &InvocationContext::human(Some(PROJECT.into())),
    )
    .unwrap();
    engine
}

fn fact(engine: &Engine, kind: &str, id: &str, data: Value) {
    fact_of(engine, kind, id, id, None, data);
}

/// A fact that belongs to another record, and when it was created.
fn fact_of(engine: &Engine, kind: &str, id: &str, owner: &str, at: Option<u64>, data: Value) {
    let mut row = record(
        kind,
        owner.into(),
        Scope::project(PROJECT),
        "fact".into(),
        1,
        None,
        data,
        true,
    );
    row.id = id.into();
    row.created_at = at.unwrap_or(row.created_at);
    let resource = ResourceKey::new("governance", id);
    engine
        .store
        .commit_changes(&PreparedChangeSet {
            command_id: format!("fact:{id}"),
            fingerprint: id.into(),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: resource.clone(),
                revision: 0,
            }])
            .unwrap(),
            changes: vec![ResourceChange {
                resource,
                value: row.to_storage(),
            }],
            result: json!({}),
            time: 1,
        })
        .unwrap();
}

/// Writes a record that goes on changing, over what is there.
fn put(engine: &Engine, kind: &str, id: &str, data: Value) {
    let resource = ResourceKey::new("governance", id);
    let stored = engine
        .store
        .read_resources(std::slice::from_ref(&resource))
        .unwrap()
        .remove(0);
    let mut row = record(
        kind,
        PROJECT.into(),
        Scope::project(PROJECT),
        "row".into(),
        1,
        None,
        data,
        false,
    );
    row.id = id.into();
    row.revision = stored.revision + 1;
    engine
        .store
        .commit_changes(&PreparedChangeSet {
            command_id: format!("put:{id}"),
            fingerprint: id.into(),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: resource.clone(),
                revision: stored.revision,
            }])
            .unwrap(),
            changes: vec![ResourceChange {
                resource,
                value: row.to_storage(),
            }],
            result: json!({}),
            time: 1,
        })
        .unwrap();
}

fn refused(engine: &Engine, id: &str, message: &str) {
    fact(
        engine,
        "platform_call",
        &format!("platform-call-{id}"),
        json!({"handler":"material.process","finished":5,"error":{"code":"blocked","message":message},
            "preflight":{"binding":{"session_id":"s"}}}),
    );
}

fn query(engine: &Engine, mut params: Value) -> Value {
    params["project_id"] = json!(PROJECT);
    engine
        .query("query.workflow_improvement", &params, 100)
        .unwrap()
}

fn findings(engine: &Engine) -> Vec<Value> {
    ["observing", "counting", "ignored"]
        .iter()
        .flat_map(|status| {
            query(engine, json!({"view":"findings","status":status}))["items"]
                .as_array()
                .unwrap()
                .clone()
        })
        .collect()
}

#[test]
fn one_cause_is_one_finding_with_every_occurrence_as_evidence() {
    let root = tempfile::tempdir().unwrap();
    let engine = project(root.path());
    refused(&engine, "a", "OCR 配置 `x1` 不可用");
    refused(&engine, "b", "OCR 配置 `y2` 不可用");
    refused(&engine, "c", "材料数量超出范围");
    fact(
        &engine,
        "platform_call",
        "platform-call-d",
        json!({"handler":"spec.lint","finished":5,"preflight":{"binding":{"session_id":"s"}}}),
    );
    engine.observe_before_archive();
    let mut found = findings(&engine);
    found.sort_by_key(|row| std::cmp::Reverse(row["data"]["count"].as_u64()));
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0]["data"]["count"], 2);
    assert_eq!(found[0]["data"]["place"], "tool:material.process");
    let mut numbers: Vec<_> = found
        .iter()
        .map(|row| row["data"]["number"].as_u64())
        .collect();
    numbers.sort();
    assert_eq!(numbers, [Some(1), Some(2)]);
    let detail = query(&engine, json!({"view":"finding","id":found[0]["id"]}));
    let evidence: Vec<_> = detail["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["evidence"].as_str().unwrap())
        .collect();
    assert_eq!(evidence, ["platform-call-b", "platform-call-a"]);
    assert!(detail["next_after"].is_null());
}

#[test]
fn reading_the_same_events_again_changes_nothing_and_the_observer_does_not_wake_itself() {
    let root = tempfile::tempdir().unwrap();
    let engine = project(root.path());
    refused(&engine, "a", "OCR 配置不可用");
    engine.observe_before_archive();
    let before = (findings(&engine), engine.store.event_cursor().unwrap());
    assert_eq!(before.0.len(), 1);
    for _ in 0..3 {
        engine.observe_before_archive();
    }
    assert_eq!(engine.store.event_cursor().unwrap(), before.1);
    drop(engine);
    // A new process starts from the cursor on disk and reads its own last commit again.
    let engine = self::engine(root.path());
    engine.observe_before_archive();
    assert_eq!(
        (findings(&engine), engine.store.event_cursor().unwrap()),
        before
    );
}

#[test]
fn a_project_whose_settings_are_older_than_the_observer_is_observed() {
    let root = tempfile::tempdir().unwrap();
    let engine = project(root.path());
    saved_preferences(&engine, PROJECT, |data| {
        let data = data.as_object_mut().unwrap();
        data.remove("observe").unwrap();
        data.remove("diagnose").unwrap();
    });
    refused(&engine, "a", "OCR 配置不可用");
    engine.observe_before_archive();
    assert_eq!(findings(&engine).len(), 1);
    // The settings page shows what is in force.
    let shown = query(&engine, json!({"view":"experience","id":PROJECT}));
    assert_eq!(shown["data"]["observe"], true, "{shown}");
    assert_eq!(shown["data"]["diagnose"], true, "{shown}");
}

/// A page names findings by number, so the ones recorded earlier get theirs once, in order,
/// and a related finding is listed with its own.
#[test]
fn earlier_findings_are_numbered_in_order_and_name_each_other() {
    let root = tempfile::tempdir().unwrap();
    let engine = project(root.path());
    let key = |letter: &str| format!("improvement_finding:{}", letter.repeat(64));
    let (late, early) = (key("a"), key("b"));
    for (id, first, other) in [(&late, 20, &early), (&early, 10, &late)] {
        put(
            &engine,
            "improvement_finding",
            id,
            json!({"signal":"call_refused","place":"tool:x","form":"f","count":1,"first":first,"last":first,
                "latest":null,"status":"observing","same_cause":[other]}),
        );
    }
    let numbers = || {
        findings(&engine)
            .iter()
            .map(|row| {
                (
                    row["id"].as_str().unwrap().to_owned(),
                    row["data"]["number"].as_u64(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    for _ in 0..2 {
        engine.begin_observing().unwrap();
        let numbers = numbers();
        assert_eq!(numbers[&early], Some(1));
        assert_eq!(numbers[&late], Some(2));
    }
    refused(&engine, "new", "OCR 配置不可用");
    engine.observe_before_archive();
    assert!(numbers().values().any(|number| *number == Some(3)));
    let rows = findings(&engine);
    let row = rows.iter().find(|row| row["id"] == json!(late)).unwrap();
    assert_eq!(row["linked"][0]["number"], 1);
    assert_eq!(row["linked"][0]["relation"], "same_cause");
}

#[test]
fn a_project_with_a_past_is_observed_from_the_present() {
    let root = tempfile::tempdir().unwrap();
    let engine = project(root.path());
    refused(&engine, "old", "OCR 配置不可用");
    drop(engine);
    // A project from before the observer has no record of it.
    let database = root
        .path()
        .join("projects")
        .join(PROJECT)
        .join("project.sqlite3");
    let watch = format!("improvement_watch:{PROJECT}");
    let db = rusqlite::Connection::open(database).unwrap();
    db.execute_batch("DROP TRIGGER governance_no_delete;")
        .unwrap();
    db.execute("DELETE FROM governance_records WHERE id=?1", [&watch])
        .unwrap();
    db.execute(
        "DELETE FROM resource_versions WHERE resource_id=?1",
        [&watch],
    )
    .unwrap();
    drop(db);
    let engine = self::engine(root.path());
    engine.begin_observing().unwrap();
    engine.observe_before_archive();
    assert!(findings(&engine).is_empty());
    refused(&engine, "new", "OCR 配置不可用");
    // Opened again, it goes on where it was and skips nothing.
    drop(engine);
    let engine = self::engine(root.path());
    engine.begin_observing().unwrap();
    engine.observe_before_archive();
    let found = findings(&engine);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["data"]["count"], 1);
}

#[test]
fn what_happened_while_the_observer_was_off_is_not_read_afterwards() {
    let root = tempfile::tempdir().unwrap();
    let engine = project(root.path());
    let context = InvocationContext::operator(Some(PROJECT.into()), "owner".into(), "test");
    let switch = |on: bool, revision| {
        let command = Command {
            command_id: format!("observe-{on}"),
            target: Some(PROJECT.into()),
            expected_revision: Some(revision),
            payload: json!({"preferences":{"provide":true,"receive":true,"observe":on}}),
        };
        engine
            .execute_in_context("workflow.improvement.experience", command, &context)
            .unwrap();
    };
    switch(false, 1);
    refused(&engine, "off", "OCR 配置不可用");
    switch(true, 2);
    refused(&engine, "on", "材料数量超出范围");
    engine.observe_before_archive();
    let found = findings(&engine);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0]["data"]["form"]
            .as_str()
            .unwrap()
            .contains("材料数量")
    );
}

#[test]
fn a_project_that_is_not_observed_gets_no_record_at_all() {
    let root = tempfile::tempdir().unwrap();
    let engine = project(root.path());
    let context = InvocationContext::operator(Some(PROJECT.into()), "owner".into(), "test");
    let off = Command {
        command_id: "off".into(),
        target: Some(PROJECT.into()),
        expected_revision: Some(1),
        payload: json!({"preferences":{"provide":true,"receive":true,"observe":false}}),
    };
    engine
        .execute_in_context("workflow.improvement.experience", off, &context)
        .unwrap();
    refused(&engine, "a", "OCR 配置不可用");
    engine
        .note_platform_fault(
            "service scheduler",
            &err("storage_busy", "database is locked"),
        )
        .unwrap();
    let cursor = engine.store.event_cursor().unwrap();
    engine.observe_before_archive();
    assert_eq!(engine.store.event_cursor().unwrap(), cursor);
    assert!(findings(&engine).is_empty());
    assert_eq!(
        query(&engine, json!({"view":"findings"}))["observing"],
        false
    );
}

#[test]
fn a_fault_inside_the_host_leaves_a_record_and_becomes_a_finding() {
    let root = tempfile::tempdir().unwrap();
    let engine = project(root.path());
    let busy = err("storage_busy", "服务记录读写失败: database is locked");
    engine
        .note_platform_fault("service scheduler", &busy)
        .unwrap();
    engine
        .note_platform_fault("service scheduler", &busy)
        .unwrap();
    engine.observe_before_archive();
    let found = findings(&engine);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["data"]["signal"], "platform_fault");
    assert_eq!(found[0]["data"]["count"], 2);
}

#[test]
fn a_record_that_cannot_be_read_is_named_and_costs_only_itself() {
    let root = tempfile::tempdir().unwrap();
    let engine = project(root.path());
    refused(&engine, "a", "OCR 配置不可用");
    fact(
        &engine,
        "platform_call",
        "platform-call-broken",
        json!({"handler":"spec.lint","request":{"$source":"gone"}}),
    );
    refused(&engine, "b", "OCR 配置不可用");
    assert!(engine.observe_before_archive());
    let found = findings(&engine);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["data"]["count"], 2);
    let watch = ResourceKey::new("governance", format!("improvement_watch:{PROJECT}"));
    let watch = engine.store.read_resources(&[watch]).unwrap().remove(0);
    let missed = watch.value.unwrap()["data"]["missed"].clone();
    assert_eq!(missed.as_array().unwrap().len(), 1);
    assert_eq!(missed[0]["record"], "platform-call-broken");
}

#[test]
fn a_manager_stalled_when_its_record_changed_not_when_it_was_created() {
    let root = tempfile::tempdir().unwrap();
    let engine = project(root.path());
    fact(
        &engine,
        "workflow_controller",
        "0d5bb8c7-93a5-4a0e-8a56-0c1f5b1f3333",
        json!({"run_state":"needs_attention","status":"failed","epoch":1,"wakeup_turns":4,
            "reason":"流程状态没有变化"}),
    );
    assert!(engine.observe_before_archive());
    let found = findings(&engine);
    assert_eq!(found[0]["data"]["signal"], "stalled");
    // `fact` commits at time 1, while the record itself was created just now.
    assert_eq!(found[0]["data"]["last"], 1);
}

#[test]
fn a_stall_tells_what_was_asked_answered_and_passed_on_without_the_words() {
    let root = tempfile::tempdir().unwrap();
    let engine = project(root.path());
    let (run, step) = ("run-1", "execution-1");
    let manager = "0d5bb8c7-93a5-4a0e-8a56-0c1f5b1f3333";
    let (question, answer) = ("甲方的第 100 单怎么编号？", "两位是最小宽度，继续编号");
    let fact = |kind: &str, id: &str, owner: &str, data: Value| {
        fact_of(&engine, kind, id, owner, Some(1), data);
    };
    fact(
        "workflow_instance",
        run,
        run,
        json!({"root_instance_id":run,"owner_id":PROJECT,"project_id":PROJECT,"steps":[]}),
    );
    fact(
        "workflow_human_decision",
        "signed-1",
        run,
        json!({"approved":true,"reason":answer}),
    );
    fact(
        "configured_execution_task",
        "task-1",
        "turn-1",
        json!({"source":{"execution_id":step},"task":{"supplemental_input":question}}),
    );
    fact(
        "controller_tool_call",
        "call-1",
        manager,
        json!({"method":"workflow.decision.request","status":"succeeded","error":null}),
    );
    let asked = json!({"status":"approved","decision_ref":"signed-1","actor":{"kind":"controller"},
        "request":{"operation":"workflow.step.input",
            "arguments":{"execution_id":step,"step":"interview","input":question}}});
    fact("workflow_pending_decision", "ask-1", run, asked);
    fact(
        "workflow_controller",
        manager,
        manager,
        json!({"run_state":"needs_attention","status":"active","epoch":1,"wakeup_turns":8,
            "root_instance_id":run,"reason":"静默流程停在需要人决定的事项：需申请人答复"}),
    );
    assert!(engine.observe_before_archive());
    let found = findings(&engine);
    let stall = found
        .iter()
        .find(|row| row["data"]["signal"] == "stalled")
        .unwrap();
    let given = bundle(&engine, PROJECT, &stall["id"]);
    let decision = &given["evidence"][0]["decisions"][0];
    assert_eq!(decision["step"], "interview", "{given:#}");
    assert_eq!(decision["question"], "文本（15 字）");
    assert_eq!(decision["answered"]["answer"], "文本（12 字）");
    assert_eq!(decision["step_was_given"]["contains_question"], true);
    assert_eq!(decision["step_was_given"]["contains_answer"], false);
    assert_eq!(
        given["evidence"][0]["manager_calls"][0]["operation"],
        "workflow.decision.request"
    );
    // Read as "the platform mistook the wait for a hang" before it was said what the record is.
    assert!(
        given["evidence"][0]
            .to_string()
            .contains("按设计停下来等人答复"),
        "{given:#}"
    );
    let text = given.to_string();
    assert!(!text.contains("甲方") && !text.contains("最小宽度"));
}

#[test]
fn a_run_the_improvement_started_itself_raises_nothing() {
    let root = tempfile::tempdir().unwrap();
    let engine = project(root.path());
    let instance = "6c0f6f0e-3c5a-4d10-9c55-2b7f9f3a1111";
    let decision = |id: &str| {
        fact(
            &engine,
            "workflow_decision",
            id,
            json!({"operation":"rework","reason":"[R1]","execution_id":"e","instance_id":instance,
                "actor":{"kind":"controller"}}),
        );
    };
    let mut run = record(
        "workflow_instance",
        instance.into(),
        Scope::project(PROJECT),
        "run".into(),
        1,
        None,
        json!({"root_instance_id":instance,"owner_id":PROJECT,"project_id":PROJECT,"steps":[]}),
        true,
    );
    run.id = instance.into();
    run.refs
        .insert("improvement_request".into(), json!("request"));
    let resource = ResourceKey::new("governance", instance);
    engine
        .store
        .commit_changes(&PreparedChangeSet {
            command_id: "run".into(),
            fingerprint: "run".into(),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: resource.clone(),
                revision: 0,
            }])
            .unwrap(),
            changes: vec![ResourceChange {
                resource,
                value: run.to_storage(),
            }],
            result: json!({}),
            time: 1,
        })
        .unwrap();
    decision("0d5bb8c7-93a5-4a0e-8a56-0c1f5b1f2222");
    engine.observe_before_archive();
    assert!(findings(&engine).is_empty());
}

/// What a diagnosis of this finding is given.
fn bundle(engine: &Engine, project: &str, id: &Value) -> Value {
    let params = json!({"project_id":project,"view":"finding","id":id});
    engine
        .query("query.workflow_improvement", &params, 100)
        .unwrap()["bundle"]
        .clone()
}

/// Questions of the bank whose original records are gone. Each sample gets a project of its
/// own and has to raise exactly the signal the bank expects.
#[test]
fn every_reconstructed_question_raises_its_signal_and_nothing_else() {
    let read = |name: &str| -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/rsi")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    };
    let (bank, samples) = (read("bank.json"), read("samples.json"));
    let mut wrong = vec![];
    let mut all = vec![];
    for sample in samples["samples"].as_array().unwrap() {
        let question = bank["questions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == sample["question"])
            .unwrap();
        let root = tempfile::tempdir().unwrap();
        let engine = project(root.path());
        for row in sample["facts"].as_array().unwrap() {
            let text = |key: &str| row[key].as_str().unwrap();
            fact(&engine, text("type"), text("id"), row["data"].clone());
        }
        engine.observe_before_archive();
        let found = findings(&engine);
        for row in &found {
            let mut data = row["data"].clone();
            data["key"] = row["id"].clone();
            data["question"] = question["id"].clone();
            data["bundle"] = bundle(&engine, PROJECT, &row["id"]);
            all.push(data);
        }
        let signals: Vec<_> = found
            .iter()
            .map(|row| row["data"]["signal"].clone())
            .collect();
        if signals != [question["signal"].clone()] {
            wrong.push(json!([question["id"], question["signal"], signals]));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
    if let Ok(target) = std::env::var("DEVDESK_RSI_SAMPLES") {
        std::fs::write(target, serde_json::to_string_pretty(&all).unwrap()).unwrap();
    }
}

/// A copied data set may have the observer switched off.
fn observe(engine: &Engine, project: &str) {
    saved_preferences(engine, project, |data| data["observe"] = json!(true));
}

/// Writes the project's settings the way an older version or another start left them.
fn saved_preferences(engine: &Engine, project: &str, edit: impl FnOnce(&mut Value)) {
    let key = ResourceKey::new("governance", format!("rsi_preferences:{project}"));
    let stored = engine
        .store
        .read_resources(std::slice::from_ref(&key))
        .unwrap()
        .remove(0);
    let mut row = ConfigurationRecord::from_storage(stored.value.unwrap()).unwrap();
    let mut data = row.data.clone();
    edit(&mut data);
    if data == row.data {
        return;
    }
    update_record(&mut row, data);
    engine
        .store
        .commit_changes(&PreparedChangeSet {
            command_id: "replay-observe".into(),
            fingerprint: "replay-observe".into(),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: key.clone(),
                revision: stored.revision,
            }])
            .unwrap(),
            changes: vec![ResourceChange {
                resource: key,
                value: row.to_storage(),
            }],
            result: json!({}),
            time: 1,
        })
        .unwrap();
}

/// Runs over private copies of real data sets: `<project id>=<data root>`, separated by `;`.
/// The findings go to `DEVDESK_RSI_FINDINGS` for `scripts/check/rsi_score.py`.
#[test]
#[ignore = "needs a private copy of a finished run in DEVDESK_RSI_REPLAY"]
fn replay_finished_runs() {
    let sets = std::env::var("DEVDESK_RSI_REPLAY").expect("DEVDESK_RSI_REPLAY");
    let target = std::env::var("DEVDESK_RSI_FINDINGS").expect("DEVDESK_RSI_FINDINGS");
    let mut all = vec![];
    for set in sets.split(';').filter(|set| !set.is_empty()) {
        let (project, root) = set.split_once('=').expect("project=root");
        let store = Arc::new(SqliteStore::open_project(Path::new(root), project).unwrap());
        let artifacts = Arc::new(FileArtifacts::new(store.root().into()));
        let engine = Engine::new(store, artifacts, runtime::adapters());
        observe(&engine, project);
        let started = std::time::Instant::now();
        while !engine.observe_before_archive() {}
        for status in ["observing", "counting", "ignored"] {
            let mut after = Value::Null;
            loop {
                let mut params = json!({"project_id":project,"view":"findings","status":status});
                if after.is_string() {
                    params["after"] = after.clone();
                }
                let page = engine
                    .query("query.workflow_improvement", &params, 100)
                    .unwrap();
                for row in page["items"].as_array().unwrap() {
                    let mut data = row["data"].clone();
                    data["key"] = row["id"].clone();
                    data["set"] = json!(root);
                    data["bundle"] = bundle(&engine, project, &row["id"]);
                    all.push(data);
                }
                after = page["next_after"].clone();
                if after.is_null() {
                    break;
                }
            }
        }
        println!("{root}: {} ms", started.elapsed().as_millis());
    }
    std::fs::write(target, serde_json::to_string_pretty(&all).unwrap()).unwrap();
}
