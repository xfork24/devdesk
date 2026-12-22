import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "../support/kernel";

const root = fileURLToPath(new URL("../../../", import.meta.url));
test.use({
  forceDomainIframe: true,
  offlineDocker: true,
  domainPackages: async ({ browserName }, use) => {
    const dir = mkdtempSync(
      resolve(tmpdir(), "service-nav-" + browserName + "-"),
    );
    try {
      const build = (...args: string[]) =>
        execFileSync("node", [
          resolve(root, "sdk/domain/cli/devdesk-domain.mjs"),
          ...args,
        ]);
      const source = resolve(dir, "source");
      const archive = resolve(dir, "services.zip");
      build("init", "acme.tools", source, "--layout", "v3");
      build("add-service", "echo", source);
      build("build", source, "--out", archive);
      const receiver = resolve(dir, "receiver.zip");
      execFileSync(
        process.env.DEVDESK_PYTHON || resolve(root, ".venv/bin/python3"),
        [resolve(root, "plugins/domain-onboarding/build.py"), receiver],
      );
      await use([archive, receiver]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
});

test("标准服务包只列服务，包名返回总览，两处入口直达同一项目", async ({
  page,
  kernel,
}) => {
  const domain_id = "acme.tools";
  const active = await kernel.rpc("query.domain.active", { domain_id });
  const domains = active.result!.domains as {
    id: string;
    targets: unknown[] | null;
    contributions: unknown[];
  }[];
  expect(domains.find((d) => d.id === domain_id)).toMatchObject({
    targets: null,
    contributions: [],
    businesses: [
      { entry: null, services: [{ id: "acme.tools.echo", version: 1 }] },
    ],
  });
  const project = await kernel.rpc("domain.project.create", {
    domain_id,
    epoch: active.result!.epoch,
    title: "业务项目",
    command_id: crypto.randomUUID(),
  });
  expect(project.error).toBeUndefined();
  const projectId = String(project.result!.id);
  const sidebar = page.locator("aside.sidebar");
  const parent = sidebar.getByRole("button", { name: domain_id, exact: true });
  const children = sidebar.locator(".domain-sidebar-children");
  const service = children.getByRole("button", { name: "echo", exact: true });
  const overview = page.getByRole("region", { name: "领域包概览" });
  const enter = overview.getByRole("button", { name: "进入echo" });
  const form = page.getByRole("heading", {
    name: "echo",
    exact: true,
    level: 2,
  });
  async function checkMenu() {
    await expect(children.getByRole("button")).toHaveText(["echo"]);
    await expect(children.getByRole("combobox")).toHaveCount(0);
    await expect(page.locator("iframe.domain-sandbox-frame")).toHaveCount(0);
    await expect(page.getByText(/新增业务|添加新业务|选择项目/)).toHaveCount(0);
  }
  await page.goto("/?domain=acme.tools&view=service%3Aacme.tools.echo%401");
  await expect(form).toBeVisible();
  await checkMenu();
  expect(new URL(page.url()).searchParams.get("project_id")).toBe(projectId);
  await page.goto("/?domain=acme.tools");
  await expect(enter).toBeVisible();
  await page.goto("/?domain=acme.tools&view=acme.tools.business-directory");
  await checkMenu();
  await expect(enter).toBeVisible();
  await service.click();
  await expect(form).toBeVisible();
  await checkMenu();
  await expect(service).toHaveAttribute("aria-current", "page");
  const direct = page.url();
  expect(new URL(direct).searchParams.get("project_id")).toBe(projectId);
  expect(new URL(direct).searchParams.get("view")).toBe(
    "service:acme.tools.echo@1",
  );
  await page.reload();
  await expect(form).toBeVisible();
  await parent.click();
  await expect(enter).toBeVisible();
  await checkMenu();
  await enter.click();
  await expect(page).toHaveURL(direct);
  await expect(form).toBeVisible();
  await page.goBack();
  await expect(enter).toBeVisible();
});

test("服务历史按提交删除，刷新后不再显示，原回执失效且其他提交仍可查", async ({
  page,
  kernel,
}) => {
  const domain_id = "acme.tools";
  const active = await kernel.rpc("query.domain.active", { domain_id });
  const domains = active.result!.domains as {
    id: string;
    targets: unknown[] | null;
    contributions: unknown[];
  }[];
  expect(domains.find((d) => d.id === domain_id)).toMatchObject({
    targets: null,
    contributions: [],
    businesses: [
      { entry: null, services: [{ id: "acme.tools.echo", version: 1 }] },
    ],
  });
  const project = await kernel.rpc("domain.project.create", {
    domain_id,
    epoch: active.result!.epoch,
    title: "历史提交测试",
    command_id: crypto.randomUUID(),
  });
  const project_id = String(project.result!.id);
  const scope = { project_id, service: "acme.tools.echo", version: 1 };
  await page.goto(
    `/?domain=${domain_id}&project_id=${project_id}&view=service:acme.tools.echo@1`,
  );
  async function submit(text: string) {
    await page.getByLabel("text", { exact: true }).fill(text);
    await page.getByRole("button", { name: "提交", exact: true }).click();
    const status = page.getByText(/^已提交 [0-9a-f-]{36}$/);
    await expect(status).toBeVisible();
    const id = (await status.innerText()).split(" ")[1];
    const row = page.getByRole("article").filter({ hasText: id });
    await expect(row).toContainText("已交付", { timeout: 20000 });
    return { id, row };
  }
  const keep = await submit("保留");
  const remove = await submit("删除此项");
  const button = remove.row.getByRole("button", { name: "删除", exact: true });
  for (const accept of [false, true]) {
    const question = page.waitForEvent("dialog");
    const click = button.click();
    const dialog = await question;
    const message = dialog.message();
    if (accept) await dialog.accept();
    else await dialog.dismiss();
    await click;
    expect(message).toContain(remove.id);
    expect(message).toContain("生成文件");
    expect(message).toContain("无法撤销");
    if (!accept) await expect(button).toBeEnabled();
  }
  await expect(remove.row).toHaveCount(0);
  await expect(page.getByText("已提交 " + remove.id)).toHaveCount(0);
  await page.reload();
  await expect(keep.row).toContainText("已交付");
  await expect(remove.row).toHaveCount(0);
  const receipt = await kernel.rpc("service.get", {
    ...scope,
    request_id: remove.id,
  });
  expect(receipt.error).toBeDefined();
  const list = await kernel.rpc("service.list_requests", scope);
  expect(list.result?.items).toMatchObject([{ request_id: keep.id }]);
});
