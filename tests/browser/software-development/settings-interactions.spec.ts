import { operationCall } from "../support/service-operation";
import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures";
import { domainDefaults, workbenchCall } from "../support/domain";
import { shipped } from "../support/shipped";
import { openPackageDiscussion } from "../support/workbench-nav";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

async function setup(page: Page) {
  await page.goto("/?domain=software-development");
  if (
    (
      await page.request
        .get("/capabilities")
        .then((response) => response.json())
    ).setup_required
  ) {
    await page
      .getByLabel("数据目录")
      .fill(mkdtempSync(join(tmpdir(), "devdesk-settings-interactions-")));
    await page.getByRole("button", { name: "初始化 / 打开数据集" }).click();
    await expect(page.getByLabel("数据目录")).toHaveCount(0);
  }
}

test("MiniMax 默认选择、行左侧反馈、自动模型目录与原生工具导航", async ({
  page,
}, info) => {
  await setup(page);
  const requested: string[] = [];
  let failZai = true;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    if (call.method === "settings.update")
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          error: { code: -32000, message: "Fixture failure" },
        },
      });
    if (call.method === "credentials.status")
      result = {
        configured: true,
        available: true,
        storage: "fixture",
        auth_kind: call.params.model_provider === "ollama" ? "none" : "api_key",
      };
    else if (call.method === "query.model_catalog_identity")
      result = {
        identity: `fixture-${call.params.model_provider}`,
        available: true,
      };
    else if (call.method === "codex.auth.models") {
      requested.push("openai");
      result = {
        models: [{ model: "gpt-6.2-sol", displayName: "GPT-6.2 Sol" }],
      };
    } else if (call.method === "models.list") {
      const provider = call.params.model_provider;
      requested.push(provider);
      if (provider === "zai-coding-cn" && failZai) {
        failZai = false;
        return route.fulfill({
          json: {
            jsonrpc: "2.0",
            id: call.id,
            error: { code: -32000, message: "Fixture catalog unavailable" },
          },
        });
      }
      result = {
        source: "pinned_catalog",
        models: [
          {
            id: provider === "minimax-cn" ? "MiniMax-M2.7" : "glm-5.3",
            context_window: 200000,
            max_output_tokens: 8192,
          },
        ],
      };
    } else return route.fallback();
    return route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  await expect(page.getByLabel("运行时后端", { exact: true })).toHaveValue(
    "dsh",
  );
  await expect(page.getByLabel("模型服务商", { exact: true })).toHaveValue(
    "minimax-cn",
  );
  const defaultHarness = page.getByLabel("默认 Agent Harness", { exact: true });
  await defaultHarness.selectOption("dsh");
  const feedback = page.getByText("默认 Harness 保存失败：Fixture failure", {
    exact: true,
  });
  await expect(feedback).toBeVisible();
  const row = defaultHarness.locator("..");
  const left = await row.evaluate(
    (element) =>
      element.getBoundingClientRect().left +
      parseFloat(getComputedStyle(element).paddingLeft),
  );
  expect(Math.abs((await feedback.boundingBox())!.x - left)).toBeLessThan(1);
  expect(
    await feedback.evaluate(
      (element) => getComputedStyle(element).backgroundColor,
    ),
  ).toBe("rgba(0, 0, 0, 0)");

  await page.getByRole("button", { name: "基础组件", exact: true }).click();
  const backend = page.getByLabel("模型后端", { exact: true });
  const model = page.getByRole("combobox", { name: "模型标识", exact: true });
  // The first model of the list is open.
  await expect(
    page.locator(".configuration-list button strong").first(),
  ).toBeVisible();
  await expect(
    page.locator('.configuration-list button[aria-pressed="true"] strong'),
  ).toHaveText(
    await page.locator(".configuration-list button strong").first().innerText(),
  );
  await page.getByRole("button", { name: "编辑 Model", exact: true }).click();
  await backend.selectOption("openai");
  await expect(model.locator('option[value="gpt-6.2-sol"]')).toHaveCount(1);
  await expect(
    page.getByRole("textbox", { name: "模型标识", exact: true }),
  ).toHaveCount(0);
  await model.selectOption("gpt-6.2-sol");
  await backend.selectOption("minimax-cn");
  await expect(model).toHaveValue("");
  await expect(model.locator('option[value="MiniMax-M2.7"]')).toHaveCount(1);
  await model.selectOption("MiniMax-M2.7");
  await expect(page.getByLabel("上下文容量", { exact: true })).toHaveValue(
    "200000",
  );
  await expect(page.getByLabel("最大输出容量", { exact: true })).toHaveValue(
    "8192",
  );
  await backend.selectOption("zai-coding-cn");
  await expect(
    page.getByRole("alert").filter({ hasText: "Fixture catalog unavailable" }),
  ).toBeVisible();
  const refreshModels = page.getByRole("button", {
    name: "刷新模型目录",
    exact: true,
  });
  const modelBox = (await model.boundingBox())!;
  const refreshBox = (await refreshModels.boundingBox())!;
  expect(Math.abs(modelBox.y - refreshBox.y)).toBeLessThan(1.5);
  expect(
    Math.abs(
      modelBox.y + modelBox.height / 2 - (refreshBox.y + refreshBox.height / 2),
    ),
  ).toBeLessThan(1.5);
  await refreshModels.click();
  await expect(model.locator('option[value="glm-5.3"]')).toHaveCount(1);
  expect(requested).toContain("openai");
  expect(requested).toContain("minimax-cn");
  await expect
    .poll(
      () => requested.filter((provider) => provider === "zai-coding-cn").length,
    )
    .toBe(2);

  await page.getByRole("tab", { name: "Harness", exact: true }).click();
  await page.getByRole("button", { name: "编辑 Harness", exact: true }).click();
  await page.getByLabel("运行时后端", { exact: true }).selectOption("dsh");
  const providerRows = page
    .getByRole("group", { name: "支持的模型服务商", exact: true })
    .locator("label");
  await expect(providerRows).toHaveCount(4);
  for (const provider of await providerRows.all()) {
    const checkbox = (await provider.getByRole("checkbox").boundingBox())!;
    const description = (await provider.locator("span").boundingBox())!;
    expect(checkbox.x + checkbox.width).toBeLessThan(description.x);
    expect(
      Math.abs(
        checkbox.y +
          checkbox.height / 2 -
          description.y -
          description.height / 2,
      ),
    ).toBeLessThan(2);
  }
  await page.screenshot({
    path: info.outputPath("harness-provider-rows.png"),
    fullPage: true,
  });
  await page.getByRole("tab", { name: "Harness Tools", exact: true }).click();
  const native = page.getByRole("region", {
    name: "原生工具目录",
    exact: true,
  });
  await expect(
    native.getByRole("heading", { name: "适用 Harness", exact: true }),
  ).toHaveCount(0);
  const dsh = native.locator(".native-tool-group").filter({
    has: page.getByRole("heading", {
      name: "DSH Native Tools",
      exact: true,
    }),
  });
  await native
    .locator(".configuration-list")
    .getByRole("button", { name: /DSH Native Tools/ })
    .click();
  await expect(dsh).toContainText("适用 Harness：DeepSeek Harness 0.2.2-rc.1");
  await dsh
    .getByRole("heading", { name: "DSH Native Tools", exact: true })
    .click();
  await expect(
    page.getByRole("tab", { name: "Harness Tools", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await page.getByRole("tab", { name: "Harness", exact: true }).click();
  await page
    .locator(".configuration-list")
    .getByRole("button", { name: /DeepSeek Harness/ })
    .click();
  await expect(page.getByLabel("运行时后端", { exact: true })).toHaveValue(
    "dsh",
  );
  await expect(
    page.getByLabel("Harness 发行版本", { exact: true }),
  ).toHaveValue("0.2.2-rc.1");
  const installation = page.getByRole("textbox", {
    name: "Harness 安装与登录组件",
    exact: true,
  });
  await expect(installation).toBeVisible();
  expect(JSON.parse(await installation.inputValue()).package).toBe(
    "@deepseek-ai/dsh",
  );
  await page.unrouteAll({ behavior: "wait" });
});

test("项目与 Global 历史合并事件和工具调用，统一排序分页并保留审批", async ({
  page,
}, info) => {
  await setup(page);
  const workspaceResponse = await page.request.post("/rpc", {
    data: await workbenchCall(page, "query.workspace", {}, 1),
  });
  const base = (await workspaceResponse.json()).result;
  const project = {
    id: crypto.randomUUID(),
    title: "历史范围测试项目",
    revision: 1,
  };
  await page.route("**/capabilities", (route) =>
    route.fulfill({
      json: { setup_required: false, active_project_id: project.id },
    }),
  );
  const time = Date.now();
  let paginated = false;
  const calls = [
    {
      id: "call-success",
      name: "读取构建报告",
      status: "succeeded",
      text: "Fixture build report",
    },
    {
      id: "call-approval",
      name: "更新工单",
      status: "awaiting_approval",
      text: "Fixture pending update",
    },
  ].map((call, index) => ({
    id: call.id,
    name: call.name,
    revision: 1,
    created_at: time + (index === 0 ? 3000 : 1000),
    data: {
      status: call.status,
      remote_effect: call.status === "succeeded" ? "applied" : "unknown",
      invocation: {
        tool: { revision_id: "fixture-tool", binding_ref: "fixture-binding" },
        agent_instance_id: "fixture-agent",
        arguments: { report: "build" },
      },
      receipt: {
        status: call.status,
        content: [{ type: "text", text: call.text }],
      },
    },
  }));
  const globalCall = {
    ...calls[0],
    id: "call-global",
    name: "Global 接入调用",
  };
  let approved = false;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    if (call.method === "query.workspace")
      result = {
        ...base,
        active_project: project,
        projects: [project],
        repository_ready: true,
      };
    else if (call.method === "query.project_directory") {
      // The kernel lists a package's project only to a read naming the package.
      const projects =
        call.params.domain_id === "software-development" ? [project] : [];
      result = { projects, total_projects: projects.length };
    } else if (call.method === "query.history") {
      expect(call.params.include_tool_calls).toBe(true);
      const isGlobal = call.params.scope === "global";
      expect(call.params.project_id).toBe(isGlobal ? undefined : project.id);
      const event = {
        id: 1,
        kind: `${call.params.scope} 事件`,
        detail: "Fixture event",
        target: isGlobal ? "global" : project.id,
        time: time + 2000,
      };
      const records = [
        { type: "event", time: event.time, event },
        ...(isGlobal ? [globalCall] : calls).map((call) => ({
          type: "tool_call",
          time: call.created_at,
          call,
        })),
        ...(!isGlobal && paginated
          ? Array.from({ length: 52 }, (_, index) => ({
              type: "event",
              time: time - index * 1000,
              event: {
                id: index + 2,
                kind: `较早事件 ${index + 1}`,
                detail: "Earlier event",
                target: project.id,
                time: time - index * 1000,
              },
            }))
          : []),
      ].sort((a, b) => b.time - a.time);
      result = {
        records: records.slice(
          call.params.offset,
          call.params.offset + call.params.limit,
        ),
        total: records.length,
      };
    } else if (call.method === "tool.call.approve") {
      approved = call.params.payload.approve;
      calls[1].data.status = "succeeded";
      calls[1].data.receipt.status = "succeeded";
      result = { id: calls[1].id };
    } else return route.fallback();
    return route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(`/?tab=history&project_id=${encodeURIComponent(project.id)}`);
  const scope = page.getByLabel("历史范围", { exact: true });
  await expect(scope.locator("option")).toHaveText([
    "Global",
    "SD · 历史范围测试项目",
  ]);
  await expect(scope).toHaveValue(project.id);
  await expect(page.getByLabel("调用记录归属", { exact: true })).toHaveCount(0);
  await expect(page.getByText("project 事件", { exact: true })).toBeVisible();
  const history = page.getByRole("region", {
    name: "历史记录",
    exact: true,
  });
  await expect(history.locator(".history-row")).toHaveCount(3);
  await expect(history.locator(".history-row code")).toHaveCount(0);
  await expect(history.locator(".event-id")).toHaveText(["#1", "#2", "#3"]);
  await expect(history).not.toContainText(globalCall.name);
  await expect(
    page.locator(".panel").filter({
      has: page.getByRole("heading", { name: "持久化事件", exact: true }),
    }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("heading", { name: "Tools调用记录", exact: true }),
  ).toHaveCount(0);
  await expect(history.locator(".history-row strong")).toHaveText([
    "读取构建报告",
    "project 事件",
    "更新工单",
  ]);
  await expect(history.getByRole("textbox")).toHaveCount(0);
  await expect(history).toContainText("按时间倒序 · 每页 50 条");
  await expect(history.locator(".pagination")).toContainText("第 1 页");
  await expect(history.locator(".configuration-layout")).toHaveCount(0);
  await expect(
    history.getByText("选择调用查看参数、权限、来源与结果。", { exact: true }),
  ).toHaveCount(0);
  await expect(history.getByRole("article", { name: "调用详情" })).toHaveCount(
    0,
  );
  const report = history.getByRole("button", {
    name: "读取构建报告",
    exact: true,
  });
  await report.click();
  await expect(report).toHaveAttribute("aria-expanded", "true");
  const detail = history.getByRole("article", { name: "调用详情" });
  await expect(detail).toContainText("Fixture build report");
  await expect(detail.locator("..")).toHaveClass("tool-call-history-item");
  await page.screenshot({
    path: info.outputPath("tool-call-event-history.png"),
    fullPage: true,
  });
  await report.click();
  await expect(detail).toHaveCount(0);
  await history.getByRole("button", { name: "更新工单", exact: true }).click();
  await history
    .getByRole("button", { name: "批准此调用", exact: true })
    .click();
  expect(approved).toBe(true);
  await expect(
    history.getByRole("article", { name: "调用详情" }),
  ).toContainText("succeeded");
  await scope.selectOption({ label: "Global" });
  await expect(page.getByText("global 事件", { exact: true })).toBeVisible();
  await expect(page.getByText("project 事件", { exact: true })).toHaveCount(0);
  await expect(history.locator(".history-row")).toHaveCount(2);
  await expect(history).toContainText(globalCall.name);
  await expect(history).not.toContainText("更新工单");
  await expect(history.locator(".history-row strong")).toHaveText([
    "Global 接入调用",
    "global 事件",
  ]);
  await scope.selectOption(project.id);
  await expect(page.getByText("project 事件", { exact: true })).toBeVisible();
  await expect(history.locator(".history-row")).toHaveCount(3);
  await expect(history).not.toContainText(globalCall.name);
  paginated = true;
  await history
    .getByRole("button", { name: "刷新历史记录", exact: true })
    .click();
  await expect(history.locator(".history-row")).toHaveCount(50);
  await history.getByRole("button", { name: "下一页", exact: true }).click();
  await expect(history.locator(".pagination")).toContainText("第 2 页");
  await expect(history.locator(".history-row")).toHaveCount(5);
  await expect(history.locator(".history-row strong")).toHaveText([
    "较早事件 48",
    "较早事件 49",
    "较早事件 50",
    "较早事件 51",
    "较早事件 52",
  ]);
  await expect(
    history.getByRole("button", { name: "下一页", exact: true }),
  ).toBeDisabled();
  await scope.selectOption({ label: "Global" });
  await expect(history.locator(".pagination")).toContainText("第 1 页");
  await expect(history.locator(".history-row")).toHaveCount(2);
  await page.unrouteAll({ behavior: "wait" });
});

test("角色讨论使用 Role 与 Agent 定义并直接选择开始讨论", async ({ page }) => {
  await setup(page);
  await page.goto("/?tab=actors&config_tab=agent");
  await expect(
    page.getByRole("tab", { name: "Agent", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(
    page.getByRole("tab", { name: "Agent 定义", exact: true }),
  ).toHaveCount(0);
  await expect(page.getByRole("tablist").getByRole("tab")).toHaveCount(3);
  await expect(page).toHaveURL(/config_tab=agent(?:&|$)/);
  await openPackageDiscussion(page, "SD · 不指定项目");
  await expect(page.getByLabel("讨论范围", { exact: true })).toHaveValue(
    "global",
  );
  const role = page.getByLabel("讨论角色", { exact: true });
  await role.selectOption("software-development.role-analyst");
  const { role_agent_bindings } = await domainDefaults(page);
  const agentId = role_agent_bindings["software-development.role-analyst:2"];
  const agent = page.getByLabel("Agent", { exact: true });
  await agent.selectOption(agentId);
  await expect(agent).toHaveValue(agentId);
  await expect(
    agent.getByRole("option", { name: /新建Agent实例/ }),
  ).toHaveCount(0);
  const request = page.waitForRequest(
    (request) =>
      request.url().endsWith("/rpc") &&
      operationCall(request)?.method === "session.open",
  );
  const permissionMessage =
    "「Codex」保存的权限绑定与当前版本的运行规则不一致。请在该组件重新应用权限。";
  let openAttempts = 0;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method !== "session.open") return route.fallback();
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        ...(++openAttempts === 1
          ? {
              error: {
                code: -32000,
                message: permissionMessage,
                data: { code: "permission_asset_mismatch" },
              },
            }
          : { result: { id: "discussion-session" } }),
      },
    });
  });
  const openDiscussion = page.getByRole("button", {
    name: "开始 / 续用讨论",
    exact: true,
  });
  await openDiscussion.click();
  expect(operationCall(await request).params.payload).toEqual({
    agent: agentId,
  });
  await expect(
    page
      .getByRole("alert", { name: "" })
      .filter({ hasText: permissionMessage }),
  ).toHaveText(permissionMessage);
  await openDiscussion.click();
  await expect(page.getByText(permissionMessage, { exact: true })).toHaveCount(
    0,
  );
});

