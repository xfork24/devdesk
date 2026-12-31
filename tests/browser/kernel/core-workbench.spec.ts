import { test, expect } from "../support/kernel";
import { shipped } from "../support/shipped";

test("领域管理、工作与待办的同排控件对齐，窄屏可以换行", async ({
  page,
  kernel,
}) => {
  const project = await kernel.rpc("project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "对齐检查" },
  });
  const aligned = async (selector: string) => {
    const elements = page.locator(selector);
    await expect(elements.first()).toBeVisible();
    const centers = await elements.evaluateAll((items) =>
      items.map((item) => {
        const box = item.getBoundingClientRect();
        return box.y + box.height / 2;
      }),
    );
    expect(centers.length).toBeGreaterThan(1);
    expect(Math.max(...centers) - Math.min(...centers)).toBeLessThan(1);
  };
  await page.goto("/?view=packages");
  await aligned(".publisher-fields :is(input, button)");
  await page.setViewportSize({ width: 390, height: 844 });
  const panel = page.locator(".publisher-fields");
  await panel.getByRole("button").scrollIntoViewIfNeeded();
  await expect(panel.getByRole("button")).toBeInViewport();
  expect(await panel.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(
    true,
  );
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.goto(`/?view=operations&project_id=${project.result!.id}`);
  await expect(page.getByLabel("本页筛选")).toBeVisible();
  await expect(page.locator(".work-project > summary")).toHaveText("对齐检查");
  await expect(page.getByLabel("项目范围")).toHaveCount(0);
  await expect(
    page.getByRole("link", { name: "与领域业务分析师讨论" }),
  ).toHaveCount(0);
  await aligned(".operations-board .operations-controls :is(select, button)");
});

test("可在编辑器和列表删除草稿，已发布流程保留精确修订并保护在用引用", async ({
  page,
  kernel,
}) => {
  const command = (method: string, params: object) =>
    kernel.rpc(method, { command_id: crypto.randomUUID(), ...params });
  const create = async (name: string) => {
    const { error, result } = await command("workflow.create", {
      payload: {
        name,
        document: {
          schema_version: 6,
          stages: [{ key: "work", name: "工作" }],
          steps: [
            {
              key: "done",
              name: "检查输入",
              stage: "work",
              executor: { type: "control" },
            },
          ],
        },
      },
    });
    expect(error).toBeUndefined();
    return result!;
  };
  const listDraft = await create("待从列表删除");
  const editorDraft = await create("待从编辑器删除");
  const workflowDraft = await create("待删除的发布流程");
  const { error, result: published } = await command("workflow.publish", {
    target: workflowDraft.id,
    expected_revision: workflowDraft.revision,
    payload: {},
  });
  expect(error).toBeUndefined();
  const used = await create("标准正在使用的流程");
  const released = await command("workflow.publish", {
    target: used.id,
    expected_revision: used.revision,
    payload: {},
  });
  expect(released.error).toBeUndefined();
  const standard = await command("standard.capture", {
    payload: {
      name: "引用流程的测试标准",
      root_workflow_refs: [released.result!.id],
    },
  });
  expect(standard.error).toBeUndefined();
  const fork = await command("workflow.draft.create", {
    target: published!.id,
    payload: { name: "从待删除流程创建的草稿" },
  });
  expect(fork.error).toBeUndefined();

  await page.goto("/?view=core&tab=workflows");
  await page.getByRole("button", { name: /^待从编辑器删除/ }).click();
  const editorDelete = page.getByRole("button", {
    name: "删除草稿",
    exact: true,
  });
  await expect(editorDelete).toBeVisible();
  page.once("dialog", (dialog) => dialog.dismiss());
  await editorDelete.click();
  await expect(editorDelete).toBeVisible();
  page.on("dialog", (dialog) => dialog.accept());
  await editorDelete.click();
  await expect(page.getByText("流程草稿已删除。")).toBeVisible();
  await expect(
    page.getByRole("button", { name: /^待从编辑器删除/ }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "删除草稿：待从列表删除" }).click();
  await expect(page.getByRole("button", { name: /^待从列表删除/ })).toHaveCount(
    0,
  );
  for (const draft of [listDraft, editorDraft]) {
    const updated = await command("workflow.draft.update", {
      target: draft.id,
      expected_revision: Number(draft.revision) + 1,
      payload: { name: "从旧标签页修改" },
    });
    expect(updated.error?.message).toContain("草稿修订冲突");
  }

  await page
    .getByRole("button", { name: "删除流程：标准正在使用的流程" })
    .click();
  await expect(
    page.getByRole("alert").filter({ hasText: "请先替换在用引用" }),
  ).toBeVisible();
  await page
    .getByRole("button", { name: "删除流程：待删除的发布流程" })
    .click();
  await expect(page.getByText("流程已删除。")).toBeVisible();
  await page.reload();
  await expect(
    page.getByRole("button", { name: "删除流程：待删除的发布流程" }),
  ).toHaveCount(0);
  const historical = await kernel.rpc("query.configuration_records", {
    refs: [published!.id],
  });
  expect(historical.result?.records).toMatchObject([
    { id: published!.id, retired: true },
  ]);
  const publishAgain = await command("workflow.publish", {
    target: fork.result!.id,
    expected_revision: fork.result!.revision,
    payload: {},
  });
  expect(publishAgain.error?.message).toContain("原流程已删除");
});

