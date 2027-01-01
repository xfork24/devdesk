//! External execution adapters for the built-in engineering extension modules
//! (`engineering.git/1` and `engineering.tests/1`): CLI Git, GitHub Pull Requests,
//! and Dockerized command test runners (P4 / M-3).
mod environment;
pub mod git;
pub mod github;
#[path = "github/delivery.rs"]
pub mod github_delivery;
mod handoff;
mod preflight;
#[path = "storage/migration.rs"]
mod storage_migration;
#[path = "execution/command_tests.rs"]
pub mod tests;

pub use git::CliGit;
pub use tests::CommandTests;

use devdesk_adapters::{
    RoutingHarness, SqliteStore, configuration_digest, credentials, docker, process,
    reject_symlink, storage_maintenance,
};
use devdesk_core::*;
use devdesk_domain::*;
use devdesk_engineering::ports::{self, EngineeringServices, Git, TestRequest};
use devdesk_engineering::*;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

#[track_caller]
fn storage(e: impl std::fmt::Display + std::fmt::Debug) -> Error {
    err("storage", e.to_string())
        .with_context("adapter storage", json!({"cause": format!("{e:?}")}))
}

struct GitHeadInputProvider;

impl CoreInputProvider for GitHeadInputProvider {
    fn provide(&self, input: &Value, _selection: Option<&Value>) -> Result<Value> {
        git::local_git(input, false)
    }
}

struct GitSnapshotInputProvider;

impl CoreInputProvider for GitSnapshotInputProvider {
    fn validate_selection(&self, selection: &Value) -> Result<()> {
        let parsed: git::GitSnapshotSelection = serde_json::from_value(selection.clone())
            .map_err(|_| err("invalid_domain_package", "Git 快照声明无效"))?;
        parsed.validate()
    }

    fn provide(&self, input: &Value, selection: Option<&Value>) -> Result<Value> {
        let raw = selection.ok_or_else(|| err("invalid_domain_package", "Git 快照声明缺失"))?;
        let parsed: git::GitSnapshotSelection = serde_json::from_value(raw.clone())
            .map_err(|_| err("invalid_domain_package", "Git 快照声明无效"))?;
        Ok(json!(git::local_git_snapshot(input, &parsed)?))
    }
}

const PRIVATE_REBASE_GIT: &str = r#"
if command -v git >/dev/null 2>&1; then
    install -m 755 "$(command -v git)" /out/git.bin
else
    cd "$(mktemp -d)"
    sed -i 's|http://deb.debian.org|https://deb.debian.org|g' /etc/apt/sources.list.d/debian.sources
    apt-get -qq -o Acquire::Retries=0 -o Acquire::https::Timeout=20 \
        -o APT::Sandbox::User=root -o Acquire::AllowInsecureRepositories=false update
    apt-get -qq -o Acquire::Retries=0 -o Acquire::https::Timeout=20 \
        -o APT::Sandbox::User=root -o Acquire::AllowInsecureRepositories=false download git
    dpkg-deb --extract ./git_*.deb unpacked
    install -m 755 unpacked/usr/bin/git /out/git.bin
fi
/out/git.bin --version
cat >/out/git <<'GIT'
#!/bin/sh
set -eu
directory="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
export PATH="$directory:$PATH"
export GIT_EXEC_PATH="$directory"
export GIT_ALLOW_PROTOCOL=file
export GIT_CONFIG_GLOBAL=/dev/null
export GIT_CONFIG_NOSYSTEM=1
exec "$directory/git.bin" "$@"
GIT
chmod 755 /out/git
"#;

struct CliGitWorkspaceViewProvider;

impl WorkspaceLeaseProvider for CliGitWorkspaceViewProvider {
    fn extension_id(&self) -> &str {
        devdesk_engineering::ENGINEERING_GIT
    }

