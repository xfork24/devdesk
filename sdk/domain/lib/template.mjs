// 领域包基础模板（sdk/domain/templates/package-v3/）。模板只放必须存在于仓库里的东西；
// 构建、边界检查、R10 和测试夹具的逻辑都在 SDK。托管文件整份覆盖，不做合并。
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import {
  chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Failure, readJson } from "./sdk.mjs";
import { rulesBlock } from "./rules.mjs";

export const TEMPLATE_ID = "devdesk-package";
export const TEMPLATE_VERSION = "1.0.0";
export const TEMPLATE_DIR = fileURLToPath(new URL("../templates/package-v3/", import.meta.url));
// 托管文件：内容只由模板决定，与包 id 无关，所以哈希固定，Host 建仓时也能原样写入。
export const MANAGED = [
  ".github/workflows/devdesk.yml",
  "AGENTS.md",
  "build.sh",
  "package.json",
  "tests/package.test.mjs",
];
export const EXTENSION_POINTS = { "build.sh": "build.local.sh", "AGENTS.md": "AGENTS.local.md" };
// 模板目录里的文件名 → 仓库里的文件名（npm 打包会丢掉 .gitignore）。
const RENAMED = { _gitignore: ".gitignore" };
const RECORD = ".devdesk/template.json";

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const posix = (file) => file.split(path.sep).join("/");
const byName = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

// 生成的 AGENTS.md：说明 + 由 SDK 规则生成的区块。
export function agentsText() {
  return [
    "# AGENTS.md",
    "",
    "托管文件：由 `devdesk-domain template upgrade` 整份覆盖，不要手改。本仓库自己的补充说明写在 `AGENTS.local.md`。",
    "",
    "下面的编写规则由 SDK 生成，与 `devdesk-domain rules` 的输出相同；SDK 升级后运行 `devdesk-domain template upgrade` 刷新。",
    "",
    rulesBlock(),
  ].join("\n");
}

// 模板的全部文件：{ 仓库路径 → { bytes, managed, mode } }。domain.json 里的 {{id}} 换成包 id。
export function templateFiles(id = "{{id}}") {
  const files = new Map();
  const walk = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true }).sort((a, b) => byName(a.name, b.name))) {
      const file = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(file);
      else {
        const relative = posix(path.relative(TEMPLATE_DIR, file));
        const name = RENAMED[relative] ?? relative;
        if (name === RECORD) continue;
        let bytes = readFileSync(file);
        if (name === "domain.json") bytes = Buffer.from(bytes.toString("utf8").replaceAll("{{id}}", id));
        files.set(name, { bytes, managed: MANAGED.includes(name), mode: statSync(file).mode & 0o111 ? 0o755 : 0o644 });
      }
    }
  };
  walk(TEMPLATE_DIR);
  files.set("AGENTS.md", { bytes: Buffer.from(agentsText()), managed: true, mode: 0o644 });
  for (const name of MANAGED) if (!files.has(name)) throw new Failure(`SDK 模板缺少托管文件 ${name}`);
  return files;
}

// .devdesk/template.json：模板身份、SDK 版本和每个托管文件的哈希。
export function templateRecord(files = templateFiles()) {
  const sdk = readJson(fileURLToPath(new URL("../package.json", import.meta.url))).version;
  return {
    id: TEMPLATE_ID,
    version: TEMPLATE_VERSION,
    sdk,
    managed: Object.fromEntries(
      [...files].filter(([, file]) => file.managed).sort(([a], [b]) => byName(a, b)).map(([name, file]) => [name, sha256(file.bytes)]),
    ),
  };
}

const write = (directory, name, bytes, mode = 0o644) => {
  const file = path.join(directory, name);
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, bytes);
  chmodSync(file, mode);
};

// 忽略规则按行比较，`dist/` 与 `/dist/` 算同一条。
const ignoreKey = (line) => line.trim().replace(/^\//, "").replace(/\/$/, "");

// 已有 .gitignore 时只追加模板里缺的规则，不改用户原有的行。
function mergeIgnore(directory, bytes) {
  const file = path.join(directory, ".gitignore");
  const stat = statSync(file, { throwIfNoEntry: false });
  if (!stat) return write(directory, ".gitignore", bytes);
  if (!stat.isFile()) throw new Failure(".gitignore 必须是普通文件");
  const old = readFileSync(file, "utf8");
  const present = new Set(old.split(/\r?\n/).map(ignoreKey).filter(Boolean));
  const missing = bytes.toString("utf8").split("\n").filter((line) => line.trim() && !present.has(ignoreKey(line)));
  if (!missing.length) return;
  const separator = old && !old.endsWith("\n") ? "\n" : "";
  writeFileSync(file, `${old}${separator}${missing.join("\n")}\n`);
}

// init：从模板生成一个新包。目录可以已存在（例如刚克隆的空仓库），但不能已经是领域包。
// 已存在的文件一律保留：托管文件被保留时 check 会报出来，由用户决定是否 template upgrade。
export function initPackage(directory, id) {
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,139}$/.test(id)) throw new Failure("init 需要一个包 ID（字母数字与 . _ -）");
  if (existsSync(path.join(directory, "domain.json"))) throw new Failure(`${directory} 已经是一个领域包`);
  const files = templateFiles(id);
  const written = [];
  const kept = [];
  for (const [name, file] of files) {
    if (name === ".gitignore") {
      mergeIgnore(directory, file.bytes);
      written.push(name);
    } else if (existsSync(path.join(directory, name))) {
      kept.push(name);
    } else {
      write(directory, name, file.bytes, file.mode);
      written.push(name);
    }
  }
  write(directory, RECORD, `${JSON.stringify(templateRecord(files), null, 2)}\n`);
  return { written: [...written, RECORD], kept };
}

