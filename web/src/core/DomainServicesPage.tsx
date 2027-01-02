import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { ServiceRequests } from "../kit/ServiceRequests";
import { ServiceSpec } from "../kit/service-call/ServiceSpec";
import { ActionButton, ActionSelect } from "../sdk/ActionFeedback";
import type { Row } from "../sdk/rpc-types";
import { standaloneRequest } from "../sdk/workbench-request";
import { ServiceCall } from "./ServiceCall";
import { serviceRequest } from "./service-request";
import {
  lastDomainProject,
  message,
  rememberDomainProject,
  rpc,
  type DomainView,
} from "./workbench-domain";

export type ServicesRoute = {
  service?: string;
  tab?: string;
  project?: string;
};

const tabs = [
  ["spec", "技术规范"],
  ["call", "调用"],
  ["requests", "请求记录"],
] as const;

const keyOf = (service: Row) => `${service.id}@${service.version}`;
const titleOf = (domain: Row) => domain.package?.title ?? domain.domain;

/** Every service of the enabled packages: what it promises, a form to call it
 * and its requests. Everything shown comes from the contracts, so a service of
 * a package installed later needs nothing here. */
export function DomainServicesPage({
  domains,
  route,
  open,
  renderSlot,
}: {
  domains: readonly DomainView[];
  route: ServicesRoute;
  open: (next: ServicesRoute, replace?: boolean) => void;
  renderSlot: (
    domain: DomainView,
    projectId: string,
  ) => (slot: string, contribution: string, item: Row) => ReactNode;
}) {
  const [overview, setOverview] = useState<Row[]>();
  const [failure, setFailure] = useState("");
  const [search, setSearch] = useState("");
  const installed = domains.map((d) => `${d.id}:${d.epoch}`).join("|");
  const [generation, setGeneration] = useState(0);
  const reload = useCallback(() => setGeneration((n) => n + 1), []);
  useEffect(() => {
    const controller = new AbortController();
    rpc<{ domains: Row[] }>(
      "query.domain.services",
      {},
      controller.signal,
    ).then(
      (value) => {
        if (controller.signal.aborted) return;
        setOverview(value.domains);
        setFailure("");
      },
      (error) => !controller.signal.aborted && setFailure(message(error)),
    );
    return () => controller.abort();
  }, [installed, generation]);

  if (!overview)
    return failure ? (
      <section className="panel">
        <p role="alert">读取领域服务失败 · {failure}</p>
        <ActionButton onClick={reload}>重试</ActionButton>
      </section>
    ) : (
      <p role="status">正在读取领域服务…</p>
    );

  const all = overview.flatMap((domain) =>
    (domain.services as Row[]).map((service) => ({ domain, service })),
  );
  const chosen = route.service
    ? all.find(({ service }) => keyOf(service) === route.service)
    : all.find(({ service }) => !service.internal);
  const view = domains.find(({ id }) => id === chosen?.domain.domain);
  return (
    <section aria-label="领域服务">
      <div className="page-heading">
        <div>
          <h1>领域服务</h1>
          <p>已加载领域包提供的服务：查看技术规范，直接调用，跟踪请求。</p>
        </div>
      </div>
      {failure && <p role="alert">刷新领域服务失败 · {failure}</p>}
      <div className="services-layout">
        <ServiceList
          domains={overview}
          search={search}
          setSearch={setSearch}
          selected={chosen && keyOf(chosen.service)}
          choose={(domain, service) =>
            open({
              service: keyOf(service),
              // A project belongs to one package.
              project:
                domain === chosen?.domain.domain ? route.project : undefined,
              tab: service.internal ? undefined : route.tab,
            })
          }
        />
        {chosen && view ? (
          <ServiceDetail
            key={`${chosen.domain.domain}:${keyOf(chosen.service)}`}
            {...chosen}
            view={view}
            route={{ ...route, service: keyOf(chosen.service) }}
            open={open}
            renderSlot={renderSlot}
            created={reload}
          />
        ) : (
          <section className="panel">
            <p role="status">
              {route.service
                ? `没有加载服务 ${route.service}，领域包可能已停用或换了版本。`
                : "已加载的领域包没有对外服务。"}
            </p>
          </section>
        )}
      </div>
    </section>
  );
}

