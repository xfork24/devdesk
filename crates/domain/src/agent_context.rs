//! Versioned, read-only context access shared by every Agent identity.
//!
//! The protocol's tool definitions are published factory catalog revisions; the kernel reads
//! the ones the catalog selects for protocol v1 (the core's `agent_context_tools`).

pub const AGENT_CONTEXT_PROTOCOL: &str = "devdesk-agent-context/v1";
