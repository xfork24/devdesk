import { useImprovementCounts } from "./improvement-counts";
// Common package pages have one project scope and use the existing RPC bridge.
// A package can supply its own navigation while sharing the catalog renderer.
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
  type ComponentProps,
  type ComponentType,
  type ReactNode,
} from "react";
import { useDomain } from "../sdk/context";
import type { BusinessDirectoryProps } from "./BusinessDirectory";
import {
  DomainProjectActions,
  DomainStorageSection,
  ProjectSelector,
} from "../sdk/slots";
import type { DomainSidebar } from "../sdk/sidebar-model";
import { DomainLayout } from "../sdk/workbench-layout";
import type { Row } from "../sdk/rpc-types";
import { ConfigurationPage } from "./ConfigurationPages";
import { DomainTeamSettings } from "./DomainTeamSettings";
import { AgentCatalog } from "./AgentCatalog";
import { ConfigurationScope } from "./configuration-scope";
import { RoleConversation } from "./RoleConversation";
import {
  RelatedImprovements,
  ImprovementWorkspace,
} from "./ImprovementWorkspace";
import { ProjectImprovement } from "./ProjectImprovement";
import { SHARED_TABS, sharedDestination } from "../sdk/shared-pages";
import { WorkflowDelegations } from "./WorkflowDelegations";
import { WorkSummary } from "./WorkSummary";
import { WorkPager } from "./WorkPager";
import { WorkflowOutputFiles } from "./WorkflowOutputFiles";
import { WorkflowExecutionPages } from "./WorkflowExecutionPages";
import { returnToWorkflow } from "./workflow-reader-context";
import { WorkflowInstanceView } from "./WorkflowInstanceView";
import { WorkflowReader, StandaloneReader } from "./WorkflowReader";

type Item = DomainSidebar["groups"][number]["items"][number] & {
  required: string[];
  workflowRefs?: string[];
  /** Opened from the home page's own list, so the sidebar does not list it. */
  detail?: boolean;
};
type Options = {
  namespace: string;
  items: Item[];
  businessLayout?: {
    label: string;
    receiver: string;
    Page: ComponentType<BusinessDirectoryProps>;
  };
  businesses?: Record<
    string,
    ComponentType<{ businessId: string; workflowRefs: string[] }>
  >;
  createLabel?: string;
  projectSettings?: ComponentType;
  workflowManagerPage?: ComponentType<{
    record?: Row;
    refresh: () => Promise<void>;
  }>;
  preferredAgentId?: string;
  className?: string;
  catalogClassName?: string;
  sealMaterials?: ComponentProps<typeof RoleConversation>["sealMaterials"];
};
const catalogTabs = ["actors", "workflows", "components"];
const keys = [
  "config_tab",
  "config_object",
  "workflow_id",
  "workflow_node",
  "workflow_port",
  "standard_id",
  "permission_ref",
  "tool_ref",
];

export function DomainCatalogPage({
  tab,
  ...props
}: Omit<ComponentProps<typeof ConfigurationPage>, "group"> & { tab: string }) {
  if (tab === "actors") return <AgentCatalog {...props} group="actors" />;
  if (tab === "workflows" || tab === "components")
    return (
      <ConfigurationPage
        {...props}
        group={tab === "workflows" ? "processes" : "foundations"}
      />
    );
  return null;
}

function supportsWorkPages(
  options: Options,
  canRequest: ReturnType<typeof useDomain>["canRequest"],
) {
  return (
    options.items.some((page) => page.id === "discussion") &&
    options.items.some((page) => page.id === "execution") &&
    [
      "query.workflow_release",
      "query.workflow_materials",
      "query.workflow_executions",
      "query.workflow_contexts",
    ].every((method) => canRequest?.(method))
  );
}

