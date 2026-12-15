import { test, expect } from "../support/kernel";
import { softwarePackage } from "../support/artifacts";

test.use({ offlineDocker: true, forceDomainIframe: true });
test("基础组件列出当前 Host 的 L1 能力和方法，不发送识别材料", async ({
  page,
  kernel,
}) => {
  const calls: string[] = [];
  page.on("request", (request) => {
    if (request.url().endsWith("/rpc") && request.method() === "POST") {
      const { method, params } = request.postDataJSON();
      if (method === "material.process") calls.push(params.operation);
    }
  });
  const result = await kernel.rpc("query.domain.l1_catalog");
  expect(result.error).toBeUndefined();
  const inventory = result.result as {
    extensions: Array<{ id: string }>;
    materials: { services: Array<{ name: string; operations: string[] }> };
  };
  const capabilities = await (await page.request.get("/capabilities")).json();
  expect(inventory.extensions.map((g: { id: string }) => g.id)).toEqual(
    capabilities.extensions.map((g: { id: string }) => g.id),
  );
  await page.goto("/?view=core&config_tab=l1");
  const tab = page.getByRole("tab", { name: "Extended Tools" });
  if (!(await tab.isVisible()))
    await page
      .locator("aside.sidebar")
      .getByRole("button", { name: "基础组件", exact: true })
      .click();
  await tab.click();
  const catalog = page.getByRole("region", { name: "Extended Tools 目录" });
  for (const service of inventory.materials.services) {
    await catalog
      .getByRole("button", { name: new RegExp(service.name) })
      .click();
    await expect(catalog.getByRole("article")).toContainText(
      service.operations[0],
    );
  }
  for (const group of capabilities.extensions) {
    await catalog.getByLabel("搜索扩展能力").fill(group.id);
    const choice = catalog
      .locator(".configuration-list button")
      .filter({ hasText: /[一-龥]/ });
    await choice.first().click();
    await expect(catalog.getByRole("article")).toContainText(
      group.id + "/" + group.version,
    );
  }
  await catalog.getByLabel("搜索扩展能力").fill("合并文档");
  await catalog.getByRole("button", { name: /PDF 处理/ }).click();
  await expect(catalog.getByRole("article")).toContainText(
    "合并文档 · pdf_merge",
  );
  await catalog.getByLabel("搜索扩展能力").fill("pdf_merge");
  await expect(catalog.locator(".configuration-list button")).toHaveCount(1);
  await catalog.getByRole("button", { name: "刷新能力目录" }).click();
  await expect(catalog.getByRole("button", { name: /OCR 识别/ })).toBeVisible();
  await page.reload();
  await expect(tab).toHaveAttribute("aria-selected", "true");
  expect(calls).toEqual([]);
});
test.describe("包内基础组件", () => {
  test.use({ domainPackages: [softwarePackage] });
  test("隔离工作台可以读取公共能力，但不隐式获得项目授权", async ({ page }) => {
    await page.goto("/?domain=software-development");
    await page
      .locator("aside.sidebar .domain-sidebar-children")
      .getByRole("button", { name: "基础组件", exact: true })
      .click();
    const frame = page.frameLocator("iframe.domain-sandbox-frame");
    await frame.getByRole("tab", { name: "Extended Tools" }).click();
    await frame.getByRole("button", { name: /OCR 识别/ }).click();
    await expect(
      frame.getByRole("article", { name: "扩展能力详情" }),
    ).toContainText("选定项目后");
  });
});
