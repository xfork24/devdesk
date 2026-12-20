// Service callbacks run without a page or a browser session. This receipt
// describes one approved milestone. Other decisions stay with their workflow.
function intake({ input, files, receipt, state, request_id }) {
  const business = (operation, fields = {}) => ({
    kind: "business",
    operation,
    ...fields,
  });
  const advance = (phase, effect, stage) => ({
    state: { phase },
    effect,
    progress: { stage, title: input.title },
  });
  if (!state) {
    const question = "请说明输入来源、产物、授权边界和独立验收方法。";
    return advance(
      "create",
      {
        kind: "interaction",
        role: "reviewer",
        actions: ["confirm"],
        data: { title: input.title, request: input.request, question },
        schema: {
          type: "object",
          required: ["clarification"],
          additionalProperties: false,
          properties: {
            clarification: { type: "string", pattern: "\\S", maxLength: 1600 },
          },
        },
      },
      "核对范围",
    );
  }
  if (state.phase === "create") {
    if (input.target_digest)
      return {
        state: {
          phase: "baseline",
          clarification: receipt.answer.clarification,
        },
        effect: business("inspectBaseline"),
        progress: { stage: "核对既有包与本次增量", title: input.title },
      };
  }
  if (state.phase === "create" || state.phase === "baseline") {
    const materials = files.map(({ file_id, ...ref }) => ref);
    const clarification = state.clarification ?? receipt.answer.clarification;
    const baseline = input.target_digest ? receipt : undefined;
    if (
      baseline &&
      (baseline.digest !== input.target_digest ||
        baseline.businesses?.some((row) => row.id === input.business))
    )
      return advance(
        "end",
        { kind: "fail", message: "原包已变化或新增业务标识已存在，请重新提交" },
        "基线不匹配",
      );
    const contract = [
      "H1 分别确认 L2 服务与 L3 体验。定义须说明输入、用途和授权、过程文件、输出及其逐项质量依据、补问、签署、取消和已发生影响的核对规则。",
      "拟采用的 L3 形态为 " +
        ({
          external: "外部前端",
          internal: "内部验证",
          workbench: "生产工作台",
          headless: "无自带界面",
        }[input.frontend] ?? "由分析师向用户核实") +
        "。",
      "拟采用的交付模式为 " +
        (input.delivery_modes?.join("、") ?? "由分析师向用户核实") +
        "。H1 不授权研发委托或上线。",
    ].join("\n");
    const data = {
      ...(input.repository_request && {
        repository_request: input.repository_request,
      }),
      title: input.title,
      request: input.request + "\n补充说明\n" + clarification + "\n" + contract,
      materials,
      ...(baseline ? { baseline, business: input.business } : {}),
    };
    return advance("launch", business("receive", { data }), "登记接入事项");
  }
  if (state.phase === "launch") {
    if (receipt.entity_id !== request_id || receipt.revision !== 1)
      throw Error("接单回执不一致");
    return advance("started", business("launch"), "按项目配置启动");
  }
  if (state.phase === "started") {
    const execution_id = receipt.execution_id;
    if (!execution_id || receipt.entity_id !== request_id)
      throw Error("启动回执不一致");
    return {
      state: { phase: "poll", execution_id },
      effect: business("link", {
        execution_id,
        data: { matter: request_id, execution: execution_id },
      }),
    };
  }
  const poll = () => ({
    state: { phase: "inspect", execution_id: state.execution_id },
    effect: business("evidence", { execution_id: state.execution_id }),
  });
  if (state.phase === "inspect") {
    if (receipt.delivery && receipt.approval_digest) {
      return {
        state: {
          phase: "file",
          approval_digest: receipt.approval_digest,
          output_digest: receipt.output_digest,
        },
        progress: { stage: "封存已确认的交付" },
        effect: {
          kind: "file",
          name: "definition.json",
          content: receipt.delivery,
        },
      };
    }
    if (["failed", "cancelled", "completed"].includes(receipt.status))
      return advance(
        "end",
        { kind: "fail", message: "本次执行已结束，未取得有效签署和交付" },
        "办理中断",
      );
    return {
      state: { ...state, phase: "poll" },
      effect: { kind: "wait", seconds: 15 },
      progress: {
        stage: "等待 H1 需求确认",
        title: input.title,
        workflow_status: receipt.status,
      },
    };
  }
  if (state.phase === "poll") return poll();
  if (state.phase !== "file" || !receipt.file_id) throw Error("缺少交付回执");
  return advance(
    "delivered",
    {
      kind: "complete",
      files: [receipt.file_id],
      result: {
        stage: "definition_approved",
        file_id: receipt.file_id,
        sha256: receipt.sha256,
        output_digest: state.output_digest,
        approval_digest: state.approval_digest,
      },
    },
    "领域定义已确认，研发与上线需另行授权",
  );
}

