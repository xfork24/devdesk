import { type Row, conversationTime, displayText } from "@devdesk/web-sdk";
import {
  DiscussionLink,
  RawJsonLink,
  ReadingLink,
  WorkflowMaterialLink,
} from "@devdesk/web-kit";
import { useEffect, useRef } from "react";
import { readingTime } from "./workflow-record-data";
import { ExecutionGroup } from "./WorkflowExecutionDirectory";

const statuses: Record<string, string> = {
  completed: "已完成",
  running: "执行中",
  failed: "失败",
  cancelled: "已取消",
  queued: "等待执行",
  stopped: "已停止",
  active: "已启用",
  waiting_confirmation: "待人工确认",
  needs_reconciliation: "待核对",
};

const triggerNames: Record<string, string> = {
  "human.confirmed": "收到人工确认",
  "human.rejected": "收到人工退回",
  "decision.changed": "人工决定状态变更",
  "material.available": "有新材料可用",
  "execution.output_repair_available": "步骤可修复输出",
  "execution.output_format_repaired": "Agent 输出格式已修复",
  "execution.reconciled": "收到执行核对结果",
  "segment.changed": "流程调度状态变更",
  "workflow.changed": "流程状态变更",
};

const actionNames: Record<string, string> = {
  "workflow.controller.wait": "处理等待请求",
  "workflow.segment.dispatch": "派发流程步骤",
  "workflow.step.input": "补充步骤输入",
  "workflow.step.retry": "重试步骤",
  "workflow.step.rework": "安排步骤返工",
  "workflow.step.dispatch": "派发步骤",
  "workflow.execution.reconcile": "核对执行",
  "workflow.decision.request": "请求人工决定",
  "workflow.inspect": "查阅流程",
  "workflow.execution.inspect": "查阅步骤执行",
  "workflow.events.read": "读取流程事件",
  "workflow.outputs.read": "读取材料",
  "configuration.read": "读取配置",
};

const inspectionMethods = new Set([
  "workflow.inspect",
  "workflow.execution.inspect",
  "workflow.events.read",
  "workflow.outputs.read",
  "configuration.read",
]);

function statusLabel(status: string) {
  return statuses[status] || status;
}

const triggerSources: Record<string, string> = {
  human_input: "人工指令",
  human_event: "人工决定后自动调度",
  automatic: "自动调度",
  bootstrap: "发起来源未记录",
};

function humanDecision(event: Row): string | undefined {
  if (event.kind === "human.confirmed" || event.kind === "human.rejected")
    return triggerNames[event.kind];
  if (event.kind === "decision.changed" && event.decision_ref) {
    if (event.status === "approved") return "收到人工确认";
    if (event.status === "rejected") return "收到人工退回";
  }
}

function triggerTitle(trigger?: Row) {
  const reasons = triggerLabels(trigger);
  const source = trigger && triggerSources[trigger.source];
  const decision = (trigger?.events ?? []).map(humanDecision).find(Boolean);
  return [source, decision || reasons[0]].filter(Boolean).join(" · ");
}

function triggerLabels(
  trigger: Row | null | undefined,
  stepNames?: Map<string, string>,
) {
  if (!trigger) return ["未记录触发原因"];
  const labels: string[] = [];
  if (trigger.bootstrap) labels.push(trigger.resumed ? "恢复编排" : "启动编排");
  if (trigger.has_user_input) labels.push("收到用户输入");
  if (trigger.has_review_feedback) labels.push("收到签署的评审反馈");
  if (trigger.deadline_reached) labels.push("到达等待期限");
  if (trigger.has_recovery_reminder) labels.push("收到待修复步骤提醒");
  for (const event of trigger.events ?? []) {
    const title =
      humanDecision(event) || triggerNames[event.kind] || event.kind;
    if (!stepNames) {
      labels.push(title);
      continue;
    }
    const changes = (event.changes ?? [])
      .filter((change: Row) => change.status)
      .map((change: Row) => {
        const step = stepNames.get(change.execution_id) || change.step;
        return step
          ? `${step} · ${statusLabel(change.status)}`
          : statusLabel(change.status);
      });
    const detail =
      changes.join("、") || (event.status && statusLabel(event.status));
    labels.push(detail ? `${title}（${detail}）` : title);
  }
  return labels.length ? [...new Set(labels)] : ["未记录触发原因"];
}

function outcomeLabels(row: Row) {
  const actions: Row[] = row.actions ?? [];
  const meaningful = actions.filter(
    (action) =>
      action.status !== "succeeded" || !inspectionMethods.has(action.method),
  );
  return (meaningful.length ? meaningful : actions)
    .filter((action) => action.method)
    .map((action) => {
      const name = actionNames[action.method] || action.method;
      const step = action.step ? `（${action.step}）` : "";
      const state =
        action.status === "succeeded"
          ? "成功"
          : action.status === "failed"
            ? "失败"
            : action.status || "已记录";
      return `${name}${step} · ${state}${action.count > 1 ? ` ${action.count} 次` : ""}`;
    });
}

