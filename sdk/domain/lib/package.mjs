// A domain package is a directory. domain.json says what it is, catalog/ holds its
// configuration sources, and the other files it carries are taken as they are.
import { existsSync, readdirSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";
import { Failure, readJson } from "./sdk.mjs";
import { usageIndex } from "./usage-index.mjs";
import { assembleWorkbench } from "./workbench.mjs";
import { lowerPhases } from "./phase-workflow.mjs";
import { RUNTIME_STUB, bundleServices, isSourceOnly, isV3, mergeServices } from "./layout.mjs";

// Where a source keeps its references to other sources.
export const REFERENCE_FIELDS = [
  "capability_ref",
  "rsi_agent_ref",
  "role_ref",
  "role_refs",
  "model_ref",
  "harness_ref",
  "sandbox_ref",
  "model_catalog_ref",
  "spec_refs",
  "skills",
  "tools",
  "model_providers",
  "root_workflow_refs",
];

const json = (value) => Buffer.from(`${JSON.stringify(value, null, 2)}\n`);
const byName = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const posix = (file) => file.split(path.sep).join("/");

function addTree(files, root, prefix, base, skip, { depth, sources, exclude }) {
  if (!existsSync(root)) throw new Failure(`目录不存在：${root}`);
  for (const entry of readdirSync(root, { withFileTypes: true })) {
    // An asset's source directory is carried only through that asset; `exclude` names
    // top level directories of the package, such as build inputs.
    if (entry.name.startsWith(".") || skip.has(entry.name)) continue;
    if (depth === 0 && exclude.has(entry.name)) continue;
    // A service's own tests (services/<id>/tests/) are run by `test`, never packed.
    if (depth === 2 && entry.name === "tests" && entry.isDirectory() &&
        path.basename(path.dirname(root)) === "services" && path.dirname(path.dirname(root)) === base)
      continue;
    if (sources.has(path.resolve(root, entry.name))) continue;
    const file = path.join(root, entry.name);
    if (entry.isDirectory())
      addTree(files, file, prefix, base, skip, {
        depth: depth + 1,
        sources,
        exclude,
      });
    else if (entry.isFile())
      files.set(path.posix.join(prefix, posix(path.relative(base, file))), file);
  }
}

// The package's files on disk, by their path inside the package. catalog/ is consumed and
// re-emitted under configurations/, schemas/ is read through $file, and an asset's source
// directory is carried only through that asset. `exclude` names more, such as build inputs.
export function collectFiles(directory, assets = [], exclude = []) {
  const files = new Map();
  const skip = new Set(["node_modules", "__pycache__", "catalog", "schemas"]);
  const context = {
    depth: 0,
    sources: new Set(assets.map((asset) => path.resolve(directory, asset.directory))),
    exclude: new Set(exclude),
  };
  // A source checkout can contain previous builds. Keep explicitly mapped
  // assets from dist/ available, but never recurse into the ZIP output tree.
  for (const name of ["build.sh", "BUILD.md", "dist"]) context.exclude.add(name);
  addTree(files, directory, "", directory, skip, context);
  for (const asset of assets) {
    const source = path.resolve(directory, asset.directory);
    addTree(files, source, asset.prefix, source, skip, { ...context, depth: 1 });
  }
  files.delete("domain.json");
  files.delete("README.md");
  return files;
}

// The configuration sources as the kernel reads them: one file per source revision with
// the bodies inlined, preserving catalog/ subdirectories under configurations/, plus a
// bundle manifest, the defaults and the usage index.
export function readCatalog(directory, types) {
  const root = path.join(directory, "catalog");
  const manifest = readJson(path.join(root, "manifest.json"));
  const files = new Map();
  const sources = [];
  const owned = new Set(["manifest.json", manifest.defaults]);
  const byType = Object.fromEntries(types.map((type) => [type, []]));
  const identities = new Set();
  for (const [type, listed] of Object.entries(manifest.types)) {
    if (!types.includes(type))
      throw new Failure(`catalog/manifest.json 列出了未知的源类型 ${type}`);
    for (const relative of listed) {
      const normalized = posix(relative);
      const subdir = path.posix.dirname(normalized);
      if (
        path.posix.isAbsolute(normalized) ||
        normalized.split("/").includes("..")
      )
        throw new Failure(`catalog/${relative} 路径不能越界`);
      const file = path.join(root, relative);
      owned.add(relative);
      let source = readJson(file);
      // A long body lives next to its source and is inlined from a `*_file` field. A body
      // that is itself JSON is inlined as the parsed value, so a schema keeps its shape.
      for (const [field, value] of Object.entries(source.data)) {
        if (!field.endsWith("_file")) continue;
        const body = path.resolve(path.dirname(file), value);
        owned.add(posix(path.relative(root, body)));
        delete source.data[field];
        const text = readFileSync(body, "utf8");
        source.data[field.slice(0, -"_file".length)] = text.trimStart().startsWith("{")
          ? JSON.parse(text)
          : text;
      }
      if (source.type !== type)
        throw new Failure(`catalog/${relative} 的类型是 ${source.type}，清单把它列在 ${type} 下`);
      const revision = `${source.identity}:${source.revision}`;
      if (!identities.add(revision))
        throw new Failure(`catalog 里有两份 ${revision}`);
      source = lowerPhases(source);
      sources.push(source);
      const packaged =
        subdir === "."
          ? `${source.identity}-v${source.revision}.json`
          : `${subdir}/${source.identity}-v${source.revision}.json`;
      byType[type].push(packaged);
      files.set(`configurations/${packaged}`, json(source));
    }
  }
  validateAgentRsi(sources);
  if (manifest.usage_index) owned.add(manifest.usage_index);
  const present = new Map();
  addTree(present, root, "", root, new Set(), { depth: 0, sources: new Set(), exclude: new Set() });
  for (const name of present.keys())
    if (!owned.has(name)) throw new Failure(`catalog/${name} 没有被 manifest.json 收录`);
  files.set(
    "configurations/manifest.json",
    json({
      schema_version: 1,
      bundle_version: manifest.bundle_version,
      types: byType,
      defaults: "defaults.json",
      usage_index: "usage.json",
    }),
  );
  files.set("configurations/defaults.json", json(readJson(path.join(root, manifest.defaults))));
  const usage = { schema_version: 1, references: usageIndex(sources) };
  files.set("configurations/usage.json", json(usage));
  return {
    sources,
    files,
    usage,
    declaredUsage: manifest.usage_index
      ? readJson(path.join(root, manifest.usage_index))
      : null,
  };
}

// Validate the same state references as the Host while the author can
// still fix the package. Neither a filename nor a short local type is an ID.
export function checkStateBindings(manifest, files) {
  const bindings = [];
  for (const service of manifest.services ?? []) {
    for (const [name, op] of Object.entries(service.operations ?? {})) {
      if (!["state_get", "state_put"].includes(op.effect)) continue;
      const [kind, target] = op.effect === "state_get"
        ? ["query", "query.domain.entity"] : ["command", "domain.entity.put"];
      const ref = op.fixed?.type_ref;
      const field = service.id + ".operations." + name;
      if (op.kind !== kind || op.target !== target)
        throw new Failure(field + " 的 " + op.effect + " 必须使用 " + kind + "/" + target);
      bindings.push({ field, ref });
    }
  }
  const file = manifest.entity_types;
  // Leave shape, path and syntax diagnostics to the CLI's packaged-file check.
  if (!bindings.length && (typeof file !== "string" || !files.has(file))) return;
  if (typeof file !== "string" || !files.has(file))
    throw new Failure("跨请求状态缺少 domain.json.entity_types 声明的本包对象类型文件");
  let types;
  try {
    types = JSON.parse(files.get(file).toString());
  } catch (error) {
    throw new Failure(file + " 不是有效 JSON：" + error.message);
  }
  const prefix = manifest.id + ".";
  const problems = [];
  if (!types || typeof types !== "object" || Array.isArray(types))
    throw new Failure(file + " 应声明实体类型映射");
  for (const [key, type] of Object.entries(types)) {
    if (!key.startsWith(prefix)) problems.push(file + " 的键 " + key + " 必须带本包前缀 " + prefix);
    if (typeof type?.name === "string" && !type.name.trim()) problems.push(file + " 的 " + key + ".name 不能为空白");
    for (const [name, relation] of Object.entries(type?.relations ?? {})) {
      if (!Object.hasOwn(types, relation?.target) || (relation?.min_items ?? 0) > relation?.max_items)
        problems.push(file + " 的 " + key + ".relations." + name + " 引用未声明的实体或基数范围无效");
    }
  }
  for (const {field, ref} of bindings) {
    if (typeof ref !== "string" || !ref.startsWith(prefix) || !/^[A-Za-z0-9][A-Za-z0-9._-]{0,139}:[1-9][0-9]{0,9}$/.test(ref)
        || ref.indexOf(":") <= prefix.length || !Object.hasOwn(types, ref)) {
      const example = prefix + (/^[A-Za-z0-9_-]+$/.test(ref ?? "") ? ref : "batch") + ":1";
      problems.push(field + ".fixed.type_ref=" + JSON.stringify(ref) + " 必须使用 " + file +
        " 声明的完整本包类型（例如 " + example + "）。同步核对实体键、读写操作和契约测试。");
    }
  }
  if (problems.length) throw new Failure(problems.join("\n"));
}

// The manifest the Host installs, with what a package leaves to its build filled in: the
// format, the platform handlers its tools reach, and the digest of every file it carries.
// `assets` bring in what was built elsewhere under a fixed prefix; `strip` removes a top
// level block and the files under it, for a runtime-only package.
export function assemble(directory, sdk, { assets = [], strip = [] } = {}) {
  let declared = readJson(path.join(directory, "domain.json"));
  checkTemplateField(declared);
  const files = new Map(
    [...collectFiles(directory, [...(declared.assets ?? []), ...assets], declared.exclude)].map(
      ([name, file]) => [name, readFileSync(file)],
    ),
  );
  // 包结构 v3：服务契约来自 services/<目录>/service.json，处理器源码链接成单文件，
  // 源码目录不进 ZIP。清单形状与 v2 相同。
  let layout = { version: 2, bundles: [] };
  if (isV3(directory)) {
    const merged = mergeServices(directory, declared);
    declared = merged.declared;
    for (const name of [...files.keys()]) if (isSourceOnly(name, merged.dirs)) files.delete(name);
    const built = bundleServices(directory, merged.dirs, merged.libs);
    for (const [name, body] of built.files) files.set(name, body);
    const entry = declared.runtime?.entry;
    const handlers = Object.values(declared.runtime?.handlers ?? {});
    if (entry && !files.has(entry) && handlers.length && handlers.every((handler) => handler?.entry))
      files.set(entry, Buffer.from(RUNTIME_STUB));
    layout = {
      version: 3,
      bundles: built.report,
      shared: [...merged.libs.values()].map(({ name, version }) => ({ name, version })),
      contracts: merged.sourceContracts,
    };
  }
  let catalog = { sources: [], usage: null, declaredUsage: null };
  if (existsSync(path.join(directory, "catalog", "manifest.json"))) {
    const types = readJson(path.join(sdk.schemas, "template-manifest.schema.json"))
      .properties.types.required;
    catalog = readCatalog(directory, types);
    for (const name of [...files.keys()]) if (name.startsWith("catalog/")) files.delete(name);
    for (const [name, body] of catalog.files) files.set(name, body);
  }
  const requires = declared.requires ?? {};
  const { assets: declaredAssets, ...described } = declared;
  // A schema may live next to the declaration it belongs to: `{"$file": "..."}` reads the
  // file, relative to the package root, when the manifest is written.
  const dereference = (value) => {
    if (value && typeof value === "object" && !Array.isArray(value)) {
      if (typeof value.$file === "string") {
        const file = realpathSync(path.resolve(directory, value.$file));
        const relative = path.relative(realpathSync(directory), file);
        if (!relative || relative.split(path.sep)[0] === ".." || path.isAbsolute(relative))
          throw new Failure("Schema 引用必须在包内");
        return JSON.parse(readFileSync(file, "utf8"));
      }
      return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, dereference(item)]));
    }
    if (Array.isArray(value)) return value.map(dereference);
    return value;
  };
  for (const body of Object.values(described.runtime?.handlers ?? {}))
    for (const field of ["input_schema", "output_schema"])
      if (body[field]) body[field] = dereference(body[field]);
  const published = new Set();
  if (described.services) described.services = dereference(described.services);
  for (const service of described.services ?? []) {
    const key = JSON.stringify([service.id, service.version]);
    if (!service.id?.startsWith(declared.id + ".") || published.has(key))
      throw new Failure("领域服务必须在本包命名空间中，服务与版本不能重复");
    published.add(key);
    if (!service.delegation_entry !== !service.delegation_kind)
      throw new Failure("受托服务须同时声明 delegation_entry 和 delegation_kind（委托类型由入口协议解释）");
    if ((service.delegation_entry && service.internal !== true) ||
        (!service.handler && (service.internal === true || service.dependencies || service.catalog === true)))
      throw new Failure("受托服务必须限定内部访问，声明内部调用需要执行处理器");
    if (service.handler && !Object.hasOwn(described.runtime?.handlers ?? {}, service.handler))
      throw new Failure("领域服务处理器未注册");
    // One directory per service: the handler's own module must be in the package.
    const own = service.handler && described.runtime.handlers[service.handler].entry;
    if (own && !files.has(own))
      throw new Failure(`领域服务 ${service.id} 的处理器入口 ${own} 不在包内`);
    if ((service.min_files ?? 0) > (service.max_files ?? 0))
      throw new Failure("领域服务的最小文件数超过最大文件数");
    for (const op of Object.values(service.operations ?? {}))
      if (op.target?.startsWith("service.") || !requires.rpc?.includes(op.target))
        throw new Failure("领域服务操作必须使用清单声明的底层能力");
  }
  const ids = new Set();
  const assigned = new Set();
  for (const business of described.businesses ?? []) {
    if (ids.has(business.id)) throw new Failure("业务标识重复");
    ids.add(business.id);
    for (const ref of business.services ?? []) {
      const key = JSON.stringify([ref.id, ref.version]);
      if (assigned.has(key) || !published.has(key)) throw new Failure("业务引用了未声明或已归属其他业务的服务");
      assigned.add(key);
    }
    if (business.entry && !strip.includes("ui") &&
        (!files.has(business.entry) || !described.ui?.targets?.some(t => t.bindings.some(b => b.entry === business.entry))))
      throw new Failure("业务页面没有绑定到对应入口");
    if (strip.includes("ui")) delete business.entry;
  }
  if (described.upgrade && !ids.has(described.upgrade.business))
    throw new Failure("业务升级目标不在清单中");
  const manifest = {
    format: sdk.catalog.package_format,
    id: declared.id,
    version: declared.version,
    domain_protocol: sdk.catalog.domain_protocol,
    requires: {
      // The build derives the handlers from the package's tool references; the ones the
      // package names itself are kept, so a call the build cannot see is still negotiated.
      handlers: [...new Set([...(requires.handlers ?? []), ...adoptedHandlers(catalog.sources, sdk)])].sort(byName),
      extensions: [...(requires.extensions ?? [])].sort(byName),
      ...(requires.rpc ? { rpc: [...requires.rpc].sort(byName) } : {}),
    },
    ...Object.fromEntries(
      ["title", "businesses", "source", "upgrade", "services", "entity_types", "integration_templates", "extensions", "runtime", "ui"]
        .filter((key) => key in described && !strip.includes(key))
        .map((key) => [key, described[key]]),
    ),
  };
  if (!strip.includes("ui") && declared.workbench !== false) {
    const home = manifest.ui?.targets?.filter((t) => t.renderer === "web.react")
      .flatMap((t) => t.bindings ?? []).find((binding) => binding.home);
    if (declared.workbench !== undefined) {
      assembleWorkbench(declared.workbench, manifest, files, sdk);
    } else if (home && !manifest.businesses?.some((b) => b.entry === home.entry && b.services?.length)) {
      // Implicit workspace assembly is only for dedicated workflow pages.
      // Keep a legacy service binding intact. The shell supplies its directory.
      const source = files.get(manifest.ui.contributions);
      const items = source ? JSON.parse(source.toString()) : [];
      const original = items.find((item) => item.id === home.contribution);
      assembleWorkbench({ label: original?.title || manifest.id, pages: [] }, manifest, files, sdk);
    }
  }
  // Stripping happens before the digests: a runtime-only package does not carry the files
  // its presentation target would have pulled in.
  for (const block of strip)
    for (const name of [...files.keys()])
      if (name === `${block}` || name.startsWith(`${block}/`)) files.delete(name);
  checkStateBindings(manifest, files);
  manifest.files = Object.fromEntries(
    [...files].map(([name, body]) => [
      name,
      createHash("sha256").update(body).digest("hex"),
    ]),
  );
  files.set("manifest.json", json(manifest));
  return { manifest, files, sources: catalog.sources, usage: catalog.usage, declaredUsage: catalog.declaredUsage, layout };
}

