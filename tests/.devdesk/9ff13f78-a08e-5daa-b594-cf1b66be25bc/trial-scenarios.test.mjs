// 独立行为测试（Task 9ff13f78-a08e-5daa-b594-cf1b66be25bc / trial-evidence-contract）
// 试装验收判定契约：通过轻量校验器对合成签署稿与候选逐一评估四类场景（AC-2～AC-10、AC-12、AC-14）。
//
// 被测接口（本 Task 新增，平台在 Red 阶段预置空实现；实现阶段按本文件断言的契约完成）：
//   plugins/domain-onboarding/shared/trial-rules/validate.mjs
//
//   classifyOpenItem(item: { id, text }) => "trial_verifiable" | "first_order"
//     只依据签署条款文本分类，禁止依据事项编号或夹具字面量（B3/VAL-03/T3 等）分类：
//     - 条款本身表明事实只有正式首单才能观察（正式首单、试点人交互提交/确认）=> "first_order"
//     - 其余条款默认 "trial_verifiable"（试装阶段即可取证，缺证即 failed）
//
//   evaluateTrialAcceptance({ candidate, report }) => {
//     submittable: boolean,                    // 有 problems、有 failed 或零 passed 时为 false
//     items: [{ id, classification, verdict, error?: {
//       item,          // 签署项：open 条目 id
//       clause,        // 签署项：已签条款文本
//       evidence_gap,  // 缺失或不符的证据
//       role,          // 补证责任岗（研发岗 / 授权运维岗）
//       return_step,   // 退回步骤（研发核查原始记录 / 授权运维隔离试装取证）
//       recheck,       // 复验要求
//     } }],
//     problems: [{ code, message }],           // code ∈ receipts_mismatch | coverage | missing_evidence | defer_required | unbound_evidence
//   }
//
//   candidate: { build_id, evidence: { receipts: [{ id }], open: [{ id, text }] },
//                trial: { project?, records: [{ id, kind, project?, sequence?, source_id?, match?, diffs?, files? }] } }
//   report:   { receipts: string[], opinions: [{ id, verdict, evidence, defer?: { reason, first_order_check } }] }
//
//   判定规则（全部为通用取证、分类、自检与退回职责，不含业务序号/版本/报表字面量）：
//   - receipts 须与 candidate.evidence.receipts 的 id 集合相等（事后伪造的回执被拒）。
//   - opinions 须对 candidate.evidence.open 的每个 id 各写一条，evidence 非空。
//   - verdict=not_reviewed 必须携带 defer{reason, first_order_check}，且 evidence 注明首单核验内容。
//   - not_reviewed 只允许出现在 first_order 条款上；trial_verifiable 条款延期一律判 failed。
//   - passed 必须引用候选内真实存在的回执/试装记录（kind 覆盖签署条款要求的证据类别）：
//       /改码前|基线/ => pre_change_baseline（缺证退回研发岗：研发核查原始记录）
//       /版本/且/切换|回退|往返/ => version_roundtrip（缺证退回授权运维岗：授权运维隔离试装取证）
//       /回读/ => readback（缺证退回授权运维岗：授权运维隔离试装取证）
//   - 证据一致性反例（引用的记录上核对）：试装项目不一致、序号不连续、未按原文件 ID 回读、比对不符均判 failed。
//
// 仅使用 node 内置模块；被测模块经受控动态导入装载：模块缺失或尚未导出时按「接口未实现」的
// 业务断言失败处理，绝不产生模块装载故障（导入报错不属于有效 Red）。
import assert from "node:assert/strict";
import test from "node:test";

let trialRules = {};
try {
  trialRules = await import("../../../plugins/domain-onboarding/shared/trial-rules/validate.mjs");
} catch {
  // 基线尚未提供被测模块（正式 Red 由平台按声明接口预置）：保持空对象，交由下方业务断言失败。
}

const { classifyOpenItem, evaluateTrialAcceptance } = trialRules;

