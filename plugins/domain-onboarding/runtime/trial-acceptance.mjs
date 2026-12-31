// The caller supplies the frozen candidate. The report can reference records, but cannot
// supply them. Clause and opinion prose are carried for review and never parsed for facts.
const DEV = { role: "研发岗", step: "研发核查原始记录" };
const OPS = { role: "授权运维岗", step: "授权运维隔离试装取证" };
const REVIEW = { role: "独立验收岗", step: "独立验收复核签署义务清单" };
const owners = new Map([
  ["pre_change_baseline", DEV],
  ["version_roundtrip", OPS],
  ["readback", OPS],
  ["pre_launch_isolation", OPS],
  ["first_order", REVIEW],
]);

const rows = (value) => Array.isArray(value) ? value : [];
const present = (value) => typeof value === "string" && value.trim().length > 0;
const distinctTexts = (list) => Array.isArray(list) && list.length > 0 &&
  list.every(present) && new Set(list).size === list.length;

function indexById(entries) {
  const index = new Map();
  for (const entry of entries) {
    if (present(entry?.id)) index.set(entry.id, index.has(entry.id) ? null : entry);
  }
  return index;
}

function boundToCandidate(record, context) {
  return present(context.project) && present(context.build) &&
    record.project === context.project && record.candidate === context.build;
}

function originalBaseline(record) {
  return record.source === "original" && record.timing === "before_change";
}

function evaluateTrajectory(obligation, records, gap) {
  const { chain, sequences } = obligation;
  if (!Array.isArray(chain) || chain.length === 0 || !chain.every(present) ||
      !Array.isArray(sequences) || sequences.length !== chain.length ||
      !sequences.every((n, i) => Number.isSafeInteger(n) && n > 0 &&
        (i === 0 || n === sequences[i - 1] + 1))) {
    gap("版本链与连续序号清单缺失或不符");
    return;
  }
  const expected = new Map(sequences.map((sequence, i) => [sequence, chain[i]]));
  for (const { id, sequence, version } of records) {
    if (!expected.has(sequence) || expected.get(sequence) !== version) {
      gap(`轨迹 ${id} 的版本或序号不符合清单（序号 ${sequence}）`);
      continue;
    }
    expected.delete(sequence);
  }
  for (const [sequence, version] of expected) gap(`缺少序号 ${sequence} 的版本轨迹 ${version}`);
}

function evaluateReadbacks(obligation, records, context, gap) {
  if (!distinctTexts(obligation.source_ids) || !distinctTexts(obligation.dimensions)) {
    gap("原件 ID 或比对维度清单缺失、重复或不符");
    return;
  }
  const expected = new Set(obligation.source_ids);
  const matched = new Set();
  for (const record of records) {
    const source = record.source_id;
    if (!expected.has(source)) {
      gap(`回读 ${record.id} 的原件 ID ${source ?? "缺失"} 不在签署范围内`);
      continue;
    }
    if (matched.has(source)) gap(`原件 ${source} 有重复回读`);
    matched.add(source);
    const compared = new Set(rows(record.compared));
    const missing = obligation.dimensions.filter((dimension) => !compared.has(dimension));
    if (missing.length) gap(`原件 ${source} 缺少比对维度 ${missing.join("、")}`);
    const { diffs } = record;
    if (Object.hasOwn(record, "diffs") && (!Array.isArray(diffs) || !diffs.every(present))) {
      gap(`原件 ${source} 的回读 ${record.id} 中 diffs 格式不符，应为非空白字符串数组`);
    } else if (record.match !== true || diffs?.length) {
      const differences = diffs ?? [];
      gap(`原件 ${source} 的比对结果不符${differences.length ? `（${differences.join("、")}）` : ""}`);
    }
  }
  for (const source of expected) {
    if (context.lockedFiles.get(source) !== 1) gap(`原件 ${source} 缺少唯一可信的锁定记录`);
    if (!matched.has(source)) gap(`缺少按原件 ID ${source} 的回读`);
  }
}

