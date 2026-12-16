import {
  type Request,
  Row,
  byConversationStart,
  displayText,
} from "@devdesk/web-sdk";

import { useEffect, useMemo, useState } from "react";

import {
  LazyDetails,
  RawJsonLink,
  ReadableValue,
  ReadState,
  workflowReceiptSummary,
} from "@devdesk/web-kit";
import { useReading, navigateReading, executionUrl } from "@devdesk/web-kit";
import { WorkflowReferences } from "@devdesk/web-kit";
import { WorkflowBackground, WorkflowFrozenInputs } from "./WorkflowContexts";
import {
  WorkflowControllerDirectory,
  WorkflowControllerRecord,
} from "@devdesk/web-kit";
import { WorkflowExecutionDirectory } from "@devdesk/web-kit";
import {
  contextEntries,
  executionGroups,
  executionDirectoryParams,
} from "./workflow-record-data";
import { executionAttempt, readingTime } from "@devdesk/web-kit";
import { WorkflowReadingPane } from "@devdesk/web-kit";
import { useRetainedReading } from "@devdesk/web-kit";
const emptyTarget: Row = {};
const labels: Record<string, string> = {
  completed: "已完成",
  running: "执行中",
  queued: "等待前置",
  failed: "失败",
  cancelled: "已取消",
  awaiting_acceptance: "待接纳",
  waiting_confirmation: "待人工确认",
  needs_reconciliation: "执行中断",
  skipped: "已跳过",
};
function ExecutionFacts({
  projectId,
  ownerId,
  request,
  executionId,
  instanceId,
}: {
  projectId: string;
  ownerId: string;
  request: Request;
  executionId: string;
  instanceId: string;
}) {
  const [factOffset, setFactOffset] = useState(0);
  const state = useReading(request, "query.workflow_executions", {
    project_id: projectId,
    owner_id: ownerId,
    execution_id: executionId,
    instance_id: instanceId,
    fact_offset: factOffset,
  });
  const value = state.value;
  if (!value) return <ReadState {...state} />;
  return (
    <>
      {!value.facts.length && <p className="muted">暂无决定或回执记录。</p>}
      {value.facts.map((fact: Row) => (
        <section key={fact.id} className="sd-execution-fact">
          <h4>{displayText(fact.name)}</h4>
          <p className="muted">
            {displayText(fact.type)} ·{" "}
            {displayText(
              new Date(fact.created_at).toLocaleString("zh-CN", {
                hour12: false,
              }),
            )}
          </p>
          {fact.type === "workflow_decision" ||
          fact.type === "workflow_confirmation" ? (
            <ReadableValue
              value={{
                operation: fact.data.operation,
                actor: fact.data.actor,
                reason: fact.data.reason,
                override_completion: fact.data.override_completion,
              }}
            />
          ) : (
            <>
              <p>记录状态：{displayText(fact.data.status || "已记录")}</p>
              {fact.data.error && <ReadableValue value={fact.data.error} />}
              <details>
                <summary>核对回执字段</summary>
                <ReadableValue value={fact.data.receipt || fact.data} />
              </details>
            </>
          )}
          <RawJsonLink
            source="record"
            params={{
              project_id: projectId,
              owner_id: ownerId,
              record_id: fact.id,
            }}
          />
        </section>
      ))}
      {factOffset > 0 || value.facts_more ? (
        <div className="actions">
          {factOffset > 0 ? (
            <button
              onClick={() => setFactOffset(Math.max(0, factOffset - 100))}
            >
              上一页决定与回执
            </button>
          ) : null}
          {value.facts_more ? (
            <button onClick={() => setFactOffset(value.next_fact_offset)}>
              下一页决定与回执
            </button>
          ) : null}
        </div>
      ) : null}
    </>
  );
}