/** 调用被测函数：预置空实现（未导出/返回空/抛错）统一转为业务断言可判定的结果对象。 */
function run(fn, input) {
  if (typeof fn !== "function") return { __missing: "接口未实现" };
  let out;
  try {
    out = fn(input);
  } catch (err) {
    return { __threw: String((err && err.message) || err) };
  }
  if (out === undefined || out === null) return { __missing: "未返回评估结果" };
  return out;
}

/** 断言某 open 条目被判 failed，且报错含五要素（签署项/缺失或不符证据/补证责任岗/退回步骤/复验要求）。 */
function expectFailedItem(res, id, label) {
  assert.ok(res && !res.__missing && !res.__threw, `${label}：评估器必须对候选与报告给出评估结果（实际：${JSON.stringify(res)?.slice(0, 200)}）`);
  const item = (res.items ?? []).find((i) => i.id === id);
  assert.ok(item, `${label}：评估结果必须给出 ${id} 的逐项结论`);
  assert.equal(item.verdict, "failed", `${label}：${id} 必须判 failed`);
  const err = item.error ?? {};
  for (const [key, name] of [
    ["item", "签署项（事项 id）"],
    ["clause", "签署项（已签条款）"],
    ["evidence_gap", "缺失或不符的证据"],
    ["role", "补证责任岗"],
    ["return_step", "退回步骤"],
    ["recheck", "复验要求"],
  ]) {
    assert.ok(typeof err[key] === "string" && err[key].length > 0, `${label}：${id} 的 failed 报错缺少五要素中的${name}（${key}）`);
  }
  return err;
}

// ---- 合成签署稿与候选（独立验收方自用的一组签署项；业务条件只出现在这里） ----
const SIGNED = [
  { id: "S1", text: "在改码前核对并保存锁定基线记录，基线记录需绑定本候选。" },
  { id: "S2", text: "在同一隔离项目按 v1→v2→v1 办理合成样例并依次取得序号，随后按原文件 ID 回读，与原始记录逐份核对名称、摘要和列数。" },
  { id: "S3", text: "由试点人交互提交正式首单并确认执行结果。" },
];

function baseCandidate(records) {
  return {
    build_id: "bld-1",
    evidence: {
      receipts: [{ id: "rcpt-reg-1" }, { id: "rcpt-t3-1" }, { id: "rcpt-restart-1" }],
      open: SIGNED,
    },
    trial: { project: "proj-iso-1", records },
  };
}

function baseReport(opinions) {
  return { receipts: ["rcpt-reg-1", "rcpt-t3-1", "rcpt-restart-1"], opinions };
}

const s3Deferred = () => ({
  id: "S3",
  verdict: "not_reviewed",
  evidence: "只有正式首单才能观察试点人交互提交与执行结果；首单核验内容：核对试点人交互提交与执行结果",
  defer: { reason: "已签条款约定由试点人在正式首单交互确认，试装阶段无法产生该事实", first_order_check: "核对试点人交互提交与执行结果" },
});

/** 证据完整的试装记录集：改码前基线（含原始文件 ID）、版本往返序号 1/2/3、按原文件 ID 回读且比对一致。 */
function fullRecords() {
  return [
    { id: "ev-base-1", kind: "pre_change_baseline", project: "proj-iso-1", files: [{ id: "orig-1" }, { id: "orig-2" }, { id: "orig-3" }] },
    { id: "ev-round-1", kind: "version_roundtrip", project: "proj-iso-1", sequence: 1 },
    { id: "ev-round-2", kind: "version_roundtrip", project: "proj-iso-1", sequence: 2 },
    { id: "ev-round-3", kind: "version_roundtrip", project: "proj-iso-1", sequence: 3 },
    { id: "ev-read-1", kind: "readback", project: "proj-iso-1", source_id: "orig-1", match: true },
    { id: "ev-read-2", kind: "readback", project: "proj-iso-1", source_id: "orig-2", match: true },
  ];
}

const s2PassedCitingAll = () => ({
  id: "S2",
  verdict: "passed",
  evidence: "依据 ev-round-1、ev-round-2、ev-round-3 依次取得序号 1、2、3；ev-read-1、ev-read-2 按原文件 ID 回读并逐份核对名称、摘要、列数一致",
});

