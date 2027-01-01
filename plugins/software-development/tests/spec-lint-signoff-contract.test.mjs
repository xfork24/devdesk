import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const root = new URL("../../../", import.meta.url);
const core = "kernel/core/";
const domain = "plugins/domain-onboarding/";
const catalog = domain + "catalog/";
const read = (path) => readFileSync(new URL(path, root), "utf8");
const json = (path) => JSON.parse(read(path));

function record(base, kind, ref) {
  const matches = json(base + "manifest.json").types[kind]
    .map((path) => json(base + path))
    .filter(({ identity, revision }) => `${identity}:${revision}` === ref);
  assert.equal(matches.length, 1, ref);
  return matches[0];
}

function roleTool(base, role) {
  const ref = json(base + "defaults.json").role_agent_bindings[role];
  const agent = record(base, "agent", ref);
  const capability = record(base, "capability", agent.capability_ref);
  const refs = capability.tools.filter((tool) => tool.startsWith("builtin-tool-spec-lint:"));
  assert.equal(refs.length, 1, role);
  return record(core, "tool", refs[0]);
}

const assistant = roleTool(core, "builtin-devdesk-role-assistant:1");
const stepTool = record(core, "tool", json(core + "defaults.json").tool_selections["spec.lint.workflow_step"][0]);
const defaults = json(catalog + "defaults.json");
const workflow = record(catalog, "workflow", defaults.workflow_ref);
const signoff = workflow.data.steps.find(({ key }) => key === "definition");
const analyst = roleTool(catalog, signoff.executor.role_ref);
const stepSchema = stepTool.data.input_schema;
const surfaces = [
  ["Assistant value", assistant.data.input_schema.properties.value.description, assistant.data.input_schema],
  ["workflow tool value", stepSchema.properties.value.description, stepSchema],
  ["H1 task instructions", signoff.task_instructions, stepSchema],
];

const originalDraft = {
  summary: "合成原稿保留  空格及换行。\n第二行。",
  verification: { kind: "service" },
  blueprint: { items: [] },
};
const supplements = ["coverage", "resolutions", "complete", "open"];
const delivery = {
  id: "synthetic.signoff:1",
  topic: "sources",
  required: [...Object.keys(originalDraft), ...supplements],
};
const outputs = { result: { delivery_ref: delivery.id } };

function expandExample(args, schema) {
  assert.deepEqual(Object.keys(args).sort(), ["delivery_ref", "value"]);
  assert.equal(args.delivery_ref, outputs.result.delivery_ref);
  assert.equal(typeof args.delivery_ref, schema.properties.delivery_ref.type);
  assert.ok(Object.keys(args).every((key) => Object.hasOwn(schema.properties, key)));
  for (const shape of schema.required ? [schema] : schema.oneOf.filter(
    ({ required }) => required.includes("delivery_ref") && required.includes("value"),
  )) {
    assert.ok(shape.required.every((key) => Object.hasOwn(args, key)));
  }
  const { $reviewed_draft: reviewed, ...additions } = args.value;
  assert.equal(reviewed, true);
  assert.deepEqual(Object.keys(additions).sort(), [...supplements].sort());
  assert.equal(originalDraft.verification.kind, "service");
  assert.ok(Array.isArray(originalDraft.blueprint.items));
  assert.ok(Object.keys(additions).every((key) => !Object.hasOwn(originalDraft, key)));

  const signed = { ...originalDraft, ...additions };
  assert.deepEqual(Object.keys(signed).sort(), [...delivery.required].sort());
  assert.deepEqual(signed.coverage.map(({ topic }) => topic), [delivery.topic]);
  const [line] = signed.coverage;
  assert.deepEqual(Object.keys(line).sort(), ["evidence", "resolution", "topic"]);
  for (const field of ["evidence", "resolution"]) {
    assert.equal(typeof line[field], "string");
    assert.ok(line[field].trim());
  }
  assert.deepEqual(signed.resolutions, []);
  assert.equal(signed.complete, true);
  assert.deepEqual(signed.open, []);
  for (const [field, original] of Object.entries(originalDraft)) {
    assert.deepEqual(signed[field], original, field);
  }
  return signed;
}

