import assert from "node:assert/strict";
import test from "node:test";
import {
  RECEIPTS,
  baselineRec,
  roundRec,
  readRec,
  isoRec,
  fullSet,
  obBaseline,
  obRound,
  obRead,
  obIso,
  obFirst,
  signedItem,
  candidate,
  report,
  opinion,
  deferForm,
  adjudicate,
  itemOf,
  problemCodes,
  expectFailed,
  expectDevPath,
  expectOpsPath,
  evaluateOriginalFixture,
  evaluateWithSignedLock,
  runT5,
  evaluateSigned,
  expectSignedGaps,
  devGap,
  opsGap,
  signedRoundtripItem,
  evidenceMatrixInput,
  matrixRecord,
  assertMatrixControl,
  assertMatrixRejection,
  matrixRecordCases,
  bindingCells,
  matrixCases,
} from "./support/trial-acceptance.mjs";

// ---- T1 AC-6：三项义务写在同一合成条款，完整凭据通过；换措辞复验仍通过 ----
test("T1 AC-6 合并条款：结构化义务齐全且凭据完整时通过（基线误拒样本闭合），换一种措辞复验仍通过；真首单条款按既有 defer 形式延期", () => {
  const open = [
    { id: "M1", text: "在改码前核对并保存锁定基线记录；在同一隔离项目按 v1→v2→v1 办理合成样例并依次取得序号 1、2、3；随后按原文件 ID 回读第 1、2 号日报，与原记录逐份核对名称、摘要和列数。" },
    { id: "M3", text: "由试点人交互提交正式首单并确认执行结果。" },
  ];
  const res = evaluateOriginalFixture({
    candidate: candidate([
      signedItem(open[0], obBaseline("M1-A"), obRound("M1-B"), obRead("M1-C")),
      signedItem(open[1], obFirst("M3-A")),
    ], fullSet()),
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
  const alt = evaluateOriginalFixture({
    candidate: candidate(
      [signedItem(
        { id: "N1", text: "锁定基线记录须在改码前核对并保存；按 v1→v2→v1 办理并依次取得序号 1、2、3；按原文件 ID 回读第 1、2 号，逐份核对名称、摘要与列数。" },
        obBaseline("N1-A"), obRound("N1-B"), obRead("N1-C"),
      )],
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
    const res = evaluateOriginalFixture({
      candidate: candidate([signedItem({ id: "M1", text }, ...obligations)], records),
      report: report([opinion("M1", "failed", obligations, `基线义务缺证或证据不符（${label}）`)]),
    });
    const err = expectFailed(res, "M1", label);
    expectDevPath(err, label);
    assert.ok(/基线|改码前/.test(err.evidence_gap) || err.evidence_gap.includes("M1-A"), `${label}：报错须指明基线义务缺口`);
    assert.equal(res?.submittable, false, label);
  }
  // 正对照：真实关联的合成原件（改码前时点、可信原件、绑定本候选与隔离项目）
  const ok = evaluateOriginalFixture({
    candidate: candidate([
      signedItem({ id: "M1", text: "在改码前核对并保存锁定基线记录，绑定本候选。" }, obBaseline("M1-A")),
    ], [baselineRec()]),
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
    const res = evaluateOriginalFixture({
      candidate: candidate([signedItem({ id: "M1", text }, ...obligations)], records),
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
  const res1 = evaluateWithSignedLock({
    candidate: candidate(
      [signedItem({ id: "M1", text: "按原文件 ID 回读第 1、2 号日报，逐份核对名称、摘要和列数。" }, obRead("M1-C"))],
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
  const buildNonOrig = (records, creds, declared) => evaluateWithSignedLock({
    candidate: candidate([signedItem({ id: "M1", text }, obRead("M1-C", ["report-alpha", "report-beta"]))],
      [...baseRecords, ...records]),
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

test("T5a AC-7 项目不一致", (t) => {
  const res = runT5(fullSet().map((r) => (r.id === "ev-round-2" || r.id === "ev-round-3" ? { ...r, project: "proj-other-9" } : r)));
  const err = expectFailed(res, "M1", "项目不一致");
  expectOpsPath(err, "项目不一致");
  assert.equal(res?.submittable, false);
  for (const id of ["ev-round-2", "ev-round-3"]) {
    assert.ok(err.evidence_gap.split("；").some((gap) => gap.includes(id) && gap.includes("项目")), id);
  }
  t.diagnostic(JSON.stringify(itemOf(res, "M1") ?? null));
});

test("T5b AC-7 序号中断", (t) => {
  const res = runT5(fullSet().map((r) => (r.id === "ev-round-3" ? { ...r, sequence: 4 } : r)));
  const err = expectFailed(res, "M1", "序号中断");
  expectOpsPath(err, "序号中断");
  assert.equal(res?.submittable, false);
  assert.match(err.evidence_gap, /ev-round-3[^；]*序号\s*4/);
  t.diagnostic(JSON.stringify(itemOf(res, "M1") ?? null));
});

test("T5c AC-7 换 ID 取件", (t) => {
  const res = runT5(fullSet().map((r) => (r.id === "ev-read-2" ? { ...r, source_id: "orig-3" } : r)));
  const err = expectFailed(res, "M1", "换 ID 取件");
  expectOpsPath(err, "换 ID 取件");
  assert.ok(err.evidence_gap.includes("orig-2"), "换 ID 取件的报错须指明签署指定的 orig-2 未按原文件 ID 回读");
  assert.equal(res?.submittable, false);
  t.diagnostic(JSON.stringify(itemOf(res, "M1") ?? null));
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
    signedItem(
      { id: "X1", text: "由试点人在正式首单交互确认归档权限检查结果；上线前须在同一隔离项目完成归档权限的隔离检查并保留原始记录。" },
      obFirst("X1-A"), obIso("X1-B"),
    ),
    signedItem({ id: "X2", text: "上线前在隔离试装保留样例执行原始记录。" }, obIso("X2-A")),
  ];
  const opinionsMissing = [
    opinion("X1", "not_reviewed", [obFirst("X1-A"), obIso("X1-B", ["rcpt-reg-1"])],
      "试点人交互确认留待正式首单；首单核验内容：核对试点人交互提交与执行结果", deferForm()),
    opinion("X2", "failed", [obIso("X2-A", ["rcpt-reg-1"])], "缺隔离检查原始记录"),
  ];
  // (1) 具备完整延期理由但缺隔离检查原始记录（现场义务仅引用平台回执）→ 明确列出该项并 failed
  const res1 = evaluateOriginalFixture({ candidate: candidate(open, []), report: report(opinionsMissing) });
  const err1 = expectFailed(res1, "X1", "缺隔离检查原始记录");
  expectOpsPath(err1, "缺隔离检查原始记录");
  assert.ok(err1.evidence_gap.includes("X1-B"), "报错须明确列出缺证的隔离检查义务 X1-B");
  assert.equal(itemOf(res1, "X2")?.verdict, "failed", "另一签署项的缺证独立判定");
  assert.equal(res1?.submittable, false);

  // (2) 补齐同项目同候选的原始隔离执行记录后，只有首单义务保留 not_reviewed
  const res2 = evaluateOriginalFixture({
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
  const res3 = evaluateOriginalFixture({
    candidate: candidate([
      signedItem({ id: "Y1", text: "上线前须完成隔离核验，不得等待正式首单。" }, obIso("Y1-A")),
    ], [isoRec("ev-iso-1")]),
    report: report([opinion("Y1", "not_reviewed", [obIso("Y1-A", ["ev-iso-1"])], "留待首单核对", deferForm())]),
  });
  const err3 = expectFailed(res3, "Y1", "禁止等待首单");
  assert.equal(res3?.submittable, false);
});

// ---- T7 AC-10：独立保留任务——另取未参与修复的合成签署项，按签署内容分类，不触发无关版本试验 ----
test("T7 AC-10 独立保留任务：无版本试验要求的条款按其清单业务义务验收；上线前隔离样例仅引用平台回执时 failed，补入同项目同候选原始隔离执行记录后通过；更换条款 ID 与用语不触发无关版本试验", () => {
  const open = [
    signedItem({ id: "H1", text: "上线前由授权运维在隔离试装办理登记样例并保留原始执行记录。" }, obIso("H1-A")),
    signedItem({ id: "H2", text: "日报下载完整性由试点人在正式首单核验。" }, obFirst("H2-A")),
  ];
  // (1) 上线前隔离样例仅引用平台回执 rcpt-reg-1：现场义务缺少对应凭据 → failed
  const res1 = evaluateOriginalFixture({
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
  const res2 = evaluateOriginalFixture({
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
  const open = [signedItem({ id: "W1", text }, ...obligations)];

  // 基线、轨迹、回读均缺且被申报为 not_reviewed（附完整 defer 形式）→ failed 并同时列出两条路径
  const res1 = evaluateOriginalFixture({ candidate: candidate(open, []), report: report([opinion("W1", "not_reviewed", obligations, "留待正式首单核验", deferForm())]) });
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
  const res2 = evaluateOriginalFixture({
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
  const open = [signedItem({ id: "Z1", text: "在改码前核对并保存锁定基线记录。" }, obBaseline("Z1-A"))];
  const run = (opinions, records = [baselineRec()], receipts = RECEIPTS, openItems = open) =>
    evaluateOriginalFixture({ candidate: candidate(openItems, records), report: report(opinions, receipts) });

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
    open.concat([signedItem({ id: "Z2", text: "另一签署项。" }, obIso("Z2-A"))]),
  );
  assert.ok(problemCodes(res).includes("coverage"), "opinions 对 open 逐项覆盖检查保持");
  assert.equal(res?.submittable, false);

  // (9) defer 形式保持：first_order 申报 not_reviewed 但缺 defer → defer_required
  const firstOpen = [
    signedItem({ id: "Z3", text: "由试点人交互提交正式首单并确认执行结果。" }, obFirst("Z3-A")),
  ];
  res = evaluateOriginalFixture({
    candidate: candidate(firstOpen, []),
    report: report([opinion("Z3", "not_reviewed", [obFirst("Z3-A")], "留待首单核对")]),
  });
  assert.ok(problemCodes(res).includes("defer_required"), "not_reviewed 必须携带既有 defer 形式（E12 交接不丢信息）");
  assert.equal(res?.submittable, false);

  // (10) 至少一项通过：全部延期且无 failed 也不可提交
  res = evaluateOriginalFixture({
    candidate: candidate(firstOpen, []),
    report: report([opinion("Z3", "not_reviewed", [obFirst("Z3-A")], "留待首单核对", deferForm())]),
  });
  assert.equal(itemOf(res, "Z3")?.verdict, "not_reviewed");
  assert.deepEqual(res?.problems ?? [], []);
  assert.equal(res?.submittable, false, "没有 passed 项不得提交（既有提交条件保持）");
});

test("T10 AC-2/8/12 草稿将上线前义务改类为首单，按原签署义务逐项退回", (t) => {
  const item = signedRoundtripItem();
  const result = evaluateSigned(item,
    opinion(item.id, "not_reviewed", [obFirst("B3-A")], "留待正式首单核验", deferForm()), []);
  t.diagnostic(JSON.stringify({ item: item.id, verdict: itemOf(result, item.id)?.verdict, submittable: result?.submittable }));
  expectSignedGaps(result, item, [
    devGap("B3-A", /基线|改码前|凭据/),
    opsGap("B3-B", /轨迹|凭据/),
    opsGap("B3-C", /回读|凭据/),
  ]);
});

test("T11 AC-3/4/5/12 部分补证后移除剩余义务，仍须报告未关闭缺口", (t) => {
  const item = signedRoundtripItem();
  const initial = evaluateSigned(item, opinion(item.id, "failed", [
    obBaseline("B3-A"), obRound("B3-B"), obRead("B3-C"),
  ]), []);
  expectSignedGaps(initial, item, [
    devGap("B3-A", /基线|改码前|凭据/),
    opsGap("B3-B", /轨迹|凭据/),
    opsGap("B3-C", /回读|凭据/),
  ]);

  const retry = evaluateSigned(item, opinion(item.id, "passed", [obBaseline("B3-A")]), [baselineRec()]);
  t.diagnostic(JSON.stringify({ item: item.id, verdict: itemOf(retry, item.id)?.verdict, submittable: retry?.submittable }));
  const gaps = expectSignedGaps(retry, item, [
    opsGap("B3-B", /轨迹|凭据/),
    opsGap("B3-C", /回读|凭据/),
  ]);
  assert.ok(!gaps.some((gap) => gap.obligation_id === "B3-A"), "已补齐的基线不再退回");
});

test("T12 AC-3/7/12 草稿缩短版本链和序号，末次回退仍须核验", () => {
  const item = signedItem({ id: "R4", text: "隔离验证版本往返及连续序号。" }, obRound("R4-A"));
  const draft = {
    ...obRound("R4-A", ["ev-round-1", "ev-round-2"]),
    chain: ["v1", "v2"],
    sequences: [1, 2],
  };
  const result = evaluateSigned(item, opinion(item.id, "passed", [draft]), [
    roundRec(1, "v1"), roundRec(2, "v2"), roundRec(3, "v1", { sequence: 4 }),
  ]);
  expectSignedGaps(result, item, [opsGap("R4-A", /序号\s*3|回退|版本链/)]);
});

test("T13 AC-4/7/12 草稿换签署原件 ID，仍须报告缺少指定原件回读", () => {
  const item = signedItem({ id: "A4", text: "回读归档清单指定的两份原件。" },
    obRead("A4-A", ["report-alpha", "report-beta"]));
  const result = evaluateSigned(item, opinion(item.id, "passed", [
    obRead("A4-A", ["report-alpha", "report-gamma"]),
  ]), [
    baselineRec({ files: ["report-alpha", "report-beta", "report-gamma"].map((id) => ({ id })) }),
    readRec(1, "report-alpha"), readRec(2, "report-gamma"),
  ], evaluateWithSignedLock);
  expectSignedGaps(result, item, [opsGap("A4-A", /report-beta/)]);
});

test("T14 AC-4/7/12 草稿删除比对维度，仍须报告原件及缺少的维度", () => {
  const item = signedItem({ id: "D4", text: "按原件 ID 回读并复核名称、摘要和列数。" }, obRead("D4-A"));
  const result = evaluateSigned(item, opinion(item.id, "passed", [
    { ...obRead("D4-A"), dimensions: ["名称", "摘要"] },
  ]), [
    baselineRec(), readRec(1, "orig-1"), readRec(2, "orig-2", { compared: ["名称", "摘要"] }),
  ], evaluateWithSignedLock);
  expectSignedGaps(result, item, [opsGap("D4-A", /orig-2[^；]*列数/)]);
});

test("T15 AC-8/9/12 混合条款草稿只报首单，遗漏的隔离义务仍须退回", () => {
  const first = obFirst("M8-A");
  const item = signedItem({
    id: "M8", text: "上线前验证隔离环境的归档权限；正式首单由试点人员确认提交流程。",
  }, first, obIso("M8-B"));
  const draft = opinion(item.id, "not_reviewed", [first], "首单确认提交流程", deferForm());
  const result = evaluateSigned(item, draft, []);
  expectSignedGaps(result, item, [opsGap("M8-B", /隔离|凭据/)]);
});

test("T16 AC-10/12 无版本要求的签署义务不得改报首单延期", () => {
  const item = signedItem({ id: "S17", text: "归档前核验隔离环境中只读目录的权限。" }, obIso("S17-A"));
  const result = evaluateSigned(item,
    opinion(item.id, "not_reviewed", [obFirst("S17-A")], "首单观察目录权限", deferForm()), []);
  expectSignedGaps(result, item, [opsGap("S17-A", /隔离|凭据/)]);
  assert.ok(!JSON.stringify(itemOf(result, item.id)).includes("版本"));
});

test("T17 AC-6/8 草稿仅给义务 ID 与凭据，冻结参数齐全后通过且只延期真首单", () => {
  const item = signedRoundtripItem();
  const first = {
    ...obFirst("P8-A"),
    reason: "只有主管在正式首单中能确认空更正",
    first_order_check: "核对正式空更正的确认记录",
  };
  const firstItem = signedItem({ id: "P8", text: "正式首单确认空更正。" }, first);
  const result = evaluateOriginalFixture({
    candidate: candidate([item, firstItem], fullSet()),
    report: report([
      opinion(item.id, "passed", [
        { id: "B3-A", credentials: ["ev-base-1"] },
        { id: "B3-B", credentials: ["ev-round-1", "ev-round-2", "ev-round-3"] },
        { id: "B3-C", credentials: ["ev-read-1", "ev-read-2"] },
      ]),
      opinion(firstItem.id, "not_reviewed", [{ id: first.id }], "首单按签署条款核验", {
        reason: first.reason,
        first_order_check: first.first_order_check,
      }),
    ]),
  });
  assert.equal(itemOf(result, item.id)?.verdict, "passed");
  const deferred = itemOf(result, firstItem.id);
  assert.equal(deferred?.verdict, "not_reviewed");
  assert.ok(deferred.defer?.reason.includes(first.reason));
  assert.ok(deferred.defer?.first_order_check.includes(first.first_order_check));
  assert.ok(deferred.evidence?.includes(first.first_order_check), "E12 交接须携带冻结首单核验内容");
  assert.equal(result.submittable, true);
});

test("T18 AC-2/12 缺少冻结义务清单，完整草稿也不能代替签署依据", () => {
  const item = { id: "U4", text: "改码前核对锁定基线。" };
  const result = evaluateSigned(item,
    opinion(item.id, "passed", [obBaseline("U4-A")]), [baselineRec()]);
  const error = expectFailed(result, item.id, "缺少冻结清单");
  assert.match(error.evidence_gap, /签署|冻结/);
  assert.equal(result.submittable, false);
});

test("R3-control 完整凭据通过，混合条款仅正式首单延期", () => {
  assertMatrixControl(adjudicate(evidenceMatrixInput()), false);
  assertMatrixControl(adjudicate(evidenceMatrixInput(true)), true);
});

for (const [obligation, recordId] of matrixRecordCases) {
  for (const [field, value, evidence] of bindingCells) {
    test(`R3-matrix ${obligation.type} ${field}=${value ?? "missing"}`, (t) => {
      const input = evidenceMatrixInput();
      const record = matrixRecord(input, recordId);
      if (value === undefined) delete record[field];
      else record[field] = value;
      const detail = record.source_id ? new RegExp(`${recordId}|${record.source_id}`) : new RegExp(recordId);
      assertMatrixRejection(t, input, obligation, evidence, detail);
    });
  }
}

for (const [label, obligation, evidence, detail, alter] of matrixCases) {
  test(`R3-matrix ${label}`, (t) => {
    const input = evidenceMatrixInput();
    alter(input);
    assertMatrixRejection(t, input, obligation, evidence, detail);
  });
}

for (const [obligation, recordId] of matrixRecordCases) {
  test(`R3-mixed ${obligation.type} 明确失败不能延期，补齐后仅首单待核验`, (t) => {
    const input = evidenceMatrixInput(true);
    const record = matrixRecord(input, recordId);
    record.result = "failed";
    const detail = record.source_id ? new RegExp(`${recordId}|${record.source_id}`) : new RegExp(recordId);
    assertMatrixRejection(t, input, obligation, /失败|结果/, detail);
    record.result = "passed";
    assertMatrixControl(adjudicate(input), true);
  });
}
