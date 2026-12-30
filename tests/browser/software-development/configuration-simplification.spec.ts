import { operationCall } from "../support/service-operation";
import { expect, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { test } from "./fixtures";
import { workbenchCall, domainDefaults } from "../support/domain";
import { useMockCodexCatalog } from "../support/model-catalog";
import { openPackageDiscussion } from "../support/workbench-nav";
import { revisionOf } from "./catalog";
import { shipped as newest } from "../support/shipped";
useMockCodexCatalog();
async function rpc(page: Page, method: string, params: object = {}) {
  const value = await page.request
    .post("/rpc", { data: await workbenchCall(page, method, params) })
    .then((r) => r.json());
  expect(value.error, JSON.stringify(value)).toBeUndefined();
  return value.result;
}
test("OAuth 登录组件诊断与执行镜像分别展示", async ({
  page,
  context,
}, info) => {
  let installed = false;
  let imagesPrepared = false;
  let finishPreparation!: () => void;
  const preparing = new Promise<void>((done) => {
    finishPreparation = done;
  });
  const native = {
    id: "native-auth",
    key: {
      provider: "codex",
      version: "0.167.0",
      os: "macos",
      arch: "aarch64",
    },
    artifact: { kind: "executable", canonical_path: "/fixture/login/codex" },
  };
  const images = [
    {
      id: "codex-image",
      key: {
        provider: "codex",
        version: "0.167.0",
        os: "linux",
        arch: "aarch64",
      },
      artifact: {
        kind: "docker_image",
        image_id: "sha256:fixture-codex-image",
      },
    },
    {
      id: "dsh-image",
      key: {
        provider: "dsh",
        version: "fixture",
        os: "linux",
        arch: "aarch64",
      },
      artifact: {
        kind: "oci_image",
        reference: "registry.example/dsh@sha256:fixture",
      },
    },
  ];
  await context.route("https://auth.openai.com/**", (route) =>
    route.fulfill({
      body: "Official authorization fixture",
      contentType: "text/html",
    }),
  );
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (["query.workspace", "query.ui_bootstrap"].includes(call.method)) {
      const response = await route.fetch();
      const body = await response.json();
      body.result.runtime_installations = [
        ...(installed ? [native] : []),
        ...(imagesPrepared ? images : []),
      ];
      await route.fulfill({ json: body });
      return;
    }
    let result;
    if (call.method === "codex.auth.status") result = { authenticated: false };
    else if (call.method === "codex.auth.start") {
      installed = true;
      result = {
        loginId: "fixture-login",
        authUrl: "https://auth.openai.com/authorize?fixture=settings-assets",
      };
    } else if (call.method === "runtime.prepare") {
      await preparing;
      imagesPrepared = true;
      result = images[0];
    } else if (
      call.method === "runtime.preparation_status" &&
      !imagesPrepared
    ) {
      result = {
        preparations: [
          {
            provider: "codex",
            status: "preparing",
            message: "正在构建执行镜像",
            started: Date.now() - 5000,
          },
        ],
      };
    } else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto("/?tab=settings");
  const oauth = page.locator(".setting-row").filter({
    has: page.getByRole("heading", {
      name: "Codex · ChatGPT OAuth",
      exact: true,
    }),
  });
  const execution = page.locator(".setting-row").filter({
    has: page.getByRole("heading", { name: "执行镜像", exact: true }),
  });
  const harness = page.getByRole("region", {
    name: "默认 Agent Harness 配置",
    exact: true,
  });
  await expect(harness).toContainText("默认 Agent Harness");
  await expect(harness).toContainText("执行镜像");
  await expect(
    page.getByText("本地安装与执行镜像", { exact: true }),
  ).toHaveCount(0);
  await expect(
    oauth.getByText("登录组件尚未准备，网页登录时自动准备", { exact: true }),
  ).toBeVisible();
  await expect(oauth.locator("details")).toHaveCount(0);
  await expect(
    execution.getByText("尚未准备执行镜像；首次执行时自动准备", {
      exact: true,
    }),
  ).toBeVisible();
  const opened = page.waitForEvent("popup");
  await oauth.getByRole("button", { name: "网页登录", exact: true }).click();
  const authorization = await opened;
  await expect(authorization).toHaveURL(/auth\.openai\.com\/authorize/);
  await authorization.close();
  await expect(
    oauth.getByText("登录组件已安装", { exact: true }),
  ).toBeVisible();
  for (const text of ["0.167.0", "macos/aarch64", "/fixture/login/codex"])
    await expect(oauth.getByText(text, { exact: true })).toBeHidden();
  await expect(execution).not.toContainText(/macos|\/fixture\/login\/codex/);
  await expect(
    execution.getByText("尚未准备执行镜像；首次执行时自动准备", {
      exact: true,
    }),
  ).toBeVisible();
  const diagnostic = oauth.getByText("登录组件诊断详情", { exact: true });
  await diagnostic.click();
  for (const text of ["0.167.0", "macos/aarch64", "/fixture/login/codex"])
    await expect(oauth.getByText(text, { exact: true })).toBeVisible();
  await diagnostic.click();
  await expect(
    oauth.getByText("/fixture/login/codex", { exact: true }),
  ).toBeHidden();
  await execution
    .getByRole("button", { name: "准备所选 Harness 执行镜像", exact: true })
    .click();
  const progress = execution.getByRole("progressbar", {
    name: "执行镜像准备进度",
  });
  await expect(progress).toBeVisible();
  await expect(execution).toContainText(/正在构建执行镜像 · 已用 \d+ 秒/);
  const button = (await execution.getByRole("button").boundingBox())!;
  const bar = (await progress.boundingBox())!;
  expect(bar.x).toBeGreaterThan(button.x + button.width);
  expect(
    Math.abs(bar.y + bar.height / 2 - button.y - button.height / 2),
  ).toBeLessThan(1);
  finishPreparation();
  await expect(progress).toHaveCount(0);
  await expect(execution).toContainText("sha256:fixture-codex-image");
  await expect(execution).toContainText("registry.example/dsh@sha256:fixture");
  await expect(execution).not.toContainText(
    /macos|\/fixture\/login\/codex|尚未准备执行镜像/,
  );
  await expect(oauth).not.toContainText(/fixture-codex-image|registry.example/);
  await expect(
    oauth.getByText("登录组件已安装", { exact: true }),
  ).toBeVisible();
  await page.screenshot({
    path: info.outputPath("settings-assets.png"),
    fullPage: true,
  });
});
test("配置归属与权限分栏，Workflow 内嵌调度", async ({ page }, info) => {
  await page.goto("/?tab=components&config_tab=permission");
  await expect(page.getByLabel("统一权限 JSON")).toBeVisible();
  for (const name of ["运行资源", "调度策略"])
    await expect(page.getByRole("tab", { name, exact: true })).toHaveCount(0);
  await expect(page.getByText("执行授权", { exact: true })).toHaveCount(0);
  const list = page.getByRole("complementary", { name: "权限列表" });
  const detail = page.getByRole("region", { name: "权限详情" });
  const listAtDesktop = (await list.boundingBox())!;
  const detailAtDesktop = (await detail.boundingBox())!;
  expect(detailAtDesktop.x).toBeGreaterThan(
    listAtDesktop.x + listAtDesktop.width,
  );
  await expect(page.getByLabel("ExecutionScope JSON")).toHaveCount(0);
  await page.screenshot({
    path: info.outputPath("permission-layout.png"),
    fullPage: true,
  });
  const desktop = page.viewportSize()!;
  await page.setViewportSize({ width: 390, height: 850 });
  const listAtMobile = (await list.boundingBox())!;
  const detailAtMobile = (await detail.boundingBox())!;
  const sandboxAtMobile = (await list
    .getByRole("group", { name: "Sandbox", exact: true })
    .boundingBox())!;
  expect(sandboxAtMobile.y + sandboxAtMobile.height).toBeLessThanOrEqual(
    listAtMobile.y + listAtMobile.height,
  );
  expect(detailAtMobile.y).toBeGreaterThan(
    listAtMobile.y + listAtMobile.height,
  );
  expect(detailAtMobile.x + detailAtMobile.width).toBeLessThanOrEqual(390);
  await page.screenshot({
    path: info.outputPath("permission-layout-mobile.png"),
    fullPage: true,
  });
  await page.setViewportSize(desktop);
  await page.goto(
    "/?tab=components&config_tab=harness&config_object=builtin-harness-codex-managed%3A2",
  );
  await expect(page.getByLabel("Harness 安装与登录组件")).toHaveValue(
    /@openai\/codex/,
  );
  await expect(page.getByLabel("运行资源精确修订")).toHaveCount(0);
  await page.goto(
    "/?tab=components&config_tab=sandbox&config_object=builtin-sandbox-docker%3A2",
  );
  await expect(page.getByLabel("Docker 基础环境与构建")).toHaveValue(
    /base_image/,
  );
  const defaults = await domainDefaults(page);
  await page.goto(
    `/?tab=workflows&config_tab=workflow&workflow_id=${encodeURIComponent(defaults.workflow_ref)}`,
  );
  await expect(page.getByLabel("调度配置")).toBeVisible();
  expect(
    JSON.parse(await page.getByLabel("调度配置").inputValue()).agent
      .max_turns_per_wakeup,
  ).toBe(8);
  await page.setViewportSize({ width: 760, height: 1000 });
  await page.screenshot({
    path: info.outputPath("workflow-scheduling.png"),
    fullPage: true,
  });
});
test("网页登录展示阶段并可在准备阶段取消", async ({ page }) => {
  let cancel = false;
  let finish: () => void = () => {};
  const done = new Promise<void>((resolve) => {
    finish = resolve;
  });
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "codex.auth.start") {
      await done;
      await route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          error: { message: "准备已取消", data: { code: "cancelled" } },
        },
      });
      return;
    }
    if (call.method === "codex.auth.preparation_status") {
      await route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            preparations: [
              {
                provider: "codex-auth",
                message: "校验本地缓存",
                started: Date.now() - 3000,
              },
            ],
          },
        },
      });
      return;
    }
    if (call.method === "codex.auth.preparation_cancel") {
      cancel = true;
      finish();
      await route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: { cancel_requested: true },
        },
      });
      return;
    }
    await route.fallback();
  });
  await page.goto("/?domain=software-development");
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  await page.getByRole("button", { name: "网页登录", exact: true }).click();
  await expect(page.getByText(/校验本地缓存 · 已用/)).toBeVisible();
  await page.getByRole("button", { name: "取消登录准备", exact: true }).click();
  await expect.poll(() => cancel).toBe(true);
  await expect(page.getByText(/准备已取消/)).toBeVisible();
});
test("授权地址返回后立即打开新页，工作区刷新不阻塞", async ({
  page,
  context,
}) => {
  let hold = false;
  let release: () => void = () => {};
  const wait = new Promise<void>((resolve) => {
    release = resolve;
  });
  await context.route("https://auth.openai.com/**", (route) =>
    route.fulfill({
      body: "Official authorization fixture",
      contentType: "text/html",
    }),
  );
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "codex.auth.start") {
      hold = true;
      await route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            loginId: "login",
            authUrl: "https://auth.openai.com/authorize?fixture=1",
          },
        },
      });
      return;
    }
    if (hold && call.method === "query.workspace") await wait;
    await route.fallback();
  });
  await page.goto("/?domain=software-development");
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  const opened = page.waitForEvent("popup");
  await page.getByRole("button", { name: "网页登录", exact: true }).click();
  const authorization = await opened;
  try {
    await expect(authorization).toHaveURL(/auth\.openai\.com\/authorize/);
    await expect(
      page.getByRole("button", { name: "检查登录状态", exact: true }),
    ).toBeEnabled();
  } finally {
    release();
    await authorization.close();
  }
});
test("流式与历史回复易读，工具摘要保留参数、结果和原始事件", async ({
  page,
  context,
}, info) => {
  await page.goto("/?domain=software-development");
  const defaults = await domainDefaults(page);
  const agent =
    defaults.role_agent_bindings["software-development.role-analyst:2"];
  const instance = await rpc(page, "agent.instance.create", {
    command_id: crypto.randomUUID(),
    payload: { name: "展示验证", agent_revision_id: agent, scope: "global" },
  });
  const session = {
    id: "fixture-session",
    owner_id: "global",
    scope: "global",
    agent,
    revision: 1,
    lifecycle: "idle",
    agent_instance_id: instance.id,
    runtime_binding: {
      installation: { key: { provider: "codex" } },
      agent_configuration: { agent_instance_id: instance.id },
      work_type: "discussion",
    },
  };
  const userEvent = {
    id: "user-input",
    sequence: 1,
    kind: "user",
    content: "请检查这段回复。",
    mode: "full",
    turn_id: "turn",
  };
  const events = [
    {
      id: "delta-1",
      sequence: 6,
      kind: "assistant",
      content: "临时",
      mode: "delta",
      turn_id: "turn",
      provider_item: "message",
    },
    {
      id: "delta-2",
      sequence: 9,
      kind: "assistant",
      content: "内容",
      mode: "delta",
      turn_id: "turn",
      provider_item: "message",
    },
    {
      id: "full",
      sequence: 10,
      kind: "assistant",
      content:
        "最终完整回答\n\n" +
        "这是一段较长的正文，用于确认前面的行可以使用内容框的完整宽度。".repeat(
          10,
        ) +
        "\n\n正文最后一行。",
      mode: "full",
      turn_id: "turn",
      provider_item: "message",
    },
    {
      id: "stop",
      sequence: 23,
      kind: "status",
      content: JSON.stringify({
        operation_id: "operation",
        writer_revoked: true,
        mode: "normal_stop",
        requires_successor: false,
      }),
      mode: "full",
      turn_id: "turn",
    },
    {
      id: "end",
      sequence: 24,
      kind: "status",
      content: "completed",
      mode: "full",
      turn_id: "turn",
    },
  ];
  const toolEvents = [
    {
      id: "search-start",
      sequence: 2,
      provider_item: "search",
      content: { type: "webSearch", action: { query: "search-request-body" } },
    },
    {
      id: "search-complete",
      sequence: 3,
      provider_item: "search",
      content: {
        type: "webSearch",
        status: "completed",
        action: { query: "search-request-body" },
        result: "search-response-body",
      },
    },
    {
      id: "command",
      sequence: 5,
      provider_item: "command",
      content: {
        type: "commandExecution",
        command: "command-request-body",
        aggregatedOutput: "command-response-body",
        error: "command-error-body",
        status: "failed",
        exitCode: 1,
      },
    },
    {
      id: "tool-call",
      sequence: 7,
      provider_item: "tool/call:read",
      content: {
        message: { name: "readFile", arguments: { path: "read-request-body" } },
      },
    },
    {
      id: "tool-result",
      sequence: 8,
      provider_item: "tool/result:read",
      content: { message: { output: "read-response-body" } },
    },
    {
      id: "plain-tool",
      sequence: 11,
      provider_item: "plain-tool",
      content: "plain-tool-body",
    },
    {
      id: "search-late",
      sequence: 12,
      provider_item: "search",
      content: { type: "webSearch", result: "late-response-body" },
    },
    {
      id: "bash-start",
      sequence: 13,
      provider_item: "bash",
      content: {
        sessionUpdate: "tool_call",
        toolCallId: "bash",
        title: "Bash",
        rawInput: {
          command: "node --test test/example.test.cjs",
          cwd: "/work",
        },
      },
    },
    {
      id: "bash-end",
      sequence: 14,
      provider_item: "bash",
      content: {
        sessionUpdate: "tool_call_update",
        toolCallId: "bash",
        status: "completed",
        rawOutput: {
          exitCode: 0,
          content: [
            {
              text:
                "测试完成\n" + "测试日志\n".repeat(80) + "未展开的长日志末尾",
            },
          ],
        },
      },
    },
    {
      id: "read-without-args",
      sequence: 15,
      provider_item: "no-args",
      content: {
        sessionUpdate: "tool_call",
        title: "Read",
        status: "in_progress",
      },
    },
  ].map((event) => ({
    ...event,
    content:
      typeof event.content === "string"
        ? event.content
        : JSON.stringify(event.content),
    kind: "tool",
    mode: "full",
    turn_id: "turn",
  }));
  const layoutEvents = [
    {
      id: "list-reply",
      content: "列表回复\n\n1. 第一项\n2. **列表最后一项**",
    },
    {
      id: "code-reply",
      content: "代码回复\n\n```ts\nconst answer = 42;\n```",
    },
    {
      id: "table-reply",
      content: "| 名称 | 值 |\n| --- | --- |\n| 表格回复 | 42 |",
    },
    {
      id: "wrapping-reply",
      content: "自然换行验证：" + "连续正文内容".repeat(80),
    },
    {
      id: "unfinished-object",
      content:
        '{"status":"completed","summary":"**已整理**缺少结尾括号的回复。","outputs":{"result":{"tests":[1,2]}}',
    },
    {
      id: "unescaped-quotes",
      content:
        '{"status":"completed","summary":"通过 "示例引号" 看清结论。","outputs":{"result":"不应直接展开的交付内容"}}',
    },
    {
      id: "fenced-reply",
      content:
        '先核对记录。\n\n```json\n{"status":"completed","summary":"围栏中的 **结论**。","outputs":{"result":"不应直接展开的交付内容"}}\n```\n\n以上是本轮结果。',
    },
  ].map((event, index) => ({
    ...event,
    sequence: 16 + index,
    kind: "assistant",
    mode: "full",
    turn_id: "turn",
    provider_item: event.id,
  }));
  const otherTurnStatus = {
    id: "other-turn-status",
    sequence: 25,
    kind: "status",
    mode: "full",
    turn_id: "other-turn",
    content: "后一轮状态",
  };
  const allEvents = [
    ...[
      userEvent,
      ...events,
      ...toolEvents,
      ...layoutEvents,
      {
        id: "working",
        sequence: 4,
        kind: "status",
        mode: "full",
        turn_id: "turn",
        content: "running",
      },
      otherTurnStatus,
    ].map((event) => ({ ...event, sequence: event.sequence * 2 })),
    {
      id: "tool-only-assistant",
      sequence: 3,
      kind: "assistant",
      mode: "full",
      turn_id: "turn",
      content: "",
    },
    {
      id: "whitespace-assistant",
      sequence: 9,
      kind: "assistant",
      mode: "full",
      turn_id: "turn",
      content: " \n ",
    },
  ];
  const recordedEvent = (id: string) =>
    allEvents.find((event) => event.id === id);
  let questionAnswer: any;
  await context.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result;
    if (call.method === "session.open") result = { id: session.id };
    else if (call.method === "query.sessions")
      result = { sessions: [session], total: 1 };
    else if (call.method === "query.session")
      result = call.params.event_id
        ? {
            event: recordedEvent(call.params.event_id),
          }
        : call.params.diagnostic_turn_id
          ? {
              turn: { id: "turn", status: "completed" },
              stop_receipts: [JSON.parse(events[3].content)],
              records: [events[2], events[3], events[4]],
            }
          : {
              session,
              agent_name: "需求分析 Agent",
              current_runtime_binding: session.runtime_binding,
              events: call.params.cursor ? [] : allEvents,
              next_cursor: allEvents.length,
              turns: [
                { id: "turn", status: "completed", revision: 1 },
                { id: "other-turn", status: "completed", revision: 1 },
              ],
              executions: [],
              interactions: questionAnswer
                ? []
                : [
                    {
                      id: "agent-question",
                      revision: 5,
                      turn_id: "turn",
                      kind: "agent_question",
                      status: "pending",
                      questions: [
                        {
                          id: "output-format",
                          question: "使用哪种输出格式？",
                          options: ["摘要", "完整内容"],
                        },
                      ],
                    },
                  ],
              proposals: [],
            };
    else if (call.method === "interaction.answer") {
      questionAnswer = call.params;
      result = { answered: true };
    } else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await openPackageDiscussion(page, "SD · 不指定项目");
  await page
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-analyst");
  await page.getByLabel("Agent", { exact: true }).selectOption(agent);
  await page
    .getByRole("button", { name: "开始 / 续用讨论", exact: true })
    .click();
  await expect(page.getByText("最终完整回答", { exact: true })).toHaveCount(1);
  const question = page.getByRole("group", { name: "使用哪种输出格式？" });
  await question.getByRole("radio", { name: "摘要" }).check();
  await question
    .getByRole("textbox", { name: "补充说明（可选）" })
    .fill("只列关键点");
  await page.getByRole("button", { name: "提交回答", exact: true }).click();
  await expect
    .poll(() => questionAnswer)
    .toMatchObject({
      target: "agent-question",
      expected_revision: 5,
      payload: {
        session_id: session.id,
        turn_id: "turn",
        answer: {
          kind: "user_questions",
          cancelled: false,
          answers: [
            { id: "output-format", selected: ["摘要"], custom: "只列关键点" },
          ],
        },
      },
    });
  await expect(page.getByText(/合并展示|writer_revoked|运行状态/)).toHaveCount(
    0,
  );
  const log = page.getByRole("log", { name: "讨论记录", exact: true });
  await expect(log.getByText("已整理", { exact: true })).toHaveJSProperty(
    "tagName",
    "STRONG",
  );
  await expect(log).toContainText('通过 "示例引号" 看清结论。');
  const fenced = log
    .getByRole("article", { name: "需求分析 Agent → 用户", exact: true })
    .filter({ has: page.getByText("结论", { exact: true }) });
  await expect(fenced).toContainText("先核对记录。");
  await expect(fenced).toContainText("以上是本轮结果。");
  await expect(log).not.toContainText(/"status":|不应直接展开的交付内容/);
  await expect(
    log.locator(
      ":scope > details > summary, :scope > article > .conversation-message-heading > strong",
    ),
  ).toHaveText([
    "用户 → 需求分析 Agent",
    "搜索网页",
    "状态提示 · 1 条",
    "运行命令",
    "需求分析 Agent → 用户",
    "读取文件",
    "工具活动、搜索网页、运行命令等",
    "需求分析 Agent → 用户",
    "需求分析 Agent → 用户",
    "需求分析 Agent → 用户",
    "需求分析 Agent → 用户",
    "需求分析 Agent → 用户",
    "需求分析 Agent → 用户",
    "需求分析 Agent → 用户",
    "状态提示 · 2 条",
    "状态提示 · 1 条",
  ]);
  const activity = log.locator(":scope > .conversation-turn-activity");
  const userMessage = log.getByRole("article", {
    name: "用户 → 需求分析 Agent",
    exact: true,
  });
  const agentMessages = log.locator(":scope > article.assistant");
  const userBounds = (await userMessage.boundingBox())!;
  const agentBounds = (await agentMessages.first().boundingBox())!;
  for (const item of await activity.or(agentMessages).all()) {
    const bounds = (await item.boundingBox())!;
    expect(bounds.x).toBeGreaterThan(userBounds.x);
    expect(
      Math.abs(bounds.x + bounds.width - agentBounds.x - agentBounds.width),
    ).toBeLessThan(1);
  }
  const tools = log.locator(".conversation-message.tool");
  const statuses = log.locator(".conversation-message.status");
  await expect(tools).toHaveCount(0);
  await expect(statuses).toHaveCount(0);
  for (const group of (await activity.all()).slice(0, -1)) {
    await group.locator("summary").click();
  }
  await expect(tools).toHaveCount(8);
  await expect(statuses).toHaveCount(3);
  const stopGroup = activity.filter({ hasText: "状态提示 · 2 条" });
  await expect(stopGroup.locator(".status").first()).toContainText(
    "执行环境已停止写入",
  );
  await expect(
    stopGroup.getByRole("link", { name: "查看本轮原始记录 ↗", exact: true }),
  ).toHaveAttribute("href", /diagnostic_turn_id=turn$/);
  await expect(log.getByText("后一轮状态", { exact: true })).toHaveCount(0);
  await expect(
    tools.first().getByRole("link", { name: "前序记录 1 ↗", exact: true }),
  ).toHaveAttribute("href", /event_id=search-start/);
  await expect(tools.getByLabel("工具名称", { exact: true })).toHaveText([
    "webSearch",
    "commandExecution",
    "readFile",
    "readFile",
    "工具事件",
    "webSearch",
    "Bash",
    "Read",
  ]);
  await expect(tools.nth(0)).toContainText("search-request-body");
  await expect(tools.nth(0)).toContainText("search-response-body");
  await expect(tools.nth(1)).toContainText("command-request-body");
  await expect(tools.nth(1)).toContainText("command-response-body");
  await expect(tools.nth(1)).toContainText("command-error-body");
  await expect(tools.nth(1)).toContainText("退出码1");
  await expect(tools.nth(3)).toContainText("read-request-body");
  await expect(tools.nth(3)).toContainText("read-response-body");
  await expect(tools.nth(4)).toContainText("plain-tool-body");
  await expect(tools.nth(5)).toContainText("search-request-body");
  await expect(tools.nth(6)).toContainText("node --test test/example.test.cjs");
  await expect(tools.nth(6)).toContainText("/work");
  await expect(tools.nth(6)).toContainText("退出码0");
  await expect(tools.nth(6)).toContainText("测试完成");
  await expect(tools.nth(6)).not.toContainText("未展开的长日志末尾");
  await expect(tools.nth(7)).toContainText("未记录调用参数或响应内容");
  await expect(tools.locator("details, pre")).toHaveCount(0);
  async function checkMessageRows() {
    for (const message of await log.locator("article").all()) {
      const body = message
        .getByLabel("内容预览", { exact: true })
        .or(message.getByLabel("工具类型", { exact: true }));
      const frame = message.getByRole("group", {
        name: "消息内容",
        exact: true,
      });
      const link = frame.getByRole("link", {
        name: "原始事件 ↗",
        exact: true,
      });
      await body.scrollIntoViewIfNeeded();
      const content = (await body.boundingBox())!;
      const bounds = (await frame.boundingBox())!;
      const eventLink = await link.boundingBox();
      expect(
        Math.abs(content.x + content.width - bounds.x - bounds.width + 15),
      ).toBeLessThan(2);
      expect(eventLink!.y).toBeGreaterThan(bounds.y);
      expect(eventLink!.y + eventLink!.height).toBeLessThanOrEqual(
        bounds.y + bounds.height,
      );
      const rightInset =
        bounds.x + bounds.width - eventLink!.x - eventLink!.width;
      expect(rightInset).toBeGreaterThanOrEqual(14);
      expect(rightInset).toBeLessThanOrEqual(16);
      const ending = await body.evaluate((node) => {
        const anchor =
          node.getAttribute("aria-label") === "工具类型"
            ? node.querySelector("h4")!
            : node;
        const texts = document.createTreeWalker(anchor, NodeFilter.SHOW_TEXT);
        let last: Node | undefined;
        while (texts.nextNode()) {
          const current = texts.currentNode;
          if (
            current.textContent?.trim() &&
            !current.parentElement?.closest(".markdown-trailing")
          )
            last = current;
        }
        if (!last) throw new Error("正文缺少可读取的文本");
        const start = last.textContent!.search(/\S\s*$/);
        const range = document.createRange();
        range.setStart(last, start);
        range.setEnd(last, start + 1);
        const rect = range.getBoundingClientRect();
        return {
          y: rect.y,
          bottom: rect.bottom,
          x: rect.x,
          right: rect.right,
          separate: Boolean(last.parentElement?.closest("pre, table")),
        };
      });
      expect(eventLink!.y).toBeGreaterThanOrEqual(ending.y - 4);
      if (ending.separate) {
        expect(eventLink!.y).toBeGreaterThanOrEqual(ending.bottom);
      } else {
        const wraps = await body
          .textContent()
          .then((text) => text?.startsWith("自然换行验证："));
        if (!wraps) {
          expect(
            Math.abs(
              eventLink!.y +
                eventLink!.height / 2 -
                (ending.y + ending.bottom) / 2,
            ),
          ).toBeLessThan(4);
        } else if (eventLink!.y < ending.bottom) {
          expect(eventLink!.x).toBeGreaterThan(ending.right);
        }
      }
      await expect(frame).toHaveCSS("border-top-style", "solid");
      await expect(frame).toHaveCSS("border-top-width", "1px");
    }
    expect(
      await log.evaluate((node) => node.scrollWidth <= node.clientWidth),
    ).toBe(true);
  }
  await checkMessageRows();
  await log.evaluate((node) => node.scrollIntoView({ block: "center" }));
  const beforeResize = (await log.boundingBox())!;
  await page.mouse.move(
    beforeResize.x + beforeResize.width - 3,
    beforeResize.y + beforeResize.height - 3,
  );
  await page.mouse.down();
  await page.mouse.move(
    beforeResize.x + beforeResize.width + 40,
    beforeResize.y + beforeResize.height + 120,
    { steps: 8 },
  );
  await page.mouse.up();
  await expect
    .poll(async () => (await log.boundingBox())!.height)
    .toBeGreaterThan(beforeResize.height + 80);
  const expanded = (await log.boundingBox())!;
  expect(Math.abs(expanded.width - beforeResize.width)).toBeLessThan(2);
  await page.mouse.move(
    expanded.x + expanded.width - 3,
    expanded.y + expanded.height - 3,
  );
  await page.mouse.down();
  await page.mouse.move(
    expanded.x + expanded.width - 3,
    expanded.y + expanded.height - 83,
    { steps: 8 },
  );
  await page.mouse.up();
  await expect
    .poll(async () => (await log.boundingBox())!.height)
    .toBeLessThan(expanded.height - 50);
  await page.setViewportSize({ width: 720, height: 1000 });
  await checkMessageRows();
  await page.setViewportSize({ width: 1440, height: 1000 });
  const userRawLink = userMessage.getByRole("link", {
    name: "原始事件 ↗",
    exact: true,
  });
  await expect(userRawLink).toHaveAttribute("href", /event_id=user-input/);
  const userOpened = page.waitForEvent("popup");
  await userRawLink.click();
  const rawUser = await userOpened;
  await expect(rawUser.getByLabel("完整原始 JSON")).toHaveText(
    JSON.stringify({ event: recordedEvent(userEvent.id) }, null, 2),
  );
  await rawUser.close();
  const statusOpened = page.waitForEvent("popup");
  await stopGroup
    .locator(".status")
    .first()
    .getByRole("link", { name: "原始事件 ↗", exact: true })
    .click();
  const rawStatus = await statusOpened;
  await expect(rawStatus.getByLabel("完整原始 JSON")).toHaveText(
    JSON.stringify({ event: recordedEvent(events[3].id) }, null, 2),
  );
  await rawStatus.close();
  const displayedTools = toolEvents.filter(
    (event) => !["search-start", "bash-start"].includes(event.id),
  );
  for (const [index, event] of displayedTools.entries()) {
    const link = tools
      .nth(index)
      .getByRole("link", { name: "原始事件 ↗", exact: true });
    await expect(link).toHaveAttribute("target", "_blank");
    await expect(link).toHaveAttribute(
      "href",
      new RegExp(`event_id=${event.id}`),
    );
    const opened = page.waitForEvent("popup");
    await link.click();
    const raw = await opened;
    await expect(
      raw.getByRole("heading", { name: "原始事件", exact: true }),
    ).toBeVisible();
    const expected = JSON.stringify(
      { event: recordedEvent(event.id) },
      null,
      2,
    );
    await expect(raw.getByLabel("完整原始 JSON")).toHaveText(expected);
    await raw.reload();
    await expect(raw.getByLabel("完整原始 JSON")).toHaveText(expected);
    await raw.close();
  }
  const link = log
    .locator(".conversation-message.assistant")
    .first()
    .getByRole("link", { name: "原始事件 ↗", exact: true });
  await expect(link).toHaveAttribute("target", "_blank");
  await link.focus();
  await page.waitForResponse((response) => {
    if (!response.url().endsWith("/rpc")) return false;
    const call = operationCall(response.request());
    return call?.method === "query.session" && call.params.cursor > 0;
  });
  await page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );
  await expect(link).toBeFocused();
  const opened = page.waitForEvent("popup");
  await link.click();
  const raw = await opened;
  await expect(
    raw.getByRole("heading", { name: "原始事件", exact: true }),
  ).toBeVisible();
  await expect(raw).toHaveURL(/event_id=full$/);
  await expect(raw.locator("pre")).toContainText("最终完整回答");
  await expect(raw.locator("pre")).not.toContainText("writer_revoked");
  await expect(raw.locator("pre")).not.toContainText("delta-1");
  await raw.reload();
  await expect(raw.locator("pre")).toContainText("最终完整回答");
  await page.screenshot({
    path: info.outputPath("discussion-message.png"),
    fullPage: true,
  });
  await raw.close();
  await page.getByLabel("讨论轮次", { exact: true }).selectOption("other-turn");
  await expect(activity).toHaveCount(1);
  await activity.locator("summary").click();
  await expect(statuses).toContainText("后一轮状态");
  await expect(tools).toHaveCount(0);
});

