// 项目回归：试装验收判定契约（Task 9ff13f78-a08e-5daa-b594-cf1b66be25bc / trial-evidence-contract）。
// 覆盖：分类不硬编码、not_reviewed 携带 defer、缺证判 failed 并按责任岗退回、复验闭环、
// 证据完整通过、四组反例、混合事项分别核对、结构面拒收、同规模合成数据纯函数与性能对照。
// 仅使用 node 内置模块与仓库相对路径（自测试文件目录解析），无网络、无环境变量依赖。
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";
import {
  SIGNED_BRIEF,
  SIGNED_BRIEF_B,
  baseCandidate,
  baseReport,
  fullPassReport,
  fullRecords,
  s1Passed,
  s2Passed,
  s3Deferred,
  structuredScenario,
} from "./fixtures.mjs";
import { classifyOpenItem, evaluateTrialAcceptance } from "../validate.mjs";
import { evaluateTrialAcceptance as evaluateStructured, handlers } from "../../../runtime/trial-acceptance.mjs";

const ROOT = new URL("../../../", import.meta.url); // plugins/domain-onboarding
const readJson = (rel) => JSON.parse(readFileSync(new URL(rel, ROOT), "utf8"));

function fiveElements(err) {
  for (const key of ["item", "clause", "evidence_gap", "role", "return_step", "recheck"]) {
    assert.ok(typeof err?.[key] === "string" && err[key].length > 0, `failed 报错缺少五要素 ${key}`);
  }
}

const item = (res, id) => (res.items ?? []).find((i) => i.id === id);

test("trial-rules: 签署条款文本分类，不依据事项编号", () => {
  const first = { text: "由试点人交互提交正式首单并确认执行结果。" };
  assert.equal(classifyOpenItem({ id: "X1", ...first }), "first_order");
  assert.equal(classifyOpenItem({ id: "P9", ...first }), classifyOpenItem({ id: "Q7", ...first }));
  assert.equal(classifyOpenItem({ id: "X2", text: "在改码前核对并保存锁定基线记录。" }), "trial_verifiable");
  assert.equal(classifyOpenItem({ id: "P3", text: "上线前保留的样例执行记录完整可核对。" }), "trial_verifiable");
  for (const entry of SIGNED_BRIEF) {
    assert.equal(classifyOpenItem(entry), entry.id === "S3" ? "first_order" : "trial_verifiable");
  }
});

test("trial-rules: 证据完整且关联候选时通过，真首单事项带 defer 保留 not_reviewed", () => {
  const res = evaluateTrialAcceptance({ candidate: baseCandidate(fullRecords()), report: fullPassReport() });
  assert.equal(item(res, "S1").verdict, "passed");
  assert.equal(item(res, "S2").verdict, "passed");
  assert.equal(item(res, "S3").verdict, "not_reviewed");
  assert.equal(item(res, "S3").classification, "first_order");
  assert.equal(res.submittable, true);
  assert.deepEqual(res.problems, []);
});

test("trial-rules: 缺证判 failed，五要素按责任岗退回（基线退研发、版本与取件退授权运维）", () => {
  // 缺改码前基线记录
  const r1 = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().filter((r) => r.kind !== "pre_change_baseline")),
    report: baseReport([
      { id: "S1", verdict: "failed", evidence: "候选内无改码前基线记录" },
      s2Passed(),
      s3Deferred(),
    ]),
  });
  assert.equal(item(r1, "S1").verdict, "failed");
  const e1 = item(r1, "S1").error;
  fiveElements(e1);
  assert.equal(e1.clause, SIGNED_BRIEF[0].text);
  assert.ok(e1.role.includes("研发岗") && e1.return_step.includes("研发核查原始记录"));
  assert.ok(/基线|改码前/.test(e1.evidence_gap));

  // 缺版本往返与回读记录
  const r2 = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().filter((r) => r.kind !== "version_roundtrip" && r.kind !== "readback")),
    report: baseReport([s1Passed(), { id: "S2", verdict: "failed", evidence: "同一隔离项目内无版本切换与回退轨迹记录" }, s3Deferred()]),
  });
  const e2 = item(r2, "S2").error;
  fiveElements(e2);
  assert.ok(e2.role.includes("授权运维岗") && e2.return_step.includes("授权运维隔离试装取证"));
  assert.equal(r1.submittable, false);
  assert.equal(r2.submittable, false);
});

