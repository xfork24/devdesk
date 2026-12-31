import type { Row } from "@devdesk/web-sdk";

/** 流程声明了可追加修复的返工策略时，返回策略名。 */
function repairPolicy(runtime: Row | undefined) {
  const policies: Record<string, Row> =
    runtime?.plan?.document?.rework_policies ?? {};
  return Object.keys(policies).find(
    (name) => policies[name].repair_steps?.length,
  );
}

/** 已有合入的工作，且最终合入尚未发生。能否追加由平台在预演时判断。 */
export function canRepair(runtime: Row | undefined) {
  const policy = repairPolicy(runtime);
  const steps: Row[] = runtime?.steps ?? [];
  return (
    !!policy &&
    !runtime?.parent_execution_id &&
    steps.some(
      (step) =>
        step.status === "completed" &&
        runtime?.plan.document.rework_policies[policy].repair_steps.at(-1) ===
          step.step,
    ) &&
    steps.some(
      (step) =>
        step.step === "merge" &&
        !["completed", "running", "needs_reconciliation"].includes(step.status),
    )
  );
}

/** 追加一轮修复。步骤由平台照流程声明复制，页面只给出缺陷和验收要求。 */
export function appendRepair(runtime: Row | undefined, reason: string) {
  const scope = reason.trim();
  if (!runtime || !scope || !canRepair(runtime)) return undefined;
  return {
    plan_revision_id: runtime.active_plan_revision_id,
    reason: scope,
    operations: [
      {
        type: "append_repair",
        policy: repairPolicy(runtime),
        assessment: scope,
        acceptance_requirements: scope,
      },
    ],
  };
}
