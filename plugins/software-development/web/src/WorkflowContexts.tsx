import { type Request, Row, displayText } from "@devdesk/web-sdk";

import { AgentTaskView } from "@devdesk/web-kit";
import {
  LazyDetails,
  RawJsonLink,
  ReadState,
  ReadableValue,
} from "@devdesk/web-kit";
import { useReading, navigateReading, executionUrl } from "@devdesk/web-kit";
import { useEffect, useRef, useState } from "react";
import {
  byStartTime,
  contextEntries,
  readingTime,
} from "./workflow-record-data";

function ManualContext({
  context,
  projectId,
  ownerId,
  request,
  onEdit,
}: {
  context: Row;
  projectId: string;
  ownerId: string;
  request: Request;
  onEdit?: (context: Row) => void;
}) {
  const [open, setOpen] = useState(!context.metadata_only);
  const state = useReading(
    request,
    "query.workflow_contexts",
    { project_id: projectId, owner_id: ownerId, context_id: context.id },
    Boolean(context.metadata_only && open),
    context.revision,
  );
  const current = context.metadata_only ? state.value?.context : context;
  return (
    <section data-context-id={context.id}>
      <details
        open={open}
        onToggle={(event) => setOpen(event.currentTarget.open)}
      >
        <summary>工作背景 · 版本 {context.revision}</summary>
        <ReadState {...state} />
        {current && (
          <>
            <ReadableValue value={current.content} />
            <RawJsonLink
              source="context"
              params={{
                project_id: projectId,
                owner_id: ownerId,
                context_id: current.id,
              }}
            />
            {onEdit && (
              <button onClick={() => onEdit(current)}>编辑上下文</button>
            )}
          </>
        )}
      </details>
    </section>
  );
}

function AgentSnapshot({
  entry,
  projectId,
  ownerId,
  request,
}: {
  entry: Row;
  projectId: string;
  ownerId: string;
  request: Request;
}) {
  const [open, setOpen] = useState(false);
  const params = {
    project_id: projectId,
    owner_id: ownerId,
    session_id: entry.session_id,
    snapshot_id: entry.snapshot_id,
  };
  const state = useReading(request, "query.workflow_contexts", params, open);
  return (
    <details onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>此会话继承的上下文快照</summary>
      <ReadState {...state} />
      {state.value && (
        <>
          <ReadableValue value={state.value.snapshot} />
          <RawJsonLink source="context" params={params} />
        </>
      )}
    </details>
  );
}

