// 试装验收判定器（Task 9ff13f78-a08e-5daa-b594-cf1b66be25bc / trial-evidence-contract；
// Task a2474306-f4e0-5037-bbd6-17ee7a3b271b / repair-trial-evidence-validation 修正判定规则）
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
// - passed 必须有候选内真实记录覆盖签署条款要求的证据类别，且证据逐项绑定本候选：
//     改码前/基线 => pre_change_baseline（缺证或时点/来源/候选关联不符，退研发岗：研发核查原始记录）
//     版本切换/回退/往返 => version_roundtrip（缺证或轨迹/序号/项目/候选关联不符，退授权运维岗：授权运维隔离试装取证）
//     回读 => readback（缺证或缺 source_id/比较结果/对照维度/重复取件/项目或候选关联不符，退授权运维岗）
// - passed 意见必须能追溯到候选内相应记录（evidence 引用回执/试装记录 id），
//   其声称的回读覆盖范围（按原文件 ID）须由候选内记录支持；“已核对”等自述性文字不构成证据。
// - 混合条款分别核对：first_order 条款携带 defer 时仍须逐项核对其中试装可取证的义务。
// - 多类缺证并存时按缺证类别分派责任岗，各岗的退回步骤与复验要求逐一写明。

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

/** 责任岗（通用）：改码前基线记录缺证退研发岗；版本轨迹与回读取件缺证退授权运维岗。 */
const DEV = { role: "研发岗", return_step: "研发核查原始记录" };
const OPS = { role: "授权运维岗", return_step: "授权运维隔离试装取证" };
const KIND_OWNER = {
  pre_change_baseline: DEV,
  version_roundtrip: OPS,
  readback: OPS,
};
const KIND_LABEL = {
  pre_change_baseline: "改码前基线记录",
  version_roundtrip: "版本切换/回退轨迹记录",
  readback: "按原文件 ID 的回读比对记录",
};

