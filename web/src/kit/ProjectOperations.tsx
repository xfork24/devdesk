import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { bindMaterialScope } from "../sdk/materials";
import { WorkflowDelegations } from "./WorkflowDelegations";
import { ActionButton, ActionSelect } from "../sdk/ActionFeedback";
import type { DomainRoute } from "../sdk/context";
import { RpcError, type Row, type Request } from "../sdk/rpc-types";
import { AgentMessages } from "./AgentMessages";
import { ReadState } from "./reading";
import { useReading } from "./reading-state";
import { WorkflowInstanceView } from "./WorkflowInstanceView";

const query = "query.project_workflow_summary";
const modes: Record<string, string> = {
  manual: "人工控制",
  rust: "内核自动",
  agent: "按工作流调度",
  agent_auto: "全自动调度",
};
const alertNames: Record<string, string> = {
  queue_stalled: "等待派发超过十分钟",
  lease_expired: "调度授权已到期",
  effect_unknown: "外部效果仍待核对",
  deadline_elapsed: "步骤已超时",
  cost_incomplete: "费用记录不全",
};
const date = (t: number) =>
  new Date(t).toLocaleString("zh-CN", { hour12: false });
const groups = [
  "全部",
  "我的决定",
  "等待决定",
  "正在推进",
  "受阻",
  "已交付",
  "已取消",
];
function group(task: Row) {
  if (task.pending)
    return task.decisions.some(
      (d: Row) => d.can_decide || d.can_delegate || d.can_revoke,
    )
      ? "我的决定"
      : "等待决定";
  if (task.status === "completed" && task.completion_id) return "已交付";
  if (task.status === "cancelled") return "已取消";
  if (
    task.paused ||
    task.alerts?.some((id: string) => id !== "cost_incomplete") ||
    task.status === "failed" ||
    task.steps?.some((s: Row) =>
      [
        "failed",
        "waiting_input",
        "waiting_confirmation",
        "needs_reconciliation",
      ].includes(s.status),
    )
  )
    return "受阻";
  return "正在推进";
}
function nextAction(task: Row) {
  const step =
    task.steps?.find((s: Row) =>
      [
        "failed",
        "waiting_input",
        "waiting_confirmation",
        "needs_reconciliation",
      ].includes(s.status),
    ) || task.steps?.find((s: Row) => s.status === "running");
  const responsible =
    step?.agent ||
    task.controllers?.find((c: Row) => c.status === "active")?.role;
  if (group(task) === "等待决定") return "等待授权人员作出决定";
  if (task.pending) return `请核对 ${task.pending} 项决定`;
  if (task.paused) return "工作已暂停，请负责人核对后恢复";
  if (task.alerts?.includes("effect_unknown"))
    return "请先核对外部结果，再决定是否重试";
  if (task.status === "completed")
    return task.completion_id ? "工作流已验收" : "等待核对完成记录";
  if (task.status === "cancelled") return "工作已取消";
  return (
    [responsible, step?.step, step?.reason].filter(Boolean).join(" · ") ||
    "等待调度进展"
  );
}

type Props = {
  request: Request;
  projectId: string;
  route: DomainRoute;
  identity: Row;
};
type Draft = {
  revision: number;
  reason: string;
  delegate?: string;
  until?: string;
};
const permitted = (identity: Row, action: string) =>
  identity.operator || identity.actions?.includes(action);

