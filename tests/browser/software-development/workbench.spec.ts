import { operationCall } from "../support/service-operation";
import { expect, Page } from "@playwright/test";
import { test } from "./fixtures";
import { workbenchCall } from "../support/domain";
import {
  openPackageDiscussion,
  openPackageEntry,
} from "../support/workbench-nav";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
async function ensureSetup(page: Page) {
  await page.goto("/?domain=software-development");
  const capabilities = await page.request
    .get("/capabilities")
    .then((r) => r.json());
  if (capabilities.setup_required) {
    await page
      .getByLabel("数据目录")
      .fill(mkdtempSync(join(tmpdir(), "devdesk-web-")));
    await page.getByRole("button", { name: /初始化/ }).click();
  }
}
async function confirm(page: Page) {
  await page
    .getByRole("dialog")
    .getByRole("button", { name: "确认", exact: true })
    .click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
}
// Browser fixtures exercise the real-only Web contract without contacting GitHub or a model.
// Actual repository receipts, Git, and provenance are covered by Rust integration tests.
async function githubFixture(page: Page) {
  const response = await page.request.post("/rpc", {
    data: await workbenchCall(page, "query.workspace", {}, 1),
  });
  const base = (await response.json()).result;
  let project: any;
  let operation: any;
  const commands: any[] = [];
  let preparations: any[] = [];
  await page.route("**/capabilities", (route) =>
    route.fulfill({
      json: { setup_required: false, active_project_id: project?.id },
    }),
  );
  await page.route("**/rpc", async (route) => {
    const request = operationCall(route.request());
    let result: any;
    let error: any;
    switch (request.method) {
      case "domain.project.create":
      case "project.open_github": {
        commands.push(request);
        const repository =
          request.params.connection?.repository ??
          request.params.payload?.repository;
        if (repository === "invalid") {
          error = {
            message: "请填写 GitHub owner/repo",
            data: { code: "invalid_params" },
          };
          break;
        }
        if (!project)
          project = {
            id: crypto.randomUUID(),
            title: "浏览器 GitHub 项目",
            execution_mode: "live",
            revision: 1,
            concurrency: 2,
            binding: {},
            workspace_definition: {
              repository: "fixture/repository",
              mainline: "main",
            },
          };
        operation = {
          id: "connection-fixture",
          revision: 1,
          action: { kind: "connect" },
          status: "prepared",
          reason: "",
        };
        result = { id: project.id };
        break;
      }
      case "query.ui_bootstrap":
      case "query.project_directory":
      case "query.execution_workspace":
      case "query.workspace":
        result = {
          ...base,
          active_project: project,
          repository_ready: operation?.status === "completed",
          configuration_ready: operation?.status === "completed",
          active_project_id: project?.id,
          projects: project ? [project] : [],
          total_projects: project ? 1 : 0,
          features: [],
          configurations: project
            ? [
                {
                  id: "configured-project",
                  type: "project_configuration",
                  version: 1,
                  data: { agent_refs: { analyst: "configured-analyst" } },
                },
              ]
            : [],
          total_features: 0,
          detail: null,
          runtime_installations: [],
        };
        break;
      case "query.standard_catalog":
        result = { records: [] };
        break;
      case "query.configuration_index":
      case "query.configurations":
        result = {
          records: [
            {
              id: "configured-analyst",
              type: "agent",
              role_ref: "configured-role:1",
              capability_ref: "configured-capability",
              name: "配置的需求分析师",
              version: 1,
              scope: "global",
              data: {
                role: "analyst",
                model_ref: "configured-model",
                harness_ref: "configured-harness",
                skills: [],
                tools: [],
                permissions: [],
              },
            },
            {
              id: "configured-role:1",
              definition_id: "configured-role",
              type: "role",
              name: "需求分析",
              scope: "global",
            },
            {
              id: "configured-model",
              type: "model",
              data: { model: "fixture-model", provider: "openai" },
            },
            {
              id: "configured-harness",
              type: "harness",
              data: { provider: "codex", runtime_version: "fixture" },
            },
            {
              id: "configured-instance",
              type: "agent_instance",
              name: "配置的全局 AgentID",
              scope: "global",
              data: { agent_revision_id: "configured-analyst" },
            },
          ],
          total: 5,
        };
        break;
      case "query.repository":
        result = { operations: [operation], worktrees: [] };
        break;
      case "runtime.preparation_status":
        result = { preparations };
        break;
      case "query.role_experience":
        result = {
          records: [],
          total: 0,
          unavailable: [],
          scope: "global",
          agent_revision_id: "configured-analyst",
        };
        break;
      case "session.list":
        result = { sessions: [] };
        break;
      case "session.open":
        commands.push(request);
        error = {
          message: "请先完成 Codex 官方网页登录",
          data: { code: "authentication_required" },
        };
        break;
      case "repository.reconcile":
        commands.push(request);
        operation = {
          ...operation,
          status: "needs_reconciliation",
          reason: "reconcile_requested",
        };
        result = { id: operation.id };
        break;
      default:
        await route.continue();
        return;
    }
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: request.id,
        ...(error ? { error } : { result }),
      },
    });
  });
  return {
    commands,
    ready: () => {
      project.execution_mode = "live";
      operation.status = "completed";
    },
    fail: () => {
      operation.status = "needs_reconciliation";
      operation.reason = "GitHub 账号没有仓库写权限";
    },
    preparing: async (status: string, message: string) => {
      preparations = [{ provider: "dsh", status, message }];
      await page.evaluate(() =>
        window.dispatchEvent(new Event("devdesk.runtime-preparation")),
      );
    },
  };
}
async function openGitHub(page: Page) {
  await page
    .getByRole("button", { name: "打开 GitHub 项目", exact: true })
    .last()
    .click();
  await page
    .getByLabel("GitHub 仓库（owner/repo 或 URL）")
    .fill("fixture/repository");
  await confirm(page);
}

