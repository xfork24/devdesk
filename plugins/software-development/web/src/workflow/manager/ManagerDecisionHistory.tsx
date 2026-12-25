import { useEffect, useState } from "react";
import { type Request, Row, displayText } from "@devdesk/web-sdk";

import { ManagerDisclosure } from "./ManagerDisclosure";
import { decisionTitle } from "./decision-title";
import { ManagerInteraction } from "./ManagerInteraction";

type Scope = {
  request: Request;
  projectId: string;
  rootId: string;
  ownerId: string;
  revision?: number;
};

type HistoryItem = {
  id: string;
  title?: string | null;
  step: string;
  step_name?: string;
  status: string;
  created_at: number;
  signed_decision_id?: string;
  decided_by?: Row;
  material_count?: number;
};

type HistoryPage = {
  records: HistoryItem[];
  next_decision_before?: number;
};

const statuses: Record<string, string> = {
  approved: "已确认",
  rejected: "已退回",
  withdrawn: "已撤回",
};

function DecisionDetail({
  request,
  projectId,
  rootId,
  ownerId,
  id,
  title,
}: Scope & { id: string; title: string }) {
  const [decision, setDecision] = useState<Row>();
  const [error, setError] = useState("");
  useEffect(() => {
    const controller = new AbortController();
    void request(
      "query.orchestration",
      { project_id: projectId, root_instance_id: rootId, view: "decision", id },
      { signal: controller.signal },
    ).then(
      (value) => {
        if (!controller.signal.aborted) setDecision(value);
      },
      (reason: unknown) => {
        if (!controller.signal.aborted) setError(String(reason));
      },
    );
    return () => controller.abort();
  }, [id, projectId, request, rootId]);

  if (error) return <p role="alert">{displayText(error)}</p>;
  if (!decision) return <p role="status">正在读取原决定…</p>;
  return (
    <ManagerInteraction
      stepOutputs={decision.data.request.arguments.outputs}
      interaction={{
        ...(decision.data.request.interaction || {}),
        title,
        signed_reason: decision.signed_reason,
        rework_budgets: decision.rework_budgets,
        supplemental_input:
          decision.data.request.operation === "workflow.step.input"
            ? decision.data.request.arguments.input
            : undefined,
        exception: decision.data.request.operation === "workflow.step.approve",
      }}
      decidedBy={decision.decided_by}
      decided={{
        instance_id: decision.definition_id,
        execution_id: decision.data.request.arguments.execution_id,
      }}
      projectId={projectId}
      ownerId={decision.scope?.task_id || decision.scope?.feature_id || ownerId}
      status={decision.data.status}
      busy={false}
      expanded
    />
  );
}

function History({ request, projectId, rootId, ownerId, revision }: Scope) {
  const [pages, setPages] = useState<number[]>([]);
  const [page, setPage] = useState<HistoryPage>();
  const [selected, setSelected] = useState<string>();
  const [error, setError] = useState("");
  const cursor = pages.at(-1);
  const latest = cursor === undefined ? revision : undefined;
  useEffect(() => {
    const controller = new AbortController();
    void request(
      "query.orchestration",
      {
        project_id: projectId,
        root_instance_id: rootId,
        view: "history",
        ...(cursor === undefined ? {} : { decision_before: cursor }),
      },
      { signal: controller.signal },
    ).then(
      (value) => {
        if (!controller.signal.aborted) setPage(value as HistoryPage);
      },
      (reason: unknown) => {
        if (!controller.signal.aborted) setError(String(reason));
      },
    );
    return () => controller.abort();
  }, [cursor, latest, projectId, request, rootId]);

  function go(next: number[]) {
    setPage(undefined);
    setSelected(undefined);
    setError("");
    setPages(next);
  }

  if (error) return <p role="alert">{displayText(error)}</p>;
  if (!page) return <p role="status">正在读取审批历史…</p>;
  return (
    <div className="sd-manager-disclosure-body">
      {page.records.length === 0 && <p>暂无已处理的决定。</p>}
      {page.next_decision_before != null && (
        <div className="actions">
          <button
            type="button"
            onClick={() => go([...pages, page.next_decision_before!])}
          >
            更早的审批
          </button>
        </div>
      )}
      <ul className="sd-manager-decisions" aria-label="已处理的决定">
        {/* A page is read newest first, and told in the order things happened. */}
        {page.records
          .slice()
          .reverse()
          .map((item) => (
            <li key={item.id}>
              <button
                type="button"
                aria-expanded={item.id === selected}
                onClick={() =>
                  setSelected((previous) =>
                    previous === item.id ? undefined : item.id,
                  )
                }
              >
                {displayText(decisionTitle(item))}
              </button>{" "}
              <span>
                {displayText(statuses[item.status] || item.status)} ·{" "}
                {new Date(item.created_at).toLocaleString()}
                {item.decided_by?.kind === "delegate"
                  ? " · 主管受托决定"
                  : item.signed_decision_id
                    ? " · 已签署"
                    : ""}
                {item.material_count != null
                  ? ` · ${item.material_count} 项材料`
                  : ""}
              </span>
              {item.id === selected && (
                <DecisionDetail
                  id={item.id}
                  title={decisionTitle(item)}
                  request={request}
                  projectId={projectId}
                  rootId={rootId}
                  ownerId={ownerId}
                />
              )}
            </li>
          ))}
      </ul>
      {pages.length > 0 && (
        <div className="actions">
          <button type="button" onClick={() => go(pages.slice(0, -1))}>
            更晚的审批
          </button>
        </div>
      )}
    </div>
  );
}

export function ManagerDecisionHistory(scope: Scope) {
  const [opened, setOpened] = useState(false);
  return (
    <ManagerDisclosure
      className="sd-manager-disclosure"
      onToggle={(event) => setOpened(event.currentTarget.open)}
    >
      <summary>审批历史</summary>
      {opened && <History {...scope} />}
    </ManagerDisclosure>
  );
}
