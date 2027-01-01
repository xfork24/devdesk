//! Executable L1 Platform Extension SPI.
//!
//! Built-in and third-party L1 host extensions register descriptors, tool
//! executors/reconcilers, background tick stages, RPC handlers, workspace lease
//! providers, provided workflow inputs, connection validators, and entity purge
//! hooks through this module without modifying `devdesk-core`.
use crate::{
    CatalogStore, ConfigurationBundle, CoreInputProvider, EntityStore, ExtensionDescriptor,
    ExtensionStateStore, PlatformToolRequest, ProjectStore, ResourceCommitStore,
    concurrency::{ReadSet, ResourceChange, ResourceSnapshot, ResourceVersion},
    ports::{ArtifactStore, DomainReader, FrozenResourceLease},
};
use devdesk_domain::{
    ConfigurationRecord, ErrorCode, Id, Result, Session, StepDefinition, StepExecution, err_code,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, RwLock},
};

/// A place in an Agent prompt that registered extensions may contribute to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptSlot {
    /// Platform observation context rendered into the step's runtime context.
    StepObservation,
    /// The step's rendered input document.
    StepInput,
}

/// What a step of a delivery workflow's evidence contract is for, in terms the kernel
/// understands. The workflow names its evidence sources freely; the extension that
/// owns the verifier says which name plays which purpose (`EngineExtension::evidence_role`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EvidencePurpose {
    /// The check of the candidate before it is offered for publication.
    CandidateCheck,
    /// The candidate's advisory run, whose result informs but does not gate.
    CandidateAdvisory,
    /// The step that publishes the reviewed candidate to its target.
    Publication,
    /// The check that runs on the target after publication.
    PostPublicationCheck,
    /// The review that approves what gets published.
    Review,
    /// The independent pass that confirms the check authored for the candidate holds.
    IndependentPass,
}

/// The workflow step that plays `purpose`, as declared by the registered extensions.
pub fn delivery_evidence_step(
    document: &devdesk_domain::WorkflowDefinition,
    purpose: EvidencePurpose,
) -> Option<&str> {
    registered_engine_extensions()
        .iter()
        .filter_map(|extension| extension.evidence_role(purpose))
        .find_map(|role| document.delivery_evidence_step(role))
}

/// Like [`delivery_evidence_step`], failing with `configuration_required` when absent.
pub fn require_delivery_evidence_step(
    document: &devdesk_domain::WorkflowDefinition,
    purpose: EvidencePurpose,
) -> Result<&str> {
    delivery_evidence_step(document, purpose).ok_or_else(|| {
        devdesk_domain::err(
            "configuration_required",
            format!("缺少冻结的交付证据 {purpose:?}"),
        )
    })
}

/// Whether the workflow publishes a candidate to a target (so a stale target can be refreshed).
pub fn publishes_candidate(document: &devdesk_domain::WorkflowDefinition) -> bool {
    delivery_evidence_step(document, EvidencePurpose::Publication).is_some()
}

/// Neutral facts the kernel offers to `EngineExtension::contribute_prompt`.
pub struct PromptFacts<'a> {
    pub execution: &'a StepExecution,
    /// The step authors a recipe that a later tool step runs as an independent check.
    pub authors_independent_check: bool,
    /// Operator-supplied guidance for that authoring, as `(sha256, text)`.
    pub check_authoring_guidance: Option<(String, String)>,
}

/// Authorized access to sealed materials. Reads check the current grant and the pinned digest;
/// writes seal the bytes under the caller's isolation key, so retrying the same bytes yields the
/// same material. An extension still decides which materials one call may name or write.
pub trait MaterialAccess: Send + Sync {
    fn read_material(&self, reference: &devdesk_domain::MaterialRef) -> Result<Vec<u8>>;
    fn seal_material(
        &self,
        project: &str,
        name: &str,
        purpose: &str,
        isolation: &str,
        bytes: &[u8],
    ) -> Result<devdesk_domain::MaterialRef>;
}

/// Bounded, domain-neutral kernel context passed into L1 extension callbacks.
pub struct ExtensionContext<'a> {
    pub materials: Option<&'a dyn MaterialAccess>,
    pub store: &'a dyn ProjectStore,
    pub artifacts: &'a dyn ArtifactStore,
    pub domain_reader: Option<&'a dyn DomainReader>,
    pub project_id: Option<&'a str>,
    pub host_root: Option<&'a Path>,
}

impl<'a> ExtensionContext<'a> {
    pub fn commits(&self) -> &'a dyn ResourceCommitStore {
        self.store
    }

    pub fn catalog(&self) -> &'a dyn CatalogStore {
        self.store
    }

    pub fn entities(&self) -> &'a dyn EntityStore {
        self.store
    }

    pub fn state(&self) -> &'a dyn ExtensionStateStore {
        self.store
    }

    pub fn host_root_path(&self) -> PathBuf {
        self.host_root
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(self.store.root()))
    }
}

/// Prepared execution plan returned by an L1 extension before the kernel
/// persists an immutable `platform_effect_intent` under OCC.
#[derive(Clone, Debug, Default)]
pub struct ExtensionToolPlan {
    pub plan: Value,
    pub read_set: ReadSet,
    pub changes: Vec<ResourceChange>,
}

/// Result of executing an L1 extension platform tool once authorized by OCC.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ExtensionToolResult {
    Completed(Value),
    Pending,
}

/// Result of read-only reconciliation for an in-flight or unknown L1 tool effect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ExtensionReconcileOutcome {
    Completed(Value),
    Pending,
    Unknown(String),
}

/// What an Agent container really offers, as the Host is about to start it.
pub struct EnvironmentFacts<'a> {
    /// The mounted workspace, or none when the session received no files.
    pub workspace: Option<&'a FrozenResourceLease>,
    /// The Agent has a command shell.
    pub shell: bool,
    /// Its commands can create files outside the workspace.
    pub temporary_files: bool,
    /// Guidance `prepare_private_scratch` returned for this session.
    pub private_scratch: Option<&'a str>,
}

/// Executable L1 host extension contract.
pub trait PlatformExtension: Send + Sync {
    /// Stable extension identifier (for example `"sample.workspace"` or `"core.workspace"`).
    fn id(&self) -> &str;

