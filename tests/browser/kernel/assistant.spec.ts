import { test, expect } from "../support/kernel";
import { shipped } from "../support/shipped";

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
    shipped("builtin-devdesk-agent-assistant-codex-gpt-6-2-sol"),
  );
  await select.selectOption(
    shipped("builtin-devdesk-agent-assistant-dsh-glm-5-3-flash"),
  );
  await expect(select).toHaveValue(
    shipped("builtin-devdesk-agent-assistant-dsh-glm-5-3-flash"),
  );
  await expect(page.getByLabel("Agent能力")).toBeVisible();
  const catalog = await kernel.rpc("query.domain.services");
  expect(catalog.result?.domains).toEqual([]);
});

test("项目范围与页面标题同行靠右，长项目名在窄屏内收缩", async ({
  page,
  kernel,
}) => {
  const { result, error } = await kernel.rpc("project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "用于核对窄屏下范围选择框和页面标题对齐的长项目名称" },
  });
  expect(error).toBeUndefined();
  for (const [url, title] of [
    ["/?view=core&tab=actors", "角色与代理"],
    ["/?view=core&tab=workflows", "流程与规范"],
    ["/?view=core", "基础组件"],
    ["/?view=settings", "设置"],
  ] as const) {
    await page.goto(url);
    const heading = page.getByRole("heading", { name: title, exact: true });
    const select = page.getByLabel("项目范围", { exact: true });
    await select.selectOption(String(result!.id));
    await expect(select).toHaveValue(String(result!.id));
    for (const width of [1440, 390]) {
      await page.setViewportSize({ width, height: 900 });
      const row = heading.locator("..");
      await expect(row.getByLabel("项目范围", { exact: true })).toBeVisible();
      const [titleBox, selectBox, fieldBox, right] = await Promise.all([
        heading.boundingBox(),
        select.boundingBox(),
        select.locator("..").boundingBox(),
        row.evaluate(
          (el) =>
            el.getBoundingClientRect().right -
            parseFloat(getComputedStyle(el).paddingRight),
        ),
      ]);
      expect(fieldBox!.x).toBeGreaterThan(titleBox!.x + titleBox!.width);
      expect(selectBox!.x).toBeGreaterThan(fieldBox!.x + 20);
      expect(selectBox!.width).toBeGreaterThan(90);
      expect(
        Math.abs(selectBox!.x + selectBox!.width - right),
      ).toBeLessThanOrEqual(2);
      for (const box of [titleBox!, fieldBox!])
        expect(
          Math.abs(
            box.y + box.height / 2 - (selectBox!.y + selectBox!.height / 2),
          ),
        ).toBeLessThanOrEqual(4);
    }
  }
});

test("讨论范围靠左，历史范围靠右，标签和选择框同行", async ({ page }) => {
  await page.goto("/?view=core&tab=discussion");
  const discussionSelect = page.getByLabel("讨论范围", { exact: true });
  const discussionPanel = page.locator("main .panel").first();
  await expect(discussionPanel).toBeVisible();
  const [field, select, panel] = await Promise.all([
    discussionSelect.locator("..").boundingBox(),
    discussionSelect.boundingBox(),
    discussionPanel.boundingBox(),
  ]);
  expect(select!.x).toBeGreaterThan(field!.x + 20);
  expect(
    Math.abs(field!.y + field!.height / 2 - (select!.y + select!.height / 2)),
  ).toBeLessThanOrEqual(4);
  expect(Math.abs(field!.x - panel!.x)).toBeLessThanOrEqual(2);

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
