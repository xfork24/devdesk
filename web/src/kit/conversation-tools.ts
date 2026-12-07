import type { Row } from "../sdk/rpc-types";
import {
  conversationRecord,
  parseConversationJson,
} from "./conversation-reply";

const argumentLabels: Record<string, string> = {
  command: "命令",
  cmd: "命令",
  argv: "命令行参数",
  cwd: "工作目录",
  workdir: "工作目录",
  directory: "目录",
  file: "文件路径",
  path: "路径",
  file_path: "文件路径",
  filePath: "文件路径",
  paths: "路径",
  pattern: "匹配模式",
  query: "搜索词",
  queries: "搜索词",
  url: "网址",
  offset: "起始位置",
  limit: "读取上限",
  locations: "位置",
  changes: "变更",
  server: "服务",
  namespace: "命名空间",
};

const directArguments = Object.keys(argumentLabels);

const toolActionTitles: Record<string, string> = {
  websearch: "搜索网页",
  webfetch: "读取网页",
  read: "读取文件",
  readfile: "读取文件",
  listdirectory: "列出目录内容",
  glob: "查找文件",
  grep: "搜索文件内容",
  edit: "编辑文件",
  editfile: "编辑文件",
  applypatch: "修改文件",
  write: "写入文件",
  writefile: "写入文件",
};

export function conversationToolTitle(tool: ConversationTool): string {
  const name = tool.name?.replaceAll(/[_-]/g, "").toLowerCase() || "";
  if (
    ["bash", "shell", "execcommand", "commandexecution", "terminal"].includes(
      name,
    )
  ) {
    const command = tool.parameters.find(
      ({ label }) => label === "命令",
    )?.value;
    if (/^ls(?:\s|$)/.test(command || "")) {
      return /(?:^|\s)\/work\/?\s*$/.test(command || "")
        ? "查看工作目录"
        : "列出目录内容";
    }
    if (
      /^(?:head|tail|cat|sed|grep|rg)\s/.test(command || "") &&
      /\bdevdesk-context\.json\b/.test(command || "")
    ) {
      return "读取任务上下文";
    }
    return "运行命令";
  }
  if (Object.hasOwn(toolActionTitles, name)) return toolActionTitles[name];
  return tool.name ? `调用 ${tool.name}` : "工具活动";
}

function firstText(...values: unknown[]) {
  return values.find(
    (value): value is string => typeof value === "string" && !!value.trim(),
  );
}

function previewText(value: string, limit: number, lines: number) {
  const rows = value.trim().split("\n", lines + 1);
  const head = rows.slice(0, lines).join("\n");
  return head.length > limit || rows.length > lines
    ? `${head.slice(0, limit).trimEnd()}…`
    : head;
}

function previewValue(value: unknown, limit: number, depth = 0): string {
  if (typeof value === "string") return previewText(value, limit, 5);
  if (typeof value === "number" || typeof value === "boolean")
    return String(value);
  if (!value || depth >= 3) return "";
  if (Array.isArray(value)) {
    return previewText(
      value
        .slice(0, 4)
        .map((item) => previewValue(item, limit, depth + 1))
        .filter(Boolean)
        .join(" · ") + (value.length > 4 ? " …" : ""),
      limit,
      5,
    );
  }
  const row = conversationRecord(value);
  if (!row) return "";
  const readable =
    row.text ?? row.message ?? row.content ?? row.output ?? row.path ?? row.uri;
  if (readable != null) return previewValue(readable, limit, depth + 1);
  return previewText(
    Object.entries(row)
      .slice(0, 4)
      .flatMap(([key, item]) => {
        const text = previewValue(item, limit, depth + 1);
        return text ? [`${key}=${text}`] : [];
      })
      .join(" · "),
    limit,
    5,
  );
}

