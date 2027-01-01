//! Runtime profile files and the v2 compiler. Imports never execute policy assets.
use super::*;
use std::collections::BTreeMap;

pub fn permission_contract(s: &ProjectState, target: &PermissionTargetRef) -> Result<String> {
    let r = s.configuration(&target.revision_id)?;
    let kind = if target.kind == PermissionTargetKind::Harness {
        "harness"
    } else {
        "sandbox"
    };
    if !r.immutable || r.r#type != kind || r.content_hash != content_digest(&r.refs, &r.data) {
        return Err(err("revision_conflict", "权限目标摘要不一致"));
    }
    match target.kind {
        PermissionTargetKind::Harness => {
            let h: HarnessDefinition = r.decode()?;
            let provider: HarnessProvider = serde_json::from_value(json!(h.provider))
                .map_err(|_| err("permission_unsupported", "未知 Harness"))?;
            harness_execution_recipe(s, r)?;
            // Execution build identity remains frozen separately in RuntimeBinding.
            // A model-catalog/UI/schema change does not change permission semantics.
            let backend = match provider {
                HarnessProvider::Pi
                | HarnessProvider::Opencode
                | HarnessProvider::Mcode
                | HarnessProvider::Zcode
                | HarnessProvider::ClaudeCode => permissions::harness_backend(provider),
                HarnessProvider::Codex => "codex-native-v2",
                HarnessProvider::Dsh => "dsh-native-v2",
            };
            Ok(format!(
                "{backend}:{}",
                permission_semantics_digest(provider)
            ))
        }
        PermissionTargetKind::Sandbox => {
            let b: SandboxDefinition = r.decode()?;
            if b.provider != "docker" || b.runtime_version.is_empty() || b.enforcement.is_empty() {
                return Err(err("permission_unsupported", "未知 Sandbox 执行合同"));
            }
            Ok(format!(
                "docker-worker/v2:{}",
                permission_semantics_digest(HarnessProvider::Codex)
            ))
        }
    }
}

fn permission_semantics_digest(provider: HarnessProvider) -> &'static str {
    // Only the expected contract compiled into this binary is shared. Source
    // revisions, bindings, scopes and live assets are still checked on each use.
    static CODEX: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static DSH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static OPENCODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static ZCODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static MCODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static CLAUDE_CODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static PI: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    match provider {
        HarnessProvider::Codex => &CODEX,
        HarnessProvider::Dsh => &DSH,
        HarnessProvider::Pi => &PI,
        HarnessProvider::Opencode => &OPENCODE,
        HarnessProvider::Mcode => &MCODE,
        HarnessProvider::Zcode => &ZCODE,
        HarnessProvider::ClaudeCode => &CLAUDE_CODE,
    }
    .get_or_init(|| compute_permission_semantics_digest(provider))
}

fn compute_permission_semantics_digest(provider: HarnessProvider) -> String {
    digest_permission_semantics(
        provider,
        &permissions::asset_digests(),
        include_str!("../../../../permissions/backends/manifest.json"),
    )
}

fn digest_permission_semantics(
    provider: HarnessProvider,
    assets: &BTreeMap<String, String>,
    manifest: &str,
) -> String {
    describe_permission_semantics(
        provider,
        json!(permissions::capabilities(provider)),
        assets,
        manifest,
    )
}

fn describe_permission_semantics(
    provider: HarnessProvider,
    mut supported: Value,
    assets: &BTreeMap<String, String>,
    manifest: &str,
) -> String {
    supported.as_object_mut().unwrap().remove("version");
    supported.as_object_mut().unwrap().remove("recipe_digest");
    permission_content_hash(
        &json!({"revision":"portable-permissions/2","provider":provider,"capabilities":supported,"assets":assets,"manifest":manifest}),
    )
}

pub fn compile_permission_profiles(
    s: &ProjectState,
    lock: &VersionedPermissionLock,
    scope: Option<ExecutionScope>,
) -> Result<ExecutionPermissions> {
    compile_permission_profiles_at(s, lock, scope, &PermissionRelease::Current(vec![]))
}

/// The platform test executor uses a read-only, offline container without a
/// nested Harness or credentials. Validate historical grants without making
/// them executable by a Harness.
pub fn validate_platform_test_permissions(
    s: &ProjectState,
    lock: &VersionedPermissionLock,
) -> Result<()> {
    let scope = ExecutionScope {
        work_type: WorkType::Workflow,
        writable_paths: vec![],
        read_only_paths: vec![],
    };
    let current = compile_permission_profiles(s, lock, Some(scope.clone()));
    let Err(error) = current else {
        return Ok(());
    };
    if error.code != "permission_asset_mismatch" {
        return Err(error);
    }
    shipped_releases()
        .iter()
        .any(|release| {
            compile_permission_profiles_at(
                s,
                lock,
                Some(scope.clone()),
                &PermissionRelease::Shipped(vec![release]),
            )
            .is_ok()
        })
        .then_some(())
        .ok_or(error)
}

/// The digests of one shipped set of guard files, by path.
type GuardAssets = BTreeMap<String, String>;

/// One shipped release of the guards. `semantics` holds, per Harness, the digest
/// of everything its permission contract said then: the described capabilities,
/// the guard files and the manifest. It is recorded and never computed again from
/// this build, so a reworded limitation or a new manifest field leaves the
/// contracts that were already granted readable.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
struct GuardRelease {
    assets: GuardAssets,
    semantics: BTreeMap<String, String>,
}

enum PermissionRelease<'a> {
    V24,
    BatchA,
    /// Releases in `permissions/backends/releases.json` with the same guard files.
    Shipped(Vec<&'a GuardRelease>),
    /// The guard files of this build. A frozen grant may also carry the contract
    /// of a listed release that had the same files and described them otherwise.
    Current(Vec<&'a GuardRelease>),
}

/// Every release of the guards since the manifest took its present form, newest
/// first; the first one is what this build carries.
fn shipped_releases() -> &'static [GuardRelease] {
    #[derive(serde::Deserialize)]
    struct Releases {
        releases: Vec<GuardRelease>,
    }
    static RELEASES: std::sync::OnceLock<Vec<GuardRelease>> = std::sync::OnceLock::new();
    RELEASES.get_or_init(|| {
        serde_json::from_str::<Releases>(include_str!(
            "../../../../permissions/backends/releases.json"
        ))
        .expect("the embedded guard releases are checked by a test")
        .releases
    })
}

