import type { Row } from "../sdk/rpc-types";
import { SETTINGS_FINDING, SETTINGS_PROJECT } from "./finding-state";

const releaseActions: Record<string, string> = {
  assess: "核对问题",
  build: "构建修复版本",
  verify: "验证修复版本",
  adopt: "切换到修复版本",
  rerun: "复跑原问题",
};

export type RequestNextStep = {
  message: string;
  label: string;
  view: "settings" | "operations";
  project: string;
  params: Record<string, string>;
};

/** What a person can do about a request that does not go on by itself. `inFinding`: shown
 * with the finding it repairs, which carries those controls. */
export function requestNextStep(
  data: Row,
  projectId: string,
  inFinding = false,
): RequestNextStep | undefined {
  const source: Row | undefined =
    data.origin?.kind === "finding_repair"
      ? data.origin.issue?.source
      : undefined;
  const settings = {
    view: "settings" as const,
    project: source?.project_id || projectId,
    params: {
      [SETTINGS_PROJECT]: source?.project_id || projectId,
      ...(source?.finding_id ? { [SETTINGS_FINDING]: source.finding_id } : {}),
    },
  };
  // Nothing was missing, so the finding is closed and nothing is left to do.
  if (data.status === "blocked" && data.reason_code !== "existing_capability") {
    if (source)
      return inFinding
        ? undefined
        : {
            ...settings,
            message:
              "这次请求已停止。请打开原问题，在“查看证据”里退回，再重新转交。",
            label: "打开原问题",
          };
    return {
      ...settings,
      message:
        "这次请求已停止。核对并保存改进策略后，同类失败或新的反馈会重新立项。",
      label: "到“设置”核对改进策略",
    };
  }
  if (data.status === "awaiting_release") {
    const action = releaseActions[data.release?.intent?.action];
    return {
      ...settings,
      message: `等待发布执行器${action ? `${action}，` : ""}完成后会自动继续。长时间没有进展时，请检查发布执行器是否在运行${
        source ? "，不再需要时在原问题里结束" : ""
      }。`,
      label: inFinding || !source ? "" : "打开原问题",
    };
  }
  const delivery = data.delivery_execution_id;
  if (data.status === "awaiting_delivery_recovery" && delivery)
    return {
      view: "operations",
      project: projectId,
      params: { root: delivery },
      message: "交付中断，请在原交付流程中恢复。",
      label: "打开原交付流程",
    };
  return undefined;
}
