// 技术探索：把分析师的 @study 问题拆成试验，派发给软件开发包的技术服务并核对回报。
import { EXPLORATION_CALLS } from "./context.mjs";

// 派发下一项试验，或汇总本题结果回送分析师。
export function explore(c) {
  const { s, produce, stop, observe, prompt, finishQuestion, transition, begin, studySummary } = c;
  const job = s.jobs.find(
    (j) =>
      !j.branch &&
      (!j.dependency ||
        s.jobs.some((k) => k.name === j.dependency && k.done && !k.error)),
  );
  if (job) {
    if (job.dependency) {
      job.input.candidate_sha256 = s.jobs.find(
        (k) => k.name === job.dependency,
      ).candidate;
      if (!job.input.candidate_sha256)
        return stop("原型缺少可复核的实验版本");
    }
    if (s.calls >= (s.call_limit ?? EXPLORATION_CALLS.default)) {
      s.quota_paused = true;
      return prompt(
        "paused",
        "本次探索额度已用完，请说明处置意见，或填写 extend_calls 追加额度（单次最多 24 次，总额不超过 " +
          EXPLORATION_CALLS.hard +
          " 次）。",
      );
    }
    const next = begin(
      job.name,
      job.input,
      "question-" + s.current.index + "-" + job.name,
    );
    job.branch = next.branch;
    s.calls++;
    return produce("sent", next.effect, "已安排技术探索", {
      activity: job.label,
    });
  }
  const pending = s.jobs.find((j) => j.branch && !j.done);
  if (pending)
    return produce(
      "observed",
      transition(pending.branch, "observe"),
      "核对技术回报",
      { activity: pending.label },
    );
  const results = studySummary();
  const unavailable = s.jobs.filter((j) => j.error);
  if (unavailable.length)
    return finishQuestion(
      JSON.stringify({
        question_id: s.current.question_id,
        model_revision: s.current.model_revision,
        results,
        unavailable: unavailable.map(({ label, error }) => ({
          label,
          error,
        })),
        action:
          "部分试验失败，不得作为通过依据。保留有效证据，修正输入后在同一问题下递增模型修订重试，或请申请人补证。",
      }),
    );
  const contradicted = results.some(
    (x) => x.conclusion === "refuted" || x.conclusion === "insufficient",
  );
  const needChoice =
    contradicted || (s.current.alternatives?.length && !s.current.confirmed);
  const record = s.studies[s.current.index];
  record.open = !!needChoice;
  if (needChoice)
    return prompt(
      "choose",
      s.current.question,
      s.current.alternatives ?? [],
      { findings: results },
    );
  return finishQuestion(
    JSON.stringify({
      question_id: s.current.question_id,
      model_revision: s.current.model_revision,
      results,
    }),
  );
}

