import { type Handoff, handoffKey, selectedRules } from "./rule-reference";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { ManagerResume } from "./ManagerResume";
import type { Request, Row } from "../sdk/rpc-types";

/** Look up a reservation by owner even before a business root exists. */
export function PlanningProgress({
  request,
  projectId,
  ownerId,
  onAdmitted,
  waitForPlanningStatus = false,
  children,
}: {
  request: Request;
  projectId: string;
  ownerId: string;
  onAdmitted: () => void;
  waitForPlanningStatus?: boolean;
  children?: ReactNode;
}) {
  const [snapshot, setSnapshot] = useState<Row>();
  const [error, setError] = useState("");
  const [attempt, refresh] = useState(0);
  const [busy, setBusy] = useState(false);
  const [clarification, setClarification] = useState("");
  const latest = useRef({ request, onAdmitted });
  const pending = useRef("");
  useEffect(() => {
    latest.current = { request, onAdmitted };
  });
  useEffect(() => {
    const controller = new AbortController();
    let timer: number | undefined;
    async function read() {
      try {
        const next = await latest.current.request(
          "query.orchestration",
          {
            project_id: projectId,
            owner_id: ownerId,
            view: "current",
            workspace_only: false,
          },
          { signal: controller.signal, fresh: true },
        );
        if (controller.signal.aborted) return;
        const data = next.record?.data;
        setError("");
        setSnapshot(next);
        if (
          data?.root_instance_id &&
          pending.current === data.root_instance_id
        ) {
          pending.current = "";
          latest.current.onAdmitted();
        }
        if (!data?.planning_instance_id || data.status === "closed") return;
        pending.current = data.planning_instance_id;
        timer = window.setTimeout(read, 3000);
      } catch (e) {
        if (!controller.signal.aborted) setError(String(e));
      }
    }
    void read();
    return () => {
      controller.abort();
      window.clearTimeout(timer);
    };
  }, [projectId, ownerId, attempt]);
  const record = snapshot?.record;
  const data = record?.data;
  const retry = (
    <p role="alert">
      {error}{" "}
      <ActionButton onClick={() => refresh((n) => n + 1)}>
        重新读取
      </ActionButton>
    </p>
  );
  if (waitForPlanningStatus && !snapshot)
    return error ? retry : <p role="status">正在读取规划进度…</p>;
  if (!data?.planning_instance_id || data.status === "closed")
    return (
      <>
        {error && retry}
        {children}
      </>
    );
  const paused = data.status === "paused";
  // A manager that stopped, or ended its turn without a plan, goes on only when resumed.
  // The platform itself goes on after a timeout or a rate limit.
  const stopped =
    data.status === "active"
      ? data.run_state === "needs_attention"
      : !["timeout_recovery", "rate_limited"].includes(data.run_state);
  const answers = ["active", "budget_exhausted"].includes(data.status);
  const failure = snapshot?.calls?.find(
    (call: Row) => call.method === "workflow.start",
  )?.error;
  const message = snapshot?.messages?.[0]?.content_excerpt;
  async function act(method: string, payload: Row = {}) {
    setBusy(true);
    try {
      await request(method, {
        project_id: projectId,
        target: record.id,
        expected_revision: record.revision,
        command_id: crypto.randomUUID(),
        payload: { epoch: data.epoch, ...payload },
      });
      if (method === "orchestration.input") setClarification("");
      refresh((n) => n + 1);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="panel" aria-label="全自动规划">
      <h3 role="status">
        {paused
          ? "规划已暂停"
          : failure
            ? "计划已退回，等待补正"
            : data.reason
              ? "规划需要处理"
              : "Agent 正在生成计划"}
      </h3>
      <p>计划通过校验后才会执行第一步。</p>
      {data.reason && <p>{data.reason}</p>}
      {failure && <p role="alert">{failure}</p>}
      {message && <p>{message}</p>}
      <details>
        <summary>规划依据</summary>
        <p>规划 Agent {data.agent_revision_id}</p>
        <p>运行 {data.planning_instance_id}</p>
        <p>会话 {data.session_id || "等待建立"}</p>
      </details>
      {answers && (
        <label>
          补充目标或回答问题
          <textarea
            value={clarification}
            onChange={(e) => setClarification(e.target.value)}
          />
        </label>
      )}
      <div className="actions">
        {answers && (
          <ActionButton
            disabled={busy || !clarification.trim()}
            onClick={() =>
              void act("orchestration.input", { input: clarification })
            }
          >
            发送补充
          </ActionButton>
        )}
        {stopped && (
          <ManagerResume
            projectId={projectId}
            controllerId={record.id}
            request={request}
            busy={busy}
            label={paused ? "恢复规划" : "按当前配置重新规划"}
            onResume={(runtime) => act("orchestration.resume", { runtime })}
          />
        )}
        {!paused && (
          <ActionButton
            disabled={busy}
            onClick={() => void act("orchestration.takeover")}
          >
            暂停规划
          </ActionButton>
        )}
        <ActionButton
          disabled={busy}
          onClick={() =>
            void act("orchestration.takeover", { cancel_planning: true })
          }
        >
          取消规划
        </ActionButton>
      </div>
      {error && retry}
    </section>
  );
}

export function SelectRules({
  project,
  selection,
}: {
  project: string;
  selection: Handoff;
}) {
  const [status, setStatus] = useState("");
  return (
    <>
      <ActionButton
        type="button"
        onClick={() => {
          try {
            sessionStorage.setItem(
              handoffKey(project),
              JSON.stringify(selection),
            );
            setStatus("已选中，可在本项目的全自动规划中使用。");
          } catch {
            setStatus("当前浏览器无法保存交接引用。");
          }
        }}
      >
        {selection.peer
          ? "关联跨端回执和本地规则"
          : selection.reply
            ? "选用这条澄清和规则"
            : "选用这版规则"}
      </ActionButton>
      {status && <p role="status">{status}</p>}
    </>
  );
}
export function StartWithRules({
  project,
  disabled,
  start,
}: {
  project: string;
  disabled: boolean;
  start: (selection: Handoff) => Promise<unknown>;
}) {
  const [hidden, hide] = useState("");
  const link = selectedRules(project);
  if (!link || hidden === link.rules.digest) return null;
  const clear = () => {
    sessionStorage.removeItem(handoffKey(project));
    hide(link.rules.digest);
  };
  return (
    <p>
      已选规则 {link.rules.digest.slice(0, 12)}
      {link.reply ? " · 含已选澄清" : ""}
      {link.peer && <> · 已关联跨端消息 {link.peer.message_id.slice(0, 12)}</>}
      。
      <ActionButton
        type="button"
        disabled={disabled}
        onClick={() =>
          void start(link)
            .then(clear)
            .catch(() => {})
        }
      >
        带规则全自动启动
      </ActionButton>
      <ActionButton type="button" disabled={disabled} onClick={clear}>
        取消选择
      </ActionButton>
    </p>
  );
}
