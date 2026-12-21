// 可行性与方案比较：只核对声明的能力和获准样例。
export function investigate(service, input) {
  const samples = input.examples ?? [];
  const collisions = [];
  const numericKeys = new Map();
  for (const key of samples) {
    if (key.trim() === "" || !Number.isFinite(Number(key))) continue;
    const normalized = String(Number(key));
    if (numericKeys.has(normalized) && numericKeys.get(normalized) !== key)
      collisions.push({ keys: [numericKeys.get(normalized), key], normalized });
    else numericKeys.set(normalized, key);
  }
  const limitations = [
    "只核对声明的能力和获准样例，未执行正式研发或业务验收。",
  ];
  const explanation = collisions.length
    ? [
        "数值解释会合并不同原文。已丢失的编码不能由数值唯一还原，须补充可信文本来源。",
      ]
    : [];
  if (service.endsWith(".feasibility")) {
    const evidence = input.constraints.map((constraint) => ({
      constraint,
      available: input.capabilities.includes(constraint),
      layer: /^(?:L[0-3])\b/.exec(constraint)?.[0] ?? "unknown",
      verify: "使用正反例单独验证该约束",
    }));
    const unknowns = evidence
      .filter((item) => !item.available)
      .map((item) => item.constraint);
    return {
      conclusion: !input.capabilities.length
        ? "insufficient"
        : unknowns.length || collisions.length
          ? "conditional"
          : "supported",
      evidence,
      collisions,
      findings: explanation,
      unknowns,
      limitations,
    };
  }
  const evidence = input.alternatives.map((option) => ({
    option,
    constraints: input.constraints,
    compatibility: "保留原样例，按原版和新版分别核对识别结果",
    impact: "输入校验、标识归一与已有记录的可追溯性",
  }));
  return {
    conclusion: "conditional",
    evidence,
    collisions,
    findings: explanation,
    interface: {
      input: "保留原始标识的记录",
      output: "按已确认规则返回结果或提出补件",
    },
    unknowns: [input.question],
    limitations,
    decisions: input.alternatives,
  };
}

