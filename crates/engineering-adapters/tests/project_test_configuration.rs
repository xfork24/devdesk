use devdesk_core::id;
use devdesk_domain::*;
use devdesk_engineering::{ports::Git, *};
use devdesk_engineering_adapters::CliGit;
use serde_json::json;
use std::{fs, path::Path, process::Command};

// The packaged runtime and catalog without any Web build dependency. Regenerate with
// `python3 plugins/software-development/build.py --runtime-only <path>` after a format change.
const SOFTWARE_DOMAIN_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/domain-packages/software-development-current.zip");

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@localhost",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-C",
        ])
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}
fn repository_fixture(
    files: &[(&str, &str)],
) -> (tempfile::TempDir, Id, std::path::PathBuf, String) {
    let root = tempfile::tempdir().unwrap();
    let project = id();
    let (repo, head) = seed_repository(root.path(), &project, files);
    (root, project, repo, head)
}

fn seed_repository(
    root: &Path,
    project: &str,
    files: &[(&str, &str)],
) -> (std::path::PathBuf, String) {
    let repo = root.join("projects").join(project).join("repository");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    for (file, content) in files {
        let path = repo.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--allow-empty", "-m", "Test manifests"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    // Discovery must use the selected branch, not uncommitted files or another HEAD.
    git(&repo, &["checkout", "-b", "other"]);
    fs::write(
        repo.join("package.json"),
        r#"{"scripts":{"test":"exit 99"}}"#,
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "Unselected branch"]);
    (repo, head)
}

