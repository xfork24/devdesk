import { createHash } from "node:crypto";
import { entries, object } from "./model-types.mjs";
import { Failure } from "./sdk.mjs";
import {
  projectMethods,
  checkMethodChanges,
  methodPreview,
  bindMethods,
  workflowSelection,
} from "./project-methods.mjs";

const record = (value) =>
  value != null && typeof value === "object" && !Array.isArray(value);
const canonical = (value) =>
  JSON.stringify(value, (_, item) =>
    record(item) ? object(item, (entry) => entry) : item,
  );
export const digest = (value) =>
  createHash("sha256").update(canonical(value)).digest("hex");
const same = (a, b) => canonical(a) === canonical(b);

// Compare the logical model before versioning all references. The ordered
// step list is split by stable id and an independent ordering decision.
export function reconcile(base, team, incoming, decisions = {}) {
  if (
    !base ||
    !team ||
    ![team, incoming].every((m) => m.domain.id === base.domain.id) ||
    !same(team.domain, base.domain) ||
    incoming.domain.revision <= base.domain.revision ||
    incoming.domain.version === base.domain.version
  )
    throw new Failure("缺少同一领域同一版本的生成基线或新版本");
  const conflicts = [],
    changes = [],
    used = new Set();
  function merge(path, old, current, next) {
    if (same(current, next) && same(old, next)) return current;
    if ([old, current, next].every(record)) {
      const result = [];
      const keys = new Set([old, current, next].flatMap((v) => Object.keys(v)));
      for (const key of [...keys].sort()) {
        const v = merge(path + "/" + key, old[key], current[key], next[key]);
        if (v !== undefined) result.push([key, v]);
      }
      return Object.fromEntries(result);
    }
    if (path.endsWith("/steps") && [old, current, next].every(Array.isArray)) {
      const index = (steps) =>
        Object.fromEntries(steps.map((step) => [step.id, step]));
      const contents = merge(path, index(old), index(current), index(next));
      const order = merge(
        path + "/@order",
        ...[old, current, next].map((steps) => steps.map((s) => s.id)),
      );
      if (
        !conflicts.length &&
        !same(Object.keys(contents).sort(), [...order].sort())
      )
        throw new Failure(path + " 步骤次序与保留的步骤不一致");
      return order.map((id) => contents[id]);
    }
    const risk =
      path.startsWith("/bindings/") ||
      path.startsWith("/role_profiles") ||
      path.startsWith("/entry") ||
      path.includes("/submissions") ||
      (path.startsWith("/bindings") && !record(old)) ||
      (path.startsWith("/workers/") && !old) ||
      (path.startsWith("/roles/") && !old) ||
      path.startsWith("/integration_templates") ||
      path === "/goal" ||
      /\/(role|decision|approval|when|evidence|content_checks|operation|worker|producedBy|expires_at|require|timeout|acceptance)(\/|$)/.test(
        path,
      ) ||
      (path.includes("/steps/") &&
        ((!record(old) && record(next)) || next === undefined)) ||
      (old !== undefined && (current === undefined || next === undefined));
    const concurrent =
      !same(current, old) && !same(next, old) && !same(current, next);
    let chosen = same(next, old) ? "team" : "incoming";
    if (concurrent || risk) {
      const expected = digest({ path, old, current, next });
      const answer = decisions[path];
      if (
        !["incoming", "team"].includes(answer?.choose) ||
        answer?.digest !== expected ||
        typeof answer?.reason !== "string" ||
        !answer.reason.trim()
      )
        conflicts.push({
          path,
          digest: expected,
          reason: concurrent ? "双方修改" : "责任、门禁、授权或删除",
          old,
          current,
          next,
        });
      else {
        chosen = answer.choose;
        used.add(path);
      }
    }
    changes.push({ path, chosen });
    return chosen === "team" ? current : next;
  }
  const model = merge("", base, team, incoming);
  if (conflicts.length)
    throw new Failure("需要逐项决定 " + JSON.stringify(conflicts));
  if (entries(decisions).some(([key]) => !used.has(key)))
    throw new Failure("存在不属于本次预演的裁决");
  return {
    model,
    report: {
      base: digest(base),
      adopted: digest(team),
      incoming: digest(incoming),
      changes,
      decisions,
    },
  };
}

