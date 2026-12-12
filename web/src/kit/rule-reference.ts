// Only opaque, project-scoped references survive navigation. The Host checks
// the current confirmation, source turns and channel again before admitting.
export type Handoff = {
  rules: { session_id: string; digest: string };
  peer?: { session_id: string; message_id: string; digest: string };
  reply?: { session_id: string; message_id: string };
};
export const handoffKey = (project: string) =>
  "devdesk.rule-handoff." + project;

export function selectedRules(project: string): Handoff | undefined {
  try {
    const item = JSON.parse(
      sessionStorage.getItem(handoffKey(project)) || "null",
    );
    if (item?.rules?.session_id && /^[0-9a-f]{64}$/.test(item.rules.digest))
      return item;
  } catch {
    return undefined;
  }
}
