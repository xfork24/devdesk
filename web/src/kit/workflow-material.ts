import type { Row } from "../sdk/rpc-types";

const inputPortTitles = new Map([
  ["requirements", "PRD"],
  ["design", "Design Document"],
  ["plan", "Task Plan"],
  ["task", "Task 验收条件"],
  ["tasks", "Task Merge Receipts"],
  ["implementation", "Implementation Report"],
  ["review", "Review Report"],
  ["diff", "Diff"],
  ["changes", "Code Changes"],
  ["red", "Red Test Report"],
  ["green", "Green Test Report"],
  ["source_regression", "Source Regression Receipt"],
  ["merge_regression", "Merge Candidate Regression Receipt"],
  ["test_configuration", "测试配置"],
  ["workspace", "Workspace Snapshot"],
  ["baseline", "Workspace Baseline"],
]);

const legacyDocumentPorts = new Set(["requirements", "design", "plan"]);

export type WorkflowMaterialTarget = {
  outputId: string;
  ownerId?: string;
  projectMaterial?: boolean;
};

export function workflowFrozenInputTarget(reference: unknown) {
  if (typeof reference !== "string") return undefined;
  const match = /^execution-input:([^:]+):([^:]+)$/.exec(reference);
  return match ? { executionId: match[1], port: match[2] } : undefined;
}

export function workflowInputMaterialTarget(
  origin?: Row,
): WorkflowMaterialTarget | undefined {
  if (typeof origin?.source_output_id === "string" && origin.source_output_id)
    return {
      outputId: origin.source_output_id,
      ownerId: origin.source_owner_id,
    };
  if (
    typeof origin?.binding?.material_ref === "string" &&
    origin.binding.material_ref
  )
    return { outputId: origin.binding.material_ref, projectMaterial: true };
}

export function isWorkflowInputFile(
  port: string,
  origin: Row | undefined,
  value: unknown,
) {
  return Boolean(
    origin?.source_output_id ||
    origin?.binding?.material_ref ||
    (value &&
      typeof value === "object" &&
      typeof (value as Row).file === "string") ||
    (legacyDocumentPorts.has(port) &&
      typeof value === "string" &&
      origin?.binding?.source?.step === "$input"),
  );
}

export function workflowInputTitle(port: string, name?: string) {
  return materialLabel(name) || inputPortTitles.get(port) || port;
}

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

export function workflowMaterialTitle(row: Row) {
  const name = materialTitle(row.delivery_name, row.step_name, row.port);
  if (name !== "Review Report") return name;
  const reviewPort: Record<string, string> = {
    requirements_review: "work",
    design_review: "design",
    plan_review: "plan",
    review: "diff",
  };
  const port = reviewPort[row.step];
  const inputs: Row[] = row.input_materials || [];
  const target =
    port && materialLabel(inputs.find((item) => item.port === port)?.name);
  return target ? `${name} for ${target}` : name;
}

export function workflowReceiptSummary(facts?: Row): string | undefined {
  if (!facts) return undefined;
  if (facts.skipped) {
    return facts.reason === "no_regression_configured"
      ? "已跳过 · 项目未配置回归"
      : "已跳过";
  }
  const counts = facts.counts;
  const failures = facts.test_failures;
  if (facts.expected_failure && facts.status === "succeeded") {
    const detail =
      typeof counts?.failed === "number"
        ? ` · ${counts.failed} 项预期失败、${counts.passed ?? 0} 项通过`
        : "";
    return `Red 验证达到预期${detail}`;
  }
  if (facts.status === "failed") {
    const parts = ["测试执行失败"];
    if (typeof counts?.tests === "number")
      parts.push(
        `${counts.tests} 项用例，${counts.passed ?? 0} 项通过，${counts.failed ?? 0} 项失败`,
      );
    if (failures?.assertions || failures?.environment) {
      parts.push(
        [
          failures.assertions && `${failures.assertions} 项业务断言失败`,
          failures.environment && `${failures.environment} 项脚本或环境错误`,
        ]
          .filter(Boolean)
          .join("、"),
      );
    } else if (failures?.failure_type === "environment") {
      parts.push("回执归类为脚本或环境错误");
    }
    if (failures?.examples?.length)
      parts.push(`出错用例 ${failures.examples.join("、")}`);
    return parts.join(" · ");
  }
  if (facts.status === "succeeded" && typeof counts?.tests === "number")
    return `测试通过 · ${counts.passed ?? 0}/${counts.tests} 项`;
  if (facts.approve === 1 || facts.approve === true) return "评审意见通过";
  if (facts.approve === 0 || facts.approve === false) return "评审意见退回";
  if (typeof facts.revision === "string" && facts.revision)
    return `已记录版本 ${facts.revision.slice(0, 8)}`;
  return undefined;
}

export function executionReceiptFacts(value: Row) {
  const { record, execution } = value;
  const facts: Row[] = value.facts || [];
  const dispatch =
    facts.find((fact) => fact.type === "workflow_dispatch") ||
    facts.find(
      (fact) =>
        fact.type === "workflow_decision" &&
        fact.data?.operation === "dispatch",
    );
  const toolReceipt = facts.find(
    (fact) =>
      fact.id === execution?.tool_call_id &&
      (fact.type === "platform_call" || fact.type === "tool_call"),
  );
  const receipt =
    toolReceipt ||
    facts.find(
      (fact) =>
        fact.type === "workflow_decision" &&
        fact.data?.execution_id === record.id &&
        fact.data?.operation === "accept",
    );
  return { dispatch, toolReceipt, receipt };
}