export function WorkflowFrozenInputs({
  record,
  execution,
  request,
  projectId,
  ownerId,
  target,
  resolvedTurn,
}: {
  record: Row;
  execution: Row;
  request: Request;
  projectId: string;
  ownerId: string;
  target: Row;
  resolvedTurn?: Row;
}) {
  const focus = target._section === "frozen-input";
  const [open, setOpen] = useState(focus);
  const [offset, setOffset] = useState(0);
  const heading = useRef<HTMLDetailsElement>(null);
  useEffect(() => {
    if (focus) heading.current?.scrollIntoView({ block: "start" });
  }, [focus]);
  const scope = {
    project_id: projectId,
    owner_id: ownerId,
    kind: "step",
    instance_id: record.instance_id,
    execution_id: record.id,
  };
  const list = useReading(
    request,
    "query.workflow_contexts",
    { ...scope, offset, limit: 100 },
    open,
  );
  const matches = (entry: Row) =>
    (!target.turn_id || target.turn_id === entry.turn_id) &&
    (!target.session_id || target.session_id === entry.session_id);
  const entries = contextEntries(list.value).filter(
    (entry) => entry.execution_id === record.id && entry.kind === "step",
  );
  const anchored = Boolean(target.turn_id || target.session_id);
  const exact = useReading(
    request,
    "query.workflow_contexts",
    {
      ...scope,
      turn_id: target.turn_id || undefined,
      session_id: target.session_id || undefined,
    },
    open && anchored && !resolvedTurn && !entries.some(matches),
  );
  const rounds = [
    ...new Map(
      [
        ...entries,
        ...contextEntries(exact.value),
        ...(resolvedTurn ? [resolvedTurn] : []),
      ]
        .filter(
          (entry) =>
            entry.execution_id === record.id &&
            entry.kind === "step" &&
            entry.turn_id,
        )
        .map((entry) => [entry.turn_id, entry] as const),
    ).values(),
  ].sort(byStartTime);
  const entry = anchored
    ? rounds.find(matches)
    : rounds.find((item) => item.turn_id === record.turn_id) ||
      rounds.find((item) => !item.historical) ||
      rounds.at(-1);
  const task = useReading(
    request,
    "query.execution_task",
    { project_id: projectId, turn_id: entry?.turn_id },
    open && Boolean(entry?.task_available && entry?.turn_id),
  );
  const currentRound = entry ? entry.turn_id === record.turn_id : !anchored;
  const executionSource = {
    execution_id: record.id,
    ...(entry?.plan_revision_id && {
      plan_revision_id: entry.plan_revision_id,
    }),
    ...(currentRound && {
      plan_revision_id: execution.plan_revision_id,
      input_digest: execution.input_digest,
      agent_revision_id:
        record.actor?.agent_revision_id || execution.agent_revision_id,
      agent_instance_id: record.actor?.agent_instance_id,
      role_ref: record.actor?.role_ref,
      ...(Object.keys(execution.outputs || {}).length > 0 && {
        产物引用: execution.outputs,
      }),
    }),
  };
  return (
    <details
      id="frozen-input"
      ref={heading}
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>冻结输入</summary>
      {open && (
        <>
          <ReadState {...list} />
          <ReadState {...exact} />
          {rounds.length > 0 && (
            <label>
              会话与轮次
              <select
                aria-label="冻结输入会话轮次"
                value={entry?.turn_id ?? ""}
                onChange={(event) => {
                  const next = rounds.find(
                    (round) => round.turn_id === event.target.value,
                  );
                  if (next) {
                    navigateReading(
                      executionUrl("context", projectId, ownerId, {
                        instance_id: record.instance_id,
                        execution_id: record.id,
                        session_id: next.session_id,
                        turn_id: next.turn_id,
                      }),
                    );
                  }
                }}
              >
                {!entry && <option value="">选择会话轮次</option>}
                {rounds.map((round) => (
                  <option key={round.turn_id} value={round.turn_id}>
                    {round.started ? readingTime(round.started) + " · " : ""}
                    轮次 {displayText(round.turn_id)}
                  </option>
                ))}
              </select>
            </label>
          )}
          {(offset > 0 || list.value?.more) && (
            <div className="actions">
              {offset > 0 && (
                <button onClick={() => setOffset(Math.max(0, offset - 100))}>
                  上一页轮次
                </button>
              )}
              {list.value?.more && (
                <button onClick={() => setOffset(list.value!.next_offset)}>
                  下一页轮次
                </button>
              )}
            </div>
          )}
          <ReadState {...task} />
          {task.value && (
            <AgentTaskView
              value={task.value}
              {...{ projectId, ownerId, executionSource }}
            />
          )}
          {list.value && anchored && !exact.loading && !entry ? (
            <p className="muted">
              该轮次不属于这一条执行，或尚未保存冻结输入。
            </p>
          ) : (
            list.value &&
            !entry?.task_available && (
              <LazyDetails summary="来源与引用">
                <ReadableValue
                  value={
                    currentRound
                      ? {
                          ...executionSource,
                          inputs: execution.inputs,
                          input_sources: execution.input_sources,
                          runtime_context: execution.runtime_context,
                        }
                      : executionSource
                  }
                />
              </LazyDetails>
            )
          )}
          {entry?.snapshot_id && (
            <AgentSnapshot
              key={entry.session_id}
              {...{ entry, projectId, ownerId, request }}
            />
          )}
        </>
      )}
    </details>
  );
}

export function WorkflowBackground({
  contexts,
  projectId,
  ownerId,
  request,
  onEdit,
}: {
  contexts: Row[];
  projectId: string;
  ownerId: string;
  request: Request;
  onEdit?: (row: Row) => void;
}) {
  const [open, setOpen] = useState(false);
  if (!contexts.length) return null;
  return (
    <details onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>共享工作背景 · 手工维护（不代表当轮已发送）</summary>
      {open &&
        contexts.map((context) => (
          <ManualContext
            key={context.id}
            {...{ context, projectId, ownerId, request, onEdit }}
          />
        ))}
    </details>
  );
}
