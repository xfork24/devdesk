import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const root = new URL("../../../", import.meta.url);
const read = (path) => readFileSync(new URL(path, root), "utf8");
const release = "crates/host/src/domains/release/";
const signing = read(release + "lifecycle/definition_check.rs");
const sources = read(release + "lifecycle/signed_workbook.rs");
const lifecycle = read(release + "lifecycle.rs");
const trial = read(release + "service_trial.rs");
const evidence = read(release + "evidence.rs");
const pilot = read("crates/host/src/services/release.rs");
const uploads = read(release + "case_files.rs");
const materials = read("crates/host/src/transport/material_processor.rs");

// Source contract checks for the Host gates. The Python tests exercise SDK
// behavior independently. These checks do not execute a Host or issue receipts.
function routine(source, name) {
  return source.match(new RegExp(`^.*\\bfn ${name}\\b[\\s\\S]*?^}`, "m"))?.[0] ?? "";
}

test("HOST-DYNAMIC-WIRING — H2 binds the downloaded digest consumed by formal first use", () => {
  const afterTrial = routine(lifecycle, "check_trial");
  const bind = routine(trial, "bound_workbooks");
  const collect = routine(trial, "first_files");
  const formal = routine(pilot, "verify_first");
  const declaration = routine(sources, "source_issues");
  assert.match(declaration, /source\["kind"\] == "trial"[\s\S]*?!trial_source/u,
    "the pre-sign gate allows trial declarations only for a plan with that capability");
  assert.match(bind, /row\["actual"\]\[field\] == sample\["expected"\]\[field\]/u,
    "H2 preserves the signed cell expectation independently of a file digest");
  assert.match(bind, /row\["products"\]\[field\]\["sha256"\] == \*sha/u,
    "H2 checks the sealed product for the same field");
  assert.match(bind, /row\["first_files"\]\[field\] == \*sha/u,
    "H2 requires the digest reported for the declared dynamic field");
  assert.match(collect, /bound_workbooks\(plan, trial, true\)/u,
    "the digest used for first use must pass the sealed evidence checks");
  assert.match(afterTrial, /trial\["first_files"\] == .*first_files\(/u,
    "H2 validates the recorded binding against the trial evidence");
  assert.match(formal, /first_fields\(expected, &trial\["first_files"\]\)/u);
  assert.match(formal, /trial\["archive_sha256"\] == job\["installed_digest"\]/u);
  assert.match(formal, /download\["revision"\] == file\["reference"\]\["revision"\]/u);
});

test("HOST-REPLAY-IDENTITY — a same-input workbook replay can produce fresh generation evidence", () => {
  const dispatch = routine(materials, "workflow_process");
  const identity = routine(materials, "command_of");
  const deduplicatesEveryCall =
    /input\["command_id"\] = json!\(command_of\(request\)\)/u.test(dispatch)
    && /configuration_hash\(&\(&request\.execution_id, &request\.arguments\)\)/u.test(identity);
  const checksTwoGenerations =
    /source\["generation_command"\] == source\["replay_command"\]/u.test(sources);
  const handlesExplicitReplay = /(?:replay|generation)(?:_id|_key|_of|_command|_identity|_request)/u
    .test(dispatch + identity);
  assert.ok(!checksTwoGenerations || !deduplicatesEveryCall || handlesExplicitReplay,
    "the signing gate requires two commands, but the workbook dispatch gives both calls the same command");
});

test("HOST-SERVICE-OUTPUT-SOURCE — signing requires proof about the service's output", () => {
  const check = routine(sources, "sealed_sources");
  const legacySourceOnly =
    /engine\.describe_material\(project, text\(basis, "service_material_id"\)\?\)\?/u.test(check)
    && /crate::material_processor::workbook_receipt\(/u.test(check)
    && /replay\.sha256 == generated\.sha256,[\s\S]*?\)\?;\s*Ok\(\(\)\)/u.test(check);
  const verifiesActualPath = /output_path|service_output|reproduc|output_evidence/u.test(check);
  assert.ok(!legacySourceOnly || verifiesActualPath,
    "sealed handler bytes and matching platform generations still leave the actual service output path unverified");
});

test("HOST-FIELD-ISOLATION — an invalid case position cannot hide another field's bad generation command", () => {
  const gate = routine(signing, "checked_issues");
  assert.doesNotMatch(gate,
    /if[^{}]*\bfound\.is_empty\(\)[^{}]*\{[^{}]*sealed_sources\(/u,
    "the aggregate H1 errors must leave other fields eligible for receipt lookup");
});

test("HOST-LEGACY-ATTACHMENT — only new frozen plans require legacy digest-list consistency", () => {
  const catalog = "plugins/domain-onboarding/catalog/workflow/onboarding-v31.json";
  const oldPlan = JSON.parse(read(catalog));
  assert.ok(oldPlan.data.steps.every((step) =>
    !(step.tags ?? []).some((tag) => tag.includes("signed-workbook-source"))));
  const attachment = { material_id: "inventory-input", name: "stock.csv", sha256: "a".repeat(64) };
  const legacy = "b".repeat(64);
  for (const type of ["outline", "definition"]) {
    const path = `plugins/domain-onboarding/catalog/delivery_type/onboarding_${type}-v9.json`;
    const { properties } = JSON.parse(read(path)).data.content_schema.properties.verification.properties.first;
    for (const [spec, digest] of [
      [properties.files.items.properties.sha256, attachment.sha256],
      [properties.file_sha256.items, legacy],
    ]) {
      assert.equal(spec.type, "string");
      assert.match(digest, new RegExp(spec.pattern ?? "^[0-9a-f]{64}$"));
    }
  }
  assert.match(routine(pilot, "signed_upload"), /match first\["files"\]\.as_array\(\)/u);
  const planIndependentCheck = /case_files::check\(value\)/u.test(routine(signing, "issues"));
  const rejectsAnyMismatch =
    /if case\.get\("file_sha256"\)\.is_some\(\) && case\.get\("files"\)\.is_some\(\) \{\s*Rule::S10\.require\(\s*uploads\(case\)\.is_some\(\)/u
      .test(routine(uploads, "check"));
  assert.ok(!planIndependentCheck || !rejectsAnyMismatch,
    "an older plan can legitimately carry files and a different legacy list, with files taking precedence");
});

test("HOST-PRESIGN-HANDOFF — first onboarding can check authorized service output before H1", () => {
  const resolver = routine(sources, "service_output");
  const prepare = routine(lifecycle, "prepare");
  // In a new project with no managed candidate, legitimate generation and
  // replay receipts cannot satisfy an unconditional lookup of that candidate.
  const unconditionallyRequiresManagedBuild =
    /let build_id = witness\["build_id"\][\s\S]*?\.starts_with\("build:"\)[\s\S]*?\?;\s*let candidate = engine\s*\.store\s*\.extension_state_get\(NS, build_id\)\?\s*\.ok_or_else\([^;]+\)\?/u
      .test(resolver);
  const recordsBuildOnlyAfterSigning =
    /approved\(engine, run_id, decision_tag\(true\)\)\?[\s\S]*?extension_state_put\(NS, &key,/u
      .test(prepare);
  assert.ok(!(unconditionallyRequiresManagedBuild && recordsBuildOnlyAfterSigning),
    "S19 cannot complete the first authorized pre-sign handoff if it requires a managed candidate produced only after H1");
});

test("HOST-GENERATED-FIRST-WIRING — the signed digest is checked at H2 and received on first use", () => {
  const formal = routine(pilot, "verify_first");
  assert.match(trial, /first\["expected"\]\[field\]\["\$sha256"\] == \*sha/u,
    "the H2 public download must agree with the pre-generated digest signed for that field");
  assert.match(formal, /expected\["workbook_sources"\][\s\S]*?trial\["archive_sha256"\] == job\["installed_digest"\]/u,
    "first use must stay on the candidate that passed workbook evidence checks");
  assert.match(formal, /download\["sha256"\] == sha[\s\S]*?download\["revision"\] == file\["reference"\]\["revision"\]/u,
    "first-use evidence is for the downloaded bytes of that final file revision");
});

test("HOST-H2-FIELD-ISOLATION — one invalid download cannot mask another field's wrong digest", () => {
  const bind = routine(trial, "bound_workbooks");
  const downloads = routine(evidence, "downloads");
  const firstFiles = routine(trial, "first_files");
  // report lacks a download fact and summary has a different digest.
  // Both the acceptance assessment and the binding step must see both
  // failures, in traversal order, before returning the overall rejection.
  const fieldLoop = bind.match(/^    for \(field, source\) in [^\n]+\{\n([\s\S]*?)^    \}/mu)?.[1] ?? "";
  const mayExitBeforeNextField =
    /^        Rule::E4\.require\([\s\S]*?^        \)\?;/mu.test(fieldLoop)
    || /^            _ => return Err\(/mu.test(fieldLoop);
  const callsThisBinding =
    /bound_workbooks\(/u.test(downloads) || /bound_workbooks\(/u.test(firstFiles);
  assert.ok(!(mayExitBeforeNextField && callsThisBinding),
    "H2 must report the missing download for report and the digest mismatch for summary before rejecting the candidate");
});
