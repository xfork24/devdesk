import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { canonicalJson, compareServices, serviceDigests } from "../lib/service-digests.mjs";

const table = JSON.parse(readFileSync(new URL("./fixtures/service-digests.json", import.meta.url), "utf8"));

// 同一张表由 devdesk-adapters 的 service_digests_agree_with_the_sdk_case_table 核对 Host 一侧。
test("与 Host 的 service_digests 共用的用例表", () => {
  for (const item of table.cases) {
    const files = Object.fromEntries(Object.entries(item.files).map(([name, text]) => [name, Buffer.from(text)]));
    assert.deepEqual(serviceDigests(item.manifest, files), item.expected, item.name);
  }
});

test("规范化 JSON 按键的字节序排列、紧凑输出（serde_json 的 BTreeMap 顺序）", () => {
  assert.equal(canonicalJson({ b: 1, B: [true, null], 中: "\n", a: { z: 1, y: "\"" } }), '{"B":[true,null],"a":{"y":"\\"","z":1},"b":1,"中":"\\n"}');
});

test("R10 对比列出共享库变更影响的服务", () => {
  const manifest = (code) => ({
    services: ["a", "b", "c"].map((name) => ({ id: `p.${name}`, version: 1, handler: `p.${name}.h` })),
    runtime: { entry: "runtime/worker.mjs", handlers: Object.fromEntries(["a", "b", "c"].map((n) => [`p.${n}.h`, { entry: `services/${n}/handler.mjs` }])) },
    code,
  });
  const bundle = (lib, own) => Buffer.from(`// devdesk-domain bundle 1: x\n// 生成\n// modules: shared/u/src/index.mjs@${lib} services/x/src/handler.mjs@${own}\n`);
  const before = { manifest: manifest(), files: { "services/a/handler.mjs": bundle("1", "a"), "services/b/handler.mjs": bundle("1", "b"), "services/c/handler.mjs": Buffer.from("plain") } };
  const after = { manifest: manifest(), files: { "services/a/handler.mjs": bundle("2", "a"), "services/b/handler.mjs": bundle("2", "b"), "services/c/handler.mjs": Buffer.from("plain") } };
  const report = compareServices(before, after);
  assert.deepEqual(report.unchanged, ["p.c:1"]);
  assert.deepEqual(report.shared_impact, { u: ["p.a:1", "p.b:1"] });
  assert.deepEqual(report.changed[0].modules_changed, ["shared/u/src/index.mjs"]);
});
