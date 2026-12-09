import {
  Component,
  Suspense,
  lazy,
  useCallback,
  useEffect,
  useMemo,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentType,
  type FormEvent,
  type ReactNode,
} from "react";
import { DomainProvider } from "../sdk/context";
import {
  History,
  LayoutDashboard,
  Library,
  MessagesSquare,
  PackageOpen,
  Settings,
  UsersRound,
  Workflow,
} from "lucide-react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { WorkbenchLayout } from "../sdk/workbench-layout";
import { standaloneRequest } from "../sdk/workbench-request";
import {
  KernelAuthentication,
  KernelConnection,
} from "../kit/KernelConnection";
import type {
  Data,
  DomainContext,
  DomainDestination,
  DomainRoute,
} from "../sdk/context";
import { RpcError, type HostVersion, type Request } from "../sdk/rpc-types";
import { version } from "../../package.json";

type Lifecycle = HostVersion & { status?: string };
type Package = { id: string; version: string; digest: string };
type Contribution = {
  id: string;
  title: string;
  query: string;
  projection?: boolean;
  fields: { key: string; label: string }[];
  inputs: { key: string; label: string }[];
};
type Binding = {
  contribution: string;
  entry: string;
  export: string;
  home?: boolean;
};
type DomainView = {
  id: string;
  digest: string;
  version: string;
  epoch: number;
  active: Package | null;
  contributions: Contribution[] | null;
  targets:
    | {
        renderer: string;
        sdk: number;
        kit?: string;
        bindings: Binding[];
        styles?: string[];
      }[]
    | null;
  sources: CoreRecord[] | null;
  agent_workflows?: string[] | null;
  project_connection?: string;
  entity_types?: Record<string, { workflows?: Record<string, unknown> }> | null;
};
type Directory = {
  epoch: number;
  domains?: DomainView[];
  active: Package | null;
  contributions: Contribution[] | null;
  targets:
    | {
        renderer: string;
        sdk: number;
        kit?: string;
        bindings: Binding[];
        styles?: string[];
      }[]
    | null;
  sources: CoreRecord[] | null;
  agent_workflows?: string[] | null;
  project_connection?: string;
  entity_types?: Record<string, { workflows?: Record<string, unknown> }> | null;
};
type CoreRecord = { id: string; name: string; type: string };
const CorePages = lazy(() =>
  import("./CorePages").then(({ CorePages }) => ({ default: CorePages })),
);
// The Web SDK major this Core speaks, and the release of the component kit it ships.
const WEB_SDK_MAJOR = 1;
const WEB_KIT_RELEASE = version.split(".").slice(0, 2).join(".");
const reactTargets = (directory?: Directory) =>
  directory?.targets?.filter(({ renderer }) => renderer === "web.react") ?? [];
// A target runs here only when it was written for this SDK major. A kit from another
// release is refused as a whole instead of rendering pages that may not fit.
const supportedTarget = (directory?: Directory) =>
  reactTargets(directory).find(
    ({ sdk, kit }) =>
      sdk === WEB_SDK_MAJOR && (kit === undefined || kit === WEB_KIT_RELEASE),
  );
// Whether the page of a contribution is one the package binds: such a page carries its
// own navigation, where a contribution without a binding gets the core's form.
const hasBinding = (directory: Directory | undefined, id?: string) =>
  !!id &&
  !!supportedTarget(directory)?.bindings.some(
    ({ contribution }) => contribution === id,
  );
async function rpc<T>(
  method: string,
  params: Data = {},
  signal?: AbortSignal,
): Promise<T> {
  const response = await fetch("/rpc", {
    method: "POST",
    signal,
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: crypto.randomUUID(),
      method,
      params,
    }),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const body = await response.json();
  if (body.error)
    throw new RpcError(
      body.error.data?.code ?? "",
      body.error.message,
      body.error.data,
    );
  return body.result as T;
}

// `view`, `project_id` and `domain` are the core's; every other query parameter is the domain's.
const CORE_KEYS = new Set(["view", "project_id", "domain"]);
function domainParams(search = location.search) {
  const params: Record<string, string> = {};
  new URLSearchParams(search).forEach((value, key) => {
    if (!CORE_KEYS.has(key)) params[key] = value;
  });
  return params;
}
function mergedRoute(changes: Record<string, string | null>) {
  const url = new URLSearchParams(location.search);
  for (const [key, value] of Object.entries(changes)) {
    if (CORE_KEYS.has(key)) continue;
    if (value === null) url.delete(key);
    else url.set(key, value);
  }
  return url;
}

function message(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

function clearProjectRoute(url: URL, tab = url.searchParams.get("tab")) {
  const next = new URLSearchParams();
  const domain = url.searchParams.get("domain");
  const view = url.searchParams.get("view");
  if (domain) next.set("domain", domain);
  if (view) next.set("view", view);
  if (tab) next.set("tab", tab);
  url.search = next.toString();
  history.replaceState(null, "", url);
  window.dispatchEvent(new PopStateEvent("popstate"));
}

class PageBoundary extends Component<
  { children: ReactNode },
  { error: string }
> {
  state = { error: "" };
  static getDerivedStateFromError(error: unknown) {
    return { error: message(error) || "领域页面无法载入。" };
  }
  render() {
    return this.state.error ? (
      <DomainPageError error={this.state.error} />
    ) : (
      this.props.children
    );
  }
}

function DomainPageError({ error }: { error: string }) {
  return (
    <section className="panel">
      <p role="alert">领域页面无法载入 · {error}</p>
      <ActionButton onClick={() => location.reload()}>
        重新载入当前页面
      </ActionButton>
    </section>
  );
}

async function loadDomainPage(entry: string, exportName: string) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const module = await Promise.race([
      import(/* @vite-ignore */ entry),
      new Promise<never>((_, reject) => {
        timer = setTimeout(
          () => reject(new Error("加载领域页面模块超时")),
          12_000,
        );
      }),
    ]);
    const page: unknown = module[exportName];
    if (typeof page !== "function") throw new Error("领域页面入口无效");
    return page as ComponentType;
  } finally {
    clearTimeout(timer);
  }
}