/// Reissue active bindings from known releases under the current enforcement
/// rules. Existing binding IDs remain available to frozen work and history.
pub fn refresh_active_bindings(s: &mut ProjectState, scope: &Scope) -> Result<()> {
    let mut assignments = BTreeMap::new();
    for row in s
        .governance
        .iter()
        .filter(|r| r.r#type == "permission_assignment" && &r.scope == scope)
    {
        let latest = assignments.entry(&row.definition_id).or_insert(row);
        if latest.version < row.version {
            *latest = row;
        }
    }
    let mut changes = Vec::new();
    for assignment in assignments.into_values() {
        let target: PermissionTargetRef =
            serde_json::from_value(assignment.data["target"].clone()).map_err(storage)?;
        if !permission_target(s, target.kind, &target.revision_id)
            .is_ok_and(|candidate| candidate == target)
        {
            continue;
        }
        let Ok(bound) =
            resolve_bound_permission(s, target.clone(), &PermissionSelection::FollowTarget)
        else {
            continue;
        };
        let Ok(current) = permission_contract(s, &target) else {
            continue;
        };
        let saved = &bound.binding.enforcement_contract;
        if saved == &current
            || bound.binding_hash != content_digest(&References::new(), &json!(bound.binding))
        {
            continue;
        }
        let provider = if target.kind == PermissionTargetKind::Sandbox {
            HarnessProvider::Codex
        } else {
            let harness: HarnessDefinition = s.configuration(&target.revision_id)?.decode()?;
            serde_json::from_value(json!(harness.provider)).map_err(storage)?
        };
        let recognized = shipped_releases().iter().any(|release| {
            shipped_permission_contract(&current, provider, release).as_ref() == Some(saved)
        }) || [PermissionRelease::V24, PermissionRelease::BatchA]
            .into_iter()
            .any(|release| {
                historical_permission_contract(&release, provider, target.kind)
                    .is_ok_and(|contract| contract == saved)
            });
        if recognized && preflight_profile(s, &target, &bound.profile).is_ok() {
            changes.push(json!({
                "target": target,
                "permission_revision_id": bound.profile.id,
                "expected_revision": assignment.version,
                "enforcement_contract": current,
            }));
        }
    }
    if !changes.is_empty() {
        devdesk_core::apply_permission_bindings(s, &changes)?;
    }
    Ok(())
}

/// The contract that release gave the same target, as it was recorded.
fn shipped_permission_contract(
    current: &str,
    provider: HarnessProvider,
    release: &GuardRelease,
) -> Option<String> {
    let backend = current.split_once(':')?.0;
    let digest = release.semantics.get(provider.as_str())?;
    Some(format!("{backend}:{digest}"))
}

/// Restore only the shipped asset sets. Keeping the original asset map also
/// preserves the runtime guard that requires a successor for a stale binding.
pub(crate) fn restore_permission_profiles(
    s: &ProjectState,
    lock: &VersionedPermissionLock,
    scope: ExecutionScope,
    assets: Option<&Value>,
) -> Result<ExecutionPermissions> {
    restore_permission_profiles_from(s, lock, scope, assets, shipped_releases())
}

fn restore_permission_profiles_from(
    s: &ProjectState,
    lock: &VersionedPermissionLock,
    scope: ExecutionScope,
    assets: Option<&Value>,
    releases: &[GuardRelease],
) -> Result<ExecutionPermissions> {
    let (release, assets) = frozen_release(assets, releases)?;
    let mut compiled = compile_permission_profiles_at(s, lock, Some(scope), &release)?;
    // Preserve both backend identifiers when reading an old nested run.
    // The adapter still checks the frozen digests before any new execution.
    if compiled.isolation.nested_sandbox
        && assets.contains_key("docker/apparmor/devdesk-harness-v1.apparmor")
    {
        compiled.isolation.backend = "docker-nested-v1".into();
        compiled.enforcement.sandbox_backend = "docker-nested-v1".into();
    }
    compiled.enforcement.asset_digests = assets;
    Ok(compiled)
}

/// The release a frozen grant was made under, and the guard set it recorded.
fn frozen_release<'a>(
    assets: Option<&Value>,
    releases: &'a [GuardRelease],
) -> Result<(PermissionRelease<'a>, GuardAssets)> {
    let is = |known: &GuardAssets| assets.is_some_and(|assets| *assets == json!(known));
    // The oldest of them were also shipped before the ZCode guards existed.
    let without_zcode = |release: &GuardRelease| -> GuardAssets {
        release
            .assets
            .iter()
            .filter(|(name, _)| !name.starts_with("zcode/"))
            .map(|(name, digest)| (name.clone(), digest.clone()))
            .collect()
    };
    let listed: Vec<&GuardRelease> = releases
        .iter()
        .filter(|release| is(&release.assets) || is(&without_zcode(release)))
        .collect();
    let current = permissions::asset_digests();
    if is(&current) {
        return Ok((PermissionRelease::Current(listed), current));
    }
    if let Some(first) = listed.first() {
        let recorded = if is(&first.assets) {
            first.assets.clone()
        } else {
            without_zcode(first)
        };
        return Ok((PermissionRelease::Shipped(listed), recorded));
    }
    let v24 = v24_asset_digests();
    if assets.is_none() || is(&v24) {
        return Ok((PermissionRelease::V24, v24));
    }
    let mut batch_a = v24;
    batch_a.insert(
        "pi/tool-policy.js".into(),
        "38f7293aa8ff22a7489bfea96dc4023c07e86fcba0ebba3d9e5147c1bf1bdedc".into(),
    );
    require(is(&batch_a), "冻结权限资产版本无法还原")?;
    Ok((PermissionRelease::BatchA, batch_a))
}