function toolInput(fields: Row) {
  const rawInput =
    fields.rawInput ??
    fields.arguments ??
    fields.args ??
    fields.input ??
    fields.parameters ??
    fields.action;
  return typeof rawInput === "string"
    ? (parseConversationJson(rawInput) ?? rawInput)
    : rawInput;
}

type Parameter = { label: string; value: string };

function toolParameters(fields: Row): Parameter[] {
  const input = toolInput(fields);
  const direct = directArguments.flatMap((key) =>
    fields[key] == null ? [] : [[key, fields[key]] as const],
  );
  const named = conversationRecord(input);
  const entries = new Map<string, unknown>(direct);
  for (const [key, value] of Object.entries(named ?? {}))
    entries.set(key, value);
  if (!named && input != null) entries.set("参数", input);
  const parameters = new Map<string, Parameter>();
  for (const [key, value] of entries) {
    const label = Object.hasOwn(argumentLabels, key)
      ? argumentLabels[key]
      : key;
    const text = previewValue(
      value,
      label === "命令" || label === "命令行参数" ? 800 : 240,
    );
    if (text) parameters.set(label, { label, value: text });
    if (parameters.size === 8) break;
  }
  return [...parameters.values()];
}

type ToolCall = {
  name?: string;
  parameters: Parameter[];
  deliveryReadIds?: string[];
};

export type ConversationTool = ToolCall & {
  counterparty?: string;
  response?: boolean;
  status?: string;
  exitCode?: number;
  result?: string;
  error?: string;
};

export function specValidationReceipt(
  value: unknown,
  depth = 0,
): Row | undefined {
  if (depth > 6) return;
  if (typeof value === "string")
    return specValidationReceipt(parseConversationJson(value), depth + 1);
  if (Array.isArray(value)) {
    for (const item of value) {
      const receipt = specValidationReceipt(item, depth + 1);
      if (receipt) return receipt;
    }
    return;
  }
  const row = conversationRecord(value);
  if (!row) return;
  if (
    row.checker === "spec-primitives/v1" &&
    typeof row.structure_valid === "boolean" &&
    Array.isArray(row.checks)
  )
    return row;
  for (const key of [
    "structuredContent",
    "contentItems",
    "content",
    "result",
    "output",
    "rawOutput",
    "message",
    "text",
  ]) {
    const receipt = specValidationReceipt(row[key], depth + 1);
    if (receipt) return receipt;
  }
}

function extractOutputResultIds(
  value: unknown,
  depth = 0,
): string[] | undefined {
  if (depth > 5 || value == null) return undefined;
  if (typeof value === "string")
    return extractOutputResultIds(parseConversationJson(value), depth + 1);
  if (Array.isArray(value)) {
    for (const item of value) {
      const ids = extractOutputResultIds(item, depth + 1);
      if (ids?.length) return ids;
    }
    return undefined;
  }
  const row = conversationRecord(value);
  if (!row) return undefined;
  for (const listKey of ["outputs", "items"]) {
    const list = row[listKey];
    if (Array.isArray(list) && list.length) {
      const ids = list
        .map((entry) => conversationRecord(entry)?.id)
        .filter((id): id is string => typeof id === "string" && !!id.trim());
      if (ids.length) return ids;
    }
  }
  for (const key of [
    "structuredContent",
    "contentItems",
    "content",
    "result",
    "output",
    "rawOutput",
    "message",
    "text",
  ]) {
    const ids = extractOutputResultIds(row[key], depth + 1);
    if (ids?.length) return ids;
  }
  return undefined;
}

export function extractToolCallKey(
  event: Row,
  fields?: Row,
): string | undefined {
  const providerItem =
    typeof event.provider_item === "string"
      ? event.provider_item.replace(/^tool\/(?:call|result):/, "")
      : undefined;
  const payload = fields
    ? undefined
    : conversationRecord(parseConversationJson(event.content));
  const merged: Row =
    fields ??
    (payload ? { ...payload.function, ...payload.message, ...payload } : {});
  const callId = firstText(
    merged.source?.callId,
    merged.toolCallId,
    merged.callId,
    merged.id,
    providerItem,
  );
  return callId ? `${event.turn_id ?? ""}:${callId}` : undefined;
}

