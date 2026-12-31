import type { Row } from "@devdesk/web-sdk";

// A creation preset, never consulted at launch. Resolve each role against
// this project's catalog; the normal project save pins the chosen revisions.
const agents: Record<string, string> = {
  "team-manager": "team-manager-codex-gpt-6-3-astra-high",
  analyst: "gpt-6-2-sol-analyst",
  architect: "gpt-6-2-sol-architect",
  developer: "gpt-6-2-sol-developer",
  "product-project-manager": "product-project-manager-codex-gpt-6-2-sol-high",
  reviewer: "gpt-6-2-sol-reviewer",
  tester: "gpt-6-2-sol-tester",
};

export function rsiPreset(
  defaults: Row,
  records: Row[],
  current?: Record<string, string>,
) {
  const bindings = { ...defaults.role_agent_bindings, ...current };
  for (const [name, identity] of Object.entries(agents)) {
    const role = Object.keys(bindings).find((id) =>
      id.startsWith(`software-development.role-${name}:`),
    );
    const matches = records.filter(
      (row) =>
        row.type === "agent" &&
        row.role_ref === role &&
        row.id.startsWith(`software-development.agent-${identity}:`) &&
        !row.pinnedOnly &&
        !row.retired,
    );
    const selected = matches.sort(
      (a, b) => Number(b.version) - Number(a.version),
    )[0];
    if (!role || !selected)
      throw new Error(
        `RSI 预设缺少可用的 ${name} 岗位或 Agent ${identity}，请检查软件开发包和配置目录。`,
      );
    bindings[role] = selected.id;
  }
  // The kernel's administrator is deliberately hidden from the domain's editable Agent
  // catalog. The Host names the revision it uses itself for repairing the platform.
  const administrator = Object.keys(defaults.role_agent_bindings).find((id) =>
    id.startsWith("builtin-devdesk-role-administrator:"),
  );
  if (!administrator)
    throw new Error("当前项目缺少平台改进岗位，无法使用 RSI 预设。");
  const repairer = defaults.platform_agents?.source_repair;
  if (!repairer)
    throw new Error("平台没有指定修复平台问题的 Agent，无法使用 RSI 预设。");
  bindings[administrator] = repairer;
  return {
    ...defaults,
    orchestration: { mode: "agent-auto" },
    manager_turn_timeout_minutes: 30,
    role_agent_bindings: bindings,
  };
}
