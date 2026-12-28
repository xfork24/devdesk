import { bindMaterialScope, transferMaterial } from "../sdk/materials";
import { projectEvents, sharedEvents } from "./shared-events";
import {
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
  type ComponentProps,
  type ComponentType,
  type FormEvent,
} from "react";
import {
  DomainProvider,
  type Data,
  type DomainContext,
  type DomainDestination,
  type DomainRoute,
} from "../sdk/context";
import type { Request } from "../sdk/rpc-types";
import { createRequest, standaloneRequest } from "../sdk/workbench-request";
import { pageExport, pageLoadProblem } from "./web-target";
import { PageBoundary } from "./PageBoundary";
import { DomainSandboxHost } from "./DomainSandboxHost";
import { useDelegationReadiness } from "./use-delegation-readiness";
import {
  message,
  reactTargets,
  rpc,
  supportedTarget,
  targetProblems,
  type Contribution,
  type Directory,
} from "./workbench-domain";

export function DomainPageHost({
  onManagement,
  ...page
}: Omit<ComponentProps<typeof DomainPage>, "retry"> & {
  onManagement: () => void;
}) {
  const target = supportedTarget(page.directory);
  const active = page.directory.active;
  const generation = JSON.stringify([
    page.shell.project,
    active?.digest,
    page.directory.epoch,
    page.contribution.id,
  ]);
  if (
    active &&
    target &&
    target.isolation !== "inline" &&
    target.bindings.some(
      (binding) => binding.contribution === page.contribution.id,
    )
  ) {
    return (
      <PageBoundary key={generation} onManagement={onManagement}>
        {(retry) => (
          <DomainSandboxHost
            key={`${active.digest}:${page.directory.epoch}:${page.contribution.id}:${retry}`}
            domain={active.id}
            epoch={page.directory.epoch}
            digest={active.digest}
            contribution={page.contribution.id}
            title={page.contribution.title}
            allowedViews={target.bindings.map(
              ({ contribution }) => contribution,
            )}
            shell={page.shell}
            streamGeneration={page.streamGeneration}
          />
        )}
      </PageBoundary>
    );
  }
  return (
    <PageBoundary key={generation} onManagement={onManagement}>
      {(retry) => <DomainPage {...page} retry={retry} />}
    </PageBoundary>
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
    return pageExport(module, exportName) as ComponentType;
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
  receivers: ReadonlyArray<{ id: string; action: string }>;
  openReceiver: (id: string) => void;
  shutdown: () => Promise<void>;
};

function DomainPage({
  directory,
  contribution,
  shell,
  streamGeneration,
  retry,
}: {
  directory: Directory;
  contribution: Contribution;
  shell: Shell;
  streamGeneration: number;
  retry: number;
}) {
  const target = supportedTarget(directory);
  const binding = target?.bindings.find(
    ({ contribution: id }) => id === contribution.id,
  );
  const domainId = directory.active?.id ?? "";
  const epoch = directory.epoch;
  const base = `/domain-assets/${domainId}/${epoch}/${directory.active?.digest}/`;
  const retryQuery = retry ? `?retry=${retry}` : "";
  const entry = binding && base + binding.entry + retryQuery;
  const stylesKey = binding ? (target?.styles ?? []).join("\0") : "";
  const [stylesState, setStylesState] = useState<{
    base: string;
    stylesKey: string;
    error?: string;
  }>();
  useLayoutEffect(() => {
    if (!stylesKey) return;
    const styles = stylesKey.split("\0");
    let pending = styles.length;
    let settled = false;
    const timer = setTimeout(() => finish("加载领域样式超时"), 12_000);
    function finish(error?: string) {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      setStylesState({ base, stylesKey, error });
    }
    const links = styles.map((style) => {
      const link = document.createElement("link");
      link.rel = "stylesheet";
      link.href = base + style + retryQuery;
      link.onload = () => {
        if (--pending === 0) finish();
      };
      link.onerror = () => finish(`无法加载领域样式 ${style}`);
      document.head.append(link);
      return link;
    });
    return () => {
      settled = true;
      clearTimeout(timer);
      links.forEach((link) => link.remove());
    };
  }, [base, retryQuery, stylesKey]);
  const readyStyles =
    stylesState?.base === base && stylesState.stylesKey === stylesKey;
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
        if (active)
          setLoaded({ entry, exportName, error: pageLoadProblem(failure) });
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
    bindMaterialScope(lifetime.project, epoch, controller.signal);
    return () => controller.abort();
  }, [lifetime, epoch]);
  // Share the core's own request boundary and cache, scoped to this domain, epoch and lifetime.
  const services = target?.services;
  const inlineRequest = useMemo(
    () => (services ? createRequest(undefined, services) : standaloneRequest),
    [services],
  );
  const request = useCallback<Request>(
    (method, params = {}, options = {}) => {
      if (method.startsWith("bridge.service.")) {
        if (!lifetime.project || params.project_id !== lifetime.project)
          return Promise.reject(new Error("材料传输必须属于当前项目"));
        return transferMaterial(
          method.slice("bridge.service.".length),
          params,
          standaloneRequest,
          options.signal ?? AbortSignal.timeout(180000),
          undefined,
          true,
        );
      }
      return inlineRequest(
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
      );
    },
    [domainId, epoch, lifetime, inlineRequest],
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
    (projectId?: string) =>
      sharedEvents(projectEvents(projectId, epoch), lifetime.signal),
    [epoch, lifetime],
  );
  const { authorizeDelegation, dialog } = useDelegationReadiness(
    lifetime.project,
    domainId,
    epoch,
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
      receivers: shell.receivers,
      openReceiver: shell.openReceiver,
      authorizeDelegation,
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
      authorizeDelegation,
    ],
  );
  if (reactTargets(directory).length > 0 && !target)
    return (
      <main>
        <p role="alert">
          领域包与 Web Core 版本不兼容。{targetProblems(directory)}
        </p>
      </main>
    );
  if (current?.error) throw new Error(current.error);
  if (readyStyles && stylesState.error) throw new Error(stylesState.error);
  if (target && entry && exportName)
    return (
      <DomainProvider.Provider value={context}>
        {Page && (!stylesKey || readyStyles) ? (
          <Suspense fallback={<p role="status">正在载入领域页面…</p>}>
            <Page />
          </Suspense>
        ) : (
          <p role="status">正在载入领域页面…</p>
        )}
        {dialog}
      </DomainProvider.Provider>
    );
  return (
    <main>
      <section className="panel">
        <h2>{contribution.title}</h2>
        <DomainProvider.Provider value={context}>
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
        </DomainProvider.Provider>
      </section>
    </main>
  );
}

type Field = { key: string; label: string };

function CoreQuery({
  handler,
  run,
  fields = [],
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
