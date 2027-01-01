import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";

const root = new URL("../../../", import.meta.url);
const domain = "plugins/domain-onboarding/";
const core = "kernel/core/";
const catalog = domain + "catalog/";
const read = (path) => readFileSync(new URL(path, root), "utf8");
const json = (path) => JSON.parse(read(path));
const recordsByKind = new Map();

function catalogRecord(base, kind, ref) {
  const key = base + kind;
  if (!recordsByKind.has(key)) {
    const records = json(base + "manifest.json").types[kind].map((relative) => {
      const path = base + relative;
      const source = read(path);
      return { path, source, record: JSON.parse(source) };
    });
    recordsByKind.set(key, records);
  }
  const records = recordsByKind.get(key);
  const matches = records.filter(({ record }) => ref === record.identity + ":" + record.revision);
  assert.equal(matches.length, 1, ref);
  return matches[0];
}

function lintBinding(base, defaults, role) {
  const agent = catalogRecord(base, "agent", defaults.role_agent_bindings[role]).record;
  const capability = catalogRecord(base, "capability", agent.capability_ref).record;
  const refs = capability.tools.filter((ref) => ref.startsWith("builtin-tool-spec-lint:"));
  assert.equal(refs.length, 1, role);
  return { agent, capability, tool: catalogRecord(core, "tool", refs[0]) };
}

function definitionStep(workflow) {
  const step = workflow.data.steps.find(({ key }) => key === "definition");
  assert.ok(step, "workflow declares the H1 definition step");
  return step;
}

const coreDefaults = json(core + "defaults.json");
const domainDefaults = json(catalog + "defaults.json");
const assistant = lintBinding(core, coreDefaults, "builtin-devdesk-role-assistant:1");
const workflowTool = catalogRecord(core, "tool", coreDefaults.tool_selections["spec.lint.workflow_step"][0]);
const workflow = catalogRecord(catalog, "workflow", domainDefaults.workflow_ref);
const h1 = definitionStep(workflow.record);
const analyst = lintBinding(catalog, domainDefaults, h1.executor.role_ref);
const assistantSchema = assistant.tool.record.data.input_schema;
const stepSchema = workflowTool.record.data.input_schema;
const surfaces = [
  [assistant.tool.path, assistantSchema.properties.value.description, assistantSchema],
  [workflowTool.path, stepSchema.properties.value.description, stepSchema],
  [workflow.path + "#definition.task_instructions", h1.task_instructions, stepSchema],
];

test("projection: published fields come from active bindings and the declared H1 output", () => {
  assert.equal(assistant.tool.record.data.qualified_name, "spec.lint");
  assert.equal(analyst.tool.record.data.qualified_name, "spec.lint");
  assert.equal(workflowTool.record.data.handler, "spec.lint");
  for (const field of ["port", "text_edit"]) {
    assert.ok(analyst.tool.record.data.input_schema.properties[field], field);
  }
  const delivery = catalogRecord(catalog, "delivery_type", h1.outputs.result.delivery_ref).record;
  assert.equal(delivery.data.content_schema.type, "object");
  const protocol = read("crates/adapters/src/harness/protocol.rs");
  assert.match(protocol, /workflow_lint_schema\(&definition,\s*binding\.work_type\)/);
  assert.match(protocol, /"inputSchema"\s*:\s*schema/);
  const projection = read("crates/core/src/platform/workflow_lint.rs");
  assert.match(projection, /"spec\.lint\.workflow_step"/);
  assert.match(projection, /schema\s*=\s*variant\.input_schema/);
  assert.match(projection, /\["port",\s*"text_edit"\]/);
  const renderer = read("crates/core/src/workflow/execution/configured_runtime.rs");
  assert.match(renderer, /"task_instructions"\s*:\s*step\.task_instructions/);
  assert.match(renderer, /"outputs"\s*:\s*outputs/);
  assert.match(renderer, /"output_contract"\s*:/);
});

