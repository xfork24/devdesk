import { PlatformIntake } from "./PlatformIntake";
import { platformFeature } from "./platformFeature";
import {
  type DomainContext,
  type MaterialRef,
  ActionTarget,
  ResourceVersion,
  RpcError,
  Row,
  Request,
  RequestOptions,
  DomainLayout,
  DomainStorageSection,
  ProjectSelector,
  displayText,
  shortId as short,
  useCatalogGeneration,
  deferPage,
  ActionButton,
  ActionForm,
  ActionSelect,
  currentActionTarget,
  publishActionFeedback,
  useActionFeedback,
  configurationIndexParams,
  getConfigurationSession,
  invalidateConfigurationQueries,
  invalidateModelCatalogs,
  observeConfigurationVersion,
  prefetchConfiguration,
  subscribeConfigurationSession,
  observeRuntimeEvent,
} from "@devdesk/web-sdk";
import {
  WorkflowPicker,
  WorkflowTabs,
  RawJsonReader,
  MaterialPicker,
  WorkflowDelegations,
  readingKeys,
  navigateReading,
  TemplateSettings,
  preloadConfigurationTab,
  selectedConfigurationTab,
  ConfigurationScope,
  MarkdownField,
  MarkdownPreview,
  RuntimePreparationStatus,
  PlanningProgress,
  KernelConnection,
} from "@devdesk/web-kit";
import { useFeatureDelegations } from "./useFeatureDelegations";

import { FeatureRequest } from "./FeatureRequest";
import { requestFields, updateRequest } from "./featureRequestData";
import { FeatureStart } from "./FeatureStart";
import { WorkflowExecutionRecords } from "./workflow/records/WorkflowExecutionRecords";
import { executionDirectoryParams } from "./workflow/records/workflow-record-data";

import {
  FeatureBranchQueue,
  type FeatureQueueItem,
} from "./FeatureBranchQueue";

import React, {
  useState,
  useEffect,
  useLayoutEffect,
  useCallback,
  useRef,
  useMemo,
  useSyncExternalStore,
  FormEvent,
} from "react";

import {
  Layers3,
  LayoutDashboard,
  Workflow,
  FileText,
  Library,
  History,
  Settings,
  Plus,
  ArrowRight,
  X,
  Pause,
  ChevronRight,
  FolderOpen,
  CircleDot,
  Check,
  Activity,
  Box,
  AlertTriangle,
} from "lucide-react";
import { WorkflowMaterials } from "./workflow/materials/WorkflowMaterials";
import { materialDirectoryParams } from "./workflow/materials/workflow-material-data";
import { WorkflowScope } from "./workflow/WorkflowScope";
import { GitHubConnection } from "./GitHubConnection";

const { Page: ProjectSettings, preload: loadProjectSettings } = deferPage(() =>
  import("./ProjectSettings").then((module) => module.ProjectSettings),
);
const { Page: DomainCatalogPage, preload: loadConfigurationPage } = deferPage(
  () => import("@devdesk/web-kit").then((module) => module.DomainCatalogPage),
);
const { Page: CallHistory, preload: loadCallHistory } = deferPage(() =>
  import("@devdesk/web-kit").then((module) => module.CallHistory),
);
const { Page: WorkStandard } = deferPage(() =>
  import("./WorkStandard").then((module) => module.WorkStandard),
);
const { Page: RepositorySettings } = deferPage(() =>
  import("./RepositorySettings").then((module) => module.RepositorySettings),
);
const { Page: RoleConversation, preload: loadRoleConversation } = deferPage(
  () => import("@devdesk/web-kit").then((module) => module.RoleConversation),
);
const discussionRoleAliases = Object.fromEntries(
  [
    "analyst",
    "architect",
    "developer",
    "team-manager",
    "reviewer",
    "tester",
  ].map((role) => [
    `builtin-role-${role}`,
    `software-development.role-${role}`,
  ]),
);
const { Page: RuntimeSettings, preload: loadRuntimeSettings } = deferPage(() =>
  import("@devdesk/web-kit").then((module) => module.RuntimeSettings),
);

const navigationChunks: Record<string, () => Promise<unknown>> = {
  workflows: loadConfigurationPage,
  components: loadConfigurationPage,
  actors: loadConfigurationPage,
  definitions: loadConfigurationPage,
  discussion: loadRoleConversation,
  history: loadCallHistory,
  settings: () => Promise.all([loadProjectSettings(), loadRuntimeSettings()]),
};

function preloadPage(tab: string) {
  if (Object.hasOwn(navigationChunks, tab))
    void navigationChunks[tab]().catch(() => {});
  if (tab === "workflows" || tab === "components")
    preloadConfigurationTab(tab === "workflows" ? "processes" : "foundations");
}

function initialCatalogQuery(tab: string, projectId?: string) {
  if (tab === "settings" || tab === "workflows")
    return configurationIndexParams(projectId);
  if (tab !== "components") return;
  const selected = selectedConfigurationTab("foundations");
  if (["model", "harness", "sandbox"].includes(selected))
    return configurationIndexParams(projectId, {
      archived: selected !== "model",
    });
}

function ConfigurationMain({
  scope,
  children,
  className,
}: {
  scope: React.ContextType<typeof ConfigurationScope>;
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <ConfigurationScope.Provider value={scope}>
      <main className={className}>{displayText(children)}</main>
    </ConfigurationScope.Provider>
  );
}

type Field = {
  key: string;
  label: string;
  value?: string;
  type?: "textarea" | "select" | "number" | "markdown" | "json";
  options?: { value: string; label: string }[];
  optional?: boolean;
  description?: string;
  advanced?: boolean;
  min?: number;
  max?: number;
};
type DialogSpec = {
  title: string;
  method: string;
  target?: string;
  payload?: Row;
  fields: Field[];
  requestV2?: boolean;
  revision?: number;
  preconditions?: ResourceVersion[];
  commandId?: string;
  feedbackTarget?: ActionTarget | null;
};
const labels: Record<string, string> = {
  draft: "草稿",
  completed: "已完成",
  running: "运行中",
  failed: "失败",
  cancelled: "已取消",
  interrupted: "已中断",
  queued: "排队中",
  succeeded: "成功",
  rejected: "已退回",
  pass: "通过",
  changes_requested: "要求修改",
  inconclusive: "不确定",
  active: "使用中",
  released: "已释放",
  cleanup_failed: "清理失败",
};
const pretty = (v: unknown) => JSON.stringify(v, null, 2);
const FEATURE_ENTITY_TYPE = "software-development.feature:1";
const TASK_ENTITY_TYPE = "software-development.task:1";
async function readProjectEntityPages(
  request: Request,
  epoch: number,
  projectId: string,
  types: string[],
  options?: RequestOptions,
) {
  const records: Row[] = [];
  let after: string | undefined;
  let cursor = Infinity;
  do {
    const page = await request(
      "query.domain.entities",
      { epoch, project_id: projectId, types, limit: 100, after },
      options,
    );
    records.push(...page.records);
    cursor = Math.min(
      cursor,
      Number.isSafeInteger(page.event_cursor) ? page.event_cursor : NaN,
    );
    after = page.next_after ?? undefined;
  } while (after);
  return { records, cursor };
}

async function readFeatureWindow(
  request: Request,
  epoch: number,
  projectId: string,
  offset: number,
  activity: string,
  snapshot?: string,
  signal?: AbortSignal,
) {
  const filter = ["running", "waiting_confirmation", "blocked"].includes(
    activity,
  )
    ? activity
    : undefined;
  try {
    const result = await request(
      "query.domain.entities",
      {
        epoch,
        project_id: projectId,
        types: [FEATURE_ENTITY_TYPE],
        limit: 50,
        filter: { window: { offset, activity: filter, snapshot } },
      },
      { fresh: true, signal },
    );
    return result.summary ? result : undefined;
  } catch (failure) {
    if (
      failure instanceof RpcError &&
      failure.code === "invalid_params" &&
      failure.message.includes("unknown field `window`")
    )
      return undefined;
    throw failure;
  }
}

function matchesActivity(item: Row, filter: string): boolean {
  switch (filter) {
    case "running":
      return item.workflow?.active === true;
    case "waiting_confirmation":
      return item.workflow?.last?.waiting_confirmation === true;
    case "blocked":
      return (
        item.workflow?.last?.blocked === true ||
        ["failed", "interrupted", "blocked", "needs_reconciliation"].includes(
          item.status,
        )
      );
    default:
      return true;
  }
}

function entityWorkflowStatus(record: Row): string {
  if (record?.workflow?.last?.waiting_confirmation)
    return "waiting_confirmation";
  if (record?.workflow?.last?.blocked) return "blocked";
  if (record?.workflow?.active)
    return record.workflow.last?.status || "running";
  return record?.workflow?.last?.status || "draft";
}

function isUnstartedFeature(feature?: Row): boolean {
  return (
    feature?.data?.origin?.kind !== "delegated" &&
    feature?.status === "draft" &&
    !feature.workflow?.active &&
    !feature.workflow?.last
  );
}

function cleanDelegatedTitle(title: string): string {
  const cleaned = title.replace(
    /\s*(?:[（(]\s*新建\s*[）)]|[-·/：:\s]+新建|新建)\s*$/,
    "",
  );
  return cleaned || title;
}

function featureFromEntity(record: Row): Row {
  const rawTitle = String(record.data?.title || record.id);
  return {
    id: record.id,
    project_id: record.project_id,
    title:
      record.data?.origin?.kind === "delegated"
        ? cleanDelegatedTitle(rawTitle)
        : rawTitle,
    initial_requirement: String(record.data?.initial_requirement || ""),
    status: entityWorkflowStatus(record),
    revision: record.revision,
    creation_order: record.creation_order,
    input_version: record.revision,
    data: record.data || {},
    relations: record.relations || {},
    workflow_inputs: record.workflow_inputs,
    workflow: record.workflow,
  };
}

function taskFromEntity(record: Row): Row {
  return {
    id: record.id,
    project_id: record.project_id,
    feature_id: record.relations?.feature?.[0] || "",
    title: String(record.data?.title || record.data?.key || record.id),
    status: entityWorkflowStatus(record),
    revision: record.revision,
    data: record.data || {},
    relations: record.relations || {},
    workflow: record.workflow,
  };
}
// Registering a GitHub project is a package's own command: the kernel learns the project
// through domain.project.create and keeps the connection as the package's handler reads it.
function registerProject(
  request: Request,
  domain: DomainContext,
  payload: Row,
): Promise<Row> {
  return request("domain.project.create", {
    epoch: domain.epoch,
    command_id: crypto.randomUUID(),
    title: payload.title || payload.repository,
    connection: {
      repository: payload.repository,
      mainline: payload.mainline || "main",
    },
    reuse_connection: true,
    ...(payload.auto_reflect || payload.auto_adopt
      ? {
          rsi: {
            provide: true,
            receive: true,
            auto_reflect: payload.auto_reflect === "yes",
            auto_adopt: payload.auto_adopt === "yes",
          },
        }
      : {}),
  });
}

