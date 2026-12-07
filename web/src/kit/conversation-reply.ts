import type { Row } from "../sdk/rpc-types";

export function parseConversationJson(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

export function conversationRecord(value: unknown): Row | undefined {
  if (value && typeof value === "object" && !Array.isArray(value))
    return value as Row;
}

type StructuredReply = {
  value: Row | unknown[];
  before?: string;
  after?: string;
  hasOutputs?: boolean;
};

// Locate the end of an object without treating brackets inside text as syntax.
// Some providers omit the final closing delimiter from their saved reply.
function readReplyObject(text: string) {
  const closers: string[] = [];
  let quoted = false;
  let escaped = false;
  for (let i = 0; i < text.length; i++) {
    const char = text[i];
    if (quoted) {
      if (escaped) escaped = false;
      else if (char === "\\") escaped = true;
      else if (char === '"') quoted = false;
    } else if (char === '"') {
      quoted = true;
    } else if (char === "{" || char === "[") {
      closers.push(char === "{" ? "}" : "]");
    } else if (char === "}" || char === "]") {
      if (char !== closers.pop()) return;
      if (!closers.length) {
        const value = conversationRecord(
          parseConversationJson(text.slice(0, i + 1)),
        );
        if (value) return { value, after: text.slice(i + 1).trim() };
        return;
      }
    }
  }
  if (!quoted) {
    const value = conversationRecord(
      parseConversationJson(text + closers.reverse().join("")),
    );
    if (value) return { value };
  }
}

// A provider can put unescaped quotes in the summary. Recover only the text
// field for display, leaving the recorded reply and its execution outcome intact.
function readReplySummary(text: string, streaming: boolean) {
  const header = text.match(
    /^\{\s*"status"\s*:\s*"([\w-]+)"\s*,\s*"summary"\s*:\s*"/,
  );
  if (!header) return;
  const rest = text.slice(header[0].length);
  const end =
    /"\s*(?:,\s*"(outputs|questions|recovery|input_kind)"\s*:|\}\s*$)/.exec(
      rest,
    );
  if (!end && !streaming) return;
  const summary = rest
    .slice(0, end?.index ?? rest.length)
    .replace(
      /\\(?:["\\/bfnrt]|u[0-9a-f]{4})/gi,
      (escape) => (parseConversationJson(`"${escape}"`) as string) ?? escape,
    );
  return {
    value: { status: header[1], summary },
    hasOutputs: end?.[1] === "outputs",
  };
}

export function readConversationReply(
  content: string,
  streaming: boolean,
): StructuredReply | undefined {
  const fenced =
    /^\s*```(?:json)?[ \t]*\r?\n([\s\S]*?)\r?\n[ \t]*```\s*$/i.exec(content);
  const exact = parseConversationJson(fenced?.[1] ?? content);
  const exactValue = Array.isArray(exact) ? exact : conversationRecord(exact);
  if (exactValue) return { value: exactValue };
  for (const start of content.matchAll(
    /(?:^|\n)[ \t]*(```(?:json)?[ \t]*\r?\n[ \t]*)?(?=\{\s*"(?:status|summary|outputs)"\s*:)/gi,
  )) {
    const text = content.slice(start.index + start[0].length).trimEnd();
    const before = content.slice(0, start.index).trim();
    const closingFence =
      start[1] && /\r?\n[ \t]*```[ \t]*(?=\r?\n|$)/.exec(text);
    const candidate = closingFence ? text.slice(0, closingFence.index) : text;
    const parsed = readReplyObject(candidate);
    if (parsed && typeof parsed.value.status === "string") {
      const after = closingFence
        ? text.slice(closingFence.index + closingFence[0].length).trim()
        : parsed.after?.replace(/^(?:\}\s*)+$/, "");
      return { ...parsed, before, after };
    }
    const recovered = readReplySummary(candidate, streaming);
    if (recovered) return { ...recovered, before };
    if (!before || start[1]) {
      return {
        value: {
          text: streaming ? "正在生成回复…" : "这条回复的结构化内容不完整。",
        },
        before,
      };
    }
  }
}
