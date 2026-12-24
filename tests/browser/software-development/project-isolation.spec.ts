import { openLoadedPackages } from "../support/workbench-nav";
import { operationCall } from "../support/service-operation";
import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures";
import { workbenchCall } from "../support/domain";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

async function rpc(page: Page, method: string, params: object = {}) {
  const response = await page.request.post("/rpc", {
    data: await workbenchCall(page, method, params),
  });
  const value = await response.json();
  expect(value.error).toBeUndefined();
  return value.result;
}

test("两个前端独立显示项目仓库位置，刷新继续使用标签页 URL", async ({
  page,
  browser,
  kernel,
}) => {
  await page.goto("/?domain=software-development");
  if ((await (await page.request.get("/capabilities")).json()).setup_required) {
    await page
      .getByLabel("数据目录")
      .fill(mkdtempSync(join(tmpdir(), "devdesk-project-isolation-")));
    await page.getByRole("button", { name: "初始化 / 打开数据集" }).click();
    await expect(page.getByLabel("数据目录")).toHaveCount(0);
  }
  await expect(
    page.getByRole("button", { name: "项目设置", exact: true }),
  ).toBeVisible();
  const paths = ["A", "B"].map((name) =>
    join(tmpdir(), `devdesk-isolated-${name}`, "repository"),
  );
  const projects = await Promise.all(
    ["A", "B"].map((name) =>
      rpc(page, "project.create", {
        command_id: crypto.randomUUID(),
        payload: {
          title: `独立项目 ${name}`,
          repository: `fixture/isolated-${name}`,
        },
      }),
    ),
  );
  const [a, b] = projects.map((project) => project.id as string);
  await Promise.all(
    [a, b].map((id, index) =>
      expect(async () => {
        const workspace = await rpc(page, "query.workspace", {
          project_id: id,
        });
        await rpc(page, "project.update", {
          project_id: id,
          command_id: crypto.randomUUID(),
          target: id,
          expected_revision: workspace.active_project.revision,
          payload: { workspace: paths[index] },
        });
      }).toPass({ timeout: 5_000 }),
    ),
  );
  const other = await browser.newContext();
  await kernel.authenticate(other);
  const opens: string[] = [];
  page.on("request", (request) => {
    if (request.url().endsWith("/rpc")) {
      const method = operationCall(request)?.method;
      if (["project.open", "project.open_github"].includes(method))
        opens.push(method);
    }
  });
  const dataPanel = (front: Page) =>
    front.locator("section").filter({
      has: front.getByRole("heading", { name: "数据与运行", exact: true }),
    });
  const repositoryRow = (front: Page) =>
    dataPanel(front)
      .locator(".setting-row")
      .filter({
        has: front.getByRole("heading", {
          name: "repository 位置",
          exact: true,
        }),
      });
  try {
    const second = await other.newPage();
    await Promise.all([
      page.goto(`/?tab=settings&project_id=${a}`),
      second.goto(`/?tab=settings&project_id=${b}`),
    ]);
    for (const [front, path] of [
      [page, paths[0]],
      [second, paths[1]],
    ] as const) {
      const row = repositoryRow(front);
      await expect(
        row.getByRole("heading", { name: "repository 位置", exact: true }),
      ).toBeVisible();
      await expect(row.locator("code")).toHaveText(path);
      await expect(row.getByRole("button")).toHaveCount(0);
      await expect(row).not.toContainText("并发");
    }
    await openLoadedPackages(page);
    for (const id of [b, a, b, a]) {
      await page.getByLabel("当前项目", { exact: true }).selectOption(id);
      await expect(page).toHaveURL(new RegExp(`project_id=${id}`));
      await expect(repositoryRow(page).locator("code")).toHaveText(
        id === a ? paths[0] : paths[1],
      );
      await expect(second.getByLabel("当前项目", { exact: true })).toHaveValue(
        b,
      );
      await expect(second).toHaveURL(new RegExp(`project_id=${b}`));
      await expect(repositoryRow(second).locator("code")).toHaveText(paths[1]);
    }
    await page.reload();
    await expect(page.getByLabel("当前项目", { exact: true })).toHaveValue(a);
    await expect(repositoryRow(page).locator("code")).toHaveText(paths[0]);
    await expect(second.getByLabel("当前项目", { exact: true })).toHaveValue(b);
    const blank = await other.newPage();
    await blank.goto("/?tab=settings");
    await expect(blank.getByLabel("当前项目", { exact: true })).toHaveValue("");
    await expect(
      blank
        .getByLabel("当前项目", { exact: true })
        .locator(`option[value="${a}"]`),
    ).toHaveCount(1);
    await expect(
      blank
        .getByLabel("当前项目", { exact: true })
        .locator(`option[value="${b}"]`),
    ).toHaveCount(1);
    await expect(
      blank.getByRole("heading", { name: "repository 位置", exact: true }),
    ).toHaveCount(0);
    await blank.close();
    expect(opens).toEqual([]);
  } finally {
    await other.close();
  }
});