export function ProjectOperations({
  request,
  projectId,
  route,
  identity,
}: Props) {
  const [drafts, setDrafts] = useState<Record<string, Draft>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const attempts = useRef(new Map<string, string>());
  const category = groups.find((x) => x === route.params.group) || groups[0];
  const root = route.params.root;
  const offset = Number(route.params.offset || 0);
  const list = useReading(
    request,
    query,
    {
      project_id: projectId,
      view: "operations",
      limit: 20,
      ...(offset ? { offset, snapshot: Number(route.params.snapshot) } : {}),
      ...(root
        ? { offset: 0, snapshot: undefined, root_instance_id: root }
        : {}),
    },
    true,
  );
  const reset = () =>
    route.replace({ root: null, offset: null, snapshot: null });
  const visible = (list.value?.tasks || []).filter(
    (t: Row) => root || category === "全部" || group(t) === category,
  );
  const refresh = async () => {
    list.retry();
  };
  const submit = async (
    method: string,
    target: string,
    revision: number,
    payload: Row,
  ) => {
    const key = JSON.stringify({ method, target, revision, payload });
    if (!attempts.current.has(key))
      attempts.current.set(key, crypto.randomUUID());
    setBusy(true);
    setNotice("");
    setError("");
    try {
      await request(method, {
        project_id: projectId,
        target,
        expected_revision: revision,
        payload,
        command_id: attempts.current.get(key),
      });
      attempts.current.delete(key);
      setDrafts((prev) => {
        const next = { ...prev };
        delete next[target];
        return next;
      });
      setNotice("已记录，请查看最新进度。");
      await refresh();
    } catch (e) {
      setError(String(e));
      if (e instanceof RpcError && e.code === "revision_conflict")
        await refresh();
    } finally {
      setBusy(false);
    }
  };
  const open = (id: string | null) => {
    setError("");
    setNotice("");
    route.push({ root: id });
  };
  return (
    <section className="operations-board" aria-label="项目工作">
      <div className="actions operations-controls">
        {root ? (
          <ActionButton onClick={() => open(null)}>返回工作列表</ActionButton>
        ) : (
          <label>
            本页筛选
            <ActionSelect
              value={category}
              onChange={(e) => route.replace({ group: e.currentTarget.value })}
            >
              {groups.map((g) => (
                <option key={g}>{g}</option>
              ))}
            </ActionSelect>
          </label>
        )}
        <ActionButton disabled={busy || list.loading} onClick={list.retry}>
          刷新工作
        </ActionButton>
      </div>
      {error && <p role="alert">{error}</p>}
      {notice && <p role="status">{notice}</p>}
      <ReadState {...list} />
      {list.error && offset > 0 && (
        <ActionButton onClick={reset}>读取最新首页</ActionButton>
      )}
      {list.value && !visible.length && (
        <p role="status">
          {root ? "这项工作已处理或当前身份不再可见。" : "本页没有匹配的工作。"}
        </p>
      )}
      {visible.map((task: Row) => (
        <article className="panel" key={task.root_instance_id}>
          <div className="panel-heading">
            {root ? (
              <h2>{task.title}</h2>
            ) : (
              <ActionButton onClick={() => open(task.root_instance_id)}>
                {task.title}
              </ActionButton>
            )}
            <span>
              {group(task)}
              {task.mode && ` · ${modes[task.mode] || task.mode}`}
            </span>
          </div>
          <p>
            {nextAction(task)}
            {task.deadline && ` · 截止 ${date(task.deadline)}`}
          </p>
          {task.alerts?.length > 0 && (
            <p className="notice">
              {task.alerts.map((a: string) => alertNames[a] || a).join(" · ")}
            </p>
          )}
          {root && (
            <>
              <p>
                工作编号 {task.root_instance_id}
                {task.owner_id && ` · 对象 ${task.owner_id}`}
              </p>
              {task.decisions
                .filter((d: Row) => d.status === "pending")
                .map((d: Row) => (
                  <Decision
                    key={d.id}
                    decision={d}
                    busy={busy}
                    authorized={permitted(
                      identity,
                      "workflow.decision.resolve",
                    )}
                    draft={drafts[d.id] || { revision: d.revision, reason: "" }}
                    write={(draft) =>
                      setDrafts((prev) => ({ ...prev, [d.id]: draft }))
                    }
                    resolve={(revision, payload) =>
                      void submit(
                        "workflow.decision.resolve",
                        d.id,
                        revision,
                        payload,
                      )
                    }
                  />
                ))}
              {task.mode && (
                <Evidence
                  {...{ task, request, projectId, identity, refresh }}
                />
              )}
              {!["completed", "cancelled"].includes(task.status) &&
                task.mode &&
                permitted(
                  identity,
                  task.paused ? "workflow.resume" : "workflow.pause",
                ) && (
                  <ActionButton
                    disabled={busy}
                    onClick={() =>
                      void submit(
                        task.paused ? "workflow.resume" : "workflow.pause",
                        task.root_instance_id,
                        task.revision,
                        {
                          plan_revision_id: task.plan_revision_id,
                          control_version: task.control_version,
                        },
                      )
                    }
                  >
                    {task.paused ? "恢复工作" : "暂停工作"}
                  </ActionButton>
                )}
            </>
          )}
        </article>
      ))}
      {!root && (
        <div className="actions">
          {offset > 0 && (
            <ActionButton
              onClick={() =>
                route.push({ offset: String(Math.max(0, offset - 20)) })
              }
            >
              上一页工作
            </ActionButton>
          )}
          {list.value?.next_offset != null && (
            <ActionButton
              onClick={() =>
                route.push({
                  offset: String(list.value?.next_offset),
                  snapshot: String(list.value?.snapshot),
                })
              }
            >
              下一页工作
            </ActionButton>
          )}
        </div>
      )}
    </section>
  );
}

