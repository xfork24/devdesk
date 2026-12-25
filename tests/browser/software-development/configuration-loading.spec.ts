import { operationCall } from "../support/service-operation";
import { expect, type Response } from "@playwright/test";
import { test } from "./fixtures";
import { workbenchCall } from "../support/domain";

test("配置页面用轻量启动和项目目录，配置变更通过 SSE 更新版本", async ({
  page,
}) => {
  const methods: string[] = [];
  page.on("request", (request) => {
    if (request.url().endsWith("/rpc"))
      methods.push(operationCall(request).method);
  });
  const isBootstrap = (response: Response) =>
    response.url().endsWith("/rpc") &&
    operationCall(response.request())?.method === "query.ui_bootstrap";
  const [bootstrap] = await Promise.all([
    page.waitForResponse(isBootstrap),
    page.goto("/?tab=actors&feature_id=retained-selection"),
  ]);
  const initial = (await bootstrap.json()).result?.catalog_version?.global;
  expect(typeof initial).toBe("number");
  await expect(
    page
      .getByRole("region", { name: "角色管理" })
      .locator(".configuration-list button")
      .first(),
  ).toBeVisible();
  await expect
    .poll(() => methods.includes("query.project_directory"))
    .toBe(true);
  expect(methods).not.toContain("query.workspace");
  const [, response] = await Promise.all([
    page.waitForResponse(async (response) => {
      if (!isBootstrap(response)) return false;
      const version = (await response.json()).result?.catalog_version?.global;
      return typeof version === "number" && version > initial;
    }),
    page.request.post("/rpc", {
      data: await workbenchCall(
        page,
        "role.create",
        {
          command_id: crypto.randomUUID(),
          payload: {
            name: "SSE 配置版本",
            scope: "global",
            data: { instructions: "只用于配置读取回归" },
          },
        },
        1,
      ),
    }),
  ]);
  expect((await response.json()).error).toBeUndefined();
  await expect(
    page
      .getByRole("region", { name: "角色管理" })
      .locator(".configuration-list"),
  ).toContainText("SSE 配置版本");
  expect(methods).not.toContain("query.workspace");
  await page.getByRole("button", { name: "流程与规范", exact: true }).click();
  await expect(
    page.getByRole("region", { name: "工作流程管理" }).getByRole("button", {
      name: /^Feature Development v/,
    }),
  ).toBeVisible();
  await expect(page.getByLabel("流程名称", { exact: true })).toHaveCount(0);
  expect(methods).not.toContain("query.workspace");
});

test("配置页保留未保存草稿，导航与事件更新不重置输入", async ({ page }) => {
  await page.goto("/?tab=actors");
  await page.getByRole("button", { name: "新建 Role", exact: true }).click();
  const title = page.getByLabel("Role 名称", { exact: true });
  await title.fill("尚未保存的角色");
  await page.request.post("/rpc", {
    data: await workbenchCall(
      page,
      "role.create",
      {
        command_id: crypto.randomUUID(),
        payload: {
          name: "另一个标签页发布的角色",
          scope: "global",
          data: { instructions: "触发后台配置刷新" },
        },
      },
      1,
    ),
  });
  await expect(
    page
      .getByRole("region", { name: "角色管理" })
      .locator(".configuration-list"),
  ).toContainText("另一个标签页发布的角色");
  await expect(title).toHaveValue("尚未保存的角色");
  await page.getByRole("button", { name: "流程与规范", exact: true }).click();
  await page
    .getByRole("button", { name: /^角色与(?:Agent|代理)$/, exact: true })
    .click();
  await expect(title).toHaveValue("尚未保存的角色");
});

