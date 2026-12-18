use super::*;

fn stub_wasm_worker(handler: &str) -> Vec<u8> {
    let prefix = r#"{"jsonrpc":"2.0","id":""#;
    let suffix = format!(r#"","result":{{"api":2,"handlers":["{handler}"]}}}}"#);
    let prefix_len = prefix.len();
    let suffix_offset = 1024 + prefix_len + 36;
    let total_len = prefix_len + 36 + suffix.len();
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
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
    (local.set $i (local.get $ptr))
    (local.set $end (i32.sub (i32.add (local.get $ptr) (local.get $len)) (i32.const 6)))
    (local.set $id_start (i32.add (local.get $ptr) (i32.const 7)))
    (block $found
      (loop $scan
        (br_if $found (i32.gt_u (local.get $i) (local.get $end)))
        (if
          (i32.and
            (i32.and
              (i32.eq (i32.load8_u (local.get $i)) (i32.const 34))
              (i32.eq (i32.load8_u (i32.add (local.get $i) (i32.const 1))) (i32.const 105))
            )
            (i32.and
              (i32.and
                (i32.eq (i32.load8_u (i32.add (local.get $i) (i32.const 2))) (i32.const 100))
                (i32.eq (i32.load8_u (i32.add (local.get $i) (i32.const 3))) (i32.const 34))
              )
              (i32.and
                (i32.eq (i32.load8_u (i32.add (local.get $i) (i32.const 4))) (i32.const 58))
                (i32.eq (i32.load8_u (i32.add (local.get $i) (i32.const 5))) (i32.const 34))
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
    )
    .into_bytes()
}

pub(crate) fn test_archive(identity: &str, version: &str, service: Option<Value>) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;
    use std::io::Write;
    let spec_file = format!("specs/{identity}.check-v1.json");
    let delivery_file = format!("deliveries/{identity}.output-v1.json");
    let workflow_file = format!("workflows/{identity}.flow-v1.json");
    let spec_ref = format!("{identity}.check:1");
    let delivery_ref = format!("{identity}.output:1");
    let workflow_ref = format!("{identity}.flow:1");
    let spec = json!({
        "type": "spec",
        "identity": format!("{identity}.check"),
        "revision": 1,
        "scope": "global",
        "name": format!("{identity} spec"),
        "data": {
            "schema_version": 3,
            "body": "Check output.",
            "checks": [{"key": "ok", "name": "OK", "instructions": "Verify."}]
        }
    });
    let delivery = json!({
        "type": "delivery_type",
        "identity": format!("{identity}.output"),
        "revision": 1,
        "scope": "global",
        "name": format!("{identity} output"),
        "spec_refs": [spec_ref],
        "data": {
            "format": "json",
            "producer": {
                "kind": "platform",
                "tools": ["materials.capture"]
            },
            "content_schema": { "type": "object" }
        }
    });
    let workflow = json!({
        "type": "workflow",
        "identity": format!("{identity}.flow"),
        "revision": 1,
        "scope": "global",
        "name": format!("{identity} flow"),
        "data": {
            "schema_version": 6,
            "inputs": {},
            "stages": [{ "key": "run", "name": "Run" }],
            "steps": [{
                "key": "inspect",
                "name": "Inspect",
                "stage": "run",
                "executor": {
                    "type": "tool",
                    "tool_ref": "builtin-tool-materials-capture:2",
                    "arguments": {
                        "inputs": { "type": "constant", "value": { "domain": identity } }
                    }
                },
                "outputs": {
                    "report": { "delivery_ref": delivery_ref }
                }
            }],
            "outputs": {
                "report": { "step": "inspect", "port": "report" }
            },
            "completion": { "op": "outcome", "step": "inspect", "outcome": "succeeded" }
        }
    });
    let kinds = [
        "role",
        "skill",
        "spec",
        "standard",
        "workflow",
        "delivery_type",
        "capability",
        "agent",
        "model",
        "model_provider",
        "model_catalog",
        "harness",
        "sandbox",
        "tool",
        "permission_profile",
    ];
    let mut types = serde_json::Map::new();
    for kind in kinds {
        types.insert(
            kind.into(),
            match kind {
                "spec" => json!([spec_file]),
                "delivery_type" => json!([delivery_file]),
                "workflow" => json!([workflow_file]),
                _ => json!([]),
            },
        );
    }
    let records: Vec<devdesk_domain::ConfigurationRecord> = [&spec, &delivery, &workflow]
        .into_iter()
        .map(|raw| {
            serde_json::from_value::<devdesk_domain::SourceDefinition>(raw.clone())
                .unwrap()
                .into_record()
                .unwrap()
        })
        .collect();
    let usage = json!({
        "schema_version": 1,
        "references": devdesk_domain::configuration_usage_index(&records).unwrap()
    });
    let _ = (&spec_ref, &delivery_ref, &workflow_ref);
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::from([
        (
            format!("configurations/{spec_file}"),
            serde_json::to_vec(&spec).unwrap(),
        ),
        (
            format!("configurations/{delivery_file}"),
            serde_json::to_vec(&delivery).unwrap(),
        ),
        (
            format!("configurations/{workflow_file}"),
            serde_json::to_vec(&workflow).unwrap(),
        ),
        (
            "configurations/defaults.json".into(),
            serde_json::to_vec(&json!({})).unwrap(),
        ),
        (
            "configurations/usage.json".into(),
            serde_json::to_vec(&usage).unwrap(),
        ),
        (
            "configurations/manifest.json".into(),
            serde_json::to_vec(&json!({
                "schema_version": 1,
                "bundle_version": format!("{identity}-{version}"),
                "types": types,
                "defaults": "defaults.json",
                "usage_index": "usage.json",
            }))
            .unwrap(),
        ),
        (
            "ui/web/workbench.mjs".into(),
            format!("export const domain = '{identity}@{version}';").into_bytes(),
        ),
    ]);
    let mut manifest = json!({
        "format": 2,
        "id": identity,
        "version": version,
        "domain_protocol": 3,
        "requires": { "handlers": [], "extensions": [] }
    });
    if let Some(definition) = service {
        let handler = definition["handler"].as_str().unwrap();
        files.insert("runtime/worker.wasm".into(), stub_wasm_worker(handler));
        manifest["runtime"] = json!({"entry":"runtime/worker.wasm","handlers":{(handler):{}}});
        manifest["services"] = json!([definition]);
    }
    let digests: BTreeMap<_, _> = files
        .iter()
        .map(|(path, body)| (path.clone(), format!("{:x}", Sha256::digest(body))))
        .collect();
    manifest["files"] = json!(digests);
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec(&manifest).unwrap(),
    );
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in files {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&body).unwrap();
    }
    writer.finish().unwrap().into_inner()
}
