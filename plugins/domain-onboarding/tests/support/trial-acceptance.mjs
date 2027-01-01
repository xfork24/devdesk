// 结构化试装验收的合成候选与草稿。全部为合成数据，业务序号、版本和报表条件只出现在这里。
import assert from "node:assert/strict";
import * as trialAcceptance from "../../runtime/trial-acceptance.mjs";

const { evaluateTrialAcceptance } = trialAcceptance;

// ---- 合成候选与报告（结构化契约夹具） ----
export const CAND = "bld-struct-1";

export const PROJ = "proj-iso-struct-1";

export const ENVIRONMENT = "sandbox-east";

export const RECEIPTS = ["rcpt-reg-1", "rcpt-t3-1", "rcpt-restart-1"];

export const baselineRec = (over = {}) => ({
  id: "ev-base-1", kind: "pre_change_baseline", project: PROJ, candidate: CAND,
  timing: "before_change", source: "original",
  files: [{ id: "orig-1" }, { id: "orig-2" }, { id: "orig-3" }],
  ...over,
});

export const roundRec = (n, ver, over = {}) => ({
  id: `ev-round-${n}`, kind: "version_roundtrip", project: PROJ, candidate: CAND,
  sequence: n, version: ver, ...over,
});

export const readRec = (n, src, over = {}) => ({
  id: `ev-read-${n}`, kind: "readback", project: PROJ, candidate: CAND,
  source_id: src, match: true, compared: ["名称", "摘要", "列数"], ...over,
});

export const isoRec = (id, over = {}) => ({ id, kind: "pre_launch_isolation", project: PROJ, candidate: CAND, ...over });

export const fullSet = () => [
  baselineRec(),
  roundRec(1, "v1"), roundRec(2, "v2"), roundRec(3, "v1"),
  readRec(1, "orig-1"), readRec(2, "orig-2"),
];

export const obBaseline = (id = "O-B", cred = "ev-base-1") => ({ id, type: "pre_change_baseline", owner: "研发岗", credentials: [cred] });

export const obRound = (id = "O-T", creds = ["ev-round-1", "ev-round-2", "ev-round-3"]) => ({
  id, type: "version_roundtrip", owner: "授权运维岗", chain: ["v1", "v2", "v1"], sequences: [1, 2, 3], credentials: creds,
});

export const obRead = (id = "O-R", sources = ["orig-1", "orig-2"], creds = ["ev-read-1", "ev-read-2"]) => ({
  id, type: "readback", owner: "授权运维岗", source_ids: sources, dimensions: ["名称", "摘要", "列数"], credentials: creds,
});

export const obIso = (id, creds) => ({ id, type: "pre_launch_isolation", owner: "授权运维岗", credentials: creds });

export const obFirst = (id) => ({
  id, type: "first_order", owner: "试点人",
  reason: "已签条款约定由试点人在正式首单交互确认，试装阶段无法产生该事实",
  first_order_check: "核对试点人交互提交与执行结果",
});

// Build the signed input separately from the opinion, including when the opinion is incomplete.
export const signedItem = (item, ...obligations) => ({
  ...item,
  obligations: structuredClone(obligations.map(({ credentials, ...signed }) => signed)),
});

export const candidate = (open, records) => ({
  build_id: CAND,
  evidence: { receipts: RECEIPTS.map((id) => ({ id })), open },
  trial: { project: PROJ, environment: ENVIRONMENT, records },
});

export const report = (opinions, receipts = RECEIPTS) => ({ receipts, opinions });

export const opinion = (id, verdict, obligations, evidence, defer) => ({
  id,
  verdict,
  evidence: evidence ?? "意见文字仅供人阅读与定位，判定器不解析本字段",
  ...(Array.isArray(obligations) ? { obligations } : {}),
  ...(defer ? { defer } : {}),
});

export const deferForm = (check = "核对试点人交互提交与执行结果") => ({
  reason: "已签条款约定由试点人在正式首单交互确认，试装阶段无法产生该事实",
  first_order_check: check,
});

export const adjudicate = (input) => {
  assert.equal(typeof evaluateTrialAcceptance, "function", "结构化判定入口 evaluateTrialAcceptance 必须由新处理器导出");
  return evaluateTrialAcceptance(input);
};

export const itemOf = (res, id) => (res?.items ?? []).find((i) => i?.id === id);

