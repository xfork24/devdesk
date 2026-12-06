//! External execution adapters for the built-in engineering extension modules
//! (`engineering.git/1` and `engineering.tests/1`): CLI Git, GitHub Pull Requests,
//! and Dockerized command test runners (P4 / M-3).
pub mod git;
pub mod github;
pub mod github_delivery;
pub mod tests;

pub use git::CliGit;
pub use tests::CommandTests;

use devdesk_adapters::{
    RoutingHarness, SqliteStore, configuration_digest, credentials, docker, process,
    reject_symlink, storage_maintenance,
};
use devdesk_core::*;
use devdesk_domain::*;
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

struct CliGitWorkspaceViewProvider;

impl WorkspaceViewProvider for CliGitWorkspaceViewProvider {
    fn export_revision(
        &self,
        root: &Path,
        context: &RepositoryContext,
        revision: &str,
        work: &Path,
    ) -> Result<()> {
        CliGit::new(root)?.export_revision(context, revision, work)
    }

    fn validate_view(
        &self,
        root: &Path,
        context: &RepositoryContext,
        revision: &str,
    ) -> Result<()> {
        CliGit::new(root)?.validate_view(context, revision)
    }

    fn prepare_rebase_bundle(
        &self,
        root: &Path,
        context: &RepositoryContext,
        input: &DeliveryRebaseInput,
        destination: &Path,
    ) -> Result<()> {
        CliGit::new(root)?.prepare_rebase_bundle(context, input, destination)
    }

    fn repair_relocated_worktrees(
        &self,
        host: &Path,
        old: &Path,
        new: &Path,
        repository: &str,
        relocated: &[RepositoryWorktree],
    ) -> Result<()> {
        if !new.join("repository").join(".git").exists() && relocated.is_empty() {
            return Ok(());
        }
        CliGit::new(host)?.repair_relocated_worktrees(old, new, repository, relocated)
    }
}

static REGISTERED: OnceLock<()> = OnceLock::new();

/// Registers the engineering extension modules and their external runtime hooks
/// (`engineering.git.head`, `engineering.git.snapshot`, and `WorkspaceViewProvider`).
pub fn register() {
    REGISTERED.get_or_init(|| {
        devdesk_engineering::register();
        register_core_input_provider("engineering.git.head", Arc::new(GitHeadInputProvider));
        register_core_input_provider(
            "engineering.git.snapshot",
            Arc::new(GitSnapshotInputProvider),
        );
        register_workspace_view_provider(Arc::new(CliGitWorkspaceViewProvider));
    });
}

/// Native execution providers with engineering adapters wired in.
/// Construction performs no Docker, GitHub or model calls.
pub fn execution_adapters(root: &Path) -> Result<ports::ExecutionAdapters> {
    register();
    fs::create_dir_all(root).map_err(storage)?;
    Ok(ports::ExecutionAdapters {
        harness: Arc::new(RoutingHarness::new(root)?),
        git: Arc::new(CliGit::new(root)?),
        tests: Arc::new(CommandTests::new(root)?),
        pull_requests: Some(Arc::new(github::GitHubPullRequests::new(root)?)),
    })
}
