//! Composition root for built-in L1 extensions.
//!
//! This is the only production Host code that names an L1 crate. Adding a built-in
//! extension means a dependency (and feature) in `Cargo.toml` plus one entry in
//! `register_builtin_extensions` and `execution_adapters`; no other Host module changes.
//! `check-architecture.py` rejects any other production reference to an L1 crate.
use devdesk_core::ports::ExecutionAdapters;
use devdesk_domain::Result;
use std::path::Path;

/// Registers every built-in L1 extension compiled into this Host. Safe to call repeatedly.
pub(crate) fn register_builtin_extensions() {
    devdesk_adapters::register_core_extensions();
    // Agent containers get the same domain SDK the Host checks candidates with.
    if let Ok(sdk) = crate::material_processor::sdk_root() {
        devdesk_adapters::register_domain_sdk(sdk);
    }
    #[cfg(feature = "builtin-engineering")]
    devdesk_engineering_adapters::register();
}

/// Native execution adapters for `root`, wired with the L1 adapters this build includes.
pub(crate) fn execution_adapters(root: &Path) -> Result<ExecutionAdapters> {
    #[cfg(feature = "builtin-engineering")]
    return devdesk_engineering_adapters::execution_adapters(root);
    #[cfg(not(feature = "builtin-engineering"))]
    return devdesk_adapters::noop_execution_adapters(root);
}
