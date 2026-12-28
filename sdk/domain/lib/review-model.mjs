// The generated service only holds a question, one immutable proposal and a decision.
// More complex workflows can keep their own handler and the generated contract tests.
import { Failure } from "./sdk.mjs";

function checked(value, name) {
  if (!value) throw new Failure("请核对 review." + name);
}

export function reviewPlan(model) {
  const { review, service, mapping, example, file } = model;
  const { field, question, signoff, exits } = review ?? {};
  checked(review && Object.keys(review).every((key) =>
    ["field", "question", "signoff", "exits"].includes(key)), "声明");
  if (!file) throw new Failure("请通过 file 指定交付文件");
  checked(typeof field === "string" && Object.values(mapping).includes(field) &&
    !service.input_schema.required.includes(field) &&
    service.input_schema.properties[field]?.type === "string" &&
    typeof example[field] === "string" && example[field].trim(), "field（补问字段须为可选的已映射文本，示例含答复）");
  for (const [name, text] of Object.entries({question, signoff}))
    checked(typeof text === "string" && text.trim(), name);
  const states = [
    { id: "supplement", role: "requester", question,
      schema: { type: "object", additionalProperties: false, required: [field],
        properties: { [field]: { ...service.input_schema.properties[field], minLength: Math.max(1, service.input_schema.properties[field].minLength ?? 0) } } },
      next: { confirm: "file" } },
    { id: "signoff", role: "approver", question: signoff,
      schema: { type: "object", additionalProperties: false, properties: {} },
      next: { approve: "completed", reject: "failed" } },
  ];
  checked(exits && typeof exits === "object" && Object.keys(exits).length === states.length, "exits（需要 supplement 和 signoff）");
  for (const {id, next} of states) {
    const actions = exits[id];
    checked(Array.isArray(actions) && actions.length === Object.keys(next).length &&
      Object.keys(next).every((key) => actions.includes(key)),
      "exits." + id + "（必须含 " + Object.keys(next).join("、") + "）");
  }
  return {
    field, states,
    interactions: states.map(({ id, role, schema }) =>
      ({ role, actions: exits[id], answer_schema: schema })),
    execution_v1: { version: 1, max_quorum: 1, effects: ["interaction", "file", "fail", "complete"] },
  };
}

// This function becomes source in a v3 package. All model text is serialized as data.
function process({ input, state, receipt }) {
  const { field, states } = spec.review;
  const fail = (code, message) => ({ state: null, effect: { kind: "fail", code, message } });
  const ask = (gate, data, extra) => ({
    state: { step: gate.id, ...extra },
    effect: { kind: "interaction", role: gate.role, actions: Object.keys(gate.next),
      ...(gate.role === "approver" && {quorum: spec.review.execution_v1.max_quorum}),
      schema: gate.schema, data: { question: gate.question, ...data } },
  });
  if (state?.step === "file") {
    const sha256 = receipt?.sha256 ?? receipt?.output?.sha256;
    if (!receipt?.file_id || !sha256) return fail("missing_file", "缺少送审文件或摘要");
    const draft = { file_id: receipt.file_id, sha256 };
    return ask(states[1], { ...draft, proposal: state.result }, { draft, result: state.result });
  }
  if (state?.step === "signoff") {
    // The Host binds votes to an immutable interaction ID and revision. Some
    // hosts additionally echo the file identity as part of the receipt.
    if (receipt?.role !== states[1].role ||
        (receipt.sha256 != null && receipt.sha256 !== state.draft.sha256) ||
        (receipt.file_id != null && receipt.file_id !== state.draft.file_id))
      return fail("invalid_signoff", "签署身份或送审稿不一致");
    if (receipt.action === "reject") return fail("rejected", "送审稿已被拒绝，请使用新键重提");
    if (receipt.action !== "approve") return fail("invalid_signoff", "未取得签署");
    return { state: null, effect: { kind: "complete", result: state.result, files: [state.draft.file_id] } };
  }
  if (state?.step === "supplement") {
    if (receipt?.role !== states[0].role || receipt.action !== "confirm" || !receipt.answer?.[field]?.trim())
      return fail("missing_supplement", "未收到有效的补充答复");
    input = { ...input, [field]: receipt.answer[field] };
  } else if (state) return fail("unknown_step", "无法恢复的服务阶段");
  else if (!input[field]?.trim()) return ask(states[0]);
  for (const key of spec.nonempty) if (!input[key]?.trim()) return fail("missing_text", key + " 不能为空");
  const result = Object.fromEntries(Object.entries(spec.mapping).filter(([,key]) => Object.hasOwn(input,key)).map(([out,key]) => [out,input[key]]));
  return { state: { step: "file", result }, effect: { kind: "file", name: spec.file, content: JSON.stringify(result, Object.keys(result).sort()) } };
}

export function reviewFiles(files, directory, handler, context, example) {
  const { field, states, execution_v1 } = context.review;
  const input = { ...example };
  delete input[field];
  const result = Object.fromEntries(Object.entries(context.mapping).map(([out, key]) => [out, example[key]]));
  const supplement = { role: "requester", action: "confirm", answer: { [field]: example[field] } };
  const file = { file_id: "file-1", sha256: "a".repeat(64) };
  const signoff = { role: "approver", action: "approve", answer: {}, ...file };
  files.set(directory + "/fixtures/review.json", {
    states: [...states.map(({id, role, next}) => ({id, role, next, cancel: "cancelling"})),
      { id: "file", next: { file: "signoff" } }],
    retry: { after: ["cancelled", "failed"], request_key: "new" },
    execution_v1, mode: "interactive", input, receipts: [supplement, file, signoff],
    expect: { kind: "complete", result, files: [file.file_id] },
  });
  files.set(directory + "/src/handler.mjs", [
    "const spec = " + JSON.stringify(context) + ";",
    process.toString(),
    "export const handlers = {" + JSON.stringify(handler) + ": process};",
    "",
  ].join("\n"));
  files.set(directory + "/tests/service.test.mjs", `import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { handlers } from "../src/handler.mjs";
const { input, receipts: [supplement, file, signoff] } = JSON.parse(readFileSync(new URL("../fixtures/review.json", import.meta.url)));
const run = handlers[${JSON.stringify(handler)}];
test("补问、送审稿和人审决定使用同一份结果", () => {
  const step = (state,receipt) => run({input,state,receipt});
  const ask = step();
  assert.equal(ask.effect.role, "requester");
  const write = step(ask.state, supplement);
  assert.equal(write.effect.kind, "file");
  const vote = step(write.state, file);
  assert.deepEqual(step(write.state, {file_id:file.file_id, output:file}), vote);
  assert.equal(vote.effect.data.sha256, file.sha256);
  assert.equal(vote.effect.role, "approver");
  assert.equal(vote.effect.quorum, 1);
  assert.equal(step(vote.state, {...signoff,action:"reject"}).effect.code, "rejected");
  assert.equal(step(vote.state, {...signoff,role:"requester"}).effect.code, "invalid_signoff");
  assert.equal(step(vote.state, {...signoff,sha256:"stale"}).effect.code, "invalid_signoff");
  const done = step(vote.state, signoff);
  assert.deepEqual(step(vote.state, {role:"approver",action:"approve"}), done);
  assert.equal(done.effect.kind, "complete");
  assert.deepEqual(done.effect.result, vote.effect.data.proposal);
  assert.deepEqual(done.effect.result, JSON.parse(write.effect.content));
  assert.deepEqual(done.effect.files, [file.file_id]);
});
`);
}
