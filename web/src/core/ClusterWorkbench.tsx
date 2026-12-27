import { useState, type FormEvent } from "react";
import {
  createServiceClient,
  ServiceError,
  type ServiceClient,
} from "../../../sdk/service-client/index";
import {
  ManagerSection,
  ManagerSummary,
  ManagerTodo,
} from "../kit/ManagerPage";
import type { Row } from "../sdk/rpc-types";
import { ClusterProviders } from "./ClusterProviders";

type Snapshot = { item: Row; history: Row[]; archive?: Row };
const states: Record<string, [string, string]> = {
  queued: ["等待调度", "等待执行实例领取"],
  blocked: ["已暂停", "核对外部操作、事务审批或资源状态后继续"],
  waiting_agent: ["等待 Agent", "等待业务岗位提交交付物"],
  running: ["执行中", "刷新查看最新进度"],
  waiting_interaction: ["等待答复", "根据待办要求答复后继续"],
  completed: ["已完成", "查看交付文件及结果"],
  failed: ["失败", "查看失败原因和最后一次尝试"],
  cancelling: ["取消处理中", "等待外部结果核对与补偿"],
  cancelled: ["已取消", "查看最终记录"],
};
const descriptions: Record<string, string> = {
  "request.accepted": "受理调用",
  "request.started": "领取执行",
  "interaction.required": "提出待办",
  "interaction.resolved": "收到答复",
  "request.completed": "交付完成",
  "request.cancelled": "已取消",
  "request.failed": "执行失败",
  "effect.prepared": "准备执行",
  "effect.deferred": "推迟执行",
  "request.blocked": "暂停等待核对",
  "transaction.required": "等待业务操作",
  "transaction.resolved": "业务操作已核实",
  "agent.checkpoint": "保存岗位上下文",
  "agent.yielded": "移交岗位任务",
  "delivery.accepted": "接纳交付物",
  "delivery.rejected": "拒绝交付物",
  "transaction.changed": "业务事务变更",
};
const connectionErrors: Record<string, string> = {
  denied: "请检查令牌权限和服务范围",
  stale: "内容已更新，请刷新后复核",
  invalid_ocr_policy: "请检查 OCR 策略",
  unsupported_ocr_provider: "候选模型不在允许范围内",
};

// Read a revision-bounded timeline. The global feed cursor and request revision
// are different positions; polling by global cursor loses events on busy tenants.
async function inspect(
  client: ServiceClient,
  request_id: string,
  admin: boolean,
): Promise<Snapshot> {
  const item: Row = await client.call("get", { request_id });
  const history: Row[] = [];
  let cursor = 0;
  while (cursor < item.revision) {
    const page = (await client.call("events", { request_id, cursor })) as Row[];
    for (const event of page) {
      if (event.revision > item.revision) break;
      if (event.revision !== cursor + 1) throw new Error("event_gap");
      history.push(event);
      cursor = event.revision;
    }
    if (!page.length || page[0].revision > item.revision)
      throw new Error("event_gap");
  }
  const archive = admin
    ? ((await client.call("archive", {
        request_id,
        metadata_only: true,
      })) as Row)
    : undefined;
  return { item, history, archive };
}

