// 包结构 v3：每个服务一个目录，共享代码在 shared/，构建时把服务和它声明的共享库链接成
// 一个文件。输出的 ZIP 清单与 v2 形状相同，Host 不需要知道源码是哪种结构。
//
//   services/<目录>/service.json       服务契约（domain-service.schema.json），可选
//   services/<目录>/module.json        没有服务契约的处理器目录（扩展钩子）声明 uses，可选
//   services/<目录>/src/handler.mjs    处理器入口，构建为 services/<目录>/handler.mjs
//   services/<目录>/{tests,fixtures}/  测试和样例，不进 ZIP
//   shared/<库>/lib.json               { name, version, exports, uses? }
//   shared/<库>/src/index.mjs          库的公开入口
//   .devdesk/template.json             生成本仓库的模板及托管文件哈希
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { Failure, readJson } from "./sdk.mjs";
import { bundleEntry, parseModule, satisfies } from "./bundle.mjs";

export const LAYOUT_VERSION = 3;
// 只属于源码、不进 ZIP 的顶层条目（v3）。
export const SOURCE_ONLY = [
  "shared",
  "tests",
  "package.json",
  "package-lock.json",
  "AGENTS.md",
  "AGENTS.local.md",
  "build.local.sh",
  "CHANGELOG.md",
];
// 服务目录里只属于源码的条目。
export const SERVICE_SOURCE_ONLY = ["src", "tests", "fixtures", "service.json", "module.json", "CHANGELOG.md"];
// 只存在于源码契约、构建时不写入清单的服务字段。uses 只在构建时用；owns、limits 由
// 后续 Host 阶段（S4）启用，在那之前写进清单会改变契约摘要而 Host 并不执行它们。
export const SOURCE_ONLY_SERVICE_FIELDS = ["uses", "owns", "limits"];
export const RUNTIME_STUB =
  "// v3 包的处理器都在 services/<目录>/handler.mjs；Host 仍要求 runtime.entry 存在，此文件只占位。\nexport const handlers = {};\n";

const byName = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

export function serviceDirectories(directory) {
  const root = path.join(directory, "services");
  if (!existsSync(root)) return [];
  return readdirSync(root, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && !entry.name.startsWith("."))
    .map((entry) => entry.name)
    .sort(byName);
}

// 是否按 v3 组织：有任一服务目录的 src/handler.mjs 或 service.json，或有 shared/、模板记录。
export function isV3(directory) {
  return (
    existsSync(path.join(directory, "shared")) ||
    existsSync(path.join(directory, ".devdesk", "template.json")) ||
    serviceDirectories(directory).some(
      (name) =>
        existsSync(path.join(directory, "services", name, "src", "handler.mjs")) ||
        existsSync(path.join(directory, "services", name, "service.json")),
    )
  );
}

function checkUses(uses, where) {
  if (uses === undefined) return {};
  const shared = uses?.shared ?? {};
  if (typeof shared !== "object" || Array.isArray(shared))
    throw new Failure(`${where} 的 uses.shared 必须是 { 库名: 版本约束 }`);
  for (const [name, range] of Object.entries(shared))
    if (!/^[a-z0-9][a-z0-9-]{0,63}$/.test(name) || typeof range !== "string" ||
        !(range === "*" || /^[\^~]?\d+\.\d+\.\d+$/.test(range)))
      throw new Failure(`${where} 的 uses.shared.${name} 需要库名和 semver 约束（如 ^1.0.0）`);
  return shared;
}

// shared/<库>/lib.json 与 src/index.mjs。
export function readSharedLibs(directory) {
  const root = path.join(directory, "shared");
  const libs = new Map();
  if (!existsSync(root)) return libs;
  for (const entry of readdirSync(root, { withFileTypes: true }).sort((a, b) => byName(a.name, b.name))) {
    if (!entry.isDirectory() || entry.name.startsWith(".")) continue;
    const where = `shared/${entry.name}`;
    const file = path.join(root, entry.name, "lib.json");
    if (!existsSync(file)) throw new Failure(`${where} 缺少 lib.json`);
    const lib = readJson(file);
    if (lib.name !== entry.name) throw new Failure(`${where}/lib.json 的 name 必须等于目录名 ${entry.name}`);
    if (!/^\d+\.\d+\.\d+$/.test(lib.version ?? ""))
      throw new Failure(`${where}/lib.json 的 version 必须是 semver（如 1.0.0）`);
    if (!Array.isArray(lib.exports) || !lib.exports.every((name) => typeof name === "string"))
      throw new Failure(`${where}/lib.json 的 exports 必须列出公开的名称`);
    const index = path.join(root, entry.name, "src", "index.mjs");
    if (!existsSync(index)) throw new Failure(`${where} 缺少 src/index.mjs`);
    const declared = [...lib.exports].sort(byName);
    const actual = [...parseModule(readFileSync(index, "utf8"), `${where}/src/index.mjs`).exports.keys()].sort(byName);
    if (JSON.stringify(declared) !== JSON.stringify(actual))
      throw new Failure(`${where}/lib.json 的 exports ${JSON.stringify(declared)} 与 src/index.mjs 实际导出 ${JSON.stringify(actual)} 不一致`);
    libs.set(entry.name, {
      name: entry.name,
      version: lib.version,
      exports: declared,
      uses: checkUses(lib.uses, `${where}/lib.json`),
      directory: where,
      entry: index,
    });
  }
  for (const lib of libs.values())
    for (const [name, range] of Object.entries(lib.uses)) {
      const used = libs.get(name);
      if (!used) throw new Failure(`shared/${lib.name} 使用了不存在的共享库 ${name}`);
      if (!satisfies(used.version, range))
        throw new Failure(`shared/${lib.name} 要求 ${name}@${range}，包里是 ${used.version}`);
    }
  return libs;
}

