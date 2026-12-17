import {
  type Request,
  Row,
  displayText,
  ActionButton,
  useActionFeedback,
} from "@devdesk/web-sdk";

import { useCallback, useEffect, useState } from "react";
import {
  latest,
  RevisionSelect,
  ConfigurationLink,
  configurationHref,
} from "@devdesk/web-kit";

export function ProjectIntegrationBindings({
  request,
  project,
  catalog,
  agents,
}: {
  request: Request;
  project: Row;
  catalog: Row[];
  agents: string[];
}) {
  const {
    error,
    setError,
    message,
    setMessage,
    capture: captureFeedback,
    beginFeedback,
    endFeedback,
  } = useActionFeedback();

  const [rows, setRows] = useState<Row[]>([]),
    [mapping, setMapping] = useState<Record<string, string>>({}),
    [source, setSource] = useState(""),
    [busy, setBusy] = useState(false);
  const load = useCallback(async () => {
    const result: Row[] = [];
    for (let offset = 0; ; offset += 100) {
      const page = await request("query.integration_bindings", {
        local: true,
        project_id: project.id,
        include_history: true,
        offset,
        limit: 100,
      });
      result.push(...page.records);
      if (offset + page.records.length >= page.total || !page.records.length)
        break;
    }
    const current = latest(
      result.filter(
        (r) =>
          r.type === "integration_project_configuration" &&
          r.scope === `project:${project.id}`,
      ),
    )[0];
    setRows(result);
    setMapping(current?.data || {});
    setSource(current?.id || "");
  }, [request, project.id]);
  useEffect(() => {
    void load().catch((e) => setError(String(e)));
  }, [load, setError]);
  const required = new Set<string>();
  for (const id of agents) {
    const agent = catalog.find((r) => r.id === id);
    const capability = catalog.find((r) => r.id === agent?.capability_ref);
    for (const tool of capability?.tools || []) {
      const row = catalog.find((r) => r.id === tool);
      if (typeof row?.data.integration_ref === "string")
        required.add(row.data.integration_ref);
    }
  }
  return (
    <section className="panel" aria-label="项目工具接入绑定">
      <div className="panel-heading">
        <div>
          <h2>项目工具接入绑定</h2>
          <p>
            为所选 Agent
            的外部工具选择账户、执行环境和访问限制；模型服务商登录在设置中管理。
          </p>
        </div>
      </div>
      <div className="integration-content">
        {!required.size && (
          <p>当前所选 Agent 的工具无需配置项目级外部接入绑定。</p>
        )}
        {[...required].map((id) => {
          const integration =
            catalog.find((r) => r.id === id) ||
            rows.find((r) => r.type === "integration" && r.id === id);
          const integrationName = integration?.name || id;
          const sourceKind = integration?.data?.source?.kind;
          return (
            <div key={id}>
              <RevisionSelect
                label={`接入 ${integrationName} 的绑定`}
                records={rows
                  .filter(
                    (r) =>
                      r.type === "integration_binding" &&
                      r.data.integration_ref === id,
                  )
                  .map((r) =>
                    sourceKind
                      ? { ...r, data: { ...r.data, source_kind: sourceKind } }
                      : r,
                  )}
                value={mapping[id] || ""}
                onChange={(value) => {
                  captureFeedback();
                  return setMapping({ ...mapping, [id]: value });
                }}
                required
              />
              <p className="muted">
                接入源：{displayText(integrationName)}{" "}
                <ConfigurationLink
                  href={configurationHref(
                    integration || { id, type: "integration" },
                    project.id,
                  )}
                  label={`查看 ${integrationName}`}
                />
              </p>
            </div>
          );
        })}
        <div className="actions">
          {!!required.size && (
            <ActionButton
              disabled={
                busy ||
                ![...required].every((id) => mapping[id]) ||
                !required.size
              }
              onClick={async () => {
                captureFeedback();

                beginFeedback();
                setBusy(true);
                setError("");
                try {
                  await request("integration.project.bind", {
                    project_id: project.id,
                    command_id: crypto.randomUUID(),
                    payload: {
                      project_id: project.id,
                      source_configuration_id: source || null,
                      bindings: mapping,
                    },
                  });
                  await load();
                  setMessage(
                    "项目接入绑定已保存；已有 Feature 保留冻结版本，讨论在静止边界采用新绑定。",
                  );
                } catch (e) {
                  setError(String(e));
                } finally {
                  endFeedback();
                  setBusy(false);
                }
              }}
            >
              保存项目接入绑定
            </ActionButton>
          )}
          <a
            href={`?tab=components&config_tab=http&project_id=${encodeURIComponent(project.id)}`}
          >
            管理工具、账户与授权
          </a>
        </div>
        {message && <p role="status">{displayText(message)}</p>}
        {error && <p role="alert">{displayText(error)}</p>}
      </div>
    </section>
  );
}
