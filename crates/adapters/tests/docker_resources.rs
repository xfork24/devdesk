use devdesk_core::id;
use devdesk_domain::*;
#[path = "../../../tests/support/permissions.rs"]
mod permission_fixture;
mod support;
use devdesk_adapters::docker::*;
use std::{
    fs, thread,
    time::{Duration, Instant},
};

#[test]
fn reject_outside_mounts_before_touching_docker() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let sandbox = DockerSandbox::new(root.path()).unwrap();
    let spec = ContainerSpec {
        workspace_history: None,
        credential_directory: None,
        domain_sdk: None,
        host_gateway: false,
        permissions: None,
        purpose: ContainerPurpose::Tests,
        nested_sandbox: false,
        credential_env_file: None,
        profile_file: None,
        bridge_file: None,
        runner_file: None,
        skill_directory: None,
        command_output_directory: None,
        sensitive_output: false,
        profile_target: None,
        project_id: id(),
        session_id: id(),
        operation_id: id(),
        image_id: format!("sha256:{}", "a".repeat(64)),
        workspace_dir: outside.path().into(),
        state: root.path().into(),
        writable: true,
        writable_subdirectories: vec![],
        read_only_subdirectories: vec![],
        network: false,
        command: vec!["sh".into()],
    };
    assert!(
        sandbox
            .create(&spec)
            .unwrap_err()
            .message
            .contains("执行根目录")
    );
}

/// Explicit live invocation; never counted as passed by the offline suite.
#[test]
#[ignore = "requires the real Docker daemon and pinned acceptance images"]
fn runtime_cache_separates_projects_images_and_test_runs() {
    let directory = tempfile::tempdir().unwrap();
    let first = id();
    let second = id();
    let primary = support::image("codex");
    let alternate = support::image("dsh");
    assert_ne!(primary, alternate);
    let marker = r#"printf runtime-trust > "$DEVDESK_RUNTIME_CACHE/proof"; printf package > "$npm_config_cache/proof""#;
    let cases = [
        (&first, &primary, ContainerPurpose::Harness, false),
        (&second, &primary, ContainerPurpose::Harness, false),
        (&first, &primary, ContainerPurpose::Harness, true),
        (&first, &alternate, ContainerPurpose::Harness, false),
        (&first, &primary, ContainerPurpose::Tests, false),
        (&first, &primary, ContainerPurpose::Tests, false),
    ];
    for (index, (project, image, purpose, sees_marker)) in cases.into_iter().enumerate() {
        let work = directory.path().join(format!("work-{index}"));
        let state = directory.path().join(format!("state-{index}"));
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&state).unwrap();
        let sandbox = DockerSandbox::for_dataset(directory.path(), directory.path()).unwrap();
        let operation = id();
        let check = if sees_marker {
            r#"test "$(cat "$DEVDESK_RUNTIME_CACHE/proof")" = runtime-trust; test -s "$npm_config_cache/proof""#
        } else {
            r#"test ! -e "$DEVDESK_RUNTIME_CACHE/proof"; test ! -e "$npm_config_cache/proof""#
        };
        let prepared = if std::env::var_os("DEVDESK_PREPARED_DEPENDENCY_CACHE").is_some() {
            r#"test "$(cat "$DEVDESK_PREPARED_CACHE_DIR/proof")" = approved; if touch "$DEVDESK_PREPARED_CACHE_DIR/forbidden"; then exit 9; fi"#
        } else {
            ":"
        };
        let script = format!(
            r#"set -eu; mkdir -p "$npm_config_cache"; {check}; {marker}; {prepared}; test ! -e /work/proof"#
        );
        let started = Instant::now();
        let spec = ContainerSpec {
            workspace_history: None,
            credential_directory: None,
            domain_sdk: None,
            host_gateway: false,
            permissions: None,
            purpose,
            nested_sandbox: false,
            credential_env_file: None,
            profile_file: None,
            bridge_file: None,
            runner_file: None,
            skill_directory: None,
            command_output_directory: None,
            sensitive_output: false,
            profile_target: None,
            project_id: project.clone(),
            session_id: id(),
            operation_id: operation.clone(),
            image_id: image.clone(),
            workspace_dir: work.clone(),
            state: state.clone(),
            writable: false,
            writable_subdirectories: vec![],
            read_only_subdirectories: vec![],
            network: false,
            command: vec!["sh".into(), "-c".into(), script],
        };
        sandbox.create(&spec).unwrap();
        sandbox.start(&operation).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let receipt = loop {
            let receipt = sandbox.inspect(&operation).unwrap().unwrap();
            if !receipt.running {
                break receipt;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(50));
        };
        eprintln!(
            "cache case {index} {purpose:?} warm={sees_marker}: {}ms",
            started.elapsed().as_millis()
        );
        let diagnostic = sandbox.logs(&operation).unwrap();
        sandbox.stop(&operation).unwrap();
        sandbox.remove(&operation).unwrap();
        assert_eq!(
            receipt.exit_code, 0,
            "cache round {index}, warm={sees_marker}: {diagnostic}"
        );
        assert!(!work.join("proof").exists());
        if index == 0 {
            // Independent containers can enter the shared project cache at
            // once. Their probe shells all have PID 1; PID-based probe names
            // would collide and misreport ordinary concurrency as permission
            // failure before the business command even starts.
            let barrier = std::sync::Barrier::new(3);
            thread::scope(|scope| {
                let handles = (0..3)
                    .map(|_| {
                        let mut parallel = spec.clone();
                        parallel.operation_id = id();
                        let sandbox = &sandbox;
                        let barrier = &barrier;
                        scope.spawn(move || {
                            barrier.wait();
                            sandbox.create(&parallel).unwrap();
                            sandbox.remove(&parallel.operation_id).unwrap();
                        })
                    })
                    .collect::<Vec<_>>();
                for handle in handles {
                    handle.join().unwrap();
                }
            });
        }
    }
}

