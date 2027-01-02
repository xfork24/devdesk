import { expect, test } from "@playwright/test";
import {
  managerAgentRetired,
  managerAnswers,
  managerLabel,
  managerResumable,
  takesStepInput,
} from "../../../plugins/software-development/web/src/workflow/manager/manager-state";

test("需要人处理的主管不再显示协作中，停下的主管不收回复", () => {
  expect(managerLabel({ status: "active", run_state: "waiting" })).toBe(
    "协作中",
  );
  expect(managerLabel({ status: "active", run_state: "needs_attention" })).toBe(
    "需要处理",
  );
  expect(managerAnswers({ status: "active" })).toBe(true);
  expect(managerAnswers({ status: "budget_exhausted" })).toBe(true);
  for (const status of ["paused", "failed", "needs_reconciliation", "closed"])
    expect(managerAnswers({ status })).toBe(false);
});

test("停下的主管可以换 Agent，原 Agent 停用时主动提示", () => {
  const paused = { status: "paused", agent_revision_id: "agent.lead:3" };
  expect(managerResumable(paused, {})).toBe(true);
  expect(managerResumable(paused, { managerHandoffBlocked: true })).toBe(false);
  expect(managerResumable({ status: "needs_reconciliation" }, {})).toBe(false);
  const agent = (definition_id: string, more = {}) => ({
    type: "agent",
    id: `${definition_id}:4`,
    definition_id,
    ...more,
  });
  // A newer revision of the same Agent is listed, so it is still there.
  expect(managerAgentRetired(paused, [agent("agent.lead")])).toBe(false);
  expect(managerAgentRetired(paused, [agent("agent.other")])).toBe(true);
  expect(
    managerAgentRetired(paused, [agent("agent.lead", { retired: true })]),
  ).toBe(true);
  // Nothing is claimed before the catalog is read.
  expect(managerAgentRetired(paused, [])).toBe(false);
});

test("平台材料的补充次数用完后由人直接答复", () => {
  const item = (recovery?: object) => ({ status: "waiting_input", recovery });
  const kind = "platform_material";
  expect(takesStepInput(item())).toBe(true);
  expect(takesStepInput(item({ kind, status: "needs_manager" }))).toBe(false);
  expect(takesStepInput(item({ kind, status: "exhausted" }))).toBe(true);
  expect(
    takesStepInput(item({ kind: "input_review", status: "needs_manager" })),
  ).toBe(false);
  expect(takesStepInput({ status: "failed" })).toBe(false);
});
