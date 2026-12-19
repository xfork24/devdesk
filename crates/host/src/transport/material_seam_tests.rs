//! The Host owns the policy around a material operation: who may run it, on which pinned
//! inputs, what a result must prove before it is sealed, and how a repeated command replays.
//! These tests replace the executor, so they hold for any implementation of it.
use super::*;
use crate::{Workspace, workspace::RequestOrigin};
use devdesk_core::Command;
use std::sync::{Arc, Mutex};

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

type Reply = Box<dyn Fn(&Operation<'_>) -> Result<Value> + Send + Sync>;

/// Records every operation it is given and answers with a fixed result.
struct Fake {
    calls: Mutex<Vec<Value>>,
    reply: Reply,
}

impl Fake {
    fn new(reply: impl Fn(&Operation<'_>) -> Result<Value> + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            reply: Box::new(reply),
        })
    }
    fn calls(&self) -> Vec<Value> {
        self.calls.lock().unwrap().clone()
    }
}

impl OperationExecutor for Fake {
    fn run(&self, operation: &Operation<'_>) -> Result<Value> {
        self.calls.lock().unwrap().push(json!({
            "name": operation.name,
            "input": operation.input,
            "context": operation.context,
        }));
        (self.reply)(operation)
    }
}

fn product(bytes: &[u8]) -> Value {
    json!({
        "verified": true,
        "sha256": MaterialRef::digest(bytes),
        "output_base64": STANDARD.encode(bytes),
    })
}

fn project(workspace: &Workspace) -> (String, Arc<Engine>) {
    let value = workspace
        .create_project(
            RequestOrigin::Fixture,
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"seam","repository":"seam","mainline":"main"}),
            },
            |_| Ok(()),
        )
        .unwrap();
    let project = value["id"].as_str().unwrap().to_owned();
    let engine = workspace.project_engine(Some(&project)).unwrap();
    (project, engine)
}

fn run(engine: &Engine, project: &str, fake: &Arc<Fake>, params: &Value) -> Result<Value> {
    with_executor(fake.clone(), || process(engine, project, params))
}

const PDF: &[u8] = b"%PDF-1.7 fake";
/// The smallest workbook the artifact store accepts.
fn workbook() -> Vec<u8> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for name in ["[Content_Types].xml", "xl/workbook.xml"] {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"<x/>").unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn executor_gets_pinned_input_bytes_and_whitelisted_parameters_only() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let source = engine
        .seal_material(&project, "a.pdf", "input", PDF)
        .unwrap();
    let fake = Fake::new(|_| Ok(json!({"pages": 1})));
    let params = json!({"command_id": id(), "operation": "pdf_read", "materials": [source],
        "document": {"page": 1}, "unlisted": "must not reach the executor"});
    assert_eq!(run(&engine, &project, &fake, &params).unwrap()["pages"], 1);
    let [call] = fake.calls().try_into().unwrap();
    assert_eq!(call["name"], "pdf_read");
    assert_eq!(call["input"]["operation"], "pdf_read");
    assert_eq!(call["input"]["document"], json!({"page": 1}));
    assert!(call["input"].get("unlisted").is_none());
    let material = &call["input"]["materials"][0];
    assert_eq!(material["name"], "a.pdf");
    assert_eq!(material["sha256"], source.sha256);
    assert_eq!(material["content_base64"], STANDARD.encode(PDF));
}

#[test]
fn repeating_a_command_replays_the_receipt_without_running_again() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let source = engine
        .seal_material(&project, "a.pdf", "input", PDF)
        .unwrap();
    let fake = Fake::new(|_| Ok(json!({"pages": 1})));
    let mut params = json!({"command_id": id(), "operation": "pdf_read", "materials": [source]});
    let first = run(&engine, &project, &fake, &params).unwrap();
    assert_eq!(run(&engine, &project, &fake, &params).unwrap(), first);
    assert_eq!(fake.calls().len(), 1);
    // The same command with other inputs is a different request, not a replay.
    params["document"] = json!({"page": 2});
    let error = run(&engine, &project, &fake, &params).unwrap_err();
    assert!(error.message.contains("不可更改"), "{}", error.message);
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn a_produced_document_is_sealed_only_when_it_is_what_its_name_promises() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let params = |name: &str| json!({"command_id": id(), "operation": "workbook", "materials": [], "filename": name});

    let good = Fake::new(|_| Ok(product(&workbook())));
    let result = run(&engine, &project, &good, &params("out.xlsx")).unwrap();
    assert!(result.get("output_base64").is_none());
    let output: MaterialRef = serde_json::from_value(result["output"].clone()).unwrap();
    assert_eq!(
        (output.name.as_str(), output.purpose.as_str()),
        ("out.xlsx", "result")
    );
    assert_eq!(engine.read_material(&output).unwrap(), workbook());

    // A PDF under an .xlsx name, a digest that does not match, or an unverified read-back.
    for (label, reply) in [
        ("wrong container", product(PDF)),
        ("digest mismatch", {
            let mut value = product(&workbook());
            value["sha256"] = json!("0".repeat(64));
            value
        }),
        ("not read back", {
            let mut value = product(&workbook());
            value["verified"] = json!(false);
            value
        }),
        (
            "not base64",
            json!({"verified": true, "sha256": MaterialRef::digest(b""), "output_base64": "***"}),
        ),
        ("no product", json!({"verified": true})),
    ] {
        let bad = Fake::new(move |_| Ok(reply.clone()));
        let request = params(&format!("bad-{}.xlsx", label.replace(' ', "-")));
        assert!(run(&engine, &project, &bad, &request).is_err(), "{label}");
        // Nothing was recorded, so the same command succeeds once the executor is right.
        assert!(
            run(&engine, &project, &good, &request).is_ok(),
            "{label}: retry"
        );
    }

    // A filename that does not carry the extension never reaches the executor.
    let unused = Fake::new(|_| unreachable!());
    assert!(run(&engine, &project, &unused, &params("out.pdf")).is_err());
    assert!(run(&engine, &project, &unused, &params("../out.xlsx")).is_err());
    assert!(unused.calls().is_empty());
}

#[test]
fn a_rejected_input_is_classified_as_not_applied_and_leaves_no_receipt() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let source = engine
        .seal_material(&project, "a.pdf", "input", PDF)
        .unwrap();
    let params = json!({"command_id": id(), "operation": "pdf_read", "materials": [source]});
    let rejecting = Fake::new(|_| Err(err("invalid_params", "不是 PDF")));
    let error = run(&engine, &project, &rejecting, &params).unwrap_err();
    assert_eq!(
        error.execution_failure.map(|f| (f.kind, f.effect)),
        Some((
            ExecutionFailureKind::Business,
            ExecutionFailureEffect::NotApplied
        ))
    );
    // Not recorded, so the caller can correct the request under the same command.
    let accepting = Fake::new(|_| Ok(json!({"pages": 3})));
    assert_eq!(
        run(&engine, &project, &accepting, &params).unwrap()["pages"],
        3
    );
}

#[test]
fn discovery_runs_without_materials_and_is_never_recorded() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let fake = Fake::new(|_| Ok(json!({"formats": ["pdf"]})));
    let params = json!({"command_id": id(), "operation": "document_capabilities", "materials": []});
    for _ in 0..2 {
        assert_eq!(
            run(&engine, &project, &fake, &params).unwrap()["formats"][0],
            "pdf"
        );
    }
    // Current installation and grants decide the answer each time.
    assert_eq!(fake.calls().len(), 2);
    assert_eq!(fake.calls()[0]["input"]["materials"], json!([]));
}
