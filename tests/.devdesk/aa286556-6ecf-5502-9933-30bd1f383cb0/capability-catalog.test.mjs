import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { access, constants } from "node:fs/promises";
import { isAbsolute } from "node:path";
import { before, test } from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const captureFile = fileURLToPath(new URL("./capture_host.py", import.meta.url));
const run = promisify(execFile);
const methods = ["query.workflow_improvement", "workflow.improvement.configure"];
// The frozen design verifies these as the complete Host-supported set.
const supportedTargets = ["platform", "skill", "workflow"];
const uuidV4 = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

async function requireHost(name) {
  const binary = process.env[name];
  if (!binary || !isAbsolute(binary)) {
    throw new Error(`Host fixture unavailable: set ${name} to an absolute path bound to the tested revision`);
  }
  await access(binary, constants.X_OK);
  return binary;
}

async function capture(binary) {
  const { stdout } = await run("python3", ["-B", captureFile, binary], {
    env: { PATH: process.env.PATH, LANG: "C.UTF-8" },
    timeout: 150_000,
    maxBuffer: 4 * 1024 * 1024,
  });
  return JSON.parse(stdout);
}

let current;
let baseline;
before(async () => {
  const [currentHost, baselineHost] = await Promise.all([
    requireHost("DEVDESK_TEST_HOST"),
    requireHost("DEVDESK_TEST_BASELINE_HOST"),
  ]);
  current = await capture(currentHost);
  baseline = currentHost === baselineHost ? current : await capture(baselineHost);
});

function body(snapshot, entry) {
  assert.equal(snapshot.http[entry].status, 200, `Authenticated HTTP ${entry} status`);
  return snapshot.http[entry].body;
}

function checkDiscovery(catalog) {
  assert.equal(catalog.discovery.schema_version, 1);
  assert.deepEqual(Object.keys(catalog.discovery.handlers).sort(), [...catalog.platform_handlers].sort());
  assert.deepEqual(Object.keys(catalog.discovery.rpc).sort(), [...catalog.rpc].sort());
  for (const method of methods) {
    assert.ok(catalog.rpc.includes(method), `Missing RPC ${method}`);
    assert.equal(catalog.discovery.rpc[method].scope, "explicit");
  }
}

function normalizedDescriptor(catalog, entry) {
  assert.ok(Object.hasOwn(catalog, "agent_improvement"), `${entry}: missing agent_improvement`);
  const descriptor = catalog.agent_improvement;
  assert.ok(descriptor && typeof descriptor === "object" && !Array.isArray(descriptor));
  assert.equal(descriptor.schema_version, 1);
  assert.ok(Array.isArray(descriptor.targets));
  assert.ok(descriptor.targets.every((target) => typeof target === "string"));
  const targets = [...descriptor.targets].sort();
  assert.deepEqual(targets, supportedTargets);
  return { ...descriptor, targets };
}

function legacyDetail({ agent_improvement, ...legacy }) {
  return legacy;
}

function stableHttp({ lifecycle, ...catalog }) {
  const { instance_id, ...stableLifecycle } = lifecycle;
  return { ...catalog, lifecycle: stableLifecycle };
}

test("AC-1/AC-2 authenticated HTTP detail declares the supported improvement targets", () => {
  const detail = body(current, "detail");
  checkDiscovery(detail);
  normalizedDescriptor(detail, "HTTP detail");
});

test("AC-3 CLI and HTTP detail agree and preserve the prior discovery fields", () => {
  const detail = body(current, "detail");
  checkDiscovery(current.cli.detail);
  assert.deepEqual(stableHttp(legacyDetail(detail)), stableHttp(legacyDetail(body(baseline, "detail"))));
  assert.deepEqual(legacyDetail(current.cli.detail), legacyDetail(baseline.cli.detail));
  assert.deepEqual(
    normalizedDescriptor(current.cli.detail, "CLI detail"),
    normalizedDescriptor(detail, "HTTP detail"),
  );
});

test("AC-5 all lightweight entries preserve the baseline and require the existing HTTP session", () => {
  for (const snapshot of [baseline, current]) {
    const instance = body(snapshot, "default").lifecycle.instance_id;
    assert.match(instance, uuidV4);
    for (const entry of ["detail", "default", "zero"]) {
      assert.equal(snapshot.anonymous[entry].status, 401, `Anonymous HTTP ${entry}`);
      assert.equal(body(snapshot, entry).lifecycle.instance_id, instance);
    }
    for (const catalog of [body(snapshot, "default"), body(snapshot, "zero"), snapshot.cli.light]) {
      assert.ok(!Object.hasOwn(catalog, "agent_improvement"));
      assert.ok(!Object.hasOwn(catalog, "discovery"));
    }
  }
  for (const entry of ["default", "zero"]) {
    assert.deepEqual(stableHttp(body(current, entry)), stableHttp(body(baseline, entry)));
  }
  assert.deepEqual(current.cli.light, baseline.cli.light);
});

test("AC-3/AC-5 previously discovered RPCs preserve policy readback and rejection behavior", () => {
  const { fixtureError, empty, configured, readback, stale, afterStale, unscopedRead, unscopedWrite } = current.policy;
  if (fixtureError) throw new Error(fixtureError);
  assert.deepEqual(empty.result, { revision: 0 });
  assert.equal(configured.result?.revision, 1, JSON.stringify(configured.error));
  assert.equal(configured.result.policy.enabled, false);
  assert.equal(readback.result?.revision, 1, JSON.stringify(readback.error));
  assert.deepEqual(readback.result.data, configured.result.policy);
  assert.equal(stale.error?.data?.code, "revision_conflict");
  assert.deepEqual(afterStale.result, readback.result);
  assert.equal(unscopedRead.error?.data?.code, "project_required");
  assert.equal(unscopedWrite.error?.data?.code, "project_required");
});
