use super::*;
use devdesk_core::{CatalogStore, id};

fn multi_domain_archive(identity: &str, version: &str) -> Vec<u8> {
    test_archive(identity, version, None)
}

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
        // A package has to ask for every capability its services' operations name.
        let rpc: std::collections::BTreeSet<_> = definition["operations"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(_, operation)| operation["target"].as_str())
            .collect();
        if !rpc.is_empty() {
            manifest["requires"]["rpc"] = json!(rpc);
        }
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

#[test]
fn four_domains_run_concurrently_with_hot_lifecycle_and_zero_global_pollution() {
    use std::collections::BTreeMap;
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::open_with_adapters(
        root.path(),
        devdesk_adapters::noop_execution_adapters(root.path()).unwrap(),
    )
    .unwrap();
    let packages = workspace.domain_packages().unwrap();
    let domain_names = ["alpha", "beta", "gamma", "delta"];
    let mut digests = BTreeMap::new();
    let mut epochs = BTreeMap::new();
    let mut projects = BTreeMap::new();

    // 1. Install and concurrently enable all 4 domains.
    for name in domain_names {
        let archive = multi_domain_archive(name, "1.0.0");
        let installed = packages.install(&archive).unwrap();
        let digest = installed["digest"].as_str().unwrap().to_owned();
        let expected = packages.epoch().unwrap();
        let epoch = packages
            .activate(&digest, expected, |_| Ok(()), |_| Ok(()))
            .unwrap();
        digests.insert(name, digest);
        epochs.insert(name, epoch);
    }
    let status = packages.status().unwrap();
    assert_eq!(status["domains"].as_array().unwrap().len(), 4);
    assert_eq!(
        packages.events_snapshot().unwrap()["domains"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    // 2. Create one project and start one workflow in each of the 4 domains concurrently.
    for name in domain_names {
        let epoch = epochs[name];
        let wf_ref = format!("{name}.flow:1");
        let project_id = packages
            .with_workflow(Some(name), epoch, (&wf_ref, Some("rust"), None), |pkg| {
                let created = workspace.create_project(crate::workspace::RequestOrigin::Fixture,
                    Command {
                        command_id: id(),
                        target: None,
                        expected_revision: None,
                        payload: json!({"title": format!("Project {name}")}),
                    },
                    |pid| packages.bind_project(pid, pkg.digest),
                )?;
                let pid = created["id"].as_str().unwrap().to_owned();
                workspace
                    .project_engine(Some(&pid))?
                    .adopt_domain_sources(pkg.sources)?;
                workspace.dispatch_with_receipt(
                    "workflow.start",
                    json!({
                        "project_id": &pid,
                        "command_id": id(),
                        "target": &pid,
                        "expected_revision": devdesk_core::project_creation::INITIAL_PROJECT_REVISION,
                        "payload": {
                            "workflow_ref": wf_ref,
                            "orchestration": { "mode": "rust" },
                            "inputs": {}
                        }
                    }),
                    Some(epoch),
                )?;
                Ok(pid)
            })
            .unwrap();
        projects.insert(name, project_id);
    }

    // All 4 domains' projects are permitted concurrently and isolated in project_directory.
    for name in domain_names {
        assert!(packages.permits_project(&projects[name]).unwrap());
        for (owner, project) in &projects {
            assert_eq!(
                packages.sandbox_project_matches(name, project).unwrap(),
                name == *owner,
            );
        }
        let dir = workspace
            .dispatch_public_rpc(
                "query.project_directory",
                json!({"domain_id": name, "domain_epoch": epochs[name]}),
            )
            .unwrap()
            .value;
        let ids: Vec<_> = dir["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec![projects[name].as_str()]);
        // Domain asset URL resolves independently for each domain.
        let asset = packages
            .asset(name, epochs[name], &digests[name], "ui/web/workbench.mjs")
            .unwrap();
        assert_eq!(
            String::from_utf8(asset).unwrap(),
            format!("export const domain = '{name}@1.0.0';")
        );
    }

    // 3. Execute global catalog mutations referencing each domain's ephemeral spec.
    let generation = devdesk_domain::template_catalog_generation(
        &workspace.global.configuration_snapshot().unwrap().state,
    );
    for name in domain_names {
        let created = workspace
            .dispatch_public_rpc(
                "delivery_type.create",
                json!({
                    "domain_id": name,
                    "domain_epoch": epochs[name],
                    "command_id": id(),
                    "expected_catalog_generation": generation,
                    "payload": {
                        "name": format!("Global {name} delivery"),
                        "spec_refs": [format!("{name}.check:1")],
                        "data": {"format": "markdown", "body": name}
                    }
                }),
            )
            .unwrap()
            .value;
        assert!(created["id"].is_string());
    }

    // 4. Advance workflows across all 4 domains concurrently via scheduler tick.
    workspace.tick(|| false).unwrap();

    // 5. Hot-upgrade beta to 2.0.0 and deactivate+uninstall delta while alpha & gamma stay live!
    let beta_v2 = multi_domain_archive("beta", "2.0.0");
    let beta_v2_digest = packages.install(&beta_v2).unwrap()["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    let beta_v2_epoch = packages
        .activate(&beta_v2_digest, epochs["beta"], |_| Ok(()), |_| Ok(()))
        .unwrap();
    let after_uninstall_epoch = packages
        .deactivate(&digests["delta"], epochs["delta"], true, |_| Ok(()))
        .unwrap();
    assert!(after_uninstall_epoch > beta_v2_epoch);

    // alpha, beta(v2), gamma remain active with valid epochs; delta is gone.
    assert_eq!(
        packages.status().unwrap()["domains"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(packages.permits_project(&projects["alpha"]).unwrap());
    assert!(packages.permits_project(&projects["beta"]).unwrap());
    assert!(packages.permits_project(&projects["gamma"]).unwrap());
    assert!(!packages.permits_project(&projects["delta"]).unwrap());
    let mut requested = projects.values().cloned().collect::<Vec<_>>();
    requested.push("unbound".into());
    let hidden = packages.blocked_scheduler_projects(&requested).unwrap();
    for id in &requested {
        assert_eq!(hidden.contains(id), !packages.permits_project(id).unwrap());
    }
    assert!(
        packages
            .blocked_scheduler_projects(&[projects["alpha"].clone()])
            .unwrap()
            .is_empty()
    );
    // alpha & gamma keep their original epochs completely valid!
    assert!(
        workspace
            .dispatch_public_rpc(
                "query.project_directory",
                json!({"domain_id": "alpha", "domain_epoch": epochs["alpha"]}),
            )
            .is_ok()
    );
    assert!(
        workspace
            .dispatch_public_rpc(
                "query.project_directory",
                json!({"domain_id": "gamma", "domain_epoch": epochs["gamma"]}),
            )
            .is_ok()
    );
    // Upgraded beta serves v2 asset under beta_v2_epoch; old beta epoch is rejected.
    let beta_asset = packages
        .asset(
            "beta",
            beta_v2_epoch,
            &beta_v2_digest,
            "ui/web/workbench.mjs",
        )
        .unwrap();
    assert_eq!(
        String::from_utf8(beta_asset).unwrap(),
        "export const domain = 'beta@2.0.0';"
    );
    assert!(
        packages
            .asset(
                "beta",
                epochs["beta"],
                &digests["beta"],
                "ui/web/workbench.mjs"
            )
            .is_none()
    );
    assert!(
        packages
            .asset(
                "delta",
                epochs["delta"],
                &digests["delta"],
                "ui/web/workbench.mjs"
            )
            .is_none()
    );

    // 6. Direct SQLite check on global.sqlite3: ZERO rows from ANY domain package!
    let global_db = rusqlite::Connection::open(
        std::path::Path::new(&workspace.global.root()).join("global.sqlite3"),
    )
    .unwrap();
    for name in domain_names {
        let pattern = format!("{name}.%");
        let source_count: i64 = global_db
            .query_row(
                "SELECT COUNT(*) FROM source_definitions WHERE identity LIKE ?",
                [&pattern],
                |row| row.get(0),
            )
            .unwrap();
        let gov_count: i64 = global_db
            .query_row(
                "SELECT COUNT(*) FROM governance_records WHERE definition_id LIKE ?",
                [&pattern],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            source_count, 0,
            "domain {name} leaked source_definitions into global.sqlite3"
        );
        assert_eq!(
            gov_count, 0,
            "domain {name} leaked governance_records into global.sqlite3"
        );
    }
}

#[cfg(feature = "builtin-engineering")]
#[test]
fn the_services_overview_lists_internal_services_dependencies_and_bound_projects() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::open_with_adapters(
        root.path(),
        devdesk_adapters::noop_execution_adapters(root.path()).unwrap(),
    )
    .unwrap();
    let packages = workspace.domain_packages().unwrap();
    let (digest, _) = packages
        .activate_for_test(include_bytes!(
            "../../../../tests/fixtures/domain-packages/software-development-current.zip"
        ))
        .unwrap();
    let created = workspace
        .create_project(
            crate::workspace::RequestOrigin::Fixture,
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title": "交付工程"}),
            },
            |pid| packages.bind_project(pid, &digest),
        )
        .unwrap();
    let project = created["id"].as_str().unwrap();
    let overview = super::services_overview(&workspace, packages).unwrap();
    let domain = overview["domains"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["domain"] == "software-development")
        .unwrap();
    assert_eq!(domain["package"]["digest"], digest.as_str());
    let service = |id: &str| {
        domain["services"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == id)
            .unwrap()
            .clone()
    };
    let delivery = service("software-development.package-delivery");
    assert_eq!(delivery["internal"], true);
    assert_eq!(delivery["delegation_entry"], "sdk.domain-package.v2");
    assert!(
        service("software-development.intake")["dependencies"]
            .as_array()
            .is_some_and(|deps| !deps.is_empty())
    );
    let bound = &domain["projects"][0];
    assert_eq!(bound["project_id"], project);
    assert_eq!(bound["title"], "交付工程");
    assert_eq!(bound["current"], true);
    // The contract is readable without a project and names nothing internal.
    let contract = &service("software-development.intake")["contract"];
    assert_eq!(contract["input_schema"]["type"], "object");
    for hidden in ["handler", "operations", "dependencies"] {
        assert!(contract.get(hidden).is_none(), "{hidden}");
    }
    assert_eq!(service("software-development.intake")["preflight"], false);
    assert_eq!(
        service("software-development.intake")["published"],
        json!([])
    );
    let ask = |params: Value| super::service_stats(&workspace, packages, &params);
    let intake = json!({"domain":"software-development","service":"software-development.intake","version":1});
    assert_eq!(
        ask(intake.clone()).unwrap()["modes"]["interactive"]["completed"],
        0
    );
    let mut wrong = intake.clone();
    wrong["version"] = json!(9);
    assert_eq!(ask(wrong).unwrap_err().code, "not_found");
    let mut endless = intake;
    endless["window_days"] = json!(0);
    assert_eq!(ask(endless).unwrap_err().code, "invalid_params");
}
