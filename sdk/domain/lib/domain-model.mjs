import { createHash } from "node:crypto";
import { Failure } from "./sdk.mjs";

const entries = (items = {}) =>
  Object.entries(items).sort(([left], [right]) =>
    left < right ? -1 : left > right ? 1 : 0,
  );
const object = (items, transform) =>
  Object.fromEntries(entries(items).map(transform));
const shape = (fields) => ({
  type: "object",
  required: entries(fields).map(([key]) => key),
  properties: object(fields, ([key, type]) => [key, { type }]),
});

function lookup(items, key, location) {
  if (!items || !Object.hasOwn(items, key))
    throw new Failure(`${location} 引用了未定义的 ${key}`);
  return items[key];
}

// Only called with a fresh Host preview. These files are design inputs. The
// planner must re-read the same digest and subject from the issuing Host.
export function discussionModel(view, { id, project_id = null }, digest) {
  const { basis, confirmation } = view;
  // Keys in the v1 rule grammar are ASCII and start with a letter. Rebuild
  // the Host's sorted JSON before hashing, independently of transport order.
  const bytes = JSON.stringify(basis, (_, v) =>
    v && typeof v === "object" && !Array.isArray(v) ? object(v, (entry) => entry) : v,
  );
  if (
    !confirmation?.subject_id ||
    basis.session_id !== id ||
    basis.project_id !== project_id ||
    basis.rules.version !== 1 ||
    basis.rules.issues.length ||
    digest !== view.digest ||
    createHash("sha256").update(bytes).digest("hex") !== digest
  )
    throw new Failure("请在原讨论范围确认最新规则并核对摘要");

  const { draft, order } = basis.rules;
  const rules = new Map(draft.rules.map((r) => [r.id, r]));
  const deliveries = new Map();
  const entities = new Map();
  for (const key of order) {
    const rule = rules.get(key);
    if (!rule || rule.needs.some((dep) => !deliveries.has(dep)))
      throw new Failure("规则与前置顺序不一致");
    rules.delete(key);
    entities.set(rule.object, { name: rule.object, fields: { state: "string" } });
    deliveries.set(key, {
      name: rule.delivery,
      fields: { evidence: "string" },
      acceptance: rule.accept,
    });
  }
  if (!order.length || draft.rules.length !== deliveries.size || rules.size)
    throw new Failure("规则数量与编译顺序不符");
  return {
    schema_version: 1,
    domain: { id: `rules-${digest.slice(0, 24)}`, name: draft.goal, revision: 1, version: "0.0.1" },
    roles: {},
    bindings: {},
    entities: Object.fromEntries(entities),
    deliveries: Object.fromEntries(deliveries),
  };
}

