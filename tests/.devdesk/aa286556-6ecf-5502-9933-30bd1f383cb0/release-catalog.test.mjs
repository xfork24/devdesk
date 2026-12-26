import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createRequire, registerHooks } from "node:module";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import test from "node:test";

const entry = new URL("../../entrypoints/domain_release.mjs", import.meta.url);
const root = new URL("../../../", import.meta.url);
const require = createRequire(import.meta.url);
const policy = "permissions/backends/docker";
const domain = "plugins/software-development";
const endOfCatalogChecks = new Error("Reached the next, native workbench phase");
let runCommand;

// Replace only I/O outside the catalog check. The release entrypoint owns all
// validation and receives the synthetic CLI JSON as ordinary stdout.
export function execFile(command, args, options, callback) {
  const done = typeof options === "function" ? options : callback;
  runCommand(command, args).then(
    (stdout) => done(null, { stdout, stderr: "" }),
    (error) => done(error),
  );
}

export function spawn() {
  throw new Error("Catalog tests must finish before a native Host starts");
}

export function createReleaseRequire(path) {
  const releaseRequire = createRequire(path);
  return (specifier) => specifier === "playwright" ? {} : releaseRequire(specifier);
}

async function checkCatalog(packaged, cliDetail, cliLight) {
  const release = await mkdtemp(join(tmpdir(), "devdesk-catalog-input-"));
  const argv = process.argv;
  const catalogCalls = [];
  const script = new URL(entry);
  script.searchParams.set("fixture", basename(release));
  const shim = import.meta.url;
  const modules = new Map([
    ["node:child_process", `export { execFile, spawn } from ${JSON.stringify(shim)};`],
    ["node:module", `export { createReleaseRequire as createRequire } from ${JSON.stringify(shim)};`],
  ]);
  const hooks = registerHooks({
    resolve(specifier, context, nextResolve) {
      if (context.parentURL === script.href && modules.has(specifier)) {
        return { url: `data:text/javascript,${encodeURIComponent(modules.get(specifier))}`, shortCircuit: true };
      }
      return nextResolve(specifier, context);
    },
  });
  try {
    const hostVersion = (await readFile(new URL("Cargo.toml", root), "utf8"))
      .match(/\[workspace\.package\][\s\S]*?^version\s*=\s*"([^"]+)"/m)?.[1];
    if (!hostVersion) throw new Error("Fixture could not read the workspace package version");
    const webName = `devdesk-core-web-${require("../../../web/package.json").version}`;
    const sdkName = `devdesk-domain-sdk-${require("../../../sdk/domain/package.json").version}`;
    const hostName = `devdesk-core-host-${hostVersion}-fixture`;
    const fixtureVersion = require("../../../plugins/software-development/domain.json").version;
    const products = {
      "software-development": { version: fixtureVersion },
      "domain-onboarding": { version: fixtureVersion },
    };
    const filenames = [
      ...[hostName, webName, sdkName].map((name) => name + ".tar.gz"),
      ...Object.keys(products).map((name) => `${name}-${fixtureVersion}.zip`),
    ];
    for (const filename of filenames) {
      await writeFile(join(release, filename), filename);
      await writeFile(join(release, filename + ".sha256"), createHash("sha256").update(filename).digest("hex"));
    }

    runCommand = async (command, args) => {
      if (command === "python3" && args[0].endsWith(`/${domain}/build.py`) && args[1] === "--version") {
        return fixtureVersion;
      }
      if (command === "python3" && args[0].endsWith("/scripts/release/domains.py") && args[1] === "verify") {
        return JSON.stringify(products);
      }
      if (command === "python3" && args[0] === "-c" && args.at(-1).endsWith("/software-development-current.zip")) {
        return fixtureVersion;
      }
      if (command === "python3" && args[0].endsWith("/tests/fixtures/domain-packages/build.py")) {
        throw endOfCatalogChecks;
      }
      if (command === "tar" && args[0] === "-xzf" && args[2] === "-C") {
        const name = basename(args[1], ".tar.gz");
        const directory = join(args[3], name);
        if (name === hostName) {
          await mkdir(directory);
          await writeFile(join(directory, "devdesk-host"), "");
          await copyFile(new URL(`${policy}/upstream/LICENSE.moby`, root), join(directory, "LICENSE.moby"));
        } else if (name === webName) {
          await mkdir(join(directory, "sdk/sdk"), { recursive: true });
          await mkdir(join(directory, "sdk/kit"));
          for (const file of ["sdk/domain-sdk.d.ts", "kit/kit-main.d.ts", "domain-contributions.schema.json"]) {
            await writeFile(join(directory, "sdk", file), "");
          }
        } else if (name === sdkName) {
          await mkdir(join(directory, "web/sdk"), { recursive: true });
          await mkdir(join(directory, "web/kit"));
          await writeFile(join(directory, "web/sdk/domain-sdk.d.ts"), "");
          await writeFile(join(directory, "web/kit/kit-main.d.ts"), "");
          await writeFile(join(directory, "catalog.json"), JSON.stringify(packaged));
        } else {
          throw new Error(`Unexpected archive: ${name}`);
        }
        return "";
      }
      if (basename(command) === "devdesk-host") {
        if (args[0] === "--version") return `devdesk-host ${hostVersion}\n`;
        if (args[0] === "sandbox-policy" && args[1] === "--print") {
          return readFile(new URL(`${policy}/apparmor/devdesk-harness-v1.apparmor`, root), "utf8");
        }
        if (args[0] === "capabilities" && args[1] === "--describe") {
          catalogCalls.push(args[1]);
          return JSON.stringify(cliDetail);
        }
        if (args[0] === "capabilities" && args[1] === "--print") {
          catalogCalls.push(args[1]);
          return JSON.stringify(cliLight);
        }
      }
      throw new Error(`Unexpected fixture command: ${command} ${args[0]}`);
    };

    process.argv = [argv[0], script.pathname, release];
    try {
      await import(script.href);
    } catch (error) {
      if (error === endOfCatalogChecks) return { accepted: true, catalogCalls };
      if (error.code === "ERR_ASSERTION" && catalogCalls.length) return { accepted: false, error, catalogCalls };
      throw error;
    }
    throw new Error("The catalog fixture did not reach the native workbench boundary");
  } finally {
    hooks.deregister();
    process.argv = argv;
    await rm(release, { recursive: true, force: true });
  }
}

