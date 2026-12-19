//! The whole chain with nothing replaced: a signed extension runs as a real child process,
//! registers `material.document.*`, and `material.process` serves a document request through
//! it. The Host's policy, the bridge's material callbacks and the extension's own code are all
//! the real ones. Needs `node`, as the extension tests in `devdesk-engineering-adapters` do.
use super::*;
use crate::{Workspace, workspace::RequestOrigin};
use devdesk_adapters::external_extensions::{
    EXTERNAL_EXTENSION_SIGNING_DOMAIN, canonical_extension_digest, register_external_extension,
    review_external_extension, shutdown_external_extensions,
};
use devdesk_core::Command;
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command as Process};

const SOURCE: &str = r#"#!NODE
import readline from "node:readline";
import crypto from "node:crypto";
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
const waiting = new Map();
let counter = 0;
let reads = 0;
const host = (method, params) => new Promise((resolve) => {
  const id = `h${++counter}`;
  waiting.set(id, resolve);
  send({ id, method, params });
});
const slurp = async (ref) => {
  const parts = [];
  for (let offset = 0;;) {
    const reply = await host("host.material.read", { material_id: ref.material_id, sha256: ref.sha256, offset });
    if (reply.error) throw new Error(reply.error.message);
    const bytes = Buffer.from(reply.result.content_base64, "base64");
    parts.push(bytes);
    offset += bytes.length;
    if (reply.result.eof) break;
  }
  return Buffer.concat(parts);
};
rl.on("line", async (line) => {
  if (!line.trim()) return;
  const message = JSON.parse(line);
  if (!message.method && waiting.has(message.id)) {
    waiting.get(message.id)(message);
    waiting.delete(message.id);
    return;
  }
  const { id, method, params } = message;
  if (method === "extension.describe") {
    send({ id, result: { id: "material.document", version: 1,
      handlers: ["material.document.pdf_read", "material.document.pdf_merge", "material.document.word_read"], rpc_methods: [] } });
  } else if (method === "extension.prepare_tool") {
    send({ id, result: { plan: {} } });
  } else if (method === "extension.execute_tool") {
    const args = params.arguments;
    try {
      if (params.handler === "material.document.pdf_read") {
        reads += 1;
        const bytes = await slurp(args.materials[0]);
        send({ id, result: { status: "completed", output: {
          size: bytes.length, sha256: crypto.createHash("sha256").update(bytes).digest("hex"),
          page: args.document?.page ?? null, reads } } });
      } else if (params.handler === "material.document.pdf_merge") {
        const merged = Buffer.concat([await slurp(args.materials[0]), await slurp(args.materials[1])]);
        const reply = await host("host.material.put", { upload_id: "merge", name: args.filename,
          purpose: "result", offset: 0, content_base64: merged.toString("base64"), last: true });
        if (reply.error) throw new Error(reply.error.message);
        send({ id, result: { status: "completed", output: { verified: true,
          sha256: crypto.createHash("sha256").update(merged).digest("hex"), output: reply.result.material } } });
      } else {
        send({ id, result: { status: "failed", code: "invalid_params", message: "this document cannot be read" } });
      }
    } catch (error) {
      send({ id, result: { status: "failed", code: "extension_failed", message: String(error.message) } });
    }
  } else {
    send({ id, error: { code: -32601, message: `unknown method ${method}`, data: { code: "method_not_found" } } });
  }
});
"#;

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A bundle signed with a fresh Ed25519 key, reviewed and registered as an operator would.
fn install(root: &Path) {
    let dir = root.join("material-document");
    fs::create_dir_all(dir.join("bin")).unwrap();
    let node = Process::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .unwrap();
    let node = String::from_utf8(node.stdout).unwrap().trim().to_owned();
    let source = SOURCE.replacen("#!NODE", &format!("#!{node}"), 1);
    let exec = dir.join("bin/main.mjs");
    fs::write(&exec, &source).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exec, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let manifest = json!({
        "format": 1, "id": "material.document", "version": 1, "privileged": false,
        "executable": "bin/main.mjs", "executable_sha256": sha256(source.as_bytes()),
        "sandbox_profile": "unsandboxed",
        "handlers": [
            {"name": "material.document.pdf_read"},
            {"name": "material.document.pdf_merge", "writes_materials": true},
            {"name": "material.document.word_read"}
        ]
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).unwrap();
    fs::write(dir.join("extension.json"), &manifest_bytes).unwrap();
    let digest = canonical_extension_digest(&manifest_bytes, &sha256(source.as_bytes()));
    let script = format!(
        r#"const c=require("node:crypto");const {{publicKey,privateKey}}=c.generateKeyPairSync("ed25519");
const spki=publicKey.export({{type:"spki",format:"der"}});
const msg=Buffer.concat([Buffer.from({domain:?},"utf8"),Buffer.from({digest:?},"utf8")]);
process.stdout.write(JSON.stringify({{public_key:spki.subarray(spki.length-32).toString("base64"),signature:c.sign(null,msg,privateKey).toString("base64")}}));"#,
        domain = String::from_utf8(EXTERNAL_EXTENSION_SIGNING_DOMAIN.to_vec()).unwrap(),
        digest = digest,
    );
    let signed = Process::new("node").arg("-e").arg(script).output().unwrap();
    assert!(
        signed.status.success(),
        "{}",
        String::from_utf8_lossy(&signed.stderr)
    );
    let signed: Value = serde_json::from_slice(&signed.stdout).unwrap();
    fs::write(
        dir.join("extension.sig.json"),
        json!({"algorithm":"ed25519","key_id":"material.document","publisher":"Acme",
            "public_key":signed["public_key"],"payload_digest":digest,
            "signature":signed["signature"]})
        .to_string(),
    )
    .unwrap();
    let key = devdesk_adapters::domain_packages::signature::TrustedKey {
        key_id: "material.document".into(),
        publisher: "Acme".into(),
        public_key: signed["public_key"].as_str().unwrap().to_owned(),
        added_at: 1,
    };
    let review = review_external_extension(&dir, std::slice::from_ref(&key)).unwrap();
    assert_eq!(review["signature"]["status"], "trusted");
    let approved = review["review_digest"].as_str().unwrap().to_owned();
    register_external_extension(&dir, std::slice::from_ref(&key), Some(&approved), true).unwrap();
}

const PDF: &[u8] = b"%PDF-1.7 fake";

#[test]
fn material_process_is_served_end_to_end_by_a_signed_external_extension() {
    let _registry = material_delegate::REGISTRY
        .write()
        .unwrap_or_else(|error| error.into_inner());
    /// Withdraws the extension even when an assertion fails, so no other test meets it.
    struct Withdraw;
    impl Drop for Withdraw {
        fn drop(&mut self) {
            shutdown_external_extensions();
        }
    }
    let _withdraw = Withdraw;
    let tmp = tempfile::tempdir().unwrap();
    install(tmp.path());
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
                payload: json!({"title":"chain","repository":"chain","mainline":"main"}),
            },
            |_| Ok(()),
        )
        .unwrap();
    let project = value["id"].as_str().unwrap().to_owned();
    let engine = workspace.project_engine(Some(&project)).unwrap();
    let first = engine
        .seal_material(&project, "a.pdf", "input", PDF)
        .unwrap();
    let second = engine
        .seal_material(&project, "b.pdf", "input", b"%PDF-1.4 tail")
        .unwrap();

    // A read: the bytes reach the extension through the Host's chunked, grant-limited callback.
    let read = json!({"command_id": id(), "operation": "pdf_read", "materials": [first],
        "document": {"page": 3}});
    let result = process(&engine, &project, &read).unwrap();
    assert_eq!(result["size"], PDF.len());
    assert_eq!(result["sha256"], sha256(PDF));
    assert_eq!(result["page"], 3);
    assert_eq!(result["reads"], 1);
    // The receipt is the Host's: the same command replays it without running the child again.
    assert_eq!(process(&engine, &project, &read).unwrap(), result);

    // A write: the extension seals the file, the Host reads it back and accepts it.
    let merge = json!({"command_id": id(), "operation": "pdf_merge",
        "materials": [first, second], "filename": "both.pdf"});
    let merged = process(&engine, &project, &merge).unwrap();
    let output: MaterialRef = serde_json::from_value(merged["output"].clone()).unwrap();
    assert_eq!(
        (output.name.as_str(), output.purpose.as_str()),
        ("both.pdf", "result")
    );
    assert_eq!(
        engine.read_material(&output).unwrap(),
        [PDF, b"%PDF-1.4 tail"].concat()
    );
    assert_eq!(process(&engine, &project, &merge).unwrap(), merged);

    // A refusal from the extension is the answer; there is no quiet fallback to the SDK.
    let unreadable = json!({"command_id": id(), "operation": "word_read", "materials": [first]});
    let error = process(&engine, &project, &unreadable).unwrap_err();
    assert!(
        error.message.contains("cannot be read"),
        "{}",
        error.message
    );

    shutdown_external_extensions();
}