// What the shell holds for a mounted page: the project and the URL.
type Shell = {
  project: string;
  selectProject: (id: string) => void;
  route: DomainRoute;
  navigate: (target: DomainDestination) => void;
  shutdown: () => Promise<void>;
};

function DomainPage({
  directory,
  contribution,
  shell,
  streamGeneration,
}: {
  directory: Directory;
  contribution: Contribution;
  shell: Shell;
  streamGeneration: number;
}) {
  const target = supportedTarget(directory);
  const binding = target?.bindings.find(
    ({ contribution: id }) => id === contribution.id,
  );
  const domainId = directory.active?.id ?? "";
  const epoch = directory.epoch;
  const base = `/domain-assets/${domainId}/${epoch}/${directory.active?.digest}/`;
  const entry = binding && base + binding.entry;
  const styles = binding ? target?.styles : undefined;
  useLayoutEffect(() => {
    const links = (styles ?? []).map((style) => {
      const link = document.createElement("link");
      link.rel = "stylesheet";
      link.href = base + style;
      document.head.append(link);
      return link;
    });
    return () => links.forEach((link) => link.remove());
  }, [base, styles]);
  const exportName = binding?.export;
  const [loaded, setLoaded] = useState<{
    entry: string;
    exportName: string;
    page?: ComponentType;
    error?: string;
  }>();
  useEffect(() => {
    if (!entry || !exportName) return;
    let active = true;
    void loadDomainPage(entry, exportName).then(
      (page) => {
        if (active) setLoaded({ entry, exportName, page });
      },
      (failure: unknown) => {
        if (active) setLoaded({ entry, exportName, error: message(failure) });
      },
    );
    return () => {
      active = false;
    };
  }, [entry, exportName]);
  const current =
    loaded?.entry === entry && loaded?.exportName === exportName
      ? loaded
      : undefined;
  const Page = current?.page;
  // A delayed callback keeps the controller of the project that created it.
  const lifetime = useMemo<{ project: string; signal?: AbortSignal }>(
    () => ({ project: shell.project }),
    [shell.project],
  );
  useLayoutEffect(() => {
    const controller = new AbortController();
    lifetime.signal = controller.signal;
    return () => controller.abort();
  }, [lifetime]);
  // Share the core's own request boundary and cache, scoped to this domain, epoch and lifetime.
  const request = useCallback<Request>(
    (method, params = {}, options = {}) =>
      standaloneRequest(
        method,
        {
          ...params,
          ...(domainId ? { domain_id: domainId } : {}),
          domain_epoch: epoch,
        },
        {
          ...options,
          signal: AbortSignal.any(
            [lifetime.signal, options.signal].filter(
              (signal): signal is AbortSignal => !!signal,
            ),
          ),
        },
      ),
    [domainId, epoch, lifetime],
  );
  // A handler call ends with the page.
  const invoke = useCallback(
    (handler: string, input: Data) =>
      rpc(
        "query.domain.invoke",
        { ...(domainId ? { domain_id: domainId } : {}), epoch, handler, input },
        lifetime.signal,
      ),
    [domainId, epoch, lifetime],
  );
  const events = useCallback(
    (projectId?: string) => {
      const params = new URLSearchParams({
        tail: "true",
        configuration: "true",
        domain_epoch: String(epoch),
      });
      if (projectId) params.set("project_id", projectId);
      return new EventSource(`/events?${params}`);
    },
    [epoch],
  );
  const context = useMemo<DomainContext>(
    () => ({
      epoch,
      contribution: contribution.id,
      project: { id: lifetime.project, select: shell.selectProject },
      route: shell.route,
      request,
      invoke,
      events,
      streamGeneration,
      navigate: shell.navigate,
      shutdown: shell.shutdown,
    }),
    [
      epoch,
      contribution.id,
      lifetime,
      shell,
      request,
      invoke,
      events,
      streamGeneration,
    ],
  );
  if (reactTargets(directory).length > 0 && !target)
    return (
      <main>
        <p role="alert">领域包与 Web Core 版本不兼容。</p>
      </main>
    );
  if (target && entry && exportName)
    return (
      <DomainProvider.Provider value={context}>
        <PageBoundary key={lifetime.project}>
          {current?.error ? (
            <DomainPageError error={current.error} />
          ) : Page ? (
            <Suspense fallback={<p role="status">正在载入领域页面…</p>}>
              <Page />
            </Suspense>
          ) : (
            <p role="status">正在载入领域页面…</p>
          )}
        </PageBoundary>
      </DomainProvider.Provider>
    );
  return (
    <main>
      <section className="panel">
        <h2>{contribution.title}</h2>
        <DomainProvider.Provider value={context}>
          <PageBoundary key={lifetime.project}>
            <CoreQuery
              handler={contribution.query}
              run={(_, input) =>
                contribution.projection
                  ? rpc("query.domain.contribution", {
                      ...(domainId ? { domain_id: domainId } : {}),
                      epoch,
                      contribution: contribution.id,
                      input,
                    })
                  : context.invoke(contribution.query, input)
              }
              fields={contribution.inputs}
              resultFields={contribution.fields}
            />
          </PageBoundary>
        </DomainProvider.Provider>
      </section>
    </main>
  );
}

