import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

test("the Host detail descriptor declares protocol version 1 and each supported target once", () => {
  const source = new URL(
    "../../../crates/spi/src/protocol/agent_improvement.json",
    import.meta.url,
  );
  let raw;
  try {
    raw = readFileSync(source, "utf8");
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    assert.fail("Host detail catalog is missing its agent_improvement descriptor compile input");
  }

  const descriptor = JSON.parse(raw);
  assert.ok(
    descriptor !== null && typeof descriptor === "object" && !Array.isArray(descriptor),
    "agent_improvement must be a JSON object",
  );
  assert.equal(descriptor.schema_version, 1, "schema_version must be the integer 1");
  assert.ok(Array.isArray(descriptor.targets), "targets must be an array");
  assert.deepEqual(
    descriptor.targets.toSorted(),
    ["platform", "skill", "workflow"],
    "targets must contain platform, skill and workflow exactly once each",
  );
});
