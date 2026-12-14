// A phase is one manager decision. Each bound operation remains separately
// attributable so a restart never repeats a successful write or an approval.
import { Failure } from "./sdk.mjs";

function only(value, names, description) {
  if (!value || typeof value !== "object" || Array.isArray(value)
    || Object.keys(value).some((key) => !names.includes(key))) {
    throw new Failure("未知阶段字段 " + description);
  }
}

export function lowerPhases(source) {
  if (source.type !== "workflow" ||
      !source.data?.steps?.some((s) => s?.executor?.type === "phase")) return source;
  if (source.data.stages !== undefined)
    throw new Failure("阶段工作流由顶层步骤声明阶段，不能重复提供 stages");
  const stages = [], steps = [];
  for (const step of source.data.steps) {
    only(step, ["key", "name", "description", "executor"], step.key);
    only(step.executor, ["type", "primary", "reviews", "operations"], step.key);
    const { type, primary, reviews, operations } = step.executor;
    if (type !== "phase" || !Array.isArray(operations) || !operations.length ||
        operations.length > 32 || !Array.isArray(reviews) || !reviews.length ||
        !operations.some((op) => op.key === primary))
      throw new Failure("阶段缺少主责、操作或独立验收 " + step.key);
    const members = new Set(operations.map((operation) => operation.key));
    if (members.size !== operations.length || reviews.some((key) =>
        !operations.some((op) => op.key === key && op.executor?.type === "agent")))
      throw new Failure("阶段验收需要独立 Agent 操作 " + step.key);
    stages.push({
      key: step.key, name: step.name, description: step.description || "",
      dispatch: { primary, reviews },
    });
    for (const operation of operations) {
      if (operation.stage !== undefined || operation.executor?.type === "phase")
        throw new Failure("阶段内部操作不能指定其他阶段或嵌套阶段 " + step.key);
      steps.push({ ...operation, stage: step.key });
    }
  }
  return { ...source, data: { ...source.data, stages, steps } };
}