test("项目预览后台刷新保留可操作表单与角色绑定", async ({ page }) => {
  await page.goto("/?domain=software-development");
  const created = await page.request.post("/rpc", {
    data: await workbenchCall(
      page,
      "project.create",
      {
        command_id: crypto.randomUUID(),
        payload: {
          title: "Refresh preview",
          repository: "fixture/refresh-preview",
        },
      },
      1,
    ),
  });
  const result = await created.json();
  expect(result.error).toBeUndefined();
  await page.goto(
    `/?tab=projects&project_id=${encodeURIComponent(result.result.id)}`,
  );
  const panel = page.getByRole("region", { name: "项目配置" });
  const save = panel.getByRole("button", { name: "保存项目配置", exact: true });
  await expect(save).toBeEnabled();
  let release = () => {};
  let pending = 0;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/rpc", async (route) => {
    if (
      operationCall(route.request()).method !== "query.project_standard_preview"
    )
      return route.continue();
    const response = await route.fetch();
    pending += 1;
    await held;
    await route.fulfill({ response });
  });
  try {
    await page.request.post("/rpc", {
      data: await workbenchCall(
        page,
        "role.create",
        {
          command_id: crypto.randomUUID(),
          payload: {
            name: "Refresh signal",
            scope: "global",
            data: { instructions: "Refresh saved configuration" },
          },
        },
        2,
      ),
    });
    await expect.poll(() => pending).toBeGreaterThan(0);
    await expect(save).toBeEnabled();
    await expect(
      panel
        .getByRole("group", { name: "流程所需 Role → Agent", exact: true })
        .getByRole("combobox"),
    ).toHaveCount(6);
  } finally {
    release();
    await page.unrouteAll({ behavior: "wait" });
  }
});

test("配置索引跨页复用，仅读取默认或明确选中的配置正文", async ({ page }) => {
  const methods: string[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/rpc")) methods.push(operationCall(r).method);
  });
  await page.goto("/?tab=actors");
  const list = page
    .getByRole("region", { name: "角色管理" })
    .locator(".configuration-list button:has(strong)");
  await expect(list.first()).toBeVisible();
  expect(methods).not.toContain("query.configurations");
  await expect(page.getByLabel("Role 名称", { exact: true })).not.toHaveValue(
    "",
  );
  await expect
    .poll(
      () => methods.filter((m) => m === "query.configuration_records").length,
    )
    .toBe(1);
  await list.first().click();
  expect(
    methods.filter((m) => m === "query.configuration_records"),
  ).toHaveLength(1);
  const indexes = methods.filter(
    (m) => m === "query.configuration_index",
  ).length;
  await page.getByRole("button", { name: "流程与规范", exact: true }).click();
  const workflow = page
    .getByRole("region", { name: "工作流程管理" })
    .getByRole("button", { name: /^Feature Development v/ });
  await expect(workflow).toBeVisible();
  await expect(page.getByLabel("流程名称", { exact: true })).toHaveCount(0);
  await workflow.click();
  await expect(page.getByLabel("流程名称", { exact: true })).not.toHaveValue(
    "",
  );
  const afterB = methods.filter(
    (m) => m === "query.configuration_index",
  ).length;
  await page
    .getByRole("button", { name: /^角色与(?:Agent|代理)$/, exact: true })
    .click();
  await expect(list.first()).toBeVisible();
  expect(methods.filter((m) => m === "query.configuration_index").length).toBe(
    afterB,
  );
  expect(afterB).toBeGreaterThanOrEqual(indexes);
  expect(methods).not.toContain("query.workflows");
});

