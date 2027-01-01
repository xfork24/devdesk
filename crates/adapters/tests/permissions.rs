use devdesk_adapters::permissions;
use devdesk_core::id;
mod support;
use devdesk_domain::*;
#[path = "../../../tests/support/permissions.rs"]
mod permission_fixture;
fn scope() -> ExecutionScope {
    ExecutionScope {
        work_type: WorkType::Discussion,
        writable_paths: vec![],
        read_only_paths: vec![],
    }
}

#[test]
#[ignore = "requires actual Docker and pinned Codex image; never starts a worker or calls a model"]
fn rejected_docker_create_is_known_not_applied_when_container_is_absent() {
    use devdesk_adapters::docker::{ContainerPurpose, ContainerSpec, DockerSandbox};
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let state = root.path().join("state");
    std::fs::create_dir(&work).unwrap();
    std::fs::create_dir(&state).unwrap();
    let mut permission = permission_fixture::compile(
        HarnessProvider::Codex,
        scope(),
        PermissionPolicy::full_access(),
    )
    .unwrap();
    permission.limits.cpus = u32::MAX;
    let operation_id = id();
    let spec = ContainerSpec {
        workspace_history: None,
        credential_directory: None,
        domain_sdk: None,
        host_gateway: false,
        permissions: Some(permission),
        purpose: ContainerPurpose::Harness,
        project_id: id(),
        session_id: id(),
        operation_id: operation_id.clone(),
        image_id: support::image("codex"),
        workspace_dir: work,
        state,
        writable: false,
        writable_subdirectories: vec![],
        read_only_subdirectories: vec![],
        network: true,
        command: vec!["codex".into(), "app-server".into()],
        nested_sandbox: false,
        credential_env_file: None,
        profile_file: None,
        bridge_file: None,
        runner_file: None,
        skill_directory: None,
        command_output_directory: None,
        sensitive_output: false,
        profile_target: None,
    };
    let docker = DockerSandbox::new(root.path()).unwrap();
    let failure = docker.create(&spec).unwrap_err();
    assert_eq!(failure.code, "provider_failure");
    assert_eq!(
        failure.execution_failure.unwrap().effect,
        ExecutionFailureEffect::NotApplied
    );
    assert!(
        failure.message.contains("Docker 资源配额不受支持"),
        "{}",
        failure.message
    );
    assert!(docker.inspect(&operation_id).unwrap().is_none());
}
#[test]
fn full_access_and_restricted_profiles_use_native_enforcement() {
    for provider in [HarnessProvider::Codex, HarnessProvider::Dsh] {
        let p = permission_fixture::compile(provider, scope(), PermissionPolicy::full_access())
            .unwrap();
        assert!(p.binding_lock.is_some());
        assert!(!p.isolation.nested_sandbox);
        assert_eq!(p.isolation.credential_boundary, "container-trust");
        assert!(p.isolation.executable_tmp);
        assert_eq!(p.enforcement.compiler_version, "permission-compiler/v2");
    }
    let mut policy = PermissionPolicy::full_access();
    policy.network = NetworkPermission::Disabled;
    assert_eq!(
        permission_fixture::compile(HarnessProvider::Dsh, scope(), policy.clone())
            .unwrap_err()
            .code,
        "permission_unsupported"
    );
    policy.filesystem = FilesystemPermission::ReadOnly;
    policy.tools = ToolPermission::Restricted {
        allow: vec!["bash".into(), "ask_user_question".into()],
        deny: vec![],
    };
    assert!(
        permission_fixture::compile(HarnessProvider::Dsh, scope(), policy)
            .unwrap()
            .isolation
            .nested_sandbox
    );
}
#[test]
fn unsupported_grants_are_rejected_before_execution() {
    let mut policy = PermissionPolicy::full_access();
    policy.filesystem = FilesystemPermission::Scoped {
        rules: vec![PathPermission {
            path: "/state".into(),
            access: FileAccess::Deny,
        }],
    };
    assert!(permission_fixture::compile(HarnessProvider::Codex, scope(), policy).is_err());
    let mut policy = PermissionPolicy::full_access();
    policy.network = NetworkPermission::Allowlist {
        destinations: vec!["example.com".into()],
    };
    assert!(permission_fixture::compile(HarnessProvider::Codex, scope(), policy).is_err());
}
#[test]
#[ignore = "requires real Docker and the pinned Codex native sandbox; no model call"]
fn codex_compiled_profile_allows_scoped_writes_and_denies_other_worktree_writes() {
    codex_native_probe(false);
}