export const problemCodes = (res) => (res?.problems ?? []).map((p) => p?.code);

export function fiveElements(err) {
  for (const key of ["item", "clause", "evidence_gap", "role", "return_step", "recheck"]) {
    assert.ok(typeof err?.[key] === "string" && err[key].length > 0, `failed 报错缺少五要素 ${key}`);
  }
}

export function expectFailed(res, id, label) {
  const it = itemOf(res, id);
  assert.equal(it?.verdict, "failed", `${label}：${id} 必须判 failed`);
  fiveElements(it?.error);
  return it.error;
}

export function expectDevPath(err, label) {
  assert.ok(err.role.includes("研发岗"), `${label}：必须退研发岗（实际 role=${err.role}）`);
  assert.ok(err.return_step.includes("研发核查原始记录"), `${label}：退回步骤必须是研发核查原始记录（实际：${err.return_step}）`);
}

export function expectOpsPath(err, label) {
  assert.ok(err.role.includes("授权运维岗"), `${label}：必须退授权运维岗（实际 role=${err.role}）`);
  assert.ok(err.return_step.includes("授权运维隔离试装取证"), `${label}：退回步骤必须是授权运维隔离试装取证（实际：${err.return_step}）`);
}

// Add the current evidence fields to the older fixture records. These records
// already model original executions. An intentionally empty isolation record
// remains empty, and malformed values supplied by a test take precedence.
export function evaluateOriginalFixture(input) {
  const obligations = input.candidate.evidence.open.flatMap((item) => item.obligations ?? []);
  input.candidate.trial.records = input.candidate.trial.records.map((record) => {
    const matching = obligations.filter(({ type }) => type === record.kind);
    if (matching.length !== 1 && !record.obligation_id) return record;
    if (record.kind === "pre_launch_isolation" && !record.source) return record;
    return {
      environment: ENVIRONMENT,
      obligation_id: matching[0]?.id,
      source: "original",
      result: "passed",
      timing: record.kind === "pre_change_baseline" ? "before_change" : "pre_launch",
      ...record,
    };
  });
  return adjudicate(input);
}

// The original readback assertions still target only the signed readback item.
// A separate signed baseline item now accounts explicitly for its locked files.
export function evaluateWithSignedLock(input) {
  const lock = input.candidate.trial.records.find(({ kind }) => kind === "pre_change_baseline");
  const obligation = obBaseline("supporting-lock", lock.id);
  input.candidate.evidence.open.push(signedItem({
    id: "LOCK-ITEM", text: "改码前核对并保存回读所需锁定原件。",
  }, obligation));
  input.report.opinions.push(opinion("LOCK-ITEM", "passed", [obligation]));
  return evaluateOriginalFixture(input);
}

// ---- T5 AC-7：四组反例分别报告，保留既有断言 ----
export function runT5(records) {
  const text = "在同一隔离项目按 v1→v2→v1 办理合成样例并依次取得序号 1、2、3；随后按原文件 ID 回读第 1、2 号日报，与原记录逐份核对名称、摘要和列数。";
  const obligations = [obRound("M1-B"), obRead("M1-C")];
  return evaluateWithSignedLock({
    candidate: candidate([signedItem({ id: "M1", text }, ...obligations)], records),
    report: report([opinion("M1", "failed", obligations, "轨迹或回读取件与签署要求不符")]),
  });
}

// The control item stays passed so E10's requirement for a passed item cannot
// accidentally turn an invalid approval or deferral into a passing test.
export function evaluateSigned(item, draft, records, evaluate = evaluateOriginalFixture) {
  const control = signedItem({ id: "C1", text: "隔离试装中核对留存目录权限。" }, obIso("C1-A"));
  const controlRecord = isoRec("ev-control", { source: "original", obligation_id: "C1-A", result: "passed" });
  return evaluate({
    candidate: candidate([item, control], [...records, controlRecord]),
    report: report([draft, opinion("C1", "passed", [obIso("C1-A", ["ev-control"])])]),
  });
}