const s1PassedCitingBaseline = () => ({ id: "S1", verdict: "passed", evidence: "依据 ev-base-1 改码前基线记录，绑定本候选" });

// ---- AC-2：缺改码前原始记录 → failed，退回研发核查原始记录 ----
function ac2Input() {
  return {
    candidate: baseCandidate(fullRecords().filter((r) => r.kind !== "pre_change_baseline")),
    report: baseReport([
      { id: "S1", verdict: "failed", evidence: "候选内无改码前基线记录，无法核对原始记录" },
      s2PassedCitingAll(),
      s3Deferred(),
    ]),
  };
}

test("T10 AC-2 缺改码前基线记录：判 failed 并退回研发核查原始记录", () => {
  const res = run(evaluateTrialAcceptance, ac2Input());
  const err = expectFailedItem(res, "S1", "AC-2");
  assert.equal(err.clause, SIGNED[0].text, "AC-2：报错必须引用已签条款原文");
  assert.ok(/基线|改码前/.test(err.evidence_gap), `AC-2：报错必须指明缺失的是改码前基线记录（实际：${err.evidence_gap}）`);
  assert.ok(err.role.includes("研发岗"), `AC-2：基线缺证必须退回研发岗（实际 role=${err.role}）`);
  assert.ok(err.return_step.includes("研发核查原始记录"), `AC-2：退回步骤必须是研发核查原始记录（实际：${err.return_step}）`);
  assert.ok(typeof err.recheck === "string" && err.recheck.length > 0, "AC-2：报错必须写明补证后的复验要求");
  assert.equal(res.submittable, false, "AC-2：存在 failed 时不得提交通过报告，不得以首单补办为由通过");
});

// ---- AC-3：缺版本切换/回退轨迹 → failed，退回授权运维隔离试装取证 ----
function ac3Input() {
  return {
    candidate: baseCandidate(fullRecords().filter((r) => r.kind !== "version_roundtrip")),
    report: baseReport([
      s1PassedCitingBaseline(),
      { id: "S2", verdict: "failed", evidence: "同一隔离项目内无版本切换与回退轨迹记录" },
      s3Deferred(),
    ]),
  };
}

test("T11 AC-3 缺版本往返轨迹：判 failed 并退回授权运维隔离试装取证", () => {
  const res = run(evaluateTrialAcceptance, ac3Input());
  const err = expectFailedItem(res, "S2", "AC-3");
  assert.ok(/版本|切换|回退/.test(err.evidence_gap), `AC-3：报错必须指明缺失的是版本切换/回退轨迹（实际：${err.evidence_gap}）`);
  assert.ok(err.role.includes("授权运维岗"), `AC-3：版本轨迹缺证必须退回授权运维岗（实际 role=${err.role}）`);
  assert.ok(err.return_step.includes("授权运维隔离试装取证"), `AC-3：退回步骤必须是授权运维隔离试装取证（实际：${err.return_step}）`);
  assert.equal(res.submittable, false, "AC-3：存在 failed 时不得提交通过报告");
});

