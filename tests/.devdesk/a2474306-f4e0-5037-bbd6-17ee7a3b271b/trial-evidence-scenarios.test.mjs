// 独立行为测试（Task a2474306-f4e0-5037-bbd6-17ee7a3b271b / repair-trial-evidence-validation）
// Red 起点：workspace.version = 7e9dd6eff1612f83a63eefd4a10c3f37a57f9afe（completed_tasks 同步操作确认）。
// 本文件封存合入起点上仍存在的误放行/误退回反例与必须保持的锚点行为，供平台 Red/Green 使用同一份用例。
//
// 被测接口（既有模块，本 Task 修复其判定规则；正式回归 trial-rules.test.mjs 由实现步骤维护）：
//   plugins/domain-onboarding/shared/trial-rules/validate.mjs
//     classifyOpenItem(item: { id, text }) => "trial_verifiable" | "first_order"
//     evaluateTrialAcceptance({ candidate, report }) =>
//       { submittable, items: [{ id, classification, verdict, error? }], problems: [{ code, message }] }
//
// 本 Task 修复目标（全部以合成数据复现，业务条件只出现在本文件与正式测试样例）：
//   R1（AC-2）改码前基线记录的时点/来源/候选关联缺证或不符仍被判 passed，事后记录可冒充改码前记录。
//   R2（AC-3、AC-7a）版本往返轨迹缺口（缺末次回退、调换轨迹、跨项目、关联另一候选）被序号连续性掩盖。
//   R3（AC-4）回读记录缺 source_id、缺比较结果、重复取件、未覆盖签署要求的逐份目标、缺实际对照值、
//       未绑定候选仍判 passed。
//   R4（AC-9）混合条款（真首单 + 试装义务）整项延期，掩盖其中试装义务的缺证。
//   R5（AC-10）无证据类别要求的条款，passed 意见仅凭“已核对”等自述通过，无法追溯到候选内记录。
//   R6（AC-12）责任岗按条款文本优先匹配基线归类：单一版本缺证误退研发岗；多类缺证只报一个责任岗。
//
// 记录契约（在既有字段 id/kind/project/sequence/source_id/match/diffs/files 上的最小扩展；
// 全部由已签条款文本驱动，不含 B3/VAL-03/T3 等业务字面量）：
//   - 候选绑定：条款要求类别的证据记录携带 candidate（= candidate.build_id）；未绑定或绑定他候选判 failed。
//   - pre_change_baseline：timing 必须为 "before_change"（缺省或 after_change => 事后记录冒充，退研发岗）；
//     source 必须为 "original"（可信原件；替换为 regenerated 等 => 来源不符，退研发岗）。
//   - version_roundtrip：sequence 连续，且按 sequence 排序的 version 状态与条款箭头链逐位一致
//     （v1→v2→v1 => [v1,v2,v1]；缺末次回退或调换轨迹均为轨迹缺口，退授权运维岗）。
//   - readback：source_id 必填且须为基线锁定原件的原文件 ID；match 必填布尔比较结果；
//     compared 须逐项覆盖条款点名的对照维度（名称、摘要、列数）；同一原文件不得重复取件；
//     覆盖目标由条款「第 1、2 号」与基线锁定文件 orig-<N> 对应得出（orig-1、orig-2），
//     基线锁定的其他原件不强制回读；以上缺口退授权运维岗。
//   - passed 意见必须能追溯到候选内的相应记录（evidence 引用 receipts/试装记录 id）；
//     “已核对”等自述性文字不构成证据。
//
// 仅使用 node 内置模块与仓库相对路径（自本文件目录解析），无网络、无环境变量、无子进程依赖。
import assert from "node:assert/strict";
import test from "node:test";
import { classifyOpenItem, evaluateTrialAcceptance } from "../../../plugins/domain-onboarding/shared/trial-rules/validate.mjs";

// ---- 合成签署稿与候选（原例保留：版本往返与回读条款、真首单条款） ----
const SIGNED = [
  { id: "S1", text: "在改码前核对并保存锁定基线记录，基线记录需绑定本候选。" },
  { id: "S2", text: "在同一隔离项目按 v1→v2→v1 办理合成样例并依次取得序号，随后按原文件 ID 回读，与原始记录逐份核对名称、摘要和列数。" },
  { id: "S3", text: "由试点人交互提交正式首单并确认执行结果。" },
];

const CAND = "bld-1";
const PROJ = "proj-iso-1";

