// The caller supplies the frozen obligations and records as part of the candidate.
// Report opinions supply credential references. Free text is carried for human review.
const DEV = { role: "研发岗", step: "研发核查原始记录" };
const OPS = { role: "授权运维岗", step: "授权运维隔离试装取证" };
const REVIEW = { role: "独立验收岗", step: "独立验收复核签署义务清单" };
const rows = (value) => Array.isArray(value) ? value : [];
const present = (value) => typeof value === "string" && value.trim().length > 0;
const displayValue = (value) => present(value) || Number.isFinite(value) ? String(value) : "格式不符";
const distinctTexts = (list) => Array.isArray(list) && list.length > 0 &&
  list.every(present) && new Set(list).size === list.length;

function registerObligation(owner, fields, {
  checkCredentials = collectCredentials,
  allowsDirectLocks = false,
} = {}) {
  const fieldChecks = { id: checkSignedId, type: checkSignedType, ...fields };
  // Fields that describe one invariant share a check.
  return {
    owner,
    fieldChecks,
    checks: [...new Set(Object.values(fieldChecks))],
    checkCredentials,
    allowsDirectLocks,
  };
}

const obligationTypes = new Map([
  ["pre_change_baseline", registerObligation(DEV, {
    owner: checkSiteOwner, source_ids: checkBaselineSources,
  })],
  ["version_roundtrip", registerObligation(OPS, {
    owner: checkSiteOwner, source_ids: checkSiteSources, chain: checkTrajectory, sequences: checkTrajectory,
  })],
  ["readback", registerObligation(OPS, {
    owner: checkSiteOwner, source_ids: checkReadbacks, dimensions: checkReadbacks,
  }, { allowsDirectLocks: true })],
  ["pre_launch_isolation", registerObligation(OPS, {
    owner: checkSiteOwner, source_ids: checkSiteSources,
  })],
  ["first_order", registerObligation(REVIEW, {
    owner: checkFirstOrderOwner, reason: checkFirstOrderReason, first_order_check: checkFirstOrderContent,
  }, { checkCredentials: checkFirstOrderCredentials })],
]);
const unknownObligation = registerObligation(REVIEW, {});

function indexById(entries) {
  const index = new Map();
  for (const entry of entries) {
    if (present(entry?.id)) index.set(entry.id, index.has(entry.id) ? null : entry);
  }
  return index;
}

function checkRecord(record, obligation, context, gap) {
  const baseline = record.kind === "pre_change_baseline";

  if (context.project === undefined || record.project !== context.project) {
    recordGap(record, gap, "的隔离项目关联缺失或不符");
  }
  if (context.build === undefined || record.candidate !== context.build) {
    recordGap(record, gap, "的候选关联缺失或不符");
  }
  if (context.environment === undefined || record.environment !== context.environment) {
    recordGap(record, gap, "的隔离环境缺失或不符");
  }
  if (record.obligation_id !== obligation.id) {
    recordGap(record, gap, "的业务核验项关联缺失或不符");
  }
  if (record.source !== "original") {
    recordGap(record, gap, "的原始来源缺失或不符");
  }
  if (record.timing !== (baseline ? "before_change" : "pre_launch")) {
    recordGap(record, gap, `的${baseline ? "改码前" : "上线前"}时点缺失或不符`);
  }
  if (record.result !== "passed") {
    recordGap(record, gap, record.result === "failed" ? "的执行结果为失败" : "缺少明确的通过结果");
  }
}

function recordGap(record, gap, message) {
  gap(`凭据 ${displayValue(record.id)} ${message}`);
}

function countLockedFiles(records, gap) {
  const counts = new Map();
  for (const record of records) {
    if (!Array.isArray(record.files) || record.files.length === 0) {
      gap(`基线凭据 ${displayValue(record.id)} 缺少锁定原件清单`);
      continue;
    }
    for (const file of record.files) {
      if (!present(file?.id)) {
        gap(`基线凭据 ${displayValue(record.id)} 的锁定原件 ID 缺失或不符`);
        continue;
      }
      counts.set(file.id, (counts.get(file.id) ?? 0) + 1);
    }
  }
  for (const [id, count] of counts) {
    if (count > 1) gap(`基线原件 ${displayValue(id)} 有重复锁定记录`);
  }
  return counts;
}

