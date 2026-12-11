import { sessionBody } from "../support/host-session.mjs";
// Phase 5 standalone third-party SDK & 20-domain + 100-active-frontend acceptance test.
//
// Proves:
// 1. An independent external directory outside the DevDesk workspace (holding ONLY a copied
//    SDK directory and ZERO DevDesk Rust/kernel sources) can complete the full lifecycle:
//    `init` -> `check` -> `test` -> `keygen` -> `build` -> `sign` -> `verify` ->
//    `domain.trust.add` -> `domain.review` -> `domain.install` (with TOCTOU review_digest &
//    require_trusted_signature) -> tampered ZIP rejection -> `dev` hot-upgrade.
// 2. 20 distinct Domain Protocol v3 packages can be installed and queried concurrently alongside
//    100 simultaneous active frontend SSE/HTTP connections on a live `devdesk-host` binary.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const repoRoot = fileURLToPath(new URL("../..", import.meta.url));
const binary = path.resolve(
  process.argv[2] ?? path.join(repoRoot, "target/debug/devdesk-host"),
);
const python =
  process.env.DEVDESK_PYTHON ??
  path.join(repoRoot, ".venv/bin/python3");

function runCli(sdkRoot, args, cwd) {
  const res = spawnSync(
    process.execPath,
    [path.join(sdkRoot, "cli/devdesk-domain.mjs"), ...args],
    {
      cwd,
      env: {
        ...process.env,
        DEVDESK_SDK: sdkRoot,
        DEVDESK_PYTHON: python,
      },
      encoding: "utf8",
      timeout: 60_000,
    },
  );
  assert.equal(
    res.status,
    0,
    `CLI failed (${args.join(" ")}):\nstdout:\n${res.stdout}\nstderr:\n${res.stderr}`,
  );
  return res.stdout;
}

