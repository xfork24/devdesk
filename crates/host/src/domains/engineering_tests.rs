use super::*;
use devdesk_core::{CatalogStore, id};
use devdesk_domain::configuration_hash;
use devdesk_engineering::{
    RepositoryAction, RepositoryOperation, RepositoryOperationStatus, WorkspaceSlotKind,
    push_extension_row, state_operations,
};

#[test]
fn removed_project_only_ignores_parked_repository_connections() {
    let root = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let opened = workspace
        .create_project(crate::workspace::RequestOrigin::Fixture,
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"fixture/failed-connect","repository":"fixture/failed-connect","mainline":"main"}),
            },
            |_| Ok(()),
        )
        .unwrap();
    let project = opened["id"].as_str().unwrap();
    let revision = workspace
        .project_engine(Some(project))
        .unwrap()
        .store
        .project_metadata()
        .unwrap()
        .revision;
    workspace
        .dispatch(
            "repository.connect",
            json!({"project_id":project,"command_id":id(),"target":project,"expected_revision":revision,"payload":{"repository":"fixture/failed-connect","mainline":"main"}}),
        )
        .unwrap();
    let set_removed = |removed| {
        project_directory_change(
            &workspace,
            id(),
            configuration_hash(&(project, removed)),
            project,
            removed,
            Value::Null,
        )
        .unwrap();
    };
    set_removed(true);
    assert!(
        workspace
            .domain_project_package_change_blocked(project)
            .unwrap(),
        "prepared connection"
    );
    assert!(
        !workspace
            .domain_project_has_running_workflow(project)
            .unwrap()
    );

    // The fixture Git adapter fails without external I/O.
    workspace.tick_fixture(|| false).unwrap();
    let engine = workspace.project_engine(Some(project)).unwrap();
    let operation = state_operations(&engine.store.snapshot().unwrap()).unwrap()[0].clone();
    assert_eq!(
        operation.status,
        RepositoryOperationStatus::NeedsReconciliation
    );
    assert!(!engine.store.has_pending_work().unwrap());
    assert!(
        !workspace
            .domain_project_package_change_blocked(project)
            .unwrap(),
        "removed project with an idle connection"
    );

    set_removed(false);
    assert!(
        workspace
            .domain_project_package_change_blocked(project)
            .unwrap(),
        "visible project awaiting review"
    );
    workspace
        .dispatch(
            "repository.reconcile",
            json!({"project_id":project,"command_id":id(),"target":operation.id,
                "expected_revision":operation.revision,"payload":{}}),
        )
        .unwrap();
    set_removed(true);
    assert!(
        workspace
            .domain_project_package_change_blocked(project)
            .unwrap(),
        "requested reconciliation"
    );
    workspace.tick_fixture(|| false).unwrap();
    assert!(
        !workspace
            .domain_project_package_change_blocked(project)
            .unwrap(),
        "connection is idle again"
    );

    engine
        .store
        .seed_fixture_state(None, &mut |state| {
            push_extension_row(
                state,
                "operation",
                &RepositoryOperation {
                    id: id(),
                    project_id: project.to_owned(),
                    action: RepositoryAction::CreateWorktree {
                        owner: id(),
                        worktree_kind: WorkspaceSlotKind::Primary,
                        base: "a".repeat(40),
                        branch: None,
                    },
                    status: RepositoryOperationStatus::NeedsReconciliation,
                    receipt: None,
                    reason: "原仓库操作结果未知".into(),
                    revision: 1,
                },
            )?;
            Ok(Value::Null)
        })
        .unwrap();
    assert!(
        workspace
            .domain_project_package_change_blocked(project)
            .unwrap(),
        "unresolved worktree effect"
    );
}

fn catalog_only_archive(identity: &str, spec_key: &str) -> Vec<u8> {
    let spec = json!({
        "type": "spec",
        "identity": format!("{identity}.{spec_key}"),
        "revision": 1,
        "scope": "global",
        "name": "Domain spec",
        "data": {
            "schema_version": 3,
            "body": "Check the domain output.",
            "checks": [{"key": "ok", "name": "OK", "instructions": "Verify."}]
        }
    });
    package_archive(identity, vec![spec])
}

/// One role, the capability that serves it and the agent that joins them.
fn actors_archive(identity: &str) -> Vec<u8> {
    let role = json!({
        "type": "role", "identity": format!("{identity}.role"), "revision": 1,
        "scope": "global", "name": format!("{identity} role"),
        "data": {"instructions": "Do the work."}
    });
    let capability = json!({
        "type": "capability", "identity": format!("{identity}.cap"), "revision": 1,
        "scope": "global", "name": format!("{identity} capability"),
        "role_refs": [format!("{identity}.role:1")],
        "model_ref": "builtin-model-deepseek-flash:1",
        "harness_ref": "builtin-harness-pi-managed:2",
        "skills": [], "tools": [], "spec_refs": [], "data": {}
    });
    let agent = json!({
        "type": "agent", "identity": format!("{identity}.agent"), "revision": 1,
        "scope": "global", "name": format!("{identity} agent"),
        "role_ref": format!("{identity}.role:1"),
        "capability_ref": format!("{identity}.cap:1"), "data": {}
    });
    package_archive(identity, vec![role, capability, agent])
}