fn v24_asset_digests() -> BTreeMap<String, String> {
    [
        (
            "docker/apparmor/devdesk-harness-v1.apparmor",
            "3af35216df62da5ff6bfbe54b47506b219f26ccc99c944d84b826d66870cdb2c",
        ),
        (
            "docker/seccomp/nested-v1.json",
            "59f1355dfae05a77e70c47612c5ff348e73eace00985ade538d87969290f3120",
        ),
        (
            "dsh/bwrap-runner.sh",
            "e91f503cd7dd11241ce676b8b0ce7d4c2e6e8b31d6a6182e62701dbf7be49766",
        ),
        (
            "dsh/tool-policy.mjs",
            "e3e4e2d15a7d12597fb83dc81f4a307430424fdbdd0a109dd91a2d9dd8833e1e",
        ),
    ]
    .into_iter()
    .map(|(path, digest)| (path.into(), digest.into()))
    .collect()
}

fn historical_permission_contract(
    release: &PermissionRelease<'_>,
    provider: HarnessProvider,
    kind: PermissionTargetKind,
) -> Result<&'static str> {
    use PermissionRelease::{BatchA, V24};
    use PermissionTargetKind::{Harness, Sandbox};
    match (release, kind, provider) {
        (V24, Sandbox, _) => {
            Ok("docker-worker/v2:3feccb12fca08ceb44e6bf5c812b534559f3eb17b7bc72a1b32dff462e77d3ac")
        }
        (V24, Harness, HarnessProvider::Codex) => {
            Ok("codex-native-v2:3feccb12fca08ceb44e6bf5c812b534559f3eb17b7bc72a1b32dff462e77d3ac")
        }
        (V24, Harness, HarnessProvider::Dsh) => {
            Ok("dsh-native-v2:cda3d9f5b1e11873902258b101ffa0f60e85b408b18bbab25e87e68d21145176")
        }
        (BatchA, Sandbox, _) => {
            Ok("docker-worker/v2:c41cccb1e32941b4b4a87fe706254e844025d3bc1d221339e106e59b608c5e91")
        }
        (BatchA, Harness, HarnessProvider::Codex) => {
            Ok("codex-native-v2:c41cccb1e32941b4b4a87fe706254e844025d3bc1d221339e106e59b608c5e91")
        }
        (BatchA, Harness, HarnessProvider::Dsh) => {
            Ok("dsh-native-v2:ff588b6d666e95d11e2b78ac06a616757dbff3af46775cf990c1536e95549de2")
        }
        (BatchA, Harness, HarnessProvider::Pi) => {
            Ok("pi-extension-v1:ffd3f381936efd0d295278d586fd72ec755b81cda761be329d72e2fd224f9ba7")
        }
        _ => Err(err(
            "permission_asset_mismatch",
            "历史版本没有此 Harness 的权限资产",
        )),
    }
}

fn compile_permission_profiles_at(
    s: &ProjectState,
    lock: &VersionedPermissionLock,
    scope: Option<ExecutionScope>,
    release: &PermissionRelease<'_>,
) -> Result<ExecutionPermissions> {
    let harness: HarnessDefinition = s
        .configuration(&lock.harness.binding.target.revision_id)?
        .decode()?;
    let provider: HarnessProvider =
        serde_json::from_value(json!(harness.provider)).map_err(storage)?;
    if matches!(release, PermissionRelease::V24 | PermissionRelease::BatchA) {
        historical_permission_contract(release, provider, PermissionTargetKind::Harness)?;
    }
    for bound in [&lock.harness, &lock.sandbox] {
        let mut profile = bound.profile.clone();
        profile.normalize()?;
        let current = permission_contract(s, &bound.binding.target)?;
        let contract_provider = if bound.binding.target.kind == PermissionTargetKind::Sandbox {
            HarnessProvider::Codex
        } else {
            provider
        };
        let shipped = |releases: &[&GuardRelease]| -> Vec<String> {
            releases
                .iter()
                .filter_map(|r| shipped_permission_contract(&current, contract_provider, r))
                .collect()
        };
        let contracts = if bound.binding_revision_id == bound.profile.id {
            vec![format!(
                "direct-profile:{}",
                bound.binding.target.content_hash
            )]
        } else {
            match release {
                PermissionRelease::Shipped(releases) => shipped(releases),
                PermissionRelease::Current(releases) => {
                    let mut contracts = shipped(releases);
                    contracts.push(current.clone());
                    contracts
                }
                PermissionRelease::V24 | PermissionRelease::BatchA => vec![
                    historical_permission_contract(release, provider, bound.binding.target.kind)?
                        .to_owned(),
                ],
            }
        };
        if profile != bound.profile
            || bound.profile_hash
                != content_digest(&References::new(), &permission_profile_data(&profile))
            || bound.binding_hash != content_digest(&References::new(), &json!(bound.binding))
            || bound.binding.permission_revision_id != profile.id
            || bound.binding.target.kind != profile.target_kind
        {
            return Err(err(
                "permission_asset_mismatch",
                "保存的权限记录校验失败。请到对应组件的权限绑定中重新应用权限。",
            ));
        }
        if !contracts.contains(&bound.binding.enforcement_contract) {
            let target = s.configuration(&bound.binding.target.revision_id)?;
            return Err(err(
                "permission_asset_mismatch",
                format!(
                    "「{}」保存的权限绑定与当前版本的运行规则不一致。请在该组件重新应用权限。如果是旧讨论，请从原讨论继续到新会话。",
                    target.name
                ),
            ));
        }
    }
    let h = lock.harness.profile.policy.portable();
    let approval = lock
        .harness
        .profile
        .policy
        .approval
        .ok_or_else(|| err("invalid_params", "缺少审批策略"))?;
    if approval == ApprovalPolicy::OnRequest
        && (h.filesystem != FilesystemPermission::FullAccess
            || h.network != NetworkPermission::Enabled)
    {
        return Err(err(
            "permission_unsupported",
            "此受限 profile 无法证明审批绕过原生沙箱后仍维持最大权限范围",
        ));
    }
    let work_type = scope.as_ref().map_or(WorkType::Discussion, |s| s.work_type);
    let (writable_paths, read_only_paths) =
        profile_pair_workspace_access(&lock.harness.profile, &lock.sandbox.profile);
    let scope = ExecutionScope {
        work_type,
        writable_paths,
        read_only_paths,
    };
    for path in scope.writable_paths.iter().chain(&scope.read_only_paths) {
        if path != "."
            && (path.is_empty()
                || path.len() > 4096
                || path.starts_with('/')
                || path.ends_with('/')
                || path.contains(['\\', '\n', '\r', '\0'])
                || path
                    .split('/')
                    .any(|p| p.is_empty() || p == "." || p == ".."))
        {
            return Err(err(
                "invalid_params",
                "ExecutionScope 必须使用规范的工作区相对路径",
            ));
        }
    }
    let resolved = |bound: &BoundPermission| ResolvedPermission {
        reference: PermissionRef {
            revision_id: bound.profile.id.clone(),
        },
        policy: bound.profile.policy.portable(),
        sources: vec![format!("binding:{}", bound.binding_revision_id)],
    };
    let mut result = permissions::compile_resolved_permissions(
        provider,
        scope,
        resolved(&lock.harness),
        resolved(&lock.sandbox),
        approval,
    )?;
    result.harness.reference.revision_id = lock.harness.profile.id.clone();
    result.sandbox.reference.revision_id = lock.sandbox.profile.id.clone();
    result.harness.sources = vec![format!("binding:{}", lock.harness.binding_revision_id)];
    result.sandbox.sources = vec![format!("binding:{}", lock.sandbox.binding_revision_id)];
    result.enforcement.compiler_version = "permission-compiler/v2".into();
    result.binding_lock = Some(lock.clone());
    result.limits = sandbox_limits(s.configuration(&lock.sandbox.binding.target.revision_id)?)?;
    Ok(result)
}