function baseCandidate(records) {
  return {
    build_id: CAND,
    evidence: {
      receipts: [{ id: "rcpt-reg-1" }, { id: "rcpt-t3-1" }, { id: "rcpt-restart-1" }],
      open: SIGNED,
    },
    trial: { project: PROJ, records },
  };
}

function baseReport(opinions) {
  return { receipts: ["rcpt-reg-1", "rcpt-t3-1", "rcpt-restart-1"], opinions };
}

/** 证据完整且逐项绑定（时点/来源/候选绑定/轨迹状态/对照值）的试装记录集：修复后判据下的正例。 */
function fullRecords() {
  return [
    { id: "ev-base-1", kind: "pre_change_baseline", project: PROJ, candidate: CAND, timing: "before_change", source: "original", files: [{ id: "orig-1" }, { id: "orig-2" }, { id: "orig-3" }] },
    { id: "ev-round-1", kind: "version_roundtrip", project: PROJ, candidate: CAND, sequence: 1, version: "v1" },
    { id: "ev-round-2", kind: "version_roundtrip", project: PROJ, candidate: CAND, sequence: 2, version: "v2" },
    { id: "ev-round-3", kind: "version_roundtrip", project: PROJ, candidate: CAND, sequence: 3, version: "v1" },
    { id: "ev-read-1", kind: "readback", project: PROJ, candidate: CAND, source_id: "orig-1", match: true, compared: ["名称", "摘要", "列数"] },
    { id: "ev-read-2", kind: "readback", project: PROJ, candidate: CAND, source_id: "orig-2", match: true, compared: ["名称", "摘要", "列数"] },
  ];
}

const s1Passed = () => ({ id: "S1", verdict: "passed", evidence: "依据 ev-base-1 改码前核对并保存的锁定基线记录，绑定本候选" });

const s2Passed = (roundIds = ["ev-round-1", "ev-round-2", "ev-round-3"], readIds = ["ev-read-1", "ev-read-2"]) => ({
  id: "S2",
  verdict: "passed",
  evidence: `依据 ${roundIds.join("、")} 依次取得序号（v1→v2→v1）；${readIds.join("、")} 按原文件 ID 回读第 1、2 号日报并逐份核对名称、摘要、列数一致`,
});

const s3Deferred = () => ({
  id: "S3",
  verdict: "not_reviewed",
  evidence: "只有正式首单才能观察试点人交互提交与执行结果；首单核验内容：核对试点人交互提交与执行结果",
  defer: { reason: "已签条款约定由试点人在正式首单交互确认，试装阶段无法产生该事实", first_order_check: "核对试点人交互提交与执行结果" },
});

const fullPassReport = () => baseReport([s1Passed(), s2Passed(), s3Deferred()]);

const omit = (obj, key) => {
  const { [key]: _dropped, ...rest } = obj;
  return rest;
};

const item = (res, id) => (res.items ?? []).find((i) => i.id === id);

function fiveElements(err) {
  for (const key of ["item", "clause", "evidence_gap", "role", "return_step", "recheck"]) {
    assert.ok(typeof err?.[key] === "string" && err[key].length > 0, `failed 报错缺少五要素 ${key}`);
  }
}

/** 断言某条目 failed、五要素齐全且按授权运维岗的隔离试装取证退回。 */
function expectOpsFailed(res, id, label) {
  const it = item(res, id);
  assert.equal(it?.verdict, "failed", `${label}：${id} 必须判 failed`);
  const err = it?.error ?? {};
  fiveElements(err);
  assert.ok(err.role.includes("授权运维岗"), `${label}：${id} 必须退授权运维岗（实际 role=${err.role}）`);
  assert.ok(err.return_step.includes("授权运维隔离试装取证"), `${label}：退回步骤必须是授权运维隔离试装取证（实际：${err.return_step}）`);
  return err;
}

/** 断言某条目 failed、五要素齐全且按研发岗核查原始记录退回。 */
function expectDevFailed(res, id, label) {
  const it = item(res, id);
  assert.equal(it?.verdict, "failed", `${label}：${id} 必须判 failed`);
  const err = it?.error ?? {};
  fiveElements(err);
  assert.ok(err.role.includes("研发岗"), `${label}：${id} 必须退研发岗（实际 role=${err.role}）`);
  assert.ok(err.return_step.includes("研发核查原始记录"), `${label}：退回步骤必须是研发核查原始记录（实际：${err.return_step}）`);
  return err;
}

// =====================================================================
// 一、锚点（合入起点已正确、修复后必须保持的行为）
// =====================================================================

