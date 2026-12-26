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
  return {
    ...defaults,
    orchestration: { mode: "agent_auto" },
    manager_turn_timeout_minutes: 30,
    role_agent_bindings: bindings,
  };
}