test("打开 GitHub 项目自动接入，完成前阻止工程操作，重载保留仓库", async ({
  page,
}, testInfo) => {
  await ensureSetup(page);
  const fixture = await githubFixture(page);
  await page.reload();
  await openGitHub(page);
  await page.getByRole("button", { name: "工作总览", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "GitHub 仓库", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "工作总览", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "新 Feature", exact: true }),
  ).toBeDisabled();
  expect(fixture.commands[0].method).toBe("domain.project.create");
  expect(
    fixture.commands.find((call) => call.params.connection?.repository)?.params
      .connection,
  ).toMatchObject({
    repository: "fixture/repository",
    mainline: "main",
  });
  await expect(page.getByText(/Simulation mode|模拟项目|模拟场景/)).toHaveCount(
    0,
  );
  fixture.ready();
  await expect(page.getByText("GitHub 已接入", { exact: true })).toBeVisible();
  // The connection notice leaves the work page once the repository is ready.
  const repository = page.getByRole("region", {
    name: "GitHub 仓库状态",
    exact: true,
  });
  await expect(repository).toHaveCount(0);
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  // In the settings the same region is the mainline sync of a connected repository.
  await expect(repository).toHaveCount(1);
  await expect(repository.getByRole("status")).toHaveText("仓库已接入");
  await expect(
    repository.getByRole("button", { name: "同步仓库", exact: true }),
  ).toBeEnabled();
  await expect(
    page.getByRole("region", { name: "GitHub 连接", exact: true }),
  ).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath("github-connection-settings.png"),
    fullPage: true,
  });
  await page.getByRole("button", { name: "工作总览", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "新 Feature", exact: true }),
  ).toBeEnabled();
  await page.reload();
  await expect(page.getByLabel("当前项目", { exact: true })).toContainText(
    "浏览器 GitHub 项目",
  );
  await page.screenshot({
    path: testInfo.outputPath("github-workbench.png"),
    fullPage: true,
  });
});