// Project settings has a default page without a project: the package's
// storage and kernel entry points stay reachable, and creation is offered.
// Every package shows its project's improvement here, unless it lists that page.
function SettingsPage({
  project,
  selection,
  improvement,
  refresh,
  projectSettings: PackageSettings,
  onCreate,
  createLabel,
}: {
  project?: Row;
  selection?: Row;
  improvement: boolean;
  refresh: () => Promise<void>;
  projectSettings?: ComponentType;
  onCreate?: () => void;
  createLabel?: string;
}) {
  const { isolated, navigate, canRequest, request } = useDomain();
  const allowed = (method: string) => !canRequest || canRequest(method);
  return (
    <>
      {PackageSettings && <PackageSettings />}
      {project ? (
        selection ? (
          <DomainTeamSettings
            project={project}
            selection={selection}
            refresh={refresh}
          />
        ) : (
          <p role="status">正在读取项目设置…</p>
        )
      ) : (
        <section className="panel" aria-label="项目设置">
          <header className="panel-heading">
            <div>
              <h2>项目设置</h2>
              <p className="muted">
                选择项目后可配置团队、标准与各岗位采用的 Agent。
              </p>
            </div>
            {onCreate && createLabel && (
              <button type="button" className="primary" onClick={onCreate}>
                {createLabel}
              </button>
            )}
          </header>
          <p className="notice">请先创建项目，或从左侧选择项目。</p>
        </section>
      )}
      {project && allowed("query.workflow_improvement") && (
        <ProjectImprovement
          settingsOnly={!improvement}
          request={request}
          projectId={project.id}
        />
      )}
      <section className="panel" aria-label="领域设置">
        <div className="panel-heading">
          <h2>领域设置</h2>
          {isolated && (
            <button
              type="button"
              onClick={() => navigate({ view: "settings" })}
            >
              打开内核设置
            </button>
          )}
        </div>
        {allowed("query.domain.storage") && <DomainStorageSection />}
        {project && allowed("domain.project.remove") && (
          <DomainProjectActions />
        )}
      </section>
    </>
  );
}

