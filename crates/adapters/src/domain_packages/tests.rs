use super::*;
use std::io::Write;

const ENTRY: &str = "runtime/worker.mjs";
const GIT: &str = "engineering.git/1";
const TESTS: &str = "engineering.tests/1";

const SOFTWARE: &[u8] =
    include_bytes!("../../../../tests/fixtures/domain-packages/software-development-current.zip");

#[test]
fn same_version_rebuilds_keep_distinct_archives_and_migrate_the_legacy_registry() {
    let directory = tempfile::tempdir().unwrap();
    let manifest = json!({"format":2,"id":"rebuilt","version":"1.2.3","domain_protocol":3,
        "requires":{},"runtime":{"entry":ENTRY,"handlers":{"rebuilt.read":handler(None)}}});
    let original = archive(manifest.clone(), &[]);
    let rebuilt = archive(
        manifest,
        &[(ENTRY, b"export const handlers = {}; // rebuilt")],
    );
    let original_digest = digest(&original);
    {
        let db = Connection::open(directory.path().join("domain-packages.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TABLE domain_packages(digest TEXT PRIMARY KEY,id TEXT NOT NULL,
            version TEXT NOT NULL,zip BLOB NOT NULL,UNIQUE(id,version));",
        )
        .unwrap();
        db.execute(
            "INSERT INTO domain_packages VALUES(?,'rebuilt','1.2.3',?)",
            params![original_digest, original],
        )
        .unwrap();
    }
    let packages = DomainPackages::open(directory.path(), directory.path()).unwrap();
    let installed = packages.install(&rebuilt).unwrap();
    assert_ne!(installed["digest"], original_digest);
    assert_eq!(
        packages.install(&original).unwrap()["digest"],
        original_digest
    );
    assert_eq!(packages.installed().unwrap().as_array().unwrap().len(), 2);
    drop(packages);
    let packages = DomainPackages::open(directory.path(), directory.path()).unwrap();
    packages.activate_for_test(&original).unwrap();
    let (rebuilt_digest, _) = packages.activate_for_test(&rebuilt).unwrap();
    assert_eq!(
        packages.active_digest_for_test().unwrap(),
        Some(rebuilt_digest)
    );
    packages.activate_for_test(&original).unwrap();
    assert_eq!(
        packages.active_digest_for_test().unwrap(),
        Some(original_digest.clone())
    );
    let db = packages.db.lock().unwrap();
    assert_eq!(
        registered_archive(&db, directory.path(), &original_digest).unwrap(),
        original
    );
    assert_eq!(
        registered_archive(&db, directory.path(), installed["digest"].as_str().unwrap()).unwrap(),
        rebuilt
    );
    assert!(
        !db.prepare("PRAGMA foreign_key_check")
            .unwrap()
            .exists([])
            .unwrap()
    );
}

fn zip(files: BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in files {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&body).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

pub(super) fn archive(manifest: Value, extra: &[(&str, &[u8])]) -> Vec<u8> {
    devdesk_engineering::register();
    let mut files = BTreeMap::from([(ENTRY.to_owned(), b"export const handlers = {};".to_vec())]);
    for (name, body) in extra {
        files.insert((*name).to_owned(), body.to_vec());
    }
    let mut manifest = manifest;
    manifest["files"] = json!(
        files
            .iter()
            .map(|(name, body)| (name.clone(), digest(body)))
            .collect::<BTreeMap<_, _>>()
    );
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec(&manifest).unwrap(),
    );
    zip(files)
}

/// The software package with `edit` applied to its manifest; file digests are untouched.
/// Returns what the accepted package requires.
fn software(edit: impl FnOnce(&mut Value)) -> Result<devdesk_core::domain_protocol::Requires> {
    devdesk_engineering::register();
    crate::factory_bundle::initialize()?;
    let mut original = zip::ZipArchive::new(Cursor::new(SOFTWARE)).unwrap();
    let mut files = BTreeMap::new();
    for index in 0..original.len() {
        let mut entry = original.by_index(index).unwrap();
        let mut body = Vec::new();
        entry.read_to_end(&mut body).unwrap();
        files.insert(entry.name().unwrap().into_owned(), body);
    }
    let mut manifest: Value =
        serde_json::from_slice(&files.remove("manifest.json").unwrap()).unwrap();
    edit(&mut manifest);
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec(&manifest).unwrap(),
    );
    Ok(Package::read(&zip(files), None)?.manifest.requires)
}

fn handler(core: Option<&str>) -> Value {
    let mut handler = json!({
        "input_schema": {"type": "object"},
        "output_schema": {"type": "object"},
    });
    if let Some(core) = core {
        handler["core"] = json!(core);
        handler["core_selection"] = json!({"files": [], "searches": {}});
    }
    handler
}

fn package(extensions: Value, handlers: Value) -> Vec<u8> {
    archive(
        json!({
            "format": 2, "id": "sample", "version": "1", "domain_protocol": 3,
            "requires": {"extensions": [GIT, TESTS]},
            "extensions": extensions,
            "runtime": {"entry": ENTRY, "handlers": handlers},
        }),
        &[("runtime/reporter.mjs", b"// reporter")],
    )
}

fn bound() -> Vec<u8> {
    package(
        json!({
            GIT: {"handlers": {"worktree_branch": "sample.branch"}},
            TESTS: {"handlers": {"test_discovery": "sample.discover"},
                    "resources": {"reporters": {"node_test": "runtime/reporter.mjs"}}},
        }),
        json!({"sample.branch": handler(None), "sample.discover": handler(Some("engineering.git.snapshot"))}),
    )
}

#[test]
fn hooks_and_resources_resolve_through_the_declared_group() {
    let package = Package::read(&bound(), None).unwrap();
    assert_eq!(
        package
            .hook(GIT, "worktree_branch")
            .map(|(name, _)| name.as_str()),
        Some("sample.branch")
    );
    assert!(package.hook(GIT, "test_discovery").is_none());
    assert!(package.hook(TESTS, "worktree_branch").is_none());
    assert_eq!(
        package.resource(TESTS, "reporters", "node_test"),
        Some("runtime/reporter.mjs")
    );
    assert_eq!(
        package.resource(TESTS, "reporters", "python_unittest"),
        None
    );
}

#[test]
fn a_hook_only_accepts_handlers_with_the_kernel_input_of_its_group() {
    let branches = json!({"sample.branch": handler(Some("engineering.git.head"))});
    let invalid = package(
        json!({GIT: {"handlers": {"worktree_branch": "sample.branch"}}}),
        branches,
    );
    assert!(Package::read(&invalid, None).is_err());
    let discovers = json!({"sample.discover": handler(None)});
    let invalid = package(
        json!({TESTS: {"handlers": {"test_discovery": "sample.discover"}}}),
        discovers,
    );
    assert!(Package::read(&invalid, None).is_err());
    let without_schemas = json!({"sample.branch": json!({"core": null})});
    let invalid = package(
        json!({GIT: {"handlers": {"worktree_branch": "sample.branch"}}}),
        without_schemas,
    );
    assert!(Package::read(&invalid, None).is_err());
}

