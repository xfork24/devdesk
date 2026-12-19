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
use std::{fs, path::Path, process::Command as Process, sync::Arc, sync::Mutex};

/// The extension registry is process-wide and one test shuts every external extension down.
static EXTERNAL: Mutex<()> = Mutex::new(());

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

/// A bundle signed with a fresh Ed25519 key. `manifest` adds fields to the base manifest and
/// `files` are extra bundle files, pinned by digest in the signed manifest.
fn signed_bundle(
    root: &Path,
    dir_name: &str,
    id: &str,
    source: &str,
    manifest: Value,
    files: &[(&str, &str)],
) -> (
    std::path::PathBuf,
    devdesk_adapters::domain_packages::signature::TrustedKey,
) {
    let dir = root.join(dir_name);
    fs::create_dir_all(dir.join("bin")).unwrap();
    let node = Process::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .unwrap();
    let node = String::from_utf8(node.stdout).unwrap().trim().to_owned();
    let source = source.replacen("#!NODE", &format!("#!{node}"), 1);
    let exec = dir.join("bin/main.mjs");
    fs::write(&exec, &source).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exec, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut pinned = serde_json::Map::new();
    for (relative, body) in files {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, body).unwrap();
        pinned.insert((*relative).into(), json!(sha256(body.as_bytes())));
    }
    let mut manifest = manifest;
    manifest["format"] = json!(1);
    manifest["id"] = json!(id);
    manifest["version"] = json!(1);
    manifest["privileged"] = json!(false);
    manifest["executable"] = json!("bin/main.mjs");
    manifest["executable_sha256"] = json!(sha256(source.as_bytes()));
    manifest["sandbox_profile"] = json!("unsandboxed");
    if !pinned.is_empty() {
        manifest["files"] = Value::Object(pinned);
    }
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
        json!({"algorithm":"ed25519","key_id":id,"publisher":"Acme",
            "public_key":signed["public_key"],"payload_digest":digest,
            "signature":signed["signature"]})
        .to_string(),
    )
    .unwrap();
    let key = devdesk_adapters::domain_packages::signature::TrustedKey {
        key_id: id.into(),
        publisher: "Acme".into(),
        public_key: signed["public_key"].as_str().unwrap().to_owned(),
        added_at: 1,
    };
    (dir, key)
}

fn install(dir: &Path, key: &devdesk_adapters::domain_packages::signature::TrustedKey) {
    let review = review_external_extension(dir, std::slice::from_ref(key)).unwrap();
    assert_eq!(review["signature"]["status"], "trusted");
    let approved = review["review_digest"].as_str().unwrap().to_owned();
    register_external_extension(dir, std::slice::from_ref(key), Some(&approved), true).unwrap();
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
        Ok(extension.starts_with("acme."))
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
    let _serial = EXTERNAL.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let (bundle, key) = signed_bundle(
        temp.path(),
        "acme-notes",
        "acme.notes",
        SOURCE,
        json!({
            "handlers":[{"name":"acme.notes.summarize"}],
            "tools":[{
                "identity":"acme-notes-tool-summarize","revision":1,"name":"Summarize note",
                "handler":"acme.notes.summarize",
                "input_schema":{"type":"object","required":["text"],
                    "properties":{"text":{"type":"string"}},"additionalProperties":false}
            }]
        }),
        &[],
    );

    // The extension is installed after review; no Host or core code names it.
    install(&bundle, &key);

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

const DOCS: &str = r#"#!NODE
import readline from "node:readline";
import crypto from "node:crypto";
import { label } from "./lib/words.mjs";
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
const waiting = new Map();
let counter = 0;
const host = (method, params) => new Promise((resolve) => {
  const id = `h${++counter}`;
  waiting.set(id, resolve);
  send({ id, method, params });
});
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
    send({ id, result: { id: "acme.docs", version: 1, handlers: ["acme.docs.digest", "acme.docs.slow", "acme.docs.copy"], rpc_methods: [] } });
  } else if (method === "extension.prepare_tool") {
    send({ id, result: { plan: {} } });
  } else if (method === "extension.execute_tool" && params.handler === "acme.docs.slow") {
    await new Promise((resolve) => setTimeout(resolve, 5000));
    send({ id, result: { status: "completed", output: {} } });
  } else if (method === "extension.execute_tool" && params.handler === "acme.docs.copy") {
    const ref = params.arguments.material;
    const source = [];
    for (let offset = 0;;) {
      const reply = await host("host.material.read", { material_id: ref.material_id, sha256: ref.sha256, offset });
      const bytes = Buffer.from(reply.result.content_base64, "base64");
      source.push(bytes);
      offset += bytes.length;
      if (reply.result.eof) break;
    }
    const inverted = Buffer.from(Buffer.concat(source).map((b) => 255 - b));
    const step = 1024 * 1024;
    let sealed;
    for (let offset = 0; offset < inverted.length; offset += step) {
      const chunk = inverted.subarray(offset, offset + step);
      const reply = await host("host.material.put", {
        upload_id: "copy", name: "inverted.bin", purpose: "result", offset,
        content_base64: chunk.toString("base64"), last: offset + step >= inverted.length,
      });
      if (reply.error) { send({ id, result: { status: "failed", code: reply.error.data.code, message: reply.error.message } }); return; }
      sealed = reply.result.material ?? sealed;
    }
    send({ id, result: { status: "completed", output: { material: sealed } } });
  } else if (method === "extension.execute_tool") {
    const ref = params.arguments.material;
    const attempt = await host("host.material.put", { upload_id: "x", name: "x.bin", purpose: "result", offset: 0, content_base64: "AA==", last: true });
    const hash = crypto.createHash("sha256");
    let offset = 0, chunks = 0, size = 0;
    for (;;) {
      const reply = await host("host.material.read", { material_id: ref.material_id, sha256: ref.sha256, offset });
      if (reply.error) { send({ id, result: { status: "failed", code: reply.error.data.code, message: reply.error.message } }); return; }
      const bytes = Buffer.from(reply.result.content_base64, "base64");
      hash.update(bytes);
      offset += bytes.length;
      chunks += 1;
      size = reply.result.size;
      if (reply.result.eof) break;
    }
    const other = await host("host.material.read", { material_id: "00000000-0000-4000-8000-000000000000", sha256: ref.sha256, offset: 0 });
    send({ id, result: { status: "completed", output: { sha256: hash.digest("hex"), size, chunks, label: label(), other: other.error?.data?.code, put: attempt.error?.data?.code } } });
  } else {
    send({ id, error: { code: -32601, message: `unknown method ${method}`, data: { code: "method_not_found" } } });
  }
});
"#;