type Field = { key: string; label: string };

function CoreQuery({
  handler,
  run,
  fields = [{ key: "path", label: "本地仓库路径" }],
  resultFields,
}: {
  handler: string;
  run: (handler: string, input: Data) => Promise<unknown>;
  fields?: Field[];
  resultFields?: Field[];
}) {
  const [result, setResult] = useState<unknown>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const data = Object.fromEntries(new FormData(event.currentTarget));
    setBusy(true);
    setError("");
    try {
      setResult(await run(handler, data));
    } catch (failure) {
      setError(message(failure));
    } finally {
      setBusy(false);
    }
  }
  const displayed =
    resultFields && result && typeof result === "object"
      ? resultFields.filter(({ key }) => Object.hasOwn(result, key))
      : [];
  return (
    <form onSubmit={submit}>
      {fields.map(({ key, label }) => (
        <p key={key}>
          <label>
            {label}
            <input name={key} required />
          </label>
        </p>
      ))}
      {handler === "query.core.git.diff" && (
        <>
          <p>
            <label>
              起始提交
              <input name="from" required />
            </label>
          </p>
          <p>
            <label>
              结束提交
              <input name="to" defaultValue="HEAD" required />
            </label>
          </p>
        </>
      )}
      <button type="submit" disabled={busy}>
        查询
      </button>
      {error && <p role="alert">{error}</p>}
      {displayed.length > 0 ? (
        <dl>
          {displayed.map(({ key, label }) => (
            <div key={key}>
              <dt>{label}</dt>
              <dd>
                {typeof (result as Data)[key] === "object" ? (
                  <pre>{JSON.stringify((result as Data)[key], null, 2)}</pre>
                ) : (
                  String((result as Data)[key])
                )}
              </dd>
            </div>
          ))}
        </dl>
      ) : (
        result !== undefined && <pre>{JSON.stringify(result, null, 2)}</pre>
      )}
    </form>
  );
}

function DatasetSetup({
  lifecycle,
  onLifecycle,
  opened,
}: {
  lifecycle?: Lifecycle;
  onLifecycle: (next?: Lifecycle) => void;
  opened: () => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const initializing = lifecycle?.status === "initializing";
  return (
    <section className="panel">
      <div className="panel-heading">
        <h2>打开数据集</h2>
      </div>
      <ActionForm
        onSubmit={async (event) => {
          event.preventDefault();
          if (busy || initializing) return;
          const path = new FormData(event.currentTarget).get("path");
          setBusy(true);
          setError("");
          try {
            const capabilities = await fetch("/capabilities").then((response) =>
              response.json(),
            );
            onLifecycle(capabilities.lifecycle);
            if (capabilities.setup_required) {
              const response = await fetch("/setup", {
                method: "POST",
                headers: { "content-type": "application/json" },
                body: JSON.stringify({
                  path,
                  command_id: crypto.randomUUID(),
                  instance_id: capabilities.lifecycle?.instance_id,
                  expected_revision: capabilities.lifecycle?.revision,
                }),
              });
              const result = await response.json();
              if (result.lifecycle) onLifecycle(result.lifecycle);
              if (result.lifecycle?.status === "initializing") return;
              if (result.error) throw new Error(result.error);
            }
            await opened();
          } catch (failure) {
            setError(message(failure));
          } finally {
            setBusy(false);
          }
        }}
      >
        <label>
          数据目录
          <input
            name="path"
            defaultValue="./data"
            disabled={busy || initializing}
            required
          />
        </label>
        <ActionButton className="primary" disabled={busy || initializing}>
          初始化 / 打开数据集
        </ActionButton>
      </ActionForm>
      {(initializing || busy) && (
        <p role="status">正在打开数据集，完成后将自动进入工作台。</p>
      )}
      {error && <p role="alert">{error}</p>}
      <KernelConnection />
    </section>
  );
}

function WorkflowLookup({ directory }: { directory: Directory }) {
  const [run, setRun] = useState({ project_id: "", execution_id: "" });
  const [selection, setSelection] = useState({ workflow: "", mode: "rust" });
  const [value, setValue] = useState<unknown>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  async function submit(action: () => Promise<void>) {
    setError("");
    setBusy(true);
    try {
      await action();
    } catch (reason) {
      setError(message(reason));
    } finally {
      setBusy(false);
    }
  }

  const workflows =
    directory.sources?.filter((row) => row.type === "workflow") ?? [];
  const workflow = selection.workflow || workflows[0]?.id || "";
  const needsOwner = Object.values(directory.entity_types ?? {}).some(
    (type) => type.workflows?.[workflow],
  );
  const canUseAgent = directory.agent_workflows?.includes(workflow) ?? false;
  const mode =
    canUseAgent || selection.mode !== "agent" ? selection.mode : "rust";
  return (
    <section className="panel">
      <h2>领域工作流</h2>
      {workflows.length > 0 && (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            const owner = new FormData(event.currentTarget);
            void submit(async () => {
              const receipt = await rpc<typeof run>("domain.workflow.start", {
                ...(directory.active?.id
                  ? { domain_id: directory.active.id }
                  : {}),
                epoch: directory.epoch,
                workflow_ref: workflow,
                mode,
                command_id: crypto.randomUUID(),
                ...(needsOwner && {
                  project_id: owner.get("owner_project"),
                  entity_id: owner.get("owner_entity"),
                  expected_revision: Number(owner.get("owner_revision")),
                }),
              });
              setRun(receipt);
              setValue(undefined);
            });
          }}
        >
          <label>
            工作流
            <select
              name="workflow_ref"
              value={workflow}
              onChange={(event) =>
                setSelection({ ...selection, workflow: event.target.value })
              }
            >
              {workflows.map((row) => (
                <option key={row.id} value={row.id}>
                  {row.name}
                </option>
              ))}
            </select>
          </label>
          <label>
            调度方式
            <select
              value={mode}
              onChange={(event) =>
                setSelection({ ...selection, mode: event.target.value })
              }
            >
              <option value="rust">Rust</option>
              <option value="manual">人工</option>
              {canUseAgent && <option value="agent">Agent</option>}
            </select>
          </label>
          {needsOwner && (
            <>
              <label>
                归属项目 ID
                <input name="owner_project" required />
              </label>
              <label>
                归属对象 ID
                <input name="owner_entity" required />
              </label>
              <label>
                归属对象修订
                <input name="owner_revision" min="1" type="number" required />
              </label>
            </>
          )}
          <button disabled={busy}>启动工作流</button>
        </form>
      )}
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void submit(async () =>
            setValue(
              await rpc("query.domain.workflow", {
                epoch: directory.epoch,
                ...run,
              }),
            ),
          );
        }}
      >
        <label>
          项目 ID
          <input
            name="project_id"
            required
            value={run.project_id}
            onChange={(event) =>
              setRun({ ...run, project_id: event.target.value })
            }
          />
        </label>
        <label>
          执行 ID
          <input
            name="execution_id"
            required
            value={run.execution_id}
            onChange={(event) =>
              setRun({ ...run, execution_id: event.target.value })
            }
          />
        </label>
        <button disabled={busy}>读取执行</button>
      </form>
      {error && <p role="alert">{error}</p>}
      {value !== undefined && (
        <pre aria-label="领域执行结果">{JSON.stringify(value, null, 2)}</pre>
      )}
    </section>
  );
}

