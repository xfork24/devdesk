import assert from "node:assert/strict";
import test from "node:test";
import { effectProblems, loadService, runService } from "../testing.mjs";
import { PLATFORM_OPERATIONS } from "../lib/material-operations.mjs";
import { contract, declaration, writePackage } from "./helpers.mjs";

test("recognize 接受任意数量的图片和区域，区域表在每张图复用且 key 不重复", () => {
  const materials = Array.from({ length: 20 }, (_, i) => "f" + i);
  const regions = Array.from({ length: 30 }, (_, i) => ({ key: "k" + i, rect: [0, 0, 1, 1] }));
  const check = (files, boxes) => effectProblems({
    kind: "material", operation: "recognize", materials: files, regions: boxes,
  });
  assert.deepEqual(check(materials, regions), []);
  assert.deepEqual(check(["f"], undefined), []);
  assert.match(check([], regions).join(), /至少一个输入文件/);
  assert.match(check(["f"], []).join(), /至少一个/);
  assert.match(check(["a", "b"], [...regions, ...regions.slice(0, 6)]).join(), /互不相同/);
});

test("每种材料操作缺参数或文件数不对时，本地测试就按平台的登记表指出来", () => {
  const check = (operation, more = {}) => effectProblems({ kind: "material", operation, ...more }).join("；");
  for (const [operation, row] of Object.entries(PLATFORM_OPERATIONS)) {
    const materials = Array.from({ length: row.files_per_call.min }, (_, i) => `f${i}`);
    const problems = check(operation, { materials });
    for (const item of row.requires) assert.ok(problems.includes(item.any.join(" 或 ") + "（" + item.is), `${operation}: ${problems}`);
    if (!row.requires.length) assert.equal(problems, "", operation);
  }
  const document = { replace: { a: "b" } };
  assert.equal(check("word_write", { filename: "a.docx", document }), "");
  assert.match(check("word_write", { document }), /缺少参数 filename（/);
  assert.match(check("image_info", { materials: ["a", "b"] }), /image_info 单次接受 1 个文件，收到 2 个/);
  assert.match(check("ocr"), /平台没有材料操作 ocr/);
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
  const ask = { kind: "interaction", role: "requester", actions: ["ok"], data: {} };
  const asking = { modes: ["interactive"], interactions: [{ role: "requester", answer_schema: { type: "object" } }] };
  assert.match(effectProblems(ask, { modes: ["interactive"] }, "interactive").join(), /schema/);
  assert.deepEqual(effectProblems(ask, asking, "interactive"), []);
  assert.deepEqual(effectProblems({ ...ask, schema: {} }, { modes: ["interactive"] }, "interactive"), []);
  const page = { ...asking, ui: { interaction: { view: "records", cells: "cells" } } };
  assert.match(effectProblems({ ...ask, data: { cells: [{ row: 0, field: "no" }] } }, page, "interactive").join(), /data\.cells 是待确认格列表/);
  assert.deepEqual(effectProblems({ ...ask, data: { keys: [{ key: "0:no" }], cells: [{ row: 0, field: "no" }] } }, page, "interactive"), []);
  assert.deepEqual(effectProblems({ ...ask, data: { cells: [{ key: "0:no", current: "A" }] } }, page, "interactive"), []);
  assert.match(effectProblems({ ...ask, role: "somebody", schema: {} }, asking, "interactive").join(), /role/);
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
        : { kind: "material", operation: "sheet_write", filename: "a.xlsx", document: { sheets: [{ name: "S" }] } } };
    },
  };
  const run = await runService(service, {
    requester_id: "author", created_at: 42, input: { requester_id: "forged", created_at: 99 },
    receipts: [{ output: { file_id: "f1" } }],
  });
  assert.deepEqual(observed, [["author", 42], ["author", 42]]);
  assert.deepEqual(run.last.effect.files, ["f1"]);
});