// 生成器用：给已有 domain.json 的目录补上模板文件（托管文件覆盖，骨架文件已存在则跳过）。
export function writeTemplateFiles(directory) {
  const files = templateFiles();
  for (const [name, file] of files) {
    if (name === ".gitignore") mergeIgnore(directory, file.bytes);
    if (name === "domain.json" || (!file.managed && existsSync(path.join(directory, name)))) continue;
    write(directory, name, file.bytes, file.mode);
  }
  write(directory, RECORD, `${JSON.stringify(templateRecord(files), null, 2)}\n`);
}

// check 用：被本地改过或缺失的托管文件。没有模板记录的包（v2、内置包）不检查。
export function managedProblems(directory) {
  const file = path.join(directory, RECORD);
  if (!existsSync(file)) return [];
  const record = readJson(file);
  const problems = [];
  for (const [name, hash] of Object.entries(record.managed ?? {})) {
    const target = path.join(directory, name);
    const hint = EXTENSION_POINTS[name] ? `；本地定制写在 ${EXTENSION_POINTS[name]}` : "";
    if (!existsSync(target)) problems.push(`托管文件 ${name} 缺失；运行 devdesk-domain template upgrade 恢复`);
    else if (sha256(readFileSync(target)) !== hash)
      problems.push(`托管文件 ${name} 被本地修改${hint}，或运行 devdesk-domain template upgrade 恢复`);
  }
  return problems;
}

function diff(name, before, after) {
  if (before && Buffer.compare(before, after) === 0) return "";
  if (name === ".devdesk/ci/sdk.tar.gz") return `${name} 更新为 ${sha256(after)}\n`;
  const temporary = mkdtempSync(path.join(os.tmpdir(), "devdesk-template-"));
  try {
    const a = path.join(temporary, "a");
    const b = path.join(temporary, "b");
    writeFileSync(a, before ?? "");
    writeFileSync(b, after);
    const run = spawnSync("diff", ["-u", "--label", `a/${name}`, "--label", `b/${name}`, a, b], { encoding: "utf8" });
    return run.stdout || `${name} 已更新\n`;
  } finally {
    rmSync(temporary, { recursive: true, force: true });
  }
}

// template upgrade：整份覆盖托管文件，返回差异文本。服务、共享库和其他文件不动。
export function upgradeTemplate(directory) {
  if (!existsSync(path.join(directory, "domain.json"))) throw new Failure(`${directory} 不是领域包`);
  const files = templateFiles();
  const changes = [];
  for (const [name, file] of files) {
    // The archive has its own checksum outside the managed record so that
    // the SDK can carry the same template without nesting a copy of itself.
    if (!file.managed && ![".devdesk/ci/sdk.tar.gz", ".devdesk/ci/sdk.tar.gz.sha256"].includes(name)) continue;
    const target = path.join(directory, name);
    const before = existsSync(target) ? readFileSync(target) : null;
    const text = diff(name, before, file.bytes);
    if (text) changes.push(text);
    write(directory, name, file.bytes, file.mode);
  }
  const record = templateRecord(files);
  write(directory, RECORD, `${JSON.stringify(record, null, 2)}\n`);
  const declaration = path.join(directory, "domain.json");
  const declared = readJson(declaration);
  if (declared.template?.version !== record.version || declared.template?.id !== record.id) {
    declared.template = { id: record.id, version: record.version };
    writeFileSync(declaration, `${JSON.stringify(declared, null, 2)}\n`);
    changes.push(`domain.json 的 template 改为 ${record.id}@${record.version}\n`);
  }
  return { record, diff: changes.join("") };
}

// 维护者用：重写 SDK 自带的 .devdesk/template.json（Host 建仓时原样写入它）。
export function refreshSdkRecord() {
  const file = path.join(TEMPLATE_DIR, RECORD);
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, `${JSON.stringify(templateRecord(), null, 2)}\n`);
  writeFileSync(path.join(TEMPLATE_DIR, "AGENTS.md"), agentsText());
  return file;
}

const short = (id, pkg) => (id.startsWith(`${pkg}.`) ? id.slice(pkg.length + 1) : id);
const checkShort = (name, what) => {
  if (!/^[a-z0-9][a-z0-9-]{0,63}$/.test(name)) throw new Failure(`${what}名只能用小写字母、数字和 -：${name}`);
};