#[test]
fn groups_hooks_and_collections_must_be_declared_by_the_kernel() {
    let handlers = json!({"sample.branch": handler(None)});
    for extensions in [
        json!({"engineering.unknown/1": {"handlers": {"worktree_branch": "sample.branch"}}}),
        json!({GIT: {"handlers": {"rename_worktree": "sample.branch"}}}),
        json!({GIT: {"resources": {"reporters": {"node_test": "runtime/reporter.mjs"}}}}),
        json!({TESTS: {"resources": {"images": {"node_test": "runtime/reporter.mjs"}}}}),
        json!({TESTS: {"resources": {"reporters": {"node_test": "runtime/missing.mjs"}}}}),
    ] {
        assert!(Package::read(&package(extensions, handlers.clone()), None).is_err());
    }
}

#[test]
fn the_software_package_declares_the_surface_it_uses() {
    devdesk_engineering::register();
    let requires = software(|_| {}).unwrap();
    assert!(requires.handlers.contains(&"tests.run".to_owned()));
    assert!(
        requires
            .extensions
            .contains(&"engineering.git/1".to_owned())
    );
    assert!(
        requires
            .extensions
            .contains(&"engineering.tests/1".to_owned())
    );
}

#[test]
fn a_kernel_input_is_a_name_of_the_catalog() {
    let requires = software(|manifest| {
        manifest["runtime"]["handlers"]["software-development.tests.discover"]["core"] =
            json!("engineering.git.snapshot");
    })
    .unwrap();
    assert!(
        requires
            .extensions
            .contains(&"engineering.git/1".to_owned())
    );
    for (input, code) in [
        ("git_snapshot", "handler_unsupported"),
        ("engineering.git.merge", "handler_unsupported"),
    ] {
        let error = software(|manifest| {
            manifest["runtime"]["handlers"]["software-development.tests.discover"]["core"] =
                json!(input);
        })
        .unwrap_err();
        assert_eq!(error.code, code, "{input}");
        assert!(error.message.contains(input), "{}", error.message);
    }
}

#[test]
fn an_entity_input_names_types_the_package_declares() {
    let types = br#"{"sample.item:1":{"name":"Item","schema":{"type":"object"},"relations":{}}}"#;
    let listing = |handler: Value| {
        archive(
            json!({
                "format": 2, "id": "sample", "version": "1", "domain_protocol": 3,
                "requires": {}, "extensions": {},
                "entity_types": "configurations/entity-types/sample.json",
                "runtime": {"entry": ENTRY, "handlers": {"sample.list": handler}},
            }),
            &[("configurations/entity-types/sample.json", types)],
        )
    };
    let entity_handler = |entities: Option<Value>| {
        let mut handler = handler(None);
        handler["core"] = json!("domain.entities");
        if let Some(entities) = entities {
            handler["entities"] = entities;
        }
        handler
    };
    // The input belongs to the kernel: a package requires no extension group to use it.
    for selection in [
        json!({"types": ["sample.item:1"]}),
        json!({"types": ["sample.item:1"], "max_items": 5000}),
        json!({"types": ["sample.item:1"], "scope": {"key": "/ids", "page_after": "/after"}}),
    ] {
        let package = Package::read(&listing(entity_handler(Some(selection.clone()))), None);
        assert!(package.is_ok(), "{selection}: {:?}", package.err());
    }
    for selection in [
        json!({"types": ["sample.other:1"]}),
        json!({"types": ["item:1"]}),
        json!({"types": []}),
        json!({"types": ["sample.item:1", "sample.item:1"]}),
        json!({"types": ["sample.item:1"], "max_items": 0}),
        json!({"types": ["sample.item:1"], "scope": {"key": "ids"}}),
        json!({"types": ["sample.item:1"], "scope": {"key": "/sku", "index": "missing"}}),
        json!({"types": ["sample.item:1"], "scope": {"key": "/owner", "relation": "missing"}}),
        json!({"types": ["sample.item:1"], "related": []}),
    ] {
        let error = Package::read(&listing(entity_handler(Some(selection.clone()))), None)
            .err()
            .expect("an entity input outside the package's types is refused");
        assert_eq!(error.code, "invalid_domain_package", "{selection}");
    }
    let error = Package::read(&listing(entity_handler(None)), None)
        .err()
        .expect("the entity input needs its selection");
    assert_eq!(error.code, "invalid_domain_package");
    let mut stray = handler(None);
    stray["entities"] = json!({"types": ["sample.item:1"]});
    let error = Package::read(&listing(stray), None)
        .err()
        .expect("a selection without its input is refused");
    assert_eq!(error.code, "invalid_domain_package");
}

#[test]
fn a_handler_refusal_reaches_the_caller_with_its_code() {
    let worker = |error: Value| {
        worker::answer(
            json!({"jsonrpc":"2.0","id":"1","error":error}),
            "1",
            Some("shop.order.validate"),
        )
    };
    let refusal = worker(json!({"code":-32000,"message":"订单结构不合法",
        "data":{"code":"order_invalid","refused":true}}))
    .unwrap_err();
    assert_eq!(refusal.code, "domain_handler_rejected");
    assert_eq!(refusal.message, "订单结构不合法");
    assert_eq!(
        refusal.context[0].details,
        json!({"handler":"shop.order.validate","handler_code":"order_invalid"})
    );
    // A handler that fails without a code of its own is still the handler's answer.
    for data in [
        json!({"code":"handler_failed","refused":true}),
        json!({"refused":true}),
        json!({"code":"Not Snake","refused":true}),
    ] {
        let failed = worker(json!({"code":-32000,"message":"boom","data":data})).unwrap_err();
        assert_eq!(failed.code, "domain_handler_rejected", "{data}");
        assert_eq!(
            failed.context[0].details["handler_code"], "handler_failed",
            "{data}"
        );
    }
    // The entry, the bootstrap and the transport are the kernel's to report.
    let broken = worker(json!({"code":-32000,"message":"the entry has no handler x",
        "data":{"code":"worker_failed"}}))
    .unwrap_err();
    assert_eq!(broken.code, "domain_worker_failed");
    assert!(broken.message.contains("the entry has no handler x"));
    assert!(
        worker::answer(json!({"jsonrpc":"2.0","id":"2","result":{}}), "1", None)
            .unwrap_err()
            .code
            == "domain_worker_failed"
    );
    assert!(
        worker::answer(json!({"jsonrpc":"2.0","id":"1"}), "1", None)
            .unwrap_err()
            .code
            == "domain_worker_failed"
    );
    assert_eq!(
        worker::answer(
            json!({"jsonrpc":"2.0","id":"1","result":{"ok":true}}),
            "1",
            None
        )
        .unwrap(),
        json!({"ok":true})
    );
}

