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
  if (!state)
    return advance("preflight", business("preflight"), "受理前检查");
  if (state.phase === "preflight") {
    // The receipt lists every gap at once and stays stored with this request.
    if (receipt?.passed !== true)
      return advance(
        "end",
        {
          kind: "fail",
          message: receipt?.message || "受理前检查没有给出结果，请重新提交",
        },
        "受理前检查未通过",
      );
    const later = receipt.items
      .filter((item) => item.status === "deferred")
      .map(({ title, detail, when }) => ({ title, detail, when }));
    const question = "请说明输入来源、产物、授权边界和独立验收方法。";
    const asked = advance(
      "create",
      {
        kind: "interaction",
        role: "reviewer",
        actions: ["confirm"],
        data: { title: input.title, request: input.request, question, later },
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
    return {
      ...asked,
      progress: {
        ...asked.progress,
        awaiting: { from: "reviewer", question, answer_at: "request" },
      },
    };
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
          external: "外部应用调用",
          internal: "内部验证",
          workbench: "平台通用工作台",
          headless: "仅服务 API",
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
    // A failed step is reopened by the team; only a cancelled or finished run ends the request.
    if (["cancelled", "completed"].includes(receipt.status))
      return advance(
        "end",
        { kind: "fail", message: "本次执行已结束，未取得有效签署和交付" },
        "办理中断",
      );
    // The team asks in its own workflow and takes the answer there.
    const question = receipt.questions?.join("\n");
    return {
      state: { ...state, phase: "poll" },
      effect: {
        kind: "wait",
        until: "workflow",
        seconds: 60,
        ...(question && { person: true }),
      },
      progress: {
        stage: question
          ? "等待申请人答复"
          : receipt.status === "failed"
            ? "有步骤没有完成，等待团队处理"
            : "等待 H1 需求确认",
        title: input.title,
        workflow_status: receipt.status,
        ...(question && {
          awaiting: {
            from: "requester",
            question,
            answer_at: "team",
            where: "领域接入团队的主管页",
          },
        }),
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
