// 三项核对共用的步骤：可以先等一段时间、先问复核人，再计算，最后给出结果或拒绝。
const refuse = (code, message) => Object.assign(new Error(message), { code });

const compute = (ms) => {
  const from = Date.now();
  while (Date.now() - from < ms);
  return { from, to: Date.now() };
};

export const check = (name) => ({ input, state, receipt }) => {
  const step = (phase, effect) => ({ state: { phase }, effect });
  if (!state && input.wait_seconds) return step("waited", { kind: "wait", seconds: input.wait_seconds });
  if (input.ask && state?.phase !== "asked")
    return step("asked", {
      kind: "interaction",
      role: "reviewer",
      relay: true,
      actions: ["confirm"],
      data: { check: name, order: input.order },
      schema: { type: "object", required: ["by"], properties: { by: { type: "string" } } },
    });
  const done = compute(input.work_ms);
  if (input.refuse) throw refuse("over_limit", `${name} 没有通过：超过限额`);
  return step("done", {
    kind: "complete",
    files: [],
    result: input.ask ? { ...done, by: receipt.answer.by } : done,
  });
};
