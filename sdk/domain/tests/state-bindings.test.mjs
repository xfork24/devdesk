// 与 crates/adapters/tests/state_bindings.rs 共用 fixtures/state-bindings.json，两份实现的结论必须相同。
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { checkStateBindings } from "../lib/package.mjs";

const table = JSON.parse(readFileSync(new URL("fixtures/state-bindings.json", import.meta.url), "utf8"));
const file = "configurations/entity-types/types.json";
const typesOf = (keys) => new Map([[file, Buffer.from(JSON.stringify(Object.fromEntries(keys.map((key) => [key, {}]))))]]);

function accepted(item, keys) {
  const { effect, kind, target, type_ref } = item;
  const op = { effect, kind, target, fixed: type_ref === undefined ? {} : { type_ref } };
  const manifest = { id: table.package, entity_types: file, services: [{ id: "demo.s", operations: { op } }] };
  try {
    checkStateBindings(manifest, typesOf(keys));
    return true;
  } catch {
    return false;
  }
}

test("状态绑定的共用判例：连同实体文件核对", () => {
  for (const item of table.cases) assert.equal(accepted(item, table.declared), item.package, item.name);
});

test("状态绑定的共用判例：实体文件声明了所写的键时，结论等于只看契约的结论", () => {
  for (const item of table.cases) {
    const own = typeof item.type_ref === "string" && item.type_ref.startsWith("demo.") ? [item.type_ref] : [];
    assert.equal(accepted(item, [...table.declared, ...own]), item.design, item.name);
  }
});
