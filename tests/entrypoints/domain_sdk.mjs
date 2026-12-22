// The SDK artifact's command line tool: the usage index it computes matches what the kernel
// catalogs store, and init, check and build produce what the Host installs.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { compileDomainModel, discussionModel } from "../../sdk/domain/lib/domain-model.mjs";
import { execFile, execFileSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { reconcile } from "../../sdk/domain/lib/model-revision.mjs";
import { negotiate } from "../../sdk/domain/lib/sdk.mjs";
import { invokeWasm } from "../../sdk/domain/lib/wasm.mjs";
import { discoverCapabilities } from "../../sdk/domain/lib/capability-discovery.mjs";

const run = promisify(execFile);
const repo = fileURLToPath(new URL("../..", import.meta.url));
const sdk = path.join(repo, "sdk", "domain");
// The schema checks need jsonschema; the checkout's virtualenv carries it.
const python =
  process.env.DEVDESK_PYTHON ??
  (existsSync(path.join(repo, ".venv/bin/python3"))
    ? path.join(repo, ".venv/bin/python3")
    : "python3");

const cli = (arguments_, options = {}) =>
  run("node", [path.join(sdk, "cli", "devdesk-domain.mjs"), ...arguments_], {
    cwd: options.cwd ?? repo,
    encoding: "utf8",
    timeout: 120_000,
    env: { ...process.env, DEVDESK_PYTHON: python },
  });

const usageIndex = (arguments_) =>
  run("node", [path.join(sdk, "cli", "usage-index.mjs"), ...arguments_], {
    cwd: repo,
    encoding: "utf8",
    timeout: 60_000,
  });

test("SDK and Host agree on workflow structure", () => {
  // Preserve integer-valued floats and both sides of the u64 boundary verbatim.
  const { valid, accepted, invalid } = JSON.parse(readFileSync(
    path.join(repo, "tests/fixtures/configuration/workflow-contract.json"), "utf8",
  ), (_, value, context) => typeof value === "number" ? JSON.rawJSON(context.source) : value);
  const positives = [valid, ...accepted.map((patch) => ({ ...valid, ...patch }))];
  const cases = Object.entries(invalid).map(([field, patch]) => [field, { ...valid, ...patch }]);
  cases.push(["steps", { ...valid, steps: undefined }]);
  const input = [...positives.map((v) => ["valid", v]), ...cases].map(([label, instance]) => ({
    label, instance, schema: "workflow.schema.json",
  }));
  const results = JSON.parse(execFileSync(
    python, [path.join(sdk, "lib/validate.py"), path.join(repo, "schemas")],
    { input: JSON.stringify(input), encoding: "utf8" },
  ));
  assert.deepEqual(results.slice(0, positives.length), positives.map(() => null));
  const errors = results.slice(positives.length);
  for (const [i, [field]] of cases.entries()) {
    assert.ok(errors[i]?.startsWith(field + ":"), "SDK accepted " + field);
    assert.ok(errors[i].slice(field.length + 1).includes(field.split("#")[0].split(".").at(-1)), errors[i]);
  }
});

test("discovery matches the exact advertised names and schema version", () => {
  const sdk = { tools: new Map() };
  const base = {
    platform_handlers: ["first", "second"], rpc: ["query.facts"],
    extensions: [], core_inputs: [],
  };
  const discovery = {
    schema_version: 1, handlers: { first: {}, second: {} }, rpc: { "query.facts": {} },
  };
  const full = { ...base, discovery };
  assert.equal(discoverCapabilities(sdk, base).discovery, null);
  assert.deepEqual(discoverCapabilities(sdk, full).discovery, discovery);
  for (const broken of [
    { ...full, platform_handlers: ["first", "first"] },
    { ...full, discovery: { ...discovery, handlers: { first: {} } } },
    { ...full, discovery: { ...discovery, rpc: { "query.other": {} } } },
    { ...full, discovery: { ...discovery, schema_version: 2 } },
  ]) assert.throws(() => discoverCapabilities(sdk, broken), /能力详情/);
});

test("scoped reads must use a declared entity and index or relation", async () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "devdesk-scope-test-"));
  try {
    const pack = path.join(root, "example");
    // The rule is on domain.json runtime.handlers, which only a v2 package declares.
    await cli(["init", "sample", pack, "--layout", "v2"]);
    const file = path.join(pack, "domain.json");
    const manifest = JSON.parse(readFileSync(file, "utf8"));
    manifest.entity_types = "configurations/entity-types/items.json";
    mkdirSync(path.dirname(path.join(pack, manifest.entity_types)), { recursive: true });
    writeFileSync(path.join(pack, manifest.entity_types), JSON.stringify({
      "sample.item:1": { name: "Item", schema: { type: "object" }, indexes: ["sku"] },
    }));
    const check = (scope) => {
      manifest.runtime.handlers["sample.ping"] = {
        core: "domain.entities", entities: { types: ["sample.item:1"], scope },
      };
      writeFileSync(file, JSON.stringify(manifest));
      return cli(["check", pack]);
    };
    await check({ key: "/sku", index: "sku" });
    await assert.rejects(check({ key: "/id", relation: "undeclared" }), /对象范围/);
    await assert.rejects(check({ key: "/id", index: "missing" }), /对象范围/);
    await assert.rejects(check({ key: "invalid" }), /scope/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the SDK's usage index reproduces what every kernel catalog stores", async () => {
  for (const catalog of ["kernel/core", "kernel/engineering"]) {
    const { stdout } = await usageIndex(["--check", path.join(repo, catalog)]);
    assert.match(stdout, /OK/);
  }
});

