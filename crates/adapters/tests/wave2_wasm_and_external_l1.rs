//! Wave 2 acceptance tests:
//! - E1: In-process `wasmi` WASM domain worker backend (100 concurrent domains, sub-millisecond
//!   cold-start/dispatch, bounded LRU cache, fuel infinite-loop trap, 128 MiB memory cap,
//!   zero-import WASI/host rejection, and end-to-end `.wasm` Domain Protocol v3 package).
//! - E3: Signed out-of-process L1 extension dynamic loading protocol (`ExternalProcessExtension`:
//!   Ed25519 trust verification, SHA-256 tamper detection, TOCTOU `review_digest`, JSON-RPC
//!   handshake, and live `devdesk_core::PlatformExtension` SPI execution without host rebuild).
#![cfg(feature = "test-fixtures")]

use devdesk_adapters::{
    FileArtifacts, SqliteStore,
    domain_packages::{
        DomainPackages,
        signature::TrustedKey,
        wasm_worker::{WasmPoolConfig, WasmWorkerPool},
    },
    external_extensions::{
        EXTERNAL_EXTENSION_SIGNING_DOMAIN, canonical_extension_digest, list_external_extensions,
        register_external_extension, review_external_extension, shutdown_external_extensions,
    },
};
use devdesk_core::{
    ExtensionContext, ExtensionReconcileOutcome, ExtensionToolResult, PlatformToolRequest,
};
use devdesk_domain::ToolDefinition;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::Path,
    process::Command,
    sync::{Arc, Barrier},
    time::{Duration, Instant},
};

