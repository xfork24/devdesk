import { useEffect, useState } from "react";
import { ActionButton, ActionForm, ActionSelect } from "../sdk/ActionFeedback";
import { useDomain } from "../sdk/context";
import { displayText } from "../sdk/display-text";
import type { Row } from "../sdk/rpc-types";
import { ConfigurationLink } from "./ConfigurationLink";
import { configurationHref } from "./configuration-links";
import { RevisionSelect } from "./configuration-ui";
import { loadTeamCatalog, withSelected } from "./team-settings-catalog";

const modes: Record<string, string> = {
  "agent-auto": "Agent 全自动调度",
  "agent-workflow": "工作流式 Agent 调度",
  rust: "Rust 自动调度",
  manual: "人工控制",
};
const CATALOG = "query.configuration_index";
const PREVIEW = "query.project_standard_preview";
const UPDATE = "project.configuration.update";
// Kept as saved: other pages own these.
const CARRIED = [
  "orchestration",
  "orchestrator_role_ref",
  "manager_turn_timeout_minutes",
  "harness_permission_ref",
  "sandbox_ref",
  "sandbox_permission_ref",
  "test_configuration",
  "role_runtime_bindings",
];

type Override = { source_ref: string; replacement_ref: string };
type Draft = { source: string; data: Row; overrides: Override[] };
/** What the Host resolved, and for which choice. */
type Resolved = { standard: string; overrides: Override[]; result: Row };
type Seat = { role: string; label: string; name: string; note?: string };

const identity = (ref: string) => ref.replace(/:\d+$/, "");
const ofKind = (kind: string) => (row: Row) => row.type === kind;
const agentFor = (role: string) => (row: Row) =>
  row.type === "agent" &&
  typeof row.role_ref === "string" &&
  identity(row.role_ref) === identity(role);

/** The posts a project staffs: what its Standard asks for, or what was already bound. */
function seatsOf(preview: Row | undefined, records: Row[], bindings: Row) {
  if (!preview)
    return Object.keys(bindings).map((role): Seat => {
      const record =
        records.find((row) => row.id === role) ??
        records.find((row) => identity(row.id) === identity(role));
      const name = record?.name ?? "未命名岗位";
      return { role, label: `${name} 的 Agent`, name };
    });
  const managers = new Map<string, Seat>();
  for (const row of preview.requirements.orchestration ?? []) {
    const known = managers.get(row.role_id);
    managers.set(row.role_id, {
      role: row.role_id,
      name: row.role_name,
      label: "编排 Agent",
      note: known ? `${known.note} / ${row.workflow_name}` : row.workflow_name,
    });
  }
  const steps = preview.requirements.roles
    .filter((row: Row) => !managers.has(row.role_id))
    .map((row: Row) => ({
      role: row.role_id,
      name: row.role.name,
      label: `${row.role.name} 的 Agent`,
    }));
  return [...managers.values(), ...steps] as Seat[];
}