    /// Extension group descriptors to publish into `PlatformRegistry`.
    fn descriptors(&self) -> Vec<ExtensionDescriptor>;

    /// Statements about a session's environment in this extension's own terms,
    /// keyed by subject. The kernel never words them.
    fn describe_environment(&self, _facts: &EnvironmentFacts<'_>) -> Vec<(&'static str, Value)> {
        Vec::new()
    }

    /// Identifies the approved executable behind a persisted platform intent.
    fn execution_revision(&self) -> Option<&str> {
        None
    }

    /// Optional dynamic provider published with its core-input descriptor.
    fn core_input_provider(self: Arc<Self>, _name: &str) -> Option<Arc<dyn CoreInputProvider>> {
        None
    }

    /// Optional dynamic provider owned by this version of an extension group.
    fn workspace_provider(
        self: Arc<Self>,
        _reference: &str,
    ) -> Option<Arc<dyn WorkspaceLeaseProvider>> {
        None
    }

    /// A delegated delivery may promise versioned source for a managed SDK build.
    /// Only the owning extension verifies its platform receipts and exports bytes.
    fn provides_package_source(&self, _entry: &str) -> bool {
        false
    }
    fn check_package_source(&self, _configuration: &Value) -> Result<()> {
        Err(err_code(ErrorCode::ExtensionUnavailable, "未配置制品来源"))
    }
    /// New work for `project` starts from the platform's recorded source head.
    /// A signed baseline that differs can only fail later, so refuse it up front.
    fn verify_start_head(
        &self,
        _engine: &crate::Engine,
        _project: &str,
        _baseline: &str,
    ) -> Result<()> {
        Ok(())
    }
    /// Refuses `project` when it already works in another place than the one the
    /// delegating run `root` prepared.
    fn check_receiver(
        &self,
        _source: &crate::Engine,
        _root: &str,
        _target: &crate::Engine,
        _project: &str,
    ) -> Result<()> {
        Ok(())
    }
    /// Where the work of this project is delivered, or null while nothing says so.
    fn delivery_connection(&self, engine: &crate::Engine) -> Result<Value> {
        Ok(engine
            .store
            .project_metadata()?
            .connection
            .unwrap_or_default())
    }
    /// Makes `project` work in the place the delegating run `root` prepared. `false`
    /// while that is still under way.
    fn prepare_receiver(
        &self,
        _source: &crate::Engine,
        _root: &str,
        _target: &crate::Engine,
        _project: &str,
    ) -> Result<bool> {
        Ok(true)
    }
    fn verify_baseline(&self, _receipt: &Value, _revision: &str) -> Result<()> {
        Err(err_code(
            ErrorCode::ExtensionUnavailable,
            "未配置开发起点核验",
        ))
    }
    /// Exact regular files at a frozen candidate, without materializing a workspace.
    fn candidate_files(
        &self,
        _root: &Path,
        _project: &str,
        _revision: &str,
    ) -> Result<std::collections::BTreeSet<String>> {
        Err(err_code(
            ErrorCode::ExtensionUnavailable,
            "未配置候选文件清单",
        ))
    }
    fn export_candidate(
        &self,
        _root: &Path,
        _project: &str,
        _revision: &str,
        _directory: &str,
        _destination: &Path,
    ) -> Result<Value> {
        Err(err_code(ErrorCode::ExtensionUnavailable, "未配置候选导出"))
    }
    fn export_package_source(
        &self,
        _root: &Path,
        _engine: &crate::Engine,
        _ticket: &Value,
        _report: &Value,
        _directory: &str,
        _destination: &Path,
    ) -> Result<Value> {
        Err(err_code(ErrorCode::ExtensionUnavailable, "未配置制品来源"))
    }

    /// Read-only: whether `revision` is still part of the published head of the project's
    /// delivery target, named by its connection. Evidence only; it never changes the remote
    /// or the local copy.
    fn verify_published_revision(
        &self,
        _root: &Path,
        _project: &str,
        _connection: &Value,
        _revision: &str,
    ) -> Result<Value> {
        Err(err_code(
            ErrorCode::ExtensionUnavailable,
            "未配置发布头核验",
        ))
    }

    /// RPC names advertised by a dynamically installed extension.
    fn declared_rpc_methods(&self) -> &[String] {
        &[]
    }

    /// Whether to schedule ticks without a runnable operation in the ledger.
    fn has_periodic_tick(&self) -> bool {
        false
    }

    /// Optional kernel-bundled configuration catalog records owned by this extension.
    fn configuration_bundle(&self) -> Option<ConfigurationBundle> {
        None
    }

    /// Preflight and freeze an execution plan before the kernel grants an external effect.
    fn prepare_tool(
        &self,
        _ctx: &ExtensionContext<'_>,
        request: &PlatformToolRequest,
    ) -> Result<ExtensionToolPlan> {
        Ok(ExtensionToolPlan {
            plan: request.arguments.clone(),
            read_set: ReadSet::default(),
            changes: Vec::new(),
        })
    }

    /// Execute the frozen plan once the kernel's OCC effect intent is durable.
    fn execute_tool(
        &self,
        _ctx: &ExtensionContext<'_>,
        request: &PlatformToolRequest,
        _plan: &Value,
    ) -> Result<ExtensionToolResult> {
        Err(err_code(
            ErrorCode::Unsupported,
            format!(
                "扩展 {} 未实现工具处理器 {}",
                self.id(),
                request.definition.qualified_name
            ),
        ))
    }

    /// Read-only inspection/reconciliation for an already-authorized tool effect.
    /// Implementations must never trigger a fresh side effect here.
    fn reconcile_tool(
        &self,
        _ctx: &ExtensionContext<'_>,
        _request: &PlatformToolRequest,
        _plan: &Value,
    ) -> Result<ExtensionReconcileOutcome> {
        Ok(ExtensionReconcileOutcome::Unknown(format!(
            "扩展 {} 未实现只读核对",
            self.id()
        )))
    }

    /// Optional local text-recognition model offered to the platform's material
    /// processing (`recognize`): `{kind, provider, model, endpoint, prompt}`. The
    /// endpoint is a loopback model service; crops never leave the machine this way.
    fn text_recognition(&self) -> Option<Value> {
        None
    }

