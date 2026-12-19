export const progress: Record<string, string> = {
  pending: "等待提案",
  proposing: "正在提案",
  delivering: "正在交付",
  awaiting_delivery_recovery: "等待恢复交付",
  verifying: "正在验证",
  awaiting_decision: "已验证，等待采用决定",
  using: "正在验证采用效果",
  notifying: "等待反馈签收",
  finished: "已结束",
  blocked: "已阻塞",
};
export const reason: Record<string, string> = {
  policy_changed: "授权已变更，请项目操作员核对新策略。",
  selection_changed: "项目选择已变更，请按当前基线重新发起。",
  delivery_interrupted: "请在原交付流程中恢复，避免重复发起。",
  invalid_evidence: "证明材料不完整，请核对原始产物与验收记录。",
  attempts_exhausted: "尝试次数已用完，请检查失败用例后再提交。",
  baseline_mismatch: "基线与验收预期不符，请核对原问题。",
  execution_failed: "执行失败，请核对本轮执行回执。",
  cancelled: "本次请求已取消。",
  evaluation_stopped: "请核对配对结果、预算和独立评审意见。",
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
