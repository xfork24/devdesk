import { test, expect } from "../support/kernel";

test("工作与待办可在空领域打开全局助手并切换配置", async ({ page, kernel }) => {
  await page.goto("/?view=operations");
  const open = page.getByRole("button", { name: "DevDesk 助手" });
  await open.click();
  const select = page.getByLabel("Agent", { exact: true });
  await expect(select).toHaveValue(
    "builtin-devdesk-agent-assistant-pi-glm-5-3-flash:1",
  );
  await select.selectOption(
    "builtin-devdesk-agent-assistant-dsh-glm-5-3-flash:1",
  );
  await expect(select).toHaveValue(
    "builtin-devdesk-agent-assistant-dsh-glm-5-3-flash:1",
  );
  await expect(page.getByLabel("Agent能力")).toBeVisible();
  await open.click();
  await expect(select).toHaveCount(0);
  const catalog = await kernel.rpc("query.domain.services");
  expect(catalog.result?.domains).toEqual([]);
});
