import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { contract, declaration, writePackage } from "./helpers.mjs";

const cli = fileURLToPath(new URL("../cli/devdesk-domain.mjs", import.meta.url));

function check(extra) {
  const root = writePackage({
    "domain.json": { ...declaration("p", ["a"]), businesses: [{ id: "a", title: "A", services: [{ id: "p.a", version: 1 }] }] },
    "services/a/service.json": contract("p", "a", {
      input_schema: { type: "object", required: ["day"], additionalProperties: false, properties: { day: { type: "string" } } },
      ...extra,
    }),
    "services/a/src/handler.mjs": `export const handlers = { "p.a.process": () => ({}) };\n`,
  });
  const run = spawnSync(process.execPath, [cli, "check", path.resolve(root)], { encoding: "utf8" });
  return { status: run.status, text: run.stdout + run.stderr };
}

test("服务的简介、SLO 和示例写进清单并通过检查", () => {
  const run = check({
    description: "把一天的记录整理成日报",
    slo: [{ metric: "completion_p95", mode: "none", target: 600, note: "50 张以内" }, { metric: "success_rate", target: 0.99 }],
    examples: [{ title: "单日", input: { day: "2026-12-24" }, interaction_mode: "none" }],
  });
  assert.equal(run.status, 0, run.text);
});

test("示例必须是服务会接受的输入，说明里的方式必须是服务支持的", () => {
  for (const [extra, expected] of [
    [{ examples: [{ title: "缺日期", input: {} }] }, /examples\[0\]「缺日期」.*day/],
    [{ examples: [{ title: "交互", input: { day: "d" }, interaction_mode: "interactive" }] }, /examples\[0\]\.interaction_mode interactive 不在 modes 中/],
    [{ slo: [{ metric: "completion_p95", mode: "interactive", target: 9 }] }, /slo\[0\]\.mode interactive 不在 modes 中/],
    [{ slo: [{ metric: "success_rate", target: 99 }] }, /slo/],
    [{ slo: [{ metric: "feels_fast", target: 1 }] }, /slo/],
  ]) {
    const run = check(extra);
    assert.notEqual(run.status, 0);
    assert.match(run.text, expected);
  }
});
