import { createHash } from "node:crypto";
import { readFileSync, statSync } from "node:fs";
import { Failure, negotiate } from "./sdk.mjs";
import {
  assignments,
  checkDefinition,
  changeTarget,
} from "./team-definition.mjs";
import { digest } from "./model-revision.mjs";
import { assemble } from "./package.mjs";
import { unzip } from "./zip.mjs";

const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
function requireThat(condition, message) {
  if (!condition) throw new Failure(message);
}
export function definitionOf(input) {
  const plan = input.blueprint ?? input;
  const issues = checkDefinition(plan);
  if (
    input.blueprint &&
    (input.complete !== true || !Array.isArray(input.open) || input.open.length)
  )
    issues.push("存在未解决的业务问题");
  requireThat(!issues.length, issues.join("，"));
  return plan;
}
export function previewTeam(plan, sdk, previous) {
  const groups = assignments(plan);
  const byId = (items) => new Map(items.map((x) => [x.id, x]));
  const old = byId(previous?.items ?? []),
    next = byId(plan.items);
  if (previous)
    requireThat(
      previous.domain === plan.domain && previous.revision < plan.revision,
      "差异预览需要同一领域的旧修订",
    );
  const changes = { added: [], removed: [], changed: [] };
  for (const [id, row] of next)
    if (!old.has(id)) changes.added.push(id);
    else if (digest(old.get(id)) !== digest(row)) changes.changed.push(id);
  for (const id of old.keys()) if (!next.has(id)) changes.removed.push(id);
  const checks = [];
  for (const row of plan.items)
    for (const ref of row.refs) {
      const tool = sdk.tools.get(ref);
      const method = ref.startsWith("rpc.") ? ref.slice(4) : null;
      const api = method ? sdk.catalog.discovery?.rpc?.[method] : undefined;
      const status = method
        ? !sdk.catalog.rpc.includes(method)
          ? "missing"
          : api?.deprecated
            ? "deprecated"
            : "registered"
        : tool?.implementation === "platform"
          ? sdk.catalog.platform_handlers.includes(tool.qualified_name)
            ? "registered"
            : "missing"
          : ref.startsWith("builtin-tool-")
            ? "unknown-revision"
            : "package";
      checks.push({ id: row.id, ref, status });
      if (
        ["unknown-revision", "missing", "deprecated"].includes(status) &&
        !["domain", "platform"].includes(row.method)
      )
        throw new Failure(
          row.id +
            " " +
            ref +
            " " +
            status +
            "，请先确认开发归属或调整目标环境",
        );
    }
  const result = {
    domain: plan.domain,
    revision: plan.revision,
    definition_sha256: digest(plan),
    changes,
    checks,
    managed: groups.managed.map((x) => x.id),
    features: [],
    authorization: "未验证执行权限",
  };
  for (const target of ["domain", "platform"])
    if (groups[target].length) {
      // No source evidence, paths, materials, or approval IDs in transferable drafts.
      result.features.push({
        target,
        title: plan.domain + " · " + changeTarget(target),
        items: groups[target].map(
          ({ id, title, owner, acceptance, links }) => ({
            id,
            title,
            owner,
            acceptance,
            links,
          }),
        ),
      });
    }
  return result;
}

export function teamArchive(path, sdk) {
  if (statSync(path).isDirectory()) return assemble(path, sdk);
  const bytes = readFileSync(path);
  const files = new Map(Object.entries(unzip(bytes, 256 * 1024 * 1024)));
  const read = (key) => JSON.parse(files.get(key).toString());
  const manifest = read("manifest.json");
  for (const [name, hash] of Object.entries(manifest.files))
    requireThat(
      files.has(name) && sha(files.get(name)) === hash,
      "制品文件校验失败 " + name,
    );
  const sources = [];
  if (files.has("configurations/manifest.json")) {
    const catalog = read("configurations/manifest.json");
    for (const [kind, paths] of Object.entries(catalog.types))
      for (const path of paths) {
        const s = read("configurations/" + path);
        requireThat(
          kind === s.type && manifest.files["configurations/" + path],
          "目录类型或文件清单不一致 " + path,
        );
        sources.push(s);
      }
  }
  return { manifest, files, sources, archive_sha256: sha(bytes) };
}