#[test]
fn a_domain_tool_names_a_handler_of_its_package() {
    let record = |data: Value| {
        serde_json::from_value(json!({
            "id": "sample.tool:1", "type": "tool", "definition_id": "sample.tool",
            "scope": "global", "name": "Tool", "version": 1, "supersedes": null,
            "content_hash": "hash", "refs": {}, "data": data, "immutable": false,
            "revision": 1, "created_at": 0,
        }))
        .unwrap()
    };
    let schema = json!({"type": "object"});
    let domain = |qualified_name: &str, handler: Option<&str>| {
        record(
            json!({"qualified_name": qualified_name, "implementation": "domain",
            "handler": handler, "input_schema": schema, "output_schema": schema}),
        )
    };
    let manifest: Manifest = serde_json::from_value(json!({
        "format": 2, "id": "sample", "version": "1", "domain_protocol": 3,
        "files": {},
        "runtime": {"entry": ENTRY, "handlers": {"sample.echo": {
            "input_schema": schema, "output_schema": schema}}},
    }))
    .unwrap();
    check_tools(
        "sample.",
        &manifest,
        &[domain("sample.echo", Some("sample.echo"))],
    )
    .unwrap();
    for (tool, code) in [
        (domain("sample.echo", Some("sample.missing")), "blocked"),
        (domain("sample.echo", None), "blocked"),
        (domain("other.echo", Some("sample.echo")), "blocked"),
        // The single entry point of the baseline is gone with its platform handler.
        (
            record(
                json!({"qualified_name": "domain.read", "implementation": "platform",
                "input_schema": schema, "output_schema": schema}),
            ),
            "handler_unsupported",
        ),
    ] {
        let error = check_tools("sample.", &manifest, &[tool]).unwrap_err();
        assert_eq!(error.code, code);
    }
    check_tools(
        "sample.",
        &manifest,
        &[record(
            json!({"qualified_name": "workflow.inspect", "implementation": "platform",
            "input_schema": schema, "output_schema": schema}),
        )],
    )
    .unwrap();
}

#[test]
fn the_software_verifier_describes_the_kernel_s_fact() {
    // A package states the shape of a fact in its verifier's input Schema. The kernel's
    // fact has to fit it, with and without the optional bindings, and nothing else may
    // be in a fact.
    crate::factory_bundle::initialize().unwrap();
    let mut original = zip::ZipArchive::new(Cursor::new(SOFTWARE)).unwrap();
    let mut body = Vec::new();
    original
        .by_name("manifest.json")
        .unwrap()
        .read_to_end(&mut body)
        .unwrap();
    let manifest: Value = serde_json::from_slice(&body).unwrap();
    let schema = &manifest["runtime"]["handlers"]["software-development.delivery.authorize"]["input_schema"]
        ["properties"]["facts"]["additionalProperties"];
    let validator = jsonschema::options().offline().build(schema).unwrap();
    let bound = devdesk_core::EvidenceFact {
        step: "review".into(),
        execution_id: "execution".into(),
        input_digest: "a".repeat(64),
        output_digest: "b".repeat(64),
        workspace_revision: Some("c".repeat(40)),
        result: json!({"decision": "pass"}),
        platform_operation: Some("git.source.publish".into()),
        platform_call_id: Some("call".into()),
        human_confirmation: Some("confirmation".into()),
        delegate_confirmation: None,
        delegate_decision: None,
        human_acknowledgements: Some(
            json!({"subject_id":"reviewer","reason":"accepted","items":[]}),
        ),
        human_exceptions: [(
            "review".to_owned(),
            json!({"confirmation_ref":"exception","execution_id":"execution",
                "subject_id":"reviewer","reason":"accepted"}),
        )]
        .into(),
    };
    assert!(validator.is_valid(&json!(bound)), "{bound:?}");
    let sealed = devdesk_core::EvidenceFact {
        workspace_revision: None,
        platform_operation: None,
        platform_call_id: None,
        human_confirmation: None,
        human_acknowledgements: None,
        delegate_confirmation: None,
        delegate_decision: None,
        human_exceptions: Default::default(),
        ..bound
    };
    assert!(validator.is_valid(&json!(sealed)), "{sealed:?}");
    let mut invented = json!(sealed);
    invented["invented"] = json!(true);
    assert!(!validator.is_valid(&invented));
    let mut headless = json!(sealed);
    headless.as_object_mut().unwrap().remove("execution_id");
    assert!(!validator.is_valid(&headless));
}

#[test]
fn a_package_must_speak_the_host_format_and_protocol() {
    for (pointer, value) in [("/format", json!(1)), ("/domain_protocol", json!(1))] {
        let error = software(|manifest| *manifest.pointer_mut(pointer).unwrap() = value.clone())
            .unwrap_err();
        assert_eq!(error.code, "domain_protocol_unsupported", "{pointer}");
    }
}

#[test]
fn legacy_host_release_metadata_does_not_reject_compatible_packages() {
    software(|manifest| manifest["requires"]["host"] = json!("999.99.99")).unwrap();
}

#[test]
fn requirements_name_what_the_host_lacks() {
    for (field, value, code) in [
        (
            "handlers",
            json!(["workflow.teleport"]),
            "handler_unsupported",
        ),
        (
            "extensions",
            json!(["engineering.git/1", "engineering.git/9"]),
            "extension_unavailable",
        ),
        ("rpc", json!(["query.nowhere"]), "rpc_unsupported"),
    ] {
        let error = software(|manifest| {
            // Keep every existing service binding valid when testing negotiation.
            if field == "rpc" {
                manifest["requires"][field]
                    .as_array_mut()
                    .unwrap()
                    .push(value[0].clone());
            } else {
                manifest["requires"][field] = value.clone();
            }
        })
        .unwrap_err();
        assert_eq!(error.code, code, "{field}");
    }
}

#[test]
fn singleton_commands_cannot_target_foreign_or_caller_selected_entities() {
    for fixed in [
        json!({"type_ref":"another.settings:1"}),
        json!({"type_ref":"software-development.settings:1","entity_id":"chosen"}),
        json!({}),
    ] {
        let error = software(|manifest| {
            manifest["services"][0]["operations"]["saveSettings"] = json!({
                "kind":"command", "target":"domain.entity.put", "fixed":fixed,
                "project_entity":{"namespace":"6ba7b810-9dad-11d1-80b4-00c04fd430c8","name_prefix":"pref:"}
            });
        }).unwrap_err();
        assert!(error.message.contains("项目单例"), "{error:?}");
    }
}

#[test]
fn service_bindings_must_be_unique_local_and_declared() {
    for field in ["owner", "duplicate", "handler", "undeclared", "recursive"] {
        let error = software(|manifest| {
            let services = manifest["services"].as_array_mut().unwrap();
            let i = services
                .iter()
                .position(|s| s["operations"].is_object())
                .unwrap();
            match field {
                "owner" => services[i]["id"] = json!("other.package"),
                "duplicate" => services.push(services[i].clone()),
                "handler" => services[i]["handler"] = json!("missing.handler"),
                "undeclared" => manifest["requires"]["rpc"] = json!([]),
                "recursive" => {
                    services[i]["operations"]
                        .as_object_mut()
                        .unwrap()
                        .values_mut()
                        .next()
                        .unwrap()["target"] = json!("service.command")
                }
                _ => unreachable!(),
            }
        })
        .unwrap_err();
        assert!(error.message.contains("服务"), "{field}: {error:?}");
    }
}

