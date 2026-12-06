//! Dynamic registration of kernel and extension platform handlers, capabilities,
//! and domain-neutral tool semantics (P4 / M-1 & M-2).
use crate::extensions::{Hook, ProvidedInput, ProvidedSource};
use devdesk_domain::{RepositoryContext, RepositoryWorktree, Result, err};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, OnceLock, RwLock},
};

/// Extension-supplied provider for a kernel input declared on a domain handler.
pub trait CoreInputProvider: Send + Sync {
    fn validate_selection(&self, _selection: &Value) -> Result<()> {
        Ok(())
    }

    fn provide(&self, input: &Value, selection: Option<&Value>) -> Result<Value>;
}

/// Extension-supplied workspace view adapter used by managed Harness sessions and
/// project storage relocation when a project uses an engineering repository workspace.
pub trait WorkspaceViewProvider: Send + Sync {
    fn export_revision(
        &self,
        root: &Path,
        context: &RepositoryContext,
        revision: &str,
        work: &Path,
    ) -> Result<()>;

    fn validate_view(&self, root: &Path, context: &RepositoryContext, revision: &str)
    -> Result<()>;

    fn prepare_rebase_bundle(
        &self,
        _root: &Path,
        _context: &RepositoryContext,
        _input: &devdesk_domain::DeliveryRebaseInput,
        _destination: &Path,
    ) -> Result<()> {
        Err(err("unsupported", "工作区适配器未提供隔离 rebase 材料"))
    }

    fn repair_relocated_worktrees(
        &self,
        host: &Path,
        old: &Path,
        new: &Path,
        repository: &str,
        relocated: &[RepositoryWorktree],
    ) -> Result<()>;
}

/// How the workflow engine reconciles or retries a platform tool step with durable effects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReconciliationKind {
    #[default]
    None,
    /// Publishing a source ref or snapshot with idempotent inspection and recovery.
    SourcePublication,
    /// Opening a delivery target (for example, a pull request) bound to a frozen source.
    DeliveryOpen,
    /// Merging/finalizing a delivery target with post-merge observation.
    DeliveryMerge,
    /// Publishing to an external remote endpoint with network permission & retry bookkeeping.
    RemotePublish,
}

/// Domain-neutral semantic attributes declared by a platform handler.
/// Replaces hardcoded tool-name string comparisons in the core workflow engine (M-2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ToolSemantics {
    /// Allowed when an Agent holds a read-only filesystem permission profile.
    pub read_only_agent_call: bool,
    /// Requires network access to be enabled in the effective permission profile.
    pub requires_network: bool,
    /// Requires a frozen execution runtime (harness + sandbox) in the workflow plan.
    pub requires_runtime_lease: bool,
    /// Produces a workspace revision snapshot (used when tracing upstream workspace producers).
    pub produces_workspace_snapshot: bool,
    /// Preserves a workspace continuation checkpoint across rework / supplemental input.
    pub is_workspace_checkpoint: bool,
    /// Emits a structured test report eligible for automated test recovery & rework analysis.
    pub supports_test_recovery: bool,
    /// When set to `(input_port, field_name)`, the step is treated as unconfigured/skipped
    /// when that workflow input field is explicitly `null`.
    pub optional_when_input_field_null: Option<(&'static str, &'static str)>,
    /// Reconciliation / durable-effect recovery class.
    pub reconciliation: ReconciliationKind,
}

impl ToolSemantics {
    pub const fn standard() -> Self {
        Self {
            read_only_agent_call: false,
            requires_network: false,
            requires_runtime_lease: false,
            produces_workspace_snapshot: false,
            is_workspace_checkpoint: false,
            supports_test_recovery: false,
            optional_when_input_field_null: None,
            reconciliation: ReconciliationKind::None,
        }
    }

    pub const fn read_only() -> Self {
        Self {
            read_only_agent_call: true,
            ..Self::standard()
        }
    }
}

/// One registered platform handler and its domain-neutral semantic descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegisteredHandler {
    pub name: &'static str,
    pub semantics: ToolSemantics,
}

