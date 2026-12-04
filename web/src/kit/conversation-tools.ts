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

type Parameter = { label: string; value: string };

function toolParameters(fields: Row): Parameter[] {
  const rawInput =
    fields.rawInput ??
    fields.arguments ??
    fields.args ??
    fields.input ??
    fields.parameters ??
    fields.action;
  const input =
    typeof rawInput === "string"
      ? (parseConversationJson(rawInput) ?? rawInput)
      : rawInput;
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

type ToolCall = { name?: string; parameters: Parameter[] };

export type ConversationTool = ToolCall & {
  status?: string;
  exitCode?: number;
  result?: string;
  error?: string;
};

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
    const input = toolParameters(current);
    if (input.length) {
      const byLabel = new Map(parameters.map((param) => [param.label, param]));
      for (const param of input) byLabel.set(param.label, param);
      parameters = [...byLabel.values()];
    }
  }
  const providerItem =
    typeof event.provider_item === "string"
      ? event.provider_item.replace(/^tool\/(?:call|result):/, "")
      : undefined;
  const callId = firstText(
    fields.source?.callId,
    fields.toolCallId,
    fields.callId,
    fields.id,
    providerItem,
  );
  const key = callId && `${event.turn_id ?? ""}:${callId}`;
  const earlier = key ? calls.get(key) : undefined;
  name = firstText(name, earlier?.name, title, fields.kind, fields.type);
  if (earlier?.parameters.length) {
    const byLabel = new Map(
      earlier.parameters.map((param) => [param.label, param]),
    );
    for (const param of parameters) byLabel.set(param.label, param);
    parameters = [...byLabel.values()].slice(0, 8);
  }
  if (key) calls.set(key, { name, parameters });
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
