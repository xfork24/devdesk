import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync, mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  discoverCapabilities,
  bindCapabilities,
} from "../../sdk/domain/lib/capability-discovery.mjs";
import {
  compileDomainModel,
  refreshCatalogDigest,
} from "../../sdk/domain/lib/domain-model.mjs";
import { reportModel, reportPage } from "../../sdk/domain/lib/report-package.mjs";
import { loadSdk } from "../../sdk/domain/lib/sdk.mjs";
import { digest } from "../../sdk/domain/lib/model-revision.mjs";
import { unzip } from "../../sdk/domain/lib/zip.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const sdk = loadSdk();
const plan = JSON.parse(
  readFileSync(resolve(root, "tests/fixtures/domain-models/report-plan.json")),
);
const capability = "builtin-tool-material-process:4";
const compile = (model, system = sdk) => compileDomainModel(model, system);

test("A settlement package requires both domain implementations and binds the whole signed plan", async () => {
  const spec = structuredClone(plan);
  spec.compute.settlement = {
    left: { mode: "floor", increment: "1" },
    right: { mode: "ceil", increment: "0.5" },
  };
  const files = compile(reportModel(spec));
  reportPage(files, spec, { plan_digest: digest(spec) });
  const { steps } = [...files.values()].find(
    (item) => item.type === "workflow",
  ).data;
  assert.deepEqual(
    steps.map((s) => s.key),
    ["aggregate", "settle", "render"],
  );
  const [aggregate, settle, render] = steps.map((s) => s.executor.arguments);
  assert.deepEqual(aggregate.plan.value, { spec, raw: true });
  assert.deepEqual(settle.spec.value, spec);
  assert.equal(settle.groups.source.pointer, "/raw_groups");
  assert.equal(render.plan.source.step, "settle");
  const source = files.get("runtime/worker.mjs");
  const template = await import("data:text/javascript," + encodeURIComponent(source));
  const rule = spec.compute.settlement;
  assert.throws(() => template.settleLeft("30.95", rule.left), /左表结算/);
  assert.throws(() => template.settleRight("11.1", rule.right), /右表结算/);
  assert.equal(reportModel(plan).workflows.generate.steps.length, 1);
});

test("Brief and detailed catalogs compile to identical source hashes independent of enumeration order", () => {
  const list = structuredClone(sdk.catalog);
  list.rpc.reverse();
  list.platform_handlers.reverse();
  list.extensions.reverse();
  list.extensions[0].handlers.reverse();
  list.discovery = { schema_version: 1 };
  const make = (system) =>
    compile(reportModel(plan), system).get("catalog/defaults.json").authoring;
  assert.deepEqual(make(sdk), make({ ...sdk, catalog: list }));
  assert.deepEqual(make(sdk), make({ ...sdk, catalog: { ...list, host_version: "0.99.99", version: "0.99.99" } }));
  list.rpc.push("future.capability");
  assert.notEqual(
    make(sdk).catalog_sha256,
    make({ ...sdk, catalog: list }).catalog_sha256,
  );
});

test("Pinned target contracts are authoritative for exact operation revisions", () => {
  const view = discoverCapabilities(sdk, sdk.catalog);
  const pin = view.capabilities_sha256;
  const configured = bindCapabilities(sdk, view, pin);
  assert.ok(
    compile(reportModel(plan), configured).get("catalog/defaults.json")
      .standard_ref,
  );
  assert.throws(() => bindCapabilities(sdk, view, "0".repeat(64)), /摘要/);
  delete view.tools[capability];
  assert.throws(() => bindCapabilities(sdk, view, pin), /摘要/);
  const { capabilities_sha256, ...body } = view;
  const hash = digest(body);
  assert.throws(
    () =>
      compile(
        reportModel(plan),
        bindCapabilities(sdk, { ...body, capabilities_sha256: hash }, hash),
      ),
    /无法使用/,
  );
  const changed = discoverCapabilities(sdk, sdk.catalog);
  changed.tools[capability] = {
    ...changed.tools[capability],
    handler: "unknown",
  };
  const { capabilities_sha256: old, ...forged } = changed;
  const stale = digest(forged);
  assert.notEqual(stale, old);
  assert.throws(
    () =>
      bindCapabilities(sdk, { ...forged, capabilities_sha256: stale }, stale),
    /契约不匹配/,
  );
  assert.equal(capabilities_sha256, pin);
});