#[test]
fn the_configuration_bundle_manifest_is_a_bundle_manifest() {
    crate::factory_bundle::initialize().unwrap();
    let mut original = zip::ZipArchive::new(Cursor::new(SOFTWARE)).unwrap();
    let mut files = BTreeMap::new();
    for index in 0..original.len() {
        let mut entry = original.by_index(index).unwrap();
        let mut body = Vec::new();
        entry.read_to_end(&mut body).unwrap();
        files.insert(entry.name().unwrap().into_owned(), body);
    }
    let mut bundle: Value = serde_json::from_slice(&files["configurations/manifest.json"]).unwrap();
    // The package lists every source type, as the factory bundle does, and
    // organizes configuration sources into catalog subdirectories.
    assert_eq!(bundle["types"].as_object().unwrap().len(), 15);
    for (kind, prefix) in [
        ("role", "roles/"),
        ("skill", "skills/"),
        ("spec", "specs/"),
        ("delivery_type", "deliveries/"),
        ("workflow", "workflows/"),
        ("standard", "standards/"),
        ("capability", "capabilities/"),
        ("agent", "agents/"),
        ("tool", "tools/"),
    ] {
        let entries = bundle["types"][kind].as_array().unwrap();
        assert!(!entries.is_empty(), "expected entries for {kind}");
        assert!(
            entries
                .iter()
                .all(|entry| entry.as_str().unwrap().starts_with(prefix)),
            "{kind} entries should stay under {prefix}: {entries:?}"
        );
    }
    bundle["types"].as_object_mut().unwrap().remove("sandbox");
    files.insert(
        "configurations/manifest.json".into(),
        serde_json::to_vec(&bundle).unwrap(),
    );
    let error = Package::read(&zip(files), None).map(|_| ()).unwrap_err();
    assert_eq!(error.code, "invalid_domain_package");
}

#[test]
fn an_active_contract_allows_presentation_and_new_sources_but_fences_workers() {
    let source = "configurations/roles/sample.role-v1.json";
    let manifest = json!({
        "format":2, "id":"sample", "version":"1", "domain_protocol":3,
        "runtime":{"entry":ENTRY,"handlers":{"sample.read":handler(None)}},
    });
    let mut previous = Package::read(&archive(manifest.clone(), &[]), None).unwrap();
    previous
        .manifest
        .files
        .insert(source.into(), "original".into());
    let mut update = Package::read(&archive(manifest, &[]), None).unwrap();
    update
        .manifest
        .files
        .insert(source.into(), "original".into());
    update.manifest.files.insert(
        "configurations/roles/sample.role-v2.json".into(),
        "new".into(),
    );
    update
        .manifest
        .files
        .insert("ui/web/page.mjs".into(), "new".into());
    assert!(update.retains_active_contract(&previous));
    // File-digest comparison is intentionally not enforced: any update of the same
    // package id retains the active contract, so worker or source changes do not fence.
    update
        .manifest
        .files
        .insert(ENTRY.into(), "changed worker".into());
    update.manifest.files.remove(source);
    assert!(update.retains_active_contract(&previous));
    update.manifest.id = "another-package".into();
    assert!(!update.retains_active_contract(&previous));
}

