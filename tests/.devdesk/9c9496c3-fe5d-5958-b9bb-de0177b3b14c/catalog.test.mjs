import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { readCatalog } from "../../../sdk/domain/lib/package.mjs";

const root = new URL("../../../", import.meta.url);
const domain = "plugins/domain-onboarding";
const json = (path) => JSON.parse(readFileSync(new URL(path, root), "utf8"));
const manifest = json(`${domain}/catalog/manifest.json`);
const defaults = json(`${domain}/catalog/${manifest.defaults}`);
const catalog = readCatalog(fileURLToPath(new URL(domain, root)), Object.keys(manifest.types));
const source = new Map(catalog.sources.map((item) => [`${item.identity}:${item.revision}`, item]));
const step = (workflow, key) => workflow.data.steps.find((item) => item.key === key);
const workflow = source.get(defaults.workflow_ref);
const outline = step(workflow, "outline");
const definition = step(workflow, "definition");
const outlineDelivery = source.get(outline.outputs.result.delivery_ref);
const definitionDelivery = source.get(definition.outputs.result.delivery_ref);
const architect = source.get(defaults.role_agent_bindings[outline.executor.role_ref]);
const capability = source.get(architect.capability_ref);
const skill = capability.skills.map((ref) => source.get(ref))
  .find((item) => item?.identity === "domain-onboarding.skill.architect");
const spec = outlineDelivery.spec_refs.map((ref) => source.get(ref))
  .find((item) => item?.identity === "domain-onboarding.spec.onboarding_outline");

const firstSchema = (delivery) =>
  delivery.data.content_schema.properties.verification.properties.first;

function checkObjectFields(schema, item) {
  assert.equal(schema.type, "object");
  assert.ok(item !== null && typeof item === "object" && !Array.isArray(item));
  for (const key of schema.required ?? []) assert.ok(Object.hasOwn(item, key), key);
  if (schema.additionalProperties === false) {
    for (const key of Object.keys(item)) assert.ok(Object.hasOwn(schema.properties, key), key);
  }
}

function checkFiles(schema, files) {
  assert.equal(schema.type, "array");
  assert.ok(Array.isArray(files), "files must be an array");
  for (const file of files) {
    checkObjectFields(schema.items, file);
    for (const [key, rule] of Object.entries(schema.items.properties)) {
      if (!Object.hasOwn(file, key)) continue;
      assert.equal(typeof file[key], rule.type, key);
      if (rule.minLength) assert.ok(file[key].length >= rule.minLength, key);
      if (rule.pattern) assert.match(file[key], new RegExp(rule.pattern), key);
    }
  }
}

