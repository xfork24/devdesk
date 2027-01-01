//! Contracts for Profile-only permissions, owned installation inputs and Workflow scheduling.
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
use devdesk_adapters::{
    FileArtifacts, SqliteStore, compose_execution_recipe,
    permission_profiles::compile_permission_profiles,
};
use devdesk_core::*;
use devdesk_domain::*;
use serde_json::json;
use std::sync::Arc;
fn engine(path: &std::path::Path, bind: bool) -> Engine {
    let engine = Engine::new(
        Arc::new(SqliteStore::open(path).unwrap()),
        Arc::new(FileArtifacts::new(path.into())),
        runtime::adapters(),
    );
    engine.bootstrap().unwrap();
    if bind {
        runtime::bind_default_permissions(&engine);
    }
    engine
}
#[test]
fn factory_retires_detailed_sources_and_compiles_the_remaining_default_closure() {
    let directory = tempfile::tempdir().unwrap();
    let engine = engine(directory.path(), true);
    let state = engine.store.snapshot().unwrap();
    let retired: Vec<SourceDefinition> = serde_json::from_str(include_str!(
        "../../../tests/fixtures/configuration/retired-engineering.json"
    ))
    .unwrap();
    for source in retired {
        assert!(
            state
                .configuration(&source_reference(&source.identity, source.revision).unwrap())
                .is_err()
        );
    }
    let defaults = engine.configuration_defaults(None).unwrap();
    let bindings = serde_json::from_value(defaults["role_agent_bindings"].clone()).unwrap();
    for key in ["workflow_ref", "task_workflow_ref"] {
        let plan = engine
            .compile_configured_workflow(
                &state,
                state
                    .configuration(defaults[key].as_str().unwrap())
                    .unwrap(),
                &Scope::global(),
                Some(&bindings),
            )
            .unwrap();
        assert!(!plan.definitions.is_empty());
    }
    standard_snapshot(
        &state,
        defaults["standard_ref"].as_str().unwrap(),
        &Scope::global(),
    )
    .unwrap();
}
#[test]
fn task_steps_freeze_matching_harness_and_sandbox_profiles() {
    let directory = tempfile::tempdir().unwrap();
    let engine = engine(directory.path(), true);
    let state = engine.store.snapshot().unwrap();
    let defaults = engine.configuration_defaults(None).unwrap();
    let workflow = state
        .configuration(defaults["task_workflow_ref"].as_str().unwrap())
        .unwrap();
    let bindings = serde_json::from_value(defaults["role_agent_bindings"].clone()).unwrap();
    let plan = engine
        .compile_configured_workflow(&state, workflow, &Scope::global(), Some(&bindings))
        .unwrap();
    for (step, harness) in [
        ("tests", "builtin-permission-harness-full-access:2"),
        ("implementation", "builtin-permission-harness-full-access:2"),
    ] {
        let lock = &plan.permission_locks[&format!("{}:{step}", workflow.id)];
        assert_eq!(lock.harness.profile.id, harness);
        assert_eq!(
            lock.sandbox.profile.id,
            "builtin-permission-sandbox-full-access:2"
        );
        let scope = compile_permission_profiles(&state, lock, None)
            .unwrap()
            .scope;
        assert_eq!(scope.writable_paths, vec!["."]);
        assert!(scope.read_only_paths.is_empty());
    }
    let review = &plan.permission_locks[&format!("{}:review", workflow.id)];
    assert_eq!(
        review.harness.profile.id,
        "builtin-permission-harness-read-only:2"
    );
    assert_eq!(
        review.sandbox.profile.id,
        "builtin-permission-sandbox-read-only:1"
    );
    let scope = compile_permission_profiles(&state, review, None)
        .unwrap()
        .scope;
    assert!(scope.writable_paths.is_empty());
    assert_eq!(scope.read_only_paths, vec!["."]);
    assert!(state.governance.iter().all(|r| {
        ![
            "permission_context",
            "runtime_resource",
            "orchestration_policy",
        ]
        .contains(&r.r#type.as_str())
    }));
    assert!(defaults.get("permission_context_ref").is_none());
    assert!(defaults.get("runtime_resources").is_none());
}
#[test]
fn explicit_profiles_replace_defaults_without_requiring_a_default_binding() {
    let directory = tempfile::tempdir().unwrap();
    let engine = engine(directory.path(), false);
    let state = engine.store.snapshot().unwrap();
    let before = state.governance.len();
    let selection = ExecutionPermissionSelection {
        sandbox_ref: "builtin-sandbox-docker:5".into(),
        harness: PermissionSelection::Profile {
            permission_revision_id: "builtin-permission-harness-read-only:2".into(),
        },
        sandbox: PermissionSelection::Profile {
            permission_revision_id: "builtin-permission-sandbox-full-access:2".into(),
        },
    };
    let lock =
        resolve_permission_lock(&state, "builtin-harness-codex-managed:2", &selection).unwrap();
    let permissions = compile_permission_profiles(&state, &lock, None).unwrap();
    validate_frozen_permissions(&state, &permissions).unwrap();
    assert!(permissions.scope.writable_paths.is_empty());
    assert_eq!(state.governance.len(), before);
}
#[test]
fn workflow_snapshot_contains_scheduling_and_selected_profiles() {
    let directory = tempfile::tempdir().unwrap();
    let engine = engine(directory.path(), true);
    let state = engine.store.snapshot().unwrap();
    let defaults = engine.configuration_defaults(None).unwrap();
    let snapshot = resolve_standard_sources(
        &state,
        &[defaults["task_workflow_ref"].as_str().unwrap().into()],
        &Scope::global(),
    )
    .unwrap();
    let workflow = snapshot
        .nodes
        .iter()
        .find(|n| n.kind == "workflow")
        .unwrap();
    assert_eq!(workflow.content["scheduling"]["max_concurrency"], 8);
    assert_eq!(
        workflow.content["scheduling"]["agent"]["max_turns_per_wakeup"],
        8
    );
    assert!(
        snapshot
            .nodes
            .iter()
            .any(|n| n.kind == "permission_profile")
    );
    for kind in [
        "permission_context",
        "runtime_resource",
        "orchestration_policy",
    ] {
        assert!(
            SourceDefinition {
                r#type: kind.into(),
                identity: "removed".into(),
                revision: 1,
                name: "Removed".into(),
                scope: Scope::global(),
                refs: References::new(),
                data: json!({})
            }
            .into_record()
            .is_err()
        );
    }
}
#[test]
fn installation_version_and_sandbox_inputs_both_determine_composed_content() {
    let directory = tempfile::tempdir().unwrap();
    let engine = engine(directory.path(), false);
    let state = engine.store.snapshot().unwrap();
    let mut harness = state
        .configuration("builtin-harness-codex-managed:2")
        .unwrap()
        .clone();
    let mut sandbox = state
        .configuration("builtin-sandbox-docker:5")
        .unwrap()
        .clone();
    let original = compose_execution_recipe(&harness, &sandbox).unwrap();
    assert!(original.files[0].content.contains("@openai/codex@0.167.0"));
    harness.data["runtime_version"] = json!("0.167.1");
    let different = compose_execution_recipe(&harness, &sandbox).unwrap();
    assert_ne!(original.recipe_digest(), different.recipe_digest());
    assert_eq!(original.native_releases, different.native_releases);
    sandbox.data["build"]["packages"]
        .as_array_mut()
        .unwrap()
        .push(json!("git"));
    assert_ne!(
        different.recipe_digest(),
        compose_execution_recipe(&harness, &sandbox)
            .unwrap()
            .recipe_digest()
    );
    sandbox.data["build"]["base_image"] = json!("node:latest");
    assert!(compose_execution_recipe(&harness, &sandbox).is_err());
}

#[test]
fn a_sandbox_can_pin_python_packages_for_agent_tools() {
    let directory = tempfile::tempdir().unwrap();
    let engine = engine(directory.path(), false);
    let state = engine.store.snapshot().unwrap();
    let harness = state
        .configuration("builtin-harness-pi-managed:2")
        .unwrap()
        .clone();
    let mut sandbox = state
        .configuration("builtin-sandbox-docker:5")
        .unwrap()
        .clone();
    // The factory sandbox carries packages of its own; start from one without.
    sandbox.data["build"]
        .as_object_mut()
        .unwrap()
        .remove("python_packages");
    let plain = compose_execution_recipe(&harness, &sandbox).unwrap();
    assert!(!plain.files[0].content.contains("pip"));
    sandbox.data["build"]["python_packages"] = json!(["jsonschema==4.23.0"]);
    let pinned = compose_execution_recipe(&harness, &sandbox).unwrap();
    let dockerfile = &pinned.files[0].content;
    assert!(dockerfile.contains("python3-pip"), "{dockerfile}");
    assert!(
        dockerfile
            .contains("pip install --no-cache-dir --break-system-packages jsonschema==4.23.0"),
        "{dockerfile}"
    );
    assert_ne!(plain.recipe_digest(), pinned.recipe_digest());
    for invalid in ["jsonschema", "jsonschema>=4", "--index-url=x", "a==1 b==2"] {
        sandbox.data["build"]["python_packages"] = json!([invalid]);
        assert!(
            compose_execution_recipe(&harness, &sandbox).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn the_rust_sandbox_adds_a_pinned_toolchain_to_the_common_image() {
    let directory = tempfile::tempdir().unwrap();
    let engine = engine(directory.path(), false);
    let state = engine.store.snapshot().unwrap();
    let harness = state
        .configuration("builtin-harness-codex-managed:2")
        .unwrap()
        .clone();
    let recipe = |sandbox: &ConfigurationRecord| compose_execution_recipe(&harness, sandbox);
    let common = recipe(state.configuration("builtin-sandbox-docker:5").unwrap()).unwrap();
    assert!(!common.files[0].content.contains("rustup"));
    let mut sandbox = state
        .configuration("builtin-sandbox-docker:5")
        .unwrap()
        .clone();
    let record: serde_json::Value = serde_json::from_str(include_str!(
        "../../../kernel/engineering/sandboxes/engineering-sandbox-docker-rust-v2.json"
    ))
    .unwrap();
    sandbox.data = record["data"].clone();
    let rust = recipe(&sandbox).unwrap();
    let (common, rust) = (&common.files[0].content, &rust.files[0].content);
    // The common layers come first, so the larger image shares them.
    let shared = common.split("USER 1000:1000").next().unwrap();
    assert!(rust.starts_with(shared), "{rust}");
    let pinned = include_str!("../../../rust-toolchain.toml");
    let channel = sandbox.data["build"]["rust"]["toolchain"].as_str().unwrap();
    assert!(pinned.contains(&format!("channel = \"{channel}\"")));
    for part in [
        channel,
        "rustfmt",
        "clippy",
        "/.cargo/config.toml",
        "local-registry",
    ] {
        assert!(rust.contains(part), "{part}: {rust}");
    }
    for invalid in ["stable", "1.99", "1.99.1 --force", ""] {
        let mut changed = sandbox.clone();
        changed.data["build"]["rust"]["toolchain"] = json!(invalid);
        assert!(recipe(&changed).is_err(), "{invalid}");
    }
}

/// OpenCode fetches ripgrep on its first search, which a sandbox without a way
/// out can never do: every search of a whole run failed. The image carries it.
#[test]
fn the_factory_sandbox_carries_the_search_tool_harnesses_would_download() {
    let directory = tempfile::tempdir().unwrap();
    let engine = engine(directory.path(), false);
    let state = engine.store.snapshot().unwrap();
    let defaults: serde_json::Value =
        serde_json::from_str(include_str!("../../../kernel/core/defaults.json")).unwrap();
    let recipe = compose_execution_recipe(
        state
            .configuration("builtin-harness-opencode-managed:2")
            .unwrap(),
        state
            .configuration(defaults["sandbox_ref"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    assert!(recipe.files[0].content.contains(" ripgrep "));
}

#[test]
fn new_harness_install_inputs_preserve_factory_recipe_digests() {
    let directory = tempfile::tempdir().unwrap();
    let engine = engine(directory.path(), false);
    let state = engine.store.snapshot().unwrap();
    // The digests pin how a recipe is composed, so the sandbox is a fixed input here
    // and not the factory one, whose packages change with its revisions.
    let mut sandbox = state
        .configuration("builtin-sandbox-docker:5")
        .unwrap()
        .clone();
    sandbox.data["build"] = json!({
        "base_image": "node:24.13.0-bookworm-slim@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f",
        "packages": ["ca-certificates", "bubblewrap", "python3"],
        "files": []
    });
    for (id, expected) in [
        (
            "builtin-harness-codex-managed:2",
            "1ed54a1a75797c030eca0d1047a54e8021dbc1a3889a1df573c810a23a575f57",
        ),
        (
            "builtin-harness-dsh-multi-provider:3",
            "afb2ecb95f1562a197d9d2f5cabc2d6a10409a5d26d2c475e955b141b90546e2",
        ),
        (
            "builtin-harness-pi-managed:2",
            "a04608bc0d75d6fc218bf13ebe78a8cf3caf8fa9207d1c67fadd51afe857f0ed",
        ),
    ] {
        let harness = state.configuration(id).unwrap();
        assert_eq!(
            compose_execution_recipe(harness, &sandbox)
                .unwrap()
                .recipe_digest(),
            expected,
            "{id}"
        );
    }
}

#[test]
fn zcode_cli_recipe_locks_the_source_and_rejects_mixed_install_modes() {
    let directory = tempfile::tempdir().unwrap();
    let state = engine(directory.path(), false).store.snapshot().unwrap();
    let sandbox = state.configuration("builtin-sandbox-docker:5").unwrap();
    let mut harness = serde_json::from_str::<SourceDefinition>(include_str!(
        "../../../kernel/core/harnesses/builtin-harness-zcode-managed-v3.json"
    ))
    .unwrap()
    .into_record()
    .unwrap();
    let recipe = compose_execution_recipe(&harness, sandbox).unwrap();
    let dockerfile = &recipe.files[0].content;
    let source = &harness.data["installation"]["zcode_cli_source"];
    assert!(dockerfile.contains(source["commit"].as_str().unwrap()));
    assert!(dockerfile.contains(source["sha256"].as_str().unwrap()));
    assert!(
        recipe
            .files
            .iter()
            .any(|file| file.path == "zcode/build-cli.sh")
    );
    assert!(recipe.image.is_none());
    harness.data["installation"]["package"] = json!("zcode-app-cli");
    assert!(compose_execution_recipe(&harness, sandbox).is_err());
}

#[test]
fn harness_install_options_are_typed_and_contribute_to_recipe_identity() {
    let directory = tempfile::tempdir().unwrap();
    let engine = engine(directory.path(), false);
    let state = engine.store.snapshot().unwrap();
    let sandbox = state.configuration("builtin-sandbox-docker:5").unwrap();
    let mut harness = state
        .configuration("builtin-harness-pi-managed:2")
        .unwrap()
        .clone();
    harness.data["installation"]["npm_options"] = json!({
        "version":"11.16.0","include_optional":true,"allow_scripts":["@minimax-ai/code","better-sqlite3"]
    });
    let npm = compose_execution_recipe(&harness, sandbox).unwrap();
    let dockerfile = &npm.files[0].content;
    assert!(dockerfile.contains("npm@11.16.0"));
    assert!(dockerfile.contains("\"--strict-allow-scripts\",\"--include=optional\",\"--allow-scripts=@minimax-ai/code,better-sqlite3\""));
    harness.data["installation"]["npm_options"]["version"] = json!("11.16.1");
    let updated = compose_execution_recipe(&harness, sandbox).unwrap();
    assert_ne!(updated.recipe_digest(), npm.recipe_digest());
    assert!(updated.files[0].content.contains("npm@11.16.1"));
    assert!(
        updated.files[0]
            .content
            .contains("npm config get strict-allow-scripts")
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let bin = directory.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        for (name, body) in [
            (
                "npm",
                "#!/bin/sh\nif [ \"$1 $2\" = 'config get' ]; then /bin/cat \"$RECIPE_TEST_ROOT/capability\"; elif [ \"$4\" = '--strict-allow-scripts' ]; then echo installed > \"$RECIPE_TEST_ROOT/installed\"; fi\n",
            ),
            ("rm", "#!/bin/sh\nexit 0\n"),
            ("find", "#!/bin/sh\nexit 0\n"),
        ] {
            let path = bin.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let install: Vec<String> = updated.files[0]
            .content
            .lines()
            .find_map(|line| line.strip_prefix("RUN [").map(|line| format!("[{line}")))
            .map(|line| serde_json::from_str(&line).unwrap())
            .unwrap();
        for (capability, supported) in [("undefined", false), ("false", true)] {
            std::fs::write(directory.path().join("capability"), capability).unwrap();
            let result = std::process::Command::new(&install[0])
                .args(&install[1..])
                .env("PATH", &bin)
                .env("RECIPE_TEST_ROOT", directory.path())
                .output()
                .unwrap();
            assert_eq!(
                result.status.success(),
                supported,
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert_eq!(directory.path().join("installed").exists(), supported);
        }
    }
    harness.data["installation"]["npm_options"]["version"] = json!("11.16.1;echo unsafe");
    assert!(compose_execution_recipe(&harness, sandbox).is_err());
    harness.data["installation"]["npm_options"]["version"] = json!("11.16.0");
    harness.data["installation"]["npm_options"]["allow_scripts"] =
        json!(["@scope/name,--ignore-scripts"]);
    assert!(compose_execution_recipe(&harness, sandbox).is_err());

    let installation = harness.data["installation"].as_object_mut().unwrap();
    installation.remove("package");
    installation.remove("npm_options");
    installation.insert("container_releases".into(), json!({
        "amd64":{"url":"https://example.org/amd64.tar.gz","sha256":"a".repeat(64),"member":"bin/pi"},
        "arm64":{"url":"https://example.org/arm64.tar.gz","sha256":"b".repeat(64),"member":"bin/pi"}
    }));
    let archive = compose_execution_recipe(&harness, sandbox).unwrap();
    assert!(archive.files[0].content.contains("ARG TARGETARCH"));
    assert_ne!(archive.recipe_digest(), npm.recipe_digest());
    harness.data["installation"]["container_releases"]["amd64"]["sha256"] = json!("c".repeat(64));
    let changed = compose_execution_recipe(&harness, sandbox).unwrap();
    assert_ne!(archive.recipe_digest(), changed.recipe_digest());
    harness.data["installation"]["container_releases"]["arm64"]["member"] = json!("../pi");
    assert!(compose_execution_recipe(&harness, sandbox).is_err());
}

#[test]
#[ignore = "requires an explicit native Codex binary and a dedicated DEVDESK_RUNTIME_CACHE; no OAuth/model calls"]
fn native_login_asset_is_shared_and_recovered_without_downloading_or_sharing_credentials() {
    use devdesk_adapters::GlobalStore;
    use sha2::{Digest, Sha256};
    let binary = std::env::var("DEVDESK_TEST_CODEX_BINARY").expect("explicit native Codex binary");
    assert!(
        std::env::var_os("DEVDESK_RUNTIME_CACHE").is_some(),
        "dedicated cache required"
    );
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let setup = |path: &std::path::Path| {
        let store = Arc::new(GlobalStore::open(path).unwrap());
        let e = Engine::new(
            store.clone(),
            Arc::new(FileArtifacts::new(path.into())),
            runtime::adapters(),
        );
        e.bootstrap().unwrap();
        store
    };
    let a = setup(first.path());
    let b = setup(second.path());
    let (_, recipe) = a.default_execution_recipe(HarnessProvider::Codex).unwrap();
    let release =
        &recipe.native_releases[&format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH)];
    a.register_runtime(RuntimeRegistration {
        key: RuntimeKey {
            provider: HarnessProvider::Codex,
            version: recipe.version,
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
        },
        artifact: RuntimeArtifact::Executable {
            canonical_path: binary.clone(),
            sha256: format!("{:x}", Sha256::digest(std::fs::read(&binary).unwrap())),
        },
        source: release.url.clone(),
        license: "Apache-2.0".into(),
    })
    .unwrap();
    let events = std::sync::Mutex::new(Vec::new());
    let installed = a
        .prepare_codex_auth(|phase| events.lock().unwrap().push(phase.to_owned()))
        .unwrap();
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|phase| phase.contains("复用已有"))
    );
    let reused = a
        .prepare_codex_auth(|phase| assert!(!phase.contains("下载")))
        .unwrap();
    assert_eq!(installed.id, reused.id);
    assert_eq!(installed.artifact, reused.artifact);
    let shared = b
        .prepare_codex_auth(|phase| assert!(!phase.contains("下载")))
        .unwrap();
    assert_eq!(installed.artifact, shared.artifact);
    let conn = rusqlite::Connection::open(second.path().join("global.sqlite3")).unwrap();
    conn.execute("DELETE FROM runtime_installations", [])
        .unwrap();
    let recovered = b
        .prepare_codex_auth(|phase| assert!(!phase.contains("下载")))
        .unwrap();
    assert_eq!(installed.artifact, recovered.artifact);
    assert!(!second.path().join("credentials/codex/auth.json").exists());
    assert!(a.prepare_codex_auth_cancellable(|_| {}, &|| true).is_err());
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        let RuntimeArtifact::Executable { canonical_path, .. } = installed.artifact else {
            panic!("native installation must be executable");
        };
        let permissions = fs::metadata(&canonical_path).unwrap().permissions();
        fs::set_permissions(&canonical_path, fs::Permissions::from_mode(0o600)).unwrap();
        let result = a.prepare_codex_auth(|_| {});
        fs::set_permissions(&canonical_path, permissions).unwrap();
        assert_eq!(result.unwrap_err().message, "运行时文件不可执行");
    }
}

#[test]
fn project_step_profile_can_restrict_a_global_harness_without_rebinding_it() {
    let directory = tempfile::tempdir().unwrap();
    let engine = engine(directory.path(), true);
    let mut state = engine.store.snapshot().unwrap();
    let defaults = engine.configuration_defaults(None).unwrap();
    let mut profile = state
        .configuration("builtin-permission-harness-read-only:2")
        .unwrap()
        .source();
    profile.identity = "local-read-only".into();
    profile.revision = 1;
    profile.scope = Scope::project("local");
    state.governance.push(profile.into_record().unwrap());
    let mut workflow = state
        .configuration(defaults["task_workflow_ref"].as_str().unwrap())
        .unwrap()
        .source();
    workflow.identity = "local-workflow".into();
    workflow.revision = 1;
    workflow.scope = Scope::project("local");
    let step = workflow.data["steps"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|step| step["key"] == "tests")
        .unwrap();
    step["harness_permission_ref"] = json!("local-read-only:1");
    let workflow = workflow.into_record().unwrap();
    let bindings = serde_json::from_value(defaults["role_agent_bindings"].clone()).unwrap();
    let plan = engine
        .compile_configured_workflow(&state, &workflow, &Scope::project("local"), Some(&bindings))
        .unwrap();
    let lock = &plan.permission_locks[&format!("{}:tests", workflow.id)];
    assert_eq!(lock.harness.profile.id, "local-read-only:1");
    assert!(
        compile_permission_profiles(&state, lock, None)
            .unwrap()
            .scope
            .writable_paths
            .is_empty()
    );
    assert!(
        engine
            .compile_configured_workflow(
                &state,
                &workflow,
                &Scope::project("other"),
                Some(&bindings)
            )
            .is_err()
    );
}

#[test]
fn frozen_materialization_uses_its_sandbox_after_the_project_default_changes() {
    let directory = tempfile::tempdir().unwrap();
    let engine = engine(directory.path(), false);
    let state = engine.store.snapshot().unwrap();
    let harness = state
        .configuration("builtin-harness-codex-managed:2")
        .unwrap()
        .clone();
    let sandbox = state.configuration("builtin-sandbox-docker:5").unwrap();
    let expected = compose_execution_recipe(&harness, sandbox)
        .unwrap()
        .recipe_digest();
    let mut source = sandbox.source();
    source.identity = "later-sandbox".into();
    source.data["build"]["packages"] = json!(["ca-certificates", "bubblewrap", "git"]);
    let sandbox = source.into_record().unwrap();
    engine
        .store
        .seed_fixture_state(None, &mut |state| {
            state.governance.push(sandbox.clone());
            let source = state
                .governance
                .iter_mut()
                .find(|r| r.r#type == "template_catalog_state")
                .unwrap();
            source.data["defaults"]["sandbox_ref"] = json!(sandbox.id);
            source.content_hash = content_digest(&source.refs, &source.data);
            source.revision += 1;
            Ok(serde_json::Value::Null)
        })
        .unwrap();
    let resources = runtime::ResourceFixture {
        store: engine.store.as_ref(),
    };
    let result = engine
        .materialize_harness_in_sandbox(&resources, &harness, "builtin-sandbox-docker:5")
        .unwrap();
    assert_eq!(result.recipe_digest.as_deref(), Some(expected.as_str()));
    let state = engine.store.snapshot().unwrap();
    let receipt = state
        .governance
        .iter()
        .find(|r| r.r#type == "harness_materialization")
        .unwrap();
    assert_eq!(receipt.data["sandbox_ref"], "builtin-sandbox-docker:5");
}