/// Registration contract for a built-in extension module (such as an engineering group).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionDescriptor {
    pub id: &'static str,
    pub version: u32,
    pub handlers: Vec<RegisteredHandler>,
    pub core_inputs: Vec<&'static str>,
    pub core_input_selections: Vec<&'static str>,
    pub hooks: Vec<Hook>,
    pub resources: Vec<&'static str>,
    pub provided_inputs: Vec<ProvidedInput>,
    pub protected_workspace_paths: Vec<&'static str>,
}

impl ExtensionDescriptor {
    pub fn reference(&self) -> String {
        format!("{}/{}", self.id, self.version)
    }

    pub fn hook(&self, name: &str) -> Option<Hook> {
        self.hooks.iter().copied().find(|hook| hook.name == name)
    }

    pub fn provided(&self, name: &str) -> Option<ProvidedSource> {
        self.provided_inputs
            .iter()
            .find(|input| input.name == name)
            .map(|input| input.source)
    }

    pub fn handler_names(&self) -> Vec<&'static str> {
        self.handlers.iter().map(|handler| handler.name).collect()
    }
}

/// Core kernel platform handlers (domain-neutral).
pub const KERNEL_HANDLERS: &[RegisteredHandler] = &[
    RegisteredHandler {
        name: "spec.lint",
        semantics: ToolSemantics::read_only(),
    },
    RegisteredHandler {
        name: "project.overview",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "project.records.list",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "project.record.read",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "project.artifact.read",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "project.resources",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "configuration.catalog",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "configuration.read",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "configuration.usage",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "configuration.change.preview",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "configuration.change.apply",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "configuration.transfer.stage",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "configuration.transfer.apply",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "configuration.transfer.cancel",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "configuration.transfer.status",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.start",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.inspect",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.events.read",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.outputs.read",
        semantics: ToolSemantics::read_only(),
    },
    RegisteredHandler {
        name: "workflow.execution.inspect",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.step.dispatch",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.step.accept",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.step.input",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.step.retry",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.step.rework",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.rework.preview",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.execution.stop",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.pause",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.resume",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.cancel",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.change.preview",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.change.apply",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.materials.import",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.decision.request",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.execution.reconcile",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.complete",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.segment.dispatch",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.controller.wait",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "workflow.controller.notify",
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: "materials.capture",
        semantics: ToolSemantics::read_only(),
    },
    RegisteredHandler {
        name: "entities.create",
        semantics: ToolSemantics::standard(),
    },
];

/// In-memory registry of kernel handlers and dynamically registered extension modules.
#[derive(Clone, Debug, Default)]
pub struct PlatformRegistry {
    handlers: Vec<RegisteredHandler>,
    handler_index: BTreeMap<&'static str, (usize, Option<usize>)>,
    extensions: Vec<ExtensionDescriptor>,
    core_inputs: Vec<&'static str>,
}

impl PlatformRegistry {
    /// Creates a registry containing ONLY domain-neutral kernel handlers and kernel inputs.
    pub fn kernel_only() -> Self {
        let mut registry = Self {
            handlers: Vec::new(),
            handler_index: BTreeMap::new(),
            extensions: Vec::new(),
            core_inputs: vec!["domain.entities"],
        };
        for &handler in KERNEL_HANDLERS {
            let idx = registry.handlers.len();
            registry.handlers.push(handler);
            registry.handler_index.insert(handler.name, (idx, None));
        }
        registry
    }

