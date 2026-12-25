//! Recognition through the Host: requests larger than one engine call, and engines that do
//! not answer. The executor is replaced, so no engine is needed.
use super::*;
use crate::{Workspace, workspace::RequestOrigin};
use devdesk_core::Command as HostCommand;
use std::sync::{Arc, Mutex};

type Reply = Box<dyn Fn(&Operation<'_>) -> Result<Value> + Send + Sync>;

struct Engines {
    calls: Mutex<Vec<Value>>,
    reply: Reply,
}

impl OperationExecutor for Engines {
    fn run(&self, operation: &Operation<'_>) -> Result<Value> {
        self.calls.lock().unwrap().push(operation.input.clone());
        (self.reply)(operation)
    }
}

fn engines(
    reply: impl Fn(&Operation<'_>) -> Result<Value> + Send + Sync + 'static,
) -> Arc<Engines> {
    Arc::new(Engines {
        calls: Mutex::new(Vec::new()),
        reply: Box::new(reply),
    })
}

/// Names each region after the image it was read from.
fn read(operation: &Operation<'_>) -> Result<Value> {
    let batch = &operation.input["batch"];
    let first = batch["first_region"].as_u64().unwrap_or(0) as usize;
    let all = operation.input["regions"].as_array().unwrap();
    let count = batch["regions"].as_u64().map_or(all.len(), |n| n as usize);
    let pages: Vec<Value> = operation.input["materials"]
        .as_array()
        .unwrap()
        .iter()
        .map(|image| {
            let regions: Vec<Value> = all[first..first + count]
                .iter()
                .map(|r| json!({"key": r["key"], "text": format!("{}:{}", image["name"], r["key"])}))
                .collect();
            json!({"sha256": image["sha256"], "engine": "reader", "regions": regions, "attempts": []})
        })
        .collect();
    Ok(json!({"materials": pages, "usage": {"budget_micros": 0, "reserved_micros": 0}}))
}

fn project(workspace: &Workspace) -> (String, Arc<Engine>) {
    let value = workspace
        .create_project(
            RequestOrigin::Fixture,
            HostCommand {
                command_id: uuid::Uuid::new_v4().to_string(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"ocr","repository":"ocr","mainline":"main"}),
            },
            |_| Ok(()),
        )
        .unwrap();
    let project = value["id"].as_str().unwrap().to_owned();
    let engine = workspace.project_engine(Some(&project)).unwrap();
    (project, engine)
}

fn request(engine: &Engine, project: &str, images: usize, regions: usize) -> Value {
    let materials: Vec<Value> = (0..images)
        .map(|i| {
            let bytes = format!("%PDF-1.7 page {i}");
            json!(
                engine
                    .seal_material(project, &format!("{i}.pdf"), "input", bytes.as_bytes())
                    .unwrap()
            )
        })
        .collect();
    let regions: Vec<Value> = (0..regions)
        .map(|i| json!({"key": format!("r{i}"), "rect": [0, 0, 1, 1]}))
        .collect();
    json!({"command_id": uuid::Uuid::new_v4().to_string(), "operation": "recognize",
        "materials": materials, "regions": regions})
}

#[test]
fn a_service_may_pass_more_images_and_regions_than_one_engine_call_takes() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let params = request(&engine, &project, 19, 30);
    let fake = engines(read);
    let result = with_executor(fake.clone(), || process(&engine, &project, &params)).unwrap();
    let pages = result["materials"].as_array().unwrap();
    assert_eq!(pages.len(), 19);
    for (index, page) in pages.iter().enumerate() {
        // The receipt names the source at the same position of the request.
        assert_eq!(
            page["material_id"],
            params["materials"][index]["material_id"]
        );
        let regions = page["regions"].as_array().unwrap();
        assert_eq!(regions.len(), 30);
        assert_eq!(regions[29]["text"], format!("\"{index}.pdf\":\"r29\""));
    }
    assert!(fake.calls.lock().unwrap().len() > 1);
    // Replaying the command returns the joined receipt without another call.
    let unused = engines(|_| unreachable!());
    let again = with_executor(unused, || process(&engine, &project, &params)).unwrap();
    assert_eq!(again, result);
}

#[test]
fn an_engine_that_is_down_is_technical_leaves_nothing_and_the_same_command_can_be_retried() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let params = request(&engine, &project, 9, 1);
    // The first call succeeds and the engine stops before the second one.
    let stopped = engines(|operation| {
        if operation.input["batch"]["first_material"] == 0 {
            return read(operation);
        }
        Err(
            err(DEPENDENCY_UNAVAILABLE, "识别引擎没有返回结果：连接被拒绝")
                .with_context("material.process", json!({"sent": false})),
        )
    });
    let error = with_executor(stopped, || process(&engine, &project, &params)).unwrap_err();
    assert_eq!(error.code, DEPENDENCY_UNAVAILABLE);
    assert_eq!(
        error.execution_failure.map(|f| (f.kind, f.effect)),
        Some((
            ExecutionFailureKind::Technical,
            ExecutionFailureEffect::NotApplied
        ))
    );
    let result = with_executor(engines(read), || process(&engine, &project, &params)).unwrap();
    assert_eq!(result["materials"].as_array().unwrap().len(), 9);
}

