import type { Row } from "../sdk/rpc-types";

function projectOf(record: Row) {
  return typeof record.scope === "string" && record.scope.startsWith("project:")
    ? record.scope.slice("project:".length)
    : undefined;
}

export function configurationHref(
  record: Row,
  projectId?: string,
  position?: { node?: string; port?: string },
) {
  if (!record.id || !record.type) return undefined;
  const params = new URLSearchParams();
  // Every link names the page it opens. Configuration objects live on the core
  // configuration pages (view=core + tab); a domain workspace that has the same
  // tab keeps the user in place (DomainWorkspace.navigateConfiguration).
  params.set("view", "core");
  const type = record.type;
  if (["role", "capability", "agent"].includes(type)) {
    params.set("tab", "actors");
    params.set("config_tab", type);
    params.set("config_object", record.id);
  } else if (["spec", "delivery_type", "standard", "workflow"].includes(type)) {
    params.set("tab", "workflows");
    params.set("config_tab", type);
    params.set(
      type === "workflow"
        ? "workflow_id"
        : type === "standard"
          ? "standard_id"
          : "config_object",
      record.id,
    );
    if (type === "workflow" && position?.node)
      params.set("workflow_node", position.node);
    if (type === "workflow" && position?.port)
      params.set("workflow_port", position.port);
  } else if (
    [
      "skill",
      "model",
      "harness",
      "sandbox",
      "permission_profile",
      "tool",
    ].includes(type)
  ) {
    params.set("tab", "components");
    params.set(
      "config_tab",
      type === "skill"
        ? "skills"
        : type === "permission_profile"
          ? "permission"
          : type,
    );
    params.set(
      type === "permission_profile" ? "permission_ref" : "config_object",
      record.id,
    );
    if (type === "tool") {
      const implementation = record.data?.implementation;
      const tab =
        implementation === "harness.native"
          ? "native"
          : implementation === "platform" || implementation === "domain"
            ? "internal"
            : implementation === "mcp" || implementation?.kind === "mcp"
              ? "mcp"
              : "http";
      params.set("config_tab", tab);
      if (tab === "http" || tab === "mcp") {
        params.set("tool_ref", record.id);
        if (record.data?.integration_ref)
          params.set("config_object", record.data.integration_ref);
        else params.delete("config_object");
      }
    }
  } else if (type === "integration" || type === "integration_binding") {
    const sourceKind =
      record.data?.source?.kind || record.data?.source_kind || "";
    params.set("tab", "components");
    params.set("config_tab", sourceKind === "mcp" ? "mcp" : "http");
    params.set(
      "config_object",
      type === "integration_binding"
        ? record.data?.integration_ref || record.id
        : record.id,
    );
  } else if (type === "permission_binding") {
    params.set("tab", "components");
    params.set("config_tab", "permission");
    if (record.data?.permission_revision_id)
      params.set("permission_ref", record.data.permission_revision_id);
  } else if (
    type === "project_configuration" ||
    type === "integration_project_configuration" ||
    type === "work_configuration"
  ) {
    // Project-scoped settings open the project's work page (every domain has
    // one); a domain workspace with its own settings or execution tab opens
    // that tab instead. A work configuration names the execution it froze.
    const project = projectOf(record) || projectId;
    if (!project) return undefined;
    params.set("view", "operations");
    params.set("tab", type === "work_configuration" ? "execution" : "settings");
    params.set("project_id", project);
    const root =
      type === "work_configuration"
        ? record.id.match(/\.execution\.([^.:]+)(?::\d+)?$/)?.[1]
        : undefined;
    if (root) params.set("root", root);
    return `?${params}`;
  } else return undefined;
  if (projectId) params.set("project_id", projectId);
  return `?${params}`;
}
