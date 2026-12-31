import assert from "node:assert/strict";
import test from "node:test";
import { handlers } from "../src/handler.mjs";

const service = handlers["domain-onboarding.lifecycle"];
const input = { title: "t", request: "r", intent: "create", frontend: "headless", delivery_modes: ["none"] };

test("新事项先登记接入事项，再按项目配置启动并登记原工作流", () => {
  const checked = service({ request_id: "r1", input, files: [], receipt: null, state: null });
  assert.equal(checked.effect.operation, "preflight");
  const refused = service({ request_id: "r1", input, files: [], receipt: { passed: false, message: "缺少凭据" }, state: checked.state });
  assert.equal(refused.effect.kind, "fail");
  assert.match(refused.effect.message, /缺少凭据/);
  const first = service({ request_id: "r1", input, files: [], receipt: { passed: true, items: [] }, state: checked.state });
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

const opinion = (conclusion, reasons = ["平台检查全部通过"]) => ({
  conclusion, reasons, criteria: [], blocking: [], deferred: [],
});
const h1 = (more = {}) => ({
  kind: "definition", proof: "p1", signed: false, status: "waiting_confirmation",
  contract: { service: "demo.s", version: 1 }, model_revision: 1, mode: "delegated",
  document: { role: "approver", proof: "p1", content: { opinion: opinion("accept"), development: { included: true } } },
  development: { included: true }, ...more,
});
const snapshot = (more = {}) => ({
  progress: { status: "running" }, bindings: ["software-development.package-delivery"], stale_bindings: [],
  questions: [], decisions: [], held: [], jobs: [], controller: { status: "active", run_state: "waiting" }, ...more,
});
const base = () => ({
  phase: "inspect", studies: [], findings: [], history: [], milestones: [], model_revision: 1, changes: [], root: "e1",
});
const step = (state, receipt) => service({ request_id: "r1", input, files: [], receipt, state });

test("意见为接纳时只问一次：接纳、退回或要求说明，并写明接纳同时授权研发", () => {
  const sealed = step(base(), snapshot({ decisions: [h1()] }));
  assert.equal(sealed.effect.kind, "file");
  const asked = step(sealed.state, { file_id: "f", sha256: "s" });
  assert.deepEqual(asked.effect.actions, ["approve", "return", "explain"]);
  assert.equal(asked.effect.data.opinion.conclusion, "accept");
  assert.equal(asked.effect.data.accept_label, "接纳并授权研发");
  assert.match(asked.effect.data.grants, /公开说明和合成样例/);
  const explained = step(asked.state, { action: "explain", answer: { reason: "为什么" } });
  assert.equal(explained.effect.operation, "askManager");
  assert.equal(step(explained.state, { sent: true }).effect.operation, "snapshot");
  const accepted = step(asked.state, { action: "approve", answer: {} });
  assert.equal(accepted.effect.operation, "approveDefinition");
});

test("意见为不接纳时没有待办，写明由主管返工", () => {
  const held = [{ kind: "acceptance", reason: "验收意见为不接纳，主管正在安排返工", items: [] }];
  const out = step(base(), snapshot({ held }));
  assert.equal(out.effect.kind, "wait");
  assert.equal(out.effect.until, "workflow");
  assert.match(out.progress.stage, /H2 验收意见为不接纳/);
  assert.equal(out.effect.person, undefined);
});

test("步骤失败时按主管清单说明是在恢复还是在等待", () => {
  const failed = (controller) =>
    step(base(), snapshot({ progress: { status: "failed" }, controller }));
  const active = { status: "active", run_state: "waiting" };
  assert.match(JSON.stringify(failed({ ...active, turn: "manager" })), /主管正在恢复/);
  const waiting = [{ step: "check", missing: "新的取件凭据" }];
  assert.match(
    JSON.stringify(failed({ ...active, turn: "others", waiting })),
    /正在等新的取件凭据/,
  );
});

test("需要决定的意见列出问题，答复交回原步骤，不能直接接纳", () => {
  const open = h1();
  open.document.content.opinion = opinion("needs_decision", ["金额含税还是不含税"]);
  const sealed = step(base(), snapshot({ decisions: [open] }));
  const asked = step(sealed.state, { file_id: "f", sha256: "s" });
  assert.deepEqual(asked.effect.actions, ["answer", "return", "explain"]);
  assert.match(asked.effect.data.question, /金额含税还是不含税/);
  const answered = step(asked.state, { action: "answer", answer: { reason: "含税" } });
  assert.equal(answered.effect.operation, "returnStep");
  assert.equal(answered.effect.input.reason, "含税");
});

test("接纳 H1 后直接登记默认范围的授权，更大的范围才另行询问", () => {
  const signed = h1({ signed: true, status: "completed", confirmation_id: "c", authorized: false });
  const granted = step(base(), snapshot({ decisions: [{ ...signed, development_granted: true }] }));
  assert.equal(granted.effect.operation, "authorize");
  const wider = { ...signed, document: { role: "developer_authorizer", proof: "p1", content: { opinion: opinion("accept") } } };
  const sealed = step(base(), snapshot({ decisions: [wider] }));
  const asked = step(sealed.state, { file_id: "f", sha256: "s" });
  assert.equal(asked.effect.data.binding, "authorize");
  assert.equal(asked.effect.data.accept_label, undefined);
});

test("步骤失败后等主管的下一个状态，不数次数，也不让人点重试", () => {
  let state = base();
  for (let i = 0; i < 20; i++) {
    const out = step(state, snapshot({ progress: { status: "failed" } }));
    assert.equal(out.effect.until, "workflow");
    assert.equal(out.effect.person, undefined);
    assert.doesNotMatch(JSON.stringify(out.progress), /点击/);
    state = { ...out.state, phase: "inspect" };
  }
  const stopped = step(base(), snapshot({
    progress: { status: "failed" }, controller: { status: "paused", run_state: "", reason: "额度用尽" },
  }));
  assert.equal(stopped.effect.person, true);
  assert.match(stopped.progress.waiting_for, /恢复主管.*额度用尽/s);
});

test("落后于技术结论的签署稿交给主管更新，只通知一次", () => {
  const state = { ...base(), model_revision: 2 };
  const told = step(state, snapshot({ decisions: [h1()] }));
  assert.equal(told.effect.operation, "askManager");
  assert.match(told.effect.input.message, /第 2 版/);
  const waited = step({ ...told.state, phase: "inspect" }, snapshot({ decisions: [h1()] }));
  assert.equal(waited.effect.kind, "wait");
});

test("等待试点首单由人办理，没有期限", () => {
  const signed = { ...h1({ signed: true, authorized: true, confirmation_id: "c" }), mode: "delegated" };
  const out = step(base(), snapshot({ decisions: [signed], jobs: [{ state: "awaiting_first" }] }));
  assert.equal(out.effect.person, true);
  assert.equal(out.progress.release_status, "awaiting_first");
});

test("研发委托缺少服务授权时写明缺哪项，并等人处理", () => {
  const state = base();
  const decisions = [{ ...h1({ signed: true, authorized: true, confirmation_id: "c", domain: "demo" }), mode: "delegated" }];
  const items = [{
    entry: "sdk.domain-package.v2", request_key: "demo", definition: "c", request_revision: 1,
    status: "offered", service: "software-development.package-repair", delegation_id: "d1",
  }];
  // The authorization is known from the last look at the workflow, not from the ticket list.
  const receive = (more) => step({ ...step(state, snapshot({ decisions, bindings: [], ...more })).state, phase: "tickets" }, { items });
  const missing = receive({});
  assert.equal(missing.effect.person, true);
  assert.match(missing.progress.waiting_for, /software-development\.package-repair/);
  const stale = receive({ stale_bindings: ["software-development.package-repair"] });
  assert.equal(stale.effect.person, true);
  assert.match(stale.progress.waiting_for, /重新授权/);
});

test("等调用时由平台按变化唤醒，不用短间隔轮询", () => {
  const call = { call_key: "call", call_revision: 1, status: "running", progress: { stage: "研发执行中" } };
  const ticket = { call_key: "call", call_revision: 1 };
  const waits = [
    step({ ...base(), phase: "delivery", history: [{ key: "call", revision: 1 }], ticket }, call),
    step({ ...base(), phase: "stopping", ticket }, call),
    step({ ...base(), phase: "observed", history: [{ key: "call", revision: 1 }], jobs: [{ branch: ticket }] }, call),
  ];
  for (const { effect } of waits) {
    assert.equal(effect.kind, "wait");
    assert.equal(effect.until, "workflow");
    assert.ok(effect.seconds >= 60);
  }
});

test("补问必须同时引用已签条款、当前 H1 和委托修订，歧义交人", () => {
  const fact = { question: "时区？", reference: "clause-2", answer: "UTC+8" };
  const ticket = { definition: "h1", delegation_id: "d1", request_key: "demo", request_revision: 2 };
  const request = {
    ...base(), phase: "delivery", model_revision: 3,
    history: [{ key: "call", revision: 1 }],
    ticket: { ...ticket, call_key: "call", call_revision: 1 },
    definition: { confirmation_id: "h1", proof: "proof", model_revision: 3, domain: "demo", contract: { facts: [fact] } },
  };
  const data = { question: fact.question, question_id: "q1", signed_fact: { ...ticket, reference: fact.reference } };
  const run = (snapshot, question) => step(structuredClone(snapshot), {
    call_key: "call", call_revision: 1, status: "waiting_interaction",
    interaction: { relay: true, interaction_id: "ask", revision: 9, allow_supervisor: true, data: question },
  }).effect;
  const answer = run(request, data);
  assert.equal(answer.kind, "answer");
  assert.equal(answer.answer.input, "UTC+8");
  assert.deepEqual(JSON.parse(answer.evidence), ["proof", 3, "d1", "demo", 2, "q1", "clause-2"]);
  for (const change of [{ definition: "old" }, { delegation_id: "d0" }, { request_revision: 1 }, { reference: "other" }]) {
    assert.equal(run(request, { ...data, signed_fact: { ...data.signed_fact, ...change } }).kind, "forward");
  }
  assert.equal(run(request, { ...data, question_id: null }).kind, "forward");
  assert.equal(run({ ...request, model_revision: 4 }, data).kind, "forward");
  request.definition.contract.facts.push(fact);
  assert.equal(run(request, data).kind, "forward");
});

test("技术探索向申请人提的每个问题都带原步骤凭据，在别处答过时平台能关掉它", () => {
  const question = (text) => snapshot({ questions: [{ proof: "q1", text }], bindings: ["software-development.solution-design"] });
  const study = { question_id: "k", question: "单号怎样保存", clauses: ["口径"], model_revision: 1, alternatives: ["文本", "数值"] };
  const sent = step(base(), question("@study " + JSON.stringify(study)));
  assert.equal(sent.effect.kind, "call");
  const edge = { call_key: sent.effect.call_key, call_revision: sent.effect.call_revision };
  const observing = step(sent.state, {});
  const adopting = step(observing.state, { ...edge, status: "completed", result: {
    question_id: "k", model_revision: 1, clauses: ["口径"], service: "software-development.solution-design" } });
  const choose = step(adopting.state, { ...edge, result: { question_id: "k", model_revision: 1, conclusion: "conditional" } });
  assert.equal(choose.state.phase, "choose");
  assert.deepEqual([choose.effect.data.binding, choose.effect.data.proof], ["respond", "q1"]);
  assert.equal(step(choose.state, { closed: true }).effect.operation, "snapshot");
  const again = step({ ...choose.state, phase: "inspect", jobs: [] }, question("@study " + JSON.stringify(study)));
  assert.equal(again.state.phase, "paused");
  assert.deepEqual([again.effect.data.binding, again.effect.data.proof], ["respond", "q1"]);
});
