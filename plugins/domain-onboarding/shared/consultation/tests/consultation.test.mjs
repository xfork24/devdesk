import assert from "node:assert/strict";
import test from "node:test";
import { consultation } from "../src/index.mjs";

test("首步受理单项委托，只带材料引用不带 file_id", () => {
  const out = consultation({
    input: { question: "q" },
    files: [{ file_id: "f1", sha256: "a" }],
    request_id: "r1",
    state: null,
  });
  assert.equal(out.state.phase, "launch");
  assert.deepEqual(out.effect, {
    kind: "business",
    operation: "receive",
    data: { question: "q", materials: [{ sha256: "a" }] },
  });
});

test("原受理记录不符时拒绝", () => {
  assert.throws(
    () => consultation({ input: {}, files: [], request_id: "r1", state: { phase: "launch" }, receipt: { entity_id: "x", revision: 1 } }),
    /原受理记录不匹配/,
  );
});

test("待澄清的问题转给原需求方，答复后回送原步骤", () => {
  const asked = consultation({
    input: {}, files: [], request_id: "r1", state: { phase: "snapshot" },
    receipt: { questions: [{ proof: "p1", text: "哪一列？" }] },
  });
  assert.deepEqual(asked.state, { phase: "answered", proof: "p1" });
  assert.equal(asked.effect.relay, true);
  const answered = consultation({
    input: {}, files: [], request_id: "r1", state: asked.state,
    receipt: { action: "answer", answer: { input: "第二列" } },
  });
  assert.deepEqual(answered.effect, { kind: "workflow", operation: "answerStep", input: { proof: "p1", input: "第二列" } });
});
