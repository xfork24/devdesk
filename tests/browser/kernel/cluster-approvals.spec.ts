// What an approver sees and what one decision sends, also when nobody answers.
import { expect, test, type Page } from "@playwright/test";
import { Control, refund, refuse } from "./cluster-control";

const commands = (control: Control) =>
  control.sent("service.transaction").map((call) => call.params);

async function decide(page: Page, word: "批准" | "拒绝", n = 1) {
  await page
    .getByRole("button", {
      name: `${word} 退款 ${(4000 + n).toLocaleString()}`,
    })
    .click();
  return page.getByRole("dialog");
}

/** The ledger takes the decision and asks nobody any more. */
function accept(control: Control) {
  control.replies["service.transaction"] = (params) => {
    const { key } = params.action.command;
    control.approvals = control.approvals.filter((item) => item.key !== key);
    control.ring();
    return { stage: "pending", approved: true };
  };
}

test("one approval says what it does, is sent once and is not followed by an error", async ({
  page,
}) => {
  const control = new Control(page, "approver");
  control.approvals = [refund(1), refund(2)];
  accept(control);
  await control.open();
  const card = page.getByRole("article", { name: "退款 4,001 CNY" });
  await expect(card).toContainText("要求 bank 从原交易中退回 4,001 CNY");
  await expect(card).toContainText("bank-77");
  await expect(card).toContainText("li");
  const dialog = await decide(page, "批准");
  await expect(dialog).toContainText("同一个业务键，不会重复生效");
  await dialog.getByRole("button", { name: "确认批准" }).dblclick();
  await expect(page.getByRole("status")).toContainText("已批准 退款 4,001 CNY");
  await expect(card).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(commands(control)).toEqual([
    {
      request_id: "request-1",
      action: {
        op: "command",
        command_id: "approve:key-1:1",
        command: {
          kind: "approve",
          key: "key-1",
          digest: "1".repeat(64),
          revision: refund(1).revision,
          until: refund(1).valid_until,
        },
      },
    },
  ]);
  expect(control.addresses.join()).not.toContain(control.token);
  expect(
    await page.evaluate(() => [localStorage.length, sessionStorage.length]),
  ).toEqual([0, 0]);
});

test("a refusal carries its reason", async ({ page }) => {
  const control = new Control(page, "approver");
  control.approvals = [refund(1)];
  accept(control);
  await control.open();
  const dialog = await decide(page, "拒绝");
  await dialog.getByRole("button", { name: "确认拒绝" }).click();
  expect(commands(control)).toEqual([]);
  await dialog.getByLabel("拒绝原因").fill("金额".repeat(50));
  await dialog.getByRole("button", { name: "确认拒绝" }).click();
  expect(commands(control)).toEqual([]);
  await dialog.getByLabel("拒绝原因").fill("金额不符");
  await dialog.getByRole("button", { name: "确认拒绝" }).click();
  await expect(page.getByRole("status")).toContainText("已拒绝");
  await expect(page.getByText("现在没有等您处理的事项")).toBeVisible();
  expect(commands(control)[0].action.command).toMatchObject({
    kind: "reject",
    attempt: 0,
    reason: "金额不符",
  });
});

test("content that changed meanwhile is shown again before anything is sent", async ({
  page,
}) => {
  const control = new Control(page, "approver");
  control.approvals = [refund(1)];
  accept(control);
  await control.open();
  const dialog = await decide(page, "批准");
  const past = { by: "zhang", at: 1, reason: "approval_lapsed" };
  control.approvals = [
    refund(1, { version: "later", revision: 3, earlier: [past] }),
  ];
  await dialog.getByRole("button", { name: "确认批准" }).click();
  await expect(dialog.getByRole("alert")).toContainText("内容在此期间已经变化");
  expect(commands(control)).toEqual([]);
  await dialog.getByRole("button", { name: "确认批准" }).click();
  await expect(page.getByRole("status")).toContainText("已批准");
  expect(commands(control)[0].action.command_id).toBe("approve:key-1:3");
});

test("an item somebody else has decided about is not sent", async ({
  page,
}) => {
  const control = new Control(page, "approver");
  control.approvals = [refund(1)];
  await control.open();
  const dialog = await decide(page, "批准");
  control.approvals = [];
  await dialog.getByRole("button", { name: "确认批准" }).click();
  await expect(page.getByText("已经不再等待您的决定")).toBeVisible();
  expect(commands(control)).toEqual([]);
});

