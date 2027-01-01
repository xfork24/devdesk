use devdesk_adapters::{FileArtifacts, SqliteStore};
use devdesk_core::{Engine, SchedulingStage, id};
use devdesk_domain::*;
use devdesk_engineering::{ports::Git, *};
use devdesk_engineering_adapters::{CliGit, execution_adapters};
use serde_json::json;
use std::{fs, path::Path, process::Command, sync::Arc};

#[path = "support/git_daemon.rs"]
mod git_daemon;

fn git(path: &Path, args: &[&str]) -> String {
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
        .arg(path)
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

fn snapshot_worktree_fixture() -> (tempfile::TempDir, CliGit, RepositoryContext, String) {
    worktree_fixture("tasks")
}

fn worktree_fixture(kind: &str) -> (tempfile::TempDir, CliGit, RepositoryContext, String) {
    let directory = tempfile::tempdir().unwrap();
    let project = id();
    let repo = directory
        .path()
        .join("projects")
        .join(&project)
        .join("repository");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    fs::write(repo.join("source.txt"), "original\n").unwrap();
    fs::write(repo.join(".gitignore"), "local-cache/\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "baseline"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let adapter = CliGit::new(directory.path()).unwrap();
    let owner = id();
    let work = adapter
        .prepare_worktree(&project, &owner, kind, &base, &id())
        .unwrap();
    let context = RepositoryContext {
        project: project.clone(),
        workspace: Workspace {
            repository: "fixture/local".into(),
            path: fs::canonicalize(&repo).unwrap().to_string_lossy().into(),
            mainline: "main".into(),
        },
        source: CodeLocation {
            owner,
            branch: work.branch,
            worktree: work.path.clone(),
        },
        target: CodeLocation {
            owner: project,
            branch: "main".into(),
            worktree: repo.to_string_lossy().into(),
        },
        origin: Origin::External,
    };
    (directory, adapter, context, base)
}

#[test]
fn connected_namespace_is_reused_by_actual_worktrees_and_frozen_reconciliation() {
    let (_directory, adapter, context, base) = snapshot_worktree_fixture();
    let namespace = "team/rehearsal-1";
    for kind in [WorkspaceSlotKind::Primary, WorkspaceSlotKind::Child] {
        let owner = id();
        let branch = DeliveryBranch::named(namespace, kind, &owner).unwrap();
        let operation = RepositoryOperation {
            id: id(),
            project_id: context.project.clone(),
            revision: 1,
            status: RepositoryOperationStatus::Dispatched,
            receipt: None,
            reason: String::new(),
            action: RepositoryAction::CreateWorktree {
                owner: owner.clone(),
                worktree_kind: kind,
                base: base.clone(),
                branch: Some(branch.clone()),
            },
        };
        let RepositoryReceipt::WorkspaceSlot { worktree } =
            adapter.repository_operation(&operation).unwrap()
        else {
            panic!()
        };
        assert_eq!(worktree.branch, branch);
        assert_eq!(
            git(Path::new(&worktree.path), &["branch", "--show-current"]),
            branch
        );
        let Some(RepositoryReceipt::WorkspaceSlot { worktree: replay }) =
            adapter.inspect_repository_operation(&operation).unwrap()
        else {
            panic!()
        };
        assert_eq!(replay.branch, branch);
        assert_eq!(replay.owner_id, owner);
    }
}

#[test]
fn archive_cleanup_preserves_required_worktrees_and_restores_a_clean_mainline() {
    let (directory, adapter, mut context, base) = snapshot_worktree_fixture();
    let root = Path::new(&context.workspace.path).parent().unwrap();
    fs::write(
        root.join(".devdesk-dataset"),
        "devdesk-profile-runtime-v2\n",
    )
    .unwrap();
    let store = SqliteStore::open_project(directory.path(), &context.project).unwrap();
    let operation = id();
    let main = adapter
        .prepare_mainline(&context.project, "integration-main", &base, &operation)
        .unwrap();
    let db = rusqlite::Connection::open(root.join("project.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS feature_archives(feature_id TEXT PRIMARY KEY,filename TEXT,project_id TEXT,roots TEXT,digest TEXT);
         CREATE TABLE IF NOT EXISTS feature_cuts(feature_id TEXT PRIMARY KEY,digest TEXT);
         CREATE TABLE IF NOT EXISTS feature_pack_members(kind TEXT,identity TEXT,feature_id TEXT);",
    )
    .unwrap();
    db.execute(
        "INSERT INTO projects(id,title,workspace,execution_mode,concurrency,revision)
         VALUES(?1,'fixture','','live',1,1)",
        [&context.project],
    )
    .unwrap();
    db.execute(
        "INSERT INTO extension_operations(id,project_id,extension_id,kind,action,status,runnable,blocking,reason,revision)
         VALUES(?1,?2,'engineering.git','connect','{}','needs_reconciliation',0,1,'',1)",
        [&operation, &context.project],
    )
    .unwrap();
    db.execute(
        "INSERT INTO extension_resources(id,project_id,extension_id,resource_type,owner_id,slot_kind,unique_key,operation_id,affects_catalog,immutable_delete,data,revision)
         VALUES(?1,?2,'engineering.git','workspace',?2,'mainline',?4,?1,1,1,json_object('branch',?3,'path',?4,'base',?5),1)",
        [
            &operation,
            &context.project,
            &main.branch,
            &main.path,
            &base,
        ],
    )
    .unwrap();
    let engine = Engine::new(
        Arc::new(store),
        Arc::new(FileArtifacts::new(root.to_owned())),
        execution_adapters(directory.path()).unwrap(),
    );
    engine
        .run_scheduling_stage(SchedulingStage::Extensions, 1, &|| false)
        .unwrap();
    assert!(Path::new(&main.path).is_dir());

    let feature = id();
    db.execute(
        "INSERT INTO feature_archives VALUES(?1,?1 || '.pack',?2,'[]','fixture')",
        [&feature, &context.project],
    )
    .unwrap();
    db.execute("INSERT INTO feature_cuts VALUES(?1,'fixture')", [&feature])
        .unwrap();
    let path = Path::new(&main.path);
    assert_eq!(
        adapter.retire_feature_worktrees(&context.project).unwrap(),
        0
    );
    db.execute(
        "UPDATE extension_operations SET status='completed',blocking=0,revision=revision+1",
        [],
    )
    .unwrap();
    fs::write(path.join("uncommitted.txt"), "keep this draft").unwrap();
    assert_eq!(
        adapter.retire_feature_worktrees(&context.project).unwrap(),
        0
    );
    assert!(path.join("uncommitted.txt").is_file());
    fs::remove_file(path.join("uncommitted.txt")).unwrap();
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS feature_archive_cleanup(feature_id TEXT PRIMARY KEY);",
    )
    .unwrap();
    db.execute("INSERT INTO feature_archive_cleanup VALUES(?1)", [&feature])
        .unwrap();
    assert_eq!(
        adapter.retire_feature_worktrees(&context.project).unwrap(),
        0
    );
    assert!(path.join(".git").is_file());
    db.execute(
        "DELETE FROM feature_archive_cleanup WHERE feature_id=?1",
        [&feature],
    )
    .unwrap();
    assert_eq!(
        adapter.retire_feature_worktrees(&context.project).unwrap(),
        1
    );
    assert!(!path.exists());
    assert!(Path::new(&context.source.worktree).is_dir());

    context.source = CodeLocation {
        owner: context.project.clone(),
        branch: main.branch,
        worktree: main.path.clone(),
    };
    let snapshot = adapter.snapshot_worktree(&context, &base, &id()).unwrap();
    assert_eq!(adapter.commit_parents(&context, &snapshot).unwrap(), [base]);
    assert_eq!(
        fs::read_to_string(path.join("source.txt")).unwrap(),
        "original\n"
    );
}

#[test]
fn v06_only_the_current_tasks_declared_test_files_can_vary() {
    let (_directory, adapter, context, base) = snapshot_worktree_fixture();
    let work = Path::new(&context.source.worktree);
    let file = format!("tests/.devdesk/{}/case.test.mjs", context.source.owner);
    fs::create_dir_all(work.join(&file).parent().unwrap()).unwrap();
    fs::write(work.join(&file), "assert.equal(answer, 42);").unwrap();
    let revision = adapter.snapshot_worktree(&context, &base, &id()).unwrap();
    let files = std::slice::from_ref(&file);
    adapter
        .verify_test_checkpoint(&context, &base, &revision, files)
        .unwrap();
    for path in [
        "source.txt".to_string(),
        format!("tests/.devdesk/{}/case.test.mjs", id()),
        file.replace("case.test", "../case.test"),
        file.replace("case.test", "other.test"),
    ] {
        assert!(
            adapter
                .verify_test_checkpoint(&context, &base, &revision, &[path])
                .is_err()
        );
    }
    fs::write(work.join("--"), "unrelated change").unwrap();
    let other = adapter
        .snapshot_worktree(&context, &revision, &id())
        .unwrap();
    assert!(
        adapter
            .verify_test_checkpoint(&context, &revision, &other, files)
            .is_err()
    );
    let back = kept(
        &adapter,
        &context,
        [&revision, &other, &revision],
        &revision,
    );
    assert_eq!(back.unwrap().matches(), Some(false));
    fs::write(work.join("source.txt"), "not tests").unwrap();
    fs::write(work.join(&file), "assert.equal(answer, 43);").unwrap();
    let mixed = adapter.snapshot_worktree(&context, &other, &id()).unwrap();
    assert!(
        adapter
            .verify_test_checkpoint(&context, &other, &mixed, files)
            .is_err()
    );
    assert!(
        adapter
            .verify_test_checkpoint(&context, &base, &mixed, files)
            .is_err()
    );
    fs::remove_file(work.join(&file)).unwrap();
    let deletion = adapter.snapshot_worktree(&context, &mixed, &id()).unwrap();
    assert!(
        adapter
            .verify_test_checkpoint(&context, &mixed, &deletion, files)
            .is_err()
    );
}

/// What a candidate keeps of the change `base..revision`, when `revision` is the whole source.
fn kept(
    adapter: &CliGit,
    context: &RepositoryContext,
    [base, revision, candidate]: [&str; 3],
    target: &str,
) -> Option<PreservedChanges> {
    let projection = DeliveryProjection {
        source_revision: revision.into(),
        target_revision: target.into(),
        domain_package_path: None,
        validation_paths: vec![],
    };
    adapter
        .preserved_changes(context, base, revision, candidate, &projection)
        .unwrap()
}

/// Shared by the task, a later task of the same feature and the target branch.
fn three_part(head: &str, middle: &str, tail: &str) -> String {
    let filler = "line\n".repeat(8);
    format!("{head}\n{filler}{middle}\n{filler}{tail}\n")
}

#[test]
fn a_file_the_target_also_changed_is_judged_by_its_three_way_merge() {
    let (_directory, adapter, context, _) = worktree_fixture("features");
    let (path, repo) = (
        Path::new(&context.source.worktree),
        Path::new(&context.target.worktree),
    );
    fs::write(repo.join("shared.txt"), three_part("a", "b", "c")).unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "shared baseline"]);
    let base = git(repo, &["rev-parse", "HEAD"]);
    git(path, &["reset", "--hard", &base]);
    fs::write(path.join("shared.txt"), three_part("task", "b", "c")).unwrap();
    fs::write(path.join("only-task.txt"), "task\n").unwrap();
    let task = adapter.snapshot_worktree(&context, &base, &id()).unwrap();
    fs::write(repo.join("shared.txt"), three_part("a", "b", "target")).unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "the target changes the same file"]);
    let target = git(repo, &["rev-parse", "HEAD"]);
    let project = |source: &str| {
        let projection = DeliveryProjection {
            source_revision: source.into(),
            target_revision: target.clone(),
            domain_package_path: None,
            validation_paths: vec!["tests/.devdesk".into()],
        };
        let operation = RepositoryOperation {
            id: id(),
            project_id: context.project.clone(),
            action: RepositoryAction::ProjectDelivery {
                context: context.clone(),
                projection: projection.clone(),
            },
            status: RepositoryOperationStatus::Dispatched,
            receipt: None,
            reason: String::new(),
            revision: 1,
        };
        let RepositoryReceipt::Candidate { revision } =
            adapter.repository_operation(&operation).unwrap()
        else {
            panic!("missing candidate");
        };
        (projection, revision)
    };
    let (projection, candidate) = project(&task);
    assert_eq!(
        git(repo, &["show", &format!("{candidate}:shared.txt")]),
        three_part("task", "b", "target").trim_end()
    );
    let judge = |revision: &str, candidate: &str, projection: &DeliveryProjection| {
        adapter
            .preserved_changes(&context, &base, revision, candidate, projection)
            .unwrap()
            .unwrap()
    };
    let merged = judge(&task, &candidate, &projection);
    assert_eq!(merged.matches(), Some(true));
    assert_eq!(merged.identical, 1);
    assert_eq!(merged.merged_with_target, ["shared.txt"]);

    // A later task of the same feature changes the file again. That is not a loss either.
    fs::write(path.join("shared.txt"), three_part("task", "later", "c")).unwrap();
    let source = adapter.snapshot_worktree(&context, &task, &id()).unwrap();
    let (projection, candidate) = project(&source);
    let later = judge(&task, &candidate, &projection);
    assert_eq!(later.matches(), Some(true));
    assert_eq!(later.changed_later, ["shared.txt"]);

    // A candidate that took the target's side lost the change, and the file is named.
    let lost = judge(&task, &target, &projection);
    assert_eq!(lost.matches(), Some(false));
    assert_eq!(lost.differing, ["only-task.txt", "shared.txt"]);

    // The same line written again cannot be judged by Git, so the file is named for reading.
    fs::write(
        path.join("shared.txt"),
        three_part("rewritten", "later", "c"),
    )
    .unwrap();
    let source = adapter.snapshot_worktree(&context, &source, &id()).unwrap();
    let (projection, candidate) = project(&source);
    let rewritten = judge(&task, &candidate, &projection);
    assert_eq!(rewritten.matches(), None);
    assert_eq!(rewritten.rewritten, ["shared.txt"]);
}