    /// Optional background scheduling tick. Returns `true` if work made progress.
    fn tick_stage(&self, _ctx: &ExtensionContext<'_>) -> Result<bool> {
        Ok(false)
    }

    /// Returns `true` if this extension handles `method` via `dispatch_rpc`.
    fn owns_rpc(&self, _method: &str) -> bool {
        false
    }

    /// Optional extension-owned RPC handler. Return `Ok(None)` if method is not owned.
    fn dispatch_rpc(
        &self,
        _ctx: &ExtensionContext<'_>,
        _method: &str,
        _params: Value,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    /// Optional startup authentication check/preparation for external extension credentials.
    fn prepare_authentication(&self, _root: &Path, _required: bool) -> Result<()> {
        Ok(())
    }

    /// Optional interactive credential authorization hook for `--authorize-credential <reference>`.
    /// Returns `Ok(true)` if this extension handled the reference.
    fn authorize_credential(&self, _dataset: &Path, _reference: &str) -> Result<bool> {
        Ok(false)
    }

    /// Validates an opaque project connection payload for packages requiring this extension.
    fn validate_connection(&self, _connection: &Value) -> Result<()> {
        Ok(())
    }

    /// Optional normalized `(resource_identity, target_ref)` extracted from an opaque project
    /// connection payload for reuse/deduplication when a package declares this extension.
    fn normalize_connection(&self, _connection: &Value) -> Result<Option<(String, String)>> {
        Ok(None)
    }

    /// Resolves a declared `ProvidedInput` for a workflow starting in a project.
    fn resolve_provided_input(
        &self,
        _ctx: &ExtensionContext<'_>,
        _input_name: &str,
        _project_configuration: &Value,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    /// Cleanup hook invoked when a domain work entity is permanently purged.
    fn on_entity_purge(&self, _ctx: &ExtensionContext<'_>, _request: &Value) -> Result<()> {
        Ok(())
    }

    /// Environment variable names that must be scrubbed from sandboxed child processes.
    fn scrubbed_env_vars(&self) -> &'static [&'static str] {
        &[]
    }

    /// Returns `true` if a persisted operation journal entry of `kind` and JSON `body`
    /// belongs to any of the work `owners`.
    fn matches_owned_journal(
        &self,
        _kind: &str,
        _body: &Value,
        _owners: &std::collections::BTreeSet<&str>,
    ) -> bool {
        false
    }
}

/// Multi-slot workspace lease materializer keyed by extension reference
/// (for example `"sample.workspace/1"` or `"core.workspace/1"`).
/// Where a container shows the [`WorkspaceHistory`] of its workspace.
pub const WORKSPACE_HISTORY_MOUNT: &str = "/opt/devdesk/workspace-history";

/// How a writable workspace came to be what it is, for the writer to compare its work with what
/// the task started from. It is a copy of its own: nothing read back from it, no credential or
/// remote in it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceHistory {
    /// The protected path of the workspace that leads to it, and what that path then says.
    pub leaf: String,
    pub pointer: String,
    pub directory: PathBuf,
    /// What the Agent is told about it.
    pub guide: String,
}

pub trait WorkspaceLeaseProvider: Send + Sync {
    /// Extension reference matching `FrozenResourceSource::ExtensionWorkspace.extension`.
    fn extension_id(&self) -> &str;

    /// Materializes a read-only workspace view inside `metadata_dir` and returns the mount path.
    fn mount_read_only(
        &self,
        root: &Path,
        lease: &FrozenResourceLease,
        payload: &Value,
        metadata_dir: &Path,
    ) -> Result<PathBuf>;

    /// Validates and returns the exclusive writable workspace mount path.
    fn mount_writable(
        &self,
        root: &Path,
        lease: &FrozenResourceLease,
        payload: &Value,
    ) -> Result<PathBuf>;

    /// Puts the history of a writable workspace below `metadata_dir`.
    fn workspace_history(
        &self,
        _root: &Path,
        _payload: &Value,
        _metadata_dir: &Path,
    ) -> Result<Option<WorkspaceHistory>> {
        Ok(None)
    }

    /// Repairs workspace metadata after project storage relocation.
    fn repair_relocated(
        &self,
        _host: &Path,
        _old_root: &Path,
        _new_root: &Path,
        _payload: &Value,
    ) -> Result<()> {
        Ok(())
    }

    /// Optional container script and extracted tool filenames needed for a private scratch directory.
    fn scratch_preparation_script(&self) -> Option<(&'static str, &'static [&'static str])> {
        None
    }

    /// Prepares an authorized private scratch workspace artifact (for example a rework bundle)
    /// and returns optional agent prompt guidance describing the permitted scratch scope.
    fn prepare_private_scratch(
        &self,
        _root: &Path,
        _lease: &FrozenResourceLease,
        _payload: &Value,
        _scratch_input: &Value,
        _destination_dir: &Path,
    ) -> Result<Option<String>> {
        Err(err_code(
            ErrorCode::Unsupported,
            "工作区适配器未提供隔离草稿材料",
        ))
    }
}

/// Domain-agnostic helper for invoking package-bound extension hooks and reading
/// extension resource collections via `DomainReader`.
pub struct HookDispatcher<'a> {
    domain: &'a dyn DomainReader,
}

impl<'a> HookDispatcher<'a> {
    pub fn new(domain: &'a dyn DomainReader) -> Self {
        Self { domain }
    }

    pub fn invoke(&self, project: &str, hook_name: &str, input: Value) -> Result<Option<Value>> {
        let Some(group) = crate::handler_registry::registered_group_for_hook(hook_name) else {
            return Ok(None);
        };
        self.domain.hook(project, &group, hook_name, input)
    }

    pub fn has_hook(&self, project: &str, hook_name: &str) -> Result<bool> {
        let Some(group) = crate::handler_registry::registered_group_for_hook(hook_name) else {
            return Ok(false);
        };
        self.domain.has_hook(project, &group, hook_name)
    }

    pub fn resource(
        &self,
        project: &str,
        collection: &str,
        key: &str,
    ) -> Result<Option<(String, String)>> {
        let Some(group) = crate::handler_registry::registered_group_for_resource(collection) else {
            return Ok(None);
        };
        self.domain.resource(project, &group, collection, key)
    }
}