test("A-SIGNING — legal attached positive has a route before first-use bytes exist", () => {
  const attachment = {
    material_id: "synthetic-a-original",
    name: "readings.csv",
    sha256: createHash("sha256").update("device,value\npump-03,7\n").digest("hex"),
  };
  const contract = { min_files: 1, max_files: 1 };
  const input = { shift: "morning" };
  const first = { input, files: [attachment], expected: { shift: "morning" } };
  const positive = {
    kind: "positive", input, files: [attachment],
    expected: { shift: "morning", report: {
      $workbook: { sheets: [{ name: "Readings", columns: ["device", "value"], rows: [["pump-03", 7]] }] },
    } },
  };
  const caseShape = outlineDelivery.data.content_schema.properties.verification.properties.cases.items;
  checkObjectFields(firstSchema(outlineDelivery), first);
  checkObjectFields(caseShape, positive);
  for (const [item, schema] of [[first, firstSchema(outlineDelivery)], [positive, caseShape]]) {
    assert.ok(item.files.length >= contract.min_files && item.files.length <= contract.max_files);
    checkFiles(schema.properties.files, item.files);
  }
  assert.deepEqual(first.files, positive.files);
  assert.deepEqual(first.input, positive.input);
  assert.equal(first.expected.report, undefined);

  const signingGuidance = /(?:送签|签署|H1|送审)[^。\n]{0,55}前[^。\n]{0,75}(?:生成|workbook)|预生成|预先生成/u;
  const matrix = skill.data.body.split(/\n## 5\./)[1]?.split(/\n## 6\./)[0] ?? skill.data.body;
  const checks = [["architect", matrix], ["outline", spec.data.body]];
  for (const [label, guidance] of checks) {
    assert.ok(signingGuidance.test(guidance),
      `${label}: valid attached positive cannot use the legacy zero-file route and needs a signable source before first use`);
    assert.ok(/摘要|SHA-256|sha256/u.test(guidance), `${label}: output digest`);
    assert.ok(/(?:封存|取件).{0,50}(?:引用|凭据|材料)|(?:引用|凭据).{0,50}(?:封存|取件)/u.test(guidance),
      `${label}: source evidence accompanies the output digest`);
  }
});

test("UPLOAD-SHAPE — sealed upload references stay strict in both signing deliveries", () => {
  const attachment = { material_id: "synthetic-seal", name: "readings.csv", sha256: "a".repeat(64) };
  for (const delivery of [outlineDelivery, definitionDelivery]) {
    const plan = delivery.data.content_schema.properties.verification.properties;
    for (const row of [plan.first, plan.cases.items]) {
      const files = row.properties.files;
      checkFiles(files, [attachment]);
      for (const invalid of [
        attachment,
        [null],
        [{ name: attachment.name, sha256: attachment.sha256 }],
        [{ ...attachment, sha256: 7 }],
        [{ ...attachment, payload: "unsigned-extra" }],
      ]) assert.throws(() => checkFiles(files, invalid), assert.AssertionError);
    }
  }
});

test("SOURCE-TIMING — source declarations survive signing and formal proof follows retrieval", () => {
  const previous = source.get("domain-onboarding.onboarding_outline:9");
  const existing = Object.keys(firstSchema(previous).properties);
  const shape = firstSchema(outlineDelivery);
  const added = Object.keys(shape.properties).filter((name) => !existing.includes(name));
  assert.ok(added.length, "the signed first order needs a resolvable per-field source");
  assert.deepEqual(shape, firstSchema(definitionDelivery), "H1 preserves the signed first-order contract");
  for (const name of existing) assert.ok(Object.hasOwn(shape.properties, name), name);
  assert.equal(shape.additionalProperties, false, "unregistered keys cannot carry source evidence");

  const text = `${skill.data.body}\n${spec.data.body}`;
  for (const [rule, expression] of [
    ["legacy zero-file eligibility", /(?:允许|可接收|兼容|最少|min_files).{0,28}(?:零|0|无附件)/u],
    ["same service revision", /(?:服务.{0,12}版本|同版)/u],
    ["ordered sealed originals", /(?:有序|逐项|位置|顺序).{0,45}(?:封存|原件|身份|内容)|(?:封存|原件|身份|内容).{0,45}(?:有序|逐项|位置|顺序)/u],
    ["retrieval precedes formal proof", /(?:试装|H2|取件).{0,60}(?:正式凭据|正式证据|实算|实际摘要)/u],
    ["unavailable authorization or reproducibility", /(?:needs_manager|交主管|转主管)/u],
    ["byte-level reproducibility", /(?:重放|复现|确定性).{0,45}(?:字节|摘要)|(?:字节|摘要).{0,45}(?:重放|复现|确定性)/u],
  ]) assert.ok(expression.test(text), rule);
});

test("S19-SELF-CHECK — generated design self-check carries the same repair as the rule registry", () => {
  const { rules } = json("schemas/service-acceptance-rules.json");
  const s19 = rules.find((rule) => rule.id === "S19");
  const entry = skill.data.body.split("\n").find((line) => /^\| S19 \|/.test(line));
  assert.ok(entry?.includes(s19.fix), "architect self-check must use the maintained S19 repair");
  assert.match(s19.fix, /(?:生成|重绑|补取|重新绑定|来源)/u, "S19 must describe how to correct a missing or wrong source");
  assert.match(s19.fix, /(?:附件|原件|files)/u, "S19 repair must account for signed uploads");
});

test("CATALOG-COMPAT — old definitions stay readable while H1 and handover use live references", () => {
  for (const reference of [
    "domain-onboarding.onboarding:31", "domain-onboarding.skill.architect:19",
    "domain-onboarding.spec.onboarding_outline:8", "domain-onboarding.onboarding_outline:9",
    "domain-onboarding.onboarding_definition:9",
  ]) assert.ok(source.has(reference), `frozen source missing: ${reference}`);
  const previous = source.get("domain-onboarding.onboarding:31");
  assert.equal(step(previous, "outline").outputs.result.delivery_ref, "domain-onboarding.onboarding_outline:9");
  assert.equal(step(previous, "definition").outputs.result.delivery_ref, "domain-onboarding.onboarding_definition:9");
  assert.ok(workflow.revision > previous.revision, "new plans must freeze the revised rules");
  assert.ok(skill.revision > 19 && spec.revision > 8);
  assert.equal(outline.sandbox_permission_ref, step(previous, "outline").sandbox_permission_ref);
  assert.equal(outline.harness_permission_ref, step(previous, "outline").harness_permission_ref);
  assert.equal(definition.inputs.draft.source.step, "outline");
  assert.ok(definition.tags.includes("required-decision:definition"));
  assert.ok(step(workflow, "handover").tags.includes("release-handover:verified"));
});

test("TRACKED-INDEX — maintained generator and tracked reference index cover both revisions", () => {
  assert.deepEqual(catalog.usage, catalog.declaredUsage, "catalog index must match maintained generation");
  const refs = catalog.declaredUsage.references;
  for (const item of [outlineDelivery, definitionDelivery, spec, skill]) {
    const reference = `${item.identity}:${item.revision}`;
    assert.ok(refs[reference]?.length, `active revision lacks a consumer: ${reference}`);
  }
  assert.ok(refs["domain-onboarding.skill.architect:19"]?.length);
  assert.ok(refs["domain-onboarding.spec.onboarding_outline:8"]?.length);
});