test("讨论页先打开团队主管，由哪个 Agent 答复跟随该角色的默认绑定", async ({
  page,
}) => {
  await setup(page);
  const { role_agent_bindings } = await domainDefaults(page);
  const bound = (role: string) =>
    role_agent_bindings[shipped(`software-development.role-${role}`)];
  const role = page.getByLabel("讨论角色", { exact: true });
  const agent = page.getByLabel("Agent", { exact: true });
  await openPackageDiscussion(page, "SD · 不指定项目");
  await expect(role).toHaveValue("software-development.role-team-manager");
  await expect(agent).toHaveValue(bound("team-manager"));

  // Another default for the role changes who answers, without a change of the page.
  const rebound = shipped(
    "software-development.agent-team-manager-codex-gpt-6-3-astra-high",
  );
  expect(rebound).not.toBe(bound("team-manager"));
  await page.route("**/rpc", async (route) => {
    if (
      operationCall(route.request()).method !== "query.configuration_defaults"
    )
      return route.fallback();
    const response = await route.fetch();
    const json = await response.json();
    await route.fulfill({
      response,
      json: {
        ...json,
        result: {
          ...json.result,
          role_agent_bindings: {
            ...json.result.role_agent_bindings,
            [shipped("software-development.role-team-manager")]: rebound,
          },
        },
      },
    });
  });
  await page.reload();
  await expect(role).toHaveValue("software-development.role-team-manager");
  await expect(agent).toHaveValue(rebound);
  await role.selectOption("software-development.role-analyst");
  await expect(agent).toHaveValue(bound("analyst"));
  await page.unrouteAll({ behavior: "wait" });
});

