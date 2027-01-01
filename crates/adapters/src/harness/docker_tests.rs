use super::*;

#[test]
fn a_client_without_server_info_does_not_prove_the_daemon_is_up() {
    let probe = |code, text: &str| {
        daemon_answered(&Output {
            code,
            stdout: text.as_bytes().to_vec(),
            stderr: vec![],
            truncated: false,
        })
    };
    assert!(!probe(0, "\n"));
    assert!(!probe(0, "<no value>\n"));
    assert!(!probe(1, "linux\n"));
    assert!(probe(0, "linux\n"));
    assert!(probe(0, "28.2.1\n"));
}

#[test]
fn storage_maintenance_requires_an_authoritative_empty_container_list() {
    let list = |code, stdout: &str, stderr: &str, truncated| {
        classify_dataset_container_list(Ok(Output {
            code,
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
            truncated,
        }))
    };
    assert!(list(0, "", "", false).unwrap());
    assert!(!list(0, "c0701d1161b2\n", "", false).unwrap());
    assert!(!list(1, "", "Cannot connect to the Docker daemon", false).unwrap());
    assert!(!list(
        1,
        "",
        "failed to connect to the docker API at unix:///test/docker.sock: connect: no such file or directory",
        false,
    ).unwrap());
    assert!(!classify_dataset_container_list(Err(err("provider_unavailable", "fixture"))).unwrap());
    assert_eq!(
        list(
            1,
            "",
            "failed to connect to the docker API: permission denied",
            false
        )
        .unwrap_err()
        .code,
        "docker_inventory_failed"
    );
}

#[test]
fn runtime_space_is_checked_and_project_caches_are_separate_by_default() {
    let root = tempfile::tempdir().unwrap();
    let sandbox = DockerSandbox::new(root.path()).unwrap();
    let operation = Uuid::new_v4();
    let cache = |project, purpose, image, operation| {
        sandbox.runtime_cache_directory(project, purpose, image, root.path(), operation)
    };
    let harness = ContainerPurpose::Harness;
    let tests = ContainerPurpose::Tests;
    let first = cache("first", harness, "sha256:image-a", operation);
    assert_ne!(first, cache("second", harness, "sha256:image-a", operation));
    assert_ne!(first, cache("first", harness, "sha256:image-b", operation));
    assert_eq!(
        first,
        cache("first", harness, "sha256:image-a", Uuid::new_v4())
    );
    assert_ne!(first, cache("first", tests, "sha256:image-a", operation));
    assert_ne!(
        cache("first", tests, "sha256:image-a", operation),
        cache("first", tests, "sha256:image-a", Uuid::new_v4())
    );
    assert!(first.starts_with(fs::canonicalize(root.path()).unwrap()));
    let error = DockerSandbox::check_runtime_space(root.path(), u64::MAX).unwrap_err();
    assert_eq!(error.code, "runtime_space_insufficient");
    assert_eq!(
        error.execution_failure.unwrap().effect,
        ExecutionFailureEffect::NotApplied
    );
    DockerSandbox::check_runtime_space(root.path(), 0).unwrap();
}

#[test]
fn runtime_downloads_builds_and_temporary_files_are_outside_source_and_private_state() {
    let environment = runtime_environment();
    for value in &environment {
        let (name, path) = value.split_once('=').unwrap();
        if name == "DEVDESK_SOURCE_DIR" || name == "PIPENV_VENV_IN_PROJECT" {
            continue;
        }
        assert!(
            path.contains("/tmp/devdesk-runtime/") || path == "/tmp/devdesk-runtime",
            "{value}"
        );
        assert!(!path.contains("/work"), "{value}");
        assert!(
            !path.contains("/state"),
            "native tools cannot access private harness state: {value}"
        );
    }
    for name in [
        "npm_config_cache=",
        "PIP_TARGET=",
        "CARGO_TARGET_DIR=",
        "GOMODCACHE=",
        "GRADLE_USER_HOME=",
        "NUGET_PACKAGES=",
        "HF_HOME=",
        "TMPDIR=",
    ] {
        assert!(
            environment.iter().any(|value| value.starts_with(name)),
            "{name}"
        );
    }
}

