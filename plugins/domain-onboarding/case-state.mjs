// Where an onboarding case stands and what a person can do next. No page code here.
const serviceStatuses = {
  queued: "已受理",
  running: "办理中",
  waiting_interaction: "待答复",
  blocked: "办理中断",
  cancelling: "停止中",
  cancelled: "已取消",
  completed: "已交付",
  failed: "未完成",
};

/** The category of a case and its one-line conclusion. */
export function conclusion(item) {
  const state = item.state || item.workflow;
  // A failed request has ended for good. Only the steps of a workflow run again.
  if (item.state === "failed")
    return [
      "attention",
      (item.problem || "执行失败").replace(/[。.]+$/, "") +
        "。本次请求已结束，请新建接入重新提交",
    ];
  if (state === "failed") return ["attention", "执行失败，可在工作流程中重试"];
  if (state === "cancelled") return ["stopped", "已取消"];
  if (state === "completed") {
    if (item.handedOver) return ["done", "首单已核验，交接完成"];
    if (item.service) return ["done", "已交付"];
    return ["done", item.verified ? "已验收" : "流程已完成，等待完成记录"];
  }
  if (state === "cancelling" || item.cancelRequested)
    return ["active", "取消中"];
  if (item.paused) return ["attention", "已暂停"];
  if (state === "waiting_interaction")
    return ["attention", item.waiting || "待答复"];
  const pending = {
    waiting_confirmation: "待确认",
    waiting_input: "待补充",
    awaiting_acceptance: "待接纳",
    needs_reconciliation: "执行中断，可在工作流程中重试",
    failed: "执行失败，可在工作流程中重试",
    blocked: "需要处理",
  };
  const blocked = pending[state] || pending[item.workflow];
  if (blocked) return ["attention", blocked];
  return [
    "active",
    serviceStatuses[state] || (item.execution ? "等待规划" : "待提交"),
  ];
}

/** What a person can still do about a release: go on with it, take it back, or sign again. */
export function releaseMoves(job) {
  const resign =
    job.state === "blocked" && job.error?.code === "decision_withdrawn";
  return {
    resign,
    resume: job.state === "blocked" && !resign,
    canUndo:
      job.epoch != null &&
      [
        "blocked",
        "awaiting_first",
        "awaiting_discovery",
        "awaiting_review",
        "handed_over",
      ].includes(job.state),
  };
}