test("仓库输入错误保留表单，失败接入可直接重试", async ({ page }) => {
  await ensureSetup(page);
  const fixture = await githubFixture(page);
  await page.reload();
  await page
    .getByRole("button", { name: "打开 GitHub 项目", exact: true })
    .last()
    .click();
  const input = page.getByLabel("GitHub 仓库（owner/repo 或 URL）");
  await input.fill("invalid");
  await page
    .getByRole("dialog")
    .getByRole("button", { name: "确认", exact: true })
    .click();
  await expect(page.getByRole("dialog").getByRole("alert")).toContainText(
    "invalid_params",
  );
  await expect(input).toHaveValue("invalid");
  await input.fill("fixture/repository");
  await confirm(page);
  await page.getByRole("button", { name: "工作总览", exact: true }).click();
  fixture.fail();
  await expect(
    page.getByText("GitHub 账号没有仓库写权限", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByText("仓库接入未完成，请解决下方问题后重试", { exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "重试原操作", exact: true }).click();
  await expect
    .poll(() =>
      fixture.commands.some((c) => c.method === "repository.reconcile"),
    )
    .toBe(true);
  await expect(
    page.getByText("仓库接入 · 正在重试", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "重试原操作", exact: true }),
  ).toBeDisabled();
  await expect(page.locator("body")).not.toContainText("reconcile_requested");
});

test("完整 Agent 无需手工登记安装，显示准备及失败原因", async ({ page }) => {
  await ensureSetup(page);
  const fixture = await githubFixture(page);
  await page.reload();
  await openGitHub(page);
  fixture.ready();
  await page.reload();
  await openPackageDiscussion(page, "SD · 浏览器 GitHub 项目");
  await expect(page.getByLabel("Agent", { exact: true })).toHaveValue(
    "configured-analyst",
  );
  await expect(
    page.getByRole("button", { name: "开始 / 续用讨论", exact: true }),
  ).toBeEnabled();
  await fixture.preparing("preparing", "正在构建所选 Harness 的共享运行时");
  await expect(
    page.getByRole("status").filter({ hasText: "正在构建" }),
  ).toBeVisible();
  await page
    .getByRole("button", { name: "开始 / 续用讨论", exact: true })
    .click();
  await expect(
    page.getByRole("alert").filter({ hasText: "authentication_required" }),
  ).toBeVisible();
  const command = fixture.commands.find((c) => c.method === "session.open");
  expect(command.params.payload.agent).toBe("configured-analyst");
  expect(command.params.payload).not.toHaveProperty("model");
  expect(command.params.payload).not.toHaveProperty("provider");
  expect(command.params.payload).not.toHaveProperty("scenario");
  await fixture.preparing("failed", "Docker 连接失败，请启动 Docker 后重试");
  await expect(
    page.getByRole("status").filter({ hasText: "Docker 连接失败" }),
  ).toBeVisible();
  await openPackageEntry(page, "software-development", "项目设置");
  await expect(
    page.getByRole("button", { name: /登记.*镜像|登记本机/ }),
  ).toHaveCount(0);
  await expect(
    page.getByText("尚未准备执行镜像；首次执行时自动准备", {
      exact: true,
    }),
  ).toBeVisible();
});

test("未接入 GitHub 的后端项目不进入 Web 项目列表和工程内容", async ({
  page,
}) => {
  await ensureSetup(page);
  const response = await page.request.post("/rpc", {
    data: {
      jsonrpc: "2.0",
      id: 1,
      method: "project.create",
      params: {
        command_id: crypto.randomUUID(),
        payload: { title: "尚未接入仓库的项目" },
      },
    },
  });
  expect((await response.json()).error).toBeUndefined();
  await page.reload();
  await expect(page.getByLabel("当前项目", { exact: true })).not.toContainText(
    "尚未接入仓库的项目",
  );
  await expect(
    page.getByRole("button", { name: "新 Feature", exact: true }),
  ).toBeDisabled();
  for (const name of ["工作总览", "执行与交付", "角色与代理", "项目设置"]) {
    await page.getByRole("button", { name, exact: true }).click();
    if (name === "角色与代理")
      await expect(
        page.getByRole("heading", { name: "角色与代理", exact: true }),
      ).toBeVisible();
    await expect(page.locator("body")).not.toContainText(
      /Simulation mode|模拟项目|模拟场景|origin=simulated|sim-harness|模拟工程执行身份/,
    );
    // The shared pages are outside the package; its menu is reopened from there.
    if (name === "角色与代理") {
      await openPackageEntry(page, "software-development", "工作总览");
      await expect(
        page.getByLabel("当前项目", { exact: true }),
      ).not.toContainText("尚未接入仓库的项目");
    }
  }
});

test("真实接入设置偏好、密钥表单与浏览器 OAuth 链接", async ({
  page,
  context,
}) => {
  await ensureSetup(page);
  let loginStarts = 0;
  await page.route("**/rpc", async (route) => {
    const request = operationCall(route.request());
    if (request.method === "query.workspace") {
      const response = await route.fetch();
      const body = await response.json();
      body.result.runtime_installations = [
        {
          id: "browser-fixture",
          key: {
            provider: "codex",
            version: "fixture",
            os: "macos",
            arch: "aarch64",
          },
          artifact: { kind: "executable", canonical_path: "/fixture/codex" },
        },
      ];
      await route.fulfill({ json: body });
    } else if (request.method === "codex.auth.start") {
      if (++loginStarts === 1) {
        await route.fulfill({
          json: {
            jsonrpc: "2.0",
            id: request.id,
            error: {
              message: "认证请求超时",
              data: { code: "needs_reconciliation" },
            },
          },
        });
        return;
      }
      await route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: request.id,
          result: {
            loginId: "fixture-login",
            authUrl: "https://auth.openai.com/authorize?fixture=true",
          },
        },
      });
    } else if (request.method === "credentials.status") {
      await route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: request.id,
          result: {
            configured: false,
            storage: "test_vault",
            credential_version: {
              resource: { kind: "setting", id: "credentials.dsh.minimax-cn" },
              revision: 0,
            },
            provider_ref: "fixture-provider:1",
          },
        },
      });
    } else if (request.method === "credentials.configure") {
      expect(request.params.provider).toBe("dsh");
      await route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: request.id,
          result: {
            configured: true,
            storage: "test_vault",
            credential_version: {
              resource: { kind: "setting", id: "credentials.dsh.minimax-cn" },
              revision: 1,
            },
            provider_ref: "fixture-provider:1",
          },
        },
      });
    } else await route.continue();
  });
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  const defaultHarness = page.getByLabel("默认 Agent Harness", { exact: true });
  await defaultHarness.selectOption("dsh");
  await expect(defaultHarness).toHaveValue("dsh");
  await expect(defaultHarness).toBeEnabled();
  await page.reload();
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  await expect(defaultHarness).toHaveValue("dsh");
  const dsh = page.getByRole("region", {
    name: "模型服务商与凭据",
    exact: true,
  });
  const password = dsh.getByLabel("配置或更换 API key");
  await expect(password).toHaveAttribute("type", "password");
  // Explicit synthetic fixture, intercepted before the host: this never writes a real Keychain item.
  await password.fill("synthetic-browser-fixture");
  await dsh.getByRole("button", { name: "保存密钥", exact: true }).click();
  await expect(password).toHaveValue("");
  await expect(
    page.getByText("已保存到系统凭据库", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "登记本机 Codex", exact: true }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "网页登录", exact: true }),
  ).toBeEnabled();
  await context.route("https://auth.openai.com/**", (route) =>
    route.fulfill({ body: "Synthetic OAuth navigation fixture" }),
  );
  await page.getByRole("button", { name: "网页登录", exact: true }).click();
  await expect(
    page.getByText(/无法开始登录，可再次点击重试.*needs_reconciliation/),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "网页登录", exact: true }),
  ).toBeEnabled();
  const popupPromise = page.waitForEvent("popup");
  await page.getByRole("button", { name: "网页登录", exact: true }).click();
  const popup = await popupPromise;
  await expect(popup).toHaveURL(
    "https://auth.openai.com/authorize?fixture=true",
  );
  await popup.close();
  await page.reload();
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  await page.evaluate(() => {
    window.open = () => null;
  });
  await page.getByRole("button", { name: "网页登录", exact: true }).click();
  await expect(
    page.getByRole("link", { name: "打开官方授权网页", exact: true }),
  ).toHaveAttribute("href", "https://auth.openai.com/authorize?fixture=true");
  await expect(page.getByText(/浏览器未打开新窗口/)).toBeVisible();
  await defaultHarness.selectOption("codex");
  await expect(defaultHarness).toBeEnabled();
  // SSE can refresh the workspace while the final settings request completes.
  // Drain intercepted requests before Playwright disposes their API responses.
  await page.unrouteAll({ behavior: "wait" });
});