export function auditTeam(plan, pkg, sdk, installed) {
  const { manifest, files, sources, archive_sha256 } = pkg;
  requireThat(manifest.id === plan.domain, "领域标识不一致");
  requireThat(
    manifest.format === sdk.catalog.package_format &&
      manifest.domain_protocol === sdk.catalog.domain_protocol,
    "领域协议或制品格式不兼容",
  );
  const problems = negotiate(sdk.catalog, manifest.requires);
  requireThat(!problems.length, problems.join("，"));
  const index = new Map(sources.map((x) => [x.identity + ":" + x.revision, x]));
  requireThat(index.size === sources.length, "目录存在重复修订");
  const defaults = JSON.parse(
    files.get("configurations/defaults.json")?.toString() ?? "{}",
  );
  const selected = installed?.selection ?? defaults;
  if (installed) {
    const { active } = installed;
    requireThat(
      archive_sha256 && active.active?.digest === archive_sha256,
      "当前激活制品与验收 ZIP 不一致",
    );
    requireThat(installed.selection, "目标项目尚未采用配置");
    const entries = new Set(active.sources.map((x) => x.id));
    for (const ref of index.keys())
      requireThat(entries.has(ref), "安装目录缺少 " + ref);
  }
  const entries = manifest.ui?.targets?.flatMap((t) => t.bindings) ?? [];
  const groupOf = (row) => row.id.slice(0, 3);
  const rows = plan.items.filter((x) => x.method !== "na");
  const rowIndex = new Map(rows.map((row) => [row.id, row]));
  const refs = (row, type) =>
    row.refs.filter(
      (ref) =>
        index.get(ref)?.type === type ||
        (type === "tool" && sdk.tools.has(ref)),
    );
  const linked = (row, type) =>
    row.links.flatMap((id) => refs(rowIndex.get(id), type));
  const required = {
    D04: ["role"],
    D05: ["agent", "capability"],
    D06: ["tool"],
    D07: ["skill"],
    D08: ["workflow"],
    D09: ["delivery_type", "spec"],
  };
  const used = new Set(),
    steps = [];
  for (const row of rows) {
    const group = groupOf(row);
    if (["domain", "platform"].includes(row.method))
      requireThat(row.refs.length, row.id + " 尚未交付实现引用");
    for (const ref of row.refs) {
      if (ref.startsWith("rpc."))
        requireThat(
          manifest.requires.rpc?.includes(ref.slice(4)),
          row.id + " 缺少 RPC 声明 " + ref,
        );
      else
        requireThat(
          index.has(ref) ||
            sdk.tools.has(ref) ||
            entries.some((x) => x.contribution === ref && files.has(x.entry)),
          row.id + " 找不到实现 " + ref,
        );
    }
    for (const type of required[group] ?? [])
      requireThat(
        refs(row, type).length,
        row.id + " 缺少 " + type + " 精确修订",
      );
    if (group === "D11")
      requireThat(
        entries.some(
          (x) => row.refs.includes(x.contribution) && files.has(x.entry),
        ),
        row.id + " 页面贡献未装配",
      );
    if (group === "D05")
      for (const ref of refs(row, "agent")) {
        const agent = index.get(ref),
          cap = index.get(agent.capability_ref);
        requireThat(
          linked(row, "role").includes(agent.role_ref) &&
            selected.role_agent_bindings?.[agent.role_ref] === ref &&
            refs(row, "capability").includes(agent.capability_ref) &&
            cap?.role_refs?.includes(agent.role_ref),
          row.id + " 岗位、Agent 或能力绑定不符 " + ref,
        );
        for (const [type, field] of [
          ["skill", "skills"],
          ["tool", "tools"],
        ])
          for (const target of linked(row, type)) {
            requireThat(
              cap[field]?.includes(target),
              row.id + " 错绑 " + target,
            );
            used.add(target);
          }
      }
    if (group === "D08")
      for (const flow of refs(row, "workflow")) {
        const document = index.get(flow).data;
        const actors = [...linked(row, "agent")].map((ref) => index.get(ref));
        const roles = new Set([document.orchestrator_role_ref]);
        const deliveries = new Set();
        for (const step of document.steps) {
          const { role_ref, tool_ref } = step.executor;
          if (role_ref) {
            roles.add(role_ref);
            requireThat(
              selected.role_agent_bindings?.[role_ref] &&
                index.get(selected.role_agent_bindings[role_ref])?.role_ref ===
                  role_ref,
              row.id + " 流程岗位没有采用可核对的 Agent " + role_ref,
            );
          }
          if (tool_ref) used.add(tool_ref);
          const outputs = Object.values(step.outputs ?? {}).map(
            (x) => x.delivery_ref,
          );
          for (const ref of outputs) deliveries.add(ref);
          steps.push({
            flow,
            key: step.key,
            agent: role_ref
              ? selected.role_agent_bindings?.[role_ref]
              : undefined,
            tool: tool_ref,
            outputs: Object.keys(step.outputs ?? {}),
          });
        }
        for (const actor of actors)
          requireThat(
            roles.has(actor.role_ref),
            row.id + " 角色未参与流程 " + actor.role_ref,
          );
        for (const ref of linked(row, "delivery_type"))
          requireThat(deliveries.has(ref), row.id + " 流程未交付 " + ref);
        for (const role of roles) if (role) used.add(role);
      }
    if (group === "D09")
      for (const delivery of refs(row, "delivery_type"))
        requireThat(
          refs(row, "spec").some((spec) =>
            index.get(delivery).spec_refs?.includes(spec),
          ),
          row.id + " 交付规范绑定错误 " + delivery,
        );
    if (group === "D10") {
      const std = index.get(selected.standard_ref);
      if (!defaults.goal_entry || row.refs.length) {
        requireThat(
          std &&
            refs(row, "standard").includes(selected.standard_ref) &&
            std.root_workflow_refs.includes(selected.workflow_ref),
          row.id + " 标准与实际入口不一致",
        );
        for (const flow of linked(row, "workflow"))
          requireThat(
            std.root_workflow_refs.includes(flow),
            row.id + " 标准缺少流程 " + flow,
          );
      }
    }
  }
  for (const row of rows)
    for (const type of ["role", "tool", "skill"])
      for (const ref of refs(row, type))
        requireThat(used.has(ref), row.id + " 无调用或未绑定 " + ref);
  return {
    domain: manifest.id,
    version: manifest.version,
    archive_sha256,
    steps,
    stage: installed ? "project" : archive_sha256 ? "archive" : "source",
    runtime: "待核对执行记录",
  };
}