test("清理项目后旧链接返回可用工作台", async ({ page }) => {
  await setup(page);
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (
      call.method !== "project.open_github" ||
      call.params.target !== "deleted-project"
    )
      return route.fallback();
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        error: {
          code: -32000,
          message: "项目不存在",
          data: { code: "not_found" },
        },
      },
    });
  });
  await page.goto(
    "/?tab=projects&project_id=deleted-project&feature_id=deleted-feature&task_id=deleted-task",
  );
  await expect(
    page.getByRole("heading", { name: "项目管理", exact: true }).first(),
  ).toBeVisible();
  await expect(page).not.toHaveURL(
    /deleted-project|deleted-feature|deleted-task/,
  );
  await expect(page.getByText(/not_found · 项目不存在/)).toHaveCount(0);
});

test("MCP 和 Tools 在同一列表内新建与编辑，Skills 导入位于编辑区", async ({
  page,
}, info) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await setup(page);
  for (const [tab, kind, field] of [
    ["mcp", "MCP", "MCP URL"],
    ["http", "HTTP API", "API Base URL"],
  ]) {
    await page.goto(`/?tab=components&config_tab=${tab}`);
    const manager = page.getByRole("region", {
      name: `${kind} 接入管理`,
      exact: true,
    });
    const list = manager.locator(".configuration-list");
    await expect(
      page.getByRole("region", { name: `${kind} 新建接入`, exact: true }),
    ).toHaveCount(0);
    await list
      .getByRole("button", { name: `新建 ${kind} 接入源`, exact: true })
      .click();
    const name = `${kind} unified ${crypto.randomUUID().slice(0, 6)}`;
    await manager.getByLabel("接入名称", { exact: true }).fill(name);
    await manager
      .getByLabel(field, { exact: true })
      .fill("https://example.test/api");
    await manager
      .getByRole("button", { name: "创建接入源", exact: true })
      .click();
    await expect(manager.getByRole("status")).toContainText("接入定义已保存");
    const item = list.getByRole("button", { name: new RegExp(name) });
    await expect(item).toHaveClass("selected");
    const itemBox = (await item.boundingBox())!;
    const formBox = (await manager
      .getByLabel("接入名称", { exact: true })
      .boundingBox())!;
    expect(itemBox.x + itemBox.width).toBeLessThan(formBox.x);
    await manager
      .getByRole("button", { name: "编辑接入源", exact: true })
      .click();
    await manager
      .getByLabel("接入名称", { exact: true })
      .fill(`${name} revised`);
    await manager
      .getByRole("button", { name: "保存接入新修订", exact: true })
      .click();
    await expect(manager.getByRole("status")).toContainText("接入定义已保存");
    await page.reload();
    await expect(manager.getByLabel("接入名称", { exact: true })).toHaveValue(
      `${name} revised`,
    );
    await list
      .getByRole("button", { name: `新建 ${kind} 接入源`, exact: true })
      .click();
    await expect(manager.getByLabel("接入名称", { exact: true })).toHaveValue(
      "",
    );
    await expect(
      manager.getByRole("button", { name: "创建接入源", exact: true }),
    ).toBeVisible();
    await expect(page).not.toHaveURL(/config_object=/);
    await list
      .getByRole("button", { name: new RegExp(`${name} revised`) })
      .click();
    await expect(manager.getByLabel("接入名称", { exact: true })).toHaveValue(
      `${name} revised`,
    );
    await page.screenshot({
      path: info.outputPath(`${tab}-unified-editor.png`),
      fullPage: true,
    });
  }
  await page.goto("/?tab=components&config_tab=skills");
  const skills = page.getByRole("region", { name: "Skill 管理", exact: true });
  const list = skills.locator(".configuration-list");
  await expect(
    page.getByRole("region", { name: "Skill 包导入", exact: true }),
  ).toHaveCount(0);
  await list
    .getByRole("button", { name: "导入 Skill 包", exact: true })
    .click();
  const importer = skills.getByRole("region", {
    name: "Skill 包导入",
    exact: true,
  });
  await expect(importer).toBeVisible();
  const listBox = (await list.boundingBox())!;
  const importerBox = (await importer.boundingBox())!;
  expect(listBox.x + listBox.width).toBeLessThan(importerBox.x);
  await page.screenshot({
    path: info.outputPath("skills-unified-editor.png"),
    fullPage: true,
  });
  await list.getByRole("button", { name: "新建 Skill", exact: true }).click();
  await expect(importer).toHaveCount(0);
  await expect(
    skills.getByRole("button", { name: "创建 Skill", exact: true }),
  ).toBeVisible();
  expect(errors).toEqual([]);
});