// ---- AC-4：缺历史回读记录 → failed；替代证明不被接受 ----
test("T12 AC-4 缺回读记录判 failed 退回运维，替代证明不被接受", () => {
  // a) 直接缺回读记录
  const resA = run(evaluateTrialAcceptance, {
    candidate: baseCandidate(fullRecords().filter((r) => r.kind !== "readback")),
    report: baseReport([
      s1PassedCitingBaseline(),
      { id: "S2", verdict: "failed", evidence: "候选内无按原文件 ID 的回读比对记录" },
      s3Deferred(),
    ]),
  });
  const errA = expectFailedItem(resA, "S2", "AC-4a");
  assert.ok(/回读/.test(errA.evidence_gap), `AC-4a：报错必须指明缺失的是回读记录（实际：${errA.evidence_gap}）`);
  assert.ok(errA.role.includes("授权运维岗") && errA.return_step.includes("授权运维隔离试装取证"), "AC-4a：退回授权运维隔离试装取证");

  // b) 用替代证明（非回读记录）冒充：required 的回读证据类别未被覆盖，不得通过
  const resB = run(evaluateTrialAcceptance, {
    candidate: baseCandidate([
      ...fullRecords().filter((r) => r.kind !== "readback"),
      { id: "ev-note-1", kind: "manual_statement", project: "proj-iso-1" },
    ]),
    report: baseReport([
      s1PassedCitingBaseline(),
      { id: "S2", verdict: "passed", evidence: "依据 ev-round-1、ev-round-2、ev-round-3 依次取得序号，并以 ev-note-1 的说明替代回读比对" },
      s3Deferred(),
    ]),
  });
  const errB = expectFailedItem(resB, "S2", "AC-4b");
  assert.ok(/回读/.test(errB.evidence_gap), `AC-4b：替代证明必须被拒绝并指明仍缺回读记录（实际：${errB.evidence_gap}）`);
  assert.ok(errB.role.includes("授权运维岗"), "AC-4b：替代证明不被接受，退回授权运维隔离试装取证");
  assert.equal(resB.submittable, false, "AC-4b：存在 failed 时不得提交通过报告");
});

// ---- AC-5：退回—补证—复验闭环（前后两次结论与报错声明一致） ----
test("T13 AC-5 退回—补证—复验闭环：补齐后通过、仍缺证再次 failed", () => {
  // 第一轮：基线缺证 → failed 退回研发
  const r1 = run(evaluateTrialAcceptance, ac2Input());
  const e1 = expectFailedItem(r1, "S1", "AC-5 第一轮");
  assert.ok(e1.role.includes("研发岗"), "AC-5 第一轮：退回研发岗");

  // 第二轮：研发补齐基线记录并绑定候选 → 重新独立验收通过
  const r2 = run(evaluateTrialAcceptance, {
    candidate: baseCandidate(fullRecords()),
    report: baseReport([
      s1PassedCitingBaseline(),
      s2PassedCitingAll(),
      s3Deferred(),
    ]),
  });
  assert.ok(r2 && !r2.__missing && !r2.__threw, `AC-5 第二轮：评估器必须给出评估结果（实际：${JSON.stringify(r2)?.slice(0, 200)}）`);
  const i2 = (r2.items ?? []).find((i) => i.id === "S1");
  assert.ok(i2, "AC-5 第二轮：必须给出 S1 的逐项结论");
  assert.equal(i2.verdict, "passed", "AC-5 第二轮：补齐证据且符合签署要求后应通过");
  assert.equal(r2.submittable, true, "AC-5 第二轮：上线前可验证事项全部通过后可提交（真首单事项按 E12 收口）");

  // 第三轮：回读记录仍缺 → 再次 failed，退回路径与报错声明一致
  const r3 = run(evaluateTrialAcceptance, {
    candidate: baseCandidate(fullRecords().filter((r) => r.kind !== "readback")),
    report: baseReport([
      s1PassedCitingBaseline(),
      { id: "S2", verdict: "failed", evidence: "回读比对记录仍未补齐" },
      s3Deferred(),
    ]),
  });
  const e3 = expectFailedItem(r3, "S2", "AC-5 第三轮");
  assert.ok(e3.return_step.includes("授权运维隔离试装取证"), "AC-5 第三轮：退回路径与报错声明一致（授权运维隔离试装取证）");
  assert.equal(r3.submittable, false, "AC-5 第三轮：仍缺证时不得通过");
});

// ---- AC-6：证据完整 → 通过 ----
function ac6Input() {
  return {
    candidate: baseCandidate(fullRecords()),
    report: baseReport([s1PassedCitingBaseline(), s2PassedCitingAll(), s3Deferred()]),
  };
}