/// Two checkpoints into a task the writer can still read each file as the task found it, and
/// the copy it reads leads nowhere else.
#[test]
fn a_writer_compares_its_work_with_the_source_the_task_started_from() {
    devdesk_engineering_adapters::register();
    let (directory, adapter, context, base) = snapshot_worktree_fixture();
    let path = Path::new(&context.source.worktree);
    let mut revision = base.clone();
    for text in ["first\n", "second\n"] {
        fs::write(path.join("source.txt"), text).unwrap();
        revision = adapter
            .snapshot_worktree(&context, &revision, &id())
            .unwrap();
    }
    // The target goes on meanwhile. That is not where the task started.
    let repo = Path::new(&context.target.worktree);
    fs::write(repo.join("other.txt"), "later\n").unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "the target moves on"]);
    let payload = json!(FrozenCode {
        context: context.clone(),
        revision: revision.clone(),
    });
    let history = devdesk_core::workspace_lease_provider(devdesk_engineering::ENGINEERING_GIT)
        .unwrap()
        .workspace_history(directory.path(), &payload, directory.path())
        .unwrap()
        .unwrap();
    assert_eq!(history.leaf, ".git");
    assert!(
        history
            .pointer
            .contains(devdesk_core::WORKSPACE_HISTORY_MOUNT)
    );
    let copy = history.directory.as_path();
    assert_eq!(git(copy, &["rev-parse", "baseline"]), base);
    assert_eq!(git(copy, &["rev-parse", "HEAD"]), revision);
    assert_eq!(git(copy, &["show", "baseline:source.txt"]), "original");
    assert_eq!(git(copy, &["rev-list", "--count", "HEAD"]), "3");
    assert_eq!(git(copy, &["remote"]), "");
    assert!(!copy.join("hooks").exists());
    fs::write(path.join("source.txt"), "third\n").unwrap();
    let inside = |args: &[&str]| {
        let mut all = vec!["--git-dir", copy.to_str().unwrap(), "--work-tree", "."];
        all.extend(args);
        git(path, &all)
    };
    assert_eq!(inside(&["diff", "--name-only", "baseline"]), "source.txt");
    assert!(inside(&["diff"]).contains("+third"));
}

#[test]
fn a_candidate_whose_source_dropped_a_task_change_is_a_mismatch() {
    let (_directory, adapter, context, base) = worktree_fixture("features");
    let path = Path::new(&context.source.worktree);
    fs::write(path.join("only-task.txt"), "task\n").unwrap();
    let task = adapter.snapshot_worktree(&context, &base, &id()).unwrap();
    // A later change of the feature removes it. The candidate is the whole source.
    fs::remove_file(path.join("only-task.txt")).unwrap();
    fs::write(path.join("later.txt"), "later\n").unwrap();
    let source = adapter.snapshot_worktree(&context, &task, &id()).unwrap();
    let projection = DeliveryProjection {
        source_revision: source.clone(),
        target_revision: base.clone(),
        domain_package_path: None,
        validation_paths: vec![],
    };
    let kept = adapter
        .preserved_changes(&context, &base, &task, &source, &projection)
        .unwrap()
        .unwrap();
    assert_eq!(kept.differing, ["only-task.txt"]);
}

#[test]
fn conflict_checkpoint_preserves_both_parents_and_target_only_files() {
    check_conflict_checkpoint(false);
}

#[test]
fn rebased_conflict_checkpoint_uses_frozen_target_as_its_only_parent() {
    check_conflict_checkpoint(true);
}

