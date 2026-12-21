import assert from "node:assert/strict";
import test from "node:test";
import { handlers } from "../src/handler.mjs";

const service = handlers["domain-onboarding.lifecycle"];
const input = { title: "t", request: "r", intent: "create", frontend: "headless", delivery_modes: ["none"] };

test("新事项先登记接入事项，再按项目配置启动并登记原工作流", () => {
  const first = service({ request_id: "r1", input, files: [], receipt: null, state: null });
  assert.equal(first.state.phase, "received");
  assert.equal(first.effect.operation, "receive");
  const launched = service({ request_id: "r1", input, files: [], receipt: { entity_id: "r1", revision: 1 }, state: first.state });
  assert.equal(launched.state.phase, "launched");
  const linked = service({ request_id: "r1", input, files: [], receipt: { entity_id: "r1", execution_id: "e1" }, state: launched.state });
  assert.deepEqual(linked.effect.data, { matter: "r1", execution: "e1" });
  assert.equal(linked.state.root, "e1");
});

test("未知阶段失败", () => {
  const out = service({ request_id: "r1", input, files: [], receipt: null, state: { phase: "nope", studies: [], findings: [], history: [] } });
  assert.equal(out.effect.kind, "fail");
});
