import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { directoryEvents, sharedEvents } from "./shared-events";
import { AgentCatalog } from "../kit/AgentCatalog";
import { ConfigurationPage } from "../kit/ConfigurationPages";
import { SETTINGS_PROJECT } from "../kit/finding-state";
import { ProjectImprovement } from "../kit/ProjectImprovement";
import { RawJsonReader } from "../kit/reading";
import { useReading } from "../kit/reading-state";
import { ActionButton, ActionSelect } from "../sdk/ActionFeedback";
import { WorkbenchSettings } from "../kit/WorkbenchSettings";
import { ConfigurationScope } from "../kit/configuration-scope";
import { CatalogSource } from "../kit/catalog-source-context";
import { abbreviations } from "../kit/catalog-source";
import { deferPage } from "../sdk/deferred-page";
import { RuntimePreparationStatus } from "../kit/RuntimePreparationStatus";
import type { DomainRoute } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { readCatalogPages } from "../sdk/catalog-pages";
import { standaloneRequest as request } from "../sdk/workbench-request";
import { CoreDiscussion } from "./CoreDiscussion";
import { useDiscussionScope, useProjectRequest } from "./DiscussionScope";
import { ProjectPicker } from "./ProjectPicker";
import {
  catalogRoute,
  createCatalogRequest,
  type CatalogFailure,
} from "./catalog-request";

const { Page: CallHistory } = deferPage(() =>
  import("../kit/Integrations").then((module) => module.CallHistory),
);

const coreConfigurationScope = { request, storageNamespace: "core" };
type ConfigurationTab =
  "core" | "discussion" | "workflows" | "actors" | "settings";
type CatalogTab = "core" | "workflows" | "actors";

export type SharedDomain = {
  id: string;
  epoch: number;
  title?: string | null;
};

type SharedProps = {
  route: DomainRoute;
  /** The enabled packages whose entries the shared pages gather. */
  domains: readonly SharedDomain[];
  refreshDomains?: () => Promise<unknown>;
  /** Opens a package's own discussion of one of its projects. */
  openDiscussion?: (domain: string, project: string) => void;
  streamGeneration: number;
};

export function CorePages({
  page,
  onShutdown,
  ...shared
}: SharedProps & {
  page: ConfigurationTab | "history";
  onShutdown?: () => Promise<void>;
}) {
  if (page === "core" && shared.route.params.read)
    return <RawJsonReader request={request} />;
  if (page === "history") return <HistoryPage {...shared} />;
  return (
    <ConfigurationScope.Provider value={coreConfigurationScope}>
      <CoreConfiguration page={page} onShutdown={onShutdown} {...shared} />
    </ConfigurationScope.Provider>
  );
}

function HistoryPage({ route, domains, streamGeneration }: SharedProps) {
  const chosen = route.params.history_project || "";
  const { projects, project, loading, error, retry } = useDiscussionScope(
    chosen,
    streamGeneration,
    domains,
  );
  const projectRequest = useProjectRequest(project, domains);
  return (
    <>
      <header className="page-heading scope-heading">
        <h1>历史记录</h1>
        <ProjectPicker
          label="历史范围"
          emptyLabel="Global"
          value={chosen}
          projects={projects}
          domains={domains}
          loading={loading}
          error={error}
          onRetry={retry}
          onChoose={(next) => route.push({ history_project: next?.id ?? null })}
        />
      </header>
      {chosen && !project ? (
        <p role="status">
          {loading ? "正在核对项目…" : "当前项目不可用，请重新选择。"}
        </p>
      ) : (
        <CallHistory
          key={chosen}
          request={projectRequest}
          project={project}
          historyScope={project ? "project" : "global"}
        />
      )}
    </>
  );
}

