import assert from "node:assert/strict";
import test from "node:test";
import { effectProblems, loadService, runService } from "../testing.mjs";
import { contract, declaration, writePackage } from "./helpers.mjs";

test("recognize 的区域表在每页复用，拒绝超出 Host 限额的效果", () => {
  const materials = Array.from({ length: 8 }, (_, i) => "f" + i);
  const regions = Array.from({ length: 12 }, (_, i) => ({ key: "k" + i, rect: [0, 0, 1, 1] }));
  const check = (files, boxes) => effectProblems({
    kind: "material", operation: "recognize", materials: files, regions: boxes,
  });
  assert.deepEqual(check(materials, regions), []);
  assert.deepEqual(check(["f"], undefined), []);
  assert.match(check([], regions).join(), /1–8/);
  assert.match(check([...materials, "f8"], regions).join(), /1–8/);
  assert.match(check(["f"], []).join(), /1–12/);
  assert.match(check(["a", "b"], [...regions, ...regions.slice(0, 6)]).join(), /1–12/);
});

test("测试夹具按两步文件协议逐步运行并校验 effect", async () => {
  const root = writePackage({
    "domain.json": declaration("p", ["a"]),
    "services/a/service.json": contract("p", "a"),
    "services/a/src/handler.mjs": [
      "export const handlers = { \"p.a.process\": ({ state, receipt, input }) => {",
      "  if (!input.ok) throw Object.assign(new Error(\"不行\"), { code: \"bad\" });",
      "  if (!state) return { state: { saved: true }, effect: { kind: \"file\", name: \"r.json\", content: {} } };",
      "  return { state: null, effect: { kind: \"complete\", files: [receipt.file_id], result: { ok: true } } };",
      "} };",
      "",
    ].join("\n"),
  });
  const service = await loadService(root, "a");
  const run = await runService(service, { input: { ok: true }, receipts: [{ file_id: "f1" }] });
  assert.deepEqual(run.steps.map((step) => step.effect.kind), ["file", "complete"]);
  assert.deepEqual(run.last.effect.files, ["f1"]);
  const refused = await runService(service, { input: {} });
  assert.deepEqual(refused.last.error, { code: "bad", message: "不行" });
  assert.match(effectProblems({ kind: "complete", files: [{ name: "x" }], result: {} }).join(), /file_id 字符串数组/);
  assert.match(effectProblems({ kind: "interaction", role: "r", actions: ["ok"] }, { modes: ["none"] }).join(), /interactive/);
  assert.match(effectProblems({ kind: "material", operation: "recognize" }, { materials: [] }).join(), /没有授权材料操作/);
});

test("跨请求状态夹具按 Host 的顶层身份和受理时间回放材料文件", async () => {
  const observed = [];
  const service = {
    contract: { operations: { read: { effect: "state_get" } }, materials: ["sheet_write"] },
    handler: ({ requester_id, created_at, receipt }) => {
      observed.push([requester_id, created_at]);
      return { state: null, effect: receipt
        ? { kind: "complete", files: [receipt.output.file_id], result: {} }
        : { kind: "material", operation: "sheet_write" } };
    },
  };
  const run = await runService(service, {
    requester_id: "author", created_at: 42, input: { requester_id: "forged", created_at: 99 },
    receipts: [{ output: { file_id: "f1" } }],
  });
  assert.deepEqual(observed, [["author", 42], ["author", 42]]);
  assert.deepEqual(run.last.effect.files, ["f1"]);
});
