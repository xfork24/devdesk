import {
  WorkflowReaderContext,
  discussionTarget,
  type WorkflowLocation,
} from "./workflow-reader-context";
import { displayText } from "../sdk/display-text";
import {
  executionUrl,
  navigateReading,
  useReading,
  fieldName,
} from "./reading-state";
import { useContext, useState } from "react";
import { DomainProvider, type DomainContext } from "../sdk/context";
import { MarkdownPreview } from "./configuration-ui";
import { configurationHref } from "./configuration-links";
import { specValidationReceipt } from "./conversation-tools";
import { SpecLintResult } from "./SpecLint";
import {
  executionReceiptFacts,
  workflowReceiptSummary,
} from "./workflow-material";
import { type Request, type Row } from "../sdk/rpc-types";

function workbenchHref(url: string, domain?: DomainContext) {
  if (!domain?.isolated) return url;
  const query = new URLSearchParams(url);
  query.set("view", domain.contribution);
  return `/?${query}`;
}

function EvidenceLink({
  projectId,
  target,
  children,
}: {
  projectId: string;
  target: WorkflowLocation;
  children: React.ReactNode;
}) {
  const open = useContext(WorkflowReaderContext);
  const { kind, ...params } = target;
  const domain = useContext(DomainProvider);
  const standalone = useReadUrl(kind, { project_id: projectId, ...params });
  let href = standalone;
  if (
    kind === "round" &&
    domain?.route.params.root &&
    domain.canRequest?.("query.workflow_release")
  ) {
    const route = domain.route.params;
    const query = new URLSearchParams({
      project_id: projectId,
      root: route.root,
    });
    for (const key of [
      "offset",
      "detail",
      "evidence_owner",
      "evidence_page",
      "output_id",
      "instance_id",
      "execution_id",
      "controller_page",
    ])
      if (route[key]) query.set(key, route[key]);
    for (const [key, value] of Object.entries(discussionTarget(route, target)))
      if (value) query.set(key, value);
    href = workbenchHref("?" + query, domain);
  }
  return (
    <a
      href={href}
      onClick={(event) => {
        if (
          !open ||
          event.metaKey ||
          event.ctrlKey ||
          event.shiftKey ||
          event.altKey ||
          event.button !== 0
        )
          return;
        event.preventDefault();
        open(target);
      }}
    >
      {children}
    </a>
  );
}

export function ReadingLink({
  detail,
  projectId,
  ownerId,
  target,
  children,
}: {
  detail: string;
  projectId: string;
  ownerId: string;
  target?: Row;
  children: React.ReactNode;
}) {
  const domain = useContext(DomainProvider);
  const reader = useContext(WorkflowReaderContext);
  if (reader && target) {
    const kind =
      detail === "documents" && target.output_id
        ? "delivery"
        : detail === "context" && target.turn_id
          ? "task-view"
          : detail === "records" && target.execution_id
            ? "step"
            : undefined;
    if (kind)
      return (
        <EvidenceLink
          projectId={projectId}
          target={{
            kind,
            owner_id: ownerId,
            output_id: target.output_id,
            execution_id: target.execution_id,
            instance_id: target.instance_id,
            session_id: target.session_id,
            turn_id: target.turn_id,
            session_missing: target.session_missing,
          }}
        >
          {children}
        </EvidenceLink>
      );
  }
  const url = workbenchHref(
    executionUrl(detail, projectId, ownerId, target),
    domain,
  );
  return (
    <a
      href={url}
      onClick={(e) => {
        if (!e.metaKey && !e.ctrlKey && !e.shiftKey && e.button === 0) {
          e.preventDefault();
          navigateReading(url);
        }
      }}
    >
      {displayText(children)}
    </a>
  );
}

