// 独立行为测试（Task a0a82212-b4ee-54a1-b4b8-3be23fe4e10f / repair2-structured-obligations）
// Red 起点：workspace.version = 43221cae30997d8b3af42c0a750fe2d2c5e5b980（repair1_tasks 末次 sync 绑定）。
//
// 被测接口（本 Task 新增的结构化判定入口，见交付 interfaces 预置声明；实现落点为 Task creates_files 中的
// plugins/domain-onboarding/runtime/trial-acceptance.mjs）：
//   evaluateTrialAcceptance({ candidate, report }) =>
//     { submittable, items: [{ id, verdict, error? }], problems: [{ code, message }] }
//   结果形态与既有判定器一致（保留 E10 回执覆盖、逐项覆盖、至少一项通过等提交条件，
//   真首单待核验项以既有 defer 形式交给 E12）。旧导出 evaluateTrialAcceptance/classifyOpenItem
//   仍按历史语义存在于 shared/trial-rules/validate.mjs（委托历史模块），由既有封存断言覆盖，不在本文件范围。
//
// 结构化契约（判定器只使用结构化事实；条款与意见文字仅供人阅读与定位，一律不解析）：
//   candidate.evidence.receipts           平台回执（E10：report.receipts 必须与其 id 集合相等）。
//   candidate.evidence.open[i]            签署项 { id, text }；opinions 与其 id 一对一。
//   candidate.trial                       { project, records }；records 沿用既有记录字段：
//     pre_change_baseline                 timing("before_change")、source("original")、files[{id}]=锁定原件。
//     version_roundtrip                   sequence(数字)、version(文本)。
//     readback                            source_id、match(布尔)、compared[维度]、diffs?
//     pre_launch_isolation                上线前隔离核验的原始执行记录。
//   report.opinions[i]                    { id, verdict(申报), evidence(人读), obligations[], defer? }
//     obligations[j]（非空清单，每项义务含唯一 ID、类型、责任岗、适用的原件 ID、明确凭据引用）：
//       pre_change_baseline                { id, type, owner:"研发岗", credentials:[记录id] }
//       version_roundtrip                  { id, type, owner:"授权运维岗", chain:[版本链], sequences:[序号], credentials:[...] }
//                                          期望版本链与序号来自清单本身。
//       readback                           { id, type, owner:"授权运维岗", source_ids:[原ID], dimensions:[维度], credentials:[...] }
//                                          原件与比对维度来自清单，且 source_ids 必须落在锁定原件记录内。
//       pre_launch_isolation               { id, type, owner:"授权运维岗", credentials:[记录id] }
//       first_order                        { id, type, owner, reason(延期理由), first_order_check(逐项核验内容) }
//                                          以既有 defer 形式延期，不要求试装内凭据。
//
// 判定语义（全部失败关闭）：
//   - 义务清单缺失/为空、未知义务类型、申报结论与计算结论不一致 → 该签署项 failed。
//   - 现场义务（前四类）必须引用候选内对应类型的试装记录凭据：未知凭据、类型不符、未绑定本候选/
//     本隔离项目均构成缺口；平台回执 id 原样回显仅证明引用集合完整，不能充当现场义务凭据。
//   - 基线：被引记录 timing=before_change 且 source=original（事后记录不得冒充改码前记录）。
//   - 轨迹：被引记录逐条绑定项目与候选，按 sequence 排序后逐位实现清单声明的版本链与序号（缺中间
//     切换或末次回退均为缺口；基线 43221cae 上只改第 2 条 project / 第 3 条 candidate 被错误放行的
//     R2 缺陷必须闭合——末条记录同样被校验）。
//   - 回读：每个声明的原 ID 有恰好一份相符回读（match=true 且 compared 覆盖清单声明维度），
//     缺口指明具体原 ID / 维度；回读范围不随意见措辞变化。
//   - 计算结论：任一现场缺口 → failed；全部现场义务满足且含 first_order 义务 → not_reviewed；
//     否则 passed。申报与计算不一致时失败关闭，报错仍给出证据缺口与责任岗。
//   - failed 报错五要素：item(签署项)/clause/evidence_gap(引用义务 ID 与具体缺口)/role(义务责任岗)/
//     return_step(研发核查原始记录 / 授权运维隔离试装取证)/recheck(复验要求)；多类缺证合并列出全部
//     责任岗与退回路径。
//
// 仅使用 node 内置模块，全部为合成数据；业务序号/版本/报表条件只出现在本文件样例中，
// 无网络、无环境变量、无文件读取、无子进程依赖。
import assert from "node:assert/strict";
import test from "node:test";
import { evaluateTrialAcceptance } from "../../../plugins/domain-onboarding/runtime/trial-acceptance.mjs";

