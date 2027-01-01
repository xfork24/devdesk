// domain-onboarding.lifecycle 的办理上下文：状态对象 s 和各阶段共用的效果构造器。
// 状态 s 是一个可变对象，各阶段模块直接修改它，与拆分前的单函数完全一致。
// Technical exploration calls one matter may spend. The default is the old fixed
// allowance; the requester can extend it in steps of up to 24, never past `hard`.
export const EXPLORATION_CALLS = { default: 24, hard: 96 };

// A reducer invocation only proposes one durable effect. The original project
// workflow owns all four stages, including each human signature and handover.
export function createContext({ request_id, input, files, receipt, state }) {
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
  // The Host wakes this request as soon as the workflow, its manager, its
  // release or a call moves; `seconds` only bounds what none of them reports. `person`
  // says that somebody outside this request has to act: that wait has no limit.
  const wait = (stage, delay = 60, { person, ...details } = {}) =>
    produce(
      "poll",
      {
        kind: "wait",
        seconds: delay,
        until: "workflow",
        ...(person && { person: true }),
      },
      stage,
      details,
    );
  const panelRenewal =
    "在工作流 implement 步骤的「研发委托授权」面板点击一键重新授权（原绑定指向重装前的包）";
  // Waits for the operator to authorize services this request may call, and names them.
  // `renewal` says where a binding to a reinstalled package is granted again.
  const awaitBindings = (services, stage, renewal) => {
    const missing = services.filter((name) => !s.bindings.includes(name));
    const stale = missing.filter((name) => s.stale_bindings?.includes(name));
    if (renewal && stale.length === missing.length)
      return wait("软件开发包已重装，等待重新授权服务绑定", 15, {
        person: true,
        waiting_for: renewal,
      });
    const names = (list) => list.map((name) => name + " (v1)").join("、");
    return wait(stage, 15, {
      person: true,
      waiting_for:
        "需要由管理员将依赖服务 " +
        names(missing) +
        " 绑定到目标软件开发项目" +
        (stale.length
          ? "（" + names(stale) + " 的原绑定指向重装前的包，需要重新授权）"
          : ""),
    });
  };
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
          // The step behind the question: answered in the workbench, the Host closes this one.
          ...(s.question && { binding: "respond", proof: s.question.proof }),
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
      {
        waiting_for: question,
        options,
        awaiting: { from: "requester", question, answer_at: "request" },
      },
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
  const gate = (d, { authorization = false, note = "" } = {}) => {
    const { document } = d;
    if (!document?.role || !document?.proof)
      return stop("审批稿缺少原决定依据");
    s.gate = {
      kind: d.kind,
      role: document.role,
      proof: document.proof,
      authorization,
      note,
      opinion: document.content?.opinion,
      development: authorization ? undefined : d.development,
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
  return {
    request_id,
    input,
    files,
    receipt,
    s,
    prefix,
    produce,
    stop,
    business,
    work,
    observe,
    wait,
    awaitBindings,
    panelRenewal,
    text,
    prompt,
    finishQuestion,
    create,
    transition,
    begin,
    mark,
    same,
    studySummary,
    gate,
    formalName,
    checkTicket,
    advanceTicket,
  };
}