    fn mount_read_only(
        &self,
        root: &Path,
        lease: &devdesk_core::ports::FrozenResourceLease,
        payload: &Value,
        metadata_dir: &Path,
    ) -> Result<PathBuf> {
        let view: FrozenCode = serde_json::from_value(payload.clone()).map_err(storage)?;
        require(
            view.revision == lease.handle.version
                && view.context.source.owner == lease.handle.owner_id
                && view.context.project == lease.handle.project_id,
            "代码租约与原资源不符",
        )?;
        let work = metadata_dir.join("work");
        CliGit::new(root)?.export_revision(&view.context, &view.revision, &work)?;
        Ok(work)
    }

    fn mount_writable(
        &self,
        root: &Path,
        lease: &devdesk_core::ports::FrozenResourceLease,
        payload: &Value,
    ) -> Result<PathBuf> {
        let view: FrozenCode = serde_json::from_value(payload.clone()).map_err(storage)?;
        require(
            view.revision == lease.handle.version
                && view.context.source.owner == lease.handle.owner_id
                && view.context.project == lease.handle.project_id,
            "代码租约与原资源不符",
        )?;
        CliGit::new(root)?.validate_view(&view.context, &view.revision)?;
        Ok(PathBuf::from(&view.context.source.worktree))
    }

    fn workspace_history(
        &self,
        root: &Path,
        payload: &Value,
        metadata_dir: &Path,
    ) -> Result<Option<WorkspaceHistory>> {
        let view: FrozenCode = serde_json::from_value(payload.clone()).map_err(storage)?;
        let directory = metadata_dir.join("history");
        CliGit::new(root)?.export_history(&view.context, &view.revision, &directory)?;
        Ok(Some(WorkspaceHistory {
            leaf: ".git".into(),
            pointer: format!("gitdir: {WORKSPACE_HISTORY_MOUNT}\n"),
            directory,
            guide: "git works read-only in this workspace, for example `git diff baseline` and `git show baseline:<path>`. `baseline` is the source the task started from, HEAD is the workspace as this session received it. Commits, branches and remotes stay with the platform.".into(),
        }))
    }

    fn repair_relocated(
        &self,
        host: &Path,
        old_root: &Path,
        new_root: &Path,
        payload: &Value,
    ) -> Result<()> {
        let repository = payload["repository"].as_str().unwrap_or_default();
        let relocated: Vec<RepositoryWorktree> =
            serde_json::from_value(payload["relocated"].clone()).unwrap_or_default();
        if !new_root.join("repository").join(".git").exists() && relocated.is_empty() {
            return Ok(());
        }
        CliGit::new(host)?.repair_relocated_worktrees(old_root, new_root, repository, &relocated)
    }