fn discover(files: &[(&str, &str)]) -> VerificationDiscovery {
    let (root, project, _, head) = repository_fixture(files);
    let detection = CliGit::new(root.path())
        .unwrap()
        .discover_project_tests(&project, "main")
        .unwrap();
    detection.configuration.validate().unwrap();
    assert_eq!(detection.revision.as_deref(), Some(head.as_str()));
    assert!(
        detection
            .configuration
            .regression
            .as_ref()
            .is_none_or(|r| r.image.is_empty())
    );
    detection
}
#[test]
fn missing_repository_and_empty_repository_have_executable_default_recipes() {
    let root = tempfile::tempdir().unwrap();
    let adapter = CliGit::new(root.path()).unwrap();
    let detection = adapter.discover_project_tests(&id(), "main").unwrap();
    detection.configuration.validate().unwrap();
    assert_eq!(detection.source, "unconfigured");
    let empty = discover(&[]);
    assert_eq!(empty.configuration, VerificationConfiguration::default());
    assert!(empty.configuration.regression.is_none());
}
#[test]
fn package_test_script_is_read_without_running_it_and_placeholders_fall_back() {
    let result = discover(&[(
        "package.json",
        r#"{"scripts":{"test":"echo do-not-execute && node --test"}}"#,
    )]);
    assert_eq!(result.source, "repository");
    assert_eq!(result.files, ["package.json"]);
    assert_eq!(
        result
            .configuration
            .regression
            .unwrap()
            .command
            .unwrap()
            .argv,
        ["npm", "test"]
    );
    for content in [
        r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#,
        "{broken",
    ] {
        assert_eq!(
            discover(&[("package.json", content)]).source,
            "unconfigured"
        );
    }
}
#[test]
fn python_configuration_selects_unittest_or_existing_pytest() {
    let fallback = discover(&[("pyproject.toml", "[project]\nname = 'fixture'\n")]);
    assert_eq!(
        fallback.configuration.independent_runner,
        TestRunner::PythonUnittest
    );
    assert_eq!(
        fallback.configuration.independent_runner,
        TestRunner::PythonUnittest
    );
    let suite = discover(&[("tests/test_behavior.py", "import unittest")]);
    assert_eq!(suite.source, "repository");
    assert_eq!(
        suite.configuration.regression.unwrap().files,
        ["tests/test_behavior.py"]
    );
    let pytest = discover(&[(
        "pyproject.toml",
        "[tool.pytest.ini_options]\ntestpaths = ['tests']",
    )]);
    assert_eq!(
        pytest
            .configuration
            .regression
            .unwrap()
            .command
            .unwrap()
            .argv,
        ["python3", "-m", "pytest"]
    );
    assert_eq!(
        pytest.configuration.independent_runner,
        TestRunner::PythonUnittest
    );
}
#[test]
fn explicit_repository_configuration_overrides_conventions_without_machine_specific_images() {
    let configuration = VerificationConfiguration {
        regression: Some(VerificationRecipe {
            runner: TestRunner::NodeTest,
            files: vec!["tests/example.test.mjs".into()],
            image: format!("sha256:{}", "a".repeat(64)),
            timeout_seconds: 60,
            command: None,
            preparation: vec![],
        }),
        ..VerificationConfiguration::default()
    };
    let body = serde_json::to_string(&configuration).unwrap();
    let result = discover(&[
        (".devdesk/tests.json", &body),
        ("package.json", r#"{"scripts":{"test":"node --test"}}"#),
    ]);
    assert_eq!(result.files, [".devdesk/tests.json"]);
    assert_eq!(
        result
            .configuration
            .regression
            .as_ref()
            .unwrap()
            .timeout_seconds,
        60
    );
    assert_eq!(json!(result.configuration)["regression"].get("image"), None);
}
#[test]
fn common_compiled_project_manifests_supply_real_test_commands() {
    let inline = discover(&[
        ("Cargo.toml", "[package]\nname='inline-tests'"),
        ("src/lib.rs", "#[test] fn behavior() { assert_eq!(2+3,5); }"),
    ]);
    assert!(inline.configuration.regression.is_some());
    assert!(
        discover(&[("Cargo.toml", "[package]\nname=\"empty\"")])
            .configuration
            .regression
            .is_none()
    );
    assert!(
        discover(&[("go.mod", "module example.test/app")])
            .configuration
            .regression
            .is_none()
    );
    let rust = discover(&[
        ("Cargo.toml", "[workspace]\nmembers = []"),
        ("tests/example.rs", "#[test] fn works() {}"),
    ]);
    assert_eq!(
        rust.configuration.regression.unwrap().command.unwrap().argv,
        ["cargo", "test", "--workspace"]
    );
    assert_eq!(rust.configuration.independent_runner, TestRunner::CargoTest);
    assert!(rust.notes[0].contains("engineering-sandbox-docker-rust"));
    let mixed = discover(&[
        ("Cargo.toml", "[workspace]\nmembers = []"),
        ("tests/example.rs", "#[test] fn works() {}"),
        ("web/a.test.mjs", ""),
    ]);
    assert_eq!(mixed.configuration.independent_runner, TestRunner::Mixed);
    let script = ("package.json", r#"{"scripts":{"test":"node --test"}}"#);
    for files in [
        &[("Cargo.toml", "[workspace]"), script][..],
        &[("Cargo.toml", "[workspace]"), ("tests/test_a.py", "")],
        &[script, ("tests/test_a.py", "")],
        &[("tests/test_a.py", ""), ("a.test.ts", "")],
    ] {
        let found = discover(files).configuration.independent_runner;
        assert_eq!(found, TestRunner::Mixed, "{files:?}");
    }
    // A script file without tests does not make a second language.
    let single = discover(&[script, ("tools/build.py", "")]);
    assert_eq!(
        single.configuration.independent_runner,
        TestRunner::NodeTest
    );
    let go = discover(&[
        ("go.mod", "module example.test/app"),
        ("app_test.go", "package app"),
    ]);
    assert_eq!(
        go.configuration.regression.unwrap().command.unwrap().argv,
        ["go", "test", "-v", "./..."]
    );
}

#[test]
#[ignore = "explicit actual Docker domain worker and isolated Git repositories"]
fn software_domain_worker_matches_legacy_test_discovery() {
    use devdesk_adapters::domain_packages::DomainPackages;

    devdesk_engineering_adapters::register();
    let temporary = tempfile::tempdir().unwrap();
    devdesk_adapters::seed_factory_configuration(&mut ProjectState::default());
    let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
    let installed = packages.install(SOFTWARE_DOMAIN_FIXTURE).unwrap();
    let digest = installed["digest"].as_str().unwrap();
    let epoch = packages
        .activate(digest, 0, |_| Ok(()), |_| Ok(()))
        .unwrap();
    let cases: &[&[(&str, &str)]] = &[
        &[],
        &[("package.json", r#"{"scripts":{"test":"node --test"}}"#)],
        &[
            ("Cargo.toml", "[package]\nname = 'example'"),
            ("src/lib.rs", "#[test] fn works() {}"),
        ],
        &[
            ("go.mod", "module devdesk.example/probe"),
            ("app_test.go", "package probe"),
        ],
        &[("pytest.ini", "[pytest]")],
        &[("Cargo.toml", "[workspace]"), ("web/a.test.mjs", "")],
        &[("tests/test_x.py", "def test_example(): pass")],
        &[(
            ".devdesk/tests.json",
            r#"{"language":"Custom","independent_runner":"node_test","regression":null}"#,
        )],
    ];
    for files in cases {
        let (root, project, repo, head) = repository_fixture(files);
        let baseline = CliGit::new(root.path())
            .unwrap()
            .discover_project_tests(&project, "main")
            .unwrap();
        let result = packages
            .invoke(
                None,
                epoch,
                "software-development.tests.discover",
                json!({"path":repo,"revision":head}),
                None,
            )
            .unwrap_or_else(|error| panic!("software domain failed on {files:?}: {error}"));
        let actual: VerificationDiscovery = serde_json::from_value(result).unwrap();
        actual.configuration.validate().unwrap();
        assert_eq!(json!(actual), json!(baseline), "{files:?}");
    }
}

#[cfg(feature = "test-fixtures")]
#[test]
#[ignore = "explicit actual Docker domain worker and private local Git worktrees"]
fn software_domain_branch_is_frozen_before_git_writes_and_inspected_without_resend() {
    use devdesk_adapters::{FileArtifacts, SqliteStore, domain_packages::DomainPackages};
    use devdesk_core::{
        Command as EngineCommand, Engine, InvocationContext, ProjectStore, ResourceCommitStore,
        concurrency::ResourceKey, ports::DomainReader,
    };
    use serde_json::Value;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct PackageReader {
        packages: DomainPackages,
        store: Arc<dyn ProjectStore>,
    }
    impl DomainReader for PackageReader {
        fn extension_enabled(&self, project: &str, group: &str) -> Result<bool> {
            self.packages.extension_enabled(project, group)
        }
        fn read(&self, project: &str, handler: &str, input: Value) -> Result<Value> {
            self.packages
                .read_for_project(project, handler, input, &self.store)
        }
        fn has_hook(&self, project: &str, group: &str, hook: &str) -> Result<bool> {
            self.packages.has_hook(project, group, hook)
        }
        fn hook(
            &self,
            project: &str,
            group: &str,
            hook: &str,
            input: Value,
        ) -> Result<Option<Value>> {
            self.packages.hook(project, group, hook, input, &self.store)
        }
        fn resource(
            &self,
            project: &str,
            group: &str,
            collection: &str,
            key: &str,
        ) -> Result<Option<(String, String)>> {
            self.packages.resource(project, group, collection, key)
        }
    }

    struct LostReplyGit {
        actual: CliGit,
        writes: AtomicUsize,
        reads: AtomicUsize,
    }
    impl Git for LostReplyGit {
        fn registered_revision(
            &self,
            project: &str,
            mainline: &str,
        ) -> Result<Option<(String, String)>> {
            self.actual.registered_revision(project, mainline)
        }
        fn repository_operation(&self, op: &RepositoryOperation) -> Result<RepositoryReceipt> {
            self.writes.fetch_add(1, Ordering::Relaxed);
            let result = self.actual.repository_operation(op)?;
            if matches!(
                op.action,
                RepositoryAction::CreateWorktree {
                    worktree_kind: WorkspaceSlotKind::Primary,
                    ..
                }
            ) {
                return Err(err(
                    "transport_interrupted",
                    "lost reply after successful Git write",
                )
                .technical_unknown());
            }
            Ok(result)
        }
        fn inspect_repository_operation(
            &self,
            op: &RepositoryOperation,
        ) -> Result<Option<RepositoryReceipt>> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.actual.inspect_repository_operation(op)
        }
        fn candidate(
            &self,
            context: &RepositoryContext,
            source: &str,
            target: &str,
            op: &str,
        ) -> Result<String> {
            self.actual.candidate(context, source, target, op)
        }
        fn advance(
            &self,
            context: &RepositoryContext,
            actual: &str,
            expected: &str,
            candidate: &str,
            op: &str,
        ) -> Result<String> {
            self.actual
                .advance(context, actual, expected, candidate, op)
        }
    }

    let root = tempfile::tempdir().unwrap();
    let project = id();
    devdesk_engineering_adapters::register();
    devdesk_adapters::seed_factory_configuration(&mut ProjectState::default());
    let packages = DomainPackages::open(root.path(), root.path()).unwrap();
    let installed = packages.install(SOFTWARE_DOMAIN_FIXTURE).unwrap();
    let digest = installed["digest"].as_str().unwrap();
    packages
        .activate(digest, 0, |_| Ok(()), |_| Ok(()))
        .unwrap();
    packages.bind_project(&project, digest).unwrap();
    let store = Arc::new(SqliteStore::open_project(root.path(), &project).unwrap());
    let (repository, revision) = seed_repository(
        Path::new(&store.root()).parent().unwrap().parent().unwrap(),
        &project,
        &[
            ("README", "Worktree base"),
            ("package.json", r#"{"scripts":{"test":"node --test"}}"#),
        ],
    );
    let other_branch = git(&repository, &["rev-parse", "HEAD"]);
    let git_effects = Arc::new(LostReplyGit {
        actual: CliGit::new(root.path()).unwrap(),
        writes: AtomicUsize::new(0),
        reads: AtomicUsize::new(0),
    });
    let mut adapters = devdesk_engineering_adapters::execution_adapters(root.path()).unwrap();
    devdesk_engineering::set_adapter_git(&mut adapters, git_effects.clone());
    let mut engine = Engine::new(
        store.clone(),
        Arc::new(FileArtifacts::new(store.root().into())),
        adapters,
    );
    engine.bootstrap().unwrap();
    engine
        .execute(
            "project.create",
            EngineCommand {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":"Physical package worktree"}),
            },
        )
        .unwrap();
    engine.domain_reader = Some(Arc::new(PackageReader {
        packages,
        store: engine.store.clone(),
    }));
    let discovery = devdesk_engineering::discover_project_tests(&engine).unwrap();
    assert_eq!(discovery.revision.as_deref(), Some(revision.as_str()));
    assert_eq!(
        discovery
            .configuration
            .regression
            .unwrap()
            .command
            .unwrap()
            .argv,
        ["npm", "test"]
    );

    let feature = id();
    let task = id();
    for (kind, owner) in [("feature", &feature), ("task", &task)] {
        let rules = if kind == "task" {
            std::collections::BTreeMap::from([(
                "feature".into(),
                devdesk_core::DomainRelation {
                    target: "software-development.feature:1".into(),
                    min_items: 1,
                    max_items: 1,
                },
            )])
        } else {
            Default::default()
        };
        engine.write_domain_entity("fixture", &rules, &EngineCommand {
            command_id: id(), target: Some(owner.clone()), expected_revision: Some(0),
            payload: json!({"type_ref":format!("software-development.{kind}:1"), "data":{"title":format!("Private {kind}")},
                "relations":if kind == "task" { json!({"feature":[feature]}) } else { json!({}) }}),
        }, &InvocationContext::human(Some(project.clone()))).unwrap();
    }
    store
        .seed_fixture_state(None, &mut |state| {
            for (owner, kind) in [
                (&feature, WorkspaceSlotKind::Primary),
                (&task, WorkspaceSlotKind::Child),
            ] {
                push_extension_row(
                    state,
                    "operation",
                    &RepositoryOperation {
                        id: id(),
                        project_id: project.clone(),
                        action: RepositoryAction::CreateWorktree {
                            owner: owner.clone(),
                            worktree_kind: kind,
                            base: revision.clone(),
                            branch: None,
                        },
                        status: RepositoryOperationStatus::Prepared,
                        receipt: None,
                        reason: String::new(),
                        revision: 1,
                    },
                )?;
            }
            Ok(Value::Null)
        })
        .unwrap();
    for _ in 0..6 {
        engine.tick_extension_resources().unwrap();
    }
    let pending = state_operations(&store.snapshot().unwrap())
        .unwrap()
        .into_iter()
        .find(|op| op.status == RepositoryOperationStatus::NeedsReconciliation)
        .expect("the applied Git effect lost its reply");
    let busy = ResourceKey::new("domain_project_busy", &project);
    let activity = store.read_resources(std::slice::from_ref(&busy)).unwrap()[0]
        .value
        .clone()
        .unwrap();
    assert_eq!(activity["active"], true, "{activity}");
    assert_eq!(git_effects.writes.load(Ordering::Relaxed), 2);
    assert_eq!(git_effects.reads.load(Ordering::Relaxed), 0);
    engine
        .execute(
            "repository.reconcile",
            EngineCommand {
                command_id: id(),
                target: Some(pending.id),
                expected_revision: Some(pending.revision),
                payload: json!({}),
            },
        )
        .unwrap();
    for _ in 0..3 {
        engine.tick_extension_resources().unwrap();
    }
    assert_eq!(git_effects.writes.load(Ordering::Relaxed), 2);
    assert_eq!(git_effects.reads.load(Ordering::Relaxed), 1);
    let activity = store.read_resources(&[busy]).unwrap()[0]
        .value
        .clone()
        .unwrap();
    assert_eq!(activity["active"], false, "{activity}");
    let stored = store.snapshot().unwrap();
    let stored_ops = state_operations(&stored).unwrap();
    let stored_worktrees = state_worktrees(&stored).unwrap();
    assert_eq!(stored_ops.len(), 2);
    assert_eq!(stored_worktrees.len(), 2);
    let git_adapter = CliGit::new(root.path()).unwrap();
    for operation in &stored_ops {
        assert_eq!(
            operation.status,
            RepositoryOperationStatus::Completed,
            "{}",
            operation.reason
        );
        let RepositoryAction::CreateWorktree {
            branch: Some(branch),
            owner,
            ..
        } = &operation.action
        else {
            panic!("package branch was not persisted with the physical grant");
        };
        let kind = if owner == &feature {
            "features"
        } else {
            "tasks"
        };
        assert_eq!(branch, &format!("devdesk/{kind}/{owner}"));
        let RepositoryReceipt::WorkspaceSlot { worktree } = git_adapter
            .inspect_repository_operation(operation)
            .unwrap()
            .expect("original physical receipt")
        else {
            panic!("unexpected Git receipt");
        };
        assert_eq!(worktree.branch, *branch);
        assert_eq!(
            git(Path::new(&worktree.path), &["rev-parse", "HEAD"]),
            revision
        );
    }
    assert_eq!(git(&repository, &["rev-parse", "HEAD"]), other_branch);
}
