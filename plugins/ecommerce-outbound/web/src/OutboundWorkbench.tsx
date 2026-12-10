import { useCallback, useEffect, useMemo, useState } from "react";
import {
  ActionButton,
  ActionSelect,
  DomainStorageSection,
  useDomain,
  type Row,
} from "@devdesk/web-sdk";
import {
  AgentCatalog,
  CallHistory,
  ConfigurationPage,
  ConfigurationScope,
  RoleConversation,
  RuntimePreparationStatus,
  WorkbenchSettings,
} from "@devdesk/web-kit";
import { OutboundShell } from "./OutboundShell";
import { workbenchTab } from "./workbench-navigation";
import { CONTRIBUTIONS, DOMAIN_ID, errorMessage } from "./types";

export function OutboundWorkbenchPage() {
  const { project, request, route, navigate, shutdown, isolated } = useDomain();
  const tab = workbenchTab(route.params.tab);
  const [data, setData] = useState<Row>();
  const [error, setError] = useState("");
  const [historyScope, setHistoryScope] = useState<"project" | "global">(
    project.id ? "project" : "global",
  );
  const scope = useMemo(
    () => ({
      request,
      projectId: project.id || undefined,
      storageNamespace: DOMAIN_ID,
    }),
    [request, project.id],
  );
  const refresh = useCallback(async () => {
    const reply = await request(
      "query.ui_bootstrap",
      { project_id: project.id || undefined, limit: 1 },
      { fresh: true },
    );
    setData(reply);
  }, [request, project.id]);
  useEffect(() => {
    const controller = new AbortController();
    void request(
      "query.ui_bootstrap",
      { project_id: project.id || undefined, limit: 1 },
      { signal: controller.signal },
    ).then(
      (reply) => setData(reply),
      (failure: unknown) => {
        if (!controller.signal.aborted) setError(errorMessage(failure));
      },
    );
    return () => controller.abort();
  }, [request, project.id]);

  const selected = data?.active_project ?? undefined;
  const session = route.params.session_id;
  const turn = route.params.turn_id;
  const installations = data?.runtime_installations || [];
  return (
    <OutboundShell active={CONTRIBUTIONS.workbench}>
      <ConfigurationScope.Provider value={scope}>
        {error && <p role="alert">{error}</p>}
        {!data && !error && <p role="status">正在读取电商工作台…</p>}
        {data && (
          <>
            {tab === "discussion" && (
              <RoleConversation
                key={`${session || ""}:${turn || ""}`}
                request={request}
                project={selected}
                refresh={refresh}
                preferredAgentId="ecommerce-outbound.agent-outbound-manager"
                initialOwner={
                  route.params.session_scope === "global"
                    ? "global"
                    : project.id || "global"
                }
                initialSession={session}
                initialTurn={turn}
                onLocateExperience={(entry) => {
                  const global =
                    entry.project_id === "00000000-0000-4000-8000-000000000000";
                  navigate({
                    view: CONTRIBUTIONS.workbench,
                    project: global ? project.id : entry.project_id,
                    params: {
                      tab: "discussion",
                      session_id: entry.session_id,
                      ...(entry.turn_id ? { turn_id: entry.turn_id } : {}),
                      ...(global ? { session_scope: "global" } : {}),
                    },
                  });
                }}
                onDiscussionDeleted={(id, deletedTurn) => {
                  if (session !== id) return;
                  if (!deletedTurn)
                    route.replace({
                      session_id: null,
                      turn_id: null,
                      session_scope: null,
                    });
                  else if (turn === deletedTurn)
                    route.replace({ turn_id: null });
                }}
              />
            )}
            {(tab === "workflows" || tab === "components") && (
              <ConfigurationPage
                key={tab}
                group={tab === "workflows" ? "processes" : "foundations"}
                request={request}
                project={selected}
                installations={installations}
                refresh={refresh}
              />
            )}
            {tab === "actors" && (
              <AgentCatalog
                request={request}
                project={selected}
                installations={installations}
              />
            )}
            {tab === "history" && (
              <>
                <header className="page-heading">
                  <h1>历史记录</h1>
                </header>
                {isolated ? (
                  <ActionButton onClick={() => navigate({ view: "history" })}>
                    查看全局历史
                  </ActionButton>
                ) : (
                  project.id && (
                    <label>
                      历史范围
                      <ActionSelect
                        value={historyScope}
                        onChange={(event) =>
                          setHistoryScope(
                            event.target.value === "project"
                              ? "project"
                              : "global",
                          )
                        }
                      >
                        <option value="project">当前店铺</option>
                        <option value="global">全局</option>
                      </ActionSelect>
                    </label>
                  )
                )}
                <CallHistory
                  key={isolated ? "project" : historyScope}
                  request={request}
                  project={
                    isolated || historyScope === "project"
                      ? selected
                      : undefined
                  }
                  historyScope={isolated ? "project" : historyScope}
                />
              </>
            )}
            {tab === "settings" && isolated && (
              <section className="panel">
                <div className="panel-heading">
                  <h2>领域设置</h2>
                  <ActionButton onClick={() => navigate({ view: "settings" })}>
                    打开内核设置
                  </ActionButton>
                </div>
                <DomainStorageSection />
              </section>
            )}
            {tab === "settings" && !isolated && (
              <>
                <RuntimePreparationStatus request={request} />
                <WorkbenchSettings
                  data={data}
                  request={request}
                  refresh={refresh}
                  onShutdown={shutdown}
                  storageSection={<DomainStorageSection />}
                />
              </>
            )}
          </>
        )}
      </ConfigurationScope.Provider>
    </OutboundShell>
  );
}