function checkSignedSourceScope(obligation, records, lockedFiles, gap) {
  if (!Object.hasOwn(obligation, "source_ids")) return;
  if (!distinctTexts(obligation.source_ids)) {
    gap("签署原件 ID 清单 source_ids 为空、重复或不符");
    return;
  }
  const expected = new Set(obligation.source_ids);
  if (lockedFiles) {
    for (const id of lockedFiles.keys()) {
      if (!expected.has(id)) gap(`锁定原件 ${displayValue(id)} 不在签署范围内`);
    }
    for (const id of expected) {
      if (!lockedFiles.has(id)) gap(`基线原件 ${displayValue(id)} 缺少唯一可信的锁定记录`);
    }
    return;
  }
  const seen = new Set();
  for (const { id, source_id: source } of records) {
    if (typeof source !== "string" || !expected.has(source)) {
      gap(`凭据 ${displayValue(id)} 的原件 ID ${displayValue(source)} 不在签署范围内`);
    } else if (seen.has(source)) {
      gap(`凭据 ${displayValue(id)} 重复引用签署原件 ${displayValue(source)}`);
    } else {
      seen.add(source);
    }
  }
  for (const id of expected) {
    if (!seen.has(id)) gap(`签署原件 ${displayValue(id)} 缺少现场凭据`);
  }
}

function checkTrajectory({ obligation, records, gap }) {
  const { chain, sequences } = obligation;
  if (!Array.isArray(chain) || chain.length === 0 || !chain.every(present) ||
      !Array.isArray(sequences) || sequences.length !== chain.length ||
      !sequences.every((n, i) => Number.isSafeInteger(n) && n > 0 &&
        (i === 0 || n === sequences[i - 1] + 1))) {
    gap("版本链 chain 与连续序号 sequences 清单缺失或不符");
    return;
  }
  // The signed sequence is contiguous, so each step has a fixed position.
  const pending = chain.slice();
  const firstSequence = sequences[0];
  for (const { id, sequence, version } of records) {
    const index = Number.isSafeInteger(sequence) ? sequence - firstSequence : -1;
    if (index < 0 || index >= pending.length || typeof version !== "string" || pending[index] !== version) {
      gap(`轨迹 ${displayValue(id)} 的版本或序号不符合清单（序号 ${displayValue(sequence)}）`);
      continue;
    }
    pending[index] = undefined;
  }
  for (const [index, version] of pending.entries()) {
    if (version !== undefined) {
      gap(`缺少序号 ${displayValue(sequences[index])} 的版本轨迹 ${displayValue(version)}`);
    }
  }
}

function checkReadbacks({ obligation, records, context, directLockRecords, gap }) {
  const directLocks = directLockRecords ? countLockedFiles(directLockRecords, gap) : null;
  if (!distinctTexts(obligation.source_ids) || !distinctTexts(obligation.dimensions)) {
    gap("原件 ID 清单 source_ids 或比对维度 dimensions 缺失、重复或不符");
    return;
  }
  const expected = new Set(obligation.source_ids);
  if (directLocks) {
    for (const id of directLocks.keys()) {
      if (!expected.has(id)) gap(`直接引用的锁定原件 ${displayValue(id)} 不在签署范围内`);
    }
  }
  const matched = new Set();
  for (const record of records) {
    const source = record.source_id;
    if (typeof source !== "string" || !expected.has(source)) {
      gap(`回读 ${displayValue(record.id)} 的原件 ID ${displayValue(source)} 不在签署范围内`);
      continue;
    }
    if (matched.has(source)) gap(`原件 ${displayValue(source)} 有重复回读`);
    matched.add(source);
    const dimensions = rows(record.compared);
    const compared = new Set(dimensions);
    if (!dimensions.length || compared.size !== dimensions.length || !dimensions.every(present)) {
      gap(`原件 ${displayValue(source)} 的回读 ${displayValue(record.id)} 比对维度清单缺失、重复或不符`);
    }
    const missing = obligation.dimensions.filter((dimension) => !compared.has(dimension));
    if (missing.length) gap(`原件 ${displayValue(source)} 缺少比对维度 ${missing.map(displayValue).join("、")}`);
    const { diffs } = record;
    if (Object.hasOwn(record, "diffs") && (!Array.isArray(diffs) || !diffs.every(present))) {
      gap(`原件 ${displayValue(source)} 的回读 ${displayValue(record.id)} 中 diffs 格式不符，应为非空白字符串数组`);
    } else if (record.match !== true || diffs?.length) {
      const differences = diffs ?? [];
      gap(`原件 ${displayValue(source)} 的比对结果不符${differences.length ? `（${differences.map(displayValue).join("、")}）` : ""}`);
    }
  }
  for (const source of expected) {
    const lockCount = (context.lockedFiles.get(source) ?? 0) + (directLocks?.get(source) ?? 0);
    if (lockCount === 0) gap(`原件 ${displayValue(source)} 缺少唯一可信的锁定记录`);
    if (lockCount > 1) gap(`原件 ${displayValue(source)} 有重复锁定记录`);
    if (!matched.has(source)) gap(`缺少按原件 ID ${displayValue(source)} 的回读`);
  }
}

