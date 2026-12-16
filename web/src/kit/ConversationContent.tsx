import { Fragment, useEffect, useRef, type ReactNode } from "react";
import { displayText } from "../sdk/display-text";
import type { Row } from "../sdk/rpc-types";
import { MarkdownPreview } from "./configuration-ui";
import {
  conversationMessage,
  conversationObject,
  conversationParticipantLabel,
  deliveryRejectionReason,
  type ConversationDeliveryFile,
} from "./conversation-events";
import {
  conversationToolTitle,
  type ConversationTool,
} from "./conversation-tools";
import {
  FrozenInputLink,
  LazyDetails,
  RawJsonLink,
  ReadableValue,
  ReadingLink,
  RetryDraftLink,
  SpecValidationLink,
  WorkflowMaterialLink,
} from "./reading";
import {
  isWorkflowInputFile,
  materialTitle,
  workflowFrozenInputTarget,
  workflowInputMaterialTarget,
  workflowInputTitle,
  type WorkflowMaterialTarget,
} from "./workflow-material";

const kindNames: Record<string, string> = {
  tool: "工具调用 / 响应",
  status: "状态提示",
  approval: "审批",
  question: "待澄清问题",
  reasoning: "思考过程",
};

function isStreamingReasoning(event: Row, activeTurnId?: string) {
  if (!activeTurnId || event.turn_id !== activeTurnId) return false;
  const latest = event.source_events?.at(-1) ?? event;
  return latest.mode === "delta";
}

const AUTO_SCROLL_THRESHOLD_PX = 24;

function isNearBottom(element: HTMLElement) {
  return (
    element.scrollHeight - element.scrollTop - element.clientHeight <=
    AUTO_SCROLL_THRESHOLD_PX
  );
}

function ThinkingBlock({
  thinking,
  inline,
  streaming,
  rawEvent,
}: {
  thinking: Row;
  inline: boolean;
  streaming: boolean;
  rawEvent?: ReactNode;
}) {
  const detailsRef = useRef<HTMLDetailsElement | null>(null);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const stickToBottom = useRef(true);
  const content =
    typeof thinking.content === "string" ? thinking.content.trim() : "";
  useEffect(() => {
    if (!detailsRef.current?.open || !stickToBottom.current || !bodyRef.current)
      return;
    bodyRef.current.scrollTop = bodyRef.current.scrollHeight;
  }, [content]);
  if (!content) return null;
  const chars = content.length;
  const summary = streaming
    ? `思考过程 · 正在思考（已生成 ${chars} 字）`
    : `思考过程（${chars} 字）`;
  return (
    <details
      ref={detailsRef}
      className={`conversation-thinking${inline ? " conversation-thinking-inline" : ""}`}
      aria-label="思考过程"
      onToggle={(event) => {
        if (!event.currentTarget.open || !stickToBottom.current) return;
        window.requestAnimationFrame(() => {
          if (bodyRef.current && stickToBottom.current) {
            bodyRef.current.scrollTop = bodyRef.current.scrollHeight;
          }
        });
      }}
    >
      <summary>
        <span>{displayText(summary)}</span>
        {rawEvent && (
          <span className="conversation-thinking-raw">{rawEvent}</span>
        )}
      </summary>
      <div
        ref={bodyRef}
        className="conversation-thinking-text"
        onScroll={(event) => {
          stickToBottom.current = isNearBottom(event.currentTarget);
        }}
      >
        {displayText(content)}
      </div>
    </details>
  );
}

export function ConversationMessageHeading({
  label,
  timestamp,
}: {
  label: string;
  timestamp?: number;
}) {
  const time = timestamp ? new Date(timestamp) : undefined;
  return (
    <div className="conversation-message-heading">
      <strong>{displayText(label)}</strong>
      {time && (
        <time dateTime={time.toISOString()}>
          {time.toLocaleString("zh-CN", { hour12: false })}
        </time>
      )}
    </div>
  );
}

const activityStates: Record<string, string> = {
  queued: "待执行",
  pending: "待处理",
  in_progress: "进行中",
  inProgress: "进行中",
  running: "进行中",
  completed: "已完成",
  acp_end_turn: "本轮已完成",
  failed: "失败",
  cancelled: "已取消",
};

