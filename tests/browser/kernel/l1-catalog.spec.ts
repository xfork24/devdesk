import { test, expect } from "../support/kernel";
import { softwarePackage } from "../support/artifacts";
import { sharedEntry } from "../support/workbench-nav";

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
  await expect(catalog).toContainText(/L2 领域服务.*L3\s*领域前端/s);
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
    // The source filter shares the list, so a record is the button with a title.
    const choice = catalog
      .locator(".configuration-list button:has(strong)")
      .first();
    await expect(choice).toContainText(/[A-Za-z]/);
    await choice.click();
    await expect(catalog.getByRole("article")).toContainText(
      group.id + "/" + group.version,
    );
  }
  await catalog.getByLabel("搜索扩展能力").fill("Merge PDF Documents");
  await catalog.getByRole("button", { name: /PDF Processing/ }).click();
  await expect(catalog.getByRole("article")).toContainText(
    "Merge PDF Documents · pdf_merge",
  );
  await catalog.getByLabel("搜索扩展能力").fill("pdf_merge");
  await expect(
    catalog.locator(".configuration-list button:has(strong)"),
  ).toHaveCount(1);
  await catalog.getByRole("button", { name: "刷新能力目录" }).click();
  await expect(
    catalog.getByRole("button", { name: /OCR Recognition/ }),
  ).toBeVisible();
  await page.reload();
  await expect(tab).toHaveAttribute("aria-selected", "true");
  expect(calls).toEqual([]);
});
test.describe("启用领域包后的基础组件", () => {
  test.use({ domainPackages: [softwarePackage] });
  test("包内旧入口打开外层页面读取公共能力，但不隐式获得项目授权", async ({
    page,
  }) => {
    const processed: string[] = [];
    page.on("request", (request) => {
      if (request.url().endsWith("/rpc") && request.method() === "POST") {
        const { method } = request.postDataJSON();
        if (method === "material.process") processed.push(method);
      }
    });
    await page.goto("/?domain=software-development");
    const own = page.locator("aside.sidebar .domain-sidebar-children");
    await expect(
      own.getByRole("button", { name: "项目设置", exact: true }),
    ).toBeVisible();
    await expect(
      own.getByRole("button", { name: "基础组件", exact: true }),
    ).toHaveCount(0);
    await page.goto("/?domain=software-development&tab=components");
    await expect(page).toHaveURL(/view=core/);
    await expect(sharedEntry(page, "基础组件")).toHaveAttribute(
      "aria-current",
      "page",
    );
    await page.getByRole("tab", { name: "Extended Tools" }).click();
    await page.getByRole("button", { name: /OCR Recognition/ }).click();
    await expect(
      page.getByRole("article", { name: "扩展能力详情" }),
    ).toContainText("选定项目后");
    expect(processed).toEqual([]);
  });
});

test("Extended Tools 在本机探测结束前可用，切换标签复用探测，显式刷新重新探测", async ({
  page,
  kernel,
}) => {
  const result = await kernel.rpc("query.domain.l1_catalog", {
    include_runtime: false,
  });
  expect(result.error).toBeUndefined();
  expect(result.result).toHaveProperty("materials.services");
  expect(result.result).not.toHaveProperty("materials.runtime");
  let probes = 0;
  let resume!: () => void;
  const hold = new Promise<void>((resolve) => {
    resume = resolve;
  });
  await page.route("**/rpc", async (route) => {
    const { method, params } = route.request().postDataJSON();
    if (
      method === "query.domain.l1_catalog" &&
      params?.include_runtime !== false
    ) {
      probes++;
      if (probes === 1) await hold;
    }
    await route.continue();
  });
  await page.goto("/?view=core&config_tab=l1");
  const tab = page.getByRole("tab", { name: "Extended Tools" });
  await tab.click();
  const probe = page.getByText("正在检测本机文档处理器…");
  try {
    await expect(probe).toBeVisible();
    await page.getByLabel("搜索扩展能力").fill("pdf_merge");
    await page.getByRole("button", { name: /PDF Processing/ }).click();
    await expect(page.getByText("pdf_merge", { exact: true })).toBeVisible();
    await page.getByRole("tab", { name: "Internal Tools" }).click();
    await tab.click();
    await expect(probe).toBeVisible();
    expect(probes).toBe(1);
  } finally {
    resume();
  }
  await expect(probe).toHaveCount(0);
  await page.getByRole("button", { name: "刷新能力目录" }).click();
  await expect.poll(() => probes).toBe(2);
});
