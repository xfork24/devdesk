//! Compile portable access policies into the fixed provider/container contracts.
use super::*;
use std::collections::BTreeMap;

pub(crate) const PI_TOOL_POLICY: &[u8] =
    include_bytes!("../../../../permissions/backends/pi/tool-policy.js");

pub const LINUX_APPARMOR_POLICY: &str =
    include_str!("../../../../permissions/backends/docker/apparmor/devdesk-harness-v2.apparmor");

pub const ACP_TOOL_POLICY: &[u8] =
    include_bytes!("../../../../permissions/backends/acp/tool-policy.mjs");

/// The hook Claude Code runs before every tool; it decides with the shared ACP policy.
pub(crate) const CLAUDE_HOOK: &[u8] =
    include_bytes!("../../../../permissions/backends/claude/hook.mjs");

pub(crate) const MCODE_SKILL_ROOT: &str = "/state/mcode/skills";

pub(crate) const ZCODE_BRIDGE: &[u8] =
    include_bytes!("../../../../permissions/backends/zcode/bridge.mjs");
pub(crate) const ZCODE_POLICY: &[u8] =
    include_bytes!("../../../../permissions/backends/zcode/tool-policy.mjs");

pub(crate) fn harness_backend(provider: HarnessProvider) -> &'static str {
    match provider {
        HarnessProvider::Codex => "codex-native-v1",
        HarnessProvider::Dsh => "dsh-native-v1",
        HarnessProvider::Pi => "pi-extension-v1",
        HarnessProvider::Opencode => "opencode-plugin-v1",
        HarnessProvider::Mcode => "mcode-hooks-v1",
        HarnessProvider::Zcode => "zcode-hooks-v1",
        HarnessProvider::ClaudeCode => "claude-code-hooks-v1",
    }
}

pub fn capabilities(provider: HarnessProvider) -> PermissionCapabilities {
    PermissionCapabilities {
        backend: provider.as_str().into(),
        version: runtime_preparation::default_version(provider),
        recipe_digest: match provider {
            HarnessProvider::Codex => runtime_preparation::default_codex_recipe_digest(),
            HarnessProvider::Dsh => runtime_preparation::default_dsh_recipe_digest(),
            HarnessProvider::Pi => runtime_preparation::default_pi_recipe_digest(),
            HarnessProvider::Opencode | HarnessProvider::Mcode | HarnessProvider::Zcode | HarnessProvider::ClaudeCode => runtime_preparation::packaged_recipe(provider).recipe_digest(),
        },
        filesystem: vec![
            "full_access".into(),
            "read_only".into(),
            "scoped_worktree_writes".into(),
        ],
        network: if matches!(provider, HarnessProvider::Pi | HarnessProvider::ClaudeCode) || provider.traits().tool_transport == ToolTransport::HostMcp { vec!["enabled".into()] } else { vec!["enabled".into(), "disabled_tools".into()] },
        tools: if provider != HarnessProvider::Codex {
            vec!["all_available".into(), "restricted".into()]
        } else {
            vec!["all_available".into()]
        },
        limitations: vec![
            "outer Docker restricts network to model, MCP and approved HTTPS installation origins; tool-specific destination rules are unsupported".into(),
            "scope is constrained by the registered workspace and Docker mounts".into(),
            "Full access trusts every process inside this container".into(),
            match provider {
                HarnessProvider::Dsh => "scoped writes must be enforceable by the frozen execution-scope mounts".into(),
                HarnessProvider::Codex => "scoped writes use the native named permissions profile".into(),
                HarnessProvider::Opencode | HarnessProvider::Mcode | HarnessProvider::Zcode => "bridge tools require a local Docker daemon; platform tools require the frozen workflow or controller scope".into(),
                HarnessProvider::ClaudeCode => "shell requires full access and a trusted container, which can read the signed-in account; read-only and scoped modes use file tools and frozen mounts".into(),
                HarnessProvider::Pi => "shell requires full access and a trusted container; read-only and scoped modes use file tools and frozen mounts".into(),
            },
        ],
    }
}
pub(crate) const DSH_TOOL_POLICY: &[u8] =
    include_bytes!("../../../../permissions/backends/dsh/tool-policy.mjs");
pub(crate) const DSH_RUNNER: &[u8] =
    include_bytes!("../../../../permissions/backends/dsh/bwrap-runner.sh");
pub(crate) const DSH_POLICY_PACKAGE: &str =
    include_str!("../../../../permissions/backends/dsh/package.json");

