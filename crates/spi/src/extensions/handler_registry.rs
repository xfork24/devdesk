//! Dynamic registration of kernel and extension platform handlers, capabilities,
//! and domain-neutral tool semantics (P4 / M-1 & M-2).
use crate::extensions::{Hook, ProvidedInput};
pub use devdesk_domain::ToolCategory;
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

    /// The independently observable success predicate, when this verifier
    /// supports sealed sampling from business calls for the frozen step.
    fn sample_predicate(&self) -> Option<(&'static str, Value)> {
        None
    }

    /// Independent interpretation of an ordinary business execution. This
    /// must not change the operational recovery or grant trial authority.
    fn assess_business(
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
    /// The checks pass where they have to fail.
    MissingCoverage,
    /// The checks pass on the previous candidate. They were not tried on the version the work
    /// started from.
    MetByPrevious,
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
    /// Its writes stay in the project and are keyed by the execution and the arguments: asking
    /// again returns the first receipt. An Agent that was stopped may therefore start over.
    pub replayed_by_receipt: bool,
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
            replayed_by_receipt: false,
        }
    }

    /// Runs the tests of the project itself: independent checks or its own regression.
    pub const fn runs_project_tests(&self) -> bool {
        self.emits_verification_report || self.optional_when_input_field_null.is_some()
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

/// The most a handler's code may change. A definition can only claim `read_only` for a `Pure`
/// implementation; the ceiling is a fact about the code and changes only with the code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SideEffect {
    /// Reads only.
    Pure,
    /// Writes files in a workspace the call owns.
    WorkspaceWrite,
    /// Writes project records under OCC.
    ProjectWrite,
    /// Acts outside the Host (network, external services, containers).
    External,
}

/// The implementation contract a handler registers next to its code (§2.1 of the
/// tool-definition plan). The definition JSON owns names, schemas, categories and behavior;
/// these are the facts it may only tighten: the side-effect ceiling, whether the code may use
/// the network, its receipt verifier, its recovery class and its read-only operations.
/// `categories` and the behavior flags in `semantics` are the defaults an old revision without
/// `categories` / `semantics` gets, which is exactly how the handler behaved before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandlerContract {
    pub side_effect: SideEffect,
    pub categories: &'static [ToolCategory],
    pub semantics: ToolSemantics,
}

impl HandlerContract {
    /// A read-only handler; an Agent with a read-only permission may call it.
    pub const fn pure(categories: &'static [ToolCategory]) -> Self {
        Self {
            side_effect: SideEffect::Pure,
            categories,
            semantics: ToolSemantics::read_only(),
        }
    }

    /// A handler that commits project records.
    pub const fn project_write(categories: &'static [ToolCategory]) -> Self {
        Self {
            side_effect: SideEffect::ProjectWrite,
            categories,
            semantics: ToolSemantics::standard(),
        }
    }

    /// A handler that writes files in a workspace it owns.
    pub const fn workspace_write(categories: &'static [ToolCategory]) -> Self {
        Self {
            side_effect: SideEffect::WorkspaceWrite,
            categories,
            semantics: ToolSemantics::standard(),
        }
    }

    /// A handler that acts outside the Host.
    pub const fn external(categories: &'static [ToolCategory]) -> Self {
        Self {
            side_effect: SideEffect::External,
            categories,
            semantics: ToolSemantics::standard(),
        }
    }

    /// Replaces the default semantics. The read-only flag must stay consistent with the
    /// side-effect ceiling; `contract_is_consistent` checks that for every registration.
    pub const fn with(self, semantics: ToolSemantics) -> Self {
        Self { semantics, ..self }
    }

    /// The contract of a handler registered only through its semantics (an extension
    /// descriptor written before contracts existed, or a signed external manifest).
    pub const fn from_semantics(semantics: ToolSemantics) -> Self {
        let side_effect = if semantics.read_only_agent_call {
            SideEffect::Pure
        } else if semantics.requires_network {
            SideEffect::External
        } else {
            SideEffect::ProjectWrite
        };
        Self {
            side_effect,
            categories: &[ToolCategory::DataPlane],
            semantics,
        }
    }

    /// Read-only calls are only allowed for pure code, and network use only for external code.
    pub const fn is_consistent(&self) -> bool {
        (!self.semantics.read_only_agent_call || matches!(self.side_effect, SideEffect::Pure))
            && (!self.semantics.requires_network
                || matches!(self.side_effect, SideEffect::External))
    }
}

/// One implementation registered next to its code: its id (what a definition's `handler`
/// names) and its contract. Collected per module with [`handler_registrations!`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandlerRegistration {
    pub id: &'static str,
    pub contract: HandlerContract,
}

impl HandlerRegistration {
    pub fn registered(&self) -> RegisteredHandler {
        RegisteredHandler {
            name: Cow::Borrowed(self.id),
            semantics: self.contract.semantics,
        }
    }
}

