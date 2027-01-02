export const progress: Record<string, string> = {
  pending: "等待提案",
  proposing: "正在提案",
  delivering: "正在交付",
  awaiting_delivery_recovery: "等待恢复交付",
  awaiting_release: "等待发布执行器",
  verifying: "正在验证",
  awaiting_decision: "已验证，等待采用决定",
  using: "正在验证采用效果",
  notifying: "等待反馈签收",
  finished: "已结束",
  blocked: "已阻塞",
};
export const reason: Record<string, string> = {
  policy_changed: "授权已变更，本次请求已停止。",
  policy_expired: "改进授权已到期，本次请求已停止。",
  selection_changed: "项目配置已变更，本次请求已停止。",
  budget_exhausted: "改进预算已用完，本次请求已停止。",
  delivery_interrupted: "请在原交付流程中恢复，避免重复发起。",
  invalid_evidence: "证明材料不完整，请核对原始产物与验收记录。",
  attempts_exhausted: "尝试次数已用完，请检查失败用例后再提交。",
  not_reproduced: "本次核验未复现问题，尚未派发源码修复。",
  existing_capability: "核验结果为已有能力，未派发源码修复。",
  baseline_mismatch: "基线与验收预期不符，请核对原问题。",
  execution_failed: "执行失败，请核对本轮执行回执。",
  cancelled: "本次请求已取消。",
  evaluation_stopped: "请核对配对结果、预算和独立评审意见。",
};

/** What the observer can raise (`SignalKind` in the Host). */
export const findingSignals: Record<string, string> = {
  step_failed: "步骤失败",
  handed_back: "交回主管",
  delivery_rejected: "交付不达标",
  result_unknown: "结果不明",
  rework: "驳回返工",
  call_refused: "平台拒绝调用",
  tool_failed: "工具读写失败",
  redone: "无效重做",
  stalled: "流程停顿",
  platform_fault: "平台内部错误",
  operator_stepped_in: "人工介入",
  resubmitted: "会话内补交",
};
export const findingStatuses: Record<string, string> = {
  observing: "观察中",
  waiting_configuration: "等待项目配置",
  waiting_credentials: "等待登录凭据",
  waiting_runtime: "等待运行环境",
  waiting_quota: "等待额度恢复",
  diagnosing: "诊断中",
  classified: "已归类",
  undiagnosed: "诊断未完成",
  counting: "只计数",
  repairing: "修复中",
  repair_blocked: "原修复请求已阻塞",
  watching: "已修复，观察是否复发",
  closed: "已解决",
  ignored: "不处理",
};
/** How another finding relates to the one it is shown with. */
export const findingRelations: Record<string, string> = {
  same_cause: "同一根因",
  triggers: "由本问题引起",
  triggered_by: "引起了本问题",
};
export const findingCategories: Record<string, string> = {
  platform: "平台",
  process: "流程",
  agent: "Agent",
  external: "外部",
  unknown: "待判断",
};
const places: Record<string, string> = {
  step: "步骤",
  tool: "工具",
  host: "平台内部",
};
/** Where a finding happened, as a person reads it. */
export function findingPlace(place: string): string {
  const [kind, ...rest] = place.split(":");
  return rest.length && places[kind]
    ? `${places[kind]} ${rest.join(":")}`
    : place;
}
export const findingJudges: Record<string, string> = {
  rule: "按规则归类",
  diagnosis: "只读诊断",
  operator: "操作员判断",
};

/** The adoption gate a policy asks for; `require_human_decision` is the older spelling of "human". */
export function adoptionMode(policy?: {
  adoption_mode?: string;
  require_human_decision?: boolean;
}): string {
  if (policy?.adoption_mode === "canary") return "灰度采用，退化自动回退";
  if (policy?.adoption_mode === "human" || policy?.require_human_decision)
    return "人工确认";
  return "自动采用";
}

/** The observation vocabulary, as a person reads it. */
export const observations = {
  data_compatibility: "数据迁移时核对旧数据读写",
  exceptional_cases: "澄清需求时列出待确认的例外",
  stale_inputs: "交接时核对输入版本",
  independent_checks: "验收时独立检查实际产物",
  retry_effects: "重试前核对原操作回执",
};
