import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

function projectJson(path) {
  return JSON.parse(readFileSync(new URL(`../../../${path}`, import.meta.url)));
}

test("Capability discovery preserves the existing handler and RPC contract", () => {
  const schema = projectJson("schemas/domain-capability-discovery.schema.json");
  assert.equal(schema.properties.schema_version.const, 1);
  assert.ok(schema.required.includes("handlers"));
  assert.ok(schema.required.includes("rpc"));
  assert.ok(schema.$defs.layer.enum.includes("L0"));
  assert.ok(schema.$defs.layer.enum.includes("L1"));
  assert.equal(schema.additionalProperties, false);
  assert.ok(schema.$defs.handler.required.includes("layer"));
  assert.ok(schema.$defs.rpc.required.includes("access"));

  const { entries } = projectJson("crates/spi/src/rpc_contracts.json");
  assert.ok(entries.some(({ method }) => method === "workflow.improvement.configure"));
  assert.ok(entries.some(({ method }) => method === "query.workflow_improvement"));
});

test("The embedded Host improvement descriptor lists each supported target once", () => {
  const descriptor = projectJson("crates/spi/src/protocol/agent_improvement.json");
  assert.equal(descriptor.schema_version, 1);
  assert.ok(Array.isArray(descriptor.targets));
  assert.deepEqual(descriptor.targets.toSorted(), ["platform", "skill", "workflow"]);
});