async function archive(file: File) {
  if (file.size > 2 * 1024 * 1024) throw new Error("领域 ZIP 超出大小限制");
  return await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error("无法读取 ZIP"));
    reader.onload = () => resolve(String(reader.result).split(",")[1]);
    reader.readAsDataURL(file);
  });
}

function workbenchEntry(directory?: Directory) {
  return supportedTarget(directory)?.bindings.find(({ home }) => home)
    ?.contribution;
}

function enabledDomainsOf(directory?: Directory): DomainView[] {
  if (!directory) return [];
  if (directory.domains) return directory.domains;
  if (!directory.active) return [];
  return [
    {
      id: directory.active.id,
      digest: directory.active.digest,
      version: directory.active.version,
      epoch: directory.epoch,
      active: directory.active,
      contributions: directory.contributions,
      targets: directory.targets,
      sources: directory.sources,
      agent_workflows: directory.agent_workflows,
      project_connection: directory.project_connection,
      entity_types: directory.entity_types,
    },
  ];
}

function resolveDomainView(
  directory: Directory | undefined,
  selectedDomain: string | null,
  selectedView: string | null,
): DomainView | undefined {
  const domains = enabledDomainsOf(directory);
  if (!domains.length) return undefined;
  if (selectedDomain) {
    const explicit = domains.find(({ id }) => id === selectedDomain);
    if (explicit) return explicit;
  }
  if (selectedView) {
    const byContribution = domains.find((domain) =>
      domain.contributions?.some(({ id }) => id === selectedView),
    );
    if (byContribution) return byContribution;
  }
  if (directory?.active?.digest) {
    const primary = domains.find(
      ({ digest }) => digest === directory.active?.digest,
    );
    if (primary) return primary;
  }
  return domains[0];
}

function asDirectory(
  directory: Directory | undefined,
  domain: DomainView | undefined,
): Directory | undefined {
  if (!directory) return undefined;
  if (!domain) return directory;
  return {
    epoch: domain.epoch,
    domains: directory.domains,
    active: domain.active,
    contributions: domain.contributions,
    targets: domain.targets,
    sources: domain.sources,
    agent_workflows: domain.agent_workflows,
    project_connection: domain.project_connection,
    entity_types: domain.entity_types,
  };
}

