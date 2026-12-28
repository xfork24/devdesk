// The Chinese wording of what the server names by a code. It explains, it never decides: which
// action is possible and who has to act always comes from the server.
import type { ServiceStatus } from "../../sdk/service-state";
import type { Row } from "../../sdk/rpc-types";
import type { ManagerTone } from "../../kit/ManagerPage";

const text = (table: Record<string, string>) => (code: unknown) =>
  table[String(code)] ?? String(code ?? "");

const statuses: Record<ServiceStatus, [string, ManagerTone]> = {
  queued: ["等待执行", "active"],
  running: ["执行中", "active"],
  waiting_interaction: ["等待答复", "attention"],
  waiting_agent: ["等待 Agent 交付", "active"],
  waiting_signals: ["等待外部信号", "active"],
  waiting_child: ["等待下级服务", "active"],
  blocked: ["停在业务操作或故障上", "attention"],
  cancelling: ["停止中，正在收回外部操作", "attention"],
  completed: ["已完成", "done"],
  failed: ["失败", "stopped"],
  cancelled: ["已取消", "stopped"],
};
export const STATUSES = Object.keys(statuses);
const statusEntry = (code: string) =>
  Object.hasOwn(statuses, code) ? statuses[code as ServiceStatus] : undefined;
export const statusText = (code: string) => statusEntry(code)?.[0] ?? code;
export const statusTone = (code: string): ManagerTone =>
  statusEntry(code)?.[1] ?? "active";

export const roleText = text({
  requester: "请求方",
  reviewer: "复核人",
  approver: "审批人",
  compensator: "退回责任人",
  admin: "管理员",
  observer: "观察者",
  worker: "执行方",
  agent: "Agent",
});

export const turnText = text({
  requester: "请求方答复",
  reviewer: "复核人答复",
  approver: "审批人决定",
  compensator: "退回责任人撤销写入",
  operator: "运维处理",
  developer: "服务开发方处理",
  counterparty: "业务方核对",
  agent: "Agent 交付",
  platform: "平台自动继续",
});

export const actionText = text({
  reserve: "预留",
  renew: "预留续期",
  charge: "收款",
  record: "记账",
  confirm: "确认",
  adjust: "调整",
  refund: "退款",
  release: "释放预留",
  void: "作废记账",
  return: "退回",
  restore: "恢复调整",
});

export const stageText = text({
  pending: "尚未派发",
  retryable: "可以再次派发",
  permitted: "正在派发",
  sent: "已发出，结果未知",
  applied: "已生效",
  closed: "未生效，已关闭",
  conflict: "回执互相矛盾",
});

const reasons: Record<string, string> = {
  approval_lapsed: "批准的有效期已过，操作没有发出",
  approval_revoked: "批准人已失去审批权限，平台收回了这次批准",
  approval_required: "批准缺少有效的审批人，平台收回了这次批准",
  withdrawn_by_approver: "批准人自己撤回了批准",
  refused_by_approver: "审批人拒绝了那一笔",
  refused_by_target: "目标方拒绝了那一笔",
  expired: "那一笔到期仍未发出",
  resource_changed:
    "写入之前数量已被别的请求改动，现在显示的是按最新数量算出的内容",
  turn_ended: "写入之前 Agent 移交了工作，批准随那一轮结束",
};
export const reasonText = (code: unknown) =>
  reasons[String(code)] ?? errorText(String(code ?? ""));

const errors: Record<string, string> = {
  no_answer: "没有收到服务器的答复",
  unchecked: "没能核对当前内容，因此没有提交。请稍后再试",
  busy: "服务器当前请求已满，本次没有受理",
  denied: "这个身份没有权限，或令牌已失效",
  stale: "内容在此期间已经变化，本次没有生效。请按最新内容重新决定",
  revision_conflict:
    "这一项在此期间已经变化，本次没有生效。请按最新内容重新决定",
  idempotency_conflict: "同一次提交已经以别的内容生效，请查看当前状态",
  terminal: "请求已经结束，本次没有生效",
  posting_disputed: "同一笔回执对应了两项业务操作，核对清楚之前不能决定",
  approval_expires: "批准的有效期不能超过您的令牌有效期",
  approval_mismatch: "提案内容已经变化，请按最新内容重新决定",
  approval_conflict: "这一项已经有了决定",
  target_revoked: "部署已收回这个目标的授权，暂时不能批准",
  binding_changed: "目标的身份或契约与登记时不同，不能批准",
  missing_package: "这个部署没有该请求所用版本的服务包，只能拒绝或收尾",
  recovery_only: "部署处于恢复模式，只接受收尾操作",
  deadline_exceeded: "请求已过最后期限，不能再批准",
  needs_reconciliation: "外部结果尚未核对清楚，暂时不能执行这一步",
  hold_unavailable: "预留已经失效，不能再批准",
  dependency_unresolved: "前一步的结果还没有核实",
  not_resumable: "这个请求当前不能恢复执行",
  closed_with_residual: "已按残留金额结案，有一部分数量留在目标方",
  residual_mismatch: "填写的数量与账本中尚未收回的数量不同，没有结案",
  no_residual: "没有可退回的余额",
  insufficient_capacity: "数量超过了可用的余额",
  not_blocked: "请求已经不在停止处理中",
  not_ended: "请求还没有结束",
  trace_left: "这笔业务在外部仍有痕迹，不能再次尝试",
  attempts_exhausted: "契约允许的尝试次数已经用完",
  attempt_superseded: "已有人允许过这次尝试",
  ocr_needs_reconciliation: "识别费用尚未对账，对账之前不能取消",
  blocked: "这一项当前不接受该操作",
  service_paused: "服务已暂停受理",
  invalid_reason: "请填写原因，最多 256 字节（约 85 个汉字）",
  invalid_params: "填写的内容不符合要求",
  invalid_units: "数量必须是正整数",
  invalid_expiry: "截止时间无效",
  resync_required: "数据库已切换，正在重新读取",
  invalid_ocr_policy: "请检查 OCR 策略",
  unsupported_ocr_provider: "候选模型不在允许范围内",
  runtime_storage: "数据库没有给出结果",
  docker_daemon_unavailable: "容器运行时没有应答",
  worker_image_missing: "缺少处理器镜像",
  container_engine_privileged: "容器运行时以 root 运行",
  sandbox_unconfined: "容器没有落实隔离限制",
};
export function errorText(code: string): string {
  return errors[code] ?? `没有办成（代码 ${code}）`;
}
/** Codes the table does not know are shown as they are, next to the server's own message. */
export const knownError = (code: unknown) => errors[String(code)];