test("刷新设置恢复同一待授权请求，取消仍指向原登录", async ({ page }) => {
  let cancelled = "";
  let starts = 0;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "codex.auth.start") starts += 1;
    if (call.method === "codex.auth.status") {
      await route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            authenticated: false,
            pending: true,
            pending_login: {
              loginId: "pending-original",
              authUrl:
                "https://auth.openai.com/authorize?state=fixture-recovery",
            },
          },
        },
      });
      return;
    }
    if (call.method === "codex.auth.cancel") {
      cancelled = call.params.login_id;
      await route.fulfill({
        json: { jsonrpc: "2.0", id: call.id, result: {} },
      });
      return;
    }
    await route.fallback();
  });
  await page.goto("/?tab=settings");
  const link = page.getByRole("link", { name: "打开官方授权网页" });
  await expect(link).toHaveAttribute("href", /fixture-recovery/);
  await page.reload();
  await expect(link).toHaveAttribute("href", /fixture-recovery/);
  await page.getByRole("button", { name: "取消登录", exact: true }).click();
  await expect.poll(() => cancelled).toBe("pending-original");
  expect(starts).toBe(0);
});

test("顶部授权等待提示在登录结束或取消后消失，刷新不恢复旧请求", async ({
  page,
}, info) => {
  let pending = true;
  let authenticated = false;
  let busy = false;
  const login = {
    loginId: "fixture-banner-login",
    authUrl: "https://auth.openai.com/authorize?fixture=banner",
  };
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result;
    if (call.method === "runtime.preparation_status") {
      result = {
        preparations: [
          {
            provider: "codex-auth",
            status: pending ? "waiting" : "ready",
            message: pending
              ? "等待用户完成官方网页授权"
              : "官方网页授权流程已结束",
          },
        ],
      };
    } else if (call.method === "codex.auth.status") {
      result = {
        authenticated,
        pending: busy ? null : pending,
        pending_login: pending && !busy ? login : null,
      };
    } else if (call.method === "codex.auth.start") {
      pending = true;
      result = login;
    } else if (call.method === "codex.auth.cancel") {
      expect(call.params.login_id).toBe(login.loginId);
      pending = false;
      result = {};
    } else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto("/?tab=settings");
  const banner = page.getByRole("status").filter({
    hasText: "等待用户完成官方网页授权",
  });
  const link = page.getByRole("link", { name: "打开官方授权网页" });
  await expect(banner).toBeVisible();
  await expect(link).toBeVisible();

  authenticated = true;
  busy = true;
  await page.getByRole("button", { name: "检查登录状态", exact: true }).click();
  await expect(link).toBeVisible();
  await expect(banner).toBeVisible();

  busy = false;
  pending = false;
  await expect(banner).toHaveCount(0);
  await page.getByRole("button", { name: "检查登录状态", exact: true }).click();
  await expect(link).toHaveCount(0);
  await page.reload();
  await expect(
    page.getByRole("heading", { name: "Codex · ChatGPT OAuth" }),
  ).toBeVisible();
  await expect(banner).toHaveCount(0);
  await expect(link).toHaveCount(0);

  await page.evaluate(() => {
    window.open = () => null;
  });
  await page.getByRole("button", { name: "网页登录", exact: true }).click();
  await expect(banner).toBeVisible();
  await page.getByRole("button", { name: "取消登录", exact: true }).click();
  await expect(banner).toHaveCount(0);
  await expect(link).toHaveCount(0);
  await page.reload();
  await expect(
    page.getByRole("heading", { name: "Codex · ChatGPT OAuth" }),
  ).toBeVisible();
  await expect(banner).toHaveCount(0);
  await expect(link).toHaveCount(0);
  await page.screenshot({
    path: info.outputPath("oauth-completed-no-waiting-banner.png"),
    fullPage: true,
  });
});

