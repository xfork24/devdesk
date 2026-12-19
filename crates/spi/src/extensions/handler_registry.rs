//! Dynamic registration of kernel and extension platform handlers, capabilities,
//! and domain-neutral tool semantics (P4 / M-1 & M-2).
use crate::extensions::{Hook, ProvidedInput};
use devdesk_domain::{Result, err};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, OnceLock, RwLock},
};

/// Extension-supplied provider for a kernel input declared on a domain handler.
pub trait CoreInputProvider: Send + Sync {
    fn validate_selection(&self, _selection: &Value) -> Result<()> {
        Ok(())
    }

    fn provide(&self, input: &Value, selection: Option<&Value>) -> Result<Value>;
}

/// How the workflow engine reconciles or retries a platform tool step with durable effects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconciliationKind {
    #[default]
    None,
    /// Publishing a named state or snapshot with idempotent inspection and recovery.
    /// The wire value keeps its historical name so published manifests stay valid.
    #[serde(rename = "source_publication")]
    StatePublication,
    /// Opening a delivery target bound to a frozen state.
    /// The wire value keeps its historical name so published manifests stay valid.
    #[serde(rename = "delivery_open")]
    DeliveryStart,
    /// Finalizing a delivery target with post-finalization observation.
    /// The wire value keeps its historical name so published manifests stay valid.
    #[serde(rename = "delivery_merge")]
    DeliveryFinalize,
    /// Publishing to an external remote endpoint with network permission & retry bookkeeping.
    RemotePublish,
}

/// Only a verifier registered for the exact handler group can interpret a receipt.
/// Call ownership, role authority and immutable output identity stay in the engine.
pub trait ReceiptVerifier: Send + Sync + std::fmt::Debug {
    fn contract(&self) -> &'static str;
    fn assess(&self, arguments: &Value, receipt: &Value) -> Result<ReceiptAssessment>;

    /// Optional comparison evidence from the original, immutable platform action.
    /// Never sourced from caller-provided arguments or the reported verdict.
    fn assess_planned(
        &self,
        arguments: &Value,
        receipt: &Value,
        _plan: &Value,
    ) -> Result<ReceiptAssessment> {
        self.assess(arguments, receipt)
    }

    fn execution_failure(
        &self,
        _call: &str,
        _arguments: &Value,
        _receipt: &Value,
    ) -> Option<devdesk_domain::WorkflowFailure> {
        None
    }

    fn recovery(&self, _arguments: &Value, _receipt: &Value) -> Option<RecoveryAdvice> {
        None
    }
    /// A recovery may only target the subject witnessed by this verifier.
    fn matches_subject(&self, _subject: &Value, _receipt: &Value) -> bool {
        false
    }
    fn diagnostics(&self, _receipt: &Value) -> Value {
        Value::Null
    }
    fn original_contract(&self, _value: &Value) -> Option<Value> {
        None
    }
}

impl PartialEq for dyn ReceiptVerifier {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
impl Eq for dyn ReceiptVerifier {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvaluationOutcome {
    Passed,
    Failed,
    Environment,
    InsufficientEvidence,
    Inconclusive,
}

#[derive(Debug, serde::Serialize)]
pub struct ReceiptAssessment {
    pub outcome: EvaluationOutcome,
    pub reason: String,
    pub environment: Value,
    pub observation: Value,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum RecoveryAdvice {
    MissingCoverage,
    Environment,
    Assertion,
    ExpectedFailure,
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
    /// Preserves a workspace continuation snapshot across rework / supplemental input.
    pub preserves_workspace_continuation: bool,
    pub verifier: Option<&'static dyn ReceiptVerifier>,
    /// Emits a structured verification report eligible for automated recovery & rework analysis.
    pub emits_verification_report: bool,
    /// Emits a structured external verification failure that triggers workflow step failure evaluation.
    pub reports_external_verification_failure: bool,
    /// Supports independent check-authoring guidance when paired with an agent producer.
    pub supports_independent_check_authoring: bool,
    /// When set to `(input_port, field_name)`, the step is treated as unconfigured/skipped
    /// when that workflow input field is explicitly `null`.
    pub optional_when_input_field_null: Option<(&'static str, &'static str)>,
    /// Reconciliation / durable-effect recovery class.
    pub reconciliation: ReconciliationKind,
    /// For a handler that serves several operations selected by an `operation` argument: the
    /// operations that never change anything, so a read-only caller may use them.
    pub read_only_operations: &'static [&'static str],
    /// An argument whose presence makes an otherwise read-only operation effectful (it selects
    /// a billable provider, for example).
    pub effectful_when_argument: Option<&'static str>,
}

impl ToolSemantics {
    pub const fn standard() -> Self {
        Self {
            read_only_agent_call: false,
            requires_network: false,
            requires_runtime_lease: false,
            produces_workspace_snapshot: false,
            preserves_workspace_continuation: false,
            verifier: None,
            emits_verification_report: false,
            reports_external_verification_failure: false,
            supports_independent_check_authoring: false,
            optional_when_input_field_null: None,
            reconciliation: ReconciliationKind::None,
            read_only_operations: &[],
            effectful_when_argument: None,
        }
    }

