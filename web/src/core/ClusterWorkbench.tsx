import { useMemo, useState, type FormEvent } from "react";
import { Approvals } from "./cluster/Approvals";
import { useLive } from "./cluster/live";
import type { Session } from "./cluster/parts";
import { Providers } from "./cluster/Providers";
import { Requests } from "./cluster/Requests";
import { ServiceState } from "./cluster/ServiceState";
import {
  CallError,
  createTransport,
  pageBase,
  type Scope,
  type Transport,
} from "./cluster/transport";
import { errorText, roleText } from "./cluster/wording";

type Signed = {
  transport: Transport;
  actor: Session["actor"];
  title: string;
};

type Page = {
  id: string;
  title: string;
  show: (session: Session) => React.ReactNode;
};

/** What a role finds here. It only arranges the pages; what may be done comes with the data. */
function pagesOf(role: string): Page[] {
  const approvals = (title: string): Page => ({
    id: "approvals",
    title,
    show: (session) => <Approvals session={session} />,
  });
  const requests: Page = {
    id: "requests",
    title: "调用查询",
    show: (session) => <Requests session={session} />,
  };
  switch (role) {
    case "approver":
    case "reviewer":
      return [approvals("待审批")];
    case "requester":
      return [approvals("待我答复"), { ...requests, title: "我的调用" }];
    case "admin":
      return [
        {
          id: "attention",
          title: "需要处置",
          show: (session) => <Requests session={session} attention />,
        },
        requests,
        {
          id: "state",
          title: "服务状态",
          show: (session) => <ServiceState session={session} />,
        },
        {
          id: "providers",
          title: "OCR 部署策略",
          show: (session) => <Providers session={session} />,
        },
      ];
    default:
      return [];
  }
}

function Connected({ signed, leave }: { signed: Signed; leave: () => void }) {
  const { transport, actor } = signed;
  const live = useLive(transport);
  const pages = pagesOf(actor.role);
  const [page, setPage] = useState(pages[0]?.id);
  const session = useMemo(
    () => ({ transport, actor, live }),
    [transport, actor, live],
  );
  if (live.state === "ended")
    return (
      <div role="alert" className="cluster-outcome" data-tone="stopped">
        <span>
          这个身份的权限已被收回，或令牌已过期。页面上的内容已经清除。
        </span>
        <button type="button" onClick={leave}>
          重新连接
        </button>
      </div>
    );
  if (!pages.length)
    return (
      <p className="cluster-empty">
        “{roleText(actor.role)}
        ”这个身份在此页没有可以处理的事项，请通过接口调用。
      </p>
    );
  const shown = pages.find((one) => one.id === page) ?? pages[0];
  return (
    <>
      {pages.length > 1 && (
        <nav className="cluster-tabs" aria-label="工作台">
          {pages.map((one) => (
            <button
              type="button"
              key={one.id}
              aria-current={one === shown ? "page" : undefined}
              onClick={() => setPage(one.id)}
            >
              {one.title}
            </button>
          ))}
        </nav>
      )}
      {live.state === "waiting" && (
        <p className="cluster-outcome" data-tone="attention" role="status">
          与服务器的实时连接中断，正在重新连接。恢复之前，下面的内容可能不是最新的。
        </p>
      )}
      <div key={shown.id}>{shown.show(session)}</div>
    </>
  );
}

function Login({ enter }: { enter: (signed: Signed) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function connect(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    const value = (key: string) => String(data.get(key)).trim();
    const scope: Scope = {
      project_id: value("project"),
      service: value("service"),
      version: Number(value("version")),
    };
    const token = value("token");
    setBusy(true);
    setError("");
    try {
      const transport = createTransport(pageBase(location.href), token, scope);
      const { actor } = await transport.call("approvals", { limit: 1 });
      form.reset();
      enter({
        transport,
        actor,
        title: `${scope.project_id} / ${scope.service} · v${scope.version}`,
      });
    } catch (e) {
      // The rest of the form stays, the token does not.
      const field = form.elements.namedItem("token");
      if (field instanceof HTMLInputElement) field.value = "";
      const code = e instanceof CallError ? e.code : "no_answer";
      setError(
        code === "denied"
          ? "连接被拒绝。请检查项目、服务、版本和令牌，令牌也可能已被收回或过期。"
          : errorText(code),
      );
      setBusy(false);
    }
  }
  return (
    <form
      className="cluster-login"
      autoComplete="off"
      onSubmit={(event) => void connect(event)}
    >
      <p>
        连接 {location.host}
        。令牌只保存在当前页面的内存中，刷新或断开后需要重新输入。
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
        访问令牌
        <input
          name="token"
          type="password"
          autoComplete="off"
          minLength={32}
          required
        />
      </label>
      {error && <p role="alert">{error}</p>}
      <button className="primary" disabled={busy}>
        {busy ? "正在连接…" : "进入工作台"}
      </button>
    </form>
  );
}

export function ClusterWorkbench() {
  const [signed, setSigned] = useState<Signed>();
  const leave = () => setSigned(undefined);
  return (
    <main className="cluster">
      <header>
        <div>
          <small>DevDesk · 领域服务</small>
          <h1>{signed?.title ?? "集群工作台"}</h1>
        </div>
        {signed && (
          <div className="cluster-who">
            <span>
              {signed.actor.principal} · {roleText(signed.actor.role)}
            </span>
            <button type="button" onClick={leave}>
              断开连接
            </button>
          </div>
        )}
      </header>
      {signed ? (
        <Connected signed={signed} leave={leave} />
      ) : (
        <Login enter={setSigned} />
      )}
    </main>
  );
}
