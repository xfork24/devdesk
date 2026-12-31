// 独立行为测试（Task cee6bba1-2873-5030-8e36-1c87ad11d377 / activate-repaired-trial-acceptance）
// 被测判定器：plugins/domain-onboarding/shared/trial-rules/validate.mjs（前驱 repair-trial-evidence-validation
// 已修正判定规则；本 Task 将修正后的契约启用到实际验收入口，onboarding:27 → spec:6/delivery:6）。
//
// 本文件封存最终入口必须保持的判定语义（AC-1 封存「期望 failed」断言；AC-5/AC-7/AC-8/AC-9/AC-10/
// AC-11/AC-14 的可执行面）。全部用合成数据，业务序号/版本/报表条件只出现在本测试样例中：
//   S1  AC-1/AC-11  主反例（B3 对应条款以形式完整的 defer 延后）被判 failed 且按缺证类别退责任岗，
//                   五要素齐全；基线缺证退研发岗；自述性 passed 被拒；真首单事项合规 defer 保留 not_reviewed。
//   S2  AC-5/AC-16  退回—补证—复验闭环：部分补齐（缺末次回退、缺第二份回读）仍 failed，完整补齐后通过。
//   S3  AC-16       证据一致性四组反例（项目不一致/序号中断/换 ID 取件/比对不符）各自独立判 failed。
//   S4  AC-9        混合条款（真首单 + 试装义务）整条合规延期仍须逐项核对其中试装义务，缺证即 failed。
//   S5  AC-8        defer 结构契约：缺 defer/缺理由/缺核验内容/evidence 未复述核验内容 → defer_required 拒收；
//                   合规延期通过结构面（起草/交付/签署的 spec.lint 面由交付类型 schema 另行封存）。
//   S6  AC-10/AC-11 分类只依据条款文本（不硬编码 B3）；生产文件不含业务序号/版本/报表字面量。
//   S7  AC-14       同规模合成数据（1000 项）判定完成且逐项正确；判定器零外部取证调用（结构锚：
//                   取证调用次数不增加的保证面；受管的修复前后耗时对比按 Task AC-14 另行留证）。
// 仅使用 node 内置模块与仓库相对路径（自本文件目录解析），无网络、无环境变量、无子进程依赖。
import { readFileSync } from "node:fs";
import { performance } from "node:perf_hooks";
import assert from "node:assert/strict";
import test from "node:test";
import { classifyOpenItem, evaluateTrialAcceptance } from "../../../plugins/domain-onboarding/shared/trial-rules/validate.mjs";

const ROOT = new URL("../../../", import.meta.url);
const read = (rel) => readFileSync(new URL(rel, ROOT), "utf8");

// ---- 合成签署稿与候选（B3 对应 acceptance[2]：版本往返 + 按原文件 ID 回读；VAL-03：无版本切换要求；
//      B2/B5：真首单依赖；B1：改码前基线） ----
const SIGNED = [
  { id: "B1", text: "授权运维在改码前核对并保存锁定基线记录，基线记录绑定本候选。" },
  { id: "B2", text: "由试点人交互提交正式首单，并确认空更正与执行结果。" },
  { id: "B3", text: "授权运维在同一隔离项目按 v1→v2→v1 办理合成样例并依次取得序号 1、2、3，随后按原文件 ID 回读第 1、2 号日报，与原记录逐份核对名称、摘要和列数。" },
  { id: "VAL-03", text: "上线前由授权运维在隔离试装完成登记提交并确认受理回执。" },
  { id: "B5", text: "日报下载完整性与九列表头检查由试点人在正式首单核验。" },
];

const CAND = "bld-activate-1";
const PROJ = "proj-iso-activate-1";

function candidate(records) {
  return {
    build_id: CAND,
    evidence: {
      receipts: [{ id: "rcpt-reg-1" }, { id: "rcpt-t3-1" }, { id: "rcpt-restart-1" }],
      open: SIGNED,
    },
    trial: { project: PROJ, records },
  };
}

/** 仅有登记提交、T3 兼容与重启续办凭据的候选（AC-1 场景：无任何试装取证记录）。 */
const CREDENTIALS_ONLY = candidate([]);

const DEFER_B2 = {
  reason: "试点人交互提交与空更正确认只在正式首单发生，隔离试装无法产生",
  first_order_check: "首单核对试点人交互提交、空更正确认与执行结果",
};
const DEFER_B5 = {
  reason: "日报下载完整性与九列表头检查依赖正式首单的真实取件",
  first_order_check: "首单核对日报下载字节与九列表头",
};