function ToolContent({
  summary,
  rawEvent,
  compact,
}: {
  summary: ConversationTool;
  rawEvent: ReactNode;
  compact: boolean;
}) {
  const { name, parameters, status, result, error, exitCode } = summary;
  const hasDetails =
    parameters.length > 0 || result || error || exitCode !== undefined;
  return (
    <div className="markdown-preview" aria-label="工具类型">
      <h4>
        <span aria-label="工具名称">{displayText(name || "工具事件")}</span>
        {status && (
          <small className="conversation-activity-status">
            {" "}
            ·{" "}
            {displayText(
              Object.hasOwn(activityStates, status)
                ? activityStates[status]
                : status,
            )}
          </small>
        )}
        <span className="markdown-trailing">{rawEvent}</span>
      </h4>
      {compact ? (
        error && <p>{displayText(error)}</p>
      ) : hasDetails ? (
        <dl className="conversation-tool-summary" aria-label="工具摘要">
          {parameters.map(({ label, value }) => (
            <div key={label}>
              <dt>{displayText(label)}</dt>
              <dd>
                <code>{displayText(value)}</code>
              </dd>
            </div>
          ))}
          {exitCode !== undefined && (
            <div>
              <dt>退出码</dt>
              <dd>{exitCode}</dd>
            </div>
          )}
          {error && (
            <div>
              <dt>错误</dt>
              <dd>
                <code>{displayText(error)}</code>
              </dd>
            </div>
          )}
          {result && result !== error && (
            <div>
              <dt>结果</dt>
              <dd>
                <code>{displayText(result)}</code>
              </dd>
            </div>
          )}
        </dl>
      ) : (
        <p className="muted">未记录调用参数或响应内容。</p>
      )}
    </div>
  );
}

export function ConversationTurnActivity({
  kind,
  turnId,
  events,
  projectId,
  sessionId,
  controller = false,
  controllerReplyName,
}: {
  kind: "tool" | "status";
  turnId?: string;
  events: Row[];
  projectId?: string;
  sessionId: string;
  controller?: boolean;
  controllerReplyName?: string;
}) {
  const actions =
    kind === "tool"
      ? [
          ...new Set(
            events.map((event) => conversationToolTitle(event.toolSummary)),
          ),
        ]
      : [];
  const summary =
    kind === "tool"
      ? actions.slice(0, 3).join("、") + (actions.length > 3 ? "等" : "")
      : `${kindNames[kind]} · ${events.length} 条`;
  return (
    <LazyDetails summary={summary} className="conversation-turn-activity">
      <div className="conversation-turn-events">
        {events.map((event) => (
          <ConversationContent
            key={event.id}
            event={event}
            projectId={projectId}
            sessionId={sessionId}
            controller={controller}
            controllerReplyName={controllerReplyName}
          />
        ))}
        {turnId && (
          <RawJsonLink
            source="event"
            title="查看本轮原始记录"
            params={{
              project_id: projectId,
              id: sessionId,
              diagnostic_turn_id: turnId,
            }}
          />
        )}
      </div>
    </LazyDetails>
  );
}

const agentTurnResults: Readonly<Record<string, string>> = {
  completed: "Agent 轮次已结束",
  failed: "Agent 轮次失败",
  cancelled: "Agent 轮次已取消",
  needs_reconciliation: "Agent 轮次中断",
};

const stepDeliveryResults: Readonly<Record<string, string>> = {
  completed: "步骤交付已接纳",
  awaiting_acceptance: "步骤交付待接纳",
  waiting_confirmation: "步骤交付待人工确认",
  waiting_input: "步骤等待补充输入",
  cancelled: "步骤执行已取消",
  needs_reconciliation: "步骤执行中断",
};

