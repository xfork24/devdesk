//! The kernel's handler registry, assembled from the modules that implement the handlers.
//!
//! Each module declares its handlers with `handler_registrations!` next to their code. The
//! SPI registry only receives them through [`ensure_kernel`], which every accessor below runs
//! first, so no caller can observe a registry without the kernel. This module shadows the
//! SPI's global accessors of the same name; everything else is re-exported unchanged.
use devdesk_domain::{Result, ToolDefinition};
use devdesk_spi::handler_registry as spi;
pub use devdesk_spi::handler_registry::*;
pub use devdesk_spi::tool_binding::{
    check_declared, declared_from_contract, reconciliation_name, resolve,
};
use serde_json::Value;
use std::{borrow::Cow, sync::Arc, sync::Once};

/// Every module that implements kernel handlers, in a fixed order.
const KERNEL_HANDLER_GROUPS: &[&[HandlerRegistration]] = &[
    crate::agent_messages::HANDLERS,
    crate::agent_context::HANDLERS,
    crate::spec_lint::HANDLERS,
    crate::manager_workspace::HANDLERS,
    crate::controllers::HANDLERS,
    crate::platform_facts::HANDLERS,
];

/// Installs the kernel handlers into the SPI registry once per process.
pub fn ensure_kernel() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        spi::install_kernel_handlers(KERNEL_HANDLER_GROUPS)
            .expect("kernel handler registrations are consistent");
    });
}

/// A fresh registry holding only the kernel handlers.
pub fn kernel_registry() -> PlatformRegistry {
    ensure_kernel();
    PlatformRegistry::kernel_only()
}

pub fn register_extension(descriptor: ExtensionDescriptor) -> Result<()> {
    ensure_kernel();
    spi::register_extension(descriptor)
}

pub fn publish_extension_descriptors(
    old: &[String],
    descriptors: Vec<ExtensionDescriptor>,
    inputs: Vec<(String, Arc<dyn CoreInputProvider>)>,
    rpc_methods: &[String],
    persist: impl FnOnce() -> Result<()>,
) -> Result<()> {
    ensure_kernel();
    spi::publish_extension_descriptors(old, descriptors, inputs, rpc_methods, persist)
}

pub fn registered_platform_handlers() -> Vec<Cow<'static, str>> {
    ensure_kernel();
    spi::registered_platform_handlers()
}

pub fn handler_known(name: &str) -> bool {
    ensure_kernel();
    spi::handler_known(name)
}

pub fn handler_semantics(name: &str) -> Option<ToolSemantics> {
    ensure_kernel();
    spi::handler_semantics(name)
}

pub fn handler_contract(name: &str) -> Option<HandlerContract> {
    ensure_kernel();
    spi::handler_contract(name)
}

pub fn registered_extensions() -> Vec<ExtensionDescriptor> {
    ensure_kernel();
    spi::registered_extensions()
}

pub fn registered_extension_group(reference: &str) -> Option<ExtensionDescriptor> {
    ensure_kernel();
    spi::registered_extension_group(reference)
}

pub fn registered_group_of_handler(handler: &str) -> Option<ExtensionDescriptor> {
    ensure_kernel();
    spi::registered_group_of_handler(handler)
}

pub fn registered_group_of_core_input(input: &str) -> Option<ExtensionDescriptor> {
    ensure_kernel();
    spi::registered_group_of_core_input(input)
}

pub fn core_input_requires_selection(input: &str) -> bool {
    ensure_kernel();
    spi::core_input_requires_selection(input)
}

pub fn registered_group_for_hook(hook: &str) -> Option<String> {
    ensure_kernel();
    spi::registered_group_for_hook(hook)
}

pub fn registered_group_for_resource(collection: &str) -> Option<String> {
    ensure_kernel();
    spi::registered_group_for_resource(collection)
}

pub fn registered_core_inputs() -> Vec<Cow<'static, str>> {
    ensure_kernel();
    spi::registered_core_inputs()
}

pub fn registered_core_input_known(input: &str) -> bool {
    ensure_kernel();
    spi::registered_core_input_known(input)
}

pub fn registered_input_provider(group: &str, input: &str) -> Option<Cow<'static, str>> {
    ensure_kernel();
    spi::registered_input_provider(group, input)
}

pub fn validate_core_input_selection(name: &str, selection: &Value) -> Result<()> {
    ensure_kernel();
    spi::validate_core_input_selection(name, selection)
}

pub fn provide_core_input(name: &str, input: &Value, selection: Option<&Value>) -> Result<Value> {
    ensure_kernel();
    spi::provide_core_input(name, input, selection)
}

pub fn protected_workspace_paths(
    harness_paths: &[&str],
    active_extensions: Option<&[&str]>,
) -> Vec<String> {
    ensure_kernel();
    spi::protected_workspace_paths(harness_paths, active_extensions)
}

pub fn extension_is_privileged(reference: &str) -> bool {
    ensure_kernel();
    spi::extension_is_privileged(reference)
}

/// Checks a `platform` definition against the implementation it binds to (installation).
pub fn validate_platform_definition(definition: &ToolDefinition) -> Result<()> {
    ensure_kernel();
    devdesk_spi::tool_binding::validate_platform_definition(definition)
}

/// The semantics a `platform` definition runs with, or `None` for an unknown handler.
pub fn definition_semantics(definition: &ToolDefinition) -> Option<ToolSemantics> {
    ensure_kernel();
    devdesk_spi::tool_binding::definition_semantics(definition)
}

/// A definition's categories, falling back to its implementation's default.
pub fn definition_categories(definition: &ToolDefinition) -> Vec<ToolCategory> {
    ensure_kernel();
    devdesk_spi::tool_binding::definition_categories(definition)
}

/// Whether a registered handler's default categories include `category`.
pub fn handler_in_category(handler: &str, category: ToolCategory) -> bool {
    ensure_kernel();
    devdesk_spi::tool_binding::handler_in_category(handler, category)
}

/// Kernel handlers whose default categories include `category`, in registration order.
pub fn handlers_in_category(category: ToolCategory) -> Vec<&'static str> {
    ensure_kernel();
    devdesk_spi::tool_binding::handlers_in_category(category)
}

/// The categories of a stored tool definition (as JSON); see [`definition_categories`].
pub fn stored_definition_categories(definition: &Value) -> Vec<ToolCategory> {
    match serde_json::from_value::<ToolDefinition>(definition.clone()) {
        Ok(decoded) => definition_categories(&decoded),
        Err(_) => Vec::new(),
    }
}

/// The semantics of a stored tool definition (as JSON), decoding it when it is a `platform`
/// definition and otherwise falling back to the handler named by `qualified_name`.
pub fn stored_definition_semantics(definition: &Value) -> Option<ToolSemantics> {
    match serde_json::from_value::<ToolDefinition>(definition.clone()) {
        Ok(decoded) if decoded.implementation == "platform" => definition_semantics(&decoded),
        _ => definition["qualified_name"]
            .as_str()
            .and_then(handler_semantics),
    }
}
