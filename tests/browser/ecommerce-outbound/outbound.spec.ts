import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test as kernelTest, expect } from "../support/kernel";

const repo = resolve(fileURLToPath(new URL("../../..", import.meta.url)));
const ecommercePackage = resolve(repo, "target/web/ecommerce-outbound.zip");

// Only ecommerce-outbound is installed; software-development is NOT installed.
const test = kernelTest.extend({
  domainPackages: [ecommercePackage],
});

test("电商出库三页面、对象队列、流程发起、反向验证与移除项目", async ({
  page,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));

  await page.goto("/");
  await expect(
    page.getByRole("heading", { name: "订单与出库队列", exact: true }),
  ).toBeVisible();

  // Reverse verification: no GitHub/repository/branch/PR prompts on empty state
  const emptyText = await page.locator("main").innerText();
  for (const forbidden of ["GitHub", "代码仓库", "分支队列", "Pull Request"]) {
    expect(emptyText).not.toContain(forbidden);
  }

  // Create title-only shop project (no repository connection)
  await page
    .locator("main")
    .getByRole("button", { name: "新建店铺项目", exact: true })
    .click();
  await page.getByLabel("店铺项目名称", { exact: true }).fill("华东自营店");
  await page.getByRole("button", { name: "创建", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "新建订单", exact: true }),
  ).toBeVisible();

  // Navigate to Outbound Settings and enter Warehouse, Carrier, Stock Item
  await page
    .getByRole("navigation", { name: "电商出库导航" })
    .getByRole("button", { name: "出库设置", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "出库设置", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "移除项目", exact: true }),
  ).toBeVisible();

  await page.getByRole("button", { name: "新增仓库", exact: true }).click();
  await expect(page.getByText("已保存仓库 WH-HZ-01")).toBeVisible();

  await page.getByRole("button", { name: "新增承运商", exact: true }).click();
  await expect(page.getByText("已保存承运商 SF-EXP")).toBeVisible();

  await page.getByRole("button", { name: "新增库存商品", exact: true }).click();
  await expect(page.getByText("已保存库存商品 SKU-MUG-01")).toBeVisible();

  // Verify kit ConfigurationPage renders the 3 ecommerce workflows without repo assumptions
  await expect(page.getByLabel("领域流程与规范配置")).toContainText(
    "库房操作流程",
  );
  await page.getByRole("button", { name: "返回流程列表", exact: true }).click();
  await expect(page.getByLabel("领域流程与规范配置")).toContainText("下单流程");
  await expect(page.getByLabel("领域流程与规范配置")).toContainText(
    "物流配送流程",
  );

  // Reverse verification on settings page
  const settingsText = await page.locator("main").innerText();
  for (const forbidden of ["GitHub", "打开仓库", "分支队列", "Pull Request"]) {
    expect(settingsText).not.toContain(forbidden);
  }

  // Return to Orders Queue, create an order, and verify queue rendering
  await page
    .getByRole("navigation", { name: "电商出库导航" })
    .getByRole("button", { name: "订单与出库队列", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "新建订单", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "录入订单", exact: true }).click();
  await expect(
    page
      .getByRole("region", { name: "待确认订单" })
      .getByText("ORD-20261129-001"),
  ).toBeVisible();

  // Start Order Placement workflow and navigate to Fulfillment Workbench
  await page
    .getByRole("region", { name: "待确认订单" })
    .getByRole("button", { name: "发起下单流程", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "履约工作台", exact: true }),
  ).toBeVisible();
  await expect(page.getByLabel("履约流程步骤")).toContainText("validate");
  await expect(page.getByLabel("履约流程步骤")).toContainText("completed");
  await expect(page.getByLabel("履约流程步骤")).toContainText("review");
  await expect(page.getByLabel("履约流程步骤")).toContainText("accept");

  // Cancel workflow so the shop project can be cleanly removed via DomainProjectActions
  await page.getByRole("button", { name: "取消流程", exact: true }).click();
  await expect(page.getByText("已请求取消流程")).toBeVisible();

  // Wait for workflow to settle to cancelled, then remove project via SDK slot
  await expect(page.getByLabel("履约流程步骤")).toContainText("cancelled");
  await page
    .getByRole("navigation", { name: "电商出库导航" })
    .getByRole("button", { name: "出库设置", exact: true })
    .click();
  await page.getByRole("button", { name: "移除项目", exact: true }).click();
  await expect(page.getByLabel("当前项目", { exact: true })).toHaveValue("");

  expect(errors).toEqual([]);
});
