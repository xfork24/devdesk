//! A process crash can occur after the service records the product but before
//! the workflow persists its observation. These tests construct that precise
//! service boundary; no executable should be invoked to satisfy a stored result.
use super::*;
use crate::{Workspace, workspace::RequestOrigin};
use devdesk_core::{Command, PlatformToolRequest};

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn request(project: &str, materials: &[MaterialRef]) -> PlatformToolRequest {
    let tool: Value = serde_json::from_str(include_str!(
        "../../../../kernel/core/tools/builtin-tool-material-process-v4.json"
    ))
    .unwrap();
    serde_json::from_value(json!({
        "definition_ref":"builtin-tool-material-process:4",
        "execution_id":id(), "instance_id":id(), "owner_id":id(),
        "project_id":project, "definition":tool["data"],
        "arguments":{"day":"2026-12-16","operation":"render","materials":materials,
            "plan":{"purpose":"receipt replay only"}}
    }))
    .unwrap()
}

#[test]
fn workbook_replay_runs_again_but_retry_keeps_its_receipt() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Generator {
        calls: AtomicUsize,
        bytes: Vec<u8>,
    }
    impl OperationExecutor for Generator {
        fn run(&self, operation: &Operation<'_>) -> Result<Value> {
            assert_eq!(operation.name, "workbook");
            self.calls.fetch_add(1, Ordering::Relaxed);
            Ok(
                json!({"verified":true,"output_base64":STANDARD.encode(&self.bytes),
                "sha256":MaterialRef::digest(&self.bytes)}),
            )
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
    let project = workspace.dispatch(
        "project.create",
        json!({"command_id":id(),"payload":{"title":"Workbook replay"}}),
    )?;
    let project = project["id"].as_str().unwrap();
    let engine = workspace.project_engine(Some(project))?;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for name in ["[Content_Types].xml", "xl/workbook.xml"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"<synthetic/>").unwrap();
    }
    let generator = Arc::new(Generator {
        calls: AtomicUsize::new(0),
        bytes: zip.finish().unwrap().into_inner(),
    });
    let mut call = request(project, &[]);
    call.definition_ref = Some("builtin-tool-material-process:7".to_owned());
    call.caller = Some(serde_json::from_value(json!({
        "execution_id":call.execution_id,"session_id":id(),"turn_id":id(),
        "operation_id":id(),"request_id":null,"call_id":"generate","tool_ref":call.definition_ref
    })).unwrap());
    call.arguments = json!({"operation":"workbook","materials":[],"filename":"stock.xlsx",
        "workbook":{"sheets":[{"name":"Stock","columns":["Count"],"rows":[[7]]}]}});
    with_executor(generator.clone(), || {
        let generated = workflow_process(&engine, &call)?;
        assert_eq!(workflow_process(&engine, &call)?, generated);
        call.caller.as_mut().unwrap().call_id = "replay".to_owned();
        let replay = workflow_process(&engine, &call)?;
        assert_ne!(generated["command_id"], replay["command_id"]);
        let read = |result: &Value| {
            workbook_receipt(
                &engine,
                project,
                &call.instance_id,
                result["command_id"].as_str().unwrap(),
                &call.arguments["filename"],
                &call.arguments["workbook"],
            )
        };
        let (first, owner) = read(&generated)?;
        let (second, replay_owner) = read(&replay)?;
        assert_eq!(first.sha256, second.sha256);
        assert_eq!(owner, replay_owner);
        assert_eq!(generator.calls.load(Ordering::Relaxed), 2);
        assert!(
            workbook_receipt(
                &engine,
                project,
                &call.instance_id,
                replay["command_id"].as_str().unwrap(),
                &call.arguments["filename"],
                &json!({"sheets":[]})
            )
            .is_err()
        );
        assert!(
            workbook_receipt(
                &engine,
                project,
                "other-workflow",
                replay["command_id"].as_str().unwrap(),
                &call.arguments["filename"],
                &call.arguments["workbook"],
            )
            .is_err()
        );
        Ok(())
    })
}

#[test]
fn only_local_workflow_render_can_request_reentry() {
    // Which revisions render locally is factory catalog configuration; a store installs it.
    let data = tempfile::tempdir().unwrap();
    let _store = devdesk_adapters::SqliteStore::open(data.path()).unwrap();
    let project = id();
    let material: MaterialRef = serde_json::from_value(json!({
        "name":"first.xlsx", "size":2, "sha256":MaterialRef::digest(b"PK"), "revision":1,
        "media_type":"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "project_id":project,"purpose":"input","material_id":id()
    }))
    .unwrap();
    let mut second = material.clone();
    second.material_id = id();
    let r = request(&project, &[material, second]);
    assert!(local_render(&r).unwrap());
    let mut v4 = r.clone();
    v4.definition_ref = Some("builtin-tool-material-process:4".into());
    v4.arguments["plan"] =
        json!({"version":2,"sources":[{"name":"first.xlsx"},{"name":"second.xlsx"}]});
    assert!(!local_render(&v4).unwrap()); // duplicate file names
    v4.arguments["materials"][1]["name"] = json!("second.xlsx");
    assert!(local_render(&v4).unwrap());
    v4.arguments["plan"]["output"] = json!({"template_sha256":"a".repeat(64)});
    assert!(!local_render(&v4).unwrap());
    v4.arguments["plan"]["output"] = json!({});
    v4.definition_ref = Some("builtin-tool-material-process:1".into());
    assert!(!local_render(&v4).unwrap());
    let caller = json!({"execution_id":id(), "session_id":id(), "turn_id":id(),
        "operation_id":id(), "request_id":null, "call_id":id(), "tool_ref":"builtin-tool-material-process:4"});
    for (pointer, value) in [
        ("/definition_ref", json!("builtin-tool-material-process:2")),
        ("/definition/qualified_name", json!("package.release")),
        ("/definition/implementation", json!("worker")),
        ("/arguments/operation", json!("inspect")),
        ("/arguments/operation", json!("preview")),
        ("/arguments/operation", json!("send")),
        ("/arguments/materials/0/project_id", json!(id())),
        ("/arguments/materials/1/purpose", json!("holdout:expected")),
        ("/arguments/materials", json!([])),
        ("/caller", caller),
    ] {
        let mut change = serde_json::to_value(&r).unwrap();
        *change.pointer_mut(pointer).unwrap() = value;
        let other = serde_json::from_value(change).unwrap();
        assert!(!local_render(&other).unwrap(), "{pointer}");
        assert!(recovery_fingerprint(&other).is_none());
    }
}