function checkObligation(obligation, context, issues) {
  const owner = owners.get(obligation?.type) ?? REVIEW;
  const obligationId = present(obligation?.id) ? obligation.id : null;
  const gap = (message) => issues.push({
    owner,
    obligationId,
    message: `${obligationId ?? "未标识义务"}：${message}`,
  });
  if (!present(obligation?.id) || context.obligations.get(obligation.id) !== obligation) {
    gap("义务 ID 缺失或重复");
  }
  if (!owners.has(obligation?.type)) {
    gap("未知义务类型");
    return;
  }

  if (obligation.type === "first_order") {
    if (!present(obligation.owner) || !present(obligation.reason) ||
        !present(obligation.first_order_check) || Object.hasOwn(obligation, "credentials")) {
      gap("首单义务须具备责任人、依赖理由及逐项核验内容");
    }
    return;
  }
  if (obligation.owner !== owner.role) gap(`责任岗应为${owner.role}`);

  if (!distinctTexts(obligation.credentials)) gap("缺少唯一、明确的现场凭据引用");
  const records = [];
  for (const id of new Set(rows(obligation.credentials).filter(present))) {
    const record = context.records.get(id);
    if (!record || context.receipts.has(id)) {
      gap(`缺少可唯一识别的现场凭据 ${id}`);
    } else if (context.credentialUses.get(id) !== 1) {
      gap(`现场凭据 ${id} 被其他义务重复引用`);
    } else if (record.kind !== obligation.type) {
      gap(`凭据 ${id} 类型不符，应为 ${obligation.type}`);
    } else if (!boundToCandidate(record, context)) {
      gap(`凭据 ${id} 的隔离项目或候选关联不符`);
    } else {
      records.push(record);
    }
  }

  switch (obligation.type) {
    case "pre_change_baseline":
      for (const record of records) {
        if (!originalBaseline(record)) gap(`基线凭据 ${record.id} 的原始来源或改码前时点不符`);
      }
      break;
    case "version_roundtrip":
      evaluateTrajectory(obligation, records, gap);
      break;
    case "readback":
      evaluateReadbacks(obligation, records, context, gap);
      break;
    case "pre_launch_isolation":
      for (const record of records) {
        if (record.source !== "original") {
          gap(`隔离凭据 ${record.id} 的原始来源缺失或不符`);
        }
        if (!obligationId || record.obligation_id !== obligationId) {
          gap(`隔离凭据 ${record.id} 的业务核验项关联缺失或不符`);
        }
        if (record.result === "failed") {
          gap(`隔离凭据 ${record.id} 的执行结果为失败`);
        } else if (record.result !== "passed") {
          gap(`隔离凭据 ${record.id} 缺少明确的通过结果`);
        }
      }
      break;
  }
}

function decision(item, opinion, context, problems) {
  const issues = [];
  const obligations = rows(opinion?.obligations);
  if (!obligations.length) issues.push({ owner: REVIEW, message: "缺少非空的签署义务清单" });
  if (!present(opinion?.evidence)) issues.push({ owner: REVIEW, message: "缺少逐项验收说明" });
  for (const obligation of obligations) checkObligation(obligation, context, issues);

  const firstOrder = obligations.filter((obligation) => obligation?.type === "first_order");
  const classification = firstOrder.length ? "first_order" : "trial_verifiable";
  const verdict = firstOrder.length ? "not_reviewed" : "passed";
  const { defer } = opinion ?? {};
  if (verdict === "not_reviewed" && (!present(defer?.reason) || !present(defer?.first_order_check))) {
    const message = "首单延期须携带 defer.reason 和 defer.first_order_check";
    problems.push({ code: "defer_required", message: `${item.id}：${message}` });
    issues.push({ owner: REVIEW, message });
  }
  if (verdict === "passed" && defer !== undefined) {
    issues.push({ owner: REVIEW, message: "此项没有正式首单义务，不能延期" });
  }
  if (!issues.length && opinion.verdict !== verdict) {
    issues.push({ owner: REVIEW, message: `申报结论 ${opinion.verdict} 与判定结论 ${verdict} 不一致` });
  }
  const entry = { id: item.id, classification, verdict };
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
        item: item.id,
        clause: item.text,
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

export function evaluateTrialAcceptance({ candidate, report } = {}) {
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

  const allObligations = opinions.flatMap((opinion) => rows(opinion?.obligations));
  const credentialUses = new Map();
  for (const obligation of allObligations) {
    for (const id of new Set(rows(obligation?.credentials))) {
      credentialUses.set(id, (credentialUses.get(id) ?? 0) + 1);
    }
  }
  const context = {
    build: candidate?.build_id,
    project: candidate?.trial?.project,
    receipts,
    obligations: indexById(allObligations),
    credentialUses,
    records: indexById(rows(candidate?.trial?.records)),
    lockedFiles: new Map(),
  };
  for (const record of context.records.values()) {
    if (record?.kind !== "pre_change_baseline" || receipts.has(record.id) ||
        !originalBaseline(record) || !boundToCandidate(record, context)) continue;
    for (const file of rows(record.files)) {
      if (present(file?.id)) context.lockedFiles.set(file.id, (context.lockedFiles.get(file.id) ?? 0) + 1);
    }
  }

  const items = open.filter((item) => present(item?.id) && present(item.text))
    .map((item) => decision(item, opinionIndex.get(item.id), context, problems));
  const submittable = problems.length === 0 && items.every(({ verdict }) => verdict !== "failed") &&
    items.some(({ verdict }) => verdict === "passed");
  return { submittable, items, problems };
}

export const handlers = {
  "domain-onboarding.trial-acceptance": (input) => {
    const result = evaluateTrialAcceptance(input);
    const { candidate, report } = input;
    for (const [field, expected] of [
      ["build_id", candidate.build_id],
      ["archive_sha256", candidate.archive?.sha256],
      ["sample_sha256", candidate.sample?.sha256],
    ]) {
      if (!present(expected) || report[field] !== expected) {
        result.problems.push({ code: "candidate_mismatch", message: `${field} 与冻结候选不一致` });
        result.submittable = false;
      }
    }
    return result;
  },
};