test("空领域提供共享页面，基础测试配置只供历史追溯", async ({
  page,
  kernel,
}) => {
  await page.goto("/");
  const nav = page.getByRole("navigation", { name: "工作台导航" });
  await expect(nav.getByRole("button")).toHaveText([
    "领域服务",
    "角色讨论",
    "流程与规范",
    "角色与代理",
    "基础组件",
    "历史记录",
    "设置",
  ]);
  await nav.getByRole("button", { name: "角色讨论", exact: true }).click();
  await expect(page.getByLabel("Agent", { exact: true })).toHaveValue(
    shipped("builtin-devdesk-agent-administrator-pi-glm-5-3-flash"),
  );
  await expect(page.getByLabel("讨论角色", { exact: true })).toHaveValue(
    "builtin-devdesk-role-administrator",
  );
  await nav.getByRole("button", { name: "角色与代理", exact: true }).click();
  await expect(
    page.getByRole("button", { name: /^DevDesk Manager\b/ }).first(),
  ).toBeVisible();
  await page.getByRole("tab", { name: "Capability", exact: true }).click();
  await expect(
    page.getByRole("button", {
      name: /^DevDesk Manager · Platform Improvement v\d+\b/,
    }),
  ).toBeVisible();
  await page
    .getByRole("button", { name: /^Agent Improvement · Codex/ })
    .click();
  const improvement = page.getByRole("group", { name: "可提出的改进方案" });
  await expect(
    improvement.getByRole("checkbox", { name: "Workflow" }),
  ).toBeChecked();
  await expect(
    improvement.getByRole("checkbox", { name: "Skill" }),
  ).toBeChecked();
  await page
    .getByRole("button", { name: "编辑 Capability", exact: true })
    .click();
  await page
    .getByLabel("适用 Role", { exact: true })
    .selectOption("builtin-devdesk-role-administrator:2");
  await improvement.getByRole("checkbox", { name: "Workflow" }).uncheck();
  await page.getByRole("button", { name: "保存 Capability 新版本" }).click();
  await expect(page.getByText(/新修订已保存/)).toBeVisible();
  await expect(
    improvement.getByRole("checkbox", { name: "Skill" }),
  ).toBeDisabled();
  await expect(
    improvement.getByRole("checkbox", { name: "Workflow" }),
  ).toHaveCount(0);
  await page.getByRole("tab", { name: "Agent", exact: true }).click();
  await expect(
    page.getByRole("button", { name: /^DevDesk Manager\b/ }).first(),
  ).toBeVisible();

  await nav.getByRole("button", { name: "流程与规范", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "流程与规范", exact: true }),
  ).toBeVisible();
  const workflows = page.getByRole("region", { name: "工作流程管理" });
  const entry = workflows.getByRole("button", {
    name: /^Core Smoke Workflow/,
  });
  await expect(entry).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "运行基础测试", exact: true }),
  ).toHaveCount(0);
  const retired = [
    "builtin-devdesk-workflow-smoke:1",
    "builtin-devdesk-standard-maintenance:1",
    "builtin-devdesk-delivery-workflow-smoke:1",
    "builtin-devdesk-spec-workflow-smoke:1",
  ];
  const catalog = await kernel.rpc("query.configuration_index", {
    limit: 200,
    include_archived: true,
  });
  const current = catalog.result!.records;
  expect(current).toContainEqual(
    expect.objectContaining({ id: "builtin-devdesk-role-administrator:2" }),
  );
  for (const id of retired) {
    expect(current).not.toContainEqual(expect.objectContaining({ id }));
  }
  const exact = await kernel.rpc("query.configuration_records", {
    refs: retired,
  });
  expect(exact.result!.records).toHaveLength(retired.length);
  await nav.getByRole("button", { name: "基础组件", exact: true }).click();
  await page.getByRole("tab", { name: "Internal Tools", exact: true }).click();
  const tools = page.getByRole("region", {
    name: "Internal Tools",
    exact: true,
  });
  await tools
    .getByRole("button", { name: /^Review and Adopt Delegation Results/ })
    .click();
  await expect(
    tools.getByRole("heading", { name: "Review and Adopt Delegation Results" }),
  ).toBeVisible();
  await expect(
    tools.getByText("workflow.delegation.adopt", { exact: true }),
  ).toBeVisible();

  await nav.getByRole("button", { name: "设置", exact: true }).click();
  const globalLimit = page.getByLabel("全局并发额度", { exact: true });
  const projectLimit = page.getByLabel("单项目默认并发额度", { exact: true });
  const saveLimits = page.getByRole("button", {
    name: "保存额度",
    exact: true,
  });
  const resetTemplate = page.getByRole("button", {
    name: "重置模板定义",
    exact: true,
  });
  await expect(globalLimit).toBeVisible();
  await expect
    .poll(async () => {
      const [globalBox, projectBox, saveBox, resetBox] = await Promise.all([
        globalLimit.boundingBox(),
        projectLimit.boundingBox(),
        saveLimits.boundingBox(),
        resetTemplate.boundingBox(),
      ]);
      if (!globalBox || !projectBox || !saveBox || !resetBox) return false;
      return (
        globalBox.x + globalBox.width < projectBox.x &&
        projectBox.x + projectBox.width < saveBox.x &&
        Math.abs(globalBox.y - projectBox.y) < 1.5 &&
        Math.abs(globalBox.y - saveBox.y) < 1.5 &&
        Math.abs(globalBox.height - saveBox.height) < 1.5 &&
        Math.abs(saveBox.x + saveBox.width - (resetBox.x + resetBox.width)) <
          1.5
      );
    })
    .toBe(true);
});