function WorkspacePage({
  item,
  options,
  onCreate,
}: {
  item: Item;
  options: Options;
  onCreate?: () => void;
}) {
  const {
    project,
    request,
    route,
    streamGeneration,
    navigate,
    contribution,
    isolated,
    canRequest,
  } = useDomain();
  const projectId = project.id || undefined;
  const separateImprovements =
    options.items.some((item) => item.id === "improvement") &&
    !!canRequest?.("query.workflow_improvement");
  const focusedDiscussion =
    item.id === "discussion" &&
    !!projectId &&
    !!route.params.root &&
    !!route.params.session_id &&
    supportsWorkPages(options, canRequest);
  const tab = focusedDiscussion ? "execution" : item.id;
  const missing = item.required.filter(
    (method) => canRequest && !canRequest(method),
  );
  const needsProject =
    !projectId &&
    !catalogTabs.includes(tab) &&
    tab !== "projects" &&
    tab !== "discussion" &&
    tab !== "history" &&
    tab !== "settings";
  const ready = !missing.length && !needsProject;
  const [data, setData] = useState<Row>();
  const offset = Math.max(
    0,
    Number.parseInt(route.params.offset || "0", 10) || 0,
  );
  const [error, setError] = useState("");
  // Configuration deep links in an isolated frame must retain its bootstrap.
  useLayoutEffect(() => {
    if (!isolated) return;
    const query = new URLSearchParams(location.search);
    for (const key of keys) {
      const value = route.params[key];
      if (value) query.set(key, value);
      else query.delete(key);
    }
    history.replaceState(null, "", "?" + query);
  }, [isolated, route.params]);
  const scope = useMemo(
    () => ({
      request,
      projectId,
      storageNamespace: options.namespace,
      navigateConfiguration: (href: string) => {
        const params = new URLSearchParams(href);
        const view = params.get("view");
        const project = params.get("project_id") ?? undefined;
        params.delete("view");
        params.delete("project_id");
        const id = params.get("tab");
        // Configuration is on the shared pages. Other links stay on the domain's own
        // page for that tab, when it has one, else open the platform page they name.
        const moved =
          view === "core"
            ? sharedDestination(Object.fromEntries(params), project)
            : undefined;
        if (moved) {
          navigate(moved);
        } else if (options.items.some((page) => page.id === id)) {
          navigate({ view: contribution, params: Object.fromEntries(params) });
        } else if (view) {
          if (view !== "core") params.delete("tab");
          navigate({ view, project, params: Object.fromEntries(params) });
        } else {
          setError("此领域包未启用目标配置页。");
        }
      },
    }),
    [
      request,
      projectId,
      options.namespace,
      options.items,
      navigate,
      contribution,
    ],
  );
  const refresh = useCallback(
    async (signal?: AbortSignal) => {
      try {
        const next = await request(
          "query.ui_bootstrap",
          { project_id: projectId, limit: 1 },
          { fresh: true, signal },
        );
        if (projectId && next.active_project?.id !== projectId)
          throw new Error("所选项目不可用，请重新选择。");
        const selection =
          tab === "settings" && projectId
            ? await request(
                "query.project_configuration",
                { project_id: projectId, view: "selection" },
                { fresh: true, signal },
              )
            : undefined;
        // Personal operations require an operator identity. A contribution
        // has a project grant and can read the package's workflow records.
        const executions =
          tab === "execution" && projectId
            ? await request(
                "query.project_workflow_summary",
                {
                  project_id: projectId,
                  view: "execution",
                  ...(separateImprovements ? { work_kind: "business" } : {}),
                  limit: 10,
                  offset,
                  include_history: true,
                },
                { fresh: true, signal },
              )
            : undefined;
        if (!signal?.aborted) {
          setData({
            ...next,
            executions,
            selection,
          });
          setError("");
        }
      } catch (e) {
        if (!signal?.aborted)
          setError(e instanceof Error ? e.message : String(e));
      }
    },
    [request, projectId, tab, offset, separateImprovements],
  );
  useEffect(() => {
    if (!ready) return;
    const controller = new AbortController();
    void refresh(controller.signal);
    return () => controller.abort();
  }, [ready, refresh, streamGeneration]);
  if (missing.length)
    return (
      <p role="alert">
        {item.label}缺少可用权限或接口 · {missing.join("、")}
      </p>
    );
  if (!projectId && tab === "execution")
    return (
      <section className="panel" aria-label="项目工作">
        <header className="panel-heading">
          <div>
            <h2>执行与交付</h2>
            <p className="muted">
              选择项目或新建项目后即可查看工作流执行与交付记录。
            </p>
          </div>
          {onCreate && (
            <button type="button" className="primary" onClick={onCreate}>
              {options.createLabel}
            </button>
          )}
        </header>
        <p className="notice">请先创建项目，或从左侧选择项目。</p>
      </section>
    );
  if (needsProject)
    return <p className="notice">请先创建项目，或从左侧选择项目。</p>;
  if (error)
    return (
      <p role="alert">
        {error}
        <button onClick={() => void refresh()}>重试</button>
      </p>
    );
  if (!data) return <p role="status">正在读取领域配置…</p>;
  const props = {
    request,
    project: projectId ? data.active_project : undefined,
    installations: data.runtime_installations ?? [],
    refresh: () => refresh(),
  };
  function discussion() {
    return (
      <>
        {focusedDiscussion && (
          <div className="page-heading">
            <div>
              <h1>角色讨论</h1>
              <p>查阅此事项的正式会话和轮次。</p>
            </div>
            <div className="actions">
              <button
                onClick={() => route.push(returnToWorkflow(route.params))}
              >
                返回执行与交付
              </button>
              <button
                onClick={() =>
                  navigate({
                    view: contribution,
                    params: { tab: "discussion" },
                  })
                }
              >
                项目讨论
              </button>
            </div>
          </div>
        )}
        <div
          className={focusedDiscussion ? "panel wf-conversation" : undefined}
        >
          <RoleConversation
            {...props}
            workflowReader={focusedDiscussion}
            allowControllerInput={
              focusedDiscussion &&
              (!canRequest || canRequest("orchestration.input"))
            }
            onStartRoleDiscussion={
              focusedDiscussion
                ? (roleId, agentId) =>
                    navigate({
                      view: contribution,
                      params: {
                        tab: "discussion",
                        ...(roleId ? { role_id: roleId } : {}),
                        ...(agentId ? { agent_id: agentId } : {}),
                      },
                    })
                : undefined
            }
            showWorkflowReferences={focusedDiscussion}
            initialOwner={
              focusedDiscussion
                ? route.params.discussion_owner ||
                  data?.executions?.records?.find(
                    (row: Row) => row.id === route.params.root,
                  )?.data?.owner_id
                : projectId
            }
            initialRole={!focusedDiscussion ? route.params.role_id : undefined}
            initialAgent={
              !focusedDiscussion ? route.params.agent_id : undefined
            }
            initialSession={route.params.session_id}
            initialTurn={route.params.turn_id}
            onWorkflowSelection={
              focusedDiscussion
                ? (session, turn) =>
                    route.replace({
                      session_id: session,
                      turn_id: turn || null,
                    })
                : undefined
            }
            streamGeneration={streamGeneration}
            preferredAgentId={options.preferredAgentId}
            sealMaterials={options.sealMaterials}
          />
        </div>
      </>
    );
  }
  function page() {
    switch (tab) {
      case "discussion":
        return discussion();
      case "improvement":
        return (
          <ImprovementWorkspace
            key={project.id}
            route={route}
            request={request}
            projectId={project.id}
          />
        );
      case "requests":
        return <WorkflowDelegations request={request} projectId={project.id} />;
      case "execution": {
        const { records, total, execution_info } = data!.executions;
        const current = records.find(
          (row: Row) => row.id === route.params.root,
        );
        // Managed workbenches already declare these readers, including
        // packages activated before the detail pages were introduced.
        const Manager = options.workflowManagerPage;
        if (Manager && route.params.service_request && !route.params.root)
          return (
            <Manager key={route.params.service_request} refresh={refresh} />
          );
        if (route.params.root && supportsWorkPages(options, canRequest))
          return (
            <>
              {separateImprovements && (
                <RelatedImprovements route={route} root={route.params.root} />
              )}
              <WorkflowExecutionPages
                key={route.params.root}
                records={records}
                refresh={refresh}
                Manager={Manager}
                discussion={focusedDiscussion ? discussion() : undefined}
              />
            </>
          );
        return (
          <section className="panel" aria-label="项目工作">
            <header className="panel-heading">
              <h2>执行与交付</h2>
              <button onClick={() => void refresh()}>刷新进度</button>
            </header>
            {current ? (
              <>
                <button onClick={() => route.push({ root: null })}>
                  返回工作列表
                </button>
                {current.data.status === "completed" && (
                  <WorkflowOutputFiles executionId={current.id} />
                )}
                <WorkflowInstanceView
                  inlineReferences
                  key={current.id}
                  request={request}
                  projectId={project.id}
                  record={current}
                  refresh={refresh}
                />
              </>
            ) : (
              <>
                <div className="work-tree work-executions">
                  {records.length === 0 && <p>当前没有执行记录</p>}
                  {records.map((record: Row) => (
                    <article className="work-row" key={record.id}>
                      <WorkSummary
                        request={request}
                        projectId={project.id}
                        isolated={isolated}
                        canDelete={!!canRequest?.("domain.entity.purge")}
                        task={{
                          root_instance_id: record.id,
                          title: record.name,
                          status: record.data.status,
                          paused: record.data.paused,
                          cancel_requested: record.data.cancel_requested,
                          revision: record.revision,
                          created_at: record.created_at,
                          ...execution_info?.[record.id],
                        }}
                        open={() => route.push({ root: record.id })}
                        onDeleted={() => {
                          if (offset && records.length === 1)
                            route.replace({
                              offset: String(Math.max(0, offset - 10)),
                            });
                          else void refresh();
                        }}
                      />
                    </article>
                  ))}
                  <WorkPager
                    label="工作"
                    page={Math.floor(offset / 10)}
                    count={Math.ceil(total / 10)}
                    change={(n) => route.replace({ offset: String(n * 10) })}
                  />
                </div>
              </>
            )}
          </section>
        );
      }
      case "projects":
        return (
          <section className="panel">
            <h2>项目管理</h2>
            <ProjectSelector />
            <p>{props.project?.title ?? "请选择项目"}</p>
          </section>
        );
      case "settings":
        return (
          <SettingsPage
            project={props.project}
            selection={data!.selection}
            improvement={
              !options.items.some((item) => item.id === "improvement")
            }
            refresh={props.refresh}
            projectSettings={options.projectSettings}
            onCreate={onCreate}
            createLabel={options.createLabel}
          />
        );
      default:
        return <DomainCatalogPage tab={tab} {...props} />;
    }
  }
  return (
    <ConfigurationScope.Provider value={scope}>
      {page()}
    </ConfigurationScope.Provider>
  );
}

