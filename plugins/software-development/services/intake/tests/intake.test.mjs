import assert from "node:assert/strict";
import test from "node:test";
import { handlers } from "../src/handler.mjs";

const service = handlers["software-development.intake"];
const inspect = (receipt) =>
  service({ request_id: "r1", input: { title: "导出筛选", request: "按日期筛选" }, files: [], receipt,
    state: { phase: "inspect", execution_id: "e1" } });

test("步骤失败后由团队重开，请求继续等待", () => {
  const waiting = inspect({ status: "failed" });
  assert.equal(waiting.effect.kind, "wait");
  assert.equal(waiting.progress.stage, "有步骤没有完成，等待团队处理");
  const next = service({ request_id: "r1", input: { title: "导出筛选" }, files: [], receipt: null, state: waiting.state });
  assert.deepEqual(next.effect, { kind: "business", operation: "evidence", execution_id: "e1" });
  assert.equal(inspect({ status: "running" }).progress.stage, "等待真实设计评审");
});

test("流程取消或办结而没有签署时，请求失败", () => {
  for (const status of ["cancelled", "completed"])
    assert.equal(inspect({ status }).effect.kind, "fail");
});

test("等人答复时，进度写明等谁、问题和答复位置", () => {
  const first = service({ request_id: "r1", input: { title: "导出筛选", request: "按日期筛选" }, files: [], receipt: null, state: null });
  assert.deepEqual(first.progress.awaiting, {
    from: "reviewer", question: first.effect.data.question, answer_at: "request",
  });
  const asked = inspect({ status: "running", questions: ["日期按哪个时区计算？"] });
  assert.equal(asked.progress.stage, "等待申请人答复");
  assert.deepEqual(asked.effect, { kind: "wait", until: "workflow", seconds: 60, person: true });
  assert.deepEqual(asked.progress.awaiting, {
    from: "requester", question: "日期按哪个时区计算？", answer_at: "team", where: "研发团队的主管页",
  });
  assert.ok(!("awaiting" in inspect({ status: "running" }).progress));
});
