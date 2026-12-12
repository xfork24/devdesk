import assert from "node:assert/strict";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { discoverCapabilities } from "../../../sdk/domain/lib/capability-discovery.mjs";
import { Failure, loadSdk } from "../../../sdk/domain/lib/sdk.mjs";

const sdk = { tools: new Map() };
const handlerName = "workflow.outputs.read";
const rpcName = "query.facts";
const handlers = {
  [handlerName]: {
    layer: "L0",
    extension: null,
    read_only_agent_call: true,
    requires_network: false,
    requires_runtime_lease: false,
    reconciliation: "none",
  },
};
const rpc = {
  [rpcName]: {
    layer: "L0",
    extension: null,
    access: "read",
    scope: null,
    precondition: null,
  },
};

const catalog = {
  platform_handlers: [handlerName],
  rpc: [rpcName],
  extensions: [],
  core_inputs: ["domain.entities"],
};
const details = { schema_version: 1, handlers, rpc };

const invalidValues = [
  ["01 array", []],
  ["02 empty string", ""],
  ["03 nonempty string", "invalid"],
  ["04 false", false],
  ["05 true", true],
  ["06 zero", 0],
  ["07 one", 1],
];

function behavior(name, verify) {
  test(name, (context) => {
    verify();
    context.diagnostic(name + " passed");
  });
}

function expectFailure(input, diagnostic) {
  assert.throws(
    () => discoverCapabilities(sdk, input),
    (error) => {
      assert.ok(error instanceof Failure, "Expected SDK Failure");
      assert.match(error.message, diagnostic);
      return true;
    },
    "Expected discoverCapabilities to reject the snapshot",
  );
}

for (const [label, discovery] of invalidValues) {
  behavior("AC-1 " + label, () => {
    expectFailure({ ...catalog, discovery }, /\bdiscovery\b(?!\.)/u);
  });
}

for (const [acceptance, field, list, diagnostic] of [
  ["AC-2", "handlers", "platform_handlers", /\bdiscovery\.handlers\b/u],
  ["AC-3", "rpc", "rpc", /\bdiscovery\.rpc\b/u],
]) {
  const base = { ...catalog, [list]: [] };
  const otherDetails = { ...details };
  delete otherDetails[field];
  for (const [label, value] of [
    ...invalidValues,
    ["08 null", null],
    ["09 undefined", undefined],
  ]) {
    behavior(acceptance + " " + label, () => {
      const discovery = { ...otherDetails, [field]: value };
      expectFailure({ ...base, discovery }, diagnostic);
    });
  }
  behavior(acceptance + " 10 omitted", () => {
    expectFailure({ ...base, discovery: otherDetails }, diagnostic);
  });
  behavior(acceptance + " 11 inherited", () => {
    const discovery = Object.assign(Object.create({ [field]: {} }), otherDetails);
    expectFailure({ ...base, discovery }, diagnostic);
  });
}

for (const [label, input] of [
  ["01 omitted", catalog],
  ["02 undefined", { ...catalog, discovery: undefined }],
  ["03 null", { ...catalog, discovery: null }],
]) {
  behavior("AC-4 " + label, () => {
    const snapshot = discoverCapabilities(sdk, input);
    assert.equal(snapshot.discovery, null);
    assert.deepEqual(snapshot.platform_handlers, catalog.platform_handlers);
    assert.deepEqual(snapshot.rpc, catalog.rpc);
    assert.deepEqual(snapshot.extensions, catalog.extensions);
    assert.deepEqual(snapshot.core_inputs, catalog.core_inputs);
  });
}

for (const [label, handlerTable, rpcTable, handlerList, rpcList] of [
  ["01 both empty", {}, {}, [], []],
  ["02 handlers empty", {}, rpc, [], [rpcName]],
  ["03 rpc empty", handlers, {}, [handlerName], []],
  ["04 both populated", handlers, rpc, [handlerName], [rpcName]],
]) {
  behavior("AC-5 " + label, () => {
    const snapshot = discoverCapabilities(sdk, {
      ...catalog,
      platform_handlers: handlerList,
      rpc: rpcList,
      discovery: { schema_version: 1, handlers: handlerTable, rpc: rpcTable },
    });
    assert.deepEqual(snapshot.discovery.handlers, handlerTable);
    assert.deepEqual(snapshot.discovery.rpc, rpcTable);
    assert.deepEqual(snapshot.platform_handlers, handlerList);
    assert.deepEqual(snapshot.rpc, rpcList);
  });
}

behavior("AC-6 01 version 1", () => {
  const snapshot = discoverCapabilities(sdk, { ...catalog, discovery: details });
  assert.equal(snapshot.discovery.schema_version, 1);
});

const mismatch = /^Host 的能力详情与登记列表不一致$/u;
for (const [label, changes] of [
  ["02 version 2", { schema_version: 2 }],
  ["03 handlers key mismatch", { handlers: { "workflow.cancel": handlers[handlerName] } }],
  ["04 rpc key mismatch", { rpc: { "query.other": rpc[rpcName] } }],
]) {
  behavior("AC-6 " + label, () => {
    expectFailure({ ...catalog, discovery: { ...details, ...changes } }, mismatch);
  });
}

behavior("AC-6 05 legal handler list", () => {
  const snapshot = discoverCapabilities(sdk, { ...catalog, discovery: details });
  assert.deepEqual(snapshot.platform_handlers, [handlerName]);
});

behavior("AC-6 06 legal rpc list", () => {
  const snapshot = discoverCapabilities(sdk, { ...catalog, discovery: details });
  assert.deepEqual(snapshot.rpc, [rpcName]);
});

behavior("AC-6 07 tool availability", () => {
  const root = fileURLToPath(new URL("../../../sdk/domain/", import.meta.url));
  const registeredSdk = loadSdk({ flag: root, env: {} });
  const snapshot = discoverCapabilities(registeredSdk, { ...catalog, discovery: details });
  assert.equal(snapshot.tools["builtin-tool-workflow-outputs-read:3"]?.available, true);
  assert.equal(snapshot.tools["builtin-tool-workflow-cancel:3"]?.available, false);
});