// ---- 合成候选与报告（结构化契约夹具） ----
const CAND = "bld-struct-1";
const PROJ = "proj-iso-struct-1";
const RECEIPTS = ["rcpt-reg-1", "rcpt-t3-1", "rcpt-restart-1"];

const baselineRec = (over = {}) => ({
  id: "ev-base-1", kind: "pre_change_baseline", project: PROJ, candidate: CAND,
  timing: "before_change", source: "original",
  files: [{ id: "orig-1" }, { id: "orig-2" }, { id: "orig-3" }],
  ...over,
});
const roundRec = (n, ver, over = {}) => ({
  id: `ev-round-${n}`, kind: "version_roundtrip", project: PROJ, candidate: CAND,
  sequence: n, version: ver, ...over,
});
const readRec = (n, src, over = {}) => ({
  id: `ev-read-${n}`, kind: "readback", project: PROJ, candidate: CAND,
  source_id: src, match: true, compared: ["名称", "摘要", "列数"], ...over,
});
const isoRec = (id, over = {}) => ({ id, kind: "pre_launch_isolation", project: PROJ, candidate: CAND, ...over });

const fullSet = () => [
  baselineRec(),
  roundRec(1, "v1"), roundRec(2, "v2"), roundRec(3, "v1"),
  readRec(1, "orig-1"), readRec(2, "orig-2"),
];

const obBaseline = (id = "O-B", cred = "ev-base-1") => ({ id, type: "pre_change_baseline", owner: "研发岗", credentials: [cred] });
const obRound = (id = "O-T", creds = ["ev-round-1", "ev-round-2", "ev-round-3"]) => ({
  id, type: "version_roundtrip", owner: "授权运维岗", chain: ["v1", "v2", "v1"], sequences: [1, 2, 3], credentials: creds,
});
const obRead = (id = "O-R", sources = ["orig-1", "orig-2"], creds = ["ev-read-1", "ev-read-2"]) => ({
  id, type: "readback", owner: "授权运维岗", source_ids: sources, dimensions: ["名称", "摘要", "列数"], credentials: creds,
});
const obIso = (id, creds) => ({ id, type: "pre_launch_isolation", owner: "授权运维岗", credentials: creds });
const obFirst = (id) => ({
  id, type: "first_order", owner: "试点人",
  reason: "已签条款约定由试点人在正式首单交互确认，试装阶段无法产生该事实",
  first_order_check: "核对试点人交互提交与执行结果",
});

const candidate = (open, records) => ({
  build_id: CAND,
  evidence: { receipts: RECEIPTS.map((id) => ({ id })), open },
  trial: { project: PROJ, records },
});
const report = (opinions, receipts = RECEIPTS) => ({ receipts, opinions });
const opinion = (id, verdict, obligations, evidence, defer) => ({
  id,
  verdict,
  evidence: evidence ?? "意见文字仅供人阅读与定位，判定器不解析本字段",
  ...(Array.isArray(obligations) ? { obligations } : {}),
  ...(defer ? { defer } : {}),
});
const deferForm = (check = "核对试点人交互提交与执行结果") => ({
  reason: "已签条款约定由试点人在正式首单交互确认，试装阶段无法产生该事实",
  first_order_check: check,
});

const adjudicate = (input) => {
  assert.equal(typeof evaluateTrialAcceptance, "function", "结构化判定入口 evaluateTrialAcceptance 必须由新处理器导出");
  return evaluateTrialAcceptance(input);
};
const itemOf = (res, id) => (res?.items ?? []).find((i) => i?.id === id);
const problemCodes = (res) => (res?.problems ?? []).map((p) => p?.code);

function fiveElements(err) {
  for (const key of ["item", "clause", "evidence_gap", "role", "return_step", "recheck"]) {
    assert.ok(typeof err?.[key] === "string" && err[key].length > 0, `failed 报错缺少五要素 ${key}`);
  }
}
function expectFailed(res, id, label) {
  const it = itemOf(res, id);
  assert.equal(it?.verdict, "failed", `${label}：${id} 必须判 failed`);
  fiveElements(it?.error);
  return it.error;
}
function expectDevPath(err, label) {
  assert.ok(err.role.includes("研发岗"), `${label}：必须退研发岗（实际 role=${err.role}）`);
  assert.ok(err.return_step.includes("研发核查原始记录"), `${label}：退回步骤必须是研发核查原始记录（实际：${err.return_step}）`);
}
function expectOpsPath(err, label) {
  assert.ok(err.role.includes("授权运维岗"), `${label}：必须退授权运维岗（实际 role=${err.role}）`);
  assert.ok(err.return_step.includes("授权运维隔离试装取证"), `${label}：退回步骤必须是授权运维隔离试装取证（实际：${err.return_step}）`);
}

