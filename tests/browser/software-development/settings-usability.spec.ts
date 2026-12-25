import { operationCall } from "../support/service-operation";
import { expect, type Page, type Locator } from "@playwright/test";
import { test } from "./fixtures";
import { workbenchCall, domainDefaults } from "../support/domain";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { useMockCodexCatalog } from "../support/model-catalog";
import { openPackageDiscussion } from "../support/workbench-nav";
useMockCodexCatalog();
async function setup(page: Page) {
  await page.goto("/?domain=software-development");
  if (
    (await page.request.get("/capabilities").then((r) => r.json()))
      .setup_required
  ) {
    await page
      .getByLabel("数据目录")
      .fill(mkdtempSync(join(tmpdir(), "devdesk-usability-")));
    await page.getByRole("button", { name: "初始化 / 打开数据集" }).click();
    await expect(page.getByLabel("数据目录")).toHaveCount(0);
  }
}
async function rpc(page: Page, method: string, params = {}) {
  const value = await page.request
    .post("/rpc", { data: await workbenchCall(page, method, params) })
    .then((r) => r.json());
  expect(value.error, JSON.stringify(value)).toBeUndefined();
  return value.result;
}
async function createGlobalAgent(page: Page, name: string) {
  const defaults = await domainDefaults(page);
  const definition = defaults.records.find(
    (r: any) =>
      r.id ===
      defaults.role_agent_bindings["software-development.role-analyst:2"],
  );
  return rpc(page, "agent.create", {
    command_id: crypto.randomUUID(),
    payload: {
      name,
      scope: "global",
      role_ref: definition.role_ref,
      capability_ref: definition.capability_ref,
      data: {},
    },
  });
}
async function rowFeedback(button: Locator, text: string) {
  const box = button.locator("..");
  const feedback = box.locator(".action-feedback");
  await expect(feedback).toContainText(text);
  const { verticalGap, leftOffset } = await button.evaluate((element) => {
    const note = element.parentElement!.querySelector(".action-feedback")!;
    const noteRect = note.getBoundingClientRect();
    let row = element.parentElement!;
    while (getComputedStyle(row).display === "contents")
      row = row.parentElement!;
    return {
      verticalGap: noteRect.top - element.getBoundingClientRect().bottom,
      leftOffset:
        noteRect.left -
        row.getBoundingClientRect().left -
        parseFloat(getComputedStyle(row).paddingLeft),
    };
  });
  expect(verticalGap).toBeGreaterThanOrEqual(0);
  expect(verticalGap).toBeLessThan(20);
  expect(Math.abs(leftOffset)).toBeLessThan(1);
  const style = await feedback.evaluate((element) => ({
    background: getComputedStyle(element).backgroundColor,
    border: getComputedStyle(element).borderTopWidth,
    padding: getComputedStyle(element).paddingLeft,
  }));
  expect(style).toEqual({
    background: "rgba(0, 0, 0, 0)",
    border: "0px",
    padding: "0px",
  });
}
test("反馈位于当前行左侧且无背景框，新建入口位于左侧顶部", async ({
  page,
}, info) => {
  await setup(page);
  await page.route("**/rpc", async (route) => {
    const c = operationCall(route.request());
    if (c.method === "codex.auth.status")
      return route.fulfill({
        json: { jsonrpc: "2.0", id: c.id, result: { authenticated: true } },
      });
    return route.fallback();
  });
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  const login = page.getByRole("button", { name: "检查登录状态", exact: true });
  await login.click();
  await rowFeedback(login, "Codex OAuth 已登录");
  await page.screenshot({
    path: info.outputPath("login-feedback.png"),
    fullPage: true,
  });
  for (const [nav, tabs] of [
    ["基础组件", ["Model", "Harness"]],
    ["流程与规范", ["Spec", "Standard"]],
    ["角色与代理", ["Role", "Capability", "Agent"]],
  ] as const) {
    await page.getByRole("button", { name: nav, exact: true }).click();
    for (const tab of tabs) {
      await page.getByRole("tab", { name: tab, exact: true }).click();
      if (tab === "Standard") {
        await expect(
          page.getByText("替换配置并生成新版本", { exact: true }),
        ).toBeVisible();
        await expect(
          page.getByRole("button", { name: "添加覆盖规则" }),
        ).toHaveCount(0);
        continue;
      }
      await expect(
        page.locator(".configuration-list").getByRole("button").first(),
      ).toHaveText(`新建 ${tab}`);
      if (tab === "Harness") {
        const version = page.getByRole("textbox", {
          name: "Harness 发行版本",
          exact: true,
        });
        await expect(version).toBeVisible();
        await page
          .locator(".configuration-list")
          .getByRole("button", { name: /Codex/ })
          .click();
        await expect(version).toHaveValue("0.167.0");
        await page
          .locator(".configuration-list")
          .getByRole("button", { name: /DeepSeek Harness/ })
          .click();
        await expect(
          page.getByLabel("运行时后端", { exact: true }),
        ).toHaveValue("dsh");
        await expect(version).toHaveValue("0.2.2-rc.1");
      }
    }
  }
  await page.getByRole("button", { name: "基础组件", exact: true }).click();
  await page.getByRole("tab", { name: "Harness Tools", exact: true }).click();
  await page
    .getByRole("region", { name: "原生工具目录", exact: true })
    .locator(".configuration-list")
    .getByRole("button", { name: /DSH Native Tools/ })
    .click();
  await expect(
    page.getByRole("heading", { name: "DSH Native Tools", exact: true }),
  ).toBeVisible();
});
test("角色经验在同一角色切换 Agent 时保持展开，连续输入合并查询", async ({
  page,
}) => {
  await setup(page);
  const template = await domainDefaults(page);
  const first =
    template.role_agent_bindings["software-development.role-analyst:2"];
  const second = await createGlobalAgent(page, "同角色的另一个 Agent");
  const queries: any[] = [];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method !== "query.role_experience") return route.fallback();
    queries.push(call.params);
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: { records: [], total: 0, unavailable: [] },
      },
    });
  });
  await openPackageDiscussion(page, "SD · 不指定项目");
  await expect(page.getByLabel("讨论范围", { exact: true })).toHaveValue(
    "global",
  );
  await page
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-analyst");
  const agent = page.getByLabel("Agent", { exact: true });
  await agent.selectOption(first);
  await page.getByText("角色经验", { exact: true }).click();
  await expect(page.getByText("0 条经验", { exact: true })).toBeVisible();
  await agent.selectOption(second.id);
  await expect(page.getByText("0 条经验", { exact: true })).toBeVisible();
  expect(queries).toHaveLength(1);
  expect(queries[0]).toMatchObject({
    scope: "global",
    role_id: "software-development.role-analyst",
  });
  expect(queries[0].agent_instance_id).toBeUndefined();

  await page.clock.install();
  await page.clock.pauseAt(new Date(Date.now() + 1_000));
  const project = page.getByRole("textbox", { name: "项目名称", exact: true });
  const feature = page.getByRole("textbox", {
    name: "Feature 名称",
    exact: true,
  });
  await project.pressSequentially("demo");
  await feature.pressSequentially("筛选");
  expect(queries).toHaveLength(1);
  await page.clock.runFor(150);
  await expect.poll(() => queries.length).toBe(2);
  expect(queries[1]).toMatchObject({
    project_name: "demo",
    feature_name: "筛选",
    offset: 0,
  });

  await project.clear();
  await feature.clear();
  await page.clock.runFor(150);
  await expect.poll(() => queries.length).toBe(3);
  expect(queries[2]).toMatchObject({ project_name: "", feature_name: "" });

  await feature.dispatchEvent("compositionstart");
  await feature.fill("moxing");
  await page.clock.runFor(150);
  expect(queries).toHaveLength(3);
  await feature.fill("模型");
  await feature.dispatchEvent("compositionend", { data: "模型" });
  await page.clock.runFor(30);
  await expect.poll(() => queries.length).toBe(4);
  expect(queries[3]).toMatchObject({
    feature_name: "模型",
    summary_only: true,
    offset: 0,
  });
});
test("创建 Feature 提供全部同项目的前序选项，并说明关联语义", async ({
  page,
}) => {
  await setup(page);
  const { id: pid } = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "Fixture Project" },
  });
  const base = await rpc(page, "query.workspace");
  const features = Array.from({ length: 125 }, (_, i) => ({
    id: crypto.randomUUID(),
    title: `同项目 Feature ${i + 1}`,
    status: "planning",
    project_id: pid,
    revision: 1,
  }));
  await page.route("**/capabilities", (route) =>
    route.fulfill({
      json: {
        setup_required: false,
        active_project_id: pid,
        protocol_version: 1,
      },
    }),
  );
  await page.route("**/rpc", async (route) => {
    const c = operationCall(route.request());
    if (c.method === "query.domain.entities") {
      const { after, limit } = c.params;
      const start = after
        ? features.findIndex((feature) => feature.id === after) + 1
        : 0;
      const rows = features.slice(start, start + limit);
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: c.id,
          result: {
            records: rows.map((feature) => ({
              ...feature,
              type_ref: "software-development.feature:1",
              data: { title: feature.title },
            })),
            next_after:
              start + limit < features.length ? rows.at(-1)?.id : null,
          },
        },
      });
    }
    if (c.method !== "query.workspace") return route.fallback();
    const p = {
      id: pid,
      title: "Fixture Project",
      execution_mode: "live",
      revision: 1,
      workspace_definition: { repository: "fixture/repo", mainline: "main" },
    };
    const offset = c.params.offset || 0,
      limit = c.params.limit || 50;
    return route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: c.id,
        result: {
          ...base,
          active_project: p,
          active_project_id: pid,
          projects: [p],
          features: features.slice(offset, offset + limit),
          total_features: features.length,
          repository_ready: true,
          configuration_ready: true,
          configurations: [
            {
              type: "project_configuration",
              id: "fixture-config",
              version: 1,
              data: {},
            },
          ],
        },
      },
    });
  });
  await page.goto("/?tab=overview");
  await page.getByRole("button", { name: "新 Feature", exact: true }).click();
  const select = page
    .getByRole("dialog")
    .getByRole("combobox", { name: "关联前序 Feature（可选）", exact: true });
  await expect(select.locator("option")).toHaveCount(126);
  await select.selectOption(features[124].id);
  await expect(
    page.getByText(
      "用于记录同项目 Feature 的前后关联；新 Feature 的代码基线仍为项目主干。",
      { exact: true },
    ),
  ).toBeVisible();
});