test("项目默认调度与 Profile 保存恢复，已配置项目不提示默认配置", async ({
  page,
}) => {
  await page.goto("/?domain=software-development");
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "工具接入说明", repository: "fixture/tool-bindings" },
  });
  await page.goto(
    `/?tab=projects&project_id=${encodeURIComponent(project.id)}`,
  );
  const panel = page.getByRole("region", { name: "项目配置", exact: true });
  const mode = panel.getByLabel("默认调度模式", { exact: true });
  const profile = panel.getByLabel("Harness Profile", { exact: true });
  const workspaceAccess = "builtin-permission-harness-full-access:2";
  const defaultNotice = page.locator(".notice").filter({
    hasText: "默认配置已准备好",
  });
  const adoptDefaults = page.getByRole("button", {
    name: "采用默认配置",
    exact: true,
  });
  await expect(defaultNotice).toBeVisible();
  const standard = panel.getByLabel("基础 Standard", { exact: true });
  const defaults = await rpc(page, "query.configuration_defaults", {
    project_id: project.id,
    view: "selection",
  });
  await expect(standard).toHaveValue(defaults.standard_ref);
  const standardHistory = await rpc(page, "query.configuration_index", {
    project_id: project.id,
    kind: "standard",
    include_archived: true,
    include_history: true,
  });
  const history = standardHistory.records
    .map((row: any) => row.id)
    .sort((a: string, b: string) => revisionOf(a) - revisionOf(b));
  // Every revision the package still ships stays readable, and nothing else.
  const shipped = JSON.parse(
    readFileSync(
      new URL(
        "../../../plugins/software-development/catalog/manifest.json",
        import.meta.url,
      ),
      "utf8",
    ),
  ).types.standard.map((path: string) =>
    Number(path.match(/-v(\d+)\.json$/)![1]),
  );
  expect(shipped.length).toBeGreaterThan(0);
  expect(history).toEqual(
    shipped
      .sort((a: number, b: number) => a - b)
      .map(
        (revision: number) =>
          "software-development.standard-engineering-delivery:" + revision,
      ),
  );
  expect(history.at(-1)).toBe(defaults.standard_ref);
  await standard.focus();
  await expect(
    standard.locator("option").filter({ hasText: "Core Maintenance Standard" }),
  ).toHaveCount(0);
  expect(
    defaults.role_agent_bindings[
      "software-development.role-product-project-manager:1"
    ],
  ).toMatch(
    /^software-development\.agent-product-project-manager-zcode-glm-5-3-flash:\d+$/,
  );
  const { ["builtin-devdesk-role-administrator:2"]: administrator, ...roles } =
    defaults.role_agent_bindings;
  expect(administrator).toBe(
    newest("builtin-devdesk-agent-administrator-pi-glm-5-3-flash"),
  );
  const bindings = Object.entries(roles);
  expect(bindings).toHaveLength(7);
  const { records } = await rpc(page, "query.configuration_records", {
    project_id: project.id,
    refs: bindings.flat(),
  });
  for (const [roleId, agentId] of bindings) {
    const role = records.find((row: { id: string }) => row.id === roleId);
    const agent = records.find((row: { id: string }) => row.id === agentId);
    const select = panel.getByLabel(
      roleId === defaults.orchestrator_role_ref
        ? "编排 Agent"
        : `${role.name} 的 Agent`,
      { exact: true },
    );
    await expect(select).toHaveValue(agent.id);
    await expect(select.locator("option:checked")).toContainText(agent.name);
  }
  await expect(mode).toHaveValue("agent_auto");
  await expect(profile).toHaveValue(workspaceAccess);
  await expect(profile.locator("option:checked")).toContainText(
    "Harness Full Access",
  );
  await expect(
    panel.getByLabel("Harness Profile（留空采用默认）", { exact: true }),
  ).toHaveCount(0);
  await mode.selectOption("manual");
  await profile.selectOption("builtin-permission-harness-read-only:2");
  await adoptDefaults.click();
  await expect(mode).toHaveValue("agent_auto");
  await expect(profile).toHaveValue(workspaceAccess);
  await expect(defaultNotice).toBeVisible();
  async function submitProject() {
    const response = page.waitForResponse(
      (r) =>
        r.url().endsWith("/rpc") &&
        operationCall(r.request())?.method === "project.configuration.update",
    );
    await panel
      .getByRole("button", { name: "保存项目配置", exact: true })
      .click();
    return (await response).json();
  }
  async function saveProject(expectedMode: string, expectedProfile: string) {
    expect((await submitProject()).error).toBeUndefined();
    const saved = await rpc(page, "query.project_configuration", {
      project_id: project.id,
    });
    expect(saved.configuration.data.orchestration.mode).toBe(expectedMode);
    expect(saved.configuration.data.harness_permission_ref).toBe(
      expectedProfile,
    );
    expect(saved.configuration.data.role_agent_bindings).toEqual(
      defaults.role_agent_bindings,
    );
    await expect(defaultNotice).toHaveCount(0);
    await expect(adoptDefaults).toHaveCount(0);
  }
  await saveProject("agent_auto", workspaceAccess);
  await page.reload();
  await expect(mode).toHaveValue("agent_auto");
  await expect(profile).toHaveValue(workspaceAccess);
  await expect(defaultNotice).toHaveCount(0);
  await mode.selectOption("manual");
  await profile.selectOption("builtin-permission-harness-read-only:2");
  const denied = (await submitProject()).error;
  // Either policy validation or permission composition can refuse this profile.
  expect(["permission_denied", "blocked"], JSON.stringify(denied)).toContain(
    denied.data.code,
  );
  const {
    records: [source],
  } = await rpc(page, "query.configuration_records", {
    project_id: project.id,
    refs: [workspaceAccess],
  });
  const custom = await rpc(page, "permission.profile.create", {
    command_id: crypto.randomUUID(),
    payload: {
      name: "项目专用工作区",
      identity: "project-test-workspace",
      target_kind: "harness",
      policy: source.data.policy,
    },
  });
  const customRef = `${custom.identity}:${custom.revision}`;
  await page.reload();
  await expect(mode).toHaveValue("agent_auto");
  // The rejected draft survives locally. The saved project must keep its authority.
  await expect(profile).toHaveValue("builtin-permission-harness-read-only:2");
  const unchanged = await rpc(page, "query.project_configuration", {
    project_id: project.id,
  });
  expect(unchanged.configuration.data.harness_permission_ref).toBe(
    workspaceAccess,
  );
  await mode.selectOption("manual");
  await profile.selectOption(customRef);
  await saveProject("manual", customRef);
  await page.reload();
  await expect(mode).toHaveValue("manual");
  await expect(profile).toHaveValue(customRef);
  await expect(defaultNotice).toHaveCount(0);
  await expect(adoptDefaults).toHaveCount(0);
  await expect(
    page.getByRole("heading", { name: "项目工具接入绑定", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByText("当前所选 Agent 的工具无需配置项目级外部接入绑定。", {
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "保存项目接入绑定", exact: true }),
  ).toHaveCount(0);
  await expect(page.getByText(/模型服务商登录/)).toBeVisible();
});