export const eventText = text({
  "request.accepted": "受理调用",
  "request.started": "领取执行",
  "request.progress": "进度更新",
  "request.completed": "交付完成",
  "request.failed": "执行失败",
  "request.cancelling": "停止，开始收回外部操作",
  "request.cancelled": "已取消",
  "request.blocked": "停下等待处理",
  "request.resumed": "管理员恢复执行",
  "request.migrated": "迁移到新版本",
  "request.released": "节点交还请求",
  "file.available": "文件可取",
  "interaction.required": "提出问题",
  "interaction.resolved": "收到答复",
  "interaction.vote": "收到一票",
  "effect.prepared": "准备执行",
  "effect.deferred": "推迟重试",
  "signals.required": "等待外部信号",
  "signals.resolved": "外部条件满足",
  "transaction.required": "登记业务操作",
  "transaction.changed": "业务操作有新决定",
  "transaction.disputed": "回执有争议",
  "transaction.resolved": "业务操作已核实",
  "agent.required": "分派 Agent",
  "agent.claimed": "Agent 接手",
  "agent.checkpoint": "保存 Agent 上下文",
  "agent.yielded": "Agent 移交",
  "agent.reconciled": "核对 Agent 轮次",
  "agent.closed": "关闭 Agent 轮次",
  "agent.model_call": "调用模型",
  "agent.model_answered": "模型调用结束",
  "agent.released": "Agent 退回轮次，没有产生费用",
  "agent.resumed": "执行端失联，由另一个执行端接续",
  "tool.proposed": "提出工具写入",
  "tool.approved": "批准工具写入",
  "tool.rejected": "拒绝工具写入",
  "tool.approval_void": "工具写入的批准失效，需要重新批准",
  "tool.committed": "工具写入生效",
  "delivery.accepted": "接纳交付物",
  "delivery.rejected": "拒绝交付物",
  "delegation.required": "委托下级服务",
  "delegation.accepted": "下级服务受理",
  "delegation.withdrawn": "撤回委托",
  "saga.approve": "等待审批",
  "saga.approval_void": "批准失效，需要重新批准",
  "saga.permit": "派发业务操作",
  "saga.dispatched": "已发往目标",
  "saga.probe": "向目标查询结果",
  "saga.observed": "收到目标回执",
  "saga.inverse": "登记退回操作",
  "saga.resume": "业务操作完成，继续执行",
  "saga.settle": "外部操作已结清",
  "saga.close_permit": "关闭未使用的派发",
  "saga.close_unsent": "关闭到期未发出的操作",
  "saga.review": "停下等待人工决定",
  "saga.reviewed": "管理员作出处置",
  "saga.abort": "停止正向操作",
});

export const noteText = text({
  granted: "取得派发许可",
  consumed: "已发往目标",
  never_sent: "确认没有发出",
  approved: "批准",
  revoked: "撤回批准",
  approval_void: "批准失效",
  refused: "审批人拒绝",
  query: "向目标查询",
  received: "收到回执",
  evidence: "采信回执",
  adjudicated: "人工核对回执",
  manual_review: "转人工核对",
  closed_unused: "关闭未使用的派发",
  extend: "增加查询",
  correction: "指定核对责任人",
  discrepancy: "发现矛盾",
  waived: "按残留结案",
  abandoned_unsent: "放弃未发出的退回",
});

export const verdictText = text({
  applied: "已生效",
  not_applied: "未生效",
  rejected: "拒绝",
  unknown: "目标不能确定",
  processing: "目标仍在处理",
});