const examplePattern = /^\s*(\{"delivery_ref":"synthetic\.signoff:1".*\})\s*$/m;
for (const [label, description, schema] of surfaces) {
  test(`${label} explains the signed-draft contract before invocation`, () => {
    const prose = description.replace(examplePattern, "");
    assert.match(prose, /签署权限/u);
    assert.match(prose, /布尔值[^。]*\btrue\b/u);
    assert.match(prose, /自动[^。]*当前[^。]*冻结[^。]*复核/u);
    assert.match(prose, /不[^。]*草稿编号[^。]*重写[^。]*原稿/u);
    assert.match(prose, /逐字[^。]*原稿/u);
    assert.match(prose, /output_reference[^。]*提交|提交[^。]*output_reference/u);
    assert.match(prose, /主管返工/u);
    for (const field of ["delivery_ref", "value", "$reviewed_draft", ...supplements]) {
      assert.ok(prose.includes(field), field);
    }
  });

  test(`${label} publishes a valid synthetic sign-off example`, () => {
    const match = description.match(examplePattern);
    assert.ok(match, "missing complete synthetic sign-off call");
    const args = JSON.parse(match[1]);
    expandExample(args, schema);
    assert.deepEqual(args, JSON.parse(surfaces[0][1].match(examplePattern)[1]));
    for (const badValue of [
      { ...args.value, $reviewed_draft: "true" },
      { ...args.value, $reviewed_draft: false },
      { ...args.value, $reviewed_draft: "synthetic-draft" },
      { ...args.value, draft_id: "synthetic-draft" },
      { ...args.value, summary: "覆盖原稿" },
      { ...args.value, coverage: [{ ...args.value.coverage[0], topic: "wrong-topic" }] },
      { ...args.value, coverage: [] },
      { ...args.value, complete: undefined },
    ]) {
      assert.throws(() => expandExample({ ...args, value: badValue }, schema), assert.AssertionError);
    }
    assert.throws(() => expandExample({ ...args, delivery_ref: "synthetic.other:1" }, schema), assert.AssertionError);
    const { open: _open, ...missingOpen } = args.value;
    assert.throws(() => expandExample({ ...args, value: missingOpen }, schema), assert.AssertionError);
  });
}

test("default H1 launch, Standard, entity and workbench select the same workflow", () => {
  const launch = json(domain + "services/lifecycle/service.json").operations.launch.fixed;
  const standard = record(catalog, "standard", defaults.standard_ref);
  const type = json(domain + "configurations/entity-types/model.json")["domain-onboarding.onboarding:11"];
  assert.equal(launch.workflow_ref, defaults.workflow_ref);
  assert.equal(launch.standard_ref, defaults.standard_ref);
  assert.equal(standard.default_workflow_ref, defaults.workflow_ref);
  assert.ok(standard.root_workflow_refs.includes(defaults.workflow_ref));
  assert.match(read(domain + "web.mjs"), /^const unifiedFlow = "/m);
  assert.equal(read(domain + "web.mjs").match(/^const unifiedFlow = "([^"]+)";/m)[1], defaults.workflow_ref);
  assert.deepEqual(type.workflows[defaults.workflow_ref], type.workflows["domain-onboarding.onboarding:31"]);
  assert.equal(analyst.revision, assistant.revision);
  assert.equal(record(catalog, "delivery_type", signoff.outputs.result.delivery_ref).data.content_schema.type, "object");
});

for (const fields of [
  ["value", "delivery_ref"], ["value", "delivery"], ["value", "specification"],
  ["edits", "delivery_ref"], ["text_edit", "delivery_ref"],
]) {
  test(`keeps ordinary ${fields.join(" + ")}`, () => {
    const old = record(core, "tool", "builtin-tool-spec-lint:4").data.input_schema;
    const current = assistant.data.input_schema;
    assert.ok(current.oneOf.some(({ required }) => required.join(",") === fields.join(",")));
    for (const field of fields) {
      const { description: _oldDescription, ...oldRules } = old.properties[field];
      const { description: _description, ...currentRules } = current.properties[field];
      assert.deepEqual(currentRules, oldRules);
    }
    assert.equal(current.additionalProperties, old.additionalProperties);
  });
}
