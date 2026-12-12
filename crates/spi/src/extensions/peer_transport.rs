//! Bilateral, authenticated Host transport. Neither a worker tool nor a
//! project-store API. One installed link pins a single pair of Host identities.
use devdesk_domain::{Id, PeerMessage, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const VERSION: &str = "devdesk-peer/1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Letter {
    pub message: PeerMessage,
    pub turn_id: Id,
    pub call_id: Id,
    pub sent_at: u64,
    pub origin: Option<Id>,
    pub excerpts: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Exchange {
    /// Always reconcile a possibly lost write before delivering again.
    Lookup,
    Deliver(Box<Letter>),
    /// Reconfirm authority before opening a worker or beginning delegated work.
    Authorize,
    Revoke,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Packet {
    pub project_id: Id,
    pub session_id: Id,
    pub binding: String,
    pub id: Id,
    pub digest: String,
    pub operation: Exchange,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Acknowledgement {
    Received(u64),
    Missing,
    Authorized,
    Revoked,
    Rejected(String),
}

pub trait PeerTransport: Send + Sync {
    /// Stable local and authenticated remote public identities, in that order.
    fn hosts(&self) -> [Id; 2];
    /// The reply must be authenticated and bound to this exact request.
    /// An error means the result is unknown, never evidence of non-execution.
    fn exchange(&self, request: &Packet) -> Result<Acknowledgement>;
}

pub struct PeerLink(pub Arc<dyn PeerTransport>);

/// Multiple independently configured bilateral routes, indexed by verified remote identity.
#[derive(Default)]
pub struct PeerRoutes(pub std::collections::BTreeMap<Id, Arc<PeerLink>>);

/// Routing within this Host goes through the exact same protocol and never
/// returns a handle to the other project's store or execution engine.
type ProjectRoute = dyn Fn(&str, &str) -> Arc<PeerLink> + Send + Sync;
pub struct ProjectRoutes(pub Arc<ProjectRoute>);
