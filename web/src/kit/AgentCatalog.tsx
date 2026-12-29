import { DomainProvider } from "../sdk/context";
import { displayText } from "../sdk/display-text";
import {
  useReadRequest,
  ignoreCancelledRefresh,
} from "../sdk/use-read-request";
import { ActionButton, ActionForm, ActionSelect } from "../sdk/ActionFeedback";
import { useActionFeedback } from "../sdk/action-feedback";
import { ModelFields, type ModelProvider } from "./DshProviderSettings";
import {
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type ComponentProps,
  type ReactNode,
} from "react";
import { RoleManager } from "./RoleManager";
import { AgentTree } from "./AgentTree";
import { ConfigurationList } from "./ConfigurationList";
import { ConfigurationLink } from "./ConfigurationLink";
import { ConfigurationUsage } from "./ConfigurationUsage";
import { configurationHref } from "./configuration-links";
import {
  isAccountProvider,
  isOllamaProvider,
  modelProviderLabel,
  normalizeOllamaServiceAddress,
} from "./ollama-endpoint";
import { JsonField } from "./WorkflowDeliveries";
import { StandardManager } from "./StandardManager";
import { SpecLint } from "./SpecLint";
import { WorkflowSpecifications } from "./WorkflowSpecifications";
import { DeliverySpecPreview } from "./DeliveryContent";
import { isProjectRuntimeInstallation } from "./runtime-installations";
import {
  sourceContent,
  sourcePayload,
  latest,
  isEditingDraft,
  isPristineConfigurationDraft,
  loadCatalog,
  loadConfigurationRecord,
  mergeConfigurationRecords,
  templateSourceLabel,
  loadIntegrationRecords,
  useDraft,
  useGroupTab,
} from "./configuration-state";
import {
  MarkdownField,
  MarkdownPreview,
  ConfigurationFields,
  RevisionSelect,
} from "./configuration-ui";
import { RpcError, type Row, type Request } from "../sdk/rpc-types";
function isNotFoundError(error: unknown) {
  return error instanceof RpcError
    ? error.code === "not_found"
    : String(error).includes("not_found");
}
function clearRouteObject(id: string) {
  const params = new URLSearchParams(location.search);
  if (params.get("config_object") !== id) return;
  params.delete("config_object");
  const query = params.toString();
  history.replaceState(null, "", query ? `?${query}` : location.pathname);
}
const labels: Record<string, string> = {
  role: "Role",
  capability: "Capability",
  agent: "Agent",
  model: "Model",
  harness: "Harness",
  sandbox: "Sandbox",
  tool: "Tool",
  skill: "Skill",
  spec: "Spec",
  standard: "Standard",
  delivery_type: "Delivery",
};
const improvementTargets = [
  { value: "workflow", label: "Workflow" },
  { value: "skill", label: "Skill" },
  { value: "platform", label: "平台能力" },
] as const;
function sourceIdentity(reference: string) {
  return reference.replace(/:[1-9]\d*$/, "");
}

function capabilitiesForRole(records: Row[], roleRef: string) {
  const role = sourceIdentity(roleRef);
  const previouslyAssigned = new Set(
    records
      .filter(
        (row) =>
          row.type === "agent" &&
          row.role_ref &&
          row.capability_ref &&
          sourceIdentity(row.role_ref) === role,
      )
      .map((row) => sourceIdentity(row.capability_ref)),
  );
  return (capability: Row) =>
    !!role &&
    (capability.role_refs
      ? capability.role_refs.some(
          (reference: string) => sourceIdentity(reference) === role,
        )
      : previouslyAssigned.has(capability.definition_id));
}

function initial(kind: string): Row {
  switch (kind) {
    case "agent":
      return {
        role_ref: "",
        capability_ref: "",
      };
    case "capability":
      return {
        model_ref: "",
        harness_ref: "",
        tools: [],
        skills: [],
        spec_refs: [],
        role_refs: [],
      };
    case "model":
      return {
        provider: "openai",
        model: "",
        parameters: {},
        capabilities: [],
      };
    case "harness":
      return {
        provider: "codex",
        runtime_version: "",
        capabilities: [],
        model_providers: [],
      };
    case "sandbox":
      return {
        provider: "docker",
        runtime_version: "1",
        enforcement: "docker-worker/v1",
        platforms: ["linux/aarch64", "linux/x86_64"],
      };
    case "tool":
      return {
        qualified_name: "",
        implementation: "harness.native",
        input_schema: { type: "object" },
        output_schema: { type: "object" },
        capabilities: [],
      };
    case "delivery_type":
      return { format: "markdown", spec_refs: [], content_schema: null };
    case "spec":
      return { schema_version: 3, body: "", checks: [] };
    default:
      return { body: "" };
  }
}
export function AgentCatalog({
  request,
  project,
  installations,
  headingActions,
  group = "actors",
}: {
  request: Request;
  project?: Row;
  installations: Row[];
  headingActions?: ReactNode;
  group?: "actors" | "foundations" | "specifications";
}) {
  const kinds =
    group === "actors"
      ? ["role", "capability", "agent"]
      : group === "foundations"
        ? ["model", "harness"]
        : ["spec", "standard"];
  const [kind, setKind] = useGroupTab(group, kinds);
  const domain = useContext(DomainProvider);
  const [revision, setRevision] = useState(0);
  return (
    <>
      <section className="panel">
        <div className="panel-heading">
          <h2>
            {displayText(
              group === "actors"
                ? "角色与代理"
                : group === "foundations"
                  ? "基础组件"
                  : "规范",
            )}
          </h2>
          {headingActions}
          {domain?.isolated && (
            <ActionButton
              onClick={() =>
                domain.navigate({
                  view: "core",
                  params: { tab: "actors", config_tab: kind },
                })
              }
            >
              管理全局配置
            </ActionButton>
          )}
        </div>
        <div
          className="configuration-tabs"
          role="tablist"
          aria-label="配置类别"
        >
          {kinds.map((id) => (
            <ActionButton
              key={id}
              role="tab"
              aria-selected={id === kind}
              onClick={() => setKind(id)}
            >
              {displayText(labels[id])}
            </ActionButton>
          ))}
        </div>
      </section>
      {kind === "role" ? (
        <RoleManager
          key={`role:${project?.id}`}
          request={request}
          project={project}
          onChanged={() => setRevision((v) => v + 1)}
        />
      ) : kind === "standard" ? (
        <StandardManager request={request} project={project} />
      ) : (
        <ResourceEditor
          key={`${kind}:${project?.id}`}
          kind={kind}
          request={request}
          project={project}
          installations={installations}
          revision={revision}
        />
      )}
    </>
  );
}
/** Agents are many per role, so they list as a tree; other kinds as a flat list. */
function RecordList({
  kind,
  records,
  ...props
}: Omit<ComponentProps<typeof ConfigurationList>, "records"> & {
  kind: string;
  records: Row[];
}) {
  const rows = latest(records.filter((row) => row.type === kind));
  return kind === "agent" ? (
    <AgentTree records={records} agents={rows} {...props} />
  ) : (
    <ConfigurationList records={rows} {...props} />
  );
}

