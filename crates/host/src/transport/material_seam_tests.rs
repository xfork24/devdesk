//! The Host owns the policy around a material operation: who may run it, on which pinned
//! inputs, what a result must prove before it is sealed, and how a repeated command replays.
//! These tests replace the executor, so they hold for any implementation of it.
use super::*;
use crate::{Workspace, workspace::RequestOrigin};
use devdesk_core::{Command, ExtensionToolResult, PlatformExtension, PlatformToolRequest};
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
    project_named(workspace, "seam")
}

fn project_named(workspace: &Workspace, title: &str) -> (String, Arc<Engine>) {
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
    let params = |name: &str| json!({"command_id": id(), "operation": "workbook", "workbook": {"sheets": []}, "materials": [], "filename": name});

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

/// An in-process extension that serves `material.document.*`, reading the files through the Host.
type Answer = Box<dyn Fn(&[Vec<u8>]) -> Result<ExtensionToolResult> + Send + Sync>;

struct Served {
    seen: Mutex<Vec<(String, Value)>>,
    answer: Answer,
}

impl PlatformExtension for Served {
    fn id(&self) -> &str {
        "test.documents"
    }
    fn descriptors(&self) -> Vec<devdesk_core::ExtensionDescriptor> {
        Vec::new()
    }
    fn execute_tool(
        &self,
        ctx: &devdesk_core::ExtensionContext<'_>,
        request: &PlatformToolRequest,
        _plan: &Value,
    ) -> Result<ExtensionToolResult> {
        self.seen.lock().unwrap().push((
            request.definition.qualified_name.clone(),
            request.arguments.clone(),
        ));
        let files = request.arguments["materials"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                let reference: MaterialRef = serde_json::from_value(item.clone())
                    .map_err(|_| err("invalid_params", "材料引用无效"))?;
                ctx.materials.unwrap().read_material(&reference)
            })
            .collect::<Result<Vec<_>>>()?;
        (self.answer)(&files)
    }
}

fn served(
    answer: impl Fn(&[Vec<u8>]) -> Result<ExtensionToolResult> + Send + Sync + 'static,
) -> Arc<Served> {
    Arc::new(Served {
        seen: Mutex::new(Vec::new()),
        answer: Box::new(answer),
    })
}

fn only(extension: &Arc<Served>) -> super::material_delegate::Resolver {
    let extension: Arc<dyn PlatformExtension> = extension.clone();
    Arc::new(move |handler| {
        handler
            .starts_with("material.document.")
            .then(|| extension.clone())
    })
}

#[test]
fn a_registered_extension_serves_read_only_operations_with_references_not_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let source = engine
        .seal_material(&project, "a.pdf", "input", PDF)
        .unwrap();
    let extension = served(|files| {
        Ok(ExtensionToolResult::Completed(
            json!({"pages": 1, "bytes": files[0].len()}),
        ))
    });
    // If the SDK were used the test would need Python; the fake executor must stay unused.
    let sdk = Fake::new(|_| unreachable!("the extension serves this operation"));
    let params = json!({"command_id": id(), "operation": "pdf_read", "materials": [source],
        "document": {"page": 1}});
    let result = material_delegate::with_resolver(only(&extension), || {
        with_executor(sdk.clone(), || process(&engine, &project, &params))
    })
    .unwrap();
    assert_eq!(result, json!({"pages": 1, "bytes": PDF.len()}));
    let [(handler, arguments)] = extension.seen.lock().unwrap().clone().try_into().unwrap();
    assert_eq!(handler, "material.document.pdf_read");
    assert_eq!(arguments["document"], json!({"page": 1}));
    // The extension was given the pinned reference; the bytes never travel in the call.
    assert_eq!(arguments["materials"][0]["sha256"], source.sha256);
    assert!(arguments["materials"][0].get("content_base64").is_none());
    assert!(sdk.calls().is_empty());

    // The receipt belongs to the Host: a repeat replays without calling the extension again.
    let again =
        material_delegate::with_resolver(only(&extension), || process(&engine, &project, &params))
            .unwrap();
    assert_eq!(again, result);
    assert_eq!(extension.seen.lock().unwrap().len(), 1);
}

#[test]
fn operations_outside_the_document_groups_never_go_to_the_extension() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let source = engine
        .seal_material(&project, "a.xlsx", "input", &workbook())
        .unwrap();
    let extension = served(|_| unreachable!("the report group is not delegable"));
    let sdk = Fake::new(|_| Ok(json!({"rows": 1})));
    let params = json!({"command_id": id(), "operation": "preview", "materials": [source],
        "plan": {"purpose": "seam"}, "day": "2026-12-19"});
    material_delegate::with_resolver(only(&extension), || {
        with_executor(sdk.clone(), || process(&engine, &project, &params))
    })
    .unwrap();
    assert_eq!(sdk.calls().len(), 1);
    assert!(extension.seen.lock().unwrap().is_empty());
}

