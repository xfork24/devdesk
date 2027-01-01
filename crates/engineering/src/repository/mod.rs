//! Repository registrations and managed worktrees are engineering objects, not runtime installations.
mod prepared;
mod provisioning;
use crate::testing::{TestInterface, test_relative_path};
use devdesk_domain::{
    Id, Origin, ProjectState, Result, Scope, Workspace, domain_entity_key, err, require,
};
pub(crate) use prepared::awaited_workspace;
pub use prepared::{
    PreparedRepository, bind_prepared_repository, check_prepared_repository, delivery_connection,
    prepared_repository,
};
pub use provisioning::{RepositoryMode, RepositoryRequest, frozen_source};
use serde::{Deserialize, Serialize};

/// Resource estimate for the exact Git tree the project will dispatch.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportReport {
    pub project_id: Id,
    pub revision: String,
    pub scope: Vec<String>,
    pub budget_digest: String,
    pub manifest_digest: String,
    pub files: usize,
    pub total_bytes: u64,
    pub largest_file_bytes: u64,
    pub available_bytes: u64,
    pub estimated_ms: u64,
}

impl ExportReport {
    pub fn matches_tree(&self, project: &str, revision: &str) -> bool {
        self.project_id == project
            && self.revision == revision
            && self.scope.is_empty()
            && [&self.budget_digest, &self.manifest_digest]
                .into_iter()
                .all(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
            && self.largest_file_bytes <= self.total_bytes
            && self.total_bytes <= self.available_bytes
            && (self.files > 0 || self.total_bytes == 0)
    }
}

pub const REPOSITORY_DELIVERY_EVIDENCE: &str = "git.delivery";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHead {
    pub id: Id,
    pub project_id: Id,
    pub revision: String,
}

/// Supplier proof distinguishes an unknown outcome from a confirmed absence of side effects.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum AdvanceObservation {
    Unknown,
    Applied { revision: String },
    NotApplied { actual_target: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeLocation {
    pub owner: Id,
    pub branch: String,
    pub worktree: String,
}

/// Immutable routing information: an adapter must not infer a global repository.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepositoryContext {
    pub project: Id,
    pub workspace: Workspace,
    pub source: CodeLocation,
    pub target: CodeLocation,
    pub origin: Origin,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenCode {
    pub context: RepositoryContext,
    pub revision: String,
}

fn decode_rows<T: serde::de::DeserializeOwned>(
    state: &ProjectState,
    table: &str,
    resource_type: Option<&str>,
) -> Result<Vec<T>> {
    use crate::repository_ledger::{STORAGE_EXTENSION, decode};
    state
        .extension_table(table)
        .iter()
        .filter(|row| {
            row["extension_id"] == STORAGE_EXTENSION
                && resource_type.is_none_or(|kind| row["resource_type"] == kind)
        })
        .map(|row| {
            decode(if resource_type.is_some() {
                row["data"].clone()
            } else {
                row.clone()
            })
        })
        .collect()
}

pub fn state_heads(state: &ProjectState) -> Result<Vec<GitHead>> {
    decode_rows(state, "extension_resources", Some("revision"))
}

pub fn state_worktrees(state: &ProjectState) -> Result<Vec<RepositoryWorktree>> {
    decode_rows(state, "extension_resources", Some("workspace"))
}

pub fn state_operations(state: &ProjectState) -> Result<Vec<RepositoryOperation>> {
    decode_rows(state, "extension_operations", None)
}

pub fn push_extension_row<T: Serialize>(
    state: &mut ProjectState,
    kind: &str,
    row: &T,
) -> Result<()> {
    use crate::repository_ledger::{decode, operation_value, revision_change, workspace_change};
    let value = serde_json::to_value(row).map_err(|e| err("serialization", e.to_string()))?;
    let (table, value) = match kind {
        "operation" => ("extension_operations", operation_value(&decode(value)?)),
        "workspace" => (
            "extension_resources",
            workspace_change(&decode(value)?, 1).value,
        ),
        "revision" => (
            "extension_resources",
            revision_change(&decode(value)?, 1).value,
        ),
        _ => return Err(err("invalid_params", "未知工程账本事实")),
    };
    state.extension_table_mut(table).push(value);
    Ok(())
}

pub fn set_extension_rows<T: Serialize>(
    state: &mut ProjectState,
    kind: &str,
    rows: &[T],
) -> Result<()> {
    use crate::repository_ledger::STORAGE_EXTENSION;
    let table = if kind == "operation" {
        "extension_operations"
    } else {
        "extension_resources"
    };
    state.extension_table_mut(table).retain(|row| {
        row["extension_id"] != STORAGE_EXTENSION
            || (kind != "operation" && row["resource_type"] != kind)
    });
    for row in rows {
        push_extension_row(state, kind, row)?;
    }
    Ok(())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceSlotKind {
    Mainline,
    Primary,
    Child,
    Candidate,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RepositoryAction {
    Checkpoint {
        context: RepositoryContext,
        expected: String,
        allowed_paths: Vec<String>,
        protected_paths: Vec<String>,
        interfaces: Vec<TestInterface>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conflict_resolution: Option<DeliveryConflictResolution>,
    },
    RefreshMainline {
        context: RepositoryContext,
        expected: String,
        revision: String,
    },
    Candidate {
        merge: Id,
        context: RepositoryContext,
        source: String,
        target: String,
        session: Id,
    },
    ProjectDelivery {
        context: RepositoryContext,
        projection: DeliveryProjection,
    },
    PublishRef {
        merge: Id,
        context: RepositoryContext,
        branch: String,
        revision: String,
        expected: Option<String>,
        stage: PublishStage,
    },
    PublishChange {
        merge: Id,
        request: ChangeRequestParams,
        observe_only: bool,
    },
    Snapshot {
        run: Id,
        context: RepositoryContext,
        expected: String,
        allowed_paths: Vec<String>,
        #[serde(default)]
        protected_paths: Vec<String>,
    },
    Connect {
        repository: String,
        mainline: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch_namespace: Option<String>,
    },
    CreateWorktree {
        owner: Id,
        worktree_kind: WorkspaceSlotKind,
        base: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DeliveryConflictResolution {
    pub source_revision: String,
    pub target_revision: String,
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rebase: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryRebaseInput {
    pub source_revision: String,
    pub target_revision: String,
    pub common_ancestor: String,
}
/// Workflow-owned validation files, distinct from maintained project tests.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DeliveryProjection {
    pub source_revision: String,
    pub target_revision: String,
    pub validation_paths: Vec<String>,
    /// Frozen from a received SDK package delegation, never from PR arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_package_path: Option<String>,
}
/// What became of the files one merged child changed, in a delivery candidate.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreservedChanges {
    /// Files the candidate has exactly as the child left them.
    pub identical: usize,
    /// Files the target also changed. The candidate has the change of both.
    pub merged_with_target: Vec<String>,
    /// Files a later change of the same feature touched elsewhere. The change is still there.
    pub changed_later: Vec<String>,
    /// Files where something else was written at the same place. Only reading them tells.
    pub rewritten: Vec<String>,
    /// Files the change is missing from.
    pub differing: Vec<String>,
}
impl PreservedChanges {
    /// Nothing when a file was rewritten: Git cannot say whether its change was kept.
    pub fn matches(&self) -> Option<bool> {
        if !self.differing.is_empty() {
            return Some(false);
        }
        self.rewritten.is_empty().then_some(true)
    }
}
impl DeliveryProjection {
    pub fn validate(&self) -> Result<()> {
        if let Some(path) = &self.domain_package_path {
            require(
                path == "."
                    || (path.len() <= 1024
                        && !path.contains(['\\', ':', '*'])
                        && !path.chars().any(char::is_control)
                        && path.split('/').all(|part| {
                            !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case(".git")
                        })),
                "领域包源码位置必须是仓库内相对目录",
            )?;
        }
        require(
            [&self.source_revision, &self.target_revision]
                .iter()
                .all(|sha| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
                && self.validation_paths.iter().all(|path| {
                    test_relative_path(path) && !path.starts_with('.') && !path.contains(':')
                }),
            "交付投影需要固定源、目标及明确的流程验证材料路径",
        )
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHubRepositoryPolicy {
    pub repository: String,
    pub repository_id: String,
    pub branch: String,
    pub head: Option<String>,
    pub viewer_permission: String,
    pub compatible: bool,
    pub blocked_reasons: Vec<String>,
    pub active_branch_rulesets: Vec<String>,
    pub classic_protection_count: u64,
    pub observed_at: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
// Receipt records are persisted and reported, not matched on hot paths; the
// size spread between variants is not worth boxing every construction site.
#[allow(clippy::large_enum_variant)]
pub enum RepositoryReceipt {
    MainlineRefreshed {
        previous: String,
        revision: String,
    },
    Candidate {
        revision: String,
    },
    PublishedRef {
        revision: String,
        branch: String,
    },
    ChangePublished {
        pull_request: ChangeRequestReceipt,
    },
    Snapshot {
        revision: String,
    },
    Connected {
        export: ExportReport,
        policy: GitHubRepositoryPolicy,
        workspace: Workspace,
        head: String,
        worktree: RepositoryWorktree,
    },
    WorkspaceSlot {
        worktree: RepositoryWorktree,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepositoryWorktree {
    pub id: Id,
    pub project_id: Id,
    pub owner_id: Id,
    pub kind: WorkspaceSlotKind,
    pub branch: String,
    pub path: String,
    pub base: String,
    pub operation_id: Id,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryOperationStatus {
    Prepared,
    Dispatched,
    Observed,
    Completed,
    NeedsReconciliation,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepositoryOperation {
    pub id: Id,
    pub project_id: Id,
    pub action: RepositoryAction,
    pub status: RepositoryOperationStatus,
    pub receipt: Option<RepositoryReceipt>,
    pub reason: String,
    pub revision: u64,
}
pub fn validate_repositories(before: &ProjectState, after: &ProjectState) -> Result<()> {
    let before_ops = state_operations(before)?;
    let after_ops = state_operations(after)?;
    let before_worktrees = state_worktrees(before)?;
    let after_worktrees = state_worktrees(after)?;

    for op in &after_ops {
        require(
            after.projects.iter().any(|p| p.id == op.project_id),
            "仓库操作跨项目",
        )?;
        require(
            op.status != RepositoryOperationStatus::Completed || op.receipt.is_some(),
            "仓库操作完成必须有实际回执",
        )?;
        if let Some(old) = before_ops.iter().find(|v| v.id == op.id) {
            require(
                old.project_id == op.project_id
                    && serde_json::to_value(&old.action).unwrap()
                        == serde_json::to_value(&op.action).unwrap(),
                "仓库操作意图不可替换",
            )?;
            require(
                old.status != RepositoryOperationStatus::Completed
                    || serde_json::to_value(old).unwrap() == serde_json::to_value(op).unwrap(),
                "仓库操作回执不可覆盖",
            )?;
        }
    }
    let mut owners = std::collections::HashSet::new();
    let mut paths = std::collections::HashSet::new();
    for work in &after_worktrees {
        require(
            owners.insert((&work.project_id, &work.owner_id)) && paths.insert(&work.path),
            "worktree 归属或路径重复",
        )?;
        let valid = match work.kind {
            WorkspaceSlotKind::Mainline => work.owner_id == work.project_id,
            WorkspaceSlotKind::Primary | WorkspaceSlotKind::Child => {
                after.governance.iter().any(|r| {
                    r.r#type == "domain_entity"
                        && r.id == domain_entity_key(&work.project_id, &work.owner_id)
                        && r.scope == Scope::project(&work.project_id)
                })
            }
            WorkspaceSlotKind::Candidate => after.governance.iter().any(|r| {
                r.r#type == "platform_call"
                    && r.definition_id == work.owner_id
                    && r.scope.project_id() == Some(work.project_id.as_str())
            }),
        };
        require(valid, "worktree 归属不存在或跨项目")?;
        require(
            after_ops.iter().any(|op| {
                op.id == work.operation_id
                    && op.project_id == work.project_id
                    && op.status == RepositoryOperationStatus::Completed
            }),
            "worktree 缺少已完成的创建回执",
        )?;
        if let Some(old) = before_worktrees.iter().find(|v| v.id == work.id) {
            require(
                serde_json::to_value(old).unwrap() == serde_json::to_value(work).unwrap(),
                "worktree 创建身份不可变更",
            )?;
        }
    }
    for turn in &after.turns {
        if let Some(raw_view) = &turn.code_view
            && raw_view.get("context").is_some()
            && raw_view.get("revision").is_some()
        {
            let view: FrozenCode = serde_json::from_value(raw_view.clone())
                .map_err(|e| err("domain_contract", e.to_string()))?;
            require(
                view.context.origin == Origin::External
                    && view.context.project == turn.project_id
                    && after.sessions.iter().any(|s| {
                        if s.id != turn.session_id {
                            return false;
                        }
                        let trial = crate::trial_workspaces::trial_id(&view.context.source);
                        if trial.is_none() && s.owner_id == view.context.source.owner {
                            return true;
                        }
                        let task = after
                            .governance
                            .iter()
                            .find(|r| {
                                r.r#type == "configured_execution_task"
                                    && r.definition_id == turn.id
                            })
                            .map(|r| &r.data["task"]);
                        if let Some(id) = trial {
                            return task.is_some_and(|task| {
                                s.owner_id == turn.project_id
                                    && crate::trial_workspaces::matches_trial_view(
                                        after,
                                        &after_worktrees,
                                        &view,
                                        task,
                                        id,
                                    )
                            });
                        }
                        let grant = task.and_then(|task| {
                            task["authorization"]["workspace_input"]
                                .as_str()
                                .map(|key| &task["inputs"][key])
                        });
                        grant.is_some_and(|grant| {
                            grant["owner_id"] == view.context.source.owner
                                && grant["revision"] == view.revision
                                && after_worktrees.iter().any(|w| {
                                    grant["workspace_id"] == w.id
                                        && w.owner_id == view.context.source.owner
                                        && w.project_id == turn.project_id
                                        && w.path == view.context.source.worktree
                                        && w.branch == view.context.source.branch
                                })
                                && (view.context.source.owner == turn.project_id
                                    || after.governance.iter().any(|row| {
                                        row.id
                                            == domain_entity_key(
                                                &turn.project_id,
                                                &view.context.source.owner,
                                            )
                                            && row.r#type == "domain_entity"
                                    }))
                        })
                    }),
                "代码输入视图跨项目或归属不符",
            )?;
        }
    }
    for old in before.projects.iter().filter(|p| {
        p.execution_mode == "live"
            && before_worktrees
                .iter()
                .any(|w| w.project_id == p.id && w.kind == WorkspaceSlotKind::Mainline)
    }) {
        if let Some(new) = after.projects.iter().find(|p| p.id == old.id) {
            require(
                new.execution_mode == "live"
                    && serde_json::to_value(&old.workspace_definition).unwrap()
                        == serde_json::to_value(&new.workspace_definition).unwrap()
                    && old.workspace == new.workspace,
                "真实项目的仓库绑定不能原地切换",
            )?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublishStage {
    DeliveryProjection,
    TargetBase,
    Candidate,
    RemoteAdvance,
    Source,
    DeliveryBase,
    DeliveryCandidate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryPublication {
    pub source_revision: String,
    pub source_branch: String,
    pub target_revision: String,
    pub revision: String,
    pub tree: String,
    pub workspace_id: Id,
    pub owner_id: Id,
    pub operation_id: Id,
    pub pull_request: ChangeRequestReceipt,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<DeliveryProjection>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeRequestMergeRequest {
    pub request: ChangeRequestParams,
    pub tree: String,
    /// Frozen GitHub test-merge commit for direct source-branch PRs.
    /// Absent on historical candidate-branch publications.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_revision: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeRequestMergeCandidate {
    pub revision: String,
    pub tree: String,
    pub source_revision: String,
    pub target_revision: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeRequestParams {
    pub repository: String,
    pub project: Id,
    pub merge: Id,
    pub head_branch: String,
    pub base_branch: String,
    pub candidate: String,
    pub expected_target: String,
    pub number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<DeliveryProjection>,
}
/// An opt-in worktree namespace is the exact connected target. Default
/// projects keep devdesk/{features,tasks,candidates}/<uuid>.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryBranch<'a> {
    pub namespace: Option<&'a str>,
    pub kind: WorkspaceSlotKind,
    pub owner: &'a str,
}
impl DeliveryBranch<'_> {
    pub fn namespace_for(connection: &serde_json::Value, mainline: &str) -> Result<Option<String>> {
        connection
            .get("branch_namespace")
            .map(|name| {
                require(
                    name.as_str() == Some(mainline)
                        && Self::valid_namespace(mainline)
                        && Self::parse(mainline).is_none(),
                    "分支命名空间必须是已指定的完整主目标分支",
                )?;
                Ok(mainline.to_string())
            })
            .transpose()
    }
    pub fn valid_namespace(name: &str) -> bool {
        name.len() <= 150
            && name.contains('/')
            && !name.starts_with('-')
            && !name.contains("..")
            && name.split('/').all(|part| {
                !part.is_empty()
                    && !part.starts_with('.')
                    && !part.ends_with('.')
                    && !part.ends_with(".lock")
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
    }
    pub fn parse(branch: &str) -> Option<DeliveryBranch<'_>> {
        let (stem, owner) = branch.rsplit_once('/')?;
        uuid::Uuid::parse_str(owner).ok()?;
        let (namespace, folder) = if let Some(folder) = stem
            .strip_prefix("devdesk/")
            .filter(|s| matches!(*s, "features" | "tasks" | "candidates"))
        {
            (None, folder)
        } else {
            let (name, folder) = stem.rsplit_once('-')?;
            if !Self::valid_namespace(name) {
                return None;
            }
            (Some(name), folder)
        };
        let kind = match folder {
            "features" => WorkspaceSlotKind::Primary,
            "tasks" => WorkspaceSlotKind::Child,
            "candidates" => WorkspaceSlotKind::Candidate,
            _ => return None,
        };
        Some(DeliveryBranch {
            namespace,
            kind,
            owner,
        })
    }
    pub fn named(namespace: &str, kind: WorkspaceSlotKind, owner: &str) -> Result<String> {
        require(
            Self::valid_namespace(namespace) && uuid::Uuid::parse_str(owner).is_ok(),
            "工作分支命名空间或归属无效",
        )?;
        let folder = match kind {
            WorkspaceSlotKind::Primary => "features",
            WorkspaceSlotKind::Child => "tasks",
            WorkspaceSlotKind::Candidate => "candidates",
            WorkspaceSlotKind::Mainline => {
                return Err(err("invalid_params", "工作分支不可覆盖主目标"));
            }
        };
        Ok(format!("{namespace}-{folder}/{owner}"))
    }
    pub fn is(branch: &str, kind: WorkspaceSlotKind) -> bool {
        Self::parse(branch).is_some_and(|b| b.kind == kind)
    }
    pub fn permits(self, base: &str) -> bool {
        let parent = Self::parse(base);
        if self.kind == WorkspaceSlotKind::Child {
            parent.is_some_and(|b| {
                b.kind == WorkspaceSlotKind::Primary
                    && b.namespace == self.namespace
                    && b.owner != self.owner
            })
        } else {
            parent.is_none() && self.namespace.is_none_or(|name| name == base)
        }
    }
}
impl ChangeRequestParams {
    pub fn valid_delivery_branch(&self) -> bool {
        DeliveryBranch::parse(&self.head_branch).is_some_and(|b| {
            (b.kind != WorkspaceSlotKind::Candidate || b.owner == self.merge)
                && b.permits(&self.base_branch)
        })
    }
    pub fn owns_body(&self, body: &str) -> bool {
        let marker = self.marker();
        body.matches("<!-- devdesk:project=").count() == 1
            && body.lines().any(|line| line == marker)
    }
    pub fn marker(&self) -> String {
        format!(
            "<!-- devdesk:project={}:merge={} -->",
            self.project, self.merge
        )
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeRequestCreation {
    pub title: String,
    pub body: String,
    pub head: String,
    pub base: String,
}

impl ChangeRequestCreation {
    pub fn validate(&self, request: &ChangeRequestParams) -> Result<()> {
        require(
            self.head == request.head_branch
                && self.base == request.base_branch
                && !self.title.trim().is_empty()
                && self.title.len() <= 256
                && self.body.len() <= 16 * 1024
                && request.owns_body(&self.body),
            "PR 创建策略必须绑定原分支和唯一操作标记",
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHubActor {
    pub id: u64,
    pub login: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHubPublicationEvidence {
    pub credential_source: String,
    pub credential_revision: String,
    pub authenticated_actor: GitHubActor,
    pub applied_rulesets: Vec<u64>,
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeRequestReceipt {
    pub repository: String,
    pub number: u64,
    pub url: String,
    pub head_branch: String,
    pub base_branch: String,
    pub head: String,
    pub base: String,
    pub merged: bool,
    pub merge_commit: Option<String>,
    pub marker: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<GitHubActor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_by: Option<GitHubActor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<GitHubPublicationEvidence>,
}