/// Declares the handlers a module implements, next to their code:
///
/// ```ignore
/// handler_registrations! {
///     pub(crate) const HANDLERS = [
///         "spec.lint" => HandlerContract::pure(&[ToolCategory::Manager, ToolCategory::DataPlane]),
///     ];
/// }
/// ```
///
/// The kernel and each built-in extension assemble their registry from these constants; no
/// hand-written list of handler names exists anywhere else.
#[macro_export]
macro_rules! handler_registrations {
    ($(#[$meta:meta])* $vis:vis const $name:ident = [
        $( $id:literal => $contract:expr ),* $(,)?
    ];) => {
        $(#[$meta])*
        $vis const $name: &[$crate::handler_registry::HandlerRegistration] = &[
            $( $crate::handler_registry::HandlerRegistration { id: $id, contract: $contract } ),*
        ];
    };
}

static KERNEL_HANDLERS: OnceLock<Vec<HandlerRegistration>> = OnceLock::new();

/// Installs the kernel's handler registrations, assembled by `devdesk-core` from the modules
/// that implement them. Idempotent for the same set; a different set is rejected.
pub fn install_kernel_handlers(groups: &[&'static [HandlerRegistration]]) -> Result<()> {
    let flat: Vec<HandlerRegistration> = groups.iter().flat_map(|g| g.iter().copied()).collect();
    let mut seen = BTreeSet::new();
    for registration in &flat {
        if !seen.insert(registration.id) {
            return Err(err(
                "duplicate_handler",
                format!("内核处理器 {} 重复注册", registration.id),
            ));
        }
        if !registration.contract.is_consistent() {
            return Err(err(
                "invalid_handler_contract",
                format!("内核处理器 {} 的实现契约自相矛盾", registration.id),
            ));
        }
    }
    if let Some(current) = KERNEL_HANDLERS.get() {
        return if current == &flat {
            Ok(())
        } else {
            Err(err("duplicate_handler", "内核处理器已按另一组实现注册"))
        };
    }
    if KERNEL_HANDLERS.set(flat).is_err() {
        return Ok(());
    }
    // A registry created before the kernel was installed is rebuilt with the kernel in it.
    if let Some(global) = GLOBAL_REGISTRY.get() {
        let mut current = global.write().map_err(lock_poisoned)?;
        let mut next = PlatformRegistry::kernel_only();
        for descriptor in current.extensions.clone() {
            next.register_extension(descriptor)?;
        }
        next.dynamic_rpcs = current.dynamic_rpcs.clone();
        next.generation = current.generation.saturating_add(1);
        *current = next;
    }
    Ok(())
}

/// The installed kernel handler registrations (empty until `devdesk-core` installs them).
pub fn kernel_handler_registrations() -> &'static [HandlerRegistration] {
    KERNEL_HANDLERS.get().map(Vec::as_slice).unwrap_or(&[])
}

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
        for registration in kernel_handler_registrations() {
            let idx = registry.handlers.len();
            registry.handlers.push(registration.registered());
            registry
                .handler_index
                .insert(Cow::Borrowed(registration.id), (idx, None));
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

    /// The implementation contract of a registered handler. A kernel handler has the one it
    /// registered; an extension handler's is derived from the semantics its descriptor declares.
    pub fn handler_contract(&self, name: &str) -> Option<HandlerContract> {
        let (idx, ext) = self.handler_index.get(name)?;
        if ext.is_none()
            && let Some(registration) = kernel_handler_registrations()
                .iter()
                .find(|registration| registration.id == name)
        {
            return Some(registration.contract);
        }
        Some(HandlerContract::from_semantics(
            self.handlers[*idx].semantics,
        ))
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

/// The implementation contract of a registered platform handler.
pub fn handler_contract(name: &str) -> Option<HandlerContract> {
    read_global().handler_contract(name)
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
crate::handler_registrations! {
    pub(crate) const SAMPLE_KERNEL = [
        "spec.lint" => HandlerContract::pure(&[ToolCategory::Manager, ToolCategory::DataPlane]),
        "workflow.outputs.read" => HandlerContract::pure(&[ToolCategory::Control]),
    ];
}

/// Installs the sample kernel the SPI's own tests share (the set is process-wide).
#[cfg(test)]
pub(crate) fn install_test_kernel() {
    install_kernel_handlers(&[SAMPLE_KERNEL]).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_registrations_carry_their_contracts() {
        install_test_kernel();
        // The same set again is idempotent; another set is rejected.
        install_kernel_handlers(&[SAMPLE_KERNEL]).unwrap();
        assert!(install_kernel_handlers(&[]).is_err());
        let registry = PlatformRegistry::kernel_only();
        let contract = registry.handler_contract("spec.lint").unwrap();
        assert_eq!(contract.side_effect, SideEffect::Pure);
        assert_eq!(
            contract.categories,
            &[ToolCategory::Manager, ToolCategory::DataPlane]
        );
        assert!(
            registry
                .handler_semantics("spec.lint")
                .unwrap()
                .read_only_agent_call
        );
    }

    #[test]
    fn a_contract_cannot_be_read_only_and_writing() {
        let contradictory = HandlerContract::project_write(&[]).with(ToolSemantics::read_only());
        assert!(!contradictory.is_consistent());
        assert!(HandlerContract::pure(&[]).is_consistent());
    }

    #[test]
    fn kernel_only_registry_has_no_extensions_and_accepts_dynamic_registration() {
        install_test_kernel();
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