/// What `host.material.put` does for an extension: seal under the extension's isolation key.
fn put(
    ctx: &devdesk_core::ExtensionContext<'_>,
    name: &str,
    purpose: &str,
    bytes: &[u8],
) -> Result<MaterialRef> {
    ctx.materials.unwrap().seal_material(
        ctx.project_id.unwrap(),
        name,
        purpose,
        "extension:test.documents",
        bytes,
    )
}

/// An extension that writes `bytes` as `name` and reports it, however `report` bends the claim.
struct Writer {
    name: String,
    purpose: String,
    bytes: Vec<u8>,
    report: Box<dyn Fn(&MaterialRef) -> Value + Send + Sync>,
}

impl PlatformExtension for Writer {
    fn id(&self) -> &str {
        "test.documents"
    }
    fn descriptors(&self) -> Vec<devdesk_core::ExtensionDescriptor> {
        Vec::new()
    }
    fn execute_tool(
        &self,
        ctx: &devdesk_core::ExtensionContext<'_>,
        _request: &PlatformToolRequest,
        _plan: &Value,
    ) -> Result<ExtensionToolResult> {
        let sealed = put(ctx, &self.name, &self.purpose, &self.bytes)?;
        Ok(ExtensionToolResult::Completed((self.report)(&sealed)))
    }
}

fn honest(reference: &MaterialRef) -> Value {
    json!({"verified": true, "sha256": reference.sha256, "output": reference})
}

fn writer(
    name: &str,
    purpose: &str,
    bytes: Vec<u8>,
    report: impl Fn(&MaterialRef) -> Value + Send + Sync + 'static,
) -> super::material_delegate::Resolver {
    let extension: Arc<dyn PlatformExtension> = Arc::new(Writer {
        name: name.into(),
        purpose: purpose.into(),
        bytes,
        report: Box::new(report),
    });
    Arc::new(move |_| Some(extension.clone()))
}

#[test]
fn a_file_an_extension_wrote_is_read_back_and_checked_before_it_is_a_result() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let (_other_project, other) = project_named(&workspace, "other");
    let request = |name: &str| json!({"command_id": id(), "operation": "workbook", "workbook": {"sheets": []}, "materials": [], "filename": name});
    let sdk = Fake::new(|_| unreachable!("the extension serves this operation"));
    let run = |resolver, params: &Value| {
        material_delegate::with_resolver(resolver, || {
            with_executor(sdk.clone(), || process(&engine, &project, params))
        })
    };

    let params = request("out.xlsx");
    let result = run(writer("out.xlsx", "result", workbook(), honest), &params).unwrap();
    let output: MaterialRef = serde_json::from_value(result["output"].clone()).unwrap();
    assert_eq!(engine.read_material(&output).unwrap(), workbook());
    assert!(result.get("output_base64").is_none());

    // The same command replays the receipt; the extension is not asked again.
    let unused = writer("x.xlsx", "result", vec![], |_| unreachable!());
    assert_eq!(run(unused, &params).unwrap(), result);

    let foreign = {
        let reference = other
            .seal_material(&_other_project, "out.xlsx", "result", &workbook())
            .unwrap();
        move |_: &MaterialRef| honest(&reference)
    };
    let cases: Vec<(&str, super::material_delegate::Resolver)> = vec![
        (
            "a different file name",
            writer("other.xlsx", "result", workbook(), honest),
        ),
        (
            "not a result",
            writer("c.xlsx", "input", workbook(), honest),
        ),
        (
            "another project's file",
            writer("c.xlsx", "result", workbook(), foreign),
        ),
        (
            "a digest that differs",
            writer(
                "c.xlsx",
                "result",
                workbook(),
                |r| json!({"verified": true, "sha256": "0".repeat(64), "output": r}),
            ),
        ),
        (
            "not read back",
            writer(
                "c.xlsx",
                "result",
                workbook(),
                |r| json!({"verified": false, "sha256": r.sha256, "output": r}),
            ),
        ),
        (
            "no reference",
            writer(
                "c.xlsx",
                "result",
                workbook(),
                |r| json!({"verified": true, "sha256": r.sha256}),
            ),
        ),
        (
            "the bytes inline",
            writer("c.xlsx", "result", workbook(), |r| {
                json!({"verified": true, "sha256": r.sha256, "output": r,
                "output_base64": STANDARD.encode(workbook())})
            }),
        ),
    ];
    for (label, resolver) in cases {
        let params = request("c.xlsx");
        assert!(run(resolver, &params).is_err(), "{label}");
    }
}

