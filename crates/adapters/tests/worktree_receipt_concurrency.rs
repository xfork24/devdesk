//! Deterministic control-plane changes during repository effects.
use devdesk_adapters::{FileArtifacts, SqliteStore};
use devdesk_core::{concurrency::*, *};
use devdesk_domain::*;
use devdesk_engineering::*;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
struct RacingGit {
    store: Arc<SqliteStore>,
    kind: &'static str,
    complete: bool,
    calls: AtomicUsize,
}
impl devdesk_engineering::ports::Git for RacingGit {
    fn repository_operation(&self, op: &RepositoryOperation) -> Result<RepositoryReceipt> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let RepositoryAction::CreateWorktree {
            owner,
            worktree_kind,
            base,
            ..
        } = &op.action
        else {
            panic!("unexpected operation")
        };
        let entity_key = domain_entity_key(&op.project_id, owner);
        let key = ResourceKey::new("governance", &entity_key);
        let row = self
            .store
            .read_resources(std::slice::from_ref(&key))?
            .remove(0);
        let mut value = row.value.unwrap();
        value["revision"] = json!(row.revision + 1);
        let mut reads = vec![ResourceVersion {
            resource: key.clone(),
            revision: row.revision,
        }];
        let mut changes = vec![ResourceChange {
            resource: key,
            value,
        }];
        if self.complete {
            let wt_key =
                devdesk_engineering::workspace_key(&op.project_id, &format!("competing-{owner}"));
            let wt_row = self
                .store
                .read_resources(std::slice::from_ref(&wt_key))?
                .remove(0);
            reads.push(ResourceVersion {
                resource: wt_key.clone(),
                revision: wt_row.revision,
            });
            changes.push(devdesk_engineering::workspace_change(
                &RepositoryWorktree {
                    id: format!("competing-{owner}"),
                    owner_id: owner.clone(),
                    project_id: op.project_id.clone(),
                    kind: *worktree_kind,
                    branch: format!("fixture/competing/{owner}"),
                    path: format!(
                        "{}/execution/worktrees/competing/{owner}",
                        self.store.root()
                    ),
                    base: base.clone(),
                    operation_id: op.id.clone(),
                },
                wt_row.revision + 1,
            ));
        }
        self.store.commit_changes(&PreparedChangeSet {
            command_id: "during-git".into(),
            fingerprint: configuration_hash(&changes),
            read_set: ReadSet::new(reads)?,
            changes,
            result: Value::Null,
            time: 2,
        })?;
        Ok(RepositoryReceipt::WorkspaceSlot {
            worktree: RepositoryWorktree {
                id: owner.clone(),
                owner_id: owner.clone(),
                project_id: op.project_id.clone(),
                kind: *worktree_kind,
                branch: format!("fixture/{owner}"),
                path: format!(
                    "{}/execution/worktrees/{}/{owner}",
                    self.store.root(),
                    if self.kind == "task" {
                        "tasks"
                    } else {
                        "features"
                    }
                ),
                base: base.clone(),
                operation_id: op.id.clone(),
            },
        })
    }
    fn candidate(&self, _: &RepositoryContext, _: &str, _: &str, _: &str) -> Result<String> {
        unreachable!()
    }
    fn advance(&self, _: &RepositoryContext, _: &str, _: &str, _: &str, _: &str) -> Result<String> {
        unreachable!()
    }
}
/// A project with one Feature on the given adapters.
fn feature_engine(
    store: &Arc<SqliteStore>,
    adapters: devdesk_core::ports::ExecutionAdapters,
    project: &str,
) -> Engine {
    let e = Engine::new(
        store.clone(),
        Arc::new(FileArtifacts::new(store.root().into())),
        adapters,
    );
    e.bootstrap().unwrap();
    e.execute(
        "project.create",
        Command {
            command_id: "project".into(),
            target: None,
            expected_revision: None,
            payload: json!({"title":"Worktree race"}),
        },
    )
    .unwrap();
    e.write_domain_entity(
        "fixture",
        &Default::default(),
        &Command {
            command_id: "seed-feature".into(),
            target: Some("feature".into()),
            expected_revision: Some(0),
            payload: json!({
                "type_ref": "software-development.feature:1",
                "data": {"title": "Feature"},
                "relations": {},
            }),
        },
        &InvocationContext::human(Some(project.into())),
    )
    .unwrap();
    e
}
fn seed_creation(store: &SqliteStore, project: &str, owner: &str, slot: WorkspaceSlotKind) {
    store
        .seed_fixture_state(None, &mut |s| {
            push_extension_row(
                s,
                "operation",
                &RepositoryOperation {
                    id: "create-worktree".into(),
                    project_id: project.into(),
                    action: RepositoryAction::CreateWorktree {
                        owner: owner.into(),
                        worktree_kind: slot,
                        base: "a".repeat(40),
                        branch: None,
                    },
                    status: RepositoryOperationStatus::Prepared,
                    receipt: None,
                    reason: String::new(),
                    revision: 1,
                },
            )?;
            Ok(Value::Null)
        })
        .unwrap();
}
fn race(kind: &'static str, complete: bool) {
    let dir = tempfile::tempdir().unwrap();
    let project = "58ef74cd-ec28-46cf-ae7d-277d65d272c7";
    let store = Arc::new(SqliteStore::open_project(dir.path(), project).unwrap());
    let git = Arc::new(RacingGit {
        store: store.clone(),
        kind,
        complete,
        calls: AtomicUsize::new(0),
    });
    let mut adapters = runtime::adapters();
    devdesk_engineering::set_adapter_git(&mut adapters, git.clone());
    let e = feature_engine(&store, adapters, project);
    if kind == "task" {
        e.write_domain_entity(
            "fixture",
            &Default::default(),
            &Command {
                command_id: "seed-task".into(),
                target: Some("task".into()),
                expected_revision: Some(0),
                payload: json!({
                    "type_ref": "software-development.task:1",
                    "data": {"title": "Task"},
                    "relations": {},
                }),
            },
            &InvocationContext::human(Some(project.into())),
        )
        .unwrap();
    }
    let slot = if kind == "task" {
        WorkspaceSlotKind::Child
    } else {
        WorkspaceSlotKind::Primary
    };
    seed_creation(&store, project, kind, slot);
    for _ in 0..3 {
        e.tick_extension_resources().unwrap();
    }
    let s = store.snapshot().unwrap();
    let ops = state_operations(&s).unwrap();
    let worktrees = state_worktrees(&s).unwrap();
    let op = ops.iter().find(|o| o.id == "create-worktree").unwrap();
    assert_eq!(
        git.calls.load(Ordering::SeqCst),
        1,
        "never repeat a granted physical operation"
    );
    if complete {
        assert_eq!(op.status, RepositoryOperationStatus::NeedsReconciliation);
        assert_eq!(worktrees.len(), 1);
        assert_eq!(worktrees[0].id, format!("competing-{kind}"));
    } else {
        assert_eq!(
            op.status,
            RepositoryOperationStatus::Completed,
            "{}",
            op.reason
        );
        assert_eq!(worktrees.len(), 1);
        assert_eq!(worktrees[0].owner_id, kind);
    }
}
#[test]
fn feature_progress_during_git_does_not_strand_the_worktree_receipt() {
    race("feature", false);
}
#[test]
fn task_progress_during_git_preserves_status_and_admits_the_original_receipt() {
    race("task", false);
}
#[test]
fn completed_owner_revokes_receipt_admission_without_repeating_git() {
    race("feature", true);
    race("task", true);
}

