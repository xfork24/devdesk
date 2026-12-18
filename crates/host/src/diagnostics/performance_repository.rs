//! Test-only seed of a private local repository from actual Git receipts.
use super::*;
use crate::workspace::Workspace as HostWorkspace;
use devdesk_core::ResourceCommitStore;
use devdesk_engineering::{
    RepositoryAction, RepositoryOperation, RepositoryOperationStatus, RepositoryReceipt,
    RepositoryWorktree, WorkspaceSlotKind,
};
use devdesk_engineering_adapters::CliGit;
use std::path::Path;

fn git(path: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Workflow probe",
            "-c",
            "user.email=probe@localhost",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-C",
        ])
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

fn record_worktree(
    state: &mut devdesk_domain::ProjectState,
    worktree: &RepositoryWorktree,
) -> devdesk_domain::Result<()> {
    devdesk_engineering::push_extension_row(
        state,
        "operation",
        &RepositoryOperation {
            id: worktree.operation_id.clone(),
            project_id: worktree.project_id.clone(),
            action: RepositoryAction::CreateWorktree {
                owner: worktree.owner_id.clone(),
                worktree_kind: worktree.kind,
                base: worktree.base.clone(),
                branch: None,
            },
            status: RepositoryOperationStatus::Completed,
            receipt: Some(RepositoryReceipt::WorkspaceSlot {
                worktree: worktree.clone(),
            }),
            reason: String::new(),
            revision: 1,
        },
    )?;
    devdesk_engineering::push_extension_row(state, "workspace", worktree)
}

pub(super) fn seed(workspace: &HostWorkspace, project: &str) {
    let engine = workspace.project_engine(Some(project)).unwrap();
    let project_root = engine.store.root();
    let repo = Path::new(&project_root).join("repository");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("probe.test.mjs"), "import {test} from 'node:test'; import assert from 'node:assert/strict'; test('actual frozen workflow input',()=>assert.equal(2+3,5));\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "isolated workflow probe input"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let adapter = CliGit::new(Path::new(&workspace.global.root())).unwrap();
    let work = adapter
        .prepare_mainline(project, "integration-main", &base, &id())
        .unwrap();
    let worktree = RepositoryWorktree {
        id: work.owner.clone(),
        owner_id: work.owner,
        project_id: project.to_owned(),
        kind: WorkspaceSlotKind::Mainline,
        branch: work.branch,
        path: work.path,
        base: work.base,
        operation_id: work.operation,
    };
    // Seed the private dataset from actual Git receipts without remote onboarding.
    engine
        .store
        .seed_fixture_state(None, &mut |state| {
            let project_row = state
                .projects
                .iter_mut()
                .find(|row| row.id == project)
                .unwrap();
            project_row.workspace_definition = Some(devdesk_domain::Workspace {
                repository: "probe/local".into(),
                path: repo.to_string_lossy().into(),
                mainline: "integration-main".into(),
            });
            devdesk_engineering::push_extension_row(
                state,
                "revision",
                &devdesk_engineering::GitHead {
                    id: format!("main:{project}"),
                    project_id: project.to_owned(),
                    revision: base.clone(),
                },
            )?;
            record_worktree(state, &worktree)?;
            Ok(Value::Null)
        })
        .unwrap();
    std::fs::write(
        Path::new(&worktree.path).join("note.txt"),
        "actual snapshot input\n",
    )
    .unwrap();
}

pub(super) fn feature(workspace: &HostWorkspace, engine: &Engine, project: &str, owner: &str) {
    // The fixture creates entities directly, so prepare the repository slot
    // through the Git adapter and record the receipt before starting the workflow.
    let state = engine.store.snapshot().unwrap();
    let worktrees = devdesk_engineering::state_worktrees(&state).unwrap();
    let mainline = worktrees
        .iter()
        .find(|row| row.kind == WorkspaceSlotKind::Mainline)
        .unwrap();
    let adapter = CliGit::new(Path::new(&workspace.global.root())).unwrap();
    let work = adapter
        .prepare_worktree(project, owner, "features", &mainline.base, &id())
        .unwrap();
    let worktree = RepositoryWorktree {
        id: work.owner.clone(),
        owner_id: work.owner,
        project_id: project.to_owned(),
        kind: WorkspaceSlotKind::Primary,
        branch: work.branch,
        path: work.path,
        base: work.base,
        operation_id: work.operation,
    };
    let path = Path::new(&worktree.path);
    let revision = git(path, &["rev-parse", "HEAD"]);
    assert_eq!(revision, worktree.base);
    engine
        .store
        .seed_fixture_state(None, &mut |state| {
            devdesk_engineering::push_extension_row(
                state,
                "revision",
                &devdesk_engineering::GitHead {
                    id: worktree.owner_id.clone(),
                    project_id: project.to_owned(),
                    revision: revision.clone(),
                },
            )?;
            record_worktree(state, &worktree)?;
            Ok(Value::Null)
        })
        .unwrap();
    std::fs::write(path.join("note.txt"), "independent real snapshot input\n").unwrap();
}
