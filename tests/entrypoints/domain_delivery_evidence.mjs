import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { authorizeDelivery, connectProject, discoverTests } from "../../plugins/software-development/runtime/worker.mjs";

import { deliveryReview } from "../../plugins/software-development/web/src/workflow/manager/delivery-review.ts";

const source = "a".repeat(40), candidate = "b".repeat(40), baseline = "c".repeat(40);
const branch = "devdesk/features/example", image = "sha256:" + "1".repeat(64);
const regression = { runner: "node_test", files: ["tests/ac.mjs"], timeout_seconds: 60 };

function done(revision, operation = "tests.project", red = false) {
  const exit_code = red ? 1 : 0;
  return { platform_operation: operation, result: {
    candidate: revision, operation_id: operation + revision, status: "succeeded", origin: "external",
    expected_failure: red, assertion_failed: red, exit_code, writer_revoked: true,
    counts: { tests: 1, passed: red ? 0 : 1, failed: red ? 1 : 0 },
    image_digest: image, recipe: { ...regression, image }, container_id: revision,
    execution: { exit_code, recipe_digest: "d".repeat(64), files: [{path:"tests/ac.mjs",sha256:"a".repeat(64)}],
      termination: { timed_out: false, cancelled: false, writer_revoked: true } },
  }};
}

function sign(input) {
  const { facts, context } = input;
  facts.approval = { human_confirmation: "persisted-confirmation", result: { inputs: structuredClone({
    publication: { revision: context.candidate_revision, source_revision: context.source_revision },
    review: facts.review.result, source_regression: facts.source_regression.result,
    merge_regression: facts.candidate_regression.result, product_acceptance: facts.candidate_advisory.result,
  }) } };
  return input;
}

function feature() {
  return sign({
    contract: "git.delivery", operation: "git.delivery.merge",
    context: { source_revision: source, source_branch: branch, candidate_revision: candidate,
      destination: "mainline", test_configuration: { independent_runner: "node_test", regression: structuredClone(regression) } },
    facts: {
      review: { workspace_revision: source, result: { approve: true } },
      source_regression: done(source),
      source_publication: { platform_operation: "git.source.publish", result: { branch, revision: source } },
      children: { result: [{ synchronized: true, pull_request: { merged: true } }] },
      candidate_regression: done(candidate),
      candidate_advisory: { result: { recommendation: "ready", open_issues: [] } },
    },
  });
}

function task() {
  const input = feature();
  input.context.destination = "parent_work";
  delete input.facts.approval;
  delete input.facts.children;
  delete input.facts.candidate_advisory;
  input.facts.green = done(source, "tests.run");
  input.facts.red = done(baseline, "tests.run", true);
  return input;
}

function deny(input) {
  assert.equal(authorizeDelivery(input).allowed, false);
}

test("mainline requires a current approval packet, review and synchronized children", () => {
  assert.deepEqual(authorizeDelivery(feature()), { allowed: true });
  for (const change of [
    f => { f.review.workspace_revision = candidate; }, f => { f.review.result.approve = false; },
    f => { f.source_publication.result.branch = "another-branch"; },
    f => { f.approval.result.inputs.publication.revision = source; },
    f => { f.approval = { result: { approved: true } }; }, f => { delete f.children; },
    f => { f.children.result[0].synchronized = false; }, f => { f.children.result = []; },
    f => { f.candidate_advisory.result.recommendation = "hold"; },
  ]) {
    const input = feature(); change(input.facts); deny(input);
  }
});

test("formal delivery blocks missing, skipped, empty, failed, foreign or unsealed regression on either revision", () => {
  const absent = feature();
  for (const config of [null, {}, { regression: null }]) {
    absent.context.test_configuration = config;
    deny(absent);
  }
  for (const name of ["source_regression", "candidate_regression"]) {
    for (const change of [
      r => { r.skipped = true; r.reason = "no_regression_configured"; },
      r => { r.candidate = baseline; }, r => { r.counts.tests = r.counts.passed = 0; },
      r => { r.counts.skipped = 1; }, r => { r.writer_revoked = false; },
      r => { r.execution.termination.timed_out = true; }, r => { r.execution = null; },
      r => { r.exit_code = r.execution.exit_code = 2; }, r => { r.failure_type = "environment"; },
      r => { r.recipe.timeout_seconds = 180; }, r => { r.execution.recipe_digest = "f".repeat(64); },
    ]) {
      const input = feature(); change(input.facts[name].result); deny(sign(input));
    }
  }
});

test("Task requires a real assertion Red and the same frozen file and recipe Green before publishing", () => {
  for (const operation of ["git.source.publish", "git.delivery.open", "git.delivery.merge"]) {
    for (const change of [
      f => { delete f.red; }, f => { f.red.result.execution.files = f.green.result.execution.files = []; }, f => { delete f.green; }, f => { f.red.result.expected_failure = false; },
      f => { f.red.result.failure_type = "environment"; }, f => { f.red.result.counts.failed = 0; },
      f => { f.green.result.candidate = candidate; }, f => { f.green.result.skipped = true; },
      f => { f.green.result.execution.files[0].sha256 = "b".repeat(64); },
      f => { f.green.result.execution.recipe_digest = "b".repeat(64); },
    ]) {
      const input = task(); input.operation = operation;
      assert.equal(authorizeDelivery(input).allowed, true);
      change(input.facts); deny(input);
    }
  }
});

