import { expect, test } from "@playwright/test";
import { requestNextStep } from "../../../web/src/kit/improvement-next-step";
import { canResume } from "../../../web/src/kit/service-view-data";
import { group, nextAction } from "../../../web/src/kit/work-status";

const work = (controller: object, more: object = {}) => ({
  status: "running",
  mode: "agent-auto",
  steps: [{ status: "running", step: "design" }],
  controllers: [controller, { status: "closed", state: "waiting" }],
  ...more,
});

test("主管停下或需要人处理的工作算受阻", () => {
  for (const status of [
    "paused",
    "failed",
    "needs_reconciliation",
    "budget_exhausted",
  ]) {
    const task = work({ status, state: "waiting" });
    expect(group(task)).toBe("受阻");
    expect(nextAction(task)).toContain("团队主管已停止");
  }
  const asks = work({ status: "active", state: "needs_attention" });
  expect(group(asks)).toBe("受阻");
  expect(nextAction(asks)).toContain("需要您处理");
});

test("主管在工作、会自行恢复或不负责调度时不算受阻", () => {
  for (const task of [
    work({ status: "active", state: "waiting" }),
    work({ status: "active", state: "rate_limited" }),
    work({ status: "failed", state: "timeout_recovery" }),
    work({ status: "paused", state: "" }, { mode: "rust" }),
  ])
    expect(group(task)).toBe("正在推进");
  const done = { status: "completed", completion_id: "c" };
  expect(group(work({ status: "paused" }, done))).toBe("已交付");
});

test("只有 Host 给出恢复动作时才显示恢复办理", () => {
  const resume = { action: "resume", method: "service.resolve" };
  const cancel = { action: "cancel", method: "service.cancel" };
  expect(canResume({ handling: { actions: [resume, cancel] } })).toBe(true);
  expect(canResume({ handling: { actions: [cancel] } })).toBe(false);
  expect(canResume({ handling: null })).toBe(false);
});

test("停止的改进请求给出能继续的去处", () => {
  const issue = { source: { project_id: "p2", finding_id: "f", round: 1 } };
  const repair = { origin: { kind: "finding_repair", issue } };
  const blocked = { status: "blocked", reason_code: "selection_changed" };
  const finding = { settings_project: "p2", settings_finding: "f" };
  expect(requestNextStep({ ...repair, ...blocked }, "p1")).toMatchObject({
    view: "settings",
    label: "打开原问题",
    params: finding,
  });
  // The finding around it carries the same control.
  expect(requestNextStep({ ...repair, ...blocked }, "p1", true)).toBe(
    undefined,
  );
  expect(
    requestNextStep({ ...blocked, origin: { kind: "discussion" } }, "p1"),
  ).toMatchObject({ view: "settings", params: { settings_project: "p1" } });
  expect(
    requestNextStep({ ...repair, status: "awaiting_release" }, "p1"),
  ).toMatchObject({ label: "打开原问题", params: finding });
  expect(
    requestNextStep(
      { status: "awaiting_delivery_recovery", delivery_execution_id: "r" },
      "p1",
    ),
  ).toMatchObject({ view: "operations", project: "p1", params: { root: "r" } });
  expect(
    requestNextStep(
      { status: "blocked", reason_code: "existing_capability" },
      "p1",
    ),
  ).toBe(undefined);
});