#[test]
fn durable_result_requires_original_inputs_issuer_grant_and_intact_output() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let make = |title: &str| {
        let value = workspace
            .create_project(
                RequestOrigin::Fixture,
                Command {
                    command_id: id(),
                    target: None,
                    expected_revision: None,
                    payload: json!({"title":title,"repository":title,"mainline":"main"}),
                },
                |_| Ok(()),
            )
            .unwrap();
        let project = value["id"].as_str().unwrap();
        (
            project.to_owned(),
            workspace.project_engine(Some(project)).unwrap(),
        )
    };
    let (project, engine) = make("report/target");
    let (source, donor) = make("report/source");
    let workbook = |xml: &[u8]| {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for name in ["[Content_Types].xml", "xl/workbook.xml"] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(xml).unwrap();
        }
        writer.finish().unwrap().into_inner()
    };
    let original = donor
        .seal_material(&source, "source.xlsx", "input", &workbook(b"<source/>"))
        .unwrap();
    let loan = donor
        .share_material(&engine, &original, &id(), "user")
        .unwrap();
    let own = engine
        .seal_material(&project, "own.xlsx", "input", &workbook(b"<own/>"))
        .unwrap();
    let files = vec![loan.clone(), own];
    let r = request(&project, &files);
    let output = engine
        .seal_material(
            &project,
            "report-2026-12-16.xlsx",
            "result",
            &workbook(b"<result/>"),
        )
        .unwrap();
    let result = json!({"verified":true,"day":"2026-12-16","row_count":1,
        "plan_digest":configuration_hash(&r.arguments["plan"]),
        "output":output, "sha256":output.sha256});
    let command = configuration_hash(&(&r.execution_id, &r.arguments));
    let key = configuration_hash(&(&project, &command));
    let digest = configuration_hash(&("render", &files, &r.arguments["plan"], &r.arguments["day"]));
    let receipt = json!({"result":result,"digest":digest,"issuer":configuration_hash(&r),
        "result_digest":configuration_hash(&result)});
    let ns = "devdesk.material.process.v1";
    engine
        .store
        .extension_state_put(ns, &key, Some(0), &receipt)
        .unwrap();
    // A normal render cannot use this dummy plan or these bytes. Returning
    // the exact persisted value proves recovery didn't attempt a fresh render.
    assert_eq!(workflow_process(&engine, &r).unwrap(), result);
    let mut other = r.clone();
    other.owner_id = id();
    assert!(
        workflow_process(&engine, &other)
            .unwrap_err()
            .message
            .contains("调用者")
    );
    let mut direct = r.arguments.clone();
    direct["command_id"] = json!(command);
    assert!(
        process(&engine, &project, &direct)
            .unwrap_err()
            .message
            .contains("调用者")
    );
    direct["materials"][0]["sha256"] = json!("f".repeat(64));
    assert!(process(&engine, &project, &direct).is_err());
    for (pointer, value) in [
        ("/verified", json!(false)),
        ("/row_count", json!(0)),
        ("/day", json!("2026-12-17")),
        ("/plan_digest", json!("wrong")),
        ("/sha256", json!("0".repeat(64))),
        ("/output/project_id", json!(source)),
        ("/output/purpose", json!("input")),
        ("/output/name", json!("wrong.xlsx")),
    ] {
        let mut change = result.clone();
        *change.pointer_mut(pointer).unwrap() = value;
        assert!(
            render_pin(&project, &r.arguments, &change).is_err(),
            "{pointer}"
        );
    }
    let mut invalid = receipt.clone();
    invalid["result"]["row_count"] = json!(999);
    engine
        .store
        .extension_state_put(ns, &key, Some(1), &invalid)
        .unwrap();
    assert!(
        workflow_process(&engine, &r)
            .unwrap_err()
            .message
            .contains("损坏")
    );
    engine
        .store
        .extension_state_put(ns, &key, Some(2), &receipt)
        .unwrap();
    engine
        .revoke_material(&loan, &source, &id(), "user")
        .unwrap();
    assert!(
        workflow_process(&engine, &r)
            .unwrap_err()
            .message
            .contains("撤回")
    );
    assert_eq!(
        engine
            .store
            .extension_state_get(ns, &key)
            .unwrap()
            .unwrap()
            .value,
        receipt
    );
}