#[test]
fn rejected_create_reports_only_safe_causes_and_no_applied_input() {
    for (diagnostic, expected) in [
        (
            "invalid mount config: bind source path does not exist: /private/secret",
            "挂载源路径不存在",
        ),
        (
            "Mounts denied: /private/secret",
            "Docker 未获准共享挂载目录",
        ),
        ("no such image: private/secret", "固定执行镜像不可用"),
        (
            "no space left on device /private/secret",
            "Docker 存储空间不足",
        ),
        (
            "Range of CPUs is from 0.01 to 12.00",
            "Docker 资源配额不受支持",
        ),
        (
            "unexpected env-file content API_KEY=secret",
            "未识别到可公开的错误原因",
        ),
    ] {
        let failure = create_failure(1, diagnostic.as_bytes());
        assert!(failure.message.contains(expected), "{}", failure.message);
        assert!(!failure.message.contains("secret"));
        assert_eq!(
            failure.execution_failure.unwrap().effect,
            ExecutionFailureEffect::NotApplied
        );
    }
}

#[test]
fn runtime_preflight_failure_preserves_safe_downstream_stderr_and_redacts_secrets() {
    let bind_error = runtime_preflight_failure(
        125,
        b"docker: Error response from daemon: invalid mount config for type \"bind\": bind source path does not exist: /host_mnt/Users/dev/data/state/runtime\n",
        4 * 1024 * 1024 * 1024,
    );
    assert_eq!(bind_error.code, "runtime_volume_unavailable");
    assert!(
        bind_error.message.contains("exit 125"),
        "{}",
        bind_error.message
    );
    assert!(
        bind_error
            .message
            .contains("bind source path does not exist"),
        "{}",
        bind_error.message
    );
    assert_eq!(
        bind_error.execution_failure.unwrap().effect,
        ExecutionFailureEffect::NotApplied
    );

    let perm_error = runtime_preflight_failure(
        73,
        b"not_writable:/tmp/devdesk-runtime\n",
        4 * 1024 * 1024 * 1024,
    );
    assert_eq!(perm_error.code, "runtime_permission_denied");
    assert!(
        perm_error
            .message
            .contains("not_writable:/tmp/devdesk-runtime"),
        "{}",
        perm_error.message
    );

    let secret_error = runtime_preflight_failure(
        125,
        b"API_KEY=super-secret-value failed\n",
        4 * 1024 * 1024 * 1024,
    );
    assert_eq!(secret_error.code, "runtime_volume_unavailable");
    assert!(!secret_error.message.contains("super-secret-value"));
    assert!(secret_error.message.contains("exit 125"));
}

#[test]
fn desktop_bind_refresh_targets_only_existing_planned_mounts() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = directory.path().join("runtime");
    let unrelated = directory.path().join("other");
    fs::create_dir(&runtime).unwrap();
    fs::create_dir(&unrelated).unwrap();
    let output = |code, detail: String| Output {
        code,
        stdout: Vec::new(),
        stderr: format!("docker: invalid mount config for type \"bind\": {detail}\n").into_bytes(),
        truncated: false,
    };
    let denied = |path: &Path| format!("stat /host_mnt{}: operation not permitted", path.display());
    let planned = || [runtime.as_path()].into_iter();
    for detail in [
        denied(&runtime),
        format!(
            "bind source path does not exist: /host_mnt{}",
            runtime.display()
        ),
    ] {
        assert_eq!(
            failed_desktop_bind(&output(125, detail), planned()),
            Some(runtime.as_path())
        );
    }
    assert!(failed_desktop_bind(&output(125, denied(&unrelated)), planned()).is_none());
    assert!(failed_desktop_bind(&output(73, denied(&runtime)), planned()).is_none());
    fs::remove_dir(&runtime).unwrap();
    assert!(failed_desktop_bind(&output(125, denied(&runtime)), planned()).is_none());
    // A create is refused with 1, and what it does not see may be a single file.
    let policy = directory.path().join(".permission-1.json");
    fs::write(&policy, "{}").unwrap();
    let mount = format!(
        "type=bind,source={},target=/run/devdesk/p.json,readonly",
        policy.display()
    );
    let arguments = ["--mount", mount.as_str(), "type=volume,source=a,target=/b"];
    let unseen = format!(
        "bind source path does not exist: /host_mnt{}",
        policy.display()
    );
    assert_eq!(
        failed_desktop_bind(
            &output(1, unseen),
            arguments.into_iter().filter_map(bind_source)
        ),
        Some(policy.as_path())
    );
}

