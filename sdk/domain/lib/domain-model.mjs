import { createHash } from "node:crypto";
import { digest } from "./model-revision.mjs";
import { compileService } from "./service-model.mjs";
import { goalPage } from "./model-goal.mjs";
import { team, workers, child, validateNesting } from "./model-team.mjs";
import { Failure } from "./sdk.mjs";

import {
  entries,
  object,
  shape,
  lookup,
  resolveBindings,
  checkPorts,
} from "./model-types.mjs";

// Only called with a fresh Host preview. These files are design inputs. The
// planner must re-read the same digest and subject from the issuing Host.
export function discussionModel(view, { id, project_id = null }, digest) {
  const { basis, confirmation } = view;
  // Keys in the v1 rule grammar are ASCII and start with a letter. Rebuild
  // the Host's sorted JSON before hashing, independently of transport order.
  const bytes = JSON.stringify(basis, (_, v) =>
    v && typeof v === "object" && !Array.isArray(v)
      ? object(v, (entry) => entry)
      : v,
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
  const entities = new Map(),
    roles = new Map(),
    steps = [];
  for (const key of order) {
    const rule = rules.get(key);
    if (!rule || rule.needs.some((dep) => !deliveries.has(dep)))
      throw new Failure("规则与前置顺序不一致");
    rules.delete(key);
    const report =
      rule.role &&
      rule.decision_by &&
      (basis.rules.dependencies?.[key] ?? rule.needs).length;
    if (rule.role) {
      if (
        rule.role_ref &&
        rule.role_ref !==
          basis.domain_id + ".role." + rule.role + ":" + basis.domain_revision
      )
        throw new Failure(
          "规则 " +
            key +
            " 已固定项目岗位版本，请在原项目交接，不能复制为其他角色",
        );
      if (rule.material && rule.material.scope !== "package")
        throw new Failure("规则 " + key + " 的材料尚未授权发布");
      const needs = basis.rules.dependencies?.[key] ?? rule.needs;
      roles.set(
        rule.role,
        "按业务义务负责 " + rule.role + "，给出证据，例外时提交决定。",
      );
      steps.push({
        id: key,
        name: rule.object + " " + rule.from + " → " + rule.to,
        role: rule.role,
        after: needs,
        arguments: Object.fromEntries(needs.map((step) => [step, { step }])),
        port: rule.delivery,
        output: key,
        ...(rule.within_minutes
          ? { timeout: Math.min(86400, rule.within_minutes * 60) }
          : {}),
        ...(report ? { content_checks: true } : {}),
        ...(rule.material?.expires_at
          ? { expires_at: rule.material.expires_at }
          : {}),
        ...(rule.decision_by
          ? {
              approval: "human",
              decision: Object.fromEntries(
                [
                  "decision_by",
                  "reviewers",
                  "minimum_approvals",
                  "within_minutes",
                  "escalation",
                ]
                  .filter((k) => rule[k] != null)
                  .map((k) => [k, rule[k]]),
              ),
            }
          : {}),
      });
    }
    entities.set(rule.object, {
      name: rule.object,
      fields: { state: "string" },
    });
    deliveries.set(key, {
      name: rule.delivery,
      fields: report
        ? { approve: "boolean", summary: "string", checks: "array" }
        : { evidence: "string" },
      acceptance: rule.role
        ? [
            rule.accept,
            "拒绝条件 " + rule.reject,
            "例外 " + rule.exception,
            "正例 " + rule.positive,
            "反例 " + rule.negative,
          ].join("\n")
        : rule.accept,
    });
  }
  if (!order.length || draft.rules.length !== deliveries.size || rules.size)
    throw new Failure("规则数量与编译顺序不符");
  return {
    schema_version: 1,
    domain: {
      id:
        basis.domain_id ??
        "rules-" +
          createHash("sha256")
            .update(JSON.stringify([project_id, id]))
            .digest("hex")
            .slice(0, 24),
      name: draft.goal,
      revision: basis.domain_revision ?? 1,
      version: "0.0." + (basis.domain_revision ?? 1),
    },
    roles: Object.fromEntries(roles),
    ...(steps.length
      ? { workflows: { obligations: { name: draft.goal, steps } } }
      : {}),
    bindings: {},
    entities: Object.fromEntries(entities),
    deliveries: Object.fromEntries(deliveries),
  };
}

// --print and --describe advertise the same executable catalog. Descriptions
// are optional diagnostics. Keep their complete hash on the external
// capability receipt while hashing only the contract used by the compiler.
function catalogDigest(catalog) {
  const { discovery: _details, ...contract } = catalog;
  for (const key of ["core_inputs", "platform_handlers", "rpc"])
    if (contract[key]) contract[key] = [...contract[key]].sort();
  if (contract.extensions)
    contract.extensions = contract.extensions
      .map((entry) => {
        const group = { ...entry };
        for (const key of [
          "core_inputs",
          "provided_inputs",
          "handlers",
          "hooks",
        ])
          if (Array.isArray(group[key])) group[key] = [...group[key]].sort();
        return group;
      })
      .sort((a, b) =>
        a.id < b.id ? -1 : a.id > b.id ? 1 : a.version - b.version,
      );
  return digest(contract);
}

// The pilot emits only configuration sources. Executable implementations stay in
// the regular SDK/Host contracts; the compiler has no model or network calls.
export function compileDomainModel(model, sdk, proof, report) {
  if (model.kind === "service") return compileService(model);
  const { domain, entities, deliveries, workflows, bindings } = model;
  const ref = (key) => `${domain.id}.${key}:${domain.revision}`;
  const shapes = object(deliveries, ([key, d]) => [
    key,
    shape(d.fields, "deliveries/" + key),
  ]);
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

  validateNesting(workflows);
  const agents = team(model, sdk, source, operation);
  const worker = workers(model, shapes, files, source, sdk);
  for (const [key, delivery] of entries(deliveries)) {
    const data = { format: "json", content_schema: shapes[key] };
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
    const seen = Object.create(null);
    const steps = workflow.steps.map((step) => {
      const stepLocation = `${location}/steps/${step.id}`;
      if (Object.hasOwn(seen, step.id))
        throw new Failure(`步骤重复 ${stepLocation}`);
      const dependencies = step.after ?? [];
      if (dependencies.some((id) => !Object.hasOwn(seen, id)))
        throw new Failure(`${stepLocation} 的前置步骤必须出现在它之前`);
      const delivery = lookup(deliveries, step.output, stepLocation);
      if (delivery.producedBy && delivery.producedBy !== step.operation)
        throw new Failure(`${stepLocation} 的操作与交付物来源不一致`);
      const { args, condition, types } = resolveBindings(
        step,
        stepLocation,
        workflow.inputs,
        seen,
        shapes,
      );
      let assignment;
      if (step.role) {
        assignment = {
          ...agents.compile(step.role, stepLocation),
          inputs: args,
          task_instructions: step.name + "\n" + delivery.acceptance,
        };
      } else if (step.workflow) {
        child(model, step, types, shapes, stepLocation);
        assignment = {
          executor: { type: "workflow", workflow_ref: ref(step.workflow) },
          inputs: args,
        };
      } else if (step.worker) {
        assignment = {
          executor: {
            type: "tool",
            tool_ref: worker.compile(step, types, stepLocation),
            arguments: args,
          },
        };
      } else {
        const { reference, tool } = operation(step.operation, stepLocation);
        assignment = {
          executor: { type: "tool", tool_ref: reference, arguments: args },
        };
        checkPorts(tool.input_schema, types, stepLocation + "/arguments");
        const output = shapes[step.output];
        if (tool.output_schema?.properties)
          checkPorts(
            output,
            new Map(entries(tool.output_schema.properties)),
            stepLocation + "/outputs/" + step.output,
          );
      }
      const tags = [];
      if (step.expires_at)
        tags.push("business-material-expires:" + step.expires_at);
      if (step.decision) {
        const { reviewers, minimum_approvals, escalation, within_minutes } =
          step.decision;
        if (
          step.approval !== "human" ||
          (minimum_approvals ?? 0) > (reviewers?.length ?? 0) ||
          (escalation && !within_minutes) ||
          ![step.decision.decision_by, ...(reviewers ?? [])].every((s) =>
            s.trim(),
          )
        )
          throw new Failure(stepLocation + " 的会签岗位、时限或审核人数不符");
        tags.push(
          "business-decision:" +
            JSON.stringify({ id: step.id, ...step.decision }),
        );
      }
      return {
        key: step.id,
        name: step.name,
        stage: "work",
        dependencies,
        ...assignment,
        ...(tags.length ? { tags } : {}),
        ...(step.content_checks
          ? { spec_refs: [ref("spec." + step.output)] }
          : {}),
        ...(step.timeout
          ? {
              budget: {
                max_turns: 8,
                retry_limit: 5,
                timeout_seconds: step.timeout,
              },
            }
          : {}),
        ...(condition ? { condition } : {}),
        outputs: {
          [step.port ?? "result"]: {
            delivery_ref: ref(step.output),
            ...(step.content_checks ? { content_checks: true } : {}),
          },
        },
        ...(step.approval ? { confirmation: step.approval } : {}),
      };
    });
    const result =
      workflow.result && lookup(seen, workflow.result, location).step;
    if (result?.when) throw new Failure(location + " 不能导出条件结果");
    byWorkflow[key] = { inputs, steps };
    source("workflow", key, workflow.name, {
      schema_version: 6,
      ...(Object.hasOwn(worker.evidence, key)
        ? { operation_evidence: worker.evidence[key] }
        : {}),
      ...(agents.defaults.orchestrator_role_ref
        ? { orchestrator_role_ref: agents.defaults.orchestrator_role_ref }
        : {}),
      ...(result
        ? {
            outputs: {
              result: { step: result.id, port: result.port ?? "result" },
            },
          }
        : {}),
      stages: [{ key: "work", name: workflow.name }],
      inputs,
      steps,
    });
  }

  for (const [name, entity] of entries(entities))
    for (const [workflow] of entries(entity.submissions))
      lookup(entity.workflows, workflow, "entities/" + name + "/submissions");
  const entityTypes = object(entities, ([owner, definition]) => {
    const key = owner;
    return [
      ref(key),
      {
        name: definition.name,
        schema: {
          ...shape(definition.fields, "entities/" + key, definition.lifecycle),
          additionalProperties: false,
        },
        relations: object(definition.relations, ([name, relation]) => {
          lookup(
            entities,
            relation.target,
            `entities/${key}/relations/${name}`,
          );
          if (relation.min > relation.max)
            throw new Failure(
              "entities/" + key + "/relations/" + name + " 基数下限超过上限",
            );
          return [
            name,
            {
              target: ref(relation.target),
              min_items: relation.min ?? 0,
              max_items: relation.max,
            },
          ];
        }),
        workflows: Object.fromEntries(
          entries(definition.workflows).map(([key, input]) => {
            const workflow = lookup(
              byWorkflow,
              key,
              `entities/workflows/${key}`,
            );
            lookup(workflow.inputs, input, "entities/workflows/" + key);
            const target = shapes[workflows[key].inputs[input]];
            const provided = shape(definition.fields, "entities/" + key);
            checkPorts(
              target,
              new Map(entries(provided.properties)),
              "entities/workflows/" + key + "/" + input,
            );
            if (
              target.required.some(
                (field) => !provided.required.includes(field),
              )
            )
              throw new Failure(
                "entities/workflows/" + key + "/" + input + " 必填字段无法保证",
              );
            const submission = definition.submissions?.[key];
            if (!submission) return [ref(key), { input, outputs: {} }];
            const destination = "entities/" + owner + "/submissions/" + key;
            const entity = lookup(entities, submission.entity, destination);
            const result = workflows[key].result;
            const step = workflows[key].steps.find(
              (item) => item.id === result,
            );
            if (!step) throw new Failure(destination + " 缺少最终交付");
            const schema = shape(entity.fields, destination);
            const produced = shapes[step.output];
            checkPorts(
              { ...schema, additionalProperties: false },
              new Map(entries(produced.properties)),
              destination,
            );
            if (
              schema.required.some(
                (field) => !produced.required.includes(field),
              )
            )
              throw new Failure(destination + " 缺少必填输出");
            const relation = submission.owner_relation;
            if (
              relation &&
              lookup(entity.relations, relation, destination).target !== owner
            )
              throw new Failure(destination + " 归属关系不符");
            return [
              ref(key),
              {
                input,
                outputs: { result: ref(submission.entity) },
                ...(relation
                  ? { owner_relations: { result: [relation] } }
                  : {}),
              },
            ];
          }),
        ),
      },
    ];
  });
  if (model.entry) {
    if (model.goal) throw new Failure("配置入口与纯目标入口不能混用");
    const { workflow, mode } = model.entry;
    lookup(byWorkflow, workflow, "entry/workflow");
    const rootRefs = [
      ...new Set(
        Object.values(entityTypes).flatMap((entity) =>
          Object.keys(entity.workflows),
        ),
      ),
    ].sort();
    if (!rootRefs.includes(ref(workflow)))
      throw new Failure("entry/workflow 需要绑定工作对象");
    const standard = source(
      "standard",
      "standard",
      domain.name,
      { schema_version: 4 },
      { root_workflow_refs: rootRefs, default_workflow_ref: ref(workflow) },
    );
    Object.assign(agents.defaults, {
      standard_ref: standard,
      workflow_ref: ref(workflow),
      orchestration: { mode },
    });
  }
  files.set("catalog/manifest.json", {
    schema_version: 1,
    bundle_version: `domain-model-${domain.id}-${domain.version}`,
    types,
    defaults: "defaults.json",
  });
  if (model.goal) agents.defaults.goal_entry = true;
  if (sdk.catalog) {
    agents.defaults.authoring = {
      schema_version: 1,
      generator: "devdesk-domain/v1",
      sdk_version: sdk.catalog.host_version ?? sdk.catalog.version,
      catalog_sha256: catalogDigest(sdk.catalog),
      model_sha256: digest(model),
      sources_sha256: digest(Object.fromEntries(files)),
      ...(proof ? { confirmation_digest: proof.digest } : {}),
      ...(report
        ? {
            merge_sha256: digest(report),
            base_sha256: report.base,
            changes: report.changes,
          }
        : {}),
      ...(report?.selection
        ? {
            project_sha256: digest(report.selection.project),
            parent_selection_sha256: digest(report.selection.configuration_id),
            ...(report.selection.methods
              ? { project_methods_sha256: digest(report.selection.methods) }
              : {}),
          }
        : {}),
    };
  }
  files.set("catalog/defaults.json", agents.defaults);
  if (worker.runtime || agents.defaults.orchestration)
    writeContractTest(files, agents.defaults, worker.runtime);
  const templates = "configurations/integration-templates/model.json";
  if (model.integration_templates) {
    for (const key of Object.keys(model.integration_templates))
      if (!key.startsWith(domain.id + "."))
        throw new Failure(
          "integration_templates/" + key + " 需要使用本包命名空间",
        );
    files.set(templates, model.integration_templates);
  }
  files.set("domain.json", {
    ...(files.has("tests/contract.test.mjs") ? { exclude: ["tests"] } : {}),
    ...(worker.runtime ? { runtime: worker.runtime } : {}),
    ...(model.goal ? { ui: goalPage(files, domain.id, domain.name) } : {}),
    ...(model.integration_templates
      ? { integration_templates: templates }
      : {}),
    id: domain.id,
    version: domain.version,
    requires: {
      extensions: [...requires].sort(),
      rpc: [
        "domain.project.create",
        ...(Object.keys(entityTypes).length ? ["domain.entity.put"] : []),
        ...(model.goal ? ["query.workspace"] : []),
        ...(model.goal || Object.keys(byWorkflow).length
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

function writeContractTest(files, defaults, runtime) {
  files.set(
    "tests/contract.test.mjs",
    [
      'import test from "node:test";',
      'import assert from "node:assert/strict";',
      'import { readFileSync } from "node:fs";',
      'test("generated contract bindings", () => {',
      'const read = path => JSON.parse(readFileSync(new URL("../"+path,import.meta.url)));',
      'assert.deepEqual(read("catalog/defaults.json"),' +
        JSON.stringify(defaults) +
        ");",
      'assert.deepEqual(read("domain.json").runtime?.handlers??{},' +
        JSON.stringify(runtime?.handlers ?? {}) +
        ");",
      "});",
      "",
    ].join("\n"),
  );
}

// Package builders may enrich generated source records before writing the catalog.
// Recompute the same pre-defaults source set as the compiler, without hashing
// derived tests or web resources that may themselves embed project defaults.
export function refreshCatalogDigest(files) {
  const defaults = files.get("catalog/defaults.json");
  if (!defaults?.authoring) throw new Failure("缺少可更新的生成来源");
  const runtime = files.get("domain.json").runtime;
  const sourceFiles = [...files].filter(
    ([file]) =>
      (file.startsWith("catalog/") && file !== "catalog/defaults.json") ||
      file === runtime?.entry,
  );
  defaults.authoring.sources_sha256 = digest(Object.fromEntries(sourceFiles));
  if (files.has("tests/contract.test.mjs"))
    writeContractTest(files, defaults, runtime);
}