/// Making a working copy stops halfway. Looking it up finishes it, or does not.
struct InterruptedGit {
    settles: bool,
    root: String,
    looked: AtomicUsize,
}
impl devdesk_engineering::ports::Git for InterruptedGit {
    fn repository_operation(&self, _: &RepositoryOperation) -> Result<RepositoryReceipt> {
        Err(err("needs_reconciliation", "Git worktree：调用超时"))
    }
    fn inspect_repository_operation(
        &self,
        op: &RepositoryOperation,
    ) -> Result<Option<RepositoryReceipt>> {
        self.looked.fetch_add(1, Ordering::SeqCst);
        let RepositoryAction::CreateWorktree { owner, base, .. } = &op.action else {
            panic!("unexpected operation")
        };
        Ok(self.settles.then(|| RepositoryReceipt::WorkspaceSlot {
            worktree: RepositoryWorktree {
                id: owner.clone(),
                owner_id: owner.clone(),
                project_id: op.project_id.clone(),
                kind: WorkspaceSlotKind::Primary,
                branch: format!("fixture/{owner}"),
                path: format!("{}/execution/worktrees/features/{owner}", self.root),
                base: base.clone(),
                operation_id: op.id.clone(),
            },
        }))
    }
    fn candidate(&self, _: &RepositoryContext, _: &str, _: &str, _: &str) -> Result<String> {
        unreachable!()
    }
    fn advance(&self, _: &RepositoryContext, _: &str, _: &str, _: &str, _: &str) -> Result<String> {
        unreachable!()
    }
}
#[test]
fn an_interrupted_working_copy_is_looked_up_once_before_a_person_is_asked() {
    for settles in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let project = "58ef74cd-ec28-46cf-ae7d-277d65d272c7";
        let store = Arc::new(SqliteStore::open_project(dir.path(), project).unwrap());
        let git = Arc::new(InterruptedGit {
            settles,
            root: store.root().to_string(),
            looked: AtomicUsize::new(0),
        });
        let mut adapters = runtime::adapters();
        devdesk_engineering::set_adapter_git(&mut adapters, git.clone());
        let e = feature_engine(&store, adapters, project);
        seed_creation(&store, project, "feature", WorkspaceSlotKind::Primary);
        for _ in 0..4 {
            e.tick_extension_resources().unwrap();
        }
        let ops = state_operations(&store.snapshot().unwrap()).unwrap();
        let op = ops.iter().find(|o| o.id == "create-worktree").unwrap();
        assert_eq!(git.looked.load(Ordering::SeqCst), 1);
        if settles {
            assert_eq!(
                op.status,
                RepositoryOperationStatus::Completed,
                "{}",
                op.reason
            );
        } else {
            assert_eq!(op.status, RepositoryOperationStatus::NeedsReconciliation);
            assert!(op.reason.contains("原物理操作仍未确认"), "{}", op.reason);
        }
    }
}

