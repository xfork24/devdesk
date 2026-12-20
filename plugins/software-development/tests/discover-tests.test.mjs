import test from "node:test";
import assert from "node:assert/strict";
import { discoverTests } from "../runtime/worker.mjs";

// The Host sends revision, files, paths and matches; it no longer sends an `omitted` list.
const input = (files, paths = []) => ({ revision: "r1", files, paths, matches: {} });

test("an empty repository is discovered without an omitted list", () => {
  const result = discoverTests(input({}));
  assert.equal(result.source, "unconfigured");
  assert.deepEqual(result.notes, []);
});

test("a package.json test script yields a command regression", () => {
  const result = discoverTests(input({ "package.json": JSON.stringify({ scripts: { test: "node --test" } }) }));
  assert.equal(result.source, "repository");
  assert.deepEqual(result.configuration.regression.command.argv, ["npm", "test"]);
});

test("every python unittest file is listed", () => {
  const paths = Array.from({ length: 150 }, (_, i) => `tests/test_${i}.py`);
  const result = discoverTests(input({}, paths));
  assert.equal(result.files.length, 150);
});
