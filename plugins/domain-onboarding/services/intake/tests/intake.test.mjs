import assert from "node:assert/strict";
import test from "node:test";
import { handlers } from "../src/handler.mjs";

const service = handlers["domain-onboarding.intake"];
const input = { title: "库存盘点", request: "每周汇总差异", frontend: "headless", approval_mode: "interactive" };
const step = (state, receipt) =>
  service({ request_id: "r1", input, files: [], receipt, state });

test("受理时先预检，再向人提问", () => {
  const first = step(null, null);
  assert.deepEqual(first.effect, { kind: "business", operation: "preflight" });
  const asked = step(first.state, {
    passed: true,
    items: [
      { title: "Docker", status: "passed", detail: "ready" },
      { title: "独立样本", status: "deferred", detail: "由需求决定", when: "签署前" },
    ],
  });
  assert.equal(asked.effect.kind, "interaction");
  assert.deepEqual(asked.effect.data.later, [
    { title: "独立样本", detail: "由需求决定", when: "签署前" },
  ]);
  assert.deepEqual(asked.progress.awaiting, {
    from: "reviewer",
    question: asked.effect.data.question,
    answer_at: "request",
  });
  const received = step(asked.state, { answer: { clarification: "以盘点表为准" } });
  assert.ok(!("awaiting" in received.progress));
  assert.equal(received.effect.operation, "receive");
  // The Host reads the approval mode from the request itself.
  assert.ok(!("approval_mode" in received.effect.data));
  const launched = step(received.state, { entity_id: "r1", revision: 1 });
  assert.equal(launched.effect.operation, "launch");
});

test("有缺项时拒绝，并原样给出逐项说明", () => {
  const { state } = step(null, null);
  const message = "受理前检查发现 2 项缺失\n1. …\n2. …";
  assert.deepEqual(step(state, { passed: false, message, items: [] }).effect, {
    kind: "fail",
    message,
  });
  assert.equal(step(state, null).effect.kind, "fail");
});

test("步骤失败后由团队重开，请求继续等待；取消或办结而没有签署时才失败", () => {
  const inspect = (receipt) => step({ phase: "inspect", execution_id: "e1" }, receipt);
  const waiting = inspect({ status: "failed" });
  assert.equal(waiting.effect.kind, "wait");
  assert.equal(waiting.progress.stage, "有步骤没有完成，等待团队处理");
  assert.deepEqual(step(waiting.state, null).effect, { kind: "business", operation: "evidence", execution_id: "e1" });
  assert.equal(inspect({ status: "running" }).progress.stage, "等待 H1 需求确认");
  for (const status of ["cancelled", "completed"])
    assert.equal(inspect({ status }).effect.kind, "fail");
});

test("团队在等申请人答复时，进度写明等谁、问题和答复位置", () => {
  const inspect = (receipt) => step({ phase: "inspect", execution_id: "e1" }, receipt);
  const asked = inspect({ status: "running", questions: ["以哪张盘点表为准？", "差异多大要复盘？"] });
  assert.equal(asked.progress.stage, "等待申请人答复");
  // Waiting for a person has no limit.
  assert.deepEqual(asked.effect, { kind: "wait", until: "workflow", seconds: 60, person: true });
  assert.deepEqual(asked.progress.awaiting, {
    from: "requester",
    question: "以哪张盘点表为准？\n差异多大要复盘？",
    answer_at: "team",
    where: "领域接入团队的主管页",
  });
  // Answered: the next look at the workflow no longer names a question.
  assert.ok(!("awaiting" in inspect({ status: "running" }).progress));
});