test("锚点 AC-6/AC-2：完整且逐项绑定的证据通过；移除改码前原件仍判 failed 退研发", () => {
  const res = evaluateTrialAcceptance({ candidate: baseCandidate(fullRecords()), report: fullPassReport() });
  assert.equal(item(res, "S1")?.verdict, "passed", "改码前基线记录完整且绑定候选时通过");
  assert.equal(item(res, "S2")?.verdict, "passed", "版本往返序号连续、轨迹与条款一致、按原文件 ID 逐份回读且对照完整时通过");
  assert.equal(item(res, "S3")?.verdict, "not_reviewed", "真首单事项带完整 defer 保留 not_reviewed");
  assert.equal(item(res, "S3")?.classification, "first_order");
  assert.deepEqual(res.problems, []);
  assert.equal(res.submittable, true);

  const removed = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().filter((r) => r.id !== "ev-base-1")),
    report: baseReport([{ id: "S1", verdict: "failed", evidence: "候选内无改码前基线记录" }, s2Passed(), s3Deferred()]),
  });
  const err = expectDevFailed(removed, "S1", "移除改码前原件");
  assert.ok(/基线|改码前/.test(err.evidence_gap), `报错必须指明缺失的是改码前基线记录（实际：${err.evidence_gap}）`);
  assert.equal(removed.submittable, false, "存在 failed 时不得提交通过报告");
});

test("锚点 AC-3b/AC-7：序号中断、换 ID 取件、逐维比对不符、移除中间步骤仍判 failed 退授权运维", () => {
  // 序号中断（ev-round-3 改为 4）
  const broken = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-round-3" ? { ...r, sequence: 4 } : r))),
    report: fullPassReport(),
  });
  const errB = expectOpsFailed(broken, "S2", "序号中断");
  assert.ok(/序号|连续/.test(errB.evidence_gap), `报错必须指明序号不连续（实际：${errB.evidence_gap}）`);

  // 换 ID 取件（orig-9 不在基线锁定原件内）
  const wrongId = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-read-1" ? { ...r, source_id: "orig-9" } : r))),
    report: fullPassReport(),
  });
  const errC = expectOpsFailed(wrongId, "S2", "换 ID 取件");
  assert.ok(/取件|原文件|ID/.test(errC.evidence_gap), `报错必须指明未按原文件 ID 取件（实际：${errC.evidence_gap}）`);

  // 比对不符：名称、摘要、列数任一不符均被指出
  for (const dim of ["名称", "摘要", "列数"]) {
    const mismatch = evaluateTrialAcceptance({
      candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-read-2" ? { ...r, match: false, diffs: [dim] } : r))),
      report: fullPassReport(),
    });
    const errD = expectOpsFailed(mismatch, "S2", `比对不符（${dim}）`);
    assert.ok(errD.evidence_gap.includes(dim), `比对不符必须指出具体维度 ${dim}（实际：${errD.evidence_gap}）`);
    assert.equal(mismatch.submittable, false);
  }

  // 移除中间步骤（序号 1、3 中断）
  const missingMiddle = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().filter((r) => r.id !== "ev-round-2")),
    report: baseReport([s1Passed(), s2Passed(["ev-round-1", "ev-round-3"]), s3Deferred()]),
  });
  expectOpsFailed(missingMiddle, "S2", "移除中间步骤");
});

test("锚点 AC-9：补齐原件后混合条款仅就真首单义务延期，已核对义务的证据仍可追溯", () => {
  const res = evaluateTrialAcceptance(mixedCompleteInput());
  assert.equal(item(res, "M1")?.verdict, "not_reviewed", "补齐改码前原件后，混合条款仅就真首单义务延期");
  assert.equal(item(res, "M2")?.verdict, "passed");
  assert.deepEqual(res.problems, [], "延期意见引用的基线记录 id 必须可在候选内解析（无 unbound 问题），原 ID 与已核对义务的证据仍可追溯");
  assert.equal(res.submittable, true);
});