async function context(call, id, project_id) {
  const active = await call("query.domain.active", { domain_id: id });
  if (active.active?.id !== id || !active.defaults?.authoring)
    throw new Failure("未激活该生成包");
  const scope = { project_id, domain_epoch: active.epoch };
  const { configuration } = await call("query.project_configuration", scope);
  const state = await call("query.workspace", scope);
  return {
    active,
    scope,
    configuration,
    revision: state.active_project.revision,
  };
}

// Read exact selected revisions, including adopted skills. Unknown assets and
// changed tool grants need a separate explicit change in their native editor.
export async function readSelection(call, project, base, incoming = base) {
  const { active, scope, configuration } = await context(
    call,
    base.domain.id,
    project,
  );
  if (active.defaults.authoring.model_sha256 !== digest(base) || !configuration)
    throw new Failure("基线与活动包或当前项目选择不符");
  const cache = new Map();
  const read = async (ref) => {
    if (cache.has(ref)) return cache.get(ref);
    const { records } = await call("query.configuration_records", {
      ...scope,
      refs: [ref],
    });
    if (records[0]?.id !== ref) throw new Failure("无法读取已采用修订 " + ref);
    cache.set(ref, records[0]);
    return records[0];
  };
  const team = structuredClone(base);
  const selected = configuration.data.role_agent_bindings ?? {};
  const generated = active.defaults.role_agent_bindings ?? {};
  const workflow = await workflowSelection(
    call,
    scope,
    active,
    configuration,
    team,
    read,
    digest,
  );
  const source = (id) => active.sources.find((s) => s.id === id);
  const assets = [];
  const methods = [];
  if (!same(Object.keys(selected).sort(), Object.keys(generated).sort()))
    throw new Failure("已采用岗位集合变化，请先核对岗位版本");
  for (const [role, agent] of entries(selected)) {
    const actual = await read(agent);
    const cap = await read(actual.capability_ref);
    const original = source(source(generated[role]).capability_ref);
    if (
      actual.role_ref !== role ||
      !same(actual.data, source(generated[role]).data) ||
      ![
        "role_refs",
        "model_ref",
        "harness_ref",
        "tools",
        "spec_refs",
        "data",
      ].every((k) => same(cap[k], original[k]))
    )
      throw new Failure("已采用的岗位权限或模型发生变化，需要先裁决 " + role);
    const local = await projectMethods(read, project, role, actual, cap);
    if (local) methods.push(local);
    const retained = new Set(local?.items.map((item) => item.index));
    const generatedSkills = original.skills ?? [];
    if (
      (cap.skills ?? []).length < generatedSkills.length ||
      (cap.skills ?? []).some(
        (ref, index) =>
          !retained.has(index) &&
          ref.split(":")[0] !== generatedSkills[index]?.split(":")[0],
      )
    )
      throw new Failure("已采用 Skill 集合变化 " + role);
    for (const [index, ref] of (cap.skills ?? []).entries()) {
      if (retained.has(index)) continue;
      const skill = await read(ref);
      const key = skill.definition_id.slice(
        (base.domain.id + ".skill.").length,
      );
      if (!team.skills?.[key] || typeof skill.data.body !== "string")
        throw new Failure("无法定位 Skill 共同来源 " + ref);
      team.skills[key].body = skill.data.body;
      assets.push({ ref, hash: skill.content_hash });
    }
  }
  checkMethodChanges(base, incoming, methods, digest);
  return {
    team,
    selection: {
      project,
      configuration_id: configuration.id,
      assets,
      ...(workflow ? { workflow } : {}),
      ...(methods.length ? { methods } : {}),
      package_digest: active.active.digest,
    },
  };
}