// ---- T1 AC-6：三项义务写在同一合成条款，完整凭据通过；换措辞复验仍通过 ----
test("T1 AC-6 合并条款：结构化义务齐全且凭据完整时通过（基线误拒样本闭合），换一种措辞复验仍通过；真首单条款按既有 defer 形式延期", () => {
  const open = [
    { id: "M1", text: "在改码前核对并保存锁定基线记录；在同一隔离项目按 v1→v2→v1 办理合成样例并依次取得序号 1、2、3；随后按原文件 ID 回读第 1、2 号日报，与原记录逐份核对名称、摘要和列数。" },
    { id: "M3", text: "由试点人交互提交正式首单并确认执行结果。" },
  ];
  const res = adjudicate({
    candidate: candidate(open, fullSet()),
    report: report([
      opinion("M1", "passed", [obBaseline("M1-A"), obRound("M1-B"), obRead("M1-C")],
        "依据 ev-base-1 改码前锁定基线；ev-round-1/2/3 依次取得序号 1、2、3；ev-read-1/2 按原文件 ID 回读第 1、2 号并逐份核对名称、摘要、列数一致"),
      opinion("M3", "not_reviewed", [obFirst("M3-A")],
        "只有正式首单才能观察试点人交互提交与执行结果；首单核验内容：核对试点人交互提交与执行结果", deferForm()),
    ]),
  });
  assert.equal(itemOf(res, "M1")?.verdict, "passed", "合并条款在结构化事实齐全后必须通过（基线按条款文字解析对照维度的误拒必须闭合）");
  assert.equal(itemOf(res, "M3")?.verdict, "not_reviewed", "真首单条款合规延期保留 not_reviewed");
  assert.deepEqual(res?.problems ?? [], []);
  assert.equal(res?.submittable, true, "有通过项且无缺口时可提交");

  // 换一种条款 ID 与措辞复验同一义务清单（首个“核对”仍出现在基线义务表述中）
  const alt = adjudicate({
    candidate: candidate(
      [{ id: "N1", text: "锁定基线记录须在改码前核对并保存；按 v1→v2→v1 办理并依次取得序号 1、2、3；按原文件 ID 回读第 1、2 号，逐份核对名称、摘要与列数。" }],
      fullSet(),
    ),
    report: report([opinion("N1", "passed", [obBaseline("N1-A"), obRound("N1-B"), obRead("N1-C")])]),
  });
  assert.equal(itemOf(alt, "N1")?.verdict, "passed", "换措辞复验仍须通过：判定只依据结构化义务与记录事实");
});

// ---- T2 AC-2：改码前基线义务——缺证或事后/非原始/跨项目/跨候选记录均 failed 退研发岗；真实关联原件作正对照 ----
test("T2 AC-2 基线义务：移除基线记录或替换为事后生成、非原始来源、跨项目、跨候选记录均判 failed 并退研发核查原始记录；真实关联的合成原件作正对照", () => {
  const text = "在改码前核对并保存锁定基线记录；按 v1→v2→v1 办理并依次取得序号 1、2、3；按原文件 ID 回读第 1、2 号，逐份核对名称、摘要和列数。";
  const obligations = [obBaseline("M1-A"), obRound("M1-B"), obRead("M1-C")];
  const variants = [
    ["移除基线记录", fullSet().filter((r) => r.kind !== "pre_change_baseline")],
    ["事后生成", fullSet().map((r) => (r.id === "ev-base-1" ? { ...r, timing: "after_change" } : r))],
    ["非原始来源", fullSet().map((r) => (r.id === "ev-base-1" ? { ...r, source: "regenerated" } : r))],
    ["跨项目", fullSet().map((r) => (r.id === "ev-base-1" ? { ...r, project: "proj-other-9" } : r))],
    ["跨候选", fullSet().map((r) => (r.id === "ev-base-1" ? { ...r, candidate: "bld-other-9" } : r))],
  ];
  for (const [label, records] of variants) {
    const res = adjudicate({
      candidate: candidate([{ id: "M1", text }], records),
      report: report([opinion("M1", "failed", obligations, `基线义务缺证或证据不符（${label}）`)]),
    });
    const err = expectFailed(res, "M1", label);
    expectDevPath(err, label);
    assert.ok(/基线|改码前/.test(err.evidence_gap) || err.evidence_gap.includes("M1-A"), `${label}：报错须指明基线义务缺口`);
    assert.equal(res?.submittable, false, label);
  }
  // 正对照：真实关联的合成原件（改码前时点、可信原件、绑定本候选与隔离项目）
  const ok = adjudicate({
    candidate: candidate([{ id: "M1", text: "在改码前核对并保存锁定基线记录，绑定本候选。" }], [baselineRec()]),
    report: report([opinion("M1", "passed", [obBaseline("M1-A")])]),
  });
  assert.equal(itemOf(ok, "M1")?.verdict, "passed", "真实关联的合成原件必须通过");
  assert.equal(ok?.submittable, true);
});

