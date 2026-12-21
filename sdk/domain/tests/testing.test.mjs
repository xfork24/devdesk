import assert from "node:assert/strict";
import test from "node:test";
import { effectProblems, loadService, runService } from "../testing.mjs";
import { contract, declaration, writePackage } from "./helpers.mjs";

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
