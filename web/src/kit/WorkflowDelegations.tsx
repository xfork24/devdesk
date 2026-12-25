import { useContext, useEffect, useState } from "react";
import { DomainProvider } from "../sdk/context";
import {
  delegationParty,
  recordText,
  useDelegationRecords,
  type RecordRow,
  type Submit,
  type DelegationOptions,
  type LinkedTicket,
} from "./work-delegations";
import type { Request } from "../sdk/rpc-types";
import type { MaterialRef } from "../sdk/materials";
import { standaloneRequest } from "../sdk/workbench-request";
import { WorkPager } from "./WorkPager";
import { MaterialPicker } from "./MaterialPicker";
import "./manager-page.css";

const labels: Record<string, string> = {
  offered: "已提出",
  received: "待受理",
  ready: "待启动",
  running: "执行中",
  blocked: "受阻",
  waiting_input: "待补充",
  answer_pending: "答复待应用",
  reported: "待签收",
  accepted: "已签收",
  cancelling: "取消中",
  cancelled: "已取消",
  rejected: "已拒绝",
  failed: "失败",
  expired: "已过期",
};
type Entry = {
  name: string;
  type_ref: string;
  workflow_ref: string;
  sources: string[];
  automatic: boolean;
  origin_field?: string | null;
  result_ports: string[];
  /** internal: both teams belong to this operator; external: another organization. */
  trust?: "internal" | "external";
};
function words(input: string) {
  return [...new Set(input.split(/[,，\s]+/).filter(Boolean))];
}

function Register({
  rows,
  submit,
  busy,
  inline,
}: {
  inline?: boolean;
  rows: RecordRow[];
  submit: Submit;
  busy: boolean;
}) {
  const [editing, setEditing] = useState<RecordRow>();
  const [index, setPage] = useState(0);
  const page = Math.min(index, Math.max(0, Math.ceil(rows.length / 10) - 1));
  const initial = editing?.value as Entry | undefined;
  return (
    <details open={inline}>
      <summary>接单入口（{rows.length}）</summary>
      <p>
        只有当其他项目要把工作委托给本项目时才需要设置：登记本项目接哪类工作、用哪个流程承接、允许哪些项目发来，以及是否自动受理。
        {rows.length === 0 &&
          "目前没有入口，本项目不接收其他项目的委托，自身的工作不受影响。"}
      </p>
      {rows.slice(page * 10, page * 10 + 10).map((row) => (
        <p key={row.key}>
          {row.value.name} · {row.value.automatic ? "自动受理" : "人工受理"} ·{" "}
          {row.value.workflow_ref}
          <button type="button" disabled={busy} onClick={() => setEditing(row)}>
            编辑
          </button>
        </p>
      ))}
      <WorkPager
        label="入口"
        page={page}
        count={Math.ceil(rows.length / 10)}
        change={setPage}
      />
      <form
        key={editing?.key ?? "new"}
        onSubmit={(event) => {
          event.preventDefault();
          const data = new FormData(event.currentTarget);
          const text = (key: string) => String(data.get(key) ?? "").trim();
          const entry: Entry = {
            name: text("name"),
            type_ref: text("type_ref"),
            workflow_ref: text("workflow_ref"),
            sources: words(text("sources")),
            automatic: data.has("automatic"),
            result_ports: words(text("ports")),
            origin_field: text("origin_field") || null,
            trust: text("trust") === "internal" ? "internal" : "external",
          };
          const form = event.currentTarget;
          void submit("publish", {
            entry,
            expected_revision: editing?.revision ?? 0,
          }).then((ok) => {
            if (ok) {
              form.reset();
              setEditing(undefined);
            }
          });
        }}
      >
        <fieldset disabled={busy}>
          <legend>{initial ? "修改接单入口" : "登记接单入口"}</legend>
          <label>
            入口名称
            <input
              name="name"
              defaultValue={initial?.name}
              readOnly={!!editing}
              required
              maxLength={128}
            />
          </label>
          <label>
            工作类型引用
            <input name="type_ref" defaultValue={initial?.type_ref} required />
          </label>
          <label>
            工作流引用
            <input
              name="workflow_ref"
              defaultValue={initial?.workflow_ref}
              required
            />
          </label>
          <label>
            允许的来源项目 ID（逗号分隔）
            <input
              name="sources"
              defaultValue={initial?.sources.join(", ")}
              required
            />
          </label>
          <label>
            返回端口（逗号分隔）
            <input
              name="ports"
              defaultValue={initial?.result_ports?.join(", ") ?? "result"}
            />
          </label>
          <label>
            来源字段（可选）
            <input
              name="origin_field"
              defaultValue={initial?.origin_field ?? ""}
            />
          </label>
          <label>
            证据信任
            <select name="trust" defaultValue={initial?.trust ?? "external"}>
              <option value="external">
                外部组织：只认 Host 签发并绑定平台的证据
              </option>
              <option value="internal">本运营方内部：直接引用对方证据</option>
            </select>
          </label>
          <label>
            <input
              type="checkbox"
              name="automatic"
              defaultChecked={initial?.automatic}
            />
            自动受理授权来源
          </label>
          <button type="submit">保存入口</button>
          {editing && (
            <button type="button" onClick={() => setEditing(undefined)}>
              取消编辑
            </button>
          )}
        </fieldset>
      </form>
    </details>
  );
}