fn tool_request(project: &str, handler: &str, arguments: Value) -> PlatformToolRequest {
    serde_json::from_value(json!({
        "execution_id":"exec-1","instance_id":"wf-1","project_id":project,"owner_id":"owner-1",
        "definition":{"qualified_name":handler,"implementation":"platform","handler":handler,
            "input_schema":{"type":"object"},"output_schema":{"type":"object"}},
        "arguments":arguments,"runtime":null,"permissions":null
    }))
    .unwrap()
}

#[test]
fn a_bundle_of_many_files_reads_materials_in_chunks_and_honours_handler_timeouts() {
    let _serial = EXTERNAL.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let (bundle, key) = signed_bundle(
        temp.path(),
        "acme-docs",
        "acme.docs",
        DOCS,
        json!({"handlers":[
            {"name":"acme.docs.digest"},
            {"name":"acme.docs.copy","writes_materials":true},
            {"name":"acme.docs.slow","timeout_secs":1}
        ]}),
        &[(
            "lib/words.mjs",
            "export const label = () => \"from-lib\";\n",
        )],
    );
    install(&bundle, &key);

    let engine = engine(&temp.path().join("host"));
    let project = command(&engine, "project.create", None, json!({"title":"Docs"})).unwrap();
    let project = project["id"].as_str().unwrap().to_owned();
    // 2.5 MiB, so the extension must read three chunks to see all of it.
    let content: Vec<u8> = (0..2_621_440u32).map(|i| (i % 251) as u8).collect();
    let material = engine
        .seal_material(&project, "scan.bin", "analysis", &content)
        .unwrap();
    let ext = extension_for_handler("acme.docs.digest").unwrap();
    let ctx = engine.extension_context(Some(&project));

    let request = tool_request(&project, "acme.docs.digest", json!({"material":material}));
    let plan = ext.prepare_tool(&ctx, &request).unwrap().plan;
    let ExtensionToolResult::Completed(output) = ext.execute_tool(&ctx, &request, &plan).unwrap()
    else {
        panic!("the digest completes in one call")
    };
    assert_eq!(output["sha256"], sha256(&content));
    assert_eq!(output["size"], content.len());
    assert_eq!(output["chunks"], 3);
    assert_eq!(
        output["label"], "from-lib",
        "a pinned extra file is staged next to the executable"
    );
    // A material the call's arguments do not name is refused, even in the same project.
    assert_eq!(output["other"], "permission_denied");

    // Writing is a separate, declared permission: the digest handler did not get it.
    assert_eq!(output["put"], "permission_denied");

    // A handler declared as a writer seals what it produced, in chunks, as a project material.
    let copy = tool_request(&project, "acme.docs.copy", json!({"material":material}));
    let copy_plan = ext.prepare_tool(&ctx, &copy).unwrap().plan;
    let ExtensionToolResult::Completed(done) = ext.execute_tool(&ctx, &copy, &copy_plan).unwrap()
    else {
        panic!("the copy completes in one call")
    };
    let produced: devdesk_domain::MaterialRef =
        serde_json::from_value(done["material"].clone()).unwrap();
    let expected: Vec<u8> = content.iter().map(|b| 255 - b).collect();
    assert_eq!(engine.read_material(&produced).unwrap(), expected);
    assert_eq!(
        (produced.name.as_str(), produced.purpose.as_str()),
        ("inverted.bin", "result")
    );
    // Retrying the same call seals the same bytes into the same material.
    let ExtensionToolResult::Completed(again) = ext.execute_tool(&ctx, &copy, &copy_plan).unwrap()
    else {
        panic!("the retry completes")
    };
    assert_eq!(
        again["material"]["material_id"],
        done["material"]["material_id"]
    );

    // A handler's own timeout applies, and the timed-out process is not reused.
    let slow = tool_request(&project, "acme.docs.slow", json!({}));
    let error = ext.execute_tool(&ctx, &slow, &json!({})).unwrap_err();
    assert_eq!(error.code, "extension_timeout");

    // The next launch re-checks every pinned file, so a changed one is never run.
    fs::write(
        bundle.join("lib/words.mjs"),
        "export const label = () => \"evil\";\n",
    )
    .unwrap();
    let error = ext.execute_tool(&ctx, &request, &plan).unwrap_err();
    assert_eq!(error.code, "extension_executable_tampered");
    shutdown_external_extensions();
}