test("init, check and build produce a package the catalog negotiates", async () => {
  const directory = mkdtempSync(path.join(os.tmpdir(), "devdesk-sdk-test-"));
  try {
    const pack = path.join(directory, "try-shop");
    await cli(["init", "try-shop", pack]);
    // The v3 template has no service; add-service gives the package its first handler.
    assert.match((await cli(["check", pack, "--sdk", sdk])).stdout, /L2 领域处理器 0 个，L3 自带前端目标 0 个/);
    await cli(["add-service", "ping", pack]);
    const { stdout } = await cli(["check", pack, "--sdk", sdk]);
    assert.match(stdout, /L2 领域处理器 1 个，L3 自带前端目标 0 个/);
    const out = path.join(directory, "try-shop.zip");
    await cli(["build", pack, "--sdk", sdk, "--out", out]);
    const { unzip } = await import("../../sdk/domain/lib/zip.mjs");
    const manifest = JSON.parse(
      unzip(readFileSync(out))["manifest.json"].toString("utf8"),
    );
    assert.equal(manifest.format, 2);
    assert.equal(manifest.domain_protocol, 3);
    assert.deepEqual(manifest.requires.handlers, []);
    assert.equal(manifest.requires.host, undefined,
      "building with a newer SDK must not add a Host minor-version requirement");
    // Only the service's bundled module and the generated worker ship; template files do not.
    assert.deepEqual(Object.keys(manifest.files).sort(), ["runtime/worker.mjs", "services/ping/handler.mjs"]);
    // A second build is byte-for-byte the same archive.
    const again = path.join(directory, "again.zip");
    await cli(["build", pack, "--sdk", sdk, "--out", again]);
    assert.ok(
      readFileSync(out).equals(readFileSync(again)),
      "the build is not reproducible",
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("source checkout builds into ignored dist without repacking previous ZIPs", async (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "domain build "));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const pack = path.join(root, "demo package");
  mkdirSync(pack);
  const ignore = path.join(pack, ".gitignore");
  writeFileSync(ignore, "notes/");
  await cli(["init", "daily", pack]);
  assert.equal(readFileSync(ignore, "utf8"), "notes/\n/dist/\nnode_modules/\n");
  // The v3 guide is AGENTS.md; it names the managed build script and its extension point.
  const guide = readFileSync(path.join(pack, "AGENTS.md"), "utf8");
  assert.match(guide, /build\.sh/);
  assert.match(guide, /build\.local\.sh/);
  if (process.platform === "win32") return;
  await run("git", ["init", "-q", pack]);
  await run("git", ["-C", pack, "add", "."]);
  const build = () => run(path.join(pack, "build.sh"), [], {
    cwd: root,
    env: { ...process.env, DEVDESK_SDK: sdk, DEVDESK_PYTHON: python },
  });
  const zip = path.join(pack, "dist/daily-0.1.0.zip");
  const { stdout } = await cli(["build", pack], { cwd: root });
  assert.ok(stdout.includes(zip));
  const first = readFileSync(zip);
  await run("git", ["-C", pack, "check-ignore", "dist/daily-0.1.0.zip"]);
  writeFileSync(path.join(pack, "dist/previous.zip"), "old output");
  await build();
  assert.deepEqual(readFileSync(zip), first);
  await build();
  assert.deepEqual(readFileSync(zip), first);
  const plain = path.join(root, "direct.zip");
  await cli(["build", pack, "--out", plain]);
  assert.deepEqual(readFileSync(plain), first);
});

test("init preserves an existing script, build guide and ignore rule", async (t) => {
  const pack = mkdtempSync(path.join(os.tmpdir(), "sdk-existing-"));
  t.after(() => rmSync(pack, { recursive: true, force: true }));
  const originals = { "build.sh": "custom", "BUILD.md": "docs", ".gitignore": "dist/\n" };
  for (const [name, content] of Object.entries(originals))
    writeFileSync(path.join(pack, name), content);
  const { stdout } = await cli(["init", "sample", pack]);
  const kept = stdout.match(/保留了已有文件 ([^；\n]+)/);
  assert.deepEqual(kept?.[1].split("、").sort(), ["BUILD.md", "build.sh"]);
  assert.equal(readFileSync(path.join(pack, "build.sh"), "utf8"), "custom");
  assert.equal(readFileSync(path.join(pack, "BUILD.md"), "utf8"), "docs");
  // The existing dist rule counts as /dist/; only the missing template rule is appended.
  assert.equal(readFileSync(path.join(pack, ".gitignore"), "utf8"), "dist/\nnode_modules/\n");
  // A kept managed file that differs from the template is reported, not silently accepted.
  await assert.rejects(cli(["check", pack, "--sdk", sdk]), /build\.sh/);
});

test("a tracked nested domain uses the repository dist and preserves root ignores", async (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "sdk-monorepo-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const nested = path.join(root, "plugins", "daily");
  await run("git", ["init", "-q", root]);
  const ignore = path.join(root, ".gitignore");
  writeFileSync(ignore, "/local/");
  await cli(["init", "daily", nested]);
  await run("git", ["-C", root, "add", "."]);
  await cli(["build", nested]);
  assert.ok(existsSync(path.join(root, "dist/daily-0.1.0.zip")));
  assert.equal(existsSync(path.join(nested, "dist")), false);
  assert.equal(readFileSync(ignore, "utf8"), "/local/\n/dist/\n");
  await run("git", ["-C", root, "check-ignore", "dist/daily-0.1.0.zip"]);
});

test("check refuses a domain tool that names a handler the package does not register", async () => {
  const directory = mkdtempSync(path.join(os.tmpdir(), "devdesk-sdk-test-"));
  try {
    const pack = path.join(directory, "try-shop");
    await cli(["init", "try-shop", pack]);
    await cli(["add-service", "ping", pack]);
    mkdirSync(path.join(pack, "catalog", "tools"), { recursive: true });
    const manifest = path.join(pack, "catalog", "manifest.json");
    writeFileSync(
      manifest,
      `${JSON.stringify(
        {
          schema_version: 1,
          bundle_version: "try-shop-1",
          types: { tool: ["tools/try-shop.validate-v1.json"] },
          defaults: "defaults.json",
        },
        null,
        2,
      )}\n`,
    );
    writeFileSync(path.join(pack, "catalog", "defaults.json"), "{}\n");
    // The tool names the package's namespace but a handler no service registers.
    const tool = (handler) => writeFileSync(
      path.join(pack, "catalog", "tools", "try-shop.validate-v1.json"),
      `${JSON.stringify(
        {
          type: "tool",
          identity: "try-shop.validate",
          revision: 1,
          name: "Validate",
          scope: "global",
          data: {
            qualified_name: "try-shop.validate",
            implementation: "domain",
            handler,
            input_schema: { type: "object" },
            output_schema: { type: "object" },
          },
        },
        null,
        2,
      )}\n`,
    );
    tool("try-shop.missing");
    await assert.rejects(
      cli(["check", pack, "--sdk", sdk]),
      /try-shop\.validate:1 需要本包命名空间下的名称和本包注册的处理器/,
    );
    // Naming the handler the ping service registers makes the package pass.
    const service = JSON.parse(readFileSync(path.join(pack, "services", "ping", "service.json"), "utf8"));
    tool(service.handler);
    await cli(["check", pack, "--sdk", sdk]);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("check requires every selector of a package's styles to carry its declared prefix", async () => {
  const directory = mkdtempSync(path.join(os.tmpdir(), "devdesk-sdk-test-"));
  try {
    const pack = path.join(directory, "styled-shop");
    await cli(["init", "styled-shop", pack]);
    mkdirSync(path.join(pack, "ui", "web"), { recursive: true });
    writeFileSync(
      path.join(pack, "ui", "web", "shop.mjs"),
      "export const Counter = () => null;\n",
    );
    writeFileSync(
      path.join(pack, "ui", "contributions.json"),
      `${JSON.stringify(
        [
          {
            id: "styled-shop.counter",
            title: "Counter",
            kind: "page",
            context: "project",
            query: "query.nothing",
            inputs: [],
            fields: [],
          },
        ],
        null,
        2,
      )}\n`,
    );
    const domain = path.join(pack, "domain.json");
    const declared = JSON.parse(readFileSync(domain, "utf8"));
    const styled = {
      ...declared,
      ui: {
        contributions: "ui/contributions.json",
        style_prefix: "shop-",
        targets: [
          {
            renderer: "web.react",
            sdk: 1,
            styles: ["ui/web/shop.css"],
            bindings: [
              {
                contribution: "styled-shop.counter",
                entry: "ui/web/shop.mjs",
                export: "Counter",
              },
            ],
          },
        ],
      },
    };
    const write = (value) =>
      writeFileSync(domain, `${JSON.stringify(value, null, 2)}\n`);
    const stylesheet = path.join(pack, "ui", "web", "shop.css");
    write(styled);
    writeFileSync(
      stylesheet,
      ".shop-counter > button { color: red; }\n@media (max-width: 1px) { .shop-counter, .plain { gap: 0; } }\n",
    );
    // The second selector of a rule is checked as strictly as the first.
    await assert.rejects(
      cli(["check", pack, "--sdk", sdk]),
      /选择器不带前缀 shop-：.plain/,
    );
    // Without the prefix declared, styles are refused outright.
    const { style_prefix, ...unprefixed } = styled.ui;
    write({ ...styled, ui: unprefixed });
    await assert.rejects(cli(["check", pack, "--sdk", sdk]), /ui.style_prefix/);
    // A shared class is allowed next to the package's own; the own one must be there.
    write(styled);
    writeFileSync(stylesheet, ".panel .shop-counter { gap: 0; }\n");
    const check = ["check", pack, "--sdk", sdk];
    assert.match((await cli(check)).stdout, /L2 领域处理器 0 个，L3 自带前端目标 1 个/);
    const headless = await cli([...check, "--no-ui"]);
    assert.match(headless.stdout, /L2 领域处理器 0 个，L3 自带前端目标 0 个/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("build preserves catalog subdirectory layout under configurations/", async () => {
  const directory = mkdtempSync(path.join(os.tmpdir(), "devdesk-sdk-test-"));
  try {
    const pack = path.join(directory, "nested-shop");
    await cli(["init", "nested-shop", pack]);
    mkdirSync(path.join(pack, "catalog", "roles"), { recursive: true });
    mkdirSync(path.join(pack, "catalog", "permissions", "profiles"), {
      recursive: true,
    });
    writeFileSync(
      path.join(pack, "catalog", "roles", "reviewer.md"),
      "# 审核员\n\n负责订单复核。\n",
    );
    writeFileSync(
      path.join(pack, "catalog", "roles", "builtin-role-reviewer-v1.json"),
      `${JSON.stringify(
        {
          type: "role",
          identity: "nested-shop.role-reviewer",
          revision: 1,
          name: "Reviewer",
          scope: "global",
          data: { instructions_file: "reviewer.md" },
        },
        null,
        2,
      )}\n`,
    );
    writeFileSync(
      path.join(
        pack,
        "catalog",
        "permissions",
        "profiles",
        "nested-shop.permission-read-v1.json",
      ),
      `${JSON.stringify(
        {
          type: "permission_profile",
          identity: "nested-shop.permission-read",
          revision: 1,
          name: "Read Only",
          scope: "global",
          data: {
            schema_version: 1,
            layer: "harness",
            rules: [],
          },
        },
        null,
        2,
      )}\n`,
    );
    writeFileSync(
      path.join(pack, "catalog", "defaults.json"),
      "{}\n",
    );
    writeFileSync(
      path.join(pack, "catalog", "manifest.json"),
      `${JSON.stringify(
        {
          schema_version: 1,
          bundle_version: "nested-shop-1",
          types: {
            role: ["roles/builtin-role-reviewer-v1.json"],
            permission_profile: [
              "permissions/profiles/nested-shop.permission-read-v1.json",
            ],
          },
          defaults: "defaults.json",
        },
        null,
        2,
      )}\n`,
    );
    const out = path.join(directory, "nested-shop.zip");
    await cli(["build", pack, "--sdk", sdk, "--out", out]);
    const { unzip } = await import("../../sdk/domain/lib/zip.mjs");
    const files = unzip(readFileSync(out));
    const bundle = JSON.parse(files["configurations/manifest.json"].toString("utf8"));
    assert.deepEqual(bundle.types.role, [
      "roles/nested-shop.role-reviewer-v1.json",
    ]);
    assert.deepEqual(bundle.types.permission_profile, [
      "permissions/profiles/nested-shop.permission-read-v1.json",
    ]);
    assert.ok(
      "configurations/roles/nested-shop.role-reviewer-v1.json" in files,
    );
    assert.ok(
      "configurations/permissions/profiles/nested-shop.permission-read-v1.json" in
        files,
    );
    const role = JSON.parse(
      files["configurations/roles/nested-shop.role-reviewer-v1.json"].toString(
        "utf8",
      ),
    );
    assert.match(role.data.instructions, /负责订单复核/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

async function wasmPackage(t) {
  const directory = mkdtempSync(path.join(os.tmpdir(), "devdesk-wasm-sdk-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const pack = path.join(directory, "native-worker");
  await cli(["init", "native-worker", pack, "--runtime", "wasm"]);
  return { directory, pack, entry: path.join(pack, "runtime", "worker.wasm") };
}

test("WASM init, check, test and build exercise the same ABI", async (t) => {
  const { directory, pack, entry } = await wasmPackage(t);
  await cli(["check", pack]);
  const tested = await cli(["test", pack]);
  assert.match(tested.stdout, /test PASS — native-worker/);
  const out = path.join(directory, "worker.zip");
  await cli(["build", pack, "--out", out]);
  const { unzip } = await import("../../sdk/domain/lib/zip.mjs");
  const archive = unzip(readFileSync(out));
  const manifest = JSON.parse(archive["manifest.json"].toString("utf8"));
  assert.equal(manifest.runtime.entry, "runtime/worker.wasm");
  assert.ok(archive[manifest.runtime.entry]);
  for (const file of ["Cargo.toml", "src/lib.rs", "Cargo.lock"])
    assert.equal(archive[file], undefined);
  const request = {
    jsonrpc: "2.0",
    id: 'ping " 你好',
    method: "invoke",
    params: {
      handler: "native-worker.wrong",
      input: { method: "describe", handler: "native-worker.ping" },
    },
  };
  const bytes = readFileSync(entry);
  assert.equal(invokeWasm(bytes, request).error.code, -32601);
  request.params.handler = "native-worker.ping";
  assert.deepEqual(invokeWasm(bytes, request), {
    jsonrpc: "2.0",
    id: request.id,
    result: { pong: "native-worker.ping" },
  });
});

test("check refuses malformed WASM magic", async (t) => {
  const { pack, entry } = await wasmPackage(t);
  writeFileSync(entry, "not a module");
  await assert.rejects(cli(["check", pack]), /WASM magic/);
});

test("check refuses WASI modules", async (t) => {
  const { pack, entry } = await wasmPackage(t);
  const moduleName = Buffer.from("wasi_snapshot_preview1");
  const functionName = Buffer.from("proc_exit");
  const entryImport = Buffer.concat([
    Buffer.from([1, moduleName.length]),
    moduleName,
    Buffer.from([functionName.length]),
    functionName,
    Buffer.from([0, 0]),
  ]);
  writeFileSync(
    entry,
    Buffer.concat([
      Buffer.from([0, 97, 115, 109, 1, 0, 0, 0]),
      Buffer.from([1, 5, 1, 96, 1, 127, 0]),
      Buffer.from([2, entryImport.length]),
      entryImport,
    ]),
  );
  await assert.rejects(cli(["check", pack]), /禁止任何导入/);
});

test("check refuses a valid module without the ABI exports", async (t) => {
  const { pack, entry } = await wasmPackage(t);
  writeFileSync(entry, Buffer.from([0, 97, 115, 109, 1, 0, 0, 0]));
  await assert.rejects(cli(["check", pack]), /缺少 memory 导出/);
});

test("test refuses a describe handler set different from the manifest", async (t) => {
  const { pack, entry } = await wasmPackage(t);
  const { scaffoldWasm } =
    await import("../../sdk/domain/lib/wasm-scaffold.mjs");
  writeFileSync(entry, scaffoldWasm("native-worker.different"));
  await assert.rejects(cli(["test", pack]), /处理器与 domain.json 不符/);
});

test("WASM invocation requires the same function signatures as wasmi", () => {
  const bytes = Buffer.concat([
    Buffer.from([0, 97, 115, 109, 1, 0, 0, 0]),
    // devdesk_alloc has no parameters. The ABI requires a single i32 length.
    Buffer.from([1, 11, 2, 96, 0, 1, 127, 96, 2, 127, 127, 1, 126]),
    Buffer.from([3, 3, 2, 0, 1, 5, 3, 1, 0, 1]),
    Buffer.from([7, 43, 3, 6]),
    Buffer.from("memory"),
    Buffer.from([2, 0, 13]),
    Buffer.from("devdesk_alloc"),
    Buffer.from([0, 0, 14]),
    Buffer.from("devdesk_handle"),
    Buffer.from([0, 1]),
    Buffer.from([10, 11, 2, 4, 0, 65, 0, 11, 4, 0, 66, 0, 11]),
  ]);
  assert.throws(
    () =>
      invokeWasm(bytes, {
        jsonrpc: "2.0",
        id: "type-check",
        method: "describe",
      }),
    /WASM ABI v1 函数签名无效/,
  );
});

test("confirmed discussion compiles only the requested scope, version and dependency order", async () => {
  const params = { id: "discussion", project_id: "project" };
  const basis = {
    project_id: params.project_id,
    rules: {
      draft: {
        goal: "发布审核",
        rules: [
          { accept: "主编签署", delivery: "receipt", id: "publish", needs: ["review"], object: "brief" },
          { accept: "署名完整", delivery: "report", id: "review", needs: [], object: "brief" },
        ],
      },
      issues: [],
      order: ["review", "publish"],
      version: 1,
    },
    session_id: params.id,
  };
  const hash = () => createHash("sha256").update(JSON.stringify(basis)).digest("hex");
  const digest = hash();
  const view = { basis, confirmation: { subject_id: "editor" }, digest };
  const model = discussionModel(view, params, digest);
  const files = compileDomainModel(model, {});
  assert.deepEqual(Object.keys(model.deliveries), ["review", "publish"]);
  assert.deepEqual(Object.keys(files.get("catalog/manifest.json").types), ["spec", "delivery_type"]);
  assert.equal(files.get("catalog/spec/spec.publish-v1.json").data.body, "主编签署");
  assert.throws(() => discussionModel({ ...view, confirmation: null }, params, digest));
  assert.throws(() => discussionModel(view, { id: params.id }, digest));
  assert.throws(() => discussionModel(view, { ...params, project_id: "another" }, digest));
  assert.throws(() => discussionModel(view, params, "stale"));
  basis.rules.order.reverse();
  assert.throws(() => discussionModel(view, params, digest), /摘要/);
  assert.throws(() => discussionModel({ ...view, digest: hash() }, params, hash()), /前置/);
  await assert.rejects(cli(["compile-rules", params.id, "--url", "http://127.0.0.1:1",
    "--project", params.project_id, "--global", "--digest", digest, "--out", "invalid"]), /只选/);
});

test("typed domain contracts reject unit errors, impossible states and unmatched branches before emission", async () => {
  const source = JSON.parse(readFileSync(path.join(repo, "tests/fixtures/domain-models/editorial.json")));
  const entity = source.entities.manuscript;
  source.entities.topic = { name: "Topic", fields: { title: "string" } };
  entity.relations.topic = { target: "topic", min: 1, max: 1 };
  entity.fields.cost = { type: "integer", minimum: 0, unit: "cents" };
  source.deliveries["submitted-manuscript"].fields.cost = { ...entity.fields.cost };
  entity.fields.status = { type: "string", enum: ["new", "accepted"] };
  entity.lifecycle = { field: "status", initial: "new", transitions: { new: ["accepted"] } };
  const steps = source.workflows.approve.steps;
  const second = { id: "copy", name: "Copy", operation: "capture", output: "review-receipt",
    arguments: { receipt: { step: "review", pointer: "/operation_id" } }, after: ["review"] };
  steps.push(second);
  const root = mkdtempSync(path.join(os.tmpdir(), "model-check-"));
  try {
    const model = path.join(root, "domain-model.json");
    const compile = (name) => {
      writeFileSync(model, JSON.stringify(source));
      return cli(["compile-model", model, "--out", path.join(root, name)]);
    };
    await compile("ok");
    const data = JSON.parse(readFileSync(path.join(root, "ok/configurations/entity-types/model.json")));
    assert.equal(data["editorial-review.manuscript:1"].relations.topic.min_items, 1);
    assert.equal(data["editorial-review.manuscript:1"].schema["x-devdesk-lifecycle"].initial, "new");
    entity.fields.cost.unit = "euros";
    await assert.rejects(compile("unit"), /approve\/manuscript\/cost/);
    assert(!existsSync(path.join(root, "unit")));
    entity.fields.cost.unit = "cents";
    entity.lifecycle.transitions.accepted = ["new"];
    await assert.rejects(compile("cycle"), /无界循环/);
    delete entity.lifecycle.transitions.accepted;
    steps[0].when = { exists: { input: "manuscript", pointer: "/title" } };
    await assert.rejects(compile("branch"), /分支/);
    second.when = steps[0].when;
    await compile("guarded");
    entity.relations.topic.min = 2;
    await assert.rejects(compile("bound"), /基数/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("team generation binds planner, specialists and a pure worker reproducibly", async () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "team-sdk-"));
  try {
    const model = path.join(repo, "tests/fixtures/domain-models/production.json");
    async function build(name) {
      const dir = path.join(root, name);
      await cli(["compile-model", model, "--out", dir]);
      assert.ok(existsSync(path.join(dir, "BUILD.md")));
      assert.equal(readFileSync(path.join(dir, ".gitignore"), "utf8"), "/dist/\n");
      if (process.platform !== "win32")
        assert.ok(statSync(path.join(dir, "build.sh")).mode & 0o100);
      const zip = dir + ".zip";
      await cli(["build", dir, "--out", zip]);
      return readFileSync(zip);
    }
    const [a, b] = await Promise.all([build("one"), build("two")]);
    assert.deepEqual(a, b);
    const dir = path.join(root, "one");
    await cli(["test", dir]);
    const { handlers } = await import(path.join(dir, "runtime/worker.mjs"));
    const verifyReceipt = handlers["production.verify.print.review"];
    const proof = {contract:"review", operation:"$confirmation", facts:{output:{
      step:"review", result:{ready:true}, input_digest:"input",output_digest:"receipt",execution_id:"one"}}};
    assert.equal(verifyReceipt(proof).allowed, true);
    proof.facts.output.result.ready=false;
    assert.equal(verifyReceipt(proof).allowed, false);
    assert.equal(verifyReceipt({}).allowed, false);
    const seal = handlers["production.seal"];
    assert.deepEqual(seal({ title: "Title", ready: true }), { title: "Title" });
    assert.throws(() => seal({ title: "Title", ready: false }), /ready/);
    const data = JSON.parse(readFileSync(model));
    const source = path.join(root, "bad.json");
    const invalid = path.join(root, "invalid");
    const verify = async pattern => {
      writeFileSync(source, JSON.stringify(data));
      await assert.rejects(cli(["compile-model", source, "--out", invalid]), pattern);
      assert.equal(existsSync(invalid), false);
    };
    const first = data.workflows.print.steps[0];
    first.role = "writer";
    await verify(/角色未绑定/);
    delete first.role;
    first.workflow = "print";
    await verify(/循环/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("three-way regeneration keeps selected skills and refuses stale or unreviewed gate changes", async () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "domain-merge-"));
  try {
    const base = path.join(repo, "tests/fixtures/domain-models/production.json");
    const team = JSON.parse(readFileSync(base));
    const incoming = structuredClone(team);
    team.skills.proof.body = "已采用的核对方法";
    incoming.domain = { ...incoming.domain, version: "1.1.0", revision: 2 };
    incoming.roles.editor += " 核对版次。";
    function save(name, model) {
      const file = path.join(root, name + ".json");
      writeFileSync(file, JSON.stringify(model));
      return file;
    }
    const target = path.join(root, "out");
    function build(decisions) {
      return cli(["compile-model", save("incoming", incoming), "--base-model", base,
        "--adopted-model", save("team",team), "--out", target,
        ...(decisions ? ["--decisions",save("decisions",decisions)] : [])]);
    }
    const original = incoming.skills.proof.body;
    incoming.skills.proof.body = "业务方也改了同一项";
    await assert.rejects(build(), /双方修改/);
    incoming.skills.proof.body = original;
    delete incoming.workflows.print.steps[0].approval;
    let decision;
    await assert.rejects(build(), error => {
      const [item] = JSON.parse(error.stderr.split("需要逐项决定 ")[1]);
      assert.equal(item.path, "/workflows/print/steps/review/approval");
      decision = { [item.path]: { digest:item.digest, choose:"team", reason:"保留必审步骤" } };
      return true;
    });
    const stale = structuredClone(decision);
    Object.values(stale)[0].digest = "stale";
    await assert.rejects(build(stale), /逐项决定/);
    assert.equal(existsSync(target), false);
    await build(decision);
    const merged = JSON.parse(readFileSync(path.join(target, ".model.json")));
    assert.deepEqual(merged.skills, team.skills);
    assert.deepEqual(merged.roles, incoming.roles);
    assert.equal(merged.workflows.print.steps[0].approval, "human");
    const skill = JSON.parse(readFileSync(path.join(target,"catalog/skill/skill.proof-v2.json")));
    assert.equal(skill.data.body, team.skills.proof.body);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Agent RSI inherits without source changes and validates a single explicit delegation", async () => {
  const { validateAgentRsi } = await import("../../sdk/domain/lib/package.mjs");
  const agent = {
    type: "agent",
    identity: "example.worker",
    revision: 1,
    role_ref: "example.role:1",
    capability_ref: "example.normal:1",
    data: {},
  };
  const cap = {
    type: "capability",
    identity: "example.improve",
    revision: 1,
    data: { improvement: { schema_version: 1, targets: ["skill"] } },
  };
  const helper = {
    ...agent,
    identity: "example.helper",
    capability_ref: "example.improve:1",
  };
  const custom = {
    ...agent,
    rsi_agent_ref: "example.helper:1",
    data: { rsi: { mode: "custom" } },
  };
  const disabled = { ...agent, data: { rsi: { mode: "disabled" } } };
  const snapshot = JSON.stringify(agent);
  validateAgentRsi([agent]);
  assert.equal(JSON.stringify(agent), snapshot);
  validateAgentRsi([disabled]);
  validateAgentRsi([custom, helper, cap]);
  validateAgentRsi([
    { ...custom, data: { rsi: { mode: "custom", runtime: "delegate" } } },
    helper,
    cap,
  ]);
  for (const rows of [
    [{ ...agent, data: custom.data }],
    [{ ...disabled, rsi_agent_ref: custom.rsi_agent_ref }],
    [{ ...custom, rsi_agent_ref: "example.worker:1" }],
    [custom, { ...helper, role_ref: "example.other:1" }],
    [custom, { ...helper, data: disabled.data }],
    [custom, helper, { ...cap, data: {} }],
  ])
    assert.throws(() => validateAgentRsi(rows));
});

test("latest shipped agents inherit kernel RSI without an improvement-only capability", async (t) => {
  const { validateAgentRsi } = await import("../../sdk/domain/lib/package.mjs");
  for (const directory of [
    "kernel/core",
    "plugins/software-development/catalog",
    "plugins/domain-onboarding/catalog",
  ]) {
    const read = (name) =>
      JSON.parse(readFileSync(path.resolve(repo, directory, name), "utf8"));
    const manifest = read("manifest.json");
    const rows = Object.values(manifest.types).flat().map(read);
    validateAgentRsi(rows);
    const latest = new Map();
    for (const r of rows.filter((x) => x.type === "agent")) {
      if ((latest.get(r.identity)?.revision ?? 0) < r.revision)
        latest.set(r.identity, r);
    }
    t.diagnostic(directory + " latest agents " + latest.size);
    assert.ok(latest.size > 0);
    for (const agent of latest.values())
      assert.equal(agent.data.rsi?.mode ?? "inherit", "inherit");
  }
});

 test("capability negotiation tolerates different Host release labels", () => {
  const catalog = { host_version: "0.1.0", platform_handlers: ["tool.read"], extensions: [], rpc: ["query.read"] };
  assert.deepEqual(negotiate(catalog, { host: "999.0.0", handlers: ["tool.read"], rpc: ["query.read"] }), []);
  assert.match(negotiate(catalog, { host: "0.0.1", handlers: ["tool.missing"] })[0], /tool.missing/);
});

test("model reconciliation accepts a new configuration revision within one package release", () => {
  const base = { domain: { id: "minor-independent", version: "1.2.3", revision: 1 } };
  const incoming = { domain: { ...base.domain, revision: 2 } };
  assert.deepEqual(reconcile(base, structuredClone(base), incoming).model, incoming);
  assert.throws(() => reconcile(base, base, base), /基线/);
});
