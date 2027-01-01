import assert from "node:assert/strict";
import test from "node:test";
import { effectProblems, loadService, runService, stepService } from "../testing.mjs";
import { PLATFORM_OPERATIONS } from "../lib/material-operations.mjs";
import { transaction } from "../lib/transaction.mjs";
import { contract, declaration, writePackage } from "./helpers.mjs";

test("recognize 接受任意数量的图片和区域，区域表在每张图复用且 key 不重复", () => {
  const materials = Array.from({ length: 20 }, (_, i) => "f" + i);
  const regions = Array.from({ length: 30 }, (_, i) => ({ key: "k" + i, rect: [0, 0, 1, 1] }));
  const check = (files, boxes) => effectProblems({
    kind: "material", operation: "recognize", materials: files, regions: boxes,
  });
  assert.deepEqual(check(materials, regions), []);
  assert.deepEqual(check(["f"], undefined), []);
  assert.match(check([], regions).join(), /至少一个输入文件/);
  assert.match(check(["f"], []).join(), /至少一个/);
  assert.match(check(["a", "b"], [...regions, ...regions.slice(0, 6)]).join(), /互不相同/);
});

test("每种材料操作缺参数或文件数不对时，本地测试就按平台的登记表指出来", () => {
  const check = (operation, more = {}) => effectProblems({ kind: "material", operation, ...more }).join("；");
  for (const [operation, row] of Object.entries(PLATFORM_OPERATIONS)) {
    const materials = Array.from({ length: row.files_per_call.min }, (_, i) => `f${i}`);
    const problems = check(operation, { materials });
    for (const item of row.requires) assert.ok(problems.includes(item.any.join(" 或 ") + "（" + item.is), `${operation}: ${problems}`);
    if (!row.requires.length) assert.equal(problems, "", operation);
  }
  const document = { replace: { a: "b" } };
  assert.equal(check("word_write", { filename: "a.docx", document }), "");
  assert.match(check("word_write", { document }), /缺少参数 filename（/);
  assert.match(check("image_info", { materials: ["a", "b"] }), /image_info 单次接受 1 个文件，收到 2 个/);
  assert.match(check("ocr"), /平台没有材料操作 ocr/);
});

test("测试夹具按两步文件协议逐步运行并校验 effect", async () => {
  const root = writePackage({
    "domain.json": declaration("p", ["a"]),
    "services/a/service.json": contract("p", "a"),
    "services/a/src/handler.mjs": [
      "export const handlers = { \"p.a.process\": ({ state, receipt, input }) => {",
      "  if (!input.ok) throw Object.assign(new Error(\"不行\"), { code: \"bad\" });",
      "  if (!state) return { state: { saved: true }, effect: { kind: \"file\", name: \"r.json\", content: {} } };",
      "  return { state: null, effect: { kind: \"complete\", files: [receipt.file_id], result: { ok: true } } };",
      "} };",
      "",
    ].join("\n"),
  });
  const service = await loadService(root, "a");
  const run = await runService(service, { input: { ok: true }, receipts: [{ file_id: "f1" }] });
  assert.deepEqual(run.steps.map((step) => step.effect.kind), ["file", "complete"]);
  assert.deepEqual(run.last.effect.files, ["f1"]);
  const refused = await runService(service, { input: {} });
  assert.deepEqual(refused.last.error, { code: "bad", message: "不行" });
  assert.match(effectProblems({ kind: "complete", files: [{ name: "x" }], result: {} }).join(), /file_id 字符串数组/);
  assert.match(effectProblems({ kind: "interaction", role: "r", actions: ["ok"] }, { modes: ["none"] }).join(), /interactive/);
  const ask = { kind: "interaction", role: "requester", actions: ["ok"], data: {} };
  const asking = { modes: ["interactive"], interactions: [{ role: "requester", answer_schema: { type: "object" } }] };
  assert.match(effectProblems(ask, { modes: ["interactive"] }, "interactive").join(), /schema/);
  assert.deepEqual(effectProblems(ask, asking, "interactive"), []);
  assert.deepEqual(effectProblems({ ...ask, schema: {} }, { modes: ["interactive"] }, "interactive"), []);
  const page = { ...asking, ui: { interaction: { view: "records", cells: "cells" } } };
  assert.match(effectProblems({ ...ask, data: { cells: [{ row: 0, field: "no" }] } }, page, "interactive").join(), /data\.cells 是待确认格列表/);
  assert.deepEqual(effectProblems({ ...ask, data: { keys: [{ key: "0:no" }], cells: [{ row: 0, field: "no" }] } }, page, "interactive"), []);
  assert.deepEqual(effectProblems({ ...ask, data: { cells: [{ key: "0:no", current: "A" }] } }, page, "interactive"), []);
  assert.match(effectProblems({ ...ask, role: "somebody", schema: {} }, asking, "interactive").join(), /role/);
  assert.match(effectProblems({ kind: "material", operation: "recognize" }, { materials: [] }).join(), /没有授权材料操作/);
});

