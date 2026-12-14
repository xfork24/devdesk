// Generated code is fixed. Model data becomes JSON, never executable source.
import { Failure } from "./sdk.mjs";
import { entries, shape, lookup, checkPorts, match } from "./model-types.mjs";

const planTools = [
  "inspect:3",
  "execution-inspect:2",
  "execution-reconcile:3",
  "start:4",
  "step-dispatch:3",
  "step-accept:3",
  "outputs-read:3",
  "decision-request:5",
  "step-input:3",
  "step-retry:3",
  "change-preview:4",
  "change-apply:5",
  "complete:3",
].map((t) => "builtin-tool-workflow-" + t);

const profiles = {
  lead: "builtin-harness-codex-managed:2",
  author: "builtin-harness-dsh-multi-provider:3",
  test: "builtin-harness-pi-managed:2",
  review: "builtin-harness-opencode-managed:2",
  operations: "builtin-harness-zcode-managed:3",
};

function defaultProfile(role) {
  if (/(analyst|architect|coordinator|manager|planner|lead)/.test(role))
    return "lead";
  if (/(tester|acceptance|inspect)/.test(role)) return "test";
  if (/(review|quality)/.test(role)) return "review";
  if (/(operation|deploy|release)/.test(role)) return "operations";
  return "author";
}

export function team(model, sdk, source, operation) {
  const enabled =
    model.goal ||
    model.role_profiles ||
    (model.entry && model.entry.mode !== "rust") ||
    Object.values(model.workflows ?? {}).some((w) =>
      w.steps.some((s) => s.role),
    );
  const defaults = {};
  const roles = new Map(),
    selectedProfiles = new Map(),
    skills = new Map();
  for (const [id, skill] of entries(model.skills)) {
    if (!enabled) throw new Failure("技能需要可执行团队");
    lookup(model.roles, skill.role, "skills/" + id);
    const key = "role." + skill.role;
    if (!skills.has(key)) skills.set(key, []);
    skills
      .get(key)
      .push(source("skill", "skill." + id, id, { body: skill.body }));
  }
  for (const [id] of entries(model.role_profiles))
    lookup(model.roles, id, "role_profiles/" + id);
  function create(key, title, instructions, tools, profile = "lead") {
    const role = source("role", key, title, { instructions });
    if (enabled) {
      const capability = source(
        "capability",
        "cap." + key,
        title,
        {},
        {
          role_refs: [role],
          model_ref:
            profile === "lead"
              ? "builtin-model-gpt-6-2-sol-high:1"
              : "builtin-model-glm-5-3-flash:1",
          harness_ref: lookup(profiles, profile, "role_profiles/" + title),
          skills: skills.get(key) ?? [],
          tools,
        },
      );
      const agent = source(
        "agent",
        "agent." + key,
        title,
        {},
        { role_ref: role, capability_ref: capability },
      );
      defaults.role_agent_bindings[role] = agent;
    }
    return role;
  }
  if (enabled) {
    if (!entries(model.roles).length)
      throw new Failure("业务目标至少需要一个执行角色");
    for (const tool of planTools) {
      const binding = sdk.tools.get(tool);
      if (
        binding?.implementation !== "platform" ||
        !sdk.catalog.platform_handlers.includes(binding.qualified_name)
      )
        throw new Failure("调度能力缺失 " + tool);
    }
    defaults.role_agent_bindings = {};
    defaults.orchestration = { mode: "agent_auto" };
    defaults.orchestrator_role_ref = create(
      "plan.coordinator",
      "业务调度",
      "依次核对目标、必经交付与决定约束，按已授权角色规划和派发。未获确认不得跳过人工决定。新事实只调整受影响的后续工作。",
      planTools,
    );
  }
  for (const [id, instructions] of entries(model.roles)) {
    const binding = model.role_profiles?.[id];
    const profile = binding?.profile ?? defaultProfile(id);
    selectedProfiles.set(id, profile);
    const tools = (binding?.tools ?? []).map(
      (name) => operation(name, "role_profiles/" + id + "/tools").reference,
    );
    roles.set(
      id,
      create(enabled ? "role." + id : id, id, instructions, tools, profile),
    );
  }
  return {
    defaults,
    compile(key, path) {
      const role = roles.get(key);
      if (!role) throw new Failure(path + " 角色未绑定 " + key);
      return {
        executor: { type: "agent", role_ref: role },
        // External providers need network-enabled read access to serve their models.
        harness_permission_ref: ["test", "review", "operations"].includes(
          selectedProfiles.get(key),
        )
          ? "builtin-permission-harness-read-only:2"
          : "builtin-permission-harness-confined-read:1",
        sandbox_permission_ref: "builtin-permission-sandbox-read-only:1",
      };
    },
  };
}