export function WorkflowControllerDirectory({
  rows,
  selectedTurn,
  linkedTurn,
  offset,
  nextOffset,
  onPage,
  onSelect,
}: {
  rows: Row[];
  selectedTurn?: string;
  linkedTurn?: string;
  offset: number;
  nextOffset?: number;
  onPage: (offset: number) => void;
  onSelect: (row: Row) => void;
}) {
  return (
    <ExecutionGroup
      label="编排控制"
      className="sd-execution-stage sd-controller-directory"
      reveal={selectedTurn}
    >
      <ExecutionGroup
        label="团队主管"
        count={rows.length}
        countLabel={offset || nextOffset ? "轮 · 当前页" : "轮"}
        className="sd-execution-role"
        reveal={linkedTurn}
      >
        {rows.map((row) => {
          const [outcome] = outcomeLabels(row);
          return (
            <button
              key={row.turn_id}
              className="sd-reading-entry"
              aria-current={row.turn_id === selectedTurn}
              onClick={() => onSelect(row)}
            >
              {displayText(triggerTitle(row.trigger))}
              <small>{displayText(statusLabel(row.status))}</small>
              {outcome && <small>{displayText(outcome)}</small>}
              <small>{conversationTime(row)}</small>
            </button>
          );
        })}
        {(offset > 0 || nextOffset !== undefined) && (
          <div className="actions">
            {offset > 0 && (
              <button onClick={() => onPage(Math.max(0, offset - 100))}>
                上一页编排
              </button>
            )}
            {nextOffset !== undefined && (
              <button onClick={() => onPage(nextOffset)}>下一页编排</button>
            )}
          </div>
        )}
      </ExecutionGroup>
    </ExecutionGroup>
  );
}

export function WorkflowControllerRecord({
  row,
  projectId,
  ownerId,
  stepNames,
  materialNames,
}: {
  row: Row;
  projectId: string;
  ownerId: string;
  stepNames: Map<string, string>;
  materialNames: Map<string, string>;
}) {
  const anchor = useRef<HTMLElement>(null);
  const turnId = row.turn_id;
  useEffect(() => {
    if (window.matchMedia("(max-width: 850px)").matches)
      anchor.current?.scrollIntoView({ block: "nearest" });
  }, [turnId]);
  const outcomes = outcomeLabels(row);
  return (
    <article className="reading-body" aria-label="编排控制记录" ref={anchor}>
      <h3>团队主管 · 编排控制</h3>
      <section
        aria-label={displayText(`编排轮次 ${turnId}`)}
        className="sd-execution-fact"
      >
        <h4>{readingTime(row.started)}</h4>
        <p className="muted">
          {displayText(
            [
              row.instance_name,
              row.actor?.role_ref?.startsWith(
                "software-development.role-project-manager:",
              )
                ? `Team Manager（旧称 ${row.actor.name}）`
                : row.actor?.name,
              row.finished && `结束 ${readingTime(row.finished)}`,
            ]
              .filter(Boolean)
              .join(" · "),
          )}
        </p>
        <dl className="readable-fields">
          <div>
            <dt>触发原因</dt>
            <dd>
              <p>{displayText(triggerTitle(row.trigger))}</p>
              {displayText(triggerLabels(row.trigger, stepNames).join("；"))}
              {row.trigger?.events?.map((event: Row, index: number) => (
                <div className="sd-reading-links" key={index}>
                  {event.execution_id && (
                    <ReadingLink
                      detail="records"
                      projectId={projectId}
                      ownerId={ownerId}
                      target={{
                        instance_id: event.instance_id,
                        execution_id: event.execution_id,
                      }}
                    >
                      {displayText(
                        stepNames.get(event.execution_id) || "查看相关执行",
                      )}
                    </ReadingLink>
                  )}
                  {event.output_id && (
                    <WorkflowMaterialLink
                      direction="input"
                      name={materialNames.get(event.output_id) || "触发材料"}
                      projectId={projectId}
                      ownerId={ownerId}
                      target={{ output_id: event.output_id }}
                    />
                  )}
                  {(event.confirmation_ref || event.decision_ref) && (
                    <RawJsonLink
                      source="record"
                      title="查看人工决定原始记录"
                      params={{
                        project_id: projectId,
                        owner_id: ownerId,
                        record_id: event.confirmation_ref || event.decision_ref,
                      }}
                    />
                  )}
                </div>
              ))}
            </dd>
          </div>
          <div>
            <dt>处理结果</dt>
            <dd>
              <p>{displayText(statusLabel(row.status) || "状态未记录")}</p>
              {outcomes.length > 0 && (
                <ul>
                  {outcomes.map((outcome, index) => (
                    <li key={index}>{displayText(outcome)}</li>
                  ))}
                </ul>
              )}
            </dd>
          </div>
        </dl>
        <DiscussionLink
          projectId={projectId}
          ownerId={row.owner_id || ownerId}
          sessionId={row.session_id}
          turnId={turnId}
        >
          查看此轮会话
        </DiscussionLink>
      </section>
    </article>
  );
}