/// An Agent that compiles needs the same room for it as the tests of its sandbox.
fn sandbox_limits(sandbox: &ConfigurationRecord) -> Result<ResourceLimits> {
    let definition: SandboxDefinition = sandbox.decode()?;
    Ok(
        if definition.build.is_some_and(|build| build.rust.is_some()) {
            ResourceLimits::rust_build()
        } else {
            ResourceLimits::agent()
        },
    )
}

pub fn preflight_profile(
    s: &ProjectState,
    target: &PermissionTargetRef,
    profile: &PermissionProfile,
) -> Result<Value> {
    if permission_target(s, target.kind, &target.revision_id)? != *target {
        return Err(err("revision_conflict", "预检目标摘要不一致"));
    }
    let mut checked = profile.clone();
    checked.normalize()?;
    if checked.target_kind != target.kind {
        return Err(err("permission_inapplicable", "profile 不适用于该目标类型"));
    }
    let bound = |target: PermissionTargetRef, p: PermissionProfile| -> Result<BoundPermission> {
        let binding = VersionedPermissionBinding {
            enforcement_contract: permission_contract(s, &target)?,
            target,
            permission_revision_id: p.id.clone(),
        };
        Ok(BoundPermission {
            binding_revision_id: "preview".into(),
            binding_hash: content_digest(&References::new(), &json!(binding)),
            profile_hash: content_digest(&References::new(), &permission_profile_data(&p)),
            binding,
            profile: p,
        })
    };
    let harness_target = if target.kind == PermissionTargetKind::Harness {
        target.clone()
    } else {
        let r = s
            .governance
            .iter()
            .find(|r| {
                r.r#type == "harness"
                    && template_record_current(s, r)
                    && r.data["provider"] == "codex"
                    && permission_contract(
                        s,
                        &PermissionTargetRef {
                            kind: PermissionTargetKind::Harness,
                            revision_id: r.id.clone(),
                            content_hash: r.content_hash.clone(),
                        },
                    )
                    .is_ok()
            })
            .ok_or_else(|| {
                err(
                    "permission_unsupported",
                    "没有可验证的 Harness 合同用于组合预检",
                )
            })?;
        permission_target(s, PermissionTargetKind::Harness, &r.id)?
    };
    let sandbox_target = if target.kind == PermissionTargetKind::Sandbox {
        target.clone()
    } else {
        permission_target(
            s,
            PermissionTargetKind::Sandbox,
            devdesk_core::current_template_defaults(s)
                .as_ref()
                .and_then(|d| d["sandbox_ref"].as_str())
                .ok_or_else(|| err("configuration_required", "默认 Sandbox 未配置"))?,
        )?
    };
    let defaults = devdesk_core::current_template_defaults(s);
    let default = |key: &str| -> Result<PermissionProfile> {
        s.configuration(
            defaults
                .as_ref()
                .and_then(|d| d[key].as_str())
                .ok_or_else(|| err("configuration_required", format!("默认配置缺少 {key}")))?,
        )?
        .permission_profile()
    };
    let lock = VersionedPermissionLock {
        harness: bound(
            harness_target,
            if target.kind == PermissionTargetKind::Harness {
                checked.clone()
            } else {
                default("harness_permission_ref")?
            },
        )?,
        sandbox: bound(
            sandbox_target,
            if target.kind == PermissionTargetKind::Sandbox {
                checked
            } else {
                default("sandbox_permission_ref")?
            },
        )?,
    };
    let compiled = compile_permission_profiles(s, &lock, None)?;
    Ok(
        json!({"compatible":true,"scope_checked":true,"execution_scope_required":false,"enforcement_contract":permission_contract(s,target)?,"enforcement":compiled.enforcement,"side_effects":false}),
    )
}