export function workers(model, shapes, files, source, sdk) {
  const handlers = {},
    refs = {},
    programs = {};
  for (const [id, worker] of entries(model.workers)) {
    const name = model.domain.id + "." + id;
    const path = "workers/" + id;
    const input = {
      ...shape(worker.fields, path),
      additionalProperties: false,
    };
    const output = lookup(shapes, worker.output, path);
    const selected = new Map(
      entries(worker.select).map(([target, key]) => {
        if (!input.required.includes(key))
          throw new Failure(path + " 输入未保证 " + key);
        lookup(output.properties, target, path);
        return [target, lookup(input.properties, key, path)];
      }),
    );
    checkPorts(output, selected, path);
    for (const [key, val] of entries(worker.require)) {
      const type = lookup(input.properties, key, path);
      if (
        (type.type === "integer"
          ? !Number.isSafeInteger(val)
          : typeof val !== type.type) ||
        (type.enum && !type.enum.includes(val))
      )
        throw new Failure(path + " 限制值不匹配 " + key);
    }
    handlers[name] = { input_schema: input, output_schema: output };
    programs[name] = { select: worker.select, require: worker.require ?? {} };
    refs[id] = source("tool", "worker." + id, id, {
      qualified_name: name,
      implementation: "domain",
      handler: name,
      ...handlers[name],
    });
  }
  const evidence = {};
  for (const [id, flow] of entries(model.workflows)) {
    const contracts = {};
    for (const step of flow.steps) {
      if (!step.evidence && !step.content_checks) continue;
      const path = "workflows/" + id + "/steps/" + step.id + "/evidence";
      if (step.when) throw new Failure(path + " 不允许跳过必需证据");
      const result = lookup(shapes, step.output, path);
      if (step.content_checks) {
        if (
          !step.role ||
          !entries(step.arguments).length ||
          result.properties.approve?.type !== "boolean" ||
          result.properties.checks?.type !== "array" ||
          result.properties.summary?.type !== "string" ||
          entries(result.properties).length !== 3
        )
          throw new Failure(
            path + " 内容报告需要实际输入和 approve、checks、summary 字段",
          );
        if (step.evidence?.approve && step.evidence.approve.literal !== true)
          throw new Failure(path + " 不得绕过否定报告");
      }
      const verifier = model.domain.id + ".verify." + id + "." + step.id;
      const context = {};
      const expected = {
        ...step.evidence,
        ...(step.content_checks ? { approve: { literal: true } } : {}),
      };
      for (const [field, binding] of entries(expected)) {
        const type = lookup(result.properties, field, path);
        if (
          !result.required.includes(field) ||
          ["object", "array"].includes(type.type)
        )
          throw new Failure(path + " 需要必填标量 " + field);
        if (Object.hasOwn(binding, "literal"))
          match(type, binding.literal, path + "/" + field);
        else {
          if (!binding.input || !binding.pointer)
            throw new Failure(path + " 需指定根输入字段或字面量");
          const source = lookup(
            shapes,
            lookup(flow.inputs, binding.input, path),
            path,
          );
          const key = binding.pointer.slice(1);
          if (!source.required.includes(key))
            throw new Failure(path + " 无法保证依据 " + key);
          checkPorts(
            { properties: { [field]: type } },
            new Map([[field, source.properties[key]]]),
            path,
          );
          context[field] = {
            from: "input",
            port: binding.input,
            pointer: binding.pointer,
          };
        }
      }
      const operation =
        step.operation && lookup(model.bindings, step.operation, path);
      const source = {
        source: { step: step.id, port: step.port ?? "result" },
        ...(operation
          ? { platform_operation: sdk.tools.get(operation)?.qualified_name }
          : {}),
        ...(step.approval ? { human_confirmation: true } : {}),
      };
      contracts[step.id] = {
        verifier,
        context,
        sources: { output: source },
        checks: {
          $completion: ["output"],
          ...(step.approval ? { $confirmation: ["output"] } : {}),
        },
      };
      handlers[verifier] = {
        input_schema: { type: "object" },
        output_schema: {
          type: "object",
          required: ["allowed", "reason"],
          properties: {
            allowed: { type: "boolean" },
            reason: { type: "string" },
          },
        },
      };
      programs[verifier] = { expected, contract: step.id };
    }
    if (entries(contracts).length) evidence[id] = contracts;
  }
  const runtime = entries(handlers).length
    ? { entry: "runtime/worker.mjs", handlers }
    : null;
  if (runtime) {
    files.set(
      runtime.entry,
      `const programs = ${JSON.stringify(programs)};
export const handlers = Object.fromEntries(Object.entries(programs).map(([key,program])=>[key,
  input=>{
    if(program.expected){
      const output=input.facts?.output;
      if(input.contract!==program.contract || !output?.input_digest || !output?.output_digest ||
         output.step!==program.contract || !output.execution_id)
        return {allowed:false,reason:"缺少同一次执行的冻结证据"};
      for(const [field,source] of Object.entries(program.expected)){
        const expected=source.input?input.context?.[field]:source.literal;
        if(expected==null||output.result?.[field]!==expected)
          return {allowed:false,reason:program.contract+" 的交付不满足 "+field};
      }
      return {allowed:true,reason:"交付与证据相符"};
    }
    for(const [field,value] of Object.entries(program.require))
      if(input[field]!==value) throw Object.assign(new Error("未满足 "+field),{code:"condition_failed"});
    return Object.fromEntries(Object.entries(program.select).map(([target,field])=>[target,input[field]]));
  }]));
`,
    );
  }
  return {
    runtime,
    evidence,
    compile(step, types, path) {
      const worker = lookup(model.workers, step.worker, path);
      if (worker.output !== step.output)
        throw new Failure(path + " 处理器输出不符 " + worker.output);
      checkPorts(
        handlers[model.domain.id + "." + step.worker].input_schema,
        types,
        path,
      );
      return refs[step.worker];
    },
  };
}