/** Configuration of every enabled package, or of one chosen project. */
function CatalogPages({
  page,
  route,
  domains,
  refreshDomains,
  streamGeneration,
  data,
  refresh,
}: SharedProps & {
  page: CatalogTab;
  data: Row;
  refresh: () => Promise<void>;
}) {
  const chosen = route.params.catalog_project || "";
  const { projects, project, loading, error, retry } = useDiscussionScope(
    chosen,
    streamGeneration,
    domains,
  );
  // Counts the reference links followed here, so each reopens its own target.
  const [linked, setLinked] = useState(0);
  const enabled = useRef(domains);
  enabled.current = domains;
  const [failed, setFailed] = useState<CatalogFailure[]>([]);
  const [attempt, setAttempt] = useState(0);
  const epochs = domains.map(({ id, epoch }) => `${id}@${epoch}`).join("|");
  const projectId: string | undefined = project?.id;
  const owner: string | undefined = project?.domain;
  const catalog = useMemo(
    () =>
      createCatalogRequest({
        base: request,
        domains: () => enabled.current,
        readPages: readCatalogPages,
        refreshDomains,
        project: projectId ? { id: projectId, domain: owner } : undefined,
        onFailures: (next) =>
          setFailed((held) =>
            held.map((f) => f.domain).join() ===
            next.map((f) => f.domain).join()
              ? held
              : next,
          ),
      }),
    // The package epochs and a retry each start a fresh read of every list.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [epochs, projectId, owner, attempt, refreshDomains],
  );
  // A configuration change committed anywhere replaces the request, so every list reads
  // again; the catalog itself stays and keeps what it knows about each entry's owner.
  const version = JSON.stringify(data.catalog_version);
  const catalogRequest = useMemo<Request>(
    () => (method, params, options) => catalog.request(method, params, options),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [catalog, version],
  );
  // A new request has read nothing yet, so it has nothing to report.
  useEffect(() => setFailed([]), [catalog]);
  const titles = useRef(projects);
  titles.current = projects;
  const source = useMemo(
    () => ({
      packages: enabled.current.map(({ id, title }) => ({ id, title })),
      ownerOf: catalog.ownerOf,
      projectTitle: (id: string) =>
        titles.current.find((row) => row.id === id)?.title,
    }),
    [catalog],
  );
  const scope = useMemo(
    () => ({
      request: catalogRequest,
      projectId,
      storageNamespace: "core",
      navigateConfiguration: (href: string) => {
        const changes = catalogRoute(href);
        if (!changes) return location.assign(href);
        route.push(changes);
        setLinked((n) => n + 1);
      },
    }),
    [catalogRequest, projectId, route],
  );
  const selected = project
    ? { id: project.id, title: project.title }
    : undefined;
  const labels = abbreviations(domains.map(({ id }) => id));
  const projectPicker = (
    <div className="actions scope-bar">
      <ProjectPicker
        label="项目范围"
        emptyLabel="全部（不限项目）"
        value={chosen}
        projects={projects}
        domains={domains}
        loading={loading}
        error={error}
        onRetry={retry}
        onChoose={(next) =>
          route.push({
            catalog_project: next?.id ?? null,
            config_object: null,
            workflow_id: null,
            standard_id: null,
          })
        }
      />
    </div>
  );
  return (
    <>
      {failed.length > 0 && (
        <p role="alert">
          未读取到 {failed.map((f) => labels[f.domain] ?? f.domain).join("、")}{" "}
          的内容，其他来源照常显示。{" "}
          <ActionButton
            type="button"
            onClick={() => {
              setFailed([]);
              setAttempt((n) => n + 1);
            }}
          >
            重试
          </ActionButton>
        </p>
      )}
      {chosen && !project ? (
        <div className="page-heading scope-heading">
          <p role="status">
            {loading ? "正在核对项目…" : "当前项目不可用，请重新选择。"}
          </p>
          {projectPicker}
        </div>
      ) : (
        <ConfigurationScope.Provider value={scope}>
          <CatalogSource.Provider value={source}>
            <div key={`${epochs}:${projectId ?? ""}:${attempt}:${linked}`}>
              {page === "actors" ? (
                <AgentCatalog
                  headingActions={projectPicker}
                  request={catalogRequest}
                  project={selected}
                  installations={data.runtime_installations}
                />
              ) : (
                <ConfigurationPage
                  group={page === "workflows" ? "processes" : "foundations"}
                  headingActions={projectPicker}
                  request={catalogRequest}
                  project={selected}
                  installations={data.runtime_installations}
                  refresh={refresh}
                />
              )}
            </div>
          </CatalogSource.Provider>
        </ConfigurationScope.Provider>
      )}
    </>
  );
}