// 校验 @study 问题并生成试验。
export function startStudy(c, raw) {
  const { input, s, prefix, awaitBindings, text, prompt, finishQuestion } = c;
  const correct = (reason) => {
    s.studyErrors = (s.studyErrors ?? 0) + 1;
    if (s.studyErrors > 2)
      return prompt(
        "paused",
        "技术问题格式多次未通过检查。请明确本次要验证的假设或补充可信样例，未完成验证前不会送审。",
      );
    return finishQuestion(
      reason +
        " 在 needs_input 顶层填写 input_kind=business_decision，仅在 summary 字符串中填入一行 @study 和合法 JSON，勿在封套之外另写任何文本或结构。",
    );
  };
  let q;
  try {
    q = JSON.parse(raw);
  } catch {
    return correct(
      "技术问题不是完整 JSON，请按当前访谈规范修正，再提交原问题。",
    );
  }
  const bounded = (x) => typeof x === "string" && x.trim() && x.length <= 512;
  const list = (x) =>
    Array.isArray(x) && x.length > 0 && x.length <= 16 && x.every(bounded);
  if (
    !bounded(q?.question_id) ||
    !bounded(q.question) ||
    !list(q.clauses) ||
    !Number.isSafeInteger(q.model_revision) ||
    q.model_revision < 1 ||
    raw.length > 10000 ||
    /"(material_id|file_id|project_id|repository|source_path|content_base64|password|token|authorization)"\s*:/i.test(
      raw,
    )
  )
    return correct(
      "技术探索只接受有限的合成案例、问题和依赖条款，请移除原始材料及内部引用。",
    );
  const { question_id, model_revision, clauses, question } = q;
  const common = { question_id, model_revision, clauses, question };
  const jobs = [];
  const add = (name, label, values, dependency) =>
    jobs.push({ name, label, input: { ...common, ...values }, dependency });
  if (
    q.examples != null &&
    (!list(q.examples) || q.examples.some((x) => x.length > 128))
  )
    return correct("请只给合成标识原文作为 examples，单项不超过 128 字符。");
  const examples = list(q.examples) ? { examples: q.examples } : {};
  if (
    list(q.constraints) &&
    Array.isArray(q.capabilities) &&
    (list(q.capabilities) || !q.capabilities.length)
  )
    add("feasibility", "核对可行性", {
      constraints: q.constraints,
      capabilities: q.capabilities,
      ...examples,
    });
  if (
    q.alternatives != null &&
    (!Array.isArray(q.alternatives) ||
      q.alternatives.length > 8 ||
      !q.alternatives.every(bounded))
  )
    return correct(
      "方案比较接受 2 至 8 个不同方案，每个方案最多 512 字符。单一假设可只做实验。",
    );
  if (q.alternatives?.length >= 2)
    add("solution-design", "比较可选方案", {
      alternatives: q.alternatives,
      constraints: list(q.constraints) ? q.constraints : clauses,
      ...examples,
    });
  if (q.cases != null) {
    if (
      !Array.isArray(q.cases) ||
      !q.cases.length ||
      q.cases.length > 32 ||
      !bounded(q.hypothesis) ||
      !["identity", "sum", "trim", "group_sum"].includes(q.transform) ||
      q.cases.some(
        (item) =>
          !item || item.input === undefined || item.expected === undefined,
      )
    )
      return correct(
        "请核对实验假设、方法及每条 input 和 expected，限 1 至 32 例。",
      );
    const modes = new Set();
    for (const { input } of q.cases) {
      if (
        q.transform === "sum" &&
        (!Array.isArray(input) ||
          input.length > 512 ||
          !input.every(Number.isFinite))
      )
        return correct("数值求和样本须为不超过 512 个有限数值的数组。");
      if (q.transform === "trim" && typeof input !== "string")
        return correct("去空白试验只接受文本。");
      if (q.transform !== "group_sum" || input?.source_lost === true)
        continue;
      if (
        !["number", "text"].includes(input?.key_type) ||
        !Array.isArray(input.rows) ||
        !input.rows.length ||
        input.rows.length > 512 ||
        input.rows.some(
          (row) =>
            !bounded(row?.key) ||
            !Number.isFinite(row.value) ||
            (input.key_type === "number" &&
              !Number.isFinite(Number(row.key))),
        )
      )
        return correct(
          "按键汇总需明确 number 或 text 的 key_type，rows 中每项 key 为原始文本，value 为数值。",
        );
      modes.add(input.key_type);
    }
    if (modes.size > 1)
      return correct(
        "同一轮只能使用一种键解释。先试风险解释，核对实际结果与业务预期，收到业务决定后另起修订独立复验。",
      );
    const trial = {
      transform: q.transform,
      cases: q.cases.map(({ input, expected }) => ({ input, expected })),
      stop_after: Math.min(
        q.cases.length,
        Math.max(1, Math.trunc(q.stop_after) || q.cases.length),
      ),
    };
    add("prototype", "隔离复现实验", { ...trial, hypothesis: q.hypothesis });
    add("verification", "独立复验原型", trial, "prototype");
  }
  if (!jobs.length)
    return correct(
      "当前依据不需要可执行试验，直接核对业务含义或说明待验证的假设。",
    );
  s.studyErrors = 0;
  const services = jobs.map((job) => prefix + job.name);
  if (services.some((name) => !s.bindings.includes(name)))
    return awaitBindings(services, "等待运营方补充技术探索授权范围");
  let index = s.studies.findIndex((row) => row.question_id === question_id);
  const previous = s.studies[index];
  const fingerprint = JSON.stringify(
    jobs.map(({ input: { model_revision, ...basis } }) => basis),
  );
  if (
    previous &&
    (previous.model_revision >= model_revision ||
      previous.fingerprint === fingerprint)
  )
    return prompt(
      "paused",
      "该问题已有相同或更新的实验依据，未重复派发。请提供新的事实，或明确保留哪种已知限制。",
      previous.options ?? [],
    );
  if (index === -1) index = s.studies.length;
  s.studies[index] = {
    ...common,
    open: true,
    fingerprint,
    options: q.alternatives,
  };
  s.model_revision = Math.max(model_revision, s.model_revision);
  s.changes = [...(s.changes ?? []), ...clauses].slice(-12);
  s.jobs = jobs;
  s.current = {
    ...common,
    index,
    alternatives: q.alternatives,
    confirmed: !!previous?.answer,
  };
  return explore(c);
}

