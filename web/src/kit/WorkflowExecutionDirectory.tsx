import { displayText } from "../sdk/display-text";
import type { Row } from "../sdk/rpc-types";
import { useEffect, useRef, type ReactNode } from "react";
import {
  executionAttempt,
  byStartTime,
  readingTime,
} from "./workflow-record-data";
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
      <div className="wf-execution-group-entries">{children}</div>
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
    const sessions = new Map<string, Row[]>();
    for (const record of role.records) {
      const session = record.step_session_id || record.id;
      const rounds = sessions.get(session) ?? [];
      rounds.push(record);
      sessions.set(session, rounds);
    }
    const buttons = [...sessions.entries()].map(([session, rounds]) => {
      const attempts = rounds.map((record) => (
        <button
          key={record.id}
          className="wf-reading-entry"
          aria-current={selectedId === record.id}
          onClick={() => onSelect(record)}
        >
          {displayText(record.step_name)}
          <small>
            {displayText(
              [
                record.session_round
                  ? `第 ${record.session_round} 轮`
                  : record.round > 1 && `第 ${record.round} 轮`,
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
      if (rounds.length === 1) return attempts[0];
      return (
        <ExecutionGroup
          key={session}
          className="wf-execution-session"
          label={rounds[0].step_name}
          count={rounds.length}
          countLabel="轮"
          reveal={rounds.some((r) => r.id === linkedId) ? linkedId : undefined}
        >
          {attempts}
        </ExecutionGroup>
      );
    });
    return !role.agent ? (
      buttons[0]
    ) : (
      <ExecutionGroup
        key={key}
        className="wf-execution-role"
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
  groups: executionGroups,
  ...selection
}: ExecutionRowsProps & {
  records: Row[];
  ownerId: string;
  groups: (
    rows: Row[],
    nested?: boolean,
  ) => { id: string; name: string; entries: Row[] }[];
}) {
  const { selectedId, linkedId } = selection;
  const groups = executionGroups([...records].sort(byStartTime));
  return groups.map(({ id: stage, name, entries }) => {
    const selected = entries.some((record) => record.id === selectedId);
    const { direct, subtasks } = groupStageTasks(entries, ownerId);
    return (
      <ExecutionGroup
        key={stage}
        className="wf-execution-stage"
        label={name}
        count={entries.length}
        reveal={selected ? selectedId : undefined}
      >
        {!entries.length && <p className="muted">此阶段暂无执行记录。</p>}
        <ExecutionRows records={direct} {...selection} />
        {[...subtasks].map(([key, task]) => (
          <ExecutionGroup
            key={key}
            className="wf-execution-task"
            label={task.name}
            count={task.records.length}
            reveal={
              task.records.some((record) => record.id === linkedId)
                ? linkedId
                : undefined
            }
          >
            {executionGroups(task.records, true).map((phase) =>
              phase.id === "other" ? (
                <ExecutionRows
                  key={phase.id}
                  records={phase.entries}
                  {...selection}
                />
              ) : (
                <ExecutionGroup
                  key={phase.id}
                  className="wf-execution-task"
                  label={phase.name}
                  count={phase.entries.length}
                  reveal={
                    phase.entries.some((record) => record.id === linkedId)
                      ? linkedId
                      : undefined
                  }
                >
                  <ExecutionRows records={phase.entries} {...selection} />
                </ExecutionGroup>
              ),
            )}
          </ExecutionGroup>
        ))}
      </ExecutionGroup>
    );
  });
}