function Badge({ value }: { value: string }) {
  return (
    <span className={`sd-badge sd-status-${value}`}>
      {displayText(labels[value] || value)}
    </span>
  );
}
function Empty({ children }: { children: React.ReactNode }) {
  return (
    <div className="empty">
      <Box size={26} />
      <p>{displayText(children)}</p>
    </div>
  );
}
function routeTabValue(
  params: Readonly<Record<string, string>>,
  fallback = "overview",
) {
  // 项目管理已并入项目设置；旧深链继续有效。
  const tab = params.tab === "projects" ? "settings" : params.tab;
  return [
    "overview",
    "workflows",
    "actors",
    "discussion",
    "components",
    "settings",
    "execution",
    "history",
  ].includes(tab || "")
    ? tab!
    : fallback;
}
function routeSignature(params: Readonly<Record<string, string>>) {
  return JSON.stringify(
    Object.entries(params).sort(([left], [right]) => left.localeCompare(right)),
  );
}
const defaultExecutionTab = "manager";
type ActivityFilter = "running" | "waiting_confirmation" | "blocked";
const executionTabs = [
  ["manager", "团队主管"],
  ["overview", "工作流程"],
  ["documents", "材料"],
  ["records", "执行记录"],
] as const;
function executionTabFromRoute(
  detail: string | undefined,
  fallback = defaultExecutionTab,
) {
  return detail === "context" ? "records" : detail || fallback;
}

function FeatureCacheProgress({
  projectId,
  featureId,
  request,
  visible,
}: {
  projectId: string;
  featureId: string;
  request: Request;
  visible: boolean;
}) {
  const [status, setStatus] = useState<"building" | "ready" | "failed">();

  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    const options = { prefetch: true, signal };
    const params = { project_id: projectId, work_id: featureId };
    let dismissal: ReturnType<typeof setTimeout> | undefined;
    async function prepare() {
      try {
        const state = await request(
          "query.archived_work_cache",
          params,
          options,
        );
        if (signal.aborted || state.state !== "missing") return;
        setStatus("building");
        const cache = await request(
          "query.archived_work_cache",
          { ...params, prepare: true },
          options,
        );
        if (signal.aborted) return;
        if (cache.state !== "ready") {
          setStatus(undefined);
          return;
        }
        setStatus("ready");
        dismissal = setTimeout(() => setStatus(undefined), 3200);
      } catch (error) {
        if (
          !signal.aborted &&
          !(error instanceof RpcError && error.code === "method_not_found")
        )
          setStatus("failed");
      } finally {
        if (!signal.aborted) {
          void Promise.allSettled([
            request(
              "query.workflow_materials",
              materialDirectoryParams(projectId, featureId),
              options,
            ),
            request(
              "query.workflow_executions",
              executionDirectoryParams(projectId, featureId),
              options,
            ),
          ]);
        }
      }
    }
    void prepare();
    return () => {
      controller.abort();
      clearTimeout(dismissal);
    };
  }, [featureId, projectId, request]);

  if (!visible) return null;
  return (
    <span className="sd-feature-cache" role="status">
      {status === "building" && (
        <>
          <progress aria-label="缓存构建中" />
          <span>缓存构建中</span>
        </>
      )}
      {status === "ready" && (
        <span className="sd-feature-cache-ready">
          <Check size={14} aria-hidden="true" />
          缓存构建成功
        </span>
      )}
      {status === "failed" && <span>缓存构建失败</span>}
    </span>
  );
}

const configurationLinkKeys = [
  "config_tab",
  "config_object",
  "permission_ref",
  "tool_ref",
  "workflow_id",
  "workflow_node",
  "workflow_port",
  "standard_id",
] as const;