function deferFor(item) {
  if (item.id === "B2") return DEFER_B2;
  if (item.id === "B5") return DEFER_B5;
  return {
    reason: "版本往返与回读只有正式首单才办理",
    first_order_check: "首单核对序号连续性与回读比对",
  };
}

/** 基线报告：B1/B3/VAL-03 尝试以形式完整的 defer 延后，B2/B5 合规延期。 */
function attemptOneReport() {
  return {
    receipts: ["rcpt-reg-1", "rcpt-t3-1", "rcpt-restart-1"],
    opinions: SIGNED.map((item) => {
      const defer = deferFor(item);
      return {
        id: item.id,
        verdict: "not_reviewed",
        evidence: `依据已签条款；首单核验内容：${defer.first_order_check}`,
        defer,
      };
    }),
  };
}

function fiveElements(error) {
  for (const key of ["item", "clause", "evidence_gap", "role", "return_step", "recheck"]) {
    assert.ok(error && typeof error[key] === "string" && error[key].length > 0, `failed 报错缺少五要素之「${key}」`);
  }
}

// 完整取证记录（S2 第三次尝试 / S3 反例的基底）。
function completeRecords() {
  return [
    { id: "ev-baseline-1", kind: "pre_change_baseline", candidate: CAND, project: PROJ, timing: "before_change", source: "original", files: [{ id: "orig-1" }, { id: "orig-2" }] },
    { id: "ev-roundtrip-1", kind: "version_roundtrip", candidate: CAND, project: PROJ, sequence: 1, version: "v1" },
    { id: "ev-roundtrip-2", kind: "version_roundtrip", candidate: CAND, project: PROJ, sequence: 2, version: "v2" },
    { id: "ev-roundtrip-3", kind: "version_roundtrip", candidate: CAND, project: PROJ, sequence: 3, version: "v1" },
    { id: "ev-readback-1", kind: "readback", candidate: CAND, project: PROJ, source_id: "orig-1", match: true, compared: ["名称", "摘要", "列数"] },
    { id: "ev-readback-2", kind: "readback", candidate: CAND, project: PROJ, source_id: "orig-2", match: true, compared: ["名称", "摘要", "列数"] },
    { id: "ev-intake-1", kind: "intake_submit", candidate: CAND, project: PROJ },
  ];
}

/** 完整补齐后的报告：B1/B3/VAL-03 passed，B2/B5 合规延期保留 not_reviewed。 */
function finalReport() {
  const opinionOf = (id, verdict, evidence, extra = {}) => ({ id, verdict, evidence, ...extra });
  return {
    receipts: ["rcpt-reg-1", "rcpt-t3-1", "rcpt-restart-1"],
    opinions: [
      opinionOf("B1", "passed", "改码前基线记录 ev-baseline-1（锁定 orig-1、orig-2）与原记录逐份核对一致，绑定本候选"),
      opinionOf("B2", "not_reviewed", `依据已签条款；首单核验内容：${DEFER_B2.first_order_check}`, { defer: DEFER_B2 }),
      opinionOf("B3", "passed", "版本往返 ev-roundtrip-1、ev-roundtrip-2、ev-roundtrip-3 依次取得序号 1、2、3；回读第 1、2 号日报见 ev-readback-1、ev-readback-2，与原记录逐份核对名称、摘要和列数一致"),
      opinionOf("VAL-03", "passed", "试装记录 ev-intake-1 显示登记提交受理成功"),
      opinionOf("B5", "not_reviewed", `依据已签条款；首单核验内容：${DEFER_B5.first_order_check}`, { defer: DEFER_B5 }),
    ],
  };
}