export function WorkflowMaterialLink({
  direction,
  name,
  onOpen,
  ...location
}: {
  direction: "input" | "output";
  onOpen?: (ownerId: string, outputId: string, title: string) => void;
  name: string;
  projectId: string;
  ownerId: string;
  target: Row;
}) {
  const label = `${direction === "input" ? "输入" : "输出"}：${name}`;
  const href = useReadUrl("delivery", {
    project_id: location.projectId,
    owner_id: location.ownerId,
    output_id: location.target.output_id,
  });
  if (onOpen)
    return (
      <a
        href={href}
        onClick={(event) => {
          if (
            event.metaKey ||
            event.ctrlKey ||
            event.shiftKey ||
            event.button !== 0
          )
            return;
          event.preventDefault();
          onOpen(location.ownerId, location.target.output_id, label);
        }}
      >
        {displayText(label)}
      </a>
    );
  return (
    <ReadingLink detail="documents" {...location}>
      {label}
    </ReadingLink>
  );
}

export function ReadState({
  loading,
  error,
  retry,
}: {
  loading: boolean;
  error?: string;
  retry: () => void;
}) {
  return loading ? (
    <p role="status">正在读取…</p>
  ) : error ? (
    <div role="alert">
      <p className="error">{displayText(error)}</p>
      <button onClick={retry}>重试读取</button>
    </div>
  ) : null;
}
const rawMethods: Record<string, string> = {
  context: "query.workflow_contexts",
  material: "query.workflow_materials",
  task: "query.execution_task",
  event: "query.session",
  execution: "query.workflow_executions",
  "execution-conversation": "query.workflow_executions",
  input: "query.workflow_executions",
  record: "query.workflow_record",
  "spec-validation": "query.session",
  "workflow-event": "query.history",
  "retry-draft": "query.workflow_record",
};
function useReadUrl(source: keyof typeof rawMethods, params: Row) {
  const domain = useContext(DomainProvider);
  const p = new URLSearchParams({ read: source });
  const view = new URLSearchParams(location.search).get("view");
  if (view) p.set("view", view);
  for (const [key, value] of Object.entries(params))
    if (value != null && value !== "") p.set(key, String(value));
  return workbenchHref(`?${p}`, domain);
}

export function FrozenInputLink({
  name,
  port,
  target,
  inline = false,
}: {
  name: string;
  port: string;
  target: Row;
  inline?: boolean;
}) {
  const href = useReadUrl("input", {
    ...target,
    input_port: port,
    input_name: name,
  });
  return <a href={href}>{displayText(inline ? name : `输入：${name}`)}</a>;
}

export function RawJsonLink({
  source,
  params,
  title = "查看原始 JSON",
  inline = false,
}: {
  source: keyof typeof rawMethods;
  params: Row;
  title?: string;
  inline?: boolean;
}) {
  const href = useReadUrl(source, params);
  return (
    <a
      className={inline ? undefined : "raw-json-link"}
      href={href}
      target="_blank"
      rel="noopener noreferrer"
    >
      {displayText(title)}
      {inline ? null : " ↗"}
    </a>
  );
}

export function ExecutionConversationLink({
  projectId,
  ownerId,
  instanceId,
  executionId,
  className,
  children = "查看此轮会话",
}: {
  projectId: string;
  ownerId: string;
  instanceId: string;
  executionId: string;
  className?: string;
  children?: React.ReactNode;
}) {
  const href = useReadUrl("execution-conversation", {
    project_id: projectId,
    owner_id: ownerId,
    instance_id: instanceId,
    execution_id: executionId,
  });
  return (
    <a
      className={className}
      href={href}
      target="_blank"
      rel="noopener noreferrer"
    >
      {children}
    </a>
  );
}

export function SpecValidationLink({ params }: { params: Row }) {
  const href = useReadUrl("spec-validation", params);
  return <a href={href}>校验规范</a>;
}

export function RetryDraftLink({
  draft,
  projectId,
  ownerId,
  inline = false,
}: {
  draft: Row;
  projectId: string;
  ownerId: string;
  inline?: boolean;
}) {
  const href = useReadUrl("retry-draft", {
    project_id: projectId,
    owner_id: ownerId,
    record_id: draft.id,
  });
  return (
    <a href={href}>
      {displayText(inline ? draft.name : `输入：${draft.name}`)}
    </a>
  );
}