test("锚点 AC-10：无版本要求的保留场景按签署内容分类、不硬编码、提交对应原件后通过", () => {
  // 分类只依据签署条款文本，不得依据事项编号硬编码
  assert.equal(classifyOpenItem({ id: "P9", text: "由试点人交互提交正式首单并确认执行结果。" }), "first_order");
  assert.equal(classifyOpenItem({ id: "Q7", text: "由试点人交互提交正式首单并确认执行结果。" }), "first_order");
  assert.equal(classifyOpenItem({ id: "X2", text: "在改码前核对并保存锁定基线记录。" }), "trial_verifiable");
  assert.equal(classifyOpenItem({ id: "P3", text: "上线前保留的样例执行记录完整可核对。" }), "trial_verifiable");

  const res = evaluateTrialAcceptance(retainedWithRecordsInput());
  assert.equal(item(res, "P1")?.verdict, "not_reviewed", "真首单依赖事项按签署内容合法保留 not_reviewed");
  assert.equal(item(res, "P2")?.verdict, "passed", "提交对应原件后通过");
  assert.equal(item(res, "P3")?.verdict, "passed", "提交对应原件后通过");
  assert.equal(res.submittable, true);

  // 评估不得为无版本切换要求的任务引入版本试验
  const selfClaim = evaluateTrialAcceptance(retainedSelfClaimInput());
  assert.ok(!/版本(切换|往返|试验)/.test(JSON.stringify(selfClaim.items ?? [])), "评估不得为无版本切换要求的任务引入版本试验");
  assert.equal(item(selfClaim, "P1")?.verdict, "not_reviewed");
});

// =====================================================================
// 二、反例（合入起点误放行/误退回，修复后必须拒绝）
// =====================================================================

test("R1/AC-2 改码后时点、替换来源、替换候选关联的基线记录不得冒充通过（起点误放行）", () => {
  // 将记录改为改码后生成
  const afterChange = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-base-1" ? { ...r, timing: "after_change" } : r))),
    report: fullPassReport(),
  });
  const errA = expectDevFailed(afterChange, "S1", "改码后记录");
  assert.ok(/基线|改码/.test(errA.evidence_gap), `报错必须指向改码前基线记录（实际：${errA.evidence_gap}）`);
  assert.equal(afterChange.submittable, false, "事后生成的基线检查不得冒充改码前记录，不得以首单补办为由通过");

  // 替换来源（不再来自可信原件）
  const swappedSource = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-base-1" ? { ...r, source: "regenerated" } : r))),
    report: fullPassReport(),
  });
  expectDevFailed(swappedSource, "S1", "替换来源");

  // 替换候选关联（基线记录绑定到另一候选）
  const otherCandidate = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-base-1" ? { ...r, candidate: "bld-other-7" } : r))),
    report: fullPassReport(),
  });
  expectDevFailed(otherCandidate, "S1", "替换候选关联");
});

test("R2/AC-3 缺末次回退、调换版本轨迹、轨迹关联另一候选不得以连续序号掩盖（起点误放行）", () => {
  // 保留连续 1、2 而删除末次回退
  const noRollback = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().filter((r) => r.id !== "ev-round-3")),
    report: baseReport([s1Passed(), s2Passed(["ev-round-1", "ev-round-2"]), s3Deferred()]),
  });
  expectOpsFailed(noRollback, "S2", "缺末次回退");
  assert.equal(noRollback.submittable, false, "轨迹缺口必须阻断通过报告");

  // 保留连续 1、2、3 但调换版本轨迹（v1→v1→v2 与条款 v1→v2→v1 不符）
  const swapped = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().map((r) =>
      r.id === "ev-round-2" ? { ...r, version: "v1" } : r.id === "ev-round-3" ? { ...r, version: "v2" } : r,
    )),
    report: fullPassReport(),
  });
  expectOpsFailed(swapped, "S2", "调换版本轨迹");

  // 将轨迹关联另一候选
  const otherCandidate = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().map((r) => (r.kind === "version_roundtrip" ? { ...r, candidate: "bld-other-7" } : r))),
    report: fullPassReport(),
  });
  expectOpsFailed(otherCandidate, "S2", "轨迹关联另一候选");
});