pub fn verify_permission_installation(
    s: &ProjectState,
    lock: &VersionedPermissionLock,
    installation: &RuntimeInstallation,
) -> Result<()> {
    let harness_record = s.configuration(&lock.harness.binding.target.revision_id)?;
    let h: HarnessDefinition = harness_record.decode()?;
    let b: SandboxDefinition = s
        .configuration(&lock.sandbox.binding.target.revision_id)?
        .decode()?;
    let platform = format!("{}/{}", installation.key.os, installation.key.arch);
    // The installation must originate from the exact recipe the permission target pinned.
    let selected = compose_execution_recipe(
        harness_record,
        s.configuration(&lock.sandbox.binding.target.revision_id)?,
    )?;
    let recipe_match = permissions::installation_recipe(installation) == selected.recipe_digest();
    if installation.key.provider.as_str() != h.provider
        || !recipe_match
        || !b.platforms.contains(&platform)
        || !matches!(installation.artifact, RuntimeArtifact::DockerImage { .. })
    {
        return Err(err(
            "permission_unsupported",
            "实际运行时构建配方、平台或镜像类型不满足权限目标",
        ));
    }
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct PermissionPresetSource {
    pub path: PathBuf,
    pub builtin_path: PathBuf,
    pub is_builtin: bool,
    pub revision: u64,
    pub history: Vec<PermissionPresetSourceRevision>,
}

#[derive(Debug, Serialize)]
pub struct PermissionPresetSourceRevision {
    pub path: PathBuf,
    pub revision: u64,
}

pub const BUILTIN_PRESET_SOURCE: &str = "builtin://permission-presets";

fn permission_preset_directory(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err(err("invalid_params", "预设来源必须是绝对目录"));
    }
    reject_symlink(path)?;
    let path = fs::canonicalize(path).map_err(storage)?;
    if !path.is_dir() {
        return Err(err("invalid_params", "预设来源不是目录"));
    }
    Ok(path)
}

fn preset_source_selection(s: &ProjectState) -> Option<&ConfigurationRecord> {
    s.governance
        .iter()
        .filter(|r| r.r#type == "permission_source_selection")
        .max_by_key(|r| r.version)
}

fn preset_source(s: &ProjectState) -> PermissionPresetSource {
    let builtin = PathBuf::from(BUILTIN_PRESET_SOURCE);
    let mut history = vec![PermissionPresetSourceRevision {
        path: builtin.clone(),
        revision: 0,
    }];
    history.extend(
        s.governance
            .iter()
            .filter(|r| r.r#type == "permission_source_selection")
            .map(|r| PermissionPresetSourceRevision {
                path: r.data["path"]
                    .as_str()
                    .map_or_else(|| builtin.clone(), PathBuf::from),
                revision: r.version,
            }),
    );
    history.sort_by_key(|r| std::cmp::Reverse(r.revision));
    let current = &history[0];
    PermissionPresetSource {
        is_builtin: current.path == builtin,
        revision: current.revision,
        path: current.path.clone(),
        builtin_path: builtin,
        history,
    }
}

fn select_preset_source(s: &mut ProjectState, path: Option<&Path>) {
    let previous = preset_source_selection(s);
    let data = json!({"path":path});
    if previous.is_none() && path.is_none() || previous.is_some_and(|r| r.data == data) {
        return;
    }
    let version = previous.map_or(1, |r| r.version + 1);
    let supersedes = previous.map(|r| r.id.clone());
    s.governance.push(ConfigurationRecord {
        id: id(),
        r#type: "permission_source_selection".into(),
        definition_id: "permission-preset-source".into(),
        scope: Scope::global(),
        name: "权限预设目录".into(),
        version,
        supersedes,
        content_hash: content_digest(&References::new(), &data),
        refs: References::new(),
        data,
        immutable: true,
        revision: 1,
        created_at: 0,
    });
}

struct PermissionPresetCommand<'a> {
    command: &'a Command,
    fingerprint: &'a str,
    origin: Value,
}

impl GlobalStore {
    pub fn permission_preset_source(&self) -> Result<PermissionPresetSource> {
        self.permission_preset_source_at(&self.configuration_snapshot()?.state)
    }

    pub fn permission_preset_source_at(
        &self,
        state: &ProjectState,
    ) -> Result<PermissionPresetSource> {
        Ok(preset_source(state))
    }

    pub fn select_permission_preset_source(&self, c: &Command) -> Result<Value> {
        if c.command_id.is_empty() {
            return Err(err("invalid_params", "command_id 不能为空"));
        }
        let fp = command_fingerprint("permission.source.select", c);
        if let Some(previous) = self.replay(&c.command_id, &fp)? {
            return Ok(previous);
        }
        let path = c.payload["path"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "需要预设目录"))?;
        let path = (path != BUILTIN_PRESET_SOURCE)
            .then(|| permission_preset_directory(Path::new(path)))
            .transpose()?;
        let before = self.configuration_snapshot()?;
        let current = preset_source_selection(&before.state).map_or(0, |r| r.version);
        if c.expected_revision != Some(current) {
            return Err(err("revision_conflict", "预设来源已改变，请重新载入"));
        }
        let transfer = devdesk_core::configuration_transfer_witness(self)?;
        let mut next = before.state.as_ref().clone();
        select_preset_source(&mut next, path.as_deref());
        let result = json!(preset_source(&next));
        self.commit_permission_catalog(
            &before,
            next,
            PermissionPresetCommand {
                command: c,
                fingerprint: &fp,
                origin: json!({"kind":"human"}),
            },
            result,
            transfer,
        )
    }

    pub fn reload_permission_presets(&self, c: &Command) -> Result<Value> {
        self.reload_permission_presets_from(c, false)
    }
    pub fn initialize_permission_presets(&self, c: &Command) -> Result<Value> {
        self.reload_permission_presets_from(c, true)
    }
    fn reload_permission_presets_from(&self, c: &Command, initializing: bool) -> Result<Value> {
        if c.command_id.is_empty() {
            return Err(err("invalid_params", "command_id 不能为空"));
        }
        let request = command_fingerprint("permission.profile.reload", c);
        let fp = if initializing {
            configuration_hash(&("initialize-permission-presets/v1", &request))
        } else {
            request
        };
        if let Some(previous) = self.replay(&c.command_id, &fp)? {
            return Ok(previous);
        }
        let builtin = match c.payload.get("builtin") {
            None => false,
            Some(Value::Bool(value)) => *value,
            _ => return Err(err("invalid_params", "builtin 必须为布尔值")),
        };
        let before = self.configuration_snapshot()?;
        let source_revision = preset_source_selection(&before.state).map_or(0, |r| r.version);
        if c.expected_revision != Some(source_revision) {
            return Err(err("revision_conflict", "预设来源已改变，请重新载入"));
        }
        let transfer = devdesk_core::configuration_transfer_witness(self)?;
        let source = preset_source(&before.state);
        let mut profiles = Vec::new();
        let mut origins = Vec::new();
        if builtin || source.is_builtin {
            for (name, body) in factory_bundle::packaged_permission_presets()? {
                let path = PathBuf::from(BUILTIN_PRESET_SOURCE).join(name);
                append_preset_file(&path, body.as_bytes(), &mut profiles, &mut origins)?;
            }
        } else {
            let root = permission_preset_directory(&source.path)?;
            let mut files: Vec<_> = fs::read_dir(&root)
                .map_err(storage)?
                .collect::<std::io::Result<Vec<_>>>()
                .map_err(storage)?;
            files.sort_by_key(|v| v.file_name());
            for entry in files {
                let path = entry.path();
                if path.extension().is_none_or(|v| v != "json") {
                    continue;
                }
                reject_symlink(&path)?;
                let meta = fs::metadata(&path).map_err(storage)?;
                if !meta.is_file() {
                    return Err(err("invalid_params", "预设必须是 JSON 文件"));
                }
                let body = fs::read(&path).map_err(storage)?;
                append_preset_file(&path, &body, &mut profiles, &mut origins)?;
            }
        }
        let mut next = before.state.as_ref().clone();
        let s = &mut next;
        let result = insert_permission_profiles(s, &profiles, "presets")?;
        for (profile, data) in &origins {
            let key = format!(
                "permission-file-origin:{}",
                permission_content_hash(&json!({"profile":profile,"source":data}))
            );
            if !s.governance.iter().any(|r| r.id == key) {
                s.governance.push(ConfigurationRecord {
                    id: key,
                    r#type: "permission_file_origin".into(),
                    definition_id: profile.clone(),
                    scope: Scope::global(),
                    name: "预设文件来源".into(),
                    version: 1,
                    supersedes: None,
                    content_hash: content_digest(&References::new(), data),
                    refs: References::new(),
                    data: data.clone(),
                    immutable: true,
                    revision: 1,
                    created_at: 0,
                });
            }
        }
        if builtin {
            select_preset_source(s, None);
        }
        devdesk_core::register_template_members(s, template_catalog_generation(s));
        self.commit_permission_catalog(&before,next,PermissionPresetCommand{command:c,fingerprint:&fp,origin:if initializing{json!({"kind":"runtime_coordinator","operation":"initialize_permission_presets"})}else{json!({"kind":"human"})}},result,transfer)
    }

    fn commit_permission_catalog(
        &self,
        before: &ConfigurationCatalogSnapshot,
        next: ProjectState,
        request: PermissionPresetCommand<'_>,
        result: Value,
        transfer: devdesk_core::concurrency::ResourceVersion,
    ) -> Result<Value> {
        use devdesk_core::concurrency::*;
        let c = request.command;
        let fingerprint = request.fingerprint;
        let candidate =
            ConfigurationCatalogSnapshot::new(next, before.revision, before.repository_ready)?;
        let publication =
            devdesk_core::prepare_configuration_publication(self, before, &candidate)?;
        let key = ResourceKey::new(
            "governance",
            format!("permission-command:{}", configuration_hash(&c.command_id)),
        );
        let data = json!({"origin":request.origin,"request_digest":fingerprint,"target":c.target,"expected_revision":c.expected_revision});
        let row = ConfigurationRecord {
            id: key.id.clone(),
            r#type: "permission_command".into(),
            definition_id: c.command_id.clone(),
            scope: Scope::global(),
            name: "权限配置命令".into(),
            version: 1,
            supersedes: None,
            content_hash: content_digest(&References::new(), &data),
            refs: References::new(),
            data,
            immutable: true,
            revision: 1,
            created_at: 0,
        };
        let mut guards = publication.read_set.versions().to_vec();
        guards.push(transfer);
        guards.push(ResourceVersion {
            resource: key.clone(),
            revision: 0,
        });
        let mut changes = publication.changes;
        changes.push(ResourceChange {
            resource: key,
            value: row.to_storage(),
        });
        self.commit_changes(&PreparedChangeSet {
            command_id: c.command_id.clone(),
            fingerprint: fingerprint.into(),
            read_set: ReadSet::new(guards)?,
            changes,
            result,
            time: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64,
        })
        .map(|r| r.result)
    }
}