test("空领域移除接入岗位，普通讨论范围失效不会回退到全局", async ({
  page,
  kernel,
}) => {
  const project = await kernel.rpc("project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "规则范围验收" },
  });
  expect(project.error).toBeUndefined();
  const id = String(project.result!.id);
  await page.goto("/");
  await expect(
    page.getByRole("button", { name: "Domain Business Analyst" }),
  ).toHaveCount(0);
  const index = await kernel.rpc("query.configuration_index", { limit: 200 });
  expect(index.result?.records).not.toEqual(
    expect.arrayContaining([
      expect.objectContaining({ name: "Domain Business Analyst" }),
    ]),
  );
  await page.getByRole("button", { name: "角色讨论", exact: true }).click();
  const scope = page.getByLabel("讨论范围", { exact: true });
  const open = page.getByRole("button", {
    name: "开始 / 续用讨论",
    exact: true,
  });
  await expect(scope).toHaveValue("");
  await expect(page.getByLabel("讨论角色")).not.toContainText(
    "Domain Business Analyst",
  );
  await scope.selectOption({ label: "规则范围验收" });
  await expect(scope).toHaveValue(id);
  await expect(open).toBeEnabled();
  await page.reload();
  await expect(scope).toHaveValue(id);
  await expect(open).toBeEnabled();
  const url = new URL(page.url());
  url.searchParams.set("discussion_project", crypto.randomUUID());
  await page.goto(url.href);
  await expect(
    page.getByText("当前项目不可用，请检查材料范围。"),
  ).toBeVisible();
  await expect(open).toHaveCount(0);
  await scope.selectOption("");
  await expect(open).toBeEnabled();
});