test("R3/AC-4 回读取件七类变异均不得通过（起点误放行）", () => {
  // a) 删除第二份回读及引用（第 2 号日报未按原文件 ID 回读）
  const noSecond = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().filter((r) => r.id !== "ev-read-2")),
    report: baseReport([s1Passed(), s2Passed(["ev-round-1", "ev-round-2", "ev-round-3"], ["ev-read-1"]), s3Deferred()]),
  });
  expectOpsFailed(noSecond, "S2", "删除第二份回读及引用");

  // b) 删除第一份回读及引用
  const noFirst = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().filter((r) => r.id !== "ev-read-1")),
    report: baseReport([s1Passed(), s2Passed(["ev-round-1", "ev-round-2", "ev-round-3"], ["ev-read-2"]), s3Deferred()]),
  });
  expectOpsFailed(noFirst, "S2", "删除第一份回读及引用");

  // c) 丢失 source_id
  const noSourceId = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-read-1" ? omit(r, "source_id") : r))),
    report: fullPassReport(),
  });
  expectOpsFailed(noSourceId, "S2", "丢失 source_id");

  // d) 丢失比较结果
  const noMatch = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-read-2" ? omit(r, "match") : r))),
    report: fullPassReport(),
  });
  expectOpsFailed(noMatch, "S2", "丢失比较结果");

  // e) 重复读取同一文件（两份回读都取 orig-1，第 2 号日报未取件）
  const duplicated = evaluateTrialAcceptance({
    candidate: baseCandidate([
      ...fullRecords().filter((r) => r.id !== "ev-read-2"),
      { id: "ev-read-3", kind: "readback", project: PROJ, candidate: CAND, source_id: "orig-1", match: true, compared: ["名称", "摘要", "列数"] },
    ]),
    report: baseReport([s1Passed(), s2Passed(["ev-round-1", "ev-round-2", "ev-round-3"], ["ev-read-1", "ev-read-3"]), s3Deferred()]),
  });
  expectOpsFailed(duplicated, "S2", "重复读取同一文件");

  // f) 替换候选（回读记录绑定到另一候选）
  const otherCandidate = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-read-1" ? { ...r, candidate: "bld-other-7" } : r))),
    report: fullPassReport(),
  });
  expectOpsFailed(otherCandidate, "S2", "替换候选");

  // g) 仅填 match 而缺签署要求的实际对照值（名称、摘要、列数）
  const noCompared = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().map((r) => (r.kind === "readback" ? omit(r, "compared") : r))),
    report: fullPassReport(),
  });
  expectOpsFailed(noCompared, "S2", "仅填 match 缺对照值");
});

test("R0/AC-6 对照：旧简化夹具（只有序号或 match 布尔值）不再被误放行", () => {
  const legacy = [
    { id: "ev-base-1", kind: "pre_change_baseline", project: PROJ, files: [{ id: "orig-1" }, { id: "orig-2" }, { id: "orig-3" }] },
    { id: "ev-round-1", kind: "version_roundtrip", project: PROJ, sequence: 1 },
    { id: "ev-round-2", kind: "version_roundtrip", project: PROJ, sequence: 2 },
    { id: "ev-round-3", kind: "version_roundtrip", project: PROJ, sequence: 3 },
    { id: "ev-read-1", kind: "readback", project: PROJ, source_id: "orig-1", match: true },
    { id: "ev-read-2", kind: "readback", project: PROJ, source_id: "orig-2", match: true },
  ];
  const res = evaluateTrialAcceptance({ candidate: baseCandidate(legacy), report: fullPassReport() });
  const err1 = expectDevFailed(res, "S1", "旧简化基线记录");
  assert.ok(/基线|改码/.test(err1.evidence_gap), `缺时点/来源/候选关联证明必须退研发（实际：${err1.evidence_gap}）`);
  const err2 = expectOpsFailed(res, "S2", "旧简化轨迹与回读记录");
  assert.equal(res.submittable, false, "原简化证据可被起点误放行，完整证据才满足新判据");
});

test("R2a/AC-7a 版本轨迹跨项目而回读项目不变：不得通过（起点误放行）", () => {
  const res = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().map((r) => (r.kind === "version_roundtrip" ? { ...r, project: "proj-other-9" } : r))),
    report: fullPassReport(),
  });
  const err = expectOpsFailed(res, "S2", "AC-7a 版本轨迹跨项目");
  assert.ok(/项目/.test(err.evidence_gap), `报错必须指明项目不一致（实际：${err.evidence_gap}）`);
  assert.equal(res.submittable, false);
});

test("R4/AC-9 混合条款：真首单部分延期不得掩盖改码前基线义务缺证（起点可提交）", () => {
  const res = evaluateTrialAcceptance(mixedGapInput());
  const err = expectDevFailed(res, "M1", "混合条款基线缺证");
  assert.ok(/基线|改码/.test(err.evidence_gap), `报错必须指向改码前基线义务（实际：${err.evidence_gap}）`);
  assert.equal(item(res, "M2")?.verdict, "passed", "另一事项的通过判定不受影响");
  assert.equal(res.submittable, false, "混合事项的试装义务缺证时整项不得通过，首单依赖部分不得掩盖其他缺证");
});