test("切换 Agent 定义时隔离迟到的会话查询", async ({ page }) => {
  await setup(page);
  const firstCreated = await createGlobalAgent(
    page,
    "First agent " + crypto.randomUUID(),
  );
  const secondCreated = await createGlobalAgent(
    page,
    "Second agent " + crypto.randomUUID(),
  );
  await openPackageDiscussion(page, "SD · 不指定项目");
  await expect(page.getByLabel("讨论范围", { exact: true })).toHaveValue(
    "global",
  );
  await page
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-analyst");
  const identity = page.getByLabel("Agent", { exact: true });
  await identity.selectOption(firstCreated.id);
  const first = firstCreated.id;
  const requests: any[] = [];
  const sessions: any[] = [];
  let holdSecondList = true;
  let releaseSecondList!: () => void;
  const secondListReady = new Promise<void>((resolve) => {
    releaseSecondList = resolve;
  });
  await page.route("**/rpc", async (route) => {
    const c = operationCall(route.request());
    let result: any;
    if (c.method === "session.open") {
      requests.push(c);
      let session =
        !c.params.payload.force_new &&
        sessions.findLast((s) => s.agent === c.params.payload.agent);
      if (!session) {
        session = {
          id: crypto.randomUUID(),
          owner_id: "global",
          scope: "global",
          agent: c.params.payload.agent,
          revision: 1,
          lifecycle: "idle",
          runtime_binding: {
            installation: { key: { provider: "codex" } },
            agent_configuration: {
              agent_instance_id: c.params.payload.agent + "-runtime",
            },
            work_type: "discussion",
          },
        };
        sessions.push(session);
      }
      result = { id: session.id };
    } else if (c.method === "query.sessions" && c.params.scope === "global") {
      requests.push(c);
      if (holdSecondList && c.params.agent === secondCreated.id)
        await secondListReady;
      const selected = sessions.filter(
        (s) => !c.params.agent || s.agent === c.params.agent,
      );
      result = { sessions: selected.toReversed(), total: selected.length };
    } else if (c.method === "query.session" && c.params.scope === "global") {
      const session = sessions.find((s) => s.id === c.params.id);
      result = {
        session,
        events: c.params.cursor
          ? []
          : [
              {
                id: "answer",
                kind: "assistant",
                content:
                  session.agent === first
                    ? "第一个身份的已完成工作"
                    : "第二个身份的新会话",
                mode: "full",
              },
            ],
        next_cursor: 1,
        turns: [],
        executions: [],
        interactions: [],
        proposals: [],
      };
    } else return route.fallback();
    return route.fulfill({ json: { jsonrpc: "2.0", id: c.id, result } });
  });
  const open = page.getByRole("button", {
    name: "开始 / 续用讨论",
    exact: true,
  });
  const sessionSelect = page.getByLabel("讨论会话", { exact: true });
  const openBox = (await open.boundingBox())!;
  const sessionBox = (await sessionSelect.boundingBox())!;
  expect(Math.abs(openBox.x - sessionBox.x)).toBeLessThan(1.5);
  await open.click();
  await expect(
    page
      .getByRole("log", { name: "讨论记录" })
      .getByText(/第一个身份的已完成工作/),
  ).toBeVisible();
  const firstSession = sessions.at(-1).id;
  await page.getByRole("button", { name: "新建 Session", exact: true }).click();
  await expect.poll(() => sessions.length).toBe(2);
  const latestSession = sessions.at(-1).id;
  expect(latestSession).not.toBe(firstSession);
  await expect(page.getByLabel("讨论会话", { exact: true })).toHaveValue(
    latestSession,
  );
  await open.click();
  await expect(page.getByLabel("讨论会话", { exact: true })).toHaveValue(
    latestSession,
  );
  expect(sessions).toHaveLength(2);
  await identity.selectOption(secondCreated.id);
  await expect(
    page
      .getByLabel("讨论会话", { exact: true })
      .locator(`option[value="${latestSession}"]`),
  ).toHaveCount(0);
  holdSecondList = false;
  releaseSecondList();
  await expect(identity).not.toHaveValue(first);
  const second = await identity.inputValue();
  await expect(
    page
      .getByRole("log", { name: "讨论记录" })
      .getByText(/第一个身份的已完成工作/),
  ).toHaveCount(0);
  await expect(page.getByLabel("讨论会话", { exact: true })).toHaveValue("");
  await expect
    .poll(() =>
      requests.some(
        (r) => r.method === "query.sessions" && r.params.agent === second,
      ),
    )
    .toBe(true);
  await open.click();
  await expect(
    page.getByRole("log", { name: "讨论记录" }).getByText(/第二个身份的新会话/),
  ).toBeVisible();
  expect(
    requests.filter((r) => r.method === "session.open").at(-1).params.payload
      .agent,
  ).toBe(second);
  await expect(identity).toHaveValue(second);
});

test("配置路由和浏览器前进后退保留未保存的 Role 草稿", async ({ page }) => {
  await setup(page);
  await page.getByRole("button", { name: "角色与代理", exact: true }).click();
  await page.getByRole("tab", { name: "Role", exact: true }).click();
  const list = page.locator(".configuration-list");
  await list.getByRole("button", { name: /^Requirements Analyst\b/ }).click();
  const selected = new URL(page.url()).searchParams.get("config_object");
  expect(selected).toBeTruthy();
  const name = page.getByLabel("Role 名称", { exact: true });
  const draft = `尚未保存 ${crypto.randomUUID()}`;
  await page.getByRole("button", { name: "编辑 Role", exact: true }).click();
  await name.fill(draft);
  await page.getByRole("tab", { name: "Capability", exact: true }).click();
  await expect(
    page.getByRole("tab", { name: "Capability", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await page.goBack();
  await expect(
    page.getByRole("tab", { name: "Role", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(name).toHaveValue(draft);
  expect(new URL(page.url()).searchParams.get("config_object")).toBe(selected);
  await page.goForward();
  await expect(
    page.getByRole("tab", { name: "Capability", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await page.getByRole("tab", { name: "Role", exact: true }).click();
  await expect(name).toHaveValue(draft);
});
