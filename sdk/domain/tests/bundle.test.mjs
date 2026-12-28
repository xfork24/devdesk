import assert from "node:assert/strict";
import { realpathSync, symlinkSync, writeFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { mergeServices, bundleServices } from "../lib/layout.mjs";
import { satisfies } from "../lib/bundle.mjs";
import { contract, declaration, writePackage } from "./helpers.mjs";

const lib = (name, exports, body, version = "1.0.0") => ({
  [`shared/${name}/lib.json`]: { name, version, exports },
  [`shared/${name}/src/index.mjs`]: body,
});
const build = (root) => {
  const { dirs, libs } = mergeServices(root, JSON.parse(`${JSON.stringify(declaration("p", ["a", "b"]))}`));
  return bundleServices(root, dirs, libs).files;
};
const base = (extra = {}) => ({
  "domain.json": declaration("p", ["a", "b"]),
  "services/a/service.json": contract("p", "a", { uses: { shared: { util: "^1.0.0" } } }),
  "services/b/service.json": contract("p", "b"),
  "services/b/src/handler.mjs": 'export const handlers = { "p.b.process": () => ({}) };\n',
  ...lib("util", ["sum", "VERSION"], "// 求和\nexport function sum(xs) {\n  return xs.reduce((a, b) => a + b, 0);\n}\nexport const VERSION = 1;\n"),
  ...extra,
});

test("从目录别名构建时处理器内容与真实路径逐字相同", () => {
  const root = realpathSync(writePackage(base({
    "services/a/src/handler.mjs": 'import { sum } from "#shared/util";\nexport const handlers = { "p.a.process": () => sum([]) };\n',
  })));
  const alias = path.join(writePackage({}), "alias");
  symlinkSync(root, alias, "junction");
  assert.deepEqual(build(alias), build(root));
});

test("链接结果逐字保留函数源码，导出与导入照常工作", async () => {
  const root = writePackage(base({
    "services/a/src/handler.mjs": 'import { sum, VERSION as v } from "#shared/util";\nimport * as own from "./own.mjs";\nexport const handlers = { "p.a.process": () => ({ n: sum([1, 2]), v, text: own.text(), source: String(sum) }) };\n',
    "services/a/src/own.mjs": 'const hidden = "私有";\nexport function text() { return `${hidden}:${"}"}`; }\n',
  }));
  const files = build(root);
  const code = files.get("services/a/handler.mjs").toString();
  assert.match(code, /^\/\/ devdesk-domain bundle 1: services\/a\/src\/handler\.mjs \+ util@1\.0\.0/);
  const file = path.join(root, "bundle.mjs");
  writeFileSync(file, code);
  const { handlers } = await import(file);
  const result = handlers["p.a.process"]();
  assert.deepEqual({ ...result, source: undefined }, { n: 3, v: 1, text: "私有:}", source: undefined });
  assert.equal(result.source, "function sum(xs) {\n  return xs.reduce((a, b) => a + b, 0);\n}");
});

test("越界导入构建失败并指出文件和行号", () => {
  const cases = [
    ['// x\nimport { handlers } from "../../b/src/handler.mjs";\n', /services\/a\/src\/handler\.mjs:2: .*只能 import 自己目录/],
    ['import { x } from "#shared/other";\n', /共享库 other 不存在/],
    ['import { sum } from "../../../shared/util/src/index.mjs";\n', /只能经 #shared\/util 导入/],
    ['import fs from "node:fs";\n', /不支持默认导入/],
    ['import { readFileSync } from "node:fs";\n', /不能 import node:fs/],
    ['export default 1;\n', /不支持 export default/],
    ['export let x = 1;\n', /不支持 export let/],
    ['const m = await import("./x.mjs");\n', /不支持动态 import/],
    ['import { nope } from "#shared/util";\n', /没有导出 nope/],
  ];
  for (const [source, message] of cases) {
    const root = writePackage(base({ "services/a/src/handler.mjs": `${source}export const handlers = { "p.a.process": () => ({}) };\n` }));
    assert.throws(() => build(root), message, source);
  }
  const undeclared = writePackage(base({
    "services/a/src/handler.mjs": 'export const handlers = { "p.a.process": () => ({}) };\n',
    "services/b/src/handler.mjs": 'import { sum } from "#shared/util";\nexport const handlers = { "p.b.process": () => sum([]) };\n',
  }));
  assert.throws(() => build(undeclared), /services\/b 没有在 uses\.shared 声明共享库 util/);
  const cycle = writePackage(base({
    "services/a/src/handler.mjs": 'import { y } from "./x.mjs";\nexport const handlers = { "p.a.process": () => y };\n',
    "services/a/src/x.mjs": 'import { handlers } from "./handler.mjs";\nexport const y = 1;\n',
  }));
  assert.throws(() => build(cycle), /循环导入/);
});

test("uses.shared 的版本约束", () => {
  assert.ok(satisfies("1.2.3", "^1.0.0"));
  assert.ok(!satisfies("2.0.0", "^1.0.0"));
  assert.ok(satisfies("1.2.9", "~1.2.0") && !satisfies("1.3.0", "~1.2.0"));
  assert.ok(satisfies("0.2.5", "^0.2.0") && !satisfies("0.3.0", "^0.2.0"));
  assert.ok(satisfies("1.0.0", "1.0.0") && satisfies("9.9.9", "*"));
  const root = writePackage(base({
    "services/a/service.json": contract("p", "a", { uses: { shared: { util: "^2.0.0" } } }),
    "services/a/src/handler.mjs": 'export const handlers = { "p.a.process": () => ({}) };\n',
  }));
  assert.throws(() => build(root), /要求共享库 util@\^2\.0\.0，包里是 1\.0\.0/);
});

test("控制语句后的正则与普通除法按 Node 语义链接", async () => {
  for (const statement of [
    'if (flag) /abc/.test(flag) && hits++;',
    'if (flag) /a"b/.test(flag) && hits++;',
    'if (Boolean((flag))) /* branch */ /a["]b/.test(flag) && hits++;',
    'for (let i = 0; i < 1; i++) /a"b/.test(flag) && hits++;',
    'while (hits === 0 && flag) /a"b/.test(flag) ? hits++ : hits--;',
    'if (flag) /import[(]"x"[)]/.test(flag) && hits++;',
    'if (flag) hits = `x${/a"b/.test(flag)}`.length;',
    'const obj = { if: () => 8 }; hits = obj.if() / (2 + 2) / 2;',
  ]) {
    const handler = `function check(flag) { let hits = 0; ${statement} return hits; }`;
    const entry = "services/a/src/handler.mjs";
    const root = writePackage(base({ [entry]: `${handler}\nexport const handlers = { "p.a.process": check };\n` }));
    const original = (await import(path.join(root, entry))).handlers["p.a.process"];
    const code = build(root).get("services/a/handler.mjs");
    assert.deepEqual(code, build(root).get("services/a/handler.mjs"));
    const output = path.join(root, "bundle.mjs");
    writeFileSync(output, code);
    const linked = (await import(output)).handlers["p.a.process"];
    assert.equal(String(linked), String(original));
    for (const flag of ['a"b', "abc", ""]) assert.equal(linked(flag), original(flag));
  }
});

test("控制语句后的动态导入仍定位到原文件", () => {
  const root = writePackage(base({
    "services/a/src/handler.mjs": 'function check(x) { if (x) /a"b/.test(x);\n return import("node:fs"); }\nexport const handlers = { "p.a.process": check };',
  }));
  assert.throws(() => build(root), /handler\.mjs:2: .*动态 import/);
});
