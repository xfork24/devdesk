import { useCallback, useEffect, useState } from "react";
import { ActionSelect } from "../sdk/ActionFeedback";
import { directoryEvents, sharedEvents } from "./shared-events";
import { AgentCatalog } from "../kit/AgentCatalog";
import { ConfigurationPage } from "../kit/ConfigurationPages";
import { RoleConversation } from "../kit/RoleConversation";
import { WorkbenchSettings } from "../kit/WorkbenchSettings";
import { ConfigurationScope } from "../kit/configuration-scope";
import { deferPage } from "../sdk/deferred-page";
import { RuntimePreparationStatus } from "../kit/RuntimePreparationStatus";
import type { DomainRoute } from "../sdk/context";
import type { Row } from "../sdk/rpc-types";
import { standaloneRequest as request } from "../sdk/workbench-request";
import { CoreSmokeWorkflow } from "./CoreSmokeWorkflow";

const { Page: CallHistory } = deferPage(() =>
  import("../kit/Integrations").then((module) => module.CallHistory),
);

const coreConfigurationScope = { request, storageNamespace: "core" };
type ConfigurationTab =
  "core" | "discussion" | "workflows" | "actors" | "settings";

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
  const scope = route.params.discussion_project || "";
  const project = data.projects?.find((p: Row) => p.id === scope);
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
      {(page === "core" || page === "workflows") && (
        <ConfigurationPage
          group={page === "workflows" ? "processes" : "foundations"}
          request={request}
          installations={data.runtime_installations}
          refresh={refresh}
        />
      )}
      {page === "discussion" && (
        <>
          <label>
            讨论范围
            <ActionSelect
              value={scope}
              onChange={(e) =>
                route.push({
                  discussion_project: e.target.value || null,
                  session_id: null,
                  turn_id: null,
                })
              }
            >
              <option value="">全局 / 跨项目</option>
              {data.projects?.map((p: Row) => (
                <option key={p.id} value={p.id}>
                  {p.title}
                </option>
              ))}
            </ActionSelect>
          </label>
          {scope && !project ? (
            <p role="alert">当前项目不可见，请重新选择讨论范围。</p>
          ) : (
            <RoleConversation
              key={JSON.stringify([
                scope,
                route.params.session_id,
                route.params.turn_id,
              ])}
              project={project}
              initialSession={route.params.session_id}
              initialTurn={route.params.turn_id}
              locateDiscussion={(session_id, turn_id) =>
                route.push({ session_id, turn_id })
              }
              streamGeneration={streamGeneration}
              request={request}
              refresh={refresh}
              preferredAgentId={
                project ? undefined : "builtin-devdesk-agent-administrator"
              }
            />
          )}
        </>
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
