import { useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import type { Request, Row } from "../sdk/rpc-types";
import { nextStep, type SendDecision } from "./finding-state";
import { NextStepButton, NextStepForm } from "./FindingAction";
import { FindingDetails } from "./FindingDetails";
import {
  findingCategories,
  findingPlace,
  findingSignals,
  findingStatuses,
} from "./improvement-labels";
import { useReading } from "./reading-state";

interface ListProps {
  request: Request;
  projectId: string;
  revision: number;
  /** Something changed: every list of the page reads again. */
  onChange: () => void;
  allowed: boolean;
  /** The project platform and process findings go to, empty while none is chosen. */
  target: string;
}

function Finding({
  request,
  projectId,
  finding,
  send,
  allowed,
  target,
}: Omit<ListProps, "revision" | "onChange"> & {
  finding: Row;
  send: SendDecision;
}) {
  const { data } = finding;
  const [open, setOpen] = useState<"" | "evidence" | "next">("");
  const toggle = (part: "evidence" | "next") =>
    setOpen(open === part ? "" : part);
  const step = allowed ? nextStep(data) : "";
  const known = findingCategories[data.category] ? data.category : "unknown";
  const what = findingSignals[data.signal] || data.signal;
  const failed = data.blocked && !data.judged;
  return (
    <li className="finding">
      <p className="finding-title">
        <span className={`finding-tag finding-tag-${known}`}>
          {findingCategories[known]}
        </span>{" "}
        {data.cause || `${what}：${data.form || "没有错误说明"}`}
      </p>
      <p className="muted">
        出现 {data.count} 次 · {findingPlace(data.place)} ·{" "}
        {findingStatuses[data.status] || data.status}
        {data.repairs?.length > 0 && " · 修过但又出现"}
      </p>
      {failed && (
        <p className="muted">
          {findingStatuses[data.blocked.state] || "诊断没有完成"} ·{" "}
          {data.blocked.reason || "未说明原因"}
          {data.blocked.resume && <> · {data.blocked.resume}</>}
        </p>
      )}
      <div className="actions">
        {step && (
          <NextStepButton
            step={step}
            open={open === "next"}
            projectId={projectId}
            finding={finding}
            send={send}
            onToggle={() => toggle("next")}
          />
        )}
        <ActionButton
          type="button"
          aria-expanded={open === "evidence"}
          onClick={() => toggle("evidence")}
        >
          {open === "evidence" ? "收起证据" : "查看证据"}
        </ActionButton>
      </div>
      {open === "next" && step && (
        <NextStepForm
          step={step}
          request={request}
          projectId={projectId}
          finding={finding}
          send={send}
          target={target}
        />
      )}
      {open === "evidence" && (
        <FindingDetails
          request={request}
          projectId={projectId}
          finding={finding}
          send={send}
          allowed={allowed}
        />
      )}
    </li>
  );
}

function Findings({
  items,
  onChange,
  ...shared
}: Omit<ListProps, "revision"> & { items: Row[] }) {
  const { request, projectId } = shared;
  const [error, setError] = useState("");
  async function send(finding: Row, decision: Row): Promise<boolean> {
    setError("");
    try {
      await request("workflow.improvement.experience", {
        project_id: projectId,
        command_id: crypto.randomUUID(),
        target: finding.id,
        expected_revision: finding.revision,
        payload: { finding: decision },
      });
      onChange();
      return true;
    } catch (failure) {
      setError(String(failure));
      // Often the finding has moved on: show it as it is now, so it can be acted on again.
      onChange();
      return false;
    }
  }
  return (
    <>
      {error && <p role="alert">{error}</p>}
      {items.length > 0 && (
        <ul className="finding-list">
          {items.map((finding) => (
            <Finding
              // A finding that moved on starts closed; new evidence keeps an open form.
              key={`${finding.id}:${finding.data.status}`}
              {...shared}
              finding={finding}
              send={send}
            />
          ))}
        </ul>
      )}
    </>
  );
}

/** The findings that only a person can take further. */
export function WaitingFindings({ revision, ...props }: ListProps) {
  const page = useReading(
    props.request,
    "query.workflow_improvement",
    { project_id: props.projectId, view: "findings", status: "waiting" },
    true,
    revision,
  );
  // Rows stay while they are read again, so an open form is not lost.
  const [held, setHeld] = useState<Row>();
  if (page.value && page.value !== held) setHeld(page.value);
  const items: Row[] = (page.value ?? held)?.items || [];
  return (
    <section aria-label="等您处理">
      <h3>等您处理（{items.length}）</h3>
      {page.error && <p role="alert">{page.error}</p>}
      {page.value && !items.length && (
        <p role="status" className="muted">
          {page.value.observing
            ? "目前没有需要您处理的问题。"
            : "自动发现问题已关闭，不会有新的问题出现在这里。"}
        </p>
      )}
      <Findings {...props} items={items} />
    </section>
  );
}

/** Every finding by its status, for looking something up. */
export function AllFindings({ revision, ...props }: ListProps) {
  const [open, setOpen] = useState(false);
  const [status, setStatus] = useState("observing");
  const [pages, setPages] = useState<string[]>([]);
  const after = pages.at(-1);
  const page = useReading(
    props.request,
    "query.workflow_improvement",
    {
      project_id: props.projectId,
      view: "findings",
      status,
      ...(after ? { after } : {}),
    },
    open,
    revision,
  );
  const items: Row[] = page.value?.items || [];
  return (
    <details onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>全部问题</summary>
      <section aria-label="全部问题">
        <label>
          状态
          <select
            value={status}
            onChange={(event) => {
              setStatus(event.target.value);
              setPages([]);
            }}
          >
            {Object.entries(findingStatuses).map(([key, label]) => (
              <option key={key} value={key}>
                {label}
              </option>
            ))}
          </select>
        </label>
        {page.error && <p role="alert">{page.error}</p>}
        {page.value && !items.length && <p role="status">没有这类问题</p>}
        <Findings {...props} items={items} />
        {(pages.length > 0 || page.value?.next_after) && (
          <div className="actions">
            <ActionButton
              type="button"
              disabled={!pages.length}
              onClick={() => setPages(pages.slice(0, -1))}
            >
              上一页
            </ActionButton>
            <ActionButton
              type="button"
              disabled={!page.value?.next_after}
              onClick={() => setPages([...pages, page.value?.next_after])}
            >
              下一页
            </ActionButton>
          </div>
        )}
      </section>
    </details>
  );
}
