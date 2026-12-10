use super::*;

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
    assert!(!list(0, "", "", true).unwrap());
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
    let mut sandbox = DockerSandbox::new(root.path()).unwrap();
    sandbox.runtime_cache = None;
    assert_ne!(
        sandbox.runtime_cache_directory("first"),
        sandbox.runtime_cache_directory("second")
    );
    assert!(
        sandbox
            .runtime_cache_directory("first")
            .starts_with(fs::canonicalize(root.path()).unwrap())
    );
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
        container_name("ecommerce-outbound", "shared", "worker", operation)
            .starts_with("devdesk-eo-shared-worker-")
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
            crate::domain_packages::worker::IMAGE.into(),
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