fn check_conflict_checkpoint(rebase: bool) {
    let (directory, adapter, mut context, base) = snapshot_worktree_fixture();
    let feature = id();
    let target = adapter
        .prepare_worktree(&context.project, &feature, "features", &base, &id())
        .unwrap();
    context.target = CodeLocation {
        owner: feature,
        branch: target.branch,
        worktree: target.path,
    };
    let source_path = Path::new(&context.source.worktree);
    let target_path = Path::new(&context.target.worktree);
    fs::write(
        source_path.join("source.txt"),
        "region=global, label=enhanced\n",
    )
    .unwrap();
    let source = adapter.snapshot_worktree(&context, &base, &id()).unwrap();
    fs::write(
        target_path.join("source.txt"),
        "region=pacific, label=classic\n",
    )
    .unwrap();
    fs::write(target_path.join("maintenance.txt"), "target change\n").unwrap();
    git(target_path, &["add", "."]);
    git(target_path, &["commit", "-m", "parallel feature change"]);
    let target = git(target_path, &["rev-parse", "HEAD"]);
    let conflict = Command::new("git")
        .current_dir(source_path)
        .args(["merge-tree", "--write-tree", &target, &source])
        .output()
        .unwrap();
    assert_eq!(conflict.status.code(), Some(1));
    if rebase {
        devdesk_engineering_adapters::register();
        let bundle = directory.path().join("frozen.bundle");
        let lease = devdesk_core::ports::FrozenResourceLease {
            handle: FrozenResourceHandle {
                project_id: context.project.clone(),
                owner_id: context.source.owner.clone(),
                version: source.clone(),
                source: FrozenResourceSource::ExtensionWorkspace {
                    extension: devdesk_engineering::ENGINEERING_GIT.into(),
                    workspace_kind: "git_worktree".into(),
                    payload: json!(FrozenCode {
                        context: context.clone(),
                        revision: source.clone(),
                    }),
                },
            },
            operation_id: "op".into(),
            session_id: "session".into(),
            artifact: None,
            exclusive_write: true,
        };
        devdesk_core::workspace_lease_provider(devdesk_engineering::ENGINEERING_GIT)
            .unwrap()
            .prepare_private_scratch(
                directory.path(),
                &lease,
                &json!(FrozenCode {
                    context: context.clone(),
                    revision: source.clone(),
                }),
                &json!(DeliveryRebaseInput {
                    source_revision: source.clone(),
                    target_revision: target.clone(),
                    common_ancestor: base.clone(),
                }),
                directory.path(),
            )
            .unwrap();
        assert_eq!(
            git(
                source_path,
                &["bundle", "list-heads", bundle.to_str().unwrap()]
            ),
            format!("{source} refs/heads/source\n{target} refs/heads/target")
        );
        let local = directory.path().join("private");
        git(
            directory.path(),
            &[
                "clone",
                "--branch",
                "source",
                bundle.to_str().unwrap(),
                local.to_str().unwrap(),
            ],
        );
        assert_eq!(
            git(&local, &["merge-base", "source", "origin/target"]),
            base
        );
        assert!(!local.join("maintenance.txt").exists());
    }
    fs::write(
        source_path.join("source.txt"),
        "region=pacific, label=enhanced\n",
    )
    .unwrap();
    let operation = RepositoryOperation {
        id: id(),
        project_id: context.project.clone(),
        action: RepositoryAction::Checkpoint {
            context: context.clone(),
            expected: source.clone(),
            allowed_paths: vec!["source.txt".into()],
            protected_paths: vec![],
            interfaces: vec![],
            conflict_resolution: Some(DeliveryConflictResolution {
                source_revision: source.clone(),
                target_revision: target.clone(),
                paths: vec!["source.txt".into()],
                rebase,
            }),
        },
        status: RepositoryOperationStatus::Dispatched,
        receipt: None,
        reason: String::new(),
        revision: 1,
    };
    let RepositoryReceipt::Snapshot { revision } =
        adapter.repository_operation(&operation).unwrap()
    else {
        panic!("expected checkpoint");
    };
    let parents = if rebase {
        vec![target.clone()]
    } else {
        vec![source, target.clone()]
    };
    assert_eq!(
        adapter.commit_parents(&context, &revision).unwrap(),
        parents
    );
    assert_eq!(git(source_path, &["status", "--porcelain"]), "");
    assert_eq!(
        git(source_path, &["show", "HEAD:source.txt"]),
        "region=pacific, label=enhanced"
    );
    assert_eq!(
        git(source_path, &["show", "HEAD:maintenance.txt"]),
        "target change"
    );
    assert_eq!(git(target_path, &["rev-parse", "HEAD"]), target);
    git(
        source_path,
        &["merge-tree", "--write-tree", &target, &revision],
    );
    assert!(adapter.is_ancestor(&context, &target, &revision).unwrap());
    let judge =
        |candidate: &str| kept(&adapter, &context, [&target, &revision, candidate], &target);
    assert_eq!(judge(&revision).unwrap().matches(), Some(true));
    assert_eq!(judge(&target).unwrap().matches(), Some(false));
    let nothing = DeliveryProjection {
        source_revision: revision.clone(),
        target_revision: target.clone(),
        domain_package_path: None,
        validation_paths: vec!["source.txt".into()],
    };
    assert_eq!(
        adapter
            .preserved_changes(&context, &target, &revision, &target, &nothing)
            .unwrap(),
        None
    );
    assert!(
        matches!(adapter.inspect_repository_operation(&operation).unwrap(), Some(RepositoryReceipt::Snapshot { revision: observed }) if observed == revision)
    );
}