function RequestView({
  snapshot,
  admin,
  busy,
  respond,
}: {
  snapshot: Snapshot;
  admin: boolean;
  busy: boolean;
  respond: (action: string, answer: string) => void;
}) {
  const { item, history, archive } = snapshot;
  const [status, next] = states[item.status] ?? [
    item.status,
    "刷新查看最新状态",
  ];
  const task = item.interaction;
  const attempts = new Set(history.map((e) => e.epoch).filter(Boolean));
  const files: Row[] = item.files;
  const [answer, setAnswer] = useState("{}");
  return (
    <>
      <ManagerSummary
        label="调用概览"
        title={item.request_id}
        status={status}
        tone={
          task
            ? "attention"
            : item.status === "completed"
              ? "done"
              : item.status === "failed"
                ? "stopped"
                : "active"
        }
        note={item.tx_discrepancy ? "外部回执冲突，需要核对" : next}
      >
        <p>
          记录版本 {item.revision}
          {admin && <> · {attempts.size} 次领取</>}
        </p>
        {item.error && <pre>{JSON.stringify(item.error, null, 2)}</pre>}
      </ManagerSummary>
      {task && (
        <ManagerTodo title={"等待 " + task.role + " 答复"}>
          <pre>{JSON.stringify(task, null, 2)}</pre>
          {!admin && (
            <>
              <label>
                答复内容（JSON）
                <textarea
                  rows={4}
                  value={answer}
                  onChange={(e) => setAnswer(e.target.value)}
                />
              </label>
              {task.actions.map((action: string) => (
                <button
                  type="button"
                  key={action}
                  disabled={busy}
                  onClick={() => respond(action, answer)}
                >
                  {action}
                </button>
              ))}
            </>
          )}
        </ManagerTodo>
      )}
      <ManagerSection title="执行时间线" note={history.length + " 条记录"} open>
        <ol className="cluster-events">
          {history.map((e) => (
            <li key={e.revision}>
              <time>
                {new Date(e.time_ms).toLocaleString("zh-CN", { hour12: false })}
              </time>
              <span>
                {descriptions[e.type] ?? e.type}
                {e.code && " · " + e.code}
              </span>
              {admin && e.epoch > 0 && (
                <small>
                  第 {e.epoch} 次 · {e.node} · 步骤 {e.step}
                </small>
              )}
            </li>
          ))}
        </ol>
      </ManagerSection>
      <ManagerSection title="文件与交付" note={files.length + " 个文件"} open>
        {files.map((f) => (
          <p key={f.file_id}>
            {f.name ?? f.filename} · {f.kind} · {f.size} B<br />
            <code>SHA-256 {f.sha256}</code>
          </p>
        ))}
        {item.result != null && (
          <pre>{JSON.stringify(item.result, null, 2)}</pre>
        )}
        {archive && (
          <p>
            归档 ·{" "}
            {archive.sha256 ? (
              <code>
                SHA-256 {archive.sha256} · 版本 {archive.revision}
              </code>
            ) : (
              "尚未归档"
            )}
          </p>
        )}
      </ManagerSection>
    </>
  );
}

