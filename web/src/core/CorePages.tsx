import { useCallback, useEffect, useState } from "react";
import { directoryEvents, sharedEvents } from "./shared-events";
import { AgentCatalog } from "../kit/AgentCatalog";
import { ConfigurationPage } from "../kit/ConfigurationPages";
import { ProjectImprovement } from "../kit/ProjectImprovement";
import { RawJsonReader } from "../kit/reading";
import { useReading } from "../kit/reading-state";
import { ActionButton, ActionSelect } from "../sdk/ActionFeedback";
import { WorkbenchSettings } from "../kit/WorkbenchSettings";
import { ConfigurationScope } from "../kit/configuration-scope";
import { deferPage } from "../sdk/deferred-page";
import { RuntimePreparationStatus } from "../kit/RuntimePreparationStatus";
import type { DomainRoute } from "../sdk/context";
import type { Row } from "../sdk/rpc-types";
import { standaloneRequest as request } from "../sdk/workbench-request";
import { CoreSmokeWorkflow } from "./CoreSmokeWorkflow";
import { CoreDiscussion } from "./CoreDiscussion";

const { Page: CallHistory } = deferPage(() =>
  import("../kit/Integrations").then((module) => module.CallHistory),
);

const coreConfigurationScope = { request, storageNamespace: "core" };
type ConfigurationTab =
  "core" | "discussion" | "analysis" | "workflows" | "actors" | "settings";

export function CorePages({
  page,
  route,
  onShutdown,
  streamGeneration,
}: {
  page: ConfigurationTab | "history";
  route: DomainRoute;
  onShutdown?: () => Promise<void>;
  streamGeneration: number;
}) {
  if (page === "core" && route.params.read)
    return <RawJsonReader request={request} />;
  if (page === "history")
    return (
      <>
        <header className="page-heading">
          <h1>历史记录</h1>
        </header>
        <CallHistory request={request} historyScope="global" />
      </>
    );
  return (
    <ConfigurationScope.Provider value={coreConfigurationScope}>
      <CoreConfiguration
        page={page}
        route={route}
        onShutdown={onShutdown}
        streamGeneration={streamGeneration}
      />
    </ConfigurationScope.Provider>
  );
}

function CoreConfiguration({
  page,
  route,
  onShutdown,
  streamGeneration,
}: {
  page: ConfigurationTab;
  route: DomainRoute;
  onShutdown?: () => Promise<void>;
  streamGeneration: number;
}) {
  const [data, setData] = useState<Row>();
  const [projectId, selectProject] = useState("");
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
  return (
    <>
      <RuntimePreparationStatus request={request} />
      {page === "workflows" && (
        <CoreSmokeWorkflow
          route={route}
          refresh={refresh}
          streamGeneration={streamGeneration}
        />
      )}
      {(page === "core" ||
        (page === "workflows" &&
          (route.params.tab !== "execution" ||
            route.params.detail === "overview"))) && (
        <ConfigurationPage
          group={page === "workflows" ? "processes" : "foundations"}
          request={request}
          installations={data.runtime_installations}
          refresh={refresh}
        />
      )}
      {scoped && directory.error && (
        <p role="alert">
          {directory.error}{" "}
          <ActionButton type="button" onClick={directory.retry}>
            刷新项目
          </ActionButton>
        </p>
      )}
      {scoped && (projects.length > 0 || offset > 0) && (
        <div className="actions">
          <label>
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
      )}
      {scoped && projectId && !selected && !directory.loading && (
        <p role="alert">已选项目不可用，请重新选择项目。</p>
      )}
      {page === "settings" && selected && (
        <ProjectImprovement request={request} projectId={selected.id} />
      )}
      {(page === "analysis" || page === "discussion") && (
        <CoreDiscussion
          key={page}
          analyst={page === "analysis"}
          route={route}
          refresh={refresh}
          streamGeneration={streamGeneration}
        />
      )}
      {page === "actors" && (
        <AgentCatalog
          request={request}
          installations={data.runtime_installations}
        />
      )}
      {page === "settings" && (
        <WorkbenchSettings
          data={data}
          request={request}
          refresh={refresh}
          onShutdown={onShutdown}
        />
      )}
    </>
  );
}
