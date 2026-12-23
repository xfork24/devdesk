// Package page tabs whose content the workbench shows once, outside every package. A
// package's discussion stays on its page; the workbench's own entry opens it there.
export const SHARED_TABS: readonly string[] = [
  "discussion",
  "workflows",
  "actors",
  "components",
  "history",
];

const CATALOG_TABS: Readonly<Record<string, string>> = {
  workflows: "workflows",
  actors: "actors",
  definitions: "actors",
  components: "components",
};
// What a link may point at inside a catalog page.
const OBJECT_KEYS = [
  "config_tab",
  "config_object",
  "workflow_id",
  "workflow_node",
  "workflow_port",
  "standard_id",
  "permission_ref",
  "tool_ref",
];

export function sharedDestination(
  params: Readonly<Record<string, string | undefined>>,
  projectId?: string,
): { view: string; params: Record<string, string> } | undefined {
  const tab = params.tab ?? "";
  if (tab === "history")
    return {
      view: "history",
      params:
        projectId && params.history_scope !== "global"
          ? { history_project: projectId }
          : {},
    };
  if (!Object.hasOwn(CATALOG_TABS, tab)) return undefined;
  const object = Object.fromEntries(
    OBJECT_KEYS.flatMap((key) =>
      params[key] ? [[key, params[key] as string]] : [],
    ),
  );
  return {
    view: "core",
    params: {
      tab: CATALOG_TABS[tab],
      ...object,
      ...(projectId ? { catalog_project: projectId } : {}),
    },
  };
}

/** The shared page an older link means when it names neither a view nor a package. */
export function sharedLink(query: URLSearchParams) {
  if (query.has("view") || query.has("domain")) return undefined;
  return sharedDestination(
    Object.fromEntries(query),
    query.get("project_id") ?? undefined,
  );
}

/** The package page that still belongs to the shared discussion entry, if any. A
 * discussion opened with no particular session is the shared one, and locating a
 * session inside it stays there; `held` is the answer for the page shown before. */
export function sharedDiscussionPage(
  held: string | undefined,
  params: Readonly<Record<string, string | undefined>>,
  page: string | undefined,
) {
  if (params.tab !== "discussion" || params.root) return undefined;
  if (!params.session_id) return page;
  return held === page ? page : undefined;
}
