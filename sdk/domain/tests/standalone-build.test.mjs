import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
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

// A python3 that lacks one library. The environment it creates has everything, and records what was installed.
function pythonWithout(library, { tmp, env }) {
  const real = execFileSync("python3", ["-c", "import sys; print(sys.executable)"], { env, encoding: "utf8" }).trim();
  const bin = path.join(tmp, "bin"), installed = path.join(tmp, "installed");
  mkdirSync(bin);
  writeFileSync(path.join(bin, "python3"), `#!/bin/sh
case "$*" in
  *"import ${library}"*) exit 1 ;;
  *"-m venv "*) for last; do :; done; mkdir -p "$last/bin"
    printf '#!/bin/sh\\ncase "$*" in *"-m pip "*) echo "$*" >> "${installed}"; exit 0 ;; esac\\nexec "${real}" "$@"\\n' > "$last/bin/python3"
    chmod +x "$last/bin/python3" ;;
  *) exec "${real}" "$@" ;;
esac
`, { mode: 0o755 });
  return {
    env: { ...env, PATH: [bin, env.PATH].join(path.delimiter) },
    locks: () => existsSync(installed) ? [...readFileSync(installed, "utf8").matchAll(/\/sdk\/[^/]+\/(\S+)/g)].map((found) => found[1]) : [],
  };
}

test("系统 Python 缺少依赖时，包内测试的 python3 就是脚本准备的解释器", (t) => {
  const { dir, tmp, env, script } = scaffold(t);
  const python = pythonWithout("jsonschema", { tmp, env });
  writeFileSync(path.join(dir, "services/echo/tests/python.test.mjs"), `import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import test from "node:test";
test("python3", () => {
  assert.equal(execFileSync("sh", ["-c", "command -v python3"], { encoding: "utf8" }).trim(), process.env.DEVDESK_PYTHON);
  execFileSync("python3", ["-c", "import jsonschema"]);
});
`);
  const run = spawnSync(script, ["test"], { cwd: tmp, env: python.env, encoding: "utf8" });
  assert.equal(run.status, 0, run.stdout + run.stderr);
  assert.match(run.stdout, /python3/);
  assert.deepEqual(python.locks(), ["schema-requirements.txt"]);
});

test("包内测试用到 materialDesk 时，脚本一并准备写读文件的依赖；没有用到就不装", (t) => {
  const { dir, tmp, env, script } = scaffold(t);
  const python = pythonWithout("openpyxl", { tmp, env });
  const test = () => spawnSync(script, ["test"], { cwd: tmp, env: python.env, encoding: "utf8" });
  let run = test();
  assert.equal(run.status, 0, run.stdout + run.stderr);
  assert.deepEqual(python.locks(), []);
  writeFileSync(path.join(dir, "services/echo/tests/file.test.mjs"), `import test from "node:test";
const { materialDesk } = await import(process.env.DEVDESK_SDK + "/testing.mjs");
test("workbook", () => { materialDesk(); });
`);
  run = test();
  assert.equal(run.status, 0, run.stdout + run.stderr);
  assert.deepEqual(python.locks(), ["schema-requirements.txt", "lib/materials/requirements.txt"]);
});
