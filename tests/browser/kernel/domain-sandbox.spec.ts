import { ecommercePackage, softwarePackage } from "../support/artifacts";
import { expect, test } from "../support/kernel";

test.use({ domainPackages: [softwarePackage, ecommercePackage] });

test.describe("强制隔离", () => {
  test.use({ trustedInlinePackages: true, forceDomainIframe: true });

  test("受信内联包仍使用 iframe", async ({ page }) => {
    await page.goto("/?domain=software-development");
    const frame = page.frameLocator("iframe.domain-sandbox-frame");
    await expect(
      frame.getByRole("heading", { name: "工作总览", exact: true }),
    ).toBeVisible();
  });
});

test("软件开发的隔离页面载入讨论候选和包内导航", async ({ page }) => {
  const response = page.waitForResponse((reply) =>
    new URL(reply.url()).pathname.startsWith("/domain-sandbox/"),
  );
  const script = page.waitForResponse((reply) => {
    const path = new URL(reply.url()).pathname;
    return (
      path.startsWith("/sandbox-assets/") && path.endsWith("/devdesk-ui.mjs")
    );
  });
  await page.goto("/?domain=software-development");
  const frame = page.locator("iframe.domain-sandbox-frame");
  await expect(frame).toHaveAttribute(
    "sandbox",
    "allow-scripts allow-forms allow-modals",
  );
  const headers = (await response).headers();
  expect(headers["content-security-policy"]).toContain("connect-src 'none'");
  expect(headers["content-security-policy"]).toContain(
    "frame-ancestors 'self'",
  );
  expect(headers["cache-control"]).toBe("no-store");
  expect(headers["set-cookie"]).toBeUndefined();
  const shared = await script;
  expect(shared.ok()).toBe(true);
  expect(shared.headers()["cross-origin-resource-policy"]).toBe("cross-origin");

  const content = frame.contentFrame();
  await expect(
    content.getByRole("heading", { name: "工作总览", exact: true }),
  ).toBeVisible();
  await content.getByRole("button", { name: "角色讨论", exact: true }).click();
  await content
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-analyst");
  await expect(content.getByLabel("Agent", { exact: true })).toHaveValue(
    /software-development\.agent-.*-analyst:/,
  );
  await expect(page).toHaveURL(/tab=discussion/);
});

test("电商表单在隔离页面中保存并通过项目事件刷新另一标签页", async ({
  page,
  context,
}) => {
  await page.goto("/?domain=ecommerce-outbound");
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await frame
    .locator("main")
    .getByRole("button", { name: "新建店铺项目", exact: true })
    .click();
  await frame
    .getByRole("textbox", { name: "店铺项目名称" })
    .fill("沙箱验收店铺");
  await frame.getByRole("button", { name: "创建", exact: true }).click();
  await page.waitForURL((url) => Boolean(url.searchParams.get("project_id")));
  const observer = await context.newPage();
  await observer.goto(page.url());
  const other = observer.frameLocator("iframe.domain-sandbox-frame");
  const list = other.getByRole("region", { name: "订单列表" });
  await expect(list).toBeVisible();
  const order = list.getByRole("button", {
    name: "SANDBOX-ORDER-001",
    exact: true,
  });
  await expect(order).toHaveCount(0);

  await frame.getByRole("heading", { name: "新建订单", exact: true }).click();
  await frame.getByLabel("订单号", { exact: true }).fill("SANDBOX-ORDER-001");
  await frame.getByRole("button", { name: "录入订单", exact: true }).click();
  await expect(order).toBeVisible();
  await frame.getByRole("button", { name: "履约设置", exact: true }).click();
  await expect(
    frame.getByRole("heading", { name: "履约设置", exact: true }),
  ).toBeVisible();
});
