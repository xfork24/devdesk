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