// Choose the Standard, the workflow it starts and who works in it. A package grants
// write access explicitly, and only a saved selection is used to launch new work.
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
  const [records, setRecords] = useState<Row[]>([]);
  const [draft, setDraft] = useState<Draft>();
  const [resolved, setResolved] = useState<Resolved>();
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [previewError, setPreviewError] = useState("");
  const [busy, setBusy] = useState(false);
  const allowed = (method: string) => !canRequest || canRequest(method);
  const listed = allowed(CATALOG);
  const saved = selection.configuration;
  const savedOverrides = selection.standard?.provenance?.overrides;
  const data = draft?.data;
  const overrides = draft?.overrides;
  const standard = data?.standard_ref ?? "";
  // A package that does not declare the preview keeps the Standard it was given.
  const selectable = listed && allowed(PREVIEW);
  const editable =
    listed && allowed(UPDATE) && (selectable || !overrides?.length);

  useEffect(() => {
    const c = new AbortController();
    const load = async () => {
      const current =
        saved?.data ??
        (await request(
          "query.configuration_defaults",
          { project_id: project.id, view: "selection" },
          { signal: c.signal, fresh: true },
        )) ??
        {};
      if (c.signal.aborted) return;
      const source = saved?.id ?? "";
      // Rereading the same saved version keeps what is being changed.
      setDraft((old) =>
        old?.source === source
          ? old
          : { source, data: current, overrides: savedOverrides ?? [] },
      );
    };
    load().catch((e) => {
      if (!c.signal.aborted) setError(String(e));
    });
    return () => c.abort();
  }, [saved, savedOverrides, request, project.id]);
  useEffect(() => {
    if (!listed) return;
    const c = new AbortController();
    loadTeamCatalog(request, project.id, c.signal).then(
      (rows) => !c.signal.aborted && setRecords(rows),
      (e) => !c.signal.aborted && setError(String(e)),
    );
    return () => c.abort();
  }, [listed, request, project.id, epoch]);
  useEffect(() => {
    if (!records.length || !data) return;
    const c = new AbortController();
    withSelected(request, project.id, records, data, c.signal).then(
      (rows) => !c.signal.aborted && setRecords(rows),
      (e) => !c.signal.aborted && setError(String(e)),
    );
    return () => c.abort();
  }, [records, data, request, project.id]);
  const permission = data?.harness_permission_ref;
  useEffect(() => {
    setPreviewError("");
    if (!selectable || !standard || !overrides) return;
    const c = new AbortController();
    request(
      PREVIEW,
      {
        project_id: project.id,
        standard_ref: standard,
        standard_overrides: overrides,
        harness_permission_ref: permission || undefined,
        view: "summary",
      },
      { signal: c.signal },
    ).then(
      (result) =>
        !c.signal.aborted && setResolved({ standard, overrides, result }),
      (e) => !c.signal.aborted && setPreviewError(String(e)),
    );
    return () => c.abort();
  }, [selectable, standard, overrides, permission, request, project.id]);

  if (!draft || !data || !overrides)
    return (
      <section className="panel" aria-label="项目设置">
        <div className="panel-heading">
          <h2>项目设置</h2>
        </div>
        {error ? (
          <p role="alert">{displayText(error)}</p>
        ) : (
          <p role="status">正在读取项目设置…</p>
        )}
      </section>
    );

  // Another workflow in the same Standard keeps the page in place until it is resolved.
  const preview =
    resolved && resolved.standard === standard ? resolved.result : undefined;
  const settled = resolved?.overrides === overrides ? preview : undefined;
  const bindings: Record<string, string> = data.role_agent_bindings ?? {};
  const byId = new Map(records.map((row) => [row.id, row]));
  const change = (next: Partial<Omit<Draft, "source">>) => {
    setStatus("");
    setError("");
    setDraft({ ...draft, ...next });
  };
  const patch = (next: Row) => change({ data: { ...data, ...next } });
  // The Standard names its entry. Another workflow in its place is a project override.
  const entry: string = preview?.baseline?.default_workflow_ref ?? "";
  const replaced = overrides.find((item) => item.source_ref === entry);
  const others = overrides.filter((item) => item.source_ref !== entry);
  const seats = seatsOf(selectable ? preview : undefined, records, bindings);
  const runtimeOf = (role: string) => {
    const own = data.role_runtime_bindings?.[role] ?? {};
    const agent = byId.get(bindings[role] ?? "");
    const capability = byId.get(agent?.capability_ref);
    return ["model_ref", "harness_ref"]
      .map((key) => own[key] ?? capability?.[key])
      .map((id) => byId.get(id)?.name ?? id)
      .filter(Boolean)
      .join(" · ");
  };
  const link = (id: string, type: string) => (
    <ConfigurationLink
      href={configurationHref(byId.get(id) ?? { id, type }, project.id)}
      label={`查看 ${byId.get(id)?.name ?? id}`}
    />
  );
  const named = (id: string) => {
    const row = byId.get(id);
    return row ? `${displayText(row.name)} · v${row.version}` : id;
  };

  async function save() {
    if (busy || !data || !overrides) return;
    setError("");
    setStatus("");
    setBusy(true);
    try {
      const carried = Object.fromEntries(
        CARRIED.filter((key) => data[key] != null).map((key) => [
          key,
          data[key],
        ]),
      );
      const applied = await request(UPDATE, {
        project_id: project.id,
        domain_epoch: epoch,
        target: project.id,
        expected_revision: project.revision,
        command_id: crypto.randomUUID(),
        payload: {
          ...carried,
          source_configuration_id: saved?.id ?? null,
          role_agent_bindings: bindings,
          ...(standard
            ? { standard_ref: standard, standard_overrides: overrides }
            : data.workflow_ref && { workflow_ref: data.workflow_ref }),
          ...(settled && { standard_preview_hash: settled.preview_hash }),
        },
      });
      const check = (
        await request(
          "query.project_configuration",
          { project_id: project.id, view: "selection" },
          { fresh: true },
        )
      ).configuration;
      if (
        check?.id !== applied.id ||
        (standard && check.data.standard_ref !== standard) ||
        Object.entries(bindings).some(
          ([role, agent]) => check.data.role_agent_bindings?.[role] !== agent,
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

  const failure = error || previewError;
  return (
    <section className="panel" aria-label="项目设置">
      <div className="panel-heading">
        <div>
          <h2>项目设置</h2>
          <p>
            {displayText(project.title)} ·{" "}
            {saved
              ? `已保存第 ${saved.version} 版配置`
              : "正在使用领域包的默认配置，保存后固定到项目"}
          </p>
        </div>
        <ActionButton
          type="button"
          onClick={() => void refresh()}
          disabled={busy}
        >
          刷新配置
        </ActionButton>
      </div>
      <ActionForm
        className="team-settings"
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        <fieldset className="team-settings-fields" disabled={busy || !editable}>
          <h3>执行规范</h3>
          {selectable ? (
            <div className="team-settings-row">
              <RevisionSelect
                label="基础 Standard"
                records={records.filter(
                  (row) =>
                    row.type === "standard" &&
                    (row.id === standard || !row.archived),
                )}
                required
                value={standard}
                onChange={(standard_ref) =>
                  change({ data: { ...data, standard_ref }, overrides: [] })
                }
              />
              <RevisionSelect
                label="入口 Workflow"
                records={records.filter(ofKind("workflow"))}
                accepts={ofKind("workflow")}
                historyKind="workflow"
                required
                value={replaced?.replacement_ref ?? entry}
                onChange={(replacement_ref) =>
                  entry &&
                  change({
                    overrides:
                      !replacement_ref || replacement_ref === entry
                        ? others
                        : [...others, { source_ref: entry, replacement_ref }],
                  })
                }
              />
            </div>
          ) : (
            <p>
              {standard ? named(standard) : "尚未选择标准"}{" "}
              {standard && link(standard, "standard")} ·{" "}
              {data.workflow_ref
                ? named(data.workflow_ref)
                : "尚未选择入口流程"}{" "}
              {data.workflow_ref && link(data.workflow_ref, "workflow")}
            </p>
          )}
          {selectable && (
            <p className="muted">
              {replaced
                ? `项目用所选流程替换了 Standard 自带的入口 ${named(entry)}。`
                : "选择 Standard 后自动带出它的入口流程，也可以换成其他流程或版本。"}
              新的选择只用于之后启动的工作。
            </p>
          )}
          {others.length > 0 && (
            <ul className="team-settings-overrides" aria-label="其他项目覆盖">
              {others.map((item) => (
                <li key={item.source_ref}>
                  <span>
                    {named(item.source_ref)} → {named(item.replacement_ref)}
                  </span>
                  <ActionButton
                    type="button"
                    aria-label={`移除覆盖 ${item.source_ref}`}
                    onClick={() =>
                      change({
                        overrides: overrides.filter((other) => other !== item),
                      })
                    }
                  >
                    移除覆盖
                  </ActionButton>
                </li>
              ))}
            </ul>
          )}
          {!!data.orchestration?.mode && (
            <div className="team-settings-row">
              <label>
                <span className="configuration-field-title">默认调度模式</span>
                <ActionSelect
                  aria-label="默认调度模式"
                  value={data.orchestration.mode}
                  onChange={(event) =>
                    patch({ orchestration: { mode: event.target.value } })
                  }
                >
                  {Object.entries(modes).map(([id, label]) => (
                    <option key={id} value={id}>
                      {label}
                    </option>
                  ))}
                </ActionSelect>
              </label>
            </div>
          )}
          <h3>流程所需 Role → Agent</h3>
          <p className="muted">
            在「角色与代理」配置模型与能力，在这里为每个岗位选择
            Agent。已启动的工作保留原配置，恢复它的团队主管时可以改用这里保存的模型。
          </p>
          {selectable && standard && !preview && !previewError && (
            <p role="status">正在读取流程需要的岗位…</p>
          )}
          <div
            className="team-settings-row"
            role="group"
            aria-label="流程所需 Role → Agent"
          >
            {seats.map(({ role, label, name, note }) => (
              <div key={role}>
                <RevisionSelect
                  label={label}
                  records={records.filter(agentFor(role))}
                  accepts={agentFor(role)}
                  historyKind="agent"
                  required
                  value={bindings[role] ?? ""}
                  onChange={(agent) =>
                    patch({
                      role_agent_bindings: { ...bindings, [role]: agent },
                    })
                  }
                />
                <p className="muted">
                  {note && `${displayText(name)} · `}
                  {runtimeOf(role) || "未选择 Agent"} {link(role, "role")}
                </p>
              </div>
            ))}
          </div>
        </fieldset>
        {failure && (
          <p role="alert" className="error">
            {displayText(failure)}
          </p>
        )}
        {status && (
          <p role="status" className="notice">
            {status}
          </p>
        )}
        {editable && seats.length > 0 ? (
          <ActionButton
            className="primary"
            disabled={busy || (selectable && !!standard && !settled)}
          >
            保存项目配置
          </ActionButton>
        ) : (
          !editable && <p>当前入口只读，请在领域专用设置中调整。</p>
        )}
      </ActionForm>
    </section>
  );
}