function ExecutionReader({
  projectId,
  ownerId,
  request,
  executionId,
  target,
  resolvedTurn,
  value,
}: {
  projectId: string;
  ownerId: string;
  request: Request;
  executionId: string;
  target: Row;
  resolvedTurn?: Row;
  value: Row;
}) {
  const record = value.record;
  return (
    <article className="reading-body" aria-label="选中执行记录">
      {record && (
        <div key={executionId}>
          <h3>{displayText(record.step_name)}</h3>
          <h4>执行身份与结果</h4>
          <p>
            {displayText(record.owner_title)} ·{" "}
            {displayText(record.instance_name)}
          </p>
          <p>
            {displayText(
              [
                `步骤第 ${record.session_round ?? record.round} 轮`,
                executionAttempt(record),
              ]
                .filter(Boolean)
                .join(" · "),
            )}
          </p>
          {(record.responsible_role?.name || record.actor.role_name) && (
            <p>
              责任角色 ·{" "}
              {displayText(
                record.responsible_role?.name || record.actor.role_name,
              )}
            </p>
          )}
          <p>实际执行 · {displayText(record.actor.name)}</p>
          <p>状态：{displayText(labels[record.status] || record.status)}</p>
          {workflowReceiptSummary(record.outcome) && (
            <p>结果 · {displayText(workflowReceiptSummary(record.outcome))}</p>
          )}
          <ReadableValue value={record.reason || "未记录额外说明"} />
          <p className="muted">
            开始 {readingTime(record.started)} · 结束{" "}
            {readingTime(record.finished)}
          </p>
          <WorkflowReferences
            source={{
              ...record,
              execution_id: record.id,
              turn_id: resolvedTurn?.turn_id ?? record.turn_id,
              session_id: resolvedTurn?.session_id ?? record.session_id,
              context_available: false,
            }}
            {...{ projectId, ownerId }}
            current="records"
          />
          <WorkflowFrozenInputs
            key={`${target._section || ""}:${target.session_id || ""}:${target.turn_id || ""}`}
            {...{ request, projectId, ownerId, record, target, resolvedTurn }}
            execution={value.execution}
          />
          <LazyDetails summary="决定与回执">
            <ExecutionFacts
              {...{ projectId, ownerId, request, executionId }}
              instanceId={record.instance_id}
            />
          </LazyDetails>
          <RawJsonLink
            source="execution"
            params={{
              project_id: projectId,
              owner_id: ownerId,
              execution_id: executionId,
              instance_id: record.instance_id,
            }}
          />
        </div>
      )}
    </article>
  );
}
export function WorkflowExecutionRecords({
  projectId,
  ownerId,
  request,
  target = emptyTarget,
  contexts = [],
  onEditContext,
}: {
  projectId: string;
  ownerId: string;
  request: Request;
  target?: Row;
  contexts?: Row[];
  onEditContext?: (context: Row) => void;
}) {
  const [offset, setOffset] = useState(0);
  const [controllerOffset, setControllerOffset] = useState(0);
  useEffect(() => {
    setOffset(0);
    setControllerOffset(0);
  }, [projectId, ownerId]);
  const state = useReading(
    request,
    "query.workflow_executions",
    executionDirectoryParams(projectId, ownerId, offset, target),
  );
  const directory = useRetainedReading(
    JSON.stringify([projectId, ownerId, offset]),
    state.value,
    state.loading,
  );
  const records: Row[] = (directory?.records || []).filter(
    (record: Row) => record.execution_available ?? record.status !== "queued",
  );
  const controllerState = useReading(request, "query.workflow_contexts", {
    project_id: projectId,
    owner_id: ownerId,
    kind: "controller",
    offset: controllerOffset,
    limit: 100,
  });
  const explicitController = !target.execution_id && !!target.session_id;
  const resolveContext = Boolean(
    explicitController ||
    (target._section === "frozen-input" &&
      (target.execution_id || target.turn_id)),
  );
  const controllerEntries = useMemo(
    () =>
      contextEntries(controllerState.value)
        .filter((entry) => entry.kind === "controller")
        .sort(byConversationStart),
    [controllerState.value],
  );
  const matchesTarget = (item: Row) =>
    (!target.instance_id || target.instance_id === item.instance_id) &&
    (!target.execution_id || target.execution_id === item.execution_id) &&
    (!target.session_id || target.session_id === item.session_id) &&
    (!target.turn_id || target.turn_id === item.turn_id);
  const listedTurn =
    resolveContext && target.turn_id
      ? controllerEntries.find(matchesTarget)
      : undefined;
  const exactState = useReading(
    request,
    "query.workflow_contexts",
    {
      project_id: projectId,
      owner_id: ownerId,
      instance_id: target.instance_id || undefined,
      execution_id: target.execution_id || undefined,
      session_id: target.session_id || undefined,
      turn_id: target.turn_id || undefined,
      kind:
        explicitController && target._section !== "frozen-input"
          ? "controller"
          : undefined,
      limit: 100,
    },
    resolveContext && !listedTurn,
  );
  const exactEntries = useMemo(
    () => contextEntries(exactState.value),
    [exactState.value],
  );
  const exact = listedTurn || exactEntries.find(matchesTarget);
  const steps = new Map(records.map((record) => [record.id, record.step_name]));
  const selectedController = exact?.kind === "controller" ? exact : undefined;
  const controllerRows =
    selectedController &&
    !controllerEntries.some((row) => row.turn_id === selectedController.turn_id)
      ? [...controllerEntries, selectedController].sort(byConversationStart)
      : controllerEntries;
  const executionId =
    target.execution_id || (exact?.kind === "step" ? exact.execution_id : "");
  const hasTarget = Boolean(executionId || resolveContext);
  const selected =
    records.find((r) => r.id === executionId) ||
    (!hasTarget
      ? records.find(
          (r) =>
            !r.historical &&
            [
              "running",
              "failed",
              "needs_reconciliation",
              "waiting_confirmation",
            ].includes(r.status),
        ) ||
        records.find((r) => !r.historical) ||
        records[0]
      : undefined);
  const fallbackController =
    !hasTarget && !state.loading && !selected
      ? controllerEntries[0]
      : undefined;
  const activeController = selectedController || fallbackController;
  const selectedDetail = directory?.selected;
  const detailId = executionId || selected?.id;
  const waitingForContext =
    resolveContext && (exactState.loading || Boolean(exactState.error));
  const initial =
    !hasTarget &&
    selected &&
    selectedDetail?.record?.id === selected.id &&
    selectedDetail?.record?.instance_id === selected.instance_id
      ? selectedDetail
      : undefined;
  const execution = useReading(
    request,
    "query.workflow_executions",
    {
      project_id: projectId,
      owner_id: ownerId,
      execution_id: detailId,
      instance_id:
        target.instance_id || exact?.instance_id || selected?.instance_id,
      view: "without_facts",
    },
    Boolean(detailId) && !initial && !activeController && !waitingForContext,
  );
  const value = initial ?? execution.value;
  const resolvedTurn =
    target.turn_id &&
    exact?.kind === "step" &&
    exact.execution_id === executionId
      ? exact
      : undefined;
  const view = useMemo(() => {
    if (activeController)
      return { kind: "controller" as const, row: activeController };
    if (detailId && value)
      return {
        kind: "execution" as const,
        executionId: detailId,
        value,
        target,
        resolvedTurn,
      };
  }, [activeController, detailId, resolvedTurn, target, value]);
  const loading =
    !view &&
    (execution.loading ||
      (waitingForContext && exactState.loading) ||
      (!hasTarget && state.loading));
  const shown = useRetainedReading(
    JSON.stringify([projectId, ownerId]),
    view,
    loading,
  );
  const detailState = waitingForContext ? exactState : execution;
  return (
    <section aria-label="工作流执行记录">
      <h3>执行记录</h3>
      <ReadState {...state} loading={state.loading && !directory} />
      <ReadState {...controllerState} />
      <div className="wf-reading-layout">
        <nav className="wf-reading-directory" aria-label="执行轮次目录">
          {(controllerRows.length > 0 ||
            controllerState.loading ||
            controllerOffset > 0) && (
            <WorkflowControllerDirectory
              rows={controllerRows}
              selectedTurn={activeController?.turn_id}
              linkedTurn={selectedController?.turn_id}
              offset={controllerOffset}
              nextOffset={
                controllerState.value?.more
                  ? controllerState.value.next_offset
                  : undefined
              }
              onPage={setControllerOffset}
              onSelect={(row) =>
                navigateReading(
                  executionUrl("records", projectId, ownerId, {
                    instance_id: row.instance_id,
                    session_id: row.session_id,
                    turn_id: row.turn_id,
                  }),
                )
              }
            />
          )}
          <WorkflowExecutionDirectory
            groups={executionGroups}
            records={records}
            ownerId={ownerId}
            selectedId={selected?.id}
            linkedId={executionId}
            labels={labels}
            onSelect={(record) =>
              navigateReading(
                executionUrl("records", projectId, ownerId, {
                  instance_id: record.instance_id,
                  execution_id: record.id,
                }),
              )
            }
          />
        </nav>
        <WorkflowReadingPane
          loading={loading}
          error={detailState.error}
          retry={detailState.retry}
          retained={Boolean(shown && !view)}
        >
          {shown?.kind === "controller" ? (
            <WorkflowControllerRecord
              row={shown.row}
              actorName={
                shown.row.actor?.role_ref?.startsWith(
                  "software-development.role-project-manager:",
                )
                  ? `Team Manager（旧称 ${shown.row.actor.name}）`
                  : shown.row.actor?.name
              }
              {...{ projectId, ownerId }}
              stepNames={steps}
              materialNames={
                new Map(
                  records.flatMap((record) =>
                    (record.outputs ?? [])
                      .filter((output: Row) => output.name)
                      .map((output: Row) => [output.id, output.name]),
                  ),
                )
              }
            />
          ) : shown?.kind === "execution" ? (
            <ExecutionReader
              {...{ projectId, ownerId, request }}
              executionId={shown.executionId}
              value={shown.value}
              target={shown.target}
              resolvedTurn={shown.resolvedTurn}
            />
          ) : !loading && !detailState.error ? (
            <p className="muted">
              {displayText(
                hasTarget
                  ? "目标执行不属于当前工作范围或尚不可读。"
                  : "当前工作流程没有可读取的执行记录。",
              )}
            </p>
          ) : null}
        </WorkflowReadingPane>
      </div>
      <WorkflowBackground
        {...{ contexts, projectId, ownerId, request }}
        onEdit={onEditContext}
      />
      {offset > 0 || state.value?.more ? (
        <div className="actions">
          {offset > 0 ? (
            <button onClick={() => setOffset(Math.max(0, offset - 100))}>
              上一页执行
            </button>
          ) : null}
          {state.value?.more ? (
            <button onClick={() => setOffset(state.value!.next_offset)}>
              下一页执行
            </button>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
