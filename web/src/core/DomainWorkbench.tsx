import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  History,
  LayoutDashboard,
  Library,
  MessagesSquare,
  Settings,
  UsersRound,
  Workflow,
  Wrench,
} from "lucide-react";
import { ActionButton } from "../sdk/ActionFeedback";
import { deferPage } from "../sdk/deferred-page";
import { WorkbenchLayout } from "../sdk/workbench-layout";
import {
  KernelAuthentication,
  KernelConnection,
} from "../kit/KernelConnection";
import { exchangeKernelSession } from "../kit/kernel-session";
import type { DomainDestination, DomainRoute } from "../sdk/context";
import { RpcError, type Row } from "../sdk/rpc-types";
import { sharedDiscussionPage, sharedLink } from "../sdk/shared-pages";
import { RoleConversation } from "../kit/RoleConversation";
import { standaloneRequest } from "../sdk/workbench-request";
import { DomainManagementPage } from "./DomainManagementPage";
import { DomainPageHost } from "./DomainPageHost";
import { DomainServicesPage, type ServicesRoute } from "./DomainServicesPage";
import { DomainSwitcher } from "./DomainSwitcher";
import { PackageOverview } from "./PackageOverview";
import { DiscussionScopeBar } from "./ProjectPicker";
import { PageBoundary } from "./PageBoundary";
import { ServiceCall } from "./ServiceCall";
import { useKeptPackagePage } from "./kept-package-page";
import { directoryEvents, sharedEvents } from "./shared-events";
import { DatasetSetup, WorkflowLookup } from "./WorkbenchSetup";
import {
  asDirectory,
  businessServices,
  checkDomainProject,
  soleDomainProject,
  hasBusinessHome,
  PACKAGE_OVERVIEW,
  readDirectory,
  domainTitle,
  clearProjectRoute,
  domainParams,
  enabledDomainsOf,
  hasBinding,
  lastDomainProject,
  mergedRoute,
  message,
  rememberDomainProject,
  resolveDomainView,
  rpc,
  workbenchEntry,
  type Directory,
  type DomainView,
  type Lifecycle,
  type Package,
} from "./workbench-domain";

// Not React.lazy: once a Suspense placeholder shows, React keeps it for 300 ms
// however quickly the code arrives.
const { Page: OperationsPage, preload: preloadOperationsPage } = deferPage(() =>
  import("../kit/ProjectOperations").then((module) => module.OperationsPage),
);
const { Page: CorePages, preload: preloadCorePages } = deferPage(() =>
  import("./CorePages").then((module) => module.CorePages),
);

/** Fetches the pages every domain can open. A failure is left to the page itself,
 * which asks again when opened and reports it there. */
function preloadPlatformPages() {
  void preloadOperationsPage().catch(() => {});
  void preloadCorePages().catch(() => {});
}

/** A service page needs a project. With one project in the domain it is
 * chosen at once; with several the person picks; with none it says so. */
function ServiceProjectChoice({
  domain,
  choose,
}: {
  domain?: DomainView;
  choose: (id: string) => void;
}) {
  const [projects, setProjects] = useState<{ id: string; title?: string }[]>();
  const [failure, setFailure] = useState("");
  const domainId = domain?.id;
  const epoch = domain?.epoch;
  useEffect(() => {
    if (!domainId) return;
    const controller = new AbortController();
    standaloneRequest(
      "query.project_directory",
      { domain_id: domainId, domain_epoch: epoch, limit: 100 },
      { signal: controller.signal },
    ).then(
      (page: { projects?: { id: string; title?: string }[] }) => {
        if (controller.signal.aborted) return;
        const found = page?.projects ?? [];
        if (found.length === 1) choose(found[0].id);
        else setProjects(found);
      },
      (error) => !controller.signal.aborted && setFailure(String(error)),
    );
    return () => controller.abort();
  }, [domainId, epoch, choose]);
  if (failure) return <p role="alert">{failure}</p>;
  if (!projects) return <p role="status">正在读取项目…</p>;
  if (!projects.length)
    return <p>该领域还没有项目，发布上线后会创建试点项目。</p>;
  return (
    <section>
      <p>请选择项目：</p>
      {projects.map((project) => (
        <ActionButton key={project.id} onClick={() => choose(project.id)}>
          {project.title || project.id}
        </ActionButton>
      ))}
    </section>
  );
}