test("only a signed exploration waiver covers an unexecuted project suite, never independent tests", () => {
  for (const input of [task(), feature()]) {
    const waiver = { mode: "exploration", reason: "initial prototype",
      authorization: { command_id: "save", subject_id: "owner", project_id: "project" } };
    Object.assign(input.context.test_configuration, { regression: null, waiver });
    for (const name of ["source_regression", "candidate_regression"]) {
      Object.assign(input.facts[name].result, {
        skipped: true, waived: true, waiver: structuredClone(waiver), reason: "exploration",
        exit_code: null, execution: null, counts: { tests: 0, passed: 0, failed: 0 },
      });
    }
    if (input.facts.approval) sign(input);
    assert.equal(authorizeDelivery(input).allowed, true);
    if (input.facts.green) {
      input.facts.green.result.skipped = true; deny(input); delete input.facts.green.result.skipped;
    }
    input.facts.source_regression.result.reason = "unavailable"; deny(input);
    input.facts.source_regression.result.reason = "exploration";
    delete waiver.authorization; deny(input);
  }
});

test("ordinary approval cannot release hold, and attention requires explicit per-risk current signatures", () => {
  const input = feature();
  const opinion = input.facts.candidate_advisory.result;
  opinion.open_issues = ["risk 1", "risk 2"];
  opinion.recommendation = "hold"; deny(sign(input));
  opinion.recommendation = "needs_attention"; deny(sign(input));
  const signed = input.facts.approval.human_acknowledgements = { subject_id: "reviewer", reason: "narrow batch",
    items: opinion.open_issues.map(issue => ({ issue, decision: "accept_risk", reason: "sandbox only", candidate })) };
  assert.equal(authorizeDelivery(input).allowed, true);
  signed.items[0].candidate = source; deny(input);
  signed.items[0].candidate = candidate; signed.items.pop(); deny(input);
});

test("connection namespace cannot move the target and guarded completion is read-only", () => {
  const input = {repository:"owner/repo", mainline:"isolated/alpha", branch_namespace:"isolated/alpha"};
  assert.deepEqual(connectProject(input), input);
  assert.throws(() => connectProject({...input,mainline:"main"}));
  assert.deepEqual(authorizeDelivery({operation:"$completion"}), {allowed:true});
});

if (process.env.DEVDESK_DOCKER_RECEIPTS) test("authorize raw receipts from the isolated Rust/Docker acceptance", () => {
  const raw = readFileSync(process.env.DEVDESK_DOCKER_RECEIPTS, "utf8").split("\n").find(line => line.startsWith("{") && line.includes('"receipts"'));
  const { receipts: r, git } = JSON.parse(raw);
  for (const input of [task(), feature()]) {
    Object.assign(input.context, {source_revision: git.source, candidate_revision:git.candidate});
    const {image, ...recipe} = r.source_regression.recipe;
    delete recipe.command.cwd;
    delete recipe.command.environment;
    input.context.test_configuration.regression = recipe;
    const facts = input.facts;
    facts.source_publication.result.revision = facts.review.workspace_revision = git.source;
    facts.source_regression.result = r.source_regression;
    facts.candidate_regression.result = r.merge_regression;
    if (facts.red) {facts.red.result = r.red; facts.green.result = r.green;} else sign(input);
    assert.deepEqual(authorizeDelivery(input), {allowed:true});
  }
});

test("approval UI requires current material, a live request and one reason per pending risk", () => {
  const detail = {record:{id:"result"},output:{value:feature().facts.approval.result}};
  const check = (reasons = [], pending = true) => deliveryReview("result",detail,pending,reasons);
  const packet = detail.output.value.inputs;
  assert.equal(check().valid,true);
  assert.equal(check([],false).valid,false);
  assert.equal(deliveryReview("different",detail,true).valid,false);
  detail.record.historical = true;
  assert.equal(check().valid,false);
  detail.record.historical = false;
  packet.product_acceptance = {recommendation:"hold",open_issues:[]};
  assert.equal(check().valid,false);
  packet.product_acceptance = {recommendation:"needs_attention",open_issues:["A","B"]};
  assert.equal(check(["reason"," "]).valid,false);
  assert.equal(check(["one","two"],false).signed,undefined);
  assert.deepEqual(check(["one","two"]).signed, [
    {candidate, issue:"A", decision:"accept_risk", reason:"one"},
    {candidate, issue:"B", decision:"accept_risk", reason:"two"},
  ]);
  packet.merge_regression.candidate = baseline;
  assert.equal(check(["one","two"]).valid,false);
});

test("approval UI distinguishes a skipped candidate from a signed exploration waiver", () => {
  const detail = {record:{id:"R"},output:{value:feature().facts.approval.result}};
  const packet = detail.output.value.inputs;
  const check = () => deliveryReview("R",detail,true);
  packet.merge_regression.skipped = true;
  assert.equal(check().valid,false);
  assert.match(check().rows[0].text,/已执行/);
  assert.match(check().rows[1].text,/已跳过/);
  const waiver = {mode:"exploration", reason:"prototype",
    authorization:{command_id:"save",subject_id:"operator", project_id:"p"}};
  assert.throws(() => discoverTests({files:{".devdesk/tests.json":JSON.stringify({waiver})}}));
  for (const item of [packet.source_regression,packet.merge_regression])
    Object.assign(item,{skipped:true, waived:true, reason:"exploration", waiver, execution:null, exit_code:null, counts:{tests:0}});
  assert.equal(check().valid,true);
  assert.match(check().rows[1].text,/已豁免.*prototype.*operator/);
});
