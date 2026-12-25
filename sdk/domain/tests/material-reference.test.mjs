import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { callProblems } from "../lib/material-operations.mjs";

test("material identity and regions have the same paths as Host admission", () => {
  const fixture = JSON.parse(readFileSync(new URL("../../../tests/fixtures/replay/silent-approval.json", import.meta.url)));
  for (const item of fixture.materials) {
    const issues = callProblems(item);
    const field = item.error || (item.materials[0].ref && "ref");
    if (field) assert.ok(issues.some((problem) => problem.includes("materials[0]." + field)));
    else assert.deepEqual(issues, []);
  }
});