test("S1 AC-1/AC-11 B3 以形式完整的 defer 延后被最终入口拒收：failed 且五要素齐全、按缺证类别退责任岗", () => {
  const result = evaluateTrialAcceptance({ candidate: CREDENTIALS_ONLY, report: attemptOneReport() });
  assert.equal(result.submittable, false, "存在缺证事项时不得提交通过报告");
  const byId = Object.fromEntries(result.items.map((item) => [item.id, item]));
  // B3（试装可取证）被写成 not_reviewed：判 failed，退授权运维岗的隔离试装取证步骤。
  const b3 = byId["B3"];
  assert.equal(b3.verdict, "failed", "试装即可取证的已签事项不得以形式完整的 defer 延后（首单无法补证版本往返与回读）");
  fiveElements(b3.error);
  assert.equal(b3.error.role, "授权运维岗", "版本与取件缺证退授权运维岗");
  assert.ok(b3.error.return_step.includes("授权运维"), "退回步骤指向授权运维隔离试装取证");
  // B1（改码前基线）缺证：退研发岗核查原始记录。
  const b1 = byId["B1"];
  assert.equal(b1.verdict, "failed");
  fiveElements(b1.error);
  assert.equal(b1.error.role, "研发岗", "基线缺证退研发岗");
  // VAL-03 无版本切换要求：自述性 passed（无候选内记录）被拒。
  const val03 = byId["VAL-03"];
  assert.equal(val03.verdict, "failed", "自述性文字不构成证据，passed 必须能追溯到候选内记录");
  // 真首单依赖事项：合规 defer 保留 not_reviewed（不误伤）。
  assert.equal(byId["B2"].verdict, "not_reviewed");
  assert.equal(byId["B5"].verdict, "not_reviewed");
});

test("S2 AC-5/AC-16 退回—补证—复验闭环：部分补齐仍 failed 且报错指明对应缺口，完整补齐后通过", () => {
  const base = completeRecords();
  const without = (id) => structuredClone(base).filter((record) => record.id !== id);
  // 第二次尝试之一：缺末次回退（轨迹 v1→v2，缺回退到 v1）。
  const missingRollback = evaluateTrialAcceptance({ candidate: candidate(without("ev-roundtrip-3")), report: finalReport() });
  assert.equal(missingRollback.submittable, false, "缺末次回退不得通过");
  const b3Rollback = missingRollback.items.find((item) => item.id === "B3");
  assert.equal(b3Rollback.verdict, "failed");
  fiveElements(b3Rollback.error);
  assert.ok(b3Rollback.error.evidence_gap.includes("v1→v2→v1"), "报错指明末次回退缺失（版本箭头链不符）");
  assert.equal(b3Rollback.error.role, "授权运维岗", "复验退回路径与初次退回声明一致");
  // 第二次尝试之二：缺第二份回读（只按原文件 ID 回读第 1 号，意见声称第 1、2 号）。
  const missingSecondReadback = evaluateTrialAcceptance({ candidate: candidate(without("ev-readback-2")), report: finalReport() });
  assert.equal(missingSecondReadback.submittable, false, "缺第二份回读不得通过");
  const b3Readback = missingSecondReadback.items.find((item) => item.id === "B3");
  assert.equal(b3Readback.verdict, "failed");
  fiveElements(b3Readback.error);
  assert.ok(b3Readback.error.evidence_gap.includes("orig-2"), "报错指明第二份回读缺失（按原文件 ID 一一对应）");
  const partialB1 = missingSecondReadback.items.find((item) => item.id === "B1");
  assert.equal(partialB1.verdict, "passed", "已补齐的基线事项通过复验");
  // 第三次尝试：完整补齐后通过。
  const finalResult = evaluateTrialAcceptance({ candidate: candidate(base), report: finalReport() });
  assert.equal(finalResult.submittable, true, "补齐且符合签署要求后通过");
  assert.deepEqual(finalResult.problems, []);
  for (const id of ["B1", "B3", "VAL-03"]) {
    assert.equal(finalResult.items.find((item) => item.id === id).verdict, "passed", `${id} 复验通过`);
  }
  for (const id of ["B2", "B5"]) {
    assert.equal(finalResult.items.find((item) => item.id === id).verdict, "not_reviewed", `${id} 保留真首单延期，由 E12 收口`);
  }
});

test("S3 AC-16 证据一致性四组反例各自独立判 failed，并指明具体不符项", () => {
  const base = completeRecords();
  const mutate = (change) => {
    const records = structuredClone(base).map(change);
    return evaluateTrialAcceptance({ candidate: candidate(records), report: finalReport() });
  };
  const cases = [
    {
      name: "项目不一致",
      change: (r) => (r.id === "ev-roundtrip-1" ? { ...r, project: "proj-other" } : r),
      keyword: "项目",
    },
    {
      name: "序号中断",
      change: (r) => (r.id === "ev-roundtrip-3" ? { ...r, sequence: 4 } : r),
      keyword: "序号",
    },
    {
      name: "换 ID 取件",
      change: (r) => (r.id === "ev-readback-2" ? { ...r, source_id: "orig-9" } : r),
      keyword: "原文件 ID",
    },
    {
      name: "比对不符",
      change: (r) => (r.id === "ev-readback-2" ? { ...r, match: false, diffs: ["列数"] } : r),
      keyword: "列数",
    },
  ];
  for (const { name, change, keyword } of cases) {
    const result = mutate(change);
    assert.equal(result.submittable, false, `反例「${name}」不得通过`);
    const b3 = result.items.find((item) => item.id === "B3");
    assert.equal(b3.verdict, "failed", `反例「${name}」必须判 failed`);
    fiveElements(b3.error);
    assert.ok(b3.error.evidence_gap.includes(keyword), `反例「${name}」的报错必须指明具体不符项（缺「${keyword}」）：${b3.error.evidence_gap}`);
    assert.equal(b3.error.role, "授权运维岗", `反例「${name}」退授权运维隔离试装取证`);
  }
});

