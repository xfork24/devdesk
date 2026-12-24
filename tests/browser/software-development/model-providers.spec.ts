import { expect } from "@playwright/test";
import { test } from "./fixtures";
import { workbenchCall } from "../support/domain";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const acpHarnesses = [
  ["opencode", "OpenCode", "opencode-zai-coding-cn", 4],
  ["mcode", "MCode", "mcode-minimax-cn", 1],
  ["zcode", "ZCode", "zcode-zai-coding-cn", 1],
] as const;

test("Harness 服务商凭据独立，Ollama 免密且模型草稿可保存", async ({
  page,
}, info) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("/?domain=software-development");
  if (
    (await page.request.get("/capabilities").then((r) => r.json()))
      .setup_required
  ) {
    await page
      .getByLabel("数据目录")
      .fill(mkdtempSync(join(tmpdir(), "devdesk-model-provider-web-")));
    await page.getByRole("button", { name: "初始化 / 打开数据集" }).click();
    await expect(page.getByLabel("数据目录")).toHaveCount(0);
  }
  const configured: string[] = [];
  const configuredHarnesses: string[] = [];
  const checkedProviders: string[] = [];
  const statusProviders: string[] = [];
  const validProviders = new Set([
    "deepseek",
    "zai-coding-cn",
    "minimax-cn",
    "ollama",
    "pi-deepseek",
    "pi-zai-coding-cn",
    "pi-minimax-cn",
    "pi-ollama",
    "opencode-deepseek",
    "opencode-zai-coding-cn",
    "opencode-minimax-cn",
    "opencode-ollama",
    "mcode-minimax-cn",
    "zcode-zai-coding-cn",
  ]);
  // Vault writes are simulated. This test never stores a key or calls a model.
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    if (call.method === "codex.auth.models")
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: { models: [{ model: "gpt-6.2-sol" }] },
        },
      });
    if (call.method === "models.list")
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            source: "host_endpoint",
            models: [
              {
                id: "fixture-local-model",
                context_window: 32768,
                max_output_tokens: 4096,
              },
            ],
          },
        },
      });
    if (!call.method.startsWith("credentials.")) return route.fallback();
    const provider = call.params.model_provider || "deepseek";
    const harness = call.params.provider || "dsh";
    if (!validProviders.has(provider)) {
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          error: {
            code: -32000,
            message: "未知模型服务商",
            data: { code: "unsupported_model_provider" },
          },
        },
      });
    }
    if (call.method === "credentials.status") statusProviders.push(provider);
    if (call.method === "credentials.check") checkedProviders.push(provider);
    if (call.method === "credentials.configure") {
      configured.push(provider);
      configuredHarnesses.push(harness);
    }
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: {
          model_provider: provider,
          credential_version: {
            resource: {
              kind: "setting",
              id: `credentials.${harness}.${provider}`,
            },
            revision: configured.includes(provider) ? 1 : 0,
          },
          provider_ref: `fixture-provider-${provider}:1`,
          configured:
            configured.includes(provider) || provider === "opencode-ollama",
          available: true,
          storage: provider === "opencode-ollama" ? "dotenv" : "fixture_vault",
          auth_kind: provider === "ollama" ? "none" : "api_key",
        },
      },
    });
  });
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  const credentials = page.getByRole("region", {
    name: "模型服务商与凭据",
    exact: true,
  });
  await expect(credentials).toHaveCount(1);
  const harnessSelect = credentials.getByLabel("运行时后端", { exact: true });
  const select = credentials.getByLabel("模型服务商", { exact: true });
  await expect(harnessSelect.locator("option")).toHaveCount(5);
  await expect(harnessSelect).toHaveValue("dsh");
  await expect(select.locator("option")).toHaveCount(4);
  await expect(select).toHaveValue("minimax-cn");
  await expect(credentials.getByText(/默认服务地址：/)).toBeVisible();
  for (const provider of ["zai-coding-cn", "minimax-cn"]) {
    await select.selectOption(provider);
    await credentials
      .getByLabel("配置或更换 API key", { exact: true })
      .fill("FAKE_BROWSER_TEST_VALUE");
    await credentials
      .getByRole("button", { name: "保存密钥", exact: true })
      .click();
    await expect(
      credentials.getByLabel("配置或更换 API key", { exact: true }),
    ).toHaveValue("");
    await expect(
      credentials.getByText("已保存到系统凭据库", { exact: true }),
    ).toBeVisible();
  }
  expect(configured).toEqual(["zai-coding-cn", "minimax-cn"]);
  await expect(
    page
      .getByLabel("默认 Agent Harness", { exact: true })
      .locator('option[value="pi"]'),
  ).toHaveText("Pi Harness");
  await harnessSelect.selectOption("pi");
  await expect(select.locator("option")).toHaveCount(4);
  await select.selectOption("pi-zai-coding-cn");
  await credentials
    .getByLabel("配置或更换 API key", { exact: true })
    .fill("FAKE_PI_BROWSER_KEY");
  await credentials
    .getByRole("button", { name: "保存密钥", exact: true })
    .click();
  await expect(
    credentials.getByText("已保存到系统凭据库", { exact: true }),
  ).toBeVisible();
  for (const [harness, label, connector, count] of acpHarnesses) {
    await expect(
      page
        .getByLabel("默认 Agent Harness", { exact: true })
        .locator(`option[value="${harness}"]`),
    ).toHaveText(label);
    await harnessSelect.selectOption(harness);
    await expect(select.locator("option")).toHaveCount(count);
    if (harness === "zcode") {
      await expect(select).toHaveValue("zcode-zai-coding-cn");
      await expect(
        credentials.getByText("尚未配置", { exact: true }),
      ).toBeVisible();
      await expect(
        credentials.getByText("无法读取所选服务商凭据状态"),
      ).toHaveCount(0);
      await expect(
        credentials.getByText("https://open.bigmodel.cn/api/coding/paas/v4"),
      ).toBeVisible();
    }
    if (harness === "opencode") {
      await select.selectOption("opencode-ollama");
      await expect(
        credentials.getByText(/自动使用 Host .env 中的 Ollama 密钥/),
      ).toBeVisible();
      await expect(credentials.getByLabel("配置或更换 API key")).toHaveCount(0);
    }
    await select.selectOption(connector);
    await credentials
      .getByLabel("配置或更换 API key", { exact: true })
      .fill("FAKE_ACP_BROWSER_KEY");
    await credentials
      .getByRole("button", { name: "保存密钥", exact: true })
      .click();
    await expect(
      credentials.getByText("已保存到系统凭据库", { exact: true }),
    ).toBeVisible();
    if (harness === "zcode") {
      await credentials
        .getByRole("button", { name: "检查凭据访问", exact: true })
        .click();
      await expect(
        credentials.getByText("已验证凭据可读取；尚未验证模型调用", {
          exact: true,
        }),
      ).toBeVisible();
    }
  }
  expect(statusProviders).toContain("zcode-zai-coding-cn");
  expect(statusProviders).not.toContain("zcode-minimax-cn");
  expect(checkedProviders).toEqual(["zcode-zai-coding-cn"]);
  expect(configured).toEqual([
    "zai-coding-cn",
    "minimax-cn",
    "pi-zai-coding-cn",
    "opencode-zai-coding-cn",
    "mcode-minimax-cn",
    "zcode-zai-coding-cn",
  ]);
  expect(configuredHarnesses).toEqual([
    "dsh",
    "dsh",
    "pi",
    "opencode",
    "mcode",
    "zcode",
  ]);
  await harnessSelect.selectOption("dsh");
  await select.selectOption("ollama");
  await expect(select.locator('option[value="ollama"]')).toHaveText(
    "本地 Ollama",
  );
  await expect(credentials.getByLabel("配置或更换 API key")).toHaveCount(0);
  await expect(page.getByText(/本地服务无需 API key/)).toBeVisible();
  const address = credentials.getByLabel("Ollama 协议地址", { exact: true });
  await expect(address).toHaveValue("http://127.0.0.1:11434");
  const saveAddress = credentials.getByRole("button", {
    name: "保存 Ollama 地址",
    exact: true,
  });
  const field = await address.boundingBox();
  const submit = await saveAddress.boundingBox();
  expect(submit!.x).toBeGreaterThan(field!.x + field!.width);
  expect(submit!.y + submit!.height / 2).toBeCloseTo(
    field!.y + field!.height / 2,
    0,
  );
  await address.fill("http://127.0.0.1:11435/v1");
  await saveAddress.click();
  await expect(address).toHaveValue("http://127.0.0.1:11435");
  await expect(page.getByText(/Ollama 默认服务地址已保存/)).toBeVisible();
  await page.reload();
  await harnessSelect.selectOption("dsh");
  await select.selectOption("ollama");
  await expect(address).toHaveValue("http://127.0.0.1:11435");
  await page.screenshot({
    path: info.outputPath("ollama-settings.png"),
    fullPage: true,
  });
  await page.getByRole("button", { name: "基础组件", exact: true }).click();
  await page.getByRole("tab", { name: "Model", exact: true }).click();
  await page.getByRole("button", { name: "新建 Model", exact: true }).click();
  await page.getByLabel("模型后端", { exact: true }).selectOption("ollama");
  await expect(page.getByLabel("Ollama 服务地址", { exact: true })).toHaveValue(
    "http://127.0.0.1:11435",
  );
  await page.getByLabel("名称", { exact: true }).fill("Ollama 浏览器回归");
  await page
    .getByLabel("模型标识", { exact: true })
    .selectOption("fixture-local-model");
  await page
    .getByLabel("Ollama 服务地址", { exact: true })
    .fill("http://127.0.0.1:11434");
  await page.getByLabel("上下文容量", { exact: true }).fill("32768");
  await page.getByLabel("最大输出容量", { exact: true }).fill("4096");
  await page.getByLabel("最大输出 Tokens", { exact: true }).fill("2048");
  await page.getByRole("button", { name: "创建 Model", exact: true }).click();
  await expect(
    page.getByText("新修订已保存，已有使用方保持原引用。", { exact: true }),
  ).toBeVisible();
  const response = await page.request.post("/rpc", {
    data: await workbenchCall(
      page,
      "query.configurations",
      { kind: "model", include_history: true },
      1,
    ),
  });
  const record = (await response.json()).result.records.find(
    (r: { name: string }) => r.name === "Ollama 浏览器回归",
  );
  expect(record.data).toMatchObject({
    provider: "ollama",
    endpoint: "http://127.0.0.1:11434",
    context_window: 32768,
    max_output_tokens: 4096,
    parameters: { max_tokens: 2048 },
  });
  expect(errors).toEqual([]);
});