test("trial-rules: 复验闭环——补齐后通过、仍缺证再次 failed", () => {
  const first = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().filter((r) => r.kind !== "pre_change_baseline")),
    report: baseReport([{ id: "S1", verdict: "failed", evidence: "缺改码前基线记录" }, s2Passed(), s3Deferred()]),
  });
  assert.equal(item(first, "S1").verdict, "failed");
  const retest = evaluateTrialAcceptance({ candidate: baseCandidate(fullRecords()), report: fullPassReport() });
  assert.equal(item(retest, "S1").verdict, "passed");
  assert.equal(retest.submittable, true);
  const stillMissing = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().filter((r) => r.kind !== "readback")),
    report: baseReport([s1Passed(), { id: "S2", verdict: "failed", evidence: "回读比对记录仍未补齐" }, s3Deferred()]),
  });
  assert.equal(item(stillMissing, "S2").verdict, "failed");
  assert.equal(stillMissing.submittable, false);
});

test("trial-rules: 证据一致性四组反例均不得通过", () => {
  const variants = [
    ["项目不一致", fullRecords().map((r) => (r.kind === "readback" ? { ...r, project: "proj-other-9" } : r))],
    ["序号中断", fullRecords().map((r) => (r.id === "ev-round-3" ? { ...r, sequence: 4 } : r))],
    ["换 ID 取件", fullRecords().map((r) => (r.id === "ev-read-1" ? { ...r, source_id: "orig-9" } : r))],
    ["比对不符", fullRecords().map((r) => (r.id === "ev-read-2" ? { ...r, match: false, diffs: ["列数"] } : r))],
  ];
  for (const [label, records] of variants) {
    const res = evaluateTrialAcceptance({ candidate: baseCandidate(records), report: fullPassReport() });
    assert.equal(item(res, "S2").verdict, "failed", label);
    fiveElements(item(res, "S2").error);
    assert.equal(res.submittable, false, label);
  }
});

test("trial-rules: 替代证明不被接受；延期不得掩盖其他缺证", () => {
  const res = evaluateTrialAcceptance({
    candidate: baseCandidate([
      ...fullRecords().filter((r) => r.kind !== "readback"),
      { id: "ev-note-1", kind: "manual_statement", project: "proj-iso-1" },
    ]),
    report: baseReport([
      s1Passed(),
      { id: "S2", verdict: "passed", evidence: "依据 ev-round-1、ev-round-2、ev-round-3，以 ev-note-1 的说明替代回读比对" },
      s3Deferred(),
    ]),
  });
  assert.equal(item(res, "S2").verdict, "failed");
  assert.ok(/回读/.test(item(res, "S2").error.evidence_gap));

  // 真首单 defer 与基线缺证并存：各自判定
  const mixed = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords().filter((r) => r.kind !== "pre_change_baseline")),
    report: baseReport([{ id: "S1", verdict: "failed", evidence: "缺改码前基线记录" }, s2Passed(), s3Deferred()]),
  });
  assert.equal(item(mixed, "S1").verdict, "failed");
  assert.equal(item(mixed, "S3").verdict, "not_reviewed");
  assert.equal(mixed.submittable, false);
});

