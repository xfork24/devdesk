import { date, group, nextAction } from "./work-status";
import "./operations.css";
import { useState, type ReactNode } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import type { Row, Request } from "../sdk/rpc-types";

const modes: Record<string, string> = {
  manual: "人工控制",
  unknown: "驱动未记录",
  rust: "内核自动",
  "agent-workflow": "按工作流调度",
  "agent-auto": "全自动调度",
};
export function WorkSummary({
  task,
  request,
  projectId,
  open,
  onDeleted,
  canDelete,
  isolated,
  children,
}: {
  task: Row;
  request: Request;
  projectId: string;
  open?: () => void;
  onDeleted: () => void;
  canDelete: boolean;
  isolated?: boolean;
  children?: ReactNode;
}) {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const status = group(task);
  const terminal =
    status !== "取消中" &&
    ["completed", "cancelled", "failed"].includes(task.status);
  const root = task.root_instance_id;
  async function remove() {
    if (pending || !terminal || !canDelete) return;
    // A sandboxed request is confirmed once, by the trusted parent window.
    if (
      !isolated &&
      !window.confirm(
        `永久删除「${task.title}」？\n开始于 ${date(task.created_at)}\n将清理本项目的这条执行、专属会话、交付和关联业务数据。此操作无法撤销。`,
      )
    )
      return;
    setPending(true);
    setError("");
    try {
      await request("domain.entity.purge", {
        project_id: projectId,
        root_instance_id: root,
        expected_revision: task.revision,
        command_id: crypto.randomUUID(),
      });
      onDeleted();
    } catch (e) {
      setError(String(e));
    } finally {
      setPending(false);
    }
  }
  return (
    <>
      <div className="work-row-heading">
        {open ? (
          <ActionButton onClick={open}>{task.title}</ActionButton>
        ) : (
          <h2>{task.title}</h2>
        )}
        <div className="work-status">
          {children}
          <span data-status={status}>{status}</span>
          {task.mode && <span>{modes[task.mode] || task.mode}</span>}
          {canDelete && root && task.revision != null && (
            <button
              type="button"
              className="work-remove"
              aria-label={"删除工作 · " + task.title}
              title={
                terminal
                  ? "永久删除此工作及专属数据"
                  : status === "取消中"
                    ? "等待取消完成后即可删除"
                    : "请先停止流程再删除"
              }
              disabled={pending || !terminal}
              onClick={remove}
            >
              {pending ? "删除中…" : "删除"}
            </button>
          )}
        </div>
      </div>
      <p className="work-row-info">
        <span>
          {nextAction(task)}
          {task.deadline && ` · 截止 ${date(task.deadline)}`}
        </span>
        {open && !!task.created_at && (
          <time>开始于 {date(task.created_at)}</time>
        )}
      </p>
      {error && <p role="alert">{error}</p>}
    </>
  );
}
