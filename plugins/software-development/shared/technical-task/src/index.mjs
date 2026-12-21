// 技术任务的共同实现：可行性、方案比较、原型和独立复验四个服务都由 technicalTask 生成。
// Internal research is deterministic work inside the read-only Worker. A task
// has no repository, production tools, mutable module state or filesystem.
import { technicalFailure } from "./failure.mjs";
import { investigate } from "./investigate.mjs";
import { runExperiment } from "./experiment.mjs";

export function technicalTask(service) {
  return async ({ request_id, input, files, state }) => {
    if (files.length) technicalFailure("技术任务仅接收获准的结构化样例");
    const { question_id, model_revision, clauses, question } = input;
    const scope = { question_id, model_revision, clauses };
    if (!state)
      return {
        state: { phase: "run" },
        effect: { kind: "continue" },
        progress: { stage: "核对技术问题", question_id, model_revision },
      };
    const common = {
      service,
      ...scope,
      question,
      execution: request_id,
      limitations: [],
      unknowns: [],
    };
    const experiment =
      service.endsWith(".prototype") || service.endsWith(".verification");
    const result = experiment
      ? await runExperiment(service, input, scope)
      : investigate(service, input);
    return {
      state: { phase: "reported" },
      progress: {
        stage: "技术回报已封存",
        question_id,
        model_revision,
        conclusion: result.conclusion,
      },
      effect: { kind: "complete", files: [], result: { ...common, ...result } },
    };
  };
}