export function extractDeliveryReadIds(event: Row): string[] | undefined {
  if (
    Array.isArray(event.delivery_read_ids) &&
    event.delivery_read_ids.length &&
    event.delivery_read_ids.every((id: unknown) => typeof id === "string")
  )
    return event.delivery_read_ids;
  for (const source of event.source_events ?? [event]) {
    if (
      Array.isArray(source.delivery_read_ids) &&
      source.delivery_read_ids.length &&
      source.delivery_read_ids.every((id: unknown) => typeof id === "string")
    )
      return source.delivery_read_ids;
    const payload = conversationRecord(parseConversationJson(source.content));
    if (!payload) continue;
    const current = { ...payload.function, ...payload.message, ...payload };
    const ids = conversationRecord(toolInput(current))?.ids;
    if (
      Array.isArray(ids) &&
      ids.length &&
      ids.every((id) => typeof id === "string")
    )
      return ids;
    const fromOutput = extractOutputResultIds(current);
    if (fromOutput?.length) return fromOutput;
  }
  return undefined;
}

// ACP updates and the other harnesses' result frames may omit the original
// name and arguments. Carry those fields forward for the same recorded call.
export function conversationTool(
  event: Row,
  calls: Map<string, ToolCall>,
): ConversationTool {
  let fields: Row = {};
  let name: string | undefined;
  let title: string | undefined;
  let parameters: Parameter[] = [];
  let deliveryReadIds: string[] | undefined = event.delivery_read_ids;
  for (const source of event.source_events ?? [event]) {
    const payload = conversationRecord(parseConversationJson(source.content));
    if (!payload) continue;
    const current = { ...payload.function, ...payload.message, ...payload };
    fields = { ...fields, ...current };
    name = firstText(
      current.toolName,
      current.tool,
      current.name,
      current.method,
      name,
    );
    title = firstText(current.title, title);
    const ids =
      source.delivery_read_ids ?? conversationRecord(toolInput(current))?.ids;
    if (
      Array.isArray(ids) &&
      ids.length &&
      ids.every((id) => typeof id === "string")
    )
      deliveryReadIds = ids;
    const input = toolParameters(current);
    if (input.length) {
      const byLabel = new Map(parameters.map((param) => [param.label, param]));
      for (const param of input) byLabel.set(param.label, param);
      parameters = [...byLabel.values()];
    }
  }
  const key = extractToolCallKey(event, fields);
  const earlier = key ? calls.get(key) : undefined;
  name = firstText(name, earlier?.name, title, fields.kind, fields.type);
  if (earlier?.parameters.length) {
    const byLabel = new Map(
      earlier.parameters.map((param) => [param.label, param]),
    );
    for (const param of parameters) byLabel.set(param.label, param);
    parameters = [...byLabel.values()].slice(0, 8);
  }
  deliveryReadIds ??= earlier?.deliveryReadIds;
  if (key) calls.set(key, { name, parameters, deliveryReadIds });
  const exitCode =
    fields.exitCode ??
    fields.exit_code ??
    fields.rawOutput?.exitCode ??
    fields.rawOutput?.exit_code;
  const status = firstText(
    fields.status,
    fields.success === false || fields.isError === true ? "failed" : undefined,
    fields.success === true || fields.isError === false
      ? "completed"
      : undefined,
  );
  return {
    name,
    parameters,
    deliveryReadIds,
    status,
    exitCode: typeof exitCode === "number" ? exitCode : undefined,
    result: previewValue(
      fields.aggregatedOutput ||
        fields.result ||
        fields.output ||
        fields.contentItems ||
        fields.content ||
        fields.rawOutput ||
        (!Object.keys(fields).length ? event.content : undefined),
      320,
    ),
    error: previewValue(fields.error, 240),
  };
}
