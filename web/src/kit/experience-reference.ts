import type { Row } from "../sdk/rpc-types";

export function experienceKey(entry: Row) {
  return `${entry.project_id}:${entry.snapshot_id}`;
}

export function experienceSelectionKey(entry: Row) {
  return entry.discussion_turn_id
    ? `turn:${JSON.stringify([
        entry.project_id,
        entry.agent_instance_id,
        entry.session_id,
        entry.discussion_turn_id,
      ])}`
    : experienceKey(entry);
}
