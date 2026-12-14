// Project-only Skill references are carried by the adopting project. Neither
// the private text nor the project-local identifiers enter generated defaults.
import { entries } from "./model-types.mjs";
import { Failure } from "./sdk.mjs";

export async function projectMethods(read, project, role, agent, capability) {
  const scope = "project:" + project;
  const items = [];
  for (const [index, ref] of (capability.skills ?? []).entries()) {
    const skill = await read(ref);
    if (skill.scope !== scope) continue;
    if (
      skill.type !== "skill" ||
      !skill.immutable ||
      !skill.content_hash ||
      agent.scope !== scope ||
      capability.scope !== scope ||
      agent.rsi_agent_ref
    ) {
      throw new Failure("无法核对项目个人方法及其绑定 " + role);
    }
    items.push({ index, ref, hash: skill.content_hash });
  }
  if (!items.length) return null;
  return { role, agent: agent.id, capability: capability.id, items };
}

export function checkMethodChanges(base, incoming, methods, digest) {
  const conflicts = [];
  for (const method of methods) {
    const role = method.role.split(":")[0];
    const rolePrefix = base.domain.id + ".role.";
    const key = role.startsWith(rolePrefix)
      ? role.slice(rolePrefix.length)
      : role;
    const associated = (model) => ({
      role: model.roles?.[key],
      profile: model.role_profiles?.[key],
      skills: entries(model.skills).filter(([, skill]) => skill.role === key),
    });
    const old = associated(base);
    const next = associated(incoming);
    if (digest(old) !== digest(next)) {
      conflicts.push({
        path: "/roles/" + key,
        old,
        next,
        current: method.items.map(({ ref, hash }) => ({ ref, hash })),
        impact: "岗位定义、能力或生成的技能变化，先核对本项目已采用的方法。",
      });
    }
  }
  if (conflicts.length)
    throw new Failure("项目方法需要逐项决定 " + JSON.stringify(conflicts));
}

export async function methodPreview(call, scope, prior, active, digest) {
  const expected = active.defaults.authoring.project_methods_sha256;
  if (!prior && !expected) return [];
  const source = async (ref) => {
    const {
      records: [record],
    } = await call("query.configuration_records", { ...scope, refs: [ref] });
    if (record?.id !== ref) throw new Failure("当前项目无法核实修订 " + ref);
    return record;
  };
  const generated = active.defaults.role_agent_bindings;
  const methods = [];
  const plans = [];
  for (const [role, agent] of entries(prior?.role_agent_bindings)) {
    const actual = await source(agent);
    if (actual.scope !== "project:" + scope.project_id) continue;
    const original = await source(actual.capability_ref);
    const local = await projectMethods(
      source,
      scope.project_id,
      role,
      actual,
      original,
    );
    if (!local) continue;
    methods.push(local);
    const next = Object.keys(generated).find(
      (key) => key.split(":")[0] === role.split(":")[0],
    );
    if (!next) throw new Failure("岗位已移除，不能自动迁移个人方法 " + role);
    const nextAgent = await source(generated[next]);
    const cap = await source(nextAgent.capability_ref);
    const fields = ["model_ref", "harness_ref", "tools", "spec_refs", "data"];
    if (
      nextAgent.role_ref !== next ||
      actual.role_ref !== role ||
      digest(actual.data) !== digest(nextAgent.data) ||
      !fields.every(
        (key) => digest(original[key] ?? null) === digest(cap[key] ?? null),
      ) ||
      digest((await source(role)).data) !== digest((await source(next)).data)
    )
      throw new Failure("岗位授权或职责变化，不能自动迁移个人方法 " + role);
    const skills = [...(cap.skills ?? [])];
    for (const { index, ref } of local.items) {
      if (index > skills.length)
        throw new Failure("原岗位的技能顺序不再适用 " + role);
      skills[index] = ref;
    }
    plans.push({
      role: next,
      agent: nextAgent.id,
      capability: cap.id,
      skills,
      retained: local.items,
    });
  }
  if (methods.length ? digest(methods) !== expected : expected)
    throw new Failure("个人方法与生成依据不符，请重新生成并预演");
  return plans;
}