/** 非证据类缺口（缺意见、非法延期、缺 verdict）的责任岗：依据条款文本归类。 */
function ownerOf(text) {
  if (/改码前|基线/.test(text)) return DEV;
  if (/回读/.test(text) || (/版本/.test(text) && /切换|回退|往返/.test(text))) return OPS;
  return OPS;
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

/** 多类缺证并存：按缺证类别逐条写明缺口与责任岗，各岗退回步骤与复验要求合并呈现。 */
function combinedError(item, issues) {
  const roles = [...new Set(issues.map((i) => i.owner.role))];
  const steps = [...new Set(issues.map((i) => i.owner.return_step))];
  return {
    item: String(item.id || ""),
    clause: String(item.text || ""),
    evidence_gap: issues.map((i) => i.gap).join("；"),
    role: roles.join("、"),
    return_step: steps.join("；"),
    recheck: `责任岗分别补齐并绑定本候选的对应试装记录后，重新独立验收；补齐且符合签署要求后通过，仍缺证再次 failed`,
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

/** 条款文本中的版本箭头链（如 v1→v2→v1）；无箭头链时返回 null。 */
function chainFromText(text) {
  const m = String(text).match(/[A-Za-z0-9]+(?:→[A-Za-z0-9]+)+/);
  return m ? m[0].split("→") : null;
}

/** 条款点名的对照维度（“核对名称、摘要和列数”）；未点名时为空。 */
function dimsFromText(text) {
  const m = String(text).match(/核对([^。；;\n]*)/);
  if (!m) return [];
  return m[1].split(/[、，,和与]/).map((s) => s.trim()).filter(Boolean);
}

/** 意见声称的回读覆盖范围（“回读第 1、2 号”）；未声称时为空。 */
function claimedNums(evidence) {
  const out = [];
  for (const m of String(evidence || "").matchAll(/第\s*([0-9]+(?:\s*[、，,]\s*[0-9]+)*)\s*号/g)) {
    for (const piece of m[1].split(/[、，,]/)) {
      const n = Number.parseInt(piece.trim(), 10);
      if (Number.isFinite(n)) out.push(n);
    }
  }
  return out;
}

/** 校验一个 passed 意见是否被候选内真实记录逐项支持；返回缺口清单 [{ gap, owner }]。 */
function checkPassedEvidence(item, ctx, evidence) {
  const { project, buildId, records, baselineIds } = ctx;
  const issues = [];
  for (const kind of requiredKinds(item.text)) {
    const owner = KIND_OWNER[kind];
    const label = KIND_LABEL[kind];
    const mine = records.filter((r) => r.kind === kind);
    if (mine.length === 0) {
      const extra =
        records.some((r) => r.kind !== "pre_change_baseline" && r.kind !== "version_roundtrip" && r.kind !== "readback")
          ? `替代说明不构成${label}证据`
          : "";
      issues.push({ gap: [`缺少${label}`, extra].filter(Boolean).join("；"), owner });
      continue;
    }
    for (const r of mine) {
      // 候选绑定：证据记录必须关联本候选，未绑定或绑定其他候选一律不作为本候选证据。
      if (r.candidate !== buildId) {
        issues.push({ gap: `${label}记录未绑定本候选（缺失候选关联或指向其他候选）`, owner });
        break;
      }
      // 项目一致性：证据记录必须产生于候选的隔离试装项目。
      if (project && r.project && r.project !== project) {
        issues.push({ gap: `${label}记录的项目与候选隔离试装项目不一致`, owner });
        break;
      }
      if (kind === "pre_change_baseline") {
        // 时点：非改码前生成的事后记录不得冒充改码前核对。
        if (r.timing !== "before_change") {
          issues.push({
            gap: "改码前基线记录的生成时点不符（事后生成的基线检查不得冒充改码前记录）",
            owner,
          });
          break;
        }
        // 来源：必须来自可信原件，替换来源不被接受。
        if (r.source !== "original") {
          issues.push({ gap: "改码前基线记录的来源不符（未使用可信原件）", owner });
          break;
        }
      }
      if (kind === "version_roundtrip") {
        const seqs = mine.map((r2) => r2.sequence).filter((s) => typeof s === "number").sort((a, b) => a - b);
        const continuous = seqs.length > 0 && seqs.every((s, i) => s === i + 1);
        if (!continuous) {
          issues.push({ gap: "版本往返记录序号不连续", owner });
          break;
        }
        const chain = chainFromText(item.text);
        if (chain) {
          const sorted = [...mine].sort((a, b) => (a.sequence ?? 0) - (b.sequence ?? 0));
          const versions = sorted.map((r2) => r2.version);
          const chainOk = versions.length === chain.length && versions.every((v, i) => v === chain[i]);
          if (!chainOk) {
            issues.push({ gap: `版本往返轨迹与已签条款的版本箭头链不一致（条款要求 ${chain.join("→")}）`, owner });
            break;
          }
        }
        break;
      }
      if (kind === "readback") {
        if (r.source_id == null) {
          issues.push({ gap: "回读记录缺少按原文件 ID 的取件来源（source_id）", owner });
          break;
        }
        if (!baselineIds.has(r.source_id)) {
          issues.push({ gap: `回读取件未按原始基线记录锁定的原文件 ID 进行（${r.source_id} 不在基线锁定原件内）`, owner });
          break;
        }
        if (typeof r.match !== "boolean") {
          issues.push({ gap: "回读记录缺少与原始记录的比较结果（match）", owner });
          break;
        }
        if (r.match === false) {
          const diffs = Array.isArray(r.diffs) && r.diffs.length ? `（${r.diffs.join("、")}）` : "";
          issues.push({ gap: `回读比对不符${diffs}`, owner });
          break;
        }
        const dims = dimsFromText(item.text);
        if (dims.length > 0) {
          const compared = Array.isArray(r.compared) ? r.compared : [];
          const missing = dims.filter((d) => !compared.includes(d));
          if (missing.length > 0) {
            issues.push({ gap: `回读比对未覆盖签署要求逐份对照的维度（缺：${missing.join("、")}）`, owner });
            break;
          }
        }
      }
    }
    if (kind === "readback" && !issues.some((i) => KIND_OWNER.readback === i.owner)) {
      // 覆盖范围：意见声称按原文件 ID 回读的目标必须都有对应的候选内记录，且同一原文件不得重复取件。
      const sourceIds = mine.map((r) => r.source_id).filter(Boolean);
      const duplicated = sourceIds.some((id, i) => sourceIds.indexOf(id) !== i);
      if (duplicated) {
        issues.push({ gap: "同一原文件被重复取件，签署要求的逐份回读未按原文件 ID 一一对应", owner });
      } else {
        const targets = claimedNums(evidence)
          .map((n) => `orig-${n}`)
          .filter((id) => baselineIds.has(id));
        const missingTargets = targets.filter((id) => !sourceIds.includes(id));
        if (missingTargets.length > 0) {
          issues.push({
            gap: `意见声称的回读覆盖范围缺少候选内记录支持（${missingTargets.join("、")} 未按原文件 ID 回读取件）`,
            owner,
          });
        }
      }
    }
  }
  return issues;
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
  const buildId = (candidate && candidate.build_id) || "";
  const ctx = {
    project,
    buildId,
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
      } else {
        // 混合条款分别核对：即使整条延期，其中试装可取证的义务仍须逐项核对证据。
        const issues = checkPassedEvidence(item, ctx, op.evidence);
        if (issues.length > 0) {
          verdict = "failed";
          error = issues.length > 1 ? combinedError(item, issues) : failedError(item, issues[0].gap);
          if (issues.length === 1) {
            error.role = issues[0].owner.role;
            error.return_step = issues[0].owner.return_step;
          }
        } else if (!deferOk || !evidenceMentionsCheck) {
          verdict = "not_reviewed";
          problems.push({
            code: "defer_required",
            message: `not_reviewed 必须携带 defer（reason 依赖理由、first_order_check 首单核验内容），且 evidence 注明首单核验内容${deferOk ? "；本条 evidence 未注明首单核验内容，交接链路只复制 evidence，不得丢信息" : ""}`,
          });
        } else {
          verdict = "not_reviewed";
        }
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
      const issues = checkPassedEvidence(item, ctx, ev);
      const traceable = (ev.match(/(?:ev|rcpt)-[\w-]+/g) || []).some((id) => knownIds.has(id));
      if (!traceable) {
        issues.unshift({
          gap: "passed 意见未能追溯到候选内的回执或试装记录（自述性文字不构成证据）",
          owner: ownerOf(item.text),
        });
      }
      if (issues.length > 0) {
        verdict = "failed";
        error = issues.length > 1 ? combinedError(item, issues) : failedError(item, issues[0].gap);
        if (issues.length === 1) {
          error.role = issues[0].owner.role;
          error.return_step = issues[0].owner.return_step;
        }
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
