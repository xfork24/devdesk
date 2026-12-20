// The self-check in the authoring skill is the developer's copy of the Host's candidate rules.
// Run it against a package that the Host refuses, so the two cannot drift silently.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const skill = readFileSync(new URL("../catalog/skills/domain-package-authoring-v2.md", import.meta.url), "utf8");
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