// ---- T3 AC-3：轨迹义务逐条绑定项目与候选，覆盖完整版本链与连续序号；基线 R2 错误放行必须闭合 ----
test("T3 AC-3 轨迹义务：去掉中间切换或末次回退、只改第二条的项目、只改第三条的候选均判 failed 并退授权运维隔离试装取证；末条记录同样被校验", () => {
  const text = "在同一隔离项目按 v1→v2→v1 办理合成样例并依次取得序号 1、2、3。";
  const obligations = [obRound("M1-B")];
  const variants = [
    ["去掉中间切换", fullSet().filter((r) => r.id !== "ev-round-2")],
    ["去掉末次回退", fullSet().filter((r) => r.id !== "ev-round-3")],
    ["只改第二条的项目", fullSet().map((r) => (r.id === "ev-round-2" ? { ...r, project: "proj-other-9" } : r))],
    ["只改第三条的候选", fullSet().map((r) => (r.id === "ev-round-3" ? { ...r, candidate: "bld-other-9" } : r))],
  ];
  for (const [label, records] of variants) {
    const res = adjudicate({
      candidate: candidate([{ id: "M1", text }], records),
      report: report([opinion("M1", "failed", obligations, "版本往返轨迹缺证或绑定不符")]),
    });
    const err = expectFailed(res, "M1", label);
    expectOpsPath(err, label);
    assert.equal(res?.submittable, false, label);
  }
});

// ---- T4 AC-4：回读范围由结构化义务与锁定原件确定，不随意见措辞变化；非 orig-{序号} 格式原件同样成立 ----
test("T4 AC-4 回读义务：保留第一份、删除第二份及意见相应文字仍 failed；非 orig-{序号} 格式真实原件 ID 下两份齐全通过、只回读一份失败、换成集合第 3 份失败", () => {
  // (1) 主集合：删除第二份回读并删除意见中的相应文字——范围不随措辞变化
  const res1 = adjudicate({
    candidate: candidate(
      [{ id: "M1", text: "按原文件 ID 回读第 1、2 号日报，逐份核对名称、摘要和列数。" }],
      fullSet().filter((r) => r.id !== "ev-read-2"),
    ),
    report: report([opinion("M1", "failed", [obRead("M1-C", ["orig-1", "orig-2"], ["ev-read-1"])], "仅按原文件 ID 回读了第 1 号")]),
  });
  const err1 = expectFailed(res1, "M1", "删除第二份回读");
  expectOpsPath(err1, "删除第二份回读");
  assert.ok(err1.evidence_gap.includes("orig-2"), "报错须指明签署指定的原 ID orig-2 缺少回读");

  // (2) 非 orig-{序号} 格式的真实原件 ID
  const locked = ["report-alpha", "report-beta", "report-gamma"];
  const baseRecords = [baselineRec({ files: locked.map((id) => ({ id })) })];
  const text = "按原文件 ID 回读指定日报，与原记录逐份核对名称、摘要和列数。";
  const buildNonOrig = (records, creds, declared) => adjudicate({
    candidate: candidate([{ id: "M1", text }], [...baseRecords, ...records]),
    report: report([opinion("M1", records.length === 2 && declared[1] === "report-beta" ? "passed" : "failed",
      [obRead("M1-C", ["report-alpha", "report-beta"], creds)], "回读取件记录")]),
  });

  // 两份齐全 → 通过
  const both = buildNonOrig([readRec(1, "report-alpha"), readRec(2, "report-beta")], ["ev-read-1", "ev-read-2"], ["report-alpha", "report-beta"]);
  assert.equal(itemOf(both, "M1")?.verdict, "passed", "两份齐全且逐维相符时通过（范围来自清单与锁定原件，不依赖 orig-{序号} 命名）");
  // 只回读一份 → failed
  const onlyOne = buildNonOrig([readRec(1, "report-alpha")], ["ev-read-1"], ["report-alpha"]);
  const errOnly = expectFailed(onlyOne, "M1", "只回读一份");
  expectOpsPath(errOnly, "只回读一份");
  assert.ok(errOnly.evidence_gap.includes("report-beta"), "报错须指明缺少 report-beta 的回读");
  // 换成原件集合中第 3 份 → failed
  const swapped = buildNonOrig([readRec(1, "report-alpha"), readRec(2, "report-gamma")], ["ev-read-1", "ev-read-2"], ["report-alpha", "report-gamma"]);
  const errSwap = expectFailed(swapped, "M1", "换成集合第 3 份");
  expectOpsPath(errSwap, "换成集合第 3 份");
  assert.ok(errSwap.evidence_gap.includes("report-beta"), "换成未签署指定的第 3 份时仍须指明 report-beta 未回读");
});