function CoreConfiguration({
  page,
  onShutdown,
  ...shared
}: SharedProps & {
  page: ConfigurationTab;
  onShutdown?: () => Promise<void>;
}) {
  const { route, streamGeneration } = shared;
  const [data, setData] = useState<Row>();
  const projectId = route.params[SETTINGS_PROJECT] || "";
  const selectProject = (id: string) =>
    route.push({ [SETTINGS_PROJECT]: id || null });
  const [offset, setOffset] = useState(0);
  const scoped = page === "settings";
  const directory = useReading(
    request,
    "query.project_directory",
    { limit: 100, project_offset: offset },
    scoped,
    streamGeneration,
  );
  const projects: Row[] = directory.value?.projects || [];
  const selected = projects.find((row) => row.id === projectId);
  // A link may name a project of a later page. Turning a page by hand clears the choice.
  if (
    projectId &&
    directory.value &&
    !directory.loading &&
    !selected &&
    offset + projects.length < directory.value.total_projects
  )
    setOffset(offset + 100);
  const [error, setError] = useState("");
  const refresh = useCallback(async () => {
    setData(await request("query.ui_bootstrap", {}, { fresh: true }));
  }, []);
  useEffect(() => {
    const controller = new AbortController();
    const load = (fresh = false) =>
      void request(
        "query.ui_bootstrap",
        {},
        { fresh, signal: controller.signal },
      ).then(
        (next) => {
          if (!controller.signal.aborted) {
            setData(next);
            setError("");
          }
        },
        (failure: unknown) => {
          if (!controller.signal.aborted) setError(String(failure));
        },
      );
    load(streamGeneration > 0);
    const events = sharedEvents(directoryEvents, controller.signal);
    let disconnected = false;
    events.onerror = () => {
      disconnected = true;
    };
    let refreshTimer: ReturnType<typeof setTimeout> | undefined;
    events.onmessage = (message) => {
      try {
        const value: Row = JSON.parse(message.data);
        const recovered = value.kind === "stream.ready" && disconnected;
        if (recovered) disconnected = false;
        if (
          refreshTimer === undefined &&
          (recovered ||
            [
              "resource.changed",
              "stream.reset",
              "configuration.changed",
            ].includes(value.kind) ||
            /^(project|settings)\./.test(value.kind || ""))
        ) {
          refreshTimer = setTimeout(() => {
            refreshTimer = undefined;
            load(true);
          }, 200);
        }
      } catch {
        // Ignore malformed tail payloads.
      }
    };
    return () => {
      clearTimeout(refreshTimer);
      events.close();
      controller.abort();
    };
  }, [streamGeneration]);

  if (error) return <p role="alert">{error}</p>;
  if (!data) return <p role="status">正在读取工作台…</p>;
  const settingsPicker = scoped && (projects.length > 0 || offset > 0) && (
    <div className="actions scope-bar">
      <label className="project-picker">
        项目范围
        <ActionSelect
          value={selected?.id || ""}
          onChange={(event) => selectProject(event.target.value)}
        >
          <option value="">全局</option>
          {projects.map((project) => (
            <option key={project.id} value={project.id}>
              {project.title || project.id}
            </option>
          ))}
        </ActionSelect>
      </label>
      {offset > 0 && (
        <ActionButton
          type="button"
          onClick={() => {
            selectProject("");
            setOffset(offset - 100);
          }}
        >
          上一页项目
        </ActionButton>
      )}
      {offset + projects.length < directory.value?.total_projects && (
        <ActionButton
          type="button"
          onClick={() => {
            selectProject("");
            setOffset(offset + 100);
          }}
        >
          下一页项目
        </ActionButton>
      )}
    </div>
  );
  return (
    <>
      <RuntimePreparationStatus request={request} />
      {(page === "core" || page === "workflows" || page === "actors") && (
        <CatalogPages
          key={page}
          page={page}
          data={data}
          refresh={refresh}
          {...shared}
        />
      )}
      {page === "discussion" && (
        <CoreDiscussion
          key={page}
          route={route}
          refresh={refresh}
          domains={shared.domains}
          openDiscussion={shared.openDiscussion}
          streamGeneration={streamGeneration}
        />
      )}
      {page === "settings" && (
        <WorkbenchSettings
          headingActions={settingsPicker}
          projectSection={
            <>
              {directory.error && (
                <p role="alert">
                  {directory.error}{" "}
                  <ActionButton type="button" onClick={directory.retry}>
                    刷新项目
                  </ActionButton>
                </p>
              )}
              {projectId && !selected && !directory.loading && (
                <p role="alert">已选项目不可用，请重新选择项目。</p>
              )}
              {selected ? (
                <ProjectImprovement request={request} projectId={selected.id} />
              ) : (
                projects.length > 0 && (
                  <p className="muted">
                    在“项目范围”中选择项目后，这里显示该项目的改进事项。
                  </p>
                )
              )}
            </>
          }
          data={data}
          request={request}
          refresh={refresh}
          onShutdown={onShutdown}
        />
      )}
    </>
  );
}