#[derive(Default)]
struct ExtensionRuntimeRegistry {
    extensions: BTreeMap<String, Arc<dyn PlatformExtension>>,
    registration_order: Vec<String>,
    by_group: BTreeMap<String, String>,
    by_handler: BTreeMap<String, String>,
}

static EXTENSION_RUNTIME: OnceLock<RwLock<ExtensionRuntimeRegistry>> = OnceLock::new();
static EXTENSION_BUNDLES: OnceLock<RwLock<BTreeMap<String, ConfigurationBundle>>> = OnceLock::new();
static WORKSPACE_LEASE_PROVIDERS: OnceLock<
    RwLock<BTreeMap<String, Arc<dyn WorkspaceLeaseProvider>>>,
> = OnceLock::new();

fn runtime_registry() -> &'static RwLock<ExtensionRuntimeRegistry> {
    EXTENSION_RUNTIME.get_or_init(|| RwLock::new(ExtensionRuntimeRegistry::default()))
}

fn extension_bundles() -> &'static RwLock<BTreeMap<String, ConfigurationBundle>> {
    EXTENSION_BUNDLES.get_or_init(|| RwLock::new(BTreeMap::new()))
}

/// Registers an extension-owned configuration bundle (idempotent by bundle hash).
pub fn register_extension_bundle(bundle: ConfigurationBundle) {
    extension_bundles()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(bundle.hash.clone(), bundle);
}

/// Withdraws an extension-owned configuration bundle by its hash, when the extension goes away.
fn unregister_extension_bundle(extension: &dyn PlatformExtension) {
    if let Some(bundle) = extension.configuration_bundle() {
        extension_bundles()
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&bundle.hash);
    }
}

/// Returns all configuration bundles published by registered L1 extensions.
pub fn registered_extension_bundles() -> Vec<ConfigurationBundle> {
    extension_bundles()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .values()
        .cloned()
        .collect()
}

fn lease_providers() -> &'static RwLock<BTreeMap<String, Arc<dyn WorkspaceLeaseProvider>>> {
    WORKSPACE_LEASE_PROVIDERS.get_or_init(|| RwLock::new(BTreeMap::new()))
}

fn lock_err(error: impl std::fmt::Display) -> devdesk_domain::Error {
    err_code(ErrorCode::Storage, format!("扩展注册表锁已损坏：{error}"))
}

/// Registers an executable L1 extension and all of its descriptors into the Host.
/// Idempotent when called again with the same extension `id()`.
pub fn register_platform_extension(extension: Arc<dyn PlatformExtension>) -> Result<()> {
    let mut reg = runtime_registry().write().map_err(lock_err)?;
    if reg.extensions.contains_key(extension.id()) {
        return Ok(());
    }
    let descriptors = extension.descriptors();
    let pending = descriptors
        .iter()
        .filter(|descriptor| {
            crate::handler_registry::registered_extension_group(&descriptor.reference()).is_none()
        })
        .cloned()
        .collect();
    crate::handler_registry::publish_extension_descriptors(&[], pending, Vec::new(), &[], || {
        Ok(())
    })?;
    if let Some(bundle) = extension.configuration_bundle() {
        register_extension_bundle(bundle);
    }
    install_runtime(&mut reg, extension, &descriptors);
    Ok(())
}

fn install_runtime(
    reg: &mut ExtensionRuntimeRegistry,
    extension: Arc<dyn PlatformExtension>,
    descriptors: &[ExtensionDescriptor],
) {
    let id = extension.id().to_owned();
    for descriptor in descriptors {
        reg.by_group.insert(descriptor.reference(), id.clone());
        for handler in &descriptor.handlers {
            reg.by_handler.insert(handler.name.to_string(), id.clone());
        }
    }
    if reg.extensions.insert(id.clone(), extension).is_none() {
        reg.registration_order.push(id);
    }
}

/// Publishes a dynamic extension after validation and durable registration.
pub fn replace_platform_extension(
    previous: Option<&Arc<dyn PlatformExtension>>,
    replacement: Arc<dyn PlatformExtension>,
    persist: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut registry = runtime_registry().write().map_err(lock_err)?;
    let id = replacement.id().to_owned();
    let original = registry.extensions.get(&id);
    let owned = match (previous, original) {
        (None, None) => true,
        (Some(expected), Some(current)) => Arc::ptr_eq(expected, current),
        _ => false,
    };
    if !owned {
        return Err(devdesk_domain::err(
            "duplicate_extension",
            format!("扩展 {id} 已由其他模块注册"),
        ));
    }
    for method in replacement.declared_rpc_methods() {
        if registry
            .extensions
            .iter()
            .any(|(owner, ext)| owner != &id && ext.owns_rpc(method))
        {
            return Err(devdesk_domain::err(
                "duplicate_extension",
                format!("扩展 RPC {method} 已注册"),
            ));
        }
    }
    let old = original.map(extension_references).unwrap_or_default();
    let next = replacement.descriptors();
    let inputs = next
        .iter()
        .flat_map(|descriptor| &descriptor.core_inputs)
        .filter_map(|name| {
            replacement
                .clone()
                .core_input_provider(name)
                .map(|provider| (name.to_string(), provider))
        })
        .collect();
    crate::handler_registry::publish_extension_descriptors(
        &old,
        next.clone(),
        inputs,
        replacement.declared_rpc_methods(),
        persist,
    )?;
    if let Some(previous) = original {
        unregister_extension_bundle(previous.as_ref());
    }
    if let Some(bundle) = replacement.configuration_bundle() {
        register_extension_bundle(bundle);
    }
    registry.by_group.retain(|_, owner| owner != &id);
    registry.by_handler.retain(|_, owner| owner != &id);
    install_runtime(&mut registry, replacement, &next);
    Ok(())
}

/// Removes a specific registration and leaves already admitted calls with their original Arc.
pub fn unregister_platform_extension(
    expected: &Arc<dyn PlatformExtension>,
    persist: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut registry = runtime_registry().write().map_err(lock_err)?;
    let id = expected.id();
    let original = registry
        .extensions
        .get(id)
        .filter(|current| Arc::ptr_eq(current, expected))
        .ok_or_else(|| err_code(ErrorCode::ExtensionUnavailable, "待卸载扩展已变更"))?;
    crate::handler_registry::publish_extension_descriptors(
        &extension_references(original),
        Vec::new(),
        Vec::new(),
        &[],
        persist,
    )?;
    unregister_extension_bundle(original.as_ref());
    registry.by_group.retain(|_, owner| owner != id);
    registry.by_handler.retain(|_, owner| owner != id);
    registry.registration_order.retain(|owner| owner != id);
    registry.extensions.remove(id);
    Ok(())
}

