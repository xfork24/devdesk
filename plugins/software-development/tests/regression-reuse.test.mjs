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

// The same merge, decided by a manager under a silent grant instead of a person.
function delegated(opinion, deferred) {
  const original = ran(source, "first");
  const input = merge(original, reused(original));
  input.facts.candidate_advisory.result = opinion;
  input.facts.approval = {
    delegate_confirmation: "decided",
    delegate_decision: { on_behalf_of: "keeper", conclusion: "accept", deferred },
    result: { inputs: { ...input.facts.approval.result.inputs, product_acceptance: opinion } },
  };
  return input;
}
const confirming = (input) => ({ operation: "$confirmation", contract: input.contract,
  context: { test_configuration: input.context.test_configuration },
  facts: { approval: { result: input.facts.approval.result, delegate_decision: input.facts.approval.delegate_decision } } });

test("a merge accepts a manager's decision on an accepting opinion", () => {
  const input = delegated({ recommendation: "ready", open_issues: [] }, []);
  assert.deepEqual(authorizeDelivery(input), { allowed: true });
  assert.deepEqual(authorizeDelivery(confirming(input)), { allowed: true });
});

test("a manager hands each open product item to a later step and accepts no risk", () => {
  const opinion = { recommendation: "needs_attention", open_issues: ["长标题换行", "空列表提示"] };
  const later = opinion.open_issues.map((item) => ({ item, owner_step: "acceptance" }));
  const allowed = (deferred) => {
    const input = delegated(opinion, deferred);
    return [authorizeDelivery(input).allowed, authorizeDelivery(confirming(input)).allowed];
  };
  assert.deepEqual(allowed(later), [true, true]);
  for (const missing of [[], later.slice(1), [{ ...later[0], owner_step: "" }, later[1]]]) {
    assert.deepEqual(allowed(missing), [false, false]);
  }
});

test("a merge refuses a decision without its authority or next to a signature", () => {
  for (const change of [
    (a) => { delete a.delegate_confirmation; }, (a) => { delete a.delegate_decision; },
    (a) => { a.delegate_decision.conclusion = "needs_decision"; },
    (a) => { a.delegate_decision.on_behalf_of = ""; }, (a) => { a.human_confirmation = "signed"; },
  ]) {
    const input = delegated({ recommendation: "ready", open_issues: [] }, []);
    change(input.facts.approval);
    assert.equal(authorizeDelivery(input).allowed, false, change.toString());
  }
});

// A refused review counts once a person signed an exception to exactly that review.
const exception = { confirmation_ref: "exception", execution_id: "review-1", subject_id: "owner", reason: "改码前的记录无法补出" };
function refusedReview(signed) {
  const original = ran(source, "first");
  const input = merge(original, reused(original));
  for (const review of [input.facts.review.result, input.facts.approval.result.inputs.review]) review.approve = false;
  if (signed) for (const fact of [input.facts.review, input.facts.approval]) fact.human_exceptions = structuredClone(signed);
  input.facts.review.step = "review";
  return input;
}

test("a signed exception to a refused review lets the delivery go on", () => {
  assert.equal(authorizeDelivery(refusedReview()).allowed, false);
  assert.equal(authorizeDelivery(confirming(refusedReview())).allowed, false);
  const input = refusedReview({ review: exception });
  assert.deepEqual(authorizeDelivery(input), { allowed: true });
  assert.deepEqual(authorizeDelivery({ ...input, operation: "git.source.publish" }), { allowed: true });
  const confirmation = confirming(input);
  confirmation.facts.approval.human_exceptions = { review: exception };
  assert.deepEqual(authorizeDelivery(confirmation), { allowed: true });
});

test("an exception to another review, or without its signature, changes nothing", () => {
  for (const signed of [{ design_review: exception }, { review: { ...exception, confirmation_ref: "" } }, { review: { ...exception, reason: " " } }, {}]) {
    assert.equal(authorizeDelivery(refusedReview(signed)).allowed, false, JSON.stringify(signed));
  }
  const other = refusedReview({ review: exception });
  other.facts.review.workspace_revision = candidate;
  assert.equal(authorizeDelivery(other).allowed, false);
  const failed = refusedReview({ review: exception });
  failed.facts.source_regression.result.exit_code = 1;
  assert.equal(authorizeDelivery(failed).allowed, false);
});