test("An additional tool is bound only to a deployed versioned extension", () => {
  const view = discoverCapabilities(sdk, sdk.catalog);
  const { capabilities_sha256, ...payload } = structuredClone(view);
  const handler = "example.daily";
  payload.extensions.push({
    id: "example.files",
    version: 2,
    handlers: [handler],
    core_inputs: [],
    provided_inputs: [],
    hooks: [],
  });
  payload.platform_handlers.push(handler);
  if (payload.discovery)
    payload.discovery.handlers[handler] = {
      ...payload.discovery.handlers["material.process"],
      layer: "L1",
      extension: "example.files/2",
    };
  payload.tools["example-daily:2"] = { ...view.tools[capability], handler };
  const hash = digest(payload);
  assert.notEqual(hash, capabilities_sha256);
  const target = bindCapabilities(
    sdk,
    { ...payload, capabilities_sha256: hash },
    hash,
  );
  const model = reportModel(plan);
  model.bindings.report = "example-daily:2";
  assert.deepEqual(
    compile(model, target).get("domain.json").requires.extensions,
    ["example.files/2"],
  );
  model.bindings.report = "example-daily:1";
  assert.throws(() => compile(model, target), /无法使用/);
  payload.extensions.at(-1).enabled = false;
  const stale = digest(payload);
  assert.throws(
    () =>
      bindCapabilities(sdk, { ...payload, capabilities_sha256: stale }, stale),
    /扩展未启用/,
  );
});

test("Generated bindings use the selected Standard and each role's approved Harness", () => {
  const model = reportModel(plan, "agent_auto");
  const roles = [
    "analyst",
    "architect",
    "engineer",
    "reviewer",
    "tester",
    "operations",
  ];
  model.roles = Object.fromEntries(roles.map((id) => [id, "Check evidence."]));
  model.role_profiles = { analyst: { profile: "lead", tools: ["report"] } };
  model.deliveries.notes = {
    fields: { result: "string" },
    name: "Notes",
    acceptance: "read back",
  };
  model.workflows.generate.steps.unshift(
    ...roles.map((id) => ({ id, name: id, role: id, output: "notes" })),
  );
  const files = compile(model);
  const defaults = files.get("catalog/defaults.json");
  const old = defaults.authoring.sources_sha256;
  refreshCatalogDigest(files);
  assert.equal(defaults.authoring.sources_sha256, old);
  assert.equal(defaults.orchestration.mode, "agent_auto");
  assert.equal(defaults.standard_ref, plan.domain.id + ".standard:1");
  const capabilities = [...files.values()].filter(
    (s) => s.type === "capability",
  );
  assert.equal(new Set(capabilities.map((s) => s.harness_ref)).size, 5);
  for (const cap of capabilities) {
    const lead = /analyst|architect|coordinator/.test(cap.identity);
    assert.equal(
      cap.model_ref,
      lead
        ? "builtin-model-gpt-6-2-sol-high:1"
        : "builtin-model-glm-5-3-flash:1",
    );
    if (cap.identity.endsWith("analyst"))
      assert.deepEqual(cap.tools, [capability]);
  }
  const steps = files.get("catalog/workflow/generate-v1.json").data.steps;
  for (const item of steps.filter((s) =>
    ["tester", "reviewer", "operations"].includes(s.key),
  ))
    assert.equal(
      item.harness_permission_ref,
      "builtin-permission-harness-read-only:2",
    );
  steps[0].name = "Review updated evidence";
  refreshCatalogDigest(files);
  assert.notEqual(defaults.authoring.sources_sha256, old);
  assert.ok(
    files
      .get("tests/contract.test.mjs")
      .includes(defaults.authoring.sources_sha256),
  );
  model.entities.batch.submissions.generate.owner_relation = "unknown";
  assert.throws(() => compile(model), /归属|未定义/);
});