export function ConversationTurnResult({
  turn,
  receipt,
  messages,
  projectId,
}: {
  turn: Row;
  receipt?: Row;
  messages: Row[];
  projectId: string;
}) {
  const native = agentTurnResults[turn.status];
  if (!native) return null;
  const rejected =
    receipt?.status === "failed" &&
    turn.status === "completed" &&
    ([
      "output_invalid",
      "domain_evidence_rejected",
      "schema_validation",
    ].includes(receipt.failure_code) ||
      (receipt.failure_code === "blocked" &&
        receipt.failure_effect === "applied"));
  const stepResult = rejected
    ? "步骤交付被拒绝"
    : receipt?.status === "failed"
      ? "步骤执行失败"
      : (stepDeliveryResults[receipt?.status] ?? "步骤交付结果待 Host 确认");
  const failureReason =
    receipt?.status === "failed" && receipt.reason
      ? deliveryRejectionReason(receipt.reason, messages)
      : undefined;
  return (
    <section className="conversation-turn-result" aria-label="本轮执行结果">
      <p>{native}</p>
      <p>
        <strong>{stepResult}</strong>
      </p>
      {failureReason && <p>Host 原因 · {displayText(failureReason)}</p>}
      {receipt?.event_id && (
        <RawJsonLink
          source="workflow-event"
          title="Host 原始交付回执"
          params={{
            project_id: projectId,
            target: receipt.instance_id,
            event_id: receipt.event_id,
          }}
        />
      )}
    </section>
  );
}