fn append_preset_file(
    path: &Path,
    body: &[u8],
    profiles: &mut Vec<Value>,
    origins: &mut Vec<(String, Value)>,
) -> Result<()> {
    let value: Value = serde_json::from_slice(body).map_err(storage)?;
    let entries = value["profiles"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| vec![value]);
    let origin = json!({"source_path":path,"file_sha256":format!("{:x}",Sha256::digest(body))});
    for profile in &entries {
        if let (Some(identity), Some(revision)) =
            (profile["identity"].as_str(), profile["revision"].as_u64())
        {
            origins.push((source_reference(identity, revision)?, origin.clone()));
        }
    }
    profiles.extend(entries);
    Ok(())
}

#[cfg(test)]
mod contract_tests {
    use super::*;

    #[test]
    fn an_agent_has_room_for_its_checks_and_a_rust_sandbox_for_compiling() {
        factory_bundle::initialize().unwrap();
        let mut state = ProjectState::default();
        devdesk_core::seed_configuration(&mut state);
        let mut sandbox = state
            .configuration("builtin-sandbox-docker:5")
            .unwrap()
            .clone();
        let granted = sandbox_limits(&sandbox).unwrap();
        assert_eq!(granted, ResourceLimits::agent());
        assert!(granted.memory_mb > ResourceLimits::default().memory_mb);
        let record: Value = serde_json::from_str(include_str!(
            "../../../../kernel/engineering/sandboxes/engineering-sandbox-docker-rust-v2.json"
        ))
        .unwrap();
        sandbox.data = record["data"].clone();
        assert_eq!(
            sandbox_limits(&sandbox).unwrap(),
            ResourceLimits::rust_build()
        );
    }

