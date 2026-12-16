import { displayText } from "../sdk/display-text";
import { type Request } from "../sdk/rpc-types";
import { useReading } from "./reading-state";

export function WorkflowReasonText({
  request,
  projectId,
  instanceId,
  executionId,
  revision,
  preview,
  truncated,
  active = true,
  field = "reason",
}: {
  request: Request;
  projectId: string;
  instanceId: string;
  executionId?: string;
  revision?: number;
  preview?: string;
  truncated?: boolean;
  active?: boolean;
  field?: "reason" | "reconciliation_message";
}) {
  const full = useReading(
    request,
    "query.workflow_instance",
    {
      project_id: projectId,
      id: instanceId,
      execution_id: executionId,
      view: "reason",
    },
    Boolean(truncated && active),
    revision,
  );
  const current =
    full.value &&
    (revision === undefined ||
      full.value[
        field === "reason" ? "revision" : "reconciliation_revision"
      ] === revision);
  const body: unknown = current ? full.value?.[field] : undefined;
  const complete = typeof body === "string";
  // Old hosts stored recovery instructions in the diagnostic itself.
  const message = complete ? body : preview || "";
  const visible = [
    "原执行已失败并停止，但内部调用或工作区尚未结算。",
    "原生执行结果需要核对，保留原输入与回执",
    "Agent 轮次意外取消，需核对原执行结果",
    "原工具副作用需要核对",
    "未知副作用需先核对",
  ].includes(message)
    ? "上次执行中断，可以重新运行此步骤。"
    : message.replace(
        "，无法排除本轮已有调用或副作用，请核对原执行。",
        "。额度恢复后可重试。",
      );
  return (
    <>
      <span className="workflow-reason-text">
        {displayText(visible)}
        {truncated && !complete && preview ? "…" : ""}
      </span>
      {full.loading && <span role="status"> 正在读取完整原因…</span>}
      {full.error && (
        <span role="status">
          {" "}
          完整原因读取失败。
          <button type="button" onClick={full.retry}>
            重试读取
          </button>
        </span>
      )}
      {full.value && !complete && (
        <span role="status"> 流程已更新，刷新后查看完整原因。</span>
      )}
    </>
  );
}