struct ConnectGit {
    store: Arc<SqliteStore>,
    during: Value,
    calls: AtomicUsize,
}

impl devdesk_engineering::ports::Git for ConnectGit {
    fn repository_operation(&self, op: &RepositoryOperation) -> Result<RepositoryReceipt> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        edit_project(self.store.as_ref(), self.during.clone());
        Ok(connect_receipt(op, &self.store.root()))
    }
    fn inspect_repository_operation(
        &self,
        _: &RepositoryOperation,
    ) -> Result<Option<RepositoryReceipt>> {
        panic!("the saved successful observation must be used");
    }
    fn candidate(&self, _: &RepositoryContext, _: &str, _: &str, _: &str) -> Result<String> {
        unreachable!()
    }
    fn advance(&self, _: &RepositoryContext, _: &str, _: &str, _: &str, _: &str) -> Result<String> {
        unreachable!()
    }
}

fn edit_project(store: &SqliteStore, payload: Value) {
    let mut project = store.project_metadata().unwrap();
    let key = ResourceKey::new("project", &project.id);
    let current = store
        .read_resources(std::slice::from_ref(&key))
        .unwrap()
        .remove(0);
    if let Some(title) = payload.get("title").and_then(Value::as_str) {
        project.title = title.to_owned();
    }
    if let Some(concurrency) = payload.get("concurrency").and_then(Value::as_u64) {
        project.concurrency = concurrency as u32;
    }
    if let Some(definition) = payload.get("workspace_definition") {
        let parsed: Workspace = serde_json::from_value(definition.clone()).unwrap();
        project.workspace = parsed.path.clone();
        project.workspace_definition = Some(parsed);
    }
    project.revision += 1;
    let command_id = id();
    store
        .commit_changes(&PreparedChangeSet {
            command_id: command_id.clone(),
            fingerprint: configuration_hash(&("test-project-edit", &command_id, &payload)),
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: key.clone(),
                revision: current.revision,
            }])
            .unwrap(),
            changes: vec![ResourceChange {
                resource: key,
                value: json!(project),
            }],
            result: json!({"id": project.id}),
            time: 1,
        })
        .unwrap();
}

