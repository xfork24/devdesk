import { displayText, type Row } from "@devdesk/web-sdk";
import { useEffect, useRef, type ReactNode } from "react";
import {
  byStartTime,
  executionAttempt,
  readingTime,
} from "./workflow-record-data";

const stages = [
  ["requirements", "需求"],
  ["design", "设计"],
  ["planning", "任务规划"],
  ["implementation", "实施"],
  ["delivery", "Feature 交付"],
] as const;

export function ExecutionGroup({
  label,
  count,
  countLabel = "次执行",
  reveal,
  className,
  children,
}: {
  label: string;
  count?: number;
  countLabel?: string;
  reveal?: string;
  className: string;
  children: ReactNode;
}) {
  const group = useRef<HTMLDetailsElement>(null);
  useEffect(() => {
    if (reveal && group.current) group.current.open = true;
  }, [reveal]);
  return (
    <details className={className} ref={group}>
      <summary>
        {displayText(label)}
        {count !== undefined && (
          <span>
            {count} {countLabel}
          </span>
        )}
      </summary>
      <div className="sd-execution-group-entries">{children}</div>
    </details>
  );
}

function rolesForExecutions(records: Row[]) {
  const groups = new Map<
    string,
    { name: string; agent: boolean; records: Row[] }
  >();
  for (const record of records) {
    const actor = record.actor;
    const responsible = record.responsible_role;
    const role = responsible?.id || actor?.role_id || actor?.role_ref;
    const agent =
      Boolean(responsible?.id) ||
      (actor?.kind ? actor.kind === "agent" : Boolean(role));
    const agentGroup =
      role ||
      actor?.agent_revision_id ||
      actor?.assigned_agent_ref ||
      record.id;
    const key = agent ? `role:${agentGroup}` : `execution:${record.id}`;
    const group = groups.get(key);
    if (group) group.records.push(record);
    else {
      groups.set(key, {
        name: responsible?.name || actor?.role_name || actor?.name || "Agent",
        agent,
        records: [record],
      });
    }
  }
  return groups;
}

function groupStageTasks(records: Row[], ownerId: string) {
  const direct: Row[] = [];
  const subtasks = new Map<string, { name: string; records: Row[] }>();
  for (const record of records) {
    const childOwner = record.owner_id && record.owner_id !== ownerId;
    if (!childOwner && !record.parent_execution_id) {
      direct.push(record);
      continue;
    }
    const key = childOwner
      ? `task:${record.owner_id}`
      : `workflow:${record.instance_id}`;
    const group = subtasks.get(key);
    if (group) group.records.push(record);
    else {
      subtasks.set(key, {
        name:
          (childOwner && record.owner_title) ||
          record.instance_name ||
          "子流程",
        records: [record],
      });
    }
  }
  return { direct, subtasks };
}

type ExecutionRowsProps = {
  selectedId?: string;
  linkedId?: string;
  labels: Record<string, string>;
  onSelect: (record: Row) => void;
};

function ExecutionRows({
  records,
  selectedId,
  linkedId,
  labels,
  onSelect,
}: ExecutionRowsProps & { records: Row[] }) {
  return [...rolesForExecutions(records)].map(([key, role]) => {
    const buttons = role.records.map((record) => (
      <button
        key={record.id}
        className="sd-reading-entry"
        aria-current={selectedId === record.id}
        onClick={() => onSelect(record)}
      >
        {displayText(record.step_name)}
        <small>
          {displayText(
            [
              record.round > 1 && `第 ${record.round} 轮`,
              executionAttempt(record),
              labels[record.status] || record.status,
              record.started && readingTime(record.started),
            ]
              .filter(Boolean)
              .join(" · "),
          )}
        </small>
      </button>
    ));
    return !role.agent ? (
      buttons[0]
    ) : (
      <ExecutionGroup
        key={key}
        className="sd-execution-role"
        label={role.name}
        count={role.records.length}
        reveal={
          role.records.some((record) => record.id === linkedId)
            ? linkedId
            : undefined
        }
      >
        {buttons}
      </ExecutionGroup>
    );
  });
}

export function WorkflowExecutionDirectory({
  records,
  ownerId,
  ...selection
}: ExecutionRowsProps & { records: Row[]; ownerId: string }) {
  const { selectedId, linkedId } = selection;
  const byStage = new Map<string, Row[]>(stages.map(([stage]) => [stage, []]));
  const other: Row[] = [];
  for (const record of [...records].sort(byStartTime)) {
    const group = byStage.get(record.root_stage || record.stage) || other;
    group.push(record);
  }
  const categories = other.length ? [...stages, ["other", "其他执行"]] : stages;
  return categories.map(([stage, name]) => {
    const entries = byStage.get(stage) || other;
    const selected = entries.some((record) => record.id === selectedId);
    const { direct, subtasks } = groupStageTasks(entries, ownerId);
    return (
      <ExecutionGroup
        key={stage}
        className="sd-execution-stage"
        label={name}
        count={entries.length}
        reveal={selected ? selectedId : undefined}
      >
        {!entries.length && <p className="muted">此阶段暂无执行记录。</p>}
        <ExecutionRows records={direct} {...selection} />
        {[...subtasks].map(([key, task]) => (
          <ExecutionGroup
            key={key}
            className="sd-execution-task"
            label={task.name}
            count={task.records.length}
            reveal={
              task.records.some((record) => record.id === linkedId)
                ? linkedId
                : undefined
            }
          >
            <ExecutionRows records={task.records} {...selection} />
          </ExecutionGroup>
        ))}
      </ExecutionGroup>
    );
  });
}
