import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";

const core = new URL("../../../kernel/core/", import.meta.url);
const software = new URL("../../../plugins/software-development/catalog/", import.meta.url);
const identity = "builtin-tool-workflow-inspect";
const historicalRef = `${identity}:3`;
const currentRef = `${identity}:4`;

function readRecord(catalog, type, ref) {
  const manifest = JSON.parse(readFileSync(new URL("manifest.json", catalog), "utf8"));
  const matches = [];
  for (const file of manifest.types[type]) {
    const bytes = readFileSync(new URL(file, catalog));
    const record = JSON.parse(bytes.toString("utf8"));
    if (`${record.identity}:${record.revision}` === ref) {
      matches.push({ record, bytes });
    }
  }
  assert.equal(matches.length, 1, `Expected one ${type} for ${ref} in ${catalog.pathname}`);
  return matches[0];
}

const defaults = JSON.parse(readFileSync(new URL("defaults.json", software), "utf8"));
const managerRef = defaults.role_agent_bindings[defaults.orchestrator_role_ref];
const { record: manager } = readRecord(software, "agent", managerRef);
const { record: capability } = readRecord(software, "capability", manager.capability_ref);
const inspectRefs = capability.tools.filter(ref => ref.split(":")[0] === identity);
assert.equal(inspectRefs.length, 1, `${manager.capability_ref} must expose one workflow.inspect`);
const { record: current } = readRecord(core, "tool", inspectRefs[0]);

// The Harness's ordinary platform-tool projection uses these fields.
const published = {
  name: current.data.qualified_name,
  description: current.data.description,
  inputSchema: current.data.input_schema,
};
const descriptions = {
  description: published.description ?? "",
  "inputSchema.properties.instance_id.description":
    published.inputSchema.properties.instance_id?.description ?? "",
  "inputSchema.properties.id.description":
    published.inputSchema.properties.id?.description ?? "",
};

for (const [field, description] of Object.entries(descriptions)) {
  test(`AC-1/2 ${field} explains current workflow root and subworkflows`, () => {
    assert.match(description, /当前(?:流程)?根(?:实例)?(?:及其?|或其?|和其?|下的)子流程/u);
  });

  test(`AC-1/2 ${field} directs cross-project delegation to an authorized query`, () => {
    const guidance = description.split(/[。！？；\n]/u).find(sentence =>
      /跨项目委托(?:的)?进度/u.test(sentence) &&
      /\bquery\.workflow_delegation\b/u.test(sentence) &&
      /已(?:有|获(?:得)?|经(?:获得)?)授权|(?:仅在|须|需)(?:已)?(?:取得|获得)?授权/u.test(sentence)
    );
    assert.ok(guidance, `Missing authorized delegation guidance in ${field}: ${JSON.stringify(description)}`);
  });
}

test("AC-1 instance_id takes precedence and id is the fallback alias", () => {
  const alias = descriptions["inputSchema.properties.id.description"];
  assert.match(alias, /instance_id\s*的兼容参数|(?:兼容|别名)参数.{0,12}instance_id/u);
  assert.match(Object.values(descriptions).join("\n"),
    /instance_id\s*优先于(?:兼容参数\s*)?\bid\b|(?:未提供|省略)\s*instance_id\s*时(?:才)?使用\s*\bid\b/u);
});

test("AC-1 omitting both instance arguments uses the current root", () => {
  assert.match(Object.values(descriptions).join("\n"),
    /(?:两者|二者|两个参数)\s*(?:均|都|同时)(?:省略|未提供|不传)时(?:默认)?(?:使用|回退到|查询)当前(?:流程)?根/u);
});

test("AC-2/9 the current orchestrator advertises exactly workflow.inspect v4", () => {
  assert.deepEqual(inspectRefs, [currentRef]);
  assert.equal(published.name, "workflow.inspect");
});

test("AC-6 v3 is readable by its exact reference and retains its original bytes", () => {
  const { bytes } = readRecord(core, "tool", historicalRef);
  // Frozen baseline 138cea63dce2563c6ec5b0b48a6d96f7ede5b759.
  assert.equal(createHash("sha256").update(bytes).digest("hex"),
    "fb8d392eac03da588cbc2ec0f1583ef4cc66527e6fa625200127954803875978");
});

test("AC-6 the current contract differs from v3 only at revision and the three descriptions", () => {
  const { record: historical } = readRecord(core, "tool", historicalRef);
  const comparable = structuredClone(current);
  comparable.revision = historical.revision;
  comparable.data.description = historical.data.description;
  delete comparable.data.input_schema.properties.instance_id.description;
  delete comparable.data.input_schema.properties.id.description;
  assert.deepEqual(comparable, historical);
});
