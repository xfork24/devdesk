import assert from "node:assert/strict";
import test from "node:test";
import { discoverCapabilities } from "../../../sdk/domain/lib/capability-discovery.mjs";
import { Failure } from "../../../sdk/domain/lib/sdk.mjs";

const handlerName = "example.report.read";
const rpcName = "example.report.list";
const emptySdk = { tools: new Map() };

function catalog(overrides = {}) {
  return {
    host_version: "1.0.0",
    package_format: 2,
    domain_protocol: 3,
    extensions: [],
    core_inputs: [],
    platform_handlers: [],
    rpc: [],
    ...overrides,
  };
}

function discovery(platformHandlers, rpc) {
  return {
    schema_version: 1,
    handlers: Object.fromEntries(platformHandlers.map((name) => [name, {
      layer: "L0",
      extension: null,
      read_only_agent_call: true,
      requires_network: false,
      requires_runtime_lease: false,
      reconciliation: "none",
    }])),
    rpc: Object.fromEntries(rpc.map((name) => [name, {
      layer: "L0",
      extension: null,
      access: "read",
      scope: null,
      precondition: null,
    }])),
  };
}

function assertContainerFailure(snapshot, field) {
  assert.throws(() => discoverCapabilities(emptySdk, snapshot), (error) => {
    assert.ok(error instanceof Failure, "Expected an SDK Failure");
    const paths = error.message.match(/\bdiscovery(?:\.[\w]+)*/g) ?? [];
    assert.ok(paths.includes(field), `Expected the exact field path ${field} in: ${error.message}`);
    assert.match(error.message, /JSON\s*(?:对象|object)/i);
    return true;
  });
}

function assertResult(result, snapshot, expectedDiscovery, tools = {}) {
  assert.deepEqual(result, {
    host_version: snapshot.host_version,
    package_format: snapshot.package_format,
    domain_protocol: snapshot.domain_protocol,
    extensions: snapshot.extensions,
    core_inputs: snapshot.core_inputs,
    platform_handlers: snapshot.platform_handlers,
    rpc: snapshot.rpc,
    discovery: expectedDiscovery,
    tools,
  });
  assert.strictEqual(result.discovery, expectedDiscovery);
}

const invalidTypes = [
  ["array", []],
  ["empty string", ""],
  ["nonempty string", "invalid"],
  ["false", false],
  ["true", true],
  ["zero", 0],
  ["one", 1],
];

for (const [label, value] of invalidTypes) {
  test(`AC-1 discovery rejects ${label}`, () => {
    assertContainerFailure(catalog({ discovery: value }), "discovery");
  });
}

for (const field of ["handlers", "rpc"]) {
  const invalidTables = [...invalidTypes, ["null", null], ["explicit undefined", undefined]];
  for (const [label, value] of invalidTables) {
    test(`AC-2 discovery.${field} rejects ${label}`, () => {
      const details = discovery([], []);
      details[field] = value;
      assertContainerFailure(catalog({ discovery: details }), `discovery.${field}`);
    });
  }
  test(`AC-2 discovery.${field} rejects an omitted property`, () => {
    const details = discovery([], []);
    delete details[field];
    assertContainerFailure(catalog({ discovery: details }), `discovery.${field}`);
  });
}

for (const [label, overrides] of [
  ["omitted discovery", {}],
  ["explicit undefined discovery", { discovery: undefined }],
  ["null discovery", { discovery: null }],
]) {
  test(`AC-3 lightweight mode accepts ${label}`, () => {
    const snapshot = catalog({ platform_handlers: [handlerName], rpc: [rpcName], ...overrides });
    assertResult(discoverCapabilities(emptySdk, snapshot), snapshot, null);
  });
}

for (const [label, platformHandlers, rpc] of [
  ["both tables empty", [], []],
  ["only handlers populated", [handlerName], []],
  ["only rpc populated", [], [rpcName]],
  ["both tables populated", [handlerName], [rpcName]],
]) {
  test(`AC-4 detail mode accepts ${label}`, () => {
    const details = discovery(platformHandlers, rpc);
    const snapshot = catalog({ platform_handlers: platformHandlers, rpc, discovery: details });
    assertResult(discoverCapabilities(emptySdk, snapshot), snapshot, details);
  });
}

const detailMismatch = {
  constructor: Failure,
  message: "Host 的能力详情与登记列表不一致",
};

function populatedCatalog() {
  return catalog({
    platform_handlers: [handlerName],
    rpc: [rpcName],
    discovery: discovery([handlerName], [rpcName]),
  });
}

test("AC-5 rejects an unsupported discovery version with the existing diagnostic", () => {
  const snapshot = populatedCatalog();
  snapshot.discovery.schema_version = 2;
  assert.throws(() => discoverCapabilities(emptySdk, snapshot), detailMismatch);
});

for (const [table, list, name] of [
  ["handlers", "platform_handlers", handlerName],
  ["rpc", "rpc", rpcName],
]) {
  test(`AC-5 ${table} rejects a registration without matching details`, () => {
    const snapshot = populatedCatalog();
    delete snapshot.discovery[table][name];
    assert.throws(() => discoverCapabilities(emptySdk, snapshot), detailMismatch);
  });
  test(`AC-5 ${table} rejects details without a matching registration`, () => {
    const snapshot = populatedCatalog();
    snapshot[list] = [];
    assert.throws(() => discoverCapabilities(emptySdk, snapshot), detailMismatch);
  });
}

for (const mode of ["lightweight", "detail"]) {
  for (const available of [true, false]) {
    test(`AC-6 ${mode} mode reports a platform tool as ${available ? "available" : "unavailable"}`, () => {
      const reference = "example.report:1";
      const tool = {
        implementation: "platform",
        qualified_name: handlerName,
        input_schema: { type: "object" },
        output_schema: { type: "string" },
        capabilities: ["example.report"],
      };
      const sdk = { tools: new Map([[reference, tool]]) };
      const platformHandlers = [available ? handlerName : "example.other.read"];
      const rpc = [rpcName];
      const details = mode === "detail" ? discovery(platformHandlers, rpc) : null;
      const snapshot = catalog({ platform_handlers: platformHandlers, rpc, discovery: details });

      assertResult(discoverCapabilities(sdk, snapshot), snapshot, details, {
        [reference]: {
          handler: handlerName,
          available,
          input_schema: tool.input_schema,
          output_schema: tool.output_schema,
          required_capabilities: tool.capabilities,
        },
      });
    });
  }
}