const guidance = [
  ["authorization context", /签署[\s\S]*(?:权限|授权)|(?:权限|授权)[\s\S]*签署|sign.off[\s\S]*(?:permission|authoriz)/iu],
  ["strict JSON boolean true", /(?:布尔(?:值|类型)?|boolean)[^。；\n]{0,28}\btrue\b|\btrue\b[^。；\n]{0,28}(?:布尔|boolean)/iu],
  ["current execution or step", /当前|本(?:步骤|轮|次执行)|current|this (?:step|execution)/iu],
  ["automatic lookup of the current frozen, reviewed draft", /(?:自动|automat)[^。\n]{0,100}(?:冻结|frozen)[^。\n]{0,60}(?:复核|reviewed)|(?:冻结|frozen)[^。\n]{0,60}(?:复核|reviewed)[^。\n]{0,100}(?:自动|automat)/iu],
  ["no draft identifier", /(?:不(?:得|要|用|需|必|传|填写)|禁止|无需|without|do not)[^。；\n]{0,45}(?:草稿(?:编号|标识|ID)|draft[ _-]*(?:id|identifier|编号))/iu],
  ["no rewriting original fields", /(?:不(?:得|要|用|需|必|覆盖|重写)|禁止|无需|without|do not)[^。；\n]{0,45}(?:覆盖|重写|改写|修改|overwrite|rewrite)[^。；\n]{0,32}(?:原稿|原文|原字段|draft|original)|(?:不覆盖|不重写|不改写|不修改)[^。；\n]{0,32}(?:原稿|原文|原字段|draft)/iu],
  ["preserve original fields verbatim", /逐字|原样|原封不动|verbatim/iu],
  ["manager rework", /主管[^。\n]{0,30}返工|返工[^。\n]{0,30}主管|manager[^.\n]{0,45}rework/iu],
  ["submit the returned reference", /output_reference[^。\n]{0,60}(?:提交|交付|放入|填入|submit)|(?:提交|交付|放入|填入|submit)[^。\n]{0,60}output_reference/iu],
];