// add-service：服务目录骨架，并在 domain.json 登记处理器和业务。
export function addService(directory, name, { business, title, shared = [] } = {}) {
  const declaration = path.join(directory, "domain.json");
  const declared = readJson(declaration);
  const dir = short(name, declared.id);
  checkShort(dir, "服务");
  const base = path.join(directory, "services", dir);
  if (existsSync(base)) throw new Failure(`services/${dir}/ 已存在`);
  const id = `${declared.id}.${dir}`;
  const handler = `${id}.process`;
  const uses = Object.fromEntries(shared.map((lib) => {
    const file = path.join(directory, "shared", lib, "lib.json");
    if (!existsSync(file)) throw new Failure(`共享库 ${lib} 不存在；先运行 devdesk-domain add-shared ${lib}`);
    return [lib, `^${readJson(file).version}`];
  }));
  const contract = {
    id,
    version: 1,
    title: title ?? dir,
    handler,
    modes: ["none"],
    input_schema: { type: "object", required: ["text"], additionalProperties: false, properties: { text: { type: "string", minLength: 1 } } },
    output_schema: { type: "object", required: ["text"], additionalProperties: false, properties: { text: { type: "string" } } },
    ...(shared.length ? { uses: { shared: uses } } : {}),
  };
  write(directory, `services/${dir}/service.json`, `${JSON.stringify(contract, null, 2)}\n`);
  write(directory, `services/${dir}/src/handler.mjs`, [
    `// ${id}：Host 每步传入 { request_id, mode, input, files, state, receipt }，返回 { state, effect }。`,
    "// 只 import 本目录 src/ 下的模块和 service.json 里 uses.shared 声明的 #shared/<库>。",
    "const refuse = (code, message) => Object.assign(new Error(message), { code });",
    "",
    "function process({ input }) {",
    '  if (typeof input?.text !== "string" || !input.text.trim()) throw refuse("missing_text", "text 不能为空");',
    '  return { state: null, effect: { kind: "complete", files: [], result: { text: input.text.trim() } } };',
    "}",
    "",
    `export const handlers = { ${JSON.stringify(handler)}: process };`,
    "",
  ].join("\n"));
  write(directory, `services/${dir}/fixtures/ok.json`, `${JSON.stringify({
    name: "正例", input: { text: " 你好 " }, expect: { kind: "complete", result: { text: "你好" } },
  }, null, 2)}\n`);
  write(directory, `services/${dir}/fixtures/empty.json`, `${JSON.stringify({
    name: "反例：空文本", input: { text: " " }, expect: { kind: "error", code: "missing_text" },
  }, null, 2)}\n`);
  write(directory, `services/${dir}/tests/handler.test.mjs`, [
    'import assert from "node:assert/strict";',
    'import test from "node:test";',
    'import { handlers } from "../src/handler.mjs";',
    "",
    `test("${dir} 去掉首尾空白", () => {`,
    `  const { effect } = handlers[${JSON.stringify(handler)}]({ mode: "none", input: { text: " a " } });`,
    '  assert.deepEqual(effect.result, { text: "a" });',
    "});",
    "",
  ].join("\n"));
  write(directory, `services/${dir}/CHANGELOG.md`, `# ${id}\n\n## v1\n\n- 新建服务。\n`);
  declared.runtime ??= { entry: "runtime/worker.mjs", handlers: {} };
  declared.runtime.handlers[handler] = { entry: `services/${dir}/handler.mjs` };
  const businesses = (declared.businesses ??= []);
  let target = business ? businesses.find((item) => item.id === business) : businesses.length === 1 ? businesses[0] : undefined;
  if (!target) {
    target = { id: business ?? dir.replaceAll("-", "_"), title: title ?? dir, services: [] };
    businesses.push(target);
  }
  target.services = [...(target.services ?? []), { id, version: 1 }];
  writeFileSync(declaration, `${JSON.stringify(declared, null, 2)}\n`);
  return { id, directory: `services/${dir}`, business: target.id };
}

// add-shared：共享库骨架。
export function addShared(directory, name) {
  checkShort(name, "共享库");
  if (!existsSync(path.join(directory, "domain.json"))) throw new Failure(`${directory} 不是领域包`);
  if (existsSync(path.join(directory, "shared", name))) throw new Failure(`shared/${name}/ 已存在`);
  write(directory, `shared/${name}/lib.json`, `${JSON.stringify({ name, version: "1.0.0", exports: ["normalize"] }, null, 2)}\n`);
  write(directory, `shared/${name}/src/index.mjs`, [
    `// 共享库 ${name} 的公开入口。只放稳定的通用逻辑；改动会改变所有使用它的服务的代码摘要。`,
    "export function normalize(text) {",
    "  return String(text).trim();",
    "}",
    "",
  ].join("\n"));
  write(directory, `shared/${name}/tests/index.test.mjs`, [
    'import assert from "node:assert/strict";',
    'import test from "node:test";',
    'import { normalize } from "../src/index.mjs";',
    "",
    `test("${name} normalize", () => assert.equal(normalize(" a "), "a"));`,
    "",
  ].join("\n"));
  return { directory: `shared/${name}` };
}
