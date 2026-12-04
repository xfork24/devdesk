import type { Row } from "../sdk/rpc-types";
import {
  conversationRecord,
  parseConversationJson,
  readConversationReply,
} from "./conversation-reply";
import { conversationTool, type ConversationTool } from "./conversation-tools";

function projectConversationEvents(events: Row[], adjacentOnly = false): Row[] {
  const projected: Row[] = [];
  for (const event of events) {
    const previous = event.provider_item
      ? (adjacentOnly ? projected.slice(-1) : projected).find(
          (message) =>
            message.kind === event.kind &&
            message.turn_id === event.turn_id &&
            message.provider_item === event.provider_item,
        )
      : undefined;
    if (previous) {
      previous.source_events.push(event);
      previous.content =
        event.mode === "delta"
          ? previous.content + event.content
          : event.content;
    } else projected.push({ ...event, source_events: [event] });
  }
  return projected;
}

type ActivityKind = "tool" | "status";

type ConversationActivity = {
  kind: "activity";
  activityKind: ActivityKind;
  turnId?: string;
  events: Row[];
};

type ConversationItem = { kind: "message"; event: Row } | ConversationActivity;

function isActivity(event: Row): event is Row & { kind: ActivityKind } {
  return event.kind === "tool" || event.kind === "status";
}

export function conversationTimeline(events: Row[]): ConversationItem[] {
  const ordered = [...events].sort((a, b) => a.sequence - b.sequence);
  const messages = new Map(
    projectConversationEvents(
      ordered.filter((event) => !isActivity(event)),
    ).map((event) => [event.id, event]),
  );
  const timeline: ConversationItem[] = [];
  let activity: ConversationActivity | undefined;
  for (const event of ordered) {
    if (!isActivity(event)) {
      // A streamed message can share a bubble while still separating two runs.
      activity = undefined;
      const message = messages.get(event.id);
      if (message) timeline.push({ kind: "message", event: message });
      continue;
    }
    const turnId = event.turn_id || undefined;
    if (activity?.activityKind === event.kind && activity.turnId === turnId) {
      activity.events.push(event);
      continue;
    }
    activity = {
      kind: "activity",
      activityKind: event.kind,
      turnId,
      events: [event],
    };
    timeline.push(activity);
  }
  const calls = new Map<string, ConversationTool>();
  return timeline.map((item) => {
    if (item.kind !== "activity") return item;
    const events = projectConversationEvents(item.events, true);
    return {
      ...item,
      events:
        item.activityKind === "tool"
          ? events.map((event) => ({
              ...event,
              toolSummary: conversationTool(event, calls),
            }))
          : events,
    };
  });
}

export function conversationObject(text: string): Row | undefined {
  return conversationRecord(parseConversationJson(text));
}

function textParts(...values: unknown[]): string {
  return [
    ...new Set(
      values.filter(
        (value): value is string => typeof value === "string" && !!value.trim(),
      ),
    ),
  ].join("\n\n");
}

type ConversationMessage = {
  id?: string;
  kind: string;
  time?: number;
  label: string;
  text: string;
  inputSources?: Record<string, Row>;
  details?: unknown;
  hasOutputs: boolean;
};

export function conversationMessage(event: Row): ConversationMessage {
  const identity = { id: event.id, kind: event.kind, time: event.time };
  const reply =
    event.kind === "assistant"
      ? readConversationReply(
          event.content,
          (event.source_events?.at(-1)?.mode ?? event.mode) === "delta",
        )
      : undefined;
  const body =
    event.kind === "assistant"
      ? conversationRecord(reply?.value)
      : conversationObject(event.content);
  const task = body?.task?.task_instructions ? body.task : body;
  if (event.kind === "user" && task?.task_instructions) {
    const prompt = textParts(
      task.user_request?.initial_requirement,
      task.supplemental_input,
    );
    return {
      ...identity,
      label: prompt ? "用户" : "任务请求",
      text: prompt || textParts(task.task_instructions),
      inputSources: task.input_sources,
      hasOutputs: false,
    };
  }
  if (event.kind === "assistant" && body) {
    const prose = textParts(
      reply?.before,
      body.summary,
      body.text,
      body.message,
      body.content,
      body.response,
      body.body,
      body.conclusion,
      body.result,
      body.question,
      body.reason,
      body.error,
      reply?.after,
    );
    const { outputs, ...details } = body;
    return {
      ...identity,
      label: "Agent",
      text: prose,
      details: prose ? body.questions : details,
      hasOutputs: reply?.hasOutputs || outputs !== undefined,
    };
  }
  if (event.kind === "assistant" && Array.isArray(reply?.value)) {
    return {
      ...identity,
      label: "Agent",
      text: "",
      details: reply.value,
      hasOutputs: false,
    };
  }
  const text = body
    ? textParts(body.text, body.content, body.prompt, body.message)
    : event.content;
  return {
    ...identity,
    label:
      event.kind === "user"
        ? "用户"
        : event.kind === "assistant"
          ? "Agent"
          : "快照文字",
    text,
    details: text ? undefined : body,
    hasOutputs: false,
  };
}

export function experienceMessages(detail: Row) {
  const content = detail.snapshot?.content || "";
  const snapshot = conversationObject(content);
  const turn = detail.entry?.turn_id;
  const events: Row[] = Array.isArray(snapshot?.messages)
    ? snapshot.messages
    : [];
  const messages = projectConversationEvents(
    events.filter(
      (event) =>
        ["user", "assistant"].includes(event?.kind) &&
        (!turn || event.turn_id === turn) &&
        typeof event.content === "string",
    ),
  );
  if (detail.turn_input && !messages.some((event) => event.kind === "user")) {
    messages.unshift({ id: "input", kind: "user", content: detail.turn_input });
  }
  if (!messages.length && !snapshot && content) {
    messages.push({ id: "text", kind: "snapshot", content });
  }
  return messages.map(conversationMessage);
}

export function experienceExcerpt(detail: Row): string {
  return experienceMessages(detail)
    .filter((message) => message.text)
    .slice(-4)
    .map((message) =>
      message.kind === "snapshot"
        ? message.text
        : `${message.label}：${message.text}`,
    )
    .join("\n\n");
}