    fn scratch_preparation_script(&self) -> Option<(&'static str, &'static [&'static str])> {
        Some((PRIVATE_REBASE_GIT, &["git.bin", "git"]))
    }

    fn prepare_private_scratch(
        &self,
        root: &Path,
        lease: &devdesk_core::ports::FrozenResourceLease,
        payload: &Value,
        scratch_input: &Value,
        destination_dir: &Path,
    ) -> Result<Option<String>> {
        let input: DeliveryRebaseInput =
            serde_json::from_value(scratch_input.clone()).map_err(storage)?;
        let view: FrozenCode = serde_json::from_value(payload.clone()).map_err(storage)?;
        require(
            lease.exclusive_write && view.revision == input.source_revision,
            "rebase 源版本或执行角色与冻结方案不符",
        )?;
        CliGit::new(root)?.prepare_rebase_bundle(
            &view.context,
            &input,
            &destination_dir.join("frozen.bundle"),
        )?;
        Ok(Some(
            "The coordinator owns shared Git operations. This approved rework additionally permits Git rebase in a private scratch repository using the supplied bundle. Keep the managed worktree and remote refs under coordinator control.".into(),
        ))
    }
}

/// Normalizes a GitHub `owner/repo` slug or URL to `owner/repo`.
pub fn normalize_repository_name(value: &str) -> Result<String> {
    let trimmed = value
        .trim()
        .strip_prefix("https://github.com/")
        .or_else(|| value.trim().strip_prefix("git@github.com:"))
        .unwrap_or(value.trim())
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let valid = |part: &str| {
        !part.is_empty()
            && part.len() <= 100
            && !part.starts_with('.')
            && !part.ends_with('.')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    let (owner, repo) = trimmed
        .split_once('/')
        .filter(|(owner, repo)| !repo.contains('/') && valid(owner) && valid(repo))
        .ok_or_else(|| {
            err(
                "invalid_params",
                "请填写 GitHub owner/repo 或 GitHub 仓库 URL",
            )
        })?;
    Ok(format!("{owner}/{repo}"))
}

struct EngineeringPlatformExtension;

impl PlatformExtension for EngineeringPlatformExtension {
    fn describe_environment(
        &self,
        facts: &devdesk_core::extension_spi::EnvironmentFacts<'_>,
    ) -> Vec<(&'static str, Value)> {
        environment::describe(facts)
    }
    fn provides_package_source(&self, entry: &str) -> bool {
        matches!(entry, "sdk.domain-package.v1" | "sdk.domain-package.v2")
    }
    fn check_package_source(&self, configuration: &Value) -> Result<()> {
        handoff::preflight(configuration)
    }
    fn verify_start_head(&self, engine: &Engine, project: &str, baseline: &str) -> Result<()> {
        handoff::verify_start_head(engine, project, baseline)
    }
    fn delivery_connection(&self, engine: &Engine) -> Result<Value> {
        devdesk_engineering::delivery_connection(engine)
    }
    fn check_receiver(
        &self,
        source: &Engine,
        root: &str,
        target: &Engine,
        project: &str,
    ) -> Result<()> {
        devdesk_engineering::check_prepared_repository(source, root, target, project)
    }
    fn prepare_receiver(
        &self,
        source: &Engine,
        root: &str,
        target: &Engine,
        project: &str,
    ) -> Result<bool> {
        devdesk_engineering::bind_prepared_repository(source, root, target, project)
    }
    fn verify_baseline(&self, receipt: &Value, revision: &str) -> Result<()> {
        handoff::validate_regression(receipt, revision)
    }
    fn candidate_files(
        &self,
        root: &Path,
        project: &str,
        revision: &str,
    ) -> Result<std::collections::BTreeSet<String>> {
        CliGit::new(root)?.candidate_files(project, revision)
    }
    fn export_candidate(
        &self,
        root: &Path,
        project: &str,
        revision: &str,
        directory: &str,
        destination: &Path,
    ) -> Result<Value> {
        handoff::export_tree(root, project, revision, directory, destination)
    }
    fn export_package_source(
        &self,
        root: &Path,
        engine: &Engine,
        ticket: &Value,
        report: &Value,
        directory: &str,
        destination: &Path,
    ) -> Result<Value> {
        handoff::export(root, engine, ticket, report, directory, destination)
    }

    fn verify_published_revision(
        &self,
        root: &Path,
        project: &str,
        connection: &Value,
        revision: &str,
    ) -> Result<Value> {
        let branch = connection["mainline"].as_str().unwrap_or("main");
        let mut published = handoff::verify_published(root, project, branch, revision)?;
        if published["contains"] == true {
            let repository =
                normalize_repository_name(connection["repository"].as_str().unwrap_or_default())?;
            published["github_actions"] =
                handoff::require_published_ci(root, &repository, branch, revision, None)?;
        }
        Ok(published)
    }

    fn id(&self) -> &str {
        "engineering"
    }

    fn descriptors(&self) -> Vec<ExtensionDescriptor> {
        devdesk_engineering::descriptors()
    }

    fn configuration_bundle(&self) -> Option<ConfigurationBundle> {
        devdesk_engineering::configuration_bundle().ok().cloned()
    }

    fn owns_rpc(&self, method: &str) -> bool {
        matches!(
            method,
            "query.core.git.head"
                | "query.core.git.diff"
                | "github.auth_status"
                | "github.configure_auth"
                | "github.diagnose"
        )
    }

    fn dispatch_rpc(
        &self,
        ctx: &ExtensionContext<'_>,
        method: &str,
        params: Value,
    ) -> Result<Option<Value>> {
        let host_root = ctx.host_root_path();
        // Asked by the Host only; not an RPC a client can call.
        if method == preflight::QUESTION {
            return preflight::run(ctx, &host_root, &params).map(Some);
        }
        match method {
            "query.core.git.head" => Ok(Some(git::local_git(&params, false)?)),
            "query.core.git.diff" => Ok(Some(git::local_git(&params, true)?)),
            "github.auth_status" => {
                let gh = github::GitHubPullRequests::new(&host_root)?;
                let status = if params["purpose"] == "policy_reader" {
                    gh.policy_reader_status()?
                } else if params["verify"] == false {
                    gh.local_auth_status()?
                } else {
                    gh.auth_status()?
                };
                Ok(Some(json!(status)))
            }
            "credentials.authorize"
                if params["reference"] == "github"
                    || params["reference"] == "github-policy-reader" =>
            {
                let reader = params["reference"] == "github-policy-reader";
                credentials::CredentialVault::authorize_extension_secret(
                    &host_root,
                    github::GITHUB_SERVICE_KEY,
                    if reader {
                        github::GITHUB_POLICY_REFERENCE
                    } else {
                        github::GITHUB_REFERENCE
                    },
                )?;
                let gh = github::GitHubPullRequests::new(&host_root)?;
                Ok(Some(json!(if reader {
                    gh.policy_reader_status()?
                } else {
                    gh.auth_status()?
                })))
            }
            "github.configure_auth" => {
                require(
                    params.as_object().is_some_and(|fields| {
                        fields.keys().all(|key| {
                            ["expected_revision", "token", "purpose"].contains(&key.as_str())
                        })
                    }),
                    "GitHub 认证请求包含未知字段",
                )?;
                let expected = params["expected_revision"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        err(
                            "precondition_required",
                            "需要 GitHub 凭据版本，请先检查连接",
                        )
                    })?;
                let token = params["token"]
                    .as_str()
                    .ok_or_else(|| err("invalid_params", "需要 GitHub Token"))?;
                let gh = github::GitHubPullRequests::new(&host_root)?;
                let status = match params.get("purpose") {
                    None => gh.configure_auth(expected, token)?,
                    Some(purpose) if purpose == "policy_reader" => {
                        gh.configure_policy_reader(expected, token)?
                    }
                    _ => return Err(err("invalid_params", "GitHub 凭据用途无效")),
                };
                Ok(Some(json!(status)))
            }
            "github.diagnose" => {
                let repo = params["repository"]
                    .as_str()
                    .ok_or_else(|| err("invalid_params", "需要 repository"))?;
                let branch = params["branch"].as_str().unwrap_or("main");
                let gh = github::GitHubPullRequests::new(&host_root)?;
                Ok(Some(json!(gh.diagnose_connection(repo, branch)?)))
            }
            _ => Ok(None),
        }
    }

    fn scrubbed_env_vars(&self) -> &'static [&'static str] {
        &["GH_TOKEN", "GITHUB_TOKEN", "GITHUB_ACCESS_TOKEN"]
    }

