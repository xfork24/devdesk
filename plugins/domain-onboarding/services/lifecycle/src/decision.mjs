// 审批：封存核对稿后请相应角色决定，再把决定写回原工作流。
// 待办只在验收意见允许决定时发出。意见为不接纳时 Host 不下发该决定，由主管返工。
const labels = {
  definition: "H1 业务定义",
  acceptance: "H2 业务验收",
  release: "H3 受管发布",
};

// 待决的问题：意见需要人回答时列出问题，否则请人核对意见后接纳。
function question(d, label) {
  if (d.opinion?.conclusion === "needs_decision")
    return "需要你答复后才能继续：" + d.opinion.reasons.join("；");
  return (
    [d.note, "平台检查和独立评审已完成，意见为接纳。请核对" + label + "的意见后决定。"]
      .filter(Boolean)
      .join("")
  );
}

// 阶段 draft：核对稿已封存，请求决定。
export function draft(c) {
  const { input, receipt, s, produce } = c;
  const d = s.gate;
  const label = d.authorization ? "独立研发授权" : labels[d.kind];
  const open = d.opinion?.conclusion === "needs_decision";
  const granted = d.development?.included === true;
  return produce(
    "decision",
    {
      kind: "interaction",
      role: d.role,
      actions: [open ? "answer" : "approve", "return", "explain"],
      data: {
        binding: d.authorization ? "authorize" : "decide",
        title: input.title,
        question: question(d, label),
        label,
        proof: d.proof,
        file_id: receipt.file_id,
        sha256: receipt.sha256,
        model_revision: s.model_revision,
        ...(d.opinion && { opinion: d.opinion }),
        ...(granted && {
          accept_label: "接纳并授权研发",
          grants:
            "接纳后同时授权默认范围内的研发：本机内部研发团队、受管环境、只共享公开说明和合成样例。",
        }),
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

// 阶段 decision：把批准、答复或退回写回原工作流；要求说明时转告主管，审批保持待决。
export function decision(c) {
  const { receipt, s, prefix, produce, work, wait, formalName } = c;
  const { kind, proof, authorization } = s.gate;
  if (receipt.action === "explain")
    return produce("applied", work("askManager"), "已请主管说明，审批保持待决");
  if (receipt.action === "return" || receipt.action === "answer") {
    if (authorization) {
      s.declined = proof;
      return wait("授权已退回，等待项目负责人核对", 60, { person: true });
    }
    return produce(
      "applied",
      work("returnStep", {
        proof,
        reason: receipt.answer.reason || "退回当前审批稿，补充依据后重审",
      }),
      receipt.action === "answer" ? "将答复交回相应步骤" : "退回相应步骤",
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
