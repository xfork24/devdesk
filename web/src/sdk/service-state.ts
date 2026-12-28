import transitions from "./service-states.json" with { type: "json" };

export type ServiceStatus = keyof typeof transitions;

// A frozen snapshot may predate this client, or come from a newer server.
// Unknown states stay readable. Only a known live state can suggest a command.
// Actual permission and production offers are still decided by the Host.
export function serviceState(status: unknown) {
  const known =
    typeof status === "string" && Object.hasOwn(transitions, status);
  const rule = known ? transitions[status as ServiceStatus] : undefined;
  return {
    known,
    finished: rule?.end != null,
    outcome: rule?.end ?? null,
    canCancel: rule?.cancel === "cancelling",
    canReply: status === "waiting_interaction",
  };
}