export const handlers = { "domain-onboarding.intake": intake };

// Technical exploration calls one matter may spend. The default is the old fixed
// allowance; the requester can extend it in steps of up to 24, never past `hard`.
const EXPLORATION_CALLS = { default: 24, hard: 96 };

// A reducer invocation only proposes one durable effect. The original project
// workflow owns all four stages, including each human signature and handover.
function onboardingService({ request_id, input, files, receipt, state }) {
  const s = state ?? {
    phase: "new",
    studies: [],
    findings: [],
    history: [],
    milestones: [],
    model_revision: 1,
    changes: [],
    calls: 0,
    call_limit: EXPLORATION_CALLS.default,
  };
  const prefix = "software-development.";
  const produce = (phase, effect, stage, extra = {}) => ({
    state: { ...s, phase },
    effect,
    progress: {
      title: input.title,
      stage,
      activity: s.activity,
      workflow_status: s.status,
      responsible_role: s.role,
      waiting_for: s.waiting,
      model_revision: s.model_revision,
      milestones: s.milestones,
      changes: s.changes,
      findings: s.findings.slice(-8),
      open_questions: s.studies
        .filter((row) => row.open)
        .map((row) => row.question),
      branches: s.history
        .slice(-10)
        .map(({ name, revision, status }) => ({ name, revision, status })),
      ...extra,
    },
  });
  const stop = (message) =>
    produce("end", { kind: "fail", message }, "办理失败");
  const business = (operation, data = {}) => ({
    kind: "business",
    operation,
    ...data,
  });
  const work = (operation, params = {}) => ({
    kind: "workflow",
    operation,
    input: params,
  });
  const observe = () => produce("inspect", work("snapshot"), "读取办理进度");
  const wait = (stage, delay = 8, details = {}) =>
    produce("poll", { kind: "wait", seconds: delay }, stage, details);
  const text = { type: "string", pattern: "\\S", maxLength: 4000 };
  const prompt = (phase, question, options = [], more = {}) =>
    produce(
      phase,
      {
        kind: "interaction",
        role: "requester",
        actions: ["answer"],
        attachments: true,
        data: {
          title: input.title,
          question,
          options,
          model_revision: s.model_revision,
          ...more,
        },
        schema: {
          type: "object",
          properties: {
            input: text,
            // Honoured only when the exploration quota is what paused the matter.
            extend_calls: { type: "integer", minimum: 1, maximum: 24 },
            suggestion: { type: "string", maxLength: 1000 },
          },
          required: ["input"],
          additionalProperties: false,
        },
      },
      "等待业务补充",
      { waiting_for: question, options },
    );
  const finishQuestion = (message, attached = []) => {
    const proof = s.question.proof;
    s.question = null;
    s.jobs = [];
    s.current = null;
    return produce(
      "answered",
      work("answerStep", { proof, input: message, files: attached }),
      "回送分析师核对",
    );
  };
  const create = (baseline) => {
    const data = {
      ...(input.repository_request && {
        repository_request: input.repository_request,
      }),
      title: input.title,
      request: input.request,
      intent: input.intent,
      frontend: input.frontend,
      delivery_modes: input.delivery_modes,
      materials: files.map(({ file_id, ...material }) => material),
    };
    if (baseline)
      Object.assign(data, { business: input.target.business_id, baseline });
    // An adjustment keeps what it follows: the earlier request of this
    // business and the users' reports it answers.
    if (input.previous_request_id)
      data.previous_request_id = input.previous_request_id;
    if (input.feedback_ids?.length) data.feedback_ids = input.feedback_ids;
    // The names the workbench shows (package, service tab) travel with the
    // request into the delegation's acceptance criteria.
    if (input.naming) data.naming = input.naming;
    return produce("received", business("receive", { data }), "登记接入事项");
  };
  const transition = (branch, kind, extra = {}) => ({
    kind,
    call_key: branch.call_key,
    call_revision: branch.call_revision,
    ...extra,
  });
  const begin = (name, parameters, key, extra = {}) => {
    const revision = 1 + s.history.filter((x) => x.key === key).length;
    const branch = { call_key: key, call_revision: revision };
    s.history.push({ name, key, revision, status: "queued" });
    return {
      branch,
      effect: transition(branch, "call", {
        service: prefix + name,
        version: 1,
        budget: 1,
        input: parameters,
        interaction_mode: "interactive",
        ...extra,
      }),
    };
  };
  const mark = (edge, status) => {
    const item = s.history.find(
      (x) => x.key === edge.call_key && x.revision === edge.call_revision,
    );
    if (!item) throw Error("缺失原调用");
    item.status = status;
  };
  const same = (edge, value) =>
    edge.call_key === value?.call_key &&
    edge.call_revision === value?.call_revision;
  const studySummary = () =>
    s.findings.filter(
      (x) =>
        x.question_id === s.current.question_id &&
        x.model_revision === s.current.model_revision,
    );
  const explore = () => {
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
  };
  const startStudy = (raw) => {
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
    if (jobs.some((job) => !s.bindings.includes(prefix + job.name)))
      return wait("等待运营方补充技术探索授权范围", 15);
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
    return explore();
  };
  const gate = (d, approval = false, blocked = "") => {
    const { document } = d;
    if (!document?.role || !document?.proof)
      return stop("审批稿缺少原决定依据");
    s.gate = {
      kind: d.kind,
      role: document.role,
      proof: document.proof,
      authorization: approval,
      blocked,
    };
    return produce(
      "draft",
      {
        kind: "file",
        name: document.role + "-" + d.kind + "-v" + s.model_revision + ".json",
        content: document,
      },
      "封存本次核对稿",
    );
  };
  const formalName =
    input.intent === "modify" ? "package-change" : "package-delivery";
  const checkTicket = () => produce("tickets", work("tickets"), "核对正式委托");
  const advanceTicket = () => {
    const ticket = s.ticket;
    if (!ticket) return checkTicket();
    return produce("delivery", transition(ticket, "observe"), "核对受托工作");
  };
  if (receipt?.closed) return observe();
  switch (s.phase) {
    case "new":
      if (input.intent === "create") return create();
      return produce("baseline", business("inspectBaseline"), "读取已授权基线");
    case "baseline":
      if (receipt?.digest !== input.target.baseline_ref || !receipt.active)
        return stop("原包已变化，请重新选择有效基线");
      return create(receipt);
    case "received":
      if (receipt?.entity_id !== request_id || receipt.revision !== 1)
        return stop("接单事项不一致");
      return produce("launched", business("launch"), "按项目配置启动主管");
    case "launched":
      if (receipt?.entity_id !== request_id || !receipt.execution_id)
        return stop("启动记录与接单事项不一致");
      s.root = receipt.execution_id;
      return produce(
        "linked",
        business("link", {
          execution_id: s.root,
          data: { matter: request_id, execution: s.root },
        }),
        "登记原工作流",
      );
    case "linked":
    case "answered":
    case "applied":
    case "poll":
      return observe();
    case "inspect": {
      const progress = receipt?.progress;
      s.status = progress?.status ?? "planning";
      s.activity = progress?.current?.operation ?? "主管正在规划";
      s.role = progress?.current?.role;
      s.waiting =
        progress?.paused || progress?.waiting_recovery
          ? "等待内部恢复"
          : undefined;
      s.milestones =
        progress?.stages?.filter((x) => x.done).map((x) => x.name) ?? [];
      if (["cancelled", "terminated"].includes(s.status))
        return stop("原工作流已停止");
      const active = (receipt.decisions ?? []).filter((d) => d.signed);
      const h1 = active.find((d) => d.kind === "definition");
      s.bindings = receipt.bindings ?? [];
      if (h1 && !h1.authorized && h1.mode !== "direct") {
        // A newly signed definition replaces the one a live delegation was
        // issued for: stop that delegation first, so the old authority
        // cannot outlive the rework while the new one is being requested.
        const superseded = s.definition && s.definition.proof !== h1.proof;
        s.definition = h1;
        if (superseded && s.ticket) {
          s.delivered = null;
          s.adopted = null;
          return produce(
            "stopping",
            transition(s.ticket, "cancel_call", { reason: "原业务定义已变化" }),
            "核对原委托停止状态",
          );
        }
        if (s.declined === h1.proof)
          return wait("授权已退回，等待负责人核对当前定义", 30);
        if (!s.bindings.includes(prefix + formalName))
          return (receipt.stale_bindings ?? []).includes(prefix + formalName)
            ? wait("软件开发包已重装，等待重新授权服务绑定", 15, {
                waiting_for:
                  "在工作流 implement 步骤的「研发委托授权」面板点击一键重新授权（原绑定指向重装前的包）",
              })
            : wait("等待运营方配置正式研发授权范围", 15, {
                waiting_for:
                  "需要由管理员将依赖服务 " +
                  prefix +
                  formalName +
                  " (v1) 绑定到目标软件开发项目",
              });
        return gate(h1, true);
      }
      // The workflow supervisor can reopen a failed agent step under the
      // existing recovery budget. Do not race it, duplicate it or retry a
      // side effect from this service. No resolution is implied by timeout.
      if (["failed", "needs_reconciliation"].includes(s.status)) {
        s.recoveryChecks = (s.recoveryChecks ?? 0) + 1;
        if (s.recoveryChecks <= 6 && s.status === "failed")
          return wait("原步骤未完成，等待主管恢复", 10);
        return wait("步骤执行中断", 30, {
          waiting_for: "在工作流程中点击「重试此步骤」，继续本次申请",
        });
      }
      s.recoveryChecks = 0;
      if (s.definition && s.definition.proof !== h1?.proof) {
        s.definition = null;
        s.delivered = null;
        s.adopted = null;
        if (s.ticket)
          return produce(
            "stopping",
            transition(s.ticket, "cancel_call", { reason: "原业务定义已变化" }),
            "核对原委托停止状态",
          );
      }
      if (s.ticket) return advanceTicket();
      if (receipt.questions?.length) {
        s.question = receipt.questions[0];
        const text = s.question.text ?? "请补充有关材料或说明";
        const marker = /^@study(?=\s|\{|$)/u.exec(text.trimStart());
        if (marker)
          return startStudy(text.trimStart().slice(marker[0].length).trim());
        return prompt("response", text, [], {
          binding: "respond",
          proof: s.question.proof,
        });
      }
      const pending = receipt.decisions.find(
        (d) => d.status === "waiting_confirmation" && !d.signed,
      );
      if (pending) {
        if (pending.scope_valid === false)
          return gate(pending, false, "试点范围与本次申请不一致，请退回更正。");
        if (pending.audit_ready === false)
          return gate(
            pending,
            false,
            "当前审批稿未通过独立核对，请退回重新设计和复核。" +
              (pending.audit_reason
                ? "未通过的原因：" + pending.audit_reason
                : ""),
          );
        if (s.studies.some((q) => q.open))
          return gate(
            pending,
            false,
            "存在尚未处置的技术问题，请退回分析师核对。",
          );
        if (
          pending.kind !== "definition" &&
          h1?.mode === "delegated" &&
          !s.delivered
        ) {
          s.definition = h1;
          return checkTicket();
        }
        if (pending.kind === "definition") {
          if (!pending.contract || pending.model_revision < s.model_revision)
            return gate(pending, false, "草案未覆盖最新技术结论，请退回更新。");
          s.model_revision = pending.model_revision;
          s.changes = pending.document.content.changes ?? s.changes;
        }
        return gate(pending);
      }
      if (!h1) return wait(progress ? "需求调研与独立复核" : "主管正在规划", 5);
      s.definition = h1;
      const job = receipt.jobs?.find(
        (j) => !["rolled_back", "cancelled"].includes(j.state),
      );
      if (
        !job &&
        active.some((d) => d.kind === "release") &&
        receipt.jobs?.some((j) => j.state === "rolled_back")
      )
        return wait("试点已回退，等待核对发布方案", 15, {
          release_status: "rolled_back",
          waiting_for: "尚未交接，可联系负责人处理或取消申请",
        });
      if (job) {
        if (job.state === "handed_over" && s.status === "completed") {
          if (
            !job.first ||
            !job.sha256 ||
            !job.digest ||
            !job.release_id ||
            job.service !== h1.contract.service ||
            job.service_version !== h1.contract.version ||
            !["definition", "acceptance", "release"].every(
              (kind) => active.filter((d) => d.kind === kind).length === 1,
            ) ||
            (h1.mode === "delegated" &&
              s.delivered?.archive_sha256 !== job.digest)
          )
            return stop("实际交付记录缺少签署或首单凭据");
          const { business_id, service, version, first_use } = h1.contract;
          s.result = {
            business_id,
            package_version: job.version ?? s.delivered?.version,
            package_digest: job.digest,
            services: [{ id: service, version }],
            deployment_ref: job.release_id,
            first_use_ref: job.first,
            instructions: first_use,
          };
          if (!s.result.package_version) return wait("核对已安装版本");
          return produce(
            "handover",
            {
              kind: "file",
              name: "handover.json",
              content: {
                ...s.result,
                first_sha256: job.sha256,
                decisions: active.map(({ kind, proof }) => ({ kind, proof })),
              },
            },
            "封存交接回执",
          );
        }
        return wait(
          {
            awaiting_first: "等待试点首单",
            awaiting_discovery: "已完成首单，等待网站确认可用服务",
            handed_over: "等待独立核对首单",
            blocked: "发布中断，可在发布记录中恢复",
            rolling_back: "核对回退结果",
          }[job.state] ?? "正在受管发布",
          6,
          {
            release_status: job.state,
            service: h1.contract.service,
            version: h1.contract.version,
          },
        );
      }
      if (h1.mode === "direct") return wait("根据已签定义装配并试装");
      return advanceTicket();
    }
    case "response":
    case "choose":
    case "paused": {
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
        return explore();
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
    case "sent":
      return explore();
    case "retryStudy":
      return explore();
    case "observed": {
      const job = s.jobs.find((j) => same(j.branch ?? {}, receipt));
      if (!job || job.done) return stop("试验分支修订已变化");
      mark(job.branch, receipt.status);
      if (["cancelled", "failed"].includes(receipt.status)) {
        job.done = true;
        job.error = receipt.error_code || receipt.status;
        return explore();
      }
      if (receipt.status !== "completed")
        return produce(
          "retryStudy",
          { kind: "wait", seconds: 1 },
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
    case "studied": {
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
      return explore();
    }
    case "draft": {
      const d = s.gate;
      const label = d.authorization
        ? "独立研发授权"
        : {
            definition: "H1 业务定义",
            acceptance: "H2 业务验收",
            release: "H3 受管发布",
          }[d.kind];
      return produce(
        "decision",
        {
          kind: "interaction",
          role: d.role,
          actions: d.blocked ? ["return"] : ["approve", "return"],
          data: {
            binding: d.authorization ? "authorize" : "decide",
            title: input.title,
            question:
              d.blocked ||
              "请下载并核对" + label + "的依据，确认本次决定的范围。",
            label,
            proof: d.proof,
            file_id: receipt.file_id,
            sha256: receipt.sha256,
            model_revision: s.model_revision,
          },
          schema: {
            type: "object",
            properties: {
              reason: { type: "string", maxLength: 2000 },
              ...(d.kind === "acceptance"
                ? {
                    // Where a returned acceptance goes: back to the implementation
                    // (the default, with a retest case) or back to the business model.
                    target: { enum: ["implementation", "model"] },
                    retest: {
                      type: "object",
                      required: ["clause", "actual", "case"],
                      properties: {
                        clause: { type: "string" },
                        actual: { type: "string" },
                        case: {
                          type: "object",
                          required: ["kind", "input", "expected"],
                          properties: {
                            kind: { enum: ["positive", "negative"] },
                            input: { type: "object" },
                            expected: { type: "object" },
                            reason: { type: "string" },
                          },
                          additionalProperties: false,
                        },
                      },
                      additionalProperties: false,
                    },
                  }
                : {}),
              suggestion: { type: "string", maxLength: 1000 },
            },
            additionalProperties: false,
          },
        },
        "等待" + label,
        { waiting_for: label },
      );
    }
    case "decision": {
      const { kind, proof, authorization } = s.gate;
      if (receipt.action === "return") {
        if (authorization) {
          s.declined = proof;
          return wait("授权已退回，等待项目负责人核对", 30);
        }
        return produce(
          "applied",
          work("returnStep", {
            proof,
            reason: receipt.answer.reason || "退回当前审批稿，补充依据后重审",
          }),
          "退回相应步骤",
        );
      }
      const name = authorization
        ? "authorize"
        : {
            definition: "approveDefinition",
            acceptance: "approveAcceptance",
            release: "approveRelease",
          }[kind];
      return produce(
        "applied",
        work(name, { proof, service: prefix + formalName }),
        "将决定写回原工作流",
      );
    }
    case "stopping": {
      if (!same(s.ticket, receipt)) return stop("需核对原委托停止凭据");
      if (!["completed", "cancelled", "failed"].includes(receipt.status))
        return produce(
          "resumeStopping",
          { kind: "wait", seconds: 5 },
          "等待原委托停止",
        );
      mark(s.ticket, "withdrawn");
      s.ticket = null;
      return observe();
    }
    case "resumeStopping":
      return produce(
        "stopping",
        transition(s.ticket, "cancel_call", { reason: "原业务定义已变化" }),
        "等待原委托停止",
      );
    case "tickets": {
      const candidates = receipt.items.filter(
        (t) =>
          t.entry === "sdk.domain-package.v2" &&
          t.request_key === s.definition.domain &&
          t.definition === s.definition.confirmation_id &&
          t.definition &&
          t.request_revision > (s.latestRevision ?? 0) &&
          !["cancelled", "rejected", "failed", "expired"].includes(t.status) &&
          [prefix + formalName, prefix + "package-repair"].includes(t.service),
      );
      const latest = candidates.sort(
        (x, y) => y.request_revision - x.request_revision,
      )[0];
      if (!latest || latest.delegation_id === s.adopted)
        return wait(
          s.adopted ? "隔离试装与独立复核" : "等待工程岗位发出已授权委托",
        );
      const { service, request_key, request_revision, delegation_id } = latest;
      if (!s.bindings.includes(service))
        return (receipt.stale_bindings ?? []).includes(service)
          ? wait("软件开发包已重装，等待重新授权服务绑定", 15, {
              waiting_for:
                "在工作流 implement 步骤的「研发委托授权」面板点击一键重新授权（原绑定指向重装前的包）",
            })
          : wait("等待运营方配置本次正式研发授权范围", 15);
      s.latestRevision = request_revision;
      const next = begin(
        service.slice(prefix.length),
        { request_key, request_revision },
        "delivery",
        { delegation_id, workflow_id: s.root },
      );
      s.ticket = { ...next.branch, ...latest };
      return produce("delivery", next.effect, "原委托已发出，核对研发受理");
    }
    case "delivery": {
      if (!same(s.ticket, receipt)) return stop("研发回执与当前修订不一致");
      mark(s.ticket, receipt.status);
      if (receipt.interaction?.relay) {
        const { interaction_id, revision, data, allow_supervisor } =
          receipt.interaction;
        const answer =
          allow_supervisor &&
          s.definition.contract.facts?.find(
            (row) => row.question === data.question,
          );
        const effect = answer
          ? {
              action: "answer",
              answer: { input: answer.answer },
              evidence: s.definition.proof + ":" + answer.reference,
            }
          : {};
        return produce(
          "poll",
          transition(s.ticket, answer ? "answer" : "forward", {
            interaction_id,
            revision,
            ...effect,
          }),
          "核对研发补问",
        );
      }
      if (["cancelled", "failed"].includes(receipt.status)) {
        s.ticket = null;
        return wait("原委托停止，等待修订或重新核准");
      }
      if (receipt.status !== "completed")
        return wait(receipt.progress?.stage ?? "等待研发人员处理", 8);
      const r = receipt.result;
      if (
        r.delegation_id !== s.ticket.delegation_id ||
        !r.report_digest ||
        !r.candidate?.commit ||
        !r.candidate.archive_sha256 ||
        r.request_key !== s.ticket.request_key ||
        r.request_revision !== s.ticket.request_revision ||
        r.service !== s.ticket.service
      )
        return stop("工程交付与原委托不一致");
      if (r.status !== "accepted")
        return wait("等待主管核对受管归档并按摘要签收", 8);
      s.ticket.report_digest = r.report_digest;
      s.ticket.archive_sha256 = r.candidate.archive_sha256;
      return produce(
        "accepted",
        transition(s.ticket, "adopt"),
        "核对已签收的工程回报",
      );
    }
    case "accepted":
      if (
        !same(s.ticket, receipt) ||
        receipt.status !== "completed" ||
        receipt.result?.status !== "accepted" ||
        receipt.result.delegation_id !== s.ticket.delegation_id ||
        receipt.result.report_digest !== s.ticket.report_digest ||
        receipt.result.candidate?.archive_sha256 !== s.ticket.archive_sha256
      )
        return stop("采纳回执与原票或已签收的工程候选不一致");
      mark(s.ticket, "adopted");
      s.adopted = s.ticket.delegation_id;
      s.delivered = receipt.result.candidate;
      s.ticket = null;
      return observe();
    case "handover":
      return produce(
        "done",
        {
          kind: "complete",
          files: [receipt.file_id],
          result: { ...s.result, evidence_files: [receipt.file_id] },
        },
        "已交接",
      );
    default:
      return stop("当前处理阶段无效，请重新加载申请");
  }
}
handlers["domain-onboarding.lifecycle"] = onboardingService;

// The original hosted workflow owns the actual job and every question.
// Never accept a model's statement of completion as the delivery.
function consultation({ input, files, request_id, receipt, state }) {
  const next = (phase, effect, stage) => ({
    state:
      phase === "answered" ? { phase, proof: effect.data.proof } : { phase },
    effect,
    progress: { stage },
  });
  const workflow = (operation, input = {}) => ({
    kind: "workflow",
    operation,
    input,
  });
  const observe = () => next("snapshot", workflow("snapshot"), "核对咨询进度");
  if (!state)
    return next(
      "launch",
      {
        kind: "business",
        operation: "receive",
        data: { ...input, materials: files.map(({ file_id, ...ref }) => ref) },
      },
      "受理单项委托",
    );
  switch (state.phase) {
    case "launch":
      if (receipt.entity_id !== request_id || receipt.revision !== 1)
        throw Error("原受理记录不匹配");
      return next(
        "started",
        { kind: "business", operation: "launch" },
        "启动单项咨询",
      );
    case "started":
      if (receipt.entity_id !== request_id || !receipt.execution_id)
        throw Error("原启动记录不匹配");
      return observe();
    case "poll":
      return observe();
    case "snapshot": {
      const q = receipt.questions[0];
      if (q)
        return next(
          "answered",
          {
            kind: "interaction",
            role: "requester",
            relay: true,
            actions: ["answer"],
            data: { binding: "respond", proof: q.proof, question: q.text },
            schema: {
              type: "object",
              additionalProperties: false,
              required: ["input"],
              properties: {
                input: { type: "string", pattern: "\\S", maxLength: 8192 },
              },
            },
          },
          "等待原需求方澄清",
        );
      const p = receipt.progress;
      if (p.status === "completed")
        return next("result", workflow("result"), "核验原交付");
      if (p.status === "cancelled")
        return next("end", { kind: "fail", message: "原咨询已停止" }, "已停止");
      const stage =
        p.paused || p.waiting_recovery || p.status === "failed"
          ? "等待咨询方恢复"
          : (p.current?.operation ?? "等待咨询结论");
      return next("poll", { kind: "wait", seconds: 5 }, stage);
    }
    case "answered":
      if (receipt.closed) return observe();
      if (receipt.action !== "answer" || !receipt.answer?.input)
        throw Error("缺少当前问题的答复");
      // The proof remains bound to this prompt even across a restart.
      return next(
        "poll",
        workflow("answerStep", {
          proof: state.proof,
          input: receipt.answer.input,
        }),
        "向原步骤补充依据",
      );
    case "result":
      return next(
        "done",
        {
          kind: "complete",
          files: [],
          result: { ...receipt.value, delivery: receipt.delivery },
        },
        "已交付咨询结论",
      );
    default:
      throw Error("咨询进度不一致");
  }
}
for (const name of ["business-clarification", "model-review"]) {
  handlers["domain-onboarding." + name] = consultation;
}