fn extension_references(extension: &Arc<dyn PlatformExtension>) -> Vec<String> {
    extension
        .descriptors()
        .iter()
        .map(ExtensionDescriptor::reference)
        .collect()
}

/// Looks up the executable L1 extension owning a registered platform tool handler.
pub fn extension_for_handler(handler: &str) -> Option<Arc<dyn PlatformExtension>> {
    let reg = runtime_registry()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    reg.by_handler
        .get(handler)
        .and_then(|id| reg.extensions.get(id))
        .cloned()
}

/// Looks up the executable L1 extension owning an extension group reference (e.g. `"mock.ext/1"`).
pub fn extension_for_group(reference: &str) -> Option<Arc<dyn PlatformExtension>> {
    let reg = runtime_registry()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    reg.by_group
        .get(reference)
        .and_then(|id| reg.extensions.get(id))
        .cloned()
}

/// Returns all registered executable L1 extensions in registration order.
pub fn registered_platform_extensions() -> Vec<Arc<dyn PlatformExtension>> {
    let registry = runtime_registry()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    registry
        .registration_order
        .iter()
        .map(|id| registry.extensions[id].clone())
        .collect()
}

/// Local text-recognition models offered by registered L1 extensions, in registration order.
pub fn registered_text_recognition() -> Vec<Value> {
    registered_platform_extensions()
        .iter()
        .filter_map(|extension| extension.text_recognition())
        .collect()
}

/// Returns `true` if any registered L1 extension claims RPC `method`.
pub fn extension_owns_rpc(method: &str) -> bool {
    registered_platform_extensions()
        .iter()
        .any(|ext| ext.owns_rpc(method))
}

/// Dispatches an RPC method across registered L1 extensions until one claims it.
pub fn dispatch_extension_rpc(
    ctx: &ExtensionContext<'_>,
    method: &str,
    params: Value,
) -> Result<Option<Value>> {
    for ext in registered_platform_extensions() {
        if let Some(result) = ext.dispatch_rpc(ctx, method, params.clone())? {
            return Ok(Some(result));
        }
    }
    Ok(None)
}

/// Runs interactive credential authorization across registered L1 extensions.
/// Returns `Ok(true)` if an extension handled `reference`.
pub fn authorize_extension_credential(dataset: &Path, reference: &str) -> Result<bool> {
    for ext in registered_platform_extensions() {
        if ext.authorize_credential(dataset, reference)? {
            return Ok(true);
        }
    }
    Ok(false)
}
pub fn prepare_extension_authentication(root: &Path, required: bool) -> Result<()> {
    for ext in registered_platform_extensions() {
        ext.prepare_authentication(root, required)?;
    }
    Ok(())
}

/// Invokes entity purge cleanup hooks across all registered L1 extensions.
pub fn on_extension_entity_purge(ctx: &ExtensionContext<'_>, request: &Value) -> Result<()> {
    for ext in registered_platform_extensions() {
        ext.on_entity_purge(ctx, request)?;
    }
    Ok(())
}

/// Extracts normalized `(resource, target)` from a connection plan via a required extension group.
pub fn normalize_extension_connection(
    required_groups: &[String],
    connection: &Value,
) -> Result<Option<(String, String)>> {
    for group in required_groups {
        if let Some(ext) = extension_for_group(group)
            && let Some(normalized) = ext.normalize_connection(connection)?
        {
            return Ok(Some(normalized));
        }
    }
    Ok(None)
}

/// Collects environment variable names that registered L1 extensions require
/// scrubbed from sandboxed child processes.
pub fn registered_scrubbed_env_vars() -> Vec<&'static str> {
    let mut vars = Vec::new();
    for ext in registered_platform_extensions() {
        for name in ext.scrubbed_env_vars() {
            if !vars.contains(name) {
                vars.push(*name);
            }
        }
    }
    vars
}

pub fn has_periodic_extension_tick() -> bool {
    runtime_registry()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .extensions
        .values()
        .any(|extension| extension.has_periodic_tick())
}

/// Runs one background tick across all registered L1 extensions.
pub fn tick_registered_extensions(ctx: &ExtensionContext<'_>) -> Result<bool> {
    let mut progressed = false;
    maintenance::visit_all(registered_platform_extensions(), |ext| {
        progressed |= ext.tick_stage(ctx)?;
        Ok(())
    })?;
    Ok(progressed)
}

/// Registers a workspace lease provider keyed by its `extension_id()` (idempotent/replaceable).
pub fn register_workspace_lease_provider(provider: Arc<dyn WorkspaceLeaseProvider>) {
    lease_providers()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(provider.extension_id().to_owned(), provider);
}

/// Resolves the workspace lease provider for an `ExtensionWorkspace.extension` reference.
pub fn workspace_lease_provider(extension_id: &str) -> Result<Arc<dyn WorkspaceLeaseProvider>> {
    if let Some(provider) = extension_for_group(extension_id)
        .and_then(|extension| extension.workspace_provider(extension_id))
    {
        return Ok(provider);
    }
    lease_providers()
        .read()
        .map_err(lock_err)?
        .get(extension_id)
        .cloned()
        .ok_or_else(|| {
            err_code(
                ErrorCode::ExtensionUnavailable,
                format!("本 Host 未注册扩展 {extension_id} 的工作区租约适配器"),
            )
        })
}

/// Result returned when an `EngineExtension` executes or recovers a platform action.
pub struct EnginePlatformOutcome {
    /// Observation phase name (`"result"` for terminal outcomes, `"start"` for async launches).
    pub phase: &'static str,
    /// `Ok(None)` indicates the operation is still running asynchronously.
    pub result: Result<Option<Value>>,
}

