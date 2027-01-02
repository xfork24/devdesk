//! Native execution adapter contracts.
//!
//! These runtime interfaces are separate from `devdesk_domain::Harness` and
//! `devdesk_domain::Sandbox`, which describe persisted configuration and instances.
use devdesk_domain::{
    Artifact, ConfiguredAgentTask, Document, Id, MaterialOwner, ProjectState, Result, Session, err,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

/// The Host resolves live capabilities after the frozen context tool was authorized.
pub struct CapabilityCall<'a> {
    pub engine: &'a crate::Engine,
    pub session: &'a Session,
    pub operator: &'a str,
    pub approval: Option<&'a str>,
    pub turn: &'a str,
    pub materials: Vec<devdesk_domain::MaterialRef>,
    pub method: &'a str,
    pub arguments: &'a Value,
}
pub type CapabilityHandler = dyn Fn(CapabilityCall<'_>) -> Result<Value> + Send + Sync;
#[derive(Default)]
pub struct CapabilityDirectory(pub std::sync::OnceLock<Box<CapabilityHandler>>);

#[derive(Debug)]
pub struct CredentialCandidate {
    pub reference: String,
    pub status: Value,
}
/// A stable candidate identity is immutable. Implementations inspect an existing
/// candidate before storing, verify its exact content, and reconcile unknown I/O.
/// They may never overwrite another candidate or publish the authoritative binding.
pub trait CredentialCandidates: Send + Sync {
    fn ensure(
        &self,
        provider: &devdesk_domain::ProviderFacts,
        candidate_id: &str,
        secret: &str,
    ) -> Result<CredentialCandidate>;
}

/// Read-only inspection of an interrupted worker cleanup. Legacy adapters
/// retain their existing method contract until they advertise a capability.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerCleanupInspection {
    Legacy,
    Available,
    Unavailable,
}

/// Base contract for an agent runtime: configuration, polling, cancellation acknowledgement and recovery.
/// Implementations return provider facts; the engine decides whether to accept them.
pub trait Harness: Send + Sync {
    /// Notification is only a hint to poll durable/actual facts. It grants no
    /// execution authority and may be coalesced or lost across a restart.
    fn subscribe_wakeup(&self, _listener: std::sync::Weak<dyn Fn() + Send + Sync>) {}
    fn answer_tool_call(
        &self,
        _session: &devdesk_domain::Session,
        _request: &Value,
        _receipt: &devdesk_domain::ToolReceipt,
    ) -> Result<()> {
        Err(devdesk_domain::err(
            "unsupported",
            "Harness 不支持外部工具回执",
        ))
    }
    /// Stable provider + adapter version; production adapters must override this identity.
    fn identity(&self) -> String {
        std::any::type_name::<Self>().into()
    }

    fn open_session(&self, _request: &SessionStart) -> Result<SessionReceipt> {
        Err(devdesk_domain::err(
            "unsupported",
            "供应商不提供持久讨论会话",
        ))
    }
    /// The execution and quota reservation are durable before this call. None
    /// means preparation is pending; no conversation input has been submitted.
    fn begin_session(&self, request: &SessionStart) -> Result<Option<SessionReceipt>> {
        self.open_session(request).map(Some)
    }
    fn poll_session_start(
        &self,
        _session: &devdesk_domain::Session,
        _execution: &devdesk_domain::RuntimeExecution,
    ) -> Result<Option<SessionReceipt>> {
        Err(err("unsupported", "Harness 没有可核对的启动操作"))
    }
    fn dispatch_turn(&self, _request: &TurnDispatch) -> Result<()> {
        Err(devdesk_domain::err(
            "unsupported",
            "供应商不提供讨论输入派发",
        ))
    }
    fn poll_session(
        &self,
        _session: &devdesk_domain::Session,
    ) -> Result<Vec<ConversationObservation>> {
        Err(devdesk_domain::err("unsupported", "供应商不提供讨论事件"))
    }
    fn answer_interaction(
        &self,
        _session: &devdesk_domain::Session,
        _interaction: &devdesk_domain::PendingInteraction,
    ) -> Result<()> {
        Err(devdesk_domain::err("unsupported", "供应商不提供双向交互"))
    }
    fn stop_session(
        &self,
        _session: &devdesk_domain::Session,
        _execution: &devdesk_domain::RuntimeExecution,
    ) -> Result<WorkerStop> {
        Err(devdesk_domain::err(
            "unsupported",
            "供应商不提供 worker 停止证明",
        ))
    }
    /// Restore a missing local launch fence for an existing, interrupted
    /// stop intent. This grants no stop, input, launch or release. Providers
    /// without a durable per-operation fence leave the operation unchanged.
    fn restore_prepared_worker_fence(
        &self,
        _session: &devdesk_domain::Session,
        _execution: &devdesk_domain::RuntimeExecution,
    ) -> Result<()> {
        Ok(())
    }
    /// Read-only inspection of this exact operation. It must never stop,
    /// restart or recreate a worker; unknown results do not grant a new attempt.
    fn inspect_worker_stop(
        &self,
        _session: &devdesk_domain::Session,
        _execution: &devdesk_domain::RuntimeExecution,
    ) -> Result<Option<WorkerStop>> {
        Err(err("unsupported", "供应商未提供只读停止核对"))
    }
    fn worker_cleanup_inspection(&self, _session: &Session) -> Result<WorkerCleanupInspection> {
        Ok(WorkerCleanupInspection::Legacy)
    }
    fn inspect_worker_cleanup(
        &self,
        _session: &devdesk_domain::Session,
        _execution: &devdesk_domain::RuntimeExecution,
    ) -> Result<bool> {
        Err(err("unsupported", "供应商未提供只读清理核对"))
    }
    fn session_log(&self, _execution: &devdesk_domain::RuntimeExecution) -> Result<Option<String>> {
        Ok(None)
    }
    /// The saved record of one command a worker of this project ran, by the key its
    /// provider's journal gives it. `None` when nothing is stored under that key.
    fn command_observation(
        &self,
        _project: &str,
        _session: &str,
        _key: &str,
    ) -> Result<Option<Value>> {
        Ok(None)
    }
    fn cleanup_worker(
        &self,
        _session: &devdesk_domain::Session,
        _execution: &devdesk_domain::RuntimeExecution,
    ) -> Result<()> {
        Err(devdesk_domain::err(
            "unsupported",
            "供应商不提供 worker 清理",
        ))
    }
}

/// Whose experience a snapshot is, and the reference a lesson keeps of it.
pub struct ExperienceSource {
    pub agent_revision_id: Id,
    pub agent_instance_id: Id,
    pub evidence: devdesk_domain::LessonEvidence,
}