test("trial-rules: not_reviewed 契约——trial_verifiable 条款延期判 failed，缺 defer 被拒收", () => {
  // 独立保留任务：P1 合法延期、P2 通过、P3 上线前缺证延期 → failed
  const candidate2 = baseCandidate(
    [{ id: "ev-samp-1", kind: "synthetic_case", project: "proj-iso-2" }],
    "proj-iso-2",
    SIGNED_BRIEF_B,
  );
  const res = evaluateTrialAcceptance({
    candidate: candidate2,
    report: {
      receipts: ["rcpt-reg-1"],
      opinions: [
        { id: "P1", verdict: "not_reviewed", evidence: "只有正式首单才能观察试点人交互提交；首单核验内容：核对试点人交互提交与执行结果", defer: { reason: "条款约定由试点人交互确认", first_order_check: "核对试点人交互提交与执行结果" } },
        { id: "P2", verdict: "passed", evidence: "依据 ev-samp-1 合成样例执行记录" },
        { id: "P3", verdict: "not_reviewed", evidence: "试装阶段未保留样例执行记录" },
      ],
    },
  });
  assert.equal(item(res, "P1").verdict, "not_reviewed");
  assert.equal(item(res, "P2").verdict, "passed");
  assert.equal(item(res, "P3").verdict, "failed");
  assert.ok(item(res, "P3").error.role.includes("授权运维岗"));
  assert.ok(!/版本(切换|往返|试验)/.test(JSON.stringify(res.items)));
  assert.equal(res.submittable, false);

  // first_order 条款缺 defer 或 evidence 未注明首单核验内容 → defer_required
  for (const bad of [
    { id: "S3", verdict: "not_reviewed", evidence: "试点人交互提交留待首单" },
    { id: "S3", verdict: "not_reviewed", evidence: "留待首单核对", defer: { reason: "条款约定由试点人交互确认", first_order_check: "核对试点人交互提交与执行结果" } },
  ]) {
    const r = evaluateTrialAcceptance({ candidate: baseCandidate(fullRecords()), report: baseReport([s1Passed(), s2Passed(), bad]) });
    assert.ok((r.problems ?? []).some((p) => p.code === "defer_required"));
    assert.equal(r.submittable, false);
  }
});

test("trial-rules: 结构面拒收——伪造回执、逐项缺漏、未关联候选的证据", () => {
  const res = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords()),
    report: { receipts: ["rcpt-reg-1", "rcpt-t3-1", "rcpt-restart-1", "rcpt-fake-9"], opinions: [s1Passed(), s3Deferred()] },
  });
  const codes = res.problems.map((p) => p.code);
  assert.ok(codes.includes("receipts_mismatch"));
  assert.ok(codes.includes("coverage"));
  assert.equal(res.submittable, false);

  const unbound = evaluateTrialAcceptance({
    candidate: baseCandidate(fullRecords()),
    report: baseReport([{ id: "S1", verdict: "passed", evidence: "依据 ev-base-99 改码前基线记录" }, s2Passed(), s3Deferred()]),
  });
  assert.ok(unbound.problems.some((p) => p.code === "unbound_evidence"));
  assert.equal(unbound.submittable, false);
});

test("trial-rules: 交付类型 v5 机器门禁与登记表一致（结构面）", () => {
  const dt = readJson("catalog/delivery_type/trial_acceptance-v5.json");
  const items = dt.data.content_schema.properties.opinions.items;
  assert.equal(items.additionalProperties, false);
  assert.deepEqual(items.properties.defer.required, ["reason", "first_order_check"]);
  const cond = (items.allOf ?? []).find((c) => c.if?.properties?.verdict?.const === "not_reviewed");
  assert.ok(cond?.then.required.includes("defer"));

  const registry = readJson("../../schemas/service-acceptance-rules.json"); // 仓库根 schemas/
  const row = registry.rules.find((r) => r.id === "E10");
  assert.ok(row.fix.includes("defer") && row.fix.includes("first_order_check"));
  assert.ok(row.fix.includes("补证责任岗") && row.fix.includes("复验要求"));
  assert.ok(!row.fix.includes("当前阶段无法观察的事项写 not_reviewed"));
});