const supplements = ["coverage", "resolutions", "complete", "open"];
const exampleStart = /\{\s*"(?:delivery_ref|value)"\s*:/u;
for (const [location, docs] of surfaces) {
  test("public-contract: " + location, () => {
    const example = exampleText(docs);
    const prose = example ? docs.replace(example, "") : docs;
    const missing = guidance.filter(([, pattern]) => !pattern.test(prose)).map(([label]) => label);
    for (const field of ["delivery_ref", "value", "$reviewed_draft", ...supplements, "output_reference"]) {
      if (!prose.includes(field)) missing.push(field);
    }
    assert.equal(missing.length, 0, "missing pre-call guidance: " + missing.join(", "));
  });
}

function exampleText(docs) {
  const start = docs.search(exampleStart);
  if (start === -1) return undefined;
  // Find the matching brace without counting punctuation inside JSON strings.
  let depth = 0;
  let quoted = false;
  let escaped = false;
  for (let i = start; i < docs.length; i++) {
    const char = docs[i];
    if (quoted) {
      if (escaped) escaped = false;
      else if (char === "\\") escaped = true;
      else if (char === '"') quoted = false;
    } else if (char === '"') quoted = true;
    else if (char === "{") depth++;
    else if (char === "}" && --depth === 0) return docs.slice(start, i + 1);
  }
  return undefined;
}

function extractExample(docs) {
  const source = exampleText(docs);
  assert.ok(source, "missing complete synthetic sign-off call in published help");
  let example;
  assert.doesNotThrow(() => { example = JSON.parse(source); }, "invalid published JSON");
  return example;
}

// Check the outer schema keywords relevant to these five call forms.
const types = {
  string: (value) => typeof value === "string",
  object: (value) => value !== null && typeof value === "object" && !Array.isArray(value),
  array: Array.isArray,
};
function outerCallMatches(schema, args) {
  const hasRequired = (shape) => (shape.required ?? []).every((key) => Object.hasOwn(args, key));
  return hasRequired(schema) && (!schema.oneOf || schema.oneOf.filter(hasRequired).length === 1)
    && Object.keys(args).every((key) => {
      const rule = schema.properties[key];
      if (!rule) return schema.additionalProperties !== false;
      if (rule.type && !types[rule.type](args[key])) return false;
      return rule.minItems === undefined || args[key].length >= rule.minItems;
    });
}

const publicFixture = {
  output: { result: "synthetic.signoff:1" },
  topic: "sources",
  draft: {
    summary: "合成原文。保留  空格与换行。\n第二行。",
    blueprint: { items: [] },
    verification: { kind: "service" },
  },
};
const independentFixture = {
  output: { result: "synthetic.inventory-signoff:3" },
  topic: "inventory-count",
  draft: {
    summary: "Inventory count reviewed.\n  Indented original.",
    blueprint: { items: [{ id: "inventory" }] },
    verification: { kind: "service" },
    model_revision: "synthetic-inventory:2",
  },
};

function checkSyntheticCall(args, schema, { output, topic, draft }) {
  assert.deepEqual(Object.keys(args).sort(), ["delivery_ref", "value"], "call fields");
  assert.equal(args.delivery_ref, output.result, "declared output Delivery");
  assert.ok(outerCallMatches(schema, args), "tool schema accepts the call envelope");
  const { $reviewed_draft: marker, ...fields } = args.value;
  assert.equal(marker, true, "marker must be JSON boolean true");
  assert.deepEqual(Object.keys(fields).sort(), [...supplements].sort(), "only four supplemental fields");
  assert.ok(Array.isArray(fields.coverage), "coverage must be an array");
  assert.deepEqual(fields.coverage.map((row) => row?.topic), [topic], "one required review topic");
  const [row] = fields.coverage;
  assert.deepEqual(Object.keys(row).sort(), ["evidence", "resolution", "topic"]);
  for (const field of ["evidence", "resolution"]) {
    assert.equal(typeof row[field], "string", field);
    assert.ok(row[field].trim(), field);
  }
  assert.deepEqual(fields.resolutions, []);
  assert.equal(fields.complete, true);
  assert.deepEqual(fields.open, []);
  assert.equal(draft.verification.kind, "service");
  assert.ok(Array.isArray(draft.blueprint.items));
  for (const key of Object.keys(fields)) {
    assert.ok(!Object.hasOwn(draft, key), "frozen original field cannot be replaced: " + key);
  }
  // Expected expansion for the fixture's Delivery, based on the existing prepare contract.
  const expanded = { ...draft, ...fields };
  assert.deepEqual(Object.keys(expanded).sort(), [...Object.keys(draft), ...supplements].sort());
  for (const [key, value] of Object.entries(draft)) {
    assert.deepEqual(expanded[key], value, "frozen field " + key);
  }
  return expanded;
}

const { draft } = independentFixture;
const independentCall = {
  delivery_ref: independentFixture.output.result,
  value: {
    $reviewed_draft: true,
    coverage: [{
      topic: independentFixture.topic,
      evidence: "Counted twelve synthetic items.",
      resolution: "The tally matches the reviewed inventory.",
    }],
    resolutions: [],
    complete: true,
    open: [],
  },
};

for (const [location, docs, schema] of surfaces) {
  test("published-example: " + location, () => {
    const example = extractExample(docs);
    checkSyntheticCall(example, schema, publicFixture);
    assert.deepEqual(example, extractExample(surfaces[0][1]), "published examples agree");
  });
}

test("independent-example: alternate Delivery and topic work with both published schemas", () => {
  for (const schema of [assistantSchema, stepSchema]) {
    const expanded = checkSyntheticCall(independentCall, schema, independentFixture);
    assert.equal(expanded.summary, draft.summary);
    assert.deepEqual(expanded.coverage, independentCall.value.coverage);
  }
});

for (const [name, mutate, error] of [
  ["missing supplement", ({ value }) => { delete value.open; }, /four supplemental fields/],
  ["wrong coverage type", ({ value }) => { value.coverage = {}; }, /coverage must be an array/],
  ["draft ID marker", ({ value }) => { value.$reviewed_draft = "synthetic-draft-id"; }, /JSON boolean true/],
  ["text marker", ({ value }) => { value.$reviewed_draft = "true"; }, /JSON boolean true/],
  ["false marker", ({ value }) => { value.$reviewed_draft = false; }, /JSON boolean true/],
  ["duplicate topic", ({ value }) => { value.coverage.push(value.coverage[0]); }, /one required review topic/],
  ["wrong topic", ({ value }) => { value.coverage[0].topic = "sources"; }, /one required review topic/],
  ["wrong Delivery", (args) => { args.delivery_ref = publicFixture.output.result; }, /declared output Delivery/],
  ["draft ID field", ({ value }) => { value.draft_id = "synthetic-draft-id"; }, /four supplemental fields/],
  ["overwritten original", ({ value }) => { value.summary = "replacement"; }, /four supplemental fields/],
]) {
  test("fixture-negatives: " + name, () => {
    const args = structuredClone(independentCall);
    mutate(args);
    assert.throws(() => checkSyntheticCall(args, stepSchema, independentFixture), error);
    assert.equal(checkSyntheticCall(independentCall, stepSchema, independentFixture).summary, draft.summary);
  });
}


const ordinary = catalogRecord(core, "tool", "builtin-tool-spec-lint:4");
const scoped = catalogRecord(core, "tool", "builtin-tool-workflow-spec-lint:1");
const previousWorkflow = catalogRecord(catalog, "workflow", "domain-onboarding.onboarding:31");

const ordinaryForms = [
  ["value + delivery_ref", { value: "sample", delivery_ref: "synthetic.plain:1" }, "delivery_ref", 1],
  ["value + delivery", { value: {}, delivery: { data: {} } }, "delivery", "synthetic.plain"],
  ["value + specification", { value: [], specification: { data: {} } }, "specification", "synthetic.plain"],
  ["edits + delivery_ref", { edits: [{ path: "/summary", value: "sample" }], delivery_ref: "synthetic.plain:1" }, "edits", {}],
  ["text_edit + delivery_ref", { text_edit: { action: "read" }, delivery_ref: "synthetic.plain:1" }, "text_edit", []],
];
for (const [name, args, field, wrongType] of ordinaryForms) {
  test("ordinary-forms: " + name, () => {
    const missing = { ...args };
    delete missing[field];
    for (const schema of [ordinary.record.data.input_schema, assistantSchema]) {
      assert.ok(outerCallMatches(schema, args), "ordinary call is accepted");
      assert.ok(!outerCallMatches(schema, missing), "incomplete call is rejected");
      assert.ok(!outerCallMatches(schema, { ...args, [field]: wrongType }), "wrong parameter type is rejected");
    }
  });
}

test("active-selection: H1 launch, standard, entity mapping and workbench agree", () => {
  const ref = domainDefaults.workflow_ref;
  const standard = catalogRecord(catalog, "standard", domainDefaults.standard_ref).record;
  const launch = json(domain + "services/lifecycle/service.json").operations.launch;
  assert.equal(launch.target, "domain.workflow.start");
  assert.equal(launch.fixed.workflow_ref, ref);
  assert.equal(launch.fixed.standard_ref, domainDefaults.standard_ref);
  assert.equal(standard.default_workflow_ref, ref);
  assert.ok(standard.root_workflow_refs.includes(ref));
  const entity = json(domain + "configurations/entity-types/model.json")["domain-onboarding.onboarding:11"];
  assert.equal(entity.workflows[ref]?.input, "request");
  assert.equal(entity.workflows["domain-onboarding.onboarding:31"]?.input, "request");
  assert.equal(read(domain + "web.mjs").match(/\bconst unifiedFlow\s*=\s*"([^"]+)"/)?.[1], ref,
    "workbench selects the default workflow");
  assert.deepEqual(
    [assistant.tool.record.revision, analyst.tool.record.revision, workflowTool.record.revision, workflow.record.revision],
    [5, 5, 2, 32],
    "active selections reach the new published revisions",
  );
});