/// Read historical sources without activating their project or execution.
pub trait AgentContextReader: Send + Sync {
    /// Only an explicitly published version may be proposed for local trials.
    fn shared_methods(
        &self,
        _project: &str,
        _subject: &str,
        _installed: bool,
    ) -> Result<Vec<Value>> {
        Ok(vec![])
    }
    /// Only typed observations cross project boundaries, never source material.
    fn general_experience(
        &self,
        _project: &str,
        _subject: &str,
        _task: &str,
    ) -> Result<Vec<devdesk_domain::ExperienceReference>> {
        Ok(vec![])
    }
    /// Active personal lessons for one dispatch, ranked and budgeted. Local to the project;
    /// unlike observations they never cross project boundaries.
    fn lessons(
        &self,
        _project: &str,
        _subject: &str,
        _query: &devdesk_domain::LessonQuery,
    ) -> Result<Vec<devdesk_domain::LessonRef>> {
        Ok(vec![])
    }
    /// Uses and outcomes of one lesson, from the immutable use and outcome facts.
    fn lesson_stats(
        &self,
        _project: &str,
        _lesson_id: &str,
    ) -> Result<devdesk_domain::LessonStats> {
        Ok(devdesk_domain::LessonStats::default())
    }
    /// Every lesson of the project with its uses, newest first.
    fn lesson_list(
        &self,
        _project: &str,
    ) -> Result<Vec<(devdesk_domain::AgentLesson, devdesk_domain::LessonStats)>> {
        Ok(vec![])
    }
    /// Uses in a workflow step that nobody has judged yet.
    fn open_lesson_uses(&self, _project: &str) -> Result<Vec<devdesk_domain::LessonUse>> {
        Ok(vec![])
    }
    /// Experience snapshots of one step execution or session of the project, newest first.
    fn experience_sources(&self, _project: &str, _work: &str) -> Result<Vec<ExperienceSource>> {
        Ok(vec![])
    }
    /// Whether the lesson exists in this project and is still `active`.
    fn lesson_is_active(&self, _project: &str, _lesson_id: &str) -> Result<bool> {
        Ok(false)
    }
    fn project_knowledge(
        &self,
        _instance: &str,
        _origin_project: Option<&str>,
        _target_project: Option<&str>,
        _method: &str,
        _params: &Value,
    ) -> Result<Value> {
        Err(err("context_required", "读取项目资料需要明确的项目上下文"))
    }
    fn experience(
        &self,
        instance: &str,
        origin_project: Option<&str>,
        params: &Value,
    ) -> Result<Value>;
    fn role_experience_reference(
        &self,
        _project: &str,
        _role: &str,
        _snapshot: &str,
    ) -> Result<Value> {
        Err(err("unsupported", "未装配项目角色经验读取"))
    }
    fn workflow_outputs(
        &self,
        instance: &str,
        origin_project: Option<&str>,
        params: &Value,
    ) -> Result<Value>;
}
/// Material requested by an admitted operation. The worker cannot choose the path.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenResourceLease {
    pub handle: devdesk_domain::FrozenResourceHandle,
    pub operation_id: Id,
    pub session_id: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<devdesk_domain::Artifact>,
    #[serde(default)]
    pub exclusive_write: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionStart {
    /// A prior thread received revocable context. Never resume or reuse that thread.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh_history: bool,
    #[serde(default)]
    pub specifications: Vec<devdesk_domain::ConfigurationRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configured_task: Option<devdesk_domain::ConfiguredAgentTask>,
    #[serde(default)]
    pub code_view: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<FrozenResourceLease>,
    pub session: devdesk_domain::Session,
    pub agent: devdesk_domain::Definition,
    pub skills: Vec<devdesk_domain::Definition>,
    pub execution: devdesk_domain::RuntimeExecution,
    pub project_root: String,
    pub snapshot: Option<devdesk_domain::Snapshot>,
    pub documents: Vec<Document>,
    #[serde(default)]
    pub reconciliation_turn: Option<devdesk_domain::ConversationTurn>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionReceipt {
    pub external_session: String,
    pub container_id: String,
    pub image_digest: String,
    pub operation_id: Id,
}
/// Optional bounded inspection service for detached discussions. The engine
/// supplies authenticated project references and an idempotent command id.
pub struct MaterialInspector(pub fn(&crate::Engine, &str, &Value) -> Result<Value>);

/// The Host binds this directory to one dataset. Callers cannot supply paths
/// or select a peer by content digest.
pub trait MaterialProjects: Send + Sync {
    fn domain(&self, project: &str) -> Result<Option<Id>>;
    fn open(&self, project: &str) -> Result<Arc<crate::Engine>>;
}
pub struct MaterialDirectory(pub(crate) Arc<dyn MaterialProjects>);

impl MaterialDirectory {
    pub fn new(projects: impl MaterialProjects + 'static) -> Self {
        Self(Arc::new(projects))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnDispatch {
    /// Only the snapshot and aggregate counts, never package text or authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_overview: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_inspection: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_references: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configured_task: Option<devdesk_domain::ConfiguredAgentTask>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub specifications: Vec<devdesk_domain::Definition>,
    pub session: devdesk_domain::Session,
    pub turn: devdesk_domain::ConversationTurn,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderTerminal {
    Completed,
    Failed,
    Cancelled,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConversationObservation {
    ToolCall {
        turn: Id,
        request: Value,
        thread: String,
        external_turn: String,
        call: String,
        tool: String,
        arguments: Value,
        workspace_dir: String,
    },
    Admitted {
        turn: Id,
        message: Option<String>,
        external_turn: Option<String>,
    },
    Consumed {
        turn: Id,
        message: Option<String>,
    },
    Message {
        turn: Id,
        key: String,
        content: String,
        kind: devdesk_domain::ConversationEventKind,
        mode: devdesk_domain::MessageMode,
        item: String,
    },
    Interaction {
        turn: Id,
        request: String,
        kind: devdesk_domain::InteractionKind,
        questions: Vec<devdesk_domain::InteractionQuestion>,
        tool: Option<String>,
        reason: String,
    },
    Terminal {
        turn: Id,
        outcome: ProviderTerminal,
        reason: String,
        quiescent: bool,
    },
}

/// Specification of one entity type declared by an active domain package.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DomainEntityTypeSpec {
    pub package_digest: String,
    pub schema: Value,
    pub relations: std::collections::BTreeMap<String, crate::DomainRelation>,
    /// Data fields the package declared searchable; the kernel maintains an SQL index of them.
    #[serde(default)]
    pub indexes: Vec<String>,
    /// Data fields holding the id of a project artifact (large files stay outside the entity).
    #[serde(default)]
    pub artifact_fields: Vec<String>,
}

/// Validations perform no I/O. Calls are asynchronously dispatched after persistence.
/// Read-only services furnished by the active domain package for its projects. The port
/// names no capability of its own: a package binds handlers to the hooks of an extension
/// group, and publishes files in the collections that group declares.
pub trait DomainReader: Send + Sync {
    /// Check the exact project session prerequisites without sending a model request.
    fn check_background_session(
        &self,
        _state: &ProjectState,
        _agent: &devdesk_domain::AgentComposition,
        _lock: &devdesk_domain::VersionedPermissionLock,
    ) -> Result<()> {
        Ok(())
    }

    /// Whether this project holds the source that findings of the category are repaired in.
    /// The error says which one does, or why there is none.
    fn check_source_project(&self, _project: &str, _category: &str) -> Result<()> {
        Ok(())
    }

    /// A delegated checkpoint may carry a Host-authored acceptance report.
    /// A failed check leaves the sealed checkpoint available for repair.
    fn delivery_checkpoint_report(
        &self,
        _engine: &crate::Engine,
        _owner: &str,
        _revision: &str,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    /// Check a frozen candidate before a delegated delivery creates an
    /// irreversible external effect. An ordinary owner has no extra gate.
    fn check_delivery_candidate(
        &self,
        _engine: &crate::Engine,
        _owner: &str,
        _revision: &str,
    ) -> Result<()> {
        Ok(())
    }

    /// Some managed services settle asynchronously after submitting intent.
    /// Pin their final evidence to the same commit that closes the root.
    fn workflow_completion_reads(
        &self,
        _engine: &crate::Engine,
        _root: &crate::extension_runtime::WorkflowHeaderFacts,
    ) -> Result<Vec<crate::concurrency::ResourceVersion>> {
        Ok(Vec::new())
    }

    /// What the project's own services add to the context of a step of this root
    /// workflow, read afresh each time a step starts, resumes or is retried: for
    /// example the clarifications given since the work was accepted.
    fn step_context(&self, _engine: &crate::Engine, _root: &str) -> Result<Option<Value>> {
        Ok(None)
    }

    /// What the project's own services already checked for this step of the root
    /// workflow, so its agent does not ask for proof only the platform holds.
    /// Read afresh each time the step starts, resumes or is retried.
    fn step_facts(
        &self,
        _engine: &crate::Engine,
        _root: &crate::extension_runtime::WorkflowHeaderFacts,
        _step: &devdesk_domain::StepDefinition,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    /// What the project's own services already checked about a result that waits for the
    /// manager to accept it, and what in it belongs there although it may look wrong.
    /// The manager reads it beside the offer to accept.
    fn result_facts(
        &self,
        _engine: &crate::Engine,
        _resources: &crate::extension_runtime::WorkflowResources,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    /// What in the frozen inputs of a step belongs there although a rule the step follows
    /// may read otherwise. The agent of the step reads it with its inputs, and the manager
    /// beside the ways to recover the step.
    fn input_facts(
        &self,
        _engine: &crate::Engine,
        _resources: &crate::extension_runtime::WorkflowResources,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    /// The whole conclusion of an agent step (`summary` and `outputs`) when the
    /// project's own services already decided everything it asks. The step then
    /// ends without a session. `None` lets the agent work.
    fn step_verdict(
        &self,
        _engine: &crate::Engine,
        _resources: &crate::extension_runtime::WorkflowResources,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    /// Bounded, read-only status of a managed operation on the authorized
    /// workflow. The caller cannot supply a service identifier or a project.
    fn workflow_service_status(
        &self,
        _engine: &crate::Engine,
        _root: &crate::extension_runtime::WorkflowHeaderFacts,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    /// Observe only the durable receipt pinned by a controller wait. Wake
    /// for a meaningful transition, never for routine service progress.
    fn workflow_service_update(
        &self,
        _engine: &crate::Engine,
        _root: &str,
        _observed: &Value,
    ) -> Result<Option<crate::concurrency::ResourceVersion>> {
        Ok(None)
    }

    /// Resolve only package-declared and operator-bound dependencies. The
    /// workflow identity comes from the trusted root, never from the tool.
    fn workflow_service_catalog(
        &self,
        _root: &crate::extension_runtime::WorkflowHeaderFacts,
        _request: &Value,
    ) -> Result<Value> {
        Ok(serde_json::json!({"items":[]}))
    }

    /// Common validation for direct, requested, and conversational signatures.
    /// Return any additional records that must still match when the signer commits.
    fn confirmation_reads(
        &self,
        _engine: &crate::Engine,
        _resources: &crate::extension_runtime::WorkflowResources,
        _payload: &Value,
    ) -> Result<Vec<crate::concurrency::ResourceVersion>> {
        Ok(Vec::new())
    }

    /// The acceptance opinion on the output waiting at this step, computed from the
    /// Host's checks and the independent reviews (`schemas/acceptance-opinion.schema.json`).
    /// `None` means nobody can judge it but a person; an error means it cannot be formed
    /// now. `fresh` asks for the live state; repeated reads may take a recent answer.
    fn acceptance_opinion(
        &self,
        _engine: &crate::Engine,
        _instance: &str,
        _execution: &str,
        _fresh: bool,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    /// The run whose service call started this root, when it holds no delegation ticket.
    fn service_caller(
        &self,
        _engine: &crate::Engine,
        _root: &crate::extension_runtime::WorkflowHeaderFacts,
    ) -> Result<Option<devdesk_domain::GrantOrigin>> {
        Ok(None)
    }

    /// Deployment policy, checked again when consuming existing grants.
    fn allows_silent_approval(&self) -> bool {
        true
    }

    /// The approval grant of the run that delegated work from another project, read there
    /// each time so that a revocation reaches all delegated work at once.
    fn approval_grant_origin(
        &self,
        _engine: &crate::Engine,
        _origin: &devdesk_domain::GrantOrigin,
    ) -> Result<Option<devdesk_domain::ApprovalGrant>> {
        Ok(None)
    }

    /// Exact producer whose frozen result prevents a decision. Returning an
    /// ID permits directed rework only, never overriding a decision.
    fn blocked_decision_producer(
        &self,
        _engine: &crate::Engine,
        _resources: &crate::extension_runtime::WorkflowResources,
    ) -> Option<String> {
        None
    }

    /// Read-only advisory check for whether a waiting confirmation gate is
    /// currently blocked before the operator attempts to approve it.
    fn confirmation_block_reason(
        &self,
        _engine: &crate::Engine,
        _resources: &crate::extension_runtime::WorkflowResources,
    ) -> Option<String> {
        None
    }

    /// Why the work of this step can no longer be sent back, or `None`. A flow
    /// whose result already took effect outside cannot remake what led to it.
    fn rework_block_reason(
        &self,
        _engine: &crate::Engine,
        _resources: &crate::extension_runtime::WorkflowResources,
    ) -> Result<Option<String>> {
        Ok(None)
    }

    /// Read-only advisory check for whether a step is blocked on an external
    /// prerequisite (e.g. project-lead delegation authorization) before it can
    /// be dispatched or retried.
    fn step_external_block_reason(
        &self,
        _engine: &crate::Engine,
        _resources: &crate::extension_runtime::WorkflowResources,
    ) -> Option<String> {
        None
    }

    /// Optional structured metadata for an externally blocked step so the
    /// workbench UI can offer one-click remediation (e.g. binding + signing
    /// a delegation authorization). A `block` object names any other kind of hold:
    /// `{"kind","code","human_required","guidance"}`.
    fn step_external_block_details(
        &self,
        _engine: &crate::Engine,
        _resources: &crate::extension_runtime::WorkflowResources,
    ) -> Option<Value> {
        None
    }

    /// Expand an explicitly requested draft from the current frozen inputs
    /// before schema checks and digesting. Advice never substitutes for validation.
    fn prepare_delivery_lint(
        &self,
        _resources: &crate::extension_runtime::WorkflowResources,
        _delivery_ref: &str,
        _value: &Value,
    ) -> Result<(Option<Value>, Vec<String>)> {
        Ok((None, Vec::new()))
    }

    /// Pure checks on a frozen output port, shared by authoring and sealing.
    fn validate_delivery_port(
        &self,
        _resources: &crate::extension_runtime::WorkflowResources,
        _port: &str,
        _value: &Value,
    ) -> Result<()> {
        Ok(())
    }

    /// Domain-specific static lint checks invoked during `spec.lint` so
    /// authors catch downstream gate/contract violations before submitting.
    fn lint_delivery(
        &self,
        _engine: &crate::Engine,
        _resources: &crate::extension_runtime::WorkflowResources,
        _delivery_ref: &str,
        _value: &Value,
    ) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// Only synchronous, single-record services can opt in. The record must
    /// be immutable once written and contain the exact service receipt.
    fn project_service_receipt_key(
        &self,
        _request: &crate::PlatformToolRequest,
    ) -> Option<crate::concurrency::ResourceKey> {
        None
    }

    /// Explicit opt-in for a local computation that first checks its durable
    /// receipt and otherwise seals the same content under a stable identity.
    /// A fingerprint must identify every implementation input. An absent or
    /// changed fingerprint never grants a second execution of a service.
    fn local_computation_fingerprint(
        &self,
        _request: &crate::PlatformToolRequest,
    ) -> Option<String> {
        None
    }

    /// Whether the service's own records and the kind of the error prove that this request,
    /// which `project_service` answered with `error`, left nothing behind.
    fn project_service_refused(
        &self,
        _engine: &crate::Engine,
        _request: &crate::PlatformToolRequest,
        _error: &devdesk_domain::Error,
    ) -> Result<bool> {
        Ok(false)
    }

    fn project_service(
        &self,
        _engine: &crate::Engine,
        _request: &crate::PlatformToolRequest,
    ) -> Result<serde_json::Value> {
        Err(devdesk_domain::err(
            "extension_unavailable",
            "当前运行端未配置项目服务",
        ))
    }

    fn read(
        &self,
        project: &str,
        handler: &str,
        input: serde_json::Value,
    ) -> Result<serde_json::Value>;

    /// Whether the package of `project` binds a handler to `hook` of the extension `group`.
    fn has_hook(&self, _project: &str, _group: &str, _hook: &str) -> Result<bool> {
        Ok(false)
    }

    /// A preflight may never authorize another activation of the package.
    fn project_package_revision(&self, _project: &str) -> Result<Option<(String, u64)>> {
        Ok(None)
    }

    /// Whether the package of `project` declared that it requires the extension `group`.
    fn extension_enabled(&self, _project: &str, _group: &str) -> Result<bool> {
        Ok(false)
    }

    /// One entry from this project's active package, never a saved selection.
    fn project_default(&self, _project: &str, _key: &str) -> Result<Option<Value>> {
        Ok(None)
    }

    /// Runs the handler bound to that hook; `None` when the package binds none.
    fn hook(
        &self,
        _project: &str,
        _group: &str,
        _hook: &str,
        _input: serde_json::Value,
    ) -> Result<Option<serde_json::Value>> {
        Ok(None)
    }

    /// A UTF-8 file of `collection` in that group with its digest; `None` when absent.
    fn resource(
        &self,
        _project: &str,
        _group: &str,
        _collection: &str,
        _key: &str,
    ) -> Result<Option<(String, String)>> {
        Ok(None)
    }

    fn workflow_binding(
        &self,
        _project: &str,
        _type_ref: &str,
        _workflow_ref: &str,
    ) -> Result<Option<crate::DomainWorkflowBinding>> {
        Ok(None)
    }

    /// Specification of one entity type declared by the active package of `project`.
    fn entity_type(&self, _project: &str, _type_ref: &str) -> Result<Option<DomainEntityTypeSpec>> {
        Ok(None)
    }
}

pub trait ToolExecutor: Send + Sync {
    fn validate_schema(&self, schema: &Value) -> Result<()>;
    fn validate_arguments(&self, schema: &Value, value: &Value) -> Result<()>;
    fn start(&self, invocation: &devdesk_domain::ToolInvocation) -> Result<()>;
    fn poll(
        &self,
        invocation: &devdesk_domain::ToolInvocation,
    ) -> Result<Option<devdesk_domain::ToolReceipt>>;
    /// Read the original durable receipt only; never start, stop or resend.
    fn inspect(
        &self,
        _invocation: &devdesk_domain::ToolInvocation,
    ) -> Result<Option<devdesk_domain::ToolReceipt>> {
        Err(err("unsupported", "工具执行器未实现只读回执核对"))
    }
    /// Execute a declared read-only reconciliation probe (`GET`/`HEAD` or read-only MCP)
    /// against the same bound integration without re-sending the original write side effect.
    fn reconcile_read_only(
        &self,
        _invocation: &devdesk_domain::ToolInvocation,
        _reconcile_tool: &devdesk_domain::ExternalTool,
        _reconcile_args: &Value,
    ) -> Result<Option<devdesk_domain::ToolReceipt>> {
        Ok(None)
    }
    /// True only after the original writer can no longer start or write.
    fn stop_for_retry(&self, _invocation: &devdesk_domain::ToolInvocation) -> Result<bool> {
        Err(err("unsupported", "此工具执行器无法验证原调用已停止"))
    }
    fn cancel(&self, invocation: &devdesk_domain::ToolInvocation) -> Result<()>;
    fn discover(
        &self,
        source: &devdesk_domain::IntegrationDefinition,
        binding: &devdesk_domain::IntegrationBinding,
        image: &str,
        permissions: &devdesk_domain::ExecutionPermissions,
    ) -> Result<Value>;
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerStop {
    pub operation_id: Id,
    pub writer_revoked: bool,
    pub mode: String,
    pub requires_successor: bool,
}

/// Installed by the Host after it opens its identity directory. Background
/// delivery has no request lease and must independently check a named grant.
pub type PeerAssignmentCheck = dyn Fn(&Value) -> Result<()> + Send + Sync;
#[derive(Default)]
pub struct PeerAssignments(pub std::sync::OnceLock<Box<PeerAssignmentCheck>>);

/// A replaceable set of execution providers shared by engines in one workspace.
/// Cloning preserves provider instances, including their connection and recovery state.
#[derive(Clone)]
pub struct ExecutionAdapters {
    pub harness: Arc<dyn Harness>,
    pub provider_gate: Arc<crate::ProviderGate>,
    pub extension_services:
        std::collections::HashMap<std::any::TypeId, Arc<dyn std::any::Any + Send + Sync>>,
}

impl ExecutionAdapters {
    pub fn new(harness: Arc<dyn Harness>) -> Self {
        Self {
            harness,
            provider_gate: Default::default(),
            extension_services: std::collections::HashMap::new(),
        }
    }

    pub fn with_service<T: Send + Sync + 'static>(mut self, service: Arc<T>) -> Self {
        self.extension_services
            .insert(std::any::TypeId::of::<T>(), service);
        self
    }

    pub fn set_service<T: Send + Sync + 'static>(&mut self, service: Arc<T>) {
        self.extension_services
            .insert(std::any::TypeId::of::<T>(), service);
    }

    pub fn service<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.extension_services
            .get(&std::any::TypeId::of::<T>())
            .and_then(|s| Arc::clone(s).downcast::<T>().ok())
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchivedWorkCache {
    NotRequired,
    Missing,
    Ready,
}

/// One OCC-versioned record persisted inside an extension's isolated namespace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtensionRecord {
    pub extension_id: String,
    pub key: String,
    pub value: Value,
    pub revision: u64,
    pub updated_at: i64,
}

/// Core OCC resource commits, idempotent replay, event tail, and identity port.
pub trait ResourceCommitStore: Send + Sync {
    fn namespace(&self) -> crate::concurrency::StoreNamespace {
        crate::concurrency::StoreNamespace::Engineering {
            project_id: self.project_id(),
        }
    }
    /// A bounded, committed resource batch; implementations must not restore history.
    fn read_resources(
        &self,
        _keys: &[crate::concurrency::ResourceKey],
    ) -> Result<Vec<crate::concurrency::ResourceSnapshot>> {
        Err(err("unsupported", "存储未实现资源读取"))
    }
    /// Replay a finite commit without loading business state or invoking its action.
    fn replay_commit(
        &self,
        _command_id: &str,
        _fingerprint: &str,
    ) -> Result<Option<crate::concurrency::CommitReceipt>> {
        Err(err("unsupported", "存储未实现有限提交回执查询"))
    }
    /// Core-prepared changes and every business read dependency commit atomically.
    fn commit_changes(
        &self,
        changes: &crate::concurrency::PreparedChangeSet,
    ) -> Result<crate::concurrency::CommitReceipt> {
        self.submit_changes(changes).map(|outcome| outcome.receipt)
    }
    /// Distinguish this call's new commit from a durable replay. Only the new
    /// claim may authorize an external attempt; replay requires observation.
    fn submit_changes(
        &self,
        _changes: &crate::concurrency::PreparedChangeSet,
    ) -> Result<crate::concurrency::CommitOutcome> {
        Err(err("unsupported", "存储未实现资源版本提交"))
    }
    /// Lookup through the same idempotency contract without creating a missing operation.
    fn replay(&self, id: &str, fingerprint: &str) -> Result<Option<Value>> {
        self.replay_commit(id, fingerprint)
            .map(|r| r.map(|r| r.result))
    }
    fn observe_query(&self, _stage: &'static str) -> Box<dyn QueryObservation> {
        Box::new(())
    }
    /// Reuse bounded resource reads only during one synchronous advisory query.
    /// A command must acquire its own authoritative facts after this scope ends.
    fn advisory_read_scope(&self) -> Box<dyn QueryObservation> {
        Box::new(())
    }
    /// Check and decode each stored body once during one synchronous observation. Bodies are
    /// named by their digest, so commands may use this too: revisions are still read anew.
    fn observation_bodies(&self) -> Box<dyn QueryObservation> {
        Box::new(())
    }
    /// Correlate native scheduling/processing stages without exposing tool arguments.
    fn observe_native_call(
        &self,
        _call_id: &str,
        stage: &'static str,
    ) -> Box<dyn QueryObservation> {
        self.observe_query(stage)
    }
    fn snapshot(&self) -> Result<ProjectState>;
    /// A scheduling invalidation token. Never a client resume position.
    fn scheduling_revision(&self) -> Result<u64> {
        self.event_cursor()
    }
    /// Whether nothing that was read has changed since. Stores compare versions only.
    fn unchanged(&self, reads: &crate::concurrency::ReadSet) -> Result<bool> {
        let keys = reads
            .versions()
            .iter()
            .map(|version| version.resource.clone())
            .collect::<Vec<_>>();
        let rows = self.read_resources(&keys)?;
        Ok(rows.len() == keys.len()
            && rows
                .iter()
                .zip(reads.versions())
                .all(|(row, read)| row.revision == read.revision))
    }
    /// Process-local invalidation for a scheduler cache, separate from SSE
    /// and durable commit cursors. None requires a fresh scan.
    fn hint_generation(&self) -> Option<u64> {
        None
    }
    /// The same for the stages that only act on a workflow, its steps and its manager. It stays
    /// while an Agent talks or a call it made is carried out.
    fn work_generation(&self) -> Option<u64> {
        self.hint_generation()
    }
    fn event_cursor(&self) -> Result<u64> {
        Ok(self.snapshot()?.events.last().map_or(0, |event| event.id))
    }
    fn event_hints_after(
        &self,
        cursor: u64,
        limit: usize,
    ) -> Result<Vec<crate::read_models::TailEvent>> {
        Ok(self
            .events_after(cursor, limit)?
            .into_iter()
            .map(|event| crate::read_models::TailEvent {
                event,
                omitted: false,
            })
            .collect())
    }
    fn events_after(&self, cursor: u64, limit: usize) -> Result<Vec<devdesk_domain::Event>> {
        Ok(self
            .snapshot()?
            .events
            .into_iter()
            .filter(|event| event.id > cursor)
            .take(limit.clamp(1, 100))
            .collect())
    }
    /// Weak listeners are invoked after commit and after releasing the store's locks.
    fn subscribe_changes(&self, _listener: std::sync::Weak<dyn Fn() + Send + Sync>) {}
    fn subscribe_scheduler(&self, listener: std::sync::Weak<dyn Fn() + Send + Sync>) {
        self.subscribe_changes(listener);
    }
    /// Offline test fixtures only; production commands use prepared resources.
    #[cfg(feature = "test-fixtures")]
    fn seed_fixture_state(
        &self,
        _key: Option<(&str, &str)>,
        _action: &mut dyn FnMut(&mut ProjectState) -> Result<Value>,
    ) -> Result<Value> {
        Err(err("read_only", "此存储不支持离线测试夹具写入"))
    }
    fn root(&self) -> String;
    fn project_id(&self) -> Option<String> {
        None
    }
}

/// Configuration catalog snapshots, source encoding/decoding, and standards views.
pub trait CatalogStore: ResourceCommitStore {
    /// Prepare the explicit factory reset, materializing execution evidence before
    /// removing its configuration sources. Ordinary publications remain immutable.
    fn prepare_configuration_reset(
        &self,
        _records: &devdesk_domain::ConfigurationRecords,
        _catalog_revision: u64,
    ) -> Result<crate::configuration_publication::ConfigurationPublication> {
        Err(err("unsupported", "存储未实现完全重置配置"))
    }
    /// Selected work adoption with optional history from the same read.
    fn work_configuration_view(
        &self,
        owner: &str,
        project: Option<&str>,
        include_history: bool,
    ) -> Result<Value> {
        crate::standards::work_configuration_view(
            &self.snapshot()?,
            owner,
            project,
            include_history,
        )
    }
    /// Standards comparison and usage only need catalog, owners and plan metadata.
    fn standard_work_snapshot(&self, _usage_ref: Option<&str>) -> Result<ProjectState> {
        self.snapshot()
    }
    /// One runtime record against exact immutable sources, without runtime history.
    fn encode_runtime_record(
        &self,
        _record: &devdesk_domain::ConfigurationRecord,
    ) -> Result<Value> {
        Err(err("unsupported", "存储未实现运行记录源编码"))
    }
    fn encode_configuration_record(
        &self,
        _catalog: &crate::ConfigurationCatalogSnapshot,
        _record: &devdesk_domain::ConfigurationRecord,
    ) -> Result<Value> {
        Err(err("unsupported", "存储未实现候选目录记录编码"))
    }
    fn encode_configuration_value(
        &self,
        _catalog: &crate::ConfigurationCatalogSnapshot,
        _value: &Value,
    ) -> Result<Value> {
        Err(err("unsupported", "存储未实现候选源值编码"))
    }
    fn restore_runtime_value(&self, _value: &Value) -> Result<Value> {
        Err(err("unsupported", "存储未实现有限运行事实源恢复"))
    }
    fn encode_runtime_value(&self, _value: &Value) -> Result<Value> {
        Err(err("unsupported", "存储未实现有限运行事实源编码"))
    }
    fn restore_runtime_record(&self, _value: &Value) -> Result<Value> {
        Err(err("unsupported", "存储未实现运行记录源恢复"))
    }
    /// Trusted task admission supplies an already validated exact renderer
    /// result. Persist its compact source descriptor and literal ledger body.
    fn encode_execution_task(&self, _task: &ConfiguredAgentTask) -> Result<(Value, String)> {
        Err(err("unsupported", "存储未实现显式任务源编码"))
    }
    /// An original coordinator command contains a validated renderer result,
    /// before a Turn exists. Encode its source without inventing a Turn/task.
    fn encode_workflow_input_intent(
        &self,
        _record: &devdesk_domain::ConfigurationRecord,
    ) -> Result<Value> {
        Err(err("unsupported", "存储未实现工作流输入意图源编码"))
    }
    /// Scalar invalidation clock; concrete stores must not restore catalog bodies here.
    /// Process-local token for detecting a change while assembling a page.
    fn catalog_generation(&self) -> Option<u64> {
        None
    }
    fn catalog_revision(&self) -> Result<u64> {
        Ok(self.configuration_snapshot()?.revision)
    }
    /// Adapters override this with a configuration-only, immutable cached read model.
    fn configuration_snapshot(&self) -> Result<Arc<crate::ConfigurationCatalogSnapshot>> {
        let state = self.snapshot()?;
        let ready = state
            .extension_table("extension_resources")
            .iter()
            .any(|w| w["affects_catalog"] == true);
        Ok(Arc::new(crate::ConfigurationCatalogSnapshot::new(
            crate::catalog_projection(&state),
            0,
            ready,
        )?))
    }
}

/// Domain entities, project metadata, experience directory, and work purge port.
pub trait EntityStore: Send + Sync {
    fn purge_domain_work(
        &self,
        _request: &Value,
        _external_cleanup: &dyn Fn(&Value) -> Result<()>,
    ) -> Result<Value> {
        Err(err("unsupported", "存储不支持永久删除领域工作"))
    }
    fn finish_domain_work_purges(
        &self,
        _external_cleanup: &dyn Fn(&Value) -> Result<()>,
    ) -> Result<()> {
        Ok(())
    }
    fn workspace_reading(&self, _params: &Value) -> Result<Value> {
        Err(err("unsupported", "存储未实现有界工作台读取"))
    }
    fn project_records(&self, _method: &str, _params: &Value) -> Result<Value> {
        Err(err("unsupported", "存储未实现有限项目资料读取"))
    }
    /// Operational pages are filtered before decoding exact records, without
    /// restoring an aggregate snapshot.
    fn operational_read(&self, _method: &str, _params: &Value) -> Result<Value> {
        Err(err("unsupported", "存储未实现运行记录分页"))
    }
    fn experience_headers(
        &self,
        _after: Option<&str>,
    ) -> Result<crate::read_models::ExperienceHeaderPage> {
        Err(err("unsupported", "存储未实现经验目录版本分页"))
    }
    fn experience_directory_source(
        &self,
        _id: &str,
    ) -> Result<Option<crate::read_models::ExperienceDirectorySource>> {
        Err(err("unsupported", "存储未实现有界经验目录来源"))
    }
    /// A page of the project's domain entities of certain types, in the order of their
    /// storage keys and after the given key, each with the workflow state of its owner.
    fn domain_entity_page(
        &self,
        _query: &crate::read_models::DomainEntityQuery,
    ) -> Result<crate::read_models::DomainEntityPage> {
        Err(err("unsupported", "存储未实现领域对象分页"))
    }
    fn project_metadata(&self) -> Result<devdesk_domain::Project> {
        Err(err("unsupported", "存储未实现项目元数据读取"))
    }
}

/// Bounded workflow, orchestration, conversation, and archive read-model port.
pub trait WorkflowReadStore: Send + Sync {
    fn orchestration_summary(
        &self,
        _query: &crate::read_models::ControllerQuery,
    ) -> Result<crate::read_models::OrchestrationSummary> {
        Err(err("unsupported", "存储未实现经理摘要读取"))
    }
    fn orchestration_history(&self, _root: &str, _before: Option<u64>) -> Result<Value> {
        Err(err("unsupported", "存储未实现经理历史读取"))
    }
    fn orchestration_history_member(&self, _root: &str, _id: &str) -> Result<bool> {
        Err(err("unsupported", "存储未实现历史决定归属读取"))
    }
    fn workflow_driver_summary(
        &self,
        _id: &str,
    ) -> Result<crate::read_models::WorkflowDriverSummary> {
        Err(err("unsupported", "存储未实现驱动摘要读取"))
    }
    fn workflow_reason(&self, _id: &str, _execution: Option<&str>) -> Result<Value> {
        Err(err("unsupported", "存储未实现工作流原因正文读取"))
    }
    fn workflow_decision(&self, _id: &str) -> Result<crate::read_models::DecisionDetail> {
        Err(err("unsupported", "存储未实现确切决定读取"))
    }
    fn workflow_decision_context(
        &self,
        _instance: &str,
        _execution: Option<&str>,
    ) -> Result<crate::read_models::DecisionContext> {
        Err(err("unsupported", "存储未实现有界审批展示依据"))
    }
    fn workflow_management_summary(
        &self,
        _id: &str,
        _child_offset: u64,
    ) -> Result<crate::read_models::WorkflowManagementSummary> {
        Err(err("unsupported", "存储未实现流程管理摘要"))
    }
    fn workflow_progress(
        &self,
        _id: &str,
        _stage_offset: u64,
    ) -> Result<crate::read_models::WorkflowProgress> {
        Err(err("unsupported", "存储未实现工作流阶段进度"))
    }
    fn workflow_detail(
        &self,
        _query: &crate::read_models::WorkflowDetailQuery,
    ) -> Result<Option<crate::read_models::WorkflowDetailFacts>> {
        Err(err("unsupported", "存储未实现有界流程详情"))
    }
    fn execution_task_detail(&self, _turn: &str) -> Result<Option<Value>> {
        Err(err("unsupported", "存储未实现精确冻结任务读取"))
    }
    fn conversation_query(&self, _method: &str, _params: &Value) -> Result<Value> {
        Err(err("unsupported", "存储未实现有限会话读取"))
    }
    fn workflow_reading(
        &self,
        _view: crate::read_models::WorkflowReadingView,
        _params: &Value,
    ) -> Result<Value> {
        Err(err("unsupported", "存储未实现流程范围内的有界读取"))
    }
    fn execution_workspace(
        &self,
        _query: &crate::read_models::ExecutionWorkspaceQuery,
    ) -> Result<crate::read_models::ExecutionWorkspace> {
        Err(err("unsupported", "存储未实现执行工作台摘要"))
    }
    fn maintain_terminal_history(&self) -> Result<()> {
        Ok(())
    }
    fn archived_work_cache(&self, _work_id: &str, _prepare: bool) -> Result<ArchivedWorkCache> {
        Ok(ArchivedWorkCache::NotRequired)
    }
}

pub struct QueuedConversation {
    pub id: Id,
    pub role: Id,
    pub improvement: bool,
}

/// Bounded runtime scheduling hints, conversation/tool/intent queue pages, and runtime facts.
pub trait RuntimeQueueStore: ResourceCommitStore {
    /// None is unknown, never an admission grant.
    fn confirmed_writers(&self) -> Option<usize> {
        None
    }
    fn active_conversation_count(&self) -> Result<usize> {
        let state = self.snapshot()?;
        Ok(state
            .turns
            .iter()
            .filter(|turn| {
                turn.status != devdesk_domain::TurnStatus::Queued
                    && turn.status.active()
                    && state.executions.iter().any(|execution| {
                        execution.session_id == turn.session_id && !execution.writer_revoked
                    })
            })
            .count())
    }
    fn scheduling_hints(&self) -> Result<crate::read_models::SchedulingHints> {
        Ok(crate::read_models::SchedulingHints {
            next_wake_ms: None,
            stages: crate::SchedulingStage::ALL.to_vec(),
            pending: self.has_pending_work()?,
            live: self
                .snapshot()?
                .projects
                .iter()
                .all(|project| project.execution_mode == "live"),
            running_conversations: self.active_conversation_count()?,
        })
    }
    fn scheduling_hints_at(
        &self,
        _clock: &devdesk_domain::ExecutionClockAnchor,
    ) -> Result<crate::read_models::SchedulingHints> {
        self.scheduling_hints()
    }
    fn has_pending_work(&self) -> Result<bool> {
        Ok(true)
    }
    /// Advisory lookup for one durable native call; authorization is checked by its executor.
    fn native_platform_tool_prepared(&self, _id: &str) -> Result<bool> {
        Ok(true)
    }
    fn has_pending_tool_calls(&self) -> Result<bool> {
        Ok(true)
    }
    fn tool_call_page(&self, _after: Option<&str>) -> Result<crate::tool_calls::ToolCallPage> {
        Err(err("unsupported", "存储未实现工具调用分页"))
    }
    fn tool_call_facts(&self, _id: &str) -> Result<crate::tool_calls::ToolCallFacts> {
        Err(err("unsupported", "存储未实现工具调用有限上下文"))
    }
    fn provider_tool_intent_page(
        &self,
        _after: Option<&str>,
    ) -> Result<crate::tool_calls::ToolCallPage> {
        Err(err("unsupported", "存储未实现原生工具创建意图分页"))
    }
    fn provider_poll_page(&self, _after: Option<&str>) -> Result<crate::tool_calls::ToolCallPage> {
        Err(err("unsupported", "存储未实现原生观察交接分页"))
    }
    fn conversation_capture_page(
        &self,
        _after: Option<&str>,
    ) -> Result<crate::tool_calls::ToolCallPage> {
        Err(err("unsupported", "存储未实现完成会话捕获分页"))
    }
    fn conversation_capture_facts(
        &self,
        _session: &Session,
        _turn: &str,
        _terminal: &str,
        _worker_boundary: u64,
    ) -> Result<crate::ConversationCaptureFacts> {
        Err(err("unsupported", "存储未实现有界会话捕获事实"))
    }
    fn conversation_input_facts(
        &self,
        _session: &Session,
        _through_turn: Option<&str>,
    ) -> Result<crate::ConversationCaptureFacts> {
        Err(err("unsupported", "存储未实现输入前有界上下文事实"))
    }
    fn conversation_page(
        &self,
        _queued: bool,
        _after: Option<&str>,
    ) -> Result<crate::tool_calls::ToolCallPage> {
        Err(err("unsupported", "存储未实现会话轮询分页"))
    }
    /// Scheduling hints only. The opening transaction revalidates the actual owner.
    fn queued_conversations(&self, ids: &[Id]) -> Result<Vec<QueuedConversation>> {
        Ok(ids
            .iter()
            .map(|id| QueuedConversation {
                id: id.clone(),
                role: String::new(),
                improvement: false,
            })
            .collect())
    }
    fn conversation_runtime_facts(
        &self,
        _turn: &str,
    ) -> Result<Option<crate::ConversationRuntimeFacts>> {
        Err(err("unsupported", "存储未实现有界会话运行事实"))
    }
    fn conversation_answers_pending(
        &self,
        _turn: &str,
    ) -> Result<Vec<devdesk_domain::PendingInteraction>> {
        Err(err("unsupported", "存储未实现待返回交互分页"))
    }
    fn conversation_start_source(&self, _turn: &str) -> Result<crate::ConversationStartSource> {
        Err(err("unsupported", "存储未实现冻结会话派发事实"))
    }
    fn context_call_page(&self, _after: Option<&str>) -> Result<crate::tool_calls::ToolCallPage> {
        Err(err("unsupported", "存储未实现上下文调用分页"))
    }
    fn context_call_facts(&self, _id: &str) -> Result<crate::ContextCallFacts> {
        Err(err("unsupported", "存储未实现上下文调用原生事实"))
    }
    /// The tools one session used, with how many calls succeeded and failed.
    fn session_tool_use(&self, _session: &str) -> Result<Vec<(String, u64, u64)>> {
        Ok(vec![])
    }
    /// Finite runtime work index, never a configuration or project snapshot.
    fn runtime_record_page(
        &self,
        _kind: &str,
        _status: &str,
        _after: Option<&str>,
    ) -> Result<crate::tool_calls::ToolCallPage> {
        Err(err("unsupported", "存储未实现运行记录有界分页"))
    }
    fn runtime_record_page_at(
        &self,
        kind: &str,
        status: &str,
        after: Option<&str>,
        _clock: &devdesk_domain::ExecutionClockAnchor,
    ) -> Result<crate::tool_calls::ToolCallPage> {
        self.runtime_record_page(kind, status, after)
    }
    fn workflow_intent_page(&self, _after: Option<&str>) -> Result<crate::WorkflowIntentPage> {
        Err(err("unsupported", "存储未实现待执行意图分页"))
    }
    fn workflow_intent_facts(
        &self,
        _id: &str,
        _runnable_only: bool,
    ) -> Result<Option<crate::WorkflowIntentFacts>> {
        Err(err("unsupported", "存储未实现工作流意图有限事实"))
    }
    fn workflow_intent_active(&self, _id: &str, _revision: Option<u64>) -> Result<bool> {
        Err(err("unsupported", "存储未实现工作流意图资格读取"))
    }
    /// Native step and ancestor witnesses; no partial business state.
    fn workflow_tool_facts(
        &self,
        _authority: &crate::tool_calls::WorkflowToolAuthority,
        _project: &str,
    ) -> Result<crate::tool_calls::WorkflowToolFacts> {
        Err(err("unsupported", "存储未实现工具步骤资格上下文"))
    }
}

/// Isolated OCC-versioned persistent state namespace for L1 platform extensions.
pub trait ExtensionStateStore: Send + Sync {
    fn extension_state_get(
        &self,
        _extension_id: &str,
        _key: &str,
    ) -> Result<Option<ExtensionRecord>> {
        Err(err("unsupported", "存储未实现扩展状态读取"))
    }
    fn extension_state_put(
        &self,
        _extension_id: &str,
        _key: &str,
        _expected_revision: Option<u64>,
        _value: &Value,
    ) -> Result<ExtensionRecord> {
        Err(err("unsupported", "存储未实现扩展状态写入"))
    }
    fn extension_state_delete(
        &self,
        _extension_id: &str,
        _key: &str,
        _expected_revision: Option<u64>,
    ) -> Result<bool> {
        Err(err("unsupported", "存储未实现扩展状态删除"))
    }
    /// Most recently updated records in a namespace. The limit applies after ordering.
    fn extension_state_recent(
        &self,
        _extension_id: &str,
        _prefix: Option<&str>,
        _limit: usize,
    ) -> Result<Vec<ExtensionRecord>> {
        Err(err("unsupported", "存储未实现近期扩展状态查询"))
    }
    fn extension_state_list(
        &self,
        _extension_id: &str,
        _prefix: Option<&str>,
        _limit: usize,
    ) -> Result<Vec<ExtensionRecord>> {
        Err(err("unsupported", "存储未实现扩展状态列举"))
    }
}

/// Composite domain-neutral store facade combining the 6 orthogonal store port traits.
/// New code and L1 extensions should depend only on the narrow port trait(s) they require.
pub trait ProjectStore:
    ResourceCommitStore
    + CatalogStore
    + EntityStore
    + WorkflowReadStore
    + RuntimeQueueStore
    + ExtensionStateStore
    + Send
    + Sync
{
}

impl<T> ProjectStore for T where
    T: ResourceCommitStore
        + CatalogStore
        + EntityStore
        + WorkflowReadStore
        + RuntimeQueueStore
        + ExtensionStateStore
        + Send
        + Sync
{
}
/// Synchronous query scope supplied by an outer diagnostics adapter.
pub trait QueryObservation {}
impl QueryObservation for () {}
pub trait MaterialReader: std::io::Read + std::io::Seek {}
impl<T: std::io::Read + std::io::Seek> MaterialReader for T {}

pub trait ArtifactStore: Send + Sync {
    /// Digest and earliest observation time of this process image. Without this
    /// witness a successful call alone cannot prove the running Host revision.
    fn host_image(&self) -> Option<(&'static str, u64)> {
        None
    }
    /// Authenticate detached evidence against a public key frozen by the operator.
    fn verify_signature(&self, _key: &str, _message: &[u8], _signature: &str) -> Result<()> {
        Err(err("unsupported", "产物存储没有签名核验能力"))
    }
    /// Authenticate the bytes against their actual container and return a canonical media type.
    fn material_type(&self, _name: &str, _bytes: &[u8]) -> Result<String> {
        Err(err("unsupported", "存储未提供材料类型检查"))
    }
    /// Only Engine::read_material may call this after checking the current grant.
    fn read_binary(&self, _artifact: &Artifact) -> Result<Vec<u8>> {
        Err(err("unsupported", "存储未提供二进制材料读取"))
    }
    /// Read a bounded interval of a resident binary. The caller verifies
    /// the sealed block digests. None requests verified full-body fallback.
    fn read_binary_blocks(
        &self,
        _artifact: &Artifact,
        _size: u64,
        _offset: u64,
        _length: usize,
    ) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
    /// Verify the complete size and digest before deduplication or replay.
    /// Returns digests for the independently verifiable 1 MiB intervals.
    fn verify_upload(
        &self,
        _pin: &devdesk_domain::MaterialRef,
        _source: &mut dyn MaterialReader,
    ) -> Result<Vec<String>> {
        Err(err("unsupported", "存储未提供流式校验"))
    }
    fn upload_type(&self, _name: &str, _source: &mut dyn MaterialReader) -> Result<String> {
        Err(err("unsupported", "存储未提供流式类型检查"))
    }
    fn seal_upload(
        &self,
        _seal: &devdesk_domain::ArtifactSeal,
        _source: &mut dyn MaterialReader,
    ) -> Result<Artifact> {
        Err(err("unsupported", "存储未提供流式封存"))
    }
    fn seal_binary(&self, _seal: &devdesk_domain::ArtifactSeal, _bytes: &[u8]) -> Result<Artifact> {
        Err(err("unsupported", "存储未提供二进制封存"))
    }
    fn seal_prepared(&self, _seal: &devdesk_domain::ArtifactSeal, _body: &str) -> Result<Artifact> {
        Err(err("unsupported", "产物存储未提供预分配身份封存"))
    }
    /// Read and authenticate this exact preallocated identity. Missing bytes
    /// are distinct from an unreadable file or an observed hash mismatch.
    fn inspect_prepared(&self, _seal: &devdesk_domain::ArtifactSeal) -> Result<Option<Artifact>> {
        Err(err("unsupported", "产物存储未提供原身份封存核对"))
    }
    fn seal_scoped(
        &self,
        _owner: &MaterialOwner,
        _category: &str,
        _body: &str,
    ) -> Result<Artifact> {
        Err(err("unsupported", "ArtifactStore 未提供作用域产物封存"))
    }
    fn seal(
        &self,
        feature: &str,
        task: Option<&str>,
        category: &str,
        body: &str,
    ) -> Result<Artifact>;
    fn read(&self, artifact: &Artifact) -> Result<Vec<u8>>;
    fn retire_protocol_copy(
        &self,
        _execution: &devdesk_domain::RuntimeExecution,
        _artifact: &Artifact,
    ) -> Result<()> {
        Ok(())
    }
}

/// Environment operations used while core assembles and verifies a Session binding.
pub trait SessionResources {
    fn shared_store(&self) -> &dyn ProjectStore;
    fn architecture(&self) -> String;
    fn prepare_harness(
        &self,
        record: &devdesk_domain::ConfigurationRecord,
        resource: &devdesk_domain::ConfigurationRecord,
    ) -> Result<devdesk_domain::RuntimeInstallation>;
    fn compose_recipe(
        &self,
        record: &devdesk_domain::ConfigurationRecord,
        resource: &devdesk_domain::ConfigurationRecord,
    ) -> Result<devdesk_domain::ExecutionRecipe>;
    fn installations(&self) -> Result<Vec<devdesk_domain::RuntimeInstallation>>;
    fn ensure_runtime(
        &self,
        provider: devdesk_domain::HarnessProvider,
        preferred: Option<&str>,
    ) -> Result<devdesk_domain::RuntimeInstallation>;
    fn runtime_verified(&self, id: &str) -> Result<bool>;
    fn installation_recipe(&self, installation: &devdesk_domain::RuntimeInstallation) -> String;
    fn validate_installation(
        &self,
        installation: &devdesk_domain::RuntimeInstallation,
    ) -> Result<()>;
    fn verify_permissions(
        &self,
        state: &ProjectState,
        lock: &devdesk_domain::VersionedPermissionLock,
        installation: &devdesk_domain::RuntimeInstallation,
    ) -> Result<()>;
    fn compile_permissions(
        &self,
        state: &ProjectState,
        lock: &devdesk_domain::VersionedPermissionLock,
        scope: Option<devdesk_domain::ExecutionScope>,
    ) -> Result<devdesk_domain::ExecutionPermissions>;
    fn adapter_identity(&self, provider: devdesk_domain::HarnessProvider) -> String;
    fn credential_reference(
        &self,
        provider: devdesk_domain::HarnessProvider,
        connection: Option<&devdesk_domain::ModelConnection>,
        state: &ProjectState,
    ) -> Result<Option<String>>;
    fn model_profile_digest(
        &self,
        provider: devdesk_domain::HarnessProvider,
        connection: &devdesk_domain::ModelConnection,
        model: &str,
        credential_ref: Option<&str>,
    ) -> Result<String>;
    fn runtime_digest(
        &self,
        agent: &devdesk_domain::Definition,
        binding: &devdesk_domain::RuntimeBinding,
    ) -> Result<String>;
}

/// Application-level ID and time sources; domain only consumes their values.
pub trait ApplicationEnvironment: Send + Sync {
    fn allocate_id(&self) -> String;
    fn unix_millis(&self) -> u64;
    /// An optional process identity and monotonic counter for deterministic budgets.
    fn monotonic_clock(&self) -> Option<(Id, u64)> {
        None
    }
}

/// Read-only project inventory and pure backend feasibility; adapters provide environment facts.
pub trait ProjectInventory: Send + Sync {
    fn configuration_catalogs(&self) -> Result<Vec<Arc<crate::ConfigurationCatalogSnapshot>>>;
    fn runtime_facts(&self) -> Result<Value> {
        Ok(serde_json::json!({"available":false}))
    }
}
pub trait ConfigurationBackend: Send + Sync {
    fn prepare_permission_binding(&self, state: &ProjectState, change: &Value) -> Result<Value>;
}
