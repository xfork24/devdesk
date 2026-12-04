import type { Row } from "@devdesk/web-sdk";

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