    #[test]
    fn batch_a_permission_snapshot_restores_with_original_assets_and_contracts() {
        factory_bundle::initialize().unwrap();
        let mut state = ProjectState::default();
        devdesk_core::seed_configuration(&mut state);
        let mut lock = resolve_permission_lock(
            &state,
            "builtin-harness-pi-managed:2",
            &ExecutionPermissionSelection {
                sandbox_ref: "builtin-sandbox-docker:5".into(),
                harness: PermissionSelection::Profile {
                    permission_revision_id: "builtin-permission-harness-full-access:2".into(),
                },
                sandbox: PermissionSelection::Profile {
                    permission_revision_id: "builtin-permission-sandbox-full-access:2".into(),
                },
            },
        )
        .unwrap();
        for (bound, contract) in [
            (
                &mut lock.harness,
                "pi-extension-v1:ffd3f381936efd0d295278d586fd72ec755b81cda761be329d72e2fd224f9ba7",
            ),
            (
                &mut lock.sandbox,
                "docker-worker/v2:c41cccb1e32941b4b4a87fe706254e844025d3bc1d221339e106e59b608c5e91",
            ),
        ] {
            bound.binding_revision_id = format!("historical:{}", bound.profile.id);
            bound.binding.enforcement_contract = contract.into();
            bound.binding_hash = content_digest(&References::new(), &json!(bound.binding));
        }
        let mut assets = v24_asset_digests();
        assets.insert(
            "pi/tool-policy.js".into(),
            "38f7293aa8ff22a7489bfea96dc4023c07e86fcba0ebba3d9e5147c1bf1bdedc".into(),
        );
        let scope = ExecutionScope {
            work_type: WorkType::Discussion,
            writable_paths: vec![],
            read_only_paths: vec![],
        };
        let recovered =
            restore_permission_profiles(&state, &lock, scope.clone(), Some(&json!(assets)))
                .unwrap();
        assert_eq!(recovered.enforcement.asset_digests, assets);
        assert_ne!(
            recovered.enforcement.asset_digests,
            permissions::asset_digests()
        );
        assert_eq!(recovered.binding_lock, Some(lock.clone()));
        assert!(compile_permission_profiles(&state, &lock, Some(scope.clone())).is_err());
        assets.insert("pi/tool-policy.js".into(), "unknown".into());
        assert!(restore_permission_profiles(&state, &lock, scope, Some(&json!(assets))).is_err());
    }

    /// A frozen run is read through the guard set it recorded. Whoever changes
    /// a guard adds the new set on top and leaves the old ones in place.
    #[test]
    fn the_guards_of_this_build_are_the_newest_listed_release() {
        assert_eq!(
            shipped_releases()[0],
            this_build(),
            "a guard file, a capability text or the manifest changed: add this release as the first entry of permissions/backends/releases.json and keep the rest"
        );
        let distinct: std::collections::BTreeSet<_> = shipped_releases().iter().collect();
        assert_eq!(distinct.len(), shipped_releases().len());
    }

    fn this_build() -> GuardRelease {
        GuardRelease {
            assets: permissions::asset_digests(),
            semantics: devdesk_domain::HARNESS_PROVIDERS
                .iter()
                .map(|&p| (p.as_str().into(), permission_semantics_digest(p).into()))
                .collect(),
        }
    }

    #[test]
    fn guard_upgrades_refresh_active_bindings_and_read_old_snapshots() {
        assert!(!earlier_releases().is_empty());
        for release in earlier_releases() {
            guard_upgrade(release);
        }
    }

    /// The guard files stay the same; only what is said about them changes: one
    /// limitation is reworded and the manifest has another field.
    #[test]
    fn a_reworded_capability_does_not_break_a_running_plan() {
        let describe = |provider| {
            let mut supported = json!(permissions::capabilities(provider));
            supported["limitations"][1] = json!("the earlier wording of this limitation");
            describe_permission_semantics(
                provider,
                supported,
                &permissions::asset_digests(),
                r#"{"schema_version":1,"without":"the new field"}"#,
            )
        };
        let earlier = GuardRelease {
            assets: permissions::asset_digests(),
            semantics: devdesk_domain::HARNESS_PROVIDERS
                .iter()
                .map(|&p| (p.as_str().into(), describe(p)))
                .collect(),
        };
        let (state, lock, _) = bound_under(&earlier);
        let assets = json!(earlier.assets);
        let restore = |releases: &[GuardRelease]| {
            restore_permission_profiles_from(&state, &lock, discussion(), Some(&assets), releases)
        };
        // A contract nobody recorded stays refused.
        assert_eq!(
            restore(&[this_build()]).unwrap_err().code,
            "permission_asset_mismatch"
        );
        let restored = restore(&[this_build(), earlier]).unwrap();
        assert_eq!(
            restored.enforcement.asset_digests,
            permissions::asset_digests()
        );
        assert_eq!(restored.binding_lock.as_ref(), Some(&lock));
        // Work that starts now still has to use a binding of this build.
        assert!(compile_permission_profiles(&state, &lock, None).is_err());
    }