test("凭据状态后台刷新期间仍可输入，并沿用编辑开始时的版本", async ({
  page,
}) => {
  await ensureSetup(page);
  let hold = false;
  let markRefresh!: () => void;
  const refreshed = new Promise<void>((resolve) => (markRefresh = resolve));
  let release!: () => void;
  const pending = new Promise<void>((resolve) => (release = resolve));
  let saved: any;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (!call.method.startsWith("credentials.")) return route.continue();
    const revision = hold ? 1 : 0;
    if (call.method === "credentials.status" && hold) {
      markRefresh();
      await pending;
    }
    if (call.method === "credentials.configure") saved = call.params;
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: {
          configured: call.method === "credentials.configure",
          available: true,
          storage: "test_vault",
          auth_kind: "api_key",
          credential_version: {
            resource: { kind: "setting", id: "credentials.dsh.minimax-cn" },
            revision,
          },
          provider_ref: "fixture-provider:1",
        },
      },
    });
  });
  try {
    await page.getByRole("button", { name: "项目设置", exact: true }).click();
    const settings = page.getByRole("region", {
      name: "模型服务商与凭据",
      exact: true,
    });
    const password = settings.getByLabel("配置或更换 API key");
    await expect(password).toBeEnabled();
    hold = true;
    await page.evaluate(() =>
      window.dispatchEvent(new Event("devdesk:runtime-options-changed")),
    );
    await refreshed;
    await expect(password).toBeEnabled();
    await password.fill("synthetic-refresh-fixture");
    await expect(password).toHaveValue("synthetic-refresh-fixture");
    release();
    await settings
      .getByRole("button", { name: "保存密钥", exact: true })
      .click();
    await expect(password).toHaveValue("");
    expect(saved.expected_revision).toBe(0);
    expect(saved.provider_ref).toBe("fixture-provider:1");
    expect(saved.api_key).toBe("synthetic-refresh-fixture");
  } finally {
    release();
    await page.unrouteAll({ behavior: "wait" });
  }
});

test("设置移除权限编辑，基础组件提供版本化权限且拒绝旧接口", async ({
  page,
}) => {
  await ensureSetup(page);
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "Permission 定义与版本绑定" }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "基础组件", exact: true }).click();
  await page.getByRole("tab", { name: "Permission", exact: true }).click();
  await expect(
    page.getByRole("region", { name: "Permission 定义", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByText("旧权限配置兼容入口", { exact: true }),
  ).toHaveCount(0);
  const reply = await page.request
    .post("/rpc", {
      data: await workbenchCall(page, "query.permissions", {}),
    })
    .then((r) => r.json());
  expect(reply.error.data.code).toBe("method_not_found");
});