// 每个服务目录：契约（如有）、uses 和入口。
export function readServiceDirectories(directory, declared, libs) {
  const dirs = [];
  for (const name of serviceDirectories(directory)) {
    const base = path.join(directory, "services", name);
    const where = `services/${name}`;
    const source = path.join(base, "src", "handler.mjs");
    const contractFile = path.join(base, "service.json");
    const moduleFile = path.join(base, "module.json");
    const contract = existsSync(contractFile) ? readJson(contractFile) : undefined;
    if (contract && existsSync(moduleFile))
      throw new Failure(`${where} 不能同时有 service.json 和 module.json`);
    const meta = contract ?? (existsSync(moduleFile) ? readJson(moduleFile) : {});
    if (contract) {
      if (contract.id !== `${declared.id}.${name}`)
        throw new Failure(`${where}/service.json 的 id 必须是 ${declared.id}.${name}（目录名是服务短名）`);
    }
    const hasSource = existsSync(source);
    const built = path.join(base, "handler.mjs");
    if (hasSource && existsSync(built))
      throw new Failure(`${where} 同时有 src/handler.mjs 和 handler.mjs；v3 的 handler.mjs 由构建生成，请删除它`);
    const shared = checkUses(meta.uses, contract ? `${where}/service.json` : `${where}/module.json`);
    for (const [lib, range] of Object.entries(shared)) {
      const found = libs.get(lib);
      if (!found) throw new Failure(`${where} 声明了不存在的共享库 ${lib}`);
      if (!satisfies(found.version, range))
        throw new Failure(`${where} 要求共享库 ${lib}@${range}，包里是 ${found.version}`);
    }
    if (!hasSource && (contract?.handler || Object.keys(shared).length))
      if (!existsSync(built)) throw new Failure(`${where} 缺少 src/handler.mjs`);
    dirs.push({
      name,
      where,
      contract,
      shared,
      source: hasSource ? source : undefined,
      entry: `${where}/handler.mjs`,
    });
  }
  return dirs;
}

// 把 service.json 合并进清单的 services[]（内联写法照旧可用，但一个服务不能两处都写），
// 并核对处理器入口与目录一致。返回合并后的声明和每个目录的信息。
export function mergeServices(directory, declared) {
  const libs = readSharedLibs(directory);
  const dirs = readServiceDirectories(directory, declared, libs);
  const inline = declared.services ?? [];
  const fromFiles = dirs.filter((dir) => dir.contract).map((dir) => dir.contract);
  for (const service of fromFiles)
    if (inline.some((item) => item.id === service.id))
      throw new Failure(`服务 ${service.id} 同时内联在 domain.json 和 services/${service.id.slice(declared.id.length + 1)}/service.json；只能写一处`);
  const handlers = declared.runtime?.handlers ?? {};
  for (const dir of dirs) {
    const own = Object.entries(handlers).filter(([, body]) => body?.entry === dir.entry).map(([key]) => key);
    if (dir.source && !own.length)
      throw new Failure(`${dir.where}/src/handler.mjs 没有处理器：在 domain.json 的 runtime.handlers.<处理器>.entry 写 "${dir.entry}"`);
    const handler = dir.contract?.handler;
    if (handler && handlers[handler]?.entry !== dir.entry)
      throw new Failure(`${dir.where}/service.json 的处理器 ${handler} 必须在 runtime.handlers 里以 "entry": "${dir.entry}" 登记`);
  }
  const services = [...inline, ...fromFiles].map((service) =>
    Object.fromEntries(Object.entries(service).filter(([key]) => !SOURCE_ONLY_SERVICE_FIELDS.includes(key))),
  );
  const merged = { ...declared };
  if (services.length) merged.services = services;
  return { declared: merged, dirs, libs, sourceContracts: [...inline, ...fromFiles] };
}

// 构建每个有源码的服务目录。返回 { 包内路径 → 字节 } 和链接报告。
export function bundleServices(directory, dirs, libs) {
  const files = new Map();
  const report = [];
  for (const dir of dirs) {
    if (!dir.source) continue;
    const built = bundleEntry({
      root: directory,
      entry: dir.source,
      own: `${dir.where}/src`,
      label: `服务目录 ${dir.where}`,
      shared: new Set(Object.keys(dir.shared)),
      libs,
    });
    files.set(dir.entry, built.code);
    report.push({ directory: dir.where, entry: dir.entry, modules: built.modules, shared: built.shared });
  }
  return { files, report };
}

// v3 时 ZIP 里不该出现的源码路径（相对包根）。
export function isSourceOnly(name, dirs) {
  const [top, second, third] = name.split("/");
  if (SOURCE_ONLY.includes(top) && (name === top || name.startsWith(`${top}/`))) return true;
  if (top === "services" && dirs.some((dir) => dir.name === second))
    return SERVICE_SOURCE_ONLY.includes(third);
  return false;
}

export const templateRecord = (directory) => {
  const file = path.join(directory, ".devdesk", "template.json");
  return existsSync(file) ? readJson(file) : undefined;
};