export function AppRoot() {
  const [directory, setDirectory] = useState<Directory>();
  const [packages, setPackages] = useState<Package[]>([]);
  const [forcedPackages, setForcedPackages] = useState(new Set<string>());
  const [importResult, setImportResult] = useState<{
    total: number;
    failures: { name: string; reason: string }[];
  }>();
  const [selected, setSelected] = useState(() =>
    new URLSearchParams(location.search).get("view"),
  );
  const [selectedDomain, setSelectedDomain] = useState(() =>
    new URLSearchParams(location.search).get("domain"),
  );
  const [project, setProject] = useState(
    () => new URLSearchParams(location.search).get("project_id") ?? "",
  );
  const [routeParams, setRouteParams] = useState(() => domainParams());
  // The URL is the one source: every navigation writes it, then reads it back.
  const readLocation = useCallback(() => {
    const params = new URLSearchParams(location.search);
    setSelected(params.get("view"));
    setSelectedDomain(params.get("domain"));
    setProject(params.get("project_id") ?? "");
    setRouteParams(domainParams());
  }, []);
  const go = useCallback(
    (params: URLSearchParams) => {
      const search = `?${params}`;
      if (location.search !== search) history.pushState({}, "", search);
      readLocation();
    },
    [readLocation],
  );
  const writeRoute = useCallback(
    (changes: Record<string, string | null>, push: boolean) => {
      const search = `?${mergedRoute(changes)}`;
      if (location.search !== search)
        history[push ? "pushState" : "replaceState"]({}, "", search);
      setRouteParams(domainParams(search));
    },
    [],
  );
  const route = useMemo<DomainRoute>(
    () => ({
      params: routeParams,
      replace: (changes) => writeRoute(changes, false),
      push: (changes) => writeRoute(changes, true),
    }),
    [routeParams, writeRoute],
  );
  const selectProject = useCallback(
    (id: string) => {
      const params = new URLSearchParams(location.search);
      if (id) params.set("project_id", id);
      else params.delete("project_id");
      go(params);
    },
    [go],
  );
  const [error, setError] = useState("");
  const [directoryError, setDirectoryError] = useState("");
  const [connectionError, setConnectionError] = useState("");
  const [streamGeneration, setStreamGeneration] = useState(0);
  const [auth, setAuth] = useState(false);
  const [needsDataset, setNeedsDataset] = useState(false);
  const [lifecycle, setLifecycle] = useState<Lifecycle>();
  const lifecycleRef = useRef<Lifecycle | undefined>(undefined);
  lifecycleRef.current = lifecycle;
  const loadedHost = useRef<string | undefined>(undefined);
  const directoryEpoch = useRef<number | undefined>(undefined);
  const [stopped, setStopped] = useState(false);
  const stoppedRef = useRef(false);
  const eventsRef = useRef<EventSource | null>(null);
  const [busy, setBusy] = useState(false);
  const refresh = useCallback(async (signal?: AbortSignal, replace = false) => {
    const timeout = AbortSignal.timeout(10000);
    const deadline = signal ? AbortSignal.any([signal, timeout]) : timeout;
    const [next, installed] = await Promise.all([
      rpc<Directory>("query.domain.active", {}, deadline),
      rpc<Package[]>("query.domain.installed", {}, deadline),
    ]);
    if (stoppedRef.current || signal?.aborted) return next;
    if (
      replace ||
      directoryEpoch.current === undefined ||
      directoryEpoch.current <= next.epoch
    )
      directoryEpoch.current = next.epoch;
    setDirectory((previous) =>
      !replace && previous && previous.epoch > next.epoch ? previous : next,
    );
    setPackages(installed);
    setNeedsDataset(false);
    setDirectoryError("");
    return next;
  }, []);
  const reload = useCallback(
    async (checkProject: boolean, signal?: AbortSignal) => {
      const cancelled = () => stoppedRef.current || signal?.aborted;
      if (cancelled()) return;
      const deadline = () => {
        const timeout = AbortSignal.timeout(10000);
        return signal ? AbortSignal.any([signal, timeout]) : timeout;
      };
      let connected = false;
      try {
        let response = await fetch("/capabilities", {
          signal: deadline(),
        });
        if (response.status === 401) {
          const session = await fetch("/session", {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: "{}",
            signal: deadline(),
          });
          if (!session.ok && session.status !== 401)
            throw new Error(`无法恢复内核会话 · HTTP ${session.status}`);
          if (session.ok)
            response = await fetch("/capabilities", { signal: deadline() });
        }
        if (cancelled()) return;
        if (response.status === 401) {
          setAuth(true);
          setConnectionError("");
          return;
        }
        if (!response.ok)
          throw new Error(`无法连接内核 · HTTP ${response.status}`);
        connected = true;
        setConnectionError("");
        const capabilities = await response.json();
        if (
          capabilities.protocol_version !== 1 &&
          capabilities.protocol_version !== undefined
        )
          throw new Error("内核协议版本不兼容，请更新后重试。");
        if (cancelled()) return;
        setLifecycle(capabilities.lifecycle);
        if (capabilities.setup_required) {
          directoryEpoch.current = undefined;
          setDirectory(undefined);
          setPackages([]);
          setNeedsDataset(true);
          setDirectoryError("");
          return "ready";
        }
        const hostId = capabilities.lifecycle?.instance_id;
        const replace =
          !!hostId && !!loadedHost.current && loadedHost.current !== hostId;
        const next = await refresh(signal, replace);
        if (cancelled()) return;
        loadedHost.current = hostId;
        const url = new URL(location.href);
        const project = url.searchParams.get("project_id");
        const activeView = resolveDomainView(
          next,
          url.searchParams.get("domain"),
          url.searchParams.get("view"),
        );
        const scoped = asDirectory(next, activeView);
        const view = url.searchParams.get("view") || workbenchEntry(scoped);
        if (
          !checkProject ||
          !project ||
          !scoped?.contributions?.some(({ id }) => id === view)
        )
          return "ready";
        try {
          // Project-scoped streams may disconnect once the selected project is removed.
          await rpc(
            "query.project_directory",
            {
              project_id: project,
              ...(scoped.active?.id ? { domain_id: scoped.active.id } : {}),
              domain_epoch: scoped.epoch,
              limit: 1,
            },
            deadline(),
          );
        } catch (failure) {
          if (
            failure instanceof RpcError &&
            failure.code === "not_found" &&
            !cancelled() &&
            location.href === url.href
          )
            clearProjectRoute(url);
        }
        return "ready";
      } catch (failure) {
        if (cancelled()) return;
        const detail = message(failure);
        if (connected) setDirectoryError(detail);
        else setConnectionError(detail);
        return "retry";
      }
    },
    [refresh],
  );
  useEffect(() => {
    if (auth) return;
    const lifetime = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let delay = 250;
    let inFlight = false;
    let checkAgain = false;
    let reconnecting = false;
    const active = () => !lifetime.signal.aborted && !stoppedRef.current;
    const visible = () => document.visibilityState !== "hidden";
    function schedule() {
      if (timer !== undefined || !active() || !visible()) return;
      timer = setTimeout(() => {
        timer = undefined;
        void synchronize(true);
      }, delay);
      delay = Math.min(delay * 2, 5000);
    }
    function openEvents() {
      const events = new EventSource("/domain-events");
      eventsRef.current = events;
      let deferred = false;
      events.onopen = () => {
        deferred = false;
      };
      events.addEventListener("stream-deferred", () => {
        // The Host ended this stream to leave room for ordinary requests.
        // EventSource itself will retry using the server's interval.
        deferred = true;
      });
      events.addEventListener("domain", (event) => {
        delay = 250;
        if (reconnecting && active()) {
          reconnecting = false;
          setStreamGeneration((generation) => generation + 1);
        }
        let epoch = NaN;
        if (event instanceof MessageEvent) {
          try {
            const parsed = JSON.parse(String(event.data));
            epoch =
              typeof parsed === "number" ? parsed : Number(parsed?.epoch);
          } catch {
            epoch = Number(event.data);
          }
        }
        if (epoch !== directoryEpoch.current) void synchronize(true);
      });
      events.onerror = () => {
        if (deferred) return;
        events.close();
        if (eventsRef.current !== events) return;
        eventsRef.current = null;
        reconnecting = true;
        schedule();
      };
    }
    async function synchronize(checkProject: boolean) {
      if (!active()) return;
      if (inFlight) {
        checkAgain = true;
        return;
      }
      inFlight = true;
      const result = await reload(checkProject, lifetime.signal);
      inFlight = false;
      if (!active()) return;
      if (result === "retry") {
        schedule();
        return;
      }
      if (result !== "ready") return;
      if (!eventsRef.current && visible()) openEvents();
      if (checkAgain) {
        checkAgain = false;
        void synchronize(true);
      }
    }
    const onVisibilityChange = () => {
      if (visible()) {
        void synchronize(true);
        return;
      }
      if (timer !== undefined) {
        clearTimeout(timer);
        timer = undefined;
      }
      if (eventsRef.current) {
        reconnecting = true;
        eventsRef.current.close();
        eventsRef.current = null;
      }
    };
    void synchronize(false);
    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener("popstate", readLocation);
    return () => {
      lifetime.abort();
      if (timer !== undefined) clearTimeout(timer);
      eventsRef.current?.close();
      eventsRef.current = null;
      document.removeEventListener("visibilitychange", onVisibilityChange);
      window.removeEventListener("popstate", readLocation);
    };
  }, [auth, reload, readLocation]);
  const datasetInitializing =
    needsDataset && lifecycle?.status === "initializing";
  useEffect(() => {
    if (!datasetInitializing) return;
    const timer = setInterval(() => void reload(true), 1000);
    return () => clearInterval(timer);
  }, [datasetInitializing, reload]);
  const shutdown = useCallback(async () => {
    let current = lifecycleRef.current;
    if (!current) {
      const capabilities = await fetch("/capabilities")
        .then((response) => response.json())
        .catch(() => undefined);
      current = capabilities?.lifecycle;
    }
    const response = await fetch("/shutdown", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        command_id: crypto.randomUUID(),
        instance_id: current?.instance_id,
        expected_revision: current?.revision,
      }),
    });
    const outcome = await response.json();
    if (!response.ok || outcome.error)
      throw new Error(
        outcome.error
          ? `${outcome.code} · ${outcome.error}`
          : `退出失败 HTTP ${response.status}`,
      );
    stoppedRef.current = true;
    eventsRef.current?.close();
    setStopped(true);
    setDirectory(undefined);
    setConnectionError("");
    setDirectoryError("");
    setError("");
  }, []);
  const enabledDomains = enabledDomainsOf(directory);
  const activeDomain = resolveDomainView(directory, selectedDomain, selected);
  const activeDirectory = asDirectory(directory, activeDomain);
  const contributionIds = useRef<ReadonlySet<string>>(new Set());
  contributionIds.current = new Set(
    activeDirectory?.contributions?.map(({ id }) => id),
  );
  const navigate = useCallback(
    ({ view, project: target, params = {} }: DomainDestination) => {
      const url = new URLSearchParams({ ...params, view });
      // A project belongs to the page that selected it: it follows a move between
      // contributions and is dropped when a core page or another destination is opened.
      const current = new URLSearchParams(location.search);
      const currentDomain = current.get("domain");
      const follows =
        target === undefined &&
        contributionIds.current.has(view) &&
        contributionIds.current.has(current.get("view") ?? "");
      if (currentDomain && contributionIds.current.has(view)) {
        url.set("domain", currentDomain);
      }
      const id = target ?? (follows ? current.get("project_id") : undefined);
      if (id) url.set("project_id", id);
      go(url);
    },
    [go],
  );
  const select = useCallback(
    (id: string) => navigate({ view: id }),
    [navigate],
  );
  const enterDomain = useCallback(
    (domain: DomainView, targetView?: string) => {
      const view = targetView ?? workbenchEntry(asDirectory(directory, domain)) ?? "workflow";
      const url = new URLSearchParams({ domain: domain.id, view });
      go(url);
    },
    [directory, go],
  );
  async function mutate(
    action: () => Promise<unknown>,
    enterDigest?: string,
  ) {
    setError("");
    setBusy(true);
    try {
      await action();
      const next = await refresh();
      if (enterDigest) {
        const target =
          enabledDomainsOf(next).find(({ digest }) => digest === enterDigest) ??
          resolveDomainView(next, null, null);
        const scoped = asDirectory(next, target);
        const homeView = workbenchEntry(scoped);
        if (target && homeView) {
          const url = new URLSearchParams({ view: homeView });
          if (enabledDomainsOf(next).length > 1) url.set("domain", target.id);
          go(url);
        }
      }
    } catch (failure) {
      setError(message(failure));
    } finally {
      setBusy(false);
    }
  }
  function changePackage(
    method: "domain.activate" | "domain.deactivate" | "domain.uninstall",
    digest: string,
  ) {
    if (!directory) return;
    const force = forcedPackages.has(digest);
    void mutate(
      async () => {
        await rpc(method, { digest, epoch: directory.epoch, force });
        if (force) {
          setForcedPackages((previous) => {
            const next = new Set(previous);
            next.delete(digest);
            return next;
          });
        }
      },
      method === "domain.activate" ? digest : undefined,
    );
  }
  // Changes identity when the URL does, and only then.
  const shell = useMemo(
    () => ({ project, selectProject, route, navigate, shutdown }),
    [project, selectProject, route, navigate, shutdown],
  );
  const home = workbenchEntry(activeDirectory);
  const coreTab = route.params.tab;
  const corePage =
    selected === "history" || selected === "settings"
      ? selected
      : selected === "core" || (selected === null && !activeDirectory?.active)
        ? coreTab === "discussion" ||
          coreTab === "workflows" ||
          coreTab === "actors"
          ? coreTab
          : "core"
        : undefined;
  const platformView =
    selected === "packages" ||
    !!corePage ||
    (!home && (selected === "git" || selected === "workflow"));
  const contributions = activeDirectory?.contributions;
  const contribution =
    contributions?.find((item) => item.id === selected) ??
    (!platformView
      ? contributions?.find((item) => item.id === home)
      : undefined);
  const destination = contribution?.id;
  // A bound page brings its own navigation. The core's links would only flash before
  // the page mounts, and a click on one would leave the page the URL asks for.
  const bound = hasBinding(activeDirectory, contribution?.id);
  useLayoutEffect(() => {
    if (!destination || destination === selected) return;
    const params = new URLSearchParams(selected ? "" : location.search);
    if (selectedDomain) params.set("domain", selectedDomain);
    params.set("view", destination);
    history.replaceState({}, "", `?${params}`);
    readLocation();
  }, [destination, selected, selectedDomain, readLocation]);

  if (auth)
    return (
      <KernelAuthentication
        authenticated={async () => {
          try {
            await refresh();
          } catch (failure) {
            if (!message(failure).startsWith("setup_required ·")) throw failure;
            setNeedsDataset(true);
          }
          setAuth(false);
        }}
      />
    );
  return (
    <WorkbenchLayout
      navigation={
        <nav aria-label="工作台管理">
          <ActionButton
            className={selected === "packages" ? "nav active" : "nav"}
            aria-current={selected === "packages" ? "page" : undefined}
            onClick={() => select("packages")}
          >
            <PackageOpen size={18} aria-hidden="true" /> 领域管理
          </ActionButton>
          {enabledDomains.length > 1 &&
            enabledDomains.map((domain) => {
              const current =
                activeDomain?.id === domain.id && !platformView;
              return (
                <ActionButton
                  key={domain.id}
                  className={current ? "nav active" : "nav"}
                  aria-current={current ? "page" : undefined}
                  onClick={() => enterDomain(domain)}
                >
                  <LayoutDashboard size={18} aria-hidden="true" /> {domain.id}
                </ActionButton>
              );
            })}
        </nav>
      }
      // The core's links serve the core's own views: not before the directory is in,
      // and not while the page the URL asks for is about to mount.
      fallbackNavigation={
        !activeDirectory || bound ? undefined : (
          <nav aria-label="工作台导航">
            {home && !contribution && (
              <ActionButton className="nav" onClick={() => select(home)}>
                <LayoutDashboard size={18} aria-hidden="true" /> 领域工作台
              </ActionButton>
            )}
            {!activeDirectory.active &&
              (
                [
                  ["discussion", "角色讨论", MessagesSquare],
                  ["workflows", "流程与规范", Workflow],
                  ["actors", "角色与代理", UsersRound],
                ] as const
              ).map(([tab, title, Icon]) => (
                <ActionButton
                  key={tab}
                  className="nav"
                  aria-current={corePage === tab ? "page" : undefined}
                  onClick={() => navigate({ view: "core", params: { tab } })}
                >
                  <Icon size={18} aria-hidden="true" /> {title}
                </ActionButton>
              ))}
            {(
              [
                ["core", "基础组件", Library],
                ["history", "历史记录", History],
                ["settings", "设置", Settings],
              ] as const
            ).map(([id, title, Icon]) => {
              const active = corePage === id;
              return (
                <ActionButton
                  key={id}
                  className={active ? "nav active" : "nav"}
                  aria-current={active ? "page" : undefined}
                  onClick={() => select(id)}
                >
                  <Icon size={18} /> {title}
                </ActionButton>
              );
            })}
            {!home && activeDirectory?.active && (
              <ActionButton className="nav" onClick={() => select("workflow")}>
                领域工作流
              </ActionButton>
            )}
            {(!home || contribution) &&
              contributions?.map((item) => (
                <ActionButton
                  className="nav"
                  aria-current={selected === item.id ? "page" : undefined}
                  key={item.id}
                  onClick={() => select(item.id)}
                >
                  {item.title}
                </ActionButton>
              ))}
          </nav>
        )
      }
    >
      {error && <p role="alert">{error}</p>}
      {connectionError && <p role="alert">{connectionError}</p>}
      {directoryError && <p role="alert">读取工作台失败 · {directoryError}</p>}
      {stopped ? (
        <main>
          <section className="panel">
            <p role="status">内核已退出，请连接其他内核或重新启动后连接。</p>
            <KernelConnection />
          </section>
        </main>
      ) : activeDirectory && contribution ? (
        <DomainPage
          key={`${lifecycle?.instance_id}:${activeDirectory.active?.id}:${activeDirectory.epoch}:${activeDirectory.active?.digest}:${contribution.id}`}
          directory={activeDirectory}
          contribution={contribution}
          shell={shell}
          streamGeneration={streamGeneration}
        />
      ) : (
        <main>
          {needsDataset ? (
            <DatasetSetup
              lifecycle={lifecycle}
              onLifecycle={setLifecycle}
              opened={async () => {
                await reload(true);
              }}
            />
          ) : !directory ? (
            connectionError ? (
              <section className="panel">
                <p role="status">当前内核无法连接，可重试或连接其他内核。</p>
                <KernelConnection />
              </section>
            ) : directoryError ? null : (
              <p role="status">正在连接工作台…</p>
            )
          ) : corePage ? (
            <Suspense fallback={<p role="status">正在读取工作台…</p>}>
              <CorePages
                key={corePage}
                page={corePage}
                route={route}
                onShutdown={shutdown}
                streamGeneration={streamGeneration}
              />
            </Suspense>
          ) : selected === "workflow" && activeDirectory?.active ? (
            <WorkflowLookup
              key={`${activeDirectory.active.id}:${activeDirectory.epoch}`}
              directory={activeDirectory}
            />
          ) : selected === "git" ? (
            <section className="panel">
              <h2>Git</h2>
              <h3>仓库 HEAD</h3>
              <CoreQuery handler="query.core.git.head" run={rpc} />
              <h3>比较修订</h3>
              <CoreQuery handler="query.core.git.diff" run={rpc} />
            </section>
          ) : (
            <section className="panel">
              <h2>领域管理</h2>
              <p role="status">
                当前激活的领域：
                {enabledDomains.length
                  ? enabledDomains.map((item) => item.id).join("、")
                  : "空领域"}
              </p>
              <form
                onSubmit={(event) => {
                  event.preventDefault();
                  const form = event.currentTarget;
                  const files = new FormData(form)
                    .getAll("archive")
                    .filter(
                      (value): value is File =>
                        value instanceof File && Boolean(value.name),
                    );
                  if (busy || !files.length) return;
                  setImportResult(undefined);
                  void mutate(async () => {
                    const failures = [];
                    for (const file of files) {
                      try {
                        await rpc("domain.install", {
                          archive: await archive(file),
                        });
                      } catch (failure) {
                        failures.push({
                          name: file.name,
                          reason: message(failure),
                        });
                      }
                    }
                    if (!failures.length) form.reset();
                    setImportResult({ total: files.length, failures });
                  });
                }}
              >
                <label>
                  领域 ZIP
                  <input
                    type="file"
                    name="archive"
                    accept=".zip"
                    multiple
                    required
                    disabled={busy}
                  />
                </label>
                <button type="submit" disabled={busy || !directory}>
                  导入
                </button>
              </form>
              {importResult && (
                <div role={importResult.failures.length ? "alert" : "status"}>
                  <p>
                    已导入 {importResult.total - importResult.failures.length} /{" "}
                    {importResult.total} 个领域包。
                  </p>
                  {importResult.failures.length > 0 && (
                    <ul aria-label="导入失败的文件">
                      {importResult.failures.map(({ name, reason }, index) => (
                        <li key={index}>
                          {name} · {reason}
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              )}
              <ul aria-label="已安装的领域包">
                {packages.map((item) => {
                  const active = enabledDomains.some(
                    (domain) => domain.digest === item.digest,
                  );
                  const force = forcedPackages.has(item.digest);
                  return (
                    <li key={item.digest}>
                      {item.id} {item.version}{" "}
                      <button
                        disabled={busy || active}
                        onClick={() =>
                          changePackage("domain.activate", item.digest)
                        }
                      >
                        激活
                      </button>{" "}
                      <button
                        disabled={busy || !active}
                        onClick={() =>
                          changePackage("domain.deactivate", item.digest)
                        }
                      >
                        卸载
                      </button>{" "}
                      <button
                        disabled={busy || (active && !force)}
                        onClick={() => {
                          if (
                            window.confirm(
                              `${force ? "强制删除" : "删除"}领域包 ${item.id} ${item.version}？已保存的项目数据会保留。`,
                            )
                          )
                            changePackage("domain.uninstall", item.digest);
                        }}
                      >
                        删除
                      </button>{" "}
                      <label
                        className="domain-package-force"
                        title="允许在项目有在途工作流或待核对操作时执行"
                      >
                        <input
                          type="checkbox"
                          checked={force}
                          disabled={busy}
                          onChange={(event) => {
                            const checked = event.currentTarget.checked;
                            setForcedPackages((previous) => {
                              const next = new Set(previous);
                              if (checked) next.add(item.digest);
                              else next.delete(item.digest);
                              return next;
                            });
                          }}
                        />
                        强制
                      </label>
                    </li>
                  );
                })}
              </ul>
            </section>
          )}
        </main>
      )}
    </WorkbenchLayout>
  );
}