// domain.json 的 template 字段（只在源码里，不进清单）：生成本仓库的模板。
function checkTemplateField(declared) {
  const template = declared.template;
  if (template === undefined) return;
  if (!template || typeof template !== "object" || Array.isArray(template) ||
      Object.keys(template).some((key) => !["id", "version"].includes(key)) ||
      !/^[a-z0-9][a-z0-9.-]{0,63}$/.test(template.id ?? "") ||
      !/^\d+\.\d+\.\d+$/.test(template.version ?? ""))
    throw new Failure("domain.json 的 template 只能是 { id, version }，version 为 semver");
}

// The platform handlers the package reaches through the tools it publishes or adopts.
// Kernel tools are known to the SDK; the package's own tools are in its catalog.
function adoptedHandlers(sources, sdk) {
  const tools = new Map(sdk.tools);
  for (const source of sources)
    if (source.type === "tool") tools.set(`${source.identity}:${source.revision}`, source.data);
  const references = new Set();
  const visit = (value) => {
    if (Array.isArray(value)) {
      value.forEach(visit);
    } else if (value && typeof value === "object") {
      for (const [key, item] of Object.entries(value)) {
        if (key === "tool_ref" && typeof item === "string") references.add(item);
        else if (["tools", "tool_refs"].includes(key) && Array.isArray(item))
          item.forEach((tool) => typeof tool === "string" && references.add(tool));
        else visit(item);
      }
    }
  };
  sources.forEach(visit);
  const handlers = new Set();
  for (const reference of references) {
    const tool = tools.get(reference);
    if (tool?.implementation === "platform") handlers.add(tool.qualified_name);
  }
  return [...handlers];
}

