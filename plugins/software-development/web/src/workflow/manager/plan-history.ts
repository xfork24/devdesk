import type { Row } from "@devdesk/web-sdk";

export interface PlanEntry {
  id: string;
  title: string;
  time?: string;
  reason?: string;
  steps: string[];
  skipped: string[];
  executionId?: string;
}

const results: Record<string, string> = {
  completed: "已完成",
  failed: "失败",
  cancelled: "已取消",
  skipped: "已跳过",
  needs_reconciliation: "执行中断",
};

const pending: Record<string, string> = {
  prepared: "等待生效",
  waiting_quiescence: "等执行中的步骤停下后生效",
  conflicted: "情况已变化，没有生效",
  withdrawn: "已撤回",
};

/**
 * What a reader can use of the plan's records: each change with its reason, and each result
 * that was replaced. The first plan and steps that never ran say nothing and are left out.
 */
export function planEntries(rows: Row[]): PlanEntry[] {
  const changes = new Map<string, Row>(
    rows
      .filter((row) => row.type === "workflow_change")
      .map((row) => [row.data.new_plan_revision_id, row.data]),
  );
  const steps = (change?: Row) => ({
    steps: change?.affected_names || [],
    skipped: change?.bypassed_names || [],
  });
  return rows.flatMap((row): PlanEntry[] => {
    const { data } = row;
    if (row.type === "workflow_plan_revision")
      return data.parent_revision_id
        ? [
            {
              id: row.id,
              title: "调整计划",
              reason: data.reason,
              ...steps(changes.get(row.id)),
            },
          ]
        : [];
    // An applied change is told by the plan it made. One that is not still concerns the reader.
    if (row.type === "workflow_change")
      return data.status === "applied"
        ? []
        : [
            {
              id: row.id,
              title: `调整计划 · ${pending[data.status] || "没有生效"}`,
              reason: data.reason || undefined,
              ...steps(data),
            },
          ];
    if (row.type !== "workflow_execution_history" || data.status === "queued")
      return [];
    const finished = Number(data.finished);
    return [
      {
        id: row.id,
        title: `${data.step_name || data.step} · 第 ${data.round} 次执行${
          results[data.status] ? ` · ${results[data.status]}` : ""
        }`,
        time: finished ? new Date(finished).toLocaleString() : undefined,
        reason: data.reason || undefined,
        steps: [],
        skipped: [],
        executionId: data.id,
      },
    ];
  });
}
