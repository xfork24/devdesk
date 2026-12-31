import assert from "node:assert/strict";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import {
  baseCandidate, baseReport, fullPassReport, fullRecords, SIGNED_BRIEF, s3Deferred,
} from "../../../plugins/domain-onboarding/shared/trial-rules/tests/fixtures.mjs";

const entry = process.argv[2];
assert.ok(entry, "请传入冻结旧源码中 validate.mjs 的绝对路径，或明确传入历史兼容导出路径");
const { evaluateTrialAcceptance } = await import(pathToFileURL(resolve(entry)));
assert.equal(typeof evaluateTrialAcceptance, "function");

const deferral = {
  ...s3Deferred(),
  id: "B3",
  evidence: "拟留待首单核验：核对基线、版本轨迹及历史日报。",
  defer: { reason: "拟留待首单", first_order_check: "核对基线、版本轨迹及历史日报" },
};
const receiptOnly = {
  candidate: baseCandidate([], "proj-iso-1", [
    { id: "B1", text: "登记提交记录完整。" },
    { id: "B2", text: "T3 兼容核验完成。" },
    { id: "B3", text: SIGNED_BRIEF.slice(0, 2).map(({ text }) => text).join(" ") },
    { id: "VAL-03", text: "重启后续办的核验记录完整。" },
    { id: "S3", text: SIGNED_BRIEF[2].text },
  ]),
  report: baseReport([
    { id: "B1", verdict: "passed", evidence: "依据 rcpt-reg-1" },
    { id: "B2", verdict: "passed", evidence: "依据 rcpt-t3-1" },
    deferral,
    { id: "VAL-03", verdict: "passed", evidence: "依据 rcpt-restart-1" },
    s3Deferred(),
  ]),
};

function trajectoryCase(recordId, fields) {
  const records = fullRecords().map((record) => record.id === recordId ? { ...record, ...fields } : record);
  return { candidate: baseCandidate(records), report: fullPassReport() };
}

const missingReadback = {
  candidate: baseCandidate(fullRecords().filter(({ id }) => id !== "ev-read-2")),
  report: fullPassReport(),
};
missingReadback.report.opinions[1].evidence = "依据 ev-round-1、ev-round-2、ev-round-3、ev-read-1 按原文件 ID 回读第 1 号。";
missingReadback.candidate.evidence.open = SIGNED_BRIEF.map((item) => item.id === "S2"
  ? { ...item, text: item.text.replace("按原文件 ID 回读", "按原文件 ID 回读第 1、2 号") }
  : item);

const observations = [
  ["B3 缺证申报延期", receiptOnly, "B3"],
  ["完整证据正对照", { candidate: baseCandidate(fullRecords()), report: fullPassReport() }, "S2"],
  ["第二条轨迹项目错绑", trajectoryCase("ev-round-2", { project: "proj-other-9" }), "S2"],
  ["第三条轨迹候选错绑", trajectoryCase("ev-round-3", { candidate: "bld-other-9" }), "S2"],
  ["删除第 2 份回读并删去意见中的相应文字", missingReadback, "S2"],
].map(([name, input, id]) => {
  const result = evaluateTrialAcceptance(input);
  const item = result.items.find((row) => row.id === id);
  assert.ok(item, `判定结果应覆盖 ${id}`);
  return { name, input, result };
});
console.log(JSON.stringify({ entry: resolve(entry), node: process.version, observations }));

assert.equal(observations[1].result.submittable, true, "完整证据正对照应可提交");
const misses = observations.filter((_, index) => index !== 1)
  .filter(({ result }) => result.submittable);
assert.deepEqual(misses.map(({ name }) => name), [], "证据不符的候选不得通过");
