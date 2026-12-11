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
});
