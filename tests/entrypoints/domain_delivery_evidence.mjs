import assert from "node:assert/strict";
import { test } from "node:test";
import { executionGroups } from "../../plugins/software-development/web/src/workflow/records/workflow-record-data.ts";
import { lowerPhases } from "../../sdk/domain/lib/phase-workflow.mjs";
import { readFileSync } from "node:fs";
import { authorizeDelivery, connectProject, discoverTests } from "../../plugins/software-development/runtime/worker.mjs";

import { deliveryReview, preflightReview, preflightWorkflow } from "../../plugins/software-development/web/src/workflow/manager/delivery-review.ts";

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

test("Task merge consumes the current independent phase review while legacy Tasks remain readable", () => {
  const input = task();
  assert.equal(authorizeDelivery(input).allowed, true);
  input.facts.candidate_advisory = {};
  deny(input);
  input.facts.candidate_advisory.result = { approve: false };
  deny(input);
  input.facts.candidate_advisory.result.approve = true;
  assert.equal(authorizeDelivery(input).allowed, true);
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

test("P5c baseline and candidate CI failures require additive repairs after a real Task merge", async () => {
  const {incrementalRepair} = await import("../../plugins/software-development/web/src/incremental-repair.ts");
  const read = path => JSON.parse(readFileSync(new URL(path,import.meta.url)));
  const p5c = name => read(`../../docs/plans/architecture-quality-governance/acceptance/p5c/e2e-711efcb0/${name}.json`);
  const original = p5c("task-github-merged");
  const branchCI = p5c("github-candidate-ci");
  const base = p5c("github-baseline-ci");
  const plan = p5c("repair-plan-native-image-output").outputs[0].data.value.tasks;
  const added = p5c("stage-close-task-registration").outputs[0].data.value.created;
  assert.equal(original.merged,true);
  assert.equal(branchCI.pr.merged,false);
  assert.notEqual(branchCI.pr.head,base.commit);
  for (const job of ["workbench","Rust (ubuntu-24.04)","Rust (macos-latest)"]) {
    for (const run of [base,branchCI]) assert.ok(run.checks.some(c=>c.name===job && c.conclusion==="failure"));
  }
  assert.equal(added.length,3);
  assert.deepEqual(added.map(item=>item.key),plan.map(item=>item.key));
  const scope = plan.map(item=>item.title).join("，");
  const defaults = read("../../plugins/software-development/catalog/defaults.json");
  const rev = defaults.workflow_ref.split(":").at(-1);
  const document = lowerPhases(read(`../../plugins/software-development/catalog/workflows/builtin-workflow-feature-development-v${rev}.json`)).data;
  const implementation = document.steps.find(s=>s.key==="implementation");
  const merge = {step:"merge",status:"needs_reconciliation"};
  const runtime = {active_plan_revision_id:"original", plan:{document},
    steps:[{step:"implementation",status:"completed",merged:original.merge_commit_sha},merge]};
  assert.equal(incrementalRepair(runtime,scope),undefined);
  merge.status = "completed";
  assert.equal(incrementalRepair(runtime,scope),undefined);
  merge.status = "queued";
  assert.equal(incrementalRepair(runtime,""),undefined);
  for (let round=1; round<=2; round++) {
    const prefix = `repair_${round}_`;
    const draft = incrementalRepair(runtime, scope);
    const replacements = draft.operations.filter(op => op.type === "upsert_step").map(op => op.step);
    assert.ok(!replacements.some(step=>step.key==="implementation"));
    assert.equal(replacements.find(s=>s.key===prefix+"plan_review").confirmation,"human");
    assert.equal(replacements.find(s=>s.key===prefix+"planning").inputs.repair_scope.value,scope);
    assert.equal(replacements.find(s=>s.key===prefix+"implementation").executor.workflow_ref,implementation.executor.workflow_ref);
    const predecessor = runtime.steps.at(-1).step;
    assert.deepEqual(replacements[0].dependencies,[round === 1 ? "implementation" : predecessor]);
    document.steps = [...document.steps.filter(s=>!replacements.some(n=>n.key===s.key)),...replacements];
    assert.equal(incrementalRepair(runtime,scope),undefined);
    runtime.steps.push({step:prefix+"implementation",status:"completed"});
  }
  assert.equal(runtime.steps[0].merged,original.merge_commit_sha);
});

test("target advances after approval, forcing new candidate evidence and a fresh human signature", () => {
  const input = feature();
  input.context.candidate_revision = baseline;
  deny(input);
  input.facts.candidate_regression = done(baseline);
  deny(input);
  assert.deepEqual(authorizeDelivery(sign(input)),{allowed:true});
});

test("Engineering Standard retains historical gates while dispatching four Feature and two Task phases", () => {
  const catalog = new URL("../../plugins/software-development/catalog/", import.meta.url);
  const read = (file) => JSON.parse(readFileSync(new URL(file, catalog)));
  const defaults = read("defaults.json");
  const latest = read("standards/builtin-standard-engineering-delivery-v20.json");
  assert.equal(defaults.standard_ref, `${latest.identity}:${latest.revision}`);
  assert.deepEqual(latest.root_workflow_refs, [defaults.workflow_ref, defaults.task_workflow_ref]);
  for (const [family, oldRevision, phaseKeys] of [
    ["feature", 19, ["phase_requirements", "phase_design", "phase_integration", "phase_delivery"]],
    ["task", 16, ["phase_tdd", "phase_integrate"]],
  ]) {
    const load = (v) => read(`workflows/builtin-workflow-${family}-development-v${v}.json`);
    const previous = load(oldRevision);
    assert.equal(lowerPhases(previous), previous);
    const source = load(oldRevision + 1);
    assert.deepEqual(source.data.steps.map(s => s.key), phaseKeys);
    assert.ok(source.data.steps.every(s => s.executor.type === "phase" && s.executor.reviews.length));
    const current = lowerPhases(source).data;
    const keys = current.steps.map(s => s.key);
    assert.deepEqual(keys.filter(key => key !== "delivery_review"), previous.data.steps.map(s => s.key));
    const gates = doc => doc.steps.filter(s => s.confirmation === "human").map(s => s.key);
    assert.deepEqual(gates(current), gates(previous.data));
    const checks = doc => doc.operation_evidence["git.delivery"].checks["git.delivery.merge"];
    assert.deepEqual(checks(current), family === "task"
      ? [...checks(previous.data), "candidate_advisory"] : checks(previous.data));
    assert.equal(current.inputs.feature.delivery_ref, "software-development.delivery-feature-request:2");
    const changed = structuredClone(source);
    changed.data.steps[0].executor.reviews = [];
    assert.throws(() => lowerPhases(changed), /独立验收/);
  }
});

test("execution history keeps old stages and nests Task phases under current Feature integration", () => {
  const records = ["phase_tdd", "phase_integrate"].map(stage => ({stage, root_stage: "phase_integration"}));
  const directory = executionGroups(records);
  assert.equal(directory.length, 4);
  assert.deepEqual(directory[2].entries, records);
  assert.deepEqual(executionGroups(records, true).map(group => group.entries), [[records[0]], [records[1]]]);
  assert.equal(executionGroups([{stage:"planning"}]).length,5);
  assert.equal(executionGroups([{stage:"custom"}]).at(-1).id,"other");
});

test("D09 checks the frozen packet before consuming the signature or dispatching a merge", () => {
  for (const revision of [19, 20]) {
    const workflow = JSON.parse(readFileSync(new URL(
      `../../plugins/software-development/catalog/workflows/builtin-workflow-feature-development-v${revision}.json`,
      import.meta.url)));
    const binding = lowerPhases(workflow).data.operation_evidence["git.delivery"];
    assert.deepEqual(binding.checks.$confirmation, ["approval"]);
    assert.equal(binding.sources.approval.human_confirmation, true);
  }
  const { context, facts } = feature();
  const approval = facts.approval;
  delete approval.human_confirmation;
  const input = {contract: "git.delivery", operation: "$confirmation",
    context: {test_configuration:context.test_configuration}, facts: {approval}};
  const packet = approval.result.inputs;
  const allowed = () => authorizeDelivery(input).allowed;
  assert.equal(allowed(), true);
  for (const mutation of [
    p => { p.review.approve = false; },
    p => { p.merge_regression.candidate = baseline; },
    p => { p.merge_regression.operation_id = p.source_regression.operation_id; },
    p => { p.merge_regression.skipped = true; },
    p => { p.product_acceptance.recommendation = "hold"; },
  ]) {
    const changed = structuredClone(input);
    mutation(changed.facts.approval.result.inputs);
    deny(changed);
  }
  packet.product_acceptance = {recommendation: "needs_attention", open_issues: ["A","B"]};
  deny(input);
  const detail = {record:{id:"result"},output:{value:approval.result}};
  const ui = deliveryReview("result", detail, true, ["only prototype", "limited sample"]);
  const signed = approval.human_acknowledgements = {subject_id:"reviewer",reason:"narrow scope",items:ui.signed};
  assert.equal(allowed(),true);
  signed.items[0].candidate = source;
  deny(input);
  signed.items[0].candidate = candidate;
  signed.items[0].issue = "B";
  deny(input);
  signed.items[0].issue = "A";
  signed.items[1].reason = " ";
  deny(input);
});

test("project preflight accepts only the current saved configuration, commit, installed image and real call", () => {
  const configuration = {language:"JavaScript", independent_runner:"node_test", regression};
  const receipt = done(source).result, call = receipt.operation_id;
  const view = {record:{data:{
    workflow_ref:preflightWorkflow, status:"completed",
    inputs:{repository:{revision:source},test_configuration:configuration},
    steps:[{id:"step",step:"regression",tool_call_id:call,outputs:{result:"receipt"}}],
  }}, outputs:{receipt:{execution_id:"step", provenance:{kind:"platform",tool:"tests.project",call_id:call},value:receipt}}};
  const installations = [{artifact:{image_id:image}}];
  const check = (v = view, config = configuration, revision = source, installed = installations) =>
    preflightReview(v, config, revision, installed);
  assert.match(check(), /1\/1 通过/);
  assert.match(check(view, configuration, candidate), /不匹配/);
  assert.match(check(view, {...configuration, regression:{...regression, timeout_seconds:9}}), /不匹配/);
  assert.match(check(view, configuration, source, []), /镜像/);
  for (const forge of [
    output => output.provenance.kind = "agent",
    output => output.provenance.call_id = "old",
    output => output.value.operation_id = "old",
    output => output.value.recipe.files = ["stale.test.mjs"],
    output => output.value.skipped = true,
    output => output.value.counts.tests = 0,
    output => output.value.exit_code = 1,
  ]) {
    const bad = structuredClone(view);
    forge(bad.outputs.receipt);
    assert.doesNotMatch(check(bad), /1\/1 通过/);
  }
  view.record.data.status = "blocked";
  view.record.data.steps[0].failure = {message:"缺少 Python"};
  assert.match(check(), /缺少 Python.*离线依赖/);
});