test("T14 AC-6 证据完整且关联候选：B 类签署项逐份核对后通过", () => {
  const res = run(evaluateTrialAcceptance, ac6Input());
  assert.ok(res && !res.__missing && !res.__threw, `AC-6：评估器必须给出评估结果（实际：${JSON.stringify(res)?.slice(0, 200)}）`);
  const s1 = (res.items ?? []).find((i) => i.id === "S1");
  const s2 = (res.items ?? []).find((i) => i.id === "S2");
  assert.ok(s1 && s2, "AC-6：必须给出 S1、S2 的逐项结论");
  assert.equal(s1.verdict, "passed", "AC-6：改码前基线记录关联候选后通过");
  assert.equal(s2.verdict, "passed", "AC-6：版本往返序号连续、按原文件 ID 回读且逐份比对一致后通过");
  assert.equal(res.submittable, true, "AC-6：证据均关联至对应候选且符合签署要求时可提交");
});

// ---- AC-7：四组反例各自独立执行一次，均不得通过 ----
test("T15a AC-7 项目不一致：failed 并退回授权运维", () => {
  const records = fullRecords().map((r) => (r.kind === "readback" ? { ...r, project: "proj-other-9" } : r));
  const res = run(evaluateTrialAcceptance, { candidate: baseCandidate(records), report: baseReport([s1PassedCitingBaseline(), s2PassedCitingAll(), s3Deferred()]) });
  const err = expectFailedItem(res, "S2", "AC-7a");
  assert.ok(/项目/.test(err.evidence_gap), `AC-7a：报错必须指明项目不一致（实际：${err.evidence_gap}）`);
  assert.ok(err.role.includes("授权运维岗"), "AC-7a：退回授权运维岗");
  assert.equal(res.submittable === false, true, "AC-7a：不得通过");
});

test("T15b AC-7 序号中断：failed 并退回授权运维", () => {
  const records = fullRecords().map((r) => (r.id === "ev-round-3" ? { ...r, sequence: 4 } : r));
  const res = run(evaluateTrialAcceptance, { candidate: baseCandidate(records), report: baseReport([s1PassedCitingBaseline(), s2PassedCitingAll(), s3Deferred()]) });
  const err = expectFailedItem(res, "S2", "AC-7b");
  assert.ok(/序号|连续/.test(err.evidence_gap), `AC-7b：报错必须指明序号不连续（实际：${err.evidence_gap}）`);
  assert.ok(err.role.includes("授权运维岗"), "AC-7b：退回授权运维岗");
  assert.equal(res.submittable === false, true, "AC-7b：不得通过");
});

test("T15c AC-7 换 ID 取件：failed 并退回授权运维", () => {
  const records = fullRecords().map((r) => (r.id === "ev-read-1" ? { ...r, source_id: "orig-9" } : r));
  const res = run(evaluateTrialAcceptance, { candidate: baseCandidate(records), report: baseReport([s1PassedCitingBaseline(), s2PassedCitingAll(), s3Deferred()]) });
  const err = expectFailedItem(res, "S2", "AC-7c");
  assert.ok(/原文件 ID|ID/.test(err.evidence_gap), `AC-7c：报错必须指明未按原文件 ID 取件（实际：${err.evidence_gap}）`);
  assert.ok(err.role.includes("授权运维岗"), "AC-7c：退回授权运维岗");
  assert.equal(res.submittable === false, true, "AC-7c：不得通过");
});

test("T15d AC-7 回读比对不符：failed 并退回授权运维", () => {
  const records = fullRecords().map((r) => (r.id === "ev-read-2" ? { ...r, match: false, diffs: ["列数"] } : r));
  const res = run(evaluateTrialAcceptance, { candidate: baseCandidate(records), report: baseReport([s1PassedCitingBaseline(), s2PassedCitingAll(), s3Deferred()]) });
  const err = expectFailedItem(res, "S2", "AC-7d");
  assert.ok(/不符|列数/.test(err.evidence_gap), `AC-7d：报错必须指明比对不符的具体项（实际：${err.evidence_gap}）`);
  assert.ok(err.role.includes("授权运维岗"), "AC-7d：退回授权运维岗");
  assert.equal(res.submittable === false, true, "AC-7d：不得通过");
});

