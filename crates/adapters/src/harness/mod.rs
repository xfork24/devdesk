//! Managed provider workers. Installation layers are shared; state and protocol connections are not.
use super::*;
use crate::{
    credentials::CredentialVault,
    docker::{ContainerPurpose, ContainerSpec, DockerSandbox},
    jsonl::JsonlProcess,
};
use ports::{
    ConversationObservation as Obs, ProviderTerminal, SessionReceipt, SessionStart, TurnDispatch,
    WorkerStop,
};
use std::{collections::HashMap, sync::Arc};

pub(crate) mod acp;
pub(crate) mod acp_setup;
pub(crate) mod toolchain;
pub use toolchain::{DomainSdkMount, register_domain_sdk};
mod acp_usage;
mod bridge;
mod contract;
mod dsh;
pub(crate) mod egress;
pub use egress::register_control_plane;
mod pi;
mod protocol;
mod routing;
mod runtime_workers;
mod startup;
mod stop_fence;
mod worker;
mod workspace;

use contract::*;
pub use contract::{managed_adapter_identity, provider_turn_text, validate_managed_adapter};
use protocol::*;
pub use routing::*;
pub(crate) const DSH_STARTUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
struct Activity {
    dsh: dsh::RateLimit,
    budget: std::time::Duration,
    deadline: std::time::Instant,
    turn: Id,
    request: u64,
    external: Option<String>,
    consumed: bool,
    terminal: Option<(ProviderTerminal, String)>,
    wait: Option<u64>,
    done: bool,
    buffered: Vec<Value>,
    serial: u64,
    assistant_item: u64,
}
struct Request {
    id: Value,
    method: String,
    context_digest: Option<String>,
    answered: bool,
}
struct Worker {
    acp: Option<acp::Acp>,
    workspace_dir: PathBuf,
    permissions: Option<ExecutionPermissions>,
    wire: JsonlProcess,
    provider: HarnessProvider,
    session: String,
    operation: Id,
    container: String,
    image: String,
    log: PathBuf,
    activity: Option<Activity>,
    requests: HashMap<String, Request>,
}
type Cell = Arc<Mutex<Option<Worker>>>;
pub struct RuntimeWorkers {
    cache: crate::storage_maintenance::CodexCache,
    root: PathBuf,
    cells: Mutex<HashMap<Id, Cell>>,
    starts: Mutex<HashMap<Id, startup::Start>>,
    wakeups: Arc<store_changes::StoreChanges>,
}

#[cfg(test)]
mod protocol_tests;
#[cfg(test)]
mod tests;