// Create immutable project-scoped sources only after approving this exact plan.
// Replay remains idempotent even when the subsequent project selection fails.
export async function bindMethods(call, scope, preview_digest, plans, roles) {
  for (const plan of plans) {
    const { records } = await call("query.configuration_records", {
      ...scope,
      refs: [plan.agent, plan.capability],
    });
    const cap = records.find((row) => row.id === plan.capability);
    const agent = records.find((row) => row.id === plan.agent);
    if (
      !cap ||
      agent?.capability_ref !== cap.id ||
      agent.role_ref !== plan.role
    )
      throw new Failure("岗位预演依据失效 " + plan.role);
    const create = async (kind, row, refs) => {
      const created = await call(kind + ".create", {
        ...scope,
        command_id: ["domain-method", preview_digest, plan.role, kind].join(
          ":",
        ),
        payload: {
          name: row.name,
          data: row.data,
          scope: "project:" + scope.project_id,
          ...refs,
        },
      });
      if (!created.id) throw new Failure("项目方法绑定未确认 " + plan.role);
      return created.id;
    };
    const capability_ref = await create("capability", cap, {
      model_ref: cap.model_ref,
      harness_ref: cap.harness_ref,
      role_refs: [plan.role],
      tools: cap.tools,
      spec_refs: cap.spec_refs,
      skills: plan.skills,
    });
    roles[plan.role] = await create("agent", agent, {
      role_ref: plan.role,
      capability_ref,
    });
  }
}

// Project Standard substitutions are materialized by the Host. Only field
// references that round-trip through the DSL are safe to project into a new
// shared package. Private literals and structural changes require a decision.
export async function workflowSelection(
  call,
  scope,
  active,
  configuration,
  team,
  read,
  digest,
) {
  const selected = configuration.data;
  const standard = active.defaults.standard_ref;
  if (!standard && !selected.standard_ref) {
    if (
      selected.workflow_ref &&
      selected.workflow_ref !== active.defaults.workflow_ref
    )
      throw new Failure(
        "当前项目已改选流程，请先核对已采用来源 " + selected.workflow_ref,
      );
    return null;
  }
  if (!standard || selected.standard_ref !== standard)
    throw new Failure("项目采用的 Standard 与生成基线不符");
  const saved = selected.standard_provenance;
  const overrides = saved?.overrides ?? [];
  const preview = await call("query.project_standard_preview", {
    ...scope,
    standard_ref: standard,
    standard_overrides: overrides,
    harness_permission_ref: selected.harness_permission_ref,
  });
  if (
    !preview.provenance?.snapshot_digest ||
    preview.default_workflow_ref !== selected.workflow_ref ||
    (saved?.snapshot_digest &&
      saved.snapshot_digest !== preview.provenance.snapshot_digest)
  )
    throw new Failure("已采用的流程或来源闭包已经变化");
  const result = {
    standard_ref: standard,
    snapshot_digest: preview.provenance.snapshot_digest,
    overrides,
  };
  for (const { source_ref, replacement_ref } of overrides) {
    const from = await read(source_ref);
    const to = await read(replacement_ref);
    const logical = from.definition_id.slice((team.domain.id + ".").length);
    const flow = team.workflows?.[logical];
    const unsupported = () =>
      new Failure(
        "当前流程改进无法无损生成，需要核对来源 " +
          source_ref +
          " 和 " +
          replacement_ref,
      );
    if (
      !flow ||
      from.type !== "workflow" ||
      to.type !== "workflow" ||
      from.id !== team.domain.id + "." + logical + ":" + team.domain.revision
    )
      throw unsupported();
    const projected = structuredClone(from.data);
    for (const step of projected.steps) {
      if (step.executor?.type !== "tool") continue;
      const actual = to.data.steps?.find((s) => s.key === step.key);
      const definition = flow.steps.find((s) => s.id === step.key);
      if (!actual || !definition) throw unsupported();
      for (const [name, before] of entries(step.executor.arguments)) {
        const after = actual.executor?.arguments?.[name];
        if (
          before.type !== "source" ||
          after?.type !== "source" ||
          before.source.pointer === after.source.pointer
        )
          continue;
        const value = definition.arguments?.[name];
        if (
          !value ||
          typeof after.source.pointer !== "string" ||
          before.source.pointer !== value.pointer
        )
          throw unsupported();
        value.pointer = after.source.pointer;
        step.executor.arguments[name].source.pointer = value.pointer;
      }
    }
    if (digest(projected) !== digest(to.data)) {
      // A Host-published edit has explicit default fields while a generated
      // definition can omit them. Compare both through the same compiler.
      const normalized = async (document) => {
        const view = await call("query.workflow_preview", {
          ...scope,
          document,
        });
        if (view.valid !== true || !view.document) throw unsupported();
        return digest(view.document);
      };
      if ((await normalized(projected)) !== (await normalized(to.data)))
        throw unsupported();
    }
  }
  return result;
}