    /// Registers an extension module, rejecting duplicate group references or conflicting handlers.
    pub fn register_extension(&mut self, descriptor: ExtensionDescriptor) -> Result<()> {
        let reference = descriptor.reference();
        if self
            .extensions
            .iter()
            .any(|existing| existing.reference() == reference)
        {
            return Err(err(
                "duplicate_extension",
                format!("扩展组 {reference} 已注册"),
            ));
        }
        for handler in &descriptor.handlers {
            if self.handler_index.contains_key(handler.name) {
                return Err(err(
                    "duplicate_handler",
                    format!("平台处理器 {} 已由其他模块注册", handler.name),
                ));
            }
        }
        for input in &descriptor.core_inputs {
            if self.core_inputs.contains(input)
                || self
                    .extensions
                    .iter()
                    .any(|ext| ext.core_inputs.contains(input))
            {
                return Err(err(
                    "duplicate_core_input",
                    format!("内核输入 {input} 已由其他模块注册"),
                ));
            }
        }
        let ext_index = self.extensions.len();
        for &handler in &descriptor.handlers {
            let idx = self.handlers.len();
            self.handlers.push(handler);
            self.handler_index
                .insert(handler.name, (idx, Some(ext_index)));
        }
        self.extensions.push(descriptor);
        Ok(())
    }

    pub fn handler_names(&self) -> Vec<&'static str> {
        self.handlers.iter().map(|handler| handler.name).collect()
    }

    pub fn handler_known(&self, name: &str) -> bool {
        self.handler_index.contains_key(name)
    }

    pub fn handler_semantics(&self, name: &str) -> Option<ToolSemantics> {
        self.handler_index
            .get(name)
            .map(|(idx, _)| self.handlers[*idx].semantics)
    }

    pub fn extensions(&self) -> &[ExtensionDescriptor] {
        &self.extensions
    }

    pub fn extension_group(&self, reference: &str) -> Option<&ExtensionDescriptor> {
        self.extensions
            .iter()
            .find(|group| group.reference() == reference)
    }

    pub fn group_of_handler(&self, handler: &str) -> Option<&ExtensionDescriptor> {
        self.handler_index
            .get(handler)
            .and_then(|(_, ext)| ext.map(|idx| &self.extensions[idx]))
    }

    pub fn group_of_core_input(&self, input: &str) -> Option<&ExtensionDescriptor> {
        self.extensions
            .iter()
            .find(|group| group.core_inputs.contains(&input))
    }

    pub fn core_inputs(&self) -> &[&'static str] {
        &self.core_inputs
    }

    pub fn core_input_known(&self, input: &str) -> bool {
        self.core_inputs.contains(&input) || self.group_of_core_input(input).is_some()
    }

    pub fn core_input_requires_selection(&self, input: &str) -> bool {
        self.extensions
            .iter()
            .any(|group| group.core_input_selections.contains(&input))
    }

    pub fn group_for_hook(&self, hook: &str) -> Option<String> {
        self.extensions
            .iter()
            .find(|group| group.hook(hook).is_some())
            .map(ExtensionDescriptor::reference)
    }

    pub fn group_for_resource(&self, collection: &str) -> Option<String> {
        self.extensions
            .iter()
            .find(|group| group.resources.contains(&collection))
            .map(ExtensionDescriptor::reference)
    }

    pub fn input_provider(&self, group: &str, input: &str) -> Option<ProvidedSource> {
        self.extension_group(group)?.provided(input)
    }

    /// Combines harness-owned protected workspace directories with those registered by
    /// the given active extension groups (or all registered extensions when `active` is `None`).
    pub fn protected_workspace_paths(
        &self,
        harness_paths: &[&str],
        active_extensions: Option<&[&str]>,
    ) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut ordered = Vec::new();
        for ext in &self.extensions {
            let enabled = active_extensions
                .is_none_or(|active| active.iter().any(|item| *item == ext.reference()));
            if !enabled {
                continue;
            }
            for &path in &ext.protected_workspace_paths {
                if seen.insert(path.to_owned()) {
                    ordered.push(path.to_owned());
                }
            }
        }
        for &path in harness_paths {
            if seen.insert(path.to_owned()) {
                ordered.push(path.to_owned());
            }
        }
        ordered
    }
}

static GLOBAL_REGISTRY: OnceLock<RwLock<PlatformRegistry>> = OnceLock::new();

fn global_registry() -> &'static RwLock<PlatformRegistry> {
    GLOBAL_REGISTRY.get_or_init(|| RwLock::new(PlatformRegistry::kernel_only()))
}