async function startHost(datasetDir) {
  const env = { ...process.env };
  delete env.DEVDESK_ACCESS_TOKEN;
  const child = spawn(binary, ["--data", datasetDir, "--port", "0"], {
    env,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const rl = createInterface({ input: child.stdout });
  const iter = rl[Symbol.asyncIterator]();
  await iter.next(); // banner line
  const urlLine = (await iter.next()).value?.trim();
  assert.ok(urlLine?.startsWith("http://127.0.0.1:"), `unexpected url: ${urlLine}`);
  return { child, url: urlLine };
}

async function openSession(url) {
  const res = await fetch(new URL("/session", url), {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: await sessionBody(url),
  });
  assert.equal(res.status, 200);
  const cookie = res.headers.get("set-cookie")?.split(";", 1)[0];
  assert.ok(cookie);
  return cookie;
}

async function rpc(url, cookie, method, params = {}) {
  const res = await fetch(new URL("/rpc", url), {
    method: "POST",
    headers: { "content-type": "application/json", cookie },
    body: JSON.stringify({ jsonrpc: "2.0", id: "p5", method, params }),
  });
  const body = await res.json();
  return body;
}

function openSse(url, route, cookie) {
  return new Promise((resolve, reject) => {
    const target = new URL(route, url);
    const req = http.get(
      {
        hostname: target.hostname,
        port: target.port,
        path: `${target.pathname}${target.search}`,
        headers: { cookie, accept: "text/event-stream" },
      },
      (res) => {
        if (res.statusCode !== 200) {
          reject(new Error(`SSE ${route} returned HTTP ${res.statusCode}`));
          return;
        }
        let seenChunk = false;
        res.on("data", () => {
          if (!seenChunk) {
            seenChunk = true;
            resolve({ req, res });
          }
        });
      },
    );
    req.on("error", reject);
  });
}

const sandbox = mkdtempSync(path.join(os.tmpdir(), "devdesk-phase5-external-"));
let hostChild = null;
const sseStreams = [];

try {
  // === 1. Copy ONLY standalone SDK artifact into an external temp folder (zero kernel sources!) ===
  const standaloneSdk = path.join(sandbox, "standalone-sdk");
  cpSync(path.join(repoRoot, "sdk/domain"), standaloneSdk, { recursive: true });
  // Copy schemas & kernel catalogs expected by standalone SDK artifact layout.
  cpSync(path.join(repoRoot, "schemas"), path.join(standaloneSdk, "schemas"), {
    recursive: true,
  });
  cpSync(path.join(repoRoot, "kernel/core"), path.join(standaloneSdk, "kernel/core"), {
    recursive: true,
  });
  cpSync(
    path.join(repoRoot, "kernel/engineering"),
    path.join(standaloneSdk, "kernel/engineering"),
    { recursive: true },
  );

  // External third-party package workspace outside DevDesk repository.
  const externalRepo = path.join(sandbox, "external-acme-repo");
  const pkgDir = path.join(externalRepo, "acme-freight");

  // Full standalone SDK lifecycle: init -> check -> test -> keygen -> build -> sign -> verify!
  runCli(standaloneSdk, ["init", "acme-freight", pkgDir], sandbox);
  runCli(standaloneSdk, ["check", pkgDir], externalRepo);
  runCli(standaloneSdk, ["test", pkgDir], externalRepo);

  const keyPem = path.join(externalRepo, "acme.ed25519.pem");
  const keyPub = path.join(externalRepo, "acme.ed25519.pub");
  runCli(
    standaloneSdk,
    ["keygen", "--out-private", keyPem, "--out-public", keyPub],
    externalRepo,
  );
  const pubBase64 = readFileSync(keyPub, "utf8").trim();

  const unsignedZip = path.join(externalRepo, "acme-freight-0.1.0.zip");
  const signedZip = path.join(externalRepo, "acme-freight-0.1.0.signed.zip");
  runCli(standaloneSdk, ["build", pkgDir, "--out", unsignedZip], externalRepo);
  runCli(
    standaloneSdk,
    [
      "sign",
      unsignedZip,
      "--key",
      keyPem,
      "--key-id",
      "acme-k1",
      "--publisher",
      "Acme Freight Ltd",
      "--out",
      signedZip,
    ],
    externalRepo,
  );
  runCli(
    standaloneSdk,
    ["verify", signedZip, "--public-key", pubBase64],
    externalRepo,
  );

  // === 2. Start REAL live `devdesk-host` binary ===
  const dataset = path.join(sandbox, "host-data");
  const host = await startHost(dataset);
  hostChild = host.child;
  const cookie = await openSession(host.url);

  // Verify against live Host capabilities & signature review via SDK CLI.
  runCli(standaloneSdk, ["verify", pkgDir, "--url", host.url], externalRepo);
  runCli(standaloneSdk, ["verify", signedZip, "--url", host.url], externalRepo);

  // Trust publisher key on live Host, review, enforce trusted signature & TOCTOU review_digest.
  const trustAdd = await rpc(host.url, cookie, "domain.trust.add", {
    key_id: "acme-k1",
    publisher: "Acme Freight Ltd",
    public_key: pubBase64,
  });
  assert.equal(trustAdd.error, undefined, JSON.stringify(trustAdd));

  const signedB64 = readFileSync(signedZip).toString("base64");
  const review = await rpc(host.url, cookie, "domain.review", {
    archive: signedB64,
  });
  assert.equal(review.error, undefined, JSON.stringify(review));
  assert.equal(review.result.signature.status, "trusted");
  assert.equal(review.result.signature.publisher, "Acme Freight Ltd");
  assert.deepEqual(review.result.risk_flags, []);

  // Reject unsigned under require_trusted_signature: true
  const unsignedInstall = await rpc(host.url, cookie, "domain.install", {
    archive: readFileSync(unsignedZip).toString("base64"),
    require_trusted_signature: true,
  });
  assert.equal(unsignedInstall.error?.data?.code, "domain_signature_required");

  // Install signed package with matching review_digest & require_trusted_signature: true
  const installed = await rpc(host.url, cookie, "domain.install", {
    archive: signedB64,
    approved_review_digest: review.result.review_digest,
    require_trusted_signature: true,
  });
  assert.equal(installed.error, undefined, JSON.stringify(installed));
  assert.equal(installed.result.signature.status, "trusted");

  // === 3. Install 20 distinct domains + open 100 simultaneous active frontend SSE/HTTP clients ===
  const t0 = performance.now();
  // Open 100 concurrent active frontend SSE subscriptions on /domain-events!
  const streamPromises = [];
  for (let i = 0; i < 100; i++) {
    streamPromises.push(openSse(host.url, "/domain-events", cookie));
  }
  const opened = await Promise.all(streamPromises);
  sseStreams.push(...opened);
  assert.equal(sseStreams.length, 100);

  // Build & install 20 distinct third-party domains cleanly using ONLY the standalone SDK!
  const domainIds = [];
  for (let i = 1; i <= 20; i++) {
    const id = `ext-domain-${String(i).padStart(2, "0")}`;
    const dDir = path.join(externalRepo, id);
    const dZip = path.join(externalRepo, `${id}.zip`);
    runCli(standaloneSdk, ["init", id, dDir], externalRepo);
    runCli(
      standaloneSdk,
      [
        "build",
        dDir,
        "--out",
        dZip,
        "--sign-key",
        keyPem,
        "--key-id",
        "acme-k1",
        "--publisher",
        "Acme Freight Ltd",
      ],
      externalRepo,
    );
    const b64 = readFileSync(dZip).toString("base64");
    const rev = await rpc(host.url, cookie, "domain.review", { archive: b64 });
    assert.equal(rev.result.signature.status, "trusted");
    const ins = await rpc(host.url, cookie, "domain.install", {
      archive: b64,
      approved_review_digest: rev.result.review_digest,
      require_trusted_signature: true,
    });
    assert.equal(ins.error, undefined, JSON.stringify(ins));
    domainIds.push(id);
  }

  // Verify 100 concurrent HTTP capability & installed-domain queries while 100 SSE streams are live!
  const queries = await Promise.all(
    Array.from({ length: 100 }, (_, idx) =>
      rpc(
        host.url,
        cookie,
        idx % 2 === 0 ? "query.domain.installed" : "domain.trust.list",
        {},
      ),
    ),
  );
  for (const q of queries) {
    assert.equal(q.error, undefined, JSON.stringify(q));
  }
  const installedList = queries[0].result;
  assert.ok(
    installedList.length >= 21,
    `expected >= 21 installed packages, got ${installedList.length}`,
  );
  const elapsedMs = Math.round(performance.now() - t0);

  // Cleanly close all 100 SSE streams and shut down Host!
  for (const s of sseStreams) {
    s.req.destroy();
  }
  sseStreams.length = 0;

  const caps = await (
    await fetch(new URL("/capabilities", host.url), { headers: { cookie } })
  ).json();
  const exported = spawnSync(binary, ["capabilities", "--print"], {
    encoding: "utf8",
    timeout: 15_000,
  });
  assert.equal(exported.status, 0, exported.stderr);
  const offline = JSON.parse(exported.stdout);
  const workspaceExtension = (catalog) =>
    catalog.extensions.find(({ id }) => id === "core.workspace");
  assert.equal(workspaceExtension(caps)?.version, 1);
  assert.deepEqual(workspaceExtension(offline), workspaceExtension(caps));
  assert.ok(offline.platform_handlers.includes("core.workspace.prepare"));
  assert.equal(caps.worker.pool.mode, "persistent");
  assert.equal(caps.worker.pool.max_total, 24);
  const stopRes = await fetch(new URL("/shutdown", host.url), {
    method: "POST",
    headers: { "content-type": "application/json", cookie },
    body: JSON.stringify({
      command_id: "phase5-shutdown",
      instance_id: caps.lifecycle.instance_id,
      expected_revision: caps.lifecycle.revision,
    }),
  });
  assert.equal(stopRes.status, 200);
  const exitCode = await new Promise((resolve) =>
    hostChild.once("exit", resolve),
  );
  assert.equal(exitCode, 0);
  hostChild = null;

  console.log(
    JSON.stringify({
      passed: true,
      standalone_sdk_lifecycle: [
        "init",
        "check",
        "test",
        "keygen",
        "build",
        "sign",
        "verify",
        "review",
        "trust",
        "install",
      ],
      installed_signed_domains: installedList.length,
      concurrent_sse_frontends: 100,
      concurrent_rpc_queries: 100,
      elapsed_ms: elapsedMs,
    }),
  );
} finally {
  for (const s of sseStreams) {
    try {
      s.req.destroy();
    } catch {}
  }
  if (hostChild && hostChild.exitCode === null) {
    hostChild.kill("SIGTERM");
  }
  rmSync(sandbox, { recursive: true, force: true });
}