test("R5/AC-10 候选无记录、意见仅填“已核对”的 passed 必须被阻断（起点误放行）", () => {
  const res = evaluateTrialAcceptance(retainedSelfClaimInput());
  const err2 = expectOpsFailed(res, "P2", "P2 自述通过");
  assert.ok(/记录|依据|追溯/.test(err2.evidence_gap) || err2.evidence_gap.length > 0, "报错必须指明缺少可追溯的候选内记录");
  const err3 = expectOpsFailed(res, "P3", "P3 自述通过");
  fiveElements(err3);
  assert.equal(res.submittable, false, "无法追溯到候选内相应记录的通过意见不得提交");
});

test("R6a/AC-12 同一签署项含基线与版本义务，仅缺版本证据必须退授权运维（起点误退研发）", () => {
  const res = evaluateTrialAcceptance(mixedObligationsVersionOnlyInput());
  const it = item(res, "C1");
  assert.equal(it?.verdict, "failed", "仅缺版本轨迹证据必须判 failed");
  const err = it?.error ?? {};
  fiveElements(err);
  assert.ok(err.role.includes("授权运维岗"), `仅缺版本证据必须退授权运维岗（起点误退研发，实际 role=${err.role}）`);
  assert.ok(err.return_step.includes("授权运维隔离试装取证"), `退回步骤必须是授权运维隔离试装取证（实际：${err.return_step}）`);
  assert.ok(!err.return_step.includes("研发核查原始记录"), "版本缺口不得退回研发核查原始记录");
  assert.equal(res.submittable, false);
});

test("R6b/AC-12 基线与版本证据同时缺证：两岗各自可执行的退回与复验要求", () => {
  const res = evaluateTrialAcceptance(mixedObligationsBothMissingInput());
  const it = item(res, "C1");
  assert.equal(it?.verdict, "failed", "基线与版本证据同时缺证必须判 failed");
  const err = it?.error ?? {};
  fiveElements(err);
  const combined = [err.evidence_gap, err.role, err.return_step, err.recheck].join("；");
  assert.ok(combined.includes("研发岗") && combined.includes("研发核查原始记录"),
    `基线缺证部分必须写明退回研发岗核查原始记录（实际：${combined}）`);
  assert.ok(combined.includes("授权运维岗") && combined.includes("授权运维隔离试装取证"),
    `版本缺证部分必须写明退回授权运维岗隔离试装取证（实际：${combined}）`);
  assert.equal(res.submittable, false);
});

// =====================================================================
// 三、五要素契约（对全部 failed 样例逐条核对，覆盖 AC-2～AC-7、AC-9、AC-10、AC-12）
// =====================================================================