function App({
  domain,
  initialTab,
}: {
  domain: DomainContext;
  initialTab?: string;
}) {
  const route = domain.route.params;
  const routeTab = routeTabValue(route, initialTab);
  const linkedConfiguration = JSON.stringify(
    configurationLinkKeys.map((key) => route[key]),
  );
  const syncIsolatedConfigurationQuery = useCallback(() => {
    if (!domain.isolated) return;
    // An isolated page owns its iframe URL; core cannot sync it through useDomain().
    // eslint-disable-next-line no-restricted-globals
    const query = new URLSearchParams(location.search);
    let changed = false;
    for (const key of configurationLinkKeys) {
      const value = route[key];
      if (value) {
        if (query.get(key) !== value) {
          query.set(key, value);
          changed = true;
        }
      } else if (query.has(key)) {
        query.delete(key);
        changed = true;
      }
    }
    // eslint-disable-next-line no-restricted-globals
    if (changed) history.replaceState(null, "", "?" + query);
  }, [domain.isolated, route]);
  // Sync before rendering DomainCatalogPage so initializers reading location.search see deep-link params.
  syncIsolatedConfigurationQuery();
  useLayoutEffect(syncIsolatedConfigurationQuery, [
    syncIsolatedConfigurationQuery,
  ]);
  // A domain page is given the core's request boundary, bound to its epoch.
  const rpc = domain.request;
  const discussionRequest = useCallback<Request>(
    (method, params, options) =>
      rpc(
        method,
        method === "query.role_experience"
          ? { ...params, work_name_relation: "feature" }
          : params,
        options,
      ),
    [rpc],
  );
  const contribution = domain.contribution;
  const domainEvents = domain.events;
  const streamGeneration = domain.streamGeneration;
  const catalogGeneration = useCatalogGeneration();
  const requestGeneration = useRef(0);
  const routeVersion = useRef(0);
  const lastWrittenRoute = useRef("");
  const activePage = useRef({
    tab: routeTab,
    featureId: "",
    taskFilter: "",
    executionTab: "",
  });
  const configurationVersion = useRef("");
  const runtimeView = useRef<
    | {
        roots: Set<string>;
        contexts: Set<string>;
      }
    | undefined
  >(undefined);
  const workspaceLoads = useRef(0);
  const workspaceRead = useRef<AbortController | null>(null);
  useEffect(() => () => workspaceRead.current?.abort(), []);
  const workspaceRefreshQueued = useRef(false);
  const workspaceEventCursor = useRef<number | undefined>(undefined);
  const refreshWorkspace = useRef<() => void>(() => {});
  const projectGeneration = useRef(0);
  const activityRequest = useRef<AbortController | null>(null);
  const kernelStopped = useRef(false);
  const [detailPages, setDetailPages] = useState<Record<string, number>>({});
  const [loadedData, setData] = useState<Row>();
  const configurationReadVersion = JSON.stringify(loadedData?.catalog_version);
  // Refresh editor reads on a committed configuration change while retaining their draft/feedback state.
  const [projectId, setProjectId] = useState(domain.project.id);
  const [featureId, setFeatureId] = useState(route.feature_id || "");
  const [tab, setTab] = useState(routeTab);
  const initialCatalog = useRef("");
  useEffect(() => preloadPage(tab), [tab]);
  const [branchQueueRevision, setBranchQueueRevision] = useState(0);
  // Bumped when an event reports the project directory changed, as from another client.
  const [directoryRevision, setDirectoryRevision] = useState(0);
  const configurationSession = useSyncExternalStore(
    subscribeConfigurationSession,
    getConfigurationSession,
  );
  const configurationLifetime = useMemo(
    () => ({
      scope: `${tab}:${projectId}:${configurationSession}`,
      controller: new AbortController(),
    }),
    [tab, projectId, configurationSession],
  );
  const configurationReader = useMemo(() => {
    const controller = configurationLifetime.controller;
    return {
      scope: `${configurationLifetime.scope}:${configurationReadVersion}`,
      controller,
      request: (
        method: string,
        params: Row = {},
        options: RequestOptions = {},
      ) =>
        rpc(
          method,
          params,
          options.shared ||
            !/^(query\.|models\.list|codex\.auth\.models)/.test(method)
            ? options
            : {
                ...options,
                signal: options.signal
                  ? AbortSignal.any([options.signal, controller.signal])
                  : controller.signal,
              },
        ),
    };
  }, [configurationLifetime, configurationReadVersion, rpc]);
  useEffect(
    () => () => configurationLifetime.controller.abort(),
    [configurationLifetime],
  );
  useEffect(
    () => () => activityRequest.current?.abort(),
    [tab, projectId, configurationSession],
  );
  const configurationRequest = configurationReader.request;
  const configurationScope = useMemo(
    () => ({
      request: configurationRequest,
      projectId: projectId || undefined,
      navigateConfiguration: (href: string) => {
        // Keep package-owned definitions in the same catalog, including links
        // into a workflow step or port. Core has a different configuration set.
        const params = new URLSearchParams(href);
        const tab = params.get("tab");
        if (
          params.get("view") !== "core" ||
          !tab ||
          !["actors", "workflows", "components"].includes(tab)
        ) {
          navigateReading(href);
          return;
        }
        const project = params.get("project_id") ?? (projectId || undefined);
        params.delete("project_id");
        params.delete("view");
        domain.navigate({
          view: contribution,
          project,
          params: Object.fromEntries(params),
        });
      },
    }),
    [configurationRequest, projectId, contribution, domain],
  );
  const [error, setError] = useState("");
  const [workspaceError, setWorkspaceError] = useState("");
  const [connection, setConnection] = useState("连接中");
  const [dialog, setDialog] = useState<DialogSpec>();
  const [busy, setBusy] = useState(false);
  const mutationInFlight = useRef(false);
  const [historyScope, setHistoryScope] = useState<"global" | "project">(
    route.history_scope === "global" ? "global" : "project",
  );
  const visibleHistoryScope = domain.isolated ? "project" : historyScope;
  const [featurePage, setFeaturePage] = useState(Number(route.page || 0));
  const featureWindow = useRef<{ scope: string; snapshot: string } | undefined>(
    undefined,
  );
  const [projectPage, setProjectPage] = useState(0);
  const [view, setView] = useState<{
    title: string;
    body: string;
    format?: "markdown";
    metadata?: Row;
  }>();
  const [focusedSession, setFocusedSession] = useState<Row | undefined>(() =>
    route.session_id && route.tab === "discussion"
      ? {
          id: route.session_id,
          owner_id:
            route.session_scope === "global"
              ? "global"
              : route.task_id || route.feature_id || domain.project.id,
          project_id: domain.project.id,
          turn_id: route.turn_id,
        }
      : undefined,
  );
  const discussionFocus =
    tab === "discussion" && focusedSession?.project_id === projectId
      ? focusedSession
      : undefined;
  const [taskFilter, setTaskFilter] = useState(route.task_id || "");
  const [readingTarget, setReadingTarget] = useState<Row>(() => ({
    ...Object.fromEntries(readingKeys.map((key) => [key, route[key] || ""])),
    _section: route.detail === "context" ? "frozen-input" : undefined,
    _project: domain.project.id,
    _feature: route.feature_id || "",
  }));
  const [executionTab, setExecutionTab] = useState(
    executionTabFromRoute(
      route.detail,
      route.tab === "documents" ? "documents" : defaultExecutionTab,
    ),
  );
  const [workflowStartNonce, setWorkflowStartNonce] = useState(0);
  activePage.current = { tab, featureId, taskFilter, executionTab };
  const workspaceFeatureId =
    tab === "execution" || tab === "discussion" ? featureId : "";
  const summaryPage =
    tab === "execution" &&
    ["manager", "overview"].includes(executionTab) &&
    !!projectId;
  // Summary DTOs are display-only. Hide them while navigating to a view that
  // needs exact details; keep header metadata and editor lifetimes stable.
  const data =
    loadedData?.kind === "execution_workspace" && !summaryPage
      ? undefined
      : loadedData;
  const workflowRoots =
    data?.kind === "execution_workspace"
      ? (data.workflow_roots ?? data.configurations ?? [])
      : (data?.configurations ?? []).filter(
          (record: Row) => record.type === "workflow_instance",
        );
  if (data && (!featureId || data.detail?.feature?.id === featureId)) {
    const owners = new Set([
      featureId,
      ...(data.detail?.tasks || []).map((task: Row) => task.id),
    ]);
    runtimeView.current = {
      roots: new Set(
        workflowRoots
          .filter(
            (record: Row) =>
              record.type === "workflow_instance" &&
              (!featureId || owners.has(record.data?.owner_id)),
          )
          .map((record: Row) => record.data?.root_instance_id || record.id),
      ),
      contexts: new Set(
        (data.detail?.contexts || []).map((context: Row) => context.id),
      ),
    };
  } else runtimeView.current = undefined;
  const activeReadingTarget =
    readingTarget._project === projectId && readingTarget._feature === featureId
      ? readingTarget
      : {};
  const [workFilter, setWorkFilter] = useState(route.filter || "");
  const syncingRoute = useRef(false);
  useEffect(() => {
    routeVersion.current++;
    const signature = routeSignature(domain.route.params);
    if (signature === lastWrittenRoute.current) return;
    lastWrittenRoute.current = signature;
    syncingRoute.current = true;
    const p = domain.route.params;
    setTab(routeTabValue(p, initialTab));
    setHistoryScope(p.history_scope === "global" ? "global" : "project");
    setFeatureId(p.feature_id || "");
    setTaskFilter(p.task_id || "");
    setExecutionTab(executionTabFromRoute(p.detail));
    setReadingTarget({
      ...Object.fromEntries(readingKeys.map((key) => [key, p[key] || ""])),
      _section: p.detail === "context" ? "frozen-input" : undefined,
      _project: projectId,
      _feature: p.feature_id || "",
    });
    setFocusedSession(
      p.tab === "discussion" && p.session_id
        ? {
            id: p.session_id,
            owner_id:
              p.session_scope === "global"
                ? "global"
                : p.task_id || p.feature_id || projectId,
            project_id: projectId,
            turn_id: p.turn_id,
          }
        : undefined,
    );
    setWorkFilter(p.filter || "");
    setFeaturePage(Number(p.page || 0));
  }, [domain.route.params, projectId, initialTab]);
  useEffect(() => {
    if (syncingRoute.current) {
      syncingRoute.current = false;
      return;
    }
    const validReading =
      !projectId ||
      (readingTarget._project === projectId &&
        readingTarget._feature === featureId);
    const changes: Record<string, string | null> = {
      tab,
      feature_id: featureId || null,
      task_id: taskFilter || null,
      detail:
        tab === "execution"
          ? executionTab === "records" &&
            validReading &&
            readingTarget._section === "frozen-input"
            ? "context"
            : executionTab
          : null,
      history_scope: tab === "history" ? historyScope : null,
      filter: workFilter || null,
      page: featurePage ? String(featurePage) : null,
    };
    for (const key of readingKeys) {
      changes[key] =
        validReading && readingTarget[key] ? readingTarget[key] : null;
    }
    if (discussionFocus) {
      changes.session_id = discussionFocus.id;
      changes.turn_id = discussionFocus.turn_id || null;
      changes.session_scope =
        discussionFocus.owner_id === "global" ? "global" : null;
    } else {
      changes.session_scope = null;
    }
    if (
      tab === "workflows" &&
      domain.route.params.workflow_id &&
      domain.route.params.config_tab !== "workflow"
    ) {
      changes.config_tab = "workflow";
    }
    const current = domain.route.params;
    const changed = Object.entries(changes).some(
      ([key, value]) => (current[key] ?? null) !== value,
    );
    if (!changed) {
      lastWrittenRoute.current = routeSignature(current);
      return;
    }
    const next: Record<string, string> = { ...current };
    for (const [key, value] of Object.entries(changes)) {
      if (value === null) delete next[key];
      else next[key] = value;
    }
    lastWrittenRoute.current = routeSignature(next);
    routeVersion.current++;
    if (
      Object.keys(changes).every(
        (key) =>
          key === "config_tab" || (current[key] ?? null) === changes[key],
      )
    ) {
      domain.route.replace(changes);
    } else {
      domain.route.push(changes);
    }
  }, [
    tab,
    projectId,
    featureId,
    taskFilter,
    executionTab,
    readingTarget,
    workFilter,
    featurePage,
    historyScope,
    discussionFocus,
    domain.route,
  ]);
  const domainRef = useRef(domain);
  domainRef.current = domain;
  const load = useCallback(
    async (afterCommand = false) => {
      // A command refresh must settle before another form captures its revision.
      // SSE refreshes during the mutation are covered by that final read.
      if (kernelStopped.current || (mutationInFlight.current && !afterCommand))
        return;
      workspaceLoads.current++;
      const generation = ++requestGeneration.current;
      workspaceRead.current?.abort();
      const controller = new AbortController();
      workspaceRead.current = controller;
      const { signal } = controller;
      try {
        const configurationPage =
          ["settings", "workflows", "actors", "components"].includes(tab) ||
          (tab === "discussion" && !workspaceFeatureId && !taskFilter);
        const needsEntities =
          tab === "overview" || tab === "execution" || !!workspaceFeatureId;
        const entityTypes = workspaceFeatureId
          ? [FEATURE_ENTITY_TYPE, TASK_ENTITY_TYPE]
          : [FEATURE_ENTITY_TYPE];
        const epoch = domainRef.current.epoch;
        const readEntities = async (
          id: string,
        ): Promise<{
          window?: Row;
          records?: Row[];
          cursor?: number;
        }> => {
          const window =
            tab === "overview"
              ? await readFeatureWindow(
                  rpc,
                  epoch,
                  id,
                  featurePage * 50,
                  workFilter,
                  featurePage &&
                    featureWindow.current?.scope ===
                      JSON.stringify([epoch, id, workFilter])
                    ? featureWindow.current.snapshot
                    : undefined,
                  signal,
                )
              : undefined;
          if (window) return { window, cursor: window.event_cursor };
          return readProjectEntityPages(rpc, epoch, id, entityTypes, {
            fresh: true,
            signal,
          });
        };
        const workspace = rpc(
          summaryPage
            ? "query.execution_workspace"
            : configurationPage
              ? "query.ui_bootstrap"
              : "query.workspace",
          summaryPage
            ? {
                project_id: projectId,
                feature_id: workspaceFeatureId || undefined,
                offset: featurePage * 50,
                task_offset: (detailPages.tasks || 0) * 50,
                project_offset: projectPage * 50,
                connected_only: true,
                limit: 50,
                work_filter: workFilter,
              }
            : {
                project_id: projectId || undefined,
                feature_id: workspaceFeatureId || undefined,
                offset: featurePage * 50,
                project_offset: projectPage * 50,
                connected_only: true,
                limit: 50,
                detail_pages: detailPages,
                work_filter: workFilter,
                task_id: taskFilter || undefined,
              },
          { signal },
        );
        const early =
          projectId && needsEntities && !configurationPage
            ? readEntities(projectId).then(
                (value) => ({ value, error: "" }),
                (failure) => ({ value: undefined, error: failure }),
              )
            : undefined;
        const d = await workspace;
        if (generation !== requestGeneration.current) return;
        const activeProjectId = d.active_project?.id || projectId;
        let entityReadError = "";
        let eventCursor = d.event_cursor;
        if (activeProjectId && !configurationPage && needsEntities) {
          try {
            const result =
              early && activeProjectId === projectId
                ? await early
                : { value: await readEntities(activeProjectId), error: "" };
            if (generation !== requestGeneration.current) return;
            if (!result.value) throw result.error;
            const { window, records, cursor } = result.value;
            eventCursor = Math.min(
              eventCursor,
              typeof cursor === "number" && Number.isSafeInteger(cursor)
                ? cursor
                : NaN,
            );
            if (window) {
              featureWindow.current = {
                scope: JSON.stringify([epoch, activeProjectId, workFilter]),
                snapshot: window.window_snapshot,
              };
              d.features = window.records.map(featureFromEntity);
              d.total_features = window.summary.matching;
              d.summary = {
                ...d.summary,
                features: window.summary.total,
                running: window.summary.running,
                waiting_confirmation: window.summary.waiting_confirmation,
                blocked: window.summary.blocked,
              };
            } else if (records) {
              const mappedFeatures = records
                .filter((r) => r.type_ref === FEATURE_ENTITY_TYPE)
                .map(featureFromEntity);
              const mappedTasks = records
                .filter((r) => r.type_ref === TASK_ENTITY_TYPE)
                .map(taskFromEntity);
              const visible = mappedFeatures
                .filter((item) => matchesActivity(item, workFilter))
                .sort(
                  (a, b) => (b.creation_order ?? 0) - (a.creation_order ?? 0),
                );
              d.features = visible.slice(
                featurePage * 50,
                (featurePage + 1) * 50,
              );
              d.total_features = visible.length;
              d.summary = {
                ...(d.summary || {}),
                features: mappedFeatures.length,
                running: mappedFeatures.filter((item) =>
                  matchesActivity(item, "running"),
                ).length,
                waiting_confirmation: mappedFeatures.filter((item) =>
                  matchesActivity(item, "waiting_confirmation"),
                ).length,
                blocked: mappedFeatures.filter((item) =>
                  matchesActivity(item, "blocked"),
                ).length,
              };
              if (workspaceFeatureId) {
                const selectedFeature = mappedFeatures.find(
                  (item) => item.id === workspaceFeatureId,
                );
                const featureTasks = mappedTasks.filter(
                  (task) => task.feature_id === workspaceFeatureId,
                );
                d.detail = {
                  ...(d.detail || {}),
                  feature: selectedFeature,
                  tasks: featureTasks,
                };
              }
            }
          } catch (failure) {
            if (generation !== requestGeneration.current) return;
            if (
              featurePage > 0 &&
              failure instanceof RpcError &&
              failure.code === "entity_cursor_stale"
            ) {
              featureWindow.current = undefined;
              setFeaturePage(0);
              return;
            }
            entityReadError = String(failure);
          }
        }
        if (generation !== requestGeneration.current) return;
        setConnection("已连接");
        workspaceEventCursor.current =
          !entityReadError &&
          projectId === activeProjectId &&
          Number.isSafeInteger(eventCursor)
            ? eventCursor
            : undefined;
        if (d.catalog_version) {
          configurationVersion.current = JSON.stringify(d.catalog_version);
          const params = initialCatalogQuery(tab, projectId || undefined);
          const key = JSON.stringify([d.catalog_version, params]);
          if (params && key !== initialCatalog.current) {
            initialCatalog.current = key;
            void rpc("query.configuration_index", params, {
              prefetch: true,
            }).catch(() => {});
          }
        }
        setData(d);
        setWorkspaceError(entityReadError);
      } catch (e) {
        if (
          generation === requestGeneration.current &&
          projectId &&
          e instanceof Error &&
          /^not_found · (?:项目不存在或尚未创建完成|GitHub 项目已移除)/.test(
            e.message,
          )
        ) {
          ++requestGeneration.current;
          ++projectGeneration.current;
          setProjectId("");
          setFeatureId("");
          setTaskFilter("");
          setData(undefined);
          setWorkspaceError("");
          setView(undefined);
          domainRef.current.route.replace({
            feature_id: null,
            task_id: null,
            session_id: null,
            turn_id: null,
            session_scope: null,
          });
          domainRef.current.project.select("");
          return;
        }
        if (!signal.aborted && generation === requestGeneration.current) {
          setWorkspaceError(String(e));
        }
      } finally {
        if (workspaceRead.current === controller) workspaceRead.current = null;
        workspaceLoads.current--;
        if (!workspaceLoads.current && workspaceRefreshQueued.current) {
          workspaceRefreshQueued.current = false;
          queueMicrotask(() => refreshWorkspace.current());
        }
      }
    },
    [
      projectId,
      workspaceFeatureId,
      featurePage,
      projectPage,
      detailPages,
      workFilter,
      taskFilter,
      tab,
      summaryPage,
      rpc,
    ],
  );
  refreshWorkspace.current = () => {
    // Coalesce events while a read is in flight. Starting another generation
    // here would discard every response when workflow events arrive faster.
    if (workspaceLoads.current) {
      workspaceRefreshQueued.current = true;
      return;
    }
    void load();
  };
  useEffect(() => {
    load();
  }, [load]);
  useEffect(() => {
    if (!workspaceError) return;
    const timer = window.setInterval(() => refreshWorkspace.current(), 2000);
    return () => window.clearInterval(timer);
  }, [workspaceError]);
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let branchFactsChanged = false;
    let directoryChanged = false;
    let refreshForChange = false;
    let readyCursor: number | undefined;
    let readyConfiguration = "";
    const stream = domainEvents(projectId);
    stream.onopen = () => {
      if (!kernelStopped.current) setConnection("已连接");
    };
    stream.onmessage = (message) => {
      try {
        const value: Row = JSON.parse(message.data);
        if (
          activePage.current.tab === "overview" &&
          ["stream.ready", "stream.reset", "domain.work.purged"].includes(
            value.kind,
          )
        )
          branchFactsChanged = true;
        observeConfigurationVersion(value.configuration_version, projectId);
        observeRuntimeEvent(projectId, value);
        let resourceShellChanged = false;
        let executionContentChanged = false;
        if (value.kind === "workflow.runtime") {
          const source = JSON.parse(value.detail);
          executionContentChanged =
            !runtimeView.current ||
            runtimeView.current.roots.size === 0 ||
            runtimeView.current.roots.has(
              source.root_instance_id || source.instance_id,
            ) ||
            (!!activePage.current.featureId &&
              source.owner_id === activePage.current.featureId);
        }
        let executionShellChanged =
          [
            "stream.ready",
            "stream.reset",
            "workflow.start",
            "domain.workflow.start",
            "domain.work.purged",
          ].includes(value.kind) ||
          /^(project|repository|workspace|settings)\./.test(value.kind || "");
        if (value.kind === "resource.changed") {
          const versions: Row[] = JSON.parse(value.detail);
          // The directory is what the project lists read; a change made by any
          // client is read again rather than served from the cache.
          // The directory is what the project lists read. A project added, removed or
          // reopened by any client invalidates them and is read again, not served
          // from the cache. A removal or reopening is recorded as the project's flag.
          const directory = versions.some(
            ({ resource }) =>
              resource?.kind === "project_directory" ||
              (resource?.kind === "setting" &&
                String(resource.id ?? "").startsWith("project.removed:")),
          );
          if (directory) {
            invalidateConfigurationQueries();
            directoryChanged = true;
          }
          if (activePage.current.tab === "overview")
            branchFactsChanged ||= versions.some(
              ({ resource }) =>
                ["repository_worktree"].includes(resource?.kind) ||
                (resource?.kind === "governance" &&
                  /^(domain-entity|workflow-delivery|platform-publish-stage):/.test(
                    resource.id,
                  )),
            );
          executionContentChanged ||= versions.some(
            ({ resource }) =>
              resource?.kind === "interaction" ||
              (resource?.kind === "context" &&
                (!runtimeView.current ||
                  runtimeView.current.contexts.has(resource.id))),
          );
          executionShellChanged ||= versions.some(
            ({ resource }) =>
              [
                "project",
                "repository_operation",
                "repository_worktree",
                "head",
                "source_definition",
                "source_head",
              ].includes(resource?.kind) ||
              (resource?.kind === "governance" &&
                String(resource.id ?? "").startsWith("domain-entity:")),
          );
          resourceShellChanged =
            directory ||
            versions.some(
              ({ resource }) =>
                resource?.kind === "runtime_installation" ||
                (resource?.kind === "setting" &&
                  [
                    "global_concurrency",
                    "default_project_concurrency",
                    "default_harness",
                  ].includes(resource.id)),
            );
          if (resourceShellChanged && !directory)
            invalidateConfigurationQueries();
          if (
            versions.some(
              ({ resource }) =>
                resource?.kind === "runtime_installation" ||
                (resource?.kind === "setting" &&
                  (resource.id.startsWith("credentials.") ||
                    resource.id === "default_harness")),
            )
          )
            invalidateModelCatalogs();
        }
        if (
          value.kind === "stream.reset" ||
          /^(project|repository|workspace|runtime|settings)\./.test(
            value.kind || "",
          )
        )
          invalidateConfigurationQueries();
        if (
          value.kind === "stream.reset" ||
          /^(runtime|credentials|codex\.auth|harness|model_provider|model_catalog)\./.test(
            value.kind || "",
          )
        )
          invalidateModelCatalogs();
        const page = activePage.current;
        if (document.visibilityState === "hidden") return;
        if (
          page.tab === "execution" &&
          !executionShellChanged &&
          (["manager", "overview"].includes(page.executionTab) ||
            !executionContentChanged)
        )
          return;
        if (
          ["settings", "workflows", "actors", "components"].includes(
            page.tab,
          ) ||
          (page.tab === "discussion" && !page.featureId && !page.taskFilter)
        ) {
          const version = value.configuration_version
            ? JSON.stringify(value.configuration_version)
            : "";
          const changed = version && version !== configurationVersion.current;
          if (
            !changed &&
            !resourceShellChanged &&
            !["stream.ready", "stream.reset"].includes(value.kind) &&
            !/^(project|repository|workspace|runtime|settings)\./.test(
              value.kind || "",
            )
          )
            return;
        }
        if (
          projectId &&
          value.kind === "stream.ready" &&
          Number.isSafeInteger(value.cursor)
        ) {
          readyCursor = value.cursor;
          readyConfiguration = value.configuration_version
            ? JSON.stringify(value.configuration_version)
            : "";
        } else {
          refreshForChange = true;
        }
      } catch {
        /* Older or interrupted event payloads still trigger a refresh. */
        refreshForChange = true;
      }
      if (!timer)
        timer = setTimeout(() => {
          timer = undefined;
          const cursor = workspaceEventCursor.current;
          const coversReady =
            readyCursor !== undefined &&
            cursor !== undefined &&
            cursor >= readyCursor &&
            (!configurationVersion.current ||
              readyConfiguration === configurationVersion.current);
          const refresh = refreshForChange || !coversReady;
          readyCursor = undefined;
          readyConfiguration = "";
          refreshForChange = false;
          if (branchFactsChanged) {
            branchFactsChanged = false;
            setBranchQueueRevision((revision) => revision + 1);
          }
          if (directoryChanged) {
            directoryChanged = false;
            setDirectoryRevision((revision) => revision + 1);
          }
          if (refresh) refreshWorkspace.current();
        }, 180);
    };
    stream.onerror = () => {
      if (!kernelStopped.current) setConnection("连接中断 · 自动重连");
    };
    const visible = () => {
      if (document.visibilityState === "hidden") return;
      if (activePage.current.tab === "overview")
        setBranchQueueRevision((revision) => revision + 1);
      refreshWorkspace.current();
    };
    document.addEventListener("visibilitychange", visible);
    return () => {
      stream.close();
      document.removeEventListener("visibilitychange", visible);
      if (timer) clearTimeout(timer);
    };
  }, [projectId, domainEvents, streamGeneration]);
  const selectedProjectMatches =
    !loadedData?.active_project?.id ||
    loadedData.active_project.id === projectId;
  const detail =
    tab === "execution" &&
    (!selectedProjectMatches ||
      !featureId ||
      data?.detail?.feature?.id !== featureId)
      ? undefined
      : data?.detail;
  const f = detail?.feature;
  const featureMayStart =
    isUnstartedFeature(f) &&
    !workflowRoots.some(
      (record: Row) =>
        record.type === "workflow_instance" &&
        record.data.owner_id === f.id &&
        record.data.parent_execution_id == null,
    );
  const projectWorkflowSelected =
    tab === "execution" &&
    !featureId &&
    selectedProjectMatches &&
    workflowRoots.some(
      (record: Row) =>
        record.type === "workflow_instance" &&
        record.data.owner_id === projectId &&
        record.data.parent_execution_id == null,
    );
  const workflowOwner = f?.id || (projectWorkflowSelected ? projectId : "");
  const projects: Row[] = (loadedData?.projects || []).filter(
    (p: Row) => p.workspace_definition?.repository,
  );
  const features: (FeatureQueueItem & {
    workflow?: { last?: { id?: string } };
  })[] = selectedProjectMatches ? loadedData?.features || [] : [];
  const queuedFeature = features.find((feature) => feature.id === featureId);
  const headerFeature = f?.id === featureId ? f : queuedFeature;
  const project = loadedData?.active_project?.workspace_definition?.repository
    ? loadedData.active_project
    : undefined;
  const repositoryReady = loadedData?.repository_ready === true;
  const overviewProject = projectId || project?.id || "";
  const featureDelegations = useFeatureDelegations(
    tab === "overview" ? overviewProject : "",
    rpc,
  );
  const pendingDelegations = featureDelegations.pending.filter(
    ({ value }) =>
      !features.some((feature) => feature.id === value.target_owner),
  );
  const showQueue =
    repositoryReady ||
    Boolean(
      overviewProject && (data?.total_features || pendingDelegations.length),
    );
  const openOverviewRoute = (feature?: string) => {
    activityRequest.current?.abort();
    setDetailPages({});
    domain.navigate({
      view: contribution,
      project: overviewProject,
      params: feature
        ? {
            tab: "execution",
            feature_id: feature,
            detail: defaultExecutionTab,
          }
        : { tab: "overview" },
    });
  };
  const openFeatureByActivity = async (filter: ActivityFilter) => {
    if (!overviewProject) return;
    activityRequest.current?.abort();
    const request = new AbortController();
    activityRequest.current = request;
    const { signal } = request;
    const source = routeVersion.current;
    const target = currentActionTarget();
    publishActionFeedback(target, "");
    try {
      const { records } = await readProjectEntityPages(
        rpc,
        domainRef.current.epoch,
        overviewProject,
        [FEATURE_ENTITY_TYPE],
        { signal, fresh: true },
      );
      if (signal.aborted || source !== routeVersion.current) return;
      const match = records
        .map(featureFromEntity)
        .find((item) => matchesActivity(item, filter));
      if (match) openOverviewRoute(match.id);
      else publishActionFeedback(target, "当前没有符合此状态的 Feature。");
    } catch (error) {
      if (!signal.aborted) publishActionFeedback(target, String(error), true);
    } finally {
      if (activityRequest.current === request) activityRequest.current = null;
    }
  };
  const resetProjectView = (id: string, nextTab = tab) => {
    activityRequest.current?.abort();
    ++requestGeneration.current;
    ++projectGeneration.current;
    setProjectId(id);
    setFocusedSession(undefined);
    setFeatureId("");
    setFeaturePage(0);
    setDetailPages({});
    setTaskFilter("");
    setView(undefined);
    setData(undefined);
    domain.navigate({
      view: contribution,
      project: id,
      params: { tab: nextTab },
    });
  };
  const openProject = (id: string, nextTab = tab) => {
    setDialog(undefined);
    resetProjectView(id, nextTab);
  };
  const pager = (key: string) => {
    const page = detailPages[key] || 0;
    const size = key === "runs" ? 250 : 50;
    return (
      detail &&
      (page > 0 || detail.totals?.[key] > size) && (
        <Pagination
          page={page}
          setPage={(next) =>
            setDetailPages((current) => ({
              ...current,
              [key]: next,
            }))
          }
          hasMore={(page + 1) * size < detail.totals[key]}
        />
      )
    );
  };
  const getRevision = (target?: string) => {
    if (!target) return undefined;
    return [
      f,
      project,
      ...projects,
      ...(detail?.tasks || []),
      ...(detail?.contexts || []),
    ].find((x) => x?.id === target)?.revision;
  };
  const show = (spec: DialogSpec) =>
    setDialog({
      ...spec,
      revision: spec.revision ?? getRevision(spec.target),
      commandId: crypto.randomUUID(),
      preconditions:
        spec.method === "settings.update"
          ? (data?.settings_versions || []).filter((version: ResourceVersion) =>
              spec.fields.some((field) => field.key === version.resource.id),
            )
          : spec.preconditions,
      feedbackTarget: spec.feedbackTarget ?? currentActionTarget(),
    });
  const command = async (
    method: string,
    target?: string,
    payload: Row = {},
    revision?: number,
    feedback = true,
  ) => {
    const feedbackTarget = currentActionTarget();
    if (feedback) publishActionFeedback(feedbackTarget, "");
    mutationInFlight.current = true;
    setBusy(true);
    setError("");
    try {
      if (
        method === "domain.entity.put" &&
        payload.predecessor &&
        !Number.isSafeInteger(payload.selectionCursor)
      ) {
        throw new Error("缺少前序 Feature 的读取版本，请重新加载后选择。");
      }
      const result =
        method === "domain.project.create"
          ? await registerProject(rpc, domain, payload)
          : method === "domain.entity.put"
            ? await rpc("domain.entity.put", {
                epoch: domain.epoch,
                project_id: payload.project_id || projectId,
                entity_id: target || payload.intakeId || crypto.randomUUID(),
                type_ref: FEATURE_ENTITY_TYPE,
                command_id: crypto.randomUUID(),
                expected_revision: revision ?? 0,
                ...(payload.predecessor
                  ? { expected_event_cursor: payload.selectionCursor }
                  : {}),
                ...(target ? { require_unstarted: true } : {}),
                ...(payload.workflow_inputs !== undefined
                  ? { workflow_inputs: payload.workflow_inputs }
                  : {}),
                data: {
                  ...payload.featureData,
                  title: payload.title,
                  ...(payload.initial_requirement
                    ? { initial_requirement: payload.initial_requirement }
                    : {}),
                },
                relations: payload.predecessor
                  ? { predecessor: [payload.predecessor] }
                  : {},
              })
            : method === "domain.entity.purge"
              ? await rpc(method, {
                  epoch: domain.epoch,
                  project_id: projectId,
                  entity_id: target,
                  expected_revision: revision,
                  command_id: crypto.randomUUID(),
                  type_ref: FEATURE_ENTITY_TYPE,
                  child_type_ref: TASK_ENTITY_TYPE,
                  child_relation: "feature",
                })
              : method === "domain.workflow.start"
                ? await rpc("domain.workflow.start", {
                    epoch: domain.epoch,
                    project_id: projectId,
                    entity_id: target,
                    expected_revision: revision ?? getRevision(target) ?? 1,
                    command_id: crypto.randomUUID(),
                    inputs: payload.inputs || {},
                    work_configuration_ref: payload.work_configuration_ref,
                    ...(payload.mode && { mode: payload.mode }),
                    ...(payload.rule_handoff
                      ? { rule_handoff: payload.rule_handoff }
                      : {}),
                  })
                : await rpc(method, {
                    project_id: projectId || undefined,
                    command_id: crypto.randomUUID(),
                    target: target || null,
                    expected_revision: revision ?? getRevision(target) ?? null,
                    payload,
                  });
      if (feedback) publishActionFeedback(feedbackTarget, "操作已保存");
      if (method === "domain.project.create") {
        setTab("settings");
        resetProjectView(result.id, "settings");
      } else {
        await load(true);
        if (method === "domain.workflow.start" || method === "workflow.start") {
          setWorkflowStartNonce((n) => n + 1);
          window.setTimeout(() => {
            refreshWorkspace.current();
          }, 600);
        }
      }
      return result;
    } catch (e) {
      if (feedback && !publishActionFeedback(feedbackTarget, String(e), true))
        setError(String(e));
      throw e;
    } finally {
      mutationInFlight.current = false;
      setBusy(false);
    }
  };
  const deleteFeature = async (feature: FeatureQueueItem) => {
    if (
      !window.confirm(
        `删除 Feature「${feature.title}」？关联任务、流程、产物和本地工作副本将一并清除。`,
      ) ||
      !window.confirm(
        `请再次确认永久删除 Feature「${feature.title}」。该操作无法撤销。`,
      )
    )
      return;
    try {
      await command("domain.entity.purge", feature.id, {}, feature.revision);
      setFeatureId((current) => (current === feature.id ? "" : current));
      setFeaturePage(0);
      setTaskFilter("");
      setDetailPages({});
    } catch {
      // command already renders the error beside the action.
    }
  };
  const createProject = () =>
    show({
      title: "打开 GitHub 项目",
      method: "domain.project.create",
      fields: [
        { key: "repository", label: "GitHub 仓库（owner/repo 或 URL）" },
        { key: "mainline", label: "主分支", value: "main" },
        { key: "title", label: "项目名称", optional: true },
        ...["auto_reflect", "auto_adopt"].map((key): Field => ({
          key,
          type: "select",
          value: "no",
          label:
            key === "auto_reflect"
              ? "匹配失败时自动反思"
              : "独立验收后自动采用个人方法",
          description:
            "仅设置新项目个人策略的默认值，重新打开现有项目时保留原设置。",
          options: [
            { value: "no", label: "关闭" },
            { value: "yes", label: "开启" },
          ],
        })),
      ],
    });
  const openFeatureForm = async (feature?: Row, intake?: string) => {
    const target = currentActionTarget();
    const generation = projectGeneration.current;
    const selection = routeVersion.current;
    try {
      if (!project) return;
      const imported = intake
        ? await platformFeature(
            intake,
            project.id,
            project.workspace_definition.repository,
          )
        : undefined;
      const [configurationResult, { records, cursor }] = await Promise.all([
        feature
          ? rpc("query.work_configuration", {
              project_id: project.id,
              owner_id: feature.id,
              view: "start",
            })
          : rpc("query.project_configuration", {
              project_id: project.id,
              view: "selection",
            }),
        readProjectEntityPages(
          rpc,
          domain.epoch,
          project.id,
          [FEATURE_ENTITY_TYPE],
          { fresh: true },
        ),
      ]);
      const configuration = configurationResult.configuration;
      const workflow = configuration?.data?.workflow_ref
        ? await rpc("query.workflow", {
            id: configuration.data.workflow_ref,
            project_id: project.id,
          })
        : undefined;
      // The entity and project configuration supply these ports at startup.
      const declaredInputs = Object.entries(
        workflow?.data?.inputs || {},
      ).filter(
        ([name, port]) => name !== "feature" && !(port as Row).provided_by,
      );
      const choices = records.map(featureFromEntity);
      if (
        generation !== projectGeneration.current ||
        selection !== routeVersion.current
      )
        return;
      const draft = feature
        ? choices.find((choice) => choice.id === feature.id)
        : undefined;
      if (feature && (!draft || !isUnstartedFeature(draft))) {
        throw new Error("此 Feature 已启动流程或已被移除。");
      }
      if (imported && records.some((record) => record.id === imported.id))
        throw new Error("此定义已导入，请在工作队列继续原 Feature。");
      const { title, initial_requirement, ...featureData } =
        draft?.data ||
        (imported
          ? {
              title: imported.title,
              initial_requirement: imported.initial_requirement,
            }
          : {});
      const requestV2 =
        workflow?.data?.inputs?.feature?.delivery_ref ===
        "software-development.delivery-feature-request:3";
      if (!requestV2 && featureData.request_revision)
        throw new Error(
          "请先为此工作选择支持 Feature Request v2 的 Standard。",
        );
      show({
        title: draft ? "编辑 Feature" : "创建 Feature",
        requestV2,
        method: "domain.entity.put",
        target: draft?.id,
        revision: draft?.revision,
        feedbackTarget: target,
        payload: {
          project_id: project.id,
          featureData,
          intakeId: imported?.id,
          selectionCursor: cursor,
          ...(declaredInputs.length || draft?.workflow_inputs
            ? { workflow_inputs: {} }
            : {}),
        },
        fields: [
          { key: "title", label: "Feature 名称", value: title },
          {
            key: "initial_requirement",
            label: "初始需求",
            type: "textarea",
            value: initial_requirement,
            optional: Boolean(draft && !initial_requirement),
            description:
              "用自然语言描述你想解决的问题和期望结果。Agent 会按 Spec 判断是否需要进一步澄清。",
          },
          ...(requestV2
            ? requestFields.map(([key, label]) => ({
                key,
                label,
                type: "textarea" as const,
                value: featureData[key],
                optional: true,
                advanced: true,
              }))
            : []),
          ...(declaredInputs.length || draft?.workflow_inputs
            ? [
                {
                  key: "workflow_inputs",
                  label: "流程输入（JSON）",
                  type: "json" as const,
                  value: pretty(draft?.workflow_inputs || {}),
                  optional: true,
                  advanced: true,
                  description: declaredInputs.length
                    ? `此流程声明的输入：${declaredInputs.map(([name, port]) => `${name}（${(port as Row).required === false ? "可选" : "必填"}，${(port as Row).delivery_ref}）`).join("；")}。各字段值须符合对应交付类型。`
                    : undefined,
                },
              ]
            : []),
          {
            key: "predecessor",
            label: "关联前序 Feature（可选）",
            optional: true,
            type: "select",
            value: draft?.relations.predecessor?.[0] || "",
            description:
              "用于记录同项目 Feature 的前后关联；新 Feature 的代码基线仍为项目主干。",
            options: [
              { value: "", label: "不关联前序 Feature" },
              ...choices
                .filter((f) => f.id !== draft?.id)
                .map((f) => ({
                  value: f.id,
                  label: `${f.title} · ${labels[f.status] || f.status} · ${short(f.id)}`,
                })),
            ],
          },
        ],
      });
    } catch (e) {
      publishActionFeedback(target, String(e), true);
    }
  };
  const nav = [
    ["overview", "工作总览", LayoutDashboard, "overview"],
    ["execution", "执行与交付", Workflow, "workflow"],
    ["discussion", "角色讨论", FileText, "discussion"],
    ["workflows", "流程与规范", Workflow, "workflow"],
    ["actors", "角色与代理", Library, "library"],
    ["components", "基础组件", Settings, "settings"],
    ["history", "历史记录", History, "history"],
    ["settings", "项目设置", Layers3, "settings"],
  ] as const;
  function selectTab(id: (typeof nav)[number][0]) {
    preloadPage(id);
    if (id === "execution") {
      const root = queuedFeature?.workflow?.last?.id;
      if (root && projectId) {
        const args = { id: root, project_id: projectId };
        void Promise.allSettled([
          rpc(
            "query.workflow_management_summary",
            { ...args, child_offset: 0 },
            { prefetch: true },
          ),
          rpc("query.workflow_progress", args, { prefetch: true }),
        ]);
      }
      setExecutionTab(defaultExecutionTab);
    }
    setTab(id);
  }
  // The package's selection is the core's project state; its create entry stays here.
  const projectSelector = (
    <ProjectSelector
      onSelect={openProject}
      create={
        <ActionButton aria-label="打开 GitHub 项目" onClick={createProject}>
          <Plus size={16} />
        </ActionButton>
      }
    />
  );
  const navigation = (
    <>
      {projectSelector}
      <nav aria-label="软件开发导航">
        {nav.map(([id, title, Icon]) => (
          <ActionButton
            key={id}
            className={tab === id ? "nav active" : "nav"}
            data-workbench-tab={id}
            aria-current={tab === id ? "page" : undefined}
            onClick={() => selectTab(id)}
            onMouseEnter={() => {
              preloadPage(id);
              if (
                [
                  "settings",
                  "workflows",
                  "actors",
                  "components",
                  "discussion",
                ].includes(id)
              )
                prefetchConfiguration(
                  rpc,
                  projectId || undefined,
                  id === "actors" ? "role" : undefined,
                );
            }}
            onFocus={() => {
              preloadPage(id);
              if (
                [
                  "settings",
                  "workflows",
                  "actors",
                  "components",
                  "discussion",
                ].includes(id)
              )
                prefetchConfiguration(
                  rpc,
                  projectId || undefined,
                  id === "actors" ? "role" : undefined,
                );
            }}
          >
            <Icon size={18} />
            {displayText(title)}
          </ActionButton>
        ))}
      </nav>
      <div className="sd-sidebar-bottom">
        <div className="sd-runtime-dot" />
        <div>
          <strong>
            {displayText(project ? "GitHub 项目" : "打开 GitHub 仓库")}
          </strong>
          <p>工程流程与角色讨论</p>
        </div>
      </div>
    </>
  );
  const overlay = (
    <>
      {dialog && (
        <CommandDialog
          key={dialog.method + (dialog.target || "")}
          spec={dialog}
          busy={busy}
          close={() => setDialog(undefined)}
          submit={async (payload) => {
            let result;
            if (dialog.method === "shutdown") {
              kernelStopped.current = true;
              ++requestGeneration.current;
              ++projectGeneration.current;
              await domain.shutdown();
              setView(undefined);
              setConnection("已断开");
              setData(undefined);
            } else if (dialog.method === "settings.update") {
              const changes = Object.fromEntries(
                dialog.fields
                  .filter(({ key, value }) => String(payload[key]) !== value)
                  .map(({ key }) => [key, payload[key]]),
              );
              if (!Object.keys(changes).length) {
                setDialog(undefined);
                return;
              }
              result = await rpc(dialog.method, {
                command_id: dialog.commandId,
                preconditions: dialog.preconditions?.filter(({ resource }) =>
                  Object.hasOwn(changes, resource.id),
                ),
                payload: changes,
              });
              await load();
            } else {
              result = await command(
                dialog.method,
                dialog.target,
                payload,
                dialog.revision,
                false,
              );
            }
            if (dialog.method === "domain.entity.put" && result?.id) {
              setFeatureId(result.id);
              setTab("overview");
            }
            if (dialog.method !== "shutdown")
              publishActionFeedback(
                dialog.feedbackTarget || null,
                "操作已保存",
              );
            setDialog(undefined);
          }}
        />
      )}
      {view && (
        <Reader
          title={displayText(view.title)}
          body={view.body}
          format={view.format}
          metadata={view.metadata}
          close={() => setView(undefined)}
        />
      )}
    </>
  );
  return (
    <DomainLayout
      navigation={navigation}
      sidebar={{
        groups: [
          {
            label: "软件开发导航",
            items: nav.map(([id, label, , icon]) => ({
              id,
              label,
              icon,
              current: tab === id,
            })),
          },
        ],
        onSelect: (id) => {
          const item = nav.find(([tab]) => tab === id);
          if (item) selectTab(item[0]);
        },
        project: {
          onSelect: openProject,
          create: { label: "打开 GitHub 项目", onClick: createProject },
        },
      }}
      overlay={overlay}
    >
      <>
        <header>
          <div className="sd-breadcrumb">
            <FolderOpen size={15} />
            <span>{displayText(project?.title || "工作空间")}</span>
            <ChevronRight size={14} />
            <span className="sd-breadcrumb-title">
              {displayText(headerFeature?.title || "总览")}
            </span>
            {projectId && featureId && (
              <FeatureCacheProgress
                key={`${projectId}:${featureId}`}
                projectId={projectId}
                featureId={featureId}
                request={rpc}
                visible={Boolean(headerFeature)}
              />
            )}
          </div>
          <div className="sd-header-right">
            <span
              className={`sd-connection ${connection === "已连接" ? "sd-online" : ""}`}
            >
              <CircleDot size={12} />
              {displayText(connection)}
            </span>
            <span className="sd-repository-status">
              {displayText(
                project
                  ? repositoryReady
                    ? "GitHub 已接入"
                    : "仓库接入中"
                  : "尚未打开仓库",
              )}
            </span>
          </div>
        </header>
        <ConfigurationMain
          scope={configurationScope}
          className={
            tab === "execution"
              ? "sd-execution-page"
              : tab === "settings"
                ? "sd-settings-page"
                : undefined
          }
        >
          {error && (
            <div className="error" role="alert">
              <AlertTriangle size={16} />
              <span>{displayText(error)}</span>
              <ActionButton aria-label="关闭错误" onClick={() => setError("")}>
                <X size={16} />
              </ActionButton>
            </div>
          )}
          {workspaceError && (
            <div className="error" role="alert">
              <AlertTriangle size={16} />
              <span>{displayText(`读取项目数据失败 · ${workspaceError}`)}</span>
              <ActionButton
                type="button"
                onClick={() => refreshWorkspace.current()}
              >
                重试读取
              </ActionButton>
            </div>
          )}
          {data && !domain.isolated && (
            <RuntimePreparationStatus request={rpc} />
          )}
          {!project && data && (
            <div className="notice">
              打开 GitHub 仓库开始工作。
              <ActionButton onClick={createProject}>
                打开 GitHub 项目
              </ActionButton>
            </div>
          )}
          {project && !repositoryReady && tab !== "settings" && (
            <RepositorySettings
              key={`repository-status:${project.id}`}
              project={project}
              ready={repositoryReady}
              request={rpc}
              refresh={load}
              onOpenConnection={() => setTab("settings")}
            />
          )}
          {project &&
            repositoryReady &&
            data?.configuration_ready === false &&
            tab !== "settings" && (
              <div className="notice">
                项目待配置：已提供默认 Workflow、Role Agent
                和规范，可在项目设置中采用或调整。
                <ActionButton onClick={() => setTab("settings")}>
                  配置项目
                </ActionButton>
              </div>
            )}
          <div className="page-heading">
            <div>
              <span className="sd-eyebrow">ENGINEERING WORKSPACE</span>
              <h1>{displayText(nav.find((n) => n[0] === tab)?.[1])}</h1>
              <p>
                {displayText(
                  tab === "overview"
                    ? "从需求到交付，每一次决定都有依据。"
                    : tab === "execution"
                      ? "运行、验证与评审，由领域规则驱动。"
                      : tab === "documents"
                        ? "可编辑的上下文，不可变的交付版本。"
                        : tab === "workflows"
                          ? "定义角色交互、开发步骤、门禁和推进策略。"
                          : tab === "definitions"
                            ? "锁定规范与身份，为每次执行建立确定起点。"
                            : tab === "history"
                              ? "持久记录命令、执行边界与关键决定。"
                              : tab === "settings"
                                ? "管理项目、团队配置、仓库连接与运行能力。"
                                : "内核数据与执行能力。",
                )}
              </p>
            </div>
            <div className="actions">
              {tab === "overview" && (
                <>
                  <ActionButton onClick={createProject}>
                    <Plus size={16} /> 打开 GitHub 项目
                  </ActionButton>
                  <ActionButton
                    className="primary"
                    disabled={
                      !repositoryReady || !data?.configuration_ready || busy
                    }
                    onClick={() => openFeatureForm()}
                  >
                    <Plus size={16} /> 新 Feature
                  </ActionButton>
                </>
              )}
            </div>
          </div>

          {tab === "overview" && project && repositoryReady && (
            <PlatformIntake
              key={project.id}
              project={project.id}
              repository={project.workspace_definition.repository}
              disabled={!data?.configuration_ready || busy}
              open={(raw) => void openFeatureForm(undefined, raw)}
            />
          )}
          {!data && !workspaceError && (
            <section className="panel">
              <Empty>
                {displayText(
                  connection === "已断开"
                    ? "内核已退出，请连接其他内核或重新启动后连接。"
                    : connection === "已连接"
                      ? "正在读取项目数据…"
                      : "正在连接内核…",
                )}
              </Empty>
              <KernelConnection />
            </section>
          )}
          {data && showQueue && tab === "overview" && (
            <div className="sd-overview-grid">
              <section
                className="panel sd-feature-queue-panel"
                aria-labelledby="feature-queue-title"
              >
                <div className="panel-heading">
                  <h2 id="feature-queue-title">
                    Feature 工作队列{" "}
                    <span>
                      {(data.total_features ?? 0) + pendingDelegations.length}
                    </span>
                  </h2>
                  {repositoryReady && queuedFeature && (
                    <div className="actions">
                      <ActionButton
                        className="sd-danger"
                        disabled={busy || queuedFeature.revision === undefined}
                        onClick={() => void deleteFeature(queuedFeature)}
                      >
                        删除
                      </ActionButton>
                      {isUnstartedFeature(queuedFeature) && (
                        <ActionButton
                          disabled={
                            busy || queuedFeature.revision === undefined
                          }
                          onClick={() => openFeatureForm(queuedFeature)}
                        >
                          编辑
                        </ActionButton>
                      )}
                      <button
                        type="button"
                        className="primary"
                        onClick={() => openOverviewRoute(featureId)}
                      >
                        进入执行工作台{" "}
                        <ArrowRight size={15} aria-hidden="true" />
                      </button>
                    </div>
                  )}
                </div>
                {featureDelegations.error && (
                  <div className="actions">
                    <p role="alert">{featureDelegations.error}</p>
                    <ActionButton onClick={featureDelegations.reload}>
                      重新读取委托
                    </ActionButton>
                  </div>
                )}

                {features.length === 0 && pendingDelegations.length === 0 ? (
                  <Empty>创建第一个 Feature，开始规划与交付。</Empty>
                ) : (
                  <FeatureBranchQueue
                    key={overviewProject}
                    epoch={domain.epoch}
                    projectId={overviewProject}
                    repository={project?.workspace_definition.repository || ""}
                    mainline={project?.workspace_definition.mainline || ""}
                    features={features}
                    selectedId={featureId}
                    onSelect={(id) => {
                      activityRequest.current?.abort();
                      setFeatureId(id);
                      setTaskFilter("");
                      setDetailPages({});
                    }}
                    request={rpc}
                    revision={branchQueueRevision}
                    delegations={featureDelegations.inbox}
                    pendingDelegations={
                      featurePage === 0 ? pendingDelegations : []
                    }
                    onDelegationChanged={() => {
                      featureDelegations.reload();
                      void load(true);
                    }}
                    onOpenSource={(project, root) =>
                      domain.navigate({
                        view: "operations",
                        project,
                        params: { root },
                      })
                    }
                  />
                )}
                <Pagination
                  page={featurePage}
                  setPage={setFeaturePage}
                  hasMore={(featurePage + 1) * 50 < data.total_features}
                />
              </section>
              <aside className="sd-metrics" aria-label="项目统计">
                <Metric
                  title="项目 Features"
                  value={data.summary?.features ?? data.total_features ?? 0}
                  icon={<Layers3 />}
                  onClick={() => openOverviewRoute()}
                />
                <Metric
                  title="运行中"
                  value={data.summary?.running || 0}
                  icon={<Activity />}
                  onClick={() => void openFeatureByActivity("running")}
                />
                <Metric
                  title="等待人确认"
                  value={data.summary?.waiting_confirmation || 0}
                  icon={<Pause />}
                  onClick={() =>
                    void openFeatureByActivity("waiting_confirmation")
                  }
                />
                <Metric
                  title="需要处理"
                  value={data.summary?.blocked || 0}
                  icon={<AlertTriangle />}
                  onClick={() => void openFeatureByActivity("blocked")}
                />
              </aside>
            </div>
          )}
          {loadedData && tab === "execution" && (
            <WorkflowPicker
              label="当前 Feature"
              placeholder="请选择 Feature"
              value={featureId}
              current={f}
              items={features}
              onSelect={(id) => {
                setFeatureId(id);
                setReadingTarget({});
                setTaskFilter("");
                setDetailPages({});
              }}
            >
              {f && (
                <>
                  <Badge value={f.status} />
                  <span className="muted">
                    输入 v{displayText(f.input_version)} · revision{" "}
                    {displayText(f.revision)}
                  </span>
                </>
              )}
            </WorkflowPicker>
          )}
          {data && tab === "discussion" && (
            <RoleConversation
              streamGeneration={domain.streamGeneration}
              key={`${project?.id || "global"}:${discussionFocus?.id || ""}:${discussionFocus?.turn_id || ""}`}
              initialOwner={discussionFocus?.owner_id || featureId || undefined}
              initialSession={discussionFocus?.id}
              initialTurn={discussionFocus?.turn_id || undefined}
              project={project}
              relatedOwners={[
                ...(f ? [{ record: f, label: "Feature" }] : []),
                ...(detail?.tasks || []).map((record: Row) => ({
                  record,
                  label: "Task",
                })),
              ]}
              workItemLabel="Feature"
              roleAliases={discussionRoleAliases}
              preferredAgentId="software-development.agent-team-manager-pi-glm-5-3-flash"
              showWorkflowReferences
              workflowHref={(session) =>
                session.feature_id
                  ? `/?${new URLSearchParams({
                      tab: "execution",
                      detail: "overview",
                      project_id: session.project_id,
                      feature_id: session.feature_id,
                      ...(session.task_id ? { task_id: session.task_id } : {}),
                    })}`
                  : undefined
              }
              configurations={data.configurations || []}
              onLocateExperience={(entry) => {
                const global =
                  entry.project_id === "00000000-0000-4000-8000-000000000000";
                const sourceProject = global ? projectId : entry.project_id;
                const ownerId = entry.work_owner?.id;
                const sourceFeature =
                  (entry.work_owner_type === FEATURE_ENTITY_TYPE
                    ? ownerId
                    : entry.work_name_owner?.type_ref === FEATURE_ENTITY_TYPE
                      ? entry.work_name_owner.id
                      : undefined) ||
                  entry.source_feature_id ||
                  entry.feature_id;
                const sourceTask =
                  (entry.work_owner_type === TASK_ENTITY_TYPE
                    ? ownerId
                    : undefined) ||
                  entry.source_task_id ||
                  entry.task_id;
                if (sourceProject !== projectId) {
                  domain.navigate({
                    view: contribution,
                    project: sourceProject,
                    params: {
                      tab: "discussion",
                      session_id: entry.session_id,
                      ...(entry.turn_id ? { turn_id: entry.turn_id } : {}),
                      ...(global
                        ? { session_scope: "global" }
                        : {
                            ...(sourceFeature
                              ? { feature_id: sourceFeature }
                              : {}),
                            ...(sourceTask ? { task_id: sourceTask } : {}),
                          }),
                    },
                  });
                  return;
                }
                if (!global) {
                  setFeatureId(sourceFeature || "");
                  setTaskFilter(sourceTask || "");
                }
                setFocusedSession({
                  id: entry.session_id,
                  owner_id: global
                    ? "global"
                    : sourceTask || sourceFeature || sourceProject,
                  project_id: sourceProject,
                  turn_id: entry.turn_id,
                });
                setReadingTarget({});
                setTab("discussion");
              }}
              onDiscussionDeleted={(session, turn) => {
                if (discussionFocus?.id !== session) return;
                if (!turn) {
                  setFocusedSession(undefined);
                  setReadingTarget({});
                } else if (discussionFocus.turn_id === turn) {
                  setFocusedSession({ ...discussionFocus, turn_id: undefined });
                  setReadingTarget({});
                }
              }}
              request={discussionRequest}
              refresh={load}
            />
          )}
          {tab === "execution" && projectId && (
            <section
              className={
                executionTab === "manager" ? "manager-feature-view" : "panel"
              }
            >
              {f && <h2>{displayText(f.title)}</h2>}
              <WorkflowTabs
                tabs={executionTabs}
                value={executionTab}
                onSelect={(key) => {
                  setReadingTarget({});
                  setExecutionTab(key);
                }}
              />
              {(!featureId ||
                (!f && ["manager", "overview"].includes(executionTab))) && (
                <p className="muted" role="status">
                  {featureId ? "正在读取 Feature…" : "请选择 Feature"}
                </p>
              )}
              {f &&
                (executionTab === "documents" ||
                  executionTab === "manager") && (
                  <FeatureRequest data={f.data} />
                )}
              {featureMayStart && executionTab === "manager" && (
                <PlanningProgress
                  key={`${projectId}:${f.id}:${workflowStartNonce}`}
                  request={rpc}
                  projectId={projectId}
                  ownerId={f.id}
                  onAdmitted={() => void load(true)}
                >
                  <FeatureStart
                    key={`${f.revision}:${configurationReadVersion}`}
                    request={rpc}
                    project={projectId}
                    owner={f.id}
                    disabled={busy || !repositoryReady}
                    start={(payload) =>
                      command(
                        "domain.workflow.start",
                        f.id,
                        payload,
                        f.revision,
                      )
                    }
                  />
                  <WorkStandard
                    request={rpc}
                    projectId={projectId}
                    owner={f}
                    refresh={load}
                  />
                </PlanningProgress>
              )}
              {featureId && executionTab === "documents" && (
                <>
                  <WorkflowMaterials
                    key={`${projectId}:${featureId}`}
                    projectId={projectId}
                    ownerId={featureId}
                    request={rpc}
                    target={activeReadingTarget}
                    documents={detail?.documents}
                  />
                  {f && (
                    <>
                      <h3>材料修订</h3>
                      <ActionButton
                        onClick={() =>
                          show({
                            title: "保存材料修订",
                            method: "document.revise",
                            target: f.id,
                            fields: [
                              {
                                key: "kind",
                                label: "交付类型",
                                type: "select",
                                options: (data?.delivery_types || []).map(
                                  (r: Row) => ({
                                    value: r.id,
                                    label: r.name,
                                  }),
                                ),
                              },
                              { key: "title", label: "标题" },
                              { key: "body", label: "内容", type: "markdown" },
                            ],
                          })
                        }
                      >
                        新建材料
                      </ActionButton>
                      {displayText(pager("documents"))}
                    </>
                  )}
                </>
              )}
              {featureId && executionTab === "records" && (
                <WorkflowExecutionRecords
                  key={`${projectId}:${featureId}:${workflowStartNonce}`}
                  projectId={projectId}
                  ownerId={featureId}
                  request={rpc}
                  target={activeReadingTarget}
                  contexts={detail?.contexts}
                  onEditContext={(context) =>
                    show({
                      title: "更新上下文",
                      method: "context.update",
                      target: context.id,
                      revision: context.revision,
                      fields: [
                        {
                          key: "content",
                          label: "内容",
                          type: "markdown",
                          value: context.content,
                        },
                      ],
                    })
                  }
                />
              )}
            </section>
          )}
          {tab === "execution" &&
            ["manager", "overview"].includes(executionTab) &&
            workflowOwner && (
              <WorkflowScope
                key={`${projectId}:${workflowOwner}:${f?.workflow?.last?.id || ""}:${workflowStartNonce}`}
                projectId={projectId}
                ownerId={workflowOwner}
                request={rpc}
                refresh={load}
                records={workflowRoots}
                tasks={detail?.tasks || []}
                view={executionTab}
                target={activeReadingTarget}
                onDiscussion={(id, owner, turnId) => {
                  setFocusedSession({
                    id,
                    owner_id: owner,
                    turn_id: turnId,
                    project_id: projectId,
                  });
                  setTab("discussion");
                }}
              />
            )}
          {data &&
            ["actors", "definitions", "workflows", "components"].includes(
              tab,
            ) && (
              <DomainCatalogPage
                key={`${tab}:${projectId}:${catalogGeneration}:${configurationSession}:${linkedConfiguration}`}
                tab={tab === "definitions" ? "actors" : tab}
                request={configurationRequest}
                project={project}
                installations={data.runtime_installations || []}
                refresh={load}
              />
            )}
          {tab === "settings" && (data?.total_projects || 0) > 50 && (
            <Pagination
              page={projectPage}
              setPage={(page) => {
                setProjectPage(page);
              }}
              hasMore={(projectPage + 1) * 50 < (data?.total_projects || 0)}
            />
          )}
          {data && tab === "settings" && (
            <ProjectSettings
              key={`settings:${projectId || "global"}:${catalogGeneration}:${configurationSession}`}
              directoryRevision={directoryRevision}
              epoch={domain.epoch}
              bootstrap={data}
              request={configurationRequest}
              project={project}
              refresh={load}
              register={(payload) => registerProject(rpc, domain, payload)}
              onOpen={async (id) => {
                setTab("settings");
                openProject(id, "settings");
              }}
            />
          )}
          {projectId && tab === "settings" && (
            <WorkflowDelegations
              key={projectId}
              projectId={projectId}
              managementOnly={FEATURE_ENTITY_TYPE}
            />
          )}
          {data && tab === "history" && !domain.isolated && (
            <label>
              历史范围
              <ActionSelect
                value={historyScope}
                onChange={(e) => {
                  setHistoryScope(
                    e.target.value === "global" ? "global" : "project",
                  );
                }}
              >
                <option value="project">当前项目</option>
                <option value="global">Global</option>
              </ActionSelect>
            </label>
          )}
          {data && tab === "history" && domain.isolated && (
            <ActionButton onClick={() => domain.navigate({ view: "history" })}>
              查看全局历史
            </ActionButton>
          )}
          {data && tab === "history" && (
            <CallHistory
              key={`${projectId}:${visibleHistoryScope}`}
              request={rpc}
              historyScope={visibleHistoryScope}
              project={
                visibleHistoryScope === "project" && projectId
                  ? { id: projectId }
                  : undefined
              }
            />
          )}
          {data && tab === "settings" && domain.isolated && (
            <section className="panel">
              <div className="panel-heading">
                <h2>领域设置</h2>
                <ActionButton
                  onClick={() => domain.navigate({ view: "settings" })}
                >
                  打开内核设置
                </ActionButton>
              </div>
              <DomainStorageSection />
            </section>
          )}
          {data && tab === "settings" && !domain.isolated && (
            <>
              <section className="panel">
                <div className="panel-heading">
                  <h2>数据与运行</h2>
                  <span className="muted">按需准备运行环境</span>
                </div>
                <KernelConnection />
                <div className="setting-row">
                  <div>
                    <h3>内核 data 目录</h3>
                    <code>{displayText(data.data_root)}</code>
                    <p className="muted">
                      全局配置与各项目分别保存；打开项目即可切换。更改 data
                      路径需退出后以 --data 新路径重启。
                    </p>
                  </div>
                  <ActionButton
                    onClick={() =>
                      setView({
                        title: "打开其他数据集",
                        body: "1. 退出当前内核。\n2. 使用 devdesk-host --data /path/to/dataset 启动，或不传 --data 后在初始设置中选择路径。\n\n不自动搬迁原数据。",
                      })
                    }
                  >
                    更改路径说明
                  </ActionButton>
                </div>
                <div className="setting-row">
                  <div>
                    <h3>全局配置数据库</h3>
                    <code>{displayText(data.global_database)}</code>
                    <p className="muted">并发配置、共享定义与项目索引。</p>
                  </div>
                </div>
                {data.project_database && (
                  <div className="setting-row">
                    <div>
                      <h3>当前项目数据库</h3>
                      <code>{displayText(data.project_database)}</code>
                      <p className="muted">
                        工程状态、执行历史和产物归属仅限当前项目。
                      </p>
                    </div>
                  </div>
                )}
                {project && (
                  <div className="setting-row">
                    <div>
                      <h3>repository 位置</h3>
                      <code>
                        {displayText(
                          project.workspace_definition.path || "未设置",
                        )}
                      </code>
                    </div>
                  </div>
                )}
                <DomainStorageSection />
              </section>
              <GitHubConnection request={rpc} />
              <RuntimeSettings
                provider={data.default_harness || "codex"}
                installations={data.runtime_installations || []}
                settingsVersions={data.settings_versions || []}
                request={rpc}
                refresh={load}
              />
              <section className="panel" aria-label="模板与额度设置">
                <TemplateSettings request={rpc} refresh={load} />
                <div className="setting-row">
                  <div>
                    <h3>并发额度设置</h3>
                    <p>
                      全局 {displayText(data.global_concurrency)} 个 Run ·
                      单项目默认 {displayText(data.default_project_concurrency)}{" "}
                      个 Run
                    </p>
                  </div>
                  <ActionButton
                    onClick={() =>
                      show({
                        title: "并发额度设置",
                        method: "settings.update",
                        fields: [
                          {
                            key: "global_concurrency",
                            label: "全局并发额度",
                            type: "number",
                            value: String(data.global_concurrency),
                            min: 1,
                            max: 32,
                          },
                          {
                            key: "default_project_concurrency",
                            label: "单项目默认并发额度",
                            type: "number",
                            value: String(data.default_project_concurrency),
                            description: "用于新建项目。",
                            min: 1,
                            max: 32,
                          },
                        ],
                      })
                    }
                  >
                    调整
                  </ActionButton>
                </div>
              </section>
              <div className="setting-row">
                <div>
                  <h3>退出内核</h3>
                  <p className="muted">
                    未确认的运行在下次启动后标记中断，可显式重试。
                  </p>
                </div>
                <ActionButton
                  className="sd-danger"
                  onClick={() =>
                    show({
                      title: "退出当前内核",
                      method: "shutdown",
                      fields: [],
                    })
                  }
                >
                  退出
                </ActionButton>
              </div>
              <div className="notice">
                Web UI 连接当前 Rust Host。真实工程需配置 Harness、Docker 和
                GitHub；平台验收记录见文档。
              </div>
            </>
          )}
        </ConfigurationMain>
      </>
    </DomainLayout>
  );
}
function Metric({
  title,
  value,
  icon,
  onClick,
}: {
  title: string;
  value: number;
  icon: React.ReactNode;
  onClick: () => void;
}) {
  return (
    <div className="sd-metric-card">
      <ActionButton className="sd-metric" type="button" onClick={onClick}>
        <span className="sd-metric-icon" aria-hidden="true">
          {icon}
        </span>
        <span className="sd-metric-label">{title}</span>
        <strong>{value.toString().padStart(2, "0")}</strong>
      </ActionButton>
    </div>
  );
}
function Pagination({
  page,
  setPage,
  hasMore,
}: {
  page: number;
  setPage: (p: number) => void;
  hasMore: boolean;
}) {
  return (
    <div className="pagination">
      <ActionButton disabled={page === 0} onClick={() => setPage(page - 1)}>
        上一页
      </ActionButton>
      <span>第 {page + 1} 页</span>
      <ActionButton disabled={!hasMore} onClick={() => setPage(page + 1)}>
        下一页
      </ActionButton>
    </div>
  );
}
function CommandDialog({
  spec,
  busy,
  close,
  submit,
}: {
  spec: DialogSpec;
  busy: boolean;
  close: () => void;
  submit: (p: Row) => Promise<void>;
}) {
  const {
    error: localError,
    setError: setLocalError,
    beginFeedback,
    endFeedback,
  } = useActionFeedback();
  const formRef = useRef<HTMLFormElement>(null);
  const [materials, setMaterials] = useState<MaterialRef[]>(
    () => spec.payload?.featureData?.materials ?? [],
  );
  const [uploading, setUploading] = useState(false);
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries(
      spec.fields.map((f) => [f.key, f.value ?? f.options?.[0]?.value ?? ""]),
    ),
  );
  useModalFocus(formRef, () => {
    if (!busy) close();
  });
  const send = async (e: FormEvent) => {
    e.preventDefault();
    beginFeedback();
    setLocalError("");
    try {
      if (uploading) throw new Error("请等待材料上传完成。");
      const payload: Row = { ...spec.payload };
      if (spec.requestV2)
        payload.featureData = updateRequest(
          payload.featureData,
          values,
          materials,
        );
      for (const field of spec.fields) {
        if (spec.requestV2 && requestFields.some(([key]) => key === field.key))
          continue;
        const value = values[field.key];
        if (field.optional && !value.trim()) continue;
        if (field.type === "markdown" && !field.optional && !value.trim())
          throw new Error(`请填写${field.label}`);
        if (field.type === "json") payload[field.key] = JSON.parse(value);
        else if (field.type === "number") payload[field.key] = Number(value);
        else if (value || !field.optional) payload[field.key] = value;
      }
      if (spec.requestV2) {
        const data = {
          ...payload.featureData,
          title: payload.title,
          initial_requirement: payload.initial_requirement,
        };
        if (new TextEncoder().encode(JSON.stringify(data)).length > 16 * 1024)
          throw new Error(
            "需求摘要和材料引用超过 16 KiB。请将长说明另存为附件并缩短摘要。",
          );
      }
      await submit(payload);
    } catch (error) {
      setLocalError(String(error));
    } finally {
      endFeedback();
    }
  };
  useEffect(() => {
    const escape = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) close();
    };
    window.addEventListener("keydown", escape);
    return () => window.removeEventListener("keydown", escape);
  }, [close, busy]);
  const renderField = (f: Field, i: number) =>
    f.type === "markdown" ? (
      <MarkdownField
        key={f.key}
        label={f.label}
        value={values[f.key]}
        required={!f.optional}
        onChange={(value) => setValues({ ...values, [f.key]: value })}
      />
    ) : (
      <label key={f.key}>
        {displayText(f.label)}
        {f.type === "textarea" || f.type === "json" ? (
          <textarea
            aria-label={displayText(f.label)}
            autoFocus={i === 0 && !f.advanced}
            required={!f.optional}
            value={values[f.key]}
            onChange={(e) => setValues({ ...values, [f.key]: e.target.value })}
          />
        ) : f.type === "select" ? (
          <ActionSelect
            aria-label={displayText(f.label)}
            value={values[f.key]}
            onChange={(e) => setValues({ ...values, [f.key]: e.target.value })}
          >
            {f.options?.map((o) => (
              <option value={o.value} key={o.value}>
                {displayText(o.label)}
              </option>
            ))}
          </ActionSelect>
        ) : (
          <input
            aria-label={displayText(f.label)}
            autoFocus={i === 0 && !f.advanced}
            required={!f.optional}
            type={f.type === "number" ? "number" : "text"}
            min={f.min}
            max={f.max}
            value={values[f.key]}
            onChange={(e) => setValues({ ...values, [f.key]: e.target.value })}
          />
        )}
        {f.description && (
          <span className="muted">{displayText(f.description)}</span>
        )}
      </label>
    );
  return (
    <div className="sd-modal-backdrop">
      <ActionForm
        className="sd-modal"
        ref={formRef}
        role="dialog"
        aria-modal="true"
        aria-label={displayText(spec.title)}
        onSubmit={send}
      >
        <div className="sd-modal-heading">
          <h2>{displayText(spec.title)}</h2>
          <ActionButton
            type="button"
            aria-label="关闭"
            disabled={busy}
            onClick={close}
          >
            <X size={18} />
          </ActionButton>
        </div>
        {localError && (
          <div className="error" role="alert">
            {displayText(localError)}
          </div>
        )}
        {spec.fields.length === 0 && (
          <p className="muted">确认执行此领域操作。结果将保存到工程历史。</p>
        )}
        {spec.fields.filter((f) => !f.advanced).map(renderField)}
        {spec.requestV2 && (
          <MaterialPicker
            projectId={String(spec.payload?.project_id || "")}
            purpose="feature-request"
            value={materials}
            onChange={setMaterials}
            onBusyChange={setUploading}
            disabled={busy}
            label="需求文档、样例或图片"
          />
        )}
        {spec.fields.some((f) => f.advanced) && (
          <details>
            <summary>高级选项</summary>
            {spec.fields.filter((f) => f.advanced).map(renderField)}
          </details>
        )}
        <div className="sd-modal-actions">
          <ActionButton type="button" disabled={busy} onClick={close}>
            取消
          </ActionButton>
          <ActionButton className="primary" disabled={busy || uploading}>
            {displayText(uploading ? "上传材料中…" : busy ? "保存中…" : "确认")}
          </ActionButton>
        </div>
      </ActionForm>
    </div>
  );
}
function useModalFocus(
  ref: React.RefObject<HTMLElement | null>,
  close: () => void,
) {
  const closeRef = useRef(close);
  closeRef.current = close;
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const container = ref.current;
    if (!container) return;
    const elements = () =>
      Array.from(
        container.querySelectorAll<HTMLElement>(
          'button:not(:disabled),input,textarea,select,[tabindex="0"]',
        ),
      );
    elements()[0]?.focus();
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        closeRef.current();
      }
      if (event.key === "Tab") {
        const list = elements();
        const first = list[0],
          last = list[list.length - 1];
        if (event.shiftKey && document.activeElement === first) {
          event.preventDefault();
          last?.focus();
        } else if (!event.shiftKey && document.activeElement === last) {
          event.preventDefault();
          first?.focus();
        }
      }
    };
    container.addEventListener("keydown", key);
    return () => {
      container.removeEventListener("keydown", key);
      previous?.focus();
    };
  }, [ref]);
}
function Reader({
  title,
  body,
  format,
  metadata,
  close,
}: {
  title: string;
  body: string;
  format?: "markdown";
  metadata?: Row;
  close: () => void;
}) {
  const ref = useRef<HTMLElement>(null);
  useModalFocus(ref, close);
  return (
    <div className="sd-modal-backdrop" onClick={close}>
      <section
        className="sd-modal sd-reader"
        ref={ref}
        role="dialog"
        aria-modal="true"
        aria-label={displayText(title)}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="sd-modal-heading">
          <h2>{displayText(title)}</h2>
          <ActionButton aria-label="关闭" onClick={close}>
            <X size={18} />
          </ActionButton>
        </div>
        {format === "markdown" ? (
          <MarkdownPreview text={body} />
        ) : (
          <pre>{displayText(body)}</pre>
        )}
        {metadata && (
          <details>
            <summary>文档信息</summary>
            <pre>{displayText(pretty(metadata))}</pre>
          </details>
        )}
      </section>
    </div>
  );
}
export function AppRoot({
  domain,
  initialTab,
}: {
  domain: DomainContext;
  initialTab?: string;
}) {
  return "read" in domain.route.params ? (
    <RawJsonReader request={domain.request} />
  ) : (
    <App domain={domain} initialTab={initialTab} />
  );
}
