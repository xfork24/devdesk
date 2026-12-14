#!/usr/bin/env node
// devdesk-domain: full standalone third-party domain package CLI.
//
//   devdesk-domain init <id> [DIR] [--runtime mjs|wasm] scaffold a runnable domain package + tests
//   devdesk-domain check [DIR] [--write]              schema, namespace, closure, handlers, styles
//   devdesk-domain test [DIR]                         run worker handshake + handler/unit tests
//   devdesk-domain build [DIR] [--out FILE]           check and write deterministic ZIP (optional --sign-key)
//   devdesk-domain keygen [--out-private F] [--out-public F]  generate Ed25519 publisher keypair
//   devdesk-domain sign <ZIP> --key <PEM> [--out F]   attach offline Ed25519 signature (domain.sig.json)
//   devdesk-domain dev [DIR] [--url HOST] [--watch]   check + test + build (+ hot-reload to Host)
//   devdesk-domain verify [DIR|ZIP] [--url HOST] [--public-key B64]  verify signature and/or Host capabilities
//   devdesk-domain discover [--url HOST | --catalog FILE]  emit the public capability catalog as JSON
//   devdesk-domain compile-rules SESSION --global|--project ID --digest HASH --url HOST --out DIR
//   devdesk-domain compile-model MODEL --out DIR [--base-model FILE --project ID --url HOST]
//   devdesk-domain process-materials REQUEST.json    run inspect/preview/render on local materials
//   devdesk-domain build-report PLAN.json --out ZIP [--manifest RECEIPT] [--source-dir DIR] [--previous-archive ZIP]
//   devdesk-domain select-model DIR --project ID --url HOST [--approve HASH] [--rollback FILE]
//
// Build independence: this command needs only the SDK artifact, the package directory, Node >= 24,
// and Python (with jsonschema) for schema checks. It requires zero DevDesk kernel sources.
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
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
import { Failure, loadSdk, negotiate, readJson } from "../lib/sdk.mjs";
import { assemble } from "../lib/package.mjs";
import { bindCapabilities, discoverCapabilities } from "../lib/capability-discovery.mjs";
import { startJoint, exportJoint, compareJoint } from "../lib/joint-delivery.mjs";
import { readSelection, reconcile, selectModel } from "../lib/model-revision.mjs";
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
import { zip } from "../lib/zip.mjs";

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
  try {
    const run = spawnSync(
      process.env.DEVDESK_PYTHON ?? "python3",
      [path.join(sdk.root, "lib", "validate.py"), sdk.schemas],
      { encoding: "utf8", timeout: 60_000, input: JSON.stringify(items) },
    );
    if (run.error)
      throw new Failure(`无法运行 Schema 校验器：${run.error.message}`);
    if (run.status !== 0) throw new Failure(`Schema 校验器失败：${run.stderr}`);
    return JSON.parse(run.stdout);
  } finally {
    rmSync(temporary, { recursive: true, force: true });
  }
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
  for (const source of assembled.sources)
    if (source.type === "workflow")
      asked.push({
        schema: "workflow.schema.json",
        instance: source.data,
        label: `workflow ${source.identity}:${source.revision}`,
      });
  if (assembled.manifest.entity_types)
    asked.push({
      schema: "domain-entity-types.schema.json",
      instance: JSON.parse(
        assembled.files.get(assembled.manifest.entity_types).toString("utf8"),
      ),
      label: "entity_types",
    });
  if (assembled.manifest.integration_templates)
    asked.push({
      schema: "domain-integration-templates.schema.json",
      instance: JSON.parse(
        assembled.files
          .get(assembled.manifest.integration_templates)
          .toString("utf8"),
      ),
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

function describeWorker({
  directory,
  entry,
  wasmBytes,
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
    const { entry, handlers } = assembled.manifest.runtime;
    const run = describeWorker({
      directory,
      entry,
      wasmBytes: entry.endsWith(".wasm")
        ? assembled.files.get(entry)
        : undefined,
      bootstrap,
      wasmRunner,
    });
    if (run.error || run.status !== 0)
      throw new Failure(
        `Worker 握手执行失败：${run.error?.message || run.stderr || run.stdout}`,
      );
    const response = JSON.parse(run.stdout);
    if (response.error)
      throw new Failure(`Worker 握手失败：${response.error.message}`);
    const expected = Object.keys(handlers).sort();
    if (
      response.jsonrpc !== "2.0" ||
      response.id !== "sdk-test-describe" ||
      response.result?.api !== 2 ||
      !deepEqual(response.result?.handlers, expected)
    ) {
      throw new Failure(
        `Worker 导出的处理器与 domain.json 不符：期望 ${JSON.stringify(expected)}，实际 ${JSON.stringify(response.result?.handlers)}`,
      );
    }
    console.log(
      `devdesk-domain: Worker 握手通过（${expected.length} 个处理器）`,
    );
  }
  const testsDir = path.join(directory, "tests");
  if (existsSync(testsDir)) {
    const files = readdirSync(testsDir)
      .filter((name) => name.endsWith(".test.mjs"))
      .sort()
      .map((name) => path.join(testsDir, name));
    if (files.length) {
      const env = {
        ...process.env,
        DEVDESK_WORKER_BOOTSTRAP: bootstrap,
        DEVDESK_WASM_RUNNER: wasmRunner,
        DEVDESK_PACKAGE_DIR: directory,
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
  const target = path.resolve(
    outFile ?? `${assembled.manifest.id}-${assembled.manifest.version}.zip`,
  );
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
  if (command === "init") {
    const id = positional();
    if (!id || !/^[A-Za-z0-9][A-Za-z0-9._-]{0,139}$/.test(id))
      throw new Failure("init 需要一个包 ID（字母数字与 . _ -）");
    const directory = path.resolve(positional(1) ?? id);
    const runtime = flag("--runtime") ? option("--runtime") : "mjs";
    if (!["mjs", "wasm"].includes(runtime))
      throw new Failure("init --runtime 需要 mjs 或 wasm");
    if (existsSync(path.join(directory, "domain.json")))
      throw new Failure(`${directory} 已经是一个领域包`);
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
    console.log(`devdesk-domain: 骨架已写入 ${directory}`);
  } else if (command === "check") {
    const sdk = targetSdk();
    const directory = path.resolve(positional() ?? ".");
    const assembled = checkPackage(directory, sdk, {
      writeUsage: flag("--write"),
    });
    console.log(
      `devdesk-domain: OK — ${assembled.sources.length} 个源定义，${assembled.manifest.requires.handlers.length} 个平台处理器，${assembled.manifest.requires.extensions.length} 个扩展组`,
    );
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
    const { privateKeyPem, publicKeyBase64 } = generateKeyPair();
    writeFileSync(outPrivate, privateKeyPem, { mode: 0o600 });
    writeFileSync(outPublic, `${publicKeyBase64}\n`);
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
      model = reportModel(plan, option("--mode"));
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
      checkPackage(temporary, sdk);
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
    throw new Failure(
      "用法：devdesk-domain joint-start|joint-report FILE --url HOST | joint-compare LEFT RIGHT | init <id> [DIR] [--runtime mjs|wasm] | compile-rules SESSION (--global | --project ID) --digest HASH --url HOST --out DIR | check [DIR] [--write] | test [DIR] | build [DIR] [--out FILE] | keygen | sign <ZIP> --key <PEM> | dev [DIR] [--url <host>] [--watch] | verify [DIR|ZIP] --url <host> | discover [--url <host> | --catalog FILE] | compile-model MODEL --out DIR",
    );
  }
} catch (error) {
  fail(
    error instanceof Failure ? error.message : (error.stack ?? String(error)),
  );
}

function deepEqual(left, right) {
  return JSON.stringify(left) === JSON.stringify(right);
}