export function expectSignedGaps(result, item, expected) {
  const error = expectFailed(result, item.id, item.text);
  assert.equal(result.submittable, false);
  assert.equal(itemOf(result, "C1")?.verdict, "passed", "无关的通过项应独立判定");
  assert.equal(error.item, item.id);
  assert.equal(error.clause, item.text);
  for (const [id, evidence, role, step] of expected) {
    const gap = error.gaps?.find((entry) => entry.obligation_id === id && evidence.test(entry.evidence_gap));
    assert.ok(gap, `${id} 应报告具体缺失或不符证据，实际 ${JSON.stringify(error.gaps)}`);
    assert.equal(gap.role, role);
    assert.equal(gap.return_step, step);
    assert.match(gap.recheck, /复验|重新独立验收/);
  }
  return error.gaps;
}

export const devGap = (id, evidence) => [id, evidence, "研发岗", "研发核查原始记录"];

export const opsGap = (id, evidence) => [id, evidence, "授权运维岗", "授权运维隔离试装取证"];

export function signedRoundtripItem() {
  return signedItem({
    id: "B3",
    text: "锁定改码前基线，在隔离项目验证版本往返，按原件 ID 回读前两份日报并逐维比对。",
  }, obBaseline("B3-A"), obRound("B3-B"), obRead("B3-C"));
}

// Each rework case starts from the same complete facts and changes one field
// or one cardinality condition. The old sealed scenarios above are preserved.
export const MATRIX_ITEM = "EVIDENCE-AUDIT";
// The baseline locks all three files. The readback obligation selects only two.
export const matrixBase = { ...obBaseline("audit-base"), source_ids: ["orig-1", "orig-2", "orig-3"] };

export const matrixTrace = obRound("audit-trace");

export const matrixRead = obRead("audit-read");

export const matrixIsolation = obIso("audit-isolation", ["ev-isolation"]);

export const matrixFirstOrder = obFirst("audit-first-order");

export function evidenceMatrixInput(mixed = false) {
  const obligations = [matrixBase, matrixTrace, matrixRead, matrixIsolation];
  const records = fullSet().map((record) => {
    const obligation = [matrixBase, matrixTrace, matrixRead]
      .find(({ credentials }) => credentials.includes(record.id));
    return {
      ...record,
      obligation_id: obligation.id,
      environment: ENVIRONMENT,
      source: "original",
      result: "passed",
      timing: record.timing ?? "pre_launch",
    };
  });
  records.push(isoRec("ev-isolation", {
    obligation_id: matrixIsolation.id, environment: ENVIRONMENT,
    source: "original", result: "passed", timing: "pre_launch",
  }));
  if (mixed) obligations.push(matrixFirstOrder);
  const trialText = "按已签清单逐项核对基线、轨迹、历史取件和隔离执行凭据。";
  const item = signedItem({
    id: MATRIX_ITEM,
    text: mixed ? `${trialText}由试点人在正式首单交互确认执行结果。` : trialText,
  }, ...obligations);
  const control = signedItem({ id: "C1", text: "隔离试装中核对留存目录权限。" }, obIso("C1-A"));
  const controlRecord = isoRec("ev-control", {
    source: "original", obligation_id: "C1-A", result: "passed",
    environment: ENVIRONMENT, timing: "pre_launch",
  });
  const input = {
    candidate: candidate([item, control], [...records, controlRecord]),
    report: report([
      opinion(item.id, mixed ? "not_reviewed" : "passed",
        obligations.map(({ id, credentials }) => credentials ? { id, credentials: [...credentials] } : { id }),
        "请按冻结义务核对。", mixed ? deferForm() : undefined),
      opinion("C1", "passed", [obIso("C1-A", ["ev-control"])]),
    ]),
  };
  return input;
}

export function matrixRecord(input, id) {
  const record = input.candidate.trial.records.find((entry) => entry.id === id);
  assert.ok(record, `合成样本缺少记录 ${id}`);
  return record;
}

export function assertMatrixControl(result, mixed) {
  const entry = itemOf(result, MATRIX_ITEM);
  assert.equal(entry?.verdict, mixed ? "not_reviewed" : "passed");
  assert.equal(itemOf(result, "C1")?.verdict, "passed");
  assert.equal(result?.submittable, true);
  if (mixed) {
    assert.ok(entry.defer?.first_order_check.includes(matrixFirstOrder.first_order_check));
    assert.ok(entry.evidence?.includes(matrixFirstOrder.first_order_check));
  }
}