function Connected({
  client,
  admin,
}: {
  client: ServiceClient;
  admin: boolean;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [providers, setProviders] = useState<Row>();
  const [id, setId] = useState("");
  const [step, setStep] = useState("0");
  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await action();
    } catch (e) {
      const code =
        e instanceof ServiceError
          ? e.code
          : e instanceof SyntaxError
            ? "JSON 格式错误"
            : "请求未确认，请刷新后核对";
      if (code === "denied") {
        setSnapshot(undefined);
        setProviders(undefined);
      }
      setError(connectionErrors[code] ?? code);
    } finally {
      setBusy(false);
    }
  }
  function refresh() {
    void run(async () => {
      setSnapshot(await inspect(client, id, admin));
    });
  }
  function respond(action: string, answer: string) {
    if (!snapshot) return;
    const task = snapshot.item.interaction;
    void run(async () => {
      const item = (await client.call("respond", {
        request_id: id,
        interaction_id: task.interaction_id,
        revision: task.revision,
        action,
        answer: JSON.parse(answer),
        command_id: crypto.randomUUID(),
      })) as Row;
      // The receipt is the outcome. Whoever was only asked may not read the request any more.
      setSnapshot({ ...snapshot, item });
      setNotice("答复已生效");
    });
  }
  function policy(changes?: Row) {
    const binding = id ? { request_id: id, step: Number(step) } : {};
    void run(async () => {
      const params = changes
        ? {
            ...binding,
            expected_revision: providers?.revision,
            policy: changes,
          }
        : binding;
      setProviders(
        (await client.call(
          changes ? "providers.update" : "providers",
          params,
        )) as Row,
      );
    });
  }
  return (
    <>
      <form
        className="cluster-query"
        onSubmit={(e) => {
          e.preventDefault();
          refresh();
        }}
      >
        <label>
          调用编号
          <input
            disabled={busy}
            value={id}
            required
            onChange={(e) => {
              setId(e.target.value.trim());
              setSnapshot(undefined);
              setProviders(undefined);
              setError("");
            }}
          />
        </label>
        <button className="primary" disabled={busy || !id}>
          {snapshot ? "刷新调用" : "查看调用"}
        </button>
        {admin && (
          <>
            <label>
              OCR 步骤
              <input
                type="number"
                min={0}
                disabled={busy}
                value={step}
                onChange={(e) => {
                  setStep(e.target.value);
                  setProviders(undefined);
                }}
              />
            </label>
            <button
              type="button"
              disabled={
                busy || !step || !Number.isSafeInteger(+step) || +step < 0
              }
              onClick={() => policy()}
            >
              读取部署策略
            </button>
          </>
        )}
      </form>
      {error && <p role="alert">{error}</p>}
      {notice && <p role="status">{notice}</p>}
      {busy && <p role="status">正在请求…</p>}
      {providers && (
        <ClusterProviders
          key={providers.revision}
          current={providers}
          busy={busy}
          save={policy}
        />
      )}
      {snapshot && (
        <RequestView
          key={snapshot.item.revision}
          snapshot={snapshot}
          admin={admin}
          busy={busy}
          respond={respond}
        />
      )}
    </>
  );
}

export function ClusterWorkbench() {
  const [session, setSession] = useState<{
    client: ServiceClient;
    title: string;
    admin: boolean;
  }>();
  function connect(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    const form = new FormData(e.currentTarget);
    const value = (key: string) => String(form.get(key)).trim();
    const scope = {
      project_id: value("project"),
      service: value("service"),
      version: Number(value("version")),
    };
    const token = value("token");
    if (
      !token ||
      !scope.project_id ||
      !scope.service ||
      !Number.isSafeInteger(scope.version)
    )
      return;
    const client = createServiceClient({
      baseUrl: location.origin,
      token,
      scope,
      retry: { attempts: 1 },
      fetch: (url, init) =>
        fetch(url, {
          ...init,
          redirect: "error",
          cache: "no-store",
          credentials: "omit",
        }),
    });
    e.currentTarget.reset();
    setSession({
      client,
      title: scope.project_id + " / " + scope.service + " · v" + scope.version,
      admin: value("mode") === "admin",
    });
  }
  return (
    <main className="cluster">
      <header>
        <div>
          <small>DevDesk · 领域服务</small>
          <h1>{session?.title ?? "集群工作台"}</h1>
        </div>
        {session && (
          <button onClick={() => setSession(undefined)}>断开连接</button>
        )}
      </header>
      {session ? (
        <Connected client={session.client} admin={session.admin} />
      ) : (
        <form className="cluster-login" autoComplete="off" onSubmit={connect}>
          <p>
            连接 {location.host}。令牌只用于当前页面，刷新或断开后需要重新输入。
          </p>
          <label>
            项目
            <input name="project" required />
          </label>
          <label>
            服务
            <input name="service" required />
          </label>
          <label>
            服务版本
            <input
              name="version"
              type="number"
              min={1}
              max={Number.MAX_SAFE_INTEGER}
              required
            />
          </label>
          <label>
            视图
            <select name="mode">
              <option value="user">调用与待办</option>
              <option value="admin">部署管理（需管理员令牌）</option>
            </select>
          </label>
          <label>
            访问令牌
            <input
              name="token"
              type="password"
              autoComplete="off"
              minLength={32}
              required
            />
          </label>
          <button className="primary">进入工作台</button>
        </form>
      )}
    </main>
  );
}
