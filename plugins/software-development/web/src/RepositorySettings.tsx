import {
  type Request,
  Row,
  displayText,
  ActionButton,
  useActionFeedback,
  shortId,
} from "@devdesk/web-sdk";

import { useEffect, useState } from "react";
const operationLabels: Record<string, string> = {
  prepared: "等待执行",
  dispatched: "处理中",
  observed: "正在确认结果",
  completed: "已完成",
  needs_reconciliation: "需要核对",
};
type Props = {
  project: Row;
  ready: boolean;
  request: Request;
  refresh: () => Promise<unknown>;
  onOpenConnection?: () => void;
  showMainlineSync?: boolean;
};
export function RepositorySettings({
  project,
  ready,
  request,
  refresh,
  onOpenConnection,
  showMainlineSync = false,
}: Props) {
  const {
    error,
    setError,
    capture: captureFeedback,
    beginFeedback,
    endFeedback,
  } = useActionFeedback();

  const [state, setState] = useState<Row>();
  const [busy, setBusy] = useState(false);
  const [readError, setReadError] = useState("");
  const [submittedSync, setSubmittedSync] = useState<string>();
  const [pollRevision, setPollRevision] = useState(0);

  const repository = project.workspace_definition?.repository;
  const connection = state?.operations.find(
    (op: Row) => op.action.kind === "connect",
  );
  const connectionBlocked =
    connection?.status === "needs_reconciliation" &&
    connection.reason !== "reconcile_requested";
  const latestSync = state?.operations.find(
    (op: Row) => op.action.kind === "refresh_mainline",
  );
  const waitingForSync = Boolean(
    submittedSync &&
    !state?.operations.some((op: Row) => op.id === submittedSync),
  );
  const hasPendingOperation = state?.operations.some(
    (op: Row) => op.status !== "completed",
  );

  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      let keepPolling = !showMainlineSync || Boolean(submittedSync);
      try {
        const value = await request(
          "query.repository",
          {
            project_id: project.id,
          },
          { fresh: showMainlineSync },
        );
        if (!active) return;
        setState(value);
        setReadError("");
        if (showMainlineSync) {
          const operations: Row[] = value.operations;
          keepPolling =
            Boolean(
              submittedSync &&
              !operations.some((op) => op.id === submittedSync),
            ) ||
            operations.some(
              (op) =>
                ["prepared", "dispatched", "observed"].includes(op.status) ||
                op.reason === "reconcile_requested",
            );
        }
        if (
          !ready &&
          value.operations.some(
            (op: Row) =>
              op.action.kind === "connect" && op.status === "completed",
          )
        )
          await refresh();
      } catch (e) {
        if (active) setReadError(String(e));
      } finally {
        if (active && keepPolling) timer = setTimeout(poll, 1500);
      }
    }
    void poll();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [
    project.id,
    ready,
    request,
    refresh,
    showMainlineSync,
    submittedSync,
    pollRevision,
  ]);

  async function submit(method: string, target: string, revision: number) {
    captureFeedback();
    beginFeedback();
    setBusy(true);
    setError("");
    try {
      const result = await request(method, {
        project_id: project.id,
        command_id: crypto.randomUUID(),
        target,
        expected_revision: revision,
        payload: {},
      });
      if (method === "repository.refresh")
        setSubmittedSync(result.operation_id);
      if (!showMainlineSync) await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setPollRevision((generation) => generation + 1);
      endFeedback();
      setBusy(false);
    }
  }
  return (
    <section
      className="panel sd-repository-settings"
      aria-label="GitHub 仓库状态"
    >
      <div className="panel-heading">
        <div>
          <h2>GitHub 仓库</h2>
        </div>
      </div>
      <div style={{ padding: 20 }}>
        <p className="sd-repository-connection-summary">
          <a
            href={`https://github.com/${repository}`}
            target="_blank"
            rel="noopener noreferrer"
          >
            {displayText(repository)}
          </a>{" "}
          · {displayText(project.workspace_definition?.mainline)}{" "}
          <span role="status">
            {displayText(
              ready
                ? "仓库已接入"
                : connectionBlocked
                  ? "仓库接入未完成，请根据下方原因核对后重试"
                  : "正在准备仓库，完成后即可开始工作",
            )}
          </span>
        </p>
        {connectionBlocked && onOpenConnection && (
          <ActionButton onClick={onOpenConnection}>
            打开 GitHub 连接设置
          </ActionButton>
        )}
        {showMainlineSync && (
          <>
            <ActionButton
              disabled={
                !ready ||
                !state ||
                busy ||
                Boolean(readError) ||
                hasPendingOperation ||
                waitingForSync
              }
              onClick={() =>
                submit(
                  "repository.refresh",
                  project.id,
                  state?.project?.revision ?? project.revision,
                )
              }
            >
              {waitingForSync ? "正在同步仓库…" : "同步仓库"}
            </ActionButton>
            {latestSync?.status === "completed" && !waitingForSync && (
              <p className="muted" role="status">
                上次同步
                {latestSync.receipt?.revision === latestSync.receipt?.previous
                  ? "时主线已是最新版本"
                  : "已完成"}
                {latestSync.receipt?.revision &&
                  ` · ${shortId(latestSync.receipt.revision)}`}
                。 如需读取新的回归入口，请在「项目测试」中重新从仓库识别。
              </p>
            )}
          </>
        )}
        {readError && (
          <div className="error" role="alert">
            读取仓库状态失败 · {displayText(readError)}{" "}
            {showMainlineSync && (
              <ActionButton
                onClick={() => setPollRevision((generation) => generation + 1)}
              >
                重新读取状态
              </ActionButton>
            )}
          </div>
        )}
        {error && (
          <div className="error" role="alert">
            {displayText(error)}
          </div>
        )}
        {state?.operations
          .filter((op: Row) => op.status !== "completed")
          .map((op: Row) => (
            <div className="setting-row" key={op.id}>
              <div>
                <strong>
                  {displayText(
                    op.action.kind === "connect"
                      ? "仓库接入"
                      : op.action.kind === "refresh_mainline"
                        ? "仓库同步"
                        : op.action.kind,
                  )}{" "}
                  ·{" "}
                  {displayText(
                    op.reason === "reconcile_requested"
                      ? "等待后台核对"
                      : operationLabels[op.status] || op.status,
                  )}
                </strong>
                <p className="muted">
                  {displayText(
                    op.reason === "reconcile_requested"
                      ? "已收到重试请求，后台将继续核对原仓库操作。"
                      : op.reason,
                  )}
                </p>
              </div>
              {op.status === "needs_reconciliation" && (
                <ActionButton
                  disabled={busy || op.reason === "reconcile_requested"}
                  onClick={() =>
                    submit("repository.reconcile", op.id, op.revision)
                  }
                >
                  核对并重试原操作
                </ActionButton>
              )}
            </div>
          ))}
        {!showMainlineSync &&
          state?.worktrees.map((w: Row) => (
            <div key={w.id}>
              <strong>
                {displayText(w.kind)} · {displayText(w.branch)}
              </strong>
              <p className="muted">
                {displayText(w.path)} · base {displayText(w.base)}
              </p>
            </div>
          ))}
      </div>
    </section>
  );
}
