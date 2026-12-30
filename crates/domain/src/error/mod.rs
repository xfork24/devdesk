//! Domain errors and retry disposition shared by all execution layers.

use crate::{
    ExecutionFailureDisposition, ExecutionFailureEffect, ExecutionFailureKind, ProviderLimit,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error)]
#[error("{code}: {message}")]
pub struct Error {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_failure: Option<ExecutionFailureDisposition>,
    /// Set when a model provider refused the work; boundaries decide by this, not by text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_limit: Option<Box<ProviderLimit>>,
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
        provider_limit: None,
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

/// Everything wrong with one request, so that a single refusal names it all. The first
/// problem keeps deciding the code and the disposition.
#[derive(Debug, Default)]
pub struct Problems(Option<Error>);

impl Problems {
    pub fn add(&mut self, error: Error) {
        match &mut self.0 {
            Some(first) => first.message = format!("{}；{}", first.message, error.message),
            None => self.0 = Some(error),
        }
    }
    /// Keeps the value of a check that passed and notes the refusal of one that did not.
    pub fn check<T>(&mut self, result: Result<T>) -> Option<T> {
        result.map_err(|error| self.add(error)).ok()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }
    pub fn settle(self) -> Result<()> {
        self.0.map_or(Ok(()), Err)
    }
}

#[test]
fn problems_are_reported_together_under_the_code_of_the_first() {
    let mut problems = Problems::default();
    assert_eq!(problems.check(Ok(1)), Some(1));
    assert!(problems.is_empty());
    problems.check::<()>(Err(err("not_found", "甲")));
    problems.check(require(false, "乙"));
    let refused = problems.settle().unwrap_err();
    assert_eq!(
        (refused.code.as_str(), refused.message.as_str()),
        ("not_found", "甲；乙")
    );
    assert!(Problems::default().settle().is_ok());
}
