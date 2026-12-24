import { expect, type Locator, type Page } from "@playwright/test";

/** An entry of the outer workbench navigation, where the shared pages are listed. */
export function sharedEntry(page: Page, name: string) {
  return page
    .getByRole("navigation", { name: "工作台导航" })
    .getByRole("button", { name, exact: true });
}

/** Opens the "已加载领域包" group, which holds every package and starts closed. */
export async function openLoadedPackages(page: Page) {
  const group = page
    .getByRole("navigation", { name: "工作台管理" })
    .getByRole("button", { name: "已加载领域包", exact: true });
  await expect(group).toBeVisible();
  if ((await group.getAttribute("aria-expanded")) !== "true")
    await group.click();
  await expect(group).toHaveAttribute("aria-expanded", "true");
  return group;
}

/** A package's discussion is reached through the shared entry: the scope chosen there,
 * "SD · 不指定项目" or "SD · <project title>", opens the package's own page. */
export async function openPackageDiscussion(page: Page, scope: string) {
  await sharedEntry(page, "角色讨论").click();
  await page
    .getByLabel("讨论范围", { exact: true })
    .selectOption({ label: scope });
  // The picker above the package's page; its own 讨论范围 selector is inside it.
  await expect(page.getByLabel("讨论项目", { exact: true })).toBeVisible();
}

/** An entry inside a package's own menu. A shared page closes that menu, so the package
 * is opened first. */
export async function openPackageEntry(
  page: Page,
  packageId: string,
  name: string,
) {
  const sidebar = page.locator("aside.sidebar");
  await openLoadedPackages(page);
  await sidebar.getByRole("button", { name: packageId, exact: true }).click();
  await sidebar
    .locator(".domain-sidebar-children")
    .getByRole("button", { name, exact: true })
    .click();
}

/** Opens every role of the agent tree and returns its agents, which are listed only
 * while their role is open. */
export async function openAgentRoles(list: Locator) {
  const roles = list.locator(".configuration-group-toggle");
  await expect(roles.first()).toBeVisible();
  const closed = roles.and(list.locator('[aria-expanded="false"]'));
  while (await closed.count()) await closed.first().click();
  return list.locator("button:has(strong):not(.configuration-group-toggle)");
}