export function assertMatrixRejection(t, input, obligation, evidence, detail) {
  const result = adjudicate(input);
  const entry = itemOf(result, MATRIX_ITEM);
  t.diagnostic(JSON.stringify({
    item: MATRIX_ITEM,
    verdict: entry?.verdict,
    submittable: result?.submittable,
    gaps: entry?.error?.gaps?.map(({ obligation_id, evidence_gap }) => ({ obligation_id, evidence_gap })),
  }));
  const item = input.candidate.evidence.open[0];
  const ownerGap = obligation.type === "pre_change_baseline" ? devGap : opsGap;
  const gaps = expectSignedGaps(result, item, [ownerGap(obligation.id, evidence)]);
  assert.ok(gaps.some((gap) => gap.obligation_id === obligation.id &&
    evidence.test(gap.evidence_gap) && detail.test(gap.evidence_gap)),
  `义务 ${obligation.id} 须定位该凭据或原件及具体不符项：${JSON.stringify(gaps)}`);
  assert.equal(entry.defer, undefined, "现场义务未满足时不得产生 E12 延期");
}

// Version labels and sequence apply to the trajectory. Comparison dimensions
// and per-original cardinality apply to readback. The base trace is a single
// reference here, without a separate signed number of baseline executions.
export const matrixRecordCases = [
  [matrixBase, "ev-base-1"],
  [matrixTrace, "ev-round-2"],
  [matrixRead, "ev-read-2"],
  [matrixIsolation, "ev-isolation"],
];

export const bindingCells = [
  ["obligation_id", "C1-A", /关联|义务/],
  ["project", "external-project", /项目/],
  ["candidate", "other-candidate", /候选/],
  ["environment", "production-west", /环境/],
  ["source", "derived", /来源|原始/],
  ["result", "failed", /结果|失败/],
  ["result", undefined, /通过|结果/],
  ["timing", "after_launch", /时点|时序|时间|改码前|上线前/],
];

export const matrixCases = [
  ["基线指定原件缺失", matrixBase, /orig-2/, /原件|锁定/, (input) => {
    matrixRecord(input, "ev-base-1").files.splice(1, 1);
  }],
  ["锁定原件不能由未引用的记录补齐", matrixRead, /orig-2/, /锁定|原件/, (input) => {
    const base = matrixRecord(input, "ev-base-1");
    const other = { ...structuredClone(base), id: "ev-unreferenced-lock", files: [base.files[1]] };
    base.files.splice(1, 1);
    input.candidate.trial.records.push(other);
  }],
  ["另一份被引用的基线凭据明确失败", matrixBase, /结果|失败/, /ev-second-base/, (input) => {
    const base = matrixRecord(input, "ev-base-1");
    input.candidate.trial.records.push({
      ...structuredClone(base), id: "ev-second-base", result: "failed",
      files: [{ id: "orig-4" }],
    });
    input.report.opinions[0].obligations[0].credentials.push("ev-second-base");
  }],
  ["锁定原件同一 ID 出现两次", matrixRead, /orig-2/, /锁定|重复|唯一/, (input) => {
    matrixRecord(input, "ev-base-1").files.push({ id: "orig-2" });
  }],
  ["末条轨迹指向另一义务", matrixTrace, /关联|义务/, /ev-round-3/, (input) => {
    matrixRecord(input, "ev-round-3").obligation_id = matrixRead.id;
  }],
  ["末条版本未回退", matrixTrace, /版本|回退/, /ev-round-3|序号\s*3/, (input) => {
    matrixRecord(input, "ev-round-3").version = "v2";
  }],
  ["末条序号不连续", matrixTrace, /序号/, /ev-round-3|序号\s*4/, (input) => {
    matrixRecord(input, "ev-round-3").sequence = 4;
  }],
  ["轨迹少一份引用且现场仍有原记录", matrixTrace, /轨迹|序号/, /ev-round-2|序号\s*2/, (input) => {
    input.report.opinions[0].obligations[1].credentials.splice(1, 1);
  }],
  ["回读改为同一锁定集合内第三份", matrixRead, /orig-2/, /回读|原件/, (input) => {
    matrixRecord(input, "ev-read-2").source_id = "orig-3";
  }],
  ["回读少一份引用且现场仍有原记录", matrixRead, /orig-2/, /回读/, (input) => {
    input.report.opinions[0].obligations[2].credentials.pop();
  }],
  ["回读同一原件出现两次", matrixRead, /orig-2/, /重复|唯一/, (input) => {
    const extra = { ...matrixRecord(input, "ev-read-2"), id: "ev-extra-read" };
    input.candidate.trial.records.push(extra);
    input.report.opinions[0].obligations[2].credentials.push(extra.id);
  }],
  ...matrixRead.dimensions.map((dimension) => [
    `回读缺少比对维度 ${dimension}`, matrixRead, /orig-2/, new RegExp(dimension), (input) => {
      const record = matrixRecord(input, "ev-read-2");
      record.compared = record.compared.filter((entry) => entry !== dimension);
    },
  ]),
];