#[test]
fn checkpoint_creates_node_exports_in_the_frozen_package_scope_without_replacing_existing_files() {
    let (_directory, adapter, context, _) = snapshot_worktree_fixture();
    let path = Path::new(&context.source.worktree);
    fs::create_dir(path.join("esm")).unwrap();
    fs::write(path.join("esm/package.json"), r#"{"type":"module"}"#).unwrap();
    git(path, &["add", "--", "esm/package.json"]);
    git(path, &["commit", "-m", "declare nested Node package"]);
    let base = git(path, &["rev-parse", "HEAD"]);
    let existing = "exports.configured = () => 'existing';\n";
    fs::write(path.join("existing.cjs"), existing).unwrap();
    let interfaces = [
        ("server.cjs", "createScreenshotServer"),
        ("backend/capture.cjs", "captureRegion"),
        ("existing.cjs", "configured"),
        ("public/snake.js", "createGame"),
        ("esm/widget.js", "render"),
    ]
    .into_iter()
    .map(|(path, name)| TestInterface {
        path: path.into(),
        runner: TestRunner::NodeTest,
        exports: vec![name.into()],
    })
    .collect();
    let operation = RepositoryOperation {
        id: id(),
        project_id: context.project.clone(),
        action: RepositoryAction::Checkpoint {
            context: context.clone(),
            expected: base,
            allowed_paths: vec![".".into()],
            protected_paths: vec![],
            interfaces,
            conflict_resolution: None,
        },
        status: RepositoryOperationStatus::Dispatched,
        receipt: None,
        reason: String::new(),
        revision: 1,
    };
    let RepositoryReceipt::Snapshot { revision } =
        adapter.repository_operation(&operation).unwrap()
    else {
        panic!("expected a checkpoint snapshot");
    };
    assert_eq!(git(path, &["rev-parse", "HEAD"]), revision);
    assert_eq!(
        fs::read_to_string(path.join("existing.cjs")).unwrap(),
        existing
    );
    let output = Command::new("node")
        .current_dir(path)
        .args([
            "-e",
            r#"const assert = require('node:assert/strict');
const { createScreenshotServer } = require('./server.cjs');
const { captureRegion } = require('./backend/capture.cjs');
const { createGame } = require('./public/snake.js');
(async () => {
    assert.equal(await createScreenshotServer(), undefined);
    await assert.rejects(assert.rejects(captureRegion()), { code: 'ERR_ASSERTION' });
    assert.equal(await createGame(), undefined);
    const { render } = await import('./esm/widget.js');
    assert.equal(render(), undefined);
})().catch(error => { console.error(error); process.exitCode = 1; });"#,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let RepositoryReceipt::Snapshot { revision: replay } =
        adapter.repository_operation(&operation).unwrap()
    else {
        panic!("expected the same checkpoint snapshot");
    };
    assert_eq!(replay, revision);
}

#[test]
fn a_checkpoint_with_an_invalid_interface_leaves_no_partial_fixture() {
    let (_directory, adapter, context, base) = snapshot_worktree_fixture();
    let path = Path::new(&context.source.worktree);
    let interfaces = ["public/snake.js", "public/index.html"]
        .into_iter()
        .map(|path| TestInterface {
            path: path.into(),
            runner: TestRunner::NodeTest,
            exports: vec!["createGame".into()],
        })
        .collect();
    let operation = RepositoryOperation {
        id: id(),
        project_id: context.project.clone(),
        action: RepositoryAction::Checkpoint {
            context: context.clone(),
            expected: base.clone(),
            allowed_paths: vec![".".into()],
            protected_paths: vec![],
            interfaces,
            conflict_resolution: None,
        },
        status: RepositoryOperationStatus::Dispatched,
        receipt: None,
        reason: String::new(),
        revision: 1,
    };
    let error = adapter.repository_operation(&operation).unwrap_err();
    assert!(error.message.contains("public/index.html"), "{error}");
    assert_eq!(git(path, &["rev-parse", "HEAD"]), base);
    assert!(git(path, &["status", "--porcelain", "--untracked-files=all"]).is_empty());
}

#[test]
fn a_blocked_checkpoint_can_be_proved_unapplied_after_the_frozen_file_is_restored() {
    let (_directory, adapter, context, base) = snapshot_worktree_fixture();
    let path = Path::new(&context.source.worktree);
    let operation = RepositoryOperation {
        id: id(),
        project_id: context.project.clone(),
        action: RepositoryAction::Checkpoint {
            context: context.clone(),
            expected: base.clone(),
            allowed_paths: vec![".".into()],
            protected_paths: vec!["source.txt".into()],
            interfaces: vec![],
            conflict_resolution: None,
        },
        status: RepositoryOperationStatus::Dispatched,
        receipt: None,
        reason: String::new(),
        revision: 1,
    };
    assert!(
        adapter
            .inspect_repository_operation(&operation)
            .unwrap()
            .is_none()
    );
    fs::write(path.join("source.txt"), "unauthorized test edit\n").unwrap();
    let error = adapter.repository_operation(&operation).unwrap_err();
    assert!(error.message.contains("冻结测试"));
    assert!(
        adapter
            .inspect_repository_operation(&operation)
            .unwrap()
            .is_none()
    );
    assert_eq!(git(path, &["rev-parse", "HEAD"]), base);
    git(
        path,
        &[
            "restore",
            "--source=HEAD",
            "--staged",
            "--worktree",
            "--",
            "source.txt",
        ],
    );
    let error = adapter
        .inspect_repository_operation(&operation)
        .unwrap_err();
    assert_eq!(error.code, "checkpoint_not_applied");
    assert_eq!(
        error.execution_failure.unwrap().effect,
        ExecutionFailureEffect::NotApplied
    );
    assert_eq!(git(path, &["rev-parse", "HEAD"]), base);
}

/// The branch moved on before this seal began: nothing was written, and that can be proved
/// at once and again later. The same seal can never succeed.
#[test]
fn a_checkpoint_of_an_older_source_is_refused_as_not_applied() {
    let (_directory, adapter, context, base) = snapshot_worktree_fixture();
    let path = Path::new(&context.source.worktree);
    fs::write(path.join("later.txt"), "sealed since\n").unwrap();
    git(path, &["add", "later.txt"]);
    git(path, &["commit", "-m", "an earlier checkpoint"]);
    let head = git(path, &["rev-parse", "HEAD"]);
    let operation = RepositoryOperation {
        id: id(),
        project_id: context.project.clone(),
        action: RepositoryAction::Checkpoint {
            context: context.clone(),
            expected: base.clone(),
            allowed_paths: vec![".".into()],
            protected_paths: vec![],
            interfaces: vec![],
            conflict_resolution: None,
        },
        status: RepositoryOperationStatus::Dispatched,
        receipt: None,
        reason: String::new(),
        revision: 1,
    };
    for error in [
        adapter.repository_operation(&operation).unwrap_err(),
        adapter
            .inspect_repository_operation(&operation)
            .unwrap_err(),
    ] {
        assert_eq!(error.code, "checkpoint_source_moved");
        assert!(error.message.contains(&base[..12]), "{error}");
        assert!(error.message.contains(&head[..12]), "{error}");
        assert_eq!(
            error.execution_failure.unwrap().effect,
            ExecutionFailureEffect::NotApplied
        );
    }
    assert_eq!(git(path, &["rev-parse", "HEAD"]), head);
}

#[test]
fn snapshots_keep_source_and_evidence_ignore_runtime_dependencies_and_bound_large_diffs() {
    let (directory, adapter, context, base) = snapshot_worktree_fixture();
    let path = Path::new(&context.source.worktree);
    let evidence = path.join("evidence/.devdesk/task");
    for subdir in [
        "browsers",
        "npm-cache",
        "node_modules",
        "sysroot",
        "apt",
        "deps",
    ] {
        fs::create_dir_all(evidence.join(subdir)).unwrap();
        fs::write(
            evidence.join(subdir).join("runtime.bin"),
            vec![0; 1024 * 1024],
        )
        .unwrap();
    }
    fs::create_dir_all(path.join("local-cache")).unwrap();
    fs::write(path.join("local-cache/runtime"), "ignored by project").unwrap();
    #[cfg(unix)]
    {
        let runtime = directory.path().join("external-runtime");
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("package.js"), "external dependency").unwrap();
        std::os::unix::fs::symlink(&runtime, path.join("node_modules")).unwrap();
    }
    fs::write(path.join("source.txt"), "updated source\n").unwrap();
    fs::write(path.join("new-source.txt"), "new code\n").unwrap();
    fs::write(
        path.join("review-source.txt"),
        format!(
            "{}last source line\n",
            "unchanged source line\n".repeat(1500)
        ),
    )
    .unwrap();
    fs::write(
        evidence.join("acceptance.md"),
        "observed acceptance evidence\n",
    )
    .unwrap();
    fs::write(evidence.join("screen.png"), [0, 1, 2, 3]).unwrap();
    // A legitimate large tracked file stays in Git; only patch expansion is bounded.
    fs::write(
        path.join("large.txt"),
        "large source line\n".repeat(150_000),
    )
    .unwrap();
    let operation = id();
    let head = adapter
        .snapshot_worktree(&context, &base, &operation)
        .unwrap();
    let files = git(path, &["ls-tree", "-r", "--name-only", &head]);
    for name in [
        "source.txt",
        "new-source.txt",
        "acceptance.md",
        "screen.png",
        "large.txt",
    ] {
        assert!(files.contains(name), "{files}");
    }
    assert!(!files.contains("runtime.bin"));
    assert!(!files.contains("local-cache"));
    assert!(!files.lines().any(|name| name == "node_modules"));
    assert!(
        evidence.join("browsers/runtime.bin").is_file(),
        "ignoring a cache must not delete it"
    );
    assert!(git(path, &["status", "--porcelain"]).is_empty());
    let report = adapter.diff(&context, &base, &head).unwrap();
    assert!(!report.contains("patch_complete: false"));
    assert!(report.contains("large.txt"));
    assert!(report.contains("+large source line"));
    assert!(report.contains("+updated source"));
    assert!(report.contains("+new code"));
    assert!(report.contains("+last source line"));
    assert!(report.contains("+observed acceptance evidence"));
    assert!(!report.contains("runtime.bin"));
    assert_eq!(
        adapter
            .snapshot_worktree(&context, &base, &operation)
            .unwrap(),
        head
    );
    adapter.validate_view(&context, &head).unwrap();
    fs::write(path.join("intentional-asset.bin"), vec![0; 9 * 1024 * 1024]).unwrap();
    // A large untracked source file is an ordinary snapshot member; there is no size gate.
    let large = adapter.snapshot_worktree(&context, &head, &id()).unwrap();
    assert!(git(path, &["ls-tree", "-r", "--name-only", &large]).contains("intentional-asset.bin"));
    assert_eq!(git(path, &["rev-parse", "HEAD"]), large);
    assert!(git(path, &["diff", "--cached", "--name-only"]).is_empty());
    fs::write(path.join("selected[1].txt"), "submitted").unwrap();
    fs::write(path.join("other.txt"), "local").unwrap();
    let selected = adapter
        .snapshot_worktree_scoped(&context, &large, &id(), &["selected[1].txt".into()], &[])
        .unwrap();
    assert_eq!(
        git(path, &["diff", "--name-only", &large, &selected]),
        "selected[1].txt"
    );
    assert_eq!(fs::read_to_string(path.join("other.txt")).unwrap(), "local");
    assert_eq!(
        git(path, &["ls-files", "--others", "--exclude-standard"]),
        "other.txt"
    );
    fs::remove_file(path.join("other.txt")).unwrap();
    let declared = adapter
        .snapshot_worktree_scoped(
            &context,
            &selected,
            &id(),
            &[".".into(), "intentional-asset.bin".into()],
            &[],
        )
        .unwrap();
    assert!(
        git(path, &["ls-tree", "-r", "--name-only", &declared]).contains("intentional-asset.bin")
    );
}

#[test]
fn native_continuation_preserves_exact_pending_work_and_rejects_other_writers_or_content() {
    use serde_json::json;
    let root = tempfile::tempdir().unwrap();
    let project = id();
    let owner = id();
    let session = id();
    let turn = id();
    let previous = id();
    let operation = id();
    let project_path = root.path().join("projects").join(&project);
    let repo = project_path.join("repository");
    fs::create_dir_all(repo.join("tests")).unwrap();
    git(&repo, &["init", "-b", "main"]);
    fs::write(repo.join("tests/check.mjs"), "original\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "baseline"]);
    let revision = git(&repo, &["rev-parse", "HEAD"]);
    let adapter = CliGit::new(root.path()).unwrap();
    let work = adapter
        .prepare_worktree(&project, &owner, "tasks", &revision, &id())
        .unwrap();
    let repo = fs::canonicalize(repo).unwrap();
    let context = RepositoryContext {
        project: project.clone(),
        workspace: Workspace {
            repository: "fixture/local".into(),
            path: repo.to_string_lossy().into(),
            mainline: "main".into(),
        },
        source: CodeLocation {
            owner,
            branch: work.branch,
            worktree: work.path.clone(),
        },
        target: CodeLocation {
            owner: project.clone(),
            branch: "main".into(),
            worktree: repo.to_string_lossy().into(),
        },
        origin: Origin::External,
    };
    let path = Path::new(&work.path);
    fs::write(path.join("tests/check.mjs"), "staged\n").unwrap();
    git(path, &["add", "tests/check.mjs"]);
    fs::write(path.join("tests/check.mjs"), "unstaged\n").unwrap();
    fs::write(path.join("tests/new.mjs"), "untracked\n").unwrap();
    let before_status = git(path, &["status", "--porcelain"]);
    let before_index = git(path, &["diff", "--cached", "--binary"]);
    let before_index_blob = git(path, &["rev-parse", ":tests/check.mjs"]);
    assert!(adapter.validate_view(&context, &revision).is_err());
    let state = adapter.working_state(&context, &revision).unwrap().unwrap();
    // Minimal native ledger fixture: actual prepared worker + exact source Turn.
    let conn = rusqlite::Connection::open(project_path.join("project.sqlite3")).unwrap();
    conn.execute_batch("CREATE TABLE governance_records(id TEXT PRIMARY KEY,type TEXT,definition_id TEXT,immutable INTEGER,data TEXT); CREATE TABLE turns(id TEXT PRIMARY KEY,status TEXT); CREATE TABLE executions(id TEXT PRIMARY KEY,writer_revoked INTEGER,status TEXT);").unwrap();
    conn.execute("INSERT INTO turns VALUES(?1,'dispatching')", [&turn])
        .unwrap();
    conn.execute("INSERT INTO turns VALUES(?1,'completed')", [&previous])
        .unwrap();
    conn.execute("INSERT INTO executions VALUES('worker',0,'prepared')", [])
        .unwrap();
    let authority = json!({"execution_id":"execution","session_id":session,"plan_revision_id":"plan","input_digest":"input","contract_digest":"contract"});
    let scope = json!({"writable_paths":["tests"],"read_only_paths":[]});
    let view = json!({"context":context,"revision":revision});
    let mut pending = json!({"session_id":session,"execution_id":"worker","worker_operation_id":operation,"authority":{"workflow":authority},"status":"prepared","request":{"session":{"id":session,"agent":"agent:1"},"execution":{"operation_id":operation},"code_view":view,"configured_task":{"source":{"execution_id":"execution"},"task":{"authorization":scope}}}});
    let mut checkpoint = json!({"issuer":"kernel_workspace_checkpoint","turn_id":previous,"session_id":session,"authority":authority,"agent_revision_id":"agent:1","view":view,"authorization":scope,"state":state});
    pending["request"]["session"]["runtime_binding"] = json!({"permissions":{"scope":scope}});
    conn.execute(
        "INSERT INTO governance_records VALUES('open','conversation_open_intent',?1,0,?2)",
        rusqlite::params![turn, pending.to_string()],
    )
    .unwrap();
    assert!(
        adapter.validate_view(&context, &revision).is_err(),
        "a previous Session alone grants nothing"
    );
    conn.execute("INSERT INTO governance_records VALUES('checkpoint','workspace_continuation_checkpoint',?1,1,?2)",rusqlite::params![session,checkpoint.to_string()]).unwrap();
    adapter.validate_view(&context, &revision).unwrap();
    assert!(
        adapter.validate_workspace(&context, &revision).is_err(),
        "ordinary platform preflight stays strict"
    );
    fs::write(path.join("tests/check.mjs"), "foreign change\n").unwrap();
    assert!(
        adapter.validate_view(&context, &revision).is_err(),
        "changed bytes are not the checkpoint"
    );
    fs::write(path.join("tests/check.mjs"), "unstaged\n").unwrap();
    git(path, &["add", "tests/check.mjs"]);
    assert!(
        adapter.validate_view(&context, &revision).is_err(),
        "staging changed independently"
    );
    // Restore the fixture's index only, retaining its unstaged content.
    git(
        path,
        &[
            "update-index",
            "--cacheinfo",
            &format!("100644,{before_index_blob},tests/check.mjs"),
        ],
    );
    // Use a second checkpoint to exercise the remaining authority fences.
    checkpoint["state"] = adapter.working_state(&context, &revision).unwrap().unwrap();
    let save_checkpoint = |value: &serde_json::Value| {
        conn.execute(
            "UPDATE governance_records SET data=?1 WHERE id='checkpoint'",
            [value.to_string()],
        )
        .unwrap();
    };
    save_checkpoint(&checkpoint);
    pending["authority"]["workflow"]["execution_id"] = json!("another-execution");
    pending["request"]["configured_task"]["source"]["execution_id"] = json!("another-execution");
    conn.execute(
        "UPDATE governance_records SET data=?1 WHERE id='open'",
        [pending.to_string()],
    )
    .unwrap();
    assert!(
        adapter.validate_view(&context, &revision).is_err(),
        "same Session cannot authorize a new execution"
    );
    pending["authority"]["workflow"]["execution_id"] = json!("execution");
    pending["request"]["configured_task"]["source"]["execution_id"] = json!("execution");
    conn.execute(
        "UPDATE governance_records SET data=?1 WHERE id='open'",
        [pending.to_string()],
    )
    .unwrap();
    checkpoint["authorization"]["read_only_paths"] = json!(["tests/check.mjs"]);
    pending["request"]["configured_task"]["task"]["authorization"] =
        checkpoint["authorization"].clone();
    pending["request"]["session"]["runtime_binding"]["permissions"]["scope"] =
        checkpoint["authorization"].clone();
    save_checkpoint(&checkpoint);
    conn.execute(
        "UPDATE governance_records SET data=?1 WHERE id='open'",
        [pending.to_string()],
    )
    .unwrap();
    assert!(
        adapter.validate_view(&context, &revision).is_err(),
        "protected files remain protected"
    );
    // A Host restart permits a new execution only through a handoff from the
    // stopped turn and its immutable history.
    conn.execute_batch(
        "ALTER TABLE governance_records ADD COLUMN owner_project TEXT;
         ALTER TABLE turns ADD COLUMN session_id TEXT;",
    )
    .unwrap();
    conn.execute("UPDATE governance_records SET owner_project=?1", [&project])
        .unwrap();
    conn.execute(
        "UPDATE turns SET status='cancelled',session_id=?1 WHERE id=?2",
        rusqlite::params![session, previous],
    )
    .unwrap();
    checkpoint["authorization"] = scope.clone();
    checkpoint["authority"]["executions"] = json!(["execution"]);
    save_checkpoint(&checkpoint);
    let retry_session = id();
    pending["session_id"] = json!(retry_session);
    pending["request"]["session"]["id"] = json!(retry_session);
    pending["request"]["session"]["runtime_binding"]["permissions"]["scope"] = scope;
    pending["authority"]["workflow"]["session_id"] = json!(retry_session);
    pending["authority"]["workflow"]["execution_id"] = json!("retry");
    pending["authority"]["workflow"]["executions"] = json!(["retry"]);
    pending["request"]["configured_task"]["source"]["execution_id"] = json!("retry");
    conn.execute(
        "UPDATE governance_records SET data=?1 WHERE id='open'",
        [pending.to_string()],
    )
    .unwrap();
    let history =
        json!({"failure":{"code":"agent_interrupted_retryable","source_ref":"checkpoint"}});
    conn.execute(
        "INSERT INTO governance_records VALUES('history','workflow_execution_history','execution',1,?1,?2)",
        rusqlite::params![history.to_string(), project],
    ).unwrap();
    assert!(adapter.validate_view(&context, &revision).is_err());
    let handoff = json!({"previous_execution_id":"execution","checkpoint_id":"checkpoint"});
    conn.execute(
        "INSERT INTO governance_records VALUES('workflow-retry-workspace:retry','workflow_retry_workspace','retry',1,?1,?2)",
        rusqlite::params![handoff.to_string(), project],
    ).unwrap();
    adapter.validate_view(&context, &revision).unwrap();
    // A timeout extension runs under a new plan and contract. The kept work
    // continues only when the handoff names exactly that amendment.
    pending["authority"]["workflow"]["plan_revision_id"] = json!("plan-2");
    pending["authority"]["workflow"]["contract_digest"] = json!("contract-2");
    conn.execute(
        "UPDATE governance_records SET data=?1 WHERE id='open'",
        [pending.to_string()],
    )
    .unwrap();
    assert!(adapter.validate_view(&context, &revision).is_err());
    let amend = |kind: &str, from_plan: &str| {
        let handoff = json!({"previous_execution_id":"execution","checkpoint_id":"checkpoint",
            "amendment":{"kind":kind,"change_id":"change",
                "from_plan_revision_id":from_plan,"to_plan_revision_id":"plan-2",
                "from_contract_digest":"contract","to_contract_digest":"contract-2"}});
        conn.execute(
            "UPDATE governance_records SET data=?1 WHERE id='workflow-retry-workspace:retry'",
            [handoff.to_string()],
        )
        .unwrap();
    };
    for (kind, plan) in [
        ("timeout_extension", "other-plan"),
        ("runtime_switch", "other-plan"),
        ("structural", "plan"),
    ] {
        amend(kind, plan);
        assert!(adapter.validate_view(&context, &revision).is_err());
    }
    for kind in ["timeout_extension", "runtime_switch"] {
        amend(kind, "plan");
        adapter.validate_view(&context, &revision).unwrap();
    }
    fs::write(path.join("tests/new.mjs"), "changed since handoff").unwrap();
    assert!(adapter.validate_view(&context, &revision).is_err());
    fs::write(path.join("tests/new.mjs"), "untracked\n").unwrap();
    assert_eq!(git(path, &["status", "--porcelain"]), before_status);
    assert_eq!(
        fs::read_to_string(path.join("tests/check.mjs")).unwrap(),
        "unstaged\n"
    );
    assert_eq!(
        fs::read_to_string(path.join("tests/new.mjs")).unwrap(),
        "untracked\n"
    );
    assert_eq!(git(path, &["rev-parse", "HEAD"]), revision);
    assert_eq!(git(path, &["diff", "--cached", "--binary"]), before_index);
}
#[test]
fn task_feature_conflict_records_frozen_changes_without_touching_refs() {
    let (dir, adapter, mut context, base) = snapshot_worktree_fixture();
    let feature = adapter
        .prepare_worktree(&context.project, &id(), "features", &base, &id())
        .unwrap();
    context.target = CodeLocation {
        owner: feature.owner,
        branch: feature.branch,
        worktree: feature.path,
    };
    let repo = Path::new(&context.workspace.path);
    let source_path = Path::new(&context.source.worktree);
    let target_path = Path::new(&context.target.worktree);
    let remote = dir.path().join("isolated-remote.git");
    git(dir.path(), &["init", "--bare", remote.to_str().unwrap()]);
    git(repo, &["remote", "add", "origin", remote.to_str().unwrap()]);
    fs::write(source_path.join("source.txt"), "task behavior\n").unwrap();
    let source = adapter.snapshot_worktree(&context, &base, &id()).unwrap();
    fs::write(
        target_path.join("source.txt"),
        "parallel Feature behavior\n",
    )
    .unwrap();
    git(target_path, &["add", "source.txt"]);
    git(target_path, &["commit", "-m", "parallel target"]);
    let target = git(target_path, &["rev-parse", "HEAD"]);
    git(repo, &["push", "origin", &context.target.branch]);
    let refs_before = git(&remote, &["show-ref"]);
    let (_daemon, port) = git_daemon::serve(dir.path());
    git(
        repo,
        &[
            "remote",
            "set-url",
            "origin",
            &format!("git://127.0.0.1:{port}/isolated-remote.git"),
        ],
    );
    let error = adapter
        .check_delivery_conflict(&context, &source, &target)
        .unwrap_err();
    assert_eq!(error.code, "delivery_conflict", "{error:?}");
    assert_eq!(
        error.execution_failure.unwrap().effect,
        ExecutionFailureEffect::NotApplied
    );
    let evidence = &error.context[0].details;
    assert_eq!(evidence["source_revision"], source);
    assert_eq!(evidence["target_revision"], target);
    assert_eq!(evidence["files"][0]["path"], "source.txt");
    let diff = evidence["files"][0]["target_to_source_diff"]
        .as_str()
        .unwrap();
    assert!(diff.contains("-parallel Feature behavior") && diff.contains("+task behavior"));
    assert_eq!(git(&remote, &["show-ref"]), refs_before);
    assert_eq!(git(source_path, &["rev-parse", "HEAD"]), source);
    assert_eq!(
        adapter
            .check_delivery_conflict(&context, &source, &base)
            .unwrap_err()
            .code,
        "stale_target"
    );
    // This simulates the bounded edit handed back by the existing developer.
    fs::write(
        source_path.join("source.txt"),
        "parallel Feature behavior\n",
    )
    .unwrap();
    fs::write(source_path.join("task.txt"), "task behavior\n").unwrap();
    let repaired = adapter.snapshot_worktree(&context, &source, &id()).unwrap();
    adapter
        .check_delivery_conflict(&context, &repaired, &target)
        .unwrap();
    assert_eq!(git(&remote, &["show-ref"]), refs_before);
}

#[test]
fn managed_sdk_projection_supplies_only_missing_helpers_before_candidate_review() {
    let (_root, adapter, context, base) = worktree_fixture("features");
    let path = Path::new(&context.source.worktree);
    let repo = Path::new(&context.workspace.path);
    fs::write(path.join(".gitignore"), "local/").unwrap();
    fs::create_dir_all(path.join("apps/report")).unwrap();
    for name in ["domain.json", "apps/report/domain.json"] {
        fs::write(path.join(name), r#"{"id":"daily","version":"0.1.0"}"#).unwrap();
    }
    fs::write(path.join("apps/report/BUILD.md"), "custom instructions").unwrap();
    fs::write(path.join("build.sh"), "custom build").unwrap();
    let source = adapter.snapshot_worktree(&context, &base, &id()).unwrap();
    let deliver = |package: &str| {
        let op = RepositoryOperation {
            id: id(),
            project_id: context.project.clone(),
            action: RepositoryAction::ProjectDelivery {
                context: context.clone(),
                projection: DeliveryProjection {
                    source_revision: source.clone(),
                    target_revision: base.clone(),
                    validation_paths: vec![],
                    domain_package_path: Some(package.into()),
                },
            },
            status: RepositoryOperationStatus::Dispatched,
            receipt: None,
            reason: String::new(),
            revision: 1,
        };
        adapter.repository_operation(&op)
    };
    let RepositoryReceipt::Candidate { revision } = deliver("apps/report").unwrap() else {
        panic!("missing package candidate");
    };
    let script = "apps/report/build.sh";
    assert!(git(repo, &["ls-tree", &revision, script]).starts_with("100755 blob "));
    assert_eq!(
        git(repo, &["show", &format!("{revision}:{script}")]),
        include_str!("../../../sdk/domain/lib/project/build.sh").trim()
    );
    assert_eq!(
        git(repo, &["show", &format!("{revision}:apps/report/BUILD.md")]),
        "custom instructions"
    );
    assert_eq!(
        git(repo, &["show", &format!("{revision}:.gitignore")]),
        "local/\n/dist/"
    );
    assert!(!path.join(script).exists());
    let RepositoryReceipt::Candidate { revision } = deliver(".").unwrap() else {
        panic!("missing root candidate");
    };
    assert_eq!(
        git(repo, &["show", &format!("{revision}:build.sh")]),
        "custom build"
    );
    assert!(git(repo, &["show", &format!("{revision}:BUILD.md")]).contains("./build.sh"));
    assert!(deliver("../other").is_err());
    assert!(deliver("apps").is_err());
    assert_eq!(git(repo, &["rev-parse", "main"]), base);
    assert_eq!(git(path, &["rev-parse", "HEAD"]), source);
}

#[test]
fn mainline_projection_keeps_real_tests_and_source_materials_without_advancing_any_branch() {
    let root = tempfile::tempdir().unwrap();
    let project = id();
    let repo = root
        .path()
        .join("projects")
        .join(&project)
        .join("repository");
    fs::create_dir_all(repo.join("tests")).unwrap();
    fs::create_dir_all(repo.join("evidence")).unwrap();
    git(&repo, &["init", "-b", "main"]);
    fs::write(repo.join("index.html"), "baseline").unwrap();
    fs::write(repo.join("tests/product.test.mjs"), "maintained test").unwrap();
    fs::write(repo.join("evidence/domain.json"), "product evidence data").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "baseline"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let adapter = CliGit::new(root.path()).unwrap();
    let feature = id();
    let work = adapter
        .prepare_worktree(&project, &feature, "features", &base, &id())
        .unwrap();
    let context = RepositoryContext {
        project: project.clone(),
        workspace: Workspace {
            repository: "fixture/local".into(),
            path: fs::canonicalize(&repo).unwrap().to_string_lossy().into(),
            mainline: "main".into(),
        },
        source: CodeLocation {
            owner: feature,
            branch: work.branch,
            worktree: work.path.clone(),
        },
        target: CodeLocation {
            owner: project.clone(),
            branch: "main".into(),
            worktree: fs::canonicalize(&repo).unwrap().to_string_lossy().into(),
        },
        origin: Origin::External,
    };
    let path = Path::new(&work.path);
    for dir in ["tests/.devdesk/task", "evidence/.devdesk/task"] {
        fs::create_dir_all(path.join(dir)).unwrap();
    }
    fs::write(path.join("index.html"), "implemented code").unwrap();
    fs::write(
        path.join("tests/new-product.test.mjs"),
        "new maintained regression test",
    )
    .unwrap();
    fs::write(
        path.join("tests/.devdesk/task/check.mjs"),
        "workflow independent assertions",
    )
    .unwrap();
    fs::write(
        path.join("evidence/.devdesk/task/capture.bin"),
        [0, 1, 255, 0],
    )
    .unwrap();
    let source = adapter.snapshot_worktree(&context, &base, &id()).unwrap();
    // Main changes independently, including an unrelated code file and a
    // conflicting workflow capture. Only real code conflicts should matter.
    fs::create_dir_all(repo.join("evidence/.devdesk/task")).unwrap();
    fs::write(repo.join("evidence/.devdesk/task/capture.bin"), [0, 2, 255]).unwrap();
    fs::write(repo.join("other-code.js"), "other work").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "parallel work"]);
    let target = git(&repo, &["rev-parse", "HEAD"]);
    let projection = DeliveryProjection {
        source_revision: source.clone(),
        target_revision: target.clone(),
        domain_package_path: None,
        validation_paths: vec!["tests/.devdesk".into(), "evidence/.devdesk".into()],
    };
    let op = RepositoryOperation {
        id: id(),
        project_id: project,
        action: RepositoryAction::ProjectDelivery {
            context: context.clone(),
            projection,
        },
        status: RepositoryOperationStatus::Dispatched,
        receipt: None,
        reason: String::new(),
        revision: 1,
    };
    let RepositoryReceipt::Candidate { revision } = adapter.repository_operation(&op).unwrap()
    else {
        panic!("missing candidate");
    };
    assert_eq!(
        adapter.commit_parents(&context, &revision).unwrap(),
        vec![target.clone()]
    );
    let files = git(&repo, &["ls-tree", "-r", "--name-only", &revision]);
    for file in [
        "index.html",
        "other-code.js",
        "tests/product.test.mjs",
        "tests/new-product.test.mjs",
        "evidence/domain.json",
    ] {
        assert!(files.lines().any(|p| p == file), "lost {file}");
    }
    assert!(!files.contains(".devdesk"));
    assert!(!files.contains("build.sh"));
    assert_eq!(
        git(&repo, &["show", &format!("{revision}:index.html")]),
        "implemented code"
    );
    assert_eq!(git(&repo, &["rev-parse", "main"]), target);
    assert_eq!(git(path, &["rev-parse", "HEAD"]), source);
    assert!(path.join("tests/.devdesk/task/check.mjs").is_file());
    assert!(path.join("evidence/.devdesk/task/capture.bin").is_file());
    assert!(git(path, &["status", "--porcelain"]).is_empty());
    assert!(git(&repo, &["status", "--porcelain"]).is_empty());
    assert!(git(&repo, &["for-each-ref", "refs/heads/devdesk/candidates"]).is_empty());
    assert!(
        matches!(adapter.inspect_repository_operation(&op).unwrap(), Some(RepositoryReceipt::Candidate { revision: r }) if r==revision)
    );
    assert!(
        matches!(adapter.repository_operation(&op).unwrap(), RepositoryReceipt::Candidate { revision: r } if r==revision)
    );
    let mut changed = op.clone();
    if let RepositoryAction::ProjectDelivery { projection, .. } = &mut changed.action {
        projection.validation_paths.push("tests".into());
    }
    assert!(adapter.repository_operation(&changed).is_err());
}
#[test]
fn actual_worktrees_single_parent_candidate_cas_and_recovery() {
    let root = tempfile::tempdir().unwrap();
    let project = id();
    let project_path = root.path().join("projects").join(&project);
    let repo = project_path.join("repository");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    fs::write(repo.join("base.txt"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "Fixture baseline"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let adapter = CliGit::new(root.path()).unwrap();
    let feature = id();
    let task = id();
    let feature_op = id();
    let f = adapter
        .prepare_worktree(&project, &feature, "features", &base, &feature_op)
        .unwrap();
    assert_eq!(
        adapter
            .prepare_worktree(&project, &feature, "features", &base, &feature_op)
            .unwrap()
            .path,
        f.path
    );
    let t = adapter
        .prepare_worktree(&project, &task, "tasks", &base, &id())
        .unwrap();
    let context = RepositoryContext {
        project: project.clone(),
        workspace: Workspace {
            repository: "fixture/local".into(),
            path: fs::canonicalize(&repo).unwrap().to_string_lossy().into(),
            mainline: "main".into(),
        },
        source: CodeLocation {
            owner: task,
            branch: t.branch.clone(),
            worktree: t.path.clone(),
        },
        target: CodeLocation {
            owner: feature,
            branch: f.branch.clone(),
            worktree: f.path.clone(),
        },
        origin: Origin::External,
    };
    fs::write(Path::new(&t.path).join("addition.txt"), "2+3=5\n").unwrap();
    let snap_op = id();
    let source = adapter
        .snapshot_worktree(&context, &base, &snap_op)
        .unwrap();
    assert_eq!(
        adapter
            .snapshot_worktree(&context, &base, &snap_op)
            .unwrap(),
        source
    );
    assert_ne!(source, base);
    let candidate_op = id();
    let candidate = adapter
        .candidate(&context, &source, &base, &candidate_op)
        .unwrap();
    assert_eq!(
        adapter
            .candidate(&context, &source, &base, &candidate_op)
            .unwrap(),
        candidate
    );
    assert_eq!(
        git(&repo, &["rev-list", "--parents", "-n", "1", &candidate]),
        format!("{candidate} {base}")
    );
    assert_eq!(
        adapter.commit_parents(&context, &candidate).unwrap(),
        vec![base.clone()]
    );
    assert!(adapter.commit_parents(&context, "HEAD").is_err());
    assert!(
        adapter
            .diff(&context, &base, &candidate)
            .unwrap()
            .contains("addition.txt")
    );
    // A domain Merge ID names both preparation and advancement; purpose namespaces must differ.
    let op = candidate_op.clone();
    assert_eq!(
        adapter
            .advance(&context, &base, &base, &candidate, &op)
            .unwrap(),
        candidate
    );
    assert!(Path::new(&f.path).join("addition.txt").is_file());
    assert!(git(Path::new(&f.path), &["status", "--porcelain"]).is_empty());
    assert_eq!(
        adapter
            .advance(&context, &base, &base, &candidate, &op)
            .unwrap(),
        candidate
    );
    assert!(
        matches!(adapter.reconcile_advance(&context,&op).unwrap(),AdvanceObservation::Applied{revision} if revision==candidate)
    );
    assert!(
        adapter
            .advance(&context, &base, &base, &candidate, &id())
            .is_err()
    );
    assert_eq!(
        git(&repo, &["rev-parse", &format!("refs/heads/{}", f.branch)]),
        candidate
    );
    assert_eq!(
        git(&repo, &["rev-parse", &format!("refs/heads/{}", t.branch)]),
        source
    );
    assert!(
        adapter
            .candidate(&context, &source, &candidate, &candidate_op)
            .is_err()
    );
    // A delivery patch must retain non-text changes and the complete object IDs.
    let task_path = Path::new(&context.source.worktree);
    fs::rename(
        task_path.join("addition.txt"),
        task_path.join("renamed.txt"),
    )
    .unwrap();
    fs::remove_file(task_path.join("base.txt")).unwrap();
    fs::write(task_path.join("binary.bin"), [0, 1, 2, 0, 255, 128]).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        fs::set_permissions(
            task_path.join("renamed.txt"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        symlink("renamed.txt", task_path.join("link")).unwrap();
    }
    let changed = adapter.snapshot_worktree(&context, &source, &id()).unwrap();
    let files = adapter.changed_files(&context, &source, &changed).unwrap();
    let pinned = |path: &str| files.iter().find(|f| f["path"] == path).unwrap();
    assert_eq!(pinned("base.txt")["removed"], true);
    assert_eq!(pinned("base.txt")["revision"], source);
    assert_eq!(
        pinned("renamed.txt")["object"],
        pinned("addition.txt")["object"]
    );
    assert_eq!(pinned("binary.bin")["revision"], changed);
    assert_eq!(
        pinned("binary.bin")["object"],
        git(&repo, &["rev-parse", &format!("{changed}:binary.bin")])
    );
    assert!(
        files
            .iter()
            .all(|f| f["project_id"] == context.project && f.get("content").is_none())
    );
    let patch = adapter.diff(&context, &source, &changed).unwrap();
    assert!(patch.contains("GIT binary patch"));
    assert!(patch.contains("rename from addition.txt"));
    assert!(patch.contains("deleted file mode"));
    #[cfg(unix)]
    {
        assert!(patch.contains("100755"));
        assert!(patch.contains("120000"));
    }
    assert_eq!(
        patch.trim(),
        git(
            &repo,
            &[
                "diff",
                "--binary",
                "--full-index",
                "--find-renames",
                &source,
                &changed,
                "--"
            ]
        )
    );
    assert_eq!(adapter.diff(&context, &changed, &changed).unwrap(), "");
    assert!(adapter.diff(&context, "HEAD", &changed).is_err());
}
#[test]
fn dirty_targets_and_foreign_contexts_are_rejected_without_modifying_refs() {
    let root = tempfile::tempdir().unwrap();
    let project = id();
    let repo = root
        .path()
        .join("projects")
        .join(&project)
        .join("repository");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    fs::write(repo.join("base"), "base").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "base"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let a = CliGit::new(root.path()).unwrap();
    let f = a
        .prepare_worktree(&project, &id(), "features", &base, &id())
        .unwrap();
    let t = a
        .prepare_worktree(&project, &id(), "tasks", &base, &id())
        .unwrap();
    let c = RepositoryContext {
        project,
        workspace: Workspace {
            repository: "local".into(),
            path: fs::canonicalize(&repo).unwrap().to_string_lossy().into(),
            mainline: "main".into(),
        },
        source: CodeLocation {
            owner: t.owner,
            branch: t.branch,
            worktree: t.path,
        },
        target: CodeLocation {
            owner: f.owner,
            branch: f.branch,
            worktree: f.path,
        },
        origin: Origin::External,
    };
    let candidate = a.candidate(&c, &base, &base, &id()).unwrap();
    fs::write(Path::new(&c.target.worktree).join("untracked"), "keep me").unwrap();
    assert!(a.advance(&c, &base, &base, &candidate, &id()).is_err());
    assert_eq!(
        git(
            &repo,
            &["rev-parse", &format!("refs/heads/{}", c.target.branch)]
        ),
        base
    );
    let mut wrong = c.clone();
    wrong.workspace.path = "/tmp/foreign".into();
    assert!(a.candidate(&wrong, &base, &base, &id()).is_err());
}

#[test]
fn interrupted_clone_rejects_foreign_origin_without_changing_repository() {
    let root = tempfile::tempdir().unwrap();
    let project = id();
    let repo = root
        .path()
        .join("projects")
        .join(&project)
        .join("repository");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--bare"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/foreign/repository.git",
        ],
    );
    fs::write(repo.join("preserved.txt"), "existing repository").unwrap();
    let adapter = CliGit::new(root.path()).unwrap();
    let error = adapter
        .clone_repository(&project, "owner/repository", "main", &id())
        .unwrap_err();
    assert!(error.message.contains("origin"));
    assert_eq!(
        git(&repo, &["remote", "get-url", "origin"]),
        "https://github.com/foreign/repository.git"
    );
    assert_eq!(
        fs::read_to_string(repo.join("preserved.txt")).unwrap(),
        "existing repository"
    );
    assert!(git(&repo, &["for-each-ref"]).is_empty());
}

#[test]
fn a_connection_retried_after_the_branch_was_made_asks_the_remote_again() {
    let root = tempfile::tempdir().unwrap();
    let project = id();
    let repo = root
        .path()
        .join("projects")
        .join(&project)
        .join("repository");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--bare"]);
    let remote = "https://github.com/owner/repository.git";
    git(&repo, &["remote", "add", "origin", remote]);
    // No network in a test: the request to the remote ends here, at once.
    git(&repo, &["config", "http.proxy", "http://127.0.0.1:1"]);
    let adapter = CliGit::new(root.path()).unwrap();
    let operation = RepositoryOperation {
        id: id(),
        project_id: project,
        action: RepositoryAction::Connect {
            repository: "owner/repository".into(),
            mainline: "release".into(),
            branch_namespace: None,
        },
        status: RepositoryOperationStatus::NeedsReconciliation,
        receipt: None,
        reason: String::new(),
        revision: 1,
    };
    let first = err(
        "git_command_failed",
        "仓库 owner/repository 没有分支 release",
    );
    let retried = adapter.resume_connection(&operation, &first).unwrap_err();
    assert!(retried.message.contains("GitHub"), "{}", retried.message);
}

/// Creating a copy of a large repository was once stopped by its time limit. The files made so
/// far then looked like changes, and checking the operation again could never settle it.
#[test]
fn a_working_copy_cut_off_while_it_was_made_is_finished_when_checked() {
    let root = tempfile::tempdir().unwrap();
    let project = id();
    let home = root.path().join("projects").join(&project);
    let repo = home.join("repository");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    for name in ["first.txt", "second.txt"] {
        fs::write(repo.join(name), "base\n").unwrap();
    }
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "baseline"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let adapter = CliGit::new(root.path()).unwrap();
    let owner = id();
    let operation = RepositoryOperation {
        id: id(),
        project_id: project,
        action: RepositoryAction::CreateWorktree {
            owner: owner.clone(),
            worktree_kind: WorkspaceSlotKind::Primary,
            base,
            branch: None,
        },
        status: RepositoryOperationStatus::NeedsReconciliation,
        receipt: None,
        reason: String::new(),
        revision: 1,
    };
    adapter.repository_operation(&operation).unwrap();
    let path = home.join("execution/worktrees/features").join(&owner);
    let place = path.to_str().unwrap();
    let branch = format!("devdesk/features/{owner}");
    fs::remove_file(home.join(format!(
        "execution/git-operations/repository_receipt-{}.json",
        operation.id
    )))
    .unwrap();
    git(&repo, &["worktree", "remove", "--force", place]);
    git(
        &repo,
        &["worktree", "add", "--lock", "--no-checkout", place, &branch],
    );
    fs::write(path.join("first.txt"), "ba").unwrap();

    let found = adapter.inspect_repository_operation(&operation).unwrap();
    assert!(
        found.is_some(),
        "the original request can still be finished"
    );
    assert_eq!(git(&path, &["status", "--porcelain"]), "");
    assert_eq!(
        fs::read_to_string(path.join("first.txt")).unwrap(),
        "base\n"
    );

    // A finished copy with work in it stays as it is.
    fs::write(path.join("first.txt"), "edited\n").unwrap();
    git(&repo, &["worktree", "lock", place]);
    let _ = adapter.inspect_repository_operation(&operation);
    assert_eq!(
        fs::read_to_string(path.join("first.txt")).unwrap(),
        "edited\n"
    );
}

#[test]
fn delivery_sync_preserves_dirty_worktrees_and_recovers_a_lost_checkout() {
    let root = tempfile::tempdir().unwrap();
    let project = id();
    let repo = root
        .path()
        .join("projects")
        .join(&project)
        .join("repository");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    fs::write(repo.join("base.txt"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "baseline"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let remote = root.path().join("remote.git");
    git(root.path(), &["init", "--bare", remote.to_str().unwrap()]);
    git(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    let adapter = CliGit::new(root.path()).unwrap();
    let feature = adapter
        .prepare_worktree(&project, &id(), "features", &base, &id())
        .unwrap();
    let task = adapter
        .prepare_worktree(&project, &id(), "tasks", &base, &id())
        .unwrap();
    let context = RepositoryContext {
        project: project.clone(),
        workspace: Workspace {
            repository: "fixture/local".into(),
            path: fs::canonicalize(&repo).unwrap().to_string_lossy().into(),
            mainline: "main".into(),
        },
        source: CodeLocation {
            owner: task.owner.clone(),
            branch: task.branch,
            worktree: task.path.clone(),
        },
        target: CodeLocation {
            owner: feature.owner.clone(),
            branch: feature.branch.clone(),
            worktree: feature.path.clone(),
        },
        origin: Origin::External,
    };
    fs::write(
        Path::new(&task.path).join("addition.txt"),
        "verified source\n",
    )
    .unwrap();
    let source = adapter.snapshot_worktree(&context, &base, &id()).unwrap();
    let candidate = adapter.candidate(&context, &source, &base, &id()).unwrap();
    git(
        &repo,
        &[
            "push",
            "origin",
            &format!("{candidate}:refs/heads/accepted"),
        ],
    );
    let target = Path::new(&feature.path);
    fs::write(target.join("local.txt"), "keep this edit\n").unwrap();
    assert!(
        !adapter
            .delivery_sync_ready(&context, &base, &candidate)
            .unwrap()
    );
    let original = id();
    assert!(
        adapter
            .sync_delivery(&context, &base, &candidate, &original, false)
            .is_err()
    );
    assert_eq!(
        fs::read_to_string(target.join("local.txt")).unwrap(),
        "keep this edit\n"
    );
    assert_eq!(git(target, &["rev-parse", "HEAD"]), base);
    fs::remove_file(target.join("local.txt")).unwrap();
    // Simulate the physical crash boundary after ref CAS, before checkout.
    git(
        &repo,
        &[
            "update-ref",
            &format!("refs/heads/{}", feature.branch),
            &candidate,
            &base,
        ],
    );
    let observed = adapter
        .sync_delivery(&context, &base, &candidate, &original, true)
        .unwrap()
        .unwrap();
    assert_eq!(observed["checkout_required"], true);
    assert!(!target.join("addition.txt").exists());
    assert!(
        adapter
            .delivery_sync_ready(&context, &base, &candidate)
            .unwrap()
    );
    let recovered = adapter
        .sync_delivery(&context, &base, &candidate, &id(), false)
        .unwrap()
        .unwrap();
    assert_eq!(recovered["synchronized"], true);
    assert_eq!(
        fs::read_to_string(target.join("addition.txt")).unwrap(),
        "verified source\n"
    );
    assert_eq!(
        adapter
            .sync_delivery(&context, &base, &candidate, &original, true)
            .unwrap()
            .unwrap()["synchronized"],
        true
    );
    assert_eq!(git(Path::new(&task.path), &["rev-parse", "HEAD"]), source);
    assert!(git(target, &["status", "--porcelain"]).is_empty());
    fs::write(target.join("unknown.txt"), "unrelated successor\n").unwrap();
    git(target, &["add", "."]);
    git(target, &["commit", "-m", "unknown successor"]);
    assert!(
        adapter
            .delivery_sync_ready(&context, &base, &candidate)
            .is_err()
    );
    assert!(target.join("unknown.txt").exists());
}

#[test]
fn pr_test_merge_is_fetched_and_pinned_locally_without_remote_candidate_branches() {
    let root = tempfile::tempdir().unwrap();
    let project = id();
    let feature = id();
    let repo = root
        .path()
        .join("projects")
        .join(&project)
        .join("repository");
    let remote = root.path().join("remote.git");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&remote).unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&remote, &["init", "--bare"]);
    fs::write(repo.join("base.txt"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "base"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    git(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    let adapter = CliGit::new(root.path()).unwrap();
    let work = adapter
        .prepare_worktree(&project, &feature, "features", &base, &id())
        .unwrap();
    let path = Path::new(&work.path);
    fs::write(path.join("feature.txt"), "feature\n").unwrap();
    git(path, &["add", "."]);
    git(path, &["commit", "-m", "feature"]);
    let source = git(path, &["rev-parse", "HEAD"]);
    let tree = git(path, &["rev-parse", "HEAD^{tree}"]);
    git(&repo, &["push", "origin", "main", &work.branch]);
    // GitHub owns refs/pull/.../merge. Simulate that server-side object only.
    let merge = git(
        &remote,
        &[
            "commit-tree",
            &tree,
            "-p",
            &base,
            "-p",
            &source,
            "-m",
            "GitHub test merge",
        ],
    );
    git(&remote, &["update-ref", "refs/pull/7/merge", &merge]);
    let (_daemon, port) = git_daemon::serve(root.path());
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "origin",
            &format!("git://127.0.0.1:{port}/remote.git"),
        ],
    );
    let context = RepositoryContext {
        project: project.clone(),
        workspace: Workspace {
            repository: "fixture/local".into(),
            path: fs::canonicalize(&repo).unwrap().to_string_lossy().into(),
            mainline: "main".into(),
        },
        source: CodeLocation {
            owner: feature,
            branch: work.branch.clone(),
            worktree: work.path.clone(),
        },
        target: CodeLocation {
            owner: project,
            branch: "main".into(),
            worktree: fs::canonicalize(&repo).unwrap().to_string_lossy().into(),
        },
        origin: Origin::External,
    };
    for _ in 0..2 {
        adapter.fetch_delivery_commit(&context, &merge).unwrap();
    }
    assert_eq!(
        git(
            &repo,
            &["rev-parse", &format!("refs/devdesk/pr-candidates/{merge}")]
        ),
        merge
    );
    assert_eq!(
        adapter.commit_parents(&context, &merge).unwrap(),
        vec![base.clone(), source.clone()]
    );
    assert_eq!(adapter.commit_tree(&context, &merge).unwrap(), tree);
    assert_eq!(git(&repo, &["rev-parse", "main"]), base);
    assert_eq!(git(&repo, &["rev-parse", &work.branch]), source);
    let refs = git(
        &remote,
        &["for-each-ref", "--format=%(refname)", "refs/heads/"],
    );
    assert!(!refs.contains("devdesk/candidates/"));
    let operation = RepositoryOperation {
        id: id(),
        project_id: context.project.clone(),
        action: RepositoryAction::PublishRef {
            merge: id(),
            context: context.clone(),
            branch: format!("devdesk/candidates/{}", id()),
            revision: merge,
            expected: None,
            stage: PublishStage::DeliveryCandidate,
        },
        status: RepositoryOperationStatus::Prepared,
        receipt: None,
        reason: String::new(),
        revision: 1,
    };
    assert_eq!(
        adapter
            .repository_operation(&operation)
            .unwrap_err()
            .execution_failure
            .unwrap()
            .effect,
        ExecutionFailureEffect::NotApplied
    );
    assert_eq!(
        git(
            &remote,
            &["for-each-ref", "--format=%(refname)", "refs/heads/"]
        ),
        refs
    );
}
