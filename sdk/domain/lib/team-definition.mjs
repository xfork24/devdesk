// Pure module, shared by the intake review UI and the offline SDK.
export const sections = {
  D01: "目标与边界",
  D02: "业务对象",
  D03: "输入与授权",
  D04: "岗位",
  D05: "能力与代理",
  D06: "工具",
  D07: "工作方法",
  D08: "流程",
  D09: "交付与规范",
  D10: "标准与策略",
  D11: "界面",
  D12: "验收与改进",
};
export const methods = {
  reference: "已有引用",
  configuration: "项目配置",
  skill: "工作方法",
  workflow: "流程配置",
  domain: "领域开发",
  platform: "平台开发",
  open: "待澄清",
  na: "不适用",
};
const text = { type: "string", minLength: 1 };
const list = { type: "array", items: text };
const record = (properties) => ({
  type: "object",
  required: Object.keys(properties),
  properties,
  additionalProperties: false,
});
export const blueprintSchema = record({
  domain: text,
  revision: { type: "integer", minimum: 1 },
  mode: { type: "string", enum: ["team", "light"] },
  items: {
    type: "array",
    minItems: 12,
    items: record({
      id: text,
      title: text,
      owner: text,
      method: { type: "string", enum: Object.keys(methods) },
      evidence: text,
      acceptance: text,
      links: list,
      refs: list,
    }),
  },
});
const meaningful = (s) =>
  typeof s === "string" &&
  !!s.trim() &&
  !/^(?:-|[?？]|n\/a|none|null|todo|tbd|待定|待补充|未知|无|不详|未确认|待确认)$/i.test(
    s.trim(),
  );
export const teamRule = {
  mode: "team",
  required: ["D04", "D05", "D08", "D09", "D10", "D11", "D12"],
  links: {
    D05: ["D04"],
    D08: ["D05", "D09"],
    D10: ["D08"],
    D11: ["D08"],
    D12: ["D08"],
  },
  inbound: { D04: "D05", D05: "D08" },
};
export function checkDefinition(plan) {
  if (!plan || !Array.isArray(plan.items))
    return ["缺少结构化定义 blueprint.items"];
  const errors = [];
  if (
    typeof plan.domain !== "string" ||
    !/^[a-z][a-z0-9-]*$/.test(plan.domain) ||
    !Number.isSafeInteger(plan.revision) ||
    plan.revision < 1 ||
    !["team", "light"].includes(plan.mode)
  )
    errors.push("领域标识、修订或模式无效");
  const ids = new Set(),
    seen = new Set(),
    active = new Set();
  for (const row of plan.items) {
    if (
      !row ||
      typeof row.id !== "string" ||
      !/^D\d\d\.[a-z0-9_-]+$/.test(row.id) ||
      !Object.hasOwn(sections, row.id.slice(0, 3))
    ) {
      errors.push("无效定义编号 " + row?.id);
      continue;
    }
    const { id, method } = row,
      group = id.slice(0, 3);
    if (ids.has(id)) errors.push(id + " 编号重复");
    ids.add(id);
    seen.add(group);
    if (!Object.hasOwn(methods, method) || method === "open")
      errors.push(id + " 仍需澄清");
    if (method !== "na") active.add(group);
    for (const field of ["title", "owner", "evidence", "acceptance"])
      if (!meaningful(row[field])) errors.push(id + " 缺少 " + field);
    for (const field of ["links", "refs"])
      if (
        !Array.isArray(row[field]) ||
        !row[field].every(meaningful) ||
        new Set(row[field]).size !== row[field].length
      )
        errors.push(id + " 无效或重复 " + field);
    if (method === "reference" && !row.refs?.length)
      errors.push(id + " 未指定引用");
    if (method === "na" && (row.refs?.length || row.links?.length))
      errors.push(id + " 不适用项不能声明依赖");
  }
  for (const group of Object.keys(sections))
    if (!seen.has(group)) errors.push(group + " 缺少定义或不适用理由");
  if (plan.mode === "team")
    for (const group of teamRule.required)
      if (!active.has(group)) errors.push(group + " 团队包必需");
  const byId = new Map(
    plan.items.filter((row) => ids.has(row?.id)).map((row) => [row.id, row]),
  );
  for (const row of byId.values()) {
    if (!Array.isArray(row.links) || row.method === "na") continue;
    for (const link of row.links)
      if (!ids.has(link) || link === row.id || byId.get(link)?.method === "na")
        errors.push(row.id + " 引用无效 " + link);
    if (plan.mode === "team") {
      const required = teamRule.links;
      for (const prefix of required[row.id.slice(0, 3)] ?? [])
        if (
          !row.links.some(
            (l) => typeof l === "string" && l.startsWith(prefix + "."),
          )
        )
          errors.push(row.id + " 需要关联 " + prefix);
      const inbound = teamRule.inbound[row.id.slice(0, 3)];
      if (
        inbound &&
        !plan.items.some(
          (x) =>
            x?.id?.startsWith?.(inbound + ".") &&
            Array.isArray(x.links) &&
            x.links.includes(row.id),
        )
      )
        errors.push(row.id + " 缺少 " + inbound + " 绑定");
    }
  }
  return errors;
}
export function assignments(plan) {
  const errors = checkDefinition(plan);
  if (errors.length) throw new Error(errors.join("，"));
  const result = { domain: [], platform: [], managed: [] };
  for (const row of plan.items)
    if (row.method !== "na")
      result[
        ["domain", "platform"].includes(row.method) ? row.method : "managed"
      ].push(row);
  return result;
}
export function changeTarget(kind) {
  return {
    data: "业务项目纠正数据",
    configuration: "业务项目调整配置",
    skill: "团队改进与独立评价",
    requirement: "领域接入重新确认定义",
    domain: "领域包工程项目 Feature",
    platform: "平台工程项目 Feature",
  }[kind];
}

// Explicitly transferred, human-reviewed input for the platform project's local
// Feature queue. Never transport raw evidence, credentials or a delegation token.
export function platformDraft(decision, intake, destination, repository, base) {
  if (
    !decision.signed ||
    decision.status !== "completed" ||
    !decision.confirmation_id ||
    decision.withdrawn ||
    decision.invalidated
  )
    throw new Error("需要有效的定义确认");
  const plan = decision.data.blueprint;
  const rows = assignments(plan).platform;
  if (!rows.length) throw new Error("没有待开发的平台项");
  return {
    kind: "platform-feature/1",
    intake,
    destination,
    repository,
    base,
    confirmation: decision.confirmation_id,
    domain: plan.domain,
    revision: plan.revision,
    items: rows.map(({ id, title, acceptance }) => ({ id, title, acceptance })),
  };
}