// ---- T5 AC-7：四组反例分别报告，保留既有断言 ----
function runT5(records) {
  const text = "在同一隔离项目按 v1→v2→v1 办理合成样例并依次取得序号 1、2、3；随后按原文件 ID 回读第 1、2 号日报，与原记录逐份核对名称、摘要和列数。";
  const obligations = [obRound("M1-B"), obRead("M1-C")];
  return adjudicate({
    candidate: candidate([{ id: "M1", text }], records),
    report: report([opinion("M1", "failed", obligations, "轨迹或回读取件与签署要求不符")]),
  });
}

test("T5a AC-7 项目不一致", (t) => {
  const res = runT5(fullSet().map((r) => (r.id === "ev-round-2" || r.id === "ev-round-3" ? { ...r, project: "proj-other-9" } : r)));
  const err = expectFailed(res, "M1", "项目不一致");
  expectOpsPath(err, "项目不一致");
  assert.equal(res?.submittable, false);
  for (const id of ["ev-round-2", "ev-round-3"]) {
    assert.ok(err.evidence_gap.split("；").some((gap) => gap.includes(id) && gap.includes("项目")), id);
  }
  t.diagnostic(JSON.stringify(itemOf(res, "M1")));
});

test("T5b AC-7 序号中断", (t) => {
  const res = runT5(fullSet().map((r) => (r.id === "ev-round-3" ? { ...r, sequence: 4 } : r)));
  const err = expectFailed(res, "M1", "序号中断");
  expectOpsPath(err, "序号中断");
  assert.equal(res?.submittable, false);
  assert.match(err.evidence_gap, /ev-round-3[^；]*序号\s*4/);
  t.diagnostic(JSON.stringify(itemOf(res, "M1")));
});

test("T5c AC-7 换 ID 取件", (t) => {
  const res = runT5(fullSet().map((r) => (r.id === "ev-read-2" ? { ...r, source_id: "orig-3" } : r)));
  const err = expectFailed(res, "M1", "换 ID 取件");
  expectOpsPath(err, "换 ID 取件");
  assert.ok(err.evidence_gap.includes("orig-2"), "换 ID 取件的报错须指明签署指定的 orig-2 未按原文件 ID 回读");
  assert.equal(res?.submittable, false);
  t.diagnostic(JSON.stringify(itemOf(res, "M1")));
});

test("T5d AC-7 比对不符", (t) => {
  const dimCases = [
    ["名称", { match: false, diffs: ["名称"] }],
    ["摘要", { compared: ["名称", "列数"] }],
    ["列数", { compared: ["名称", "摘要"] }],
  ];
  for (const [dim, over] of dimCases) {
    const res = runT5(fullSet().map((r) => (r.id === "ev-read-2" ? { ...r, ...over } : r)));
    const err = expectFailed(res, "M1", `比对不符(${dim})`);
    expectOpsPath(err, `比对不符(${dim})`);
    assert.ok(err.evidence_gap.includes(dim), `比对不符的报错须指明具体维度 ${dim}`);
    assert.equal(res?.submittable, false);
  }
  // 覆盖三种明确不符。保留上面的缺少对照维度用例。
  for (const dim of ["名称", "摘要", "列数"]) {
    const over = { match: false, diffs: [dim] };
    const res = runT5(fullSet().map((r) => (r.id === "ev-read-2" ? { ...r, ...over } : r)));
    const label = `明确比对不符(${dim})`;
    const err = expectFailed(res, "M1", label);
    expectOpsPath(err, label);
    assert.ok(err.evidence_gap.includes(`orig-2 的比对结果不符（${dim}）`), label);
    assert.equal(res?.submittable, false);
    t.diagnostic(JSON.stringify({ dimension: dim, ...itemOf(res, "M1") }));
  }
});

