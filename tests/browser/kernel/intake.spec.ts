import { readFileSync } from "node:fs";
import { softwarePackage, intakePackage } from "../support/artifacts";
import { test as kernelTest, expect } from "../support/kernel";

const test = kernelTest.extend({
  domainPackages: [intakePackage],
  trustedInlinePackages: true,
});

kernelTest(
  "批量审阅领域 ZIP 时坏包不影响其他文件，安装需要逐项确认",
  async ({ page }) => {
    await page.goto("/?view=packages");
    const picker = page.getByLabel("领域 ZIP");
    await picker.setInputFiles([
      {
        name: "intake-register.zip",
        mimeType: "application/zip",
        buffer: readFileSync(intakePackage),
      },
      {
        name: "invalid.zip",
        mimeType: "application/zip",
        buffer: Buffer.from("not a ZIP"),
      },
      {
        name: "software-development.zip",
        mimeType: "application/zip",
        buffer: readFileSync(softwarePackage),
      },
    ]);
    await page.getByRole("button", { name: "审阅权限", exact: true }).click();
    await expect(
      page.getByRole("alert", { name: "审阅失败的文件" }),
    ).toContainText("invalid.zip");
    const installed = page.getByRole("list", { name: "已安装的领域包" });
    await expect(installed.locator(".domain-package-row")).toHaveCount(0);
    for (const id of ["intake-register", "software-development"]) {
      await page
        .getByRole("article", { name: new RegExp(`^审阅 ${id} `) })
        .getByRole("button", { name: "确认安装" })
        .click();
    }
    await expect(installed.locator(".domain-package-row")).toHaveCount(2);
    await expect(installed).toContainText("intake-register");
    await expect(installed).toContainText("software-development");
    await expect(page.locator(".domain-management-summary")).toContainText(
      /已激活\s*0\s*个领域/,
    );
    await page.reload();
    await expect(installed.locator(".domain-package-row")).toHaveCount(2);
  },
);

