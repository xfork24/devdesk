import { sessionBody } from "../support/host-session.mjs";
// Exercise the published archives from a clean working directory. A directory
// containing the previous artifacts enables the independent Host and Web upgrades.
import assert from "node:assert/strict";
import { execFile as call, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { access, mkdir, mkdtemp, readFile, readdir, realpath, rename, rm, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { promisify } from "node:util";

const execFile = promisify(call);
const root = fileURLToPath(new URL("../..", import.meta.url));
const require = createRequire(path.join(root, "web/package.json"));
const hostVersion = (await readFile(path.join(root, "Cargo.toml"), "utf8"))
  .match(/\[workspace\.package\][\s\S]*?^version\s*=\s*"([^"]+)"/m)?.[1];
assert(hostVersion, "Workspace package version is missing");
const webVersion = require(path.join(root, "web/package.json")).version;
const { chromium } = require("playwright");
const [releaseDir, baselineDir] = process.argv.slice(2).map((dir) => path.resolve(dir));
assert(releaseDir, "Pass a directory containing the release archives");
const temp = await mkdtemp(path.join(os.tmpdir(), "devdesk-domain-release-"));
const data = path.join(temp, "data");
const pythonClient = path.join(root, "tests/entrypoints/domain_client.py");
const domainVersion = (await execFile("python3", [
  path.join(root, "plugins/software-development/build.py"), "--version",
])).stdout.trim();
const candidate = path.join(releaseDir, `software-development-${domainVersion}.zip`);
const {stdout: releaseSet} = await execFile("python3", [
  path.join(root, "scripts/release/domains.py"), "verify", releaseDir,
]);
const products = JSON.parse(releaseSet);
const archives = Object.entries(products).map(([id, {version}]) =>
  path.join(releaseDir, id + "-" + version + ".zip"));
assert.deepEqual(Object.keys(products).sort(), ["domain-onboarding", "software-development"]);
const sdkVersion = require(path.join(root, "sdk/domain/package.json")).version;
const sdkName = `devdesk-domain-sdk-${sdkVersion}`;
const baselineFixture = path.join(root, "tests/fixtures/domain-packages", "software-development-current.zip");
const fixtureVersion = (await execFile("python3", ["-c",
  "import json,sys,zipfile;print(json.loads(zipfile.ZipFile(sys.argv[1]).read('manifest.json'))['version'])",
  baselineFixture])).stdout.trim();
const legacyVersion = fixtureVersion === domainVersion ? `${domainVersion}-release-baseline` : fixtureVersion;
const legacy = path.join(temp, "software-baseline.zip");
const manuscript = path.join(temp, "manuscript.zip");
const incompatible = path.join(temp, "unsupported.zip");
const repository = path.join(temp, "repository");
const digest = (body) => createHash("sha256").update(body).digest("hex");
const pass = [];
let browser;

async function bytes(zip) {
  return readFile(zip);
}

async function extract(artifacts, cwd, verify) {
  const filenames = await readdir(artifacts);
  const hostPrefix = verify ? `devdesk-core-host-${hostVersion}-` : "devdesk-core-host-";
  const hosts = filenames.filter((file) =>
    file.startsWith(hostPrefix) && file.endsWith(".tar.gz") && !/-(speed|symbols)\.tar\.gz$/.test(file));
  assert.equal(hosts.length, 1, "Expected one Host archive for the current machine");
  const webArchives = filenames.filter((file) => verify
    ? file === `devdesk-core-web-${webVersion}.tar.gz`
    : /^devdesk-core-web(?:-.*)?\.tar\.gz$/.test(file));
  assert.equal(webArchives.length, 1, "Expected one Web Core archive");
  const [web] = webArchives;
  const releaseOnly = verify
    ? [...archives.map((file) => path.basename(file)), `${sdkName}.tar.gz`]
    : [];
  for (const name of [...hosts, web, ...releaseOnly]) {
    if (verify) {
      const expected = (await readFile(path.join(artifacts, name + ".sha256"), "utf8")).split(/\s/)[0];
      assert.equal(digest(await readFile(path.join(artifacts, name))), expected, name);
    }
    if (name.endsWith(".tar.gz")) {
      await execFile("tar", ["-xzf", path.join(artifacts, name), "-C", cwd]);
    }
  }
  const hostDir = path.join(cwd, hosts[0].replace(/\.tar\.gz$/, ""));
  const host = path.join(hostDir, "devdesk-host");
  if (verify) {
    const release = ["platform-release.mjs", "source-client.mjs", "source-host.mjs", "source-inspect.mjs"];
    // Operators use these files relative to the extracted Host. Check the
    // complete tree, including unexpected files and missing migrations.
    const { stdout: tracked } = await execFile("git", [
      "ls-files", "-z", "--", "scripts/domain", "sql/runtime", "schemas/runtime-deployment.schema.json",
    ], { cwd: root });
    const tools = tracked.split("\0").filter(Boolean);
    const expected = new Set(["LICENSE.moby", "devdesk-host", ...release, ...tools]);
    for (const file of tools) {
      for (let dir = path.dirname(file); dir !== "."; dir = path.dirname(dir)) expected.add(dir);
      assert.equal(digest(await readFile(path.join(hostDir, file))),
        digest(await readFile(path.join(root, file))), file);
    }
    assert.deepEqual((await readdir(hostDir, { recursive: true })).sort(), [...expected].sort());
    for (const file of release) {
      assert.equal(digest(await readFile(path.join(hostDir, file))),
        digest(await readFile(path.join(root, "scripts/release", file))), file);
    }
    const assets = path.join(root, "permissions/backends");
    const policy = JSON.parse(await readFile(path.join(assets, "manifest.json"), "utf8"));
    const { stdout } = await execFile(host, ["sandbox-policy", "--print"], { cwd });
    assert.equal(digest(stdout), policy.assets["docker/apparmor/devdesk-harness-v2.apparmor"].sha256);
    assert.equal(digest(await readFile(path.join(hostDir, "LICENSE.moby"))),
      policy.assets["docker/upstream/LICENSE.moby"].sha256);
  }
  return {
    host,
    web: path.join(cwd, web.replace(/\.tar\.gz$/, "")),
  };
}

async function withHost(host, web, operation, { crashAfter = false, legacyHost = false, dataset = data } = {}) {
  const { stdout: hostHelp } = await execFile(host, ["--help"]);
  const env = { ...process.env };
  delete env.DEVDESK_ACCESS_TOKEN;
  const args = ["--data", dataset, "--web-dir", web, "--port", "0"];
  if (legacyHost) {
    // The optional pre-upgrade Host requires the legacy ZIP digest at startup.
    args.push("--trust-domain", digest(await bytes(legacy)));
  }
  const child = spawn(host, args, { env, cwd: temp });
  const exit = once(child, "exit");
  let logs = "";
  let completed = false;
  child.stdout.on("data", (data) => { logs += data; });
  child.stderr.on("data", (data) => { logs += data; });
  try {
    let base;
    for (let attempt = 0; attempt < 150; attempt++) {
      base = logs.match(/http:\/\/127\.0\.0\.1:\d+/)?.[0];
      if (base) break;
      assert.equal(child.exitCode, null, logs);
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    assert(base, logs);
    const loginBody = hostHelp.includes("--bootstrap-file") ? await sessionBody(base) : "{}";
    const session = await fetch(base + "/session", { method: "POST", headers: { "content-type": "application/json" }, body: loginBody });
    assert(session.ok, await session.text());
    const cookie = session.headers.get("set-cookie")?.split(";")[0];
    assert(cookie);
    const rpc = async (method, params = {}) => {
      const response = await fetch(base + "/rpc", {
        method: "POST",
        headers: { "content-type": "application/json", cookie },
        body: JSON.stringify({ jsonrpc: "2.0", id: crypto.randomUUID(), method, params }),
      });
      if (!response.ok) throw new Error(await response.text());
      return response.json();
    };
    const result = async (method, params) => {
      const reply = await rpc(method, params);
      assert(!reply.error, JSON.stringify(reply.error));
      return reply.result;
    };
    const install = async (zip) => {
      const archive = (await bytes(zip)).toString("base64");
      if (legacyHost) return result("domain.install", { archive });
      const review = await result("domain.review", { archive });
      return result("domain.install", { archive, approved_review_digest: review.review_digest });
    };
    const active = (domainId) => result("query.domain.active", { domain_id: domainId });
    const activate = async (hash) => result("domain.activate", { digest: hash, epoch: (await active()).epoch });
    const native = async (action, ...args) => JSON.parse(
      (await execFile("python3", [pythonClient, base, action, ...args], {
        cwd: temp, timeout: 45_000, env: { ...env, DEVDESK_TEST_SESSION_COOKIE: cookie },
      })).stdout,
    );
    const canRender = async (view, expected) => {
      const page = await browser.newPage();
      try {
        const login = await page.request.post(base + "/session", {
          headers: { "content-type": "application/json" },
          data: loginBody,
        });
        assert(login.ok(), await login.text());
        await page.goto(base + "/?view=" + encodeURIComponent(view));
        if (view === "core" || legacyHost) {
          await (await expected(page)).waitFor({ timeout: 15_000 });
          assert.equal(await page.locator("iframe:not(#devdesk-connection-probe)").count(), 0);
        } else {
          const selector = "iframe.domain-sandbox-frame";
          const iframe = page.locator(selector);
          await iframe.waitFor({ state: "visible", timeout: 15_000 });
          const sandbox = await iframe.getAttribute("sandbox");
          assert(sandbox);
          assert(!sandbox.split(/\s+/).includes("allow-same-origin"));
          await (await expected(page.frameLocator(selector))).waitFor({ timeout: 15_000 });
          assert.equal(await iframe.count(), 1);
        }
      } finally {
        await page.close();
      }
    };
    const rejected = async (zip) => {
      const before = await active();
      const failure = await rpc("domain.install", { archive: (await bytes(zip)).toString("base64") });
      assert(failure.error, "incompatible ZIP was accepted");
      assert.deepEqual((await active()).active, before.active);
      assert.equal((await active()).epoch, before.epoch);
    };
    const capabilities = async (query) => {
      const response = await fetch(base + "/capabilities" + query, { headers: { cookie } });
      assert.equal(response.status, 200);
      return response.json();
    };
    const checked = await operation({ base, result, install, active, activate, native, canRender, rejected, capabilities });
    completed = true;
    return checked;
  } catch (error) {
    console.error(logs);
    throw error;
  } finally {
    if (child.exitCode === null) child.kill(crashAfter && completed ? "SIGKILL" : "SIGTERM");
    const timer = setTimeout(() => child.kill("SIGKILL"), 7000);
    try { await exit; } finally { clearTimeout(timer); }
  }
}

try {
  const current = await extract(releaseDir, temp, true);
  assert.equal((await execFile(current.host, ["--version"])).stdout.trim(), `devdesk-host ${hostVersion}`);
  const previous = baselineDir
    ? await extract(baselineDir, await mkdtemp(path.join(temp, "previous-")), false)
    : current;
  const previousNamespaced = !baselineDir || (await execFile(previous.host, ["--help"], { cwd: temp }))
    .stdout.includes("Default data parent:");
  await access(path.join(current.web, "sdk/sdk/domain-sdk.d.ts"));
  await access(path.join(current.web, "sdk/kit/kit-main.d.ts"));
  await readFile(path.join(current.web, "sdk/domain-contributions.schema.json"));
  const sdk = path.join(temp, sdkName);
  const catalog = JSON.parse(await readFile(path.join(sdk, "catalog.json"), "utf8"));
  const cliCatalog = async (flag) => JSON.parse(
    (await execFile(current.host, ["capabilities", flag], { cwd: temp })).stdout,
  );
  assert.deepEqual(catalog, await cliCatalog("--describe"));
  assert.ok(Object.hasOwn(catalog, "agent_improvement"), "SDK catalog is missing agent_improvement");
  const { discovery, agent_improvement: improvement, ...basic } = catalog;
  assert.ok(improvement && typeof improvement === "object" && !Array.isArray(improvement));
  assert.equal(improvement.schema_version, 1);
  assert.ok(Array.isArray(improvement.targets));
  assert.deepEqual([...improvement.targets].sort(), ["platform", "skill", "workflow"]);
  const lightweight = await cliCatalog("--print");
  assert.ok(!Object.hasOwn(lightweight, "discovery"), "CLI --print includes discovery");
  assert.ok(!Object.hasOwn(lightweight, "agent_improvement"), "CLI --print includes agent_improvement");
  assert.deepEqual(basic, lightweight);
  assert.equal(discovery.schema_version, 1);
  assert.deepEqual(Object.keys(discovery.handlers).sort(), [...basic.platform_handlers].sort());
  assert.deepEqual(Object.keys(discovery.rpc).sort(), [...basic.rpc].sort());
  await access(path.join(sdk, "web/sdk/domain-sdk.d.ts"));
  await access(path.join(sdk, "web/kit/kit-main.d.ts"));
  pass.push("All archive checksums and the packaged SDK capability catalog");
  await execFile("python3", [path.join(root, "tests/fixtures/domain-packages/build.py"), temp]);
  await execFile("python3", ["-c", `
from zipfile import ZipFile, ZIP_DEFLATED
import json, sys

def check_entities(current, previous):
    assert current.keys() == previous.keys(), "Entity types changed"
    for key, entity in current.items():
        bindings = entity.pop("workflows", {})
        original = previous[key].pop("workflows", {})
        assert entity == previous[key], f"Entity schema changed: {key}"
        for ref, binding in original.items():
            assert ref in bindings and bindings[ref] == binding, f"Released binding changed: {ref}"
        for ref in bindings.keys() - original.keys():
            # New revisions may extend a list only with the same contract.
            name, revision = ref.rsplit(":", 1)
            prior = [int(r.rsplit(":", 1)[1]) for r in original if r.rsplit(":", 1)[0] == name]
            assert prior and int(revision) > max(prior), f"Unexpected workflow: {ref}"
            assert bindings[ref] == original[f"{name}:{max(prior)}"], f"New binding differs: {ref}"

with ZipFile(sys.argv[1]) as original, ZipFile(sys.argv[3]) as fixture:
    manifest = json.loads(original.read("manifest.json"))
    fixture_manifest = json.loads(fixture.read("manifest.json"))
    entity_path = manifest["entity_types"]
    fixture_entity_path = fixture_manifest["entity_types"]
    check_entities(json.loads(original.read(entity_path)), json.loads(fixture.read(fixture_entity_path)))
    def packaged_sources(archive):
        bundle = json.loads(archive.read("configurations/manifest.json"))
        indexed = {}
        for paths in bundle.get("types", {}).values():
            for relative in paths:
                body = archive.read(f"configurations/{relative}")
                record = json.loads(body)
                indexed[f"{record['identity']}:{record['revision']}"] = body
        return indexed

    original_sources = packaged_sources(original)
    fixture_sources = packaged_sources(fixture)
    changed = sorted(
        reference
        for reference, body in original_sources.items()
        if reference in fixture_sources and body != fixture_sources[reference]
    )
    assert not changed, "Existing source revisions changed: " + ", ".join(changed)
    assert "software-development.delivery.authorize" in manifest["runtime"]["handlers"]
    with ZipFile(sys.argv[4], "w", ZIP_DEFLATED) as baseline:
        for name in fixture.namelist():
            body = fixture.read(name)
            if name == "manifest.json":
                manifest = json.loads(body)
                manifest["version"] = sys.argv[5]
                body = json.dumps(manifest).encode()
            baseline.writestr(name, body)
with ZipFile(sys.argv[1]) as original, ZipFile(sys.argv[2], "w", ZIP_DEFLATED) as rewritten:
    for name in original.namelist():
        body = original.read(name)
        if name == "manifest.json":
            manifest = json.loads(body)
            manifest["format"] = 999
            body = json.dumps(manifest).encode()
        rewritten.writestr(name, body)
`, candidate, incompatible, baselineFixture, legacy, legacyVersion]);
  await execFile("git", ["init", "-b", "main", repository]);
  await writeFile(path.join(repository, "package.json"), '{"scripts":{"test":"node --test"}}');
  await execFile("git", ["-C", repository, "add", "package.json"]);
  await execFile("git", ["-C", repository, "-c", "user.name=Release test",
    "-c", "user.email=release@localhost", "-c", "commit.gpgSign=false", "-c",
    "core.hooksPath=/dev/null", "commit", "-m", "release test input"]);
  const head = (await execFile("git", ["-C", repository, "rev-parse", "HEAD"])).stdout.trim();
  browser = await chromium.launch();

  await withHost(current.host, current.web, async (client) => {
    for (const detail of [false, true]) {
      const online = await client.capabilities(detail ? "?detail=1" : "");
      assert.equal(online.version, basic.host_version);
      assert.equal(Object.hasOwn(online, "discovery"), detail);
      assert.equal(Object.hasOwn(online, "agent_improvement"), detail);
      assert.equal(online.execution_mode, "live");
      // HTTP adds runtime state, and names host_version "version".
      for (const [name, value] of Object.entries(detail ? catalog : basic)) {
        if (name !== "host_version") assert.deepEqual(online[name], value, name);
      }
    }
    // The CI candidate precedes official signing. Review the original bytes,
    // then exercise SDK signature verification on a disposable copy only.
    const { generateKeyPair, signZip, SIGNATURE_FILE } =
      await import(pathToFileURL(path.join(sdk, "lib/sign.mjs")));
    const { unzip } = await import(pathToFileURL(path.join(sdk, "lib/zip.mjs")));
    const { privateKeyPem, publicKeyBase64 } = generateKeyPair();
    for (const archive of archives) {
      const raw = await bytes(archive);
      const review = await client.result("domain.review", { archive: raw.toString("base64") });
      assert.ok(review.review_digest);
      let target = archive;
      const keys = [];
      if (!Object.hasOwn(unzip(raw), SIGNATURE_FILE)) {
        target = path.join(temp, "test-" + path.basename(archive));
        await writeFile(target, signZip(raw, { privateKeyPem, keyId: "test-only" }).archive);
        keys.push("--public-key", publicKeyBase64);
      }
      await execFile(process.execPath, [
        path.join(sdk, "cli/devdesk-domain.mjs"), "verify", target,
        "--sdk", sdk, "--url", client.base, ...keys,
      ], { cwd: temp });
    }
    pass.push("Packaged SDK verifies both repository-owned domain archives");
  }, { dataset: path.join(temp, "sdk-verification-data") });

  const setupBaseline = async (client, legacyHost) => {
    assert.equal((await client.active()).active, null);
    const permissions = await client.result("query.permission_resources");
    assert.equal(permissions.source.is_builtin, true);
    assert(permissions.profiles.some((row) => row.identity === "builtin-permission-harness-read-only"));
    await client.canRender("core", (page) => page.getByText("GPT-6.2 Sol High").first());
    const state = await client.activate((await client.install(legacy)).digest);
    assert.equal(state.active.version, legacyVersion);
    await client.rejected(legacyHost ? candidate : incompatible);
    if (legacyHost) pass.push("Web Core upgrade with previous Host and domain");
    return client.native("software", repository, head, legacy);
  };
  if (!previousNamespaced) {
    const legacyData = path.join(temp, "legacy-host-data");
    await withHost(previous.host, current.web, (client) => setupBaseline(client, true),
      { legacyHost: true, dataset: legacyData });
    await assert.rejects(
      execFile(current.host, ["--data", legacyData, "--port", "0"], { cwd: temp, timeout: 10_000 }),
      /请选择数据父目录/,
    );
    pass.push("Legacy flat data is rejected without migration");
  }
  const legacyHost = Boolean(baselineDir && previousNamespaced);
  const original = await withHost(previousNamespaced ? previous.host : current.host, current.web,
    (client) => setupBaseline(client, legacyHost), { legacyHost });

  await withHost(current.host, previous.web, async (client) => {
    assert.equal((await client.active()).active.version, legacyVersion);
    const read = await client.native("read", original.run.project_id, original.run.execution_id);
    assert.equal(read.record.data.status, "completed");
    assert.equal(read.domain_submission.entities.test_configuration, original.proof_id);
    await client.activate((await client.install(manuscript)).digest);
    await client.canRender("manuscript.overview", (page) =>
      page.getByLabel("领域处理器"));
    if (baselineDir) pass.push("Current Host reads namespaced data with previous Web Core and domain");
  });

  const upgraded = await withHost(current.host, current.web, async (client) => {
    assert.equal((await client.active()).active.id, "manuscript");
    await client.rejected(incompatible);
    const upgraded = await client.install(candidate);
    assert.equal(upgraded.version, domainVersion);
    await client.activate(upgraded.digest);
    if (fixtureVersion === domainVersion) {
      const rebuilt = await client.install(baselineFixture);
      assert.equal(rebuilt.version, upgraded.version);
      assert.notEqual(rebuilt.digest, upgraded.digest);
      assert.equal((await client.active()).active.digest, upgraded.digest);
      pass.push("Distinct builds of the same package version coexist by digest");
    }
    await client.canRender("software-development.engineering-settings", (page) =>
      page.getByRole("heading", { name: "领域设置", exact: true }));
    const samples = await Promise.all(Array.from({ length: 100 }, () => client.active()));
    assert(samples.every((state) => state.active.digest === upgraded.digest));
    const result = await client.native("software", repository, head, candidate);
    const old = (await client.result("query.domain.installed")).find((row) => row.version === legacyVersion);
    const frozen = await client.activate(old.digest);
    assert.equal(frozen.active.version, legacyVersion);
    assert.equal((await client.native("read", original.run.project_id, original.run.execution_id)).record.id, original.run.execution_id);
    await client.activate(upgraded.digest);
    pass.push("Runtime ZIP activation, version rollback and 100 concurrent directory requests");
    return result;
  }, { crashAfter: true });

  const external = path.join(temp, "external-domain-data");
  const unmounted = path.join(temp, "unmounted-domain-data");
  const replacement = path.join(temp, "new-domain-data");
  const replacementRoot = path.join(replacement, "software-development");
  const unmountedRoot = path.join(unmounted, "software-development");
  const recoveryRepository = "fixture/storage-recovery";
  const saved = await withHost(current.host, current.web, async (client) => {
    const state = await client.active();
    assert.equal(state.active.version, domainVersion);
    const read = await client.native("read", upgraded.run.project_id, upgraded.run.execution_id);
    assert.equal(read.record.data.status, "completed");
    assert.equal(read.domain_submission.entities.test_configuration, upgraded.proof_id);
    await client.canRender("software-development.engineering-settings", (page) =>
      page.getByRole("heading", { name: "领域设置", exact: true }));
    pass.push("Restart after SIGKILL recovered active digest and submitted evidence");

    const scope = { epoch: state.epoch };
    const storage = await client.result("query.domain.storage", scope);
    const configured = await client.result("domain.storage.configure", {
      ...scope, expected_revision: storage.revision, data_root: external,
    });
    const project = await client.result("domain.project.create", {
      ...scope, title: "External storage recovery", command_id: crypto.randomUUID(),
    });
    const database = path.join(configured.data_root, "projects", project.id, "project.sqlite3");
    await access(database);
    const projectRoot = path.dirname(database);
    const bare = path.join(projectRoot, "repository");
    const worktree = path.join(projectRoot, "execution/worktrees/mainlines", project.id);
    await execFile("git", ["clone", "--bare", repository, bare]);
    await execFile("git", ["-C", bare, "remote", "set-url", "origin", `https://github.com/${recoveryRepository}.git`]);
    await mkdir(path.dirname(worktree), { recursive: true });
    await execFile("git", ["-C", bare, "worktree", "add", worktree, "main"]);
    const directory = await client.result("query.project_directory", { domain_epoch: state.epoch });
    return { state, project, database, bare, worktree, totalProjects: directory.total_projects };
  });
  await execFile("python3", ["-c", `
import json, sqlite3, sys, uuid
database, project, bare, worktree, repository, head = sys.argv[1:]
operation = str(uuid.uuid4())
with sqlite3.connect(database) as db:
    db.execute(
        "UPDATE projects SET workspace=?, workspace_metadata=?, revision=revision+1 WHERE id=?",
        (bare, json.dumps({"path":bare,"repository":repository,"mainline":"main"}), project),
    )
    db.execute(
        "INSERT INTO extension_operations(id,project_id,extension_id,kind,dedup_key,action,status,runnable,blocking,reason,revision) VALUES(?, ?, 'engineering.git', 'connect', 'connection', ?, 'completed',0,0,'',1)",
        (operation, project, json.dumps({"kind":"connect", "repository":repository, "mainline":"main"})),
    )
    db.execute(
        "INSERT INTO extension_resources(id,project_id,owner_id,extension_id,resource_type,slot_kind,unique_key,operation_id,affects_catalog,immutable_delete,data,revision) VALUES(?,?,?,'engineering.git','workspace','mainline',?,?,1,1,?,1)",
        (project, project, project, worktree, operation, json.dumps({"id":project,"project_id":project,"owner_id":project,"kind":"mainline","branch":"main","path":worktree,"base":head,"operation_id":operation})),
    )
`, saved.database, saved.project.id, saved.bare, saved.worktree, recoveryRepository, head]);
  await rename(external, unmounted);

  const replacementProject = await withHost(current.host, current.web, async (client) => {
    const unavailable = await client.active("software-development");
    assert.equal(unavailable.active, null);
    assert.equal(unavailable.epoch, saved.state.epoch + 1);
    assert.equal((await client.active("manuscript")).active.id, "manuscript");
    assert((await client.result("query.domain.installed")).some(
      (row) => row.digest === saved.state.active.digest));
    await client.canRender("core", (page) => page.getByText("GPT-6.2 Sol High").first());
    const installed = await client.install(candidate);
    assert.equal(installed.digest, saved.state.active.digest);
    const loaded = await client.activate(installed.digest);
    const scope = { epoch: loaded.epoch };
    const settings = await client.result("query.domain.storage", scope);
    assert.equal(settings.available, false);
    await client.canRender("software-development.engineering-settings", (page) =>
      page.getByText("此目录不可用。请恢复原目录，或保存一个可用目录。", { exact: true }));
    assert.equal((await client.result("query.project_directory", { domain_epoch: loaded.epoch })).total_projects,
      saved.totalProjects - 1);
    const create = () => client.result("domain.project.create", {
      ...scope, title: "Replacement storage", command_id: crypto.randomUUID(),
    });
    await assert.rejects(create(), /domain_storage_unavailable/);
    await assert.rejects(access(external), { code: "ENOENT" });
    await assert.rejects(client.result("domain.storage.configure", {
      ...scope, expected_revision: settings.revision, data_root: path.join(data, "core"),
    }), /请选择数据父目录/);
    const configured = await client.result("domain.storage.configure", {
      ...scope, expected_revision: settings.revision, data_root: replacement,
    });
    assert.equal(configured.available, true);
    const project = await create();
    await access(path.join(replacementRoot, "projects", project.id, "project.sqlite3"));
    return project;
  });

  await withHost(current.host, current.web, async (client) => {
    const restored = await client.active();
    assert.equal(restored.active.digest, saved.state.active.digest);
    assert.equal((await client.result("query.project_directory", { domain_epoch: restored.epoch })).total_projects,
      saved.totalProjects);
    assert.equal((await client.result("query.workspace", {
      project_id: replacementProject.id, domain_epoch: restored.epoch,
    })).active_project.id, replacementProject.id);
    const relocated = path.join(replacementRoot, "projects", saved.project.id);
    await rename(path.join(unmountedRoot, "projects", saved.project.id), relocated);
    const scope = { epoch: restored.epoch };
    const settings = await client.result("query.domain.storage", scope);
    const configured = await client.result("domain.storage.configure", {
      ...scope, expected_revision: settings.revision, data_root: replacement,
    });
    assert.equal(configured.available, true);
    const opened = await client.result("query.workspace", {
      project_id: saved.project.id, domain_epoch: restored.epoch,
    });
    assert.equal(opened.active_project.id, saved.project.id);
    const canonical = path.join(configured.data_root, "projects", saved.project.id);
    assert.equal(opened.project_database, path.join(canonical, "project.sqlite3"));
    assert.equal(opened.active_project.workspace, path.join(canonical, "repository"));
    const worktree = path.join(relocated, "execution/worktrees/mainlines", saved.project.id);
    assert.equal((await execFile("git", ["-C", worktree, "rev-parse", "HEAD"])).stdout.trim(), head);
    const reopened = await client.result("domain.project.create", {
      ...scope, title: "Recovered GitHub project", command_id: crypto.randomUUID(),
      reuse_connection: true, connection: { repository: recoveryRepository, mainline: "main" },
    });
    assert.equal(reopened.id, saved.project.id);
    pass.push("Saving a new domain directory recovers original projects, linked Git worktrees and manual reopening");
  });

  const secondDataset = path.join(temp, "second-host-data");
  const markerPath = path.join(replacementRoot, ".devdesk-domain-storage");
  const previousMarker = await readFile(markerPath, "utf8");
  assert.equal(JSON.parse(previousMarker).host_root, await realpath(replacement));
  await withHost(current.host, current.web, async (client) => {
    const installed = await client.install(candidate);
    const active = await client.activate(installed.digest);
    const scope = { epoch: active.epoch };
    const initial = await client.result("query.domain.storage", scope);
    await client.canRender("software-development.engineering-settings", async (page) => {
      await page.getByLabel("数据父目录").fill(replacement);
      await page.getByRole("button", { name: "保存领域数据目录", exact: true }).click();
      return page.getByRole("alert").filter({ hasText: "领域页面未声明此 RPC 权限" });
    });
    const before = await client.result("query.domain.storage", scope);
    assert.equal(before.configured_root, null);
    assert.equal(before.revision, initial.revision);
    await client.result("domain.storage.configure", {
      ...scope, expected_revision: before.revision, data_root: replacement,
    });
    await client.canRender("software-development.engineering-settings", (page) =>
      page.getByRole("listitem").filter({ hasText: "2 个项目" }));
    const configured = await client.result("query.domain.storage", scope);
    assert.equal(configured.data_root, await realpath(replacementRoot));
    assert.equal(configured.available, true);
    assert.equal(await readFile(markerPath, "utf8"), previousMarker);
    assert.deepEqual(configured.project_roots, [{ data_root: await realpath(replacementRoot), projects: 2 }]);
    const directory = await client.result("query.project_directory", { domain_epoch: scope.epoch });
    assert.equal(directory.total_projects, 2);
    for (const project of [saved.project, replacementProject]) {
      const opened = await client.result("query.workspace", {
        project_id: project.id, domain_epoch: scope.epoch,
      });
      assert.equal(opened.active_project.id, project.id);
    }
  }, { dataset: secondDataset });

  // Simulate a Host that saved the directory before discovery was supported.
  await execFile("python3", ["-c", `
import pathlib, sqlite3, sys
root = pathlib.Path(sys.argv[1]) / "core"
with sqlite3.connect(root / "domain-packages.sqlite3") as registry:
    registry.executescript("DELETE FROM domain_project_storage; DELETE FROM domain_projects;")
with sqlite3.connect(root / "global.sqlite3") as catalog:
    catalog.execute("DELETE FROM project_catalog")
`, secondDataset]);
  await withHost(current.host, current.web, async (client) => {
    const active = await client.active();
    const settings = await client.result("query.domain.storage", { epoch: active.epoch });
    assert.equal(settings.available, true);
    const opened = await client.result("query.workspace", {
      project_id: saved.project.id, domain_epoch: active.epoch,
    });
    assert.equal(opened.active_project.id, saved.project.id);
    assert.equal(opened.project_database, path.join(settings.data_root, "projects", saved.project.id, "project.sqlite3"));
    pass.push("A new Host automatically discovers existing projects on directory save and from a saved directory on startup");

    await withHost(current.host, current.web, async (other) => {
      const active = await other.active();
      const scope = { epoch: active.epoch };
      const settings = await other.result("query.domain.storage", scope);
      assert.equal(settings.data_root, await realpath(replacementRoot));
      assert.equal((await other.result("domain.storage.configure", {
        ...scope, expected_revision: settings.revision, data_root: replacement,
      })).available, true);
      const independentProject = await other.result("domain.project.create", {
        ...scope, title: "Independent project", command_id: crypto.randomUUID(),
      });
      assert.equal((await other.result("query.workspace", {
        project_id: independentProject.id, domain_epoch: active.epoch,
      })).active_project.id, independentProject.id);
      await assert.rejects(other.result("domain.project.create", {
        ...scope, title: "Project held by another Host", command_id: crypto.randomUUID(),
        reuse_connection: true, connection: { repository: recoveryRepository, mainline: "main" },
      }), /dataset_locked/);
    });
    pass.push("Concurrent Hosts can configure the same domain directory, with exclusive writers per project");
  }, { dataset: secondDataset });
  console.log(JSON.stringify({ artifactsVerified: true, checks: pass }));
} finally {
  if (browser) await browser.close();
  await rm(temp, { recursive: true, force: true });
}