type ReadOriginal = ReturnType<typeof useDelegationRecords>["original"];

function OriginalRecord({
  row,
  incoming,
  read,
}: {
  row: RecordRow;
  incoming: boolean;
  read: ReadOriginal;
}) {
  const [open, setOpen] = useState(false);
  return (
    <details onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>原始委托与记录</summary>
      {open && (
        <OriginalText
          key={row.revision}
          load={() => read(row, incoming).then(recordText)}
        />
      )}
    </details>
  );
}

function OriginalText({ load }: { load: () => Promise<string> }) {
  const [text, setText] = useState("");
  const [error, setError] = useState("");
  // The caller remounts this for each opened revision, so one read is enough.
  const [start] = useState(() => load);
  useEffect(() => {
    let current = true;
    start().then(
      (value) => current && setText(value),
      (failure) => current && setError(String(failure)),
    );
    return () => {
      current = false;
    };
  }, [start]);
  if (error) return <p role="alert">读取原始记录失败 · {error}</p>;
  return text ? <pre>{text}</pre> : <p role="status">正在读取原始记录…</p>;
}

function Ticket({
  row,
  incoming,
  projectId,
  submit,
  original,
  busy,
  names,
}: {
  row: RecordRow;
  incoming: boolean;
  projectId: string;
  submit: Submit;
  original: ReadOriginal;
  busy: boolean;
  names?: ReadonlyMap<string, string>;
}) {
  const [reason, setReason] = useState("");
  const [input, setInput] = useState("");
  const [intent, setIntent] = useState("");
  const signed = !!row.value.source_basis?.confirmation_id;
  const change = signed && intent === "change_requirements";
  const [files, setFiles] = useState<MaterialRef[]>([]);
  const [uploading, setUploading] = useState(false);
  const value = row.value;
  const service = !!value.service_origin;
  const canCancel =
    !incoming &&
    (["offered", "received", "blocked", "running", "waiting_input"].includes(
      value.status,
    ) ||
      (service &&
        ["answer_pending", "failed", "reported"].includes(value.status)));
  const canAccept = incoming && value.status === "received";
  const canResume =
    !incoming && value.status === "failed" && value.report?.status === "failed";
  const details = { delegation_id: value.id, expected_revision: row.revision };
  return (
    <article>
      <h4>
        {value.request?.entry} · {labels[value.status] ?? value.status}
      </h4>
      <p>
        {incoming ? "委托方" : "接收方"}{" "}
        {delegationParty({ row, incoming }, names)}
        {" · 项目编号 "}
        {incoming ? value.source : value.request?.destination}
      </p>
      {value.deadline && (
        <p>截止 {new Date(value.deadline).toLocaleString()}</p>
      )}
      {service && typeof value.progress?.stage === "string" && (
        <p>服务进度 · {value.progress.stage}</p>
      )}
      {service && value.stop_receipt?.stopped && (
        <p>
          {value.stop_receipt.delivery === "not_started"
            ? "已在受理前撤销"
            : value.stop_receipt.status === "completed"
              ? "撤销时服务已完成，结果未签收"
              : "已核实受托服务停止"}
        </p>
      )}
      {(value.diagnostic || value.reason) && (
        <p role="status">
          {value.diagnostic === "target_failed"
            ? "受托步骤失败，正在等待原团队恢复或取消。"
            : value.diagnostic || value.reason}
        </p>
      )}
      {value.report && (
        <details open={value.status === "reported"}>
          <summary>执行回报</summary>
          <pre>{recordText(value.report)}</pre>
        </details>
      )}
      <OriginalRecord row={row} incoming={incoming} read={original} />
      {canAccept && (
        <button
          type="button"
          disabled={busy}
          onClick={() => void submit("accept", details)}
        >
          受理委托
        </button>
      )}
      {!incoming && value.status === "waiting_input" && value.question && (
        <>
          <p>{value.question.text}</p>
          {signed && (
            <label>
              本次答复的影响
              <select
                value={intent}
                onChange={(event) => setIntent(event.target.value)}
              >
                <option value="">请选择</option>
                <option value="supplement">补充事实，已确认的规则不变</option>
                <option value="change_requirements">
                  修改规则，停止原委托并重新确认需求
                </option>
              </select>
            </label>
          )}
          {change && (
            <p>
              本次答复留在接入项目，原受托工作将停止。由分析师复核新口径并重新提交需求确认后，才能重新委托。
            </p>
          )}
          <label>
            补充答复
            <textarea
              value={input}
              maxLength={8192}
              onChange={(e) => setInput(e.target.value)}
            />
          </label>
          {!service && (
            <MaterialPicker
              projectId={projectId}
              value={files}
              purpose="delegation-answer"
              onChange={setFiles}
              onBusyChange={setUploading}
              disabled={busy}
            />
          )}
          <button
            type="button"
            disabled={busy || uploading || !input.trim() || (signed && !intent)}
            onClick={() =>
              void submit("answer", {
                ...details,
                question_id: value.question.id,
                intent: signed ? intent : "supplement",
                input,
                materials: files,
              })
            }
          >
            {change ? "停止旧委托并申请变更" : "提交答复"}
          </button>
        </>
      )}
      {!incoming && value.change_request && (
        <div>
          <p>业务变更已登记，原委托不能继续交付。</p>
          <p>{value.change_request.input}</p>
          {value.superseded_report && (
            <p>旧工作已完成，结果已留档，请核对可能已生效的操作。</p>
          )}
        </div>
      )}
      {!incoming && value.status === "reported" && (
        <button
          type="button"
          disabled={busy || !value.report_digest}
          onClick={() =>
            void submit("review", {
              ...details,
              report_digest: value.report_digest,
            })
          }
        >
          签收本次结果
        </button>
      )}
      {canResume && (
        <details>
          <summary>续接原委托</summary>
          <p>
            受托项目恢复同一次执行后，可继续接收回报。不会重建任务或重复发送资料。
          </p>
          <label>
            核对依据
            <input
              value={reason}
              maxLength={1024}
              onChange={(e) => setReason(e.target.value)}
            />
          </label>
          <button
            type="button"
            disabled={busy || !reason.trim()}
            onClick={() => void submit("resume", { ...details, reason })}
          >
            恢复接收回报
          </button>
        </details>
      )}
      {(canAccept || canCancel) && (
        <details>
          <summary>{canCancel ? "取消委托" : "拒绝委托"}</summary>
          <label>
            原因
            <input
              value={reason}
              maxLength={1024}
              onChange={(e) => setReason(e.target.value)}
            />
          </label>
          <button
            type="button"
            disabled={busy || uploading || !reason.trim()}
            onClick={() =>
              void submit(canCancel ? "cancel" : "reject", {
                ...details,
                reason,
              })
            }
          >
            {canCancel ? "确认取消委托" : "确认拒绝委托"}
          </button>
        </details>
      )}
    </article>
  );
}