/// Sleeps in the handler and reports when it ran and in which process, so the test can see
/// how many calls overlapped without relying on wall-clock bounds.
const NAP: &str = r#"#!NODE
import readline from "node:readline";
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
rl.on("line", async (line) => {
  if (!line.trim()) return;
  const { id, method, params } = JSON.parse(line);
  if (method === "extension.describe") {
    send({ id, result: { id: "acme.ID", version: 1, handlers: ["acme.ID.nap"], rpc_methods: [] } });
  } else if (method === "extension.prepare_tool") {
    send({ id, result: { plan: {} } });
  } else if (method === "extension.execute_tool") {
    const start = Date.now();
    await new Promise((resolve) => setTimeout(resolve, params.arguments.ms ?? 600));
    send({ id, result: { status: "completed", output: { pid: process.pid, start, end: Date.now() } } });
  } else {
    send({ id, error: { code: -32601, message: "unknown", data: { code: "method_not_found" } } });
  }
});
"#;

/// The most calls that were running at the same moment.
fn peak_overlap(outputs: &[Value]) -> usize {
    let mut edges: Vec<(i64, i32)> = outputs
        .iter()
        .flat_map(|o| {
            [
                (o["start"].as_i64().unwrap(), 1),
                (o["end"].as_i64().unwrap(), -1),
            ]
        })
        .collect();
    // An end at the same instant as a start is not an overlap.
    edges.sort();
    let (mut now, mut peak) = (0, 0);
    for (_, change) in edges {
        now += change;
        peak = peak.max(now);
    }
    peak as usize
}

fn call_in_parallel(
    extension: &str,
    project: &str,
    engine: &Engine,
    calls: usize,
    ms: u64,
) -> Vec<Value> {
    let ext = extension_for_handler(&format!("acme.{extension}.nap")).unwrap();
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..calls)
            .map(|_| {
                scope.spawn(|| {
                    let ctx = engine.extension_context(Some(project));
                    let request =
                        tool_request(project, &format!("acme.{extension}.nap"), json!({"ms": ms}));
                    match ext.execute_tool(&ctx, &request, &json!({})).unwrap() {
                        ExtensionToolResult::Completed(output) => output,
                        ExtensionToolResult::Pending => panic!("the nap completes in one call"),
                    }
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    })
}

#[test]
fn an_extension_serves_one_call_at_a_time_unless_its_manifest_declares_more() {
    let _serial = EXTERNAL.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    for (name, manifest) in [
        ("serial", json!({"handlers":[{"name":"acme.serial.nap"}]})),
        (
            "pool",
            json!({"handlers":[{"name":"acme.pool.nap"}],"concurrency":3}),
        ),
        (
            "tight",
            json!({"handlers":[{"name":"acme.tight.nap","timeout_secs":1}]}),
        ),
    ] {
        let (bundle, key) = signed_bundle(
            temp.path(),
            name,
            &format!("acme.{name}"),
            &NAP.replace("ID", name),
            manifest,
            &[],
        );
        install(&bundle, &key);
    }
    let engine = engine(&temp.path().join("host"));
    let project = command(&engine, "project.create", None, json!({"title":"Pool"})).unwrap();
    let project = project["id"].as_str().unwrap().to_owned();

    let serial = call_in_parallel("serial", &project, &engine, 3, 600);
    assert_eq!(peak_overlap(&serial), 1, "{serial:?}");
    assert_eq!(
        serial
            .iter()
            .map(|o| o["pid"].as_i64())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        1
    );

    let pool = call_in_parallel("pool", &project, &engine, 6, 2500);
    assert_eq!(peak_overlap(&pool), 3, "{pool:?}");
    assert_eq!(
        pool.iter()
            .map(|o| o["pid"].as_i64())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3,
        "calls run in at most the declared number of processes"
    );
    // A call that waited for the one process still has its whole time to run: each nap takes
    // 0.6 s of a 1 s limit, and the second call waits 0.6 s before it starts.
    let tight = call_in_parallel("tight", &project, &engine, 2, 600);
    assert_eq!(peak_overlap(&tight), 1, "{tight:?}");
    shutdown_external_extensions();
}