test("跨请求状态夹具按 Host 的顶层身份和受理时间回放材料文件", async () => {
  const observed = [];
  const service = {
    contract: { operations: { read: { effect: "state_get" } }, materials: ["sheet_write"] },
    handler: ({ requester_id, created_at, receipt }) => {
      observed.push([requester_id, created_at]);
      return { state: null, effect: receipt
        ? { kind: "complete", files: [receipt.output.file_id], result: {} }
        : { kind: "material", operation: "sheet_write", filename: "a.xlsx", document: { sheets: [{ name: "S" }] } } };
    },
  };
  const run = await runService(service, {
    requester_id: "author", created_at: 42, input: { requester_id: "forged", created_at: 99 },
    receipts: [{ output: { file_id: "f1" } }],
  });
  assert.deepEqual(observed, [["author", 42], ["author", 42]]);
  assert.deepEqual(run.last.effect.files, ["f1"]);
});

// 与 Host 的 service_binding::plans 同一套规则：本地通过的事务，登记时不应再被拒绝。
const expires_at = 1893456000000;
const fact = (key, more = {}) => ({ key, units: 5, expires_at, payload: { order: key, amount: 5 }, ...more });
const pays = (rule = {}) => ({ transactions: { pay: { target: "bank", mode: "irreversible", ...rule } } });
const problemsOf = (effect, contract, input) => effectProblems(effect, contract, "none", input).join("；");

test("事务只能使用契约声明的操作，字段须与平台登记的一致", () => {
  assert.equal(problemsOf(transaction("pay", fact("o-1")), pays()), "");
  assert.match(problemsOf(transaction("refund", fact("o-1")), pays()), /没有声明事务操作 refund/);
  assert.match(problemsOf(transaction("refund", fact("o-1")), {}), /没有声明事务操作 refund/);
  const raw = (more) => problemsOf({ kind: "transaction", operation: "pay", ...fact("o-1", more) }, pays());
  assert.match(raw({ target: "other" }), /target/);
  assert.match(raw({ units: 0 }), /units/);
  assert.match(raw({ units: 1.5 }), /units/);
  assert.match(raw({ expires_at: "明天" }), /expires_at/);
  assert.match(raw({ payload: [] }), /payload/);
  for (const key of ["", " o-1", "o\n1", "单".repeat(86)]) assert.match(raw({ key }), /key/);
});

test("批次形式由契约的 batch 决定，业务键不能重复", () => {
  const batch = pays({ batch: "independent" });
  assert.equal(problemsOf(transaction("pay", [fact("a"), fact("b")]), batch), "");
  assert.match(problemsOf(transaction("pay", fact("a")), batch), /items/);
  assert.match(problemsOf(transaction("pay", [fact("a")]), pays()), /batch/);
  const items = (...list) => problemsOf({ kind: "transaction", operation: "pay", items: list }, batch);
  assert.match(items(), /1 到 128/);
  assert.match(items(...Array.from({ length: 129 }, (_, i) => fact(`k${i}`))), /1 到 128/);
  assert.match(items(fact("a"), fact("a")), /互不相同/);
  assert.match(items(fact("a"), fact("b", { units: 0 })), /第 2 项.*units/);
});

