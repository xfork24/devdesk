import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const cli = fileURLToPath(new URL("../cli/devdesk-domain.mjs", import.meta.url));
const run = (...args) => spawnSync(process.execPath, [cli, ...args], { encoding: "utf8" });

function templatePackage(edit) {
  const dir = path.join(mkdtempSync(path.join(os.tmpdir(), "devdesk-sdk-check-")), "p");
  assert.equal(run("init", "demo.pkg", dir).status, 0);
  const manifest = path.join(dir, "domain.json");
  writeFileSync(manifest, `${JSON.stringify(edit(JSON.parse(readFileSync(manifest, "utf8"))), null, 2)}\n`);
  return dir;
}

// A delivered package once inlined its entity types in domain.json; check crashed
// with a TypeError instead of telling the author what to fix.
test("entity_types 内联在 domain.json 里时 check 报出原因而不是崩溃", () => {
  const dir = templatePackage((m) => ({ ...m, entity_types: { "demo.pkg.item:1": { title: "x", data_schema: {} } } }));
  const out = run("check", dir);
  assert.equal(out.status, 1);
  assert.doesNotMatch(out.stderr, /TypeError/);
  assert.match(out.stderr, /entity_types 必须是包内文件路径（configurations\/entity-types\/<名称>\.json）/);
});

test("entity_types 指向包内不存在的文件时 check 指出该路径", () => {
  const dir = templatePackage((m) => ({ ...m, entity_types: "configurations/entity-types/missing.json" }));
  const out = run("check", dir);
  assert.equal(out.status, 1);
  assert.doesNotMatch(out.stderr, /TypeError/);
  assert.match(out.stderr, /entity_types 指向的文件不在包内：configurations\/entity-types\/missing\.json/);
});