#[test]
#[ignore = "requires real Docker and the pinned Codex native sandbox; no model call"]
fn codex_read_only_review_keeps_proc_empty_and_workspace_read_only() {
    codex_native_probe(true);
}

fn codex_native_probe(review: bool) {
    use devdesk_adapters::docker::{ContainerPurpose, ContainerSpec, DockerSandbox};
    use std::{
        fs, thread,
        time::{Duration, Instant},
    };
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let state = root.path().join("state");
    fs::create_dir_all(work.join("allowed")).unwrap();
    fs::create_dir_all(state.join("codex")).unwrap();
    let policy = if review {
        PermissionPolicy {
            filesystem: FilesystemPermission::ReadOnly,
            ..PermissionPolicy::full_access()
        }
    } else {
        PermissionPolicy {
            filesystem: FilesystemPermission::Scoped {
                rules: vec![
                    PathPermission {
                        path: "/".into(),
                        access: FileAccess::Read,
                    },
                    PathPermission {
                        path: "/work/allowed".into(),
                        access: FileAccess::ReadWrite,
                    },
                ],
            },
            network: NetworkPermission::Disabled,
            tools: ToolPermission::AllAvailable,
        }
    };
    let plan = permission_fixture::compile(HarnessProvider::Codex, scope(), policy).unwrap();
    assert_eq!(
        plan.isolation.credential_boundary,
        if review {
            "container-trust"
        } else {
            "confined-tools"
        }
    );
    fs::write(state.join("canary"), "isolation-test-only").unwrap();
    fs::write(
        state.join("codex/config.toml"),
        permissions::codex_config(&plan),
    )
    .unwrap();
    let command = if review {
        permissions::codex_command(
            &plan,
            &[
                "sandbox",
                "--",
                "node",
                "-e",
                r#"
            const fs = require("fs");
            if (fs.existsSync("/proc/self/environ") || fs.readdirSync("/proc").length) process.exit(6);
            if (!fs.existsSync("/work/allowed")) process.exit(7);
            try { fs.writeFileSync("/work/allowed/proof", "bad"); process.exit(8); } catch {}
            if (process.argv.slice(1).join(" ") !== "--proc /proc") process.exit(9);
        "#,
                "--",
                "--proc",
                "/proc",
            ],
        )
    } else {
        permissions::codex_command(
            &plan,
            &[
                "sandbox",
                "--",
                "node",
                "-e",
                "const fs=require('fs');fs.writeFileSync('/work/allowed/proof','native-scoped-ok');try{fs.writeFileSync('/work/prohibited','bad');process.exit(3)}catch{}try{fs.readFileSync('/state/canary');process.exit(4)}catch{}",
            ],
        )
    };
    let image = support::image("codex");
    let spec = ContainerSpec {
        workspace_history: None,
        credential_directory: None,
        domain_sdk: None,
        host_gateway: false,
        permissions: Some(plan),
        purpose: ContainerPurpose::Harness,
        project_id: id(),
        session_id: id(),
        operation_id: id(),
        image_id: image,
        workspace_dir: work.clone(),
        state,
        writable: !review,
        writable_subdirectories: vec![],
        read_only_subdirectories: vec![],
        network: true,
        nested_sandbox: true,
        command,
        credential_env_file: None,
        profile_file: None,
        bridge_file: None,
        runner_file: None,
        skill_directory: None,
        command_output_directory: None,
        sensitive_output: false,
        profile_target: None,
    };
    let sandbox = DockerSandbox::new(root.path()).unwrap();
    sandbox.create(&spec).unwrap();
    sandbox.start(&spec.operation_id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while sandbox
        .inspect(&spec.operation_id)
        .unwrap()
        .is_some_and(|r| r.running)
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(100));
    }
    let logs = sandbox.logs_split(&spec.operation_id).unwrap();
    let exit = sandbox
        .inspect(&spec.operation_id)
        .unwrap()
        .unwrap()
        .exit_code;
    sandbox.stop(&spec.operation_id).unwrap();
    sandbox.remove(&spec.operation_id).unwrap();
    assert_eq!(exit, 0, "{logs:?}");
    if review {
        assert!(!work.join("allowed/proof").exists());
        return;
    }
    assert_eq!(
        fs::read_to_string(work.join("allowed/proof")).unwrap(),
        "native-scoped-ok"
    );
    assert!(!work.join("prohibited").exists());
}