/// A step that made such a call must be able to end.
#[test]
fn a_call_refused_before_any_engine_ran_is_known_to_have_done_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let good = request(&engine, &project, 1, 1);
    let mut misquoted = good.clone();
    misquoted["materials"][0] = json!({"file_id":"photo-1"});
    let mut unknown_profile = good.clone();
    unknown_profile["ocr"] = json!({"profile":"no-such-profile"});
    let mut no_files = good.clone();
    no_files["materials"] = json!([]);
    // The same name under a current grant is told which names there are.
    let mut granted = unknown_profile.clone();
    granted["ocr"]["policy_revision"] =
        json!(configuration_hash(&("ocr/1", &project, &Value::Null)));
    let told = process(&engine, &project, &granted).unwrap_err();
    assert!(
        told.message.contains("no-such-profile") && told.message.contains("local"),
        "{told}"
    );
    for refused in [misquoted, unknown_profile, granted, no_files] {
        let error = with_executor(engines(|_| unreachable!()), || {
            process(&engine, &project, &refused)
        })
        .unwrap_err();
        assert_eq!(
            error.execution_failure.as_ref().map(|f| f.effect),
            Some(ExecutionFailureEffect::NotApplied),
            "{error}"
        );
    }
    // Once a command has a receipt, a refusal says nothing about what it did.
    with_executor(engines(read), || process(&engine, &project, &good)).unwrap();
    let mut changed = good;
    changed["regions"][0]["key"] = json!("other");
    let error = process(&engine, &project, &changed).unwrap_err();
    assert!(error.execution_failure.is_none(), "{error}");
}

/// The records of the service, not the wording of an error, say whether a call that ended
/// with one did anything.
#[test]
fn only_a_call_without_receipt_or_announced_charge_left_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let tool: Value = serde_json::from_str(include_str!(
        "../../../../kernel/core/tools/builtin-tool-material-process-v4.json"
    ))
    .unwrap();
    let ask = |mut arguments: Value| {
        arguments.as_object_mut().unwrap().remove("command_id");
        devdesk_core::PlatformToolRequest {
            owner_id: devdesk_core::id(),
            instance_id: devdesk_core::id(),
            execution_id: devdesk_core::id(),
            project_id: project.clone(),
            definition_ref: Some("builtin-tool-material-process:4".into()),
            definition: serde_json::from_value(tool["data"].clone()).unwrap(),
            arguments,
            caller: None,
            runtime: None,
            permissions: None,
        }
    };
    let mut misquoted = request(&engine, &project, 1, 1);
    misquoted["materials"] = json!([{"file_id":"photo-1"}]);
    let refused = ask(misquoted);
    workflow_process(&engine, &refused).unwrap_err();
    assert!(left_nothing(&engine, &refused).unwrap());
    // The same command may already have asked a provider that charges.
    let key = receipt_key(&project, &command_of(&refused));
    engine
        .store
        .extension_state_put(ocr_policy::INTENTS, &key, Some(0), &json!({"digest":"d"}))
        .unwrap();
    assert!(!left_nothing(&engine, &refused).unwrap());

    let served = ask(request(&engine, &project, 1, 1));
    with_executor(engines(read), || workflow_process(&engine, &served)).unwrap();
    assert!(!left_nothing(&engine, &served).unwrap());
    // An operation that makes a file is not judged here.
    assert!(!left_nothing(&engine, &ask(json!({"operation":"render"}))).unwrap());
    // One the tool revision cannot do says so itself, before anything is read.
    let mut unsupported = ask(json!({"operation":"render","plan":{"version":2}}));
    unsupported.definition_ref = Some("builtin-tool-material-process:1".into());
    assert_eq!(
        workflow_process(&engine, &unsupported)
            .unwrap_err()
            .execution_failure
            .map(|f| f.effect),
        Some(ExecutionFailureEffect::NotApplied)
    );
}

#[test]
fn a_provider_that_may_charge_keeps_an_unknown_effect() {
    let down = |sent: bool| {
        err(DEPENDENCY_UNAVAILABLE, "down").with_context("material.process", json!({"sent": sent}))
    };
    assert!(may_have_been_sent(&down(true)) && !may_have_been_sent(&down(false)));
    // A process that never answered cannot prove that nothing was sent.
    assert!(may_have_been_sent(&err(DEPENDENCY_UNAVAILABLE, "killed")));
    let effect = |error: Error| error.execution_failure.map(|f| f.effect);
    assert_eq!(
        effect(unapplied(down(true), true)),
        Some(ExecutionFailureEffect::Unknown)
    );
    assert_eq!(
        effect(unapplied(down(false), false)),
        Some(ExecutionFailureEffect::NotApplied)
    );
}