// The pilot emits only configuration sources. Executable implementations stay in
// the regular SDK/Host contracts; the compiler has no model or network calls.
export function compileDomainModel(model, sdk) {
  const { domain, roles, entities, deliveries, workflows, bindings } = model;
  const ref = (key) => `${domain.id}.${key}:${domain.revision}`;
  const files = new Map();
  const types = {};
  const requires = new Set();
  const identities = new Set();

  function source(type, key, name, data, references = {}) {
    const identity = `${domain.id}.${key}`;
    if (identities.has(identity)) throw new Failure(`重复配置标识 ${identity}`);
    identities.add(identity);
    const file = `${type}/${key}-v${domain.revision}.json`;
    (types[type] ??= []).push(file);
    files.set(`catalog/${file}`, {
      type,
      identity,
      revision: domain.revision,
      scope: "global",
      name,
      ...references,
      data,
    });
    return ref(key);
  }

  function operation(alias, location) {
    const reference = lookup(bindings, alias, location);
    const tool = sdk.tools.get(reference);
    const handler = tool?.qualified_name;
    if (
      tool?.implementation !== "platform" ||
      !sdk.catalog.platform_handlers.includes(handler)
    )
      throw new Failure(
        `${location} 的操作 ${alias} 无法使用已绑定能力 ${reference}`,
      );
    const group = sdk.catalog.extensions.find(({ handlers }) =>
      handlers.includes(handler),
    );
    if (group) requires.add(`${group.id}/${group.version}`);
    return { reference, tool };
  }

  for (const [key, instructions] of entries(roles))
    source("role", key, key, { instructions });
  for (const [key, delivery] of entries(deliveries)) {
    const data = { format: "json", content_schema: shape(delivery.fields) };
    if (delivery.producedBy)
      data.producer = {
        kind: "platform",
        tools: [
          operation(delivery.producedBy, `deliveries/${key}`).tool
            .qualified_name,
        ],
      };
    const specification = source("spec", `spec.${key}`, delivery.name, {
      schema_version: 3,
      body: delivery.acceptance,
      checks: [
        {
          key: "acceptance",
          name: delivery.name,
          instructions: delivery.acceptance,
        },
      ],
    });
    source("delivery_type", key, delivery.name, data, {
      spec_refs: [specification],
    });
  }

  const byWorkflow = {};
  for (const [key, workflow] of entries(workflows)) {
    const location = `workflows/${key}`;
    const inputs = object(workflow.inputs, ([port, delivery]) => {
      lookup(deliveries, delivery, `${location}/inputs/${port}`);
      return [port, { delivery_ref: ref(delivery) }];
    });
    const seen = new Set();
    const steps = workflow.steps.map((step) => {
      const stepLocation = `${location}/steps/${step.id}`;
      if (seen.has(step.id)) throw new Failure(`步骤重复 ${stepLocation}`);
      const dependencies = step.after ?? [];
      if (dependencies.some((id) => !seen.has(id)))
        throw new Failure(`${stepLocation} 的前置步骤必须出现在它之前`);
      seen.add(step.id);
      const { reference } = operation(step.operation, stepLocation);
      const delivery = lookup(deliveries, step.output, stepLocation);
      if (delivery.producedBy && delivery.producedBy !== step.operation)
        throw new Failure(`${stepLocation} 的操作与交付物来源不一致`);
      const bindings = object(step.arguments, ([argument, value]) => {
        if (Object.hasOwn(value, "literal"))
          return [argument, { type: "constant", value: value.literal }];
        lookup(inputs, value.input, `${stepLocation}/arguments/${argument}`);
        const source = { step: "$input", port: value.input };
        if (value.pointer !== undefined) source.pointer = value.pointer;
        return [argument, { type: "source", source }];
      });
      return {
        key: step.id,
        name: step.name,
        stage: "work",
        dependencies,
        executor: { type: "tool", tool_ref: reference, arguments: bindings },
        outputs: { result: { delivery_ref: ref(step.output) } },
        ...(step.approval ? { confirmation: step.approval } : {}),
      };
    });
    byWorkflow[key] = { inputs, steps };
    source("workflow", key, workflow.name, {
      schema_version: 6,
      stages: [{ key: "work", name: workflow.name }],
      inputs,
      steps,
    });
  }

  const entityTypes = object(entities, ([key, definition]) => [
    ref(key),
    {
      name: definition.name,
      schema: { ...shape(definition.fields), additionalProperties: false },
      relations: object(definition.relations, ([name, relation]) => {
        lookup(entities, relation.target, `entities/${key}/relations/${name}`);
        return [
          name,
          { target: ref(relation.target), max_items: relation.max },
        ];
      }),
      workflows: Object.fromEntries(
        entries(definition.workflows).map(([key, input]) => {
          const workflow = lookup(byWorkflow, key, `entities/workflows/${key}`);
          lookup(workflow.inputs, input, `entities/workflows/${key}`);
          return [ref(key), { input, outputs: {} }];
        }),
      ),
    },
  ]);
  files.set("catalog/manifest.json", {
    schema_version: 1,
    bundle_version: `domain-model-${domain.id}-${domain.version}`,
    types,
    defaults: "defaults.json",
  });
  files.set("catalog/defaults.json", {});
  files.set("domain.json", {
    id: domain.id,
    version: domain.version,
    requires: {
      extensions: [...requires].sort(),
      rpc: [
        "domain.project.create",
        ...(Object.keys(entityTypes).length ? ["domain.entity.put"] : []),
        ...(Object.keys(byWorkflow).length
          ? ["domain.workflow.start", "query.domain.workflow"]
          : []),
      ],
    },
    ...(Object.keys(entityTypes).length
      ? { entity_types: "configurations/entity-types/model.json" }
      : {}),
  });
  if (Object.keys(entityTypes).length)
    files.set("configurations/entity-types/model.json", entityTypes);
  return files;
}