/// Authority bundle passed when an `EngineExtension` recovers a workspace continuation
/// under an explicit workflow reconciliation grant.
pub struct WorkspaceRecoveryAuthority<'a> {
    pub request_snapshot: &'a ResourceSnapshot,
    pub request: &'a ConfigurationRecord,
    pub attempt: &'a ConfigurationRecord,
    pub observation: &'a ResourceVersion,
    pub basis: &'a ReadSet,
}

/// Engine-level L1 extension hook for extensions that drive background resource
/// stages, handle engine-scoped commands, execute platform tool actions, or participate
/// in workflow recovery/evidence using the kernel's OCC commit primitives.
#[allow(clippy::too_many_arguments)]
pub trait EngineExtension: Send + Sync {
    fn id(&self) -> &str;

    /// Eligibility for new background work only. Reconciliation, teardown and
    /// cleanup must remain possible after a package is unbound. This check
    /// grants no permission to execute a command or apply an effect.
    fn background_enabled(&self, engine: &crate::Engine) -> Result<bool> {
        match (engine.store.project_id(), engine.domain_reader.as_deref()) {
            (Some(project), Some(reader)) => reader.extension_enabled(&project, self.id()),
            // A standalone engine without package bindings owns its registered adapters.
            _ => Ok(true),
        }
    }