export function child(model, step, types, shapes, path) {
  const child = lookup(model.workflows, step.workflow, path);
  const result = child.steps.find((s) => s.id === child.result);
  if (
    !result ||
    result.when ||
    result.output !== step.output ||
    (step.port && step.port !== "result")
  )
    throw new Failure(path + " 子流程需要同型无条件 result 输出");
  if (entries(child.inputs).length !== types.size)
    throw new Failure(path + " 子流程输入数量不符");
  for (const [port, key] of entries(child.inputs)) {
    const field = types.get(port);
    if (field !== lookup(shapes, key, path))
      throw new Failure(path + " 子流程 " + port + " 需要完整的 " + key);
  }
}

export function validateNesting(workflows) {
  const depth = new Map();
  function count(key, active) {
    if (depth.has(key)) return depth.get(key);
    if (active.has(key) || active.size >= 8)
      throw new Failure("workflows/" + key + " 循环或嵌套过深");
    active.add(key);
    const steps = lookup(workflows, key, "workflows").steps;
    const n =
      1 +
      Math.max(
        0,
        ...steps
          .filter((s) => s.workflow)
          .map((s) => count(s.workflow, active)),
      );
    if (n > 8) throw new Failure("workflows/" + key + " 嵌套过深");
    active.delete(key);
    depth.set(key, n);
    return n;
  }
  for (const [key] of entries(workflows)) count(key, new Set());
}