/// Explicit live invocation; never counted as passed by the offline suite.
#[test]
#[ignore = "requires the real Docker daemon and the pinned acceptance image"]
fn real_container_ownership_idempotence_stop_and_cleanup() {
    devdesk_engineering::register();
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let state = root.path().join("state");
    fs::create_dir(&work).unwrap();
    fs::create_dir(&state).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in [&work, &state] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o777)).unwrap();
        }
    }
    fs::write(work.join(".git"), "gitdir: /private/host-secret\n").unwrap();
    let sandbox = DockerSandbox::new(root.path()).unwrap();
    let operation = id();
    let spec=ContainerSpec { workspace_history: None, credential_directory: None, domain_sdk: None, host_gateway:false, permissions: None,
        purpose:ContainerPurpose::Tests,nested_sandbox:false,credential_env_file:None,profile_file:None,bridge_file:None,runner_file:None,skill_directory:None,command_output_directory:None,sensitive_output:false,profile_target:None,project_id:id(),session_id:id(),operation_id:operation.clone(),image_id:support::image("codex"),workspace_dir:work.clone(),state,writable:true,writable_subdirectories:vec![],read_only_subdirectories:vec![],network:false,command:vec!["sh".into(),"-c".into(),"test ! -s /work/.git && test ! -e /var/run/docker.sock && (! touch /outside 2>/dev/null) && printf real-container > /work/proof && sleep 30".into()]};
    let first = thread::scope(|threads| {
        let retry = threads.spawn(|| sandbox.create(&spec).unwrap());
        let first = sandbox.create(&spec).unwrap();
        assert_eq!(first.id, retry.join().unwrap().id);
        first
    });
    assert!(!first.running);
    assert_eq!(
        first.name,
        format!(
            "devdesk-core-{}-test-{}",
            &spec.project_id[..8],
            &operation[..8]
        )
    );
    let collision = ContainerSpec {
        workspace_history: None,
        credential_directory: None,
        domain_sdk: None,
        operation_id: format!("{}-0000-4000-8000-000000000001", &operation[..8]),
        ..spec.clone()
    };
    let error = sandbox.create(&collision).unwrap_err();
    assert!(error.message.contains("Docker 容器名称已被占用"));
    assert!(sandbox.inspect(&collision.operation_id).unwrap().is_none());
    assert_eq!(sandbox.inspect(&operation).unwrap().unwrap().id, first.id);
    let renamed = format!("devdesk-test-renamed-{operation}");
    assert!(
        std::process::Command::new("docker")
            .args(["rename", &first.id, &renamed])
            .status()
            .unwrap()
            .success()
    );
    let retry = sandbox.create(&spec).unwrap();
    assert_eq!(first.id, retry.id);
    assert_eq!(retry.name, renamed);
    let mut different = spec.clone();
    different.network = true;
    assert!(sandbox.create(&different).is_err());
    sandbox.start(&operation).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !work.join("proof").exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    let proof = fs::read_to_string(work.join("proof"));
    // Stop even if the command assertion failed, retaining inspectable proof until then.
    sandbox.stop(&operation).unwrap();
    assert!(!sandbox.inspect(&operation).unwrap().unwrap().running);
    assert_eq!(proof.unwrap(), "real-container");
    assert!(
        fs::read_to_string(work.join(".git"))
            .unwrap()
            .contains("host-secret")
    );
    sandbox.remove(&operation).unwrap();
    sandbox.remove(&operation).unwrap();
    assert!(sandbox.inspect(&operation).unwrap().is_none());
}