test("项目目录索引按范围复用，浏览器前进与后退保留选择", async ({ page }) => {
  await page.goto("/?tab=workflows");
  const create = async (title: string, repository: string) => {
    const response = await page.request.post("/rpc", {
      data: await workbenchCall(
        page,
        "project.create",
        {
          command_id: crypto.randomUUID(),
          payload: {
            title,
            repository: `https://github.com/fixture/${repository}.git`,
          },
        },
        repository,
      ),
    });
    const outcome = await response.json();
    expect(outcome.error).toBeUndefined();
    return String(outcome.result.id);
  };
  const a = await create("目录范围 A", "index-a");
  const b = await create("目录范围 B", "index-b");
  const reads: string[] = [];
  page.on("request", (request) => {
    if (!request.url().endsWith("/rpc")) return;
    const call = operationCall(request);
    if (
      call.method === "query.configuration_index" &&
      !call.params.kind &&
      call.params.include_history === false
    )
      reads.push(call.params.project_id);
  });

  await page.goto(`/?tab=workflows&project_id=${a}`);
  // The shared page keeps the chosen project in its own route parameter.
  const picker = page.getByLabel("项目范围", { exact: true });
  const workflow = page
    .getByRole("region", { name: "工作流程管理" })
    .getByRole("button", { name: /^Feature Development v/ });
  await expect(picker).toHaveValue(a);
  await expect(workflow).toBeVisible();
  expect(reads).toContain(a);
  const countA = reads.filter((id) => id === a).length;
  await picker.selectOption(b);
  await expect(page).toHaveURL(new RegExp(`catalog_project=${b}`));
  await expect(workflow).toBeVisible();
  await expect.poll(() => reads.includes(b)).toBe(true);
  const countB = reads.filter((id) => id === b).length;

  await page.goBack();
  await expect(picker).toHaveValue(a);
  await expect(workflow).toBeVisible();
  expect(reads.filter((id) => id === a)).toHaveLength(countA);
  await page.goForward();
  await expect(picker).toHaveValue(b);
  await expect(workflow).toBeVisible();
  expect(reads.filter((id) => id === b)).toHaveLength(countB);
});

test("模型目录慢或失败时仍能编辑；切回复用，换账号隔离", async ({ page }) => {
  let account = "one",
    calls = 0,
    release!: () => void,
    fail = false;
  const held = new Promise<void>((done) => (release = done));
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "query.model_catalog_identity")
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: { identity: account, available: true },
        },
      });
    if (call.method !== "codex.auth.models") return route.fallback();
    calls++;
    await held;
    return route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        ...(fail
          ? { error: { message: "offline" } }
          : { result: { models: [{ model: `private-${account}` }] } }),
      },
    });
  });
  await page.goto(
    "/?tab=components&config_tab=model&config_object=builtin-model-gpt-6-2-sol-high%3A1",
  );
  const panel = page.getByRole("region", { name: "Model 管理" });
  await expect(
    panel.locator(".configuration-list button:has(strong)").first(),
  ).toBeVisible();
  await panel.getByRole("button", { name: /GPT-6.2 Sol High/ }).click();
  await expect(panel.locator('button[aria-pressed="true"] strong')).toHaveText(
    "GPT-6.2 Sol High",
  );
  const select = page.getByLabel("模型标识", { exact: true });
  await page.getByRole("button", { name: "编辑 Model", exact: true }).click();
  await expect(select).toBeEnabled();
  await expect(select).not.toHaveValue("");
  await page.getByLabel("名称", { exact: true }).fill("目录未完成仍可编辑");
  await expect.poll(() => calls).toBe(1);
  await page.getByRole("tab", { name: "Harness", exact: true }).click();
  await page.getByRole("tab", { name: "Model", exact: true }).click();
  await expect(select).toBeEnabled();
  await expect(page.getByText(/正在后台刷新模型目录/)).toBeVisible();
  expect(calls).toBe(1);
  release();
  await expect(select.locator('option[value="private-one"]')).toHaveCount(1);
  await page.getByRole("tab", { name: "Harness", exact: true }).click();
  await page.getByRole("tab", { name: "Model", exact: true }).click();
  await expect(select.locator('option[value="private-one"]')).toHaveCount(1);
  expect(calls).toBe(1);
  account = "two";
  fail = true;
  await page.getByRole("button", { name: "刷新模型目录", exact: true }).click();
  await expect(select.locator('option[value="private-one"]')).toHaveCount(0);
  await expect(page.getByText(/offline/)).toBeVisible();
  await expect(select).toBeEnabled();
  const failed = calls;
  await page.getByRole("tab", { name: "Harness", exact: true }).click();
  await page.getByRole("tab", { name: "Model", exact: true }).click();
  await expect(page.getByText(/offline/)).toBeVisible();
  expect(calls).toBe(failed);
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue(
    "目录未完成仍可编辑",
  );
  await page.getByLabel("模型后端", { exact: true }).selectOption("minimax-cn");
  await page.getByLabel("模型后端", { exact: true }).selectOption("openai");
  await expect(page.getByText(/offline/)).toBeVisible();
  expect(calls).toBe(failed);
});
