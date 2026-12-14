import {
  createElement as h,
  DomainLayout,
  ProjectSelector,
  useDomain,
  useEffect,
  useState,
  useMemo,
  useCallback,
} from "/assets/devdesk-ui.mjs";
import {
  ConfigurationPage,
  ConfigurationScope,
  AgentCatalog,
  RoleConversation,
} from "/assets/devdesk-kit.mjs";

import { sealAttachments } from "./attachments.mjs";

const tabs = [
  ["intake", "领域接入", "overview"],
  ["discussion", "角色讨论", "discussion"],
  ["workflows", "流程与规范", "workflow"],
  ["actors", "角色与代理", "library"],
  ["components", "基础组件", "settings"],
];

// Web Kit reads precise revisions from the frame URL. Only mirror its
// configuration fields, preserving the sandbox bootstrap parameters.
const configKeys = [
  "config_tab",
  "config_object",
  "workflow_id",
  "workflow_node",
  "workflow_port",
  "standard_id",
  "permission_ref",
  "tool_ref",
];
function Catalog({ tab }) {
  const {
    request,
    project,
    route,
    streamGeneration,
    navigate,
    contribution,
    isolated,
  } = useDomain();
  useEffect(() => {
    if (!isolated) return;
    const query = new URLSearchParams(location.search);
    for (const key of configKeys) {
      const value = route.params[key];
      if (value) query.set(key, value);
      else query.delete(key);
    }
    history.replaceState(null, "", "?" + query);
  }, [isolated, route.params]);
  const [data, load] = useState();
  const [error, fail] = useState("");
  const scope = useMemo(
    () => ({
      request,
      projectId: project.id || undefined,
      storageNamespace: "domain-onboarding",
      navigateConfiguration: (href) => {
        const params = new URLSearchParams(href);
        params.delete("view");
        params.delete("project_id");
        navigate({ view: contribution, params: Object.fromEntries(params) });
      },
    }),
    [request, project.id, navigate, contribution],
  );
  const refresh = useCallback(
    async (signal) => {
      try {
        const next = await request(
          "query.ui_bootstrap",
          { project_id: project.id || undefined, limit: 1 },
          { fresh: true, signal },
        );
        if (!signal?.aborted) {
          load(next);
          fail("");
        }
      } catch (e) {
        if (!signal?.aborted) fail(e.message);
      }
    },
    [request, project.id],
  );
  useEffect(() => {
    const controller = new AbortController();
    void refresh(controller.signal);
    return () => controller.abort();
  }, [refresh, streamGeneration]);
  if (error)
    return h(
      "p",
      { role: "alert" },
      error,
      h("button", { onClick: () => refresh() }, "重试"),
    );
  if (!data) return h("p", { role: "status" }, "正在读取领域配置…");
  const props = {
    request,
    project: data.active_project ?? undefined,
    installations: data.runtime_installations ?? [],
    refresh: () => refresh(),
  };
  return h(
    ConfigurationScope.Provider,
    { value: scope },
    tab === "discussion"
      ? project.id
        ? h(RoleConversation, {
            ...props,
            sealMaterials: sealAttachments,
            initialOwner: project.id,
            initialSession: route.params.session_id,
            initialTurn: route.params.turn_id,
            preferredAgentId: "domain-onboarding.agent.role.analyst",
            streamGeneration,
          })
        : h(
            "p",
            { className: "notice" },
            "请先在领域接入中创建项目，或从左侧选择接入项目。",
          )
      : tab === "actors"
        ? h(AgentCatalog, { ...props, group: "actors" })
        : h(ConfigurationPage, {
            ...props,
            key: tab,
            group: tab === "workflows" ? "processes" : "foundations",
          }),
  );
}

export function Shell({ children, create }) {
  const { route, project, navigate, contribution } = useDomain();
  const tab = tabs.find(([key]) => key === route.params.tab)?.[0] ?? "intake";
  const selecting = route.params.create === "yes";
  const select = (id) => navigate({ view: contribution, params: { tab: id } });
  const add = () =>
    navigate({ view: contribution, params: { tab: "intake", create: "yes" } });
  const items = tabs.map(([id, label, icon]) => ({
    id,
    label,
    icon,
    current: tab === id,
  }));
  const navigation = h(
    "nav",
    { "aria-label": "领域接入导航" },
    h(ProjectSelector, {
      create: h("button", { onClick: add }, "新建接入项目"),
    }),
    ...items.map(({ id, label, current }) =>
      h(
        "button",
        {
          key: id,
          className: "nav",
          "aria-current": current ? "page" : undefined,
          onClick: () => select(id),
        },
        label,
      ),
    ),
  );
  return h(
    DomainLayout,
    {
      navigation,
      sidebar: {
        groups: [{ label: "领域接入导航", items }],
        onSelect: select,
        project: {
          create: { label: "新建接入项目", onClick: add },
          onSelect: (id) =>
            navigate({ view: contribution, project: id, params: { tab } }),
        },
      },
    },
    h(
      "div",
      { className: "intake-shell" },
      h(
        "div",
        { hidden: tab !== "intake" },
        selecting || !project.id ? create : children,
      ),
      tab !== "intake" &&
        h(
          "main",
          { className: "intake-catalog" },
          h(Catalog, {
            key: JSON.stringify([
              project.id,
              tab,
              ...configKeys.map((key) => route.params[key]),
            ]),
            tab,
          }),
        ),
    ),
  );
}