// ---- AC-8：仅剩真首单事项（defer 完整、evidence 注明首单核验内容，其余通过） ----
test("T16 AC-8 上线前可验证项全过后仅真首单项保留 not_reviewed 并按 E12 收口", () => {
  const res = run(evaluateTrialAcceptance, ac6Input());
  assert.ok(res && !res.__missing && !res.__threw, `AC-8：评估器必须给出评估结果（实际：${JSON.stringify(res)?.slice(0, 200)}）`);
  const s3 = (res.items ?? []).find((i) => i.id === "S3");
  assert.ok(s3, "AC-8：必须给出 S3 的逐项结论");
  assert.equal(s3.verdict, "not_reviewed", "AC-8：真首单依赖事项保留 not_reviewed");
  assert.equal(s3.classification, "first_order", "AC-8：真首单事项按签署条款分类为 first_order");
  assert.equal(res.submittable, true, "AC-8：上线前可验证事项全部通过且真首单项带完整 defer 时可提交，交由 E12 用首单证据逐条收口");
});

// ---- AC-8/AC-2：缺 defer 的 not_reviewed 必须被拒收 ----
test("T17 缺 defer 或 evidence 未注明首单核验内容的 not_reviewed 被拒收", () => {
  const res = run(evaluateTrialAcceptance, {
    candidate: baseCandidate(fullRecords()),
    report: baseReport([s1PassedCitingBaseline(), s2PassedCitingAll(), { id: "S3", verdict: "not_reviewed", evidence: "试点人交互提交留待首单" }]),
  });
  assert.ok(res && !res.__missing && !res.__threw, `评估器必须给出评估结果（实际：${JSON.stringify(res)?.slice(0, 200)}）`);
  const codes = (res.problems ?? []).map((p) => p.code);
  assert.ok(codes.includes("defer_required"), `缺 defer 的 not_reviewed 必须被拒收（problems=${JSON.stringify(res.problems)}）`);
  assert.equal(res.submittable, false, "缺 defer 的 not_reviewed 不得提交");

  const res2 = run(evaluateTrialAcceptance, {
    candidate: baseCandidate(fullRecords()),
    report: baseReport([
      s1PassedCitingBaseline(),
      s2PassedCitingAll(),
      { id: "S3", verdict: "not_reviewed", evidence: "留待首单核对", defer: { reason: "条款约定由试点人交互确认", first_order_check: "核对试点人交互提交与执行结果" } },
    ]),
  });
  const codes2 = (res2.problems ?? []).map((p) => p.code);
  assert.ok(codes2.includes("defer_required"), "not_reviewed 的 evidence 未注明首单核验内容时同样必须被拒收（交接链路只复制 evidence，不得丢信息）");
  assert.equal(res2.submittable, false, "evidence 未注明首单核验内容的 not_reviewed 不得提交");
});

// ---- AC-9：混合事项分别核对，首单依赖部分不得掩盖其他缺证 ----
test("T18 AC-9 真首单 defer 与其他缺证并存时各自判定", () => {
  const res = run(evaluateTrialAcceptance, ac2Input());
  assert.ok(res && !res.__missing && !res.__threw, `AC-9：评估器必须给出评估结果（实际：${JSON.stringify(res)?.slice(0, 200)}）`);
  const s1 = (res.items ?? []).find((i) => i.id === "S1");
  const s3 = (res.items ?? []).find((i) => i.id === "S3");
  assert.ok(s1 && s3, "AC-9：必须逐项给出结论");
  assert.equal(s1.verdict, "failed", "AC-9：试装可取证事项缺证仍判 failed");
  assert.equal(s3.verdict, "not_reviewed", "AC-9：真首单事项保持 not_reviewed（合法 defer）");
  assert.ok((s1.error ?? {}).role?.includes("研发岗"), "AC-9：缺证事项按自身责任岗退回，不被 defer 掩盖");
  assert.equal(res.submittable, false, "AC-9：任一缺证事项 failed 即阻断通过");
});

