import assert from "node:assert/strict";
import test from "node:test";
import { conclusion, releaseMoves } from "../case-state.mjs";

test("已结束的失败请求不再说可重试，流程里的失败说明到哪里重试", () => {
  assert.deepEqual(conclusion({ state: "failed", problem: "材料不可读。" }), [
    "attention",
    "材料不可读。本次请求已结束，请新建接入重新提交",
  ]);
  assert.deepEqual(conclusion({ workflow: "failed" }), [
    "attention",
    "执行失败，可在工作流程中重试",
  ]);
  assert.deepEqual(conclusion({ state: "blocked" }), ["attention", "需要处理"]);
});

test("上线停住时总有一个可用的处理动作", () => {
  const withdrawn = { code: "decision_withdrawn" };
  assert.deepEqual(releaseMoves({ state: "awaiting_discovery", epoch: 3 }), {
    resign: false,
    resume: false,
    canUndo: true,
  });
  // Withdrawn before anything was activated: nothing to take back, only to sign again.
  assert.deepEqual(releaseMoves({ state: "blocked", error: withdrawn }), {
    resign: true,
    resume: false,
    canUndo: false,
  });
  assert.deepEqual(
    releaseMoves({ state: "blocked", epoch: 3, error: withdrawn }),
    { resign: true, resume: false, canUndo: true },
  );
  assert.deepEqual(releaseMoves({ state: "blocked", error: { code: "x" } }), {
    resign: false,
    resume: true,
    canUndo: false,
  });
  assert.equal(
    releaseMoves({ state: "rolling_back", epoch: 3 }).canUndo,
    false,
  );
});
