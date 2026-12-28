//! Domain-agnostic SPI contracts, concurrency primitives, extension registries,
//! RPC contract inventory, and Domain Protocol v3 capability negotiation.
//!
//! This internal sub-crate sits directly above `devdesk-domain` with zero dependency
//! on workflow orchestration, SQLite storage, or concrete host adapters, allowing
//! `devdesk-core`, L1 extensions, and tooling to compile against a small stable SPI layer.
#[path = "resources/concurrency.rs"]
pub mod concurrency;
#[path = "protocol/domain_protocol.rs"]
pub mod domain_protocol;
#[path = "extensions/driver_capabilities.rs"]
pub mod driver_capabilities;
#[path = "extensions/extension_manifest.rs"]
pub mod extension_manifest;
#[path = "extensions/extensions.rs"]
pub mod extensions;
#[path = "extensions/handler_registry.rs"]
pub mod handler_registry;
#[path = "extensions/peer_transport.rs"]
pub mod peer_transport;
#[path = "protocol/rpc_contracts.rs"]
pub mod rpc_contracts;
#[path = "extensions/tool_binding.rs"]
pub mod tool_binding;

pub use concurrency::{
    CommitReceipt, PreparedChangeSet, ReadSet, ResourceChange, ResourceKey, ResourceSnapshot,
    ResourceVersion, StoreNamespace,
};
pub use driver_capabilities::{
    DriverCapabilities, driver_capabilities, driver_supports, install_driver_capabilities,
};
pub use handler_registry::{
    CoreInputProvider, ExtensionDescriptor, HandlerContract, HandlerRegistration, PlatformRegistry,
    ReconciliationKind, RegisteredHandler, SideEffect, ToolCategory, ToolSemantics,
    core_input_requires_selection, extension_is_privileged, handler_known, handler_semantics,
    protected_workspace_paths, provide_core_input, register_core_input_provider,
    register_extension, validate_core_input_selection,
};

#[path = "protocol/service_binding.rs"]
pub mod service_binding;
