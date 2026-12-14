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

const legacyStages = [
  ["requirements", "需求"],
  ["design", "设计"],
  ["planning", "任务规划"],
  ["implementation", "实施"],
  ["delivery", "Feature 交付"],
] as const;
const featurePhases = [
  ["phase_requirements", "需求分析"],
  ["phase_design", "设计与任务规划"],
  ["phase_integration", "开发与集成"],
  ["phase_delivery", "PR 合入"],
] as const;
const taskPhases = [
  ["phase_tdd", "TDD 开发"],
  ["phase_integrate", "交付到 Feature"],
] as const;

export function executionGroups(records: Row[], nested = false) {
  const key = (row: Row) => (!nested && row.root_stage) || row.stage;
  const keys = new Set(records.map(key));
  const stages = featurePhases.some(([id]) => keys.has(id))
    ? featurePhases
    : taskPhases.some(([id]) => keys.has(id))
      ? taskPhases
      : nested
        ? []
        : legacyStages;
  const groups = stages.map(([id, name]) => ({
    id,
    name,
    entries: records.filter((row) => key(row) === id),
  }));
  const other = records.filter(
    (row) => !stages.some(([id]) => key(row) === id),
  );
  return other.length
    ? [...groups, { id: "other", name: "其他执行", entries: other }]
    : groups;
}