/// Registers an extension module into the process-wide platform registry.
pub fn register_extension(descriptor: ExtensionDescriptor) -> Result<()> {
    global_registry()
        .write()
        .unwrap()
        .register_extension(descriptor)
}

/// All platform handlers registered on this Host (kernel + registered extensions).
pub fn registered_platform_handlers() -> Vec<&'static str> {
    global_registry().read().unwrap().handler_names()
}

/// Whether `name` is a registered platform handler on this Host.
pub fn handler_known(name: &str) -> bool {
    global_registry().read().unwrap().handler_known(name)
}

/// Domain-neutral semantic attributes for a registered platform handler.
pub fn handler_semantics(name: &str) -> Option<ToolSemantics> {
    global_registry().read().unwrap().handler_semantics(name)
}

/// All registered extension descriptors on this Host.
pub fn registered_extensions() -> Vec<ExtensionDescriptor> {
    global_registry().read().unwrap().extensions().to_vec()
}

pub fn registered_extension_group(reference: &str) -> Option<ExtensionDescriptor> {
    global_registry()
        .read()
        .unwrap()
        .extension_group(reference)
        .cloned()
}

pub fn registered_group_of_handler(handler: &str) -> Option<ExtensionDescriptor> {
    global_registry()
        .read()
        .unwrap()
        .group_of_handler(handler)
        .cloned()
}

pub fn registered_group_of_core_input(input: &str) -> Option<ExtensionDescriptor> {
    global_registry()
        .read()
        .unwrap()
        .group_of_core_input(input)
        .cloned()
}

pub fn core_input_requires_selection(input: &str) -> bool {
    global_registry()
        .read()
        .unwrap()
        .core_input_requires_selection(input)
}

pub fn registered_group_for_hook(hook: &str) -> Option<String> {
    global_registry().read().unwrap().group_for_hook(hook)
}

pub fn registered_group_for_resource(collection: &str) -> Option<String> {
    global_registry()
        .read()
        .unwrap()
        .group_for_resource(collection)
}

pub fn registered_core_inputs() -> Vec<&'static str> {
    global_registry().read().unwrap().core_inputs().to_vec()
}

pub fn registered_core_input_known(input: &str) -> bool {
    global_registry().read().unwrap().core_input_known(input)
}

pub fn registered_input_provider(group: &str, input: &str) -> Option<ProvidedSource> {
    global_registry()
        .read()
        .unwrap()
        .input_provider(group, input)
}

static CORE_INPUT_PROVIDERS: OnceLock<RwLock<BTreeMap<String, Arc<dyn CoreInputProvider>>>> =
    OnceLock::new();
static WORKSPACE_VIEW_PROVIDER: OnceLock<RwLock<Option<Arc<dyn WorkspaceViewProvider>>>> =
    OnceLock::new();

fn core_input_providers() -> &'static RwLock<BTreeMap<String, Arc<dyn CoreInputProvider>>> {
    CORE_INPUT_PROVIDERS.get_or_init(|| RwLock::new(BTreeMap::new()))
}

fn workspace_view_slot() -> &'static RwLock<Option<Arc<dyn WorkspaceViewProvider>>> {
    WORKSPACE_VIEW_PROVIDER.get_or_init(|| RwLock::new(None))
}

/// Registers an extension-supplied core input provider (idempotent per input name).
pub fn register_core_input_provider(name: &str, provider: Arc<dyn CoreInputProvider>) {
    core_input_providers()
        .write()
        .unwrap()
        .insert(name.to_owned(), provider);
}

/// Validates a handler's selection payload for a registered core input.
pub fn validate_core_input_selection(name: &str, selection: &Value) -> Result<()> {
    if let Some(provider) = core_input_providers().read().unwrap().get(name).cloned() {
        return provider.validate_selection(selection);
    }
    if registered_core_input_known(name) {
        if !selection.is_object() {
            return Err(err(
                "invalid_domain_package",
                format!("内核输入 {name} 的选择声明必须是 JSON 对象"),
            ));
        }
        return Ok(());
    }
    Err(err(
        "extension_unavailable",
        format!("本 Host 未注册内核输入 {name} 的提供者"),
    ))
}

