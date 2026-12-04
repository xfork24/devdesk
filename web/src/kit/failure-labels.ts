/**
 * Human-readable Chinese labels for kernel/adapter failure codes.
 * Shared through @devdesk/web-kit so every domain workbench explains
 * execution failures in plain language while preserving the raw code in title/tooltip.
 */
const FAILURE_CODE_LABELS: Record<string, string> = {
  observed_not_applied: "未生效可重试",
  observed_after_stop: "停止前已完成",
  credential_required: "缺少模型凭据",
  credential_store_unavailable: "系统凭据库不可用",
  authentication_required: "需要重新授权",
  rate_limited: "模型限流/额度不足",
  provider_rejected: "模型服务拒绝请求",
  provider_failure: "下游运行失败",
  provider_io: "下游通信中断",
  docker_daemon_unavailable: "Docker 服务未启动",
  runtime_volume_unavailable: "容器挂载目录不可用",
  runtime_permission_denied: "容器目录无写权限",
  runtime_not_executable: "容器目录无执行权限",
  runtime_space_insufficient: "磁盘可用空间不足",
  execution_timeout: "步骤执行超时",
  workspace_recovery_required: "工作区有未封存修改",
  output_invalid: "输出格式不符合要求",
  needs_manager: "需要团队经理介入",
  agent_blocked: "Agent 报告阻塞",
  agent_failed_not_applied: "Agent 执行失败（未生效）",
  agent_output_repair_interrupted: "输出补正被中断",
  platform_material_needed: "等待平台材料",
  tool_failed: "外部工具执行失败",
  domain_worker_failed: "领域运行器执行失败",
  domain_evidence_rejected: "验收证据未通过",
  project_regression_environment: "回归测试环境失败",
  project_regression_assertion: "回归测试断言失败",
  human_effect_decision: "人工核对已裁定",
  needs_reconciliation: "等待结果核对",
  result_unknown: "结果待核对",
  execution_failed: "执行失败",
  blocked: "前置条件未满足",
};

export function failureCodeLabel(code: string | undefined | null): string {
  if (!code) return "";
  return FAILURE_CODE_LABELS[code] || code;
}
