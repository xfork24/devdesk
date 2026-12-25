// What the shared pages do with the projects of enabled packages.
import { randomUUID } from "node:crypto";
import { onboardingPackage, softwarePackage } from "../support/artifacts";
import { expect, test, type Kernel } from "../support/kernel";

test.use({
  forceDomainIframe: true,
  offlineDocker: true,
  domainPackages: [softwarePackage, onboardingPackage],
});

async function createProject(kernel: Kernel, domain: string, title: string) {
  const active = await kernel.rpc("query.domain.active", { domain_id: domain });
  const { domains } = active.result as {
    domains: { id: string; epoch: number }[];
  };
  const reply = await kernel.rpc("domain.project.create", {
    domain_id: domain,
    epoch: domains.find((entry) => entry.id === domain)!.epoch,
    title,
    command_id: randomUUID(),
  });
  expect(reply.error).toBeUndefined();
  return (reply.result as { id: string }).id;
}

test("包内项目的历史可以读取", async ({ page, kernel }) => {
  const project = await createProject(kernel, "software-development", "研发甲");
  await page.goto("/?view=history");
  // The Host refuses a package's project unless the call names the package.
  const answered = page.waitForResponse((response) => {
    const body = response.request().postData() ?? "";
    return body.includes('"query.history"') && body.includes(project);
  });
  await page.getByLabel("历史范围").selectOption(project);
  const response = await answered;
  expect(response.request().postData()).toContain('"domain_epoch"');
  expect((await response.json()).error).toBeUndefined();
});

test("一个包读取失败时其他包的项目仍可选择", async ({ page, kernel }) => {
  await createProject(kernel, "domain-onboarding", "接入乙");
  await page.route("**/rpc", async (route) => {
    const body = route.request().postData() ?? "";
    if (
      body.includes("query.project_directory") &&
      body.includes('"software-development"')
    )
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: JSON.parse(body).id,
          error: { code: -32000, message: "领域正在切换" },
        },
      });
    return route.continue();
  });
  await page.goto("/?view=core&tab=discussion");
  const scope = page.getByLabel("讨论范围");
  await expect(scope.locator("option", { hasText: "DO · 接入乙" })).toHaveCount(
    1,
  );
  await expect(page.getByRole("button", { name: "重试" })).toBeVisible();
});

test("Standard 选项标明来源，角色可指定包内项目", async ({ page, kernel }) => {
  await createProject(kernel, "software-development", "研发甲");
  await page.goto("/?view=core&tab=workflows&config_tab=standard");
  await expect(
    page.getByLabel("查看 Standard").locator("option", { hasText: "· SD" }),
  ).not.toHaveCount(0);

  await page.goto("/?view=core&tab=actors&config_tab=role");
  await page
    .locator(".configuration-list")
    .getByRole("button", { name: /^Software Developer\b/ })
    .click();
  const form = page.locator("form.actor-configuration-form");
  await form.getByRole("button", { name: "编辑 Role", exact: true }).click();
  await form.getByLabel("Role Scope").selectOption("projects");
  await expect(form.locator("option", { hasText: "研发甲" })).toHaveCount(1);
});

test("不指定项目也能和包里的角色讨论", async ({ page, kernel }) => {
  // A package with a project of its own still offers the discussion without one.
  await createProject(kernel, "software-development", "研发甲");
  await page.goto("/");
  const outer = page.getByRole("navigation", { name: "工作台导航" });
  const entry = outer.getByRole("button", { name: "角色讨论", exact: true });
  await entry.click();
  await page.getByLabel("讨论范围").selectOption({ label: "SD · 不指定项目" });
  await expect(page).toHaveURL(/domain=software-development/);
  await expect(page).not.toHaveURL(/project_id/);
  await expect(entry).toHaveAttribute("aria-current", "page");
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await frame
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-analyst");
  await expect(frame.getByLabel("讨论范围", { exact: true })).toHaveValue(
    "global",
  );
  // The bar above the package's page chooses the project; the page's own selector stays.
  await expect(page.getByLabel("讨论项目")).toHaveValue(
    "@software-development",
  );
  await page.getByLabel("讨论项目").selectOption({ label: "DO · 不指定项目" });
  await expect(page).toHaveURL(/domain=domain-onboarding/);
});