// Receipts are fetched by the caller from the selected project, never from
// executable content inside the ZIP. Incomplete pages fail closed.
export function auditExecution(audit, runtimes) {
  requireThat(
    audit.stage === "project" && audit.steps.length,
    "需要已安装制品的项目配置和实际流程",
  );
  const evidence = [];
  for (const expected of audit.steps) {
    const run = runtimes.find(
      (rt) =>
        rt?.runtime?.status === "completed" &&
        rt.runtime.workflow_ref === expected.flow,
    );
    const executor = run?.plan.steps.find(
      (step) => step.key === expected.key,
    )?.executor;
    const step = run?.runtime.steps.findLast((s) => s.step === expected.key);
    requireThat(
      run?.record?.id &&
        executor &&
        (!expected.tool || executor.tool_ref === expected.tool) &&
        step?.status === "completed" &&
        (!expected.agent || step.agent_revision_id === expected.agent) &&
        expected.outputs.every((p) => step.outputs?.[p]),
      expected.flow + " 缺少已完成的匹配执行 " + expected.key,
    );
    requireThat(
      step?.id && step.input_digest,
      expected.flow + " 缺少已完成的匹配执行 " + expected.key,
    );
    evidence.push({
      instance: run.record.id,
      execution: step.id,
      inputs: step.input_digest,
      outputs: step.outputs,
    });
  }
  return {
    ...audit,
    evidence,
    runtime: "已核对步骤、Agent 和输出编号，仍需独立验证内容与工具回执",
  };
}

// Engineering may bind an unimplemented requirement to newly created objects.
// It cannot rewrite a signed row or replace any pre-existing pinned revision.
export function implementedTeam(plan, mapping) {
  if (!mapping) return plan;
  requireThat(
    mapping.definition_sha256 === digest(plan) &&
      mapping.refs &&
      typeof mapping.refs === "object" &&
      !Array.isArray(mapping.refs),
    "实现清单未绑定本版定义",
  );
  const result = structuredClone(plan);
  for (const [id, refs] of Object.entries(mapping.refs)) {
    const row = result.items.find((item) => item.id === id);
    requireThat(
      row &&
        !row.refs.length &&
        !["na", "reference", "open"].includes(row.method) &&
        Array.isArray(refs) &&
        refs.length,
      id + " 不能覆盖已签引用",
    );
    row.refs = refs;
  }
  return definitionOf(result);
}

export function changeDraft(plan, report, change) {
  const link = report.link;
  requireThat(
    link && report.approval && report.audit?.stage === "project",
    "需要核对签署、交付 ZIP 和目标业务项目",
  );
  const row = plan.items.find((row) => row.id === change.item);
  requireThat(
    row &&
      row.method !== "na" &&
      typeof change.summary === "string" &&
      change.summary.trim(),
    "变更需要原始定义编号和问题说明",
  );
  const project = {
    data: link.business,
    configuration: link.business,
    skill: link.business,
    requirement: link.intake,
    domain: link.engineering,
    platform: link.platform,
  }[change.kind];
  requireThat(
    typeof project === "string" && project,
    "未知变更类型或未关联目标项目",
  );
  return {
    item: row.id,
    kind: change.kind,
    summary: change.summary,
    route: changeTarget(change.kind),
    project,
    origin: link,
  };
}