fn package_archive(identity: &str, records: Vec<Value>) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;
    use std::io::Write;
    let file_of = |record: &Value| format!("{}.json", record["identity"].as_str().unwrap());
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
        let members: Vec<_> = records
            .iter()
            .filter(|record| record["type"] == kind)
            .map(file_of)
            .collect();
        types.insert(kind.into(), json!(members));
    }
    let references: serde_json::Map<String, Value> = records
        .iter()
        .map(|record| {
            let id = format!(
                "{}:{}",
                record["identity"].as_str().unwrap(),
                record["revision"]
            );
            (id, json!([]))
        })
        .collect();
    let mut files: BTreeMap<String, Vec<u8>> = records
        .iter()
        .map(|record| {
            (
                format!("configurations/{}", file_of(record)),
                serde_json::to_vec(record).unwrap(),
            )
        })
        .collect();
    files.extend([
        (
            "configurations/defaults.json".into(),
            serde_json::to_vec(&json!({})).unwrap(),
        ),
        (
            "configurations/usage.json".into(),
            serde_json::to_vec(&json!({"schema_version": 1, "references": references})).unwrap(),
        ),
        (
            "configurations/manifest.json".into(),
            serde_json::to_vec(&json!({
                "schema_version": 1,
                "bundle_version": "sample-1",
                "types": types,
                "defaults": "defaults.json",
                "usage_index": "usage.json",
            }))
            .unwrap(),
        ),
    ]);
    let digests: BTreeMap<_, _> = files
        .iter()
        .map(|(path, body)| (path.clone(), format!("{:x}", Sha256::digest(body))))
        .collect();
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec(&json!({
            "format": 2,
            "id": identity,
            "version": "0.1.0",
            "domain_protocol": 3,
            "requires": { "handlers": [], "extensions": [] },
            "files": digests,
        }))
        .unwrap(),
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
fn global_commands_adopt_active_domain_sources_and_deactivation_hides_them() {
    use std::collections::BTreeSet;
    let root = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let packages = workspace.domain_packages().unwrap();
    let spec_id = "sample-domain.spec-check:1";
    let archive = catalog_only_archive("sample-domain", "spec-check");
    let installed = packages.install(&archive).unwrap();
    let digest = installed["digest"].as_str().unwrap();
    let epoch = packages
        .activate(digest, 0, |_| Ok(()), |_| Ok(()))
        .unwrap();

    let generation = devdesk_domain::template_catalog_generation(
        &workspace.global.configuration_snapshot().unwrap().state,
    );
    let created = workspace
        .dispatch_public_rpc(
            "delivery_type.create",
            json!({
                "domain_epoch": epoch,
                "command_id": id(),
                "expected_catalog_generation": generation,
                "payload": {
                    "name": "Global domain delivery",
                    "spec_refs": [spec_id],
                    "data": {"format": "markdown", "body": "summary"}
                }
            }),
        )
        .unwrap()
        .value;
    let delivery_id = created["id"].as_str().unwrap().to_owned();

    let listed = |epoch_param: Option<u64>| -> BTreeSet<String> {
        let mut params = json!({"limit": 1000});
        if let Some(value) = epoch_param {
            params["domain_epoch"] = json!(value);
        }
        workspace
            .dispatch_public_rpc("query.configuration_index", params)
            .unwrap()
            .value["records"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["id"].as_str().map(str::to_owned))
            .collect()
    };
    let active_ids = listed(Some(epoch));
    assert!(active_ids.contains(spec_id));
    assert!(active_ids.contains(&delivery_id));

    // Physical isolation check: `global.sqlite3` must NEVER store domain package sources!
    let global_db = rusqlite::Connection::open(
        std::path::Path::new(&workspace.global.root()).join("global.sqlite3"),
    )
    .unwrap();
    let leaked_sources: i64 = global_db
        .query_row(
            "SELECT COUNT(*) FROM source_definitions WHERE identity LIKE 'sample-domain.%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let leaked_governance: i64 = global_db
        .query_row(
            "SELECT COUNT(*) FROM governance_records WHERE definition_id LIKE 'sample-domain.%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        leaked_sources, 0,
        "domain package source leaked into global.sqlite3 source_definitions"
    );
    assert_eq!(
        leaked_governance, 0,
        "domain package record leaked into global.sqlite3 governance_records"
    );

    let inactive_epoch = packages
        .deactivate(digest, epoch, false, |_| Ok(()))
        .unwrap();
    let inactive_ids = listed(None);
    assert!(!inactive_ids.contains(spec_id));
    assert!(!inactive_ids.contains(&delivery_id));

    let next_epoch = packages
        .activate(digest, inactive_epoch, |_| Ok(()), |_| Ok(()))
        .unwrap();
    let restored_ids = listed(Some(next_epoch));
    assert!(restored_ids.contains(spec_id));
    assert!(restored_ids.contains(&delivery_id));
}

/// The assumptions behind the outer catalog pages, which read one enabled domain at a time
/// (docs/plans/shared-catalog-navigation, S0).
#[test]
fn each_domain_lists_its_own_sources_and_accepts_their_revisions() {
    use std::collections::BTreeSet;
    let root = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let packages = workspace.domain_packages().unwrap();
    let mut clock = 0;
    let mut epochs = std::collections::BTreeMap::new();
    for identity in ["alpha-domain", "beta-domain"] {
        let installed = packages.install(&actors_archive(identity)).unwrap();
        clock = packages
            .activate(
                installed["digest"].as_str().unwrap(),
                clock,
                |_| Ok(()),
                |_| Ok(()),
            )
            .unwrap();
        epochs.insert(identity, clock);
    }
    let in_domain = |domain: Option<&str>, mut params: Value| {
        if let Some(domain) = domain {
            params["domain_id"] = json!(domain);
            params["domain_epoch"] = json!(epochs[domain]);
        }
        params
    };
    let listed = |domain: Option<&str>, kind: &str| -> BTreeSet<String> {
        workspace
            .dispatch_public_rpc(
                "query.configuration_index",
                in_domain(domain, json!({"kind": kind, "limit": 1000})),
            )
            .unwrap()
            .value["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let generation = devdesk_domain::template_catalog_generation(
        &workspace.global.configuration_snapshot().unwrap().state,
    );
    let write = |domain: Option<&str>,
                 method: &str,
                 target: Option<&str>,
                 expected: Option<u64>,
                 payload: Value| {
        let mut params = json!({
            "command_id": id(), "expected_catalog_generation": generation, "payload": payload
        });
        if let Some(target) = target {
            params["target"] = json!(target);
            params["expected_revision"] = json!(expected);
        }
        workspace
            .dispatch_public_rpc(method, in_domain(domain, params))
            .map(|reply| reply.value)
    };

    // A read without a domain holds no package record; each domain read holds only its own.
    let platform = listed(None, "role");
    assert!(
        platform.iter().all(|role| !role.contains("-domain.")),
        "{platform:?}"
    );
    assert!(listed(Some("alpha-domain"), "role").contains("alpha-domain.role:1"));
    assert!(!listed(Some("alpha-domain"), "role").contains("beta-domain.role:1"));
    assert!(listed(Some("beta-domain"), "role").contains("beta-domain.role:1"));
    // Workbench-only platform entries appear only in the read without a domain.
    let workbench: Vec<_> = platform
        .iter()
        .filter(|role| role.starts_with("builtin-devdesk-"))
        .collect();
    assert!(!workbench.is_empty());
    assert!(
        workbench
            .iter()
            .all(|role| !listed(Some("alpha-domain"), "role").contains(*role))
    );

    // A role the user creates is visible to every read.
    let custom = write(
        None,
        "role.create",
        None,
        None,
        json!({"name": "Custom role", "scope": "global",
               "data": {"instructions": "Mine.", "visibility": {"kind": "global"}}}),
    )
    .unwrap();
    let custom_id = custom["id"].as_str().unwrap();
    for domain in [None, Some("alpha-domain"), Some("beta-domain")] {
        assert!(listed(domain, "role").contains(custom_id), "{domain:?}");
    }

    // A package role is revised inside its domain; the revision stays in that domain's reads.
    let revised = write(
        Some("alpha-domain"),
        "role.revise",
        Some("alpha-domain.role:1"),
        Some(1),
        json!({"name": "Edited role", "scope": "global",
               "data": {"instructions": "Edited.", "visibility": {"kind": "global"}}}),
    )
    .unwrap();
    let revised_id = revised["id"].as_str().unwrap();
    assert!(revised_id.starts_with("alpha-domain.role:"), "{revised_id}");
    assert!(listed(Some("alpha-domain"), "role").contains(revised_id));
    assert!(!listed(Some("beta-domain"), "role").contains(revised_id));
    assert!(!listed(None, "role").contains(revised_id));

    // A package agent is revised the same way.
    let package_agent = write(
        Some("beta-domain"),
        "agent.revise",
        Some("beta-domain.agent:1"),
        Some(1),
        json!({"name": "Edited agent", "scope": "global",
               "role_ref": "beta-domain.role:1", "capability_ref": "beta-domain.cap:1",
               "data": {}}),
    )
    .unwrap();
    let package_agent_id = package_agent["id"].as_str().unwrap();
    assert!(listed(Some("beta-domain"), "agent").contains(package_agent_id));
    assert!(!listed(Some("alpha-domain"), "agent").contains(package_agent_id));

    // A custom agent that joins a package role and capability.
    let agent = write(
        Some("alpha-domain"),
        "agent.create",
        None,
        None,
        json!({"name": "Custom agent", "scope": "global",
               "role_ref": "alpha-domain.role:1", "capability_ref": "alpha-domain.cap:1",
               "data": {}}),
    )
    .unwrap();
    let agent_id = agent["id"].as_str().unwrap();
    assert!(listed(Some("alpha-domain"), "agent").contains(agent_id));
    assert!(!listed(Some("beta-domain"), "agent").contains(agent_id));
    assert!(
        !listed(None, "agent").contains(agent_id),
        "a custom agent over package records needs its domain to be read"
    );
}
