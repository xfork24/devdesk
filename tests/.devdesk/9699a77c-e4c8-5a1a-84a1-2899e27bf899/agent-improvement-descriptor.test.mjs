import assert from "node:assert/strict";
import { existsSync, readFileSync, statSync } from "node:fs";
import test from "node:test";

const protocolDirectory = new URL("../../../crates/spi/src/protocol/", import.meta.url);
const descriptorFile = new URL("agent_improvement.json", protocolDirectory);
const requiredTargets = ["workflow", "skill", "platform"];

test("The embedded agent improvement descriptor declares version 1 and unique supported targets", () => {
  assert.ok(statSync(protocolDirectory).isDirectory(), "The SPI source directory must be available");
  assert.ok(existsSync(descriptorFile), "The embedded agent_improvement.json descriptor must exist");

  const descriptor = JSON.parse(readFileSync(descriptorFile, "utf8"));
  assert.ok(descriptor && typeof descriptor === "object" && !Array.isArray(descriptor),
    "The descriptor must be a JSON object");
  assert.equal(descriptor.schema_version, 1, "schema_version must be the integer 1");
  assert.ok(Array.isArray(descriptor.targets), "targets must be an array");
  assert.ok(descriptor.targets.every((target) => typeof target === "string"),
    "Each target must be a string");

  const targets = new Set(descriptor.targets);
  assert.equal(targets.size, descriptor.targets.length, "targets must be unique");
  for (const target of requiredTargets) {
    assert.ok(targets.has(target), `targets must include ${target}`);
  }
});
