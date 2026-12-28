import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { addService, initPackage, TEMPLATE_DIR, upgradeTemplate } from "../lib/template.mjs";
import { teamArchive } from "../lib/team-audit.mjs";
import { loadSdk } from "../lib/sdk.mjs";

function scaffold(t) {
  const tmp = mkdtempSync(path.join(os.tmpdir(), "devdesk standalone "));
  t.after(() => rmSync(tmp, { recursive: true, force: true }));
  const dir = path.join(tmp, "example");
  initPackage(dir, "acme");
  addService(dir, "echo");
  // Do not pass any DEVDESK_* variables or search a global npm installation.
  const python = path.resolve(import.meta.dirname, "../../../.venv/bin");
  const env = { HOME: tmp, TMPDIR: tmp, PATH: [python, process.env.PATH].join(path.delimiter), PIP_NO_INDEX: "1" };
  return { dir, tmp, env, script: path.join(dir, "build.sh") };
}

test("模板配套 SDK 与当前服务、模板及编写规则一致", () => {
  const root = path.resolve(TEMPLATE_DIR, "../..");
  const version = JSON.parse(readFileSync(path.join(root, "package.json"))).version;
  const archive = path.join(TEMPLATE_DIR, ".devdesk/ci/sdk.tar.gz");
  for (const file of [
    "cli/devdesk-domain.mjs", "lib/service-model.mjs", "lib/review-model.mjs", "lib/template.mjs",
    "rules/authoring.md", "templates/package-v3/build.sh", "templates/package-v3/AGENTS.md",
  ]) {
    const bytes = execFileSync("tar", ["-xOzf", archive, `devdesk-domain-sdk-${version}/${file}`]);
    assert.deepEqual(bytes, readFileSync(path.join(root, file)), `${file} 已变更，请运行 ./scripts/release/package.sh sdk-template`);
  }
});

test("v3 独立脚本在无 SDK 环境变量时构建纯服务包，重复构建内容一致", (t) => {
  const { dir, tmp, env, script } = scaffold(t);
  const run = (...args) => execFileSync(script, args, { cwd: tmp, env, stdio: "pipe" });
  run();
  const zip = path.join(dir, "dist/acme-0.1.0.zip");
  const first = readFileSync(zip);
  const { manifest, files } = teamArchive(zip, loadSdk());
  assert.equal(manifest.ui, undefined);
  assert.equal(manifest.businesses[0].entry, undefined);
  assert.deepEqual([...files.keys()].sort(), [
    "manifest.json", "runtime/worker.mjs", "services/echo/handler.mjs",
  ]);
  run("ci");
  assert.deepEqual(readFileSync(zip), first);
  assert.deepEqual(readdirSync(tmp).filter((name) => name.startsWith("devdesk-build.")), []);
});

test("配套 SDK 校验失败时停止构建，模板升级可同时恢复归档和校验文件", (t) => {
  const { dir, tmp, env, script } = scaffold(t);
  const archive = ".devdesk/ci/sdk.tar.gz";
  const file = path.join(dir, archive);
  appendFileSync(file, "broken");
  const failed = spawnSync(script, { cwd: tmp, env, encoding: "utf8" });
  assert.notEqual(failed.status, 0);
  assert.match(failed.stderr, /SHA-256/);
  assert.ok(!existsSync(path.join(dir, "dist")));
  assert.deepEqual(readdirSync(tmp), ["example"]);
  rmSync(file + ".sha256");
  upgradeTemplate(dir);
  for (const name of [archive, archive + ".sha256"])
    assert.deepEqual(readFileSync(path.join(dir, name)), readFileSync(path.join(TEMPLATE_DIR, name)));
});
