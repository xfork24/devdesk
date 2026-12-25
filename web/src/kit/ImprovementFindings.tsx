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

function Decision({ finding, send }: { finding: Row; send: Send }) {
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

type Send = (finding: Row, decision: Row) => Promise<void>;

/** Hands one finding over to the project that holds the source. Two commands: that project
 * accepts the issue and names its request, then this finding remembers the request. */
function HandOver({
  request,
  projectId,
  finding,
  send,
}: {
  request: Request;
  projectId: string;
  finding: Row;
  send: Send;
}) {
  const [target, setTarget] = useState(projectId);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState("");
  const detail = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "finding", id: finding.id },
    open,
    finding.revision,
  );
  const policies = useReading(
    request,
    "query.workflow_improvement",
    { project_id: target, view: "policies", limit: 100 },
    open,
  );
  const accepting: Row[] = (policies.value?.items || []).filter(
    (row: Row) => row.enabled && row.matching?.sources?.includes("finding"),
  );
  const issue = detail.value?.repair;
  return (
    <details onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>转交修复</summary>
      <ActionForm
        className="form-grid"
        onSubmit={async (event) => {
          event.preventDefault();
          const policy = accepting.find(
            (row) =>
              row.policy_id ===
              new FormData(event.currentTarget as HTMLFormElement).get(
                "policy",
              ),
          );
          if (!policy || !issue) return;
          setError("");
          try {
            const receipt = await request("workflow.improvement.experience", {
              project_id: target,
              command_id: crypto.randomUUID(),
              target: policy.policy_id,
              expected_revision: policy.revision,
              payload: { repair: issue },
            });
            await send(finding, {
              action: "hand_over",
              project_id: target,
              request_id: receipt.request_id,
              digest: issue.digest,
            });
          } catch (failure) {
            setError(String(failure));
          }
        }}
      >
        <p>
          对方项目只收到脱敏后的问题说明和证据，按它自己的授权改源码，交付到分支为止。合并、发布和重启仍由人决定。
        </p>
        <label>
          持有源码的项目
          <input
            required
            defaultValue={projectId}
            onBlur={(event) => setTarget(event.target.value.trim())}
          />
        </label>
        <label>
          接收策略
          <select name="policy" required key={target + accepting.length}>
            {accepting.map((row) => (
              <option key={row.policy_id} value={row.policy_id}>
                {row.policy_id} · 版本 {row.revision}
              </option>
            ))}
          </select>
        </label>
        {policies.value && !accepting.length && (
          <p role="status">该项目没有启用接收问题的源码交付策略。</p>
        )}
        {(policies.error || detail.error || error) && (
          <p role="alert">{policies.error || detail.error || error}</p>
        )}
        {issue && (
          <details>
            <summary>核对转交内容</summary>
            <pre>{JSON.stringify(issue.issue, null, 2)}</pre>
          </details>
        )}
        <ActionButton type="submit" disabled={!issue || !accepting.length}>
          确认转交
        </ActionButton>
      </ActionForm>
    </details>
  );
}

/** A draft worded by the diagnosis. It is kept, and offered to the agent, only as a person words it. */
function Learn({
  request,
  projectId,
  finding,
  send,
}: {
  request: Request;
  projectId: string;
  finding: Row;
  send: Send;
}) {
  const [open, setOpen] = useState(false);
  const detail = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "finding", id: finding.id },
    open,
    finding.revision,
  );
  const draft = detail.value?.lesson;
  return (
    <details onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>形成经验教训</summary>
      {detail.error && <p role="alert">{detail.error}</p>}
      {draft?.reason && <p role="status">{draft.reason}</p>}
      {draft && !draft.reason && (
        <ActionForm
          className="form-grid"
          onSubmit={(event) => {
            event.preventDefault();
            const form = new FormData(event.currentTarget);
            void send(finding, {
              action: "learn",
              title: String(form.get("title")).trim(),
              lesson: String(form.get("lesson")).trim(),
            });
          }}
        >
          <p>
            确认后，{draft.agent_ref}{" "}
            在本项目的同类任务里会读到它。这里只写做法，业务验收规则请写进需求。
          </p>
          <label>
            标题
            <input required name="title" defaultValue={draft.title} />
          </label>
          <label>
            教训
            <textarea required name="lesson" defaultValue={draft.lesson} />
          </label>
          <ActionButton type="submit">确认启用</ActionButton>
        </ActionForm>
      )}
    </details>
  );
}

