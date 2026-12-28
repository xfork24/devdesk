#!/usr/bin/env node
// devdesk-domain: full standalone third-party domain package CLI.
//
//   devdesk-domain init <id> [DIR] [--layout v2] [--runtime mjs|wasm]  package from the v3 template (v2: single worker)
//   devdesk-domain add-service <name> [DIR] [--business B] [--title T] [--shared a,b]  new services/<name>/
//   devdesk-domain add-shared <lib> [DIR]              new shared/<lib>/
//   devdesk-domain template upgrade [DIR]              overwrite the managed template files and show the diff
//   devdesk-domain rules [--check FILE | --write FILE] print the authoring rules (the SDK is their only source)
//   devdesk-domain ci [DIR] [--baseline ZIP|DIR] [--changed a,b] [--out FILE]  check, test, build, digest report (R10)
//   devdesk-domain digests [DIR|ZIP] [--baseline ZIP|DIR]  each service's contract and code digests
//   devdesk-domain migrate --to v3 [DIR]               split a v2 single-file worker into services/ and shared/
//   devdesk-domain check [DIR] [--write]              schema, namespace, closure, handlers, styles
//   devdesk-domain test [DIR]                         run worker handshake + handler/unit tests
//   devdesk-domain build [DIR] [--out FILE]           check and write deterministic ZIP (optional --sign-key)
//   devdesk-domain keygen [--out-private F] [--out-public F]  generate Ed25519 publisher keypair
//   devdesk-domain sign <ZIP> --key <PEM> [--out F]   attach offline Ed25519 signature (domain.sig.json)
//   compile-model, check, build: add --target PROFILE.json --host HOST to require production preflight
//   devdesk-domain preflight <ZIP> --target PROFILE.json --host HOST [--inventory]  offline check against a cluster deployment
//   devdesk-domain target init DIR [--name N]         an external system the Adapter can call, from the template
//   devdesk-domain target check --route FILE --credential FILE [...]  test any target system against the protocol
//   devdesk-domain dev [DIR] [--url HOST] [--watch]   check + test + build (+ hot-reload to Host)
//   devdesk-domain verify [DIR|ZIP] [--url HOST] [--public-key B64]  verify signature and/or Host capabilities
//   devdesk-domain discover [--url HOST | --catalog FILE]  emit the public capability catalog as JSON
//   devdesk-domain compile-rules SESSION --global|--project ID --digest HASH --url HOST --out DIR
//   devdesk-domain extend-team SOURCE --patch FILE --baseline-package ZIP --out DIR
//   devdesk-domain merge-team BASE --patch FILE [--current FILE]
//   devdesk-domain check-team DEFINITION [--before FILE] [--baseline-package ZIP] [--package DIR|ZIP] [--url HOST --project ID --execution IDS]
//   devdesk-domain compile-model MODEL --out DIR [--definition FILE] [--workbench FILE | --record-workbench] [--base-model FILE --project ID --url HOST]
//   devdesk-domain process-materials REQUEST.json    run inspect/preview/render on local materials
//   devdesk-domain build-report PLAN.json --out ZIP [--manifest RECEIPT] [--source-dir DIR] [--previous-archive ZIP]
//   devdesk-domain select-model DIR --project ID --url HOST [--approve HASH] [--rollback FILE]
//
// Build independence: this command needs only the SDK artifact, the package directory, Node >= 24,
// and Python (with jsonschema) for schema checks. It requires zero DevDesk kernel sources.
import { spawnSync } from "node:child_process";
import {
  closeSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  watch,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { pathToFileURL } from "node:url";
import { Failure, loadSdk, negotiate, readJson } from "../lib/sdk.mjs";
import {auditExecution,auditTeam,definitionOf,previewTeam,teamArchive,implementedTeam,changeDraft} from "../lib/team-audit.mjs";
import { assemble } from "../lib/package.mjs";
import { defaultArchive, writeBuildFiles } from "../lib/project-files.mjs";
import { bindCapabilities, discoverCapabilities } from "../lib/capability-discovery.mjs";
import { startJoint, exportJoint, compareJoint } from "../lib/joint-delivery.mjs";
import { digest, readSelection, reconcile, selectModel } from "../lib/model-revision.mjs";
import { compileDomainModel, discussionModel } from "../lib/domain-model.mjs";
import { processMaterials, reportModel, reportPage, reportReceipt } from "../lib/report-package.mjs";
import {
  generateKeyPair,
  signEntries,
  signZip,
  verifyZipSignature,
} from "../lib/sign.mjs";
import { inspectWasmModule, wasmNodeArgs } from "../lib/wasm.mjs";
import { writeWasmScaffold } from "../lib/wasm-scaffold.mjs";
import { servicePageRoute } from "../lib/service-model.mjs";
import { zip } from "../lib/zip.mjs";
import { addService, addShared, initPackage, managedProblems, refreshSdkRecord, upgradeTemplate } from "../lib/template.mjs";
import { blockIsCurrent, readRules, syncBlock } from "../lib/rules.mjs";
import { digestReport, packageOf, runCi } from "../lib/ci.mjs";

const USAGE =
  "用法：devdesk-domain joint-start|joint-report FILE --url HOST | joint-compare LEFT RIGHT | init <id> [DIR] [--layout v2|v3] [--runtime mjs|wasm] | add-service <名称> [DIR] | add-shared <库> [DIR] | template upgrade [DIR] | rules [--check|--write FILE] | ci [DIR] [--baseline ZIP|DIR] [--changed a,b] | digests [DIR|ZIP] [--baseline ZIP|DIR] | migrate --to v3 [DIR] | compile-rules SESSION (--global | --project ID) --digest HASH --url HOST --out DIR | check [DIR] [--write] [--target PROFILE.json --host HOST] | service-page [DIR] [--service ID] | test [DIR] | build [DIR] [--out FILE] [--target PROFILE.json --host HOST] | keygen [--out-private FILE] [--out-public FILE] | sign <ZIP> --key <PEM> | preflight <ZIP> --target PROFILE.json --host HOST [--inventory] | target init <目录> | target check --route FILE --credential FILE | dev [DIR] [--url <host>] [--watch] | verify [DIR|ZIP] --url <host> | discover [--url <host> | --catalog FILE] | compile-model MODEL --out DIR [--definition FILE] [--target PROFILE.json --host HOST] | check-team FILE [--package DIR|ZIP]";

const fail = (message) => {
  console.error(`devdesk-domain: ${message}`);
  process.exitCode = 1;
};
const option = (name) => {
  const at = process.argv.indexOf(name);
  return at > 0 ? process.argv[at + 1] : undefined;
};
const flag = (name) => process.argv.includes(name);
// --asset DIR:PREFIX (repeatable) brings in what was built elsewhere. --no-ui removes the
// presentation target and its files, for a runtime-only package.
const assetOptions = () =>
  process.argv
    .flatMap((argument, at) =>
      argument === "--asset" ? [process.argv[at + 1]] : [],
    )
    .map((given) => {
      const split = given.lastIndexOf(":");
      if (split <= 0)
        throw new Failure(`--asset 需要 目录:前缀 形式：${given}`);
      return {
        directory: given.slice(0, split),
        prefix: given.slice(split + 1),
      };
    });
const stripped = () => ["ui"].filter((block) => flag(`--no-${block}`));
const [command, ...rest] = process.argv.slice(2);
const positional = (index = 0) =>
  rest.filter(
    (argument, at) =>
      !argument.startsWith("--") && !(at && rest[at - 1].startsWith("--")),
  )[index];
const ordered = (left, right) => (left < right ? -1 : left > right ? 1 : 0);
const targetSdk = () => {
  const sdk = loadSdk({ flag: option("--sdk") });
  if (!flag("--capabilities") && !flag("--capabilities-sha256")) return sdk;
  const file = option("--capabilities");
  if (!file) throw new Failure("请指定 --capabilities FILE");
  const snapshot = readJson(file);
  if (snapshot.discovery) {
    const [problem] = schemaChecks(sdk, [{
      schema: "domain-capability-discovery.schema.json", instance: snapshot.discovery,
    }]);
    if (problem) throw new Failure(problem);
  }
  return bindCapabilities(sdk, snapshot, option("--capabilities-sha256"));
};

// The schema checks run in one Python process; the SDK carries the same schemas the Host
// validates a package with at install.
const schemaChecks = (sdk, items) => {
  const temporary = mkdtempSync(
    path.join(
      process.env.TEMPDIR ?? process.env.TMPDIR ?? "/tmp",
      "devdesk-domain-",
    ),
  );
  let input;
  try {
    // A large catalog can stall spawnSync's stdin pipe on macOS.
    const file = path.join(temporary, "checks.json");
    writeFileSync(file, JSON.stringify(items), { mode: 0o600 });
    input = openSync(file, "r");
    const run = spawnSync(
      process.env.DEVDESK_PYTHON ?? "python3",
      [path.join(sdk.root, "lib", "validate.py"), sdk.schemas],
      { encoding: "utf8", timeout: 60_000, stdio: [input, "pipe", "pipe"] },
    );
    if (run.error)
      throw new Failure(`无法运行 Schema 校验器：${run.error.message}`);
    if (run.status !== 0) throw new Failure(`Schema 校验器失败：${run.stderr}`);
    return JSON.parse(run.stdout);
  } finally {
    if (input !== undefined) closeSync(input);
    rmSync(temporary, { recursive: true, force: true });
  }
};

// What a service says about itself must hold for the service it describes: an example
// is an input the Host accepts, and a mode is one the service offers.
const describedServices = (services = []) => {
  const problems = [];
  const examples = [];
  for (const service of services) {
    const modes = service.modes ?? [];
    for (const [at, promise] of (service.slo ?? []).entries())
      if (promise.mode && !modes.includes(promise.mode))
        problems.push(`${service.id} 的 slo[${at}].mode ${promise.mode} 不在 modes 中`);
    for (const [at, example] of (service.examples ?? []).entries()) {
      if (example.interaction_mode && !modes.includes(example.interaction_mode))
        problems.push(`${service.id} 的 examples[${at}].interaction_mode ${example.interaction_mode} 不在 modes 中`);
      if (service.input_schema)
        examples.push({
          schema: service.input_schema,
          instance: example.input,
          label: `${service.id} examples[${at}]「${example.title}」`,
        });
    }
  }
  return { problems, examples };
};

// Tools the package publishes or adopts, with each tool's data: its own and the kernel's.
function toolsOf(assembled, sdk) {
  const tools = new Map(sdk.tools);
  for (const source of assembled.sources)
    if (source.type === "tool")
      tools.set(`${source.identity}:${source.revision}`, source.data);
  const references = new Set();
  const visit = (value) => {
    if (Array.isArray(value)) value.forEach(visit);
    else if (value && typeof value === "object")
      for (const [key, item] of Object.entries(value)) {
        if (key === "tool_ref" && typeof item === "string")
          references.add(item);
        else if (["tools", "tool_refs"].includes(key) && Array.isArray(item))
          item.forEach(
            (tool) => typeof tool === "string" && references.add(tool),
          );
        else visit(item);
      }
  };
  for (const source of assembled.sources)
    if (source.type === "tool")
      references.add(`${source.identity}:${source.revision}`);
  assembled.sources.forEach(visit);
  return [...references]
    .sort(ordered)
    .map((reference) => [reference, tools.get(reference)])
    .filter(([, data]) => data);
}

function toolProblems(assembled, sdk) {
  const problems = [];
  const prefix = `${assembled.manifest.id}.`;
  const handlers = new Set(
    Object.keys(assembled.manifest.runtime?.handlers ?? {}),
  );
  const groups = new Set(assembled.manifest.requires.extensions);
  const offered = new Set(
    sdk.catalog.extensions
      .filter((group) => groups.has(`${group.id}/${group.version}`))
      .flatMap((group) => group.handlers),
  );
  for (const [reference, data] of toolsOf(assembled, sdk)) {
    if (data.implementation === "domain") {
      if (
        !data.qualified_name.startsWith(prefix) ||
        !handlers.has(data.handler)
      )
        problems.push(
          `工具 ${reference} 需要本包命名空间下的名称和本包注册的处理器（${data.handler ?? "缺少 handler"}）`,
        );
    } else if (data.implementation === "platform") {
      if (!sdk.catalog.platform_handlers.includes(data.qualified_name))
        problems.push(
          `领域包发布了本 Host 没有的平台处理器 ${data.qualified_name} 上的工具`,
        );
      if (
        offered.size &&
        !offered.has(data.qualified_name) &&
        sdk.catalog.extensions.some((group) =>
          group.handlers.includes(data.qualified_name),
        )
      )
        problems.push(
          `平台工具 ${data.qualified_name} 由扩展组 ${
            sdk.catalog.extensions.find((group) =>
              group.handlers.includes(data.qualified_name),
            )?.id
          } 提供，领域包没有声明依赖`,
        );
    }
  }
  return problems;
}

function selectorsOf(prelude) {
  const parts = [];
  let part = "";
  let nested = 0;
  for (const character of prelude) {
    if ("([".includes(character)) nested += 1;
    else if (")]".includes(character)) nested -= 1;
    if (character === "," && !nested) {
      parts.push(part);
      part = "";
    } else part += character;
  }
  parts.push(part);
  return parts.map((item) => item.trim()).filter(Boolean);
}

function styleProblems(assembled) {
  const ui = assembled.manifest.ui ?? {};
  const styles = (ui.targets ?? []).flatMap((target) => target.styles ?? []);
  if (!styles.length) return [];
  const prefix = ui.style_prefix;
  if (!prefix)
    return ["目标声明了样式，包必须在 ui.style_prefix 声明其选择器的前缀"];
  const own = new RegExp(`\\.${prefix}[a-z0-9][a-z0-9-]*`);
  const problems = [];
  for (const style of styles) {
    const file = assembled.files.get(style);
    if (!file) continue;
    const text = file.toString("utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    const check = (prelude) => {
      for (const selector of selectorsOf(prelude))
        if (!own.test(selector))
          problems.push(
            `样式 ${style} 的选择器不带前缀 ${prefix}：${selector}`,
          );
    };
    let depth = 0;
    let buffer = "";
    let media = false;
    for (const character of text) {
      if (character === "{") {
        const prelude = buffer.trim().replace(/\s+/g, " ");
        buffer = "";
        if (!depth) {
          if (/^@(media|supports|container)\b/.test(prelude)) media = true;
          else check(prelude);
        } else if (depth === 1 && media) check(prelude);
        depth += 1;
      } else if (character === "}") {
        depth -= 1;
        if (!depth) media = false;
        buffer = "";
      } else if (!depth || (depth === 1 && media)) buffer += character;
    }
  }
  return problems;
}

function checkPackage(directory, sdk, { writeUsage = false } = {}) {
  const assembled = assemble(directory, sdk, {
    assets: assetOptions(),
    strip: stripped(),
  });
  const problems = [];
  const entry = assembled.manifest.runtime?.entry;
  if (typeof entry === "string" && entry.endsWith(".wasm")) {
    const bytes = assembled.files.get(entry);
    if (!bytes) throw new Failure(`WASM 模块不存在：${entry}`);
    inspectWasmModule(bytes);
  }
  if (assembled.manifest.format !== sdk.catalog.package_format)
    problems.push(
      `领域包格式 ${assembled.manifest.format}；本 SDK 生成格式 ${sdk.catalog.package_format}`,
    );
  if (assembled.manifest.domain_protocol !== sdk.catalog.domain_protocol)
    problems.push(
      `领域包协议 ${assembled.manifest.domain_protocol}；本 SDK 生成协议 ${sdk.catalog.domain_protocol}`,
    );
  const asked = [
    {
      schema: "domain-package.schema.json",
      instance: assembled.manifest,
      label: "manifest",
    },
  ];
  // v3 的服务契约连同只在源码里的 uses/owns/limits 按服务契约 schema 校验。
  for (const contract of assembled.layout?.contracts ?? [])
    asked.push({
      schema: "domain-service.schema.json",
      instance: contract,
      label: `service ${contract.id}`,
    });
  for (const source of assembled.sources)
    if (source.type === "workflow")
      asked.push({
        schema: "workflow.schema.json",
        instance: source.data,
        label: `workflow ${source.identity}:${source.revision}`,
      });
  // entity_types / integration_templates name a JSON file in the package. A wrong
  // value is reported like any other problem instead of failing the whole check.
  const packaged = (field, folder) => {
    const value = assembled.manifest[field];
    if (!value) return undefined;
    if (typeof value !== "string") {
      problems.push(
        `domain.json 的 ${field} 必须是包内文件路径（${folder}/<名称>.json），定义写在该文件里，不能直接内联在 domain.json 中`,
      );
      return undefined;
    }
    const bytes = assembled.files.get(value);
    if (!bytes) {
      problems.push(`domain.json 的 ${field} 指向的文件不在包内：${value}`);
      return undefined;
    }
    try {
      return JSON.parse(bytes.toString("utf8"));
    } catch (error) {
      problems.push(`${value} 不是有效 JSON：${error.message}`);
      return undefined;
    }
  };
  const entityTypes = packaged("entity_types", "configurations/entity-types");
  if (entityTypes !== undefined)
    asked.push({
      schema: "domain-entity-types.schema.json",
      instance: entityTypes,
      label: "entity_types",
    });
  const templates = packaged(
    "integration_templates",
    "configurations/integration-templates",
  );
  if (templates !== undefined)
    asked.push({
      schema: "domain-integration-templates.schema.json",
      instance: templates,
      label: "integration_templates",
    });
  if (
    !writeUsage &&
    assembled.declaredUsage &&
    !deepEqual(assembled.usage, assembled.declaredUsage)
  )
    problems.push(
      "catalog 的引用索引已过期；用 devdesk-domain check --write 刷新后重新构建",
    );
  const described = describedServices(assembled.manifest.services);
  problems.push(...described.problems);
  asked.push(...described.examples);
  for (const problem of schemaChecks(sdk, asked))
    if (problem) problems.push(problem);
  const types = asked.find((item) => item.label === "entity_types")?.instance;
  for (const [name, handler] of Object.entries(assembled.manifest.runtime?.handlers ?? {})) {
    const { scope, types: refs } = handler?.entities ?? {};
    if (!scope || !Array.isArray(refs)) continue;
    for (const ref of refs) {
      const type = types?.[ref];
      if (!type || (scope.index && !type.indexes?.includes(scope.index)) ||
          (scope.relation && !Object.hasOwn(type.relations ?? {}, scope.relation)) ||
          (scope.target_type && type.relations?.[scope.relation]?.target !== scope.target_type))
        problems.push(`${name} 的对象范围引用了 ${ref} 未声明的类型、索引或关系`);
    }
  }
  problems.push(
    ...managedProblems(directory),
    ...negotiate(sdk.catalog, assembled.manifest.requires),
    ...toolProblems(assembled, sdk),
    ...styleProblems(assembled),
  );
  if (problems.length) throw new Failure(`\n  - ${problems.join("\n  - ")}`);
  if (writeUsage && assembled.declaredUsage) {
    const written = path.join(
      directory,
      "catalog",
      readJson(path.join(directory, "catalog", "manifest.json")).usage_index,
    );
    writeFileSync(written, `${JSON.stringify(assembled.usage, null, 2)}\n`);
    console.log(
      `devdesk-domain: 引用索引已刷新 ${path.relative(directory, written)}`,
    );
  }
  return assembled;
}

const byText = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

function describeWorker({
  directory,
  entry,
  wasmBytes,
  moduleBytes,
  bootstrap,
  wasmRunner,
}) {
  const options = {
    input: JSON.stringify({
      jsonrpc: "2.0",
      id: "sdk-test-describe",
      method: "describe",
      params: {},
    }),
    encoding: "utf8",
    timeout: 15_000,
  };
  if (wasmBytes) {
    const temporary = mkdtempSync(
      path.join(os.tmpdir(), "devdesk-wasm-describe-"),
    );
    try {
      const module = path.join(temporary, "worker.wasm");
      writeFileSync(module, wasmBytes);
      return spawnSync(
        process.execPath,
        [...wasmNodeArgs, wasmRunner, module],
        options,
      );
    } finally {
      rmSync(temporary, { recursive: true, force: true });
    }
  }
  // 和 Host 一样只给 worker 这一个文件：v3 的服务模块是链接后的单文件，不在源码目录里。
  if (moduleBytes) {
    const temporary = mkdtempSync(path.join(os.tmpdir(), "devdesk-module-describe-"));
    try {
      const module = path.join(temporary, "entry.mjs");
      writeFileSync(module, moduleBytes);
      return spawnSync(process.execPath, [bootstrap, module], options);
    } finally {
      rmSync(temporary, { recursive: true, force: true });
    }
  }
  return spawnSync(
    process.execPath,
    [bootstrap, path.join(directory, entry)],
    options,
  );
}

function testPackage(directory, sdk) {
  const assembled = checkPackage(directory, sdk);
  const { bootstrap } = sdk;
  const wasmRunner = path.join(sdk.root, "worker", "wasm-runner.mjs");
  if (assembled.manifest.runtime) {
    const { entry: main, handlers } = assembled.manifest.runtime;
    // Each module (runtime.entry, or a service's own services/<id>/handler.mjs)
    // runs in its own worker and must export exactly the handlers run from it.
    const modules = new Map();
    for (const [name, handler] of Object.entries(handlers)) {
      const entry = handler.entry ?? main;
      modules.set(entry, [...(modules.get(entry) ?? []), name]);
    }
    for (const [entry, names] of [...modules].sort(([a], [b]) => byText(a, b))) {
      const run = describeWorker({
        directory,
        entry,
        wasmBytes: entry.endsWith(".wasm")
          ? assembled.files.get(entry)
          : undefined,
        moduleBytes: entry.endsWith(".mjs") ? assembled.files.get(entry) : undefined,
        bootstrap,
        wasmRunner,
      });
      if (run.error || run.status !== 0)
        throw new Failure(
          `Worker 握手执行失败（${entry}）：${run.error?.message || run.stderr || run.stdout}`,
        );
      const response = JSON.parse(run.stdout);
      if (response.error)
        throw new Failure(`Worker 握手失败（${entry}）：${response.error.message}`);
      const expected = names.sort();
      if (
        response.jsonrpc !== "2.0" ||
        response.id !== "sdk-test-describe" ||
        response.result?.api !== 2 ||
        !deepEqual(response.result?.handlers, expected)
      ) {
        throw new Failure(
          `Worker ${entry} 导出的处理器与 domain.json 不符：期望 ${JSON.stringify(expected)}，实际 ${JSON.stringify(response.result?.handlers)}`,
        );
      }
    }
    console.log(
      `devdesk-domain: Worker 握手通过（${Object.keys(handlers).length} 个处理器，${modules.size} 个模块）`,
    );
  }
  // The package's tests: tests/ (and the older test/) at the top, and each
  // service's own services/<id>/tests/.
  const testDirs = ["tests", "test"].map((name) => path.join(directory, name));
  // 每个服务和每个共享库各自的 tests/。
  for (const area of ["services", "shared"]) {
    const root = path.join(directory, area);
    if (existsSync(root))
      for (const item of readdirSync(root, { withFileTypes: true }).sort((a, b) =>
        byText(a.name, b.name),
      ))
        if (item.isDirectory()) testDirs.push(path.join(root, item.name, "tests"));
  }
  {
    const files = testDirs
      .filter((dir) => existsSync(dir))
      .flatMap((dir) =>
        readdirSync(dir)
          .filter((name) => name.endsWith(".test.mjs"))
          .sort()
          .map((name) => path.join(dir, name)),
      );
    if (files.length) {
      const env = {
        ...process.env,
        DEVDESK_WORKER_BOOTSTRAP: bootstrap,
        DEVDESK_WASM_RUNNER: wasmRunner,
        DEVDESK_PACKAGE_DIR: directory,
        // 模板的测试入口经它找到 SDK 测试夹具，不依赖 node_modules。
        DEVDESK_SDK_TESTING: pathToFileURL(path.join(sdk.root, "testing.mjs")).href,
      };
      const run = spawnSync(process.execPath, ["--test", ...files], {
        cwd: directory,
        env,
        stdio: "inherit",
        timeout: 60_000,
      });
      if (run.status !== 0)
        throw new Failure(`领域包测试失败（退出码 ${run.status}）`);
    }
  }
  console.log(`devdesk-domain: test PASS — ${assembled.manifest.id}`);
  return assembled;
}

// Ask the same Host about the exact bytes that will be published. In particular,
// never infer production authorization from a successful development install.
function preflight(file) {
  const host = option("--host") || process.env.DEVDESK_SDK_HOST;
  const target = option("--target");
  if (!host || !target || !file?.endsWith(".zip")) {
    throw new Failure("用法：devdesk-domain preflight <ZIP> --target PROFILE.json --host HOST [--inventory]");
  }
  const result = spawnSync(path.resolve(host), [
    "--role", "preflight", "--zip", path.resolve(file), "--target", path.resolve(target),
    ...(command === "preflight" && flag("--inventory") ? ["--inventory"] : []),
  ], { encoding: "utf8", maxBuffer: 8 * 1024 * 1024 });
  const missing = result.status ? JSON.parse(result.stdout || "{}").missing : null;
  if (missing)
    throw new Failure([`package_unsupported：目标部署不提供 ${path.basename(file)} 需要的能力`, ...missing.map(
      ({ service, code, names, reason }) => `  ${service} ${code} ${names.join("、")}（${reason}）`)].join("\n"));
  if (result.error) throw new Failure(result.error.message);
  if (result.status !== 0) {
    const reason = result.stderr.trim();
    if (reason.includes("未找到公开服务")) {
      const { service, version } = readJson(target);
      throw new Failure(`未找到公开服务 ${service}@${version}，请补齐服务声明与处理器，或改用匹配该包的目标配置`);
    }
    throw new Failure(reason || "目标 Host 预检失败");
  }
  return result.stdout;
}

function checkTarget(archive) {
  if (!flag("--target")) return;
  const dir = mkdtempSync(path.join(os.tmpdir(), "devdesk-preflight-"));
  try {
    const file = path.join(dir, "candidate.zip");
    writeFileSync(file, archive, { flag: "wx", mode: 0o600 });
    const report = preflight(file);
    console.log("目标预检通过", report.trim());
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function buildArchive(directory, sdk, { outFile, signKey, keyId, publisher }) {
  const assembled = checkPackage(directory, sdk);
  let entries = Object.fromEntries(assembled.files);
  let signature = null;
  if (signKey) {
    const signed = signEntries(entries, {
      privateKeyPem: readFileSync(path.resolve(signKey), "utf8"),
      keyId: keyId ?? `${assembled.manifest.id}-key`,
      publisher: publisher ?? assembled.manifest.id,
    });
    entries = signed.entries;
    signature = signed.signature;
  }
  const archive = zip(entries);
  const target = outFile
    ? path.resolve(outFile)
    : defaultArchive(directory, assembled.manifest);
  if (command === "build") checkTarget(archive);
  writeFileSync(target, archive);
  console.log(
    `devdesk-domain: ${target} — ${Object.keys(entries).length} 个文件，${archive.length} 字节${signature ? `（已签名 key_id=${signature.key_id}）` : ""}`,
  );
  return { target, archive, assembled, signature };
}

function connectionKey(url) {
  const explicit = process.env.DEVDESK_VERIFY_ACCESS_TOKEN;
  if (explicit) return explicit;
  const target = new URL(url);
  if (!["127.0.0.1", "[::1]", "localhost"].includes(target.hostname))
    throw new Failure("远程 Host 需要 DEVDESK_VERIFY_ACCESS_TOKEN");
  const home = process.platform === "win32" ? process.env.LOCALAPPDATA : os.homedir();
  const file = process.env.DEVDESK_VERIFY_BOOTSTRAP_FILE ?? path.join(
    home ?? "", ".devdesk-host-auth", `${target.port || (target.protocol === "https:" ? 443 : 80)}.token`,
  );
  try {
    return readFileSync(file, "utf8").trim();
  } catch {
    throw new Failure("未找到本机 Host 连接密钥；检查引导文件或设置 DEVDESK_VERIFY_ACCESS_TOKEN");
  }
}

async function openHostSession(url) {
  const session = await fetch(new URL("/session", url), {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      access_token: connectionKey(url),
    }),
    redirect: "error",
    signal: AbortSignal.timeout(15_000),
  });
  if (session.status === 401)
    throw new Failure("Host 需要连接密钥；请设置 DEVDESK_VERIFY_ACCESS_TOKEN");
  if (!session.ok) throw new Failure(`Host 会话返回 HTTP ${session.status}`);
  const cookie = session.headers.get("set-cookie")?.split(";", 1)[0];
  if (!cookie) throw new Failure("Host 没有返回会话 Cookie");
  return cookie;
}

async function hostCapabilities(url, detail = false) {
  const cookie = await openHostSession(url);
  const route = detail ? "/capabilities?detail=1" : "/capabilities";
  const response = await fetch(new URL(route, url), {
    headers: { cookie },
    redirect: "error",
    signal: AbortSignal.timeout(15_000),
  });
  if (!response.ok) throw new Failure(`Host 返回 HTTP ${response.status}`);
  return response.json();
}

async function rpcCall(url, cookie, method, params = {}) {
  const response = await fetch(new URL("/rpc", url), {
    method: "POST",
    headers: { "content-type": "application/json", cookie },
    body: JSON.stringify({ jsonrpc: "2.0", id: "sdk-cli", method, params }),
    redirect: "error",
    signal: AbortSignal.timeout(30_000),
  });
  const body = await response.json();
  if (body.error)
    throw new Failure(
      `Host RPC ${method} 失败（${body.error.data?.code ?? body.error.code}）：${body.error.message}`,
    );
  return body.result;
}

async function hotPushToHost(url, archive, domainId) {
  const cookie = await openHostSession(url);
  const archiveB64 = archive.toString("base64");
  const review = await rpcCall(url, cookie, "domain.review", {
    archive: archiveB64,
  });
  const installed = await rpcCall(url, cookie, "domain.install", {
    archive: archiveB64,
    approved_review_digest: review.review_digest,
  });
  const active = await rpcCall(url, cookie, "query.domain.active", {
    domain_id: domainId,
  });
  const activated = await rpcCall(url, cookie, "domain.activate", {
    digest: installed.digest,
    epoch: active.epoch,
  });
  console.log(
    `devdesk-domain: 已热更新到 ${url}（domain=${domainId} digest=${installed.digest.slice(0, 12)} epoch=${activated.epoch} signature=${review.signature.status}）`,
  );
  return { review, installed, activated };
}

try {
  if ((flag("--help") || flag("-h")) && command !== "target") {
    console.log(USAGE);
  } else if (command === "init") {
    const id = positional();
    if (!id || !/^[A-Za-z0-9][A-Za-z0-9._-]{0,139}$/.test(id))
      throw new Failure("init 需要一个包 ID（字母数字与 . _ -）");
    const directory = path.resolve(positional(1) ?? id);
    const runtime = flag("--runtime") ? option("--runtime") : "mjs";
    if (!["mjs", "wasm"].includes(runtime))
      throw new Failure("init --runtime 需要 mjs 或 wasm");
    const layout = option("--layout") ?? (runtime === "wasm" ? "v2" : "v3");
    if (!["v2", "v3"].includes(layout)) throw new Failure("init --layout 需要 v2 或 v3");
    if (layout === "v3" && runtime === "wasm")
      throw new Failure("WASM 运行端只有一个入口，不能按服务分目录；请用 --layout v2");
    if (existsSync(path.join(directory, "domain.json")))
      throw new Failure(`${directory} 已经是一个领域包`);
    if (layout === "v3") {
      const { written, kept } = initPackage(directory, id);
      console.log(`devdesk-domain: 已从模板生成 ${directory}（${written.length} 个文件）；用 add-service 添加服务`);
      if (kept.length)
        console.log(`devdesk-domain: 保留了已有文件 ${kept.join("、")}；其中的托管文件与模板不同时 check 会失败，用 template upgrade 换成模板版本`);
      process.exit(0);
    }
    mkdirSync(path.join(directory, "runtime"), { recursive: true });
    mkdirSync(path.join(directory, "tests"), { recursive: true });
    const handler = `${id}.ping`;
    writeFileSync(
      path.join(directory, "domain.json"),
      `${JSON.stringify(
        {
          id,
          version: "0.1.0",
          ...(runtime === "wasm"
            ? { exclude: ["src", "target", "Cargo.toml", "Cargo.lock"] }
            : {}),
          runtime: {
            entry: `runtime/worker.${runtime}`,
            handlers: {
              [handler]: {
                input_schema: { type: "object", additionalProperties: false },
                output_schema: {
                  type: "object",
                  required: ["pong"],
                  additionalProperties: false,
                  properties: { pong: { const: handler } },
                },
              },
            },
          },
        },
        null,
        2,
      )}\n`,
    );
    if (runtime === "wasm") {
      writeWasmScaffold(directory, handler);
    } else {
      writeFileSync(
        path.join(directory, "runtime", "worker.mjs"),
        `// ${id} 的处理器。入口是纯模块，只导出 handlers；拒绝时抛出带 code 的 Error。\nexport const handlers = {\n  "${handler}": () => ({ pong: "${handler}" }),\n};\n`,
      );
      writeFileSync(
        path.join(directory, "tests", "handlers.test.mjs"),
        `import assert from "node:assert/strict";\nimport { spawnSync } from "node:child_process";\nimport path from "node:path";\nimport test from "node:test";\nimport { handlers } from "../runtime/worker.mjs";\n\ntest("${handler} returns expected pong directly and via worker bootstrap", () => {\n  assert.deepEqual(handlers["${handler}"]({}, {}), { pong: "${handler}" });\n  const bootstrap = process.env.DEVDESK_WORKER_BOOTSTRAP;\n  if (bootstrap) {\n    const entry = path.resolve(process.env.DEVDESK_PACKAGE_DIR ?? ".", "runtime/worker.mjs");\n    const req = JSON.stringify({ jsonrpc: "2.0", id: "1", method: "invoke", params: { handler: "${handler}", input: {}, core: {} } });\n    const res = spawnSync(process.execPath, [bootstrap, entry], { input: req, encoding: "utf8" });\n    assert.equal(res.status, 0, res.stderr);\n    assert.deepEqual(JSON.parse(res.stdout).result, { pong: "${handler}" });\n  }\n});\n`,
      );
    }
    writeBuildFiles(directory);
    console.log(`devdesk-domain: 骨架已写入 ${directory}`);
  } else if (command === "check") {
    const sdk = targetSdk();
    const directory = path.resolve(positional() ?? ".");
    const assembled = checkPackage(directory, sdk, {
      writeUsage: flag("--write"),
    });
    if (flag("--target")) checkTarget(zip(Object.fromEntries(assembled.files)));
    const { requires, runtime, ui } = assembled.manifest;
    const handlers = Object.keys(runtime?.handlers ?? {}).length;
    const targets = ui?.targets?.length ?? 0;
    console.log(
      `devdesk-domain: OK — ${assembled.sources.length} 个源定义，${requires.handlers.length} 个平台处理器，${requires.extensions.length} 个扩展组\n` +
        `L2 领域处理器 ${handlers} 个，L3 自带前端目标 ${targets} 个`,
    );
  } else if (command === "service-page") {
    const directory = path.resolve(positional() ?? ".");
    console.log(servicePageRoute(directory, option("--service")));
  } else if (command === "test") {
    const sdk = targetSdk();
    const directory = path.resolve(positional() ?? ".");
    testPackage(directory, sdk);
  } else if (command === "build") {
    const sdk = targetSdk();
    const directory = path.resolve(positional() ?? ".");
    buildArchive(directory, sdk, {
      outFile: option("--out"),
      signKey: option("--sign-key"),
      keyId: option("--key-id"),
      publisher: option("--publisher"),
    });
  } else if (command === "keygen") {
    const outPrivate = path.resolve(
      option("--out-private") ?? "publisher.ed25519.pem",
    );
    const outPublic = path.resolve(
      option("--out-public") ?? "publisher.ed25519.pub",
    );
    const taken = [outPrivate, outPublic].filter((file) => existsSync(file));
    if (taken.length)
      throw new Failure(`${taken.join("、")} 已存在。请换一个文件名，或先自行移走旧密钥`);
    const { privateKeyPem, publicKeyBase64 } = generateKeyPair();
    // wx：检查之后才出现的同名文件也不覆盖。
    writeFileSync(outPrivate, privateKeyPem, { mode: 0o600, flag: "wx" });
    writeFileSync(outPublic, `${publicKeyBase64}\n`, { flag: "wx" });
    console.log(
      `devdesk-domain: 已生成 Ed25519 密钥对\n  private: ${outPrivate}\n  public:  ${outPublic}\n  base64:  ${publicKeyBase64}`,
    );
  } else if (command === "sign") {
    const targetZip = positional();
    const keyPath = option("--key");
    if (!targetZip || !keyPath)
      throw new Failure("sign 需要 <ZIP> 与 --key <private.pem>");
    const input = readFileSync(path.resolve(targetZip));
    const privateKeyPem = readFileSync(path.resolve(keyPath), "utf8");
    const { archive, signature } = signZip(input, {
      privateKeyPem,
      keyId: option("--key-id") ?? "publisher-key-1",
      publisher: option("--publisher") ?? "third-party",
    });
    const out = path.resolve(option("--out") ?? targetZip);
    writeFileSync(out, archive);
    console.log(
      `devdesk-domain: 已签名 ${out}（key_id=${signature.key_id} publisher=${signature.publisher} payload_digest=${signature.payload_digest.slice(0, 16)}...）`,
    );
  } else if (command === "dev") {
    const sdk = loadSdk({ flag: option("--sdk") });
    const directory = path.resolve(positional() ?? ".");
    const url = option("--url");
    const outFile = option("--out");
    const signKey = option("--sign-key");
    const keyId = option("--key-id");
    const publisher = option("--publisher");
    const cycle = async () => {
      testPackage(directory, sdk);
      const built = buildArchive(directory, sdk, {
        outFile,
        signKey,
        keyId,
        publisher,
      });
      if (url) {
        await hotPushToHost(url, built.archive, built.assembled.manifest.id);
      }
    };
    await cycle();
    if (flag("--watch")) {
      console.log(`devdesk-domain: 正在监听 ${directory} 的文件变更...`);
      let timer = null;
      watch(directory, { recursive: true }, (_event, filename) => {
        if (!filename || filename.endsWith(".zip")) return;
        clearTimeout(timer);
        timer = setTimeout(() => {
          cycle().catch((error) =>
            console.error(`devdesk-domain: ${error.message}`),
          );
        }, 200);
      });
    }
  } else if (command === "add-service") {
    if (!positional()) throw new Failure("add-service 需要服务短名");
    const result = addService(path.resolve(positional(1) ?? "."), positional(), {
      business: option("--business"),
      title: option("--title"),
      shared: option("--shared") ? option("--shared").split(",").filter(Boolean) : [],
    });
    console.log(`devdesk-domain: 已生成 ${result.directory}（${result.id}，业务 ${result.business}）`);
  } else if (command === "add-shared") {
    if (!positional()) throw new Failure("add-shared 需要库名");
    const result = addShared(path.resolve(positional(1) ?? "."), positional());
    console.log(`devdesk-domain: 已生成 ${result.directory}；在服务的 service.json 里声明 uses.shared 后使用`);
  } else if (command === "template") {
    if (positional() === "upgrade") {
      const { record, diff } = upgradeTemplate(path.resolve(positional(1) ?? "."));
      process.stdout.write(diff || "托管文件已是最新。\n");
      console.log(`devdesk-domain: 模板 ${record.id}@${record.version}（SDK ${record.sdk}）`);
    } else if (positional() === "refresh-sdk") {
      console.log(`devdesk-domain: 已重写 ${refreshSdkRecord()}`);
    } else throw new Failure("用法：devdesk-domain template upgrade [DIR]");
  } else if (command === "rules") {
    const file = option("--check") ?? option("--write");
    if (!file) {
      process.stdout.write(readRules().text);
    } else {
      const text = readFileSync(file, "utf8");
      if (flag("--write")) {
        writeFileSync(file, syncBlock(text));
        console.log(`devdesk-domain: 已刷新 ${file} 的规则区块（sha256=${readRules().digest}）`);
      } else if (!blockIsCurrent(text))
        throw new Failure(`${file} 的规则区块与 SDK 不一致；运行 devdesk-domain rules --write ${file}`);
      else console.log(`devdesk-domain: ${file} 的规则区块与 SDK 一致（sha256=${readRules().digest}）`);
    }
  } else if (command === "ci") {
    const sdk = targetSdk();
    const report = runCi(path.resolve(positional() ?? "."), sdk, {
      checkPackage, testPackage, buildArchive,
      baseline: option("--baseline") && path.resolve(option("--baseline")),
      changed: option("--changed")?.split(",").filter(Boolean),
      outFile: option("--out"),
    });
    console.log(JSON.stringify(report, null, 2));
  } else if (command === "digests") {
    const sdk = targetSdk();
    const current = packageOf(path.resolve(positional() ?? "."), sdk);
    const baseline = option("--baseline") ? packageOf(path.resolve(option("--baseline")), sdk) : undefined;
    console.log(JSON.stringify(digestReport(current, baseline), null, 2));
  } else if (command === "migrate") {
    if (option("--to") !== "v3") throw new Failure("用法：devdesk-domain migrate --to v3 [DIR]");
    const { migrateToV3 } = await import("../lib/migrate.mjs");
    const report = migrateToV3(path.resolve(positional() ?? "."));
    console.log(JSON.stringify(report, null, 2));
  } else if (command === "joint-compare") {
    if (!positional(1)) throw new Failure("joint-compare 需要两份独立汇总");
    console.log(JSON.stringify(compareJoint(readJson(positional()), readJson(positional(1))), null, 2));
  } else if (command === "joint-start" || command === "joint-report") {
    const url = option("--url");
    if (!url || !positional()) throw new Failure("需要本方登记 JSON 和 --url");
    const submit = command === "joint-start" ? startJoint : exportJoint;
    const spec = readJson(positional());
    const call = rpcCall.bind(null, url, await openHostSession(url));
    console.log(JSON.stringify(await submit(call, spec), null, 2));
  } else if (command === "select-model") {
    const dir = positional(), url=option("--url"), project=option("--project");
    if(!dir||!url||!project)throw new Failure("select-model 需要生成目录、--url 和 --project");
    const call = rpcCall.bind(null, url, await openHostSession(url));
    const receipt = await selectModel(call, project, readJson(path.join(dir,"domain.json")),
      readJson(path.join(dir,"catalog/defaults.json")),option("--approve"),
      flag("--rollback")?readJson(option("--rollback")):undefined);
    console.log(JSON.stringify(receipt, null, 2));
  } else if (command === "extend-team") {
    const {extendTeam} = await import("../lib/extend-team.mjs");
    if (!positional() || !option("--patch") || !option("--baseline-package") || !option("--out"))
      throw new Failure("请指定原包源码、--patch FILE、--baseline-package ZIP 和 --out DIR");
    console.log(JSON.stringify(extendTeam(positional(),option("--patch"),option("--baseline-package"),option("--out"),targetSdk(),checkPackage), null, 2));
  } else if (command === "merge-team") {
    const {mergeTeam} = await import("../lib/team-extension.mjs");
    if (!positional() || !option("--patch")) throw new Failure("需要基线定义和 --patch FILE");
    const result = mergeTeam(definitionOf(readJson(positional())), readJson(option("--patch")), option("--current") ? definitionOf(readJson(option("--current"))) : undefined);
    console.log(JSON.stringify(result, null, 2));
    if (!result.blueprint) process.exitCode = 1;
  } else if (command === "check-team") {
    if (!positional()) throw new Failure("需要领域定义 FILE");
    const input = readJson(positional());
    const plan = definitionOf(input);
    const sdk = targetSdk();
    const url = option("--url"),
      project = option("--project"),
      root = option("--root");
    const path = option("--package");
    if (url) {
      const live = await hostCapabilities(url, true);
      const snapshot = discoverCapabilities(sdk, live, new URL(url).origin);
      if (
        option("--capabilities") &&
        option("--capabilities-sha256") !== snapshot.capabilities_sha256
      )
        throw new Failure("目标 Host 已不同于所选能力快照");
      sdk.catalog = { ...sdk.catalog, ...live };
    }
    const result = previewTeam(
      plan,
      sdk,
      option("--before") ? definitionOf(readJson(option("--before"))) : undefined,
    );
    if (
      (project && !path) ||
      ((project || root) && !url) ||
      (option("--execution") && !project) ||
      !!root !== !!option("--intake-project")
    )
      throw new Failure(
        "安装核对需要 --package ZIP --url HOST --project ID，签署核对需要 --url HOST --intake-project ID --root ID",
      );
    const call = url ? rpcCall.bind(null, url, await openHostSession(url)) : null;
    if (root) {
      const intake = await call("query.domain.active", { domain_id: "domain-onboarding" });
      const { decisions } = await call("query.workflow_release", {
        project_id: option("--intake-project"),
        root,
        domain_epoch: intake.epoch,
      });
      const record = decisions?.find(
        (x) =>
          x.kind === "definition" &&
          x.instance_id === root &&
          x.signed &&
          x.status === "completed" &&
          !x.withdrawn &&
          !x.invalidated &&
          x.audit?.ready &&
          x.confirmation_id &&
          x.data?.blueprint &&
          digest(x.data.blueprint) === result.definition_sha256 &&
          digest(x.data.extension ?? null) === digest(input.extension ?? null),
      );
      if (!record) throw new Failure("没有找到与本版定义完全一致的有效签署");
      result.approval = { root, confirmation: record.confirmation_id, output: record.output };
    }
    let installed;
    if (project) {
      const active = await call("query.domain.active", { domain_id: plan.domain });
      const current = await call("query.project_configuration", {
        project_id: project,
        domain_epoch: active.epoch,
        view: "selection",
      });
      installed = { active, selection: current.configuration?.data };
    }
    const implementation = flag("--implementation")
      ? readJson(option("--implementation"))
      : undefined;
    if (input.extension && path && !option("--baseline-package"))
      throw new Failure("已有包扩展必须提供 --baseline-package ZIP");
    const pkg = path && teamArchive(path, sdk);
    if (option("--baseline-package")) {
      const {auditSuccessor} = await import("../lib/team-extension.mjs");
      if (!pkg) throw new Failure("升级核对还需要 --package DIR|ZIP");
      const prior = teamArchive(option("--baseline-package"), sdk);
      if (!prior.archive_sha256) throw new Failure("请提供基线 ZIP");
      result.upgrade = auditSuccessor(prior, pkg, input.extension);
    }
    if (path)
      result.audit = auditTeam(
        implementedTeam(plan, implementation),
        pkg,
        sdk,
        installed,
      );
    if (implementation) result.implementation_sha256 = digest(implementation);
    if (flag("--engineering-project") || flag("--platform-project") || flag("--change")) {
      if (!project || !root || !option("--engineering-project"))
        throw new Failure(
          "关联需要 --project、--engineering-project 和已签署的 --intake-project、--root",
        );
      const engineering = option("--engineering-project"),
        platform = option("--platform-project");
      const software = await call("query.domain.active", {
        domain_id: "software-development",
      });
      for (const id of [engineering, platform].filter(Boolean)) {
        const info = await call("query.workspace", {
          project_id: id,
          domain_epoch: software.epoch,
          domain_id: "software-development",
        });
        if (info.active_project?.id !== id) throw new Failure("工程项目不可用 " + id);
      }
      result.link = {
        business: project,
        intake: option("--intake-project"),
        engineering,
        platform,
        domain: plan.domain,
        revision: plan.revision,
        definition_sha256: result.definition_sha256,
        archive_sha256: result.audit.archive_sha256,
        approval: result.approval,
      };
      if (flag("--change"))
        result.change = changeDraft(plan, result, readJson(option("--change")));
    }
    if (option("--execution")) {
      const runs = [];
      for (const id of option("--execution").split(",")) {
        let first,
          offset = 0;
        do {
          const data = await call("query.workflow_instance", {
            project_id: project,
            domain_epoch: installed.active.epoch,
            id,
            view: "status",
            step_offset: offset,
          });
          if (
            data.record?.id !== id ||
            data.runtime?.project_id !== project ||
            (first && first.record.revision !== data.record.revision)
          )
            throw new Failure("执行不属于目标项目或读取时发生变化 " + id);
          if (!first) first = data;
          else first.runtime.steps.push(...data.runtime.steps);
          if (data.next_step_offset == null) break;
          if (!(data.next_step_offset > offset)) throw new Failure("执行分页无效");
          offset = data.next_step_offset;
        } while (true);
        runs.push(first);
      }
      result.audit = auditExecution(result.audit, runs);
    }
    console.log(JSON.stringify(result, null, 2));
  } else if (command === "process-materials") {
    if (!positional()) throw new Failure("需要材料请求文件");
    const sdk = loadSdk({ flag: option("--sdk") });
    console.log(JSON.stringify(processMaterials(sdk, readJson(positional()), true)));
  } else if (["compile-model", "compile-rules", "build-report"].includes(command)) {
    const input = positional();
    const output = option("--out");
    if (!input || !output)
      throw new Failure(`${command} 需要输入及 --out 新目录`);
    const sdk = targetSdk();
    let model, preview, plan, proof;
    if (command === "build-report") {
      plan = readJson(input);
      proof = processMaterials(sdk, {operation:"compile", plan});
      model = reportModel(plan, option("--mode"), sdk);
      if (flag("--base-model") || flag("--decisions") || flag("--adopted-model"))
        throw new Failure("报表构建需使用已确认的完整规则");
    } else if (command === "compile-rules") {
      const url = option("--url");
      const project = option("--project");
      const digest = option("--digest");
      if (!url || !digest || flag("--global") === flag("--project") ||
          (flag("--project") && (!project || project.startsWith("--"))))
        throw new Failure("请指定 --url、--digest，且只选 --project ID 或 --global");
      const params = project ? { id: input, project_id: project } : { id: input, scope: "global" };
      preview = await rpcCall(url, await openHostSession(url), "query.discussion_rules", params);
      model = discussionModel(preview, params, digest);
    } else {
      model = readJson(input);
    }
    const validate = (instance) => {
      if (instance.kind === "service" && command === "compile-model") {
        if (flag("--base-model") || flag("--workbench") || flag("--record-workbench"))
          throw new Failure("服务模型使用独立的业务变更和验证页面声明");
        return instance;
      }
      const [problem] = schemaChecks(sdk, [{schema:"domain-model-v1.schema.json",instance}]);
      if (problem) throw new Failure(problem);
      return instance;
    };
    let report;
    if (flag("--base-model")) {
      const base = validate(readJson(option("--base-model")));
      let team, selection;
      if (flag("--adopted-model")) {
        if (flag("--project")) throw new Failure("项目采用请直接读取 Host 的当前选择");
        team = validate(readJson(option("--adopted-model")));
      } else {
        const url=option("--url"), project=option("--project");
        if (!url || !project) throw new Failure("需要 --url 和 --project 或离线 --adopted-model");
        const call=rpcCall.bind(null,url,await openHostSession(url));
        ({team,selection}=await readSelection(call,project,base,validate(model)));
      }
      ({model,report} = reconcile(base,team,validate(model),
        flag("--decisions") ? readJson(option("--decisions")) : {}));
      if(selection)report.selection=selection;
    } else if (flag("--decisions") || flag("--adopted-model")) {
      throw new Failure("缺少 --base-model 共同来源");
    }
    const files = compileDomainModel(validate(model), sdk, preview, report);
    if (plan) reportPage(files, plan, proof,option("--previous-archive"));
    if (command === "compile-model" && flag("--record-workbench")) {
      if (flag("--workbench")) throw new Failure("只能指定一个工作台");
      const {recordWorkbench}=await import("../lib/record-workbench.mjs");
      recordWorkbench(files,model);
    }
    if (command === "compile-model" && flag("--workbench")) {
      const { workbench, rpc } = readJson(option("--workbench"));
      if (!workbench || !Array.isArray(rpc) || rpc.some((v) => typeof v !== "string"))
        throw new Failure("请明确提供 workbench 和获准的 rpc 清单");
      const config = files.get("domain.json");
      config.workbench = workbench;
      config.requires.rpc = [...new Set([...(config.requires.rpc ?? []), ...rpc])];
    }
    files.set(".model.json",model);
    if(report)files.set(".model-merge.json",report);
    if (preview) files.set(".discussion-rules.json", preview);
    const outputs = [output, ...(plan ? [option("--source-dir"),option("--manifest")] : [])]
      .filter(Boolean).map((file) => path.resolve(file));
    if (outputs.some((file) => existsSync(file)) || new Set(outputs).size !== outputs.length)
      throw new Failure("输出目录已存在或输出路径重复");
    const temporary = mkdtempSync(path.resolve(output) + ".tmp-");
    try {
      for (const [file, data] of files) {
        const destination = path.join(temporary, file);
        mkdirSync(path.dirname(destination), { recursive: true });
        const contents = typeof data === "string" ? data : JSON.stringify(data, null, 2) + "\n";
        writeFileSync(destination, contents, { flag: "wx", mode: 0o600 });
      }
      writeBuildFiles(temporary);
      const checked = checkPackage(temporary, sdk);
      if (command === "compile-model" && flag("--target"))
        checkTarget(zip(Object.fromEntries(checked.files)));
      if (command === "compile-model" && flag("--definition")) {
        const definition = readJson(option("--definition"));
        const approved = definitionOf(definition);
        const trace = previewTeam(approved, sdk);
        const mapping = flag("--implementation")
          ? readJson(option("--implementation"))
          : undefined;
        const compiled = assemble(temporary,sdk);
        if (definition.extension) {
          if (!option("--baseline-package")) throw new Failure("扩展包必须提供 --baseline-package ZIP");
          const {auditSuccessor} = await import("../lib/team-extension.mjs");
          trace.upgrade = auditSuccessor(teamArchive(option("--baseline-package"), sdk), compiled, definition.extension);
        }
        trace.audit = auditTeam(
          implementedTeam(approved, mapping),
          compiled,
          sdk,
        );
        if (mapping) trace.implementation_sha256 = digest(mapping);
        writeFileSync(
          path.join(temporary, ".team-check.json"),
          JSON.stringify(trace, null, 2) + "\n",
          { flag: "wx", mode: 0o600 },
        );
      }
      if (plan) {
        testPackage(temporary, sdk);
        const built = buildArchive(temporary, sdk, {
          outFile: output, signKey: option("--sign-key"),
          keyId: option("--key-id"), publisher: option("--publisher"),
        });
        const manifest = reportReceipt(plan, proof, built, sdk);
        if (option("--manifest")) writeFileSync(option("--manifest"),
          JSON.stringify(manifest, null, 2) + "\n", { flag: "wx", mode: 0o600 });
        if (option("--source-dir")) renameSync(temporary, option("--source-dir"));
      } else renameSync(temporary, output);
    } finally {
      rmSync(temporary, { recursive: true, force: true });
    }
    console.log(`devdesk-domain: 生成 ${files.size} 个 SDK 输入文件`);
  } else if (command === "discover") {
    const sdk = loadSdk({ flag: option("--sdk") });
    const url = option("--url");
    const file = option("--catalog");
    if (url && file) throw new Failure("discover 请选择 --url 或 --catalog");
    const catalog = url ? await hostCapabilities(url, true) : file ? readJson(file) : sdk.catalog;
    if (catalog.discovery !== undefined) {
      const [problem] = schemaChecks(sdk, [{
        schema: "domain-capability-discovery.schema.json",
        instance: catalog.discovery,
      }]);
      if (problem) throw new Failure(problem);
    }
    const source = url ? new URL(url).origin : file ? "catalog" : "sdk";
    console.log(JSON.stringify(discoverCapabilities(sdk, catalog, source), null, 2));
  } else if (command === "preflight") {
    process.stdout.write(preflight(rest[0]));
  } else if (command === "target") {
    // The SDK inside a domain repository only builds that package and leaves the kit out.
    const kit = new URL("../target/cli.mjs", import.meta.url);
    if (!existsSync(kit)) throw new Failure("这份 SDK 只用于构建领域包，不含目标适配器开发包，请使用完整的 SDK 发行包");
    const { run } = await import(kit.href);
    await run(rest);
  } else if (command === "verify") {
    const target = path.resolve(positional() ?? ".");
    const url = option("--url");
    if (target.endsWith(".zip")) {
      const raw = readFileSync(target);
      const expectedPk = option("--public-key");
      const sig = verifyZipSignature(raw, expectedPk);
      console.log(
        `devdesk-domain: ZIP Ed25519 签名验证通过（key_id=${sig.key_id} publisher=${sig.publisher}）`,
      );
      if (url) {
        const cookie = await openHostSession(url);
        const review = await rpcCall(url, cookie, "domain.review", {
          archive: raw.toString("base64"),
        });
        console.log(
          `devdesk-domain: Host ${url} 权限审阅完成（status=${review.signature.status} review_digest=${review.review_digest.slice(0, 16)}...）`,
        );
      }
    } else {
      const sdk = loadSdk({ flag: option("--sdk") });
      if (!url) throw new Failure("verify 目录需要 --url <host>");
      const { manifest } = assemble(target, sdk);
      const catalog = await hostCapabilities(url);
      if (
        catalog.package_format !== manifest.format ||
        catalog.domain_protocol !== manifest.domain_protocol
      )
        throw new Failure(
          `领域包使用格式 ${manifest.format}、协议 ${manifest.domain_protocol}；本 Host 提供格式 ${catalog.package_format}、协议 ${catalog.domain_protocol}`,
        );
      const problems = negotiate(catalog, manifest.requires);
      if (problems.length) throw new Failure(`\n  - ${problems.join("\n  - ")}`);
      console.log(`devdesk-domain: ${url} 提供此包需要的全部能力`);
    }
  } else {
    throw new Failure(USAGE);
  }
} catch (error) {
  fail(
    error instanceof Failure ? error.message : (error.stack ?? String(error)),
  );
}

function deepEqual(left, right) {
  return JSON.stringify(left) === JSON.stringify(right);
}