function sameSignedValue(signed, submitted) {
  if (!Array.isArray(signed)) return signed === submitted;
  return Array.isArray(submitted) && submitted.length === signed.length &&
    signed.every((value, index) => value === submitted[index]);
}

function checkSignedId({ obligation, obligationId, context, gap }) {
  if (obligationId === null || context.obligations.get(obligationId) !== obligation) {
    gap("义务 ID 缺失或重复");
  }
}

function checkSignedType({ definition, gap }) {
  if (definition === unknownObligation) gap("未知义务类型");
}

function checkSiteOwner({ obligation, definition, gap }) {
  if (obligation.owner !== definition.owner.role) gap(`责任岗 owner 应为${definition.owner.role}`);
}

function checkFirstOrderOwner({ obligation, gap }) {
  if (!present(obligation.owner)) gap("首单义务的签署字段 owner 缺失或不符");
}

function checkFirstOrderReason({ obligation, gap }) {
  if (!present(obligation.reason)) gap("首单义务的签署字段 reason 缺失或不符");
}

function checkFirstOrderContent({ obligation, gap }) {
  if (!present(obligation.first_order_check)) gap("首单义务的签署字段 first_order_check 缺失或不符");
}

function checkBaselineSources(state) {
  const { obligation, records, gap } = state;
  const counts = countLockedFiles(records, gap);
  checkSignedSourceScope(obligation, records, counts, gap);
  state.baselineLocks = counts;
}

function checkSiteSources({ obligation, records, gap }) {
  checkSignedSourceScope(obligation, records, null, gap);
}

function checkFirstOrderCredentials({ gap }, draft) {
  if (draft && Object.hasOwn(draft, "credentials")) gap("首单义务不得引用现场凭据");
}

function checkObligation(obligation, draft, context, issues) {
  const initialIssueCount = issues.length;
  const type = obligation?.type;
  const definition = (typeof type === "string" && obligationTypes.get(type)) || unknownObligation;
  const { owner, fieldChecks, checks } = definition;
  const obligationId = present(obligation?.id) ? obligation.id : null;
  const gap = (message) => issues.push({
    owner,
    obligationId,
    message: `${obligationId === null ? "未标识义务" : displayValue(obligationId)}：${message}`,
  });
  const state = {
    obligation, obligationId, definition, context, gap,
    records: undefined, directLockRecords: undefined, baselineLocks: undefined,
  };
  if (definition === unknownObligation) {
    for (const check of checks) check(state);
    return;
  }
  for (const field of Object.keys(obligation)) {
    if (!Object.hasOwn(fieldChecks, field)) {
      gap(`冻结签署字段 ${displayValue(field)} 未登记核对办法`);
    }
  }
  if (!draft) {
    gap("草稿缺少此签署义务的唯一条目");
  } else {
    // Previously accepted drafts may echo signed fields. Compare any echoes, but
    // always check the records against the frozen parameters even after a mismatch.
    for (const key of Object.keys(draft)) {
      if (key === "id" || key === "credentials") continue;
      if (!Object.hasOwn(obligation, key) || !sameSignedValue(obligation[key], draft[key])) {
        gap(`草稿字段 ${displayValue(key)} 与冻结签署义务不符`);
      }
    }
  }

  definition.checkCredentials(state, draft, issues);
  for (const check of checks) check(state);
  return issues.length === initialIssueCount ? state.baselineLocks : undefined;
}

function collectCredentials(state, draft, issues) {
  const { obligation, definition, context, gap } = state;
  if (context.environment === undefined) gap("冻结候选缺少有效的隔离环境声明");

  const credentials = rows(draft?.credentials);
  const ids = new Set(credentials);
  if (!credentials.length || ids.size !== credentials.length || !credentials.every(present)) {
    gap("缺少唯一、明确的现场凭据引用");
  }
  const records = [];
  for (const id of ids) {
    if (!present(id)) continue;
    const record = context.records.get(id);
    if (!record || context.receipts.has(id)) {
      gap(`缺少可唯一识别的现场凭据 ${displayValue(id)}`);
    } else if (context.credentialUses.get(id) !== 1) {
      gap(`现场凭据 ${displayValue(id)} 被其他义务重复引用`);
    } else if (record.kind === obligation.type) {
      checkRecord(record, obligation, context, gap);
      records.push(record);
    } else if (definition.allowsDirectLocks && record.kind === "pre_change_baseline") {
      // A direct lock can only contribute to the readback that referenced it.
      const beforeRecordCheck = issues.length;
      checkRecord(record, obligation, context, gap);
      if (issues.length === beforeRecordCheck) (state.directLockRecords ??= []).push(record);
    } else {
      gap(`凭据 ${displayValue(id)} 类型不符，应为 ${displayValue(obligation.type)}`);
    }
  }

  state.records = records;
}