function ServiceList({
  domains,
  search,
  setSearch,
  selected,
  choose,
}: {
  domains: Row[];
  search: string;
  setSearch: (value: string) => void;
  selected?: string;
  choose: (domain: string, service: Row) => void;
}) {
  const wanted = search.trim().toLowerCase();
  const shown = domains
    .map((domain) => ({
      domain,
      services: (domain.services as Row[]).filter(
        (service) =>
          !wanted ||
          [
            service.title,
            service.id,
            service.contract?.description,
            titleOf(domain),
            domain.domain,
          ].some((text) => text?.toLowerCase().includes(wanted)),
      ),
    }))
    .filter(({ services }) => !wanted || services.length);
  const entry = (domain: Row) => (service: Row) => {
    const active = keyOf(service) === selected;
    return (
      <ActionButton
        key={keyOf(service)}
        className={active ? "selected" : ""}
        aria-current={active ? "true" : undefined}
        onClick={() => choose(domain.domain, service)}
      >
        <strong>{service.title ?? service.id}</strong>
        <small className="muted">{keyOf(service)}</small>
      </ActionButton>
    );
  };
  return (
    <nav className="services-list" aria-label="领域服务目录">
      <input
        type="search"
        aria-label="搜索领域服务"
        placeholder="搜索服务"
        value={search}
        onChange={(event) => setSearch(event.target.value)}
      />
      {shown.map(({ domain, services }) => {
        const inner = services.filter((service) => service.internal);
        const outer = services.filter((service) => !service.internal);
        return (
          <section key={domain.domain} aria-label={titleOf(domain)}>
            <h2>
              {titleOf(domain)}{" "}
              <small className="muted">v{domain.package?.version}</small>
            </h2>
            {!services.length && <p className="muted">没有领域服务</p>}
            {outer.map(entry(domain))}
            {inner.length > 0 && (
              <details
                key={wanted ? "found" : "all"}
                open={
                  !!wanted ||
                  inner.some((service) => keyOf(service) === selected)
                }
              >
                <summary>内部服务（{inner.length}）</summary>
                <div>{inner.map(entry(domain))}</div>
              </details>
            )}
          </section>
        );
      })}
      {!shown.length && (
        <p role="status">
          {domains.length ? "没有符合的服务" : "还没有加载领域包"}
        </p>
      )}
    </nav>
  );
}

function ServiceDetail({
  domain,
  service,
  view,
  route,
  open,
  renderSlot,
  created,
}: {
  domain: Row;
  service: Row;
  view: DomainView;
  route: ServicesRoute;
  open: (next: ServicesRoute, replace?: boolean) => void;
  renderSlot: Parameters<typeof DomainServicesPage>[0]["renderSlot"];
  created: () => void;
}) {
  const projects: Row[] = domain.projects ?? [];
  const known = (id?: string | null) =>
    projects.find((item) => item.project_id === id);
  // The address names it, or the package was last used with it, or it is the only one.
  const project =
    known(route.project) ??
    known(lastDomainProject(view.id)) ??
    (projects.length === 1 ? projects[0] : undefined);
  const projectId: string = project?.project_id ?? "";
  // Only other services call an internal one, but a person resumes its stopped requests.
  const shown = service.internal ? tabs.filter(([id]) => id !== "call") : tabs;
  const tab = shown.find(([id]) => id === route.tab)?.[0] ?? "spec";
  // An unfinished form survives a look at the specification.
  const [called, setCalled] = useState(tab === "call");
  if (tab === "call" && !called) setCalled(true);
  const request = useMemo(
    () => serviceRequest(view.id, view.epoch),
    [view.id, view.epoch],
  );
  const chooseProject = (id: string) => {
    rememberDomainProject(view.id, id);
    open({ ...route, project: id || undefined }, true);
  };
  const needsProject = (
    <ProjectChoice
      view={view}
      projects={projects}
      value={projectId}
      choose={chooseProject}
      created={(id) => {
        created();
        chooseProject(id);
      }}
    />
  );
  // A project still on another version of the package has that version's contract.
  const contract = project?.current ? service.contract : undefined;
  return (
    <section className="panel service-detail" aria-label="服务详情">
      <div className="panel-heading">
        <h2>{service.title ?? service.id}</h2>
        <small className="muted">{titleOf(domain)}</small>
      </div>
      {service.internal && (
        <p className="muted">
          内部服务，只供其他服务调用。请求中断时可以在“请求记录”里恢复。
        </p>
      )}
      <div className="configuration-tabs" role="tablist" aria-label="服务页面">
        {shown.map(([id, title]) => (
          <ActionButton
            key={id}
            role="tab"
            aria-selected={tab === id}
            onClick={() => open({ ...route, tab: id })}
          >
            {title}
          </ActionButton>
        ))}
      </div>
      <div className="service-page">
        {tab === "spec" && (
          <ServiceSpec
            request={standaloneRequest}
            service={service}
            domain={domain}
            projectId={projectId}
            origin={location.origin}
          />
        )}
        {tab !== "spec" && needsProject}
        {called && projectId && (
          <div hidden={tab !== "call"}>
            <ServiceCall
              key={`${projectId}:${view.epoch}`}
              domainId={view.id}
              epoch={view.epoch}
              projectId={projectId}
              service={service.id}
              version={service.version}
              contract={contract}
              hideRequests
              onSubmitted={() => open({ ...route, tab: "requests" })}
            />
          </div>
        )}
        {tab === "requests" && projectId && (
          <RequestList
            key={projectId}
            request={request}
            projectId={projectId}
            service={service}
            contract={contract}
            renderSlot={renderSlot(view, projectId)}
          />
        )}
      </div>
    </section>
  );
}