function inlineTargets(directory: Directory) {
  const inline: string[] = [];
  for (const { id, targets } of enabledDomainsOf(directory)) {
    targets?.forEach(({ isolation }, index) => {
      if (isolation === "inline") inline.push(`${id}:${index}`);
    });
  }
  return inline.join("|");
}

/** Older catalog links name no view; the shared page takes the place of that address. */
function rewriteSharedLink() {
  const moved = sharedLink(new URLSearchParams(location.search));
  if (!moved) return;
  const query = new URLSearchParams({ ...moved.params, view: moved.view });
  history.replaceState(history.state, "", `?${query}`);
}

export function AppRoot() {
  // Before any state below reads the address.
  useState(rewriteSharedLink);
  // The package page that the shared discussion entry is showing.
  const discussionHeld = useRef<string | undefined>(undefined);
  // Opened without naming a page: the primary package is shown, not chosen.
  const [landing] = useState(() => {
    const params = new URLSearchParams(location.search);
    return !params.has("view") && !params.has("domain");
  });
  const [directory, setDirectory] = useState<Directory>();
  const [packages, setPackages] = useState<Package[]>([]);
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
  const pendingDomainEntry = useRef<AbortController | null>(null);
  // The URL is the one source: every navigation writes it, then reads it back.
  const readLocation = useCallback(() => {
    pendingDomainEntry.current?.abort();
    pendingDomainEntry.current = null;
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
  const [error, setError] = useState("");
  const [directoryError, setDirectoryError] = useState("");
  const [connectionError, setConnectionError] = useState("");
  const [streamGeneration, setStreamGeneration] = useState(0);
  const [assistantOpen, setAssistantOpen] = useState(false);
  const [restricted, setRestricted] = useState(false);
  const [auth, setAuth] = useState(false);
  const connectionKey = useRef<string>(undefined);
  const [needsDataset, setNeedsDataset] = useState(false);
  const [lifecycle, setLifecycle] = useState<Lifecycle>();
  const lifecycleRef = useRef<Lifecycle | undefined>(undefined);
  lifecycleRef.current = lifecycle;
  const loadedHost = useRef<string | undefined>(undefined);
  const directorySnapshot = useRef<Directory>(undefined);
  const packageRefresh = useRef({ started: 0, applied: 0 });
  const [stopped, setStopped] = useState(false);
  const stoppedRef = useRef(false);
  const eventsRef = useRef<EventSource | null>(null);
  const refresh = useCallback(async (signal?: AbortSignal, replace = false) => {
    const sequence = ++packageRefresh.current.started;
    const timeout = AbortSignal.timeout(10000);
    const deadline = signal ? AbortSignal.any([signal, timeout]) : timeout;
    const [next, installed] = await Promise.all([
      readDirectory(deadline),
      rpc<Package[]>("query.domain.installed", {}, deadline),
    ]);
    if (stoppedRef.current || signal?.aborted) return next;
    if (
      replace ||
      !directorySnapshot.current ||
      directorySnapshot.current.epoch <= next.epoch
    )
      directorySnapshot.current = next;
    setDirectory((previous) =>
      !replace && previous && previous.epoch > next.epoch ? previous : next,
    );
    if (sequence > packageRefresh.current.applied) {
      packageRefresh.current.applied = sequence;
      setPackages(installed);
    }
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
        if (response.status === 401 && connectionKey.current) {
          const session = await exchangeKernelSession(
            connectionKey.current,
            deadline(),
          );
          if (session.ok)
            response = await fetch("/capabilities", { signal: deadline() });
          else if (session.status === 401 || session.status === 429)
            connectionKey.current = undefined;
          else throw new Error(`无法恢复内核会话 · HTTP ${session.status}`);
        }
        if (cancelled()) return;
        if (response.status === 401) {
          setAuth(true);
          setConnectionError("");
          return;
        }
        if (response.status === 403) {
          setRestricted(true);
          return "restricted";
        }
        setRestricted(false);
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
          directorySnapshot.current = undefined;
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
          !activeView ||
          !scoped?.contributions?.some(({ id }) => id === view)
        )
          return "ready";
        try {
          // Project-scoped streams may disconnect once the selected project is removed.
          await checkDomainProject(activeView, project, deadline());
        } catch (failure) {
          if (
            failure instanceof RpcError &&
            failure.code === "not_found" &&
            !cancelled() &&
            location.href === url.href
          ) {
            if (lastDomainProject(activeView.id) === project)
              rememberDomainProject(activeView.id, "");
            clearProjectRoute(url);
          }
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
    // Safari has no requestIdleCallback.
    if (typeof requestIdleCallback !== "function") {
      const timer = setTimeout(preloadPlatformPages, 200);
      return () => clearTimeout(timer);
    }
    const idle = requestIdleCallback(preloadPlatformPages, { timeout: 2_000 });
    return () => cancelIdleCallback(idle);
  }, []);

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
    // A trust change in the gap between reading the directory and subscribing
    // does not advance its epoch. Only packages requesting inline mode depend on trust.
    async function checkTrust(events: EventSource, snapshot: Directory) {
      const before = inlineTargets(snapshot);
      if (!snapshot.trust_sensitive && !before) return;
      const signal = AbortSignal.any([
        lifetime.signal,
        AbortSignal.timeout(10000),
      ]);
      const next = await readDirectory(signal).catch(() => null);
      if (
        eventsRef.current !== events ||
        directorySnapshot.current !== snapshot
      )
        return;
      if (
        !next ||
        next.epoch !== snapshot.epoch ||
        inlineTargets(next) !== before
      )
        void synchronize(true);
    }
    function openEvents() {
      const events = sharedEvents(directoryEvents);
      eventsRef.current = events;
      let deferred = false;
      let receivedDirectory = false;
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
            epoch = typeof parsed === "number" ? parsed : Number(parsed?.epoch);
          } catch {
            epoch = Number(event.data);
          }
        }
        const snapshot = directorySnapshot.current;
        if (receivedDirectory || epoch !== snapshot?.epoch)
          void synchronize(true);
        else void checkTrust(events, snapshot);
        receivedDirectory = true;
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
    const onOnline = () => {
      if (visible()) void synchronize(true);
    };
    void synchronize(false);
    window.addEventListener("online", onOnline);
    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener("popstate", readLocation);
    return () => {
      lifetime.abort();
      if (timer !== undefined) clearTimeout(timer);
      eventsRef.current?.close();
      eventsRef.current = null;
      window.removeEventListener("online", onOnline);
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
  const activeDomainId = activeDomain?.id;
  const activeDirectory = asDirectory(directory, activeDomain);
  const contributions = activeDirectory?.contributions;
  const contributionIds = useRef<ReadonlySet<string>>(new Set());
  useLayoutEffect(() => {
    contributionIds.current = new Set(contributions?.map(({ id }) => id));
  }, [contributions]);
  const selectProject = useCallback(
    (id: string) => {
      const params = new URLSearchParams(location.search);
      if (id) params.set("project_id", id);
      else {
        params.delete("project_id");
        if (activeDomainId) rememberDomainProject(activeDomainId, "");
      }
      go(params);
    },
    [activeDomainId, go],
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
      if (target === "" && activeDomainId && contributionIds.current.has(view))
        rememberDomainProject(activeDomainId, "");
      const id = target ?? (follows ? current.get("project_id") : undefined);
      if (id) url.set("project_id", id);
      go(url);
    },
    [activeDomainId, go],
  );
  const select = useCallback(
    (id: string) => navigate({ view: id }),
    [navigate],
  );
  const enterDomain = useCallback(
    async (
      domain: DomainView,
      source?: { id: string; project?: string },
      requested?: string,
      current?: string,
    ) => {
      pendingDomainEntry.current?.abort();
      const entered = asDirectory(directory, domain);
      const view =
        requested ??
        (hasBusinessHome(entered)
          ? PACKAGE_OVERVIEW
          : (workbenchEntry(entered) ?? "workflow"));
      const url = new URLSearchParams({ domain: domain.id, view });
      if (source) {
        url.set("from_domain", source.id);
        if (source.project) url.set("from_project", source.project);
      }
      // The package directory is independent of a project's data.
      if (view === PACKAGE_OVERVIEW && hasBusinessHome(entered)) {
        go(url);
        return;
      }
      const saved = current || lastDomainProject(domain.id);
      const controller = new AbortController();
      pendingDomainEntry.current = controller;
      const within = () =>
        AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]);
      if (saved) {
        try {
          await checkDomainProject(domain, saved, within());
          url.set("project_id", saved);
        } catch (failure) {
          if (
            !controller.signal.aborted &&
            failure instanceof RpcError &&
            failure.code === "not_found"
          )
            rememberDomainProject(domain.id, "");
        }
        if (controller.signal.aborted) return;
      }
      if (!url.has("project_id")) {
        try {
          const sole = await soleDomainProject(domain, within());
          if (sole) url.set("project_id", sole);
        } catch {
          // Without a project the page asks for one, as before.
        }
        if (controller.signal.aborted) return;
      }
      go(url);
    },
    [directory, go],
  );
  // Only explicitly registered entry points are reachable across package boundaries.
  const targets = useMemo(
    () =>
      enabledDomainsOf(directory).filter(
        (d) =>
          d.receive_action &&
          d.id !== activeDomainId &&
          workbenchEntry(asDirectory(directory, d)),
      ),
    [directory, activeDomainId],
  );
  const receivers = useMemo(
    () => targets.map((d) => ({ id: d.id, action: d.receive_action! })),
    [targets],
  );
  const openReceiver = useCallback(
    (id: string) => {
      const target = targets.find((d) => d.id === id);
      if (target && activeDomainId)
        void enterDomain(target, {
          id: activeDomainId,
          project: project || undefined,
        });
    },
    [targets, activeDomainId, project, enterDomain],
  );
  // The shared discussion entry opens a package's own page, for one of its projects or,
  // with no project, for the discussion of the package's roles.
  const openDiscussion = useCallback(
    (domainId: string, projectId: string) => {
      const target = enabledDomainsOf(directory).find((d) => d.id === domainId);
      const view = target && workbenchEntry(asDirectory(directory, target));
      if (!view) {
        go(
          new URLSearchParams({
            view: "core",
            tab: "discussion",
            ...(projectId ? { discussion_project: projectId } : {}),
          }),
        );
        return;
      }
      // Choosing no project keeps the one the package was last opened on.
      if (projectId) rememberDomainProject(domainId, projectId);
      go(
        new URLSearchParams({
          domain: domainId,
          view,
          ...(projectId ? { project_id: projectId } : {}),
          tab: "discussion",
        }),
      );
    },
    [directory, go],
  );
  const refreshDomains = useCallback(() => reload(true), [reload]);
  const shell = useMemo(
    () => ({
      project,
      selectProject,
      route,
      navigate,
      shutdown,
      receivers,
      openReceiver,
    }),
    [
      project,
      selectProject,
      route,
      navigate,
      shutdown,
      receivers,
      openReceiver,
    ],
  );
  const openServices = useCallback(
    ({ service, tab, project }: ServicesRoute, replace = false) => {
      const params = new URLSearchParams({ view: "services" });
      if (service) params.set("service", service);
      if (tab) params.set("tab", tab);
      if (project) params.set("project_id", project);
      if (replace) history.replaceState({}, "", `?${params}`);
      go(params);
    },
    [go],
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
  const operations = selected === "operations" || restricted;
  const servicesPage = selected === "services";
  // The platform's standard page for one of the domain's services:
  // view=service:<id>@<version>. It needs nothing from the package's UI.
  // A home page that is a business's own service page is replaced by the
  // platform's package overview, also when an older link names that home.
  const businessHome = hasBusinessHome(activeDirectory);
  const replacedHome =
    businessHome &&
    !operations &&
    !corePage &&
    coreTab !== "discussion" &&
    (selected === null ||
      selected === home ||
      selected === PACKAGE_OVERVIEW ||
      (!home && selected === activeDomain?.id + ".business-directory"));
  const services = businessServices(activeDirectory);
  const currentService = services.find(({ view }) => view === selected);
  const serviceView = currentService?.view.slice("service:".length);
  const platformView =
    operations ||
    selected === "packages" ||
    servicesPage ||
    !!corePage ||
    !!serviceView ||
    replacedHome ||
    (!home && selected === "workflow");
  const contribution = replacedHome
    ? undefined
    : (contributions?.find((item) => item.id === selected) ??
      (!platformView
        ? contributions?.find((item) => item.id === home)
        : undefined));
  const destination = contribution?.id;
  const projectPage = !!(destination || currentService || replacedHome);
  useLayoutEffect(() => {
    if (activeDomainId && projectPage && project)
      rememberDomainProject(activeDomainId, project);
  }, [activeDomainId, projectPage, project]);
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

  const kept = useKeptPackagePage(
    !auth &&
      !restricted &&
      !stopped &&
      !replacedHome &&
      !serviceView &&
      activeDirectory &&
      contribution
      ? {
          id: `${lifecycle?.instance_id}:${activeDirectory.active?.id}:${activeDirectory.epoch}:${activeDirectory.active?.digest}:${contribution.id}`,
          directory: activeDirectory,
          contribution,
          shell,
          onManagement: () => select("packages"),
          streamGeneration,
        }
      : undefined,
    !auth && !stopped && !!corePage,
    enabledDomains,
  );
  if (auth)
    return (
      <KernelAuthentication
        authenticated={async (token) => {
          connectionKey.current = token;
          await reload(false);
          setAuth(false);
        }}
      />
    );
  const worklist = (
    <OperationsPage
      request={standaloneRequest}
      key={project}
      domains={enabledDomains.map((domain) => ({
        id: domain.id,
        epoch: domain.epoch,
        goal: domain.contributions?.find((c) => c.id === domain.id + ".goal"),
      }))}
      projectId={project}
      route={route}
      selectProject={(id, domain, params) =>
        navigate({
          view: "operations",
          project: id,
          params: { ...params, domain },
        })
      }
    />
  );
  if (restricted) return <main>{worklist}</main>;
  // A package's discussion belongs to the shared entry, not to the package's menu,
  // unless it was opened on one session or execution from inside the package.
  discussionHeld.current = sharedDiscussionPage(
    discussionHeld.current,
    route.params,
    destination,
  );
  const sharedDiscussion = discussionHeld.current !== undefined;
  const navigationDomain =
    operations ||
    servicesPage ||
    selected === "packages" ||
    corePage ||
    sharedDiscussion
      ? undefined
      : activeDomain?.id;
  // Package menus own only their subtree. Core destinations stay in place
  // when a sandbox attaches, detaches or changes its active contribution.
  const platformNavigation = (
    <nav aria-label="工作台导航">
      <ActionButton
        className={servicesPage ? "nav active" : "nav"}
        aria-current={servicesPage ? "page" : undefined}
        onClick={() => openServices({})}
      >
        <Wrench size={18} aria-hidden="true" /> 领域服务
      </ActionButton>
      {(
        [
          ["discussion", "角色讨论", MessagesSquare],
          ["workflows", "流程与规范", Workflow],
          ["actors", "角色与代理", UsersRound],
        ] as const
      ).map(([tab, title, Icon]) => {
        const active =
          corePage === tab || (tab === "discussion" && sharedDiscussion);
        return (
          <ActionButton
            key={tab}
            className={active ? "nav active" : "nav"}
            aria-current={active ? "page" : undefined}
            onClick={() => navigate({ view: "core", params: { tab } })}
          >
            <Icon size={18} aria-hidden="true" /> {title}
          </ActionButton>
        );
      })}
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
    </nav>
  );
  // A section the service contract hands to the package's own component:
  // that contribution runs in its sandbox and reads the request itself.
  const renderSlotOf =
    (domain: DomainView | undefined, projectId: string) =>
    (slot: string, id: string, item: Row) => {
      const target = domain?.contributions?.find((c) => c.id === id);
      const owner = asDirectory(directory, domain);
      if (!owner || !target)
        return <p role="alert">定制区块 {id} 未在领域包中声明</p>;
      return (
        <DomainPageHost
          key={`${item.request_id}:${slot}:${id}`}
          directory={owner}
          contribution={target}
          shell={{
            ...shell,
            project: projectId,
            route: {
              ...route,
              params: {
                ...route.params,
                slot,
                request_id: item.request_id,
                service: item.service ?? "",
                version: String(item.version ?? ""),
              },
            },
          }}
          onManagement={() => select("packages")}
          streamGeneration={streamGeneration}
        />
      );
    };
  const openService = (view: string) => {
    if (activeDomain)
      void enterDomain(activeDomain, undefined, view, project || undefined);
  };
  const serviceNavigation =
    navigationDomain &&
    services.map(({ view, title }) => (
      <ActionButton
        className={selected === view ? "nav active" : "nav"}
        key={view}
        aria-current={selected === view ? "page" : undefined}
        onClick={() => openService(view)}
      >
        {title}
      </ActionButton>
    ));
  const packageNavigation = !bound && navigationDomain && (
    <>
      {!home && (
        <ActionButton className="nav" onClick={() => select("workflow")}>
          领域工作流
        </ActionButton>
      )}
      {contributions?.map((item) => (
        <ActionButton
          className="nav"
          aria-current={selected === item.id ? "page" : undefined}
          key={item.id}
          onClick={() => select(item.id)}
        >
          {item.title}
        </ActionButton>
      ))}
      {targets.map((d) => (
        <ActionButton
          key={d.id}
          className="nav"
          onClick={() => openReceiver(d.id)}
        >
          {d.receive_action} · {domainTitle(d)}
        </ActionButton>
      ))}
    </>
  );
  return (
    <WorkbenchLayout
      navigation={(outlet) => (
        <>
          <ActionButton
            className={operations ? "nav active" : "nav"}
            aria-current={operations ? "page" : undefined}
            onClick={() => navigate({ view: "operations" })}
          >
            <LayoutDashboard size={18} aria-hidden="true" /> 工作与待办
          </ActionButton>
          <DomainSwitcher
            domains={enabledDomains}
            activeId={navigationDomain}
            landing={landing}
            returnToOverview={businessHome && !replacedHome}
            management={selected === "packages"}
            onManagement={() => select("packages")}
            onSelect={enterDomain}
            domainNavigation={
              <>
                {serviceNavigation}
                {!businessHome && packageNavigation}
                {!businessHome && outlet}
              </>
            }
          />
          {directory && platformNavigation}
        </>
      )}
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
      ) : replacedHome && activeDomain ? (
        <main>
          <PackageOverview
            domain={activeDomain}
            services={services}
            open={openService}
          />
        </main>
      ) : servicesPage && directory && !needsDataset ? (
        <main>
          <DomainServicesPage
            domains={enabledDomains}
            route={{
              service: route.params.service,
              tab: route.params.tab,
              project,
            }}
            open={openServices}
            renderSlot={renderSlotOf}
          />
        </main>
      ) : serviceView ? (
        <main>
          {project && activeDomain ? (
            <ServiceCall
              key={`${project}:${serviceView}`}
              domainId={activeDomain.id}
              epoch={activeDomain.epoch}
              renderSlot={renderSlotOf(activeDomain, project)}
              projectId={project}
              title={currentService?.title}
              service={serviceView.slice(0, serviceView.lastIndexOf("@"))}
              version={Number(
                serviceView.slice(serviceView.lastIndexOf("@") + 1),
              )}
            />
          ) : (
            <ServiceProjectChoice
              domain={activeDomain}
              choose={selectProject}
            />
          )}
        </main>
      ) : activeDirectory && contribution ? (
        sharedDiscussion && (
          <DiscussionScopeBar
            value={project || `@${activeDomain?.id}`}
            domains={enabledDomains}
            streamGeneration={streamGeneration}
            onGlobal={() =>
              navigate({ view: "core", params: { tab: "discussion" } })
            }
            onProject={(next) =>
              next.domain
                ? openDiscussion(next.domain, next.id)
                : navigate({
                    view: "core",
                    params: {
                      tab: "discussion",
                      discussion_project: next.id,
                    },
                  })
            }
          />
        )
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
          ) : operations ? (
            <>
              <section className="panel">
                <button
                  type="button"
                  aria-expanded={
                    assistantOpen || !!route.params.assistant_session
                  }
                  onClick={() => {
                    if (route.params.assistant_session)
                      route.push({
                        assistant_session: null,
                        assistant_turn: null,
                      });
                    setAssistantOpen(
                      !(assistantOpen || !!route.params.assistant_session),
                    );
                  }}
                >
                  DevDesk 助手
                </button>
                {(assistantOpen || route.params.assistant_session) && (
                  <>
                    <p>
                      全局讨论 · 可查找服务、处理附件和跟进工作。在 Agent
                      目录配置 Harness
                      与模型，切换组合将新建会话。请核对操作目标、参数与版本后再发送批准指令。
                    </p>
                    <RoleConversation
                      initialRole="builtin-devdesk-role-assistant"
                      request={standaloneRequest}
                      streamGeneration={streamGeneration}
                      refresh={async () => {
                        await refreshDomains();
                      }}
                      initialSession={route.params.assistant_session}
                      initialTurn={route.params.assistant_turn}
                      locateDiscussion={(assistant_session, assistant_turn) =>
                        route.push({ assistant_session, assistant_turn })
                      }
                    />
                  </>
                )}
              </section>
              {worklist}
            </>
          ) : corePage ? (
            <PageBoundary
              key={corePage}
              onManagement={() => select("packages")}
            >
              {() => (
                <CorePages
                  page={corePage}
                  route={route}
                  domains={enabledDomains}
                  refreshDomains={refreshDomains}
                  openDiscussion={openDiscussion}
                  onShutdown={shutdown}
                  streamGeneration={streamGeneration}
                />
              )}
            </PageBoundary>
          ) : selected === "workflow" && activeDirectory?.active ? (
            <WorkflowLookup
              key={`${activeDirectory.active.id}:${activeDirectory.epoch}`}
              directory={activeDirectory}
            />
          ) : (
            <DomainManagementPage
              packages={packages}
              domains={enabledDomains}
              refresh={refresh}
              onEnter={enterDomain}
            />
          )}
        </main>
      )}
      {kept && (
        <div className="package-page" hidden={kept.hidden}>
          <DomainPageHost
            key={kept.page.id}
            directory={kept.page.directory}
            contribution={kept.page.contribution}
            shell={kept.page.shell}
            onManagement={kept.page.onManagement}
            streamGeneration={streamGeneration}
          />
        </div>
      )}
    </WorkbenchLayout>
  );
}