#[test]
fn a_presentation_target_marks_at_most_one_home() {
    let page = |(id, home): (&str, bool)| json!({"contribution": id, "entry": "ui/web/page.mjs", "export": "Page", "home": home});
    let package = |bindings: Value| {
        archive(
            json!({
                "format": 2, "id": "sample", "version": "1", "domain_protocol": 3,
                "runtime": {"entry": ENTRY, "handlers": {"sample.read": handler(None)}},
                "ui": {"contributions": "ui/contributions.json", "targets": [
                    {"renderer": "web.react", "sdk": 1, "bindings": bindings}]},
            }),
            &[
                ("ui/web/page.mjs", b"export function Page() {}"),
                ("ui/contributions.json", br#"[{"id":"sample.first","title":"First","kind":"page","context":"project","query":"sample.read","fields":[]},{"id":"sample.second","title":"Second","kind":"page","context":"project","query":"sample.read","fields":[]}]"#),
            ],
        )
    };
    for bindings in [
        json!([page(("sample.first", false)), page(("sample.second", true))]),
        json!([page(("sample.first", true)), page(("sample.second", false))]),
    ] {
        Package::read(&package(bindings), None).unwrap();
    }
    let error = Package::read(
        &package(json!([
            page(("sample.first", true)),
            page(("sample.second", true))
        ])),
        None,
    )
    .map(|_| ())
    .unwrap_err();
    assert_eq!(error.code, "blocked");
}

#[test]
fn engineering_capabilities_need_a_declared_extension_group() {
    for groups in [
        json!([]),
        json!(["engineering.tests/1"]),
        json!(["engineering.git/1"]),
    ] {
        let error =
            software(|manifest| manifest["requires"]["extensions"] = groups.clone()).unwrap_err();
        assert_eq!(error.code, "extension_unavailable", "{groups}");
    }
    // Without any bound hook, a published engineering tool still needs its group.
    let error = software(|manifest| {
        manifest["extensions"]
            .as_object_mut()
            .unwrap()
            .remove("engineering.tests/1");
        manifest["requires"]["extensions"] = json!(["engineering.git/1"]);
    })
    .unwrap_err();
    assert!(
        error.message.contains("engineering.tests/1"),
        "the published tool still needs the group: {}",
        error.message
    );
}

#[test]
fn a_package_that_requires_an_extension_group_is_given_its_tools() {
    devdesk_engineering::register();
    crate::factory_bundle::initialize().unwrap();
    let temporary = tempfile::tempdir().unwrap();
    let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
    let installed = packages.install(SOFTWARE).unwrap();
    let digest = installed["digest"].as_str().unwrap();
    {
        let db = packages.db.lock().unwrap();
        db.execute(
            "INSERT INTO enabled_domains(domain_id, digest, epoch) VALUES('software-development', ?, 1)",
            [digest],
        )
        .unwrap();
        db.execute(
            "UPDATE domain_epoch_clock SET epoch=1, primary_domain='software-development' WHERE singleton=1",
            [],
        )
        .unwrap();
    }
    let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
    let tools = packages
        .extension_sources_for(Some("software-development"))
        .unwrap();
    // The sandboxes of the extension come with its tools.
    let shared: Vec<_> = tools
        .iter()
        .filter(|source| source.r#type != "tool")
        .map(|source| source.id.as_str())
        .collect();
    assert_eq!(
        shared,
        [
            "engineering-sandbox-docker-rust:1",
            "engineering-sandbox-docker-rust:2"
        ]
    );
    let mut handlers: Vec<_> = tools
        .iter()
        .filter(|source| source.r#type == "tool")
        .map(|tool| {
            (
                tool.id.as_str(),
                tool.data["qualified_name"].as_str().unwrap(),
            )
        })
        .collect();
    handlers.sort();
    assert_eq!(
        handlers,
        [
            ("engineering-tool-checkpoint:2", "workspace.checkpoint"),
            ("engineering-tool-delivery-checks:1", "git.delivery.checks"),
            ("engineering-tool-delivery-checks:2", "git.delivery.checks"),
            ("engineering-tool-delivery-merge:2", "git.delivery.merge"),
            ("engineering-tool-delivery-open:3", "git.delivery.open"),
            ("engineering-tool-project-tests:3", "tests.project"),
            ("engineering-tool-project-tests:4", "tests.project"),
            (
                "engineering-tool-repository-prepare:1",
                "github.repository.prepare"
            ),
            ("engineering-tool-source-publish:2", "git.source.publish"),
            ("engineering-tool-target:2", "workspace.target"),
            ("engineering-tool-tests-run:3", "tests.run"),
            ("engineering-tool-tests-run:4", "tests.run"),
            ("engineering-tool-trial-snapshot:1", "workspace.snapshot"),
            ("engineering-tool-workspace-current:2", "workspace.current"),
        ]
    );
    // A package that requires no group is given none of them, even while software-development stays enabled concurrently.
    let plain = archive(
        json!({
            "format": 2, "id": "sample", "version": "1", "domain_protocol": 3,
            "requires": {}, "extensions": {},
            "runtime": {"entry": ENTRY, "handlers": {"sample.read": handler(None)}},
        }),
        &[],
    );
    let installed = packages.install(&plain).unwrap();
    let other = installed["digest"].as_str().unwrap();
    {
        let db = packages.db.lock().unwrap();
        db.execute(
            "INSERT INTO enabled_domains(domain_id, digest, epoch) VALUES('sample', ?, 2)",
            [other],
        )
        .unwrap();
        db.execute(
            "UPDATE domain_epoch_clock SET epoch=2, primary_domain='sample' WHERE singleton=1",
            [],
        )
        .unwrap();
    }
    let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
    assert!(
        packages
            .extension_sources_for(Some("sample"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        packages
            .extension_sources_for(Some("software-development"))
            .unwrap()
            .len(),
        tools.len()
    );
}

#[test]
fn project_hooks_and_resources_follow_the_bound_package() {
    let temporary = tempfile::tempdir().unwrap();
    let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
    let installed = packages.install(&bound()).unwrap();
    let package_digest = installed["digest"].as_str().unwrap();
    let project = Uuid::new_v4().to_string();
    {
        let db = packages.db.lock().unwrap();
        db.execute(
            "INSERT INTO enabled_domains(domain_id, digest, epoch) VALUES('sample', ?, 1)",
            [package_digest],
        )
        .unwrap();
        db.execute(
            "UPDATE domain_epoch_clock SET epoch=1, primary_domain='sample' WHERE singleton=1",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO domain_projects VALUES(?,?)",
            params![project, package_digest],
        )
        .unwrap();
    }
    let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
    let outsider = Uuid::new_v4().to_string();
    assert!(packages.has_hook(&project, GIT, "worktree_branch").unwrap());
    assert!(
        !packages
            .has_hook(&project, GIT, "pull_request_creation")
            .unwrap()
    );
    assert!(
        !packages
            .has_hook(&outsider, GIT, "worktree_branch")
            .unwrap()
    );
    assert_eq!(
        packages
            .resource(&project, TESTS, "reporters", "node_test")
            .unwrap(),
        Some((digest(&b"// reporter"[..]), "// reporter".to_owned()))
    );
    assert_eq!(
        packages
            .resource(&outsider, TESTS, "reporters", "node_test")
            .unwrap(),
        None
    );
}

#[test]
fn a_directory_read_may_leave_out_the_source_bodies() {
    devdesk_engineering::register();
    crate::factory_bundle::initialize().unwrap();
    let temporary = tempfile::tempdir().unwrap();
    let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
    packages.activate_for_test(SOFTWARE).unwrap();
    let full = packages.status().unwrap();
    let short = packages.directory(None, false).unwrap();
    for at in ["/sources", "/domains/0/sources"] {
        let (full, short) = (full.pointer(at).unwrap(), short.pointer(at).unwrap());
        let headers: Vec<_> = full
            .as_array()
            .unwrap()
            .iter()
            .map(|source| {
                assert!(!source["data"].is_null());
                json!({"id":source["id"],"type":source["type"],
                    "name":source["name"],"version":source["version"]})
            })
            .collect();
        assert!(!headers.is_empty());
        assert_eq!(short, &json!(headers));
    }
    let without = |mut value: Value| {
        value["sources"] = Value::Null;
        value["domains"][0]["sources"] = Value::Null;
        value
    };
    assert_eq!(without(full), without(short));
}

#[test]
fn metadata_index_serves_project_allowed_sources_without_reading_zip() {
    devdesk_engineering::register();
    crate::factory_bundle::initialize().unwrap();
    let temporary = tempfile::tempdir().unwrap();
    let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
    let installed = packages.install(SOFTWARE).unwrap();
    let package_digest = installed["digest"].as_str().unwrap();
    assert_eq!(packages.installed().unwrap()[0]["runtime"], ".mjs");
    packages
        .db
        .lock()
        .unwrap()
        .execute(
            "UPDATE domain_package_metadata SET summary=json_remove(summary,'$.runtime') WHERE digest=?",
            [package_digest],
        )
        .unwrap();
    drop(packages);
    let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
    let project = Uuid::new_v4().to_string();
    {
        let db = packages.db.lock().unwrap();
        db.execute(
            "INSERT INTO domain_projects VALUES(?,?)",
            params![&project, package_digest],
        )
        .unwrap();
        // Corrupt the stored ZIP bytes: metadata lookup must succeed purely via SQL index.
        db.execute(
            "UPDATE domain_packages SET zip=X'00010203' WHERE digest=?",
            [package_digest],
        )
        .unwrap();
    }
    let (_, namespace, tools) = packages.project_allowed_domain_sources(&project).unwrap();
    assert_eq!(namespace.as_deref(), Some("software-development."));
    assert!(tools.contains("engineering-tool-tests-run"));
    assert!(tools.contains("engineering-tool-source-publish"));
    assert_eq!(packages.installed().unwrap()[0]["runtime"], ".mjs");
}

#[test]
fn multiple_domains_run_concurrently_with_independent_epochs_and_locks() {
    let temporary = tempfile::tempdir().unwrap();
    let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
    let make = |id: &str, version: &str| {
        archive(
            json!({
                "format": 2, "id": id, "version": version, "domain_protocol": 3,
                "requires": {}, "extensions": {},
                "runtime": {"entry": ENTRY, "handlers": {format!("{id}.read"): handler(None)}},
            }),
            &[(
                "ui/web/page.mjs",
                format!("export const id = '{id}@{version}';").as_bytes(),
            )],
        )
    };
    let mut epochs = BTreeMap::new();
    let mut digests = BTreeMap::new();
    for id in ["domain-a", "domain-b", "domain-c", "domain-d"] {
        let (digest, epoch) = packages.activate_for_test(&make(id, "1.0.0")).unwrap();
        epochs.insert(id, epoch);
        digests.insert(id, digest);
    }
    assert_eq!(packages.epoch().unwrap(), 4);
    let status = packages.status().unwrap();
    assert_eq!(status["domains"].as_array().unwrap().len(), 4);
    // Every domain's asset is served under its own (domain_id, epoch, digest) concurrently.
    for id in ["domain-a", "domain-b", "domain-c", "domain-d"] {
        let bytes = packages
            .asset(id, epochs[id], &digests[id], "ui/web/page.mjs")
            .unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            format!("export const id = '{id}@1.0.0';")
        );
    }
    // Holding domain-a's read lock does NOT block deactivating/upgrading domain-b!
    let slot_a = packages.slot("domain-a");
    let _read_guard_a = slot_a.state.read().unwrap();
    let new_epoch = packages
        .deactivate(&digests["domain-b"], epochs["domain-b"], true, |_| Ok(()))
        .unwrap();
    assert_eq!(new_epoch, 5);
    // domain-a, domain-c, domain-d keep their original epochs valid and assets accessible.
    assert!(
        packages
            .check_epoch_for(Some("domain-a"), epochs["domain-a"])
            .is_ok()
    );
    assert!(
        packages
            .check_epoch_for(Some("domain-c"), epochs["domain-c"])
            .is_ok()
    );
    assert!(
        packages
            .check_epoch_for(Some("domain-d"), epochs["domain-d"])
            .is_ok()
    );
    assert!(
        packages
            .check_epoch_for(Some("domain-b"), epochs["domain-b"])
            .is_err()
    );
    assert!(
        packages
            .asset(
                "domain-b",
                epochs["domain-b"],
                &digests["domain-b"],
                "ui/web/page.mjs"
            )
            .is_none()
    );
    assert!(
        packages
            .asset(
                "domain-c",
                epochs["domain-c"],
                &digests["domain-c"],
                "ui/web/page.mjs"
            )
            .is_some()
    );
}

#[test]
fn installed_domain_can_resolve_an_exact_removed_factory_harness() {
    factory_bundle::initialize().unwrap();
    let mut harness = serde_json::from_str::<SourceDefinition>(include_str!(
        "../../../../kernel/core/harnesses/builtin-harness-zcode-managed-v3.json"
    ))
    .unwrap()
    .into_record()
    .unwrap();
    let historical_ref = "builtin-harness-zcode-managed:1";
    harness.id = historical_ref.into();
    harness.version = 1;
    let capability = SourceDefinition {
        r#type: "capability".into(),
        identity: "test.domain-capability".into(),
        revision: 1,
        name: "Historical reviewer capability".into(),
        scope: Scope::global(),
        refs: References::from([
            ("model_ref".into(), json!("builtin-model-glm-5-3:1")),
            ("harness_ref".into(), json!(historical_ref)),
            ("skills".into(), json!([])),
            ("tools".into(), json!([])),
        ]),
        data: json!({}),
    }
    .into_record()
    .unwrap();
    let bundle = ConfigurationBundle {
        bundle_version: "test".into(),
        types: BTreeMap::new(),
        usage_index: configuration_usage_index(std::slice::from_ref(&capability)).unwrap(),
        entries: vec![capability],
        archived_sources: Default::default(),
        defaults: json!({}),
        hash: String::new(),
    };
    let mut catalog = ProjectState {
        governance: vec![harness.clone()].into(),
        ..Default::default()
    };
    assert!(validate_domain_configuration("test.", &bundle, &[], None).is_err());
    assert!(validate_domain_configuration("test.", &bundle, &[], Some(&catalog)).is_err());
    let membership = json!({
        "kind":"harness", "generation":1, "template_key":historical_ref,
        "source_hash":template_source_hash(&harness),
    });
    catalog.governance.push(ConfigurationRecord {
        id: "test-membership".into(),
        r#type: "template_catalog_member".into(),
        definition_id: historical_ref.into(),
        content_hash: content_digest(&References::new(), &membership),
        refs: References::new(),
        data: membership,
        ..harness
    });
    assert!(validate_domain_configuration("test.", &bundle, &[], Some(&catalog)).is_ok());
}

#[test]
fn interrupted_domain_publication_recovers_registry_epoch_and_isolates_the_other_domain() {
    let data = tempfile::tempdir().unwrap();
    let packages = DomainPackages::open(data.path(), data.path()).unwrap();
    let install = |id: &str| {
        packages
            .activate_for_test(&archive(
                json!({"format":2,"id":id,"version":"1.0.0","domain_protocol":3,
                "requires":{},"extensions":{}}),
                &[("ui/web/page.mjs", b"export default 1")],
            ))
            .unwrap()
    };
    let (digest_a, epoch_a) = install("domain-a");
    let (digest_b, epoch_b) = install("domain-b");
    let aborted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        packages
            .deactivate(&digest_a, epoch_a, false, |_| {
                panic!("before registry commit")
            })
            .unwrap();
    }));
    assert!(aborted.is_err());
    assert_eq!(
        packages
            .pin_domain_epoch(Some("domain-b"), epoch_b)
            .unwrap(),
        epoch_b
    );
    assert_eq!(
        packages
            .pin_domain_epoch(Some("domain-a"), epoch_a)
            .unwrap(),
        epoch_a
    );

    let slot_a = packages.slot("domain-a");
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut state = slot_a.state.write().unwrap();
        let mut clock = packages.clock.write().unwrap();
        let mut db = packages.db.lock().unwrap();
        let tx = db.transaction().unwrap();
        tx.execute("DELETE FROM enabled_domains WHERE domain_id='domain-a'", [])
            .unwrap();
        tx.execute(
            "UPDATE domain_epoch_clock SET epoch=?1 WHERE singleton=1",
            [epoch_b + 1],
        )
        .unwrap();
        tx.commit().unwrap();
        *state = None;
        clock.epoch = 0;
        panic!("after registry commit and before publishing the new clock");
    }));
    assert!(interrupted.is_err());
    assert_eq!(
        packages
            .pin_domain_epoch(Some("domain-b"), epoch_b)
            .unwrap(),
        epoch_b
    );
    assert_eq!(packages.epoch().unwrap(), epoch_b + 1);
    assert!(
        packages
            .asset("domain-a", epoch_a, &digest_a, "ui/web/page.mjs")
            .is_none()
    );
    assert!(
        packages
            .asset("domain-b", epoch_b, &digest_b, "ui/web/page.mjs")
            .is_some()
    );
    let observed = packages.events_snapshot().unwrap();
    drop(packages);
    assert_eq!(
        DomainPackages::open(data.path(), data.path())
            .unwrap()
            .events_snapshot()
            .unwrap(),
        observed
    );
}