// Leave references to the kernel catalog to Host resolution.
export function validateAgentRsi(sources) {
  const byRef = new Map(sources.map((s) => [s.identity + ":" + s.revision, s]));
  for (const [id, source] of byRef) {
    const ref = source.rsi_agent_ref;
    if (source.type !== "agent") {
      if (ref !== undefined) throw new Failure(id + " 不能指定 rsi_agent_ref");
      continue;
    }
    const config = source.data.rsi;
    const mode = config === undefined ? "inherit" : config?.mode;
    if (
      Object.keys(source.data).some((k) => k !== "rsi") ||
      !["inherit", "disabled", "custom"].includes(mode) ||
      (mode === "custom") !== (ref !== undefined) ||
      Object.keys(config ?? {}).some((k) => k !== "mode" && (mode !== "custom" || k !== "runtime"))
    ) throw new Failure(id + " 的 Agent.data.rsi 与 rsi_agent_ref 不匹配");
    if (mode !== "custom") continue;
    if (typeof ref !== "string" || !/^\S+:[1-9]\d*$/.test(ref) ||
        (config.runtime !== undefined && !["self", "delegate"].includes(config.runtime)))
      throw new Failure(id + " 的 RSI 引用或运行模式无效");
    const agent = byRef.get(ref);
    if (!agent) continue;
    const cap = byRef.get(agent.capability_ref);
    if (agent.type !== "agent" || agent.role_ref !== source.role_ref ||
        (agent.data.rsi?.mode ?? "inherit") !== "inherit" ||
        (cap && (cap.type !== "capability" || cap.data.improvement?.schema_version !== 1 ||
          !cap.data.improvement.targets?.includes("skill"))))
      throw new Failure(id + " -> " + ref + " 需要支持 Skill 改进的同岗 Agent，不能循环委托");
  }
}
