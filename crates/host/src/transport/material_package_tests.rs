//! The packaged `material.document` extension, built and signed by the release scripts, serving
//! real document operations through `material.process`: the bundled interpreter, the
//! hash-locked packages, the SDK runner and the Host's read-back checks, with nothing replaced.
//!
//! It needs a relocatable CPython tree (for example a python-build-standalone `install_only`
//! directory), `python3` with network access to fetch the locked wheels, and `node`. Without
//! `DEVDESK_TEST_PYTHON_RUNTIME` it reports that it was skipped, so a machine without those still
//! passes; the release pipeline sets it.
use super::*;
use crate::{Workspace, workspace::RequestOrigin};
use devdesk_adapters::external_extensions::{
    register_external_extension, review_external_extension, shutdown_external_extensions,
};
use devdesk_core::Command;
use std::{path::Path, process::Command as Process};

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn run(program: &str, args: &[&std::ffi::OsStr]) -> String {
    let done = Process::new(program).args(args).output().unwrap();
    assert!(
        done.status.success(),
        "{program} failed: {}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    String::from_utf8(done.stdout).unwrap()
}

/// Builds, signs and registers the extension the way an operator would.
fn install(runtime: &Path, root: &Path) {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let package = repo.join("extensions/material-document");
    let bundle = root.join("bundle");
    run(
        "python3",
        &[
            package.join("build.py").as_os_str(),
            "--runtime".as_ref(),
            runtime.as_os_str(),
            "--output".as_ref(),
            bundle.as_os_str(),
        ],
    );
    let key = root.join("release.pem");
    run(
        "node",
        &[
            "-e".as_ref(),
            "const c=require('node:crypto');require('node:fs').writeFileSync(process.argv[1],c.generateKeyPairSync('ed25519').privateKey.export({type:'pkcs8',format:'pem'}))".as_ref(),
            key.as_os_str(),
        ],
    );
    run(
        "node",
        &[
            package.join("sign.mjs").as_os_str(),
            bundle.as_os_str(),
            "--key".as_ref(),
            key.as_os_str(),
            "--key-id".as_ref(),
            "material.document".as_ref(),
            "--publisher".as_ref(),
            "DevDesk".as_ref(),
        ],
    );
    let signature: Value =
        serde_json::from_slice(&std::fs::read(bundle.join("extension.sig.json")).unwrap()).unwrap();
    let trusted = devdesk_adapters::domain_packages::signature::TrustedKey {
        key_id: "material.document".into(),
        publisher: "DevDesk".into(),
        public_key: signature["public_key"].as_str().unwrap().to_owned(),
        added_at: 1,
    };
    let review = review_external_extension(&bundle, std::slice::from_ref(&trusted)).unwrap();
    assert_eq!(review["signature"]["status"], "trusted");
    let approved = review["review_digest"].as_str().unwrap().to_owned();
    register_external_extension(
        &bundle,
        std::slice::from_ref(&trusted),
        Some(&approved),
        true,
    )
    .unwrap();
}

/// A 1x1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// A PDF with one text object per page, set in Helvetica (a standard font, not embedded).
fn pdf(pages: &[&str]) -> Vec<u8> {
    let font = 3 + 2 * pages.len();
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 3 + 2 * i))
        .collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        ),
    ];
    for (i, text) in pages.iter().enumerate() {
        let content = format!("BT /F1 24 Tf 72 700 Td ({text}) Tj ET");
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
             /Resources << /Font << /F1 {font} 0 R >> >> /Contents {} 0 R >>",
            4 + 2 * i
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ));
    }
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned());
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (n, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{body}\nendobj\n", n + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

/// Every PDF operation runs on the poppler tools inside the bundle.
fn pdf_operations(engine: &devdesk_core::Engine, project: &str) {
    let call = |request: Value| {
        let mut request = request;
        request["command_id"] = json!(id());
        process(engine, project, &request)
            .unwrap_or_else(|error| panic!("{}: {error:?}", request["operation"]))
    };
    let seal =
        |name: &str, bytes: &[u8]| engine.seal_material(project, name, "input", bytes).unwrap();
    let document = seal("two.pdf", &pdf(&["Hello DevDesk", "Second page"]));
    let other = seal("one.pdf", &pdf(&["Other document"]));

    let inspected = call(json!({"operation": "inspect", "materials": [document]}));
    assert_eq!(inspected["materials"][0]["page_count"], 2, "{inspected}");

    let read = call(json!({"operation": "pdf_read", "materials": [document]}));
    assert_eq!(read["page_count"], 2, "{read}");
    assert!(
        read["pages"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Hello DevDesk"),
        "{read}"
    );

    // A standard font the sandboxed fontconfig cannot find renders like an empty page.
    let render = |material: &MaterialRef| {
        let rendered = call(json!({"operation": "pdf_render", "materials": [material],
            "document": {"page": 1, "resolution": 1000}, "filename": "page.png"}));
        let page: MaterialRef = serde_json::from_value(rendered["output"].clone()).unwrap();
        let bytes = engine.read_material(&page).unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        (page, bytes.len())
    };
    let blank = seal("blank.pdf", &pdf(&[""]));
    let ((page, text), (_, empty)) = (render(&document), render(&blank));

    // Inspecting an image runs OCR on the Tesseract inside the bundle, with its language data.
    let read = call(json!({"operation": "inspect", "materials": [page]}));
    let scan = &read["materials"][0];
    assert!(
        scan["languages"].as_str().unwrap().contains("eng"),
        "{read}"
    );
    let words: Vec<&str> = scan["words"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|word| word["text"].as_str())
        .collect();
    assert!(
        words.contains(&"Hello") && words.contains(&"DevDesk"),
        "{read}"
    );
    assert!(
        empty > 0 && text > empty + 1024,
        "no text was drawn: {text} vs {empty} bytes"
    );

    let merged = call(
        json!({"operation": "pdf_merge", "materials": [document, other],
        "filename": "merged.pdf"}),
    );
    assert_eq!(merged["page_count"], 3, "{merged}");
    let merged: MaterialRef = serde_json::from_value(merged["output"].clone()).unwrap();
    assert!(engine.read_material(&merged).unwrap().starts_with(b"%PDF-"));

    let extracted = call(json!({"operation": "extract", "materials": [document],
        "document": {"table": {"columns": [{"key": "SKU"}, {"key": "Qty", "type": "number"}]}}}));
    assert_eq!(extracted["page_count"], 2, "{extracted}");
}

#[test]
fn the_packaged_extension_reads_and_writes_real_documents_through_material_process() {
    let Some(runtime) = std::env::var_os("DEVDESK_TEST_PYTHON_RUNTIME") else {
        eprintln!("skipped: set DEVDESK_TEST_PYTHON_RUNTIME to a relocatable CPython tree");
        return;
    };
    let _registry = material_delegate::REGISTRY
        .write()
        .unwrap_or_else(|error| error.into_inner());
    struct Withdraw;
    impl Drop for Withdraw {
        fn drop(&mut self) {
            shutdown_external_extensions();
        }
    }
    let _withdraw = Withdraw;
    let tmp = tempfile::tempdir().unwrap();
    install(Path::new(&runtime), tmp.path());

    let workspace =
        Workspace::open_with_adapters(&tmp.path().join("host"), crate::test_runtime::adapters())
            .unwrap();
    let value = workspace
        .create_project(
            RequestOrigin::Fixture,
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"package","repository":"package","mainline":"main"}),
            },
            |_| Ok(()),
        )
        .unwrap();
    let project = value["id"].as_str().unwrap().to_owned();
    let engine = workspace.project_engine(Some(&project)).unwrap();

    // The bundle is what serves these calls; the SDK on this machine has no such packages.
    assert!(devdesk_core::extension_for_handler("material.document.workbook").is_some());

    // The runner reports what the bundle can do, with nothing installed on this machine.
    let capabilities = process(
        &engine,
        &project,
        &json!({"command_id": id(), "operation": "document_capabilities", "materials": []}),
    )
    .unwrap();
    assert_eq!(capabilities["material_version"], 4, "{capabilities}");
    // The PDF tools come with the bundle; the sandbox cannot reach any installed on this machine.
    assert_eq!(
        capabilities["pdf"],
        json!({"pdfinfo": true, "pdftoppm": true, "pdftotext": true, "pdfunite": true}),
        "{capabilities}"
    );
    let tesseract = capabilities["ocr"]["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["id"] == "tesseract")
        .unwrap();
    assert_eq!(tesseract["available"], true, "{capabilities}");
    pdf_operations(&engine, &project);

    // A read of a real image: the bundled Pillow decodes it.
    let image = engine
        .seal_material(&project, "dot.png", "input", PNG)
        .unwrap();
    let info = process(
        &engine,
        &project,
        &json!({"command_id": id(), "operation": "image_info", "materials": [image]}),
    )
    .unwrap();
    assert_eq!(
        (info["format"].as_str(), &info["size"]),
        (Some("png"), &json!([1, 1])),
        "{info}"
    );

    // Several requests at once are served by separate processes, not queued behind one.
    let reads: Vec<_> = std::thread::scope(|scope| {
        (0..4)
            .map(|_| {
                scope.spawn(|| {
                    process(
                        &engine,
                        &project,
                        &json!({"command_id": id(), "operation": "image_info", "materials": [image]}),
                    )
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect()
    });
    assert!(
        reads
            .iter()
            .all(|read| read.as_ref().is_ok_and(|v| v["size"] == json!([1, 1]))),
        "{reads:?}"
    );

    // A write: the bundled openpyxl builds a workbook, the extension seals it, and the Host
    // reads it back and accepts it. Then the same bundle reads that file again.
    let made = process(
        &engine,
        &project,
        &json!({"command_id": id(), "operation": "workbook", "materials": [],
            "filename": "table.xlsx",
            "workbook": {"sheets": [{"name": "Rows", "columns": ["item", "count"],
                "rows": [["bolt", 3], ["nut", 5]]}]}}),
    )
    .unwrap();
    let output: MaterialRef = serde_json::from_value(made["output"].clone()).unwrap();
    assert_eq!(
        (output.name.as_str(), output.purpose.as_str()),
        ("table.xlsx", "result")
    );
    assert!(
        engine
            .read_material(&output)
            .unwrap()
            .starts_with(b"PK\x03\x04")
    );
    let read = process(
        &engine,
        &project,
        &json!({"command_id": id(), "operation": "inspect", "materials": [output]}),
    )
    .unwrap();
    assert!(read.to_string().contains("bolt"), "{read}");
}
