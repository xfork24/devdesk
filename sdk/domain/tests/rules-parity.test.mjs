// What the checker enforces about package files must also be written in the
// authoring rules the producer reads (round 9: entity_types was a file path and
// each definition {name, schema}; the producer was told neither).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const rules = read("../rules/authoring.md");
const packageSchema = JSON.parse(read("../../../schemas/domain-package.schema.json"));
const entitySchema = JSON.parse(read("../../../schemas/domain-entity-types.schema.json"));

test("每个必须是包内文件路径的清单字段都写进了编写规则", () => {
  const fileFields = Object.entries(packageSchema.properties ?? {})
    .filter(([, field]) => typeof field.pattern === "string" && field.pattern.startsWith("^configurations/"))
    .map(([name]) => name);
  assert.ok(fileFields.length > 0, "schema 中应有包内文件路径字段");
  for (const name of fileFields) {
    assert.ok(rules.includes("`" + name + "`"), `编写规则没有说明 ${name} 必须是包内文件路径`);
  }
});

test("实体类型定义的必填字段写进了编写规则", () => {
  for (const name of entitySchema.additionalProperties.required) {
    assert.ok(rules.includes(`"${name}"`), `编写规则没有写出实体类型定义的必填字段 ${name}`);
  }
});

test("SDK 早于发布检查本包对象类型、版本、声明和状态操作配对", async () => {
  const { checkStateBindings } = await import("../lib/package.mjs");
  const file = "configurations/entity-types/types.json";
  const types = new Map([[file, Buffer.from(JSON.stringify({ "demo.batch:1": {} }))]]);
  for (const [effect, kind, target] of [
    ["state_get", "query", "query.domain.entity"],
    ["state_put", "command", "domain.entity.put"],
  ]) {
    const op = { effect, kind, target, fixed: { type_ref: "demo.batch:1" } };
    const pkg = { id: "demo", entity_types: file, services: [{ id: "demo.s", operations: { op } }] };
    checkStateBindings(pkg, types);
    assert.throws(() => checkStateBindings(pkg, new Map()), /entity_types/);
    for (const ref of ["batch", "batch:1", "demo.batch", "other.batch:1", "demo.batch:0", "demo.batch:2"]) {
      op.fixed.type_ref = ref;
      assert.throws(() => checkStateBindings(pkg, types), /demo.s.operations.op.fixed.type_ref/);
    }
    op.fixed.type_ref = "demo.batch:1";
    op.kind = "unsupported";
    assert.throws(() => checkStateBindings(pkg, types), /必须使用/);
  }
  assert.match(rules, /fixed.type_ref/);
});

test("实体命名空间、关联和基数在实现时与归档安装保持一致", async () => {
  const { checkStateBindings } = await import("../lib/package.mjs");
  const file = "types.json";
  const check = (types) => checkStateBindings({id:"demo", entity_types:file}, new Map([[file, Buffer.from(JSON.stringify(types))]]));
  assert.throws(() => check({"batch:1": {name:"batch"}}), /前缀/);
  assert.throws(() => check({"demo.batch:1": {name:"  "}}), /name/);
  const parent = {target:"demo.batch:1", max_items:1};
  const types = {"demo.batch:1": {name:"batch", relations:{parent}}};
  check(types);
  parent.min_items = 2;
  assert.throws(() => check(types), /relations.parent/);
  parent.min_items = 0;
  parent.target = "demo.missing:1";
  assert.throws(() => check(types), /relations.parent/);
});