pub fn asset_digests() -> BTreeMap<String, String> {
    static DIGESTS: std::sync::OnceLock<BTreeMap<String, String>> = std::sync::OnceLock::new();
    DIGESTS.get_or_init(embedded_asset_digests).clone()
}
fn embedded_asset_digests() -> BTreeMap<String, String> {
    [
        (
            "docker/seccomp/nested-v1.json",
            include_bytes!("../../../../permissions/backends/docker/seccomp/nested-v1.json")
                .as_slice(),
        ),
        (
            "docker/apparmor/devdesk-harness-v2.apparmor",
            LINUX_APPARMOR_POLICY.as_bytes(),
        ),
        ("dsh/bwrap-runner.sh", DSH_RUNNER),
        ("dsh/tool-policy.mjs", DSH_TOOL_POLICY),
        ("pi/tool-policy.js", PI_TOOL_POLICY),
        ("acp/tool-policy.mjs", ACP_TOOL_POLICY),
        (
            "opencode/plugin.mjs",
            include_bytes!("../../../../permissions/backends/opencode/plugin.mjs").as_slice(),
        ),
        ("claude/hook.mjs", CLAUDE_HOOK),
        ("zcode/bridge.mjs", ZCODE_BRIDGE),
        ("zcode/tool-policy.mjs", ZCODE_POLICY),
    ]
    .into_iter()
    .map(|(n, b)| (n.into(), format!("{:x}", Sha256::digest(b))))
    .collect()
}
pub fn compile_resolved_permissions(
    provider: HarnessProvider,
    scope: ExecutionScope,
    harness: ResolvedPermission,
    sandbox: ResolvedPermission,
    approval: ApprovalPolicy,
) -> Result<ExecutionPermissions> {
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../../permissions/backends/manifest.json"
    ))
    .map_err(storage)?;
    for (path, digest) in asset_digests() {
        if manifest["assets"][&path]["sha256"] != digest {
            return Err(err(
                "permission_asset_mismatch",
                format!("权限后端摘要漂移: {path}"),
            ));
        }
    }
    let acp = provider.traits().tool_transport == ToolTransport::HostMcp;
    let mut harness_protected = vec![".codex", ".agents"];
    if provider == HarnessProvider::Zcode {
        harness_protected.extend([".zcode", "zcode.json"]);
    }
    if provider == HarnessProvider::Mcode {
        harness_protected.extend([".minimax", ".mcp.json"]);
    }
    if provider == HarnessProvider::ClaudeCode {
        harness_protected.extend([".claude", ".mcp.json"]);
    }
    let protected_metadata = devdesk_core::protected_workspace_paths(&harness_protected, None);
    // No sandbox of their own: a policy in the CLI and the frozen mounts.
    let hooked = matches!(provider, HarnessProvider::Pi | HarnessProvider::ClaudeCode);
    let nested = !acp
        && !hooked
        && (harness.policy.filesystem != FilesystemPermission::FullAccess
            || harness.policy.network != NetworkPermission::Enabled);
    let mut result = ExecutionPermissions {
        binding_lock: None,
        harness: harness.clone(),
        sandbox: sandbox.clone(),
        approval,
        scope,
        isolation: SandboxIsolation {
            protected_metadata,
            read_only_root: sandbox.policy.filesystem != FilesystemPermission::FullAccess,
            executable_tmp: true,
            nested_sandbox: nested,
            backend: if nested {
                "docker-nested-v2"
            } else {
                "docker-default-v1"
            }
            .into(),
            credential_boundary: if confined(provider, &harness.policy) {
                "confined-tools"
            } else {
                "container-trust"
            }
            .into(),
        },
        limits: ResourceLimits::default(),
        enforcement: PermissionEnforcementPlan {
            native_options: Some(NativePermissionOptions {
                provider,
                version: runtime_preparation::default_version(provider),
                sandbox_mode: match (&harness.policy.filesystem, provider) {
                    (FilesystemPermission::FullAccess, HarnessProvider::Codex)
                        if harness.policy.network == NetworkPermission::Enabled =>
                    {
                        "externalSandbox"
                    }
                    (_, HarnessProvider::Codex) => "namedProfile",
                    (FilesystemPermission::FullAccess, HarnessProvider::Dsh) => {
                        "danger-full-access"
                    }
                    (FilesystemPermission::ReadOnly, HarnessProvider::Dsh) => "read-only",
                    (_, HarnessProvider::Dsh) => "workspace-write",
                    (
                        _,
                        HarnessProvider::Pi
                        | HarnessProvider::Opencode
                        | HarnessProvider::Mcode
                        | HarnessProvider::Zcode
                        | HarnessProvider::ClaudeCode,
                    ) => "frozen-mounts",
                }
                .into(),
                profile: "devdesk".into(),
                approval_policy: match (approval, provider) {
                    (ApprovalPolicy::Never, _) => "never",
                    (_, HarnessProvider::Codex) => "on-request",
                    _ => "ask",
                }
                .into(),
            }),
            compiler_version: "permission-compiler/v2".into(),
            harness_backend: harness_backend(provider).into(),
            sandbox_backend: if nested {
                "docker-nested-v2"
            } else {
                "docker-default-v1"
            }
            .into(),
            rules: [
                (
                    "harness.filesystem".into(),
                    if provider == HarnessProvider::Pi {
                        "pi-extension-and-docker-mounts"
                    } else if provider == HarnessProvider::ClaudeCode {
                        "claude-hooks-and-docker-mounts"
                    } else if acp {
                        "acp-policy-and-docker-mounts"
                    } else {
                        "provider-native"
                    }
                    .into(),
                ),
                (
                    "harness.network".into(),
                    if acp || hooked {
                        "docker-network"
                    } else {
                        "provider-native-or-confined-runner"
                    }
                    .into(),
                ),
                ("sandbox.filesystem".into(), "docker-mounts-and-user".into()),
                ("sandbox.network".into(), "docker-network".into()),
                (
                    "execution_scope".into(),
                    "coordinator-and-docker-mounts".into(),
                ),
            ]
            .into(),
            asset_digests: asset_digests(),
        },
    };
    result.harness.policy.canonicalize();
    result.sandbox.policy.canonicalize();
    validate_execution_permissions(&result, provider)?;
    Ok(result)
}
fn confined(provider: HarnessProvider, policy: &PermissionPolicy) -> bool {
    matches!(provider, HarnessProvider::Codex | HarnessProvider::Dsh)
        && policy.network == NetworkPermission::Disabled
        && policy.filesystem != FilesystemPermission::FullAccess
}

