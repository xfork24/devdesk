//! Which fields a rule of the core writes, and which states an answer from outside can lead to.

/// Never change while a request lives, whatever happens to it.
pub(super) const PINNED: &[&str] = &[
    "id",
    "owner",
    "project_id",
    "service",
    "version",
    "digest",
    "contract",
    "input",
    "interaction_mode",
    "scope",
    "organization",
    "parent_request_id",
    "root_request_id",
    "created_at",
];

/// Compared after every event that is decided again.
pub(super) const DECIDED: &[&str] = &[
    "status",
    "step",
    "state",
    "files",
    "result",
    "wake_at",
    "person_wait",
    "idle_steps",
    "interaction",
    "receipt",
    "progress",
    "pending",
    "close_as",
    "cancelled_by",
    "tx_abort",
    "deferrals",
    "step_errors",
    "lease_losses",
    "lease_losses_total",
    "intent",
    "child",
    "children",
    "join",
];

/// The same of a private child.
pub(super) const CHILD: &[&str] = &[
    "status",
    "step",
    "state",
    "result",
    "wake_at",
    "idle_steps",
    "interaction",
    "receipt",
    "deferrals",
    "step_errors",
    "child",
    "children",
    "join",
];

/// Unchanged by an event that nobody decides.
pub(super) const KEPT: &[&str] = &[
    "status",
    "step",
    "state",
    "result",
    "close_as",
    "cancelled_by",
    "tx_abort",
    "deferrals",
    "step_errors",
    "lease_losses",
    "lease_losses_total",
    "join",
];

/// Written by the core or by nobody: never taken from the record in place of a port's answer.
pub(super) const OWN: &[&str] = &[
    "id",
    "revision",
    "step",
    "state",
    "continuation",
    "decision",
    "intent",
    "progress",
    "wake_at",
    "person_wait",
    "idle_steps",
    "result",
    "error",
    "last_step_error",
    "deferrals",
    "step_errors",
    "lease_losses",
    "lease_losses_total",
    "close_as",
    "cancelled_by",
    "tx_abort",
    "node",
    "epoch",
];

/// Stands for the event of a port whose answer was taken from the record.
pub(super) const ANSWERED: &str = "";

/// The events of such an answer, each with the state it leaves the request in.
pub(super) const ANSWERS: &[(&str, &str)] = &[
    ("agent.required", "waiting_agent"),
    ("transaction.required", "blocked"),
    ("transaction.resolved", "queued"),
    ("child.accepted", "running"),
    ("child.observed", "running"),
    ("child.adopted", "running"),
    ("interaction.required", "waiting_interaction"),
    ("delegation.required", "waiting_child"),
];

/// The state after an event that is not decided. Every other one leaves the state as it was.
pub(super) const STATES: &[(&str, &str)] = &[
    ("request.started", "running"),
    ("request.released", "queued"),
    ("effect.prepared", "running"),
    ("interaction.required", "waiting_interaction"),
    ("interaction.vote", "waiting_interaction"),
    ("interaction.resolved", "queued"),
    ("signals.resolved", "queued"),
    ("delivery.accepted", "queued"),
    ("delegation.accepted", "queued"),
];

/// Events of the ledger, of its operator and of the driver.
pub(super) fn business(event: &str) -> bool {
    event.starts_with("transaction.") || event.starts_with("saga.")
}
