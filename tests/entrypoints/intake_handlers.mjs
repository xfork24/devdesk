// Runtime in the generated package is an isolated module built from SDK and fixture code.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
const handlers = { "intake-register.save": ({ title }) => ({ title }) };
runInNewContext(
  readFileSync(
    new URL("../fixtures/intake/service.mjs", import.meta.url),
    "utf8",
  ),
  { handlers },
);
test("a registered workflow tool requires an existing letter in its entity scope", () => {
  const save = handlers["intake-register.save"];
  assert.throws(
    () => save({ title: "A" }, { entities: [{ data: { title: "B" } }] }),
    { code: "unknown_letter" },
  );
  assert.equal(
    save({ title: "A" }, { entities: [{ data: { title: "A" } }] }).title,
    "A",
  );
});
test("headless registration has no file requirement or implicit approval", () => {
  const register = handlers["intake-register.register"];
  const input = { title: "A" };
  const direct = register({ mode: "none", input });
  assert.equal(direct.effect.kind, "complete");
  assert.equal(direct.effect.result.confirmed, false);
  const request = { mode: "interactive", input };
  const { state, effect } = register(request);
  assert.equal(effect.kind, "interaction");
  assert.equal(effect.role, "reviewer");
  assert.throws(
    () => register({ ...request, state, receipt: { action: "skip" } }),
    { code: "unconfirmed" },
  );
  const done = register({ ...request, state, receipt: { action: "confirm" } });
  assert.equal(done.effect.kind, "complete");
  assert.equal(done.effect.result.confirmed, true);
});