function decision({ item, opinion, drafts: draftIndex, label, idGap }, context, problems) {
  const issues = [];
  if (idGap) issues.push({ owner: REVIEW, message: idGap });
  const obligations = rows(item.obligations);
  const drafts = rows(opinion?.obligations);
  const signedIds = new Set(obligations.map((obligation) => obligation?.id));
  if (!present(item.text)) issues.push({ owner: REVIEW, message: "签署条款原文 text 缺失或格式不符" });
  if (!obligations.length) issues.push({ owner: REVIEW, message: "冻结候选缺少非空的签署义务清单" });
  if (!present(opinion?.evidence)) issues.push({ owner: REVIEW, message: "缺少逐项验收说明" });
  for (const obligation of obligations) {
    if (obligation?.type === "pre_change_baseline") {
      issues.push(...context.baselineIssues.get(obligation));
    } else {
      checkObligation(obligation, draftIndex.get(obligation?.id), context, issues);
    }
  }
  for (const draft of drafts) {
    if (!present(draft?.id) || !signedIds.has(draft.id)) {
      issues.push({
        owner: REVIEW,
        obligationId: present(draft?.id) ? draft.id : null,
        message: `草稿义务 ${displayValue(draft?.id)} 无对应的冻结签署义务`,
      });
    }
  }

  const firstOrder = obligations.filter((obligation) => obligation?.type === "first_order");
  const classification = firstOrder.length ? "first_order" : "trial_verifiable";
  const verdict = firstOrder.length ? "not_reviewed" : "passed";
  const { defer } = opinion ?? {};
  if (verdict === "not_reviewed" && (!present(defer?.reason) || !present(defer?.first_order_check))) {
    const message = "首单延期须携带 defer.reason 和 defer.first_order_check";
    problems.push({ code: "defer_required", message: `${label}：${message}` });
    issues.push({ owner: REVIEW, message });
  }
  if (verdict === "passed" && defer !== undefined) {
    issues.push({ owner: REVIEW, message: "此项没有正式首单义务，不能延期" });
  }
  if (opinion && !present(opinion.verdict)) {
    issues.push({ owner: REVIEW, message: `申报结论 verdict 缺失或格式不符（${displayValue(opinion.verdict)}）` });
  } else if (!issues.length && opinion.verdict !== verdict) {
    issues.push({ owner: REVIEW, message: `申报结论 ${displayValue(opinion.verdict)} 与判定结论 ${verdict} 不一致` });
  }
  const entry = { id: label, classification, verdict };
  if (issues.length) {
    const gaps = issues.map(({ owner, obligationId = null, message }) => ({
      obligation_id: obligationId,
      evidence_gap: message,
      role: owner.role,
      return_step: owner.step,
      recheck: "补齐或更正本条核验依据，核对候选关联后重新独立验收。",
    }));
    return {
      ...entry,
      verdict: "failed",
      error: {
        item: label,
        clause: displayValue(item.text),
        evidence_gap: issues.map(({ message }) => message).join("；"),
        role: [...new Set(issues.map(({ owner }) => owner.role))].join("、"),
        return_step: [...new Set(issues.map(({ owner }) => owner.step))].join("；"),
        recheck: "按退回步骤分别补齐或更正原始凭据，核对候选关联后重新独立验收。剩余缺口继续判 failed。",
        gaps,
      },
    };
  }
  if (firstOrder.length) {
    // E12 can carry the existing defer fields. Include every structured first-order
    // check in the human-readable evidence that the established handover copies.
    entry.defer = {
      reason: firstOrder.map((obligation) => `${obligation.id}：${obligation.reason}`).join("；"),
      first_order_check: firstOrder.map((obligation) => `${obligation.id}：${obligation.first_order_check}`).join("；"),
    };
    entry.evidence = `${opinion.evidence}\n首单依赖：${entry.defer.reason}\n首单核验内容：${entry.defer.first_order_check}`;
  }
  return entry;
}

