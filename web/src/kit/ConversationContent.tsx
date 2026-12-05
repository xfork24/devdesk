import type { ReactNode } from "react";
import { displayText } from "../sdk/display-text";
import type { Row } from "../sdk/rpc-types";
import { MarkdownPreview } from "./configuration-ui";
import { conversationMessage, conversationObject } from "./conversation-events";
import type { ConversationTool } from "./conversation-tools";
import {
  LazyDetails,
  RawJsonLink,
  ReadableValue,
  WorkflowMaterialLink,
} from "./reading";
import { materialTitle } from "./workflow-material";

const kindNames: Record<string, string> = {
  tool: "工具调用 / 响应",
  status: "状态提示",
  approval: "审批",
  question: "待澄清问题",
};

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
}: {
  summary: ConversationTool;
  rawEvent: ReactNode;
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
      {hasDetails ? (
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
}: {
  kind: "tool" | "status";
  turnId?: string;
  events: Row[];
  projectId?: string;
  sessionId: string;
}) {
  const summary = `${kindNames[kind]} · ${events.length} 条`;
  return (
    <LazyDetails summary={summary} className="conversation-turn-activity">
      <div className="conversation-turn-events">
        {events.map((event) => (
          <ConversationContent
            key={event.id}
            event={event}
            projectId={projectId}
            sessionId={sessionId}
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

export function ConversationContent({
  event,
  projectId,
  sessionId,
  ownerId = "",
  featureId,
  inputMaterialNames = {},
  outputs = [],
}: {
  event: Row;
  projectId?: string;
  sessionId: string;
  ownerId?: string;
  featureId?: string;
  inputMaterialNames?: Record<string, string>;
  outputs?: Row[];
}) {
  const tool = event.kind === "tool";
  const status = event.kind === "status";
  const activity = tool || status;
  const value = status ? conversationObject(event.content) : undefined;
  const message = tool ? undefined : conversationMessage(event);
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
    ? (statusDetail && Object.hasOwn(activityStates, statusDetail)
        ? activityStates[statusDetail]
        : statusDetail) || "详情见原始记录"
    : message?.text;
  const isDialogue = event.kind === "user" || event.kind === "assistant";
  const title = isDialogue
    ? message?.label || event.kind
    : kindNames[event.kind] || event.kind;
  const rawEvent = (isDialogue || activity) && (
    <RawJsonLink
      source="event"
      title="原始事件"
      params={{
        project_id: projectId,
        id: sessionId,
        ...(event.kind === "assistant"
          ? { diagnostic_turn_id: event.turn_id }
          : { event_id: event.source_events?.at(-1)?.id || event.id }),
      }}
    />
  );
  const inputLinks = new Map<string, { name: string; owner: string }>();
  for (const source of Object.values(message?.inputSources || {})) {
    const id = source?.source_output_id || source?.binding?.material_ref;
    if (id)
      inputLinks.set(id, {
        name: inputMaterialNames[id] || "材料",
        owner: source.source_output_id
          ? featureId || ownerId || projectId || ""
          : projectId || "",
      });
  }
  return (
    <article
      className={`conversation-message ${event.kind}${isDialogue ? " conversation-bubble" : ""}`}
      aria-label={displayText(title)}
    >
      <ConversationMessageHeading label={title} timestamp={event.time} />
      <div
        className="conversation-message-content"
        role="group"
        aria-label="消息内容"
      >
        {tool ? (
          <ToolContent summary={event.toolSummary} rawEvent={rawEvent} />
        ) : (
          <>
            {text ? (
              <MarkdownPreview text={text} trailing={rawEvent} />
            ) : (
              rawEvent
            )}
            {!status && message?.details !== undefined && (
              <ReadableValue value={message.details} />
            )}
            {projectId && inputLinks.size > 0 && (
              <nav className="experience-material-links" aria-label="输入材料">
                <ul>
                  {[...inputLinks].map(([id, { name, owner }]) => (
                    <li key={id}>
                      <WorkflowMaterialLink
                        direction="input"
                        name={name}
                        projectId={projectId}
                        ownerId={owner}
                        target={{ feature_id: owner, output_id: id }}
                      />
                    </li>
                  ))}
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