// Each field is challenged independently with deletion, an empty value, a
// well-formed but inapplicable value, and an unrecognizable value.
export const requiredRecordFields = [
  ["id", "", "other-record", {}, /凭据|记录/],
  ["kind", "", "first_order", "unknown-kind", /类型|kind/],
  ["obligation_id", "", "C1-A", {}, /关联|义务/],
  ["project", "", "other-project", {}, /项目/],
  ["candidate", "", "other-candidate", {}, /候选/],
  ["environment", "", "sandbox-west", {}, /环境/],
  ["source", "", "derived", "unknown-source", /来源|原始/],
  ["result", "", "failed", "unknown-result", /通过|结果/],
  ["timing", "", "after_launch", "unknown-timing", /时点|时序|时间|改码前|上线前/],
];

export const requiredTypeFields = {
  pre_change_baseline: [
    ["files", [], [{ id: "orig-3" }], {}, /原件|锁定/],
    ["files[0].id", "", "orig-4", {}, /原件|锁定/],
  ],
  version_roundtrip: [
    ["version", "", "v2", {}, /版本/],
    ["sequence", null, 4, "not-a-sequence", /序号/],
  ],
  readback: [
    ["source_id", "", "orig-3", {}, /原件|source_id/],
    ["match", null, false, "not-a-boolean", /比对结果|match/],
    ["compared", [], ["名称", "摘要"], ["未知维度"], /比对维度|列数|compared/],
  ],
  pre_launch_isolation: [],
};

export const environmentStates = [true, false];

export const clauseShapes = [false, true];

export function fieldInput(obligation, mixed) {
  const input = evidenceMatrixInput(mixed);
  const [item] = input.candidate.evidence.open;
  const [draft] = input.report.opinions;
  const keep = new Set([obligation.id, matrixFirstOrder.id]);
  item.obligations = item.obligations.filter(({ id }) => keep.has(id));
  draft.obligations = draft.obligations.filter(({ id }) => keep.has(id));
  item.text = `核验已签署的现场义务 ${obligation.id}。${mixed ? "由试点人在正式首单交互确认执行结果。" : ""}`;

  const credentials = new Set([...obligation.credentials, "ev-control"]);
  if (obligation === matrixRead) {
    // Readback has a separate, explicit signed lock reference in its control.
    const lock = signedItem({ id: "LOCK-ITEM", text: "改码前锁定回读所需原件。" }, matrixBase);
    input.candidate.evidence.open.push(lock);
    input.report.opinions.push(opinion(lock.id, "passed", [matrixBase]));
    credentials.add("ev-base-1");
  }
  input.candidate.trial.records = input.candidate.trial.records.filter(({ id }) => credentials.has(id));
  return input;
}

export function removeCandidateEnvironment(input) {
  delete input.candidate.trial.environment;
  for (const record of input.candidate.trial.records) delete record.environment;
}

export function assertFieldControl(input, mixed) {
  assertMatrixControl(adjudicate(input), mixed);
}