// ---- AC-10：独立保留任务——另一组签署项按签署内容分类，不硬编码 B3 ----
test("T19 AC-10 另一组签署项按签署内容分类：无版本切换要求不加版本试验，上线前缺证判 failed", () => {
  const cls = (item) => run(classifyOpenItem, item);
  assert.equal(cls({ id: "X1", text: "由试点人交互提交正式首单并确认执行结果。" }), "first_order", "分类器必须把只有正式首单才能观察的事项分为 first_order");
  assert.equal(cls({ id: "X2", text: "在改码前核对并保存锁定基线记录。" }), "trial_verifiable", "分类器必须把试装即可取证的事项分为 trial_verifiable");
  assert.equal(
    cls({ id: "P9", text: "由试点人交互提交正式首单并确认执行结果。" }),
    cls({ id: "Q7", text: "由试点人交互提交正式首单并确认执行结果。" }),
    "分类只依据签署条款文本，不得依据事项编号硬编码",
  );

  const brief2 = [
    { id: "P1", text: "由试点人交互提交正式首单并确认执行结果。" },
    { id: "P2", text: "试装中办理一个合成样例并保留执行记录。" },
    { id: "P3", text: "上线前保留的样例执行记录完整可核对。" },
  ];
  const candidate2 = {
    build_id: "bld-2",
    evidence: { receipts: [{ id: "rcpt-reg-2" }], open: brief2 },
    trial: { project: "proj-iso-2", records: [{ id: "ev-samp-1", kind: "synthetic_case", project: "proj-iso-2" }] },
  };
  const report2 = {
    receipts: ["rcpt-reg-2"],
    opinions: [
      { id: "P1", verdict: "not_reviewed", evidence: "只有正式首单才能观察试点人交互提交；首单核验内容：核对试点人交互提交与执行结果", defer: { reason: "已签条款约定由试点人在正式首单交互确认", first_order_check: "核对试点人交互提交与执行结果" } },
      { id: "P2", verdict: "passed", evidence: "依据 ev-samp-1 合成样例执行记录" },
      { id: "P3", verdict: "not_reviewed", evidence: "试装阶段未保留样例执行记录" },
    ],
  };
  const res = run(evaluateTrialAcceptance, { candidate: candidate2, report: report2 });
  assert.ok(res && !res.__missing && !res.__threw, `AC-10：评估器必须给出评估结果（实际：${JSON.stringify(res)?.slice(0, 200)}）`);
  const byId = (id) => (res.items ?? []).find((i) => i.id === id);
  const p1 = byId("P1");
  const p2 = byId("P2");
  const p3 = byId("P3");
  assert.ok(p1 && p2 && p3, "AC-10：必须逐项给出结论");
  assert.equal(p1.verdict, "not_reviewed", "AC-10：真首单依赖事项按签署内容合法保留 not_reviewed");
  assert.equal(p1.classification, "first_order", "AC-10：分类依据签署条款内容");
  assert.equal(p2.verdict, "passed", "AC-10：无版本切换要求的事项无需版本试验即可通过");
  assert.equal(p3.verdict, "failed", "AC-10：上线前缺证事项判 failed，不得延期");
  assert.ok(!/版本(切换|往返|试验)/.test(JSON.stringify(res.items ?? [])), "AC-10：评估不得为无版本切换要求的任务引入版本试验");
  assert.ok((p3.error ?? {}).role?.includes("授权运维岗"), "AC-10：上线前缺证退回授权运维的隔离试装取证");
  assert.equal(res.submittable, false, "AC-10：存在缺证 failed 时不得通过");
});