#[test]
fn managed_zip_is_pinned_not_copied_and_survives_archive_and_restart() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use ed25519_dalek::{Signer, SigningKey};
    devdesk_engineering::register();
    crate::factory_bundle::initialize().unwrap();
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let project = id();
    let source = SqliteStore::project_path(&root, &project).unwrap();
    let packages = DomainPackages::open(&root, &root).unwrap();
    let signing = SigningKey::from_bytes(&[43; 32]);
    let public = STANDARD.encode(signing.verifying_key().to_bytes());
    let worker = b"export const handlers = {};";
    let manifest = json!({
        "format":2,"id":"sample","version":"1","domain_protocol":3,"requires":{},"extensions":{},
        "runtime":{"entry":ENTRY,"handlers":{"sample.read":handler(None)}},"files":{ENTRY:digest(worker)}
    });
    let mut files = BTreeMap::from([
        (ENTRY.to_owned(), worker.to_vec()),
        (
            "manifest.json".into(),
            serde_json::to_vec(&manifest).unwrap(),
        ),
    ]);
    let hash = signature::canonical_payload_digest(&files);
    let message = [signature::SIGNING_DOMAIN, hash.as_bytes()].concat();
    files.insert(
        signature::SIGNATURE_FILE.into(),
        serde_json::to_vec(&json!({
            "algorithm":"ed25519","key_id":"test","publisher":"sample","public_key":public,
            "payload_digest":hash,"signature":STANDARD.encode(signing.sign(&message).to_bytes())
        }))
        .unwrap(),
    );
    let bytes = zip(files);
    let sha = digest(&bytes);
    let engine = Engine::new(
        Arc::new(SqliteStore::open_project(&root, &project).unwrap()),
        Arc::new(FileArtifacts::new(source.clone())),
        crate::noop_execution_adapters(&root).unwrap(),
    );
    Connection::open(source.join("project.sqlite3")).unwrap().execute(
        "INSERT INTO projects(id,title,workspace,execution_mode,concurrency,revision) VALUES(?1,'build','workspace','live',1,1)",[&project]).unwrap();
    let pin = engine
        .seal_material(&project, "release.zip", "domain-package", &bytes)
        .unwrap();
    assert!(
        packages
            .install_material(&engine, &pin, "untrusted")
            .is_err()
    );
    let untrusted_review = packages.review(&bytes).unwrap();
    packages.add_trusted_key("test", "sample", &public).unwrap();
    let review = packages.review(&bytes).unwrap();
    let stale = untrusted_review["review_digest"].as_str().unwrap();
    assert_ne!(stale, review["review_digest"]);
    for error in [
        packages.install_material(&engine, &pin, stale).unwrap_err(),
        packages
            .install_with_options(&bytes, Some(stale), false)
            .unwrap_err(),
    ] {
        assert_eq!(error.code, "domain_review_mismatch");
    }
    for _ in 0..2 {
        packages
            .install_material(&engine, &pin, review["review_digest"].as_str().unwrap())
            .unwrap();
    }
    {
        let db = packages.db.lock().unwrap();
        let (size,location):(u64,String)=db.query_row(
            "SELECT length(zip),location FROM domain_packages JOIN domain_package_archives USING(digest) WHERE digest=?",
            [&sha], |row|Ok((row.get(0)?,row.get(1)?))).unwrap();
        assert_eq!(size, 0);
        let stored: Value = serde_json::from_str(&location).unwrap();
        assert_eq!(stored["kind"], "material");
        assert_eq!(
            stored["delivery"],
            json!(engine.material_delivery(&pin).unwrap())
        );
        db.execute("INSERT INTO enabled_domains VALUES('sample',?,1)", [&sha])
            .unwrap();
        db.execute(
            "UPDATE domain_epoch_clock SET epoch=1,primary_domain='sample'",
            [],
        )
        .unwrap();
    }
    assert_eq!(packages.release_source("sample", &sha).unwrap(), bytes);
    assert!(packages.release_source("other", &sha).is_err());
    drop(engine);
    drop(packages);

    let pack = id();
    fs::create_dir_all(source.join("payloads/packs")).unwrap();
    let packed = source.join("payloads/packs").join(format!("{pack}.pack"));
    let db = Connection::open(source.join("project.sqlite3")).unwrap();
    let path: String = db
        .query_row(
            "SELECT relative_path FROM artifacts WHERE id=?",
            [&pin.material_id],
            |r| r.get(0),
        )
        .unwrap();
    fs::rename(source.join(path), &packed).unwrap();
    db.execute(
        "INSERT INTO payload_pack_objects(sha256,pack,offset,bytes) VALUES(?1,?2,0,?3)",
        params![sha, pack, bytes.len()],
    )
    .unwrap();
    drop(db);
    let restored = DomainPackages::open(&root, &root).unwrap();
    assert_eq!(
        restored.active_digest_for_test().unwrap().as_deref(),
        Some(sha.as_str())
    );
    assert_eq!(restored.release_source("sample", &sha).unwrap(), bytes);
    fs::write(&packed, vec![0; bytes.len()]).unwrap();
    assert!(restored.release_source("sample", &sha).is_err());
}

