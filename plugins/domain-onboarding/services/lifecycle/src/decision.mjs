// 审批：封存核对稿后请相应角色决定，再把决定写回原工作流。
// 阶段 draft：核对稿已封存，请求决定。
export function draft(c) {
  const { input, receipt, s, produce, business } = c;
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

// 阶段 decision：把批准或退回写回原工作流。
export function decision(c) {
  const { receipt, s, prefix, produce, work, wait, formalName } = c;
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