function Decision({
  decision: d,
  busy,
  authorized,
  draft,
  write,
  resolve,
}: {
  decision: Row;
  busy: boolean;
  authorized: boolean;
  draft: Draft;
  write: (value: Draft) => void;
  resolve: (revision: number, payload: Row) => void;
}) {
  const stale = draft.revision !== d.revision;
  const reason = draft.reason.trim();
  const disabled = busy || stale || !reason;
  const send = (payload: Row) =>
    resolve(draft.revision, { ...payload, reason });
  const until = new Date(draft.until || "").getTime();
  const person = draft.delegate?.trim();
  const mayTransfer = d.can_delegate && !d.requires_escalation;
  return (
    <section aria-label="待处理决定">
      <h3>{d.reason}</h3>
      <p>
        {d.operation} · 计划 {d.plan_revision_id} · 决定 {d.id} / {d.revision}
      </p>
      <p>
        已签 {d.approvals ?? 0} / {d.minimum_approvals ?? 1}
        {d.decision_deadline && ` · 截止 ${date(d.decision_deadline)}`}
        {d.escalation && ` · 超时交给 ${d.escalation}`}
      </p>
      {d.requires_escalation && (
        <p role="alert">已超过决定期限，仅允许退回。</p>
      )}
      {d.delegated_to && (
        <p>
          {d.delegated_by} 已转交给 {d.delegated_to}，有效至{" "}
          {date(d.delegate_until)}。
        </p>
      )}
      {!authorized || !(d.can_decide || mayTransfer || d.can_revoke) ? (
        <p>当前身份只能查看此项，等待有权人员处理。</p>
      ) : (
        <>
          <label>
            决定理由
            <textarea
              disabled={busy}
              value={draft.reason}
              onChange={(e) =>
                write({ ...draft, reason: e.currentTarget.value })
              }
            />
          </label>
          {stale && (
            <p role="alert">
              原决定已变化，已保留您的理由，请核对后再提交。
              <ActionButton
                onClick={() => write({ ...draft, revision: d.revision })}
              >
                已核对新版本
              </ActionButton>
            </p>
          )}
          <div className="actions">
            {d.can_decide && (
              <ActionButton
                disabled={disabled}
                onClick={() => send({ approved: false })}
              >
                {d.requires_escalation ? "退回" : "拒绝"}
              </ActionButton>
            )}
            {d.can_decide && !d.requires_escalation && (
              <ActionButton
                disabled={disabled}
                onClick={() => send({ approved: true })}
              >
                批准
              </ActionButton>
            )}
            {d.can_revoke && !d.requires_escalation && (
              <ActionButton
                disabled={disabled}
                onClick={() => send({ revoke_delegation: true })}
              >
                撤回代理
              </ActionButton>
            )}
          </div>
          {mayTransfer && (
            <details>
              <summary>转交独立审批人</summary>
              <p>
                受托人须在任且未占用其他席位，代理期限最长一天，不能晚于决定截止时间。
              </p>
              <label>
                受托人编号
                <input
                  disabled={busy}
                  value={draft.delegate || ""}
                  onChange={(e) =>
                    write({ ...draft, delegate: e.currentTarget.value })
                  }
                />
              </label>
              <label>
                代理截止时间
                <input
                  type="datetime-local"
                  disabled={busy}
                  value={draft.until || ""}
                  onChange={(e) =>
                    write({ ...draft, until: e.currentTarget.value })
                  }
                />
              </label>
              <ActionButton
                disabled={
                  disabled ||
                  !person ||
                  !Number.isFinite(until) ||
                  (d.decision_deadline != null && until > d.decision_deadline)
                }
                onClick={() =>
                  send({ delegate_to: person, delegate_until: until })
                }
              >
                确认转交
              </ActionButton>
            </details>
          )}
        </>
      )}
    </section>
  );
}

