import type { Row } from "../sdk/rpc-types";
export function readingTime(timestamp?: number) {
  return timestamp
    ? new Date(timestamp).toLocaleString("zh-CN", { hour12: false })
    : "未记录";
}

export function byStartTime(a: Row, b: Row) {
  return (
    (a.started ?? Number.MAX_SAFE_INTEGER) -
    (b.started ?? Number.MAX_SAFE_INTEGER)
  );
}

export function executionAttempt(record: Row) {
  return record.attempt
    ? `第 ${record.attempt} 次尝试`
    : record.retry_of
      ? "重试"
      : "";
}

export const DIRECTORY_PAGE_SIZE = 40;

export function materialDirectoryParams(
  projectId: string,
  ownerId: string,
  search = "",
  offset = 0,
  target: Row = {},
): Row {
  return {
    project_id: projectId,
    owner_id: ownerId,
    search,
    execution_id: target.execution_id || undefined,
    view: "directory",
    include_default: !target.output_id || undefined,
    selected_output_id: target.output_id || undefined,
    offset,
    limit: DIRECTORY_PAGE_SIZE,
  };
}

export const workflowRecordStatus: Record<string, string> = {
  completed: "已完成",
  running: "执行中",
  failed: "失败",
  queued: "等待前置",
  cancelled: "已取消",
  waiting_input: "等待输入",
  waiting_confirmation: "待确认",
  awaiting_acceptance: "待接纳",
  needs_reconciliation: "待核对",
  skipped: "已跳过",
  blocked: "受阻",
};
