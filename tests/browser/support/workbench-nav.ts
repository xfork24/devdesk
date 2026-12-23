import { expect, type Page } from "@playwright/test";

/** An entry of the outer workbench navigation, where the shared pages are listed. */
export function sharedEntry(page: Page, name: string) {
  return page
    .getByRole("navigation", { name: "工作台导航" })
    .getByRole("button", { name, exact: true });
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