const rpc = ["query.workflow_improvement", "workflow.improvement.configure"];
const light = {
  host_version: "1.0.0",
  domain_protocol: 1,
  package_format: 3,
  platform_handlers: ["test.handler:1"],
  core_inputs: [],
  extensions: [],
  rpc,
};
const detailed = {
  ...light,
  discovery: {
    schema_version: 1,
    handlers: { "test.handler:1": { layer: "L0" } },
    rpc: Object.fromEntries(rpc.map((method) => [method, { layer: "L0", scope: "explicit" }])),
  },
  agent_improvement: { schema_version: 1, targets: ["workflow", "skill", "platform"] },
};

test("AC-3/AC-5 workbench accepts matching details and a compatible lightweight CLI catalog", async () => {
  const result = await checkCatalog(detailed, detailed, light);
  assert.ok(result.catalogCalls.includes("--describe") && result.catalogCalls.includes("--print"));
  assert.equal(result.accepted, true, result.error?.message);
});

test("AC-3 workbench rejects a difference between SDK and CLI details", async () => {
  const result = await checkCatalog(detailed, { ...detailed, package_format: 99 }, light);
  assert.equal(result.accepted, false);
  assert.equal(result.error.actual.package_format, 3);
  assert.equal(result.error.expected.package_format, 99);
});

test("AC-5 workbench rejects a leaked improvement descriptor in the lightweight CLI catalog", async () => {
  const result = await checkCatalog(detailed, detailed, {
    ...light, agent_improvement: detailed.agent_improvement,
  });
  assert.ok(result.catalogCalls.includes("--print"));
  assert.equal(result.accepted, false, "Workbench accepted a detailed-only key in --print");
});
