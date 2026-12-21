import assert from "node:assert/strict";
import test from "node:test";
import { isSourceOnly, mergeServices, SOURCE_ONLY_SERVICE_FIELDS } from "../lib/layout.mjs";
import { contract, declaration, writePackage } from "./helpers.mjs";

const handler = (name) => `export const handlers = { "p.${name}.process": () => ({}) };\n`;

test("service.json 合并进 services[]，只在源码里的字段不进清单", () => {
  const root = writePackage({
    "domain.json": { ...declaration("p", ["a"]), services: [contract("p", "inline", { handler: undefined })] },
    "services/a/service.json": contract("p", "a", { owns: { entity_types: ["p.t:1"] }, limits: { timeout_s: 5 } }),
    "services/a/src/handler.mjs": handler("a"),
  });
  const { declared } = mergeServices(root, JSON.parse(JSON.stringify(declaration("p", ["a"]))));
  const a = declared.services.find((s) => s.id === "p.a");
  for (const key of SOURCE_ONLY_SERVICE_FIELDS) assert.ok(!(key in a));
});

test("同一服务不能既内联又有 service.json；目录名必须是服务短名", () => {
  const inline = writePackage({
    "domain.json": declaration("p", ["a"]),
    "services/a/service.json": contract("p", "a"),
    "services/a/src/handler.mjs": handler("a"),
  });
  assert.throws(
    () => mergeServices(inline, { ...declaration("p", ["a"]), services: [contract("p", "a")] }),
    /同时内联在 domain\.json 和 services\/a\/service\.json/,
  );
  const misnamed = writePackage({ "services/a/service.json": contract("p", "b"), "services/a/src/handler.mjs": handler("a") });
  assert.throws(() => mergeServices(misnamed, declaration("p", ["a"])), /id 必须是 p\.a/);
  const unregistered = writePackage({ "services/a/service.json": contract("p", "a"), "services/a/src/handler.mjs": handler("a") });
  assert.throws(() => mergeServices(unregistered, { id: "p", version: "1", runtime: { entry: "runtime/worker.mjs", handlers: { "p.a.process": {} } } }),
    /没有处理器|必须在 runtime\.handlers 里以/);
});

test("共享库的 lib.json exports 必须等于入口的实际导出", () => {
  const root = writePackage({
    "shared/u/lib.json": { name: "u", version: "1.0.0", exports: ["a", "b"] },
    "shared/u/src/index.mjs": "export const a = 1;\n",
  });
  assert.throws(() => mergeServices(root, { id: "p", version: "1" }), /exports \["a","b"\] 与 src\/index\.mjs 实际导出 \["a"\] 不一致/);
});

test("v3 源码路径不进 ZIP", () => {
  const dirs = [{ name: "a" }];
  for (const name of ["shared/u/src/index.mjs", "tests/x.test.mjs", "package.json", "AGENTS.md", "services/a/src/handler.mjs", "services/a/service.json", "services/a/fixtures/ok.json"])
    assert.ok(isSourceOnly(name, dirs), name);
  for (const name of ["services/a/handler.mjs", "runtime/worker.mjs", "ui/web/x.mjs", "services/other/src/x.mjs"])
    assert.ok(!isSourceOnly(name, dirs), name);
});