function Evidence({
  task,
  request,
  projectId,
  identity,
  refresh,
}: Omit<Props, "route"> & { task: Row; refresh: () => Promise<void> }) {
  const [expanded, setExpanded] = useState(false);
  const totals = task.usage?.scope_totals;
  return (
    <>
      <p>
        计划版本 {task.plan_revision_id} ·{" "}
        {task.created_at && date(task.created_at)} 开始
      </p>
      {task.truncated?.length > 0 && (
        <p role="status">当前只展示部分明细，请按执行编号核对原件。</p>
      )}
      {task.changes?.map((change: Row) => (
        <details key={change.id}>
          <summary>计划调整 · {change.reason}</summary>
          <p>
            {change.status} · {change.plan_revision_id}
          </p>
          <pre>{JSON.stringify(change.affected, null, 2)}</pre>
        </details>
      ))}
      {task.controllers?.map((c: Row) => (
        <div key={c.id}>
          <p>
            调度者 {c.role} · 第 {c.epoch} 代 · {c.state || c.status}
          </p>
          {c.session_id && permitted(identity, "query.agent_messages") && (
            <AgentMessages
              request={request}
              project={projectId}
              session={{ id: c.session_id, revision: c.epoch }}
              name={(id) => id}
              locate={(session, turn) =>
                window.location.assign(
                  `/?view=core&tab=discussion&project_id=${encodeURIComponent(projectId)}&session_id=${encodeURIComponent(session)}&turn_id=${encodeURIComponent(turn)}`,
                )
              }
            />
          )}
        </div>
      ))}
      {task.peer && (
        <details>
          <summary>跨团队委托</summary>
          <pre>{JSON.stringify(task.peer, null, 2)}</pre>
        </details>
      )}
      {totals && (
        <details>
          <summary>
            用量与等待 · {totals.turn_count} 轮 ·{" "}
            {task.usage.complete ? "已估价" : "计价缺测"}
          </summary>
          <p>
            已观测 {totals.observed_calls} 次调用 · 已知 {totals.known_tokens}{" "}
            tokens · 缺价或用量不全 {totals.unknown_cost_turns} 轮
          </p>
          <p>
            等待 {task.wait_ms == null ? "区间不完整" : `${task.wait_ms} 毫秒`}{" "}
            · 工作流验收{" "}
            {task.delivery_ms == null ? "暂无" : `${task.delivery_ms} 毫秒`}
          </p>
          {Object.entries(totals.known_micros_by_currency || {}).map(
            ([currency, v]) => (
              <p key={currency}>
                已知估算 {Number(v) / 1e6} {currency}
              </p>
            ),
          )}
          <p>只按冻结的用量与单价复算，实际账单以供应商为准。</p>
          {task.usage.turns.map((turn: Row) => (
            <p key={turn.turn_id}>
              {turn.agent} · {turn.turn_id} ·{" "}
              {turn.unknown_reason || turn.status}
            </p>
          ))}
          {task.usage.next_cursor && <p>仅列出前 50 轮，合计包含全部轮次。</p>}
        </details>
      )}
      <details>
        <summary>执行与决定记录</summary>
        {task.steps.map((step: Row) => (
          <p key={step.id}>
            {step.step} · {step.status} · {step.reason} · {step.id}
          </p>
        ))}
        {task.decisions
          ?.filter((d: Row) => d.status !== "pending")
          .map((d: Row) => (
            <p key={d.id}>
              {d.reason} · {d.status} · {d.approvals} / {d.minimum_approvals} ·{" "}
              {d.decision_ref || d.id}
            </p>
          ))}
        {task.actions?.map((a: Row) => (
          <p key={a.id}>
            {date(a.at)} · {a.operation} · {a.actor} · {a.id}
          </p>
        ))}
      </details>
      {identity.operator && (
        <details onToggle={(e) => setExpanded(e.currentTarget.open)}>
          <summary>步骤处理与原始交付</summary>
          {expanded && (
            <WorkflowInstanceView
              request={request}
              projectId={projectId}
              record={{
                id: task.root_instance_id,
                name: task.title,
                revision: task.revision,
                data: {
                  steps: [],
                  status: task.status,
                  owner_id: task.owner_id,
                  paused: task.paused,
                },
              }}
              refresh={refresh}
            />
          )}
        </details>
      )}
    </>
  );
}

