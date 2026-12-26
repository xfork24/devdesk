import { test, expect } from "../support/kernel";

test("工作与待办不展示全局助手入口，可在角色讨论打开并切换配置", async ({
  page,
  kernel,
}) => {
  await page.goto("/?view=operations");
  await expect(page.getByRole("button", { name: "DevDesk 助手" })).toHaveCount(
    0,
  );

  await page.goto("/?view=core&tab=discussion");
  const role = page.getByLabel("讨论角色", { exact: true });
  await role.selectOption("builtin-devdesk-role-assistant");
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
  const catalog = await kernel.rpc("query.domain.services");
  expect(catalog.result?.domains).toEqual([]);
});

test("各共享页面的范围选择框与标签同行并与下方卡片左对齐", async ({ page }) => {
  for (const [url, label] of [
    ["/?view=core&tab=actors", "项目范围"],
    ["/?view=core&tab=workflows", "项目范围"],
    ["/?view=core", "项目范围"],
    ["/?view=core&tab=discussion", "讨论范围"],
  ] as const) {
    await page.goto(url);
    const select = page.getByLabel(label, { exact: true });
    await expect(select).toBeVisible();
    const field = select.locator("xpath=ancestor::label[1]");
    const panel = page.locator("main .panel").first();
    await expect(panel).toBeVisible();
    const [fieldBox, selectBox, panelBox] = await Promise.all([
      field.boundingBox(),
      select.boundingBox(),
      panel.boundingBox(),
    ]);
    expect(fieldBox && selectBox && panelBox).toBeTruthy();
    // 标签文本与下拉框处于同一行，且下拉框位于标签右侧。
    expect(selectBox!.x).toBeGreaterThan(fieldBox!.x + 20);
    expect(
      Math.abs(
        fieldBox!.y +
          fieldBox!.height / 2 -
          (selectBox!.y + selectBox!.height / 2),
      ),
    ).toBeLessThanOrEqual(4);
    // 范围选择行左边缘与下方主面板左边缘对齐。
    expect(Math.abs(fieldBox!.x - panelBox!.x)).toBeLessThanOrEqual(2);
  }

  await page.goto("/?view=history");
  const historySelect = page.getByLabel("历史范围", { exact: true });
  await expect(historySelect).toBeVisible();
  const historyField = historySelect.locator("xpath=ancestor::label[1]");
  const historyPanel = page.locator("main .panel").first();
  await expect(historyPanel).toBeVisible();
  const [historyFieldBox, historySelectBox, historyPanelBox] =
    await Promise.all([
      historyField.boundingBox(),
      historySelect.boundingBox(),
      historyPanel.boundingBox(),
    ]);
  expect(historyFieldBox && historySelectBox && historyPanelBox).toBeTruthy();
  expect(historySelectBox!.x).toBeGreaterThan(historyFieldBox!.x + 20);
  expect(
    Math.abs(
      historyFieldBox!.y +
        historyFieldBox!.height / 2 -
        (historySelectBox!.y + historySelectBox!.height / 2),
    ),
  ).toBeLessThanOrEqual(4);
  expect(
    Math.abs(
      historySelectBox!.x +
        historySelectBox!.width -
        (historyPanelBox!.x + historyPanelBox!.width),
    ),
  ).toBeLessThanOrEqual(2);
});
