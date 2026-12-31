// 试装验收判定器（Task 9ff13f78-a08e-5daa-b594-cf1b66be25bc / trial-evidence-contract）
//
// 两个纯函数，只依据已签条款文本与候选内记录判定，不做任何外部调用：
//   classifyOpenItem(item) => "trial_verifiable" | "first_order"
//   evaluateTrialAcceptance({ candidate, report }) =>
//     { submittable, items: [{ id, classification, verdict, error? }], problems: [{ code, message }] }
//
// 判定规则全部为通用取证、分类、自检与退回职责，不含业务序号/版本/报表字面量：
// - receipts 与 candidate.evidence.receipts 的 id 集合相等（事后伪造的回执被拒）。
// - opinions 对 candidate.evidence.open 的每个 id 各写一条，evidence 非空。
// - verdict=not_reviewed 必须携带 defer{reason, first_order_check}，且 evidence 注明首单核验内容。
// - not_reviewed 只允许出现在 first_order 条款上；trial_verifiable 条款延期一律判 failed。
// - passed 必须有候选内真实记录覆盖签署条款要求的证据类别：
//     改码前/基线 => pre_change_baseline（缺证退回研发岗：研发核查原始记录）
//     版本切换/回退/往返 => version_roundtrip（缺证退回授权运维岗：授权运维隔离试装取证）
//     回读 => readback（缺证退回授权运维岗：授权运维隔离试装取证）

/** 依据签署条款文本分类：条款约定的事实只有正式首单才产生 => first_order，其余默认 trial_verifiable。 */
export function classifyOpenItem(item) {
  const text = String((item && item.text) || "");
  if (/正式首单/.test(text) || /试点人\s*交互/.test(text)) return "first_order";
  return "trial_verifiable";
}

const EMPTY_ERROR = () => ({
  item: "",
  clause: "",
  evidence_gap: "",
  role: "",
  return_step: "",
  recheck: "",
});

/** 依据条款文本归类责任岗：改码前基线记录缺证退研发岗；版本轨迹与回读取件缺证退授权运维岗。 */
function ownerOf(text) {
  if (/改码前|基线/.test(text)) return { role: "研发岗", return_step: "研发核查原始记录" };
  if (/回读/.test(text) || (/版本/.test(text) && /切换|回退|往返/.test(text))) {
    return { role: "授权运维岗", return_step: "授权运维隔离试装取证" };
  }
  return { role: "授权运维岗", return_step: "授权运维隔离试装取证" };
}

function failedError(item, gap, extraGap) {
  const owner = ownerOf(item.text);
  const gapText = [gap, extraGap].filter(Boolean).join("；");
  return {
    item: String(item.id || ""),
    clause: String(item.text || ""),
    evidence_gap: gapText,
    role: owner.role,
    return_step: owner.return_step,
    recheck: `责任岗补齐并绑定本候选的对应试装记录后，重新独立验收；补齐且符合签署要求后通过，仍缺证再次 failed`,
  };
}

/** 条款要求的证据类别（通用，依据条款文本，不依据事项编号）。 */
function requiredKinds(text) {
  const kinds = [];
  if (/改码前|基线/.test(text)) kinds.push("pre_change_baseline");
  if ((/版本/.test(text) && /切换|回退|往返/.test(text)) || (/依次/.test(text) && /序号/.test(text)) || /→/.test(text)) {
    kinds.push("version_roundtrip");
  }
  if (/回读/.test(text)) kinds.push("readback");
  return kinds;
}

/** 校验一个 passed 意见是否被候选内真实记录支持；返回 [失败类别, gap 文案] 或 null。 */
function checkPassedEvidence(item, ctx) {
  const { project, records, baselineIds } = ctx;
  for (const kind of requiredKinds(item.text)) {
    const mine = records.filter((r) => r.kind === kind);
    if (mine.length === 0) {
      const label =
        kind === "pre_change_baseline"
          ? "缺少改码前基线记录"
          : kind === "version_roundtrip"
            ? "缺少版本切换/回退轨迹记录"
            : "缺少按原文件 ID 的回读比对记录";
      const extra =
        kind === "readback" && records.some(
          (r) => r.kind !== "readback" && r.kind !== "pre_change_baseline" && r.kind !== "version_roundtrip",
        )
          ? "替代说明不构成回读比对证据"
          : "";
      return [kind, label, extra];
    }
    if (kind === "version_roundtrip") {
      const seqs = mine.map((r) => r.sequence).filter((s) => typeof s === "number").sort((a, b) => a - b);
      const continuous = seqs.length > 0 && seqs.every((s, i) => s === i + 1);
      if (!continuous) return [kind, "版本往返记录序号不连续", ""];
    }
    if (kind === "readback") {
      for (const r of mine) {
        if (project && r.project && r.project !== project) return [kind, "回读记录的项目与候选隔离试装项目不一致", ""];
        if (r.source_id != null && !baselineIds.has(r.source_id)) return [kind, "回读未按原始基线记录的原文件 ID 取件", ""];
        if (r.match === false) {
          const diffs = Array.isArray(r.diffs) && r.diffs.length ? `（${r.diffs.join("、")}）` : "";
          return [kind, `回读比对不符${diffs}`, ""];
        }
      }
    }
    if (kind === "pre_change_baseline") {
      for (const r of mine) {
        if (project && r.project && r.project !== project) return [kind, "基线记录的项目与候选隔离试装项目不一致", ""];
      }
    }
  }
  return null;
}

