import type { Row } from "@devdesk/web-sdk";

const statuses: Record<string, string> = {
  active: "协作中",
  paused: "已接管",
  failed: "暂不可用",
  needs_reconciliation: "执行中断",
  budget_exhausted: "等待恢复",
  closed: "已结束",
};

/** Where the manager stands. An active one that has nothing left to do itself asks for a person. */
export function managerLabel(controller?: Row): string {
  if (!controller) return "";
  if (
    controller.status === "active" &&
    controller.run_state === "needs_attention"
  )
    return "需要处理";
  return statuses[controller.status] || controller.status;
}

/** Whether the Host takes a message to this manager. A stopped one is resumed first. */
export const managerAnswers = (controller?: Row): boolean =>
  ["active", "budget_exhausted"].includes(controller?.status);

/** Whether the manager can be resumed now: it stopped and its last turn has ended. */
export const managerResumable = (
  controller?: Row,
  view?: { managerHandoffBlocked?: boolean },
): boolean =>
  ["paused", "failed", "budget_exhausted"].includes(controller?.status) &&
  !view?.managerHandoffBlocked;

/** The Agent a manager was started with has left the catalog, so it cannot resume with it. */
export function managerAgentRetired(
  controller: Row | undefined,
  catalog: Row[],
): boolean {
  const agent: string | undefined = controller?.agent_revision_id;
  const agents = catalog.filter((row) => row.type === "agent");
  if (!agent || !agents.length) return false;
  const identity = agent.replace(/:[1-9]\d*$/, "");
  return !agents.some(
    (row) =>
      (row.id === agent || row.definition_id === identity) &&
      !row.template_archived &&
      !row.retired,
  );
}

/** Whether a person answers the step directly. Material the platform holds is passed on by
 * the manager, until the turns of the step are used up. */
export function takesStepInput(item: Row): boolean {
  if (item.status !== "waiting_input") return false;
  const material =
    item.failure_code === "platform_material_needed" ||
    item.recovery?.kind === "platform_material";
  return material ? item.recovery?.status === "exhausted" : !item.recovery;
}