fn connect_receipt(op: &RepositoryOperation, root: &str) -> RepositoryReceipt {
    let RepositoryAction::Connect {
        repository,
        mainline,
        ..
    } = &op.action
    else {
        panic!("expected repository connect")
    };
    let project = &op.project_id;
    let head = "b".repeat(40);
    RepositoryReceipt::Connected {
        export: ExportReport {
            project_id: project.clone(),
            revision: head.clone(),
            scope: vec![],
            budget_digest: "b".repeat(64),
            manifest_digest: "c".repeat(64),
            files: 1,
            total_bytes: 1,
            largest_file_bytes: 1,
            available_bytes: 1000,
            estimated_ms: 1,
        },
        policy: GitHubRepositoryPolicy {
            repository: repository.clone(),
            repository_id: "fixture".into(),
            branch: mainline.clone(),
            head: Some(head.clone()),
            viewer_permission: "ADMIN".into(),
            compatible: true,
            blocked_reasons: vec![],
            active_branch_rulesets: vec![],
            classic_protection_count: 0,
            observed_at: 1,
        },
        workspace: Workspace {
            repository: repository.clone(),
            mainline: mainline.clone(),
            path: format!("{root}/repository"),
        },
        head: head.clone(),
        worktree: RepositoryWorktree {
            id: project.clone(),
            project_id: project.clone(),
            owner_id: project.clone(),
            kind: WorkspaceSlotKind::Mainline,
            branch: mainline.clone(),
            path: format!("{root}/execution/worktrees/mainlines/{project}"),
            base: head,
            operation_id: op.id.clone(),
        },
    }
}

fn prepared_connection(root: &std::path::Path, during: Value) -> (Engine, Arc<ConnectGit>) {
    let project = id();
    let store = Arc::new(SqliteStore::open_project(root, &project).unwrap());
    let git = Arc::new(ConnectGit {
        store: store.clone(),
        during,
        calls: AtomicUsize::new(0),
    });
    let mut adapters = runtime::adapters();
    devdesk_engineering::set_adapter_git(&mut adapters, git.clone());
    let engine = Engine::new(
        store.clone(),
        Arc::new(FileArtifacts::new(store.root().into())),
        adapters,
    );
    engine.bootstrap().unwrap();
    engine.execute("project.create", Command {
        command_id: "connect-project".into(),
        target: None,
        expected_revision: None,
        payload: json!({"title":"Original project","repository":"fixture/repo","mainline":"main"}),
    }).unwrap();
    engine
        .execute(
            "repository.connect",
            Command {
                command_id: "connect-operation".into(),
                target: Some(project),
                expected_revision: Some(1),
                payload: json!({"repository":"fixture/repo","mainline":"main"}),
            },
        )
        .unwrap();
    (engine, git)
}