export function evaluateTrialAcceptance({ candidate, report } = {}) {
  const evidence = (candidate && candidate.evidence) || {};
  const open = Array.isArray(evidence.open) ? evidence.open : [];
  const receiptIds = (Array.isArray(evidence.receipts) ? evidence.receipts : [])
    .map((r) => (typeof r === "string" ? r : r && r.id))
    .filter(Boolean);
  const opinions = Array.isArray(report && report.opinions) ? report.opinions : [];
  const reportReceipts = Array.isArray(report && report.receipts) ? report.receipts : [];

  const problems = [];
  const items = [];
  let passedCount = 0;

  // receipts 集合相等：事后伪造的回执被拒。
  const reportSet = new Set(reportReceipts);
  const candidateSet = new Set(receiptIds);
  const mismatch =
    reportReceipts.length !== receiptIds.length ||
    reportReceipts.some((id) => !candidateSet.has(id)) ||
    receiptIds.some((id) => !reportSet.has(id));
  if (mismatch) {
    problems.push({
      code: "receipts_mismatch",
      message: "receipts 必须与 candidate.evidence.receipts 的全部 id 集合相等；引用候选之外的回执（事后生成的记录冒充）被拒收",
    });
  }

  // coverage：opinions 对 open 的每个 id 各写一条，不遗漏也不多写。
  const byId = new Map();
  for (const op of opinions) {
    if (op && op.id != null) byId.set(op.id, op);
  }
  const openIds = open.map((i) => i.id);
  const missing = openIds.filter((id) => !byId.has(id));
  const extra = [...byId.keys()].filter((id) => !openIds.includes(id));
  if (missing.length || extra.length || opinions.length !== openIds.length) {
    problems.push({
      code: "coverage",
      message: `opinions 必须对 candidate.evidence.open 的每个 id 各写一条，不遗漏也不多写${missing.length ? `；缺少：${missing.join("、")}` : ""}${extra.length ? `；多写：${extra.join("、")}` : ""}`,
    });
  }

  const trialRecords = ((candidate.trial || {}).records) || [];
  const recordIds = new Set(trialRecords.map((r) => r.id).filter(Boolean));
  const knownIds = new Set([...candidateSet, ...recordIds]);
  const project = (candidate.trial || {}).project || "";
  const ctx = {
    project,
    records: trialRecords,
    baselineIds: new Set(
      trialRecords
        .filter((r) => r.kind === "pre_change_baseline")
        .flatMap((r) => ((r.files || []).map((f) => f.id)).filter(Boolean)),
    ),
  };

  for (const item of open) {
    const classification = classifyOpenItem(item);
    const op = byId.get(item.id);
    let verdict = "failed";
    let error = null;

    if (!op) {
      verdict = "failed";
      error = failedError(item, "缺少对这一已签事项的逐项验收意见");
    } else if (op.verdict === "not_reviewed") {
      const defer = op.defer;
      const deferOk =
        defer && typeof defer === "object" &&
        typeof defer.reason === "string" && defer.reason.length > 0 &&
        typeof defer.first_order_check === "string" && defer.first_order_check.length > 0;
      const evidenceMentionsCheck =
        typeof op.evidence === "string" && deferOk &&
        op.evidence.includes(defer.first_order_check);
      if (classification !== "first_order") {
        verdict = "failed";
        error = failedError(
          item,
          "试装即可取证的已签事项被写成 not_reviewed；该条款的事实可在隔离试装以合成样例产生，不允许挂靠首单延期",
        );
      } else if (!deferOk || !evidenceMentionsCheck) {
        verdict = "not_reviewed";
        problems.push({
          code: "defer_required",
          message: `not_reviewed 必须携带 defer（reason 依赖理由、first_order_check 首单核验内容），且 evidence 注明首单核验内容${deferOk ? "；本条 evidence 未注明首单核验内容，交接链路只复制 evidence，不得丢信息" : ""}`,
        });
      } else {
        verdict = "not_reviewed";
      }
    } else if (op.verdict === "passed") {
      const ev = String(op.evidence || "");
      for (const id of ev.match(/(?:ev|rcpt)-[\w-]+/g) || []) {
        if (!knownIds.has(id)) {
          problems.push({
            code: "unbound_evidence",
            message: `意见引用的 ${id} 不在候选的回执或试装记录内，证据未关联本候选`,
          });
        }
      }
      const bad = checkPassedEvidence(item, ctx);
      if (bad) {
        verdict = "failed";
        error = failedError(item, bad[1], bad[2]);
      } else if (!ev.trim()) {
        verdict = "failed";
        error = failedError(item, "passed 意见未写明依据的回执或试装记录");
      } else {
        verdict = "passed";
        passedCount += 1;
      }
    } else if (op.verdict === "failed") {
      verdict = "failed";
      const gap = String(op.evidence || "").trim();
      error = failedError(item, gap || "存在与已签条款不符的反证");
    } else {
      verdict = "failed";
      error = failedError(item, "意见缺少可判定的 verdict");
    }

    const entry = { id: item.id, classification, verdict };
    if (error) entry.error = error;
    items.push(entry);
  }

  const failedCount = items.filter((i) => i.verdict === "failed").length;
  const submittable = problems.length === 0 && failedCount === 0 && passedCount > 0;
  return { submittable, items, problems };
}