function sha256(source) {
  return createHash("sha256").update(source).digest("hex");
}

test("protected-sources: historical revisions and non-description contract are retained", () => {
  const history = [
    [ordinary, "e0d4a124f5950fd2061273c9c92d12644650e1a62e9edaa21d54b918a4789699"],
    [scoped, "8b0e91b561f9ee95e3b4e78b44cdaf12c80213c50f94c0d08ba539380baa1856"],
    [previousWorkflow, "d60f0043382dcd89daa1199fdb9c29e1313a1cb9ef21c2a0dacf7889ba81eb47"],
    [catalogRecord(catalog, "standard", "domain-onboarding.standard:37"), "28f75bf8c3c2fbead118366f04abdfdfb09bb69424d874687cba3e31d5a75790"],
  ];
  for (const [{ path, source }, digest] of history) assert.equal(sha256(source), digest, path);
  for (const [active, historical] of [[assistant.tool, ordinary], [analyst.tool, ordinary], [workflowTool, scoped]]) {
    const comparable = structuredClone(active.record);
    comparable.revision = historical.record.revision;
    comparable.data.input_schema.properties.value.description =
      historical.record.data.input_schema.properties.value.description;
    assert.deepEqual(comparable, historical.record, active.path);
  }
  const comparable = structuredClone(workflow.record);
  comparable.revision = previousWorkflow.record.revision;
  definitionStep(comparable).task_instructions = definitionStep(previousWorkflow.record).task_instructions;
  assert.deepEqual(comparable, previousWorkflow.record, "workflow ports, rules and approval contract");

  for (const [base, binding, agentRef, agentDigest, capabilityRef, capabilityDigest] of [
    [core, assistant,
      "builtin-devdesk-agent-assistant-codex-gpt-6-2-sol:3", "3f59b4da867be1a5d1f25a4e611e5a9cf3247d9252c6b78cde3275c246346ef4",
      "builtin-devdesk-capability-assistant-codex-gpt-6-2-sol:3", "3d3e07d5cc2070067dfdec1e4a632c3e9b3b10570083cfb0cb3ceb067ef6143e"],
    [catalog, analyst,
      "domain-onboarding.agent.role.analyst:13", "c0a4fe0a8a81453e50a350ed78da89944045440d1aa598a4e374e31caf7a04c8",
      "domain-onboarding.cap.role.analyst:13", "1e212186a7ed2918ae1ab56ecf8b8aad2109581de858eb5240e1c45238fc4ca4"],
  ]) {
    const { record: oldAgent, source: agentSource } = catalogRecord(base, "agent", agentRef);
    const { record: oldCapability, source: capabilitySource } = catalogRecord(base, "capability", capabilityRef);
    assert.equal(sha256(agentSource), agentDigest, agentRef);
    assert.equal(sha256(capabilitySource), capabilityDigest, capabilityRef);
    assert.deepEqual(
      { ...binding.agent, revision: oldAgent.revision, capability_ref: capabilityRef }, oldAgent,
      "agent settings",
    );
    const tools = binding.capability.tools.map((ref) =>
      ref.startsWith("builtin-tool-spec-lint:") ? "builtin-tool-spec-lint:4" : ref);
    assert.deepEqual({ ...binding.capability, revision: oldCapability.revision, tools }, oldCapability,
      "capability permissions and tool grants");
  }
});