test("统一凭据区块可向真实 Host 读取全部 5 个非 Codex Harness 的配置状态", async ({
  page,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("/?domain=software-development");
  if (
    (await page.request.get("/capabilities").then((r) => r.json()))
      .setup_required
  ) {
    await page
      .getByLabel("数据目录")
      .fill(mkdtempSync(join(tmpdir(), "devdesk-real-credential-status-")));
    await page.getByRole("button", { name: "初始化 / 打开数据集" }).click();
    await expect(page.getByLabel("数据目录")).toHaveCount(0);
  }
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  const credentials = page.getByRole("region", {
    name: "模型服务商与凭据",
    exact: true,
  });
  const harnessSelect = credentials.getByLabel("运行时后端", { exact: true });
  const providerSelect = credentials.getByLabel("模型服务商", { exact: true });
  for (const [harness, expectedProvider] of [
    ["dsh", "minimax-cn"],
    ["pi", "pi-minimax-cn"],
    ["opencode", "opencode-minimax-cn"],
    ["mcode", "mcode-minimax-cn"],
    ["zcode", "zcode-zai-coding-cn"],
  ] as const) {
    await harnessSelect.selectOption(harness);
    await expect(providerSelect).toHaveValue(expectedProvider);
    await expect(credentials.getByText(/^(已配置|尚未配置)$/)).toBeVisible();
    await expect(
      credentials.getByText("无法读取所选服务商凭据状态"),
    ).toHaveCount(0);
    await expect(credentials.getByText(/默认服务地址：/)).toBeVisible();
  }
  expect(errors).toEqual([]);
});