function Panel(options: DelegationOptions) {
  const { root, questionsOnly, projectId } = options;
  const { rows, error, notice, busy, submit, original, reload } =
    useDelegationRecords(options);
  if (questionsOnly && !rows?.sent.length && !error && !notice) return null;
  const views: ("received" | "sent")[] = root ? ["sent"] : ["received", "sent"];
  return (
    <>
      <button type="button" disabled={busy} onClick={reload}>
        刷新委托
      </button>
      {error && <p role="alert">{error}</p>}
      {notice && <p role="status">{notice}</p>}
      {rows ? (
        <>
          {!root && (
            <Register rows={rows.entries} submit={submit} busy={busy} />
          )}
          {views.map((view) => (
            <section key={view}>
              <h3>
                {questionsOnly
                  ? "研发需要补充的资料"
                  : view === "received"
                    ? "收到的委托"
                    : "发出的委托"}
                （{rows[view].length}）
              </h3>
              {rows[view].map((row) => (
                <Ticket
                  key={row.key + ":" + (row.value.question?.id ?? "")}
                  row={row}
                  incoming={view === "received"}
                  projectId={projectId}
                  submit={submit}
                  original={original}
                  busy={busy}
                />
              ))}
            </section>
          ))}
        </>
      ) : (
        !error && <p role="status">正在读取委托…</p>
      )}
    </>
  );
}