#[test]
fn names_use_domain_initials_full_role_suffix_and_first_eight_uuid_digits() {
    let operation = Uuid::parse_str("01234567-89ab-4def-8123-0123456789ab").unwrap();
    let name = container_name(
        "software-development",
        "8c8607bb",
        "software-development.role-team-manager",
        operation,
    );
    assert_eq!(name, "devdesk-sd-8c8607bb-team_manager-01234567");
    assert_eq!(
        container_name(
            "software-development",
            "8c8607bb",
            "software-development.role-release-quality-assurance-lead",
            operation,
        ),
        "devdesk-sd-8c8607bb-release_quality_assurance_lead-01234567"
    );
    assert!(
        container_name("fixture-inventory", "shared", "worker", operation)
            .starts_with("devdesk-fi-shared-worker-")
    );
    assert!(
        container_name(
            "core",
            "global",
            "builtin-devdesk-role-administrator",
            operation
        )
        .starts_with("devdesk-core-global-administrator-")
    );
}

#[test]
#[ignore = "requires the real Docker daemon and the pinned infrastructure image"]
fn a_container_ended_by_its_memory_limit_is_told_from_one_that_just_ended() {
    let ended = |script: &str| {
        let name = format!("devdesk-memory-{}", Uuid::new_v4().simple());
        let run = |args: &[&str]| {
            let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
            capture("docker", &args, Duration::from_secs(60)).unwrap()
        };
        run(&[
            "run",
            "--pull=never",
            "--network=none",
            "--memory=64m",
            "--memory-swap=64m",
            "--name",
            &name,
            "--entrypoint=node",
            crate::domain_packages::worker::IMAGE_REFERENCE,
            "--eval",
            script,
        ]);
        let found = killed_for_memory(&name);
        assert_eq!(run(&["rm", "--force", &name]).code, 0);
        found
    };
    assert_eq!(
        ended("const held=[];for(;;)held.push(Buffer.alloc(8<<20,1))"),
        Some(64)
    );
    assert_eq!(ended("process.exit(1)"), None);
    assert_eq!(killed_for_memory("devdesk-no-such-container"), None);
}

