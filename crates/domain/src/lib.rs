//! Pure domain rules, source contracts and validation. No I/O, no unsafe.
#![forbid(unsafe_code)]
mod standards;
pub use standards::*;
mod source;
pub use source::*;
mod integrations;
pub use integrations::*;
mod configuration;
pub use configuration::*;
mod orchestration;
mod template_catalog;
mod workflow;
mod workflow_time;
pub use workflow_time::*;
mod workflow_failure;
pub use workflow_failure::*;
mod workflow_change;
pub use orchestration::*;
pub use template_catalog::*;
pub use workflow::*;
pub use workflow_change::*;
mod deliverable;
pub use deliverable::*;
mod agent_task;
pub use agent_task::*;
mod permission;
pub use permission::*;
mod permission_profile;
pub use permission_profile::*;
mod execution;
pub use execution::*;
mod runtime;
pub use runtime::*;
mod model_provider;
pub use model_provider::*;
mod agents;
pub use agents::*;
mod agent_context;
pub use agent_context::*;
mod conversation;
pub use conversation::*;
mod artifact;
pub use artifact::*;
mod governance;
pub use governance::*;
// Pure domain model: no I/O or adapter dependencies.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type Id = String;
/// Isolated execution namespace for dataset-wide discussions, never a Project row.
pub const GLOBAL_DISCUSSION_NAMESPACE: &str = "00000000-0000-4000-8000-000000000000";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MaterialOwner {
    Global,
    Project { id: Id },
}
pub fn material_owner(project: Option<&str>) -> Result<MaterialOwner> {
    match project {
        None => Ok(MaterialOwner::Global),
        Some(id) => Ok(MaterialOwner::Project { id: id.into() }),
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error)]
#[error("{code}: {message}")]
pub struct Error {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_failure: Option<ExecutionFailureDisposition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<ErrorLocation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context: Vec<ErrorContext>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorLocation {
    pub file: String,
    pub line: u32,
    pub column: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorContext {
    pub operation: String,
    pub details: serde_json::Value,
}
/// Typed control-flow error codes shared across kernel, extensions, adapters and host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    InvalidParams,
    NotFound,
    RevisionConflict,
    StorageBusy,
    Storage,
    ResourcePending,
    NeedsReconciliation,
    Unsupported,
    ExtensionUnavailable,
    PermissionUnsupported,
    ToolNotAuthorized,
    Cancelled,
    DomainContract,
    InvalidDomainPackage,
    DuplicateExtension,
    DuplicateHandler,
    DuplicateCoreInput,
    ProjectRequired,
    DatasetLocked,
    OperationInProgress,
    CatalogChanged,
    AuthenticationRequired,
    PreconditionRequired,
    ReadOnly,
    Blocked,
    NeedsManager,
    DomainEntityBusy,
    WorkflowRevisionUnavailable,
    ContextRequired,
    Other,
}

impl ErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidParams => "invalid_params",
            Self::NotFound => "not_found",
            Self::RevisionConflict => "revision_conflict",
            Self::StorageBusy => "storage_busy",
            Self::Storage => "storage",
            Self::ResourcePending => "resource_pending",
            Self::NeedsReconciliation => "needs_reconciliation",
            Self::Unsupported => "unsupported",
            Self::ExtensionUnavailable => "extension_unavailable",
            Self::PermissionUnsupported => "permission_unsupported",
            Self::ToolNotAuthorized => "tool_not_authorized",
            Self::Cancelled => "cancelled",
            Self::DomainContract => "domain_contract",
            Self::InvalidDomainPackage => "invalid_domain_package",
            Self::DuplicateExtension => "duplicate_extension",
            Self::DuplicateHandler => "duplicate_handler",
            Self::DuplicateCoreInput => "duplicate_core_input",
            Self::ProjectRequired => "project_required",
            Self::DatasetLocked => "dataset_locked",
            Self::OperationInProgress => "operation_in_progress",
            Self::CatalogChanged => "catalog_changed",
            Self::AuthenticationRequired => "authentication_required",
            Self::PreconditionRequired => "precondition_required",
            Self::ReadOnly => "read_only",
            Self::Blocked => "blocked",
            Self::NeedsManager => "needs_manager",
            Self::DomainEntityBusy => "domain_entity_busy",
            Self::WorkflowRevisionUnavailable => "workflow_revision_unavailable",
            Self::ContextRequired => "context_required",
            Self::Other => "error",
        }
    }

    pub fn from_code(code: &str) -> Self {
        match code {
            "invalid_params" => Self::InvalidParams,
            "not_found" => Self::NotFound,
            "revision_conflict" => Self::RevisionConflict,
            "storage_busy" => Self::StorageBusy,
            "storage" => Self::Storage,
            "resource_pending" => Self::ResourcePending,
            "needs_reconciliation" => Self::NeedsReconciliation,
            "unsupported" => Self::Unsupported,
            "extension_unavailable" => Self::ExtensionUnavailable,
            "permission_unsupported" => Self::PermissionUnsupported,
            "tool_not_authorized" => Self::ToolNotAuthorized,
            "cancelled" => Self::Cancelled,
            "domain_contract" => Self::DomainContract,
            "invalid_domain_package" => Self::InvalidDomainPackage,
            "duplicate_extension" => Self::DuplicateExtension,
            "duplicate_handler" => Self::DuplicateHandler,
            "duplicate_core_input" => Self::DuplicateCoreInput,
            "project_required" => Self::ProjectRequired,
            "dataset_locked" => Self::DatasetLocked,
            "operation_in_progress" => Self::OperationInProgress,
            "catalog_changed" => Self::CatalogChanged,
            "authentication_required" => Self::AuthenticationRequired,
            "precondition_required" => Self::PreconditionRequired,
            "read_only" => Self::ReadOnly,
            "blocked" => Self::Blocked,
            "needs_manager" => Self::NeedsManager,
            "domain_entity_busy" => Self::DomainEntityBusy,
            "workflow_revision_unavailable" => Self::WorkflowRevisionUnavailable,
            "context_required" => Self::ContextRequired,
            _ => Self::Other,
        }
    }
}