// A draft entry claims a credential only as the one entry for a signed obligation of its own
// item. Anything else is refused where it stands and takes nothing from another item.
function countCredentialUses(entries) {
  const uses = new Map();
  for (const { item, drafts } of entries) {
    for (const obligation of rows(item.obligations)) {
      if (obligationTypes.get(obligation?.type)?.checkCredentials !== collectCredentials) continue;
      for (const id of new Set(rows(drafts.get(obligation.id)?.credentials))) {
        uses.set(id, (uses.get(id) ?? 0) + 1);
      }
    }
  }
  return uses;
}

function evaluateReport(candidate, report, requireCandidateBinding) {
  const problems = [];
  const open = rows(candidate?.evidence?.open);
  const opinions = rows(report?.opinions);
  const expectedReceipts = rows(candidate?.evidence?.receipts).map((r) => typeof r === "string" ? r : r?.id);
  const reportReceipts = rows(report?.receipts);
  const receipts = new Set(expectedReceipts);
  if (!distinctTexts(expectedReceipts) || !distinctTexts(reportReceipts) ||
      reportReceipts.length !== receipts.size || reportReceipts.some((id) => !receipts.has(id))) {
    problems.push({ code: "receipts_mismatch", message: "receipts 必须与冻结候选的平台回执 ID 逐项一致，每项一次" });
  }

  const openIndex = indexById(open);
  const opinionIndex = indexById(opinions);
  if (openIndex.size !== open.length || opinionIndex.size !== opinions.length ||
      opinions.length !== open.length ||
      open.some((item) => !present(item?.text) || !opinionIndex.get(item?.id))) {
    problems.push({ code: "coverage", message: "opinions 必须与冻结候选的签署项 ID 逐项一致，每项一条" });
  }

  // Every signed item keeps its place in the result, also one whose ID cannot be used.
  const entries = open.map((value, index) => {
    const item = value ?? {};
    const usable = present(item.id) && openIndex.get(item.id) === value;
    const opinion = usable ? opinionIndex.get(item.id) : undefined;
    return {
      item,
      opinion,
      drafts: indexById(rows(opinion?.obligations)),
      label: present(item.id) ? item.id : `第 ${index + 1} 个签署项（ID 格式不符）`,
      idGap: usable ? null : `签署项 ID ${present(item.id) ? "重复" : "缺失或格式不符"}`,
    };
  });
  const allObligations = open.flatMap((item) => rows(item?.obligations));
  const { build_id: build, trial } = candidate ?? {};
  const context = {
    build: present(build) ? build : undefined,
    project: present(trial?.project) ? trial.project : undefined,
    environment: present(trial?.environment) ? trial.environment : undefined,
    receipts,
    obligations: indexById(allObligations),
    credentialUses: countCredentialUses(entries),
    records: indexById(rows(trial?.records)),
    lockedFiles: new Map(),
    baselineIssues: new Map(),
  };
  for (const { item, drafts } of entries) {
    for (const obligation of rows(item.obligations)) {
      if (obligation?.type !== "pre_change_baseline") continue;
      const issues = [];
      const locks = checkObligation(obligation, drafts.get(obligation.id), context, issues);
      if (locks) {
        for (const [id, count] of locks) {
          context.lockedFiles.set(id, (context.lockedFiles.get(id) ?? 0) + count);
        }
      }
      context.baselineIssues.set(obligation, issues);
    }
  }

  const items = entries.map((entry) => decision(entry, context, problems));
  if (requireCandidateBinding) {
    for (const [field, expected] of [
      ["build_id", candidate?.build_id],
      ["archive_sha256", candidate?.archive?.sha256],
      ["sample_sha256", candidate?.sample?.sha256],
    ]) {
      if (!present(expected) || report?.[field] !== expected) {
        problems.push({ code: "candidate_mismatch", message: `${field} 与冻结候选不一致` });
      }
    }
  }
  const eligible = problems.length === 0 && items.every(({ verdict }) => verdict !== "failed") &&
    items.some(({ verdict }) => verdict === "passed");
  if (Object.hasOwn(report ?? {}, "passed")) {
    if (typeof report.passed !== "boolean") {
      problems.push({ code: "passed_invalid", message: "草稿汇总声明 passed 必须为布尔值" });
    } else if (report.passed !== eligible) {
      problems.push({ code: "passed_mismatch", message: "草稿汇总声明 passed 与计算结论不一致" });
    }
  }
  return { submittable: eligible && problems.length === 0, items, problems };
}

export function evaluateTrialAcceptance(input) {
  return evaluateReport(input?.candidate, input?.report, false);
}

export const handlers = {
  "domain-onboarding.trial-acceptance": (input) => {
    return evaluateReport(input?.candidate, input?.report, true);
  },
};