/** Lazy so an unrelated workbench view does not poll every project. */
export function WorkflowDelegations({
  projectId,
  request,
  root,
  questionsOnly,
}: {
  projectId: string;
  request?: Request;
  root?: string;
  questionsOnly?: boolean;
}) {
  const context = useContext(DomainProvider);
  const [open, setOpen] = useState(false);
  if (!projectId) return null;
  const panel = (
    <Panel
      key={root ?? projectId}
      projectId={projectId}
      request={request ?? context?.request ?? standaloneRequest}
      root={root}
      questionsOnly={questionsOnly}
    />
  );
  if (questionsOnly) return root ? panel : null;
  return (
    <details
      // Within the page of one matter it is a part like the others around it.
      className={`workflow-delegations${root ? " manager-section" : ""}`}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>
        <strong>跨项目委托与待办</strong>
      </summary>
      {open &&
        (root ? <div className="manager-section-body">{panel}</div> : panel)}
    </details>
  );
}

type InlineProps = {
  state: ReturnType<typeof useDelegationRecords>;
  projectId: string;
};
export function WorkRegistration({ state, projectId }: InlineProps) {
  return state.rows ? (
    <Register
      inline
      key={projectId}
      rows={state.rows.entries}
      submit={state.submit}
      busy={state.busy}
    />
  ) : null;
}

export function WorkTickets({
  state,
  projectId,
  tickets,
  names,
}: InlineProps & {
  tickets: LinkedTicket[];
  names?: ReadonlyMap<string, string>;
}) {
  const [page, setPage] = useState(0);
  const current = Math.min(
    page,
    Math.max(0, Math.ceil(tickets.length / 5) - 1),
  );
  return (
    <div className="work-tickets">
      {tickets.slice(current * 5, current * 5 + 5).map(({ row, incoming }) => {
        const { value } = row;
        return (
          <details
            key={row.key + ":" + (value.question?.id ?? "")}
            className="work-ticket"
          >
            <summary>
              <span className="work-tag">{incoming ? "受托" : "委托"}</span>
              <span>
                {incoming ? "来自" : "发往"}{" "}
                {delegationParty({ row, incoming }, names)}
              </span>
              <strong>{labels[value.status] ?? value.status}</strong>
            </summary>
            <Ticket
              row={row}
              incoming={incoming}
              projectId={projectId}
              submit={state.submit}
              original={state.original}
              busy={state.busy}
              names={names}
            />
          </details>
        );
      })}
      <WorkPager
        label="委托"
        page={current}
        count={Math.ceil(tickets.length / 5)}
        change={setPage}
      />
    </div>
  );
}