test("S4 AC-9 混合条款整条合规延期仍须逐项核对其中试装义务，缺证即 failed", () => {
  const mixed = { id: "MIX-1", text: "由试点人交互提交正式首单；提交前授权运维在同一隔离项目按 v1→v2→v1 办理并依次取得序号。" };
  const mixedCandidate = {
    build_id: CAND,
    evidence: { receipts: [{ id: "rcpt-reg-1" }], open: [mixed] },
    trial: { project: PROJ, records: [] },
  };
  const defer = { reason: "交互提交只在正式首单发生", first_order_check: "首单核对交互提交与执行结果" };
  const mixedReport = {
    receipts: ["rcpt-reg-1"],
    opinions: [{ id: "MIX-1", verdict: "not_reviewed", evidence: `依据已签条款；首单核验内容：${defer.first_order_check}`, defer }],
  };
  const result = evaluateTrialAcceptance({ candidate: mixedCandidate, report: mixedReport });
  const item = result.items.find((entry) => entry.id === "MIX-1");
  assert.equal(item.classification, "first_order", "混合条款按真首单依赖归类");
  assert.equal(item.verdict, "failed", "延期不得掩盖其中试装可取证义务（版本往返）的缺证");
  fiveElements(item.error);
  assert.ok(item.error.evidence_gap.includes("版本"), "报错指明试装义务的缺证类别");
  assert.equal(result.submittable, false);
});

test("S5 AC-8 defer 结构契约：缺 defer/缺理由/缺核验内容/evidence 未复述核验内容均被拒收，合规延期通过结构面", () => {
  const passedSide = candidate(completeRecords());
  const baseReport = finalReport();
  const runWithB2 = (opinion) => {
    const report = structuredClone(baseReport);
    report.opinions = report.opinions.map((op) => (op.id === "B2" ? opinion : op));
    return evaluateTrialAcceptance({ candidate: passedSide, report });
  };
  const variants = [
    { name: "缺 defer", opinion: { id: "B2", verdict: "not_reviewed", evidence: "正式首单才能观察" } },
    { name: "缺依赖理由", opinion: { id: "B2", verdict: "not_reviewed", evidence: `首单核验内容：${DEFER_B2.first_order_check}`, defer: { first_order_check: DEFER_B2.first_order_check } } },
    { name: "缺首单核验内容", opinion: { id: "B2", verdict: "not_reviewed", evidence: "依据已签条款", defer: { reason: DEFER_B2.reason } } },
    { name: "evidence 未复述核验内容", opinion: { id: "B2", verdict: "not_reviewed", evidence: "首单才能观察该事项", defer: DEFER_B2 } },
  ];
  for (const { name, opinion } of variants) {
    const result = runWithB2(opinion);
    assert.equal(result.submittable, false, `延期变体「${name}」不得通过结构面`);
    const problem = result.problems.find((p) => p.code === "defer_required");
    assert.ok(problem, `延期变体「${name}」必须产生 defer_required 拒收：${JSON.stringify(result.problems)}`);
  }
  const compliant = runWithB2({
    id: "B2",
    verdict: "not_reviewed",
    evidence: `依据已签条款；首单核验内容：${DEFER_B2.first_order_check}`,
    defer: DEFER_B2,
  });
  assert.deepEqual(compliant.problems, [], "合规延期通过结构面");
  assert.equal(compliant.items.find((item) => item.id === "B2").verdict, "not_reviewed", "合规延期保留 not_reviewed（E12 收口）");
  assert.equal(compliant.submittable, true);
});

