//! A workflow step runs a tool published by a signed out-of-process L1 extension: signature
//! check, handshake, tool records from the manifest, project gating, the real child process,
//! and the receipt the engine seals. Nothing in core or the Host knows this extension.
#[macro_use]
#[allow(unused_imports)]
#[path = "../../../tests/support/delegating_store.rs"]
mod delegating_store;
#[allow(unused_imports)]
#[path = "../../../tests/support/control.rs"]
mod control_fixture;
#[allow(unused_imports)]
#[path = "../../../tests/support/defaults.rs"]
mod default_fixture;
#[allow(unused_imports)]
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
#[allow(dead_code, unused_imports)]
#[path = "../../../tests/support/schemas.rs"]
mod schemas;
#[allow(unused_imports)]
#[path = "../../../tests/support/workflow_intents.rs"]
mod workflow_intents;
use devdesk_adapters::external_extensions::{
    EXTERNAL_EXTENSION_SIGNING_DOMAIN, canonical_extension_digest, register_external_extension,
    review_external_extension, shutdown_external_extensions,
};
use devdesk_adapters::integrations::NativeTools;
use devdesk_adapters::{FileArtifacts, SqliteStore};
use devdesk_core::*;
use devdesk_domain::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command as Process, sync::Arc};

const SOURCE: &str = r#"#!NODE
import readline from "node:readline";
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
rl.on("line", (line) => {
  if (!line.trim()) return;
  const { id, method, params } = JSON.parse(line);
  if (method === "extension.describe") {
    send({ id, result: { id: "acme.notes", version: 1, handlers: ["acme.notes.summarize"], rpc_methods: [] } });
  } else if (method === "extension.prepare_tool") {
    send({ id, result: { plan: { text: params.arguments.text } } });
  } else if (method === "extension.execute_tool") {
    const words = params.plan.text.trim().split(/\s+/).length;
    send({ id, result: { status: "completed", output: { summary: params.plan.text.toUpperCase(), words, handler: params.handler } } });
  } else {
    send({ id, error: { code: -32601, message: `unknown method ${method}`, data: { code: "method_not_found" } } });
  }
});
"#;

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A bundle signed with a fresh Ed25519 key. Returns the directory, the trusted key and the
/// review digest the operator would approve.
fn signed_bundle(
    root: &Path,
) -> (
    std::path::PathBuf,
    devdesk_adapters::domain_packages::signature::TrustedKey,
) {
    let dir = root.join("acme-notes");
    fs::create_dir_all(dir.join("bin")).unwrap();
    let node = Process::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .unwrap();
    let node = String::from_utf8(node.stdout).unwrap().trim().to_owned();
    let source = SOURCE.replacen("#!NODE", &format!("#!{node}"), 1);
    let exec = dir.join("bin/notes.mjs");
    fs::write(&exec, &source).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exec, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let manifest = json!({
        "format":1,"id":"acme.notes","version":1,"privileged":false,
        "executable":"bin/notes.mjs","executable_sha256":sha256(source.as_bytes()),
        "sandbox_profile":"unsandboxed",
        "handlers":[{"name":"acme.notes.summarize"}],
        "tools":[{
            "identity":"acme-notes-tool-summarize","revision":1,"name":"Summarize note",
            "handler":"acme.notes.summarize",
            "input_schema":{"type":"object","required":["text"],
                "properties":{"text":{"type":"string"}},"additionalProperties":false}
        }]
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
        json!({"algorithm":"ed25519","key_id":"acme-notes","publisher":"Acme",
            "public_key":signed["public_key"],"payload_digest":digest,
            "signature":signed["signature"]})
        .to_string(),
    )
    .unwrap();
    let key = devdesk_adapters::domain_packages::signature::TrustedKey {
        key_id: "acme-notes".into(),
        publisher: "Acme".into(),
        public_key: signed["public_key"].as_str().unwrap().to_owned(),
        added_at: 1,
    };
    (dir, key)
}

/// The reader of a project whose package requires the extension.
struct Project;
impl ports::DomainReader for Project {
    fn read(&self, _: &str, _: &str, _: Value) -> Result<Value> {
        panic!("a platform tool never reaches a package handler")
    }
    fn project_package_revision(&self, _: &str) -> Result<Option<(String, u64)>> {
        Ok(Some(("notes-package".into(), 1)))
    }
    fn extension_enabled(&self, _: &str, extension: &str) -> Result<bool> {
        Ok(extension == "acme.notes/1")
    }
}

fn engine(path: &Path) -> Engine {
    let mut engine = Engine::new(
        Arc::new(SqliteStore::open_fixture(path).unwrap()),
        Arc::new(FileArtifacts::new(path.into())),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(NativeTools::new(path).unwrap()));
    engine.bootstrap().unwrap();
    runtime::retired_configuration::install(&engine);
    runtime::bind_default_permissions(&engine);
    engine.domain_reader = Some(Arc::new(Project));
    engine
}

fn command(engine: &Engine, method: &str, target: Option<&str>, payload: Value) -> Result<Value> {
    let state = engine.store.snapshot()?;
    let revision = target.and_then(|target| {
        state
            .configuration(target)
            .ok()
            .map(|r| r.revision)
            .or_else(|| {
                state
                    .projects
                    .iter()
                    .find(|p| p.id == target)
                    .map(|p| p.revision)
            })
    });
    engine.execute(
        method,
        Command {
            command_id: id(),
            target: target.map(str::to_owned),
            expected_revision: revision,
            payload,
        },
    )
}

fn drive(engine: &Engine, rounds: usize) {
    for _ in 0..rounds {
        control_fixture::evaluate(engine).unwrap();
        for row in engine.pending_workflow_intents().unwrap() {
            let method = row.data["method"].as_str().unwrap();
            let c: Command = serde_json::from_value(row.data["command"].clone()).unwrap();
            let fingerprint = devdesk_core::command_fingerprint(method, &c);
            let result = if method == "workflow.tool.execute" {
                let prepared = engine.prepare_configured_platform(&c).unwrap().unwrap();
                engine.enqueue_prepared_platform_tool(&c, prepared.request(), &prepared)
            } else {
                workflow_intents::execute(engine, method, c, &fingerprint)
            };
            engine.observe_workflow_intent(&row, &result).unwrap();
            result.unwrap();
        }
        engine.drive_platform_tools().unwrap();
    }
}

#[test]
fn a_workflow_step_runs_a_tool_of_a_signed_external_extension() {
    let temp = tempfile::tempdir().unwrap();
    let (bundle, key) = signed_bundle(temp.path());

    // The extension is installed after review; no Host or core code names it.
    let review = review_external_extension(&bundle, std::slice::from_ref(&key)).unwrap();
    assert_eq!(review["signature"]["status"], "trusted");
    let approved = review["review_digest"].as_str().unwrap().to_owned();
    register_external_extension(&bundle, std::slice::from_ref(&key), Some(&approved), true)
        .unwrap();

    // Its manifest published the tool record packages and Agents use.
    let record = registered_extension_bundles()
        .into_iter()
        .flat_map(|bundle| bundle.entries)
        .find(|record| record.definition_id == "acme-notes-tool-summarize")
        .expect("the manifest's tool record is published with the extension");
    assert_eq!(record.data["qualified_name"], "acme.notes.summarize");
    assert_eq!(
        devdesk_core::extensions::group_of_handler("acme.notes.summarize")
            .unwrap()
            .reference(),
        "acme.notes/1"
    );

    let dir = temp.path().join("host");
    let engine = engine(&dir);
    let tool = command(
        &engine,
        "tool.create",
        None,
        json!({"name":record.name,"data":record.data}),
    )
    .unwrap();
    let document = json!({"schema_version":6,"stages":[{"key":"work","name":"Notes"}],"steps":[{
        "key":"summarize","name":"Summarize","stage":"work",
        "executor":{"type":"tool","tool_ref":tool["id"],"arguments":{
            "text":{"type":"constant","value":"ship the migration after review"}}},
        "outputs":{"summary":{"delivery_ref":"fixture-delivery-object:1"}}}]});
    let draft = command(
        &engine,
        "workflow.create",
        None,
        json!({"name":"Notes","document":document}),
    )
    .unwrap();
    let workflow = command(&engine, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let project = command(
        &engine,
        "project.create",
        None,
        json!({"title":"Notes project"}),
    )
    .unwrap();
    let run = command(
        &engine,
        "workflow.start",
        project["id"].as_str(),
        json!({"workflow_ref":workflow["id"],"role_agent_bindings":{},"orchestration":{"mode":"manual"}}),
    )
    .unwrap();
    drive(&engine, 6);

    let state = engine.store.snapshot().unwrap();
    let instance = state.configuration(run["id"].as_str().unwrap()).unwrap();
    assert_eq!(instance.data["status"], "completed", "{}", instance.data);
    let call = state
        .governance
        .iter()
        .find(|r| r.r#type == "platform_call")
        .expect("the engine journals the call");
    assert_eq!(
        call.data["request"]["definition"]["qualified_name"],
        "acme.notes.summarize"
    );
    let receipt = call.data["receipt"].to_string();
    assert!(
        receipt.contains("SHIP THE MIGRATION AFTER REVIEW"),
        "{receipt}"
    );
    assert!(receipt.contains("\"words\":5"), "{receipt}");

    // Withdrawing the extension withdraws its tool records with it.
    shutdown_external_extensions();
    assert!(
        registered_extension_bundles()
            .into_iter()
            .flat_map(|bundle| bundle.entries)
            .all(|record| record.definition_id != "acme-notes-tool-summarize")
    );
}