test("trial-rules: 同规模合成数据纯函数检查与修复前后性能对照", () => {
  const N = 1000;
  const open = [];
  const records = [];
  const opinions = [];
  for (let i = 1; i <= N; i++) {
    open.push({ id: `K${i}`, text: "在改码前核对并保存锁定基线记录。" });
    records.push({ id: `ev-k-${i}`, kind: "pre_change_baseline", project: "proj-perf", candidate: "bld-perf", timing: "before_change", source: "original" });
    opinions.push({ id: `K${i}`, verdict: "passed", evidence: `依据 ev-k-${i} 改码前基线记录` });
  }
  const candidate = { build_id: "bld-perf", evidence: { receipts: [{ id: "rcpt-perf-1" }], open }, trial: { project: "proj-perf", records } };
  const report = { receipts: ["rcpt-perf-1"], opinions };

  // 修复前基线：只核对 receipts 集合与逐项覆盖，不要求 defer、不核对证据一致性。
  function legacyCheck() {
    const ids = candidate.evidence.receipts.map((r) => r.id);
    const okReceipts = report.receipts.length === ids.length && report.receipts.every((id) => ids.includes(id));
    const ids2 = new Set(candidate.evidence.open.map((i) => i.id));
    const okCoverage = report.opinions.length === candidate.evidence.open.length &&
      report.opinions.every((o) => ids2.has(o.id));
    return okReceipts && okCoverage;
  }

  let calls = 0;
  const origFetch = globalThis.fetch;
  globalThis.fetch = async () => {
    calls += 1;
    throw new Error("检查期间不得发生外部调用");
  };
  let beforeMs, afterMs, res;
  try {
    const t0 = Date.now();
    for (let i = 0; i < 20; i++) legacyCheck();
    beforeMs = (Date.now() - t0) / 20;
    const t1 = Date.now();
    for (let i = 0; i < 20; i++) res = evaluateTrialAcceptance({ candidate, report });
    afterMs = (Date.now() - t1) / 20;
  } finally {
    globalThis.fetch = origFetch;
  }
  assert.equal(calls, 0, "检查必须为纯函数，不得新增任何取证或生产调用");
  assert.equal(res.submittable, true);
  assert.ok(afterMs < 1000, `${N} 条合成数据单次检查 ${afterMs}ms 超界（既有门槛为 5000ms，此处取更严的工程界）`);
});

test("structured trial: combined obligations pass and each deferred check reaches handover", () => {
  const input = structuredScenario();
  const run = handlers["domain-onboarding.trial-acceptance"];
  const result = run(input);
  assert.equal(result.submittable, true);
  assert.deepEqual(result.items.map(({ verdict }) => verdict), ["passed", "not_reviewed"]);
  assert.match(result.items[1].defer.first_order_check, /核对提交.*核对结果/);
  assert.match(result.items[1].evidence, /核对提交.*核对结果/);
  assert.equal(input.report.opinions[1].evidence, "复核了首单依赖。");

  for (const field of ["build_id", "archive_sha256", "sample_sha256"]) {
    const wrong = run({ ...input, report: { ...input.report, [field]: "other" } });
    assert.equal(wrong.submittable, false);
    assert.ok(wrong.problems.some(({ code, message }) => code === "candidate_mismatch" && message.includes(field)));
  }
});

for (const [description, mutate, gap] of [
  ["post-change baseline", ({ candidate }) => { candidate.trial.records[0].timing = "after_change"; }, /baseline.*时点/],
  ["middle record in another project", ({ candidate }) => { candidate.trial.records[2].project = "other"; }, /trace.*项目/],
  ["last record for another candidate", ({ candidate }) => { candidate.trial.records[3].candidate = "other"; }, /trace.*候选/],
  ["broken sequence", ({ candidate }) => { candidate.trial.records[3].sequence = 4; }, /trace.*序号/],
  ["replacement file from same original set", ({ candidate }) => { candidate.trial.records[5].source_id = "orig-3"; }, /files.*orig-2/],
  ["omitted comparison dimension", ({ candidate }) => { candidate.trial.records[5].compared.pop(); }, /files.*列数/],
  ["duplicate candidate record ID", ({ candidate }) => { candidate.trial.records.push(candidate.trial.records[5]); }, /files.*凭据/],
  ["duplicate readback for the same original", ({ candidate }) => { candidate.trial.records[5].source_id = "orig-1"; }, /files.*重复回读/],
]) {
  test(`structured trial rejects ${description}`, () => {
    const input = structuredScenario();
    mutate(input);
    const result = evaluateStructured(input);
    const failed = item(result, "combined");
    assert.equal(result.submittable, false);
    assert.equal(failed.verdict, "failed");
    fiveElements(failed.error);
    assert.match(failed.error.evidence_gap, gap);
  });
}