/// Resolves a registered extension core input for a domain handler invocation.
pub fn provide_core_input(name: &str, input: &Value, selection: Option<&Value>) -> Result<Value> {
    let provider = core_input_providers()
        .read()
        .unwrap()
        .get(name)
        .cloned()
        .ok_or_else(|| {
            err(
                "extension_unavailable",
                format!("本 Host 未注册内核输入 {name} 的提供者"),
            )
        })?;
    provider.provide(input, selection)
}

/// Registers the active workspace view provider (implemented by `devdesk-engineering-adapters`).
pub fn register_workspace_view_provider(provider: Arc<dyn WorkspaceViewProvider>) {
    *workspace_view_slot().write().unwrap() = Some(provider);
}

/// Returns the registered workspace view provider, if an engineering workspace extension is active.
pub fn workspace_view_provider() -> Result<Arc<dyn WorkspaceViewProvider>> {
    workspace_view_slot()
        .read()
        .unwrap()
        .clone()
        .ok_or_else(|| {
            err(
                "extension_unavailable",
                "本 Host 未注册工程工作区视图适配器",
            )
        })
}

pub fn protected_workspace_paths(
    harness_paths: &[&str],
    active_extensions: Option<&[&str]>,
) -> Vec<String> {
    global_registry()
        .read()
        .unwrap()
        .protected_workspace_paths(harness_paths, active_extensions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_only_registry_has_no_extensions_and_accepts_dynamic_registration() {
        let mut registry = PlatformRegistry::kernel_only();
        assert!(registry.extensions().is_empty());
        assert!(registry.handler_known("spec.lint"));
        assert!(registry.handler_known("workflow.outputs.read"));
        assert!(registry.core_input_known("domain.entities"));
        assert!(!registry.handler_known("custom.ext.op"));
        assert_eq!(
            registry.protected_workspace_paths(&[".codex", ".agents"], None),
            vec![".codex", ".agents"]
        );

        let ext = ExtensionDescriptor {
            id: "sample.ext",
            version: 1,
            handlers: vec![RegisteredHandler {
                name: "custom.ext.op",
                semantics: ToolSemantics {
                    requires_network: true,
                    reconciliation: ReconciliationKind::RemotePublish,
                    ..ToolSemantics::standard()
                },
            }],
            core_inputs: vec!["sample.ext.snapshot"],
            core_input_selections: vec!["sample.ext.snapshot"],
            hooks: vec![Hook {
                name: "sample_hook",
                core: Some("sample.ext.snapshot"),
            }],
            resources: vec!["assets"],
            provided_inputs: vec![],
            protected_workspace_paths: vec![".sample"],
        };
        registry.register_extension(ext.clone()).unwrap();
        assert!(registry.handler_known("custom.ext.op"));
        assert!(
            registry
                .handler_semantics("custom.ext.op")
                .unwrap()
                .requires_network
        );
        assert_eq!(
            registry
                .group_of_handler("custom.ext.op")
                .unwrap()
                .reference(),
            "sample.ext/1"
        );
        assert!(registry.core_input_known("sample.ext.snapshot"));
        assert_eq!(
            registry.protected_workspace_paths(&[".codex", ".agents"], Some(&["sample.ext/1"])),
            vec![".sample", ".codex", ".agents"]
        );
        assert_eq!(
            registry.protected_workspace_paths(&[".codex", ".agents"], Some(&[])),
            vec![".codex", ".agents"]
        );

        // Duplicate extension and duplicate handler registrations must be rejected.
        assert!(registry.register_extension(ext).is_err());
        let conflict = ExtensionDescriptor {
            id: "other.ext",
            version: 1,
            handlers: vec![RegisteredHandler {
                name: "custom.ext.op",
                semantics: ToolSemantics::standard(),
            }],
            core_inputs: vec![],
            core_input_selections: vec![],
            hooks: vec![],
            resources: vec![],
            provided_inputs: vec![],
            protected_workspace_paths: vec![],
        };
        assert!(registry.register_extension(conflict).is_err());
    }
}
