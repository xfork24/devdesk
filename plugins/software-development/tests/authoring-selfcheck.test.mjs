// The self-check in the authoring skill is the developer's copy of the Host's candidate rules.
// Run it against a package that the Host refuses, so the two cannot drift silently.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const skill = readFileSync(new URL("../catalog/skills/domain-package-authoring-v3.md", import.meta.url), "utf8");
const script = skill.match(/```js\n(\/\/ 用法: node selfcheck\.mjs[\s\S]*?)```/)[1];
const dir = mkdtempSync(join(tmpdir(), "selfcheck-"));
const scriptPath = join(dir, "selfcheck.mjs");
writeFileSync(scriptPath, script);

function pkg(handlers) {
  const root = mkdtempSync(join(tmpdir(), "pkg-"));
  mkdirSync(join(root, "runtime"));
  writeFileSync(join(root, "runtime/worker.mjs"), "export const handlers = {};\n");
  writeFileSync(join(root, "domain.json"), JSON.stringify({
    id: "pile-daily", version: "0.1.0",
    businesses: [{ id: "daily", services: [{ id: "pile-daily.report", version: 1 }] }],
    services: [{ id: "pile-daily.report", version: 1, modes: ["interactive"], handler: "pile-daily.report.process" }],
    runtime: { entry: "runtime/worker.mjs", handlers },
  }));
  return root;
}
const check = (root) => spawnSync("node", [scriptPath, root, "pile-daily", "daily", "pile-daily.report", "1", "interactive", "headless"], { encoding: "utf8" });

test("a package whose handlers all carry the domain id passes", () => {
  const r = check(pkg({ "pile-daily.report.process": {} }));
  assert.match(r.stdout, /SELFCHECK OK/);
});

test("a legacy handler outside the domain id is refused, as the Host refuses it", () => {
  const r = check(pkg({ "pile-daily.report.process": {}, "pile-daily-report.generate.process": {} }));
  assert.notEqual(r.status, 0);
  assert.match(r.stdout, /pile-daily-report\.generate\.process 必须以 pile-daily\. 开头/);
});

// The Host compares the delivered service block with the signed service_schema after the build
// and refuses any difference. This is the case round 5 failed on: materials and file counts missing.
function pkgWithService(service) {
  const root = mkdtempSync(join(tmpdir(), "pkg-"));
  mkdirSync(join(root, "runtime"));
  writeFileSync(join(root, "runtime/worker.mjs"), "export const handlers = {};\n");
  writeFileSync(join(root, "domain.json"), JSON.stringify({
    id: "pile-daily", version: "0.1.0",
    businesses: [{ id: "daily", services: [{ id: "pile-daily.report", version: 1 }] }],
    services: [{ id: "pile-daily.report", version: 1, modes: ["interactive"], handler: "pile-daily.report.process", ...service }],
    runtime: { entry: "runtime/worker.mjs", handlers: { "pile-daily.report.process": {} } },
  }));
  return root;
}
const signed = {
  input_schema: { type: "object", required: ["b", "a"], properties: { a: { type: "string", description: "x" }, b: { type: "integer" } } },
  output_schema: { type: "object", properties: { rows: { type: "array" } } },
  materials: ["打桩记录图片（media_type=image/png）"], min_files: 1, max_files: 200,
};
const signedFile = join(dir, "service_schema.json");
writeFileSync(signedFile, JSON.stringify(signed));
const checkSigned = (root) => spawnSync("node", [scriptPath, root, "pile-daily", "daily", "pile-daily.report", "1", "interactive", "headless", signedFile], { encoding: "utf8" });
const delivered = {
  input_schema: { type: "object", required: ["a", "b"], properties: { a: { type: "string" }, b: { type: "integer" } } },
  output_schema: { type: "object", properties: { rows: { type: "array" } } },
  materials: ["打桩记录图片（media_type=image/png）"], min_files: 1, max_files: 200,
};

test("a service block equal to the signed service_schema passes, ignoring descriptions and required order", () => {
  assert.match(checkSigned(pkgWithService(delivered)).stdout, /SELFCHECK OK/);
});

test("a service block without the signed materials and file counts is refused, as the Host refuses it", () => {
  const { materials, min_files, max_files, ...bare } = delivered;
  const r = checkSigned(pkgWithService(bare));
  assert.notEqual(r.status, 0);
  assert.match(r.stdout, /materials 必须等于已签 service_schema\.materials/);
  assert.match(r.stdout, /min_files/);
  assert.match(r.stdout, /max_files/);
});

test("a service block that adds what the contract does not sign is refused too", () => {
  const r = checkSigned(pkgWithService({ ...delivered, resources: { gpu: 1 } }));
  assert.notEqual(r.status, 0);
  assert.match(r.stdout, /resources/);
});
