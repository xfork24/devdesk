import { useEffect, useState } from "react";
import { useDomain } from "../sdk/context";
import type { Row } from "../sdk/rpc-types";
import { loadCatalog } from "./configuration-state";
import { ConfigurationLink } from "./ConfigurationLink";
import { configurationHref } from "./configuration-links";

const modes: Record<string, string> = {
  agent_auto: "Agent 全自动调度",
  agent: "工作流式 Agent 调度",
  rust: "Rust 自动调度",
  manual: "人工控制",
};
const identity = (ref: string) => ref.replace(/:\d+$/, "");

// The catalog lists the newest revision of each definition. A saved selection
// may name an older one, which is read by its exact reference.
async function withPinned(
  request: ReturnType<typeof useDomain>["request"],
  projectId: string,
  listed: Row[],
  refs: unknown[],
  signal: AbortSignal,
): Promise<Row[]> {
  const known = new Set(listed.map((row) => row.id));
  const missing = [...new Set(refs)].filter(
    (ref): ref is string => typeof ref === "string" && !known.has(ref),
  );
  if (!missing.length) return listed;
  const result = await request(
    "query.configuration_records",
    { refs: missing, project_id: projectId, local: true },
    { signal },
  );
  return [...listed, ...result.records];
}

// Keep the selected standard and its permissions. A package grants write access
// explicitly, and only a saved project selection is used to launch new work.
export function DomainTeamSettings({
  project,
  selection,
  refresh,
}: {
  project: Row;
  selection: Row;
  refresh: () => Promise<void>;
}) {
  const { request, canRequest, epoch } = useDomain();
  const [agents, setAgents] = useState<Row[]>([]);
  const [roles, setRoles] = useState<Row[]>([]);
  // Capabilities, models and harnesses: what a chosen Agent really runs on.
  const [runtimes, setRuntimes] = useState<Map<string, Row>>(new Map());
  const [draft, setDraft] = useState<Row>();
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const saved = selection.configuration;
  const editable =
    (!canRequest ||
      ["query.configuration_index", "project.configuration.update"].every(
        canRequest,
      )) &&
    !selection.standard?.provenance?.overrides?.length;
  useEffect(() => {
    const c = new AbortController();
    const load = async () => {
      try {
        const current =
          saved?.data ??
          (await request(
            "query.configuration_defaults",
            { project_id: project.id, view: "selection" },
            { signal: c.signal, fresh: true },
          )) ??
          {};
        if (c.signal.aborted) return;
        setDraft(current);
        if (!canRequest || canRequest("query.configuration_index")) {
          const [agentRecords, roleRecords] = await Promise.all(
            ["agent", "role"].map((type) =>
              loadCatalog(request, project.id, false, type, false, c.signal),
            ),
          );
          const boundIds: string[] = Object.values(
            current.role_agent_bindings ?? {},
          );
          const allAgents = await withPinned(
            request,
            project.id,
            agentRecords,
            boundIds,
            c.signal,
          );
          if (!c.signal.aborted) {
            setAgents(allAgents);
            setRoles(roleRecords);
          }
          const [capabilities, models, harnesses] = await Promise.all(
            ["capability", "model", "harness"].map((type) =>
              loadCatalog(request, project.id, false, type, false, c.signal),
            ),
          );
          const allCapabilities = await withPinned(
            request,
            project.id,
            capabilities,
            allAgents
              .filter((agent) => boundIds.includes(agent.id))
              .map((agent) => agent.capability_ref),
            c.signal,
          );
          const used = [
            ...allCapabilities.filter((row) =>
              allAgents.some(
                (agent) =>
                  boundIds.includes(agent.id) &&
                  agent.capability_ref === row.id,
              ),
            ),
            ...Object.values<Row>(current.role_runtime_bindings ?? {}),
          ];
          const allRuntimes = await withPinned(
            request,
            project.id,
            [...allCapabilities, ...models, ...harnesses],
            used.flatMap((row) => [row.model_ref, row.harness_ref]),
            c.signal,
          );
          if (!c.signal.aborted)
            setRuntimes(new Map(allRuntimes.map((row) => [row.id, row])));
        }
      } catch (e) {
        if (!c.signal.aborted) setError(String(e));
      }
    };
    void load();
    return () => c.abort();
  }, [saved, request, canRequest, project.id]);
  const bindings: Record<string, string> = draft?.role_agent_bindings ?? {};
  const runtimeOf = (role: string, agent?: Row) => {
    const own = draft?.role_runtime_bindings?.[role] ?? {};
    const capability = runtimes.get(agent?.capability_ref);
    return ["model_ref", "harness_ref"]
      .map((key) => own[key] ?? capability?.[key])
      .map((id) => runtimes.get(id)?.name ?? id ?? "未知")
      .join(" · ");
  };
  async function save() {
    if (!draft || busy) return;
    setError("");
    setStatus("");
    setBusy(true);
    try {
      const payload: Row = {
        source_configuration_id: saved?.id ?? null,
        role_agent_bindings: bindings,
      };
      for (const key of [
        "standard_ref",
        "workflow_ref",
        "orchestration",
        "orchestrator_role_ref",
        "manager_turn_timeout_minutes",
        "harness_permission_ref",
        "sandbox_ref",
        "sandbox_permission_ref",
        "test_configuration",
        "role_runtime_bindings",
      ])
        if (draft[key] != null) payload[key] = draft[key];
      const applied = await request("project.configuration.update", {
        project_id: project.id,
        domain_epoch: epoch,
        target: project.id,
        expected_revision: project.revision,
        command_id: crypto.randomUUID(),
        payload,
      });
      const check = await request(
        "query.project_configuration",
        { project_id: project.id, view: "selection" },
        { fresh: true },
      );
      if (
        check.configuration?.id !== applied.id ||
        Object.entries(bindings).some(
          ([role, agent]) =>
            check.configuration?.data?.role_agent_bindings?.[role] !== agent,
        )
      )
        throw new Error("项目配置已发生变化，请刷新核对。");
      await refresh();
      setStatus("项目配置已保存，后续工作将使用此版本。");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  const mode = draft?.orchestration?.mode;
  return (
    <section className="panel">
      <div className="panel-heading">
        <h2>项目设置</h2>
        <button onClick={() => void refresh()} disabled={busy}>
          刷新配置
        </button>
      </div>
      <div style={{ padding: "0 20px 20px" }}>
        {error && <p role="alert">{error}</p>}
        {status && <p role="status">{status}</p>}
        {draft && (
          <>
            <p>
              {project.title} ·{" "}
              {saved
                ? `项目已采用配置 ${saved.id}`
                : "包默认配置，尚未保存到项目"}
            </p>
            <p>
              {draft.standard_ref ?? "尚未选择标准"}
              {draft.standard_ref ? (
                <>
                  {" "}
                  <ConfigurationLink
                    href={configurationHref(
                      { id: draft.standard_ref, type: "standard" },
                      project.id,
                    )}
                    label={`查看 ${draft.standard_ref}`}
                  />
                </>
              ) : null}{" "}
              · {draft.workflow_ref ?? "尚未选择入口流程"}
              {draft.workflow_ref ? (
                <>
                  {" "}
                  <ConfigurationLink
                    href={configurationHref(
                      { id: draft.workflow_ref, type: "workflow" },
                      project.id,
                    )}
                    label={`查看 ${draft.workflow_ref}`}
                  />
                </>
              ) : null}
            </p>
            {!!mode && (
              <label>
                调度方式
                <select
                  aria-label="调度方式"
                  value={mode}
                  disabled={!editable || busy || !draft.workflow_ref}
                  onChange={(e) =>
                    setDraft({
                      ...draft,
                      orchestration: { mode: e.target.value },
                    })
                  }
                >
                  {Object.entries(modes).map(([id, label]) => (
                    <option key={id} value={id}>
                      {label}
                    </option>
                  ))}
                </select>
              </label>
            )}
            <p className="muted">
              在「角色与代理」配置模型与能力，在这里选择每个岗位采用的 Agent
              版本。已启动的工作保留原配置，恢复它的团队主管时可以改用这里保存的模型。
            </p>
            <table>
              <thead>
                <tr>
                  <th>岗位</th>
                  <th>当前 Agent</th>
                  <th>模型与 Harness</th>
                </tr>
              </thead>
              <tbody>
                {Object.entries(bindings).map(([role, agent]) => {
                  const choices = agents.filter(
                    (a) =>
                      a.role_ref && identity(a.role_ref) === identity(role),
                  );
                  const roleRecord =
                    roles.find((r) => r.id === role) ??
                    roles.find((r) => identity(r.id) === identity(role));
                  const roleName = roleRecord?.name ?? "未命名岗位";
                  const selectedAgent = agents.find((a) => a.id === agent);
                  return (
                    <tr key={role}>
                      <td>
                        {roleName}{" "}
                        <ConfigurationLink
                          href={configurationHref(
                            roleRecord || { id: role, type: "role" },
                            project.id,
                          )}
                          label={`查看 ${roleName}`}
                        />
                      </td>
                      <td>
                        <select
                          aria-label={roleName + " Agent"}
                          value={agent}
                          disabled={busy || !editable}
                          onChange={(e) =>
                            setDraft({
                              ...draft,
                              role_agent_bindings: {
                                ...bindings,
                                [role]: e.target.value,
                              },
                            })
                          }
                        >
                          {!choices.some((a) => a.id === agent) && (
                            <option value={agent}>{agent}</option>
                          )}
                          {choices.map((a) => (
                            <option key={a.id} value={a.id}>
                              {a.name} · v{a.version}
                            </option>
                          ))}
                        </select>
                        {agent ? (
                          <>
                            {" "}
                            <ConfigurationLink
                              href={configurationHref(
                                selectedAgent || { id: agent, type: "agent" },
                                project.id,
                              )}
                              label={`查看 ${selectedAgent?.name || agent}`}
                            />
                          </>
                        ) : null}
                      </td>
                      <td>{runtimeOf(role, selectedAgent)}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            {editable && Object.keys(bindings).length > 0 ? (
              <button
                className="primary"
                disabled={busy}
                onClick={() => void save()}
              >
                保存项目配置
              </button>
            ) : (
              <p>当前入口只读，请在领域专用设置中调整。</p>
            )}
          </>
        )}
      </div>
    </section>
  );
}
