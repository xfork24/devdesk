import { expect } from "@playwright/test";
import { test } from "./fixtures";
import { useMockCodexCatalog } from "../support/model-catalog";
import { openAgentRoles } from "../support/workbench-nav";

useMockCodexCatalog();

for (const [group, kind, label] of [
  ["workflows", "spec", "Spec"],
  ["workflows", "delivery_type", "Delivery"],
  ["actors", "role", "Role"],
  ["actors", "capability", "Capability"],
  ["actors", "agent", "Agent"],
  ["components", "model", "Model"],
  ["components", "harness", "Harness"],
  ["components", "sandbox", "Sandbox"],
  ["components", "skills", "Skills"],
] as const) {
  test(`${label} 切换选择、补载详情和重载后保持列表顺序与选中状态`, async ({
    page,
  }) => {
    await page.goto(`/?tab=${group}&config_tab=${kind}`);
    const list = page.locator(".configuration-list");
    const entries =
      kind === "agent"
        ? await openAgentRoles(list)
        : list.locator("button:has(strong)");
    await expect(entries.first()).toBeVisible();
    const names = await entries.locator("strong").allTextContents();
    expect(names.length).toBeGreaterThan(0);

    // Every role lists the same harness and model names, so an agent is found by
    // its place; the order is asserted after each choice.
    const exactEntry = (index: number) =>
      kind === "agent"
        ? entries.nth(index)
        : entries.filter({
            has: page.getByText(names[index], { exact: true }),
          });
    for (const index of [
      0,
      Math.floor(names.length / 2),
      names.length - 1,
      0,
    ]) {
      const entry = exactEntry(index);
      await entry.click();
      await expect(entry).toHaveClass(/selected/);
      await expect(list.locator("button.selected:has(strong)")).toHaveCount(1);
      await expect(entries.locator("strong")).toHaveText(names);
    }

    const roles = list.locator(".configuration-group-toggle");
    const roleCount = await roles.count();

    // Restoring a saved selection also loads the full record over the index.
    await page.reload();
    await expect(exactEntry(0)).toHaveClass(/selected/);
    // The linked agent opened its own role only. Its details can be listed before
    // the other roles are read.
    if (kind === "agent") {
      await expect(roles).toHaveCount(roleCount);
      await expect(list.locator('[aria-expanded="true"]')).toHaveCount(1);
      await openAgentRoles(list);
    }
    await expect(entries.locator("strong")).toHaveText(names);
  });
}

test("Workflow 查看后返回列表保持原顺序和选中状态", async ({ page }) => {
  await page.goto("/?tab=workflows&config_tab=workflow");
  const list = page.getByRole("region", { name: "工作流程管理" });
  const back = list.getByRole("button", { name: "返回流程列表", exact: true });
  const entries = list.locator(".configuration-list button:has(strong)");
  await expect(entries.first()).toBeVisible();
  await expect(back).toHaveCount(0);
  const names = await entries.locator("strong").allTextContents();
  expect(names.length).toBeGreaterThan(1);

  for (const name of [names[0], names.at(-1)!, names[0]]) {
    await entries.filter({ hasText: name }).click();
    await expect(page).toHaveURL(/workflow_id=/);
    await back.click();
    await expect(page).not.toHaveURL(/workflow_id=/);
    await expect(entries.locator("strong")).toHaveText(names);
    await expect(entries.filter({ hasText: name })).toHaveClass(/selected/);
  }
  await page.reload();
  await expect(entries.locator("strong")).toHaveText(names);
  await expect(back).toHaveCount(0);

  await entries.first().click();
  await expect(page).toHaveURL(/workflow_id=/);
  const detailUrl = page.url();
  await page.goto("/?tab=workflows&config_tab=workflow");
  await expect(entries.locator("strong")).toHaveText(names);
  await expect(back).toHaveCount(0);
  await page.goto(detailUrl);
  await expect(back).toBeVisible();
});
