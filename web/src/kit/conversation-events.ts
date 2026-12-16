import type { Row } from "../sdk/rpc-types";
import {
  conversationRecord,
  parseConversationJson,
  readConversationReply,
} from "./conversation-reply";
import {
  conversationTool,
  extractDeliveryReadIds,
  extractToolCallKey,
  specValidationReceipt,
  type ConversationTool,
} from "./conversation-tools";
import {
  isWorkflowInputFile,
  workflowFrozenInputTarget,
  workflowInputMaterialTarget,
  workflowInputTitle,
  type WorkflowMaterialTarget,
  workflowMaterialTitle,
} from "./workflow-material";

function isDynamicToolResponse(payload?: Row) {
  return (
    payload?.type === "dynamicToolCall" &&
    (["completed", "failed", "cancelled"].includes(payload.status) ||
      typeof payload.success === "boolean" ||
      typeof payload.completedAtMs === "number")
  );
}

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
    const toolUpdate =
      event.kind === "tool" ? conversationObject(event.content) : undefined;
    // ACP and Codex can reuse the same call ID for the request and response.
    if (
      previous &&
      !(
        (toolUpdate?.sessionUpdate === "tool_call_update" &&
          controllerToolAction(toolUpdate.title)) ||
        (isDynamicToolResponse(toolUpdate) &&
          controllerToolAction(toolUpdate?.tool) &&
          !isDynamicToolResponse(conversationObject(previous.content)))
      )
    ) {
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

export type ConversationDeliveryFile = {
  name: string;
  target?: WorkflowMaterialTarget;
  frozenInput?: { executionId: string; port: string };
  retryDraft?: Row;
};

function isActivity(event: Row): event is Row & { kind: ActivityKind } {
  return event.kind === "tool" || event.kind === "status";
}

export function isControllerPrompt(event: Row): boolean {
  const renderer =
    event.kind === "user" &&
    conversationObject(event.content)?.renderer_version;
  return (
    typeof renderer === "string" && renderer.startsWith("orchestration-task/")
  );
}

export function participantName(sender?: Row): string | undefined {
  if (sender?.kind === "agent") return sender.name;
  if (sender?.kind === "user") return "用户";
  if (sender?.kind === "host") return "devdesk-host";
}

export function conversationParticipantLabel(
  event: Row,
  agent: string,
  messageLabel?: string,
  controller = false,
): string | undefined {
  const source = event.controller_message;
  if (source?.recipient) return `${agent} → ${source.recipient}`;
  const sender = participantName(source?.sender ?? event.dialogue_sender);
  if (sender) return `${sender} → ${agent}`;
  if (event.kind === "assistant" || event.kind === "reasoning") return agent;
  if (
    event.kind === "user" &&
    !controller &&
    messageLabel &&
    (messageLabel === "用户" ||
      event.deduplication_key?.startsWith("input:agent-mail:"))
  )
    return `${messageLabel} → ${agent}`;
}

function linkDialogueReply(
  message: Row,
  senders: Map<string, string>,
  controller = false,
): Row {
  const source = message.controller_message;
  if (message.kind === "user") {
    const sender =
      participantName(source?.sender ?? message.dialogue_sender) ??
      (controller ? undefined : conversationMessage(message).label);
    if (sender && sender !== "任务请求") senders.set(message.turn_id, sender);
  }
  const recipient =
    (message.kind === "assistant" || message.kind === "reasoning") && !source
      ? senders.get(message.turn_id)
      : undefined;
  return recipient
    ? { ...message, controller_message: { recipient } }
    : message;
}

export function interactionMessages(interactions: Row[]): Row[] {
  return interactions.flatMap((interaction) => {
    const answer = interaction.answer;
    const question = (interaction.questions || [])
      .map((item: Row) => item.question)
      .filter(Boolean)
      .join("\n\n");
    const messages: Row[] = [];
    if (question && interaction.created_at)
      messages.push({
        id: `interaction:${interaction.id}:question`,
        kind: "assistant",
        turn_id: interaction.turn_id,
        sequence: 0,
        time: interaction.created_at,
        content: question,
        controller_message: { recipient: "用户", turn_id: interaction.turn_id },
      });
    if (
      interaction.status !== "answered" ||
      !interaction.answered_at ||
      !answer
    )
      return messages;
    const text =
      answer.kind === "user_questions"
        ? answer.cancelled
          ? "用户取消了本次回答。"
          : (answer.answers || [])
              .map((item: Row) => {
                const question = interaction.questions?.find(
                  (row: Row) => row.id === item.id,
                )?.question;
                return [
                  question,
                  [...(item.selected || []), item.custom]
                    .filter(Boolean)
                    .join(" · "),
                ]
                  .filter(Boolean)
                  .join("\n\n");
              })
              .join("\n\n")
        : (
            {
              allowed_once: "仅允许本次操作。",
              rejected: "拒绝本次操作。",
              cancelled: "取消本次操作。",
            } as Row
          )[answer.outcome];
    if (text)
      messages.push({
        id: `controller-interaction:${interaction.id}`,
        kind: "user",
        turn_id: interaction.turn_id,
        sequence: 0,
        time: interaction.answered_at,
        content: text,
        controller_message: {
          text,
          sender: { kind: "user" },
          turn_id: interaction.turn_id,
        },
      });
    return messages;
  });
}

const controllerToolLabels: Readonly<Record<string, string>> = {
  workflow_start: "启动工作流程",
  workflow_inspect: "查看工作流程",
  workflow_events_read: "读取流程事件",
  workflow_segment_dispatch: "授权平台执行流程",
  workflow_step_dispatch: "派发 Agent 执行",
  workflow_step_input: "向 Agent 转交补充输入",
  workflow_step_retry: "重试 Agent 执行",
  workflow_step_rework: "安排 Agent 返工",
  workflow_rework_preview: "预览返工范围",
  workflow_step_accept: "接纳 Agent 产物",
  workflow_execution_inspect: "查看 Agent 执行",
  workflow_execution_stop: "请求停止执行",
  workflow_execution_reconcile: "恢复原执行",
  workflow_outputs_read: "读取工作流材料",
  workflow_decision_request: "发起人工决定",
  workflow_controller_wait: "等待流程事件",
  workflow_controller_notify: "发送流程通知",
  workflow_pause: "暂停工作流程",
  workflow_resume: "恢复工作流程",
  workflow_cancel: "取消工作流程",
  workflow_complete: "登记流程完成",
  workflow_change_preview: "预览执行计划变更",
  workflow_change_apply: "提交执行计划变更",
  workflow_materials_import: "导入流程材料",
  spec_lint: "校验规范",
  project_overview: "读取项目总览",
  project_records_list: "查找项目记录",
  project_record_read: "读取项目记录",
  project_artifact_read: "读取项目产物",
  project_resources: "读取项目资源",
  configuration_catalog: "查看配置目录",
  configuration_read: "读取配置",
  configuration_usage: "查询配置引用",
  configuration_change_preview: "预览配置变更",
  configuration_change_apply: "提交配置变更",
  configuration_transfer_stage: "准备配置转移",
  configuration_transfer_apply: "提交配置转移",
  configuration_transfer_cancel: "取消配置转移",
  configuration_transfer_status: "查看配置转移状态",
  ask_user_question: "向用户提问",
};

const hostToolPrefix =
  /^(?:mcp__devdesk(?:[-_]host)?__|devdesk(?:[-_]host)?(?:__|[._]))+/;

function controllerToolAction(name?: string) {
  if (typeof name !== "string") return;
  const method = name.replace(hostToolPrefix, "").replaceAll(".", "_");
  const label =
    method && Object.hasOwn(controllerToolLabels, method)
      ? controllerToolLabels[method]
      : name && hostToolPrefix.test(name)
        ? "调用平台能力"
        : undefined;
  return label
    ? {
        method,
        label,
        request:
          method === "workflow_decision_request" ? label : `请求${label}`,
        counterparty: method === "ask_user_question" ? "用户" : "devdesk-host",
      }
    : undefined;
}

function orderedControllerEvents(ordered: Row[], messages: Map<string, Row>) {
  const projected = new Set<string>();
  const nativeReplies = new Map(
    ordered
      .filter(
        (event) =>
          event.controller_message?.reply &&
          event.controller_message?.sender?.kind === "agent" &&
          event.controller_message?.session_id,
      )
      .map((event) => [
        event.controller_message.turn_id,
        conversationMessage(event, true).text,
      ]),
  );
  return ordered.flatMap((event) => {
    const message = messages.get(event.id);
    if (message?.kind !== "user" || !Array.isArray(message.controller_messages))
      return [event];
    messages.delete(event.id);
    const replies = message.controller_messages.flatMap(
      (conversation: Row, index: number) => {
        if (
          typeof conversation.text !== "string" ||
          !conversation.text.trim() ||
          (conversation.session_id &&
            nativeReplies
              .get(conversation.turn_id)
              ?.includes(conversation.text.trim()))
        )
          return [];
        const id = conversation.id || `${event.id}:message:${index}`;
        if (projected.has(id)) return [];
        projected.add(id);
        const reply = {
          ...message,
          id,
          time: conversation.time ?? event.time,
          controller_message: conversation,
        };
        messages.set(id, reply);
        return [reply];
      },
    );
    return replies;
  });
}

function isNativeAssistantReply(event: Row) {
  return (
    event.kind === "assistant" &&
    !event.controller_message?.record_id &&
    !event.controller_message?.reply &&
    !event.controller_message?.action &&
    !event.id.startsWith("interaction:")
  );
}

function attachReasoningToReplies(
  items: ConversationItem[],
): ConversationItem[] {
  const byProviderItem = new Map<string, number>();
  for (const [index, item] of items.entries()) {
    if (
      item.kind === "message" &&
      item.event.kind === "reasoning" &&
      item.event.provider_item
    ) {
      byProviderItem.set(
        `${item.event.turn_id ?? ""}:${item.event.provider_item}`,
        index,
      );
    }
  }
  const absorbed = new Set<number>();
  const paired = new Map<number, Row>();
  for (const [index, item] of items.entries()) {
    if (item.kind !== "message" || !isNativeAssistantReply(item.event))
      continue;
    const key = item.event.provider_item
      ? `${item.event.turn_id ?? ""}:${item.event.provider_item}`
      : "";
    const exact = key ? byProviderItem.get(key) : undefined;
    if (exact !== undefined && !absorbed.has(exact)) {
      const reasoning = items[exact];
      if (reasoning.kind === "message") {
        absorbed.add(exact);
        paired.set(index, reasoning.event);
        continue;
      }
    }
    const prevIndex = index - 1;
    const prev = prevIndex >= 0 ? items[prevIndex] : undefined;
    if (
      prev?.kind === "message" &&
      prev.event.kind === "reasoning" &&
      !absorbed.has(prevIndex) &&
      prev.event.turn_id === item.event.turn_id
    ) {
      absorbed.add(prevIndex);
      paired.set(index, prev.event);
    }
  }
  if (!absorbed.size) return items;
  return items.flatMap((item, index): ConversationItem[] => {
    if (absorbed.has(index)) return [];
    const thinking = paired.get(index);
    if (!thinking || item.kind !== "message") return [item];
    return [
      {
        kind: "message",
        event: {
          ...item.event,
          thinking,
        },
      },
    ];
  });
}

export function conversationTimeline(
  events: Row[],
  controller = false,
  materials: Row[] = [],
): ConversationItem[] {
  const ordered = events
    .filter(
      (event) =>
        !controller ||
        ["user", "assistant", "reasoning", "tool"].includes(event.kind),
    )
    .sort((a, b) => a.sequence - b.sequence);
  const messages = new Map(
    projectConversationEvents(
      ordered.filter((event) => !isActivity(event)),
    ).map((event) => [event.id, event]),
  );
  const timeline: ConversationItem[] = [];
  let activity: ConversationActivity | undefined;
  const entries = (
    controller ? orderedControllerEvents(ordered, messages) : ordered
  ).sort((a, b) => a.time - b.time || a.sequence - b.sequence);
  const senders = new Map<string, string>();
  for (const event of entries) {
    if (!isActivity(event)) {
      // A streamed message can share a bubble while still separating two runs.
      activity = undefined;
      const message = messages.get(event.id);
      if (
        message &&
        ((message.kind !== "assistant" && message.kind !== "reasoning") ||
          message.content.trim()) &&
        (message.kind === "reasoning" ||
          !controller ||
          conversationMessage(message, true).text.trim())
      ) {
        timeline.push({
          kind: "message",
          event: linkDialogueReply(message, senders, controller),
        });
      }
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
  const materialFiles = new Map<string, ConversationDeliveryFile>(
    materials.map((material) => [
      material.id,
      {
        name: workflowMaterialTitle(material),
        target: {
          outputId: material.id,
          ownerId:
            material.owner_kind === "feature" ? material.owner_id : undefined,
        },
      },
    ]),
  );
  const deliveryReads = new Map<string, string[]>();
  for (const event of ordered) {
    if (event.kind === "tool") {
      const ids = extractDeliveryReadIds(event);
      if (ids?.length) {
        const callKey = extractToolCallKey(event);
        if (callKey) deliveryReads.set(callKey, ids);
        if (event.provider_item)
          deliveryReads.set(
            `${event.turn_id ?? ""}:${event.provider_item}`,
            ids,
          );
      }
    }
    if (event.kind !== "user") continue;
    const message = conversationMessage(event);
    for (const draft of message.retryDrafts || [])
      materialFiles.set(draft.id, { name: draft.name, retryDraft: draft });
    for (const [port, origin] of Object.entries(message.inputSources || {})) {
      const input = message.inputValues?.[port];
      if (!isWorkflowInputFile(port, origin, input)) continue;
      const title = workflowInputTitle(
        port,
        input?.name || materialFiles.get(origin.source_output_id)?.name,
      );
      if (title === port) continue;
      const target = workflowInputMaterialTarget(origin);
      const frozenInput = workflowFrozenInputTarget(origin.evidence_source_ref);
      for (const id of [
        origin.evidence_source_ref,
        origin.source_output_id,
        origin.binding?.material_ref,
      ]) {
        if (typeof id === "string")
          materialFiles.set(id, { name: title, target, frozenInput });
      }
    }
  }
  const addressed = new Set(
    entries.flatMap((event) => {
      const source = event.controller_message;
      return source?.execution_id && source.recipient !== "devdesk-host"
        ? [`${source.action}:${event.turn_id}:${source.execution_id}`]
        : [];
    }),
  );
  const questionTurns = new Set(
    entries
      .filter((entry) => entry.id.startsWith("interaction:"))
      .map((entry) => entry.turn_id),
  );
  const projectedTimeline = timeline.flatMap((item): ConversationItem[] => {
    if (item.kind !== "activity") return [item];
    const projected = projectConversationEvents(item.events, true);
    if (item.activityKind !== "tool") return [{ ...item, events: projected }];
    const result: ConversationItem[] = [];
    let localTools: Row[] = [];
    for (const event of projected) {
      const callKey = extractToolCallKey(event);
      const readIds =
        (callKey ? deliveryReads.get(callKey) : undefined) ??
        (event.provider_item
          ? deliveryReads.get(`${event.turn_id ?? ""}:${event.provider_item}`)
          : undefined);
      const tool = conversationTool(
        readIds ? { ...event, delivery_read_ids: readIds } : event,
        calls,
      );
      const action = controllerToolAction(tool.name);
      if (!action) {
        if (!controller) localTools.push({ ...event, toolSummary: tool });
        continue;
      }
      const payload = conversationObject(event.content);
      const acpUpdate = payload?.sessionUpdate === "tool_call_update";
      if (
        acpUpdate &&
        !["completed", "failed", "cancelled"].includes(payload.status)
      )
        continue;
      const response =
        event.provider_item?.startsWith("tool/result:") ||
        payload?.message?.role === "tool" ||
        payload?.type === "tool_result" ||
        payload?.type === "tool_execution_end" ||
        acpUpdate ||
        isDynamicToolResponse(payload);
      const delivery =
        action.label === "派发 Agent 执行"
          ? "dispatch"
          : action.label === "向 Agent 转交补充输入"
            ? "input"
            : undefined;
      const execution = tool.parameters.find(
        (param) => param.label === "execution_id",
      )?.value;
      const failed =
        tool.status === "failed" ||
        !!tool.error ||
        (response && payload?.success === false && tool.status !== "cancelled");
      if (
        delivery &&
        execution &&
        !failed &&
        addressed.has(`${delivery}:${event.turn_id}:${execution}`)
      )
        continue;
      if (action.counterparty === "用户" && questionTurns.has(event.turn_id))
        continue;
      if (localTools.length) {
        result.push({ ...item, events: localTools });
        localTools = [];
      }
      const reason = failed ? tool.error || tool.result : undefined;
      const outcome = failed
        ? "失败"
        : tool.status === "cancelled"
          ? "已取消"
          : "已返回";
      const requested =
        action.method === "workflow_outputs_read"
          ? [...new Set(tool.deliveryReadIds || [])].map(
              (id): ConversationDeliveryFile | undefined => {
                const file = materialFiles.get(id);
                if (file) return file;
                const frozenInput = workflowFrozenInputTarget(id);
                if (frozenInput)
                  return {
                    name: workflowInputTitle(frozenInput.port),
                    frozenInput,
                  };
                if (outcome !== "已返回" || !response) return undefined;
                return { name: "交付文件", target: { outputId: id } };
              },
            )
          : [];
      const knownFiles = requested.filter((file) => file !== undefined);
      const otherFiles = knownFiles.length < requested.length;
      const files = knownFiles.length
        ? knownFiles.map(({ name }) => `「${name}」`).join("、") +
          (otherFiles ? "和其他交付文件" : "")
        : "";
      result.push({
        kind: "message",
        event: {
          ...event,
          kind: "assistant",
          content: response
            ? (files && outcome === "已返回"
                ? `已返回${files}。`
                : `${files ? `查看${files}` : `「${action.label}」`}${outcome}。`) +
              (reason ? `\n\n${reason}` : "")
            : `${files ? `请求查看${files}` : action.request}。`,
          controller_message: {
            event_id: event.source_events?.at(-1)?.id || event.id,
            action: "tool",
            ...(response
              ? {
                  reply: true,
                  ...(outcome === "已返回" && knownFiles.length
                    ? { returned_files: knownFiles, other_files: otherFiles }
                    : {}),
                  ...(outcome === "已返回" &&
                  action.method === "spec_lint" &&
                  specValidationReceipt(payload)
                    ? { spec_validation: true }
                    : {}),
                  sender: {
                    kind: action.counterparty === "用户" ? "user" : "host",
                  },
                }
              : {
                  recipient: action.counterparty,
                  ...(knownFiles.length
                    ? { requested_files: knownFiles, other_files: otherFiles }
                    : {}),
                }),
          },
        },
      });
    }
    if (localTools.length) result.push({ ...item, events: localTools });
    return result;
  });
  return attachReasoningToReplies(projectedTimeline);
}

export function conversationObject(text: string): Row | undefined {
  return conversationRecord(parseConversationJson(text));
}

const jsonTypeNames: Record<string, string> = {
  object: "JSON 对象",
  string: "JSON 字符串",
  array: "JSON 数组",
  number: "数字",
  integer: "整数",
  boolean: "布尔值",
  null: "null",
};

export function deliveryRejectionReason(reason: string, turnMessages: Row[]) {
  const structuredStart = reason.indexOf("{");
  const report =
    structuredStart < 0
      ? undefined
      : conversationObject(reason.slice(structuredStart));
  if (!report || !Array.isArray(report.checks)) return reason;

  const summary = reason
    .slice(0, structuredStart)
    .trim()
    .replace(/[：:]$/, "");
  const failedChecks = report.checks
    .filter(
      (check: Row) =>
        check.status === "failed" && typeof check.name === "string",
    )
    .map((check: Row) => check.name);
  const schemaMessage = report.format_schema_error?.message;
  let schemaReason =
    typeof schemaMessage === "string"
      ? schemaMessage.trim().replace(/[：:]$/, "")
      : undefined;
  if (report.format_schema_error?.code === "schema_validation") {
    let task: Row | undefined;
    let outputs: Row | undefined;
    for (let i = turnMessages.length - 1; i >= 0 && (!task || !outputs); i--) {
      const event = turnMessages[i];
      if (!task && event.kind === "user") {
        const input = conversationObject(event.content);
        const candidate = input?.task ?? input;
        if (candidate?.output_contract?.properties?.outputs?.properties)
          task = candidate;
      }
      if (!outputs && event.kind === "assistant") {
        const reply = readConversationReply(event.content, false)?.value;
        outputs = conversationRecord(conversationRecord(reply)?.outputs);
      }
    }
    const mismatches = Object.entries(outputs || {}).flatMap(
      ([port, value]) => {
        const delivery = task?.outputs?.[port]?.definition?.id;
        if (report.delivery_ref && delivery !== report.delivery_ref) return [];
        const expected =
          task?.output_contract?.properties?.outputs?.properties?.[port]?.type;
        const actual =
          value === null
            ? "null"
            : Array.isArray(value)
              ? "array"
              : typeof value;
        if (
          typeof expected !== "string" ||
          !Object.hasOwn(jsonTypeNames, expected) ||
          !Object.hasOwn(jsonTypeNames, actual) ||
          actual === expected ||
          (expected === "integer" && Number.isInteger(value))
        )
          return [];
        return [
          `outputs.${port} 需要 ${jsonTypeNames[expected]}，实际收到 ${jsonTypeNames[actual]}`,
        ];
      },
    );
    if (mismatches.length) schemaReason = mismatches.join("，");
  }
  return (
    [
      summary,
      schemaReason,
      failedChecks.length ? `${failedChecks.join("、")}未通过` : "",
    ]
      .filter(Boolean)
      .join("。") + "。"
  );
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
  taskInstructions?: string;
  inputSources?: Record<string, Row>;
  inputValues?: Row;
  retryDrafts?: Row[];
  retryInstruction?: {
    action: string;
    originalExecutionId: string;
    failureCode: string;
    failureMessage: string;
  };
  details?: unknown;
  hasOutputs: boolean;
};

export function conversationMessage(
  event: Row,
  controller = false,
): ConversationMessage {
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
  if (
    event.kind === "user" &&
    event.deduplication_key?.startsWith("input:agent-mail:") &&
    body?.source === "agent"
  ) {
    return {
      ...identity,
      label: body.sender_agent,
      text: body.delegation?.text || body.message.text,
      hasOutputs: false,
    };
  }
  const task = body?.task?.task_instructions ? body.task : body;
  if (controller && event.kind === "user") {
    const projected = event.controller_message;
    const label = participantName(projected?.sender) ?? "来源未记录";
    const text =
      projected?.text ??
      (isControllerPrompt(event)
        ? textParts(
            ...(Array.isArray(body?.user_messages) ? body.user_messages : []),
          )
        : body
          ? textParts(body.text, body.content, body.message)
          : event.content);
    return { ...identity, label, text, hasOutputs: false };
  }
  if (event.kind === "user" && task?.task_instructions) {
    const prompt = textParts(
      task.user_request?.initial_requirement,
      task.supplemental_input,
    );
    const context = task.runtime_context;
    const executionId = task.source?.execution_id;
    const recordedRetry =
      executionId && Array.isArray(context?.repair_history)
        ? context.repair_history
            .map((item: Row) => item?.record)
            .find(
              (record: Row | undefined) =>
                record?.execution_id === executionId &&
                record?.original_execution_id &&
                record.original_execution_id !== executionId &&
                typeof record.action === "string",
            )
        : undefined;
    const retry =
      conversationRecord(context?.retry_instruction) || recordedRetry;
    const retryAction = textParts(retry?.action);
    return {
      ...identity,
      label: prompt ? "用户" : "任务请求",
      text: prompt || textParts(task.task_instructions),
      taskInstructions: prompt ? textParts(task.task_instructions) : undefined,
      inputSources: task.input_sources,
      inputValues: conversationRecord(task.inputs),
      retryDrafts: Array.isArray(context?.retry_drafts)
        ? context.retry_drafts
        : undefined,
      retryInstruction: retryAction
        ? {
            action: retryAction,
            originalExecutionId: textParts(retry.original_execution_id),
            failureCode: textParts(retry.source_failure?.code),
            failureMessage: textParts(retry.source_failure?.message),
          }
        : undefined,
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
      details: controller ? undefined : prose ? body.questions : details,
      hasOutputs: reply?.hasOutputs || outputs !== undefined,
    };
  }
  if (event.kind === "assistant" && Array.isArray(reply?.value)) {
    return {
      ...identity,
      label: "Agent",
      text: "",
      details: controller ? undefined : reply.value,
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
    messages.unshift({
      id: "input",
      kind: "user",
      turn_id: turn,
      content: detail.turn_input,
    });
  }
  if (!messages.length && !snapshot && content) {
    messages.push({ id: "text", kind: "snapshot", content });
  }
  const agent = detail.entry?.role_name || detail.entry?.agent_name || "Agent";
  return messages.map((event) => {
    const sender =
      event.controller_message?.sender ??
      event.dialogue_sender ??
      (event.kind === "user" && event.turn_id === turn
        ? detail.dialogue_sender
        : undefined);
    const message = conversationMessage(event);
    const label =
      (sender?.kind === "agent" ? sender.role_name : undefined) ||
      participantName(sender) ||
      (event.kind === "assistant" ? agent : message.label);
    return { ...message, label };
  });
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
