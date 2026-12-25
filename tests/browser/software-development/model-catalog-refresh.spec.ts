import { expect } from "@playwright/test";
import { test } from "./fixtures";
import { workbenchCall } from "../support/domain";

test("切换模型服务商时以实时 DSH 目录作为候选来源", async ({ page }) => {
  const requests: string[] = [];
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    if (call.method !== "models.list") return route.fallback();
    const provider = call.params.model_provider;
    requests.push(provider);
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: {
          source: "dsh_runtime",
          models: [{ id: `${provider}-from-dsh`, context_window: 50000 }],
        },
      },
    });
  });
  await page.goto("/?tab=components&config_tab=model");
  await page.getByRole("button", { name: "新建 Model", exact: true }).click();
  const provider = page.getByLabel("模型后端", { exact: true });
  const model = page.getByLabel("模型标识", { exact: true });
  for (const id of ["zai-coding-cn", "minimax-cn", "zai-coding-cn"]) {
    const before = requests.length;
    await provider.selectOption(id);
    await expect(model.locator('option:not([value=""])')).toHaveText([
      `${id}-from-dsh`,
    ]);
    await expect.poll(() => requests.slice(before)).toContain(id);
  }
  await expect(page.getByText(/DSH 实时模型目录/)).toBeVisible();
});

test("DeepSeek 官方目录认证失败后可用同一模型配置重试", async ({ page }) => {
  let attempts = 0;
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    if (call.params?.model_provider !== "deepseek") return route.fallback();
    if (call.method === "query.model_catalog_identity") {
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: { identity: "deepseek-fixture", available: true },
        },
      });
    }
    if (call.method !== "models.list") return route.fallback();
    attempts += 1;
    return route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        ...(attempts === 1
          ? {
              error: {
                code: -32000,
                message:
                  "DeepSeek 拒绝了模型目录请求，请在设置中检查 API key 及账号权限",
                data: { code: "authentication_required" },
              },
            }
          : {
              result: {
                source: "provider_endpoint",
                models: [
                  { id: "deepseek-flash" },
                  { id: "provider-catalog-fixture" },
                ],
              },
            }),
      },
    });
  });
  await page.goto("/?tab=components&config_tab=model");
  const panel = page.getByRole("region", { name: "Model 管理" });
  await panel.getByRole("button", { name: /^DeepSeek Flash/ }).click();
  await expect(panel.getByRole("alert")).toContainText(
    "DeepSeek 拒绝了模型目录请求",
  );
  await expect(panel.getByLabel("模型标识", { exact: true })).toHaveValue(
    "deepseek-flash",
  );
  await panel.getByRole("button", { name: "编辑 Model", exact: true }).click();
  await panel
    .getByRole("button", { name: "刷新模型目录", exact: true })
    .click();
  await expect(panel.getByText(/服务商账号模型目录/)).toBeVisible();
  await expect(panel.getByRole("alert")).toHaveCount(0);
  await expect(
    panel
      .getByLabel("模型标识", { exact: true })
      .locator('option[value="provider-catalog-fixture"]'),
  ).toHaveCount(1);
});

test("模型目录刷新在配置版本更新后仍发出真实重试并保留草稿", async ({
  page,
}) => {
  let identities = 0;
  let catalogs = 0;
  let holdRefresh = false;
  let refreshHeld = false;
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    if (call.method === "query.model_catalog_identity") {
      identities += 1;
      if (holdRefresh && !refreshHeld) {
        refreshHeld = true;
        await held;
      }
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: { identity: "refresh-account", available: true },
        },
      });
    }
    if (call.method !== "codex.auth.models") return route.fallback();
    catalogs += 1;
    return route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        ...(catalogs === 1
          ? { error: { message: "controlled catalog failure" } }
          : { result: { models: [{ model: "private-refreshed" }] } }),
      },
    });
  });
  try {
    await page.goto(
      "/?tab=components&config_tab=model&config_object=builtin-model-gpt-6-2-sol-high%3A1",
    );
    const panel = page.getByRole("region", { name: "Model 管理" });
    const name = panel.getByLabel("名称", { exact: true });
    await expect(name).toHaveValue("GPT-6.2 Sol High");
    await expect(
      panel
        .getByRole("alert")
        .filter({ hasText: "controlled catalog failure" }),
    ).toBeVisible();
    await panel
      .getByRole("button", { name: "编辑 Model", exact: true })
      .click();
    await name.fill("刷新期间保留草稿");
    await expect(name).toHaveValue("刷新期间保留草稿");
    const identitiesBeforeRefresh = identities;
    holdRefresh = true;
    await panel
      .getByRole("button", { name: "刷新模型目录", exact: true })
      .click();
    await expect.poll(() => refreshHeld).toBe(true);
    const result = await page.request
      .post("/rpc", {
        data: await workbenchCall(page, "role.create", {
          command_id: crypto.randomUUID(),
          payload: {
            name: "Invalidate configuration during model refresh",
            scope: "global",
            data: {
              instructions: "Trigger a committed configuration version",
            },
          },
        }),
      })
      .then((response) => response.json());
    expect(result.error).toBeUndefined();
    // The committed SSE version replaces the request prop while the explicit
    // refresh is still waiting for account identity, before discovery starts.
    await expect
      .poll(() => identities)
      .toBeGreaterThan(identitiesBeforeRefresh + 1);
    await expect(
      panel
        .getByLabel("模型标识", { exact: true })
        .locator('option[value="private-refreshed"]'),
    ).toHaveCount(1);
    expect(catalogs).toBe(2);
    await expect(name).toHaveValue("刷新期间保留草稿");
    release();
    await expect(
      panel
        .getByRole("alert")
        .filter({ hasText: "controlled catalog failure" }),
    ).toHaveCount(0);
  } finally {
    release();
  }
});
