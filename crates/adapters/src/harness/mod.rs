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
mod acp_log;
pub(crate) mod acp_setup;
pub(crate) mod toolchain;
pub use toolchain::{DomainSdkMount, register_domain_sdk};
mod acp_usage;
mod bridge;
pub(crate) mod claude;
mod claude_tools;
mod codex_history;
mod contract;
mod dsh;
pub(crate) mod egress;
mod environment;
pub use egress::register_control_plane;
mod pi;
mod protocol;
mod provider_limit;
mod routing;
mod runtime_workers;
mod startup;
mod stop_fence;
mod tool_visibility;
pub mod turn;
mod worker;
pub(crate) mod workspace;

use contract::*;
pub use contract::{managed_adapter_identity, provider_turn_text, validate_managed_adapter};
use protocol::*;
pub use routing::*;
pub(crate) const DSH_STARTUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
/// A turn whose provider sends nothing at all for this long is stalled. Longer
/// than a quiet tool run (a test suite), shorter than the step budgets it guards.
pub(crate) const STALL_LIMIT: std::time::Duration = std::time::Duration::from_secs(20 * 60);

/// How often a process looks for containers that nobody owns any more.
const UPKEEP: std::time::Duration = std::time::Duration::from_secs(5 * 60);
static LAST_UPKEEP: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

pub fn upkeep_due() -> bool {
    let last = LAST_UPKEEP.lock().unwrap_or_else(|p| p.into_inner());
    last.is_none_or(|last| last.elapsed() >= UPKEEP)
}

/// Frees the containers, networks, files and receipts of processes that ended without doing it, and
/// those that a busy engine refused to give up. Every process may do it for all others.
pub fn upkeep() {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // A sweep that is still running covers this one as well.
    let Ok(_one) = ONE.try_lock() else {
        return;
    };
    *LAST_UPKEEP.lock().unwrap_or_else(|p| p.into_inner()) = Some(std::time::Instant::now());
    let _span = crate::performance::Span::new("containers.upkeep");
    crate::domain_packages::sandbox::sweep();
    if !crate::domain_packages::sandbox::deployed() {
        egress::sweep();
        crate::docker::sweep();
    }
}

/// A stalled model stream: nothing received for `STALL_LIMIT` while no human
/// decision is pending, in a turn whose budget would otherwise wait longer.
pub(crate) fn stalled(
    now: std::time::Instant,
    last_output: std::time::Instant,
    budget: std::time::Duration,
    waiting_on_human: bool,
) -> bool {
    !waiting_on_human
        && budget > STALL_LIMIT
        && now.saturating_duration_since(last_output) >= STALL_LIMIT
}
struct Activity {
    dsh: dsh::RateLimit,
    limits: provider_limit::ProviderWatch,
    budget: std::time::Duration,
    deadline: std::time::Instant,
    /// When the provider last sent anything for this turn.
    last_output: std::time::Instant,
    turn: Id,
    request: u64,
    external: Option<String>,
    consumed: bool,
    terminal: Option<(ProviderTerminal, String)>,
    /// The provider's refusal behind a failed terminal.
    refused: Option<Error>,
    wait: Option<u64>,
    done: bool,
    buffered: Vec<Value>,
    serial: u64,
    assistant_item: u64,
}
impl Activity {
    fn begin(turn: Id, budget: std::time::Duration, limits: provider_limit::ProviderWatch) -> Self {
        let now = std::time::Instant::now();
        Self {
            dsh: Default::default(),
            limits,
            budget,
            deadline: now + budget,
            last_output: now,
            turn,
            request: 0,
            external: None,
            consumed: false,
            terminal: None,
            refused: None,
            wait: None,
            done: false,
            buffered: vec![],
            serial: 0,
            assistant_item: 0,
        }
    }
}
struct Request {
    id: Value,
    method: String,
    context_digest: Option<String>,
    answered: bool,
}
struct Worker {
    acp: Option<acp::Acp>,
    claude: Option<claude::Claude>,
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
mod provider_limit_tests;
#[cfg(test)]
mod tests;