/** The step that went wrong as a workflow of its own, with its frozen inputs as a first case.
 * An evaluation policy can then compare the old and the new method on it. */
function Replay({
  request,
  projectId,
  id,
}: {
  request: Request;
  projectId: string;
  id: string;
}) {
  const [open, setOpen] = useState(false);
  const read = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "replay", id },
    open,
  );
  const view = read.value;
  return (
    <details onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>只重放这一步</summary>
      {read.error && <p role="alert">{read.error}</p>}
      {view && !view.replayable && <p role="status">不能重放：{view.reason}</p>}
      {view?.replayable && (
        <>
          <p>
            步骤 {view.step}{" "}
            可以只凭冻结输入重跑，只读，不影响业务。把下面的流程登记为评测流程，再加入
            {view.still_needed.join("和")}，即可比较改前与改后。
          </p>
          <details>
            <summary>单步流程</summary>
            <pre>{JSON.stringify(view.document, null, 2)}</pre>
          </details>
          <details>
            <summary>原问题用例</summary>
            <pre>{JSON.stringify(view.case, null, 2)}</pre>
          </details>
        </>
      )}
    </details>
  );
}

/** Where the repair of a finding stands, and the steps only a person can take. */
function Repair({
  finding,
  send,
  allowed,
}: {
  finding: Row;
  send: Send;
  allowed: boolean;
}) {
  const { status, repair, repairs } = finding.data;
  const past: Row[] = repairs || [];
  return (
    <>
      {past.map((row) => (
        <p key={row.round}>
          第 {row.round} 次修复（{row.version}）没有根治，
          {time(row.recurred_at)} 再次出现
        </p>
      ))}
      {repair && (
        <p>
          {repair.lesson_id ? (
            <>经验教训 {repair.lesson_id}</>
          ) : (
            <>
              修复请求 {repair.request_id}，项目 {repair.project_id}
            </>
          )}
          {repair.version && (
            <>
              {" "}
              · 版本 {repair.version}，{time(repair.deployed_at)} 上线，之后正常{" "}
              {repair.clean || 0} 次
            </>
          )}
          {repair.closed && <> · 人工结束：{repair.closed.reason}</>}
        </p>
      )}
      {allowed && status === "repairing" && (
        <ActionForm
          className="actions"
          onSubmit={(event) => {
            event.preventDefault();
            const form = new FormData(event.currentTarget);
            void send(finding, {
              action: "deployed",
              version: String(form.get("version")).trim(),
            });
          }}
        >
          <label>
            修复所在的版本或提交
            <input required name="version" maxLength={256} />
          </label>
          <ActionButton type="submit">已上线，开始观察</ActionButton>
        </ActionForm>
      )}
      {allowed && (status === "repairing" || status === "watching") && (
        <ActionForm
          className="actions"
          onSubmit={(event) => {
            event.preventDefault();
            const form = new FormData(event.currentTarget);
            void send(finding, {
              action: "close",
              reason: String(form.get("reason")).trim(),
            });
          }}
        >
          <label>
            结束理由
            <input required name="reason" maxLength={600} />
          </label>
          <ActionButton type="submit">结束观察</ActionButton>
        </ActionForm>
      )}
    </>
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
          <Repair
            finding={{ id, revision: version, data }}
            send={send}
            allowed={allowed}
          />
          {allowed &&
            data.status === "classified" &&
            data.disposition === "repair" &&
            ["platform", "process"].includes(data.category) && (
              <HandOver
                request={request}
                projectId={projectId}
                finding={{ id, revision: version, data }}
                send={send}
              />
            )}
          {allowed &&
            data.status === "classified" &&
            data.disposition === "repair" &&
            data.category === "agent" && (
              <Learn
                request={request}
                projectId={projectId}
                finding={{ id, revision: version, data }}
                send={send}
              />
            )}
          {data.category !== "platform" && data.category !== "external" && (
            <Replay request={request} projectId={projectId} id={id} />
          )}
          {allowed &&
            !["diagnosing", "repairing", "watching"].includes(data.status) && (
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