#[test]
#[ignore = "requires a real Docker daemon and pinned Node image"]
fn full_access_container_writes_and_exposes_only_its_declared_trust_scope() {
    use devdesk_adapters::docker::{ContainerPurpose, ContainerSpec, DockerSandbox};
    use std::{
        fs, thread,
        time::{Duration, Instant},
    };
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let state = root.path().join("state");
    fs::create_dir(&work).unwrap();
    fs::create_dir(&state).unwrap();
    fs::write(state.join("canary"), "FAKE_CONTAINER_PERMISSION_CANARY").unwrap();
    let image = support::image("codex");
    let mut scope = scope();
    scope.work_type = WorkType::Workflow;
    scope.writable_paths = vec![".".into()];
    let plan = permission_fixture::compile(
        HarnessProvider::Codex,
        scope,
        PermissionPolicy::full_access(),
    )
    .unwrap();
    let spec=ContainerSpec { workspace_history: None, credential_directory: None, domain_sdk: None,host_gateway:false, permissions:Some(plan),purpose:ContainerPurpose::Harness,project_id:id(),session_id:id(),operation_id:id(),image_id:image,workspace_dir:work.clone(),state:state.clone(),writable:true,writable_subdirectories:vec![],read_only_subdirectories:vec![],network:true,command:vec!["sh".into(),"-c".into(),"test -r /state/canary && printf '#!/bin/sh\nprintf executable' > /tmp/permission-probe && chmod +x /tmp/permission-probe && /tmp/permission-probe > /work/proof && test ! -e /var/run/docker.sock".into()],nested_sandbox:false,credential_env_file:None,profile_file:None,bridge_file:None,runner_file:None,skill_directory:None,command_output_directory:None,sensitive_output:false,profile_target:None};
    let sandbox = DockerSandbox::new(root.path()).unwrap();
    let receipt = sandbox.create(&spec).unwrap();
    let inspect = std::process::Command::new("docker")
        .args(["inspect", &receipt.id])
        .output()
        .unwrap();
    let actual: serde_json::Value = serde_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(actual[0]["HostConfig"]["ReadonlyRootfs"], false);
    assert_eq!(actual[0]["HostConfig"]["Privileged"], false);
    assert_eq!(actual[0]["HostConfig"]["NetworkMode"], "bridge");
    assert!(
        !actual[0]["HostConfig"]["SecurityOpt"]
            .to_string()
            .contains("devdesk-harness")
    );
    sandbox.start(&spec.operation_id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while sandbox
        .inspect(&spec.operation_id)
        .unwrap()
        .is_some_and(|r| r.running)
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(50));
    }
    let logs = sandbox.logs(&spec.operation_id).unwrap();
    let exit = sandbox
        .inspect(&spec.operation_id)
        .unwrap()
        .unwrap()
        .exit_code;
    let proof = fs::read_to_string(work.join("proof"));
    sandbox.stop(&spec.operation_id).unwrap();
    sandbox.remove(&spec.operation_id).unwrap();
    assert_eq!(exit, 0, "{logs}");
    assert_eq!(proof.unwrap(), "executable");
}