    fn prepare_authentication(&self, root: &Path, required: bool) -> Result<()> {
        github::GitHubPullRequests::new(root)?.prepare_authentication(root, required)
    }

    fn authorize_credential(&self, dataset: &Path, reference: &str) -> Result<bool> {
        if reference != "github" {
            return Ok(false);
        }
        credentials::CredentialVault::authorize_extension_secret(
            dataset,
            github::GITHUB_SERVICE_KEY,
            github::GITHUB_REFERENCE,
        )?;
        Ok(true)
    }

    fn validate_connection(&self, connection: &Value) -> Result<()> {
        let (repo, _) = devdesk_engineering::git_connection(connection)?;
        normalize_repository_name(&repo)?;
        Ok(())
    }

    fn normalize_connection(&self, connection: &Value) -> Result<Option<(String, String)>> {
        let (repo, mainline) = devdesk_engineering::git_connection(connection)?;
        Ok(Some((normalize_repository_name(&repo)?, mainline)))
    }

    fn tick_stage(&self, ctx: &ExtensionContext<'_>) -> Result<bool> {
        let project_root = PathBuf::from(ctx.store.root());
        if ctx.project_id.is_some() && project_root.join("execution/worktrees").is_dir() {
            CliGit::new(&ctx.host_root_path())?.retire_feature_worktrees_in(&project_root)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn on_entity_purge(&self, ctx: &ExtensionContext<'_>, request: &Value) -> Result<()> {
        let Some(project) = ctx.project_id else {
            return Ok(());
        };
        CliGit::new(&ctx.host_root_path())?.purge_local_work(project, request)
    }

    fn matches_owned_journal(
        &self,
        kind: &str,
        body: &Value,
        owners: &std::collections::BTreeSet<&str>,
    ) -> bool {
        git::matches_owned_git_journal(kind, body, owners)
    }
}

static REGISTERED: OnceLock<()> = OnceLock::new();

/// Registers the engineering extension modules and their external runtime hooks
/// (`engineering.git.head`, `engineering.git.snapshot`, `WorkspaceViewProvider`, `WorkspaceLeaseProvider`,
/// and `EngineeringPlatformExtension`).
pub fn register() {
    REGISTERED.get_or_init(|| {
        devdesk_engineering::register();
        devdesk_adapters::schema_migration::register_project_v64_migration(
            storage_migration::convert,
            storage_migration::legacy_archive,
            &["execution/git-operations"],
        );
        register_platform_extension(Arc::new(EngineeringPlatformExtension))
            .expect("engineering platform extension must register cleanly");
        register_core_input_provider("engineering.git.head", Arc::new(GitHeadInputProvider));
        register_core_input_provider(
            "engineering.git.snapshot",
            Arc::new(GitSnapshotInputProvider),
        );
        register_workspace_lease_provider(Arc::new(CliGitWorkspaceViewProvider));
    });
}

/// Native execution providers with engineering adapters wired in.
/// Construction performs no Docker, GitHub or model calls.
pub fn execution_adapters(root: &Path) -> Result<devdesk_core::ports::ExecutionAdapters> {
    register();
    fs::create_dir_all(root).map_err(storage)?;
    let mut adapters =
        devdesk_core::ports::ExecutionAdapters::new(Arc::new(RoutingHarness::new(root)?));
    devdesk_engineering::attach_engineering_services(
        &mut adapters,
        EngineeringServices {
            git: Arc::new(CliGit::new(root)?),
            tests: Arc::new(CommandTests::new(root)?),
            pull_requests: Some(Arc::new(github::GitHubPullRequests::new(root)?)),
        },
    );
    Ok(adapters)
}

/// T0.1 of the tool-definition plan: the Rust implementation registry, the kernel tool
/// definitions (`kernel/*/tools`, as each catalog's manifest ships them) and the built-in
/// extension manifests agree in both directions, with no allow-list.
#[cfg(test)]
mod tool_definition_consistency {
    use devdesk_core::{PlatformExtension, PlatformRegistry};
    use devdesk_domain::{ToolCategory, ToolDefinition};
    use serde_json::Value;
    use std::{collections::BTreeMap, path::Path};

    /// Kernel + every built-in extension, the way a Host with all features registers them.
    fn full_registry() -> PlatformRegistry {
        let mut registry = devdesk_core::kernel_registry();
        let mut descriptors = devdesk_engineering::descriptors();
        descriptors.extend(devdesk_adapters::core_workspace::CoreWorkspaceExtension.descriptors());
        for descriptor in descriptors {
            registry.register_extension(descriptor).unwrap();
        }
        registry
    }

    /// Every shipped tool definition, keyed by `identity:revision`.
    fn shipped_definitions() -> BTreeMap<String, ToolDefinition> {
        let kernel = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../kernel");
        let mut found = BTreeMap::new();
        for catalog in ["core", "engineering", "core-workspace"] {
            let root = kernel.join(catalog);
            let manifest: Value =
                serde_json::from_slice(&std::fs::read(root.join("manifest.json")).unwrap())
                    .unwrap();
            for path in manifest["types"]["tool"].as_array().unwrap() {
                let path = root.join(path.as_str().unwrap());
                let source: Value = serde_json::from_slice(&std::fs::read(&path).unwrap())
                    .unwrap_or_else(|e| panic!("{path:?}: {e}"));
                let definition: ToolDefinition = serde_json::from_value(source["data"].clone())
                    .unwrap_or_else(|e| panic!("{path:?}: {e}"));
                found.insert(
                    format!(
                        "{}:{}",
                        source["identity"].as_str().unwrap(),
                        source["revision"]
                    ),
                    definition,
                );
            }
        }
        found
    }

    #[test]
    fn every_definition_binds_a_registered_implementation_within_its_contract() {
        let registry = full_registry();
        let definitions = shipped_definitions();
        assert!(definitions.len() > 60, "{}", definitions.len());
        for (reference, definition) in &definitions {
            if definition.implementation != "platform" {
                continue;
            }
            let handler = definition.handler_id();
            let contract = registry
                .handler_contract(handler)
                .unwrap_or_else(|| panic!("{reference}: handler {handler} is not registered"));
            if let Some(declared) = &definition.semantics {
                devdesk_core::handler_registry::check_declared(handler, &contract, declared)
                    .unwrap_or_else(|e| panic!("{reference}: {}", e.message));
                // Publishing declared semantics must not change how a tool runs today.
                assert_eq!(
                    devdesk_core::handler_registry::resolve(&contract, definition),
                    contract.semantics,
                    "{reference}: declared semantics differ from the implementation's default"
                );
            }
        }
    }

    #[test]
    fn every_registered_implementation_has_a_definition_and_a_category() {
        let registry = full_registry();
        let definitions = shipped_definitions();
        let bound: Vec<&str> = definitions
            .values()
            .filter(|d| d.implementation == "platform")
            .map(ToolDefinition::handler_id)
            .collect();
        let missing: Vec<_> = registry
            .handler_names()
            .into_iter()
            .filter(|name| !bound.contains(&name.as_ref()))
            .collect();
        assert!(
            missing.is_empty(),
            "handlers without a definition: {missing:?}"
        );
        for name in registry.handler_names() {
            let contract = registry.handler_contract(&name).unwrap();
            assert!(contract.is_consistent(), "{name}");
            assert!(!contract.categories.is_empty(), "{name} has no category");
        }
        // Internal handlers are never data-plane, and their definitions say so.
        for definition in definitions.values() {
            if definition.categories.contains(&ToolCategory::Internal) {
                assert_eq!(definition.categories, [ToolCategory::Internal]);
            }
        }
    }

    #[test]
    fn built_in_extension_manifests_describe_the_registered_groups() {
        let registry = full_registry();
        for reference in [
            "engineering.git/1",
            "engineering.tests/1",
            "core.workspace/1",
        ] {
            let group = registry.extension_group(reference).unwrap();
            assert!(!group.handlers.is_empty(), "{reference}");
        }
        for spec in devdesk_adapters::local_ocr::MODELS {
            let ocr = devdesk_core::BuiltinExtensionManifest::parse(spec.manifest).unwrap();
            assert_eq!(ocr.reference(), spec.reference);
            let settings: Vec<_> = ocr.environment.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(settings, [spec.model_env, spec.endpoint_env]);
        }
    }
}
