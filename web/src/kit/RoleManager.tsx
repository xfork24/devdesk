import { DomainProvider } from "../sdk/context";
import { displayText } from "../sdk/display-text";
import {
  useReadRequest,
  ignoreCancelledRefresh,
} from "../sdk/use-read-request";
import { ActionButton, ActionForm, ActionSelect } from "../sdk/ActionFeedback";
import { useActionFeedback } from "../sdk/action-feedback";
import { useCallback, useContext, useEffect, useRef, useState } from "react";
import {
  latest,
  isEditingDraft,
  isPristineConfigurationDraft,
  loadCatalog,
  loadConfigurationRecord,
  mergeConfigurationRecords,
  useDraft,
} from "./configuration-state";
import {
  ChosenList,
  ConfigurationFields,
  MarkdownField,
} from "./configuration-ui";
import { ConfigurationList } from "./ConfigurationList";
import { ConfigurationUsage } from "./ConfigurationUsage";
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
interface RoleDraft {
  selected: string;
  name: string;
  instructions: string;
  visibility: { kind: string; project_ids: string[] };
  editing?: boolean;
}
function draftForRole(row: Row): RoleDraft {
  return {
    selected: row.id,
    name: row.name,
    instructions: row.data.instructions,
    visibility: {
      kind:
        row.data.visibility?.kind ||
        (row.scope === "global" ? "global" : "projects"),
      project_ids:
        row.data.visibility?.project_ids ||
        [row.scope.split(":")[1]].filter(Boolean),
    },
    editing: false,
  };
}
export function RoleManager({
  request: parentRequest,
  project,
  onChanged,
}: {
  request: Request;
  project?: Row;
  onChanged?: () => void;
}) {
  const request = useReadRequest(parentRequest);
  const domain = useContext(DomainProvider);
  const isolated = domain?.isolated;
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
    [projects, setProjects] = useState<Row[]>([]),
    [busy, setBusy] = useState(false);
  const empty = () => ({
    selected: "",
    name: "",
    instructions: "",
    visibility: { kind: "global", project_ids: [] as string[] },
  });
  const [draft, setDraft] = useDraft(
    `devdesk:v4:roles:${project?.id || "global"}`,
    empty,
  );
  const [detailLoading, setDetailLoading] = useState(false);
  const rowsRef = useRef(rows);
  rowsRef.current = rows;
  const choice = useRef<AbortController | null>(null);
  useEffect(() => () => choice.current?.abort(), []);
  const load = useCallback(async () => {
    const [roles, workspace] = await Promise.all([
      loadCatalog(request, project?.id, false, "role"),
      request("query.project_directory", {
        project_offset: 0,
        limit: 100,
      }),
    ]);
    setRows(roles);
    setProjects(workspace.projects || []);
  }, [request, project?.id]);
  useEffect(() => {
    let active = true;
    void load().catch((e) => {
      if (active) setError(String(e));
    });
    return () => {
      active = false;
    };
  }, [load, setError]);
  const choose = useCallback(
    async (row: Row, allowFallback = true) => {
      choice.current?.abort();
      const controller = new AbortController();
      choice.current = controller;
      setDetailLoading(true);
      if (!row.type || row.type === "role") {
        const params = new URLSearchParams(location.search);
        params.set("config_object", row.id);
        history.replaceState(null, "", `?${params}`);
      }
      try {
        row = await loadConfigurationRecord(
          request,
          row,
          project?.id,
          controller.signal,
        );
        if (controller.signal.aborted || row.type !== "role") return;
        setRows((rows) => mergeConfigurationRecords(rows, [row]));
        setDraft(draftForRole(row));
        setError("");
        const params = new URLSearchParams(location.search);
        params.set("config_object", row.id);
        history.replaceState(null, "", `?${params}`);
      } catch (error) {
        if (controller.signal.aborted) return;
        if (isNotFoundError(error)) {
          clearRouteObject(row.id);
          setError("");
          const candidates = latest(
            rowsRef.current.filter((r) => r.id !== row.id),
          );
          const identity = row.id.replace(/:[1-9]\d*$/, "");
          const fallback = allowFallback
            ? candidates.find((r) => r.definition_id === identity) ||
              candidates[0]
            : undefined;
          if (fallback) {
            void choose(fallback, false);
          } else {
            setDraft(empty());
          }
          return;
        }
        setError(String(error));
      } finally {
        if (choice.current === controller) setDetailLoading(false);
      }
    },
    [setDraft, request, project?.id, setError],
  );
  const routeConsumed = useRef(false);
  useEffect(() => {
    if (routeConsumed.current || !rows.length) return;
    const id = new URLSearchParams(location.search).get("config_object");
    const row =
      rows.find((r) => r.id === id) || (id ? { id, _index: true } : undefined);
    routeConsumed.current = true;
    if (row) {
      if (draft.selected !== row.id) void choose(row);
    } else if (draft.selected && !rows.some((r) => r.id === draft.selected)) {
      void choose({ id: draft.selected, _index: true });
    }
  }, [choose, draft, rows]);
  const old = rows.find((r) => r.id === draft.selected);
  const canSave =
    !isolated ||
    (domain.canRequest?.("role.revise") &&
      old?.definition_id?.startsWith(`${domain.contribution.split(".")[0]}.`));
  const viewing =
    !canSave ||
    !isEditingDraft(draft, old && !old._index ? draftForRole(old) : undefined);
  async function save(remove = false) {
    captureFeedback();

    beginFeedback();
    setBusy(true);
    setError("");
    setMessage("");
    try {
      const role = await request(
        remove ? "role.delete" : old ? "role.revise" : "role.create",
        {
          project_id: project?.id,
          command_id: crypto.randomUUID(),
          target: old?.id,
          expected_revision: old?.revision,
          payload: remove
            ? {}
            : {
                name: draft.name,
                scope: "global",
                data: {
                  instructions: draft.instructions,
                  visibility:
                    draft.visibility.kind === "global"
                      ? { kind: "global" }
                      : {
                          kind: "projects",
                          project_ids: draft.visibility.project_ids,
                        },
                },
              },
        },
      );
      if (remove) setDraft(empty());
      else {
        setDraft((current) => ({
          ...current,
          selected: role.id,
          editing: false,
        }));
        const params = new URLSearchParams(location.search);
        params.set("config_object", role.id);
        history.replaceState(null, "", `?${params}`);
      }
      await load().catch(ignoreCancelledRefresh);
      onChanged?.();
      setMessage(
        remove
          ? "角色已停用，历史保留。"
          : "Role 已保存；其他配置保持其已选修订。",
      );
    } catch (e) {
      setError(String(e));
    } finally {
      endFeedback();
      setBusy(false);
    }
  }
  const actions = (
    <div className="actions">
      {viewing ? (
        canSave && (
          <ActionButton
            key="edit"
            type="button"
            className="primary"
            disabled={busy || detailLoading || !old}
            onClick={() => {
              captureFeedback();
              setDraft((current) => ({ ...current, editing: true }));
            }}
          >
            编辑 Role
          </ActionButton>
        )
      ) : (
        <>
          <ActionButton
            className="primary"
            disabled={busy || !draft.name.trim() || !draft.instructions.trim()}
          >
            {displayText(old ? "保存 Role 新版本" : "创建 Role")}
          </ActionButton>
          {old && (
            <ActionButton
              type="button"
              disabled={busy || detailLoading}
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
      {!isolated && (
        <ActionButton
          type="button"
          disabled={busy || detailLoading || !old}
          onClick={() => {
            captureFeedback();
            return void save(true);
          }}
        >
          删除 Role
        </ActionButton>
      )}
    </div>
  );
  return (
    <section className="panel role-manager" aria-label="角色管理">
      <div className="panel-heading">
        <div>
          <h2>角色 Role</h2>
          <p>定义职责和可见范围，再到 Agent tab 将角色与能力组合。</p>
        </div>
      </div>
      <div className="configuration-layout">
        <ConfigurationList
          records={latest(rows)}
          selectedId={draft.selected}
          ready={rows.length > 0}
          autoSelectFirst={
            !new URLSearchParams(location.search).has("config_object") &&
            isPristineConfigurationDraft(draft, empty())
          }
          onSelect={(row) => {
            captureFeedback();
            routeConsumed.current = true;
            setMessage("");
            return choose(row);
          }}
          newAction={
            isolated
              ? undefined
              : {
                  label: "新建 Role",
                  selected: !draft.selected,
                  onClick: () => {
                    captureFeedback();

                    routeConsumed.current = true;
                    const params = new URLSearchParams(location.search);
                    params.delete("config_object");
                    history.replaceState(null, "", `?${params}`);
                    choice.current?.abort();
                    setDetailLoading(false);
                    setDraft(empty());
                  },
                }
          }
        />
        <ActionForm
          className="form-grid actor-configuration-form"
          onSubmit={(e) => {
            captureFeedback();

            e.preventDefault();
            if (canSave) void save();
          }}
        >
          {viewing && actions}
          <ConfigurationFields viewing={viewing}>
            <label>
              Role 名称
              <input
                required
                disabled={detailLoading}
                value={draft.name}
                onChange={(e) => {
                  captureFeedback();
                  return setDraft({ ...draft, name: e.target.value });
                }}
              />
            </label>
            <label>
              Role Scope
              <ActionSelect
                value={draft.visibility.kind}
                onChange={(e) => {
                  captureFeedback();
                  return setDraft({
                    ...draft,
                    visibility: { kind: e.target.value, project_ids: [] },
                  });
                }}
              >
                <option value="global">Global · 所有项目</option>
                <option value="projects">指定项目</option>
              </ActionSelect>
            </label>
            {draft.visibility.kind === "projects" && viewing && (
              <ChosenList
                label="可见项目"
                items={draft.visibility.project_ids.map((id) => ({
                  key: id,
                  name: displayText(
                    projects.find((row) => row.id === id)?.title ?? id,
                  ),
                }))}
              />
            )}
            {draft.visibility.kind === "projects" && !viewing && (
              <label>
                可见项目
                <ActionSelect
                  multiple
                  required
                  value={draft.visibility.project_ids}
                  onChange={(e) => {
                    captureFeedback();
                    return setDraft({
                      ...draft,
                      visibility: {
                        kind: "projects",
                        project_ids: Array.from(
                          e.target.selectedOptions,
                          (o) => o.value,
                        ),
                      },
                    });
                  }}
                >
                  {projects.map((row) => (
                    <option value={row.id} key={row.id}>
                      {displayText(row.title)}
                    </option>
                  ))}
                </ActionSelect>
              </label>
            )}
            <MarkdownField
              key={draft.selected || "new"}
              disabled={detailLoading}
              label="职责说明"
              value={draft.instructions}
              required
              onChange={(instructions) => {
                captureFeedback();
                return setDraft({ ...draft, instructions });
              }}
            />
          </ConfigurationFields>
          {!viewing && actions}
          <ConfigurationUsage
            request={request}
            projectId={project?.id}
            id={draft.selected}
            kind="role"
          />
        </ActionForm>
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
