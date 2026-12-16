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
