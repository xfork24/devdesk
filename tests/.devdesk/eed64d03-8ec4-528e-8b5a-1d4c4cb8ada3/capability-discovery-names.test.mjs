import assert from "node:assert/strict";
import test from "node:test";
import { discoverCapabilities } from "../../../sdk/domain/lib/capability-discovery.mjs";
import { Failure } from "../../../sdk/domain/lib/sdk.mjs";

// The shared name is valid in both lists. Padded and case-distinct names are
// preserved, and the RPC name "alpha" does not register a platform handler.
const handlers = ["zeta", " alpha ", "Beta", "beta"];
const rpcNames = ["zeta", "alpha"];
const sdk = {
  tools: new Map([
    ["registered:1", { implementation: "platform", qualified_name: " alpha " }],
    ["unregistered:1", { implementation: "platform", qualified_name: "alpha" }],
    ["other:1", { implementation: "wasm", qualified_name: " alpha " }],
  ]),
};

function snapshot(detailed, platformHandlers = handlers, rpc = rpcNames) {
  const catalog = {
    platform_handlers: [...platformHandlers],
    rpc: [...rpc],
    extensions: [],
    core_inputs: [],
  };
  if (detailed) {
    catalog.discovery = {
      schema_version: 1,
      handlers: Object.fromEntries(platformHandlers.map((name) => [name, {}])),
      rpc: Object.fromEntries(rpc.map((name) => [name, {}])),
    };
  }
  return catalog;
}

const invalidNames = [
  { label: "duplicate", names: ["alpha", "alpha"], index: 1, reason: /重复/ },
  { label: "empty string", names: [""], index: 0, reason: /空字符串|不能为空|不得为空|非空白字符串/ },
  { label: "whitespace only", names: [" \t"], index: 0, reason: /空白/ },
  { label: "non-string", names: [42], index: 0, reason: /字符串/ },
];

const successCases = [
  { label: "nonempty lists", platformHandlers: handlers, rpc: rpcNames, available: true },
  { label: "empty platform_handlers", platformHandlers: [], rpc: rpcNames, available: false },
  { label: "empty rpc", platformHandlers: handlers, rpc: [], available: true },
];

for (const { shape, detailed, acceptance } of [
  { shape: "lightweight", detailed: false, acceptance: { platform_handlers: "AC-1", rpc: "AC-2" } },
  { shape: "detailed", detailed: true, acceptance: { platform_handlers: "AC-3", rpc: "AC-4" } },
]) {
  for (const field of ["platform_handlers", "rpc"]) {
    for (const { label, names, index, reason } of invalidNames) {
      test(`${acceptance[field]} ${shape} ${field} rejects ${label}`, () => {
        const catalog = { ...snapshot(detailed), [field]: [...names] };
        assert.throws(() => discoverCapabilities(sdk, catalog), (error) => {
          assert.ok(error instanceof Failure, "expected an SDK Failure");
          assert.ok(error.message.includes(`${field}[${index}]`), error.message);
          assert.match(error.message, reason);
          if (detailed) assert.match(error.message, /能力详情/);
          return true;
        });
      });
    }
  }

  for (const { label, platformHandlers, rpc, available } of successCases) {
    test(`AC-5 ${shape} accepts ${label}`, () => {
      const catalog = snapshot(detailed, platformHandlers, rpc);
      const expectedDetails = structuredClone(catalog.discovery ?? null);
      const result = discoverCapabilities(sdk, catalog);

      assert.deepEqual(result.platform_handlers, platformHandlers);
      assert.deepEqual(result.rpc, rpc);
      assert.deepEqual(result.discovery, expectedDetails);
      assert.deepEqual(Object.keys(result.tools).sort(), ["registered:1", "unregistered:1"]);
      assert.equal(result.tools["registered:1"].available, available);
      assert.equal(result.tools["unregistered:1"].available, false);
    });
  }
}

test("AC-6 valid names still require matching detail keys", () => {
  const catalog = snapshot(true);
  catalog.discovery.rpc = { zeta: {}, "different.rpc": {} };
  assert.throws(() => discoverCapabilities(sdk, catalog), {
    constructor: Failure,
    message: /能力详情与登记列表不一致/,
  });
});
