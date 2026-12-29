// Agents grouped under their role, each named by the harness and model it runs on.
import type { Row } from "../sdk/rpc-types";

export type AgentEntry = { record: Row; label: string };
export type AgentGroup = {
  /** The role identity; "" for agents whose role or capability is unknown. */
  key: string;
  name: string;
  role?: Row;
  agents: AgentEntry[];
};

// Short names as factory agents use them; a harness name alone can read like a model.
const PROVIDERS: Readonly<Record<string, string>> = {
  codex: "Codex",
  claude_code: "Claude Code",
  dsh: "DSH",
  pi: "Pi",
  opencode: "OpenCode",
  mcode: "MiniMax Code",
  zcode: "ZCode",
};
const UNASSIGNED = "未关联角色";
const names = new Intl.Collator("zh-CN", { sensitivity: "base" });
const identityOf = (reference: string) => reference.replace(/:[1-9]\d*$/, "");

/** The record a reference names, or the newest revision of its identity. */
function resolver(records: readonly Row[], type: string) {
  const exact = new Map<string, Row>();
  const newest = new Map<string, Row>();
  for (const row of records) {
    if (row.type !== type) continue;
    exact.set(row.id, row);
    const identity = row.definition_id || identityOf(row.id);
    const held = newest.get(identity);
    if (!held || held.version < row.version) newest.set(identity, row);
  }
  return (reference: string | undefined): Row | undefined =>
    reference
      ? (exact.get(reference) ?? newest.get(identityOf(reference)))
      : undefined;
}

export function agentGroups(
  records: readonly Row[],
  agents: readonly Row[] = records.filter((row) => row.type === "agent"),
): AgentGroup[] {
  const role = resolver(records, "role");
  const capability = resolver(records, "capability");
  const harness = resolver(records, "harness");
  const model = resolver(records, "model");
  const combination = (cap: Row) => {
    const run = harness(cap.harness_ref);
    const used = model(cap.model_ref);
    const runner =
      PROVIDERS[run?.data?.provider] ??
      run?.name?.replace(/\s*Harness$/i, "") ??
      "Harness";
    return `${runner} · ${used?.name ?? "Model"}`;
  };
  type Group = {
    name: string;
    role?: Row;
    members: { record: Row; combo: string }[];
  };
  const groups = new Map<string, Group>();
  for (const record of agents) {
    const held = role(record.role_ref);
    const cap = capability(record.capability_ref);
    const known = held && cap;
    const key = known ? identityOf(record.role_ref) : "";
    const group: Group = groups.get(key) ?? {
      name: known ? held.name : UNASSIGNED,
      role: known ? held : undefined,
      members: [],
    };
    group.members.push({ record, combo: known ? combination(cap) : "" });
    groups.set(key, group);
  }
  return [...groups]
    .map(([key, group]) => ({
      key,
      name: group.name,
      role: group.role,
      agents: group.members
        .map(({ record, combo }) => {
          const shared =
            group.members.filter((other) => other.combo === combo).length > 1;
          const own = !record.name?.startsWith(`${group.name} · `);
          return {
            record,
            label: !combo
              ? record.name
              : shared || own
                ? `${combo} · ${record.name}`
                : combo,
          };
        })
        .sort((left, right) => names.compare(left.label, right.label)),
    }))
    .sort(
      (left, right) =>
        Number(!left.key) - Number(!right.key) ||
        names.compare(left.name, right.name) ||
        left.key.localeCompare(right.key),
    );
}
