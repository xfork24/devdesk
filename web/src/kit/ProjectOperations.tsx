import { conversationTime } from "../sdk/conversation-time";
import { displayText } from "../sdk/display-text";
import { group, date } from "./work-status";
import {
  ImprovementExecutionView,
  ImprovementExecutionList,
} from "./ImprovementExecutions";
import { ImprovementWorkspace } from "./ImprovementWorkspace";
import { WorkSummary } from "./WorkSummary";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { bindMaterialScope } from "../sdk/materials";
import { groupDelegations, useDelegationRecords } from "./work-delegations";
import { WorkRegistration, WorkTickets } from "./WorkflowDelegations";
import { OperationsDirectory } from "./OperationsDirectory";
import { WorkPager, WorkItems } from "./WorkPager";
import { ActionButton, ActionSelect } from "../sdk/ActionFeedback";
import type { DomainRoute } from "../sdk/context";
import { RpcError, type Row, type Request } from "../sdk/rpc-types";
import { DiscussionLink, ReadState } from "./reading";
import { WorkflowReader, StandaloneReader } from "./WorkflowReader";
import { useReading } from "./reading-state";
import { WorkflowInstanceView } from "./WorkflowInstanceView";

const query = "query.project_workflow_summary";
const alertNames: Record<string, string> = {
  queue_stalled: "等待派发超过十分钟",
  lease_expired: "调度授权已到期",
  effect_unknown: "未收到外部操作结果",
  deadline_elapsed: "步骤已超时",
  cost_incomplete: "费用记录不全",
};
const pageSize = 10;
const groups = [
  "全部",
  "我的决定",
  "等待决定",
  "正在推进",
  "取消中",
  "受阻",
  "已交付",
  "已取消",
  "委托",
  "代理",
];
type Props = {
  request: Request;
  projectId: string;
  route: DomainRoute;
  identity: Row;
  names?: ReadonlyMap<string, string>;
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
  names,
}: Props) {
  const [drafts, setDrafts] = useState<Record<string, Draft>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const attempts = useRef(new Map<string, string>());
  const category = groups.find((x) => x === route.params.group) || groups[0];
  const root = route.params.root;
  const [related, setRelated] = useState(false);
  const offset = root ? 0 : Math.max(0, Number(route.params.offset) || 0);
  const operator = !!identity.operator && !identity.grant;
  const [registration, setRegistration] = useState(false);
  const [generation, refreshWork] = useState(0);
  const tickets = useDelegationRecords({
    request,
    projectId,
    enabled: operator,
    embedded: true,
    entriesEnabled: registration,
    afterChange: () => refreshWork((v) => v + 1),
  });
  const { byRoot, awaiting } = groupDelegations(tickets.rows);
  // Tickets without a receiving root occupy slots in the same paginated
  // list until accepted. Never infer a missing root from just one page.
  const unbound = root ? [] : awaiting.slice(offset, offset + pageSize);
  const remaining = pageSize - unbound.length;
  const start = Math.max(0, offset - awaiting.length);
  const list = useReading(
    request,
    query,
    {
      project_id: projectId,
      view: "operations",
      ...(!root && permitted(identity, "query.workflow_improvement")
        ? { work_kind: "business" }
        : {}),
      limit: Math.max(1, remaining),
      ...(start && !root
        ? { offset: start, snapshot: Number(route.params.snapshot) }
        : {}),
      ...(root ? { root_instance_id: root } : {}),
    },
    !operator || !!tickets.rows || !!tickets.error,
    generation,
  );
  const reset = () =>
    route.replace({ root: null, offset: null, snapshot: null });
  const delegated = (task: Row) =>
    task.peer?.delegation_id || byRoot.has(task.root_instance_id);
  const proxy = (task: Row) =>
    task.decisions?.some((d: Row) => d.delegated_to || d.can_revoke);
  const visible = (list.value?.tasks || [])
    .slice(0, remaining)
    .filter(
      (t: Row) =>
        root ||
        category === "全部" ||
        group(t) === category ||
        (category === "委托" && delegated(t)) ||
        (category === "代理" && proxy(t)),
    );
  const pending = unbound.filter(({ row }) => {
    if (category === "全部" || category === "委托") return true;
    const status = row.value.status;
    if (["cancelled", "rejected", "expired"].includes(status))
      return category === "已取消";
    if (["failed", "blocked"].includes(status)) return category === "受阻";
    if (status === "received") return category === "我的决定";
    return category === "正在推进";
  });
  const refresh = async () => {
    if (operator) tickets.reload();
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
        {operator && !root && (
          <ActionButton
            aria-expanded={registration}
            title="设置哪些项目可以把工作委托给本项目"
            onClick={() => setRegistration((x) => !x)}
          >
            接单设置
          </ActionButton>
        )}
        <ActionButton
          disabled={busy || list.loading || tickets.busy}
          onClick={refresh}
        >
          刷新工作
        </ActionButton>
      </div>
      {error && <p role="alert">{error}</p>}
      {notice && <p role="status">{notice}</p>}
      {registration && !root && (
        <WorkRegistration state={tickets} projectId={projectId} />
      )}
      {tickets.error && (
        <p role="alert">读取或处理委托失败 · {tickets.error}</p>
      )}
      {tickets.notice && <p role="status">{tickets.notice}</p>}
      {operator && !tickets.rows && !tickets.error && (
        <p role="status">正在读取工作…</p>
      )}
      <ReadState {...list} />
      {list.error && offset > 0 && (
        <ActionButton onClick={reset}>读取最新首页</ActionButton>
      )}
      {pending.map((ticket) => (
        <article className="work-row" key={ticket.row.key}>
          <WorkTickets
            tickets={[ticket]}
            state={tickets}
            projectId={projectId}
            names={names}
          />
        </article>
      ))}
      {list.value && !visible.length && !pending.length && (
        <p role="status">
          {root ? "这项工作已处理或当前身份不再可见。" : "本页没有匹配的工作。"}
        </p>
      )}
      {visible.map((task: Row) => (
        <article
          className={root ? "work-row work-detail" : "work-row"}
          key={task.root_instance_id}
        >
          {operator && root && task.work_kind === "improvement" ? (
            <ImprovementExecutionView
              route={{
                ...route,
                push: (changes) =>
                  route.push({
                    root: null,
                    work_kind: "improvement",
                    ...changes,
                  }),
              }}
              request={request}
              projectId={projectId}
              root={root}
            />
          ) : (
            <WorkSummary
              task={task}
              request={request}
              projectId={projectId}
              canDelete={operator}
              open={root ? undefined : () => open(task.root_instance_id)}
              onDeleted={() => {
                reset();
                tickets.reload();
                refreshWork((n) => n + 1);
              }}
            >
              {task.peer?.delegation_id &&
                !byRoot.has(task.root_instance_id) && (
                  <span className="work-tag">委托</span>
                )}
              {proxy(task) && <span className="work-tag">代理</span>}
            </WorkSummary>
          )}
          {operator && root && task.work_kind === "business" && (
            <details onToggle={(e) => setRelated(e.currentTarget.open)}>
              <summary>关联的系统改进</summary>
              {related && (
                <ImprovementExecutionList
                  origin={root}
                  request={request}
                  projectId={projectId}
                  route={{
                    ...route,
                    push: (changes) =>
                      route.push({
                        ...changes,
                        ...(changes.rsi_run || changes.rsi_finding
                          ? { root: null, work_kind: "improvement" }
                          : {}),
                      }),
                  }}
                />
              )}
            </details>
          )}
          {byRoot.has(task.root_instance_id) && (
            <WorkTickets
              tickets={byRoot.get(task.root_instance_id)!}
              state={tickets}
              projectId={projectId}
              names={names}
            />
          )}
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
              <WorkItems label="待处理决定">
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
                      draft={
                        drafts[d.id] || { revision: d.revision, reason: "" }
                      }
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
              </WorkItems>
              {task.mode && (
                <WorkflowReader
                  key={task.root_instance_id}
                  projectId={projectId}
                  request={request}
                >
                  <Evidence
                    {...{ task, request, projectId, identity, refresh }}
                  />
                </WorkflowReader>
              )}
              {!["completed", "cancelled"].includes(task.status) &&
                !task.cancel_requested &&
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
      {!root && list.value && (
        <WorkPager
          label="工作"
          page={Math.floor(offset / pageSize)}
          more={
            awaiting.length > offset + pageSize ||
            list.value.next_offset != null ||
            list.value.tasks?.length > remaining
          }
          change={(page) =>
            route.push({
              offset: String(page * pageSize),
              snapshot: page ? String(list.value?.snapshot) : null,
            })
          }
        />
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

const usageReason: Record<string, string> = {
  price_unavailable: "缺少单价",
  unpriced_counter: "部分用量未定价",
  invalid_or_incomplete_usage: "用量不完整",
  duplicate_provider_response: "重复回执已排除",
  unconfirmed_terminal_usage: "最终用量未确认",
  usage_unreported: "模型未上报用量",
};
const waitReason: Record<string, string> = {
  waiting_input: "等待补充",
  awaiting_acceptance: "等待验收",
  needs_manager: "等待主管",
  child_idle: "等待子流程",
};
function duration(ms?: number) {
  if (ms == null || ms < 0) return "未记录";
  const h = Math.floor(ms / 3600000),
    m = Math.floor((ms % 3600000) / 60000);
  return [
    h && h + " 时",
    m && m + " 分",
    Number(((ms % 60000) / 1000).toFixed(3)) + " 秒",
  ]
    .filter(Boolean)
    .join(" ");
}
function tokens(value?: number) {
  return value == null ? "—" : value.toLocaleString("zh-CN");
}

function UsageRow({
  turn,
  task,
  projectId,
  operator,
}: {
  turn: Row;
  task: Row;
  projectId: string;
  operator: boolean;
}) {
  const totals = turn.totals;
  const known = totals?.observed_calls > 0;
  const timed = turn.started != null && turn.finished != null;
  const prices = Object.entries(totals?.known_micros_by_currency || {});
  const controller = task.controllers?.some(
    (c: Row) => c.session_id === turn.session_id,
  );
  const agent = turn.agent_name || (controller ? "流程调度" : turn.agent);
  return (
    <tr>
      <th scope="row">
        <strong>
          {displayText(agent)}
          {turn.session_round && " · 第 " + turn.session_round + " 轮"}
        </strong>
        <small>{conversationTime(turn)}</small>
        <small>{displayText(turn.model)}</small>
      </th>
      <td>{tokens(totals?.observed_calls)}</td>
      <td>
        {tokens(known ? totals.input_tokens : undefined)}
        <small>
          缓存 {tokens(known ? totals.cached_input_tokens : undefined)}
        </small>
      </td>
      <td>{tokens(known ? totals.output_tokens : undefined)}</td>
      <td>
        <strong>{tokens(known ? totals.known_tokens : undefined)}</strong>
        {prices.map(([currency, micros]) => (
          <small key={currency}>
            {Number(micros) / 1e6} {currency}
          </small>
        ))}
        {turn.unknown_reason && (
          <small>{usageReason[turn.unknown_reason] || "核算不完整"}</small>
        )}
      </td>
      <td>
        {timed
          ? duration(turn.finished - turn.started)
          : turn.finished == null && turn.started != null
            ? "进行中"
            : "未记录"}
        {turn.timing?.tool_ms != null && (
          <small>工具 {duration(turn.timing.tool_ms)}</small>
        )}
      </td>
      <td>{duration(turn.interaction_wait_ms ?? turn.timing?.wait_ms)}</td>
      <td>
        {turn.step_execution_id ? duration(turn.workflow_wait_ms) : "—"}
        {Array.from(
          new Set<string>(
            (turn.workflow_waits || []).map(
              (w: Row) => waitReason[w.reason] || "等待处理",
            ),
          ),
        ).map((label) => (
          <small key={label}>{label}</small>
        ))}
      </td>
      {operator && (
        <td>
          {turn.session_id && turn.turn_id ? (
            <DiscussionLink
              projectId={projectId}
              ownerId={turn.owner_id || task.owner_id || projectId}
              sessionId={turn.session_id}
              turnId={turn.turn_id}
            >
              查看此轮会话
            </DiscussionLink>
          ) : (
            "—"
          )}
        </td>
      )}
    </tr>
  );
}

function UsageRows({
  operator,
  task,
  request,
  projectId,
}: {
  operator: boolean;
  task: Row;
  request: Request;
  projectId: string;
}) {
  const [cursors, setCursors] = useState<Row[]>([]);
  const cursor = cursors.at(-1);
  const next = useReading(
    request,
    query,
    {
      project_id: projectId,
      view: "operations",
      root_instance_id: task.root_instance_id,
      cursor,
    },
    !!cursor,
  );
  const usage = cursor ? next.value?.tasks?.[0]?.usage : task.usage;
  return (
    <>
      <ReadState {...next} />
      {!!usage?.turns?.length && (
        <>
          <div className="usage-scroll">
            <table aria-label="逐轮用量与等待" className="usage-rounds">
              <thead>
                <tr>
                  <th>Agent 与会话轮次</th>
                  <th>调用</th>
                  <th>输入</th>
                  <th>输出</th>
                  <th>已知 Token</th>
                  <th>轮次耗时</th>
                  <th>轮内交互等待</th>
                  <th>交付后等待</th>
                  {operator && <th>对话</th>}
                </tr>
              </thead>
              <tbody>
                {usage.turns.map((turn: Row) => (
                  <UsageRow
                    key={turn.turn_id}
                    {...{ turn, task, projectId, operator }}
                  />
                ))}
              </tbody>
            </table>
          </div>
          <p className="muted">
            输入已含缓存读取。轮内交互等待计入轮次耗时，交付后等待按步骤关联。流程暂停单独统计，并行等待时段只计一次。横线表示不适用或没有可核算的值。
          </p>
        </>
      )}
      {cursor && !next.loading && !usage && (
        <ActionButton onClick={() => setCursors([])}>返回用量首页</ActionButton>
      )}
      <WorkPager
        label="用量"
        page={cursors.length}
        more={!!usage?.next_cursor}
        change={(i) =>
          setCursors(
            i < cursors.length
              ? cursors.slice(0, i)
              : [...cursors, usage.next_cursor],
          )
        }
      />
    </>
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
  const decisions =
    task.decisions?.filter((d: Row) => d.status !== "pending") || [];
  const steps = identity.operator ? [] : task.steps || [];
  const auditLabel = steps.length ? "步骤与决定记录" : "决定与操作记录";
  return (
    <>
      <p>
        计划版本 {task.plan_revision_id} ·{" "}
        {task.created_at && date(task.created_at)} 开始
      </p>
      {task.truncated?.length > 0 && (
        <p role="status">当前只展示部分明细，请按执行编号核对原件。</p>
      )}
      <WorkItems label="计划调整">
        {task.changes?.map((change: Row) => (
          <details key={change.id}>
            <summary>计划调整 · {change.reason}</summary>
            <p>
              {change.status} · {change.plan_revision_id}
            </p>
            <pre>{JSON.stringify(change.affected, null, 2)}</pre>
          </details>
        ))}
      </WorkItems>
      {!["completed", "failed", "cancelled"].includes(task.status) && (
        <WorkItems label="调度记录">
          {task.controllers?.map((c: Row) => (
            <p key={c.id}>
              调度者 {c.role} · 第 {c.epoch} 代 · {c.state || c.status}
            </p>
          ))}
        </WorkItems>
      )}
      {totals && (
        <details>
          <summary>
            用量与等待 ·{" "}
            {totals.turn_count
              ? `${totals.turn_count} 轮 · ${task.usage.complete ? "已估价" : "计价不完整"}`
              : "无轮次记录"}
          </summary>
          {totals.turn_count ? (
            <>
              <p>
                已观测 {totals.observed_calls} 次调用 · 已知{" "}
                {tokens(totals.known_tokens)} tokens · 用量不完整{" "}
                {totals.unknown_usage_turns ?? 0} 轮 · 费用不完整{" "}
                {totals.unknown_cost_turns} 轮
              </p>
              {totals.input_tokens != null && (
                <p>
                  输入 {tokens(totals.input_tokens)}（含缓存读取{" "}
                  {tokens(totals.cached_input_tokens)}） · 输出{" "}
                  {tokens(totals.output_tokens)} tokens
                </p>
              )}
              <p>
                按本流程和子流程关联轮次的用量回执与冻结单价估算，缺失部分不计入已知费用。实际账单以供应商为准。
              </p>
            </>
          ) : (
            <p>
              {task.steps?.some((s: Row) => s.turn_id)
                ? "步骤保留了轮次编号，但没有可核算的会话记录。"
                : "未找到关联的模型轮次。"}
              无法据此推断实际消耗。
            </p>
          )}
          <p>
            等待与暂停（重叠时段只计一次）{" "}
            {task.wait_ms == null ? "区间不完整" : duration(task.wait_ms)} ·
            启动至验收{" "}
            {task.delivery_ms == null ? "暂无" : duration(task.delivery_ms)}
          </p>
          {Object.entries(totals.known_micros_by_currency || {}).map(
            ([currency, v]) => (
              <p key={currency}>
                已知估算 {Number(v) / 1e6} {currency}
              </p>
            ),
          )}
          <UsageRows
            operator={!!identity.operator}
            task={task}
            projectId={projectId}
            request={request}
          />
        </details>
      )}
      {(steps.length > 0 ||
        decisions.length > 0 ||
        task.actions?.length > 0) && (
        <details>
          <summary>{auditLabel}</summary>
          <WorkItems label={auditLabel}>
            {steps.map((step: Row) => (
              <p key={step.id}>
                {step.step} · {step.status} · {step.reason} · {step.id}
              </p>
            ))}
            {decisions.map((d: Row) => (
              <p key={d.id}>
                {d.reason} · {d.status} · {d.approvals} / {d.minimum_approvals}{" "}
                · {d.decision_ref || d.id}
              </p>
            ))}
            {task.actions?.map((a: Row) => (
              <p key={a.id}>
                {date(a.at)} · {a.operation} · {a.actor} · {a.id}
              </p>
            ))}
          </WorkItems>
        </details>
      )}
      {identity.operator && (
        <details onToggle={(e) => setExpanded(e.currentTarget.open)}>
          <summary>步骤处理与原始交付</summary>
          {expanded && (
            <WorkflowInstanceView
              inlineReferences
              request={request}
              projectId={projectId}
              record={{
                id: task.root_instance_id,
                name: task.title,
                revision: task.revision,
                data: {
                  steps: [],
                  status: task.status,
                  cancel_requested: task.cancel_requested,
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
}: Omit<Props, "identity"> & {
  selectProject: (
    project: string,
    domainId: string,
    params: Record<string, string>,
  ) => void;
  domains: {
    id: string;
    epoch: number;
    entry?: string;
    goal?: { id: string; title: string };
  }[];
}) {
  const [identity, setIdentity] = useState<Row>();
  const [error, setError] = useState("");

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
  const selected = identity?.domain_id;
  const epoch = identity?.domain_epoch;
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
  if (error)
    return (
      <p role="alert">
        {error} <a href="/">返回登录</a>
      </p>
    );
  if (!identity) return <p role="status">正在核对项目身份…</p>;
  if (!permitted(identity, query))
    return <p role="alert">当前身份没有任务查看权限。</p>;
  if (route.params.read && project && identity.operator)
    return (
      <StandaloneReader
        request={scoped}
        projectId={project}
        params={route.params}
      />
    );
  if (
    identity.operator &&
    !identity.grant &&
    project &&
    route.params.work_kind === "improvement" &&
    !route.params.root &&
    (route.params.rsi_run ||
      route.params.rsi_finding ||
      route.params.rsi_request)
  ) {
    return (
      <div className="work-tree">
        <ActionButton
          onClick={() =>
            route.push({ rsi_run: null, rsi_finding: null, rsi_request: null })
          }
        >
          返回工作与待办
        </ActionButton>
        <ImprovementWorkspace
          directory
          key={project}
          projectId={project}
          request={scoped}
          route={route}
        />
      </div>
    );
  }
  if (identity.operator && !identity.grant && !(project && route.params.root)) {
    return (
      <OperationsDirectory
        request={request}
        domains={domains}
        route={route}
        projectId={projectId}
        open={selectProject}
        renderBoard={(props) => (
          <ProjectOperations {...props} identity={identity} />
        )}
      />
    );
  }
  return (
    <div className="work-tree">
      <header className="page-heading">
        <h1>工作与待办</h1>
        {permitted(identity, "query.workflow_improvement") && (
          <div className="actions improvement-pages">
            <ActionButton
              aria-pressed={route.params.work_kind !== "improvement"}
              onClick={() =>
                route.push({
                  work_kind: "business",
                  root: null,
                  rsi_run: null,
                  rsi_finding: null,
                })
              }
            >
              业务工作
            </ActionButton>
            <ActionButton
              aria-pressed={route.params.work_kind === "improvement"}
              onClick={() =>
                route.push({ work_kind: "improvement", root: null })
              }
            >
              系统改进
            </ActionButton>
          </div>
        )}
      </header>
      {!identity.operator && (
        <p>
          {identity.subject_id} ·{" "}
          {identity.membership?.position_id || identity.grant?.role} · 项目{" "}
          {project}
        </p>
      )}
      {project &&
      !route.params.root &&
      route.params.work_kind === "improvement" &&
      permitted(identity, "query.workflow_improvement") ? (
        <ImprovementWorkspace
          directory
          key={JSON.stringify([
            project,
            identity.subject_id,
            identity.grant,
            epoch,
          ])}
          projectId={project}
          request={scoped}
          route={route}
          readOnly={!permitted(identity, "workflow.improvement.experience")}
        />
      ) : (
        project && (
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
        )
      )}
    </div>
  );
}
