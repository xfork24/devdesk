// The delivery verifier and the Host decide the same way about a pair of regression receipts.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { authorizeDelivery, regressionPair } from "../runtime/worker.mjs";

const table = JSON.parse(readFileSync(
  new URL("../../../crates/engineering/src/testing/regression_pair_cases.json", import.meta.url), "utf8"));

const receipt = (...changes) => {
  const result = structuredClone(table.receipt);
  for (const change of changes) {
    for (const [key, value] of Object.entries(change ?? {})) {
      if (value === null) delete result[key];
      else result[key] = value;
    }
  }
  return result;
};

for (const item of table.cases) {
  test(`${item.accept ? "accepts" : "refuses"}: ${item.name}`, () => {
    assert.equal(
      regressionPair(receipt(table.source, item.source), receipt(table.candidate, item.candidate)),
      item.accept,
    );
  });
}

const source = "a".repeat(40), candidate = "b".repeat(40), branch = "devdesk/features/example";
const image = "sha256:" + "1".repeat(64);
const recipe = { runner: "node_test", files: ["tests/a.mjs"], timeout_seconds: 60 };

function ran(revision, id) {
  return {
    candidate: revision, operation_id: id, container_id: `box-${id}`, status: "succeeded", origin: "external",
    expected_failure: false, assertion_failed: false, writer_revoked: true, exit_code: 0,
    counts: { tests: 2, passed: 2, failed: 0 }, image_digest: image, recipe: { ...recipe, image },
    execution: { exit_code: 0, recipe_digest: "d".repeat(64),
      termination: { timed_out: false, cancelled: false, writer_revoked: true } },
    tree: "c".repeat(40), environment_digest: "e".repeat(64),
  };
}

function reused(original) {
  return {
    ...structuredClone(original), candidate, operation_id: "second",
    reuse: { version: 1, operation_id: original.operation_id,
      executed: { revision: original.candidate, tree: original.tree },
      requested: { revision: candidate, tree: original.tree } },
  };
}

function merge(original, merged) {
  const opinion = { recommendation: "ready", open_issues: [] };
  const review = { approve: true };
  return {
    contract: "git.delivery", operation: "git.delivery.merge",
    context: { source_revision: source, source_branch: branch, candidate_revision: candidate,
      destination: "mainline", test_configuration: { independent_runner: "node_test", regression: recipe } },
    facts: {
      review: { workspace_revision: source, result: review },
      source_regression: { platform_operation: "tests.project", result: original },
      candidate_regression: { platform_operation: "tests.project", result: merged },
      source_publication: { platform_operation: "git.source.publish", result: { branch, revision: source } },
      children: { result: [{ synchronized: true, pull_request: { merged: true } }] },
      candidate_advisory: { result: opinion },
      approval: { human_confirmation: "signed", result: { inputs: structuredClone({
        publication: { revision: candidate, source_revision: source }, review,
        source_regression: original, merge_regression: merged, product_acceptance: opinion }) } },
    },
  };
}

test("a merge accepts the source regression for an equal candidate tree", () => {
  const original = ran(source, "first");
  assert.deepEqual(authorizeDelivery(merge(original, reused(original))), { allowed: true });
});

test("a merge refuses a reuse of a failed or partial run, another tree or another recipe", () => {
  const original = ran(source, "first");
  for (const change of [
    (r) => { r.counts.passed = 1; }, (r) => { r.counts.skipped = 1; }, (r) => { r.exit_code = 1; },
    (r) => { r.tree = "9".repeat(40); }, (r) => { r.reuse.executed.tree = "9".repeat(40); },
    (r) => { r.execution.recipe_digest = "8".repeat(64); }, (r) => { r.recipe.timeout_seconds = 90; },
    (r) => { delete r.reuse; }, (r) => { r.operation_id = "first"; },
  ]) {
    const merged = reused(original);
    change(merged);
    assert.equal(authorizeDelivery(merge(original, merged)).allowed, false, change.toString());
  }
});