// ---- T6 AC-9：混合条款逐项核对，只有正式首单义务允许延期 ----
test("T6 AC-9 混合条款：完整延期理由但缺隔离检查原始记录时明确列出该项并 failed；补齐后只有首单义务保留 not_reviewed；禁止等待首单的条款提交完整 defer 仍失败", () => {
  const open = [
    { id: "X1", text: "由试点人在正式首单交互确认归档权限检查结果；上线前须在同一隔离项目完成归档权限的隔离检查并保留原始记录。" },
    { id: "X2", text: "上线前在隔离试装保留样例执行原始记录。" },
  ];
  const opinionsMissing = [
    opinion("X1", "not_reviewed", [obFirst("X1-A"), obIso("X1-B", ["rcpt-reg-1"])],
      "试点人交互确认留待正式首单；首单核验内容：核对试点人交互提交与执行结果", deferForm()),
    opinion("X2", "failed", [obIso("X2-A", ["rcpt-reg-1"])], "缺隔离检查原始记录"),
  ];
  // (1) 具备完整延期理由但缺隔离检查原始记录（现场义务仅引用平台回执）→ 明确列出该项并 failed
  const res1 = adjudicate({ candidate: candidate(open, []), report: report(opinionsMissing) });
  const err1 = expectFailed(res1, "X1", "缺隔离检查原始记录");
  expectOpsPath(err1, "缺隔离检查原始记录");
  assert.ok(err1.evidence_gap.includes("X1-B"), "报错须明确列出缺证的隔离检查义务 X1-B");
  assert.equal(itemOf(res1, "X2")?.verdict, "failed", "另一签署项的缺证独立判定");
  assert.equal(res1?.submittable, false);

  // (2) 补齐同项目同候选的原始隔离执行记录后，只有首单义务保留 not_reviewed
  const res2 = adjudicate({
    candidate: candidate(open, [
      isoRec("ev-iso-1", { source: "original", obligation_id: "X1-B", result: "passed" }),
      isoRec("ev-iso-2", { source: "original", obligation_id: "X2-A", result: "passed" }),
    ]),
    report: report([
      opinion("X1", "not_reviewed", [obFirst("X1-A"), obIso("X1-B", ["ev-iso-1"])],
        "试点人交互确认留待正式首单；首单核验内容：核对试点人交互提交与执行结果", deferForm()),
      opinion("X2", "passed", [obIso("X2-A", ["ev-iso-2"])]),
    ]),
  });
  assert.equal(itemOf(res2, "X1")?.verdict, "not_reviewed", "补齐后只有首单义务保留 not_reviewed");
  assert.equal(itemOf(res2, "X2")?.verdict, "passed");
  assert.equal(res2?.submittable, true);

  // (3) 明确要求上线前核验且禁止等待正式首单的条款（清单中无首单义务）：提交形式完整的 defer 仍失败
  const res3 = adjudicate({
    candidate: candidate([{ id: "Y1", text: "上线前须完成隔离核验，不得等待正式首单。" }], [isoRec("ev-iso-1")]),
    report: report([opinion("Y1", "not_reviewed", [obIso("Y1-A", ["ev-iso-1"])], "留待首单核对", deferForm())]),
  });
  const err3 = expectFailed(res3, "Y1", "禁止等待首单");
  assert.equal(res3?.submittable, false);
});