test("AC-12 全部 failed 样例的报错逐条核对五要素", () => {
  const scenarios = [
    ["AC-2 移除原件", {
      candidate: baseCandidate(fullRecords().filter((r) => r.id !== "ev-base-1")),
      report: baseReport([{ id: "S1", verdict: "failed", evidence: "候选内无改码前基线记录" }, s2Passed(), s3Deferred()]),
    }],
    ["AC-2 改码后记录", {
      candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-base-1" ? { ...r, timing: "after_change" } : r))),
      report: fullPassReport(),
    }],
    ["AC-2 替换来源", {
      candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-base-1" ? { ...r, source: "regenerated" } : r))),
      report: fullPassReport(),
    }],
    ["AC-2 替换候选关联", {
      candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-base-1" ? { ...r, candidate: "bld-other-7" } : r))),
      report: fullPassReport(),
    }],
    ["AC-3 缺末次回退", {
      candidate: baseCandidate(fullRecords().filter((r) => r.id !== "ev-round-3")),
      report: baseReport([s1Passed(), s2Passed(["ev-round-1", "ev-round-2"]), s3Deferred()]),
    }],
    ["AC-3 调换版本轨迹", {
      candidate: baseCandidate(fullRecords().map((r) =>
        r.id === "ev-round-2" ? { ...r, version: "v1" } : r.id === "ev-round-3" ? { ...r, version: "v2" } : r,
      )),
      report: fullPassReport(),
    }],
    ["AC-3 轨迹关联另一候选", {
      candidate: baseCandidate(fullRecords().map((r) => (r.kind === "version_roundtrip" ? { ...r, candidate: "bld-other-7" } : r))),
      report: fullPassReport(),
    }],
    ["AC-4 删除第二份回读及引用", {
      candidate: baseCandidate(fullRecords().filter((r) => r.id !== "ev-read-2")),
      report: baseReport([s1Passed(), s2Passed(["ev-round-1", "ev-round-2", "ev-round-3"], ["ev-read-1"]), s3Deferred()]),
    }],
    ["AC-4 丢失 source_id", {
      candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-read-1" ? omit(r, "source_id") : r))),
      report: fullPassReport(),
    }],
    ["AC-4 丢失比较结果", {
      candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-read-2" ? omit(r, "match") : r))),
      report: fullPassReport(),
    }],
    ["AC-4 重复读取同一文件", {
      candidate: baseCandidate([
        ...fullRecords().filter((r) => r.id !== "ev-read-2"),
        { id: "ev-read-3", kind: "readback", project: PROJ, candidate: CAND, source_id: "orig-1", match: true, compared: ["名称", "摘要", "列数"] },
      ]),
      report: baseReport([s1Passed(), s2Passed(["ev-round-1", "ev-round-2", "ev-round-3"], ["ev-read-1", "ev-read-3"]), s3Deferred()]),
    }],
    ["AC-4 替换候选", {
      candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-read-1" ? { ...r, candidate: "bld-other-7" } : r))),
      report: fullPassReport(),
    }],
    ["AC-4 仅填 match 缺对照值", {
      candidate: baseCandidate(fullRecords().map((r) => (r.kind === "readback" ? omit(r, "compared") : r))),
      report: fullPassReport(),
    }],
    ["AC-7a 版本轨迹跨项目", {
      candidate: baseCandidate(fullRecords().map((r) => (r.kind === "version_roundtrip" ? { ...r, project: "proj-other-9" } : r))),
      report: fullPassReport(),
    }],
    ["AC-7b 序号中断", {
      candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-round-3" ? { ...r, sequence: 4 } : r))),
      report: fullPassReport(),
    }],
    ["AC-7c 换 ID 取件", {
      candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-read-1" ? { ...r, source_id: "orig-9" } : r))),
      report: fullPassReport(),
    }],
    ["AC-7d 比对不符（列数）", {
      candidate: baseCandidate(fullRecords().map((r) => (r.id === "ev-read-2" ? { ...r, match: false, diffs: ["列数"] } : r))),
      report: fullPassReport(),
    }],
    ["AC-9 混合条款基线缺证", mixedGapInput()],
    ["AC-10 自述通过", retainedSelfClaimInput()],
    ["AC-12 仅缺版本证据", mixedObligationsVersionOnlyInput()],
    ["AC-12 基线与版本同时缺证", mixedObligationsBothMissingInput()],
  ];
  for (const [label, input] of scenarios) {
    const res = evaluateTrialAcceptance(input);
    const failed = (res.items ?? []).filter((i) => i.verdict === "failed");
    for (const it of failed) {
      assert.ok(it.error, `${label}：${it.id} 判 failed 必须给出报错`);
      for (const key of ["item", "clause", "evidence_gap", "role", "return_step", "recheck"]) {
        assert.ok(typeof it.error?.[key] === "string" && it.error[key].length > 0,
          `${label}：${it.id} 的 failed 报错缺少五要素 ${key}`);
      }
    }
  }
});

// =====================================================================
// 场景输入构造（AC-9 / AC-10 / AC-12 专用签署稿；业务条件只出现在这里）
// =====================================================================

/** AC-9：真首单条款叠加改码前基线义务的混合条款 + 一个独立通过项。 */
const MIXED_BRIEF = [
  { id: "M1", text: "由试点人交互提交正式首单并确认执行结果；并在改码前核对并保存锁定基线记录，基线记录需绑定本候选。" },
  { id: "M2", text: "试装中办理一个合成样例并保留执行记录。" },
];

function mixedCandidate(records) {
  return {
    build_id: "bld-4",
    evidence: { receipts: [{ id: "rcpt-reg-4" }], open: MIXED_BRIEF },
    trial: { project: "proj-iso-4", records },
  };
}

function mixedReport(m1Opinion) {
  return {
    receipts: ["rcpt-reg-4"],
    opinions: [m1Opinion, { id: "M2", verdict: "passed", evidence: "依据 ev-samp-4 合成样例执行记录" }],
  };
}

const m1Deferred = (evidence) => ({
  id: "M1",
  verdict: "not_reviewed",
  evidence,
  defer: { reason: "已签条款约定由试点人在正式首单交互确认，试装阶段无法产生该事实", first_order_check: "核对试点人交互提交与执行结果" },
});