#[test]
fn a_request_unpacks_its_earlier_package_once_and_an_uninstalled_one_never() {
    let dir = tempfile::tempdir().unwrap();
    let packages = DomainPackages::open(dir.path(), dir.path()).unwrap();
    let install = |title: &str| {
        packages
            .install(&archive(
                json!({"format":2,"id":"cuts","title":title,"version":"1.0.0",
                    "domain_protocol":3,"requires":{}}),
                &[],
            ))
            .unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (first, second) = (install("first"), install("second"));
    let one = packages.earlier_package("cuts", &first).unwrap();
    let again = packages.earlier_package("cuts", &first).unwrap();
    assert!(Arc::ptr_eq(&one, &again));
    let other = packages.earlier_package("cuts", &second).unwrap();
    assert_eq!((&one.digest, &other.digest), (&first, &second));
    assert!(packages.earlier_package("other", &first).is_err());

    // However many revisions requests still use, only the latest are held.
    for n in 0..EARLIER_PACKAGES {
        let digest = install(&format!("more {n}"));
        packages.earlier_package("cuts", &digest).unwrap();
    }
    assert_eq!(packages.earlier.lock().unwrap().len(), EARLIER_PACKAGES);
    let reread = packages.earlier_package("cuts", &first).unwrap();
    assert!(!Arc::ptr_eq(&one, &reread));

    packages
        .registry_connection()
        .unwrap()
        .execute("DELETE FROM domain_packages WHERE digest=?", [&first])
        .unwrap();
    assert_eq!(
        packages.earlier_package("cuts", &first).err().unwrap().code,
        "service_revision_unavailable"
    );
}

/// History stays in the package, so its file count grows with every revision.
/// Only paths and content are checked, never how many files there are.
#[test]
fn versioned_catalogs_have_no_file_count_limit() {
    crate::factory_bundle::initialize().unwrap();
    let manifest = json!({"format":2,"id":"catalog-history","version":"1.0.0","domain_protocol":3,"requires":{}});
    let names: Vec<_> = (0..1500)
        .map(|i| format!("assets/config-{i}.json"))
        .collect();
    let mut files: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), b"{}".as_slice()))
        .collect();
    Package::read(&archive(manifest.clone(), &files), None).unwrap();
    files.push(("../outside.json", b"{}".as_slice()));
    assert!(Package::read(&archive(manifest, &files), None).is_err());
}

