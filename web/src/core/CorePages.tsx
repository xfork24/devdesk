import { useCallback, useEffect, useState } from "react";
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
}: {
  page: ConfigurationTab | "history";
  route: DomainRoute;
  onShutdown?: () => Promise<void>;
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
      <CoreConfiguration page={page} route={route} onShutdown={onShutdown} />
    </ConfigurationScope.Provider>
  );
}

function CoreConfiguration({
  page,
  route,
  onShutdown,
}: {
  page: ConfigurationTab;
  route: DomainRoute;
  onShutdown?: () => Promise<void>;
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
          if (!controller.signal.aborted) setData(next);
        },
        (failure: unknown) => {
          if (!controller.signal.aborted) setError(String(failure));
        },
      );
    load(false);
    const events = new EventSource("/events?tail=true&configuration=true");
    events.onmessage = (message) => {
      try {
        const value: Row = JSON.parse(message.data);
        if (
          value.kind === "resource.changed" ||
          /^(project|settings)\./.test(value.kind || "")
        )
          load(true);
      } catch {
        // Ignore malformed tail payloads.
      }
    };
    return () => {
      events.close();
      controller.abort();
    };
  }, []);

  if (error) return <p role="alert">{error}</p>;
  if (!data) return <p role="status">正在读取工作台…</p>;
  return (
    <>
      <RuntimePreparationStatus request={request} />
      {page === "workflows" && (
        <CoreSmokeWorkflow route={route} refresh={refresh} />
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
        <RoleConversation
          request={request}
          refresh={refresh}
          preferredAgentId="builtin-devdesk-agent-administrator"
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
