// The SDK artifact's command line tool: the usage index it computes matches what the kernel
// catalogs store, and init, check and build produce what the Host installs.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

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
    await cli(["check", pack, "--sdk", sdk]);
    const out = path.join(directory, "try-shop.zip");
    await cli(["build", pack, "--sdk", sdk, "--out", out]);
    const { unzip } = await import("../../sdk/domain/lib/zip.mjs");
    const manifest = JSON.parse(
      unzip(readFileSync(out))["manifest.json"].toString("utf8"),
    );
    assert.equal(manifest.format, 2);
    assert.equal(manifest.domain_protocol, 2);
    assert.deepEqual(manifest.requires.handlers, []);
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

test("check refuses a domain tool that names a handler the package does not register", async () => {
  const directory = mkdtempSync(path.join(os.tmpdir(), "devdesk-sdk-test-"));
  try {
    const pack = path.join(directory, "try-shop");
    await cli(["init", "try-shop", pack]);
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
    // The tool names the package's namespace but a handler its worker does not register.
    writeFileSync(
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
            handler: "try-shop.missing",
            input_schema: { type: "object" },
            output_schema: { type: "object" },
          },
        },
        null,
        2,
      )}\n`,
    );
    await assert.rejects(
      cli(["check", pack, "--sdk", sdk]),
      /try-shop\.validate:1 需要本包命名空间下的名称和本包注册的处理器/,
    );
    // Registering the handler makes the package pass.
    const domain = path.join(pack, "domain.json");
    const declared = JSON.parse(readFileSync(domain, "utf8"));
    declared.runtime.handlers["try-shop.missing"] = {
      input_schema: { type: "object" },
      output_schema: { type: "object" },
    };
    writeFileSync(domain, `${JSON.stringify(declared, null, 2)}\n`);
    writeFileSync(
      path.join(pack, "runtime", "worker.mjs"),
      `export const handlers = {\n  "try-shop.ping": () => ({ pong: 1 }),\n  "try-shop.missing": () => ({ allowed: true }),\n};\n`,
    );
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
    await cli(["check", pack, "--sdk", sdk]);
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