#[test]
#[ignore = "requires the real Docker daemon and the pinned infrastructure image"]
fn legacy_container_can_still_be_found_stopped_and_removed() {
    let dir = tempfile::tempdir().unwrap();
    let sandbox = DockerSandbox::new(dir.path()).unwrap();
    let operation = Uuid::new_v4();
    let legacy = format!("devdesk-{}", operation.simple());
    let output = sandbox
        .call(vec![
            "create".into(),
            "--pull=never".into(),
            "--network=none".into(),
            "--name".into(),
            legacy.clone(),
            "--label".into(),
            format!("devdesk.root={}", sandbox.root.display()),
            "--label=devdesk.spec=legacy-fixture".into(),
            "--entrypoint=/bin/sleep".into(),
            crate::domain_packages::worker::IMAGE_REFERENCE.into(),
            "300".into(),
        ])
        .unwrap();
    assert_eq!(output.code, 0);
    let operation = operation.to_string();
    let created = sandbox.inspect(&operation).unwrap().unwrap();
    assert_eq!(created.name, legacy);
    let other = tempfile::tempdir().unwrap();
    let unrelated = DockerSandbox::new(other.path()).unwrap();
    assert!(unrelated.inspect(&operation).is_err());
    let running = sandbox.start(&operation).unwrap();
    assert!(running.running);
    assert_eq!(running.id, created.id);
    sandbox.stop(&operation).unwrap();
    assert!(sandbox.logs(&operation).unwrap().is_empty());
    sandbox.remove(&operation).unwrap();
    assert!(sandbox.inspect(&operation).unwrap().is_none());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires Docker Desktop with the pinned infrastructure image"]
fn restores_a_replaced_shared_dataset_before_container_creation() {
    let parent = tempfile::Builder::new()
        .prefix(".devdesk-docker-bind-")
        .tempdir_in(std::env::current_dir().unwrap())
        .unwrap();
    let parent = parent.path().canonicalize().unwrap();
    let data = parent.join("data");
    let core = data.join("core");
    let execution = data.join("domain/projects/project/execution");
    let previous = execution.join("sessions/old/state/runtime");
    let work = execution.join("sessions/new/work");
    let state = execution.join("sessions/new/state");
    let runtime = state.join("runtime");
    let image = crate::domain_packages::worker::IMAGE_REFERENCE;
    let probe = |path: &Path| {
        capture_split(
            "docker",
            &[
                "run".into(),
                "--rm".into(),
                "--pull=never".into(),
                "--network=none".into(),
                "--read-only".into(),
                "--entrypoint=/bin/true".into(),
                "--mount".into(),
                format!(
                    "type=bind,source={},target=/verify,readonly",
                    path.display()
                ),
                image.into(),
            ],
            Duration::from_secs(15),
        )
        .unwrap()
    };
    fs::create_dir_all(&previous).unwrap();
    assert_eq!(probe(&previous).code, 0);
    fs::remove_dir_all(&data).unwrap();
    for path in [&core, &work, &runtime] {
        fs::create_dir_all(path).unwrap();
    }
    let bare = probe(&runtime);
    if bare.code != 0 {
        assert_eq!(
            failed_desktop_bind(&bare, [runtime.as_path()].into_iter()),
            Some(runtime.as_path()),
            "unexpected direct bind failure: {}",
            String::from_utf8_lossy(&bare.stderr)
        );
        eprintln!("Direct bind after dataset replacement returned exit 125.");
    }

    let sandbox = DockerSandbox::for_dataset(&execution, &core).unwrap();
    let operation_id = uuid::Uuid::new_v4().to_string();
    let receipt = sandbox
        .create(&ContainerSpec {
            workspace_history: None,
            credential_directory: None,
            domain_sdk: None,
            operation_id: operation_id.clone(),
            project_id: uuid::Uuid::new_v4().to_string(),
            session_id: uuid::Uuid::new_v4().to_string(),
            image_id: image.into(),
            purpose: ContainerPurpose::Tests,
            workspace_dir: work,
            state,
            command: vec![
                "/bin/sh".into(),
                "-c".into(),
                "test -w \"$DEVDESK_RUNTIME_DIR\"".into(),
            ],
            host_gateway: false,
            permissions: None,
            nested_sandbox: false,
            credential_env_file: None,
            profile_file: None,
            bridge_file: None,
            runner_file: None,
            skill_directory: None,
            command_output_directory: None,
            sensitive_output: false,
            profile_target: None,
            writable: false,
            writable_subdirectories: Vec::new(),
            read_only_subdirectories: Vec::new(),
            network: false,
        })
        .unwrap();
    assert!(!receipt.running);
    assert_eq!(probe(&runtime).code, 0);
    sandbox.remove(&operation_id).unwrap();
}

#[test]
fn delayed_observation_keeps_actual_runtime_and_exposes_real_overruns() {
    let mut receipt = ContainerReceipt {
        name: "fixture".into(),
        id: "fixture".into(),
        operation_id: String::new(),
        image: "fixture".into(),
        running: false,
        status: "exited".into(),
        exit_code: 0,
        specification_digest: "fixture".into(),
        started_at: Some(1_000),
        finished_at: Some(1_212),
    };
    assert_eq!(receipt.runtime_millis(120_000).unwrap(), 212);
    receipt.finished_at = Some(62_000);
    assert!(receipt.runtime_millis(120_000).unwrap() > 60_000);
    receipt.running = true;
    assert_eq!(receipt.runtime_millis(61_001).unwrap(), 60_001);
    receipt.started_at = None;
    assert!(receipt.runtime_millis(120_000).is_err());
    receipt.running = false;
    receipt.started_at = Some(2_000);
    receipt.finished_at = Some(1_000);
    assert!(receipt.runtime_millis(120_000).is_err());
}

#[test]
fn docker_nanosecond_clocks_preserve_execution_time_and_unset_values() {
    let start = container_timestamp(&json!("2026-11-11T00:02:02.615626166Z"))
        .unwrap()
        .unwrap();
    let end = container_timestamp(&json!("2026-11-11T00:02:02.827730541Z"))
        .unwrap()
        .unwrap();
    assert_eq!(end - start, 212);
    assert_eq!(
        container_timestamp(&json!("0001-01-01T00:00:00Z")).unwrap(),
        None
    );
    assert_eq!(container_timestamp(&Value::Null).unwrap(), None);
    assert!(container_timestamp(&json!("not a timestamp")).is_err());
}

#[test]
fn only_an_unseen_bind_source_is_asked_again() {
    assert!(mount_not_yet_visible(
        b"Error response from daemon: invalid mount config for type \"bind\": bind source path does not exist: /host_mnt/x"
    ));
    for other in [
        "no such image: x",
        "Mounts denied: /x",
        "no space left on device",
    ] {
        assert!(!mount_not_yet_visible(other.as_bytes()), "{other}");
    }
    assert_eq!(MOUNT_VISIBILITY_PAUSES_MS.iter().sum::<u64>(), 15_500);
}

#[test]
fn only_containers_of_a_deleted_data_set_are_homeless() {
    let place = tempfile::tempdir().unwrap();
    let here = place.path().display();
    let listed = format!("one {here}\ntwo {here}/deleted root\nthree \nfour relative/root\n");
    assert_eq!(homeless(&listed), ["two"]);
}
