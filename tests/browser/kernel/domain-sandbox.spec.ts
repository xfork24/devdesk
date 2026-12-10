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

test.describe("隔离讨论", () => {
  test.use({ offlineDocker: true, forceDomainIframe: true });

  for (const [domain, role] of [
    ["software-development", "software-development.role-analyst"],
    ["ecommerce-outbound", "ecommerce-outbound.role-outbound-manager"],
  ]) {
    test(`${domain} 在 iframe 调用会话列表、角色经验和讨论启动`, async ({
      page,
    }) => {
      const replyFor = (method: string) =>
        page.waitForResponse(
          (response) =>
            new URL(response.url()).pathname === "/rpc" &&
            response.request().postDataJSON()?.method === method,
        );
      await page.goto(`/?domain=${domain}`);
      const frame = page.frameLocator("iframe.domain-sandbox-frame");
      const sessions = replyFor("query.sessions");
      await frame
        .getByRole("button", { name: "角色讨论", exact: true })
        .click();
      await frame.getByLabel("讨论角色", { exact: true }).selectOption(role);
      const list = await (await sessions).json();
      expect(list.error).toBeUndefined();
      expect(list.result.sessions).toEqual([]);

      const experience = replyFor("query.role_experience");
      await frame.getByText("角色经验", { exact: true }).click();
      const directory = await (await experience).json();
      expect(directory.error).toBeUndefined();
      expect(directory.result.total).toBe(0);

      const opened = replyFor("session.open");
      const button = frame.getByRole("button", {
        name: "开始 / 续用讨论",
        exact: true,
      });
      await button.click();
      const admission = await (await opened).json();
      expect(admission.error?.data?.code, JSON.stringify(admission)).toBe(
        "docker_daemon_unavailable",
      );
      await expect(button.locator("..").getByRole("alert")).toBeVisible();
    });
  }
});

test("软件开发的隔离页面使用预期的浏览器与 RPC 权限", async ({
  page,
  context,
}) => {
  const response = page.waitForResponse((reply) =>
    new URL(reply.url()).pathname.startsWith("/domain-sandbox/"),
  );
  const capability = page.waitForResponse(
    (reply) =>
      new URL(reply.url()).pathname === "/rpc" &&
      reply.request().postDataJSON()?.method === "query.domain.sandbox",
  );
  const script = page.waitForResponse((reply) => {
    const path = new URL(reply.url()).pathname;
    return (
      path.startsWith("/sandbox-assets/") && path.endsWith("/devdesk-ui.mjs")
    );
  });
  const outer = await page.goto("/?domain=software-development");
  expect(outer?.headers()["content-security-policy"]).toContain(
    "frame-ancestors 'none'",
  );
  const frame = page.locator("iframe.domain-sandbox-frame");
  await expect(frame).toHaveAttribute(
    "sandbox",
    "allow-scripts allow-forms allow-modals",
  );
  const headers = (await response).headers();
  expect(headers["content-security-policy"]).toContain("connect-src 'none'");
  expect(headers["content-security-policy"]).toContain("form-action 'none'");
  expect(headers["content-security-policy"]).toContain(
    "frame-ancestors 'self'",
  );
  expect(headers["cache-control"]).toBe("no-store");
  expect(headers["set-cookie"]).toBeUndefined();
  const sessionFlags = (await context.cookies(page.url()))
    .filter(({ name }) => name.startsWith("devdesk_session_"))
    .map(({ httpOnly, sameSite }) => ({ httpOnly, sameSite }));
  expect(sessionFlags).toEqual([{ httpOnly: true, sameSite: "Strict" }]);

  const { methods } = (await (await capability).json()).result;
  expect(methods).toEqual(
    expect.arrayContaining([
      "query.project_directory",
      "query.sessions",
      "query.archived_work_cache",
    ]),
  );
  expect(methods).not.toContain("query.workflow_driver");
  expect(methods).not.toContain("domain.trust.add");
  expect(methods).not.toContain("extension.external.register");
  const shared = await script;
  expect(shared.ok()).toBe(true);
  expect(shared.headers()["cross-origin-resource-policy"]).toBe("cross-origin");

  const content = frame.contentFrame();
  await expect(
    content.getByRole("heading", { name: "工作总览", exact: true }),
  ).toBeVisible();
  expect(await content.locator("html").evaluate(() => self.origin)).toBe(
    "null",
  );
  await content.getByRole("button", { name: "角色讨论", exact: true }).click();
  await content
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-analyst");
  await expect(content.getByLabel("Agent", { exact: true })).toHaveValue(
    /software-development\.agent-.*-analyst:/,
  );
  await expect(page).toHaveURL(/tab=discussion/);
});

test("停用领域后撤回隔离页面的资产访问，其他领域仍可打开", async ({
  page,
  kernel,
}) => {
  const domain = "software-development";
  const asset = page.waitForResponse((reply) => {
    const path = new URL(reply.url()).pathname;
    return (
      path.startsWith("/sandbox-assets/") &&
      path.endsWith("/domain/ui/web/workbench.mjs")
    );
  });
  await page.goto(`/?domain=${domain}`);
  const frame = page.locator(`iframe[src^="/domain-sandbox/${domain}/"]`);
  await expect(frame).toBeVisible();
  const before = await asset;
  expect(before.ok()).toBe(true);

  const status = await kernel.rpc("query.domain.active", { domain_id: domain });
  expect(status.error).toBeUndefined();
  const current = status.result!;
  const stopped = await kernel.rpc("domain.deactivate", {
    digest: (current.active as { digest: string }).digest,
    epoch: current.epoch,
  });
  expect(stopped.error).toBeUndefined();
  await expect(frame).toHaveCount(0);
  const after = await page.request.get(before.url());
  expect(after.status()).toBe(404);

  await page.goto("/?domain=ecommerce-outbound");
  await expect(
    page
      .frameLocator("iframe.domain-sandbox-frame")
      .getByRole("heading", { name: "履约工作台", exact: true }),
  ).toBeVisible();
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
