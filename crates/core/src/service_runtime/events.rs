//! The names of service events. Both hosts record from these lists, and
//! `schemas/service-api.schema.json` publishes them to external platforms.

/// Types an external platform may receive from `/service/events`, the feed and webhooks.
/// The development ledger records nothing else.
pub const PUBLIC: &[&str] = &[
    "request.accepted",
    "request.started",
    "request.progress",
    "request.completed",
    "request.failed",
    "request.cancelling",
    "request.cancelled",
    "request.feedback",
    "progress",
    "message",
    "file.available",
    "interaction.required",
    "interaction.closed",
    "interaction.resolved",
    "delivery.acknowledged",
    "call.accepted",
    "call.progress",
    "controller.accepted",
    "controller.answered",
    "controller.delivered",
    "controller.failed",
    "controller.cancelled",
];

/// Types a cluster records in the timeline of a request. Only the `service.events` RPC
/// returns them as written; [`exposed`] gives their public name.
pub const TIMELINE: &[&str] = &[
    "request.accepted",
    "request.started",
    "request.progress",
    "request.completed",
    "request.failed",
    "request.cancelling",
    "request.cancelled",
    "request.blocked",
    "request.migrated",
    "request.released",
    "request.resumed",
    "file.available",
    "interaction.required",
    "interaction.resolved",
    "interaction.vote",
    "effect.prepared",
    "effect.deferred",
    "signals.required",
    "signals.resolved",
    "transaction.required",
    "transaction.changed",
    "transaction.disputed",
    "transaction.resolved",
    "agent.required",
    "agent.claimed",
    "agent.checkpoint",
    "agent.yielded",
    "agent.reconciled",
    "agent.closed",
    "agent.model_call",
    "agent.model_answered",
    "agent.released",
    "agent.resumed",
    "tool.proposed",
    "tool.approved",
    "tool.rejected",
    "tool.approval_void",
    "tool.committed",
    "delivery.accepted",
    "delivery.rejected",
    "child.accepted",
    "child.waiting",
    "child.progress",
    "child.question",
    "child.observed",
    "child.completed",
    "child.adopted",
    "delegation.required",
    "delegation.accepted",
    "delegation.withdrawn",
    "saga.approve",
    "saga.approval_void",
    "saga.permit",
    "saga.dispatched",
    "saga.probe",
    "saga.observed",
    "saga.inverse",
    "saga.resume",
    "saga.settle",
    "saga.close_permit",
    "saga.close_unsent",
    "saga.review",
    "saga.reviewed",
    "saga.abort",
];

/// The name under which the development ledger records what the core calls `kind`.
pub fn recorded(kind: &str) -> &str {
    if PUBLIC.contains(&kind) {
        kind
    } else {
        "message"
    }
}

/// The public name of a timeline event. Sequence numbers stay continuous because an
/// internal type is renamed, never dropped.
pub fn exposed<'a>(status: Option<&str>, kind: Option<&'a str>) -> &'a str {
    match status {
        Some("completed") => "request.completed",
        Some("failed") => "request.failed",
        Some("cancelled") => "request.cancelled",
        Some("cancelling") => "request.cancelling",
        _ => kind
            .filter(|kind| PUBLIC.contains(kind))
            .unwrap_or("request.progress"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_listed_once() {
        for list in [PUBLIC, TIMELINE] {
            let unique: std::collections::BTreeSet<_> = list.iter().collect();
            assert_eq!(unique.len(), list.len());
        }
    }

    #[test]
    fn an_internal_type_reaches_a_platform_as_progress() {
        for kind in TIMELINE {
            let name = exposed(Some("running"), Some(kind));
            assert!(PUBLIC.contains(&name), "{kind}");
            if !PUBLIC.contains(kind) {
                assert_eq!(name, "request.progress", "{kind}");
            }
        }
        assert_eq!(
            exposed(Some("completed"), Some("saga.settle")),
            "request.completed"
        );
        assert_eq!(exposed(None, None), "request.progress");
    }
}