test("structured trial: an echoed receipt cannot support isolation or be hidden by defer", () => {
  const input = structuredScenario();
  const { candidate, report } = input;
  candidate.evidence.open[1].text += "上线前完成隔离权限核验。";
  report.opinions[1].obligations.push({
    id: "isolation", type: "pre_launch_isolation", owner: "授权运维岗", credentials: [report.receipts[0]],
  });
  const failed = item(evaluateStructured(input), "handover");
  assert.equal(failed.verdict, "failed");
  assert.match(failed.error.evidence_gap, /isolation/);
  assert.match(failed.error.return_step, /隔离试装取证/);

  candidate.trial.records.push({
    id: "isolated-check", kind: "pre_launch_isolation", project: candidate.trial.project, candidate: candidate.build_id,
    source: "original", obligation_id: "isolation", result: "passed",
  });
  report.opinions[1].obligations.at(-1).credentials = ["isolated-check"];
  assert.equal(evaluateStructured(input).submittable, true);
});

for (const [label, override, message] of [
  ["failed result", { result: "failed" }, /执行结果为失败/],
  ["missing result", { result: undefined }, /缺少明确的通过结果/],
  ["missing source", { source: undefined }, /原始来源/],
  ["secondary source", { source: "summary" }, /原始来源/],
  ["wrong check", { obligation_id: "another-check" }, /业务核验项/],
  ["missing check", { obligation_id: undefined }, /业务核验项/],
]) {
  test(`structured trial rejects isolation evidence with ${label}`, () => {
    const input = structuredScenario();
    const { candidate, report } = input;
    const isolated = {
      id: "isolation", type: "pre_launch_isolation", owner: "授权运维岗", credentials: ["isolated-check"],
    };
    const otherwisePassed = {
      id: "separate", verdict: "passed", evidence: "复核隔离样例。",
      obligations: [isolated],
    };
    candidate.evidence.open.push({ id: "separate", text: "上线前对隔离样例执行权限检查。" });
    report.opinions.push(otherwisePassed);
    candidate.trial.records.push({
      id: "isolated-check", kind: "pre_launch_isolation", project: candidate.trial.project,
      candidate: candidate.build_id, source: "original", obligation_id: isolated.id, result: "passed",
      ...override,
    });
    const run = handlers["domain-onboarding.trial-acceptance"];
    const result = run(input);
    assert.equal(result.submittable, false);
    assert.equal(item(result, "handover").verdict, "not_reviewed");
    assert.equal(item(result, "separate").verdict, "failed");
    const [gap] = item(result, "separate").error.gaps;
    assert.equal(gap.obligation_id, "isolation");
    assert.match(gap.evidence_gap, message);
    assert.equal(gap.role, "授权运维岗");
    assert.equal(gap.return_step, "授权运维隔离试装取证");
    assert.match(gap.recheck, /重新独立验收/);

    candidate.evidence.open.pop();
    report.opinions.pop();
    candidate.evidence.open[1].text += "上线前对隔离样例执行权限检查。";
    report.opinions[1].obligations.push(isolated);
    const mixed = run(input);
    assert.equal(mixed.submittable, false);
    assert.equal(item(mixed, "handover").verdict, "failed");
    assert.equal(item(mixed, "handover").defer, undefined);
  });
}

test("structured trial accepts original isolation evidence without implying a version test", () => {
  const input = structuredScenario();
  const { candidate, report } = input;
  candidate.evidence.open[0].text = "上线前完成隔离样例检查。";
  candidate.trial.records = [{
    id: "isolated-check", kind: "pre_launch_isolation", project: candidate.trial.project,
    candidate: candidate.build_id, source: "original", obligation_id: "isolation", result: "passed",
  }];
  report.opinions[0].obligations = [{
    id: "isolation", type: "pre_launch_isolation", owner: "授权运维岗", credentials: ["isolated-check"],
  }];
  const result = handlers["domain-onboarding.trial-acceptance"](input);
  assert.equal(result.submittable, true);
  assert.deepEqual(result.items.map(({ verdict }) => verdict), ["passed", "not_reviewed"]);
});