test("固定合同区分最近确认版、相邻未签草稿和当前签署依据", async ({
  page,
  kernel,
}) => {
  const project = await kernel.rpc("project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "规则交接" },
  });
  const projectId = String(project.result!.id);
  const session = {
    id: "analyst-session",
    owner_id: "global",
    revision: 7,
    agent: "builtin-devdesk-agent-domain-analyst:1",
    runtime_binding: {
      model: "fixture",
      installation: { key: { provider: "codex" } },
      agent_configuration: {},
    },
  };
  const preview = {
    revision: 9,
    digest: "current",
    basis: {
      rules: {
        draft: { goal: "审核约定", rules: [] },
        issues: ["待澄清"],
        sources: {},
      },
    },
    changes: { digest: "confirmed", goal: true, rule_ids: ["approve"] },
    draft_changes: {
      turn_id: "previous",
      questions: true,
      rule_ids: ["review"],
    },
  };
  await page.route("**/rpc", async (route) => {
    const { id, method } = route.request().postDataJSON();
    let result;
    switch (method) {
      case "query.sessions":
        result = { sessions: [session], total: 1 };
        break;
      case "query.session":
        result = {
          session,
          turns: [{ id: "latest", status: "completed", revision: 1 }],
          events: [],
          interactions: [],
          proposals: [],
          executions: [],
          next_cursor: 0,
        };
        break;
      case "query.discussion_rules":
        result =
          route.request().postDataJSON().params.project_id === projectId
            ? {
                ...preview,
                digest: "a".repeat(64),
                confirmation: { subject_id: "operator" },
                basis: {
                  rules: {
                    issues: [],
                    sources: {},
                    draft: {
                      goal: "审核约定",
                      rules: [
                        {
                          id: "approve",
                          role: "writer",
                          role_ref: "staff:2",
                          needs: [],
                          accept: "核对数量",
                        },
                      ],
                    },
                  },
                },
              }
            : preview;
        break;
      default:
        return route.continue();
    }
    return route.fulfill({ json: { jsonrpc: "2.0", id, result } });
  });
  await page.goto("/?view=core&tab=discussion&session_id=" + session.id);
  const panel = page.getByRole("region", { name: "最新业务规则" });
  await expect(panel).toContainText(
    "与最近可见的确认版相比，目标有变更，变更规则 approve",
  );
  await expect(panel).toContainText(
    "与上一轮未确认草稿相比，待决问题有变更，变更规则 review",
  );
  await expect(
    panel.getByRole("button", { name: "确认当前规则" }),
  ).toBeDisabled();
  await panel.getByText("查看 DSL 与版本依据").click();
  for (const value of [
    "本轮摘要 current",
    "最近可见的确认摘要 confirmed",
    "未确认草稿轮次 previous",
  ])
    await expect(panel.getByText(value)).toBeVisible();
  const select = panel.getByRole("button", { name: "选用这版规则" });
  await expect(select).toHaveCount(0);
  await page.goto(
    "/?view=core&tab=discussion&session_id=" +
      session.id +
      "&discussion_project=" +
      projectId,
  );
  await expect(
    panel.getByText("业务角色 writer · 执行版本 staff:2"),
  ).toBeVisible();
  await select.click();
  await expect(
    panel.getByText("已选中，可在本项目的全自动规划中使用。"),
  ).toBeVisible();
  expect(
    await page.evaluate(
      (id) =>
        JSON.parse(
          sessionStorage.getItem("devdesk.rule-handoff." + id) || "null",
        ),
      projectId,
    ),
  ).toEqual({ rules: { session_id: session.id, digest: "a".repeat(64) } });
});

test("工作台载入后打开全局页面不经过加载占位", async ({ page }) => {
  await page.goto("/?view=packages");
  await expect(
    page.getByRole("heading", { name: "领域管理", exact: true }).first(),
  ).toBeVisible();
  // The global pages are fetched once the workbench is idle; give them that chance.
  await page
    .waitForFunction(
      () =>
        ["CorePages-", "ProjectOperations-"].every((chunk) =>
          performance
            .getEntriesByType("resource")
            .some((e) => e.name.includes(chunk) && e.name.endsWith(".js")),
        ),
      undefined,
      { timeout: 5_000 },
    )
    .catch(() => {});
  await page.evaluate(() => {
    const seen = new Set<string>();
    Object.assign(window, { placeholders: seen });
    new MutationObserver(() => {
      // Under its own heading a page may show the same words while it reads.
      const titled = [...document.querySelectorAll("h1")].some((h) =>
        ["历史记录", "工作与待办"].includes(h.textContent ?? ""),
      );
      for (const status of document.querySelectorAll('[role="status"]')) {
        const text = status.textContent ?? "";
        if (
          !titled &&
          ["正在读取工作台…", "正在读取工作…", "正在载入页面…"].includes(text)
        )
          seen.add(text);
      }
    }).observe(document.body, { subtree: true, childList: true });
  });
  for (const name of ["历史记录", "工作与待办"]) {
    await page.getByRole("button", { name, exact: true }).click();
    await expect(
      page.getByRole("heading", { name, exact: true, level: 1 }),
    ).toBeVisible();
  }
  expect(
    await page.evaluate(() => [
      ...(window as unknown as { placeholders: Set<string> }).placeholders,
    ]),
  ).toEqual([]);
});
