import type { Row } from "../sdk/rpc-types";

export const date = (t: number) =>
  new Date(t).toLocaleString("zh-CN", { hour12: false });
/** The manager of this work no longer goes on by itself: it stopped, or it asks for a person.
 * One the platform restarts later is still on its way. */
export function waitingManager(task: Row): Row | undefined {
  if (!["agent-workflow", "agent-auto"].includes(task.mode)) return undefined;
  return task.controllers?.find(({ status, state }: Row) =>
    status === "active"
      ? state === "needs_attention"
      : [
          "paused",
          "failed",
          "needs_reconciliation",
          "budget_exhausted",
        ].includes(status) &&
        !["timeout_recovery", "rate_limited"].includes(state),
  );
}
export function group(task: Row) {
  if (task.status === "cancelled") return "已取消";
  if (task.cancel_requested && task.status !== "completed") return "取消中";
  if (task.pending)
    return task.decisions?.some(
      (d: Row) => d.can_decide || d.can_delegate || d.can_revoke,
    )
      ? "我的决定"
      : "等待决定";
  if (task.status === "completed" && task.completion_id) return "已交付";
  if (
    task.paused ||
    task.alerts?.some((id: string) => id !== "cost_incomplete") ||
    task.status === "failed" ||
    (task.status !== "completed" && waitingManager(task)) ||
    task.steps?.some((s: Row) =>
      [
        "failed",
        "waiting_input",
        "waiting_confirmation",
        "needs_reconciliation",
      ].includes(s.status),
    )
  )
    return "受阻";
  return "正在推进";
}
export function nextAction(task: Row) {
  if (task.status === "cancelled") return "工作已取消";
  if (group(task) === "取消中")
    return task.alerts?.includes("effect_unknown") ||
      task.steps?.some((s: Row) => s.status === "needs_reconciliation")
      ? "已请求取消，正在停止原执行"
      : "已请求取消，等待执行停止后即可删除";
  const step =
    task.steps?.find((s: Row) =>
      [
        "failed",
        "waiting_input",
        "waiting_confirmation",
        "needs_reconciliation",
      ].includes(s.status),
    ) || task.steps?.find((s: Row) => s.status === "running");
  const responsible =
    step?.agent ||
    task.controllers?.find((c: Row) => c.status === "active")?.role;
  if (group(task) === "等待决定") return "等待授权人员作出决定";
  if (task.pending) return `请核对 ${task.pending} 项决定`;
  if (task.paused) return "工作已暂停，请负责人核对后恢复";
  if (
    task.alerts?.includes("effect_unknown") ||
    step?.status === "needs_reconciliation"
  )
    return "打开工作流程，重试中断的步骤";
  if (task.status === "completed")
    return task.completion_id ? "工作流已验收" : "等待完成记录";
  if (task.status === "failed") return "工作执行失败";
  const manager = waitingManager(task);
  if (manager)
    return manager.status === "active"
      ? "团队主管需要您处理，请打开工作回复"
      : "团队主管已停止，请打开工作恢复";
  return (
    [responsible, step?.step, step?.reason].filter(Boolean).join(" · ") ||
    "等待调度进展"
  );
}