for (const dimension of ["名称", "摘要", "列数"]) {
  test(`structured trial reports an explicit mismatch in ${dimension}`, () => {
    const input = structuredScenario();
    const record = input.candidate.trial.records.find(({ id }) => id === "ev-read-2");
    record.match = false;
    record.diffs = [dimension];
    const result = evaluateStructured(input);
    assert.equal(result.submittable, false);
    const failed = item(result, "combined");
    assert.equal(failed.verdict, "failed");
    assert.deepEqual(failed.error.gaps.map(({ obligation_id }) => obligation_id), ["files"]);
    assert.ok(failed.error.gaps[0].evidence_gap.includes(`orig-2 的比对结果不符（${dimension}）`));
  });
}

test("structured trial rejects malformed or contradictory readback differences", () => {
  const run = handlers["domain-onboarding.trial-acceptance"];
  for (const [diffs, problem] of [
    ["columns", /diffs.*格式/],
    [null, /diffs.*格式/],
    [{ columns: true }, /diffs.*格式/],
    [[1], /diffs.*格式/],
    [[" "], /diffs.*格式/],
    [["columns"], /比对结果不符.*columns/],
  ]) {
    const input = structuredScenario();
    const record = input.candidate.trial.records.find(({ id }) => id === "ev-read-2");
    record.diffs = diffs;
    const result = run(input);
    const failed = item(result, "combined");
    assert.deepEqual(
      { verdict: failed.verdict, submittable: result.submittable },
      { verdict: "failed", submittable: false },
      `match=true, diffs=${JSON.stringify(diffs)}`,
    );
    fiveElements(failed.error);
    const [gap] = failed.error.gaps;
    assert.equal(gap.obligation_id, "files");
    assert.match(gap.evidence_gap, /orig-2/);
    assert.match(gap.evidence_gap, problem);
    assert.equal(gap.role, "授权运维岗");
    assert.equal(gap.return_step, "授权运维隔离试装取证");
    assert.match(gap.recheck, /重新独立验收/);
  }
});

test("structured trial accepts a matching readback with empty differences", () => {
  const input = structuredScenario();
  const record = input.candidate.trial.records.find(({ id }) => id === "ev-read-2");
  record.diffs = [];
  const result = evaluateStructured(input);
  assert.equal(item(result, "combined").verdict, "passed");
  assert.equal(result.submittable, true);
});

test("structured trial: reused evidence blocks both claims and partial repair reports remaining gaps", () => {
  const input = structuredScenario();
  const { candidate, report } = input;
  const baseline = report.opinions[0].obligations[0];
  candidate.evidence.open.push({ id: "another", text: "另一项基线核查" });
  report.opinions.push({
    id: "another", verdict: "passed", evidence: "基线检查", obligations: [{ ...baseline, id: "another-baseline" }],
  });
  const reused = evaluateStructured(input);
  for (const id of ["combined", "another"]) {
    assert.match(item(reused, id).error.evidence_gap, /重复引用/);
  }

  candidate.evidence.open.pop();
  report.opinions.pop();
  candidate.trial.records = [];
  let result = evaluateStructured(input);
  assert.match(item(result, "combined").error.return_step, /研发核查原始记录.*授权运维隔离试装取证/);
  const { gaps } = item(result, "combined").error;
  assert.deepEqual([...new Set(gaps.map(({ obligation_id }) => obligation_id))], ["baseline", "trace", "files"]);
  for (const gap of gaps) {
    const isBaseline = gap.obligation_id === "baseline";
    assert.match(gap.evidence_gap, new RegExp(`^${gap.obligation_id}：`));
    assert.equal(gap.role, isBaseline ? "研发岗" : "授权运维岗");
    assert.equal(gap.return_step, isBaseline ? "研发核查原始记录" : "授权运维隔离试装取证");
    assert.match(gap.recheck, /重新独立验收/);
  }

  candidate.trial.records.push(fullRecords()[0]);
  result = evaluateStructured(input);
  assert.doesNotMatch(item(result, "combined").error.evidence_gap, /baseline/);
  assert.match(item(result, "combined").error.evidence_gap, /trace.*files/);
  const remaining = gaps.filter(({ obligation_id, evidence_gap }) =>
    obligation_id !== "baseline" && !evidence_gap.includes("缺少唯一可信的锁定记录"));
  assert.deepEqual(item(result, "combined").error.gaps, remaining);
  assert.equal(result.submittable, false);
});