pub fn validate_execution_permissions(
    p: &ExecutionPermissions,
    provider: HarnessProvider,
) -> Result<()> {
    if confined(provider, &p.harness.policy)
        && (p.isolation.credential_boundary != "confined-tools" || !p.isolation.nested_sandbox)
    {
        return Err(err(
            "permission_unsupported",
            "受限工具需要独立进程和凭据边界，请重新编译冻结权限",
        ));
    }
    p.harness.policy.validate()?;
    p.sandbox.policy.validate()?;
    for (layer, policy) in [
        ("harness", &p.harness.policy),
        ("sandbox", &p.sandbox.policy),
    ] {
        if let NetworkPermission::Allowlist { destinations } = &policy.network {
            if layer == "harness" {
                return Err(err(
                    "permission_unsupported",
                    "harness.network.allowlist 无法与模型连接独立隔离，当前后端不支持",
                ));
            }
            for destination in destinations {
                crate::harness::egress::installation_route(destination).map_err(|error| {
                    err(
                        "permission_unsupported",
                        format!("sandbox.network.allowlist: {}", error.message),
                    )
                })?;
            }
        }
        if let FilesystemPermission::Scoped { rules } = &policy.filesystem {
            for r in rules {
                if r.access == FileAccess::Deny
                    || (r.access == FileAccess::ReadWrite
                        && r.path != "/work"
                        && !r.path.starts_with("/work/"))
                {
                    return Err(err(
                        "permission_unsupported",
                        format!(
                            "{layer}.filesystem: 当前后端只支持 /work 内的限定写，拒绝读取需要独立执行后端"
                        ),
                    ));
                }
            }
        }
    }
    if p.sandbox.policy.tools != ToolPermission::AllAvailable {
        return Err(err(
            "permission_unsupported",
            "Docker 不理解 Harness 工具名；请在 Harness 上配置工具规则",
        ));
    }
    if p.sandbox.policy.network == NetworkPermission::Disabled {
        return Err(err(
            "permission_conflict",
            "Sandbox 网络关闭会阻止模型连接；工具禁网请修改 Harness 权限",
        ));
    }
    match provider {
        HarnessProvider::Codex if p.harness.policy.tools != ToolPermission::AllAvailable => {
            return Err(err(
                "permission_unsupported",
                "Codex 固定版本没有通用工具白名单接口",
            ));
        }
        HarnessProvider::Dsh if p.harness.policy.network == NetworkPermission::Disabled => {
            if p.harness.policy.filesystem == FilesystemPermission::FullAccess {
                return Err(err(
                    "permission_unsupported",
                    "DSH 工具禁网需要 read_only 或 scoped 文件模式以启用原生沙箱执行器",
                ));
            }
            // The DSH tool boundary exposes only the isolated runner and
            // questions when networking is off. Reject incompatible named grants.
            if let ToolPermission::Restricted { allow, .. } = &p.harness.policy.tools
                && allow
                    .iter()
                    .any(|n| !["bash", "ask_user_question"].contains(&n.as_str()))
            {
                return Err(err(
                    "permission_unsupported",
                    "DSH 工具禁网只支持受控 bash 和用户问答",
                ));
            }
        }
        HarnessProvider::Pi
        | HarnessProvider::Opencode
        | HarnessProvider::Mcode
        | HarnessProvider::Zcode
        | HarnessProvider::ClaudeCode
            if p.harness.policy.network != NetworkPermission::Enabled =>
        {
            return Err(err(
                "permission_unsupported",
                "该 Harness 缺少独立工具禁网执行器",
            ));
        }
        _ => {}
    }
    if provider != HarnessProvider::Codex
        && let FilesystemPermission::Scoped { rules } = &p.harness.policy.filesystem
    {
        // DSH's immutable session cwd always grants the whole workspace in
        // workspace-write mode. Additional roots cannot narrow that grant.
        // Accept only restrictions already enforced by the outer scope mounts.
        let absolute = |path: &str| {
            if path == "." {
                "/work".to_string()
            } else {
                format!("/work/{path}")
            }
        };
        let within = |path: &str, parent: &str| {
            path == parent
                || path
                    .strip_prefix(parent)
                    .is_some_and(|s| s.starts_with('/'))
        };
        let writable: Vec<_> = p.scope.writable_paths.iter().map(|v| absolute(v)).collect();
        let readonly: Vec<_> = p
            .scope
            .read_only_paths
            .iter()
            .map(|v| absolute(v))
            .collect();
        let enforced = p.harness.policy.file_access("/") == FileAccess::Read
            && writable
                .iter()
                .all(|v| p.harness.policy.file_access(v) == FileAccess::ReadWrite)
            && rules
                .iter()
                .filter(|r| r.access == FileAccess::Read)
                .all(|r| {
                    !writable.iter().any(|v| within(&r.path, v))
                        || readonly.iter().any(|v| within(&r.path, v))
                });
        if !enforced {
            return Err(err(
                "permission_unsupported",
                "所选 Harness 的 scoped 限制须由冻结 ExecutionScope 挂载落实",
            ));
        }
    }
    if !p.scope.writable_paths.is_empty()
        && (p.sandbox.policy.filesystem == FilesystemPermission::ReadOnly
            || p.harness.policy.filesystem == FilesystemPermission::ReadOnly)
    {
        return Err(err(
            "permission_conflict",
            "正式写入阶段的执行范围与只读 Permission 冲突",
        ));
    }
    Ok(())
}
pub fn codex_sandbox_policy(p: &ExecutionPermissions) -> Value {
    if p.harness.policy.filesystem == FilesystemPermission::FullAccess
        && p.harness.policy.network == NetworkPermission::Enabled
    {
        json!({"type":"externalSandbox","networkAccess":"enabled"})
    } else if p.harness.policy.filesystem == FilesystemPermission::ReadOnly {
        json!({"type":"readOnly","networkAccess":p.harness.policy.network==NetworkPermission::Enabled})
    } else {
        let mut roots = match &p.harness.policy.filesystem {
            FilesystemPermission::Scoped { rules } => rules
                .iter()
                .filter(|r| r.access == FileAccess::ReadWrite)
                .map(|r| r.path.clone())
                .collect::<Vec<_>>(),
            _ => vec!["/work".into()],
        };
        roots.push(WORKSPACE_RUNTIME_DIRECTORY.into());
        json!({"type":"workspaceWrite","writableRoots":roots,"networkAccess":p.harness.policy.network==NetworkPermission::Enabled})
    }
}
/// Codex installs its launcher in CODEX_HOME, which confined tools cannot
/// traverse. Use the same pinned executable through a private, fresh path in
/// this container. Never expose CODEX_HOME to make the launcher reachable.
pub fn codex_command(p: &ExecutionPermissions, args: &[&str]) -> Vec<String> {
    let mut command = if p.isolation.nested_sandbox {
        // Docker masks proc submounts. A second procfs mount fails on Docker
        // Desktop. Keep the inner PID namespace but expose only an empty,
        // read-only /proc. Never rewrite arguments following the separator.
        let script = r#"
dir=$(mktemp -d /tmp/devdesk-launch.XXXXXXXX)
cat >"$dir/bwrap" <<'RUNNER'
#!/bin/bash
set -eu
args=()
while (( $# )); do
    if [[ $1 == -- ]]; then break; fi
    if [[ $1 == --proc && ${2-} == /proc ]]; then
        args+=(--tmpfs /proc --remount-ro /proc)
        shift 2
        break
    fi
    args+=("$1")
    shift
done
exec /usr/bin/bwrap "${args[@]}" "$@"
RUNNER
chmod 500 "$dir/bwrap"
if [ "$1" = confined-tools ]; then
    for alias in codex-linux-sandbox apply_patch applypatch; do
        ln -s /usr/local/lib/node_modules/@openai/codex/node_modules/@openai/codex-linux-*/vendor/*/bin/codex "$dir/$alias"
        test -x "$dir/$alias"
    done
    # The pinned app-server otherwise hard-codes an alias beneath /state.
    mkdir -p "$CODEX_HOME/tmp"
    slot="$CODEX_HOME/tmp/arg0-linux"
    test ! -L "$slot" && { test -f "$slot" || (set -C; : > "$slot"); } || exit 1
fi
shift
export PATH="$dir:$PATH"
exec codex "$@"
"#;
        vec![
            "/bin/sh".into(),
            "-ec".into(),
            script.into(),
            "devdesk-codex".into(),
            p.isolation.credential_boundary.clone(),
        ]
    } else {
        vec!["codex".into()]
    };
    command.extend(args.iter().map(|s| s.to_string()));
    command
}

pub fn codex_config(p: &ExecutionPermissions) -> String {
    let approval = if p.approval == ApprovalPolicy::Never {
        "never"
    } else {
        "on-request"
    };
    if p.harness.policy.filesystem == FilesystemPermission::FullAccess
        && p.harness.policy.network == NetworkPermission::Enabled
    {
        return format!(
            "cli_auth_credentials_store=\"file\"\nsandbox_mode=\"danger-full-access\"\napproval_policy=\"{approval}\"\n[projects.\"/work\"]\ntrust_level=\"untrusted\"\n"
        );
    }
    let mut rules = BTreeMap::new();
    let root = match &p.harness.policy.filesystem {
        FilesystemPermission::FullAccess => "write",
        FilesystemPermission::ReadOnly => "read",
        FilesystemPermission::Scoped { .. } => "deny",
    };
    rules.insert(":root".to_string(), root);
    rules.insert(":minimal".to_string(), "read");
    if let FilesystemPermission::Scoped { rules: paths } = &p.harness.policy.filesystem {
        for r in paths {
            rules.insert(
                if r.path == "/" {
                    ":root".into()
                } else {
                    r.path.clone()
                },
                match r.access {
                    FileAccess::Deny => "deny",
                    FileAccess::Read => "read",
                    FileAccess::ReadWrite => "write",
                },
            );
        }
    }
    if p.isolation.credential_boundary == "confined-tools" {
        rules.insert("/state".into(), "deny");
    }
    if p.harness.policy.filesystem != FilesystemPermission::ReadOnly {
        rules.insert(WORKSPACE_RUNTIME_DIRECTORY.into(), "write");
    }
    let mut out = format!(
        "cli_auth_credentials_store=\"file\"\ndefault_permissions=\"devdesk\"\napproval_policy=\"{approval}\"\n[permissions.devdesk.filesystem]\n"
    );
    for (path, access) in rules {
        out.push_str(&format!(
            "{}=\"{access}\"\n",
            serde_json::to_string(&path).unwrap()
        ));
    }
    out.push_str(&format!("[permissions.devdesk.network]\nenabled={}\n[projects.\"/work\"]\ntrust_level=\"untrusted\"\n",p.harness.policy.network==NetworkPermission::Enabled));
    if p.harness.policy.network == NetworkPermission::Disabled {
        out = format!("web_search=\"disabled\"\n{out}");
    }
    if p.isolation.credential_boundary == "confined-tools" {
        out.push_str("[features]\nhooks=false\nplugins=false\napps=false\nmulti_agent=false\ncode_mode_host=true\nworkspace_dependencies=false\nskill_mcp_dependency_install=false\nbrowser_use=false\ncomputer_use=false\n");
    }
    out
}

pub fn dsh_profile(p: &ExecutionPermissions, instructions: &str, cwd: &str) -> Result<String> {
    let mode = match p.harness.policy.filesystem {
        FilesystemPermission::FullAccess => "danger-full-access",
        FilesystemPermission::ReadOnly => "read-only",
        FilesystemPermission::Scoped { .. } => "workspace-write",
    };
    let approval = if p.approval == ApprovalPolicy::Never {
        "never"
    } else {
        "ask"
    };
    let mut roots = match &p.harness.policy.filesystem {
        FilesystemPermission::Scoped { rules } => rules
            .iter()
            .filter(|r| r.access == FileAccess::ReadWrite)
            .map(|r| r.path.clone())
            .collect::<Vec<_>>(),
        _ => vec![],
    };
    if p.harness.policy.filesystem != FilesystemPermission::ReadOnly {
        roots.push(WORKSPACE_RUNTIME_DIRECTORY.into());
    }
    let persona = serde_json::to_string(instructions).map_err(storage)?;
    let cwd_yaml = serde_json::to_string(cwd).map_err(storage)?;
    let mut patch = format!(
        "- id: agent-instructions\n  disabled: true\n- id: session-telemetry-otel\n  disabled: true\n- id: session-log-deepseek\n  disabled: true\n- id: system-prompt\n  config:\n    personaPrefix: {persona}\n- id: sandbox-policy\n  config:\n    mode: {mode}\n    workspaceRoot: {cwd_yaml}\n    additionalWritableRoots: {}\n- id: approval\n  config:\n    policy: {approval}\n- id: permission\n  config:\n    defaultPreset: devdesk\n    presets:\n      devdesk:\n        sandbox: {mode}\n        approval: {approval}\n",
        serde_json::to_string(&roots).map_err(storage)?
    );
    patch.push_str(
        "- insert:\n  - id: devdesk-tool-boundary\n    name: /run/devdesk/tool-policy.mjs\n",
    );
    if p.isolation.nested_sandbox {
        let network = match p.harness.policy.network {
            NetworkPermission::Enabled => ", --allow-network",
            NetworkPermission::Disabled | NetworkPermission::Allowlist { .. } => "",
        };
        patch.push_str(&format!("- id: sandbox\n  config:\n    runnerCommand: [/bin/bash, /run/devdesk/runner{network}]\n    runnerFailureSignatures: ['bwrap:']\n"));
    }
    Ok(patch)
}

pub fn validate_runtime_version(installation: &RuntimeInstallation) -> Result<()> {
    installation.key.validate()?;
    require(
        installation.key.os == "linux"
            && matches!(installation.artifact, RuntimeArtifact::DockerImage { .. }),
        "工程执行需要完整 Linux Docker worker",
    )?;
    let digest = installation_recipe(installation);
    require(
        digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "运行安装缺少完整的配方来源摘要",
    )
}
/// The recipe is a separate provenance fact, never parsed from a display version.
pub fn installation_recipe(installation: &RuntimeInstallation) -> String {
    installation.recipe_digest.clone().unwrap_or_default()
}

#[cfg(test)]
mod recipe_tests {
    use super::*;

    #[test]
    fn permission_acceptance_uses_the_complete_registered_recipe_digest() {
        let digest = "c".repeat(64);
        let mut installation = RuntimeInstallation {
            recipe_digest: Some(digest.clone()),
            id: "recipe-regression".into(),
            key: RuntimeKey {
                provider: HarnessProvider::Codex,
                version: "independent-label".into(),
                os: "linux".into(),
                arch: "aarch64".into(),
            },
            artifact: RuntimeArtifact::DockerImage {
                image_id: format!("sha256:{}", "a".repeat(64)),
            },
            source: "test fixture".into(),
            license: "test".into(),
        };
        assert!(validate_runtime_version(&installation).is_ok());
        installation.key.version = "another-compatible-release".into();
        assert!(validate_runtime_version(&installation).is_ok());
        installation.recipe_digest = Some(digest[..16].into());
        assert!(validate_runtime_version(&installation).is_err());
        installation.recipe_digest = None;
        installation.key.version = format!("legacy+recipe.{digest}");
        assert!(validate_runtime_version(&installation).is_err());
    }
}
