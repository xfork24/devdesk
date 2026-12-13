import { test } from "node:test";
import assert from "node:assert/strict";
import { actions, evaluate } from "./joint_schedule.mjs";
const sample = (t) => ({
  ...t,
  sent: t.at * 1000,
  done: t.at * 1000 + 8,
  scheduled_ms: 8,
});
test("separate page traffic and durable action counts include misses", () => {
  const plan = actions(2, 20),
    rows = plan.map(sample);
  assert.equal(plan.length, 46);
  assert.deepEqual(
    new Set(plan.filter((t) => t.kind === "write").map((t) => t.client)),
    new Set([0, 1]),
  );
  assert.equal(evaluate(plan, rows, 20).passed, true);
  assert.equal(evaluate(plan, rows.slice(1), 20).passed, false);
  assert.equal(evaluate(plan, [...rows, rows[0]], 20).passed, false);
  rows[3].correct = false;
  assert.equal(evaluate(plan, rows, 20).passed, false);
});
test("only failing windows, reconnect and burst timing have separate evidence", () => {
  const plan = actions(2, 600, 2, 1),
    rows = plan.map(sample);
  assert.equal(plan.filter((t) => t.kind === "reconnect").length, 10);
  assert.equal(evaluate(plan, rows, 600).passed, true);
  for (const r of rows.filter((r) => r.kind === "write" && r.at >= 300))
    r.scheduled_ms = 1001;
  assert.deepEqual(
    evaluate(plan, rows, 600).issues.map((i) => i.info),
    ["1/write"],
  );
  const burst = rows.find((r) => r.burst === 0);
  burst.sent += 150;
  burst.done += 150;
  assert(evaluate(plan, rows, 600).issues.some((i) => i.kind === "burst"));
  assert.throws(() => actions(10, 10, 1, 2));
});