#[test]
#[ignore = "requires actual Docker and pinned Codex Linux image"]
fn nested_sandbox_cannot_broaden_the_outer_test_directory_write_grant() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let state = root.path().join("state");
    fs::create_dir_all(work.join("tests/allowed")).unwrap();
    fs::create_dir_all(work.join("src")).unwrap();
    fs::create_dir_all(state.join("codex")).unwrap();
    // Use the same compiled isolation contract as production. A hand-written
    // profile alone omits the executable temporary mount required by bubblewrap.
    let plan = permission_fixture::compile(
        HarnessProvider::Codex,
        ExecutionScope {
            work_type: WorkType::Discussion,
            writable_paths: vec!["tests/allowed".into()],
            read_only_paths: vec![],
        },
        PermissionPolicy {
            filesystem: FilesystemPermission::Scoped {
                rules: vec![
                    PathPermission {
                        path: "/".into(),
                        access: FileAccess::Read,
                    },
                    PathPermission {
                        path: "/work/tests/allowed".into(),
                        access: FileAccess::ReadWrite,
                    },
                ],
            },
            network: NetworkPermission::Disabled,
            tools: ToolPermission::AllAvailable,
        },
    )
    .unwrap();
    fs::write(
        state.join("codex/config.toml"),
        devdesk_adapters::permissions::codex_config(&plan),
    )
    .unwrap();
    let operation = id();
    let sandbox = DockerSandbox::new(root.path())
        .unwrap()
        .with_runtime_cache(root.path().canonicalize().unwrap().join("runtime-cache"));
    let script = r#"set -eu