#[test]
fn repository_connect_keeps_metadata_edits_before_and_during_git() {
    let root = tempfile::tempdir().unwrap();
    let (engine, git) = prepared_connection(root.path(), json!({"concurrency":7}));
    edit_project(
        git.store.as_ref(),
        json!({"title":"Name changed before dispatch"}),
    );
    engine.tick_extension_resources().unwrap();
    engine.tick_extension_resources().unwrap();
    let state = engine.store.snapshot().unwrap();
    let project = &state.projects[0];
    assert_eq!(project.title, "Name changed before dispatch");
    assert_eq!(project.concurrency, 7);
    assert_eq!(project.revision, 4);
    let ops = state_operations(&state).unwrap();
    let heads = state_heads(&state).unwrap();
    let worktrees = state_worktrees(&state).unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].status, RepositoryOperationStatus::Completed);
    assert_eq!(heads[0].revision, "b".repeat(40));
    assert_eq!(worktrees.len(), 1);
    assert_eq!(git.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn repository_connect_cannot_overwrite_a_target_changed_during_git() {
    let root = tempfile::tempdir().unwrap();
    let (engine, git) = prepared_connection(
        root.path(),
        json!({
            "workspace_definition":{"repository":"fixture/another","mainline":"main","path":""}
        }),
    );
    engine.tick_extension_resources().unwrap();
    let state = engine.store.snapshot().unwrap();
    assert_eq!(
        state.projects[0]
            .workspace_definition
            .as_ref()
            .unwrap()
            .repository,
        "fixture/another"
    );
    let ops = state_operations(&state).unwrap();
    assert_eq!(
        ops[0].status,
        RepositoryOperationStatus::NeedsReconciliation
    );
    assert!(ops[0].reason.contains("repository_target_changed"));
    assert!(state_heads(&state).unwrap().is_empty());
    assert!(state_worktrees(&state).unwrap().is_empty());
    assert!(
        state
            .governance
            .iter()
            .any(|record| record.id.starts_with("repository-observation:"))
    );
    assert_eq!(git.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn legacy_repository_connect_conflict_recovers_from_its_saved_observation() {
    let root = tempfile::tempdir().unwrap();
    let (engine, git) = prepared_connection(root.path(), Value::Null);
    edit_project(
        git.store.as_ref(),
        json!({"title":"Saved after the original authorization"}),
    );
    engine.store.seed_fixture_state(None, &mut |state| {
        let mut ops = state_operations(state)?;
        let op = &mut ops[0];
        let mut dispatched = op.clone();
        dispatched.status = RepositoryOperationStatus::Dispatched;
        dispatched.revision = 2;
        op.status = RepositoryOperationStatus::NeedsReconciliation;
        op.reason = "原物理观察已保留，原业务接纳版本冲突".into();
        op.revision = 3;
        let op_id = op.id.clone();
        let op_project_id = op.project_id.clone();
        set_extension_rows(state, "operation", &ops)?;
        let authority = state.governance.iter()
            .find(|record| record.r#type == "repository_authorization").unwrap().clone();
        let basis: ReadSet = serde_json::from_value(authority.data["basis"].clone()).unwrap();
        let basis = basis.merge([
            ResourceVersion { resource: ResourceKey::new("governance", &authority.id), revision: 1 },
            ResourceVersion { resource: devdesk_engineering::revision_key(&op_project_id, &format!("main:{op_project_id}")), revision: 0 },
            ResourceVersion { resource: devdesk_engineering::workspace_key(&op_project_id, &op_project_id), revision: 0 },
        ])?;
        let effect_id = format!("repository-effect:{op_id}");
        let original_version = ResourceVersion {
            resource: devdesk_engineering::operation_key(&op_project_id, &op_id), revision: 2,
        };
        let fact = |id: String, kind: &str, data: Value| ConfigurationRecord {
            id, r#type: kind.into(), content_hash: content_digest(&authority.refs, &data),
            data, ..authority.clone()
        };
        state.governance.push(fact(effect_id.clone(), "repository_effect_intent", json!({
            "operation":dispatched,"operation_version":original_version,"basis":basis,"issuer":"kernel_repository"
        })));
        state.governance.push(fact(format!("repository-observation:{op_id}"), "repository_effect_observation", json!({
            "effect_id":effect_id,"operation_version":original_version,
            "result":{"Ok":connect_receipt(&dispatched, &git.store.root())},"issuer":"external_git"
        })));
        Ok(Value::Null)
    }).unwrap();
    assert!(engine.store.has_pending_work().unwrap());
    engine.tick_extension_resources().unwrap();
    let state = engine.store.snapshot().unwrap();
    assert_eq!(
        state.projects[0].title,
        "Saved after the original authorization"
    );
    assert_eq!(
        state_operations(&state).unwrap()[0].status,
        RepositoryOperationStatus::Completed
    );
    assert_eq!(state_worktrees(&state).unwrap().len(), 1);
    assert_eq!(git.calls.load(Ordering::SeqCst), 0);
}