export function rejectionIssues(input, obligation, fieldPattern, detail, environmentDeclared) {
  const result = adjudicate(input);
  const item = input.candidate.evidence.open[0];
  const entry = itemOf(result, item.id);
  const gaps = entry?.error?.gaps?.filter(({ obligation_id }) => obligation_id === obligation.id) ?? [];
  const ownerGap = obligation === matrixBase ? devGap : opsGap;
  const [, , role, step] = ownerGap(obligation.id, fieldPattern);
  const isActionable = (gap) => gap.role === role && gap.return_step === step && /复验|重新独立验收/.test(gap.recheck);
  const environmentGap = gaps.find((gap) => /环境/.test(gap.evidence_gap) && isActionable(gap) &&
    // Candidate environment must be recorded separately from the record field.
    !input.candidate.trial.records.some(({ id }) => id && gap.evidence_gap.includes(id)) &&
    !detail.test(gap.evidence_gap));
  const fieldGap = gaps.find((gap) => gap !== environmentGap && fieldPattern.test(gap.evidence_gap) &&
    detail.test(gap.evidence_gap) && isActionable(gap));
  const issues = [];
  if (entry?.verdict !== "failed") issues.push(`verdict=${entry?.verdict}`);
  if (result?.submittable !== false) issues.push(`submittable=${result?.submittable}`);
  if (entry?.defer !== undefined) issues.push("仍产生 E12 延期");
  if (entry?.error?.item !== item.id || entry?.error?.clause !== item.text) issues.push("未准确定位签署项");
  if (environmentDeclared && itemOf(result, "C1")?.verdict !== "passed") issues.push("无关签署项未通过");
  if (!environmentDeclared && !environmentGap) issues.push("未单列候选隔离环境缺口");
  if (!fieldGap) issues.push("未指出凭据、具体字段及对应退回和复验要求");
  return { issues, gaps: gaps.map(({ evidence_gap }) => evidence_gap) };
}

export const r4RecordCases = [
  [matrixBase, "ev-base-1", /ev-base-1|orig-[12]/],
  [matrixTrace, "ev-round-3", /ev-round-3|序号\s*3/],
  [matrixRead, "ev-read-2", /ev-read-2|orig-2/],
  [matrixIsolation, "ev-isolation", /ev-isolation/],
];

export const referenceCases = [
  [matrixBase, "ev-base-1", /基线|现场凭据/, /凭据引用|ev-base-1|orig-[12]/],
  [matrixTrace, "ev-round-3", /轨迹|序号/, /ev-round-3|序号\s*3/],
  [matrixRead, "ev-read-2", /回读/, /ev-read-2|orig-2/],
];

// Exercise each type's signed fields independently. The valid controls use
// the very same frozen declarations and references as the corresponding rows.
export const traceOriginals = ["change-log-initial", "change-log-switch", "change-log-rollback"];

export const isolationOriginals = ["archive-permissions", "archive-access-log"];

export const r5Trajectory = { ...matrixTrace, source_ids: traceOriginals };

export const r5Isolation = { ...matrixIsolation, source_ids: isolationOriginals };

export function sourceScopeInput(obligation, mixed = false) {
  const fixture = obligation === r5Trajectory ? matrixTrace :
    obligation === r5Isolation ? matrixIsolation : obligation;
  const input = fieldInput(fixture, mixed);
  const [item] = input.candidate.evidence.open;
  const [draft] = input.report.opinions;
  if (fixture !== obligation) {
    item.obligations[0].source_ids = [...obligation.source_ids];
    const credentials = draft.obligations[0].credentials;
    if (fixture === matrixIsolation) {
      const original = matrixRecord(input, credentials[0]);
      const second = { ...original, id: "ev-isolation-access" };
      input.candidate.trial.records.push(second);
      credentials.push(second.id);
    }
    for (const [index, id] of credentials.entries()) {
      matrixRecord(input, id).source_id = obligation.source_ids[index];
    }
  }
  return input;
}

export const signedFieldMismatches = [
  [matrixBase, {
    type: "pre_launch_isolation", owner: "授权运维岗", source_ids: ["orig-1", "orig-2"],
  }],
  [r5Trajectory, {
    type: "pre_launch_isolation", owner: "研发岗", source_ids: traceOriginals.slice(1),
    chain: ["v1", "v3", "v1"], sequences: [2, 3, 4],
  }],
  [matrixRead, {
    type: "pre_launch_isolation", owner: "研发岗", source_ids: ["orig-1", "orig-3"],
    dimensions: ["名称", "摘要"],
  }],
  [r5Isolation, {
    type: "version_roundtrip", owner: "研发岗", source_ids: isolationOriginals.slice(1),
  }],
  [matrixFirstOrder, {
    type: "pre_launch_isolation", owner: "另一签署责任人", reason: "另一项合理的首单依赖说明",
    first_order_check: "另一项可执行的正式订单核验",
  }],
];