/** The requests, with the contract the project actually runs. */
function RequestList({
  request,
  projectId,
  service,
  contract,
  renderSlot,
}: {
  request: ReturnType<typeof serviceRequest>;
  projectId: string;
  service: Row;
  contract?: Row;
  renderSlot: (slot: string, contribution: string, item: Row) => ReactNode;
}) {
  const [described, setDescribed] = useState<Row>();
  const [failure, setFailure] = useState("");
  const { id, version } = service;
  useEffect(() => {
    if (contract) return;
    const controller = new AbortController();
    request(
      "service.describe",
      { project_id: projectId, service: id, version },
      { signal: controller.signal },
    ).then(
      setDescribed,
      (error) => !controller.signal.aborted && setFailure(message(error)),
    );
    return () => controller.abort();
  }, [contract, request, projectId, id, version]);
  if (failure) return <p role="alert">{failure}</p>;
  const known = contract ?? described;
  if (!known) return <p role="status">正在读取服务说明…</p>;
  return (
    <ServiceRequests
      request={request}
      projectId={projectId}
      service={id}
      version={version}
      initiallyOpen
      contract={known}
      renderSlot={renderSlot}
    />
  );
}

function ProjectChoice({
  view,
  projects,
  value,
  choose,
  created,
}: {
  view: DomainView;
  projects: Row[];
  value: string;
  choose: (id: string) => void;
  created: (id: string) => void;
}) {
  const [adding, setAdding] = useState(false);
  const [title, setTitle] = useState("");
  const [command, setCommand] = useState(() => crypto.randomUUID());
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState("");
  const naming = adding || !projects.length;
  async function create() {
    setBusy(true);
    setFailure("");
    try {
      const project = await standaloneRequest("domain.project.create", {
        domain_id: view.id,
        epoch: view.epoch,
        title: title.trim(),
        command_id: command,
      });
      setAdding(false);
      setTitle("");
      setCommand(crypto.randomUUID());
      created(project.id);
    } catch (error) {
      setFailure(message(error));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="service-project">
      {projects.length > 0 && (
        <div className="actions">
          <label>
            项目
            <ActionSelect
              value={value}
              onChange={(event) => choose(event.target.value)}
            >
              {!value && <option value="">请选择项目</option>}
              {projects.map((item) => (
                <option key={item.project_id} value={item.project_id}>
                  {item.title || item.project_id}
                  {item.current ? "" : "（旧版本领域包）"}
                </option>
              ))}
            </ActionSelect>
          </label>
          {!adding && (
            <button type="button" onClick={() => setAdding(true)}>
              新建项目
            </button>
          )}
        </div>
      )}
      {naming && (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            if (!busy && title.trim()) void create();
          }}
        >
          {!projects.length && (
            <p>这个领域还没有项目。请求和交付都存放在项目里，先新建一个。</p>
          )}
          <div className="actions">
            <label>
              项目名称
              <input
                value={title}
                disabled={busy}
                required
                onChange={(event) => {
                  setTitle(event.target.value);
                  setCommand(crypto.randomUUID());
                }}
              />
            </label>
            <button disabled={busy || !title.trim()}>
              {busy ? "正在新建…" : "新建"}
            </button>
            {adding && (
              <button
                type="button"
                disabled={busy}
                onClick={() => setAdding(false)}
              >
                取消
              </button>
            )}
          </div>
        </form>
      )}
      {failure && <p role="alert">{failure}</p>}
    </div>
  );
}
