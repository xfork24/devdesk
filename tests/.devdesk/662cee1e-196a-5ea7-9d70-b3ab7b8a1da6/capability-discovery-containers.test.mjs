import assert from "node:assert/strict";
import test from "node:test";
import { discoverCapabilities } from "../../../sdk/domain/lib/capability-discovery.mjs";
import { Failure } from "../../../sdk/domain/lib/sdk.mjs";

const emptyCatalog = {
  version: "1.2.3",
  package_format: 2,
  domain_protocol: 3,
  platform_handlers: [],
  extensions: [],
  core_inputs: [],
  rpc: [],
};
const emptyDiscovery = { schema_version: 1, handlers: {}, rpc: {} };
const emptySdk = { tools: new Map() };

const handlerName = "sample.inspect";
const rpcName = "query.facts";
const handlerEntry = {
  layer: "L1",
  extension: "sample",
  read_only_agent_call: true,
  requires_network: false,
  requires_runtime_lease: false,
  reconciliation: "none",
};
const rpcEntry = {
  layer: "L0",
  extension: null,
  access: "read",
  scope: null,
  precondition: null,
};
const handlersTable = { [handlerName]: handlerEntry };
const rpcTable = { [rpcName]: rpcEntry };
const fullDiscovery = { schema_version: 1, handlers: handlersTable, rpc: rpcTable };
const fullLists = {
  platform_handlers: [handlerName],
  extensions: ["sample"],
  core_inputs: ["sample.input"],
  rpc: [rpcName],
};

function scenario(name, verify) {
  test(name, (t) => {
    verify();
    t.diagnostic(name);
  });
}

function rejectsDiscovery(catalog, diagnostic) {
  let threw = false;
  let error;
  try {
    discoverCapabilities(emptySdk, catalog);
  } catch (caught) {
    threw = true;
    error = caught;
  }

  assert.equal(threw, true, `Expected discoverCapabilities to throw with diagnostic ${diagnostic}`);
  assert.equal(error?.constructor === Failure, true, "Expected the SDK Failure type");
  assert.match(error.message, diagnostic);
}

const invalidValues = [
  ["array", []],
  ["empty string", ""],
  ["nonempty string", "text"],
  ["false", false],
  ["true", true],
  ["zero", 0],
  ["one", 1],
];

for (const [label, value] of invalidValues) {
  scenario(`AC-1 discovery is ${label}`, () => {
    rejectsDiscovery({ ...emptyCatalog, discovery: value }, /\bdiscovery\b(?!\.[A-Za-z_$])/);
  });
}

for (const [field, diagnostic] of [
  ["handlers", /\bdiscovery\.handlers\b(?!\.[A-Za-z_$])/],
  ["rpc", /\bdiscovery\.rpc\b(?!\.[A-Za-z_$])/],
]) {
  for (const [label, value] of [...invalidValues, ["null", null], ["undefined", undefined]]) {
    scenario(`AC-2 discovery.${field} is ${label}`, () => {
      const discovery = { ...emptyDiscovery, [field]: value };
      rejectsDiscovery({ ...emptyCatalog, discovery }, diagnostic);
    });
  }

  scenario(`AC-2 discovery.${field} is omitted`, () => {
    const discovery = { ...emptyDiscovery };
    delete discovery[field];
    rejectsDiscovery({ ...emptyCatalog, discovery }, diagnostic);
  });
}

for (const [label, details] of [
  ["omitted", {}],
  ["explicitly undefined", { discovery: undefined }],
  ["explicitly null", { discovery: null }],
]) {
  scenario(`AC-3 discovery is ${label}`, () => {
    const snapshot = discoverCapabilities(emptySdk, { ...emptyCatalog, ...details });
    assert.deepEqual(snapshot, {
      host_version: "1.2.3",
      package_format: 2,
      domain_protocol: 3,
      platform_handlers: [],
      extensions: [],
      core_inputs: [],
      rpc: [],
      discovery: null,
      tools: {},
    });
  });
}

for (const [label, handlers, rpc, registeredHandlers, registeredRpc] of [
  ["both tables empty", {}, {}, [], []],
  ["only handlers empty", {}, rpcTable, [], [rpcName]],
  ["only rpc empty", handlersTable, {}, [handlerName], []],
  ["both tables populated", handlersTable, rpcTable, [handlerName], [rpcName]],
]) {
  scenario(`AC-4 ${label}`, () => {
    const discovery = { schema_version: 1, handlers, rpc };
    const snapshot = discoverCapabilities(emptySdk, {
      ...emptyCatalog,
      platform_handlers: registeredHandlers,
      rpc: registeredRpc,
      discovery,
    });
    assert.deepEqual(snapshot.discovery, discovery);
    assert.deepEqual(snapshot.platform_handlers, registeredHandlers);
    assert.deepEqual(snapshot.rpc, registeredRpc);
  });
}

scenario("AC-5 discovery version 1 is supported", () => {
  const snapshot = discoverCapabilities(emptySdk, { ...emptyCatalog, discovery: emptyDiscovery });
  assert.equal(snapshot.discovery.schema_version, 1);
});

scenario("AC-5 discovery version 2 is rejected", () => {
  const discovery = { ...emptyDiscovery, schema_version: 2 };
  rejectsDiscovery({ ...emptyCatalog, discovery }, /能力详情/);
});

scenario("AC-5 only handler keys mismatch", () => {
  rejectsDiscovery({
    ...emptyCatalog,
    ...fullLists,
    platform_handlers: ["sample.other"],
    discovery: fullDiscovery,
  }, /能力详情/);
});

scenario("AC-5 only RPC keys mismatch", () => {
  rejectsDiscovery({
    ...emptyCatalog,
    ...fullLists,
    rpc: ["query.other"],
    discovery: fullDiscovery,
  }, /能力详情/);
});

const toolReference = "sample.inspect:1";
const inputSchema = { type: "object" };
const outputSchema = { type: "boolean" };
const requiredCapabilities = ["sample.read"];
const sdkWithTool = {
  tools: new Map([[toolReference, {
    implementation: "platform",
    qualified_name: handlerName,
    input_schema: inputSchema,
    output_schema: outputSchema,
    capabilities: requiredCapabilities,
  }]]),
};

for (const [mode, populatedDetails, emptyDetails] of [
  ["lightweight", {}, {}],
  ["detailed", { discovery: fullDiscovery }, { discovery: emptyDiscovery }],
]) {
  scenario(`AC-5 ${mode} mode preserves valid lists`, () => {
    const catalog = { ...emptyCatalog, ...fullLists, ...populatedDetails };
    const { platform_handlers, extensions, core_inputs, rpc } = discoverCapabilities(emptySdk, catalog);
    assert.deepEqual({ platform_handlers, extensions, core_inputs, rpc }, fullLists);
  });

  for (const [label, catalog, available] of [
    ["available", { ...emptyCatalog, ...fullLists, ...populatedDetails }, true],
    ["unavailable", { ...emptyCatalog, ...emptyDetails }, false],
  ]) {
    scenario(`AC-5 ${mode} mode tool is ${label}`, () => {
      const snapshot = discoverCapabilities(sdkWithTool, catalog);
      assert.deepEqual(snapshot.tools[toolReference], {
        handler: handlerName,
        available,
        input_schema: inputSchema,
        output_schema: outputSchema,
        required_capabilities: requiredCapabilities,
      });
    });
  }
}