test("CLI imports a separately pinned snapshot and produces the same package twice", () => {
  const work = mkdtempSync(resolve(tmpdir(), "report-build-"));
  try {
    const command = (...args) =>
      execFileSync(
        process.execPath,
        [resolve(sdk.root, "cli/devdesk-domain.mjs"), ...args],
        {
          cwd: work,
          encoding: "utf8",
          env: {
            PATH: process.env.PATH,
            HOME: work,
            DEVDESK_PYTHON:
              process.env.DEVDESK_PYTHON ?? resolve(root, ".venv/bin/python"),
          },
        },
      );
    const inventory = JSON.parse(command("discover"));
    writeFileSync(resolve(work, "target.json"), JSON.stringify(inventory));
    writeFileSync(resolve(work, "plan.json"), JSON.stringify(plan));
    for (const i of [1, 2]) {
      command(
        "build-report",
        "plan.json",
        "--source-dir",
        "source-" + i,
        "--out",
        i + ".zip",
        "--manifest",
        i + ".json",
        "--capabilities",
        "target.json",
        "--capabilities-sha256",
        inventory.capabilities_sha256,
      );
      const manifest = JSON.parse(readFileSync(resolve(work, i + ".json")));
      assert.equal(manifest.capabilities.sha256, inventory.capabilities_sha256);
      assert.equal(manifest.defaults.orchestration.mode, "rust");
      assert.ok(manifest.runtime_files["verify.py"]);
    }
    assert.deepEqual(
      readFileSync(resolve(work, "1.zip")),
      readFileSync(resolve(work, "2.zip")),
    );
    assert.equal(readFileSync(resolve(work, "source-1/.gitignore"), "utf8"), "/dist/\n");
    if (process.platform !== "win32") {
      execFileSync(resolve(work, "source-1/build.sh"), [], {
        cwd: work,
        env: { ...process.env, DEVDESK_SDK: sdk.root,
          DEVDESK_PYTHON: process.env.DEVDESK_PYTHON ?? resolve(root, ".venv/bin/python") },
      });
      assert.deepEqual(
        readFileSync(resolve(work, "source-1/dist", plan.domain.id + "-" + plan.domain.version + ".zip")),
        readFileSync(resolve(work, "1.zip")),
      );
    }
    const build = (revision, previous) => {
      const next = structuredClone(plan);
      next.compute.scale = revision + 1;
      next.domain.revision = revision;
      next.domain.version = plan.domain.version;
      const file = "next-" + revision;
      writeFileSync(resolve(work, file + ".json"), JSON.stringify(next));
      command(
        "build-report",
        file + ".json",
        "--out",
        file + ".zip",
        "--manifest",
        file + ".manifest.json",
        "--previous-archive",
        previous,
      );
      const receipt = JSON.parse(
        readFileSync(resolve(work, file + ".manifest.json")),
      );
      assert.equal(receipt.previous.retained.length, revision - 1);
      assert.equal(
        receipt.defaults.standard_ref,
        plan.domain.id + ".standard:" + revision,
      );
      const prior = unzip(readFileSync(resolve(work, previous)));
      const current = unzip(readFileSync(resolve(work, file + ".zip")));
      for (const [path, data] of Object.entries(prior)) {
        if (
          /^configurations\/(spec|delivery_type|workflow|standard)\//.test(path)
        )
          assert.deepEqual(current[path], data, path);
      }
      const entities = "configurations/entity-types/model.json";
      for (const [ref, entry] of Object.entries(JSON.parse(prior[entities])))
        assert.deepEqual(JSON.parse(current[entities])[ref], entry);
      return file + ".zip";
    };
    build(3, build(2, "1.zip"));
    assert.throws(
      () =>
        command(
          "build-report",
          "plan.json",
          "--out",
          "bad.zip",
          "--previous-archive",
          "1.zip",
        ),
      /对象修订重复/,
    );
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test("Report generation selects the available material tool revision", () => {
  const tools = new Map(sdk.tools);
  const tool = tools.get(capability);
  tools.delete(capability);
  const reference = "builtin-tool-material-process:99";
  tools.set(reference, tool);
  const target = { ...sdk, tools };
  const files = compile(reportModel(plan, "rust", target), target);
  const workflow = [...files.values()].find(source => source.type === "workflow");
  assert.equal(workflow.data.steps[0].executor.tool_ref, reference);
});