test ! -e /proc/1/environ
test ! -e /proc/self/fd
printf scope-ok > /work/tests/allowed/proof
cp /bin/true "$DEVDESK_RUNTIME_CACHE/native-tool"
"$DEVDESK_RUNTIME_CACHE/native-tool"
printf runtime-ok > "$DEVDESK_RUNTIME_DIR/native-proof"
(! touch /work/src/forbidden 2>/dev/null)
(! touch /work/forbidden 2>/dev/null)"#;
    let spec = ContainerSpec {
        workspace_history: None,
        credential_directory: None,
        domain_sdk: None,
        host_gateway: false,
        command: devdesk_adapters::permissions::codex_command(
            &plan,
            &["sandbox", "--", "/bin/sh", "-c", script],
        ),
        permissions: Some(plan),
        purpose: ContainerPurpose::Harness,
        project_id: id(),
        session_id: id(),
        operation_id: operation.clone(),
        image_id: support::image("codex"),
        workspace_dir: work.clone(),
        state: state.clone(),
        writable: false,
        writable_subdirectories: vec!["tests/allowed".into()],
        read_only_subdirectories: vec![],
        network: true,
        nested_sandbox: true,
        credential_env_file: None,
        profile_file: None,
        bridge_file: None,
        runner_file: None,
        skill_directory: None,
        command_output_directory: None,
        sensitive_output: false,
        profile_target: None,
    };
    sandbox.create(&spec).unwrap();
    sandbox.start(&operation).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let receipt = loop {
        let receipt = sandbox.inspect(&operation).unwrap().unwrap();
        if !receipt.running {
            break receipt;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let diagnostic = std::process::Command::new("docker")
        .args(["logs", &receipt.name])
        .output()
        .unwrap();
    sandbox.stop(&operation).unwrap();
    sandbox.remove(&operation).unwrap();
    assert_eq!(
        receipt.exit_code,
        0,
        "{} {}",
        String::from_utf8_lossy(&diagnostic.stdout),
        String::from_utf8_lossy(&diagnostic.stderr)
    );
    assert_eq!(
        fs::read_to_string(work.join("tests/allowed/proof")).unwrap(),
        "scope-ok"
    );
    assert!(!work.join("src/forbidden").exists());
    assert!(!work.join("forbidden").exists());
    assert_eq!(
        fs::read_to_string(state.join("runtime/native-proof")).unwrap(),
        "runtime-ok"
    );
}

#[test]
#[ignore = "requires actual Docker and pinned DSH image"]
fn dsh_runner_masks_private_state_and_proc_without_expanding_docker_privileges() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let state = root.path().join("state");
    let coordinator = root.path().join("coordinator");
    fs::create_dir_all(work.join("tests/allowed")).unwrap();
    fs::create_dir_all(&state).unwrap();
    fs::create_dir_all(&coordinator).unwrap();
    fs::write(state.join("canary"), "not-a-credential").unwrap();
    let runner = coordinator.join("runner.sh");
    fs::write(
        &runner,
        include_bytes!("../../../permissions/backends/dsh/bwrap-runner.sh"),
    )
    .unwrap();
    let operation = id();
    let sandbox = DockerSandbox::new(root.path()).unwrap();
    let command = vec![
        "/bin/bash",
        "/run/devdesk/runner",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--unshare-pid",
        "--proc",
        "/proc",
        "--die-with-parent",
        "--tmpfs",
        "/tmp",
        "--bind",
        "/work/tests/allowed",
        "/work/tests/allowed",
        "--",
        "/bin/bash",
        "-c",
        "test ! -e /state/canary && test ! -e /proc/1/environ && test ! -e /run/devdesk/runner && printf dsh-ok > /work/tests/allowed/proof && (! touch /work/forbidden 2>/dev/null)",
    ];
    let spec = ContainerSpec {
        workspace_history: None,
        credential_directory: None,
        domain_sdk: None,
        host_gateway: false,
        permissions: None,
        purpose: ContainerPurpose::Harness,
        project_id: id(),
        session_id: id(),
        operation_id: operation.clone(),
        image_id: support::image("dsh"),
        workspace_dir: work.clone(),
        state,
        writable: false,
        writable_subdirectories: vec!["tests/allowed".into()],
        read_only_subdirectories: vec![],
        network: false,
        nested_sandbox: true,
        credential_env_file: None,
        profile_file: None,
        bridge_file: None,
        runner_file: Some(runner),
        skill_directory: None,
        command_output_directory: None,
        sensitive_output: false,
        profile_target: None,
        command: command.into_iter().map(str::to_string).collect(),
    };
    sandbox.create(&spec).unwrap();
    sandbox.start(&operation).unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let receipt = loop {
        let r = sandbox.inspect(&operation).unwrap().unwrap();
        if !r.running {
            break r;
        }
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let output = std::process::Command::new("docker")
        .args(["logs", &receipt.name])
        .output()
        .unwrap();
    sandbox.stop(&operation).unwrap();
    sandbox.remove(&operation).unwrap();
    assert_eq!(
        receipt.exit_code,
        0,
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(work.join("tests/allowed/proof")).unwrap(),
        "dsh-ok"
    );
    assert!(!work.join("forbidden").exists());
}

#[test]
#[ignore = "actual Docker: original command outputs are readable and cannot be overwritten"]
fn original_command_outputs_are_a_separate_read_only_worker_mount() {
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let state = root.path().join("state");
    let output = root.path().join("command-output");
    for p in [&work, &state, &output] {
        fs::create_dir(p).unwrap();
    }
    fs::write(output.join("original.json"), "original full output").unwrap();
    let sandbox = DockerSandbox::new(root.path()).unwrap();
    let operation = id();
    let spec=ContainerSpec{workspace_history: None, credential_directory: None, domain_sdk:None,host_gateway:false,permissions:None,purpose:ContainerPurpose::Tests,nested_sandbox:false,credential_env_file:None,profile_file:None,bridge_file:None,runner_file:None,skill_directory:None,command_output_directory:Some(output.clone()),sensitive_output:false,profile_target:None,project_id:id(),session_id:id(),operation_id:operation.clone(),image_id:support::image("codex"),workspace_dir:work,state,writable:false,writable_subdirectories:vec![],read_only_subdirectories:vec![],network:false,command:vec!["sh".into(),"-c".into(),"cat /run/devdesk/command-output/original.json; if printf corrupted > /run/devdesk/command-output/original.json 2>/dev/null; then exit 3; fi; test ! -e /run/devdesk/coordinator".into()]};
    sandbox.create(&spec).unwrap();
    sandbox.start(&operation).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let receipt = loop {
        let receipt = sandbox.inspect(&operation).unwrap().unwrap();
        if receipt.status == "exited" {
            break receipt;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    };
    let logs = sandbox.logs(&operation).unwrap();
    sandbox.remove(&operation).unwrap();
    assert_eq!(receipt.exit_code, 0, "{logs}");
    assert!(logs.contains("original full output"));
    assert_eq!(
        fs::read_to_string(output.join("original.json")).unwrap(),
        "original full output"
    );
}