test("业务键须与冻结输入和载荷一致，补偿字段须写进载荷", () => {
  const keyed = { business_key: { input_pointer: "/id", payload_pointer: "/order" } };
  assert.equal(problemsOf(transaction("pay", fact("o-1")), pays(keyed), { id: "o-1" }), "");
  assert.match(problemsOf(transaction("pay", fact("o-1")), pays(keyed), { id: "o-2" }), /\/id/);
  assert.match(problemsOf(transaction("pay", fact("o-1", { payload: { order: "x" } })), pays(keyed), { id: "o-1" }), /\/order/);
  const many = { batch: "independent", ...keyed };
  assert.equal(problemsOf(transaction("pay", [fact("a")]), pays(many), { id: ["a", "b"] }), "");
  assert.match(problemsOf(transaction("pay", [fact("c")]), pays(many), { id: ["a", "b"] }), /\/id/);
  const undo = { mode: "compensatable", compensation: { copy_fields: ["order"], units_field: "amount" } };
  assert.equal(problemsOf(transaction("pay", fact("o-1")), pays(undo)), "");
  assert.match(problemsOf(transaction("pay", fact("o-1", { payload: { amount: 5 } })), pays(undo)), /order/);
  assert.match(problemsOf(transaction("pay", fact("o-1", { payload: { order: "o-1", amount: 4 } })), pays(undo)), /amount/);
});

test("Saga 操作的动作、总量和批次范围须与声明和输入一致", () => {
  const rule = (more = {}) => ({
    batch: "independent", business_key: { input_pointer: "/orders", payload_pointer: "/order" },
    saga: { version: 2, action: "charge", total_pointer: "/total" }, ...more,
  });
  const line = (key, more = {}) => fact(key, { payload: { order: key, amount: 5, action: "charge", ...more } });
  const input = { orders: ["a", "b"], total: 10 };
  const check = (facts, given = input) => problemsOf(transaction("pay", facts), pays(rule()), given);
  assert.equal(check([line("a"), line("b")]), "");
  assert.match(check([line("a")]), /全部/);
  assert.match(check([line("a"), line("b")], { ...input, total: 9 }), /\/total/);
  assert.match(check([line("a"), line("b", { action: "ship" })]), /action/);
  assert.match(check([line("a"), line("b", { amount: 6 })]), /amount/);
  const refund = pays({ business_key: { input_pointer: "/id", payload_pointer: "/refund" },
    saga: { version: 2, action: "refund", original_pointer: "/receipt" } });
  const back = fact("r-1", { payload: { action: "refund", refund: "r-1", amount: 5 } });
  assert.equal(problemsOf(transaction("pay", back), refund, { id: "r-1", receipt: "bank-7" }), "");
  assert.match(problemsOf(transaction("pay", back), refund, { id: "r-1" }), /原流水号/);
  // 前一批被拒的项不再提交，也从总量中减去。
  const later = { transactions: { ...pays(rule()).transactions, note: rule() } };
  const left = [{ operation: "pay", key: "b", units: 5 }];
  const after = (facts) => effectProblems(transaction("note", facts), later, "none", input, left).join("；");
  assert.equal(after([line("a")]), "");
  assert.match(after([line("a"), line("b")]), /被拒的除外/);
  assert.match(after([line("a", { amount: 6 })].map((item) => ({ ...item, units: 6 }))), /\/total/);
  const unkeyed = pays(rule({ business_key: undefined }));
  assert.match(problemsOf(transaction("pay", [line("a")]), unkeyed, input), /business_key/);
});

test("声明了事务的服务可以用 fixture 从登记回放到完成", async () => {
  const root = writePackage({
    "domain.json": declaration("p", ["pay"]),
    "services/pay/service.json": contract("p", "pay", pays({
      business_key: { input_pointer: "/order", payload_pointer: "/order" },
    })),
    "services/pay/src/handler.mjs": [
      "export const handlers = { \"p.pay.process\": ({ input, state, receipt }) => state",
      "  ? { state, effect: { kind: \"complete\", files: [], result: { paid: receipt.items[0].units } } }",
      "  : { state: { waiting: true }, effect: { kind: \"transaction\", operation: \"pay\", key: input.key ?? input.order,",
      "    units: 5, expires_at: 1893456000000, payload: { order: input.order } } } };",
      "",
    ].join("\n"),
  });
  const service = await loadService(root, "pay");
  const receipts = [{ kind: "transaction", items: [{ units: 5, receipt: "r-1" }] }];
  const run = await runService(service, { input: { order: "o-1" }, receipts });
  assert.deepEqual(run.last.effect.result, { paid: 5 });
  await assert.rejects(runService(service, { input: { order: "o-1", key: "other" }, receipts }), /业务键/);
});