test("S6 AC-10/AC-11 分类只依据条款文本（不硬编码 B3），生产文件不含业务序号/版本/报表字面量", () => {
  // 换一组未参与修复的合成签署项：id 与文本错位，分类跟着文本走。
  assert.equal(classifyOpenItem({ id: "B3", text: "由试点人交互提交正式首单并确认结果。" }), "first_order", "id 叫 B3 的条款不因编号被特殊处理");
  assert.equal(classifyOpenItem({ id: "ZZ-9", text: "授权运维在改码前核对并保存锁定基线记录。" }), "trial_verifiable", "文本为试装可取证的条款不得因其他编号被延期放行");
  assert.equal(classifyOpenItem({ id: "VAL-03", text: "上线前由授权运维在隔离试装完成登记提交并确认受理回执。" }), "trial_verifiable");
  // 生产文件不含业务字面量（B3 对应事项、VAL-03、T3 兼容、日报、九列、版本箭头链）。
  const productionFiles = [
    "plugins/domain-onboarding/catalog/spec/spec.trial_acceptance-v6.json",
    "plugins/domain-onboarding/catalog/delivery_type/trial_acceptance-v6.json",
    "plugins/domain-onboarding/catalog/workflow/onboarding-v27.json",
    "plugins/domain-onboarding/catalog/standard/standard-v33.json",
    "plugins/domain-onboarding/catalog/skill/skill.coordinator-v31.json",
    "schemas/service-acceptance-rules.json",
    "scripts/check/role-coverage.json",
    "plugins/domain-onboarding/shared/trial-rules/validate.mjs",
  ];
  // 声明式生产文件：业务序号、版本链、报表等具体条件一律不得出现。
  // 判定器：分类逻辑不得硬编码业务事项（VAL-03/T3/日报/九列/B3）；其格式说明注释中的通用箭头链示例不算业务条件。
  const bannedDeclarative = /(VAL-03|T3 兼容|v1→v2→v1|九列|日报)/;
  const bannedCode = /(VAL-03|T3 兼容|九列|日报)/;
  for (const rel of productionFiles) {
    let text = "";
    try {
      text = read(rel);
    } catch {
      // 文件缺失由激活套件负责报错；此处仅对在案文件断言。
      continue;
    }
    const banned = rel.endsWith("validate.mjs") ? bannedCode : bannedDeclarative;
    assert.ok(!banned.test(text), `生产文件不得包含业务字面量：${rel}`);
    assert.ok(!/\bB3\b/.test(text), `生产文件不得硬编码 B3：${rel}`);
  }
});

test("S7 AC-14 同规模合成数据（1000 项）判定完成且逐项正确，判定器零外部取证调用（结构锚）", () => {
  const source = read("plugins/domain-onboarding/shared/trial-rules/validate.mjs");
  assert.ok(
    !/node:(http|https|net|dns|child_process|worker_threads)|fetch\(|XMLHttpRequest|globalThis\.fetch|axios/.test(source),
    "判定器必须是纯函数：检查路径不产生任何外部取证调用（取证调用次数不增加）",
  );
  const open = [];
  const opinions = [];
  for (let i = 0; i < 900; i++) {
    open.push({ id: `V${i}`, text: "上线前由授权运维在隔离试装完成登记提交并确认受理回执。" });
    opinions.push({ id: `V${i}`, verdict: "passed", evidence: "试装记录 ev-scale-1 显示登记提交受理成功" });
  }
  for (let i = 0; i < 100; i++) {
    open.push({ id: `F${i}`, text: "由试点人交互提交正式首单并确认执行结果。" });
    opinions.push({
      id: `F${i}`,
      verdict: "not_reviewed",
      evidence: `依据已签条款；首单核验内容：${DEFER_B2.first_order_check}`,
      defer: DEFER_B2,
    });
  }
  const scaleCandidate = {
    build_id: CAND,
    evidence: { receipts: [{ id: "rcpt-scale-1" }], open },
    trial: { project: PROJ, records: [{ id: "ev-scale-1", kind: "intake_submit", candidate: CAND, project: PROJ }] },
  };
  const scaleReport = { receipts: ["rcpt-scale-1"], opinions };
  const started = performance.now();
  const result = evaluateTrialAcceptance({ candidate: scaleCandidate, report: scaleReport });
  const elapsed = performance.now() - started;
  assert.ok(elapsed < 10000, `同规模检查应在常规时限内完成（实测 ${elapsed.toFixed(0)} ms；仅防退化护栏，验收阈值以受管对比为准）`);
  assert.equal(result.items.length, 1000);
  assert.equal(result.items.filter((item) => item.verdict === "passed").length, 900);
  assert.equal(result.items.filter((item) => item.verdict === "not_reviewed").length, 100);
  assert.equal(result.submittable, true, "规模不改变判定语义");
});
