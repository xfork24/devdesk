import type { Row } from "@devdesk/web-sdk";

export function executionDirectoryParams(
  projectId: string,
  ownerId: string,
  offset = 0,
  target: Row = {},
): Row {
  return {
    project_id: projectId,
    owner_id: ownerId,
    offset,
    limit: 100,
    view: "directory",
    include_default:
      !target.execution_id &&
      !target.session_id &&
      target._section !== "frozen-input"
        ? true
        : undefined,
  };
}

export function contextEntries(value: Row | undefined): Row[] {
  return (value?.agents ?? []).flatMap((agent: Row) =>
    agent.entries.map((entry: Row) => ({
      ...entry,
      actor: entry.actor || agent.actor,
    })),
  );
}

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