function draftForRecord(kind: string, row: Row) {
  let value = sourceContent(row);
  if (kind === "agent") {
    value = {
      ...value,
      role_ref: value.role_ref || "",
      capability_ref: value.capability_ref || "",
    };
  }
  return {
    selected: row.id,
    name: row.name,
    scope: row.scope === "global" ? "global" : "project",
    data: value,
    editing: false,
  };
}

export function ResourceEditor({
  kind,
  request: parentRequest,
  project,
  installations,
  revision,
  additionalEditor,
  detailFooter,
}: {
  kind: string;
  request: Request;
  project?: Row;
  installations: Row[];
  revision: number;
  additionalEditor?: { label: string; content: ReactNode };
  detailFooter?: (record: Row | undefined) => ReactNode;
}) {
  const request = useReadRequest(parentRequest);
  const isolated = useContext(DomainProvider)?.isolated;
  const [showAdditionalEditor, setShowAdditionalEditor] = useState(false);
  const {
    error,
    setError,
    message,
    setMessage,
    capture: captureFeedback,
    beginFeedback,
    endFeedback,
  } = useActionFeedback();

  const [providers, setProviders] = useState<ModelProvider[]>([]);
  const [records, setRecords] = useState<Row[]>([]),
    [busy, setBusy] = useState(false),
    [integrations, setIntegrations] = useState<Row[]>([]);
  const [draft, setDraft] = useDraft<{
    selected: string;
    name: string;
    scope: string;
    data: Row;
    editing?: boolean;
  }>(
    `devdesk:source-flat-v1:resource:${project?.id || "global"}:${kind}`,
    () => ({ selected: "", name: "", scope: "global", data: initial(kind) }),
  );
  const selectedRef = useRef(draft.selected);
  selectedRef.current = draft.selected;
  const recordsRef = useRef(records);
  recordsRef.current = records;
  const choice = useRef<AbortController | null>(null);
  useEffect(() => () => choice.current?.abort(), []);
  const fallbackFor = useCallback(
    (missingId: string) => {
      const candidates = latest(
        recordsRef.current.filter((r) => r.type === kind && r.id !== missingId),
      );
      const identity = sourceIdentity(missingId);
      return (
        candidates.find((r) => r.definition_id === identity) || candidates[0]
      );
    },
    [kind],
  );
  const load = useCallback(async () => {
    const [records, modelProviders, integrationResources] = await Promise.all([
      loadCatalog(request, project?.id, ["harness", "sandbox"].includes(kind)),
      request("query.model_providers"),
      ["capability", "agent", "skill"].includes(kind)
        ? loadIntegrationRecords(request, project?.id)
        : Promise.resolve([]),
    ]);
    // Index refreshes can finish after a targeted detail read. Immutable source
    // details with the same hash remain valid; do not replace them with an
    // index-only row and lose a completed hydration effect.
    setRecords((current) => {
      const refreshed = records.map((row) => {
        const detail = current.find(
          (item) =>
            item.id === row.id &&
            !item._index &&
            item.content_hash === row.content_hash,
        );
        return row._index && detail
          ? { ...detail, ...row, data: detail.data, _index: undefined }
          : row;
      });
      // A restored historical revision can hydrate before the head-only index.
      // Retain it even if both reads settle before React commits a render.
      const selected = current.find(
        (row) => row.id === selectedRef.current && !row._index,
      );
      return selected && !refreshed.some((row) => row.id === selected.id)
        ? [...refreshed, selected]
        : refreshed;
    });
    setIntegrations(integrationResources);
    setProviders(modelProviders.providers || []);
    if (kind === "tool")
      setDraft((current) =>
        current.data.implementation === "experience.lookup"
          ? { selected: "", name: "", scope: "global", data: initial(kind) }
          : current,
      );
  }, [request, project?.id, kind, setDraft]);
  useEffect(() => {
    let active = true;
    void load().catch((e) => {
      if (active) setError(String(e));
    });
    return () => {
      active = false;
    };
  }, [load, revision, setError]);
  const old = records.find((r) => r.id === draft.selected),
    data = draft.data;
  const detailRefs = JSON.stringify([
    ...new Set([
      ...(draft.selected && (!old || old._index) ? [draft.selected] : []),
      ...(kind === "agent" &&
      data.role_ref &&
      (!records.find((r) => r.id === data.role_ref) ||
        records.find((r) => r.id === data.role_ref)?._index)
        ? [data.role_ref]
        : []),
      ...(kind === "agent" &&
      data.capability_ref &&
      !records.some((r) => r.id === data.capability_ref)
        ? [data.capability_ref]
        : []),
      ...(kind === "capability"
        ? [data.model_ref, data.harness_ref].filter(
            (id) => id && !records.some((r) => r.id === id),
          )
        : []),
    ]),
  ]);
  const projectInstallations = installations.filter(
    (r) => r.key?.provider === data.provider && isProjectRuntimeInstallation(r),
  );
  const patch = (value: Row) => {
    choice.current?.abort();
    setDraft((current) => ({
      ...current,
      data: { ...current.data, ...value },
    }));
  };
  const options = (family: string) => records.filter((r) => r.type === family);
  const select = (
    label: string,
    family: string,
    key: string,
    multiple = false,
    required = false,
  ) => {
    const props = {
      label,
      records: options(family),
      historyKind: family,
      required,
    };
    const value = data[key] || (multiple ? [] : "");
    const onChange = (value: string | string[]) => {
      captureFeedback();
      patch({ [key]: value });
    };
    return multiple ? (
      <RevisionSelect {...props} multiple value={value} onChange={onChange} />
    ) : (
      <RevisionSelect {...props} value={value} onChange={onChange} />
    );
  };
  const field = (label: string, key: string, required = false) => (
    <label>
      {displayText(label)}
      <input
        required={required}
        value={data[key] || ""}
        onChange={(e) => {
          captureFeedback();
          return patch({ [key]: e.target.value });
        }}
      />
    </label>
  );
  const choose = useCallback(
    async (row: Row, allowFallback = true) => {
      choice.current?.abort();
      const controller = new AbortController();
      choice.current = controller;
      try {
        row = await loadConfigurationRecord(
          request,
          row,
          project?.id,
          controller.signal,
        );
        // A legacy instance URL may not be in the bounded source index. Resolve
        // its definition after the targeted read rather than retaining a draft
        // for an unrelated Agent from the previous page.
        if (kind === "agent" && row.type === "agent_instance") {
          row = await loadConfigurationRecord(
            request,
            { id: row.data.agent_revision_id, type: "agent", _index: true },
            project?.id,
            controller.signal,
          );
        }
        if (controller.signal.aborted || row.type !== kind) return;
        setRecords((rows) => mergeConfigurationRecords(rows, [row]));
        setShowAdditionalEditor(false);
        setDraft(draftForRecord(kind, row));
        setError("");
        const params = new URLSearchParams(location.search);
        params.set("config_object", row.id);
        history.replaceState(null, "", `?${params}`);
        setMessage("");
      } catch (error) {
        if (controller.signal.aborted) return;
        if (isNotFoundError(error)) {
          clearRouteObject(row.id);
          setError("");
          const fallback = allowFallback ? fallbackFor(row.id) : undefined;
          if (fallback) {
            void choose(fallback, false);
          } else {
            setDraft({
              selected: "",
              name: "",
              scope: "global",
              data: initial(kind),
            });
          }
          return;
        }
        setError(String(error));
      }
    },
    [kind, setDraft, setMessage, request, project?.id, setError, fallbackFor],
  );
  useEffect(() => {
    const refs: string[] = JSON.parse(detailRefs);
    if (!refs.length) return;
    const controller = new AbortController();
    void Promise.allSettled(
      refs.map((id) =>
        loadConfigurationRecord(
          request,
          { id, _index: true },
          project?.id,
          controller.signal,
        ),
      ),
    ).then((results) => {
      if (controller.signal.aborted) return;
      const loaded: Row[] = [];
      const missing = new Set<string>();
      const otherErrors: unknown[] = [];
      results.forEach((result, index) => {
        if (result.status === "fulfilled") {
          loaded.push(result.value);
        } else if (isNotFoundError(result.reason)) {
          missing.add(refs[index]);
        } else if (!(
          result.reason instanceof Error && result.reason.name === "AbortError"
        )) {
          otherErrors.push(result.reason);
        }
      });
      if (loaded.length)
        setRecords((current) => mergeConfigurationRecords(current, loaded));
      if (otherErrors.length) setError(String(otherErrors[0]));
      if (missing.size) {
        if (!otherErrors.length) setError("");
        const missingSelected = selectedRef.current;
        if (missingSelected && missing.has(missingSelected)) {
          clearRouteObject(missingSelected);
          const fallback = fallbackFor(missingSelected);
          if (fallback) {
            void choose(fallback, false);
          } else {
            setDraft({
              selected: "",
              name: "",
              scope: "global",
              data: initial(kind),
            });
          }
        } else {
          setDraft((current) => {
            const next = { ...current.data };
            let changed = false;
            for (const key of [
              "role_ref",
              "capability_ref",
              "rsi_agent_ref",
              "model_ref",
              "harness_ref",
            ]) {
              if (typeof next[key] === "string" && missing.has(next[key])) {
                next[key] = "";
                changed = true;
              }
            }
            return changed ? { ...current, data: next } : current;
          });
        }
      }
    });
    return () => controller.abort();
  }, [
    detailRefs,
    request,
    project?.id,
    setError,
    fallbackFor,
    choose,
    setDraft,
    kind,
  ]);
  const routeConsumed = useRef(false);
  useEffect(() => {
    if (routeConsumed.current || !records.length) return;
    const selected = new URLSearchParams(location.search).get("config_object");
    routeConsumed.current = true;
    if (selected) {
      const instance = records.find(
        (r) => r.id === selected && r.type === "agent_instance",
      );
      const revision =
        kind === "agent" && instance
          ? instance.data.agent_revision_id
          : selected;
      const row = records.find((r) => r.id === revision && r.type === kind) || {
        id: revision,
        type: kind,
        _index: true,
      };
      if (row) {
        if (draft.selected !== row.id) choose(row);
      }
    }
  }, [records, kind, draft, choose]);
  useEffect(() => {
    if (!old || old._index) return;
    if (new URLSearchParams(location.search).get("config_object") === old.id)
      return;
    if (
      !isPristineConfigurationDraft(
        { ...draft, editing: draft.editing ?? false },
        draftForRecord(kind, old),
      )
    )
      return;
    const head = latest(records.filter((row) => row.type === kind)).find(
      (row) => row.definition_id === old.definition_id,
    );
    if (head && head.id !== old.id && head.version > old.version)
      void choose(head);
  }, [old, draft, kind, records, choose]);
  async function save(remove = false) {
    captureFeedback();

    beginFeedback();
    setBusy(true);
    setError("");
    try {
      const payload = structuredClone(data);
      if (kind === "model" && isOllamaProvider(payload.provider))
        payload.endpoint = normalizeOllamaServiceAddress(
          payload.endpoint ||
            providers.find((provider) => provider.id === payload.provider)
              ?.endpoint ||
            "",
        );
      if (kind === "model" && !payload.model)
        throw new Error("请先从模型目录中选择模型标识");
      if (kind === "agent") {
        delete payload.instructions;
        if (payload.rsi?.mode !== "custom") delete payload.rsi_agent_ref;
        if (!payload.rsi) delete payload.rsi;
      }
      if (kind === "tool") {
        if (payload.implementation === "harness.native") {
          // Native contracts belong to the Harness; keep existing metadata for history.
          payload.input_schema = old?.data.input_schema ?? { type: "object" };
          payload.output_schema = old?.data.output_schema ?? { type: "object" };
        } else {
          if (payload.input_text !== undefined)
            payload.input_schema = JSON.parse(payload.input_text);
          if (payload.output_text !== undefined)
            payload.output_schema = JSON.parse(payload.output_text);
        }
        delete payload.input_text;
        delete payload.output_text;
      }
      const row = await request(
        remove
          ? "configuration.retire"
          : `${kind}.${old ? "revise" : "create"}`,
        {
          project_id: project?.id,
          command_id: crypto.randomUUID(),
          target: old?.id,
          expected_revision: old?.revision,
          payload: remove
            ? { reason: "用户删除定义" }
            : {
                name: draft.name,
                scope:
                  draft.scope === "project"
                    ? `project:${project!.id}`
                    : "global",
                ...sourcePayload(kind, payload),
              },
        },
      );
      if (remove)
        setDraft({
          selected: "",
          name: "",
          scope: "global",
          data: initial(kind),
        });
      else {
        setDraft((current) => ({
          ...current,
          selected: row.id,
          editing: false,
        }));
        const params = new URLSearchParams(location.search);
        params.set("config_object", row.id);
        history.replaceState(null, "", `?${params}`);
      }
      await load().catch(ignoreCancelledRefresh);
      setMessage(
        remove ? "已停用；历史保留。" : "新修订已保存，已有使用方保持原引用。",
      );
    } catch (e) {
      setError(String(e));
    } finally {
      endFeedback();
      setBusy(false);
    }
  }
  const viewing =
    !!isolated ||
    !isEditingDraft(
      draft,
      old && !old._index ? draftForRecord(kind, old) : undefined,
    );
  const role = records.find((r) => r.id === data.role_ref),
    capability = records.find((r) => r.id === data.capability_ref);
  const acceptsCapability =
    kind === "agent"
      ? capabilitiesForRole(records, data.role_ref || "")
      : () => false;
  const selectedCapability =
    capability && acceptsCapability(capability) ? capability : undefined;
  const model = records.find((r) => r.id === data.model_ref),
    harness = records.find((r) => r.id === data.harness_ref);
  const modelFamilies = new Map<string, ModelProvider>();
  if (kind === "model") {
    for (const provider of providers) {
      const family = provider.model_family || provider.id;
      if (!modelFamilies.has(family) || family === provider.id)
        modelFamilies.set(family, provider);
      if (data.provider === provider.id && provider.id !== family)
        modelFamilies.set(provider.id, provider);
    }
  }
  const actions = !isolated && (
    <div className="actions">
      {viewing ? (
        <ActionButton
          key="edit"
          type="button"
          className="primary"
          disabled={busy || !old}
          onClick={() => {
            captureFeedback();
            setDraft((current) => ({ ...current, editing: true }));
          }}
        >
          {displayText(`编辑 ${labels[kind]}`)}
        </ActionButton>
      ) : (
        <>
          <ActionButton
            className="primary"
            disabled={
              busy ||
              !draft.name.trim() ||
              (["skill", "spec"].includes(kind) && !data.body?.trim()) ||
              (kind === "delivery_type" && !data.spec_refs?.length)
            }
          >
            {displayText(
              old ? `保存 ${labels[kind]} 新版本` : `创建 ${labels[kind]}`,
            )}
          </ActionButton>
          {old && (
            <ActionButton
              type="button"
              disabled={busy}
              onClick={() => {
                captureFeedback();
                void choose(old);
              }}
            >
              取消编辑
            </ActionButton>
          )}
        </>
      )}
      <>
        <ActionButton
          type="button"
          disabled={busy || !old}
          onClick={() => {
            captureFeedback();
            return void save(true);
          }}
        >
          删除 {displayText(labels[kind])}
        </ActionButton>
        {kind === "skill" && old && (
          <ActionButton
            type="button"
            disabled={busy}
            onClick={async () => {
              captureFeedback();

              beginFeedback();
              setBusy(true);
              setError("");
              try {
                const pkg = await request("skill.export", {
                  id: old.id,
                  project_id: project?.id,
                });
                const row = await request("skill.import", {
                  project_id: project?.id,
                  command_id: crypto.randomUUID(),
                  payload: {
                    name: `${old.name} · 副本`,
                    scope: old.scope,
                    package: pkg,
                  },
                });
                await load().catch(ignoreCancelledRefresh);
                choose(row);
                setMessage("Skill 已复制，材料和工具依赖保留。");
              } catch (e) {
                setError(String(e));
              } finally {
                endFeedback();
                setBusy(false);
              }
            }}
          >
            复制 Skill
          </ActionButton>
        )}
      </>
    </div>
  );
  return (
    <section className="panel" aria-label={displayText(`${labels[kind]} 管理`)}>
      <div className="panel-heading">
        <div>
          <h2>{displayText(labels[kind])} 管理</h2>
          {templateSourceLabel(old) && (
            <span className="muted">
              {displayText(templateSourceLabel(old))}
            </span>
          )}
          <p>
            {displayText(
              kind === "agent"
                ? "给一个 Role 与一个 Capability 的组合命名。"
                : kind === "capability"
                  ? "选择可复用的 Model、Harness、Tools 和 Skills。"
                  : "修订独立保存，修改后由使用方显式采用。",
            )}
          </p>
        </div>
      </div>
      <div className="configuration-layout">
        <RecordList
          kind={kind}
          records={records}
          selectedId={showAdditionalEditor ? undefined : draft.selected}
          ready={records.length > 0}
          autoSelectFirst={
            !showAdditionalEditor &&
            !new URLSearchParams(location.search).has("config_object") &&
            isPristineConfigurationDraft(draft, {
              selected: "",
              name: "",
              scope: "global",
              data: initial(kind),
            })
          }
          onSelect={(row) => {
            captureFeedback();
            routeConsumed.current = true;
            return choose(row);
          }}
          newAction={
            isolated
              ? undefined
              : {
                  label: `新建 ${labels[kind]}`,
                  selected: !draft.selected && !showAdditionalEditor,
                  onClick: () => {
                    captureFeedback();

                    setShowAdditionalEditor(false);
                    routeConsumed.current = true;
                    choice.current?.abort();
                    const params = new URLSearchParams(location.search);
                    params.delete("config_object");
                    history.replaceState(null, "", `?${params}`);
                    setDraft({
                      selected: "",
                      name: "",
                      scope: "global",
                      data: initial(kind),
                    });
                  },
                }
          }
          actions={
            !isolated &&
            additionalEditor && (
              <ActionButton
                className={showAdditionalEditor ? "selected" : ""}
                onClick={() => {
                  routeConsumed.current = true;
                  choice.current?.abort();
                  setShowAdditionalEditor(true);
                  setError("");
                  setMessage("");
                }}
              >
                {displayText(additionalEditor.label)}
              </ActionButton>
            )
          }
        />
        {additionalEditor && (
          <div hidden={!showAdditionalEditor}>
            {displayText(additionalEditor.content)}
          </div>
        )}
        <ActionForm
          hidden={showAdditionalEditor}
          className={
            ["agent", "capability"].includes(kind)
              ? "actor-configuration-form"
              : undefined
          }
          onSubmit={(e) => {
            captureFeedback();

            e.preventDefault();
            if (!isolated) void save();
          }}
        >
          {old && ["harness", "sandbox"].includes(kind) && (
            <div className="form-grid">
              <RevisionSelect
                label={labels[kind]}
                showReferenceLinks={false}
                records={records.filter(
                  (r) =>
                    r.type === kind && r.definition_id === old.definition_id,
                )}
                value={old.id}
                onChange={(id) => {
                  const record = records.find((r) => r.id === id);
                  void choose(record || { id, type: kind, _index: true });
                }}
              />
            </div>
          )}
          {viewing && actions}
          <ConfigurationFields viewing={viewing}>
            <label>
              名称
              <input
                required
                value={draft.name}
                onChange={(e) => {
                  captureFeedback();
                  choice.current?.abort();
                  return setDraft({ ...draft, name: e.target.value });
                }}
              />
            </label>
            <label>
              定义范围
              <ActionSelect
                disabled={!!old}
                value={draft.scope}
                onChange={(e) => {
                  captureFeedback();
                  choice.current?.abort();
                  return setDraft({ ...draft, scope: e.target.value });
                }}
              >
                <option value="global">Global</option>
                {project && <option value="project">当前项目</option>}
              </ActionSelect>
            </label>
            {kind === "agent" && (
              <>
                <RevisionSelect
                  label="Role 精确版本"
                  records={options("role")}
                  value={data.role_ref || ""}
                  required
                  onChange={(roleRef) => {
                    captureFeedback();
                    const keepCapability =
                      capability &&
                      capabilitiesForRole(records, roleRef)(capability);
                    patch({
                      role_ref: roleRef,
                      capability_ref: keepCapability ? capability.id : "",
                      rsi_agent_ref: undefined,
                    });
                  }}
                />
                <RevisionSelect
                  label="Capability 精确版本"
                  historyKind="capability"
                  records={options("capability").filter(acceptsCapability)}
                  accepts={acceptsCapability}
                  value={selectedCapability?.id || ""}
                  required
                  onChange={(value) => {
                    captureFeedback();
                    patch({ capability_ref: value });
                  }}
                />
                <label>
                  自我改进方式
                  <ActionSelect
                    value={data.rsi?.mode ?? "inherit"}
                    onChange={(event) => {
                      captureFeedback();
                      const mode = event.target.value;
                      patch({
                        rsi: mode === "inherit" ? undefined : { mode },
                        rsi_agent_ref: undefined,
                      });
                    }}
                  >
                    <option value="inherit">继承内核（默认）</option>
                    <option value="custom">自定义 RSI Agent</option>
                    <option value="disabled">关闭自我改进</option>
                  </ActionSelect>
                </label>
                {data.rsi?.mode === "custom" && (
                  <>
                    <RevisionSelect
                      label="同岗 RSI Agent 精确版本"
                      records={options("agent").filter(
                        (r) =>
                          r.id !== draft.selected &&
                          (!r.role_ref || r.role_ref === data.role_ref),
                      )}
                      value={data.rsi_agent_ref ?? ""}
                      required
                      onChange={(value) => {
                        captureFeedback();
                        patch({ rsi_agent_ref: value });
                      }}
                    />
                    <label>
                      改进运行配置
                      <ActionSelect
                        value={data.rsi.runtime ?? "self"}
                        onChange={(event) => {
                          captureFeedback();
                          patch({
                            rsi: {
                              mode: "custom",
                              runtime: event.target.value,
                            },
                          });
                        }}
                      >
                        <option value="self">使用本人 Model 和 Harness</option>
                        <option value="delegate">
                          委托改进，使用受托 Agent 的配置
                        </option>
                      </ActionSelect>
                    </label>
                  </>
                )}
                <p className="muted full-width">
                  {data.rsi?.mode === "disabled"
                    ? "保留已有执行和历史记录，停止新改进。"
                    : "个人工作方法按项目授权和验收结果采用。修改共享 Skill、流程或平台需另行授权。"}
                </p>
                {role && (
                  <div className="notice actor-role-summary">
                    <strong>
                      {displayText(role.name)}{" "}
                      <ConfigurationLink
                        href={configurationHref(role, project?.id)}
                        label={`查看 ${role.name}`}
                      />
                    </strong>
                    <MarkdownPreview text={role.data.instructions} />
                  </div>
                )}
                {selectedCapability &&
                  (() => {
                    const capModel = records.find(
                      (r) => r.id === selectedCapability.model_ref,
                    );
                    const capHarness = records.find(
                      (r) => r.id === selectedCapability.harness_ref,
                    );
                    return (
                      <div className="notice">
                        Model：
                        {displayText(capModel?.name || "固定修订")}
                        {selectedCapability.model_ref ? (
                          <>
                            {" "}
                            <ConfigurationLink
                              href={configurationHref(
                                capModel || {
                                  id: selectedCapability.model_ref,
                                  type: "model",
                                },
                                project?.id,
                              )}
                              label={`查看 ${capModel?.name || "Model"}`}
                            />
                          </>
                        ) : null}{" "}
                        · Harness：
                        {displayText(capHarness?.name || "固定修订")}
                        {selectedCapability.harness_ref ? (
                          <>
                            {" "}
                            <ConfigurationLink
                              href={configurationHref(
                                capHarness || {
                                  id: selectedCapability.harness_ref,
                                  type: "harness",
                                },
                                project?.id,
                              )}
                              label={`查看 ${capHarness?.name || "Harness"}`}
                            />
                          </>
                        ) : null}{" "}
                        · Tools {displayText(selectedCapability.tools.length)} ·
                        Skills {displayText(selectedCapability.skills.length)} ·
                        Specs{" "}
                        {displayText(selectedCapability.spec_refs?.length || 0)}
                      </div>
                    );
                  })()}
                <p className="muted full-width">
                  职责来自 Role，方法与工具来自 Capability；本次权限 Profile由
                  Permission 单独管理。
                </p>
              </>
            )}
            {kind === "capability" && (
              <>
                {select("适用 Role", "role", "role_refs", true)}
                {select("Model 精确版本", "model", "model_ref", false, true)}
                {select(
                  "Harness 精确版本",
                  "harness",
                  "harness_ref",
                  false,
                  true,
                )}
                {select("Tool 精确版本", "tool", "tools", true, true)}
                {select("Skill 精确版本", "skill", "skills", true)}
                {select("Spec 精确版本", "spec", "spec_refs", true)}
                <fieldset className="full-width">
                  <legend>可提出的改进方案</legend>
                  {viewing && !data.improvement?.targets?.length && (
                    <p className="muted">不提出改进方案</p>
                  )}
                  {improvementTargets.map(({ value, label }) => {
                    const targets: string[] = data.improvement?.targets ?? [];
                    if (viewing && !targets.includes(value)) return null;
                    return (
                      <label key={value}>
                        <input
                          type="checkbox"
                          checked={targets.includes(value)}
                          onChange={(event) => {
                            captureFeedback();
                            const next = event.target.checked
                              ? [...targets, value]
                              : targets.filter((target) => target !== value);
                            patch({
                              improvement: next.length
                                ? { schema_version: 1, targets: next }
                                : undefined,
                            });
                          }}
                        />
                        {label}
                      </label>
                    );
                  })}
                  <p className="muted">
                    勾选后，使用本配置的 Agent
                    可以为所列对象提出改进方案，实际启用与可改范围由项目策略决定。
                    不勾选时，Agent 自己的工作方法仍按它的“自我改进方式”改进。
                  </p>
                </fieldset>
                {(data.skills || []).map((id: string) => {
                  const pkg = integrations.find(
                    (r) => r.type === "skill_package" && r.definition_id === id,
                  );
                  if (!pkg) return null;
                  const missing = (pkg.data.requires_tools || []).filter(
                    (id: string) =>
                      !(data.tools || []).some(
                        (tool: string) =>
                          tool === id ||
                          records.find((r) => r.id === tool)?.definition_id ===
                            id,
                      ),
                  );
                  return (
                    <p key={id} className={missing.length ? "error" : "notice"}>
                      {displayText(records.find((r) => r.id === id)?.name)}：
                      {displayText(
                        missing.length
                          ? `缺少工具依赖 ${missing.join(", ")}`
                          : "工具依赖已满足",
                      )}
                    </p>
                  );
                })}
                {(data.tools || []).filter(
                  (id: string) =>
                    typeof records.find((r) => r.id === id)?.data
                      .integration_ref === "string",
                ).length > 0 && (
                  <p>
                    外部工具还需要项目选择接入绑定；保存 Capability
                    不会自动授权账户。
                    <a href="?tab=components&config_tab=http">管理工具接入</a>
                  </p>
                )}

                {model && harness && (
                  <p className="notice">
                    {harness.model_providers?.length &&
                    !harness.model_providers.some((ref: string) =>
                      providers.some(
                        (p) =>
                          p.reference === ref &&
                          (p.id === model.data.provider ||
                            p.model_family === model.data.provider),
                      ),
                    ) ? (
                      "此 Harness 不支持选定模型后端，保存时会拒绝。"
                    ) : (
                      <>
                        {displayText(model.name)}{" "}
                        <ConfigurationLink
                          href={configurationHref(model, project?.id)}
                          label={`查看 ${model.name}`}
                        />{" "}
                        / {displayText(harness.name)}{" "}
                        <ConfigurationLink
                          href={configurationHref(harness, project?.id)}
                          label={`查看 ${harness.name}`}
                        />
                      </>
                    )}
                  </p>
                )}
              </>
            )}
            {kind === "model" && (
              <>
                <label>
                  模型后端
                  <ActionSelect
                    aria-label="模型后端"
                    value={data.provider}
                    onChange={(e) => {
                      captureFeedback();
                      return patch({
                        provider: e.target.value,
                        parameters: {},
                        endpoint: undefined,
                        context_window: undefined,
                        max_output_tokens: undefined,
                        model: "",
                      });
                    }}
                  >
                    {[...modelFamilies].map(([family, p]) => (
                      <option key={family} value={family}>
                        {displayText(modelProviderLabel(p))}
                      </option>
                    ))}
                  </ActionSelect>
                </label>
                <ModelFields
                  key={data.provider}
                  request={request}
                  data={{ ...data, provider: String(data.provider) }}
                  patch={patch}
                  providers={providers}
                  parameters={
                    isAccountProvider(data.provider, providers) ? (
                      <label>
                        推理强度
                        <ActionSelect
                          value={data.parameters?.reasoning_effort || ""}
                          onChange={(e) => {
                            captureFeedback();
                            return patch({
                              parameters: e.target.value
                                ? { reasoning_effort: e.target.value }
                                : {},
                            });
                          }}
                        >
                          <option value="">模型默认</option>
                          {[
                            ...(data.provider === "openai" ? ["minimal"] : []),
                            "low",
                            "medium",
                            "high",
                            "xhigh",
                            "max",
                          ].map((v) => (
                            <option key={v} value={v}>
                              {displayText(v)}
                            </option>
                          ))}
                        </ActionSelect>
                      </label>
                    ) : (
                      <label>
                        最大输出 Tokens
                        <input
                          type="number"
                          min={data.provider === "deepseek" ? 1024 : 1}
                          max={data.max_output_tokens || 1000000}
                          value={data.parameters?.max_tokens || ""}
                          onChange={(e) => {
                            captureFeedback();
                            return patch({
                              parameters: e.target.value
                                ? { max_tokens: Number(e.target.value) }
                                : {},
                            });
                          }}
                        />
                      </label>
                    )
                  }
                />
              </>
            )}
            {kind === "sandbox" && (
              <>
                <label>
                  Sandbox 后端
                  <ActionSelect
                    aria-label="Sandbox 后端"
                    value={data.provider}
                    onChange={(e) => patch({ provider: e.target.value })}
                  >
                    <option value="docker">Docker</option>
                  </ActionSelect>
                </label>
                {field("Sandbox 运行版本", "runtime_version", true)}
                {field("Sandbox 执行合同", "enforcement", true)}
                <JsonField
                  label="Docker 基础环境与构建"
                  value={data.build || {}}
                  onChange={(build) => patch({ build })}
                />
                <label>
                  支持平台
                  <ActionSelect
                    aria-label="支持平台"
                    multiple
                    required
                    value={data.platforms || []}
                    onChange={(e) =>
                      patch({
                        platforms: Array.from(
                          e.target.selectedOptions,
                          (option) => option.value,
                        ),
                      })
                    }
                  >
                    <option value="linux/aarch64">linux/aarch64</option>
                    <option value="linux/x86_64">linux/x86_64</option>
                  </ActionSelect>
                </label>
              </>
            )}
            {kind === "harness" && (
              <>
                <label>
                  运行时后端
                  <ActionSelect
                    value={data.provider}
                    onChange={(e) => {
                      captureFeedback();
                      return patch({
                        provider: e.target.value,
                        runtime_version: "",
                        installation: {},
                        model_providers: providers
                          .filter((p) => p.harness === e.target.value)
                          .map((p) => p.reference),
                      });
                    }}
                  >
                    <option value="codex">Codex</option>
                    <option value="dsh">DSH</option>
                    {(
                      [
                        ["pi", "Pi"],
                        ["opencode", "OpenCode"],
                        ["mcode", "MCode"],
                        ["zcode", "ZCode"],
                        ["claude_code", "Claude Code"],
                      ] as const
                    ).map(([id, label]) =>
                      providers.some((item) => item.harness === id) ? (
                        <option key={id} value={id}>
                          {label}
                        </option>
                      ) : null,
                    )}
                  </ActionSelect>
                </label>
                {field("Harness 发行版本", "runtime_version", true)}
                <JsonField
                  label="Harness 安装与登录组件"
                  value={data.installation || {}}
                  onChange={(installation) => patch({ installation })}
                />
                <fieldset className="model-provider-options">
                  <legend>支持的模型服务商</legend>
                  {providers
                    .filter(
                      (p) =>
                        p.harness === data.provider &&
                        (!viewing ||
                          data.model_providers?.includes(p.reference)),
                    )
                    .map((p) => (
                      <label key={p.id} className="model-provider-choice">
                        <input
                          type="checkbox"
                          checked={(data.model_providers || []).includes(
                            p.reference,
                          )}
                          onChange={(event) => {
                            captureFeedback();
                            return patch({
                              model_providers: event.target.checked
                                ? [...(data.model_providers || []), p.reference]
                                : (data.model_providers || []).filter(
                                    (ref: string) => ref !== p.reference,
                                  ),
                            });
                          }}
                        />
                        <span>{displayText(p.label)}</span>
                      </label>
                    ))}
                </fieldset>
              </>
            )}
            {kind === "tool" && (
              <>
                {field("工具标识", "qualified_name", true)}
                <label>
                  工具实现
                  <ActionSelect
                    value={data.implementation}
                    onChange={(e) => {
                      captureFeedback();
                      return patch({ implementation: e.target.value });
                    }}
                  >
                    <option value="harness.native">Harness 原生工具</option>
                  </ActionSelect>
                </label>
                {data.implementation === "harness.native" ? (
                  <p
                    className="notice full-width"
                    role="note"
                    aria-label="原生工具组说明"
                  >
                    使用所选 Harness 自带的原生工具，无需手工配置输入或输出
                    Schema。 此处不通过 JSON 增删工具，可访问范围以实际生效的
                    Permission 为准。
                  </p>
                ) : (
                  <>
                    <label>
                      输入 JSON Schema
                      <textarea
                        value={
                          data.input_text ??
                          JSON.stringify(data.input_schema, null, 2)
                        }
                        onChange={(e) => {
                          captureFeedback();
                          return patch({ input_text: e.target.value });
                        }}
                      />
                    </label>
                    <label>
                      输出 JSON Schema
                      <textarea
                        value={
                          data.output_text ??
                          JSON.stringify(data.output_schema, null, 2)
                        }
                        onChange={(e) => {
                          captureFeedback();
                          return patch({ output_text: e.target.value });
                        }}
                      />
                    </label>
                  </>
                )}
              </>
            )}
            {kind === "delivery_type" && (
              <>
                <label>
                  交付物格式
                  <ActionSelect
                    value={data.format}
                    onChange={(event) => patch({ format: event.target.value })}
                  >
                    <option value="markdown">文档</option>
                    <option value="diff">Diff</option>
                    <option value="test_report">Test Report</option>
                    <option value="json">JSON</option>
                    <option value="text">文本</option>
                    <option value="file">文件</option>
                  </ActionSelect>
                </label>
                <fieldset className="full-width delivery-requirements">
                  <legend>内容与验收</legend>
                  <p className="muted">
                    每种交付必须关联内容 Spec，定义应交付内容、来源和验收标准。
                  </p>
                  <RevisionSelect
                    label="内容规范"
                    multiple
                    records={records.filter((r) => r.type === "spec")}
                    value={data.spec_refs || []}
                    onChange={(spec_refs) => patch({ spec_refs })}
                  />
                  <DeliverySpecPreview
                    references={data.spec_refs || []}
                    records={records}
                  />
                </fieldset>
                <fieldset className="full-width">
                  <legend>结构与来源</legend>
                  {data.producer ? (
                    <p>
                      产出来源：
                      {displayText(
                        {
                          agent: "Agent",
                          platform: "平台工具",
                          workflow: "Workflow",
                        }[data.producer.kind as string] || data.producer.kind,
                      )}
                      {data.producer.tools?.length ? (
                        <>
                          {" · "}
                          {data.producer.tools.map(
                            (toolName: string, index: number) => {
                              const tool = records.find(
                                (r) =>
                                  r.type === "tool" &&
                                  (r.id === toolName ||
                                    r.definition_id === toolName ||
                                    r.data?.qualified_name === toolName),
                              );
                              return (
                                <span key={toolName}>
                                  {index > 0 ? "、" : ""}
                                  {displayText(tool?.name || toolName)}
                                  {tool ? (
                                    <>
                                      {" "}
                                      <ConfigurationLink
                                        href={configurationHref(
                                          tool,
                                          project?.id,
                                        )}
                                        label={`查看 ${tool.name}`}
                                      />
                                    </>
                                  ) : null}
                                </span>
                              );
                            },
                          )}
                        </>
                      ) : null}
                    </p>
                  ) : null}
                  <WorkflowSpecifications
                    kind={kind}
                    data={data}
                    onChange={patch}
                  />
                </fieldset>
              </>
            )}
            {["skill", "spec"].includes(kind) && (
              <MarkdownField
                key={draft.selected || "new"}
                label="正文"
                value={data.body || ""}
                required
                onChange={(body) => {
                  captureFeedback();
                  return patch({ body });
                }}
              />
            )}
            {kind === "spec" ? (
              <WorkflowSpecifications
                key={`spec-checks:${draft.selected || "new"}`}
                kind={kind}
                data={data}
                onChange={patch}
              />
            ) : null}
          </ConfigurationFields>
          {(kind === "harness" ||
            (kind === "skill" && old) ||
            ["spec", "delivery_type"].includes(kind)) && (
            <div className="form-grid">
              {kind === "harness" && (
                <div className="full-width">
                  <h3>已登记安装</h3>
                  {projectInstallations.length === 0 && (
                    <p className="muted">尚未准备项目执行运行时</p>
                  )}
                  {projectInstallations.map((r) => (
                    <p key={r.id}>
                      {displayText(r.key.version)} · {displayText(r.key.os)}/
                      {displayText(r.key.arch)}
                    </p>
                  ))}
                  {!isolated && old && (
                    <ActionButton
                      type="button"
                      disabled={busy}
                      onClick={async () => {
                        captureFeedback();

                        beginFeedback();
                        setBusy(true);
                        try {
                          await request("runtime.prepare_harness", {
                            id: old.id,
                            project_id: project?.id,
                          });
                          setMessage("所选 Harness 已核验并准备。");
                        } catch (e) {
                          setError(String(e));
                        } finally {
                          endFeedback();
                          setBusy(false);
                        }
                      }}
                    >
                      准备所选 Harness
                    </ActionButton>
                  )}
                </div>
              )}
              {kind === "skill" &&
                old &&
                (() => {
                  const pkg = integrations.find(
                    (r) =>
                      r.type === "skill_package" && r.definition_id === old.id,
                  );
                  return pkg ? (
                    <div className="notice">
                      <p>来源：{displayText(pkg.data.source)}</p>
                      <p>
                        静态材料：{displayText(pkg.data.files.length)} 个 ·{" "}
                        {displayText(
                          pkg.data.scripts_disabled
                            ? "脚本执行未启用"
                            : "无脚本",
                        )}
                      </p>
                      <p>
                        必需工具：
                        {pkg.data.requires_tools?.length
                          ? pkg.data.requires_tools.map(
                              (id: string, index: number) => {
                                const tool =
                                  records.find((r) => r.id === id) ||
                                  records.find(
                                    (r) =>
                                      r.type === "tool" &&
                                      r.definition_id === id,
                                  );
                                const label = tool?.name || id;
                                return (
                                  <span key={id}>
                                    {index > 0 ? "、" : ""}
                                    {displayText(label)}{" "}
                                    <ConfigurationLink
                                      href={configurationHref(
                                        tool || { id, type: "tool" },
                                        project?.id,
                                      )}
                                      label={`查看 ${label}`}
                                    />
                                  </span>
                                );
                              },
                            )
                          : "无"}
                      </p>
                      {pkg.data.files.map((file: Row) => (
                        <details key={file.path}>
                          <summary>{displayText(file.path)}</summary>
                          {file.path.endsWith(".md") ? (
                            <MarkdownPreview text={file.content} />
                          ) : (
                            <pre>{displayText(file.content)}</pre>
                          )}
                        </details>
                      ))}
                      <ActionButton
                        type="button"
                        onClick={async () => {
                          captureFeedback();

                          try {
                            const value = await request("skill.export", {
                              id: old.id,
                              project_id: project?.id,
                            });
                            const url = URL.createObjectURL(
                              new Blob([JSON.stringify(value, null, 2)], {
                                type: "application/json",
                              }),
                            );
                            const link = document.createElement("a");
                            link.href = url;
                            link.download = `${old.name}.skill.json`;
                            link.click();
                            setTimeout(() => URL.revokeObjectURL(url), 1000);
                          } catch (e) {
                            setError(String(e));
                          }
                        }}
                      >
                        导出 Skill 包
                      </ActionButton>
                    </div>
                  ) : null;
                })()}
              {["spec", "delivery_type"].includes(kind) && (
                <SpecLint
                  request={request}
                  project={project}
                  kind={kind}
                  data={data}
                  record={old}
                />
              )}
            </div>
          )}
          {!viewing && actions}
          {[
            "agent",
            "capability",
            "model",
            "harness",
            "sandbox",
            "spec",
            "skill",
            "tool",
            "delivery_type",
          ].includes(kind) && (
            <ConfigurationUsage
              request={request}
              projectId={project?.id}
              id={draft.selected}
              kind={kind}
            />
          )}
        </ActionForm>
        {detailFooter && (
          <div className="resource-detail-footer">
            {displayText(detailFooter(old))}
          </div>
        )}
      </div>
      {error && (
        <p role="alert" className="error">
          {displayText(error)}
        </p>
      )}
      {message && (
        <p role="status" className="notice">
          {displayText(message)}
        </p>
      )}
    </section>
  );
}