export function OperationsPage({
  request,
  projectId,
  route,
  selectProject,
  domains,
  domainId,
}: Omit<Props, "identity"> & {
  selectProject: (project: string, domainId: string) => void;
  domains: {
    id: string;
    epoch: number;
    goal?: { id: string; title: string };
  }[];
  domainId: string;
}) {
  const [identity, setIdentity] = useState<Row>();
  const [error, setError] = useState("");
  const [page, setPage] = useState(0);
  useEffect(() => {
    const control = new AbortController();
    let timer: number;
    async function read() {
      try {
        const query = projectId
          ? "&project_id=" + encodeURIComponent(projectId)
          : "";
        const res = await fetch("/session/audit?self=1" + query, {
          cache: "no-store",
          signal: control.signal,
        });
        if (!res.ok) throw new Error("会话已过期或任职已撤销，请重新登录。");
        const next = await res.json();
        if (control.signal.aborted) return;
        setIdentity(next);
        setError("");
      } catch (e) {
        if (control.signal.aborted) return;
        setIdentity(undefined);
        setError(String(e));
      }
      timer = window.setTimeout(read, 10000);
    }
    void read();
    return () => {
      control.abort();
      window.clearTimeout(timer);
    };
  }, [projectId]);
  const project = identity?.grant?.project_id || projectId;
  const selected = project ? identity?.domain_id : domainId;
  const scope = domains.find((d) => d.id === selected);
  const epoch = project ? identity?.domain_epoch : scope?.epoch;
  useLayoutEffect(() => {
    if (!project || epoch == null) return;
    const lifetime = new AbortController();
    bindMaterialScope(project, epoch, lifetime.signal);
    return () => lifetime.abort();
  }, [project, epoch]);
  const scoped = useCallback<Request>(
    (method, params, options) =>
      request(
        method,
        epoch == null
          ? params
          : { ...params, domain_id: selected, domain_epoch: epoch },
        options,
      ),
    [epoch, request, selected],
  );
  const directory = useReading(
    scoped,
    "query.project_directory",
    {
      limit: 100,
      project_offset: page,
      ...(epoch != null ? { domain_epoch: epoch } : {}),
    },
    !!identity?.operator,
  );
  if (error)
    return (
      <p role="alert">
        {error} <a href="/">返回登录</a>
      </p>
    );
  if (!identity) return <p role="status">正在核对项目身份…</p>;
  if (!permitted(identity, query))
    return <p role="alert">当前身份没有任务查看权限。</p>;
  return (
    <>
      <header className="page-heading">
        <h1>工作与待办</h1>
      </header>
      {identity.operator ? (
        <div className="actions operations-controls">
          {domains.length > 0 && (
            <label>
              领域范围
              <ActionSelect
                value={selected || ""}
                onChange={(e) => {
                  setPage(0);
                  selectProject("", e.currentTarget.value);
                }}
              >
                <option value="">平台项目</option>
                {domains.map((domain) => (
                  <option key={domain.id} value={domain.id}>
                    {domain.id}
                  </option>
                ))}
              </ActionSelect>
            </label>
          )}
          <label>
            项目范围
            <ActionSelect
              value={project || ""}
              onChange={(e) =>
                selectProject(e.currentTarget.value, selected || "")
              }
            >
              <option value="">请选择项目</option>
              {directory.value?.projects?.map((p: Row) => (
                <option key={p.id} value={p.id}>
                  {p.title || p.id}
                </option>
              ))}
            </ActionSelect>
          </label>
          <ReadState {...directory} />
          {page > 0 && (
            <ActionButton onClick={() => setPage(page - 100)}>
              上一页项目
            </ActionButton>
          )}
          {page + 100 < directory.value?.total_projects && (
            <ActionButton onClick={() => setPage(page + 100)}>
              下一页项目
            </ActionButton>
          )}
          <a href="/?view=core&tab=analysis">与领域业务分析师讨论</a>
          {project && scope?.goal && scope.epoch === epoch && (
            <a
              href={`/?${new URLSearchParams({ domain: scope.id, view: scope.goal.id, project_id: project })}`}
            >
              按目标开始 · {scope.goal.title}
            </a>
          )}
        </div>
      ) : (
        <p>
          {identity.subject_id} ·{" "}
          {identity.membership?.position_id || identity.grant?.role} · 项目{" "}
          {project}
        </p>
      )}
      {project && identity.operator && (
        <WorkflowDelegations
          key={project}
          request={scoped}
          projectId={project}
        />
      )}
      {project && (
        <ProjectOperations
          key={JSON.stringify([
            project,
            identity.subject_id,
            identity.grant,
            identity.membership,
            selected,
            epoch,
          ])}
          {...{ route, identity }}
          request={scoped}
          projectId={project}
        />
      )}
    </>
  );
}