export function RawJsonReader({ request }: { request: Request }) {
  const domain = useContext(DomainProvider);
  const p = new URLSearchParams(
    domain?.isolated
      ? { ...domain.route.params, project_id: domain.project.id }
      : location.search,
  );
  const source = p.get("read") || "";
  p.delete("read");
  p.delete("view");
  p.delete("domain");
  if (!p.get("project_id")) p.delete("project_id");
  const { input_port, input_name, ...params } = Object.fromEntries(p);
  const state = useReading(
    request,
    rawMethods[source] || "",
    source === "workflow-event"
      ? { ...params, event_id: Number(params.event_id) }
      : params,
    Boolean(rawMethods[source]),
  );
  const [copied, setCopied] = useState("");
  if (source === "execution-conversation") {
    return (
      <main className="raw-reader reading-body">
        <ReadState {...state} />
        {state.value?.record && (
          <ExecutionConversation value={state.value} params={params} />
        )}
      </main>
    );
  }
  if (source === "retry-draft") {
    const draft = state.value?.record;
    const data =
      draft?.type === "workflow_retry_draft" ? draft.data : undefined;
    return (
      <main className="raw-reader reading-body">
        <header>
          <h1>{displayText(data ? draft.name : "上一轮草稿")}</h1>
          {data && (
            <>
              <p>{displayText(data.filename)} · 只读 · 未审批草稿</p>
              <p>
                材料 ID <code title={draft.id}>{draft.id}</code>
              </p>
              <ReadingLink
                detail="records"
                projectId={params.project_id}
                ownerId={params.owner_id}
                target={{
                  instance_id: data.instance_id,
                  execution_id: data.previous_execution_id,
                }}
              >
                查看上一轮执行记录
              </ReadingLink>
              {data.source_lint_call_id && (
                <RawJsonLink
                  title="原始校验回执"
                  source="record"
                  params={{
                    project_id: params.project_id,
                    owner_id: params.owner_id,
                    record_id: data.source_lint_call_id,
                  }}
                />
              )}
            </>
          )}
        </header>
        <ReadState {...state} />
        {data ? (
          <ReadableValue value={data.value} />
        ) : (
          state.value && <p>此记录没有可读取的重试草稿。</p>
        )}
      </main>
    );
  }
  if (source === "spec-validation") {
    const receipt = specValidationReceipt(state.value?.event?.content);
    const specRefs = new Set<string>(
      (
        receipt?.spec_refs ??
        receipt?.checks.map((check: Row) => check.spec_ref) ??
        []
      ).filter((ref: unknown) => typeof ref === "string" && ref),
    );
    return (
      <main className="raw-reader reading-body">
        <header>
          <h1>校验规范回执</h1>
          <RawJsonLink title="原始事件" source="event" params={params} />
        </header>
        <ReadState {...state} />
        {receipt ? (
          <>
            {specRefs.size > 0 && (
              <ul aria-label="本次使用的规范">
                {[...specRefs].map((id) => (
                  <li key={id}>
                    <a
                      href={configurationHref(
                        { type: "spec", id },
                        params.project_id,
                      )}
                    >
                      {displayText(id)}
                    </a>
                  </li>
                ))}
              </ul>
            )}
            <SpecLintResult result={receipt} />
          </>
        ) : (
          state.value && <p>这条事件没有记录可显示的校验结果。</p>
        )}
      </main>
    );
  }
  if (source === "input") {
    const inputs = state.value?.execution?.inputs;
    const found = input_port && inputs && Object.hasOwn(inputs, input_port);
    return (
      <main className="raw-reader reading-body">
        <header>
          <h1>{displayText(input_name || input_port || "冻结输入")}</h1>
          <p>冻结输入 · 执行 {displayText(params.execution_id)}</p>
        </header>
        <ReadState {...state} />
        {found ? (
          <ReadableValue value={inputs[input_port]} />
        ) : (
          state.value && <p>此执行没有记录该项输入。</p>
        )}
      </main>
    );
  }
  const raw =
    state.value === undefined ? "" : JSON.stringify(state.value, null, 2);
  return (
    <main className="raw-reader">
      <header>
        <h1>
          {displayText(
            source === "event"
              ? "原始事件"
              : source === "workflow-event"
                ? "Host 原始交付回执"
                : `原始 JSON · ${source}`,
          )}
        </h1>
        <p>
          只读来源 ·{" "}
          {displayText(
            params.event_id ||
              params.diagnostic_turn_id ||
              params.output_id ||
              params.turn_id ||
              params.execution_id ||
              params.record_id ||
              params.context_id,
          )}
        </p>
        <button
          disabled={!raw}
          onClick={() => {
            void navigator.clipboard
              .writeText(raw)
              .then(() => setCopied("已复制完整响应"))
              .catch(() => setCopied("复制失败，请手动选择文本"));
          }}
        >
          复制 JSON
        </button>
        <span role="status">{displayText(copied)}</span>
      </header>
      {!rawMethods[source] && <p role="alert">不支持的原始数据来源。</p>}
      <ReadState {...state} />
      {raw && (
        <p className="muted">UUID 显示前 8 位，复制 JSON 保留完整响应。</p>
      )}
      {raw && (
        <pre aria-label="完整原始 JSON">
          <code>{displayText(raw)}</code>
        </pre>
      )}
    </main>
  );
}
export function ExecutionConversation({
  value,
  params,
}: {
  value: Row;
  params: Row;
}) {
  const { record, execution } = value;
  const { dispatch, toolReceipt, receipt } = executionReceiptFacts(value);
  const scope = { project_id: params.project_id, owner_id: params.owner_id };
  const outcome = workflowReceiptSummary(record.outcome);
  const started = Boolean(dispatch) || record.started != null;
  const answered =
    record.finished != null ||
    Boolean(receipt?.data?.receipt || receipt?.data?.error) ||
    receipt?.type === "workflow_decision";
  const error =
    toolReceipt?.data?.error?.message || execution?.failure?.message;
  return (
    <>
      <header>
        <h1>{displayText(record.step_name)}</h1>
        <p>
          {displayText(record.owner_title)} · 第 {displayText(record.round)} 轮
          · 本轮执行请求与回执
        </p>
        <RawJsonLink source="execution" params={params} title="原始执行记录" />
      </header>
      {record.session_id ? (
        <DiscussionLink
          projectId={params.project_id}
          ownerId={record.owner_id || params.owner_id}
          sessionId={record.session_id}
          turnId={record.turn_id}
        >
          打开本轮 Agent 会话
        </DiscussionLink>
      ) : (
        <div
          className="experience-transcript"
          role="log"
          aria-label="本轮执行对话"
        >
          {started && (
            <article className="conversation-message conversation-bubble assistant">
              <strong className="conversation-message-heading">执行请求</strong>
              <div className="conversation-message-content">
                <p>
                  {displayText(
                    `${dispatch ? "派发" : "开始执行"}「${record.step_name}」。`,
                  )}
                </p>
                {dispatch && (
                  <RawJsonLink
                    source="record"
                    params={{ ...scope, record_id: dispatch.id }}
                    title="原始派发回执"
                  />
                )}
              </div>
            </article>
          )}
          {answered && (
            <article className="conversation-message conversation-bubble">
              <strong className="conversation-message-heading">
                {["tool", "workflow", "control"].includes(record.actor?.kind)
                  ? "devdesk-host"
                  : "执行结果"}
              </strong>
              <div className="conversation-message-content">
                <p>
                  {displayText(
                    outcome || error || record.reason || "已记录执行结果。",
                  )}
                </p>
                {outcome && error && <p>{displayText(error)}</p>}
                {toolReceipt?.data?.receipt?.failure_type === "environment" && (
                  <p>回执归类为测试环境或脚本错误。</p>
                )}
                {receipt ? (
                  <RawJsonLink
                    source="record"
                    params={{ ...scope, record_id: receipt.id }}
                    title="原始执行回执"
                  />
                ) : (
                  <RawJsonLink
                    source="execution"
                    params={params}
                    title="原始执行结果"
                  />
                )}
              </div>
            </article>
          )}
          {started && !answered && <p>本轮尚无完成回执。</p>}
          {!started && !answered && <p>本轮尚无派发或回执。</p>}
        </div>
      )}
    </>
  );
}
export function ReadableValue({
  value,
  depth = 0,
}: {
  value: unknown;
  depth?: number;
}) {
  if (value === null || value === undefined)
    return <span className="muted">未记录</span>;
  if (typeof value === "string") {
    if (depth < 4 && /^[\s]*[[{]/.test(value)) {
      try {
        const parsed = JSON.parse(value);
        if (parsed && typeof parsed === "object")
          return <ReadableValue value={parsed} depth={depth + 1} />;
      } catch {
        /* Preserve unparseable original text. */
      }
    }
    return <MarkdownPreview text={value || "（空文本）"} />;
  }
  if (typeof value !== "object")
    return (
      <span>
        {displayText(
          typeof value === "boolean" ? (value ? "是" : "否") : String(value),
        )}
      </span>
    );
  if (Array.isArray(value)) {
    if (!value.length) return <p className="muted">暂无条目</p>;
    return (
      <ol className="readable-list">
        {value.map((item, index) => (
          <li key={index}>
            <ReadableValue value={item} depth={depth + 1} />
          </li>
        ))}
      </ol>
    );
  }
  const entries = Object.entries(value);
  if (!entries.length) return <p className="muted">无附加内容</p>;
  if (depth > 5)
    return (
      <details>
        <summary>更多嵌套字段</summary>
        <ReadableValue value={value} depth={0} />
      </details>
    );
  return (
    <dl className="readable-fields">
      {entries.map(([key, item]) => (
        <div key={key}>
          <dt>{displayText(fieldName(key))}</dt>
          <dd>
            <ReadableValue value={item} depth={depth + 1} />
          </dd>
        </div>
      ))}
    </dl>
  );
}

export function DiscussionLink({
  projectId,
  ownerId,
  sessionId,
  taskId,
  featureId,
  turnId,
  children,
}: {
  projectId: string;
  ownerId: string;
  sessionId: string;
  taskId?: string;
  featureId?: string;
  turnId?: string;
  children: React.ReactNode;
}) {
  const domain = useContext(DomainProvider);
  const reader = useContext(WorkflowReaderContext);
  if (reader)
    return (
      <EvidenceLink
        projectId={projectId}
        target={{
          kind: "round",
          owner_id: ownerId,
          session_id: sessionId,
          turn_id: turnId,
        }}
      >
        {children}
      </EvidenceLink>
    );
  const p = new URLSearchParams(
    executionUrl("context", projectId, ownerId, { session_id: sessionId }),
  );
  p.set("tab", "discussion");
  p.delete("detail");
  if (featureId) p.set("feature_id", featureId);
  if (taskId) p.set("task_id", taskId);
  else p.delete("task_id");
  if (turnId) p.set("turn_id", turnId);
  const url = workbenchHref(`?${p}`, domain);
  return (
    <a
      href={url}
      onClick={(e) => {
        if (!e.metaKey && !e.ctrlKey && !e.shiftKey && e.button === 0) {
          e.preventDefault();
          navigateReading(url);
        }
      }}
    >
      {displayText(children)}
    </a>
  );
}

export function LazyDetails({
  summary,
  children,
  className,
}: {
  summary: React.ReactNode;
  children: React.ReactNode;
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  return (
    <details
      className={className}
      onToggle={(e) => setOpen(e.currentTarget.open)}
    >
      <summary>{displayText(summary)}</summary>
      {displayText(open && children)}
    </details>
  );
}