test("a lost answer is an unknown outcome, and the repeat is the same command", async ({
  page,
}) => {
  const control = new Control(page, "approver");
  control.approvals = [refund(1)];
  control.replies["service.transaction"] = (_, route) => route.abort();
  await control.open();
  await (
    await decide(page, "批准")
  )
    .getByRole("button", { name: "确认批准" })
    .click();
  const outcome = page.getByRole("alert");
  await expect(outcome).toContainText("结果未知");
  await expect(
    page.getByRole("button", { name: "批准 退款 4,001 CNY" }),
  ).toBeDisabled();
  // A gateway that gives up says as little as a dropped connection.
  control.replies["service.transaction"] = (_, route) =>
    route.fulfill({ status: 504, body: "gateway" });
  await page.getByRole("button", { name: "再次提交同一操作" }).click();
  await expect.poll(() => commands(control).length).toBe(2);
  await expect(outcome).toContainText("结果未知");
  accept(control);
  await page.getByRole("button", { name: "再次提交同一操作" }).click();
  await expect(page.getByRole("status")).toContainText("已批准");
  await expect(outcome).toHaveCount(0);
  const [first, ...rest] = commands(control);
  expect(rest).toEqual([first, first]);
});

test("the server's refusal is told as one", async ({ page }) => {
  const control = new Control(page, "approver");
  control.approvals = [refund(1)];
  control.replies["service.transaction"] = (_, route) =>
    route.fulfill(refuse("target_revoked"));
  await control.open();
  await (
    await decide(page, "批准")
  )
    .getByRole("button", { name: "确认批准" })
    .click();
  await expect(page.getByRole("alert")).toContainText("没有生效");
  await expect(page.getByRole("alert")).toContainText("收回这个目标的授权");
});

test("without the right there is no button, and the reason is shown", async ({
  page,
}) => {
  const control = new Control(page, "approver");
  control.approvals = [
    refund(1, { decisions: ["reject"], blocked: "deadline_exceeded" }),
  ];
  await control.open();
  await expect(page.getByText("请求已过最后期限")).toBeVisible();
  await expect(page.getByRole("button", { name: /^拒绝/ })).toBeVisible();
  await expect(page.getByRole("button", { name: /^批准/ })).toHaveCount(0);
});

test("the list follows the feed, and is right again after a dropped connection", async ({
  page,
}) => {
  const control = new Control(page, "approver");
  await control.open();
  await expect(page.getByText("现在没有等您处理的事项")).toBeVisible();
  control.approvals = [refund(1)];
  control.ring();
  await expect(page.getByRole("article")).toHaveCount(1);
  control.offline = true;
  control.ring();
  await expect(page.getByText("实时连接中断")).toBeVisible();
  control.approvals = [refund(2), refund(3)];
  control.offline = false;
  await expect(page.getByRole("article")).toHaveCount(2);
  await expect(page.getByText("实时连接中断")).toHaveCount(0);
});

test("a withdrawn right clears the page", async ({ page }) => {
  const control = new Control(page, "approver");
  control.approvals = [refund(1)];
  await control.open();
  await expect(page.getByRole("article")).toHaveCount(1);
  control.denied = true;
  control.ring();
  await expect(page.getByText("权限已被收回")).toBeVisible();
  await expect(page.getByRole("article")).toHaveCount(0);
});

test("every item can be reached, and the keyboard is enough", async ({
  page,
}) => {
  const control = new Control(page, "approver", "/ops/services/reports");
  control.approvals = Array.from({ length: 23 }, (_, n) => refund(n + 1));
  accept(control);
  await control.open();
  await expect(page.getByRole("article")).toHaveCount(20);
  await page.getByRole("button", { name: "继续加载" }).click();
  await expect(page.getByRole("article")).toHaveCount(23);
  const button = page.getByRole("button", { name: "批准 退款 4,002 CNY" });
  await button.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(button).toBeFocused();
  expect(commands(control)).toEqual([]);
  await page.keyboard.press("Enter");
  // The dialog begins on the way back, so that a second Enter approves nothing.
  await expect(page.getByRole("button", { name: "返回" })).toBeFocused();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("status")).toContainText("已批准");
  expect(commands(control)).toHaveLength(1);
});