// Keep drafts mounted within the selected project. A deep link to one business
// must not launch work on another, or render a page without its declared RPCs.
function BusinessPane({
  item,
  active,
  children,
  home,
}: {
  item: Item;
  active: boolean;
  children: ReactNode;
  home: boolean;
}) {
  const { project, canRequest } = useDomain();
  const [visited, setVisited] = useState(active);
  useLayoutEffect(() => {
    if (active) setVisited(true);
  }, [active]);
  if (!active && !visited) return null;
  const missing = item.required.filter(
    (method) => canRequest && !canRequest(method),
  );
  return (
    <div hidden={!active}>
      {missing.length ? (
        <p role="alert">当前业务缺少授权 {missing.join("、")}</p>
      ) : !home && !project.id ? (
        <p>请先选择项目。</p>
      ) : (
        children
      )}
    </div>
  );
}

export function DomainWorkspace({
  children,
  ...options
}: Options & { children: ReactNode }) {
  const { route, project, navigate, contribution, epoch, request, canRequest } =
    useDomain();
  const pending = useImprovementCounts(
    request,
    project.id,
    options.items.some((item) => item.id === "improvement") &&
      !!canRequest?.("query.workflow_improvement"),
  ).value?.waiting;
  // A link to a tab that moved outside the package opens the shared page. The tab is
  // dropped from this entry first, so going back lands on the package, not the link.
  const moved = options.items.some((item) => item.id === route.params.tab)
    ? sharedDestination(route.params, project.id || undefined)
    : undefined;
  const destination = moved ? JSON.stringify(moved) : "";
  useLayoutEffect(() => {
    if (!destination) return;
    route.replace({ tab: null });
    navigate(JSON.parse(destination));
  }, [destination, route, navigate]);
  const requested = options.items.find((item) => item.id === route.params.tab);
  // Without a record to show, a detail page is the list it is opened from.
  const listed =
    !!requested?.detail && !route.params.root && !route.params.service_request;
  useLayoutEffect(() => {
    if (listed) route.replace({ tab: null, detail: null });
  }, [listed, route]);
  if (moved) return <p role="status">正在打开共享页面…</p>;
  if (route.params.read && project.id)
    return (
      <StandaloneReader
        request={request}
        projectId={project.id}
        params={route.params}
      />
    );
  const home = options.items[0];
  const layout = options.businessLayout;
  const overview: Item = {
    id: "business-overview",
    label: layout?.label ?? home.label,
    icon: "overview",
    required: [],
  };
  const businessItems = options.items.filter(
    (item) => item === home || item.workflowRefs,
  );
  const active = (!listed && requested) || (layout ? overview : home);
  const tab = active.id;
  const inBusiness = active === overview || businessItems.includes(active);
  const label = home.label + "导航";
  const linked =
    tab === "discussion" &&
    !!project.id &&
    route.params.root &&
    route.params.session_id &&
    supportsWorkPages(options, canRequest);
  const select = (id: string) =>
    linked && id === "execution"
      ? route.push(returnToWorkflow(route.params))
      : navigate({ view: contribution, params: { tab: id } });
  const add = () =>
    navigate({
      view: contribution,
      params: { tab: layout ? overview.id : home.id, create: "yes" },
    });
  const change = (id: string) =>
    navigate({
      view: contribution,
      project: id,
      params: {
        tab,
        ...(route.params.from_domain && {
          from_domain: route.params.from_domain,
          ...(route.params.from_project && {
            from_project: route.params.from_project,
          }),
        }),
      },
    });
  const shown = linked ? "execution" : tab;
  const within = options.items.find((item) => item.id === shown)?.detail
    ? layout
      ? overview.id
      : home.id
    : shown;
  const items = (
    layout
      ? [
          overview,
          ...options.items.filter((item) => !businessItems.includes(item)),
        ]
      : options.items
  )
    // The workbench lists these once, outside every package.
    .filter(({ id, detail }) => !detail && !SHARED_TABS.includes(id))
    .map(({ id, label, icon }) => ({
      id,
      label: id === "improvement" && pending ? `系统改进（${pending}）` : label,
      icon,
      // A step's conversation is read within the execution it belongs to.
      current:
        id === overview.id && layout
          ? inBusiness || within === id
          : id === within,
    }));
  const navigation = (
    <nav aria-label={label}>
      <ProjectSelector
        onSelect={change}
        create={
          options.createLabel && (
            <button onClick={add}>{options.createLabel}</button>
          )
        }
      />
      {items.map((item) => (
        <button
          key={item.id}
          className="nav"
          aria-current={item.current ? "page" : undefined}
          onClick={() => select(item.id)}
        >
          {item.label}
        </button>
      ))}
    </nav>
  );
  const key = JSON.stringify([
    epoch,
    contribution,
    project.id,
    linked ? "execution" : tab,
    route.params.offset,
    ...keys.map((k) => route.params[k]),
  ]);
  const panes = businessItems.map((item) => {
    const Page = options.businesses?.[item.id];
    return (
      <BusinessPane
        key={JSON.stringify([epoch, contribution, project.id, item.id])}
        item={item}
        active={tab === item.id}
        home={item === home}
      >
        {item === home ? (
          children
        ) : Page ? (
          <Page businessId={item.id} workflowRefs={item.workflowRefs ?? []} />
        ) : (
          <p role="alert">找不到业务入口 {item.label}</p>
        )}
      </BusinessPane>
    );
  });
  return (
    <DomainLayout
      navigation={navigation}
      sidebar={{
        groups: [{ label, items }],
        onSelect: select,
        project: {
          onSelect: change,
          create: options.createLabel
            ? { label: options.createLabel, onClick: add }
            : undefined,
        },
      }}
    >
      <WorkflowReader key={project.id} request={request} projectId={project.id}>
        <div className={options.className}>
          {layout ? (
            <div hidden={!inBusiness}>
              <layout.Page
                title={home.label}
                receiver={layout.receiver}
                overviewLabel={layout.label}
                businesses={businessItems}
                current={active.workflowRefs ? tab : undefined}
                select={(id) => select(id ?? overview.id)}
              >
                {panes}
              </layout.Page>
            </div>
          ) : (
            panes
          )}
          {!inBusiness && (
            <main className={options.catalogClassName}>
              <WorkspacePage
                key={key}
                options={options}
                item={active}
                onCreate={options.createLabel ? add : undefined}
              />
            </main>
          )}
        </div>
      </WorkflowReader>
    </DomainLayout>
  );
}