// 阶段 response / choose / paused：申请人的答复。
export function answer(c) {
  const { receipt, s, stop, finishQuestion, studySummary } = c;
  const note = receipt.answer.input;
  if (
    s.phase === "paused" &&
    s.quota_paused &&
    receipt.answer.extend_calls
  ) {
    const limit = s.call_limit ?? EXPLORATION_CALLS.default;
    if (limit >= EXPLORATION_CALLS.hard)
      return stop("探索额度已达平台上限，不能再追加");
    s.call_limit = Math.min(
      EXPLORATION_CALLS.hard,
      limit + receipt.answer.extend_calls,
    );
    s.quota_paused = false;
    return explore(c);
  }
  s.quota_paused = false;
  if (s.phase === "choose") {
    const current = s.studies[s.current.index];
    current.answer = note;
    current.open = studySummary().some((x) =>
      ["insufficient", "refuted"].includes(x.conclusion),
    );
    return finishQuestion(
      JSON.stringify({
        question_id: current.question_id,
        model_revision: current.model_revision,
        results: studySummary(),
        decision: note,
        retest_required: current.open,
      }),
      receipt.files?.map((f) => f.file_id),
    );
  }
  return finishQuestion(
    note,
    receipt.files?.map((f) => f.file_id),
  );
}

// 阶段 observed：试验分支的回报。
export function observed(c) {
  const { receipt, s, prefix, produce, stop, wait, transition, mark, same } = c;
  const job = s.jobs.find((j) => same(j.branch ?? {}, receipt));
  if (!job || job.done) return stop("试验分支修订已变化");
  mark(job.branch, receipt.status);
  if (["cancelled", "failed"].includes(receipt.status)) {
    job.done = true;
    job.error = receipt.error_code || receipt.status;
    return explore(c);
  }
  if (receipt.status !== "completed")
    return produce(
      "retryStudy",
      { kind: "wait", until: "workflow", seconds: 60 },
      "正在独立核查技术问题",
    );
  const value = receipt.result;
  if (
    value.question_id !== s.current.question_id ||
    value.model_revision !== s.current.model_revision ||
    JSON.stringify(value.clauses) !== JSON.stringify(s.current.clauses) ||
    value.service !== prefix + job.name ||
    (job.input.cases && value.cleanup?.status !== "released")
  )
    return stop("试验回报依据或清理状态不一致");
  return produce(
    "studied",
    transition(job.branch, "adopt"),
    "按问题修订接收技术回报",
  );
}

// 阶段 studied：已采纳的技术回报。
export function studied(c) {
  const { receipt, s, mark, same } = c;
  const job = s.jobs.find((j) => same(j.branch ?? {}, receipt));
  const r = receipt.result;
  job.done = true;
  job.candidate = r.candidate_sha256;
  s.findings.push({
    question_id: r.question_id,
    model_revision: r.model_revision,
    activity: job.label,
    conclusion: r.conclusion,
    evidence: r.evidence,
    findings: r.findings,
    limitations: r.limitations,
    cases: r.cases,
    cleanup: r.cleanup,
  });
  mark(job.branch, "adopted");
  return explore(c);
}
