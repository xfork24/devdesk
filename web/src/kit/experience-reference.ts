import type { Row } from "../sdk/rpc-types";

export function experienceTitle(entry: Row) {
  return [entry.project_name || "全局", entry.work_name || entry.feature_name]
    .filter(Boolean)
    .join(" / ");
}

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

// Keep only a project-scoped lookup key. All display and command inputs come from the Host.
export function rememberedRequest(projectId: string, id?: string) {
  const key = "devdesk:improvement:" + projectId;
  try {
    if (id) sessionStorage.setItem(key, id);
    return sessionStorage.getItem(key) || "";
  } catch {
    return "";
  }
}
