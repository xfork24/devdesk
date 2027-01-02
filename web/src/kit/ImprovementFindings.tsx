import { useEffect, useRef, useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import type { Request, Row } from "../sdk/rpc-types";
import { AgentWait } from "./AgentWait";
import { nextStep, type SendDecision } from "./finding-state";
import { NextStepButton, NextStepForm } from "./FindingAction";
import { FindingDetails } from "./FindingDetails";
import { FindingNumber, RelatedNumbers } from "./FindingProgress";
import {
  findingCategories,
  findingPlace,
  findingSignals,
  findingStatuses,
} from "./improvement-labels";
import { ReattributeFindings } from "./ReattributeFindings";
import { useReading } from "./reading-state";

interface ListProps {
  onHistory?: (id: string) => void;
  /** Leads to another finding, from the number of a related one. */
  onOpen?: (id: string) => void;
  request: Request;
  projectId: string;
  revision: number;
  /** Something changed: every list of the page reads again. */
  onChange: () => void;
  allowed: boolean;
  /** Where platform and process findings are repaired, on a page that can hand them over. */
  sources?: Row;
  /** The page can write to projects of every package, so it can hand a finding over. */
  crossProject?: boolean;
  /** The finding a link leads to. */
  focus?: string;
}

function Finding({
  request,
  projectId,
  finding,
  send,
  allowed,
  sources,
  crossProject,
  focus,
  onHistory,
  onOpen,
}: Omit<ListProps, "revision" | "onChange"> & {
  finding: Row;
  send: SendDecision;
}) {
  const { data } = finding;
  const step = allowed ? nextStep(data) : "";
  const focused = focus === finding.id;
  const [open, setOpen] = useState<"" | "evidence" | "next">(
    focused && crossProject && step === "hand_over"
      ? "next"
      : focused && data.status === "repair_blocked"
        ? "evidence"
        : "",
  );
  const row = useRef<HTMLLIElement>(null);
  useEffect(() => {
    if (focused) row.current?.scrollIntoView({ block: "center" });
  }, [focused]);
  const toggle = (part: "evidence" | "next") =>
    setOpen(open === part ? "" : part);
  const known = findingCategories[data.category] ? data.category : "unknown";
  const what = findingSignals[data.signal] || data.signal;
  const failed = data.blocked && !data.judged;
  return (
    <li className="finding" ref={row}>
      <p className="finding-title">
        <FindingNumber id={finding.id} number={data.number} />{" "}
        <span className={`finding-tag finding-tag-${known}`}>
          {findingCategories[known]}
        </span>{" "}
        {data.cause || `${what}：${data.form || "没有错误说明"}`}
      </p>
      <p className="muted">
        出现 {data.count} 次 · {findingPlace(data.place)} ·{" "}
        {data.status === "classified" && known === "unknown"
          ? "诊断完成 · 归因待确认"
          : findingStatuses[data.status] || data.status}
        {data.repairs?.some((row: Row) => !row.returned) && " · 修过但又出现"}
        {data.same_cause?.length > 0 &&
          ` · 同一根因还有 ${data.same_cause.length} 条`}
        {data.corrected && " · 诊断已更正"}
      </p>
      <RelatedNumbers linked={finding.linked || []} onOpen={onOpen} />
      {finding.diagnosis_wait?.reason && (
        <p className="muted">{finding.diagnosis_wait.reason}</p>
      )}
      {finding.source_block?.reason && (
        <p className="muted">{finding.source_block.reason}</p>
      )}
      {failed && data.blocked.state && <AgentWait wait={data.blocked} />}
      {failed && !data.blocked.state && (
        <p className="muted">
          诊断没有完成 · {data.blocked.reason || "未说明原因"}
        </p>
      )}
      <div className="actions">
        {onHistory && (
          <ActionButton onClick={() => onHistory(finding.id)}>
            诊断历史
          </ActionButton>
        )}
        {step && (
          <NextStepButton
            step={step}
            open={open === "next"}
            projectId={projectId}
            finding={finding}
            send={send}
            crossProject={crossProject}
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
          sources={sources}
        />
      )}
      {open === "evidence" && (
        <FindingDetails
          request={request}
          projectId={projectId}
          finding={finding}
          send={send}
          allowed={allowed}
          onOpen={onOpen}
        />
      )}
    </li>
  );
}

export function Findings({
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
export function WaitingFindings({
  revision,
  status = "waiting",
  title = "等您处理",
  ...props
}: ListProps & { status?: string; title?: string }) {
  const page = useReading(
    props.request,
    "query.workflow_improvement",
    { project_id: props.projectId, view: "findings", status },
    true,
    revision,
  );
  // Rows stay while they are read again, so an open form is not lost.
  const [held, setHeld] = useState<Row>();
  if (page.value && page.value !== held) setHeld(page.value);
  const items: Row[] = (page.value ?? held)?.items || [];
  return (
    <section aria-label={title}>
      <h3>
        {title}（{items.length}）
      </h3>
      {page.error && <p role="alert">{page.error}</p>}
      {page.value && !items.length && (
        <p role="status" className="muted">
          {status !== "waiting"
            ? "暂无此类问题"
            : page.value.observing
              ? "目前没有需要您处理的问题。"
              : "自动发现问题已关闭，不会有新的问题出现在这里。"}
        </p>
      )}
      {props.focus &&
        page.value &&
        !items.some(({ id }) => id === props.focus) && (
          <p role="status">
            链接中的问题已不在待处理列表里，可在“全部问题”中按状态查找。
          </p>
        )}
      {props.allowed && ["waiting", "human"].includes(status) && (
        <ReattributeFindings {...props} items={items} />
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