// These paths own request projection, authorization, frozen-draft reuse and lint
// diagnostics. The signed task only changes catalog sources and their selection.
for (const [path, digest] of [
  ["crates/adapters/src/harness/protocol.rs", "65842378e077f009c930448a3ec57122948cabefab717d542544fcbff544ac70"],
  ["crates/core/src/platform/workflow_lint.rs", "14a46dc4d97914fb5317d48e9f917795c95690aa82b2e009854889cf1a2ff64d"],
  ["crates/core/src/platform/platform_reads.rs", "36bc9debfca69f8fc0ab7ef046f5781978e66140cb83b8fbca0a115748dac9f5"],
  ["crates/core/src/workflow/execution/configured_runtime.rs", "01c49cd366808f4ad41e15e9d5835248e98c4503c3e9c7911d4cfb14214e9eed"],
  ["crates/host/src/domains/release/lifecycle.rs", "0aa84299cb76df243797097d667fd6f44b504793ce87e68e7c6ebd50244f00bc"],
  ["crates/host/src/domains/release/lifecycle/draft_lint.rs", "c5bc3a5f8b6ec3f7e0fb57485b10c3ddd06430efc0bca001fa7a3d7f80f13561"],
]) {
  test("protected-sources: " + path, () => {
    assert.equal(sha256(read(path)), digest);
  });
}