export const alertText = text({
  queue_full: "未结束的请求达到上限，暂不受理新调用",
  node_unusable: "有节点不能运行处理器",
  no_usable_node: "没有节点能运行处理器",
  step_retrying: "有步骤反复重试",
  expired_lease: "有请求的执行租约过期，尚未被接管",
  blocked_request: "有请求停下等待处理",
  stalled: "有步骤长时间没有进展",
  model_overdue: "Agent 交付超时",
  approval_overdue: "审批或答复等待过久",
  transaction_overdue: "业务操作长时间未结清",
  settlement_review: "有回执争议等待核对",
  outcome_unconfirmed: "目标迟迟不确认一笔操作，平台在低频查询",
  transaction_blocked: "业务操作停在人工决定上",
  compensation_failed: "退回操作停在人工决定上",
  peer_unreachable: "跨包委托投递失败",
  object_degraded: "对象存储缺少一份副本",
  archive_failing: "归档连续失败",
  archive_lag: "归档积压",
  tool_approval_overdue: "Agent 的写入等待批准过久",
  rollback_overdue: "取消的请求等待撤销 Agent 的写入过久",
  webhook_dead: "有事件没有送达回调地址，已停止重试",
  alert_undelivered: "告警没有送达接收方，仍在重试",
});

type Wording = { title: string; effect: string; confirm: string };
export const dispositions: Record<string, Wording> = {
  resume: {
    title: "恢复执行",
    effect:
      "按原来的身份重新执行停下的这一步。已经在外部完成的部分按身份查到后直接沿用，不会重做。请先确认停下的原因已经消除。",
    confirm: "恢复执行",
  },
  cancel: {
    title: "停止并取消",
    effect:
      "不再派发新的操作。已经生效的部分由平台逐笔登记退回，每一笔仍要审批人批准，全部收回后请求才以取消结束。",
    confirm: "停止并取消",
  },
  replace_undo: {
    title: "重新登记一笔退回",
    effect:
      "为原交易登记一笔新的退回操作。它不会立即发出，要等审批人批准。此后平台不再自动登记这笔交易的退回。",
    confirm: "登记退回",
  },
  accept_residual: {
    title: "按残留金额结案",
    effect:
      "确认这一笔尚未收回的数量留在目标方，不再退回。平台不会再为它派发任何操作，请求以“残留结案”失败结束，并记下责任人。这个决定不能撤回。",
    confirm: "确认残留",
  },
  allow_attempt: {
    title: "允许再做一次",
    effect:
      "这笔业务在外部没有留下痕迹。允许后，请求方可以用同一业务编号重新提交，新的每一笔操作仍要单独批准。",
    confirm: "允许一次",
  },
  extend_probes: {
    title: "增加查询次数",
    effect:
      "在截止时间之前按较快的频率继续向目标查询这笔操作的结果。只查询，不会重发。",
    confirm: "增加查询",
  },
  correction: {
    title: "指定核对责任人",
    effect: "记下由谁、按哪张工单与目标核对。账本中的数量和结果都不改变。",
    confirm: "登记责任人",
  },
};

export const inputText = text({
  reason: "原因",
  units: "数量",
  responsible: "残留责任人",
  limit: "再查询几次",
  until: "截止时间",
  ticket: "工单编号",
  assignee: "核对责任人",
});

/** What somebody else has to do, or what needs a tool this page does not have. */
export const elsewhereText = text({
  approve: "由审批人在“待审批”中批准",
  reject: "由审批人在“待审批”中拒绝",
  transaction: "由审批人或执行方通过事务接口处理",
  submit_evidence: "由观察者提交目标签名的回执",
  reconcile_charge: "用 service.providers.reconcile 提交费用回执",
  replace_undo: "由没有提交这笔业务的管理员重新登记退回",
  accept_residual: "由没有提交这笔业务的管理员按残留结案",
  extend_probes: "由管理员增加查询次数",
  correction: "由管理员指定核对责任人",
  resume: "由管理员恢复执行",
  cancel: "由管理员或请求方取消",
  allow_attempt: "由没有提交这笔业务的管理员允许",
});

/** Units as the contract counts them. The platform does not know a currency's smallest unit. */
export function amount(units: unknown, currency: unknown): string {
  const value =
    typeof units === "number" ? units.toLocaleString("zh-CN") : String(units);
  return currency ? `${value} ${String(currency)}` : value;
}

export function operationName(item: Row): string {
  const known = item.action ? actionText(item.action) : "";
  return known || String(item.name ?? "") || "业务操作";
}

export function moment(ms: unknown): string {
  if (typeof ms !== "number" || ms <= 0) return "—";
  return new Date(ms).toLocaleString("zh-CN", { hour12: false });
}

export function elapsed(since: unknown, now: unknown): string {
  if (typeof since !== "number" || typeof now !== "number") return "";
  const minutes = Math.floor(Math.max(0, now - since) / 60_000);
  if (minutes < 1) return "不到 1 分钟";
  if (minutes < 60) return `${minutes} 分钟`;
  const hours = Math.floor(minutes / 60);
  return hours < 48 ? `${hours} 小时` : `${Math.floor(hours / 24)} 天`;
}