export function ConversationContent({
  event,
  projectId,
  sessionId,
  ownerId = "",
  featureId,
  inputMaterials = {},
  outputs = [],
  controller = false,
  controllerReplyName,
  activeTurnId,
}: {
  event: Row;
  projectId?: string;
  sessionId: string;
  ownerId?: string;
  featureId?: string;
  inputMaterials?: Record<string, Row>;
  outputs?: Row[];
  controller?: boolean;
  controllerReplyName?: string;
  activeTurnId?: string;
}) {
  const tool = event.kind === "tool";
  const status = event.kind === "status";
  const reasoning = event.kind === "reasoning";
  const activity = tool || status;
  const value = status ? conversationObject(event.content) : undefined;
  const message =
    tool || reasoning ? undefined : conversationMessage(event, controller);
  const statusDetail =
    typeof value?.writer_revoked === "boolean"
      ? value.writer_revoked
        ? "执行环境已停止写入"
        : "执行环境的写入状态待确认"
      : [
          value?.summary,
          value?.message,
          value?.reason,
          value?.status,
          value ? undefined : event.content,
        ].find(
          (text): text is string => typeof text === "string" && !!text.trim(),
        );
  const text = status
    ? statusDetail === "completed" || statusDetail === "acp_end_turn"
      ? "Agent 轮次已结束"
      : (statusDetail && Object.hasOwn(activityStates, statusDetail)
          ? activityStates[statusDetail]
          : statusDetail) || "详情见原始记录"
    : message?.text;
  const isDialogue =
    event.kind === "user" || event.kind === "assistant" || reasoning;
  const source = event.controller_message;
  const agent = controllerReplyName || (controller ? "团队主管" : "Agent");
  const counterparty = tool ? event.toolSummary?.counterparty : undefined;
  const incoming = event.kind === "user" || Boolean(source?.reply);
  const title =
    conversationParticipantLabel(event, agent, message?.label, controller) ??
    (counterparty
      ? event.toolSummary?.response
        ? `${counterparty} → ${agent}`
        : `${agent} → ${counterparty}`
      : message?.label || kindNames[event.kind] || event.kind);
  const rawEvent = source?.record_id ? (
    <RawJsonLink
      source="record"
      title={
        source.action === "input"
          ? "原始输入回执"
          : source.reply
            ? "原始执行回执"
            : "原始派发回执"
      }
      params={{
        project_id: projectId,
        owner_id: source.owner_id || ownerId,
        record_id: source.record_id,
      }}
    />
  ) : (
    (isDialogue || activity) && (
      <RawJsonLink
        source="event"
        title="原始事件"
        params={{
          project_id: projectId,
          id: source?.session_id || sessionId,
          ...(source?.event_id
            ? { event_id: source.event_id }
            : source?.turn_id
              ? { diagnostic_turn_id: source.turn_id }
              : { event_id: event.source_events?.at(-1)?.id || event.id }),
        }}
      />
    )
  );
  const frozenInputs = Object.entries(message?.inputSources || {}).filter(
    ([port, origin]) =>
      isWorkflowInputFile(port, origin, message?.inputValues?.[port]),
  );
  const retryInstruction = message?.retryInstruction;
  const retryDrafts = message?.retryDrafts || [];
  const returnedFiles: ConversationDeliveryFile[] =
    source?.returned_files || [];
  const requestedFiles: ConversationDeliveryFile[] =
    source?.requested_files || [];
  const linkedFiles = returnedFiles.length ? returnedFiles : requestedFiles;
  const linkedFilesPrefix = returnedFiles.length ? "已返回" : "请求查看";
  const materialLocation = (target: WorkflowMaterialTarget) => {
    const owner = target.projectMaterial
      ? projectId
      : target.ownerId ||
        inputMaterials[target.outputId]?.owner_id ||
        featureId ||
        ownerId ||
        projectId;
    return projectId && owner
      ? {
          projectId,
          ownerId: owner,
          target: { feature_id: owner, output_id: target.outputId },
        }
      : undefined;
  };
  const bubbleKind = incoming
    ? "user"
    : reasoning
      ? "assistant reasoning"
      : event.kind;
  return (
    <article
      className={`conversation-message ${bubbleKind}${isDialogue ? " conversation-bubble" : ""}`}
      aria-label={displayText(title)}
    >
      <ConversationMessageHeading label={title} timestamp={event.time} />
      <div
        className="conversation-message-content"
        role="group"
        aria-label="消息内容"
      >
        {tool ? (
          <ToolContent
            summary={event.toolSummary}
            rawEvent={rawEvent}
            compact={controller || !!counterparty}
          />
        ) : reasoning ? (
          <ThinkingBlock
            key={`live:${event.id}`}
            thinking={event}
            inline={false}
            streaming={isStreamingReasoning(event, activeTurnId)}
            rawEvent={rawEvent}
          />
        ) : (
          <>
            {event.thinking && (
              <ThinkingBlock
                key={`folded:${event.thinking.id}:${event.id}`}
                thinking={event.thinking}
                inline
                streaming={false}
              />
            )}
            {source?.spec_validation ? (
              <div className="markdown-preview" aria-label="内容预览">
                <p>
                  「
                  <SpecValidationLink
                    params={{
                      project_id: projectId,
                      id: source.session_id || sessionId,
                      event_id: source.event_id,
                    }}
                  />
                  」已返回。
                  <span className="markdown-trailing">{rawEvent}</span>
                </p>
              </div>
            ) : linkedFiles.length > 0 && projectId ? (
              <div className="markdown-preview" aria-label="内容预览">
                <p>
                  {linkedFilesPrefix}
                  {linkedFiles.map(
                    ({ name, target, frozenInput, retryDraft }, index) => {
                      const location = target && materialLocation(target);
                      return (
                        <Fragment key={index}>
                          {index > 0 && "、"}「
                          {retryDraft && ownerId ? (
                            <RetryDraftLink
                              draft={retryDraft}
                              projectId={projectId}
                              ownerId={ownerId}
                              inline
                            />
                          ) : location ? (
                            <ReadingLink detail="documents" {...location}>
                              {name}
                            </ReadingLink>
                          ) : frozenInput && ownerId ? (
                            <FrozenInputLink
                              inline
                              name={name}
                              port={frozenInput.port}
                              target={{
                                project_id: projectId,
                                owner_id: ownerId,
                                execution_id: frozenInput.executionId,
                              }}
                            />
                          ) : (
                            displayText(name)
                          )}
                          」
                        </Fragment>
                      );
                    },
                  )}
                  {source.other_files && "和其他交付文件"}。
                  <span className="markdown-trailing">{rawEvent}</span>
                </p>
              </div>
            ) : text ? (
              <MarkdownPreview text={text} trailing={rawEvent} />
            ) : (
              rawEvent
            )}
            {!status && message?.details !== undefined && (
              <ReadableValue value={message.details} />
            )}
            {retryInstruction && (
              <aside
                className="experience-material-links"
                aria-label="重试要求"
              >
                <strong>重试要求</strong>
                <MarkdownPreview text={retryInstruction.action} />
                {retryInstruction.failureCode && (
                  <p>
                    上次失败 · <code>{retryInstruction.failureCode}</code>
                    {retryInstruction.failureMessage &&
                      ` · ${retryInstruction.failureMessage}`}
                  </p>
                )}
                {retryInstruction.originalExecutionId && (
                  <p>
                    原执行 · <code>{retryInstruction.originalExecutionId}</code>
                    {projectId && (featureId || ownerId) && (
                      <>
                        {" · "}
                        <ReadingLink
                          detail="records"
                          projectId={projectId}
                          ownerId={featureId || ownerId}
                          target={{
                            feature_id: featureId || ownerId,
                            execution_id: retryInstruction.originalExecutionId,
                          }}
                        >
                          查看上次执行记录
                        </ReadingLink>
                      </>
                    )}
                  </p>
                )}
              </aside>
            )}
            {message?.taskInstructions && (
              <LazyDetails summary="发给 Agent 的任务指令">
                <MarkdownPreview text={message.taskInstructions} />
              </LazyDetails>
            )}
            {(frozenInputs.length > 0 ||
              (retryDrafts.length > 0 && projectId && ownerId)) && (
              <nav className="experience-material-links" aria-label="输入材料">
                <ul>
                  {projectId &&
                    ownerId &&
                    retryDrafts.map((draft) => (
                      <li key={draft.id}>
                        <RetryDraftLink
                          draft={draft}
                          projectId={projectId}
                          ownerId={ownerId}
                        />
                      </li>
                    ))}
                  {frozenInputs.map(([port, source]) => {
                    const target = workflowInputMaterialTarget(source);
                    const value = message?.inputValues?.[port];
                    const name = workflowInputTitle(
                      port,
                      (target && inputMaterials[target.outputId]?.name) ||
                        value?.name,
                    );
                    const location = target && materialLocation(target);
                    if (location)
                      return (
                        <li key={port}>
                          <WorkflowMaterialLink
                            direction="input"
                            name={name}
                            {...location}
                          />
                        </li>
                      );
                    const frozenInput = workflowFrozenInputTarget(
                      source?.evidence_source_ref,
                    );
                    if (frozenInput && projectId && ownerId)
                      return (
                        <li key={port}>
                          <FrozenInputLink
                            name={name}
                            port={frozenInput.port}
                            target={{
                              project_id: projectId,
                              owner_id: ownerId,
                              execution_id: frozenInput.executionId,
                            }}
                          />
                        </li>
                      );
                    if (value === undefined) return null;
                    return (
                      <li key={port}>
                        <LazyDetails summary={`输入：${name}`}>
                          <ReadableValue value={value} />
                        </LazyDetails>
                      </li>
                    );
                  })}
                </ul>
              </nav>
            )}
            {projectId && outputs.length > 0 && (
              <nav className="experience-material-links" aria-label="输出材料">
                <strong>输出材料</strong>
                <ul>
                  {outputs.map((output) => (
                    <li key={output.id}>
                      <WorkflowMaterialLink
                        direction="output"
                        name={materialTitle(
                          output.name || output.delivery_name,
                          output.step_name,
                          output.port,
                        )}
                        projectId={projectId}
                        ownerId={ownerId}
                        target={{
                          feature_id: featureId || ownerId,
                          output_id: output.id,
                        }}
                      />
                    </li>
                  ))}
                </ul>
              </nav>
            )}
          </>
        )}
        {activity && event.source_events?.length > 1 && (
          <nav className="reading-links" aria-label="前序事件">
            {event.source_events
              .slice(0, -1)
              .map((source: Row, index: number) => (
                <RawJsonLink
                  key={source.id}
                  source="event"
                  title={`前序记录 ${index + 1}`}
                  params={{
                    project_id: projectId,
                    id: sessionId,
                    event_id: source.id,
                  }}
                />
              ))}
          </nav>
        )}
      </div>
    </article>
  );
}
