import type { Row } from "../sdk/rpc-types";

function materialLabel(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const label = value.trim();
  return label && !/^(?:result|output|材料|产物)$/i.test(label)
    ? label
    : undefined;
}

export function materialTitle(name: unknown, step?: unknown, port?: unknown) {
  const title = materialLabel(name);
  if (title) return title;
  const source = materialLabel(step);
  const field = materialLabel(port);
  if (source && field) return `${source} · ${field}`;
  if (source) return `${source}的交付物`;
  return field || "未命名交付物";
}

export function workflowMaterialTitle(row: Row, ownerId?: string) {
  const name = materialTitle(row.delivery_name, row.step_name, row.port);
  const task =
    row.owner_id && ownerId && row.owner_id !== ownerId
      ? row.owner_title
      : undefined;
  const upstream: Row[] = row.input_materials || [];
  const reviewPort: Record<string, string> = {
    requirements_review: "work",
    design_review: "design",
    plan_review: "plan",
    review: "diff",
  };
  const target =
    name === "Review Report"
      ? upstream.find((item) => item.port === reviewPort[row.step])
      : undefined;
  const step =
    row.step_name && row.step_name !== name ? row.step_name : undefined;
  const comparison =
    name === "Diff" && row.port === "scope_diff" ? "工作范围差异" : undefined;
  return [name, task, step, target?.name, comparison]
    .filter(Boolean)
    .join(" · ");
}

export function workflowReceiptSummary(facts?: Row): string | undefined {
  if (!facts) return undefined;
  if (facts.skipped) {
    return facts.reason === "no_regression_configured"
      ? "已跳过 · 项目未配置回归"
      : "已跳过";
  }
  const counts = facts.counts;
  if (facts.expected_failure && facts.status === "succeeded") {
    const detail =
      typeof counts?.failed === "number"
        ? ` · ${counts.failed} 项预期失败、${counts.passed ?? 0} 项通过`
        : "";
    return `Red 验证达到预期${detail}`;
  }
  if (facts.status === "failed") return "测试执行失败";
  if (facts.status === "succeeded" && typeof counts?.tests === "number")
    return `测试通过 · ${counts.passed ?? 0}/${counts.tests} 项`;
  if (facts.approve === 1 || facts.approve === true) return "评审意见通过";
  if (facts.approve === 0 || facts.approve === false) return "评审意见退回";
  if (typeof facts.revision === "string" && facts.revision)
    return `已记录版本 ${facts.revision.slice(0, 8)}`;
  return undefined;
}