    fn earlier_releases() -> &'static [GuardRelease] {
        &shipped_releases()[1..]
    }

    fn discussion() -> ExecutionScope {
        ExecutionScope {
            work_type: WorkType::Discussion,
            writable_paths: vec![],
            read_only_paths: vec![],
        }
    }

    /// A state whose ZCode Harness and Sandbox were bound by that release.
    fn bound_under(
        release: &GuardRelease,
    ) -> (
        ProjectState,
        VersionedPermissionLock,
        ExecutionPermissionSelection,
    ) {
        factory_bundle::initialize().unwrap();
        let mut state = ProjectState::default();
        devdesk_core::seed_configuration(&mut state);
        let changes = [
            (
                PermissionTargetKind::Harness,
                "builtin-harness-zcode-managed:3",
                HarnessProvider::Zcode,
                "builtin-permission-harness-full-access:2",
            ),
            (
                PermissionTargetKind::Sandbox,
                "builtin-sandbox-docker:5",
                HarnessProvider::Codex,
                "builtin-permission-sandbox-full-access:2",
            ),
        ]
        .map(|(kind, id, provider, profile)| {
            let target = permission_target(&state, kind, id).unwrap();
            let contract = permission_contract(&state, &target).unwrap();
            json!({
                "target":target,
                "expected_revision":0,
                "permission_revision_id":profile,
                "enforcement_contract":shipped_permission_contract(&contract, provider, release).unwrap(),
            })
        });
        devdesk_core::apply_permission_bindings(&mut state, &changes).unwrap();
        let selection = ExecutionPermissionSelection {
            sandbox_ref: "builtin-sandbox-docker:5".into(),
            harness: PermissionSelection::FollowTarget,
            sandbox: PermissionSelection::FollowTarget,
        };
        let lock =
            resolve_permission_lock(&state, "builtin-harness-zcode-managed:3", &selection).unwrap();
        (state, lock, selection)
    }

    fn guard_upgrade(release: &GuardRelease) {
        let (mut state, lock, selection) = bound_under(release);
        let restored =
            restore_permission_profiles(&state, &lock, discussion(), Some(&json!(release.assets)))
                .unwrap();
        assert_eq!(restored.enforcement.asset_digests, release.assets);
        assert_eq!(restored.binding_lock.as_ref(), Some(&lock));
        validate_platform_test_permissions(&state, &lock).unwrap();
        assert!(compile_permission_profiles(&state, &lock, None).is_err());

        refresh_active_bindings(&mut state, &Scope::global()).unwrap();
        let current =
            resolve_permission_lock(&state, "builtin-harness-zcode-managed:3", &selection).unwrap();
        assert_ne!(
            current.harness.binding_revision_id,
            lock.harness.binding_revision_id
        );
        assert_ne!(
            current.sandbox.binding_revision_id,
            lock.sandbox.binding_revision_id
        );
        assert_eq!(current.harness.profile, lock.harness.profile);
        assert_eq!(current.sandbox.profile, lock.sandbox.profile);
        assert!(compile_permission_profiles(&state, &current, None).is_ok());
        assert!(compile_permission_profiles(&state, &lock, None).is_err());
    }

    #[test]
    fn a_frozen_nested_plan_keeps_its_apparmor_backend_on_restore() {
        factory_bundle::initialize().unwrap();
        let mut state = ProjectState::default();
        devdesk_core::seed_configuration(&mut state);
        let mut lock = resolve_permission_lock(
            &state,
            "builtin-harness-codex-managed:2",
            &ExecutionPermissionSelection {
                sandbox_ref: "builtin-sandbox-docker:5".into(),
                harness: PermissionSelection::Profile {
                    permission_revision_id: "builtin-permission-harness-read-only:2".into(),
                },
                sandbox: PermissionSelection::Profile {
                    permission_revision_id: "builtin-permission-sandbox-full-access:2".into(),
                },
            },
        )
        .unwrap();
        let now = compile_permission_profiles(&state, &lock, Some(discussion())).unwrap();
        assert_eq!(now.isolation.backend, "docker-nested-v2");
        assert_eq!(now.enforcement.sandbox_backend, now.isolation.backend);
        let previous = earlier_releases()
            .iter()
            .find(|r| {
                r.assets
                    .contains_key("docker/apparmor/devdesk-harness-v1.apparmor")
            })
            .unwrap();
        for bound in [&mut lock.harness, &mut lock.sandbox] {
            let current = permission_contract(&state, &bound.binding.target).unwrap();
            bound.binding_revision_id = format!("before-v2:{}", bound.profile.id);
            bound.binding.enforcement_contract =
                shipped_permission_contract(&current, HarnessProvider::Codex, previous).unwrap();
            bound.binding_hash = content_digest(&References::new(), &json!(bound.binding));
        }
        let old =
            restore_permission_profiles(&state, &lock, discussion(), Some(&json!(previous.assets)))
                .unwrap();
        assert_eq!(old.isolation.backend, "docker-nested-v1");
        assert_eq!(old.enforcement.sandbox_backend, old.isolation.backend);
        assert_eq!(old.enforcement.asset_digests, previous.assets);
        assert!(compile_permission_profiles(&state, &lock, Some(discussion())).is_err());
    }

    #[test]
    fn platform_tests_keep_the_frozen_grant_across_the_dsh_runner_update() {
        factory_bundle::initialize().unwrap();
        let mut state = ProjectState::default();
        devdesk_core::seed_configuration(&mut state);
        let mut lock = resolve_permission_lock(
            &state,
            "builtin-harness-codex-managed:2",
            &ExecutionPermissionSelection {
                sandbox_ref: "builtin-sandbox-docker:5".into(),
                harness: PermissionSelection::Profile {
                    permission_revision_id: "builtin-permission-harness-full-access:2".into(),
                },
                sandbox: PermissionSelection::Profile {
                    permission_revision_id: "builtin-permission-sandbox-full-access:2".into(),
                },
            },
        )
        .unwrap();
        validate_platform_test_permissions(&state, &lock).unwrap();
        for bound in [&mut lock.harness, &mut lock.sandbox] {
            let current = permission_contract(&state, &bound.binding.target).unwrap();
            bound.binding_revision_id = format!("before-dsh-fix:{}", bound.profile.id);
            bound.binding.enforcement_contract = shipped_permission_contract(
                &current,
                HarnessProvider::Codex,
                earlier_releases().last().unwrap(),
            )
            .unwrap();
            bound.binding_hash = content_digest(&References::new(), &json!(bound.binding));
        }
        validate_platform_test_permissions(&state, &lock).unwrap();
        assert!(compile_permission_profiles(&state, &lock, None).is_err());

        let mut invalid = lock.clone();
        invalid.sandbox.binding.enforcement_contract.push('0');
        invalid.sandbox.binding_hash =
            content_digest(&References::new(), &json!(invalid.sandbox.binding));
        assert!(validate_platform_test_permissions(&state, &invalid).is_err());
        lock.harness.profile_hash.clear();
        assert!(validate_platform_test_permissions(&state, &lock).is_err());
    }

    #[test]
    fn shared_embedded_contract_matches_each_provider_without_sharing_policy() {
        for provider in [HarnessProvider::Codex, HarnessProvider::Dsh] {
            assert_eq!(
                permission_semantics_digest(provider),
                compute_permission_semantics_digest(provider)
            );
        }
        assert_ne!(
            permission_semantics_digest(HarnessProvider::Codex),
            permission_semantics_digest(HarnessProvider::Dsh)
        );
        let mut caller_assets = permissions::asset_digests();
        caller_assets.clear();
        assert!(!permissions::asset_digests().is_empty());
    }
}
