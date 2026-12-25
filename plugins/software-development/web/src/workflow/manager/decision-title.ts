/** What a gate of the delivery decides, for a plan that names its steps by their keys only. */
const gates: Record<string, string> = {
  requirements_review: "评审需求文档",
  design_review: "评审设计",
  plan_review: "评审任务计划",
  approval: "批准合入主干",
};

interface DecidedStep {
  title?: string | null;
  step?: string;
  step_name?: string;
}

/** What a decision was about: its own title, else the step it settled. */
export function decisionTitle({ title, step, step_name }: DecidedStep): string {
  if (title) return title;
  if (step_name && step_name !== step) return step_name;
  return (step && gates[step]) || step || "历史决定";
}
