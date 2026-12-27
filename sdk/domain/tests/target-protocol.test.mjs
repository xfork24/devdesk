// The checker of the target kit agrees with the cases the Host is measured by. The Host side
// is crates/host/src/cluster/saga/contract_tests.rs.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { checker } from "../target/template/protocol/schema.mjs";

const read = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), "utf8"));
const document = read("../../../schemas/target-protocol.schema.json");
const cases = read("../../../tests/fixtures/target-protocol/cases.json");

function changed(base, change) {
  const value = structuredClone(base);
  for (const [pointer, wanted] of Object.entries(change)) {
    const path = pointer.split("/").slice(1);
    const parent = path.slice(0, -1).reduce((at, name) => at[name], value);
    if (wanted === "__absent__") delete parent[path.at(-1)];
    else parent[path.at(-1)] = wanted;
  }
  return value;
}

for (const name of ["Certificate", "Receipt", "Call"])
  test(`${name}: the checker decides every case as the schema does`, () => {
    const check = checker(document);
    for (const { name: title, change, valid } of cases[name].cases) {
      const problems = check(name, changed(cases[name].base, change));
      assert.equal(problems.length === 0, valid, `${title}: ${problems.join("; ")}`);
    }
  });

test("a keyword the checker does not know stops it", () => {
  const stranger = structuredClone(document);
  stranger.$defs.Moment.multipleOf = 5;
  assert.throws(() => checker(stranger), /不支持的关键字.*multipleOf/);
});