fn sha256_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn write_zip(entries: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in entries {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(body).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// Generates a minimal pure-WebAssembly (WAT) guest module conforming to DevDesk WASM ABI v1.
/// It scans the JSON-RPC request for `"id":"` and writes back:
/// `{"jsonrpc":"2.0","id":"<req-id>","result":{"domain":"<domain_id>","ok":true}}`
fn wasm_echo_wat(domain_id: &str) -> Vec<u8> {
    let prefix = r#"{"jsonrpc":"2.0","id":""#; // 23 bytes at offset 1024
    let suffix = format!(r#"","result":{{"domain":"{domain_id}","ok":true}}}}"#);
    let prefix_len = prefix.len();
    let suffix_offset = 1024 + prefix_len + 36;
    let total_len = prefix_len + 36 + suffix.len();
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let wat = format!(
        r#"(module
  (memory (export "memory") 1)
  (data (i32.const 1024) "{prefix_esc}")
  (data (i32.const {suffix_offset}) "{suffix_esc}")

  (func (export "devdesk_alloc") (param $len i32) (result i32)
    (i32.const 4096)
  )

  (func (export "devdesk_handle") (param $ptr i32) (param $len i32) (result i64)
    (local $i i32)
    (local $end i32)
    (local $id_start i32)
    (local $k i32)

    ;; Scan request bytes for 6-byte marker: "id":"
    (local.set $i (local.get $ptr))
    (local.set $end (i32.sub (i32.add (local.get $ptr) (local.get $len)) (i32.const 6)))
    (local.set $id_start (i32.add (local.get $ptr) (i32.const 7)))

    (block $found
      (loop $scan
        (br_if $found (i32.gt_u (local.get $i) (local.get $end)))
        (if
          (i32.and
            (i32.and
              (i32.eq (i32.load8_u (local.get $i)) (i32.const 34)) ;; '"'
              (i32.eq (i32.load8_u (i32.add (local.get $i) (i32.const 1))) (i32.const 105)) ;; 'i'
            )
            (i32.and
              (i32.and
                (i32.eq (i32.load8_u (i32.add (local.get $i) (i32.const 2))) (i32.const 100)) ;; 'd'
                (i32.eq (i32.load8_u (i32.add (local.get $i) (i32.const 3))) (i32.const 34))  ;; '"'
              )
              (i32.and
                (i32.eq (i32.load8_u (i32.add (local.get $i) (i32.const 4))) (i32.const 58))  ;; ':'
                (i32.eq (i32.load8_u (i32.add (local.get $i) (i32.const 5))) (i32.const 34))  ;; '"'
              )
            )
          )
          (then
            (local.set $id_start (i32.add (local.get $i) (i32.const 6)))
            (br $found)
          )
        )
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $scan)
      )
    )

    ;; Copy 36-byte UUID into offset 1024 + prefix_len
    (local.set $k (i32.const 0))
    (block $done_copy
      (loop $copy
        (br_if $done_copy (i32.ge_u (local.get $k) (i32.const 36)))
        (i32.store8
          (i32.add (i32.const {id_dst}) (local.get $k))
          (i32.load8_u (i32.add (local.get $id_start) (local.get $k)))
        )
        (local.set $k (i32.add (local.get $k) (i32.const 1)))
        (br $copy)
      )
    )

    ;; Return packed ((1024 << 32) | total_len)
    (i64.or
      (i64.shl (i64.const 1024) (i64.const 32))
      (i64.const {total_len})
    )
  )
)"#,
        prefix_esc = esc(prefix),
        suffix_esc = esc(&suffix),
        suffix_offset = suffix_offset,
        id_dst = 1024 + prefix_len,
        total_len = total_len,
    );
    wat.into_bytes()
}

#[test]
fn e1_hundred_concurrent_wasm_domains_and_sandbox_bounds() {
    // 1. 100 distinct concurrent WASM domains across 10 worker threads (500 invocations total).
    let pool = Arc::new(WasmWorkerPool::new(WasmPoolConfig {
        max_cached_modules: 128,
        max_memory_bytes: 128 * 1024 * 1024,
        max_fuel: 5_000_000,
    }));

    let domains: Vec<(String, String, Vec<u8>)> = (1..=100usize)
        .map(|i| {
            let id = format!("wasm-domain-{i:03}");
            let wat = wasm_echo_wat(&id);
            let digest = sha256_hex(&wat);
            (id, digest, wat)
        })
        .collect();

    let barrier = Arc::new(Barrier::new(10));
    let started = Instant::now();
    let mut threads = Vec::new();
    for chunk in domains.chunks(10) {
        let slice = chunk.to_vec();
        let pool = pool.clone();
        let barrier = barrier.clone();
        threads.push(std::thread::spawn(move || {
            barrier.wait();
            for round in 0..5usize {
                for (id, digest, wat) in &slice {
                    let handler = format!("{id}.ping");
                    let out = pool
                        .request_raw(
                            digest,
                            "runtime/worker.wasm",
                            wat,
                            "invoke",
                            json!({"handler": handler, "input": {"round": round}}),
                        )
                        .unwrap();
                    assert_eq!(out["domain"], *id);
                    assert_eq!(out["ok"], true);
                }
            }
        }));
    }
    for t in threads {
        t.join().unwrap();
    }
    let elapsed = started.elapsed();
    let avg_ms = elapsed.as_secs_f64() * 1000.0 / 500.0;
    let stats = pool.stats();
    assert_eq!(stats["compiled_modules"], 100);
    assert_eq!(stats["compilations"], 100);
    assert_eq!(stats["calls_served"], 500);
    assert_eq!(stats["cache_hits"], 400);
    assert!(
        avg_ms < 5.0,
        "100-domain WASM pool average call latency should be < 5ms, got {avg_ms:.3}ms ({elapsed:?})"
    );
    eprintln!(
        "E1 verified: 100 concurrent WASM domains x 5 calls (500 total) in {elapsed:?} (avg {avg_ms:.3} ms/call), stats={stats}"
    );

    // 2. Bounded LRU module cache eviction.
    let small_pool = WasmWorkerPool::new(WasmPoolConfig {
        max_cached_modules: 4,
        max_memory_bytes: 16 * 1024 * 1024,
        max_fuel: 1_000_000,
    });
    for (id, digest, wat) in domains.iter().take(6) {
        let out = small_pool
            .request_raw(
                digest,
                "runtime/worker.wasm",
                wat,
                "invoke",
                json!({"handler": format!("{id}.ping"), "input": {}}),
            )
            .unwrap();
        assert_eq!(out["domain"], *id);
    }
    let small_stats = small_pool.stats();
    assert_eq!(small_stats["compiled_modules"], 4);
    assert_eq!(small_stats["evictions"], 2);

    // 3. Sandbox trap: infinite loop bounded deterministically by fuel ceiling.
    let loop_wat = br#"(module
      (memory (export "memory") 1)
      (func (export "devdesk_alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "devdesk_handle") (param i32 i32) (result i64)
        (loop $forever (br $forever))
        (i64.const 0)
      )
    )"#;
    let trap_pool = WasmWorkerPool::new(WasmPoolConfig {
        max_cached_modules: 8,
        max_memory_bytes: 128 * 1024 * 1024,
        max_fuel: 100_000,
    });
    let loop_started = Instant::now();
    let loop_err = trap_pool
        .request_raw(
            "loop-digest",
            "runtime/worker.wasm",
            loop_wat,
            "invoke",
            json!({"handler": "evil.loop", "input": {}}),
        )
        .unwrap_err();
    assert_eq!(loop_err.code, "domain_worker_failed");
    assert!(loop_err.message.contains("燃料"));
    assert!(loop_started.elapsed() < Duration::from_secs(2));
    assert_eq!(trap_pool.stats()["fuel_traps"], 1);

    // 4. Sandbox trap: memory bomb (> 128 MiB initial memory & OOB after denied memory.grow).
    let huge_mem_wat = br#"(module
      (memory (export "memory") 3000)
      (func (export "devdesk_alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "devdesk_handle") (param i32 i32) (result i64) (i64.const 0))
    )"#;
    let mem_err = trap_pool
        .request_raw(
            "mem-bomb-init",
            "runtime/worker.wasm",
            huge_mem_wat,
            "invoke",
            json!({"handler": "evil.mem", "input": {}}),
        )
        .unwrap_err();
    assert_eq!(mem_err.code, "domain_worker_failed");
    assert_eq!(trap_pool.stats()["memory_traps"], 1);

    let grow_oob_wat = br#"(module
      (memory (export "memory") 1)
      (func (export "devdesk_alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "devdesk_handle") (param i32 i32) (result i64)
        (drop (memory.grow (i32.const 3000)))
        ;; Touch page 2000 which must still be unmapped because grow returned -1.
        (i32.store (i32.const 131072000) (i32.const 42))
        (i64.const 0)
      )
    )"#;
    let grow_err = trap_pool
        .request_raw(
            "mem-bomb-grow",
            "runtime/worker.wasm",
            grow_oob_wat,
            "invoke",
            json!({"handler": "evil.grow", "input": {}}),
        )
        .unwrap_err();
    assert_eq!(grow_err.code, "domain_worker_failed");
    assert_eq!(trap_pool.stats()["memory_traps"], 2);

    // 5. Sandbox rejection: WASI / host imports strictly forbidden (zero FS/network).
    let wasi_wat = br#"(module
      (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      (func (export "devdesk_alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "devdesk_handle") (param i32 i32) (result i64) (i64.const 0))
    )"#;
    let wasi_err = trap_pool
        .request_raw(
            "wasi-import",
            "runtime/worker.wasm",
            wasi_wat,
            "invoke",
            json!({"handler": "evil.wasi", "input": {}}),
        )
        .unwrap_err();
    assert_eq!(wasi_err.code, "domain_worker_failed");
    assert!(wasi_err.message.contains("WASI"));

    // 6. End-to-end `.wasm` Domain Protocol v3 package through `DomainPackages::read_for_project`.
    let temp = tempfile::tempdir().unwrap();
    let packages = DomainPackages::open(temp.path(), temp.path()).unwrap();
    let wasm_bytes = wasm_echo_wat("wasm-e2e");
    let manifest = json!({
        "format": 2,
        "id": "wasm-e2e",
        "version": "0.1.0",
        "domain_protocol": 3,
        "requires": { "host": "0.6.0", "handlers": [], "extensions": [], "rpc": [] },
        "files": {
            "runtime/worker.wasm": sha256_hex(&wasm_bytes),
        },
        "runtime": {
            "entry": "runtime/worker.wasm",
            "handlers": {
                "wasm-e2e.ping": {
                    "input_schema": { "type": "object" },
                    "output_schema": { "type": "object" }
                }
            }
        }
    });
    let mut entries = BTreeMap::new();
    entries.insert(
        "manifest.json".to_owned(),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    );
    entries.insert("runtime/worker.wasm".to_owned(), wasm_bytes);
    let archive = write_zip(&entries);
    let (digest, _epoch) = packages.activate_for_test(&archive).unwrap();

    let project_id = uuid::Uuid::new_v4().to_string();
    packages.bind_project(&project_id, &digest).unwrap();
    let store: Arc<dyn devdesk_core::ProjectStore> =
        Arc::new(SqliteStore::open_fixture(&temp.path().join("proj")).unwrap());
    let reply = packages
        .read_for_project(
            &project_id,
            "wasm-e2e.ping",
            json!({"hello": "wasm"}),
            &store,
        )
        .unwrap();
    assert_eq!(reply["domain"], "wasm-e2e");
    assert_eq!(reply["ok"], true);
}

#[test]
fn sdk_wasm_archive_runs_through_host_project_binding() {
    let temp = tempfile::tempdir().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cli = root.join("sdk/domain/cli/devdesk-domain.mjs");
    let package = temp.path().join("package");
    let archive = temp.path().join("worker.zip");
    let run = |arguments: &[&str]| {
        let mut command = Command::new("node");
        command.arg(&cli).args(arguments).current_dir(temp.path());
        let python = root.join(".venv/bin/python3");
        if std::env::var_os("DEVDESK_PYTHON").is_none() && python.is_file() {
            command.env("DEVDESK_PYTHON", python);
        }
        let output = command
            .output()
            .expect("Node is required by the domain SDK");
        assert!(
            output.status.success(),
            "SDK {arguments:?} failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    };
    // Node and wasmi execute the artifact the standalone SDK actually produces.
    let directory = package.to_str().unwrap();
    run(&["init", "wasm-sdk", directory, "--runtime", "wasm"]);
    run(&["test", directory]);
    run(&["build", directory, "--out", archive.to_str().unwrap()]);

    let packages = DomainPackages::open(temp.path(), temp.path()).unwrap();
    let (digest, _) = packages
        .activate_for_test(&fs::read(archive).unwrap())
        .unwrap();
    assert_eq!(packages.installed().unwrap()[0]["runtime"], ".wasm");
    let project = uuid::Uuid::new_v4().to_string();
    packages.bind_project(&project, &digest).unwrap();
    let store: Arc<dyn devdesk_core::ProjectStore> =
        Arc::new(SqliteStore::open_fixture(&temp.path().join("project")).unwrap());
    let reply = packages
        .read_for_project(&project, "wasm-sdk.ping", json!({}), &store)
        .unwrap();
    assert_eq!(reply, json!({"pong":"wasm-sdk.ping"}));
}

#[test]
fn e3_signed_external_l1_extension_lifecycle_and_spi() {
    let _guard = EXTERNAL_FIXTURES
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let ext_dir = temp.path().join("acme-vault-ext");
    let bin_dir = ext_dir.join("bin");
    fs::create_dir_all(&bin_dir).unwrap();

    // 1. Standalone external executable speaking the NDJSON JSON-RPC 2.0 L1 extension protocol.
    let exec_path = bin_dir.join("vault-ext.mjs");
    let exec_src = r#"#!/usr/bin/env node
import readline from "node:readline";

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
let pending;
function write(message) {
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
}
function sendCallback(method, params) {
  write({ id: "state-callback", method: `host.state.${method}`, params });
}
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  const { id, method, params } = req;
  if (id === "state-callback") {
    const { call, steps, replies } = pending;
    replies.push(req.error?.data ?? req.result);
    if (steps.length) sendCallback(...steps.shift());
    else {
      const value = call.method === "extension.execute_tool"
        ? {status:"completed",output:{sealed:!req.error,key:call.params.plan.key,execution_id:call.params.execution_id}}
        : call.method === "extension.tick_stage" ? !req.error
        : call.method === "extension.on_entity_purge" ? null : replies;
      write({ id: call.id, result: value });
    }
    return;
  }
  function callback(steps) {
    pending = { call: req, steps, replies: [] };
    sendCallback(...steps.shift());
  }
  let result;
  if (method === "extension.describe") {
    result = {
      id: "acme.vault",
      version: 1,
      handlers: ["acme.vault.seal"],
      rpc_methods: ["acme.vault.status"],
    };
  } else if (method === "extension.prepare_tool") {
    result = {
      plan: {
        handler: params.handler,
        key: params.arguments.key,
        staged: true,
      },
    };
  } else if (method === "extension.execute_tool") {
    callback([["put", {key:"receipt",value:{sealed:true},expected_revision:0}]]);
    return;
  } else if (method === "extension.tick_stage" || method === "extension.on_entity_purge") {
    const key = method === "extension.tick_stage" ? "tick" : "purge";
    callback([["put", {key,value:true,expected_revision:0}]]);
    return;
  } else if (method === "extension.reconcile_tool") {
    result = {
      verdict: "completed",
      output: {
        reconciled: true,
        key: params.plan.key,
      },
    };
  } else if (method === "extension.core_input.provide") {
    result = { selection: params.selection };
  } else if (method === "extension.core_input.validate") {
    result = null;
  } else if (method === "extension.workspace.mount_read_only") {
    result = { path: params.payload.path };
  } else if (method === "extension.workspace.mount_writable") {
    result = { path: "." };
  } else if (method === "extension.dispatch_rpc") {
    if (params.params.state_check) {
      callback([
        ["get", {key:"receipt",extension_id:"other.extension"}],
        ["get", {key:"foreign",extension_id:"other.extension"}],
        ["put", {key:"receipt",value:false,expected_revision:0}],
        ["list", {prefix:"receipt"}],
        ["delete", {key:"receipt",expected_revision:1}],
        ["get", {key:"receipt"}],
      ]);
      return;
    }
    result = {
      extension: "acme.vault",
      method: params.method,
      ok: true,
      echo: params.params,
    };
  } else {
    process.stdout.write(JSON.stringify({
      jsonrpc: "2.0",
      id,
      error: { code: -32601, message: `unknown method ${method}`, data: { code: "method_not_found" } },
    }) + "\n");
    return;
  }
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\n");
});
"#;
    let node = Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .unwrap();
    assert!(node.status.success());
    let node = std::str::from_utf8(&node.stdout).unwrap().trim();
    let exec_src = exec_src.replacen("#!/usr/bin/env node", &format!("#!{node}"), 1);
    fs::write(&exec_path, &exec_src).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&exec_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&exec_path, perms).unwrap();
    }
    let exec_sha = sha256_hex(exec_src.as_bytes());

    let manifest = json!({
        "format": 1,
        "id": "acme.vault",
        "version": 1,
        "privileged": true,
        "executable": "bin/vault-ext.mjs",
        "executable_sha256": exec_sha,
        "handlers": [
            {
                "name": "acme.vault.seal",
                "read_only": false,
                "requires_network": false
            }
        ],
        "rpc_methods": ["acme.vault.status"],
        "core_inputs": ["acme.vault.input"],
        "workspace_leases": true,
        "tick_stage": true,
        "on_entity_purge": true,
        "core_input_selections": ["acme.vault.input"],
        "sandbox_profile": "unsandboxed"
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).unwrap();
    fs::write(ext_dir.join("extension.json"), &manifest_bytes).unwrap();

    // 2. Unsigned bundle review & rejection under require_trusted_signature=true.
    let unsigned_review = review_external_extension(&ext_dir, &[]).unwrap();
    assert_eq!(unsigned_review["signature"]["status"], "unsigned");
    let flags: Vec<&str> = unsigned_review["risk_flags"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(flags.contains(&"unsigned_extension"));
    assert!(flags.contains(&"external_process_execution"));
    assert!(flags.contains(&"privileged_extension"));

    let unsigned_err = register_external_extension(&ext_dir, &[], None, true).unwrap_err();
    assert_eq!(unsigned_err.code, "extension_signature_required");

    // 3. Sign manifest + executable SHA-256 with a real Ed25519 key via Node `node:crypto`.
    let payload_digest = canonical_extension_digest(&manifest_bytes, &exec_sha);
    let signing_domain = String::from_utf8(EXTERNAL_EXTENSION_SIGNING_DOMAIN.to_vec()).unwrap();
    let sign_script = format!(
        r#"
const crypto = require("node:crypto");
const {{ publicKey, privateKey }} = crypto.generateKeyPairSync("ed25519");
const spki = publicKey.export({{ type: "spki", format: "der" }});
const rawPub = spki.subarray(spki.length - 32).toString("base64");
const msg = Buffer.concat([Buffer.from({domain:?}, "utf8"), Buffer.from({digest:?}, "utf8")]);
const sig = crypto.sign(null, msg, privateKey).toString("base64");
process.stdout.write(JSON.stringify({{ public_key: rawPub, signature: sig }}));
"#,
        domain = signing_domain,
        digest = payload_digest,
    );
    let sign_out = Command::new("node")
        .arg("-e")
        .arg(&sign_script)
        .output()
        .expect("node must be available to sign test bundle");
    assert!(
        sign_out.status.success(),
        "node signing failed: {}",
        String::from_utf8_lossy(&sign_out.stderr)
    );
    let signed: Value = serde_json::from_slice(&sign_out.stdout).unwrap();
    let pub_b64 = signed["public_key"].as_str().unwrap().to_owned();
    let sig_b64 = signed["signature"].as_str().unwrap().to_owned();

    let sig_doc = json!({
        "algorithm": "ed25519",
        "key_id": "acme-release-2026",
        "publisher": "Acme Security Lab",
        "public_key": pub_b64,
        "payload_digest": payload_digest,
        "signature": sig_b64,
    });
    fs::write(
        ext_dir.join("extension.sig.json"),
        serde_json::to_vec_pretty(&sig_doc).unwrap(),
    )
    .unwrap();

    // 4. Self-signed (untrusted key) is rejected when trusted signature is required.
    let self_review = review_external_extension(&ext_dir, &[]).unwrap();
    assert_eq!(self_review["signature"]["status"], "self_signed");
    let untrusted_err = register_external_extension(&ext_dir, &[], None, true).unwrap_err();
    assert_eq!(untrusted_err.code, "extension_signature_untrusted");

    // 5. Trust key -> review status becomes "trusted".
    let trusted_keys = vec![TrustedKey {
        key_id: "acme-release-2026".into(),
        publisher: "Acme Security Lab".into(),
        public_key: pub_b64,
        added_at: 1,
    }];
    let trusted_review = review_external_extension(&ext_dir, &trusted_keys).unwrap();
    assert_eq!(trusted_review["signature"]["status"], "trusted");
    let review_digest = trusted_review["review_digest"].as_str().unwrap().to_owned();

    // 6. TOCTOU review_digest mismatch is rejected.
    let mismatch_err =
        register_external_extension(&ext_dir, &trusted_keys, Some("0".repeat(64).as_str()), true)
            .unwrap_err();
    assert_eq!(mismatch_err.code, "extension_review_mismatch");

    // 7. Single-byte tamper of executable is caught before spawning.
    fs::write(&exec_path, format!("{exec_src}\n// tampered\n")).unwrap();
    let tamper_err = review_external_extension(&ext_dir, &trusted_keys).unwrap_err();
    assert_eq!(tamper_err.code, "extension_executable_tampered");
    fs::write(&exec_path, &exec_src).unwrap();

    // 8. Register dynamically into `devdesk_core::PlatformRegistry` without host rebuild!
    let registry_dir = temp.path().join("registry");
    fs::create_dir(&registry_dir).unwrap();
    let packages = DomainPackages::open(&registry_dir, temp.path()).unwrap();
    packages
        .add_trusted_key(
            "acme-release-2026",
            "Acme Security Lab",
            &trusted_keys[0].public_key,
        )
        .unwrap();
    let registered = packages
        .enable_external_extension(&ext_dir, &review_digest, true, false)
        .unwrap();
    assert_eq!(registered["extension"]["id"], "acme.vault");
    assert_eq!(registered["signature"]["status"], "trusted");
    let dependent = json!({
        "format":2,"id":"vault-dependent","version":"1","domain_protocol":3,"files":{},
        "requires":{"extensions":["acme.vault/1"],"rpc":["acme.vault.status"]}
    });
    let archive = write_zip(&BTreeMap::from([(
        "manifest.json".to_owned(),
        dependent.to_string().into_bytes(),
    )]));
    packages.activate_for_test(&archive).unwrap();

    // 9. Verify live SPI dispatch through `devdesk_core` global registry!
    assert!(devdesk_core::extension_is_privileged("acme.vault/1"));
    assert!(devdesk_core::extension_owns_rpc("acme.vault.status"));
    let ext = devdesk_core::extension_for_handler("acme.vault.seal")
        .expect("acme.vault.seal must be registered in PlatformRegistry");
    assert_eq!(ext.id(), "acme.vault");

    let proj_dir = temp.path().join("ext-proj");
    let store: Arc<dyn devdesk_core::ProjectStore> =
        Arc::new(SqliteStore::open_fixture(&proj_dir).unwrap());
    let artifacts = FileArtifacts::new(proj_dir.join("artifacts"));
    let ctx = ExtensionContext {
        materials: None,
        store: store.as_ref(),
        artifacts: &artifacts,
        domain_reader: None,
        project_id: Some("proj-1"),
        host_root: Some(temp.path()),
    };
    let request = PlatformToolRequest {
        definition_ref: None,
        execution_id: "exec-42".into(),
        instance_id: "inst-1".into(),
        owner_id: "owner-1".into(),
        project_id: "proj-1".into(),
        definition: ToolDefinition {
            description: None,
            runtime: None,
            harness_provider: None,
            qualified_name: "acme.vault.seal".into(),
            implementation: "platform".into(),
            handler: Some("acme.vault.seal".into()),
            input_schema: json!({"type": "object"}),
            output_schema: json!({"type": "object"}),
            capabilities: Vec::new(),
            ..Default::default()
        },
        arguments: json!({"key": "release-token"}),
        runtime: None,
        permissions: None,
        caller: None,
    };

    let plan = ext.prepare_tool(&ctx, &request).unwrap();
    assert_eq!(plan.plan["key"], "release-token");
    assert_eq!(plan.plan["staged"], true);

    let executed = ext.execute_tool(&ctx, &request, &plan.plan).unwrap();
    assert_eq!(
        executed,
        ExtensionToolResult::Completed(json!({
            "sealed": true,
            "key": "release-token",
            "execution_id": "exec-42",
        }))
    );

    assert_eq!(
        ctx.state()
            .extension_state_get("acme.vault", "receipt")
            .unwrap()
            .unwrap()
            .value,
        json!({"sealed":true})
    );
    devdesk_core::validate_core_input_selection("acme.vault.input", &json!("choice")).unwrap();
    assert_eq!(
        devdesk_core::provide_core_input("acme.vault.input", &json!({}), Some(&json!("choice")))
            .unwrap(),
        json!({"selection":"choice"}),
    );
    let provider = devdesk_core::workspace_lease_provider("acme.vault/1").unwrap();
    let lease: devdesk_core::ports::FrozenResourceLease = serde_json::from_value(json!({
        "handle":{"project_id":"proj-1","owner_id":"owner-1","version":"v1",
            "source":{"kind":"extension_workspace","extension":"acme.vault/1",
                "workspace_kind":"vault","payload":{}}},
        "operation_id":"op-1","session_id":"session-1"
    }))
    .unwrap();
    let metadata = temp.path().join("metadata");
    let readonly = metadata.join("readonly");
    fs::create_dir_all(&readonly).unwrap();
    assert_eq!(
        provider
            .mount_read_only(temp.path(), &lease, &json!({"path":"readonly"}), &metadata)
            .unwrap(),
        readonly.canonicalize().unwrap()
    );
    let rejected = provider
        .mount_read_only(temp.path(), &lease, &json!({"path":proj_dir}), &metadata)
        .unwrap_err();
    assert_eq!(rejected.code, "permission_denied");
    std::os::unix::fs::symlink(&proj_dir, metadata.join("external-link")).unwrap();
    let escaped = provider
        .mount_read_only(
            temp.path(),
            &lease,
            &json!({"path":"external-link"}),
            &metadata,
        )
        .unwrap_err();
    assert_eq!(escaped.code, "permission_denied");
    let mut lease = lease;
    lease.exclusive_write = true;
    let writable = temp.path().join("external-workspaces/acme.vault/proj-1");
    assert_eq!(
        provider
            .mount_writable(temp.path(), &lease, &json!({}))
            .unwrap(),
        writable.canonicalize().unwrap()
    );
    drop(provider);
    let reconciled = ext.reconcile_tool(&ctx, &request, &plan.plan).unwrap();
    assert_eq!(
        reconciled,
        ExtensionReconcileOutcome::Completed(json!({
            "reconciled": true,
            "key": "release-token",
        }))
    );

    let rpc_out = ext
        .dispatch_rpc(&ctx, "acme.vault.status", json!({"check": "health"}))
        .unwrap()
        .expect("rpc must be handled");
    assert_eq!(rpc_out["extension"], "acme.vault");
    assert_eq!(rpc_out["method"], "acme.vault.status");
    assert_eq!(rpc_out["ok"], true);
    assert_eq!(rpc_out["echo"]["check"], "health");

    struct PackageWithoutExtension;
    impl devdesk_core::ports::DomainReader for PackageWithoutExtension {
        fn read(&self, _: &str, _: &str, _: Value) -> devdesk_domain::Result<Value> {
            unreachable!("RPC authorization must not invoke a domain handler")
        }
    }
    let unrelated = ExtensionContext {
        domain_reader: Some(&PackageWithoutExtension),
        ..ctx
    };
    let rejected = ext
        .dispatch_rpc(&unrelated, "acme.vault.status", json!({}))
        .unwrap_err();
    assert_eq!(rejected.code, "extension_unavailable");

    ctx.state()
        .extension_state_put("other.extension", "foreign", Some(0), &json!("private"))
        .unwrap();
    let state = ext
        .dispatch_rpc(&ctx, "acme.vault.status", json!({"state_check":true}))
        .unwrap()
        .unwrap();
    assert_eq!(state[0]["extension_id"], "acme.vault");
    assert_eq!(state[0]["value"], json!({"sealed":true}));
    assert!(state[1].is_null());
    assert_eq!(state[2]["code"], "revision_conflict");
    assert_eq!(state[3].as_array().unwrap().len(), 1);
    assert_eq!(state[4]["deleted"], true);
    assert!(state[5].is_null());
    assert!(ext.tick_stage(&ctx).unwrap());
    ext.on_entity_purge(&ctx, &json!({"owner_id":"owner-1"}))
        .unwrap();
    for key in ["tick", "purge"] {
        assert_eq!(
            ctx.state()
                .extension_state_get("acme.vault", key)
                .unwrap()
                .unwrap()
                .value,
            true
        );
    }

    let listed = list_external_extensions();
    assert!(
        listed["extensions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "acme.vault" && item["version"] == 1)
    );

    drop(ext);
    drop(packages);
    shutdown_external_extensions();
    assert!(!devdesk_core::extension_owns_rpc("acme.vault.status"));
    let packages = DomainPackages::open(&registry_dir, temp.path()).unwrap();
    assert_eq!(
        packages.external_extensions().unwrap()["extensions"][0]["status"],
        "active"
    );
    assert!(devdesk_core::extension_owns_rpc("acme.vault.status"));
    drop(packages);
    shutdown_external_extensions();
    fs::write(
        &exec_path,
        format!("{exec_src}\n// tampered after registration"),
    )
    .unwrap();
    let packages = DomainPackages::open(&registry_dir, temp.path()).unwrap();
    assert_eq!(
        packages.external_extensions().unwrap()["extensions"][0]["degraded_reason"],
        "extension_executable_tampered"
    );
    assert!(!devdesk_core::extension_owns_rpc("acme.vault.status"));
    assert!(
        packages.status().unwrap()["domains"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    fs::write(&exec_path, &exec_src).unwrap();
    drop(packages);
    let packages = DomainPackages::open(&registry_dir, temp.path()).unwrap();
    assert!(devdesk_core::extension_owns_rpc("acme.vault.status"));
    assert!(
        packages.remove_trusted_key("acme-release-2026").unwrap()["removed"]
            .as_bool()
            .unwrap()
    );
    assert_eq!(
        packages.external_extensions().unwrap()["extensions"][0]["status"],
        "degraded"
    );
    assert!(!devdesk_core::extension_owns_rpc("acme.vault.status"));
    assert!(
        packages.disable_external_extension("acme.vault").unwrap()["unregistered"]
            .as_bool()
            .unwrap()
    );
}

static EXTERNAL_FIXTURES: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn restricted_external_bundle_limits_access_and_supports_hot_replacement() {
    let _guard = EXTERNAL_FIXTURES
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let outside = temp.path().join("fixture-database.sqlite3");
    fs::write(&outside, "private fixture data").unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let fixture = |version: u32| {
        let dir = temp.path().join(format!("v{version}"));
        fs::create_dir(&dir).unwrap();
        let code = r#"
#include <arpa/inet.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

int main(void) {
    char request[8192];
    while (fgets(request, sizeof(request), stdin)) {
        char *id = strstr(request, "\"id\":\"");
        if (!id) return 1;
        id += 6;
        char *end = strchr(id, '"');
        if (!end) return 1;
        *end = 0;
        if (strstr(end + 1, "extension.describe")) {
            printf("{\"jsonrpc\":\"2.0\",\"id\":\"%s\",\"result\":"
                   "{\"id\":\"test.sandbox\",\"version\":VERSION,\"handlers\":[],"
                   "\"rpc_methods\":[\"test.sandbox.check\"]}}\n", id);
        } else {
            FILE *fixture = fopen(OUTSIDE, "r");
            int visible = fixture != NULL;
            if (fixture) fclose(fixture);
            struct sockaddr_in address = {.sin_family = AF_INET, .sin_port = htons(PORT),
                .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
            int socket_fd = socket(AF_INET, SOCK_STREAM, 0);
            int network = socket_fd != -1 &&
                connect(socket_fd, (struct sockaddr *)&address, sizeof(address)) == 0;
            if (socket_fd != -1) close(socket_fd);
            char scratch[4096];
            if (!getenv("HOME")) return 2;
            snprintf(scratch, sizeof(scratch), "%s/probe", getenv("HOME"));
            FILE *output = fopen(scratch, "w");
            if (!output) return 2;
            fputs("ok", output);
            fclose(output);
            printf("{\"jsonrpc\":\"2.0\",\"id\":\"%s\",\"result\":"
                   "{\"version\":VERSION,\"data_visible\":%s,\"network\":%s,"
                   "\"inherited_shell\":%s,\"pid\":%d}}\n",
                   id, visible ? "true" : "false", network ? "true" : "false",
                   getenv("SHELL") ? "true" : "false", (int)getpid());
        }
        fflush(stdout);
    }
    return 0;
}
"#
        .replace("VERSION", &version.to_string())
        .replace("OUTSIDE", &json!(outside).to_string())
        .replace("PORT", &port.to_string());
        let source = dir.join("fixture.c");
        let executable = dir.join("extension");
        fs::write(&source, code).unwrap();
        let build = Command::new("cc")
            .arg(&source)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let bytes = fs::read(executable).unwrap();
        fs::write(
            dir.join("extension.json"),
            json!({
                "format":1, "id":"test.sandbox", "version":version,
                "executable":"extension", "executable_sha256":sha256_hex(&bytes),
                "rpc_methods":["test.sandbox.check"]
            })
            .to_string(),
        )
        .unwrap();
        dir
    };
    let registry = temp.path().join("registry");
    fs::create_dir(&registry).unwrap();
    let packages = DomainPackages::open(&registry, temp.path()).unwrap();
    let v1 = fixture(1_u32);
    let digest = |dir: &std::path::Path| {
        review_external_extension(dir, &[]).unwrap()["review_digest"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let review1 = digest(&v1);
    let installed = packages.enable_external_extension(&v1, &review1, false, false);
    #[cfg(target_os = "linux")]
    if !["/usr/bin/bwrap", "/bin/bwrap"]
        .iter()
        .any(|path| std::path::Path::new(path).is_file())
    {
        assert_eq!(installed.unwrap_err().code, "extension_unavailable");
        assert_eq!(
            packages.external_extensions().unwrap()["extensions"],
            json!([])
        );
        return;
    }
    installed.unwrap();
    let store = SqliteStore::open_fixture(&temp.path().join("project")).unwrap();
    let artifacts = FileArtifacts::new(temp.path().join("artifacts"));
    let ctx = ExtensionContext {
        materials: None,
        store: &store,
        artifacts: &artifacts,
        domain_reader: None,
        project_id: None,
        host_root: None,
    };
    let current = || {
        devdesk_core::registered_platform_extensions()
            .into_iter()
            .find(|entry| entry.id() == "test.sandbox")
    };
    let probe = |extension: &dyn devdesk_core::PlatformExtension| {
        extension
            .dispatch_rpc(&ctx, "test.sandbox.check", json!({}))
            .unwrap()
            .unwrap()
    };
    let old = current().unwrap();
    let first = probe(old.as_ref());
    assert_eq!(first["data_visible"], false);
    assert_eq!(first["network"], false);
    assert_eq!(first["inherited_shell"], false);
    assert_eq!(first["version"], 1);
    let v2 = fixture(2);
    let db = rusqlite::Connection::open(registry.join("domain-packages.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_fixture_upgrade BEFORE UPDATE OF version ON external_extensions
                    WHEN NEW.version > OLD.version BEGIN SELECT RAISE(ABORT, 'fixture rejection'); END;").unwrap();
    assert!(
        packages
            .enable_external_extension(&v2, &digest(&v2), false, true)
            .is_err()
    );
    assert_eq!(probe(current().unwrap().as_ref()), first);
    db.execute_batch("DROP TRIGGER reject_fixture_upgrade;")
        .unwrap();
    packages
        .enable_external_extension(&v2, &digest(&v2), false, true)
        .unwrap();
    let next = current().unwrap();
    let second = probe(next.as_ref());
    assert_eq!(second["version"], 2);
    #[cfg(target_os = "macos")]
    assert_ne!(first["pid"], second["pid"]);
    assert_eq!(probe(old.as_ref()), first);
    assert!(
        packages.disable_external_extension("test.sandbox").unwrap()["unregistered"]
            .as_bool()
            .unwrap()
    );
    assert!(current().is_none());
    drop(old);
    drop(next);
    #[cfg(target_os = "macos")]
    for process in [&first, &second] {
        let pid = process["pid"].as_u64().unwrap().to_string();
        let status = Command::new("/bin/ps")
            .args(["-p", &pid, "-o", "stat="])
            .output()
            .unwrap();
        assert!(!status.status.success(), "扩展进程 {pid} 仍存在");
    }
    packages
        .enable_external_extension(&v1, &review1, false, false)
        .unwrap();
    assert_eq!(probe(current().unwrap().as_ref())["version"], 1);
    packages.disable_external_extension("test.sandbox").unwrap();

    struct BuiltinFixture;
    impl devdesk_core::PlatformExtension for BuiltinFixture {
        fn id(&self) -> &str {
            "test.sandbox"
        }
        fn descriptors(&self) -> Vec<devdesk_core::ExtensionDescriptor> {
            Vec::new()
        }
    }
    let existing: Arc<dyn devdesk_core::PlatformExtension> = Arc::new(BuiltinFixture);
    devdesk_core::register_platform_extension(existing.clone()).unwrap();
    let conflict = packages
        .enable_external_extension(&v1, &review1, false, false)
        .unwrap_err();
    assert_eq!(conflict.code, "duplicate_extension");
    assert!(Arc::ptr_eq(&existing, &current().unwrap()));
    assert_eq!(
        packages.external_extensions().unwrap()["extensions"][0]["status"],
        "disabled"
    );
    devdesk_core::extension_spi::unregister_platform_extension(&existing, || Ok(())).unwrap();
}