/// A package with one directory per service: each handler names its own module,
/// a missing or misplaced module is refused, and each service gets a code digest
/// of its own, so editing one service leaves the other's digests unchanged.
#[test]
fn services_in_their_own_directories_have_their_own_modules_and_digests() {
    let report = "services/report/handler.mjs";
    let query = "services/query/handler.mjs";
    let manifest = |query_entry: &str| {
        let mut handler_report = handler(None);
        handler_report["entry"] = json!(report);
        let mut handler_query = handler(None);
        handler_query["entry"] = json!(query_entry);
        let schema = json!({"type":"object"});
        json!({
            "format": 2, "id": "sample", "version": "1", "domain_protocol": 3,
            "businesses": [{"id":"daily","title":"Daily","services":[
                {"id":"sample.report","version":1},{"id":"sample.query","version":1}]}],
            "services": [
                {"id":"sample.report","version":1,"title":"Report","handler":"sample.report.process",
                 "modes":["none"],"input_schema":schema,"output_schema":schema},
                {"id":"sample.query","version":1,"title":"Query","handler":"sample.query.process",
                 "modes":["none"],"input_schema":schema,"output_schema":schema}],
            "runtime": {"entry": ENTRY, "handlers": {
                "sample.report.process": handler_report, "sample.query.process": handler_query}},
        })
    };
    let read = |manifest: Value, query_body: &[u8]| {
        Package::read(
            &archive(
                manifest,
                &[
                    (report, b"export const handlers = {};"),
                    (query, query_body),
                ],
            ),
            None,
        )
    };
    let before = read(manifest(query), b"export const handlers = {1:1};").unwrap();
    let after = read(manifest(query), b"export const handlers = {1:2};").unwrap();
    let (old, new) = (
        super::service_upgrade::service_digests(&before),
        super::service_upgrade::service_digests(&after),
    );
    assert_eq!(old["sample.report:1"], new["sample.report:1"]);
    assert_eq!(old["sample.report:1"]["entry"], report);
    assert_eq!(
        old["sample.query:1"]["contract_sha256"],
        new["sample.query:1"]["contract_sha256"]
    );
    assert_ne!(
        old["sample.query:1"]["code_sha256"],
        new["sample.query:1"]["code_sha256"]
    );
    // Only the untouched service may keep running through a switch.
    assert_eq!(
        super::service_upgrade::steady(&before, &after),
        vec!["sample.report:1"]
    );
    assert_eq!(super::service_upgrade::steady(&before, &before).len(), 2);
    assert_eq!(
        before
            .runtime()
            .unwrap()
            .entries()
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        vec![query, report]
    );
    // The module must be in the package and under services/.
    let missing = Package::read(
        &archive(manifest(query), &[(report, b"export const handlers = {};")]),
        None,
    );
    assert!(missing.is_err_and(|e| e.message.contains("不在包内")));
    assert!(read(manifest("runtime/query.mjs"), b"").is_err());
}

/// A change to a service has to name the entity type its saved records already have, and the
/// designer sees only this baseline: a guessed type would orphan every record of the live service.
#[test]
fn the_baseline_of_a_change_states_what_the_service_already_reads_and_keeps() {
    let report = "services/report/handler.mjs";
    let mut worker = handler(None);
    worker["entry"] = json!(report);
    let schema = json!({"type":"object"});
    let types = br#"{"sample.sequence:1":{"name":"Sequence","schema":{"type":"object"}}}"#;
    let operations = json!({
        "load": {"kind":"query","target":"query.domain.entity","effect":"state_get",
            "fixed":{"type_ref":"sample.sequence:1"}},
        "save": {"kind":"command","target":"domain.entity.put","effect":"state_put",
            "fixed":{"type_ref":"sample.sequence:1"}}});
    let bytes = archive(
        json!({
            "format": 2, "id": "sample", "version": "1.0.0", "domain_protocol": 3,
            "requires": {"rpc": ["query.domain.entity", "domain.entity.put"]},
            "entity_types": "configurations/entity-types/sample.json",
            "services": [{"id":"sample.report","version":1,"title":"Report",
                "handler":"sample.report.process","modes":["none"],
                "input_schema":schema,"output_schema":schema,"operations":operations}],
            "runtime": {"entry": ENTRY, "handlers": {"sample.report.process": worker}},
        }),
        &[
            (report, b"export const handlers = {};"),
            ("configurations/entity-types/sample.json", types),
        ],
    );
    let dir = tempfile::tempdir().unwrap();
    let packages = DomainPackages::open(dir.path(), dir.path()).unwrap();
    let digest = packages.install(&bytes).unwrap()["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    let baseline = packages.extension_targets("", Some(&digest)).unwrap();
    let service = &baseline["services"][0];
    assert_eq!(service["operations"], operations);
    // Which function serves it is an implementation detail of the package.
    assert!(service.get("handler").is_none());
}

/// The SDK computes the same two digests per service as the Host
/// (`sdk/domain/lib/service-digests.mjs`), so its R10 report and the Host's
/// `unchanged_services` check agree. Both sides run the shared case table.
#[test]
fn service_digests_agree_with_the_sdk_case_table() {
    let table: Value = serde_json::from_str(include_str!(
        "../../../../sdk/domain/tests/fixtures/service-digests.json"
    ))
    .unwrap();
    for case in table["cases"].as_array().unwrap() {
        let files: Vec<(String, Vec<u8>)> = case["files"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, body)| (name.clone(), body.as_str().unwrap().as_bytes().to_vec()))
            .collect();
        let extra: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(name, body)| (name.as_str(), body.as_slice()))
            .collect();
        let package = Package::read(&archive(case["manifest"].clone(), &extra), None).unwrap();
        assert_eq!(
            super::service_upgrade::service_digests(&package),
            case["expected"],
            "{}",
            case["name"]
        );
    }
}

#[test]
fn an_install_racing_a_managed_switch_cannot_change_the_reviewed_digest() {
    let dir = tempfile::tempdir().unwrap();
    let packs = DomainPackages::open(dir.path(), dir.path()).unwrap();
    let bytes = |title: &str| {
        archive(
            json!({"format":2,"id":"cuts","title":title,
        "version":"1.0.0","domain_protocol":3,"requires":{}}),
            &[],
        )
    };
    let install = |title: &str| {
        packs.install(&bytes(title)).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let old = install("first");
    let next = install("second");
    let initial = packs.epoch().unwrap();
    let epoch = packs
        .activate(&old, initial, |_| Ok(()), |_| Ok(()))
        .unwrap();
    // Insert a managed fence after the direct path's optimistic epoch check.
    let race = packs.activate(
        &next,
        epoch,
        |_| packs.release_gate("cuts", "cut-1", None),
        |_| Ok(()),
    );
    assert_eq!(race.unwrap_err().code, "domain_busy");
    let used = packs
        .activate_for_release(&next, epoch, Some("cut-1"), |_| Ok(()), |_| Ok(()))
        .unwrap();
    packs.finish_release("cuts", "cut-1").unwrap();
    assert!(packs.activate(&old, epoch, |_| Ok(()), |_| Ok(())).is_err());
    let rollback = packs.activate(&old, used, |_| Ok(()), |_| Ok(())).unwrap();
    drop(packs);
    let packs = DomainPackages::open(dir.path(), dir.path()).unwrap();
    let rows = packs.installed().unwrap();
    let row = |key: &str| {
        rows.as_array()
            .unwrap()
            .iter()
            .find(|e| e["digest"] == key)
            .unwrap()
            .clone()
    };
    assert_eq!(row(&old)["activation"]["epoch"], rollback);
    assert_eq!(row(&old)["activation"]["previous_digest"], next);
    assert_eq!(row(&next)["activation"]["release"], "cut-1");
    assert_eq!(row(&next)["activation"]["source"], "managed");
    assert_eq!(row(&next)["installation"]["review_verified"], false);
    let count: i64 = packs
        .registry_connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM domain_package_history WHERE action='activate'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 3);
}