test("忙碌的领域仍可与其他领域共存，强制操作只针对该领域", async ({
  page,
  kernel,
}) => {
  const installed = await kernel.rpc("domain.install", {
    archive: kernel
      .packageBytes(readFileSync(softwarePackage))
      .toString("base64"),
  });
  expect(installed.error).toBeUndefined();
  const initial = (await kernel.rpc("query.domain.active")).result!;
  const digest = (initial.active as { digest: string }).digest;
  const title = "在办来件项目";
  await page.goto("/?domain=intake-register");
  await page
    .locator("aside.sidebar")
    .getByRole("button", { name: "新建登记项目", exact: true })
    .click();
  await page.getByLabel("登记项目名称").fill(title);
  await page.getByRole("button", { name: "创建", exact: true }).click();
  await page.getByRole("heading", { name: "新建来件", exact: true }).click();
  const saving = page.waitForResponse(
    (response) =>
      response.request().postDataJSON()?.method === "domain.entity.put",
  );
  await page.getByLabel("来件标题").fill("来件一");
  await page.getByRole("button", { name: "录入来件", exact: true }).click();
  const saved = await (await saving).json();
  expect(saved.error).toBeUndefined();
  const letter = saved.result;
  const started = await kernel.rpc("domain.workflow.start", {
    epoch: initial.epoch,
    project_id: letter.project_id,
    entity_id: letter.id,
    expected_revision: letter.revision,
    command_id: crypto.randomUUID(),
    workflow_ref: "intake-register.register:1",
    mode: "manual",
  });
  expect(started.error).toBeUndefined();
  const blockedRemoval = await kernel.rpc("domain.project.remove", {
    epoch: initial.epoch,
    project_id: letter.project_id,
    command_id: crypto.randomUUID(),
  });
  expect(blockedRemoval.error).toMatchObject({
    data: { code: "domain_busy" },
    message: `请先结束项目「${title}」的在途领域工作流或核对仓库操作`,
  });

  const openPackages = () =>
    page.getByRole("button", { name: "领域管理", exact: true }).click();
  await openPackages();
  const list = page.getByRole("list", { name: "已安装的领域包" });
  const intake = list.getByRole("listitem", { name: /^intake-register / });
  const software = list.getByRole("listitem", {
    name: /^software-development /,
  });
  const forceIntake = intake.getByRole("checkbox", { name: "强制" });
  const forceSoftware = software.getByRole("checkbox", { name: "强制" });
  const activateSoftware = software.getByRole("button", { name: "激活" });
  const unloadIntake = intake.getByRole("button", { name: "卸载" });
  const deleteIntake = intake.getByRole("button", { name: "删除" });
  const error = page.getByRole("alert");
  await expect(forceIntake).not.toBeChecked();
  await expect(deleteIntake).toBeDisabled();
  const activating = page.waitForResponse(
    (response) =>
      response.url().endsWith("/rpc") &&
      response.request().postDataJSON()?.method === "domain.activate",
    { timeout: 60_000 },
  );
  await activateSoftware.click();
  const activated = await (await activating).json();
  expect(activated.error).toBeUndefined();
  await expect(page.getByRole("heading", { name: "功能开发" })).toBeVisible();

  await openPackages();
  await expect(page.locator(".domain-management-summary")).toContainText(
    /已激活\s*2\s*个领域/,
  );
  await intake.getByRole("button", { name: "打开" }).click();
  await expect(
    page.getByRole("heading", { name: "来件登记", exact: true }),
  ).toBeVisible();
  const active = (await kernel.rpc("query.domain.active")).result!;
  const workflow = await kernel.rpc("query.domain.workflow", {
    domain_id: "intake-register",
    epoch: active.epoch,
    project_id: letter.project_id,
    execution_id: started.result?.execution_id,
  });
  expect(workflow.result?.runtime).toMatchObject({ status: "queued" });
  const stale = await kernel.rpc("domain.deactivate", {
    digest,
    epoch: Number(initial.epoch) - 1,
    force: true,
  });
  expect(stale.error).toMatchObject({
    data: { code: "domain_epoch_conflict" },
  });
  const invalid = await kernel.rpc("domain.deactivate", {
    digest,
    epoch: active.epoch,
    force: "true",
  });
  expect(invalid.error).toMatchObject({ data: { code: "invalid_params" } });

  await openPackages();
  await unloadIntake.click();
  await expect(error).toContainText(`domain_busy · 请先结束项目「${title}」`);
  await forceIntake.check();
  await expect(forceSoftware).not.toBeChecked();
  await unloadIntake.click();
  await expect(page.locator(".domain-management-summary")).toContainText(
    /已激活\s*1\s*个领域/,
  );
  await expect(intake).toBeVisible();
  await expect(forceIntake).not.toBeChecked();

  await intake.getByRole("button", { name: "激活" }).click();
  await expect(
    page.getByRole("heading", { name: "来件登记", exact: true }),
  ).toBeVisible();
  await openPackages();
  await expect(deleteIntake).toBeDisabled();
  await forceIntake.check();
  page.once("dialog", (dialog) => dialog.accept());
  await deleteIntake.click();
  await expect(intake).toHaveCount(0);
  await expect(page.locator(".domain-management-summary")).toContainText(
    /已激活\s*1\s*个领域/,
  );
  const reinstalled = await kernel.rpc("domain.install", {
    archive: kernel
      .packageBytes(readFileSync(intakePackage))
      .toString("base64"),
  });
  expect(reinstalled.result?.digest).toBe(digest);
  const empty = (await kernel.rpc("query.domain.active")).result!;
  const restored = await kernel.rpc("domain.activate", {
    digest,
    epoch: empty.epoch,
  });
  expect(restored.error).toBeUndefined();
  const preserved = await kernel.rpc("query.domain.workflow", {
    domain_id: "intake-register",
    epoch: restored.result?.epoch,
    project_id: letter.project_id,
    execution_id: started.result?.execution_id,
  });
  expect(preserved.result?.runtime).toMatchObject({ status: "queued" });
});