// The mutation uses the normal project selection transaction. Installation
// and activation alone never replace a saved project selection.
export async function selectModel(
  call,
  project,
  domain,
  defaults,
  approval,
  rollback,
) {
  const { active, scope, configuration, revision } = await context(
    call,
    domain.id,
    project,
  );
  if (
    !same(defaults, active.defaults) ||
    active.active.version !== domain.version
  )
    throw new Failure("选择版本与活动包不符");
  const prior = configuration?.data;
  if (prior?.standard_ref || prior?.workflow_ref || !defaults.goal_entry)
    throw new Failure(
      "此入口仅处理无固定流程的项目目标，已选规范请使用规范采用预演",
    );
  const authoring = defaults.authoring;
  if (authoring.project_sha256 && authoring.project_sha256 !== digest(project))
    throw new Failure("此候选来自其他项目");
  if (rollback) {
    if (
      !rollback?.applied?.id ||
      !rollback.preview?.previous ||
      rollback.applied.id !== configuration?.id ||
      rollback.preview.selection_id !== configuration?.supersedes ||
      rollback.applied.hash !== configuration?.content_hash ||
      rollback.preview.project_id !== project ||
      digest(rollback.preview) !== rollback.preview_digest ||
      rollback.preview.package_digest !== active.active.digest
    )
      throw new Failure("仅可切回当前选择的上一版本");
    const {
      records: [previous],
    } = await call("query.configuration_records", {
      ...scope,
      refs: [configuration.supersedes],
    });
    if (
      previous?.type !== "project_configuration" ||
      previous.definition_id !== project ||
      previous.data.standard_ref ||
      previous.data.workflow_ref ||
      !same(
        rollback.preview.previous.role_agent_bindings,
        previous.data.role_agent_bindings,
      ) ||
      rollback.preview.previous.orchestrator_role_ref !==
        previous.data.orchestrator_role_ref
    )
      throw new Failure("原选择与回退回执不符");
  } else if (
    configuration &&
    (authoring.parent_selection_sha256 !== digest(configuration.id) ||
      authoring.project_sha256 !== digest(project))
  ) {
    throw new Failure("请根据当前项目选择重新生成并确认候选版本");
  }
  const roles =
    rollback?.preview.previous.role_agent_bindings ??
    defaults.role_agent_bindings;
  const planner =
    rollback?.preview.previous.orchestrator_role_ref ??
    defaults.orchestrator_role_ref;
  const runtime = {};
  for (const [role, assignment] of entries(prior?.role_runtime_bindings)) {
    const target = Object.keys(roles).find(
      (key) => key.split(":")[0] === role.split(":")[0],
    );
    if (!target) throw new Failure("无法保留已授权岗位绑定 " + role);
    runtime[target] = assignment;
  }
  const previous = prior
    ? {
        role_agent_bindings: prior.role_agent_bindings,
        orchestrator_role_ref: prior.orchestrator_role_ref,
      }
    : null;
  const plans = rollback
    ? []
    : await methodPreview(call, scope, prior, active, digest);
  const preview = {
    action: rollback ? "rollback" : "adopt",
    project_id: project,
    project_revision: revision,
    selection_id: configuration?.id ?? null,
    epoch: scope.domain_epoch,
    package_digest: active.active.digest,
    authoring,
    previous,
    ...(plans.length ? { project_methods: plans } : {}),
    role_agent_bindings: roles,
    orchestrator_role_ref: planner,
    role_runtime_bindings: runtime,
  };
  const preview_digest = digest(preview);
  if (!approval) return { preview, preview_digest };
  if (approval !== preview_digest)
    throw new Failure("采用预演已过期，请核对当前项目和包版本");
  const selectedRoles = { ...roles };
  await bindMethods(call, scope, preview_digest, plans, selectedRoles);
  const applied = await call("project.configuration.update", {
    ...scope,
    target: project,
    command_id: "domain-select:" + preview_digest,
    expected_revision: revision,
    payload: {
      ...prior,
      orchestration: { mode: "agent_auto" },
      orchestrator_role_ref: planner,
      role_agent_bindings: selectedRoles,
      role_runtime_bindings: runtime,
      source_configuration_id: configuration?.id,
    },
  });
  const current = await call("query.project_configuration", scope);
  if (
    !same(current.configuration?.data.role_agent_bindings, selectedRoles) ||
    current.configuration?.id !== applied.id
  )
    throw new Failure("提交后选择已变化，请读回项目记录核对 " + applied.id);
  return {
    preview,
    preview_digest,
    applied: { id: applied.id, hash: applied.content_hash },
  };
}
