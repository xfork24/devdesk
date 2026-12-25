// Two packages enabled: their shared pages are listed once, outside every package.
import { randomUUID } from "node:crypto";
import { onboardingPackage, softwarePackage } from "../support/artifacts";
import { expect, test, type Kernel } from "../support/kernel";

test.use({
  forceDomainIframe: true,
  offlineDocker: true,
  domainPackages: [softwarePackage, onboardingPackage],
});

const SHARED = ["角色讨论", "流程与规范", "角色与代理", "基础组件", "历史记录"];

async function domainEpoch(kernel: Kernel, id: string) {
  const reply = await kernel.rpc("query.domain.active", { domain_id: id });
  const { domains } = reply.result as {
    domains: { id: string; epoch: number }[];
  };
  return domains.find((domain) => domain.id === id)!.epoch;
}

async function createProject(kernel: Kernel, domain: string, title: string) {
  const reply = await kernel.rpc("domain.project.create", {
    domain_id: domain,
    epoch: await domainEpoch(kernel, domain),
    title,
    command_id: randomUUID(),
  });
  expect(reply.error).toBeUndefined();
  return (reply.result as { id: string }).id;
}

test("公共页面只在外层列出一次，条目标明来源并可按来源过滤", async ({
  page,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("/");
  const outer = page.getByRole("navigation", { name: "工作台导航" });
  for (const name of SHARED)
    await expect(outer.getByRole("button", { name, exact: true })).toHaveCount(
      1,
    );
  // A package keeps only its own entries.
  await page.goto("/?domain=software-development");
  await expect(
    page.getByRole("button", { name: "项目设置", exact: true }),
  ).toBeVisible();
  for (const name of SHARED)
    await expect(
      page
        .locator(".domain-sidebar-children")
        .getByRole("button", { name, exact: true }),
    ).toHaveCount(0);

  await outer.getByRole("button", { name: "角色与代理", exact: true }).click();
  const list = page.locator(".configuration-list");
  const architect = list.getByRole("button", { name: /^Domain Architect\b/ });
  const developer = list.getByRole("button", {
    name: /^Software Developer\b/,
  });
  await expect(architect).toContainText("DO");
  await expect(developer).toContainText("SD");

  const sources = list.getByRole("group", { name: "来源" });
  await sources.getByRole("button", { name: "DO", exact: true }).click();
  await expect(architect).toBeVisible();
  await expect(developer).toHaveCount(0);
  await sources.getByRole("button", { name: "全部", exact: true }).click();
  await expect(developer).toBeVisible();

  await list.getByRole("searchbox").fill("software developer");
  await expect(developer).toBeVisible();
  await expect(architect).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("Agent 按角色两级折叠，搜索展开匹配的角色", async ({ page }) => {
  await page.goto("/?view=core&tab=actors&config_tab=agent");
  const list = page.locator(".configuration-list");
  const groups = list.locator(".configuration-group-toggle");
  // Two packages' seven roles each, and the platform's.
  await expect.poll(() => groups.count()).toBeGreaterThanOrEqual(14);
  const group = list.getByRole("button", { name: /^Software Architect\b/ });
  await expect(group).toContainText("SD");
  await expect(group).toHaveAttribute("aria-expanded", "false");
  await group.click();
  await expect(group).toHaveAttribute("aria-expanded", "true");
  await expect(
    list.getByRole("button", { name: /^Pi · GLM 5\.3 Flash/ }).first(),
  ).toBeVisible();
  await list.getByRole("searchbox").fill("domain architect opencode");
  await expect(
    list.getByRole("button", { name: /^Domain Architect\b/ }),
  ).toHaveAttribute("aria-expanded", "true");
  await expect(
    list.getByRole("button", { name: /^OpenCode · / }).first(),
  ).toBeVisible();
});

test("Agent 分组默认全部折叠且左对齐，指向某个 Agent 的链接才展开它", async ({
  page,
}) => {
  await page.goto("/?view=core&tab=actors&config_tab=agent");
  const list = page.locator(".configuration-list");
  const groups = list.locator(".configuration-group-toggle");
  // The first agent is selected into the form, and its role stays closed.
  await expect(
    page.locator("form.actor-configuration-form input").first(),
  ).not.toHaveValue("");
  await expect.poll(() => groups.count()).toBeGreaterThanOrEqual(14);
  await expect(
    list.locator('.configuration-group-toggle[aria-expanded="true"]'),
  ).toHaveCount(0);
  const offsets = await groups.evaluateAll((buttons) =>
    buttons.map(
      (button) =>
        button.querySelector("strong")!.getBoundingClientRect().left -
        button.getBoundingClientRect().left,
    ),
  );
  expect(Math.max(...offsets)).toBeLessThan(48);

  const linked = new URL(page.url()).searchParams.get("config_object")!;
  await page.goto(
    `/?view=core&tab=actors&config_tab=agent&config_object=${encodeURIComponent(linked)}`,
  );
  await expect(
    list.locator('.configuration-group-toggle[aria-expanded="true"]'),
  ).toHaveCount(1);
});

test("修订一个包的 Role 只改变该包", async ({ page, kernel }) => {
  await page.goto("/?view=core&tab=actors&config_tab=role");
  const list = page.locator(".configuration-list");
  await list.getByRole("button", { name: /^Domain Architect\b/ }).click();
  const form = page.locator("form.actor-configuration-form");
  await form.getByRole("button", { name: "编辑 Role", exact: true }).click();
  await form.getByLabel("Role 名称").fill("Domain Architect 修订");
  await form.getByRole("button", { name: /保存/ }).click();
  await expect(
    list.getByRole("button", { name: /^Domain Architect 修订/ }),
  ).toContainText("DO");
  const names = async (domain: string) => {
    const reply = await kernel.rpc("query.configuration_index", {
      kind: "role",
      domain_id: domain,
      domain_epoch: await domainEpoch(kernel, domain),
    });
    return (reply.result as { records: { name: string }[] }).records.map(
      (record) => record.name,
    );
  };
  expect(await names("domain-onboarding")).toContain("Domain Architect 修订");
  expect(await names("software-development")).not.toContain(
    "Domain Architect 修订",
  );
});

test("讨论和历史先选项目，项目标明所属包", async ({ page, kernel }) => {
  const software = await createProject(
    kernel,
    "software-development",
    "研发甲",
  );
  const onboarding = await createProject(kernel, "domain-onboarding", "接入乙");
  await page.goto("/");
  const outer = page.getByRole("navigation", { name: "工作台导航" });
  const entry = outer.getByRole("button", { name: "角色讨论", exact: true });
  await entry.click();
  const scope = page.getByLabel("讨论范围");
  await expect(scope.locator("option", { hasText: "SD · 研发甲" })).toHaveCount(
    1,
  );
  await expect(scope.locator("option", { hasText: "DO · 接入乙" })).toHaveCount(
    1,
  );
  await scope.selectOption(onboarding);
  await expect(page).toHaveURL(/domain=domain-onboarding.*tab=discussion/);
  await expect(entry).toHaveAttribute("aria-current", "page");
  await expect(
    page
      .frameLocator("iframe.domain-sandbox-frame")
      .getByRole("heading", { name: "角色讨论" }),
  ).toBeVisible();
  await page.getByLabel("讨论项目").selectOption(software);
  await expect(page).toHaveURL(/domain=software-development.*tab=discussion/);
  await page.getByLabel("讨论项目").selectOption("");
  await expect(page).toHaveURL(/view=core/);
  await expect(page).toHaveURL(/tab=discussion/);

  await outer.getByRole("button", { name: "历史记录", exact: true }).click();
  await page.getByLabel("历史范围").selectOption(software);
  await expect(
    page.getByRole("region", { name: "历史记录", exact: true }),
  ).toBeVisible();
  await expect(page).toHaveURL(new RegExp(`history_project=${software}`));
});

test("指向包内旧页面的链接打开外层页面，返回不会循环", async ({ page }) => {
  await page.goto("/?domain=software-development");
  await expect(
    page.getByRole("button", { name: "项目设置", exact: true }),
  ).toBeVisible();
  await page.goto(
    "/?domain=domain-onboarding&view=domain-onboarding.home&tab=actors&config_tab=role",
  );
  await expect(page).toHaveURL(/view=core/);
  await expect(page).toHaveURL(/tab=actors/);
  await expect(page.getByRole("heading", { name: "角色与代理" })).toBeVisible();
  await page.goBack();
  await expect(page).not.toHaveURL(/tab=actors/);
});

test("不带页面名的旧链接直接打开外层页面", async ({ page }) => {
  await page.goto("/?tab=components&config_tab=model");
  await expect(page).toHaveURL(/view=core/);
  await expect(page).toHaveURL(/tab=components/);
  await expect(page.getByRole("heading", { name: "基础组件" })).toBeVisible();
});
