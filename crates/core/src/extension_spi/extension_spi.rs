//! Executable L1 Platform Extension SPI.
//!
//! Built-in and third-party L1 host extensions register descriptors, tool
//! executors/reconcilers, background tick stages, RPC handlers, workspace lease
//! providers, provided workflow inputs, connection validators, and entity purge
//! hooks through this module without modifying `devdesk-core`.
use crate::{
    CatalogStore, ConfigurationBundle, EntityStore, ExtensionDescriptor, ExtensionStateStore,
    PlatformToolRequest, ProjectStore, ResourceCommitStore,
    concurrency::{ReadSet, ResourceChange},
    handler_registry::register_extension,
    ports::{ArtifactStore, DomainReader, FrozenResourceLease},
};
use devdesk_domain::{ErrorCode, Result, err_code};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, RwLock},
};

/// Bounded, domain-neutral kernel context passed into L1 extension callbacks.
pub struct ExtensionContext<'a> {
    pub store: &'a dyn ProjectStore,
    pub artifacts: &'a dyn ArtifactStore,
    pub domain_reader: Option<&'a dyn DomainReader>,
    pub project_id: Option<&'a str>,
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

/// Executable L1 host extension contract.
pub trait PlatformExtension: Send + Sync {
    /// Stable extension identifier (for example `"sample.workspace"` or `"core.workspace"`).
    fn id(&self) -> &'static str;

    /// Extension group descriptors to publish into `PlatformRegistry`.
    fn descriptors(&self) -> Vec<ExtensionDescriptor>;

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

    /// Optional background scheduling tick. Returns `true` if work made progress.
    fn tick_stage(&self, _ctx: &ExtensionContext<'_>) -> Result<bool> {
        Ok(false)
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

    /// Validates an opaque project connection payload for packages requiring this extension.
    fn validate_connection(&self, _connection: &Value) -> Result<()> {
        Ok(())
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
}

/// Multi-slot workspace lease materializer keyed by extension reference
/// (for example `"sample.workspace/1"` or `"core.workspace/1"`).
pub trait WorkspaceLeaseProvider: Send + Sync {
    /// Extension reference matching `FrozenResourceSource::ExtensionWorkspace.extension`.
    fn extension_id(&self) -> &'static str;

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
    extensions: Vec<Arc<dyn PlatformExtension>>,
    by_id: BTreeMap<String, usize>,
    by_group: BTreeMap<String, usize>,
    by_handler: BTreeMap<String, usize>,
}

static EXTENSION_RUNTIME: OnceLock<RwLock<ExtensionRuntimeRegistry>> = OnceLock::new();
static WORKSPACE_LEASE_PROVIDERS: OnceLock<
    RwLock<BTreeMap<String, Arc<dyn WorkspaceLeaseProvider>>>,
> = OnceLock::new();

fn runtime_registry() -> &'static RwLock<ExtensionRuntimeRegistry> {
    EXTENSION_RUNTIME.get_or_init(|| RwLock::new(ExtensionRuntimeRegistry::default()))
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
    if reg.by_id.contains_key(extension.id()) {
        return Ok(());
    }
    let descriptors = extension.descriptors();
    for descriptor in &descriptors {
        let reference = descriptor.reference();
        if crate::handler_registry::registered_extension_group(&reference).is_none() {
            register_extension(descriptor.clone())?;
        }
    }
    let idx = reg.extensions.len();
    reg.by_id.insert(extension.id().to_owned(), idx);
    for descriptor in &descriptors {
        reg.by_group.insert(descriptor.reference(), idx);
        for handler in &descriptor.handlers {
            reg.by_handler.insert(handler.name.to_owned(), idx);
        }
    }
    reg.extensions.push(extension);
    Ok(())
}

/// Looks up the executable L1 extension owning a registered platform tool handler.
pub fn extension_for_handler(handler: &str) -> Option<Arc<dyn PlatformExtension>> {
    let reg = runtime_registry()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    reg.by_handler
        .get(handler)
        .map(|&idx| reg.extensions[idx].clone())
}

/// Looks up the executable L1 extension owning an extension group reference (e.g. `"mock.ext/1"`).
pub fn extension_for_group(reference: &str) -> Option<Arc<dyn PlatformExtension>> {
    let reg = runtime_registry()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    reg.by_group
        .get(reference)
        .map(|&idx| reg.extensions[idx].clone())
}

/// Returns all registered executable L1 extensions in registration order.
pub fn registered_platform_extensions() -> Vec<Arc<dyn PlatformExtension>> {
    runtime_registry()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .extensions
        .clone()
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

/// Runs one background tick across all registered L1 extensions.
pub fn tick_registered_extensions(ctx: &ExtensionContext<'_>) -> Result<bool> {
    let mut progressed = false;
    for ext in registered_platform_extensions() {
        if ext.tick_stage(ctx)? {
            progressed = true;
        }
    }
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

/// Lists all registered workspace lease providers.
pub fn workspace_lease_providers() -> Vec<Arc<dyn WorkspaceLeaseProvider>> {
    lease_providers()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .values()
        .cloned()
        .collect()
}