    /// A handler whose listed operations are reads, unless `effectful_when_argument` is present.
    pub const fn read_only_operations(
        operations: &'static [&'static str],
        effectful_when_argument: Option<&'static str>,
    ) -> Self {
        Self {
            read_only_operations: operations,
            effectful_when_argument,
            ..Self::standard()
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredHandler {
    pub name: Cow<'static, str>,
    pub semantics: ToolSemantics,
}

/// Registration contract for a built-in extension module (such as an engineering group).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionDescriptor {
    pub id: Cow<'static, str>,
    pub version: u32,
    pub handlers: Vec<RegisteredHandler>,
    pub core_inputs: Vec<Cow<'static, str>>,
    pub core_input_selections: Vec<Cow<'static, str>>,
    pub hooks: Vec<Hook>,
    pub resources: Vec<Cow<'static, str>>,
    pub provided_inputs: Vec<ProvidedInput>,
    pub protected_workspace_paths: Vec<Cow<'static, str>>,
    /// Marks extensions that grant privileged host capabilities (e.g. repository, Docker,
    /// or external execution access) so install-time permission review flags them generically.
    pub privileged: bool,
    /// Earlier versions of this extension that this one can stand in for: a package that
    /// requires `id/N` for an `N` listed here is served by this descriptor. Empty by default,
    /// so a version satisfies only itself. An incompatible version lists none, and keeps its
    /// own handler names (`id.v2.op`) so the two can be registered side by side.
    pub satisfies: Vec<u32>,
}

impl ExtensionDescriptor {
    pub fn reference(&self) -> String {
        format!("{}/{}", self.id, self.version)
    }

    /// Every reference a package may write in `requires.extensions` to depend on this group.
    pub fn references(&self) -> Vec<String> {
        std::iter::once(self.reference())
            .chain(
                self.satisfies
                    .iter()
                    .map(|version| format!("{}/{version}", self.id)),
            )
            .collect()
    }

    /// Whether one of `required` names this group, by its own version or one it satisfies.
    pub fn is_required_by(&self, required: &[String]) -> bool {
        self.references()
            .iter()
            .any(|reference| required.contains(reference))
    }

    pub fn hook(&self, name: &str) -> Option<Hook> {
        self.hooks.iter().find(|hook| hook.name == name).cloned()
    }

    pub fn provided(&self, name: &str) -> Option<Cow<'static, str>> {
        self.provided_inputs
            .iter()
            .find(|input| input.name == name)
            .map(|input| input.source.clone())
    }

    pub fn handler_names(&self) -> Vec<Cow<'static, str>> {
        self.handlers
            .iter()
            .map(|handler| handler.name.clone())
            .collect()
    }
}

/// Core kernel platform handlers (domain-neutral).
pub const KERNEL_HANDLERS: &[RegisteredHandler] = &[
    RegisteredHandler {
        name: Cow::Borrowed("agent.message"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("spec.lint"),
        semantics: ToolSemantics::read_only(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("project.overview"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("project.records.list"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("project.record.read"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("project.artifact.read"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("project.resources"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("configuration.catalog"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("configuration.read"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("configuration.usage"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("configuration.change.preview"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("configuration.change.apply"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("configuration.transfer.stage"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("configuration.transfer.apply"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("configuration.transfer.cancel"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("configuration.transfer.status"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.start"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.inspect"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.events.read"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.outputs.read"),
        semantics: ToolSemantics::read_only(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.execution.inspect"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.step.dispatch"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.step.accept"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.step.input"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.step.retry"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.step.rework"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.rework.preview"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.execution.stop"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.pause"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.resume"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.cancel"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.change.preview"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.change.apply"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.materials.import"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.decision.request"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.execution.reconcile"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.complete"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.segment.dispatch"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.controller.wait"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.controller.notify"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("package.prepare"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("package.release"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("material.process"),
        semantics: ToolSemantics::read_only_operations(
            &[
                "inspect",
                "preview",
                "workbook_read",
                "ocr_options",
                "document_capabilities",
                "pdf_read",
                "sheet_read",
                "word_read",
                "image_info",
                "layout",
                "extract",
                // A selected OCR profile can invoke a billable provider.
                "recognize",
            ],
            Some("ocr"),
        ),
    },
    RegisteredHandler {
        name: Cow::Borrowed("query.workflow_delegation"),
        semantics: ToolSemantics::read_only(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.delegation.adopt"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.service"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("workflow.delegation.offer"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("materials.capture"),
        semantics: ToolSemantics::read_only(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("entities.create"),
        semantics: ToolSemantics::standard(),
    },
    RegisteredHandler {
        name: Cow::Borrowed("entities.patch"),
        semantics: ToolSemantics::standard(),
    },
];

/// In-memory registry of kernel handlers and dynamically registered extension modules.
#[derive(Clone, Debug, Default)]
pub struct PlatformRegistry {
    handlers: Vec<RegisteredHandler>,
    handler_index: BTreeMap<Cow<'static, str>, (usize, Option<usize>)>,
    extensions: Vec<ExtensionDescriptor>,
    core_inputs: Vec<Cow<'static, str>>,
    dynamic_rpcs: BTreeMap<String, String>,
    generation: u64,
}

impl PlatformRegistry {
    /// Creates a registry containing ONLY domain-neutral kernel handlers and kernel inputs.
    pub fn kernel_only() -> Self {
        let mut registry = Self {
            handlers: Vec::new(),
            handler_index: BTreeMap::new(),
            extensions: Vec::new(),
            core_inputs: vec![Cow::Borrowed("domain.entities")],
            dynamic_rpcs: BTreeMap::new(),
            generation: 0,
        };
        for handler in KERNEL_HANDLERS {
            let idx = registry.handlers.len();
            registry.handlers.push(handler.clone());
            registry
                .handler_index
                .insert(handler.name.clone(), (idx, None));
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
            if let Some(verifier) = handler.semantics.verifier
                && verifier.contract() != reference
            {
                return Err(err(
                    "verifier_contract_mismatch",
                    format!("校验器版本与扩展组 {reference} 不符"),
                ));
            }
            if self.handler_index.contains_key(handler.name.as_ref()) {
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
        for handler in &descriptor.handlers {
            let idx = self.handlers.len();
            self.handlers.push(handler.clone());
            self.handler_index
                .insert(handler.name.clone(), (idx, Some(ext_index)));
        }
        self.extensions.push(descriptor);
        self.generation = self.generation.saturating_add(1);
        Ok(())
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn unregister_extension(&mut self, reference: &str) -> Result<bool> {
        if self.extension_group(reference).is_none() {
            return Ok(false);
        }
        let mut next = Self::kernel_only();
        for descriptor in self
            .extensions
            .iter()
            .filter(|descriptor| descriptor.reference() != reference)
        {
            next.register_extension(descriptor.clone())?;
        }
        next.dynamic_rpcs = self.dynamic_rpcs.clone();
        next.dynamic_rpcs.retain(|_, owner| owner != reference);
        next.generation = self.generation.saturating_add(1);
        *self = next;
        Ok(true)
    }

    pub fn handler_names(&self) -> Vec<Cow<'static, str>> {
        self.handlers
            .iter()
            .map(|handler| handler.name.clone())
            .collect()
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

    pub(crate) fn extension_rpcs(&self) -> impl Iterator<Item = &String> {
        self.dynamic_rpcs.keys()
    }

    pub(crate) fn rpc_extension(&self, method: &str) -> Option<&str> {
        self.dynamic_rpcs.get(method).map(String::as_str)
    }

    /// The group a requirement names: the exact version if one is registered, otherwise the
    /// highest version that declares it satisfies the requirement.
    pub fn extension_group(&self, reference: &str) -> Option<&ExtensionDescriptor> {
        self.extensions
            .iter()
            .find(|group| group.reference() == reference)
            .or_else(|| {
                self.extensions
                    .iter()
                    .filter(|group| group.references().iter().any(|item| item == reference))
                    .max_by_key(|group| group.version)
            })
    }

    pub fn group_of_handler(&self, handler: &str) -> Option<&ExtensionDescriptor> {
        self.handler_index
            .get(handler)
            .and_then(|(_, ext)| ext.map(|idx| &self.extensions[idx]))
    }

    pub fn group_of_core_input(&self, input: &str) -> Option<&ExtensionDescriptor> {
        self.extensions
            .iter()
            .find(|group| group.core_inputs.iter().any(|item| item == input))
    }

    pub fn core_inputs(&self) -> &[Cow<'static, str>] {
        &self.core_inputs
    }

    pub fn core_input_known(&self, input: &str) -> bool {
        self.core_inputs.iter().any(|item| item == input)
            || self.group_of_core_input(input).is_some()
    }

    pub fn core_input_requires_selection(&self, input: &str) -> bool {
        self.extensions
            .iter()
            .any(|group| group.core_input_selections.iter().any(|item| item == input))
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
            .find(|group| group.resources.iter().any(|item| item == collection))
            .map(ExtensionDescriptor::reference)
    }

    pub fn input_provider(&self, group: &str, input: &str) -> Option<Cow<'static, str>> {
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
            let enabled = active_extensions.is_none_or(|active| {
                ext.references()
                    .iter()
                    .any(|own| active.contains(&own.as_str()))
            });
            if !enabled {
                continue;
            }
            for path in &ext.protected_workspace_paths {
                if seen.insert(path.to_string()) {
                    ordered.push(path.to_string());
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

fn lock_poisoned(error: impl std::fmt::Display) -> devdesk_domain::Error {
    err("storage", format!("平台注册表锁已损坏：{error}"))
}

pub(crate) fn read_global() -> std::sync::RwLockReadGuard<'static, PlatformRegistry> {
    global_registry()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Registers an extension module into the process-wide platform registry.
pub fn register_extension(descriptor: ExtensionDescriptor) -> Result<()> {
    global_registry()
        .write()
        .map_err(lock_poisoned)?
        .register_extension(descriptor)
}

/// Validates a complete registration before committing its durable changes.
pub fn publish_extension_descriptors(
    old: &[String],
    descriptors: Vec<ExtensionDescriptor>,
    inputs: Vec<(String, Arc<dyn CoreInputProvider>)>,
    rpc_methods: &[String],
    persist: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut current = global_registry().write().map_err(lock_poisoned)?;
    let mut next = current.clone();
    let previous_inputs: Vec<_> = old
        .iter()
        .filter_map(|reference| current.extension_group(reference))
        .flat_map(|descriptor| descriptor.core_inputs.iter().cloned())
        .collect();
    for reference in old {
        next.unregister_extension(reference)?;
    }
    let reference = descriptors.first().map(ExtensionDescriptor::reference);
    for descriptor in descriptors {
        next.register_extension(descriptor)?;
    }
    if let Some(reference) = reference {
        for method in rpc_methods {
            if crate::rpc_contracts::contract(method).is_some()
                || next.dynamic_rpcs.contains_key(method)
            {
                return Err(err(
                    "duplicate_extension",
                    format!("扩展 RPC {method} 已注册"),
                ));
            }
            next.dynamic_rpcs.insert(method.clone(), reference.clone());
        }
    }
    let mut providers = core_input_providers().write().map_err(lock_poisoned)?;
    for (name, _) in &inputs {
        if providers.contains_key(name) && !previous_inputs.iter().any(|input| input == name) {
            return Err(err(
                "duplicate_core_input",
                format!("内核输入 {name} 已由其他提供者注册"),
            ));
        }
    }
    persist()?;
    for name in &previous_inputs {
        providers.remove(name.as_ref());
    }
    providers.extend(inputs);
    *current = next;
    Ok(())
}

/// All platform handlers registered on this Host (kernel + registered extensions).
pub fn registered_platform_handlers() -> Vec<Cow<'static, str>> {
    read_global().handler_names()
}

/// Whether `name` is a registered platform handler on this Host.
pub fn handler_known(name: &str) -> bool {
    read_global().handler_known(name)
}

/// Domain-neutral semantic attributes for a registered platform handler.
pub fn handler_semantics(name: &str) -> Option<ToolSemantics> {
    read_global().handler_semantics(name)
}

/// All registered extension descriptors on this Host.
pub fn registered_extensions() -> Vec<ExtensionDescriptor> {
    read_global().extensions().to_vec()
}

pub fn registered_extension_group(reference: &str) -> Option<ExtensionDescriptor> {
    read_global().extension_group(reference).cloned()
}

pub fn registered_group_of_handler(handler: &str) -> Option<ExtensionDescriptor> {
    read_global().group_of_handler(handler).cloned()
}

pub fn registered_group_of_core_input(input: &str) -> Option<ExtensionDescriptor> {
    read_global().group_of_core_input(input).cloned()
}

pub fn core_input_requires_selection(input: &str) -> bool {
    read_global().core_input_requires_selection(input)
}

pub fn registered_group_for_hook(hook: &str) -> Option<String> {
    read_global().group_for_hook(hook)
}

pub fn registered_group_for_resource(collection: &str) -> Option<String> {
    read_global().group_for_resource(collection)
}

pub fn registered_core_inputs() -> Vec<Cow<'static, str>> {
    read_global().core_inputs().to_vec()
}

pub fn registered_core_input_known(input: &str) -> bool {
    read_global().core_input_known(input)
}

pub fn registered_input_provider(group: &str, input: &str) -> Option<Cow<'static, str>> {
    read_global().input_provider(group, input)
}

static CORE_INPUT_PROVIDERS: OnceLock<RwLock<BTreeMap<String, Arc<dyn CoreInputProvider>>>> =
    OnceLock::new();

fn core_input_providers() -> &'static RwLock<BTreeMap<String, Arc<dyn CoreInputProvider>>> {
    CORE_INPUT_PROVIDERS.get_or_init(|| RwLock::new(BTreeMap::new()))
}

/// Registers an extension-supplied core input provider (idempotent per input name).
pub fn register_core_input_provider(name: &str, provider: Arc<dyn CoreInputProvider>) {
    core_input_providers()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(name.to_owned(), provider);
}

/// Validates a handler's selection payload for a registered core input.
pub fn validate_core_input_selection(name: &str, selection: &Value) -> Result<()> {
    let provider = core_input_providers()
        .read()
        .map_err(lock_poisoned)?
        .get(name)
        .cloned();
    if let Some(provider) = provider {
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
        .map_err(lock_poisoned)?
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

pub fn protected_workspace_paths(
    harness_paths: &[&str],
    active_extensions: Option<&[&str]>,
) -> Vec<String> {
    read_global().protected_workspace_paths(harness_paths, active_extensions)
}

/// Returns true when the registered extension descriptor for `reference` (e.g. `foo.bar/1`)
/// explicitly declares `privileged: true`.
pub fn extension_is_privileged(reference: &str) -> bool {
    read_global()
        .extensions
        .iter()
        .any(|ext| ext.privileged && ext.references().iter().any(|own| own == reference))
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

        #[derive(Debug)]
        struct Balance;
        impl ReceiptVerifier for Balance {
            fn contract(&self) -> &'static str {
                "sample.ext/1"
            }
            fn assess(&self, args: &Value, receipt: &Value) -> Result<ReceiptAssessment> {
                let account = args["account"]
                    .as_str()
                    .ok_or_else(|| err("invalid_evidence", "缺账户"))?;
                if receipt["account"] != account {
                    return Err(err("invalid_evidence", "账户不符"));
                }
                let outcome = if receipt["debits"]
                    .as_u64()
                    .zip(receipt["credits"].as_u64())
                    .is_some_and(|(a, b)| a == b)
                {
                    EvaluationOutcome::Passed
                } else {
                    EvaluationOutcome::Failed
                };
                Ok(ReceiptAssessment {
                    outcome,
                    reason: "balanced".into(),
                    environment: args.clone(),
                    observation: receipt.clone(),
                })
            }
        }
        let ext = ExtensionDescriptor {
            id: "sample.ext".into(),
            version: 1,
            handlers: vec![RegisteredHandler {
                name: "custom.ext.op".into(),
                semantics: ToolSemantics {
                    verifier: Some(&Balance),
                    requires_network: true,
                    reconciliation: ReconciliationKind::RemotePublish,
                    ..ToolSemantics::standard()
                },
            }],
            core_inputs: vec!["sample.ext.snapshot".into()],
            core_input_selections: vec!["sample.ext.snapshot".into()],
            hooks: vec![Hook {
                name: "sample_hook".into(),
                core: Some("sample.ext.snapshot".into()),
            }],
            resources: vec!["assets".into()],
            provided_inputs: vec![],
            protected_workspace_paths: vec![".sample".into()],
            privileged: true,
            satisfies: Vec::new(),
        };
        let mut wrong = ext.clone();
        wrong.version = 2;
        assert_eq!(
            registry.register_extension(wrong).unwrap_err().code,
            "verifier_contract_mismatch"
        );
        assert!(!registry.handler_known("custom.ext.op"));
        registry.register_extension(ext.clone()).unwrap();
        let verifier = registry
            .handler_semantics("custom.ext.op")
            .unwrap()
            .verifier
            .unwrap();
        let args = serde_json::json!({"account":"A"});
        let mut receipt = serde_json::json!({"account":"A","debits":2,"credits":2});
        assert_eq!(
            verifier.assess(&args, &receipt).unwrap().outcome,
            EvaluationOutcome::Passed
        );
        receipt["credits"] = 3.into();
        assert_eq!(
            verifier.assess(&args, &receipt).unwrap().outcome,
            EvaluationOutcome::Failed
        );
        assert!(
            verifier
                .assess(&serde_json::json!({"account":"B"}), &receipt)
                .is_err()
        );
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
            id: "other.ext".into(),
            version: 1,
            handlers: vec![RegisteredHandler {
                name: "custom.ext.op".into(),
                semantics: ToolSemantics::standard(),
            }],
            core_inputs: vec![],
            core_input_selections: vec![],
            hooks: vec![],
            resources: vec![],
            provided_inputs: vec![],
            protected_workspace_paths: vec![],
            privileged: false,
            satisfies: Vec::new(),
        };
        assert!(registry.register_extension(conflict).is_err());
    }

    fn group(
        id: &'static str,
        version: u32,
        handler: &'static str,
        satisfies: &[u32],
    ) -> ExtensionDescriptor {
        ExtensionDescriptor {
            id: id.into(),
            version,
            handlers: vec![RegisteredHandler {
                name: handler.into(),
                semantics: ToolSemantics::standard(),
            }],
            core_inputs: vec![],
            core_input_selections: vec![],
            hooks: vec![],
            resources: vec![],
            provided_inputs: vec![],
            protected_workspace_paths: vec![],
            privileged: false,
            satisfies: satisfies.to_vec(),
        }
    }

    #[test]
    fn a_compatible_version_answers_for_the_ones_it_satisfies() {
        let mut registry = PlatformRegistry::default();
        registry
            .register_extension(group("acme.docs", 2, "acme.docs.read", &[1]))
            .unwrap();
        let both = ["acme.docs/1".to_owned()];
        let wanted = registry.extension_group("acme.docs/1").unwrap();
        assert_eq!(wanted.reference(), "acme.docs/2");
        assert!(wanted.is_required_by(&both));
        assert!(wanted.is_required_by(&["acme.docs/2".to_owned()]));
        assert!(!wanted.is_required_by(&["acme.docs/3".to_owned()]));
        assert!(registry.extension_group("acme.docs/3").is_none());
    }

    #[test]
    fn incompatible_versions_live_side_by_side_under_their_own_handler_names() {
        let mut registry = PlatformRegistry::default();
        registry
            .register_extension(group("acme.docs", 1, "acme.docs.read", &[]))
            .unwrap();
        registry
            .register_extension(group("acme.docs", 2, "acme.docs.v2.read", &[]))
            .unwrap();
        // Each requirement reaches its own version, and each handler its own group.
        assert_eq!(registry.extension_group("acme.docs/1").unwrap().version, 1);
        assert_eq!(registry.extension_group("acme.docs/2").unwrap().version, 2);
        assert_eq!(
            registry.group_of_handler("acme.docs.read").unwrap().version,
            1
        );
        assert_eq!(
            registry
                .group_of_handler("acme.docs.v2.read")
                .unwrap()
                .version,
            2
        );
        // The same handler name in the second version is a collision, which is why the naming
        // convention puts the version into incompatible handlers.
        assert!(
            registry
                .register_extension(group("acme.docs", 3, "acme.docs.read", &[]))
                .is_err()
        );
    }

    #[test]
    fn the_highest_satisfying_version_wins_when_the_exact_one_is_absent() {
        let mut registry = PlatformRegistry::default();
        registry
            .register_extension(group("acme.docs", 2, "acme.docs.read", &[1]))
            .unwrap();
        registry
            .register_extension(group("acme.docs", 3, "acme.docs.v3.read", &[1, 2]))
            .unwrap();
        assert_eq!(registry.extension_group("acme.docs/1").unwrap().version, 3);
        assert_eq!(registry.extension_group("acme.docs/2").unwrap().version, 2);
    }
}
