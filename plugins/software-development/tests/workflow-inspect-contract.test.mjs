import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";

const core = new URL("../../../kernel/core/", import.meta.url);
const software = new URL("../catalog/", import.meta.url);
const tool = "builtin-tool-workflow-inspect";

function readJson(catalog, path) {
  return JSON.parse(readFileSync(new URL(path, catalog), "utf8"));
}

function catalogRecord(catalog, kind, ref) {
  const matches = readJson(catalog, "manifest.json").types[kind]
    .map(path => {
      const bytes = readFileSync(new URL(path, catalog));
      return { bytes, record: JSON.parse(bytes) };
    })
    .filter(({ record }) => `${record.identity}:${record.revision}` === ref);
  assert.equal(matches.length, 1, `${kind} ${ref} in ${catalog.pathname}`);
  return matches[0];
}

const defaults = readJson(software, "defaults.json");
const managerRef = defaults.role_agent_bindings[defaults.orchestrator_role_ref];
const { record: manager } = catalogRecord(software, "agent", managerRef);
const { record: capability } = catalogRecord(software, "capability", manager.capability_ref);
const toolRefs = capability.tools.filter(ref => ref.startsWith(`${tool}:`));
assert.equal(toolRefs.length, 1);
const { record: current } = catalogRecord(core, "tool", toolRefs[0]);

// The ordinary Harness projection publishes the tool description and its input schema.
const published = {
  name: current.data.qualified_name,
  description: current.data.description,
  inputSchema: current.data.input_schema,
};

for (const [field, description] of [
  ["description", published.description],
  ["inputSchema.properties.instance_id.description", published.inputSchema.properties.instance_id.description],
  ["inputSchema.properties.id.description", published.inputSchema.properties.id.description],
]) {
  test(`workflow.inspect ${field} limits inspection to the current root and its subworkflows`, () => {
    assert.match(description ?? "", /仅[^。]*当前流程根(?:及其|或其)子流程/u);
  });

  test(`workflow.inspect ${field} directs callers with existing authorization to the delegation query`, () => {
    assert.match(description ?? "", /跨项目委托进度[^。]*已有授权[^。]*query\.workflow_delegation/u);
  });
}

test("workflow.inspect documents instance_id precedence, the id alias, and the root fallback", () => {
  const { instance_id, id } = published.inputSchema.properties;
  assert.match(instance_id.description ?? "", /优先于兼容参数 id/u);
  assert.match(id.description ?? "", /instance_id 的兼容参数/u);
  assert.match(id.description ?? "", /未提供 instance_id 时使用 id/u);
  for (const description of [published.description, instance_id.description, id.description]) {
    assert.match(description ?? "", /两者均省略时使用当前根/u);
  }
});

test("the current manager advertises workflow.inspect v4 through its capability", () => {
  assert.deepEqual(toolRefs, [`${tool}:4`]);
  assert.equal(published.name, "workflow.inspect");
});

test("workflow.inspect v3 retains the frozen source bytes and the same contract aside from descriptions", () => {
  const { bytes, record: historical } = catalogRecord(core, "tool", `${tool}:3`);
  assert.equal(createHash("sha256").update(bytes).digest("hex"),
    "fb8d392eac03da588cbc2ec0f1583ef4cc66527e6fa625200127954803875978");
  const comparable = structuredClone(current);
  comparable.revision = historical.revision;
  comparable.data.description = historical.data.description;
  delete comparable.data.input_schema.properties.instance_id.description;
  delete comparable.data.input_schema.properties.id.description;
  assert.deepEqual(comparable, historical);
});