/** AC-9 反例：基线义务缺证 + 完整 defer（起点可提交）。 */
function mixedGapInput() {
  return {
    candidate: mixedCandidate([{ id: "ev-samp-4", kind: "synthetic_case", project: "proj-iso-4", candidate: "bld-4" }]),
    report: mixedReport(m1Deferred("只有正式首单才能观察试点人交互提交与执行结果；首单核验内容：核对试点人交互提交与执行结果")),
  };
}

/** AC-9 锚点：补齐改码前原件后，仅就真首单义务延期且已核对义务可追溯。 */
function mixedCompleteInput() {
  return {
    candidate: mixedCandidate([
      { id: "ev-base-9", kind: "pre_change_baseline", project: "proj-iso-4", candidate: "bld-4", timing: "before_change", source: "original", files: [{ id: "orig-4" }] },
      { id: "ev-samp-4", kind: "synthetic_case", project: "proj-iso-4", candidate: "bld-4" },
    ]),
    report: mixedReport(m1Deferred("改码前基线已按签署要求核对并绑定本候选（依据 ev-base-9）；只有正式首单才能观察试点人交互提交与执行结果；首单核验内容：核对试点人交互提交与执行结果")),
  };
}

/** AC-10：独立保留任务的另一组签署项（无版本切换要求）。 */
const RETAINED_BRIEF = [
  { id: "P1", text: "由试点人交互提交正式首单并确认执行结果。" },
  { id: "P2", text: "试装中办理一个合成样例并保留执行记录。" },
  { id: "P3", text: "上线前保留的样例执行记录完整可核对。" },
];

function retainedCandidate(records) {
  return {
    build_id: "bld-3",
    evidence: { receipts: [{ id: "rcpt-reg-3" }], open: RETAINED_BRIEF },
    trial: { project: "proj-iso-3", records },
  };
}

function retainedReport(p2Evidence, p3Evidence) {
  return {
    receipts: ["rcpt-reg-3"],
    opinions: [
      { id: "P1", verdict: "not_reviewed", evidence: "只有正式首单才能观察试点人交互提交；首单核验内容：核对试点人交互提交与执行结果", defer: { reason: "已签条款约定由试点人在正式首单交互确认", first_order_check: "核对试点人交互提交与执行结果" } },
      { id: "P2", verdict: "passed", evidence: p2Evidence },
      { id: "P3", verdict: "passed", evidence: p3Evidence },
    ],
  };
}

/** AC-10 反例：候选无记录、意见仅填“已核对”（起点误放行）。 */
function retainedSelfClaimInput() {
  return { candidate: retainedCandidate([]), report: retainedReport("已核对", "已核对") };
}

/** AC-10 锚点：提交对应原件后通过。 */
function retainedWithRecordsInput() {
  return {
    candidate: retainedCandidate([{ id: "ev-samp-3", kind: "synthetic_case", project: "proj-iso-3", candidate: "bld-3" }]),
    report: retainedReport("依据 ev-samp-3 合成样例执行记录", "依据 ev-samp-3 保留的样例执行记录完整可核对"),
  };
}

/** AC-12：同一签署项同时承载改码前基线义务与版本往返义务。 */
const MIXED_OBLIGATIONS_BRIEF = [
  { id: "C1", text: "在改码前核对并保存锁定基线记录，并在同一隔离项目按 v1→v2→v1 完成版本切换与回退并依次取得序号。" },
];

function obligationsCandidate(records) {
  return {
    build_id: "bld-5",
    evidence: { receipts: [{ id: "rcpt-reg-5" }], open: MIXED_OBLIGATIONS_BRIEF },
    trial: { project: "proj-iso-5", records },
  };
}

function obligationsReport(evidence) {
  return { receipts: ["rcpt-reg-5"], opinions: [{ id: "C1", verdict: "passed", evidence }] };
}

/** AC-12 反例 1：仅缺版本证据（基线完整）。 */
function mixedObligationsVersionOnlyInput() {
  return {
    candidate: obligationsCandidate([
      { id: "ev-base-C", kind: "pre_change_baseline", project: "proj-iso-5", candidate: "bld-5", timing: "before_change", source: "original", files: [{ id: "orig-5" }] },
    ]),
    report: obligationsReport("依据 ev-base-C 改码前基线记录"),
  };
}

/** AC-12 反例 2：基线与版本证据同时缺证。 */
function mixedObligationsBothMissingInput() {
  return {
    candidate: obligationsCandidate([{ id: "ev-note-5", kind: "manual_statement", project: "proj-iso-5" }]),
    report: obligationsReport("依据 ev-note-5 的说明与已核对结论"),
  };
}
