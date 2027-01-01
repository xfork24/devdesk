//! An explicit reconciliation is a new, versioned authorization. Its immutable
//! observations never rewrite the old callback's versions. An explicit
//! source-publication rework can only write the original ref at its frozen expected state.
use crate::{
    concurrency::*,
    governance::{record, update_record},
    platform_facts::{PlatformAction, PlatformPlan, one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_outputs::WorkflowOutputProof,
    workflow_resources::{WorkflowResources, version},
    *,
};

mod admission;
mod driver;
mod observation;
mod predicates;
mod repair_and_failure;
mod retry_calls;
mod unstarted_input;

pub(crate) use driver::retry_pending;
pub use predicates::interrupted_agent_retry_safe;
use predicates::*;
pub(crate) use predicates::{
    INTERRUPTED_AGENT, OBSERVED_AFTER_STOP, cut_off, result_kept_after_stop,
};
#[derive(Serialize, Deserialize)]
pub(super) enum ReconciliationFact {
    Pending,
    InterruptedTool {
        receipt: Option<ToolReceipt>,
    },
    Platform {
        receipt: Value,
    },
    PlatformNotApplied {
        source: Id,
        error: Error,
    },
    External {
        receipt: ToolReceipt,
    },
    Agent {
        observation: Value,
    },
    ReadOnlyAgentFailed {
        observation: Value,
    },
    InterruptedAgent {
        observation: Value,
    },
    AgentStartNotApplied {
        source: Id,
        error: Error,
    },
    AgentInputNotAdmitted {
        source: Id,
        error: Error,
    },
    AgentInputNotStarted {
        source: ResourceVersion,
    },
    WorkspaceContinuation {
        failed_turn_id: Id,
        previous_turn_id: Id,
    },
    NotApplied {
        source: Id,
    },
    HumanEffect {
        resolution: String,
        evidence: String,
    },
}

#[cfg(test)]
mod tests;