test("一步发起几个子调用：形状、依赖、已声明的效果和回执都按平台的规则核对", async () => {
  const dependencies = [{ service: "p.a", version: 1 }, { service: "p.b", version: 1 }];
  const one = (key, more) => ({ call_key: key, call_revision: 1, service: `p.${key}`, version: 1, ...more });
  const check = (effect, more) => effectProblems(effect, { dependencies, ...more }).join("；");
  const both = { kind: "call", calls: [one("a"), one("b")] };
  assert.equal(check(both), "");
  assert.equal(check({ ...both, until: "first" }), "");
  assert.equal(check({ kind: "observe", calls: [{ call_key: "a", call_revision: 2 }] }), "");
  assert.equal(check({ kind: "call", ...one("a") }), "");
  assert.match(check({ ...both, until: "any" }), /all 或 first/);
  assert.match(check({ ...both, budget: 1 }), /budget 写在列表的每一项里/);
  assert.match(check({ kind: "call", calls: [] }), /非空数组/);
  assert.match(check({ kind: "call", calls: [one("a"), one("a")] }), /互不相同/);
  assert.match(check({ kind: "call", ...one("c") }), /dependencies 没有声明 p\.c@1/);
  assert.match(check({ kind: "cancel_call", call_key: "a" }), /call_revision/);
  const declared = (effects) => ({ resources: { execution_v1: { version: 1, effects } } });
  assert.match(check(both, declared(["complete"])), /没有声明 call/);
  assert.equal(check(both, declared(["complete", "call"])), "");

  const { receiptProblems } = await import("../lib/material-receipts.mjs");
  const row = (key, status) => ({ call_key: key, call_revision: 1, status, interaction: null, error_code: null });
  const told = (rows, until) => receiptProblems({ ...both, until }, { calls: rows }).join("；");
  assert.equal(told([row("a", "completed"), row("b", "failed")]), "");
  assert.equal(told([row("a", "running"), row("b", "failed")], "first"), "");
  assert.match(told([row("a", "running"), row("b", "failed")]), /都结束或在等人/);
  assert.match(told([row("a", "running"), row("b", "queued")], "first"), /至少一个/);
  assert.match(told([row("b", "failed"), row("a", "completed")]), /顺序相同/);
  assert.match(told([{ ...row("a", "completed"), result: {} }, row("b", "completed")]), /没有 result 字段/);
});

test("execution_v1 交互回放按内核核对签署人数", () => {
  const contract = { modes:["interactive"], resources:{execution_v1:{max_quorum:1}} };
  const vote = {kind:"interaction", role:"approver", actions:["approve"], schema:{type:"object"}, data:{}};
  for (const quorum of [undefined, 2, 0, "1"])
    assert.match(effectProblems({...vote,quorum},contract).join(), /max_quorum/);
  assert.deepEqual(effectProblems({...vote, quorum:1},contract),[]);
  assert.match(effectProblems({...vote,role:"requester",quorum:1},contract).join(),/quorum/);
});

test("progress.awaiting 写不清时，夹具测试就报错", async () => {
  const say = (awaiting) => stepService({
    contract: {},
    handler: () => ({ state: {}, effect: { kind: "wait", seconds: 60, person: true }, progress: { stage: "等待申请人答复", awaiting } }),
  }, {});
  const clear = { from: "requester", question: "以哪张表为准？", answer_at: "team", where: "团队的主管页" };
  assert.deepEqual((await say(clear)).progress.awaiting, clear);
  for (const [wrong, said] of [
    [{ where: undefined }, /where/], [{ from: "somebody" }, /from/],
    [{ question: " " }, /question/], [{ answer_at: "chat" }, /answer_at/], [{ session_id: "s" }, /session_id/],
  ])
    await assert.rejects(say({ ...clear, ...wrong }), said);
});
