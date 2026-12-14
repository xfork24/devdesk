import type { MaterialRef, Row } from "@devdesk/web-sdk";

export const requestFields = [
  ["objectives", "使用者与期望结果"],
  ["scope", "范围与排除项"],
  ["constraints", "依赖与运行约束"],
  ["decisions", "已确认决定和待澄清项"],
  ["model_ref", "已确认的业务模型版本与摘要"],
  ["examples", "公开样例与附件说明"],
  ["acceptance", "验收条件"],
  ["deliverables", "交付内容与返回方式"],
  ["implementation_context", "实施环境与限制（请勿填写凭据）"],
] as const;

export function updateRequest(
  current: Row,
  values: Record<string, string>,
  materials: MaterialRef[],
): Row {
  const request: Row = {
    ...current,
    origin: current.origin ?? { kind: "manual" },
    request_revision: (current.request_revision ?? 0) + 1,
    materials,
  };
  if (request.origin.kind === "delegated")
    throw new Error("请在原委托中修订受托请求。");
  for (const [key] of requestFields) {
    const value = values[key]?.trim();
    if (value) request[key] = value;
    else delete request[key];
  }
  return request;
}