export function signedFieldInput(obligation) {
  const input = obligation === matrixFirstOrder
    ? sourceScopeInput(r5Isolation, true)
    : sourceScopeInput(obligation);
  const [item] = input.candidate.evidence.open;
  const [draft] = input.report.opinions;
  const signed = item.obligations.find(({ id }) => id === obligation.id);
  const submitted = draft.obligations.find(({ id }) => id === obligation.id);
  return { input, item, signed, submitted };
}

export function expectR5Gap(result, item, obligation, evidence) {
  const entry = itemOf(result, item.id);
  assert.deepEqual(
    { verdict: entry?.verdict, submittable: result?.submittable, deferred: entry?.defer !== undefined },
    { verdict: "failed", submittable: false, deferred: false },
    `签署项 ${item.id} 的拒收与延期状态`,
  );
  const error = expectFailed(result, item.id, item.text);
  assert.equal(itemOf(result, "C1")?.verdict, "passed");
  assert.equal(error.item, item.id);
  assert.equal(error.clause, item.text);
  const gap = error.gaps?.find(({ obligation_id, evidence_gap }) =>
    obligation_id === obligation.id && evidence.test(evidence_gap));
  assert.ok(gap, `义务 ${obligation.id} 须定位证据缺口：${JSON.stringify(error.gaps)}`);
  assert.match(gap.recheck, /复验|重新独立验收/);
  if (obligation === matrixBase) expectDevPath(gap, obligation.id);
  else if (obligation !== matrixFirstOrder) expectOpsPath(gap, obligation.id);
  else {
    assert.match(gap.role, /独立验收/);
    assert.ok(gap.return_step?.trim());
  }
}

export function directLockInput(mixed = false) {
  const input = fieldInput(matrixRead, mixed);
  input.candidate.evidence.open.pop();
  input.report.opinions.pop();
  const lock = matrixRecord(input, "ev-base-1");
  lock.obligation_id = matrixRead.id;
  lock.files = matrixRead.source_ids.map((id) => ({ id }));
  input.report.opinions[0].obligations[0].credentials.push(lock.id);
  return input;
}

export function acceptanceTool(input) {
  return trialAcceptance.handlers?.["domain-onboarding.trial-acceptance"]?.(input);
}

export function r10ToolInput(mixed = false) {
  const input = structuredClone(evidenceMatrixInput(mixed));
  const { candidate: frozen, report: draft } = input;
  frozen.archive = { sha256: "a".repeat(64) };
  frozen.sample = { sha256: "b".repeat(64) };
  Object.assign(draft, {
    build_id: frozen.build_id,
    archive_sha256: frozen.archive.sha256,
    sample_sha256: frozen.sample.sha256,
    summary: "合成验收意见汇总。",
    checks: ["研发、授权运维和独立验收均已提供核对意见。"],
  });
  const [item] = frozen.evidence.open;
  for (const obligation of item.obligations) {
    if (obligation.id === matrixTrace.id) {
      obligation.source_ids = [...traceOriginals];
      for (const [index, id] of matrixTrace.credentials.entries()) {
        matrixRecord(input, id).source_id = traceOriginals[index];
      }
    }
    if (obligation.id === matrixIsolation.id) {
      obligation.source_ids = [isolationOriginals[0]];
      matrixRecord(input, "ev-isolation").source_id = isolationOriginals[0];
    }
  }
  for (const record of frozen.trial.records.filter(({ kind }) => kind === "readback")) {
    record.diffs = [];
  }
  return input;
}

export function* r10Nodes(value, path) {
  yield { path, value };
  if (value !== null && typeof value === "object") {
    for (const [key, child] of Object.entries(value)) {
      yield* r10Nodes(child, [...path, key]);
    }
  }
}

export function r10Replace(input, path, value) {
  const parent = path.slice(0, -1).reduce((current, key) => current[key], input);
  parent[path.at(-1)] = structuredClone(value);
}

// These draft fields carry approval notes and prose. Their schema governs their
// shape, while their contents do not supply evidence or assert a verdict.
// Item text, opinion evidence and defer text still have required shape/presence.
export const r10ReviewOnly = {
  checks: "给审批人看的岗位核对说明",
  summary: "供人工阅读的汇总叙述",
};

export const r10Replacements = [
  ["null", null], ["object", {}], ["non-callable toString", { toString: null }],
  ["array", []], ["true", true], ["zero", 0], ["empty string", ""],
];
