import type { Row } from "@devdesk/web-sdk";

export function canRepair(runtime: Row | undefined, previous?: string) {
  return (
    !runtime?.parent_execution_id &&
    runtime?.steps?.some(
      (step: Row) =>
        step.status === "completed" &&
        (previous
          ? previous === step.step
          : /(^|_)implementation$/.test(step.step)),
    ) &&
    runtime.steps.some(
      (step: Row) =>
        step.step === "merge" &&
        !["completed", "running", "needs_reconciliation"].includes(step.status),
    )
  );
}

// This is a proposal for the regular Host preview and apply commands. Copy
// only from the active frozen workflow, including its human review and permissions.
export function incrementalRepair(runtime: Row | undefined, reason: string) {
  const document = runtime?.plan?.document;
  const steps: Row[] = document?.steps ?? [];
  const node = (key: string) => steps.find((step) => step.key === key);
  const current = node("workspace_current");
  const previous = current?.dependencies?.at(-1);
  const keys = [
    "source_workspace",
    "planning",
    "plan_review",
    "tasks",
    "implementation",
  ];
  if (
    !runtime ||
    !reason.trim() ||
    !previous ||
    !node("review") ||
    !keys.every(node) ||
    !document.review_policies?.plan_review ||
    !document.rework_policies?.feature_planning ||
    node("plan_review")?.confirmation !== "human" ||
    !canRepair(runtime, previous)
  )
    return undefined;

  let round = 1;
  while (keys.some((key) => node(`repair_${round}_${key}`))) round++;
  const prefix = `repair_${round}_`;
  const copy = (source: Row) =>
    JSON.parse(
      JSON.stringify(source, (field, value) =>
        ["step", "author", "reviewer", "review_step", "entry_step"].includes(
          field,
        ) && keys.includes(value)
          ? prefix + value
          : value,
      ),
    );
  const propose = (step: Row) => ({ type: "upsert_step", step });
  const operations: Row[] = keys.map((key) => {
    const step = copy(node(key)!);
    step.node_id = "";
    // Keep the remedial plan within the integration phase. Returning to the
    // original planning phase would introduce a cycle after the first merge.
    if (document.stages?.some((stage: Row) => stage.dispatch)) {
      step.stage = node("implementation")!.stage;
    }
    step.key = prefix + key;
    step.name = `增量修复 ${round} · ${step.name}`;
    step.dependencies =
      key === "source_workspace"
        ? [previous]
        : step.dependencies.map((name: string) =>
            keys.includes(name) ? prefix + name : name,
          );
    if (key === "planning") step.dependencies.push(prefix + "source_workspace");
    if (key === "planning" || key === "plan_review") {
      step.inputs.repair_scope = { type: "constant", value: reason.trim() };
      step.task_instructions +=
        "\n只规划和审查 repair_scope 中新授权的修复。保留原 Task 合入事实，禁止重复登记或合入原 Task。";
    }
    return propose(step);
  });
  const review = structuredClone(node("review")!);
  for (const key of ["planning", "implementation"])
    review.inputs[prefix + key] = {
      type: "source",
      source: { step: prefix + key, port: "result", pointer: "" },
    };
  // Carry the new child receipts alongside this round's merge results.
  for (const port of Object.keys(node("implementation")!.outputs)) {
    if (port === "result") continue;
    review.inputs[prefix + port] = {
      type: "source",
      source: { step: prefix + "implementation", port, pointer: "" },
    };
  }
  operations.push(
    propose({ ...current, dependencies: [prefix + "implementation"] }),
    propose(review),
    {
      type: "set_review_policies",
      review_policies: {
        ...document.review_policies,
        [prefix + "plan_review"]: {
          ...copy(document.review_policies.plan_review),
          rework_policy: prefix + "planning",
          allow_human_approval: false,
        },
      },
      rework_policies: {
        ...document.rework_policies,
        [prefix + "planning"]: copy(document.rework_policies.feature_planning),
      },
    },
  );
  return {
    plan_revision_id: runtime.active_plan_revision_id,
    reason,
    operations,
  };
}
