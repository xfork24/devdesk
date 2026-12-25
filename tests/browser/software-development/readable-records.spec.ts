import { expect, test } from "@playwright/test";
import { readableParts } from "../../../plugins/software-development/web/src/featureRequestData";
import { planEntries } from "../../../plugins/software-development/web/src/workflow/manager/plan-history";

test("一段编号文字拆成要点，结构化内容不显示", () => {
  expect(
    readableParts("验收条件逐项：1) 正例——准确率 0.9；2) 反例；3) 回归"),
  ).toEqual({
    lead: "验收条件逐项",
    items: ["正例——准确率 0.9", "反例", "回归"],
  });
  // A number inside a sentence is not a list.
  expect(readableParts("单次 1–200 张，见附录 2)")).toEqual({
    lead: "单次 1–200 张，见附录 2)",
    items: [],
  });
  expect(readableParts({ schema: "x" })).toEqual({ lead: "", items: [] });
  expect(readableParts(["甲", { b: 1 }]).items).toEqual(["甲"]);
});

test("历史只留计划调整和被替换的结果", () => {
  const entries = planEntries([
    {
      id: "h1",
      type: "workflow_execution_history",
      data: {
        id: "e1",
        step: "build",
        step_name: "试装",
        status: "failed",
        round: 1,
        reason: "准确率不足",
      },
    },
    {
      id: "h2",
      type: "workflow_execution_history",
      data: { id: "e2", step: "publish", status: "queued", round: 1 },
    },
    {
      id: "p2",
      type: "workflow_plan_revision",
      data: { parent_revision_id: "p1", reason: "补一轮修复" },
    },
    {
      id: "c1",
      type: "workflow_change",
      data: {
        status: "applied",
        new_plan_revision_id: "p2",
        affected_names: ["试装", "验收"],
        bypassed_names: ["旧检查"],
      },
    },
    {
      id: "c2",
      type: "workflow_change",
      data: { status: "conflicted", reason: "换一个模型", affected_names: [] },
    },
    {
      id: "p1",
      type: "workflow_plan_revision",
      data: { parent_revision_id: null, reason: "initial" },
    },
  ]);
  expect(entries).toEqual([
    {
      id: "h1",
      title: "试装 · 第 1 次执行 · 失败",
      time: undefined,
      reason: "准确率不足",
      steps: [],
      skipped: [],
      executionId: "e1",
    },
    {
      id: "p2",
      title: "调整计划",
      reason: "补一轮修复",
      steps: ["试装", "验收"],
      skipped: ["旧检查"],
    },
    {
      id: "c2",
      title: "调整计划 · 情况已变化，没有生效",
      reason: "换一个模型",
      steps: [],
      skipped: [],
    },
  ]);
});