impl Error {
    pub fn error_code(&self) -> ErrorCode {
        ErrorCode::from_code(&self.code)
    }
    pub fn is(&self, code: ErrorCode) -> bool {
        self.error_code() == code
    }
    pub fn with_context(
        mut self,
        operation: impl Into<String>,
        details: serde_json::Value,
    ) -> Self {
        self.context.push(ErrorContext {
            operation: operation.into(),
            details,
        });
        self
    }
    /// OCC and short SQLite contention are retryable only without an unknown/applied effect.
    pub fn retryable_conflict(&self) -> bool {
        matches!(
            self.error_code(),
            ErrorCode::RevisionConflict | ErrorCode::StorageBusy
        ) && self
            .execution_failure
            .as_ref()
            .is_none_or(|failure| failure.effect == ExecutionFailureEffect::NotApplied)
    }
    /// Only the boundary that observed the result may supply this disposition.
    pub fn technical_unknown(mut self) -> Self {
        self.execution_failure = Some(ExecutionFailureDisposition {
            kind: ExecutionFailureKind::Technical,
            effect: ExecutionFailureEffect::Unknown,
        });
        self
    }
    pub fn technical_not_applied(mut self) -> Self {
        self.execution_failure = Some(ExecutionFailureDisposition {
            kind: ExecutionFailureKind::Technical,
            effect: ExecutionFailureEffect::NotApplied,
        });
        self
    }
}
pub type Result<T> = std::result::Result<T, Error>;
#[track_caller]
pub fn err_code(code: ErrorCode, message: impl Into<String>) -> Error {
    err(code.as_str(), message)
}
#[track_caller]
pub fn err(code: &str, message: impl Into<String>) -> Error {
    let caller = std::panic::Location::caller();
    Error {
        code: code.into(),
        message: message.into(),
        execution_failure: None,
        location: Some(ErrorLocation {
            file: caller.file().into(),
            line: caller.line(),
            column: caller.column(),
        }),
        context: vec![],
    }
}
pub fn require(ok: bool, message: impl Into<String>) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(err("blocked", message))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Draft,
    Completed,
    Prepared,
    Running,
    Failed,
    Cancelled,
    Interrupted,
    Queued,
    Succeeded,
    Active,
    Released,
    CleanupFailed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Human,
    External,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: Id,
    pub title: String,
    pub workspace: String,
    pub workspace_definition: Option<Workspace>,
    /// What the package's project connection handler returned for this project. The kernel
    /// keeps it as it is; an extension that recognizes it reads it its own way.
    #[serde(default)]
    pub connection: Option<Value>,
    pub execution_mode: String,
    pub concurrency: u32,
    pub revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub id: Id,
    #[serde(default)]
    pub project_id: Option<Id>,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub version: u64,
    pub supersedes: Option<Id>,
    #[serde(default)]
    pub input_refs: Vec<Id>,
    pub origin: Origin,
    pub artifact_id: Option<Id>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Definition {
    pub id: Id,
    pub family: String,
    pub name: String,
    pub version: u64,
    pub supersedes: Option<Id>,
    pub body: String,
    #[serde(default)]
    pub agent_profile: Option<AgentProfile>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: Id,
    pub owner_id: Id,
    pub agent: Id,
    pub harness: String,
    pub sandbox: String,
    pub snapshot_id: Option<Id>,
    pub instance: Option<ExecutionInstance>,
    pub origin: Origin,
    #[serde(default)]
    pub project_id: Option<Id>,
    #[serde(default)]
    pub scope: Option<SessionScope>,
    #[serde(default)]
    pub lifecycle: Option<SessionLifecycle>,
    #[serde(default)]
    pub runtime_binding: Option<RuntimeBinding>,
    #[serde(default)]
    pub external_session: Option<String>,
    #[serde(default)]
    pub predecessor: Option<Id>,
    #[serde(default)]
    pub revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Context {
    pub id: Id,
    pub owner_id: Id,
    pub content: String,
    pub revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub id: Id,
    #[serde(default)]
    pub project_id: Option<Id>,
    pub kind: String,
    pub content: String,
    pub documents: Vec<Id>,
    pub inherited_from: Option<Id>,
    pub capture: SnapshotCapture,
    #[serde(default)]
    pub runtime_bindings: Vec<RuntimeBinding>,
    #[serde(default)]
    pub execution_instances: Vec<Id>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub id: Id,
    #[serde(default)]
    pub project_id: Option<Id>,
    pub relative_path: String,
    pub sha256: String,
    pub media_type: String,
    pub origin: Origin,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: u64,
    pub target: Id,
    pub kind: String,
    pub detail: String,
    pub time: u64,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectState {
    #[serde(default)]
    pub orchestration_wakeups: Vec<OrchestrationWakeup>,
    #[serde(default)]
    pub orchestration_leases: Vec<OrchestrationLease>,
    #[serde(default)]
    pub governance: Vec<ConfigurationRecord>,
    #[serde(default)]
    pub turns: Vec<ConversationTurn>,
    #[serde(default)]
    pub conversation_events: Vec<ConversationEvent>,
    #[serde(default)]
    pub interactions: Vec<PendingInteraction>,
    #[serde(default)]
    pub proposals: Vec<Proposal>,
    #[serde(default)]
    pub executions: Vec<RuntimeExecution>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub extension_tables: std::collections::BTreeMap<String, Vec<Value>>,
    #[serde(skip)]
    pub harnesses: Vec<Harness>,
    #[serde(skip)]
    pub sandboxes: Vec<Sandbox>,
    pub projects: Vec<Project>,
    pub documents: Vec<Document>,
    #[serde(skip)]
    pub definitions: Vec<Definition>,
    pub sessions: Vec<Session>,
    pub contexts: Vec<Context>,
    pub snapshots: Vec<Snapshot>,
    pub artifacts: Vec<Artifact>,
    pub events: Vec<Event>,
}

impl ProjectState {
    pub fn extension_table(&self, name: &str) -> &[Value] {
        self.extension_tables.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn extension_table_mut(&mut self, name: &str) -> &mut Vec<Value> {
        self.extension_tables.entry(name.to_owned()).or_default()
    }
}
pub fn valid_dag(nodes: &[(String, Vec<String>)]) -> Result<()> {
    topological(nodes).map(|_| ())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn topological_preserves_first_ready_input_order_for_every_small_graph() {
        // All directed graphs on four nodes, including cycles and disconnected
        // components, are compared with the original first-ready traversal.
        let edges: Vec<_> = (0..4)
            .flat_map(|from| {
                (0..4)
                    .filter(move |to| from != *to)
                    .map(move |to| (from, to))
            })
            .collect();
        for mask in 0_u32..1 << edges.len() {
            let mut nodes: Vec<_> = (0..4).map(|i| (i.to_string(), Vec::new())).collect();
            for (bit, &(from, to)) in edges.iter().enumerate() {
                if mask & (1 << bit) != 0 {
                    nodes[to].1.push(from.to_string());
                }
            }
            let mut expected = Vec::new();
            while let Some((key, _)) = nodes.iter().find(|(key, deps)| {
                !expected.contains(key) && deps.iter().all(|dep| expected.contains(dep))
            }) {
                expected.push(key.clone());
            }
            match topological(&nodes) {
                Ok(actual) => {
                    assert_eq!(expected.len(), nodes.len(), "graph {mask}");
                    assert_eq!(actual, expected, "graph {mask}");
                }
                Err(error) => {
                    assert!(expected.len() < nodes.len(), "graph {mask}");
                    assert_eq!(error.code, "blocked");
                }
            }
        }
    }

    #[test]
    fn topological_handles_a_reverse_chain_at_the_node_limit() {
        let nodes: Vec<_> = (0..WORKFLOW_STEP_LIMIT)
            .rev()
            .map(|i| {
                (
                    i.to_string(),
                    if i == 0 {
                        vec![]
                    } else {
                        vec![(i - 1).to_string()]
                    },
                )
            })
            .collect();
        assert_eq!(
            topological(&nodes).unwrap(),
            (0..WORKFLOW_STEP_LIMIT)
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
        );
        for nodes in [
            vec![("a".into(), vec![]), ("a".into(), vec![])],
            vec![("a".into(), vec!["a".into()])],
            vec![
                ("a".into(), vec!["b".into(), "b".into()]),
                ("b".into(), vec![]),
            ],
        ] {
            assert_eq!(topological(&nodes).unwrap_err().code, "blocked");
        }
    }

    #[test]
    fn rejects_cycles_and_missing_dependencies() {
        assert!(
            valid_dag(&[
                ("a".into(), vec!["b".into()]),
                ("b".into(), vec!["a".into()])
            ])
            .is_err()
        );
        assert!(valid_dag(&[("a".into(), vec!["missing".into()])]).is_err());
    }
    #[test]
    fn allows_parallel_dag() {
        assert!(
            valid_dag(&[
                ("a".into(), vec![]),
                ("b".into(), vec![]),
                ("c".into(), vec!["a".into(), "b".into()])
            ])
            .is_ok()
        );
    }
    #[test]
    fn only_current_provenance_is_accepted() {
        assert!(serde_json::from_str::<Origin>("\"simulated\"").is_err());
        assert_eq!(
            serde_json::from_str::<Origin>("\"external\"").unwrap(),
            Origin::External
        );
    }
}

/// Exact provenance of the captured execution context.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SnapshotCapture {
    #[serde(default)]
    pub step_execution_ids: Vec<Id>,
    pub sessions: Vec<Id>,
    pub captured_at: Option<u64>,
    pub reason: String,
}
impl ProjectState {
    /// Agent revisions share one identity; a new revision is not an independent reviewer.
    pub fn agent_identity(&self, revision: &str) -> Result<Id> {
        let mut current = revision;
        let mut seen = std::collections::HashSet::new();
        loop {
            require(seen.insert(current.to_owned()), "Agent 修订链有环")?;
            let definition = self
                .definitions
                .iter()
                .find(|d| d.id == current && d.family == "agent")
                .ok_or_else(|| err("blocked", "Agent 身份修订缺失"))?;
            match definition.supersedes.as_deref() {
                Some(previous) => current = previous,
                None => return Ok(definition.id.clone()),
            }
        }
    }
}

mod configuration_graph;
pub use configuration_graph::*;
mod configuration_usages;
pub use configuration_usages::*;

mod execution_recipe;
pub use execution_recipe::*;

mod workflow_driver;
pub use workflow_driver::*;

mod spec_checks;
pub use spec_checks::*;

#[cfg(test)]
mod error_diagnostic_tests {
    use super::*;
    #[test]
    fn retryable_conflicts_exclude_unknown_or_applied_effects_and_keep_diagnostics() {
        let conflict = err("revision_conflict", "stale step").with_context("prepare step", serde_json::json!({"workflow_instance_id":"root","execution_id":"step","expected_revision":1,"actual_revision":2}));
        assert!(conflict.retryable_conflict());
        assert!(
            err("storage_busy", "short transaction")
                .technical_not_applied()
                .retryable_conflict()
        );
        assert!(!conflict.clone().technical_unknown().retryable_conflict());
        let mut applied = conflict.clone();
        applied.execution_failure = Some(ExecutionFailureDisposition {
            kind: ExecutionFailureKind::Technical,
            effect: ExecutionFailureEffect::Applied,
        });
        assert!(!applied.retryable_conflict());
        assert!(!err("storage", "broken database").retryable_conflict());
        let value = serde_json::to_value(&conflict).unwrap();
        assert!(
            value["location"]["file"]
                .as_str()
                .unwrap()
                .ends_with("lib.rs")
        );
        assert!(value["location"]["line"].as_u64().unwrap() > 0);
        assert_eq!(value["context"][0]["details"]["actual_revision"], 2);
        let old: Error = serde_json::from_value(
            serde_json::json!({"code":"revision_conflict","message":"old error"}),
        )
        .unwrap();
        assert!(old.retryable_conflict());
        assert!(old.location.is_none());
    }
}
