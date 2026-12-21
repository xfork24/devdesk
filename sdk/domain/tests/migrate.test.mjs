import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { migrateToV3 } from "../lib/migrate.mjs";
import { bundleServices, mergeServices } from "../lib/layout.mjs";
import { writePackage } from "./helpers.mjs";

const schema = { type: "object" };
const service = (name) => ({ id: `p.${name}`, version: 1, title: name, handler: `p.${name}`, modes: ["none"], input_schema: schema, output_schema: schema });
const v2 = (worker) => writePackage({
  "domain.json": {
    id: "p", version: "1.0.0", services: [service("a"), service("b")],
    runtime: { entry: "runtime/worker.mjs", handlers: { "p.a": {}, "p.b": {}, "p.hook": {} } },
  },
  "runtime/worker.mjs": worker,
});

test("按处理器拆分：共用声明进 shared/common，私有声明进服务目录，钩子留在 runtime", async () => {
  const root = v2([
    "// 头注释",
    "const hook = \"p.hook\";",
    "// 共用",
    "function shared(x) {",
    "  return x + 1;",
    "}",
    "function onlyA() { return shared(1); }",
    "export function helper() { return 2; }",
    "export const handlers = {",
    "  \"p.a\": () => onlyA(),",
    "  \"p.b\": () => shared(2),",
    "  [hook]: () => helper(),",
    "};",
    "",
  ].join("\n"));
  const report = migrateToV3(root);
  assert.deepEqual(report.shared.common.declarations, ["shared"]);
  assert.deepEqual(report.services["p.a"].declarations, ["onlyA"]);
  assert.deepEqual(report.hooks, ["p.hook"]);
  const declared = JSON.parse(readFileSync(path.join(root, "domain.json"), "utf8"));
  assert.equal(declared.services, undefined);
  assert.equal(declared.runtime.handlers["p.a"].entry, "services/a/handler.mjs");
  const { dirs, libs } = mergeServices(root, declared);
  const { files } = bundleServices(root, dirs, libs);
  const loaded = {};
  for (const name of ["a", "b"]) {
    const file = path.join(root, `${name}.bundle.mjs`);
    (await import("node:fs")).writeFileSync(file, files.get(`services/${name}/handler.mjs`));
    loaded[name] = (await import(file)).handlers;
  }
  assert.equal(loaded.a["p.a"](), 2);
  assert.equal(loaded.b["p.b"](), 3);
  const hooks = readFileSync(path.join(root, "runtime/worker.mjs"), "utf8");
  assert.match(hooks, /export function helper/);
  assert.doesNotMatch(hooks, /onlyA/);
});

test("看不懂的 worker 原样放进 shared/legacy，并记待拆", () => {
  const root = v2("export const handlers = {};\nhandlers[\"p.a\"] = () => 1;\nhandlers[\"p.b\"] = () => 2;\nhandlers[\"p.hook\"] = () => 3;\n");
  const report = migrateToV3(root);
  assert.equal(report.legacy, "shared/legacy");
  assert.match(report.todo.join(), /整体放进 shared\/legacy/);
  assert.ok(existsSync(path.join(root, "shared/legacy/src/index.mjs")));
  assert.match(readFileSync(path.join(root, "services/a/src/handler.mjs"), "utf8"), /legacy\["p\.a"\]/);
});