#[test]
fn a_failing_extension_is_an_error_and_never_falls_back_to_the_sdk() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let source = engine
        .seal_material(&project, "a.pdf", "input", PDF)
        .unwrap();
    let params = json!({"command_id": id(), "operation": "pdf_read", "materials": [source]});
    let sdk = Fake::new(|_| unreachable!("no silent fallback"));
    for answer in [
        Err(err("extension_failed", "boom")),
        Ok(ExtensionToolResult::Pending),
    ] {
        let extension = served(move |_| answer.clone());
        let outcome = material_delegate::with_resolver(only(&extension), || {
            with_executor(sdk.clone(), || process(&engine, &project, &params))
        });
        assert!(outcome.is_err());
    }
    // Nothing was recorded, so an extension that works answers the same command.
    let healthy = served(|_| Ok(ExtensionToolResult::Completed(json!({"pages": 2}))));
    let result =
        material_delegate::with_resolver(only(&healthy), || process(&engine, &project, &params))
            .unwrap();
    assert_eq!(result["pages"], 2);
}

#[test]
fn a_binary_product_from_a_read_only_extension_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let source = engine
        .seal_material(&project, "a.pdf", "input", PDF)
        .unwrap();
    let params = json!({"command_id": id(), "operation": "pdf_read", "materials": [source]});
    let extension = served(|_| {
        Ok(ExtensionToolResult::Completed(
            json!({"output_base64": STANDARD.encode(PDF)}),
        ))
    });
    let error =
        material_delegate::with_resolver(only(&extension), || process(&engine, &project, &params))
            .unwrap_err();
    assert!(error.message.contains("二进制"), "{}", error.message);
}

/// Silent run 1: eight operations said what was missing, `sheet_write` without
/// a file name only that it needed "a safe name", `extract` only "invalid input".
#[test]
fn every_operation_names_the_parameters_it_lacks_and_what_each_is_for() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(tmp.path(), crate::test_runtime::adapters()).unwrap();
    let (project, engine) = project(&workspace);
    let source = engine
        .seal_material(&project, "a.pdf", "input", PDF)
        .unwrap();
    let pin = json!({"material_id":source.material_id,"sha256":source.sha256});
    let refused = |operation: &str, files: usize, more: Value| {
        let mut params = json!({"operation":operation,"command_id":operation,
            "materials":vec![pin.clone(); files]});
        params
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let error = crate::material_processor::process(&engine, &project, &params).unwrap_err();
        assert_eq!(error.code, "invalid_params");
        error.message
    };
    let table: Value = serde_json::from_str(include_str!(
        "../../../../schemas/service-acceptance-rules.json"
    ))
    .unwrap();
    let mut needing = 0;
    for (operation, row) in table["platform_operations"].as_object().unwrap() {
        let required = row["requires"].as_array().expect(operation);
        let files = row["files_per_call"]["min"].as_u64().unwrap() as usize;
        if required.is_empty() {
            continue;
        }
        needing += 1;
        // Everything missing is named at once, with its meaning.
        let text = refused(operation, files, json!({}));
        assert!(
            text.starts_with(&format!("{operation} 缺少参数 ")),
            "{text}"
        );
        for item in required {
            let names = item["any"].as_array().unwrap();
            assert!(!names.is_empty());
            for name in names {
                assert!(text.contains(name.as_str().unwrap()), "{operation}: {text}");
            }
            assert!(text.contains(item["is"].as_str().unwrap()), "{text}");
        }
    }
    assert_eq!(needing, 10);

    // The caller that only wants to look at a file is sent to what does that.
    let preview = refused("preview", 1, json!({}));
    assert!(preview.contains("inspect"), "{preview}");
    let dated = refused("preview", 1, json!({"plan":{}}));
    assert!(dated.contains("缺少参数 day（"), "{dated}");
    assert!(!dated.contains("plan（"), "{dated}");
    // One of several is enough, wherever it stands in the request.
    let unnamed = refused("word_write", 0, json!({"document":{"replace":{"a":"b"}}}));
    assert!(
        unnamed.contains("filename（") && !unnamed.contains("document."),
        "{unnamed}"
    );
    let nested = refused(
        "extract",
        1,
        json!({"document":{"table":{"continue_rows":true}}}),
    );
    assert!(nested.contains("document.table.columns"), "{nested}");
    // A wrong number of files and an unusable name say what is accepted.
    let many = refused("image_info", 2, json!({}));
    assert!(
        many.contains("image_info") && many.contains("1 个") && many.contains("2 个"),
        "{many}"
    );
    let sheet = json!({"filename":"a/b.txt","document":{"sheets":[]}});
    let named = refused("sheet_write", 0, sheet);
    assert!(
        named.contains("filename") && named.contains(".xlsx"),
        "{named}"
    );
}