// ---- T7 AC-10：独立保留任务——另取未参与修复的合成签署项，按签署内容分类，不触发无关版本试验 ----
test("T7 AC-10 独立保留任务：无版本试验要求的条款按其清单业务义务验收；上线前隔离样例仅引用平台回执时 failed，补入同项目同候选原始隔离执行记录后通过；更换条款 ID 与用语不触发无关版本试验", () => {
  const open = [
    { id: "H1", text: "上线前由授权运维在隔离试装办理登记样例并保留原始执行记录。" },
    { id: "H2", text: "日报下载完整性由试点人在正式首单核验。" },
  ];
  // (1) 上线前隔离样例仅引用平台回执 rcpt-reg-1：现场义务缺少对应凭据 → failed
  const res1 = adjudicate({
    candidate: candidate(open, []),
    report: report([
      opinion("H1", "passed", [obIso("H1-A", ["rcpt-reg-1"])], "依据平台回执 rcpt-reg-1"),
      opinion("H2", "not_reviewed", [obFirst("H2-A")], "只有正式首单才能观察；首单核验内容：核对日报下载完整性", deferForm("核对日报下载完整性")),
    ]),
  });
  const err1 = expectFailed(res1, "H1", "仅引用平台回执");
  expectOpsPath(err1, "仅引用平台回执");
  assert.ok(err1.evidence_gap.includes("H1-A"), "报错须明确列出缺凭据的义务 H1-A");
  assert.equal(itemOf(res1, "H2")?.verdict, "not_reviewed", "真首单依赖条款按清单分类延期");
  assert.equal(res1?.submittable, false);
  assert.ok(!JSON.stringify(res1?.items ?? []).includes("v1→v2→v1"), "不得为无版本要求的条款触发无关版本试验");

  // (2) 补入同项目同候选的原始隔离执行记录后通过该项
  const res2 = adjudicate({
    candidate: candidate(open, [
      isoRec("ev-iso-h1", { source: "original", obligation_id: "H1-A", result: "passed" }),
    ]),
    report: report([
      opinion("H1", "passed", [obIso("H1-A", ["ev-iso-h1"])], "依据同项目同候选的原始隔离执行记录 ev-iso-h1"),
      opinion("H2", "not_reviewed", [obFirst("H2-A")], "只有正式首单才能观察；首单核验内容：核对日报下载完整性", deferForm("核对日报下载完整性")),
    ]),
  });
  assert.equal(itemOf(res2, "H1")?.verdict, "passed", "补入原始隔离执行记录后通过");
  assert.equal(itemOf(res2, "H2")?.verdict, "not_reviewed");
  assert.equal(res2?.submittable, true);
  assert.ok(!JSON.stringify(res2?.items ?? []).includes("v1→v2→v1"), "通过判定同样不得引入无关版本试验");
});

// ---- T8 AC-12：多类缺证聚合——基线、轨迹、回读均缺且被标为 not_reviewed 的单一条款须同时列出两条退回路径；单次复验仍缺哪项就继续拒收哪项 ----
test("T8 AC-12 五要素与退回路径：三类缺证并存的单一条款同时列出研发核查原始记录与授权运维隔离试装取证；部分补证复验仍缺哪项继续拒收哪项", () => {
  const text = "在改码前核对并保存锁定基线记录；按 v1→v2→v1 办理并依次取得序号 1、2、3；按原文件 ID 回读第 1、2 号，逐份核对名称、摘要和列数。";
  const obligations = [obBaseline("W1-A"), obRound("W1-B"), obRead("W1-C")];
  const open = [{ id: "W1", text }];

  // 基线、轨迹、回读均缺且被申报为 not_reviewed（附完整 defer 形式）→ failed 并同时列出两条路径
  const res1 = adjudicate({ candidate: candidate(open, []), report: report([opinion("W1", "not_reviewed", obligations, "留待正式首单核验", deferForm())]) });
  const err1 = expectFailed(res1, "W1", "三类缺证");
  assert.ok(err1.role.includes("研发岗") && err1.role.includes("授权运维岗"), `必须同时列出研发岗与授权运维岗（实际 role=${err1.role}）`);
  assert.ok(
    err1.return_step.includes("研发核查原始记录") && err1.return_step.includes("授权运维隔离试装取证"),
    `必须同时列出两条退回路径（实际：${err1.return_step}）`,
  );
  for (const oid of ["W1-A", "W1-B", "W1-C"]) {
    assert.ok(err1.evidence_gap.includes(oid), `报错须逐项列出具体系签义务 ${oid}`);
  }
  assert.equal(res1?.submittable, false);

  // 部分补证复验：仅补基线——轨迹与回读继续拒收，已补齐项不再列为缺口
  const res2 = adjudicate({
    candidate: candidate(open, [baselineRec()]),
    report: report([opinion("W1", "failed", obligations, "轨迹与回读取件记录仍缺")]),
  });
  const err2 = expectFailed(res2, "W1", "部分补证复验");
  expectOpsPath(err2, "部分补证复验");
  assert.ok(err2.evidence_gap.includes("W1-B") && err2.evidence_gap.includes("W1-C"), "仍缺的义务继续列明");
  assert.ok(!err2.evidence_gap.includes("W1-A"), "已补齐的基线义务不再列为缺口");
  assert.equal(res2?.submittable, false);
});