#[test]
#[ignore = "requires actual Docker and pinned Codex image; no model call"]
fn outer_scoped_mounts_accept_user_defined_directory_names() {
    use devdesk_adapters::docker::{ContainerPurpose, ContainerSpec, DockerSandbox};
    use std::{
        fs, thread,
        time::{Duration, Instant},
    };
    let root = tempfile::tempdir().unwrap();
    let work = root.path().join("work");
    let state = root.path().join("state");
    fs::create_dir_all(work.join("quality/checks")).unwrap();
    fs::create_dir_all(&state).unwrap();
    let image = support::image("codex");
    let spec=ContainerSpec{workspace_history: None, credential_directory: None, domain_sdk:None,host_gateway:false,permissions:None,purpose:ContainerPurpose::Harness,project_id:id(),session_id:id(),operation_id:id(),image_id:image,workspace_dir:work.clone(),state,writable:false,writable_subdirectories:vec!["quality/checks".into()],read_only_subdirectories:vec![],network:false,nested_sandbox:false,command:vec!["node".into(),"-e".into(),"const fs=require('fs');fs.writeFileSync('/work/quality/checks/proof','arbitrary-path');try{fs.writeFileSync('/work/prohibited','bad');process.exit(3)}catch{}".into()],credential_env_file:None,profile_file:None,bridge_file:None,runner_file:None,skill_directory:None,command_output_directory:None,sensitive_output:false,profile_target:None};
    let sandbox = DockerSandbox::new(root.path()).unwrap();
    sandbox.create(&spec).unwrap();
    sandbox.start(&spec.operation_id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while sandbox
        .inspect(&spec.operation_id)
        .unwrap()
        .is_some_and(|r| r.running)
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(50));
    }
    let logs = sandbox.logs(&spec.operation_id).unwrap();
    let exit = sandbox
        .inspect(&spec.operation_id)
        .unwrap()
        .unwrap()
        .exit_code;
    sandbox.stop(&spec.operation_id).unwrap();
    sandbox.remove(&spec.operation_id).unwrap();
    assert_eq!(exit, 0, "{logs}");
    assert_eq!(
        fs::read_to_string(work.join("quality/checks/proof")).unwrap(),
        "arbitrary-path"
    );
    assert!(!work.join("prohibited").exists());
    for (writable, read_only, script) in [
        (
            true,
            "quality/checks",
            "const fs=require('fs');fs.writeFileSync('/work/root-write','allowed');try{fs.writeFileSync('/work/quality/checks/forbidden','bad');process.exit(3)}catch{}",
        ),
        (
            false,
            ".",
            "const fs=require('fs');try{fs.writeFileSync('/work/dot-write','bad');process.exit(3)}catch{}",
        ),
    ] {
        let mut next = spec.clone();
        next.operation_id = id();
        next.writable = writable;
        next.writable_subdirectories.clear();
        next.read_only_subdirectories = vec![read_only.into()];
        next.command = vec!["node".into(), "-e".into(), script.into()];
        sandbox.create(&next).unwrap();
        sandbox.start(&next.operation_id).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while sandbox
            .inspect(&next.operation_id)
            .unwrap()
            .is_some_and(|r| r.running)
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(50));
        }
        let logs = sandbox.logs(&next.operation_id).unwrap();
        let exit = sandbox
            .inspect(&next.operation_id)
            .unwrap()
            .unwrap()
            .exit_code;
        sandbox.stop(&next.operation_id).unwrap();
        sandbox.remove(&next.operation_id).unwrap();
        assert_eq!(exit, 0, "{logs}");
    }
    assert!(work.join("root-write").exists());
    assert!(!work.join("quality/checks/forbidden").exists());
    assert!(!work.join("dot-write").exists());
}
