import { useCallback, useRef, useState, type FormEvent } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { displayText } from "../sdk/display-text";
import type { Request, Row } from "../sdk/rpc-types";
import { ManagerSection } from "./ManagerPage";
import { ManagerResume } from "./ManagerResume";
import MarkdownPreview from "./MarkdownPreview";
import { useRuntimeRefresh } from "./useRuntimeRefresh";

type ManagerMessage = {
  id: string;
  session_id: string;
  turn_id: string;
  content_excerpt: string;
  truncated?: boolean;
};

const controllerStatuses: Readonly<Record<string, string>> = {
  active: "协作中",
  paused: "已接管",
  failed: "暂不可用",
  needs_reconciliation: "执行中断",
  budget_exhausted: "等待恢复",
  closed: "已结束",
};

export function OrchestrationDiscussion({
  projectId,
  rootId,
  ownerId,
  workflowStatus,
  request,
  refresh,
  onOpenSession,
  canInput = true,
  canTakeover = true,
  canResume = true,
}: {
  projectId: string;
  rootId: string;
  ownerId?: string;
  workflowStatus?: string;
  request: Request;
  refresh?: () => Promise<void>;
  onOpenSession?: (
    sessionId: string,
    ownerId?: string,
    turnId?: string,
  ) => void;
  canInput?: boolean;
  canTakeover?: boolean;
  canResume?: boolean;
}) {
  const [data, setData] = useState<Row>();
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [readError, setReadError] = useState("");
  const [notice, setNotice] = useState("");
  const epoch = useRef(0);
  const currentRead = useRef<AbortController | undefined>(undefined);
  const attempts = useRef(
    new Map<string, { fingerprint: string; id: string }>(),
  );
  const invalidate = useCallback(() => {
    epoch.current += 1;
    currentRead.current?.abort();
  }, []);
  const load = useCallback(async () => {
    const ticket = ++epoch.current;
    currentRead.current?.abort();
    const abort = new AbortController();
    currentRead.current = abort;
    try {
      const next = await request(
        "query.orchestration",
        {
          project_id: projectId,
          root_instance_id: rootId,
          view: "current",
        },
        { fresh: true, signal: abort.signal },
      );
      if (abort.signal.aborted || ticket !== epoch.current) return;
      setData(next);
      setReadError("");
    } catch (e) {
      if (abort.signal.aborted || ticket !== epoch.current) return;
      setReadError(e instanceof Error ? e.message : String(e));
    } finally {
      if (currentRead.current === abort) currentRead.current = undefined;
    }
  }, [projectId, rootId, request]);

  useRuntimeRefresh(load, projectId, rootId, {
    root: true,
    invalidate,
    onError: (e) => setReadError(e instanceof Error ? e.message : String(e)),
  });

  const record = data?.record;
  const controller = record?.data;
  if (controller?.planning_instance_id && !controller?.root_instance_id) {
    return null;
  }

  const interactive = !["completed", "cancelled"].includes(
    workflowStatus || "",
  );
  const messages: ManagerMessage[] = Array.isArray(data?.messages)
    ? data.messages
    : [];

  async function act(method: string, payload: Row = {}) {
    if (!record || !controller) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const key = `${projectId}:${record.id}:${method}`;
      const body = {
        project_id: projectId,
        target: record.id,
        expected_revision: record.revision,
        payload: {
          epoch: controller.epoch,
          ...payload,
        },
      };
      const fingerprint = JSON.stringify(body);
      if (attempts.current.get(key)?.fingerprint !== fingerprint) {
        attempts.current.set(key, { fingerprint, id: crypto.randomUUID() });
      }
      const result = await request(method, {
        ...body,
        command_id: attempts.current.get(key)!.id,
      });
      attempts.current.delete(key);
      if (method === "orchestration.input") {
        setInput("");
        setNotice(
          result?.approval?.status === "approved"
            ? "已登记人工批准并交给团队主管处理。"
            : "消息已发送给团队主管，正在处理中。",
        );
      }
      await Promise.all([load(), refresh?.()]);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  function submitInput(event: FormEvent) {
    event.preventDefault();
    if (!input.trim() || busy) return;
    void act("orchestration.input", {
      input: input.trim(),
      message_source: { kind: "user" },
    });
  }

  return (
    <>
      {messages.length > 0 && (
        <ManagerSection title="团队主管最近回复" note={`${messages.length} 条`}>
          {messages
            .slice()
            .reverse()
            .map((m) => (
              <div key={m.id} className="notice">
                <MarkdownPreview
                  text={m.content_excerpt + (m.truncated ? "…" : "")}
                />
                {m.truncated && onOpenSession && (
                  <ActionButton
                    type="button"
                    onClick={() =>
                      onOpenSession(
                        m.session_id,
                        controller?.owner_id || ownerId,
                        m.turn_id,
                      )
                    }
                  >
                    查看完整消息
                  </ActionButton>
                )}
              </div>
            ))}
        </ManagerSection>
      )}
      <section
        className="panel"
        aria-label="与团队主管讨论"
        style={{ marginTop: 12 }}
      >
        <div className="panel-heading">
          <div>
            <h3>与团队主管（调度者）讨论</h3>
            <p className="muted">
              {displayText(
                controller
                  ? `当前状态：${controllerStatuses[controller.status] || controller.status}`
                  : data
                    ? "团队主管会话尚未建立。"
                    : "正在读取团队主管状态…",
              )}
            </p>
          </div>
          <div className="actions">
            {controller?.session_id && onOpenSession && (
              <ActionButton
                type="button"
                onClick={() =>
                  onOpenSession(
                    controller.session_id,
                    controller.owner_id || ownerId,
                  )
                }
              >
                查看完整调度会话
              </ActionButton>
            )}
            {interactive &&
              controller &&
              controller.status !== "closed" &&
              canTakeover &&
              ["active", "needs_reconciliation"].includes(
                controller.status,
              ) && (
                <ActionButton
                  type="button"
                  disabled={busy}
                  onClick={() => void act("orchestration.takeover")}
                >
                  {controller.status === "needs_reconciliation"
                    ? "停止中断轮次并接管"
                    : "人工接管"}
                </ActionButton>
              )}
            {interactive &&
              controller &&
              canResume &&
              ["paused", "failed", "budget_exhausted"].includes(
                controller.status,
              ) && (
                <ManagerResume
                  projectId={projectId}
                  controllerId={record.id}
                  request={request}
                  busy={busy}
                  onResume={(runtime) =>
                    act("orchestration.resume", { runtime })
                  }
                />
              )}
          </div>
        </div>

        {controller?.reason && (
          <p role="status">{displayText(controller.reason)}</p>
        )}

        {interactive &&
          canInput &&
          controller &&
          ["active", "budget_exhausted"].includes(controller.status) && (
            <ActionForm onSubmit={submitInput}>
              <label>
                向团队主管发送消息
                <textarea
                  aria-label="向团队主管发送消息"
                  rows={4}
                  value={input}
                  disabled={busy}
                  onChange={(e) => setInput(e.target.value)}
                  placeholder="向团队主管提问、补充业务约束，或协商当前步骤的处理方案"
                />
              </label>
              <div className="actions">
                <ActionButton
                  type="submit"
                  className="primary"
                  disabled={busy || !input.trim()}
                >
                  发送给团队主管
                </ActionButton>
              </div>
            </ActionForm>
          )}

        {notice && <p role="status">{displayText(notice)}</p>}
        {readError && (
          <p className="notice" role="status" title={displayText(readError)}>
            暂时无法刷新团队主管状态，正在重试。
          </p>
        )}
        {error && (
          <p className="error" role="alert">
            {displayText(error)}
          </p>
        )}
      </section>
    </>
  );
}