test("卸载保留领域包，确认删除才移除，重新导入可打开原项目", async ({
  page,
  kernel,
}) => {
  const active = await kernel.rpc("query.domain.active");
  const created = await kernel.rpc("domain.project.create", {
    epoch: active.result?.epoch,
    command_id: crypto.randomUUID(),
    title: "保留的登记项目",
  });
  expect(created.error).toBeUndefined();
  await page.goto("/?view=packages");
  const item = page.getByRole("listitem", { name: /^intake-register / });
  const activate = item.getByRole("button", { name: "激活", exact: true });
  const unload = item.getByRole("button", { name: "卸载", exact: true });
  const remove = item.getByRole("button", { name: "删除", exact: true });
  await expect(item.getByRole("button")).toHaveText([
    "打开",
    "激活",
    "卸载",
    "删除",
  ]);
  await expect(remove).toBeDisabled();
  await unload.click();
  await expect(page.locator(".domain-management-summary")).toContainText(
    /已激活\s*0\s*个领域/,
  );
  await expect(activate).toBeEnabled();
  await page.reload();
  await expect(activate).toBeEnabled();
  await activate.click();
  await expect(
    page.getByRole("heading", { name: "来件登记", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "领域管理", exact: true }).click();
  await unload.click();
  await expect(remove).toBeEnabled();
  page.once("dialog", (dialog) => dialog.dismiss());
  await remove.click();
  await expect(item).toBeVisible();
  page.once("dialog", (dialog) => dialog.accept());
  await remove.click();
  await expect(item).toHaveCount(0);
  await page.getByLabel("领域 ZIP").setInputFiles({
    name: "intake-register.zip",
    mimeType: "application/zip",
    buffer: kernel.packageBytes(readFileSync(intakePackage)),
  });
  await page.getByRole("button", { name: "审阅权限", exact: true }).click();
  await page
    .getByRole("article", { name: /^审阅 intake-register / })
    .getByRole("button", { name: "确认安装" })
    .click();
  await activate.click();
  const project = page.getByLabel("当前项目", { exact: true });
  await project.selectOption({ label: "保留的登记项目" });
  await expect(project).toHaveValue(String(created.result?.id));
});

test("来件工作台在侧栏调整和重新加载后保留所选项目", async ({ page }) => {
  await page.setViewportSize({ width: 850, height: 900 });
  await page.goto("/?domain=intake-register");
  const navigation = page.getByRole("navigation", { name: "来件登记导航" });
  const sidebar = page.locator(".sidebar");
  const start = sidebar.getByRole("button", {
    name: "新建登记项目",
    exact: true,
  });
  const selector = sidebar.getByRole("combobox", { name: "当前项目" });
  await expect(start).toBeInViewport({ ratio: 1 });
  await expect(selector).toBeInViewport({ ratio: 1 });
  const selectorBox = (await selector.boundingBox())!;
  expect(selectorBox.x + selectorBox.width).toBeLessThan(
    (await start.boundingBox())!.x,
  );

  const separator = page.getByRole("separator", { name: "调整侧栏宽度" });
  const { x, y, width } = (await separator.boundingBox())!;
  const original = (await sidebar.boundingBox())!.width;
  await page.mouse.move(x + width / 2, y + 200);
  await page.mouse.down();
  await page.mouse.move(x + width / 2 + 80, y + 200, { steps: 4 });
  await page.mouse.up();
  await expect(separator).toHaveAttribute(
    "aria-valuenow",
    String(original + 80),
  );
  expect((await sidebar.boundingBox())!.width).toBe(original + 80);
  expect((await page.locator(".main").boundingBox())!.x).toBe(original + 80);
  await navigation
    .getByRole("button", { name: "来件登记", exact: true })
    .click();
  await expect(page.getByRole("heading", { name: "来件登记" })).toBeVisible();
  await expect(separator).toHaveAttribute(
    "aria-valuenow",
    String(original + 80),
  );
  await separator.press("ArrowLeft");
  await expect
    .poll(async () => (await sidebar.boundingBox())!.width)
    .toBeLessThan(original + 80);
  await separator.press("ArrowRight");
  await expect(separator).toHaveAttribute(
    "aria-valuenow",
    String(original + 80),
  );

  await separator.press("Home");
  const minimum = (await separator.getAttribute("aria-valuemin"))!;
  await expect(separator).toHaveAttribute("aria-valuenow", minimum);
  await expect(start).toBeInViewport({ ratio: 1 });
  await start.click();

  const title = "临时登记项目";
  await page.getByLabel("登记项目名称").fill(title);
  await page.getByRole("button", { name: "创建", exact: true }).click();
  await expect(selector.locator("option:checked")).toHaveText(title);
  await page.reload();
  await expect(selector.locator("option:checked")).toHaveText(title);
  await page.setViewportSize({ width: 390, height: 850 });
  await expect(start).toBeInViewport({ ratio: 1 });
});

test("来件列表通过不透明游标翻页，同项目内可按原顺序返回", async ({
  page,
  kernel,
}) => {
  const { epoch } = (await kernel.rpc("query.domain.active")).result!;
  const project = await kernel.rpc("domain.project.create", {
    epoch,
    title: "分页",
    command_id: crypto.randomUUID(),
  });
  const project_id = project.result!.id;
  for (let i = 0; i < 11; i++) {
    const saved = await kernel.rpc("domain.entity.put", {
      epoch,
      project_id,
      entity_id: crypto.randomUUID(),
      expected_revision: 0,
      command_id: crypto.randomUUID(),
      type_ref: "intake-register.letter:1",
      data: { title: "item-" + i, category: "normal", confirmed: true },
    });
    expect(saved.error).toBeUndefined();
  }
  await page.goto("/?domain=intake-register&project_id=" + project_id);
  const items = page
    .getByRole("region", { name: "来件列表" })
    .getByRole("button", { name: /^item-/ });
  await expect(items).toHaveCount(10);
  const first = await items.allTextContents();
  await page.getByRole("button", { name: "下一页", exact: true }).click();
  await expect(items).toHaveCount(1);
  expect(first).not.toContain(await items.first().textContent());
  await page.getByRole("button", { name: "上一页", exact: true }).click();
  await expect(items).toHaveText(first);
});
