use super::*;
use devdesk_core::{CatalogStore, id};

fn multi_domain_archive(identity: &str, version: &str) -> Vec<u8> {
    test_archive(identity, version, None)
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
        files.insert(
            "runtime/worker.mjs".into(),
            format!("export const handlers = {{'{handler}':()=>({{}})}};").into_bytes(),
        );
        manifest["runtime"] = json!({"entry":"runtime/worker.mjs","handlers":{(handler):{}}});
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