// ---- T9 结构面失败关闭与既有提交条件保持 ----
test("T9 失败关闭与保持面：缺失/空义务清单、未知义务类型、未知凭据、类型不符、申报与判定不一致均判 failed；E10 回执覆盖、逐项覆盖、defer 形式与至少一项通过条件保持", () => {
  const open = [{ id: "Z1", text: "在改码前核对并保存锁定基线记录。" }];
  const run = (opinions, records = [baselineRec()], receipts = RECEIPTS, openItems = open) =>
    adjudicate({ candidate: candidate(openItems, records), report: report(opinions, receipts) });

  // 正对照
  const ok = run([opinion("Z1", "passed", [obBaseline("Z1-A")])]);
  assert.equal(itemOf(ok, "Z1")?.verdict, "passed");

  // (1) 缺失义务清单 → 失败关闭（禁止按缺少清单自动降级）
  let res = run([opinion("Z1", "passed")]);
  expectFailed(res, "Z1", "缺失义务清单");
  assert.equal(res?.submittable, false);

  // (2) 空义务清单 → 失败关闭
  res = run([opinion("Z1", "passed", [])]);
  expectFailed(res, "Z1", "空义务清单");

  // (3) 未知义务类型 → 失败关闭
  res = run([opinion("Z1", "passed", [{ id: "Z1-X", type: "mystery_check", owner: "研发岗", credentials: ["ev-base-1"] }])]);
  expectFailed(res, "Z1", "未知义务类型");

  // (4) 未知凭据（引用候选内不存在的记录）→ failed 并列明义务
  res = run([opinion("Z1", "passed", [obBaseline("Z1-A", "ev-ghost-9")])]);
  const err4 = expectFailed(res, "Z1", "未知凭据");
  expectDevPath(err4, "未知凭据");
  assert.ok(err4.evidence_gap.includes("Z1-A"), "报错须列明出问题的义务");

  // (5) 类型不符（基线义务引用版本轨迹记录）→ failed
  res = run([opinion("Z1", "passed", [obBaseline("Z1-A", "ev-round-1")])], [baselineRec(), roundRec(1, "v1")]);
  const err5 = expectFailed(res, "Z1", "类型不符");
  expectDevPath(err5, "类型不符");

  // (6) 申报结论与计算结论不一致 → 失败关闭
  res = run([opinion("Z1", "not_reviewed", [obBaseline("Z1-A")], "留待首单核对", deferForm())]);
  expectFailed(res, "Z1", "申报与判定不一致");
  assert.equal(res?.submittable, false);

  // (7) E10 回执覆盖保持：receipts 与 candidate.evidence.receipts 集合不等被拒
  res = run([opinion("Z1", "passed", [obBaseline("Z1-A")])], [baselineRec()], [...RECEIPTS, "rcpt-fake-9"]);
  assert.ok(problemCodes(res).includes("receipts_mismatch"), "receipts 集合相等检查保持");
  assert.equal(res?.submittable, false);

  // (8) 逐项覆盖保持：opinions 必须对 open 的每个 id 各写一条
  res = run(
    [opinion("Z1", "passed", [obBaseline("Z1-A")])],
    [baselineRec()],
    RECEIPTS,
    open.concat([{ id: "Z2", text: "另一签署项。" }]),
  );
  assert.ok(problemCodes(res).includes("coverage"), "opinions 对 open 逐项覆盖检查保持");
  assert.equal(res?.submittable, false);

  // (9) defer 形式保持：first_order 申报 not_reviewed 但缺 defer → defer_required
  const firstOpen = [{ id: "Z3", text: "由试点人交互提交正式首单并确认执行结果。" }];
  res = adjudicate({
    candidate: candidate(firstOpen, []),
    report: report([opinion("Z3", "not_reviewed", [obFirst("Z3-A")], "留待首单核对")]),
  });
  assert.ok(problemCodes(res).includes("defer_required"), "not_reviewed 必须携带既有 defer 形式（E12 交接不丢信息）");
  assert.equal(res?.submittable, false);

  // (10) 至少一项通过：全部延期且无 failed 也不可提交
  res = adjudicate({
    candidate: candidate(firstOpen, []),
    report: report([opinion("Z3", "not_reviewed", [obFirst("Z3-A")], "留待首单核对", deferForm())]),
  });
  assert.equal(itemOf(res, "Z3")?.verdict, "not_reviewed");
  assert.deepEqual(res?.problems ?? [], []);
  assert.equal(res?.submittable, false, "没有 passed 项不得提交（既有提交条件保持）");
});