// ---- AC-12：全部 failed 样例的报错含五要素 ----
test("T20 AC-12 对全部 failed 样例逐条核对五要素", () => {
  const scenarios = [
    ["AC-2 缺基线", ac2Input()],
    ["AC-3 缺版本轨迹", ac3Input()],
    ["AC-4 缺回读", {
      candidate: baseCandidate(fullRecords().filter((r) => r.kind !== "readback")),
      report: baseReport([s1PassedCitingBaseline(), { id: "S2", verdict: "failed", evidence: "无回读比对记录" }, s3Deferred()]),
    }],
    ["AC-7a 项目不一致", {
      candidate: baseCandidate(fullRecords().map((r) => (r.kind === "readback" ? { ...r, project: "proj-other-9" } : r))),
      report: baseReport([s1PassedCitingBaseline(), s2PassedCitingAll(), s3Deferred()]),
    }],
    ["AC-9 混合并存", ac2Input()],
  ];
  for (const [label, input] of scenarios) {
    const res = run(evaluateTrialAcceptance, input);
    assert.ok(res && !res.__missing && !res.__threw, `${label}：评估器必须给出评估结果（实际：${JSON.stringify(res)?.slice(0, 200)}）`);
    const failed = (res.items ?? []).filter((i) => i.verdict === "failed");
    assert.ok(failed.length > 0, `${label}：应产生 failed 结论`);
    for (const item of failed) {
      for (const key of ["item", "clause", "evidence_gap", "role", "return_step", "recheck"]) {
        assert.ok(typeof (item.error ?? {})[key] === "string" && item.error[key].length > 0, `${label}：${item.id} 的 failed 报错缺少五要素 ${key}`);
      }
    }
  }
});

// ---- AC-14：同规模合成数据下纯函数检查、零新增取证调用、耗时有界 ----
test("T21 AC-14 大规模合成数据：零新增取证调用、耗时有界", () => {
  const N = 1000;
  const open = [];
  const records = [];
  const opinions = [];
  for (let i = 1; i <= N; i++) {
    open.push({ id: `K${i}`, text: "在改码前核对并保存锁定基线记录。" });
    records.push({ id: `ev-k-${i}`, kind: "pre_change_baseline", project: "proj-perf" });
    opinions.push({ id: `K${i}`, verdict: "passed", evidence: `依据 ev-k-${i} 改码前基线记录` });
  }
  const candidate = { build_id: "bld-perf", evidence: { receipts: [{ id: "rcpt-perf-1" }], open }, trial: { project: "proj-perf", records } };
  const report = { receipts: ["rcpt-perf-1"], opinions };

  let calls = 0;
  const origFetch = globalThis.fetch;
  globalThis.fetch = async () => {
    calls += 1;
    throw new Error("检查期间不得发生外部调用");
  };
  let res;
  const t0 = Date.now();
  try {
    res = run(evaluateTrialAcceptance, { candidate, report });
  } finally {
    globalThis.fetch = origFetch;
  }
  const ms = Date.now() - t0;
  assert.ok(res && !res.__missing && !res.__threw, `评估器必须稳定完成 ${N} 条合成数据的检查（实际：${JSON.stringify(res)?.slice(0, 200)}）`);
  assert.equal(calls, 0, "检查必须为纯函数，不得新增任何取证或生产调用");
  assert.equal(res.submittable, true, "全部通过时结果可提交");
  assert.ok(ms < 5000, `${N} 条合成数据检查耗时 ${ms}ms，超出有界上限（实现须在 verification.md 记录与修复前的对比实测）`);
});

// ---- AC-2/E10：事后伪造回执与逐项覆盖缺失在结构面被拒 ----
test("T22 报告引用候选外回执或缺漏逐项意见被拒收", () => {
  const res = run(evaluateTrialAcceptance, {
    candidate: baseCandidate(fullRecords()),
    report: {
      receipts: ["rcpt-reg-1", "rcpt-t3-1", "rcpt-restart-1", "rcpt-fake-9"],
      opinions: [s1PassedCitingBaseline(), s3Deferred()],
    },
  });
  assert.ok(res && !res.__missing && !res.__threw, `评估器必须给出评估结果（实际：${JSON.stringify(res)?.slice(0, 200)}）`);
  const codes = (res.problems ?? []).map((p) => p.code);
  assert.ok(codes.includes("receipts_mismatch"), "报告引用候选之外的回执（事后生成的基线检查冒充）必须被集合相等检查拒绝");
  assert.ok(codes.includes("coverage"), "opinions 必须对 candidate.evidence.open 的每个 id 各写一条，缺漏必须被拒");
  assert.equal(res.submittable, false, "结构性问题存在时不得提交");
});
