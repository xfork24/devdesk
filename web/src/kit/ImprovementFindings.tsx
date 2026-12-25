import { useContext, useState } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import {
  findingCategories,
  findingJudges,
  findingSignals,
  findingStatuses,
} from "./improvement-labels";
import { useReading } from "./reading-state";

type Props = { request: Request; projectId: string; revision: number };

const time = (at?: number) =>
  at ? new Date(at).toLocaleString("zh-CN", { hour12: false }) : "未知";

function Evidence({
  request,
  projectId,
  id,
}: {
  request: Request;
  projectId: string;
  id: string;
}) {
  const read = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "finding", id },
    true,
  );
  if (read.error) return <p role="alert">{read.error}</p>;
  if (!read.value) return <p role="status">正在读取证据…</p>;
  const items: Row[] = read.value.evidence;
  return (
    <ul>
      {items.map((row) => (
        <li key={row.id}>
          {time(row.at)} · 记录 {row.evidence}
        </li>
      ))}
      {read.value.next_after && <li>较早的证据未在此列出</li>}
    </ul>
  );
}

function Verdict({ data }: { data: Row }) {
  if (data.blocked && !data.judged)
    return (
      <p role="status">诊断没有完成：{data.blocked.reason || "未说明原因"}</p>
    );
  if (!data.judged) return null;
  return (
    <>
      <p>
        <strong>{findingCategories[data.category] || data.category}</strong> ·{" "}
        {data.disposition === "none" ? "不处理" : "需要修复"} ·{" "}
        {findingJudges[data.judged.by] || data.judged.by}
      </p>
      <p>{data.cause}</p>
      {data.proposal && <p>建议：{data.proposal}</p>}
    </>
  );
}

function Decision({
  finding,
  send,
}: {
  finding: Row;
  send: (finding: Row, decision: Row) => Promise<void>;
}) {
  return (
    <details>
      <summary>人工判断</summary>
      <ActionForm
        className="form-grid"
        onSubmit={(event) => {
          event.preventDefault();
          const form = new FormData(event.currentTarget);
          void send(finding, {
            action: "judge",
            category: form.get("category"),
            disposition: form.get("disposition"),
            reason: String(form.get("reason")).trim(),
          });
        }}
      >
        <label>
          类别
          <select
            name="category"
            defaultValue={finding.data.category || "platform"}
          >
            {Object.entries(findingCategories).map(([key, label]) => (
              <option key={key} value={key}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <label>
          处置
          <select
            name="disposition"
            defaultValue={finding.data.disposition || "repair"}
          >
            <option value="repair">需要修复</option>
            <option value="none">不处理</option>
          </select>
        </label>
        <label>
          理由
          <input required name="reason" maxLength={600} />
        </label>
        <ActionButton type="submit">保存判断</ActionButton>
      </ActionForm>
      <ActionButton
        type="button"
        onClick={() => send(finding, { action: "diagnose" })}
      >
        重新诊断
      </ActionButton>
    </details>
  );
}

/** What the observer found in this project's runs. Reading it changes nothing. */
export function ImprovementFindings({ request, projectId, revision }: Props) {
  const [status, setStatus] = useState("observing");
  const [pages, setPages] = useState<string[]>([]);
  const [open, setOpen] = useState("");
  const [saved, refresh] = useState(0);
  const [error, setError] = useState("");
  const domain = useContext(DomainProvider);
  const allowed =
    !domain?.isolated ||
    !!domain.canRequest?.("workflow.improvement.experience");
  const after = pages.at(-1);
  const page = useReading(
    request,
    "query.workflow_improvement",
    {
      project_id: projectId,
      view: "findings",
      status,
      ...(after ? { after } : {}),
    },
    true,
    revision + saved,
  );
  async function send(finding: Row, decision: Row) {
    setError("");
    try {
      await request("workflow.improvement.experience", {
        project_id: projectId,
        command_id: crypto.randomUUID(),
        target: finding.id,
        expected_revision: finding.revision,
        payload: { finding: decision },
      });
      refresh((n) => n + 1);
    } catch (failure) {
      setError(String(failure));
    }
  }
  const items: Row[] = page.value?.items || [];
  return (
    <section aria-label="发现的问题">
      <h3>发现的问题</h3>
      <label>
        状态
        <select
          value={status}
          onChange={(event) => {
            setStatus(event.target.value);
            setPages([]);
            setOpen("");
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
      {page.value && !page.value.observing && (
        <p>本项目没有开启观察，可在上方的经验设置里开启。</p>
      )}
      {page.value && !items.length && <p role="status">没有这类问题</p>}
      {error && <p role="alert">{error}</p>}
      {items.map(({ id, revision: version, data }) => (
        <article key={id} className="panel">
          <strong>
            {findingSignals[data.signal] || data.signal} · {data.place}
          </strong>
          <p>{data.form || "没有错误说明"}</p>
          <p>
            出现 {data.count} 次 · 首次 {time(data.first)} · 最近{" "}
            {time(data.last)}
          </p>
          <Verdict data={data} />
          <ActionButton
            type="button"
            aria-expanded={open === id}
            onClick={() => setOpen(open === id ? "" : id)}
          >
            {open === id ? "收起证据" : "查看证据"}
          </ActionButton>
          {open === id && (
            <Evidence request={request} projectId={projectId} id={id} />
          )}
          {allowed && data.status !== "diagnosing" && (
            <Decision finding={{ id, revision: version, data }} send={send} />
          )}
        </article>
      ))}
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
  );
}