    fn execute_command(
        &self,
        _engine: &crate::Engine,
        _method: &str,
        _command: &crate::Command,
        _fingerprint: &str,
        _context: &crate::InvocationContext,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    fn tick_resources(&self, _engine: &crate::Engine) -> Result<()> {
        Ok(())
    }

    fn prepare_resources(&self, _engine: &crate::Engine) -> Result<()> {
        Ok(())
    }

    fn stop_owned_resources(&self, _engine: &crate::Engine) -> Result<()> {
        Ok(())
    }

    fn drive_platform_cleanup(&self, _engine: &crate::Engine) -> Result<()> {
        Ok(())
    }

    // --- Platform tool plan / execute / reconcile / admit ---

    fn prepare_platform_plan(
        &self,
        _engine: &crate::Engine,
        _request: &PlatformToolRequest,
        _resources: &crate::workflow_resources::WorkflowResources,
        _operation_id: &str,
        _plan: &mut crate::platform_facts::PlatformPlan,
    ) -> Result<Option<crate::platform_facts::PlatformAction>> {
        Ok(None)
    }

    fn execute_platform_action(
        &self,
        _engine: &crate::Engine,
        _effect: &ConfigurationRecord,
        _handler: &str,
        _action_plan: &Value,
        _fresh: bool,
        _active: bool,
    ) -> Result<Option<EnginePlatformOutcome>> {
        Ok(None)
    }

    fn reconcile_platform_action(
        &self,
        _engine: &crate::Engine,
        _effect: &ConfigurationRecord,
        _handler: &str,
        _action_plan: &Value,
    ) -> Result<Option<Result<Option<Value>>>> {
        Ok(None)
    }

    fn validate_platform_result(
        &self,
        _engine: &crate::Engine,
        _handler: &str,
        _action_plan: &Value,
        _receipt: &Value,
    ) -> Result<()> {
        Ok(())
    }

    fn on_platform_result_admitted(
        &self,
        _engine: &crate::Engine,
        _effect: &ConfigurationRecord,
        _handler: &str,
        _action_plan: &Value,
        _observation: &ResourceVersion,
        _receipt: &Value,
    ) -> Result<Vec<ResourceChange>> {
        Ok(Vec::new())
    }

    fn stop_platform_action(
        &self,
        _engine: &crate::Engine,
        _effect: &ConfigurationRecord,
        _handler: &str,
        _action_plan: &Value,
    ) -> Result<()> {
        Ok(())
    }

    fn is_unapplied_platform_error(
        &self,
        _handler: &str,
        _action_plan: &Value,
        _error: &devdesk_domain::Error,
    ) -> bool {
        false
    }

    /// Only for a cancelled operation whose non-dispatch was independently
    /// verified against the immutable intent, without current project settings.
    fn non_dispatch_independent_of_configuration(&self, _error: &devdesk_domain::Error) -> bool {
        false
    }

    fn verify_unapplied_platform_action(
        &self,
        _engine: &crate::Engine,
        _effect: &ConfigurationRecord,
        _handler: &str,
        _action_plan: &Value,
        _error: &devdesk_domain::Error,
    ) -> Result<ReadSet> {
        Ok(ReadSet::default())
    }

    // --- Workflow evidence, recovery, and workspace continuation ---

    fn augment_observation_context(
        &self,
        _engine: &crate::Engine,
        _root: &crate::workflow_commits::WorkflowHeaderFacts,
        _execution: &StepExecution,
        _context: &mut Value,
        _reads: &mut ReadSet,
    ) -> Result<()> {
        Ok(())
    }

    fn compact_runtime_context_for_prompt(&self, _execution: &StepExecution, _input: &mut Value) {}

    /// Add extension-owned instructions or facts to a prompt slot. The kernel
    /// names the slot and supplies neutral facts; the text itself belongs to
    /// the extension, so kernel code never carries domain wording.
    fn contribute_prompt(&self, _slot: PromptSlot, _facts: &PromptFacts<'_>, _target: &mut Value) {}

    /// The name this extension's workflows give the evidence source that plays `purpose`.
    fn evidence_role(&self, _purpose: EvidencePurpose) -> Option<&'static str> {
        None
    }

    fn read_execution_evidence(
        &self,
        _engine: &crate::Engine,
        _header: &crate::workflow_commits::WorkflowHeaderFacts,
        _execution: &StepExecution,
        _part: &str,
        _receipt_id: Option<&str>,
        _reads: &mut ReadSet,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    fn read_output_evidence_ref(
        &self,
        _engine: &crate::Engine,
        _instance: &crate::ConfiguredWorkflowInstance,
        _step: &StepDefinition,
        _execution: &StepExecution,
        _id: &str,
        _pointer: &str,
        _request: &Value,
        _budget: usize,
        _reads: &mut ReadSet,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    fn inspect_step_readiness(
        &self,
        _engine: &crate::Engine,
        _root: &crate::workflow_commits::WorkflowHeaderFacts,
        _resources: &crate::workflow_resources::WorkflowResources,
        _reads: &mut ReadSet,
        _readiness: &mut Value,
    ) -> Result<Option<&'static str>> {
        Ok(None)
    }

    fn inspect_step_detail_recovery(
        &self,
        _engine: &crate::Engine,
        _root: &crate::workflow_commits::WorkflowHeaderFacts,
        _resources: &crate::workflow_resources::WorkflowResources,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    fn is_conflict_failure_code(&self, _code: &str) -> bool {
        false
    }

    /// A downstream check refused the delivered work before any external
    /// effect, so the defect lies in an upstream step. The team manager may
    /// send that step back with a stated finding; no rejected review exists
    /// to bind because no reviewer saw the defect.
    fn is_upstream_defect_failure_code(&self, _code: &str) -> bool {
        false
    }

    fn rework_failed_step(
        &self,
        _engine: &crate::Engine,
        _commit: &mut crate::workflow_commits::WorkflowCommit<'_>,
        _root: &crate::workflow_commits::WorkflowHeaderFacts,
        _resources: &crate::workflow_resources::WorkflowResources,
        _command: &crate::Command,
        _fingerprint: &str,
        _context: &crate::InvocationContext,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    fn on_retry_failed_step(
        &self,
        _engine: &crate::Engine,
        _commit: &mut crate::workflow_commits::WorkflowCommit<'_>,
        _resources: &crate::workflow_resources::WorkflowResources,
    ) -> Result<()> {
        Ok(())
    }

    fn retry_target_resolution(
        &self,
        _engine: &crate::Engine,
        _commit: &mut crate::workflow_commits::WorkflowCommit<'_>,
        _root: &crate::workflow_commits::WorkflowHeaderFacts,
        _resources: &crate::workflow_resources::WorkflowResources,
    ) -> Result<Option<&'static str>> {
        Ok(None)
    }

    fn recover_reconciled_attempt(
        &self,
        _engine: &crate::Engine,
        _root: &crate::workflow_commits::WorkflowHeaderFacts,
        _resources: &crate::workflow_resources::WorkflowResources,
        _attempt: &ConfigurationRecord,
        _basis: &ReadSet,
        _effect: &ConfigurationRecord,
        _action: &crate::platform_facts::PlatformAction,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    fn verify_step_workspace_dispatch(
        &self,
        _commit: &mut crate::workflow_commits::WorkflowCommit<'_>,
        _resources: &crate::workflow_resources::WorkflowResources,
        _execution: &StepExecution,
        _step: &StepDefinition,
        _rework_workspace: Option<&(String, Value)>,
    ) -> Result<()> {
        Ok(())
    }

    fn on_turn_completed_checkpoint(
        &self,
        _engine: &crate::Engine,
        _session: &Session,
        _turn_id: &str,
    ) -> Result<Option<(ConfigurationRecord, ReadSet)>> {
        Ok(None)
    }

    fn checkpoint_within_scope(&self, _checkpoint_data: &Value) -> bool {
        false
    }

    fn preserve_interrupted_workspace(
        &self,
        _commit: &mut crate::workflow_commits::WorkflowCommit<'_>,
        _resources: &crate::workflow_resources::WorkflowResources,
        _session: &Session,
        _turn_id: &str,
    ) -> Result<Option<Id>> {
        Ok(None)
    }

    fn prepare_output_repair_successor(
        &self,
        _commit: &mut crate::workflow_commits::WorkflowCommit<'_>,
        _resources: &crate::workflow_resources::WorkflowResources,
        _next: &mut StepExecution,
    ) -> Result<()> {
        Ok(())
    }

    fn record_output_repair_wait(
        &self,
        _commit: &mut crate::workflow_commits::WorkflowCommit<'_>,
        _resources: &crate::workflow_resources::WorkflowResources,
        _previous_turn: &str,
        _old_finish: u64,
        _submitted: u64,
    ) -> Result<()> {
        Ok(())
    }

    fn unapplied_conversation_start(
        &self,
        _engine: &crate::Engine,
        _turn_id: &str,
    ) -> Result<Option<(devdesk_domain::Error, Id, ReadSet)>> {
        Ok(None)
    }

    /// Returns the authoritative, versioned revision of a work owner's workspace.
    fn workspace_revision(
        &self,
        _engine: &crate::Engine,
        _project: &str,
        _owner: &str,
    ) -> Result<Option<ResourceSnapshot>> {
        Ok(None)
    }

    fn workspace_recovery_source(
        &self,
        _engine: &crate::Engine,
        _execution: &StepExecution,
    ) -> Result<Option<(Id, Id)>> {
        Ok(None)
    }

    fn recover_workspace_continuation(
        &self,
        _engine: &crate::Engine,
        _command: &crate::Command,
        _fingerprint: &str,
        _context: &crate::InvocationContext,
        _authority: Option<&WorkspaceRecoveryAuthority<'_>>,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    fn augment_controller_recovery_guidance(&self, _snapshot: &mut Value, _steps: &[Value]) {}

    fn validate_step_output_interfaces(&self, _interfaces: &Value) -> Result<()> {
        Ok(())
    }

    fn execute_query(
        &self,
        _engine: &crate::Engine,
        _method: &str,
        _params: &Value,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    fn resolve_provided_input(
        &self,
        _engine: &crate::Engine,
        _source: &str,
        _project_configuration: &Value,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    /// Stamp exceptional selections only from the verified invocation, never RPC fields.
    fn authorize_project_selection(
        &self,
        _source: &str,
        _selection: &mut Value,
        _command: &crate::Command,
        _authority: Option<&crate::InvocationContext>,
    ) -> Result<()> {
        Ok(())
    }

    fn validate_provided_input(&self, _source: &str, _value: &Value) -> Result<()> {
        Ok(())
    }

    fn prepare_discussion_workspace_view(
        &self,
        _engine: &crate::Engine,
        _session: &Session,
    ) -> Result<Option<(Value, ReadSet)>> {
        Ok(None)
    }

    fn prepare_formal_workspace_view(
        &self,
        _engine: &crate::Engine,
        _instance: &crate::ConfiguredWorkflowInstance,
        _execution: &StepExecution,
        _step: &StepDefinition,
    ) -> Result<Option<(Value, ReadSet)>> {
        Ok(None)
    }

    fn build_workspace_lease(
        &self,
        _engine: &crate::Engine,
        _view: &Value,
        _operation_id: &str,
        _session_id: &str,
        _exclusive_write: bool,
    ) -> Result<Option<FrozenResourceLease>> {
        Ok(None)
    }

    fn workspace_view_path(&self, _view: &Value) -> Option<String> {
        None
    }

    fn read_execution_publication_progress(
        &self,
        _engine: &crate::Engine,
        _project: &str,
        _root: &str,
        _execution: &StepExecution,
    ) -> Result<Option<Value>> {
        Ok(None)
    }

    fn validate_project_state(
        &self,
        _before: &devdesk_domain::ProjectState,
        _after: &devdesk_domain::ProjectState,
    ) -> Result<()> {
        Ok(())
    }

    /// Validate an extension-owned project invariant against its current storage witnesses.
    fn validate_project_update(
        &self,
        _engine: &crate::Engine,
        _before: &devdesk_domain::Project,
        _after: &devdesk_domain::Project,
    ) -> Result<ReadSet> {
        Ok(ReadSet::default())
    }

    /// Validate the signed source destination against the live project.
    /// Return the canonical origin and target in the signature's field order.
    fn source_release_binding(
        &self,
        _project: &devdesk_domain::Project,
        _profile: &Value,
    ) -> Result<Option<[String; 2]>> {
        Ok(None)
    }

    fn on_project_connected(
        &self,
        _engine: &crate::Engine,
        _project_id: &str,
        _connection: &Value,
    ) -> Result<()> {
        Ok(())
    }

    /// Declared project/work configuration input slots `(payload_key, provider_source)` owned by this extension.
    fn provided_configuration_slots(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }

    /// Optional deterministic operation IDs derived by the owning extension during platform call preparation.
    fn derive_platform_operations(
        &self,
        _store: &dyn crate::ProjectStore,
        _request: &PlatformToolRequest,
    ) -> Result<BTreeMap<String, Id>> {
        Ok(BTreeMap::new())
    }

    /// Optional extension-owned delivery summary attached to workflow management read models.
    fn workflow_delivery_summary(
        &self,
        _store: &dyn crate::ProjectStore,
        _project: &str,
        _instance_id: &str,
    ) -> Result<Option<Value>> {
        Ok(None)
    }
}

static ENGINE_EXTENSIONS: OnceLock<RwLock<BTreeMap<String, Arc<dyn EngineExtension>>>> =
    OnceLock::new();

fn engine_extensions() -> &'static RwLock<BTreeMap<String, Arc<dyn EngineExtension>>> {
    ENGINE_EXTENSIONS.get_or_init(|| RwLock::new(BTreeMap::new()))
}

pub fn registered_engine_extensions() -> Vec<Arc<dyn EngineExtension>> {
    engine_extensions()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .values()
        .cloned()
        .collect()
}

/// Failure code a step uses when its own check refused the delivered work
/// before any effect because the work contradicts what was signed. It is the
/// producing step that has to change, so the manager sends that step back.
pub const UPSTREAM_DEFECT_CODE: &str = "upstream_defect";

/// Whether a failed step's code says an upstream producer delivered a defect:
/// the generic code above, or a code an engine extension names.
pub fn names_upstream_defect(code: &str) -> bool {
    code == UPSTREAM_DEFECT_CODE
        || registered_engine_extensions()
            .iter()
            .any(|ext| ext.is_upstream_defect_failure_code(code))
}

pub fn engine_extension_by_id(id: &str) -> Option<Arc<dyn EngineExtension>> {
    engine_extensions()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(id)
        .cloned()
}

/// Registers an engine-level L1 extension (idempotent per extension id).
pub fn register_engine_extension(extension: Arc<dyn EngineExtension>) {
    engine_extensions()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(extension.id().to_owned(), extension);
}

pub fn dispatch_engine_extension_command(
    engine: &crate::Engine,
    method: &str,
    command: &crate::Command,
    fingerprint: &str,
    context: &crate::InvocationContext,
) -> Result<Option<Value>> {
    for ext in registered_engine_extensions() {
        if let Some(result) = ext.execute_command(engine, method, command, fingerprint, context)? {
            return Ok(Some(result));
        }
    }
    Ok(None)
}

pub(crate) fn workspace_revision(
    engine: &crate::Engine,
    instance: &crate::ConfiguredWorkflowInstance,
) -> Result<Option<ResourceSnapshot>> {
    let mut selected = None;
    for extension in registered_engine_extensions() {
        if let Some(revision) =
            extension.workspace_revision(engine, &instance.project_id, &instance.owner_id)?
        {
            if selected.is_some() {
                return Err(devdesk_domain::err(
                    "conflict",
                    "工作区版本存在多个权威来源",
                ));
            }
            selected = Some(revision);
        }
    }
    Ok(selected)
}

#[path = "maintenance.rs"]
mod maintenance;
pub use maintenance::{
    drive_engine_platform_cleanup, prepare_engine_extensions, stop_engine_extensions,
    tick_engine_extensions,
};

pub fn validate_extension_project_state(
    before: &devdesk_domain::ProjectState,
    after: &devdesk_domain::ProjectState,
) -> Result<()> {
    for ext in registered_engine_extensions() {
        ext.validate_project_state(before, after)?;
    }
    Ok(())
}

pub fn on_extension_project_connected(
    engine: &crate::Engine,
    project_id: &str,
    connection: &Value,
) -> Result<()> {
    for ext in registered_engine_extensions() {
        ext.on_project_connected(engine, project_id, connection)?;
    }
    Ok(())
}

/// Lists all registered workspace lease providers.
pub fn workspace_lease_providers() -> Vec<Arc<dyn WorkspaceLeaseProvider>> {
    let mut providers: BTreeMap<_, _> = lease_providers()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    for extension in registered_platform_extensions() {
        for reference in extension_references(&extension) {
            if let Some(provider) = extension.clone().workspace_provider(&reference) {
                providers.insert(reference, provider);
            }
        }
    }
    providers.into_values().collect()
}

/// Returns `true` if any registered platform extension claims ownership of the journal body.
pub fn extension_matches_owned_journal(
    kind: &str,
    body: &Value,
    owners: &std::collections::BTreeSet<&str>,
) -> bool {
    registered_platform_extensions()
        .into_iter()
        .any(|ext| ext.matches_owned_journal(kind, body, owners))
}
