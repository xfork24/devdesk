import { shipped } from "../support/shipped";
import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures";
import { domainDefaults, workbenchCall } from "../support/domain";
import { useMockCodexCatalog } from "../support/model-catalog";
import { allUsers, currentRevision, revisionOf } from "./catalog";
import type { Row } from "../../../web/src/sdk/rpc-types";

useMockCodexCatalog();

async function rpc(page: Page, method: string, params: Row = {}) {
  const response = await page.request.post("/rpc", {
    data: await workbenchCall(page, method, params),
  });
  const body = await response.json();
  expect(body.error, JSON.stringify(body)).toBeUndefined();
  return body.result;
}
const command = (page: Page, method: string, payload: Row, target?: Row) =>
  rpc(page, method, {
    command_id: crypto.randomUUID(),
    payload,
    target: target?.id,
    expected_revision: target?.revision,
  });

test("Spec 正文之后展示确切 Delivery 与 Capability，Delivery 展示生产和消费步骤", async ({
  page,
}, info) => {
  await page.goto(
    "/?tab=workflows&config_tab=spec&config_object=software-development.spec-delivery-review%3A3",
  );
  await expect(page).toHaveURL(/spec-delivery-review%3A3/);
  const usage = page.getByLabel("被引用情况", { exact: true });
  await expect(
    usage.getByRole("link", { name: "Review Report", exact: true }),
  ).toBeVisible();
  await expect(
    usage.getByRole("link", { name: "Review Report", exact: true }),
  ).toHaveText("↗");
  const referenceGap = await usage
    .getByRole("link", { name: "Review Report", exact: true })
    .evaluate(
      (link) =>
        link.getBoundingClientRect().left -
        link.previousElementSibling!.getBoundingClientRect().right,
    );
  expect(Math.abs(referenceGap - 4)).toBeLessThan(1);
  await expect(
    usage.getByRole("link", {
      name: "Independent Review Capability · Codex · GPT-6.2 Sol High",
      exact: true,
    }),
  ).toBeVisible();
  const body = page.getByRole("group", { name: "正文", exact: true });
  expect(
    await usage.evaluate(
      (node, body) =>
        !!(
          node.compareDocumentPosition(body!) & Node.DOCUMENT_POSITION_PRECEDING
        ),
      await body.elementHandle(),
    ),
  ).toBe(true);
  const builtin = await rpc(page, "query.configuration_usage", {
    id: "builtin-tool-codex-native:2",
    view: "builtin",
  });
  expect(builtin.users).toEqual([
    expect.objectContaining({
      reference: expect.stringMatching(
        /^builtin-capability-agent-improvement:\d+$/,
      ),
      path: "/tools/0",
    }),
    expect.objectContaining({
      reference: expect.stringMatching(
        /^builtin-devdesk-capability-administrator-codex-gpt-6-3-astra:\d+$/,
      ),
      path: "/tools/0",
    }),
    expect.objectContaining({
      reference: expect.stringMatching(
        /^builtin-devdesk-capability-administrator:\d+$/,
      ),
      path: "/tools/0",
    }),
    expect.objectContaining({
      reference: expect.stringMatching(
        /^builtin-devdesk-capability-finding-diagnosis-codex-gpt-6-2-sol:\d+$/,
      ),
      path: "/tools/0",
    }),
    expect.objectContaining({
      reference: expect.stringMatching(
        /^builtin-devdesk-capability-finding-diagnosis-codex-gpt-6-3-astra:\d+$/,
      ),
      path: "/tools/0",
    }),
  ]);
  const analyst = await currentRevision(
    page,
    "capability",
    "software-development.capability-analyst-gpt-6-2-sol-codex",
  );
  const currentTool = await allUsers(page, {
    id: "builtin-tool-codex-native:2",
    view: "current",
  });
  expect(currentTool.map((user) => user.reference)).toContain(analyst);
  const reviewSpec = await currentRevision(
    page,
    "spec",
    "software-development.spec-delivery-review",
  );
  const packaged = await allUsers(page, { id: reviewSpec, view: "current" });
  expect(packaged.map((user) => user.reference)).toContain(
    await currentRevision(
      page,
      "delivery_type",
      "software-development.delivery-review",
    ),
  );
  await usage
    .getByRole("link", {
      name: "Independent Review Capability · Codex · GPT-6.2 Sol High",
      exact: true,
    })
    .click();
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue(
    "Independent Review Capability · Codex · GPT-6.2 Sol High",
  );
  const specLink = page.getByRole("link", {
    name: `查看 Review Report Specification · v${revisionOf(reviewSpec)}`,
    exact: true,
  });
  await expect(specLink).toHaveText("↗");
  await expect(
    page
      .getByRole("list", { name: "Spec 精确版本", exact: true })
      .getByRole("listitem")
      .filter({ has: specLink }),
  ).toHaveCount(1);
  for (const header of await page
    .locator(".configuration-field-title:has(a)")
    .all()) {
    const gap = await header.evaluate((node) => {
      const title = node.firstElementChild!.getBoundingClientRect();
      const icon = node.querySelector("a")!.getBoundingClientRect();
      return icon.left - title.right;
    });
    expect(Math.abs(gap - referenceGap)).toBeLessThan(1);
  }
  await specLink.click();
  await expect(page).toHaveURL(new RegExp(encodeURIComponent(reviewSpec)));
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue(
    "Review Report Specification",
  );
  await usage.getByRole("link", { name: "Review Report", exact: true }).click();
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue(
    "Review Report",
  );
  await page
    .getByRole("link", {
      name: `查看 Review Report Specification · v${revisionOf(reviewSpec)}`,
      exact: true,
    })
    .click();
  await expect(page).toHaveURL(new RegExp(encodeURIComponent(reviewSpec)));
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue(
    "Review Report Specification",
  );
  const { workflow_ref } = await rpc(page, "query.configuration_defaults");
  const workflow = await rpc(page, "query.workflow", { id: workflow_ref });
  const prd = workflow.data.steps.find(
    (step: Row) => step.key === "requirements",
  ).outputs.result.delivery_ref;
  await page.goto(
    `/?tab=workflows&config_tab=delivery_type&config_object=${encodeURIComponent(prd)}`,
  );
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue("PRD");
  const featureUsage = usage.locator(":scope > ul > li").filter({
    has: page.getByRole("link", {
      name: "Feature Development",
      exact: true,
    }),
  });
  await expect(
    featureUsage.getByRole("link", {
      name: "Feature Development",
      exact: true,
    }),
  ).toBeVisible();
  await expect(featureUsage).toContainText(
    "阶段：需求分析 · 步骤：起草产品需求文档 · 输出：result",
  );
  await expect(featureUsage).toContainText(
    "阶段：需求分析 · 步骤：评审需求文档 · 输入：work",
  );
  await page.screenshot({
    path: info.outputPath("delivery-reference-positions.png"),
    fullPage: true,
  });
  await page.setViewportSize({ width: 430, height: 932 });
  await page.screenshot({
    path: info.outputPath("delivery-reference-positions-mobile.png"),
    fullPage: true,
  });
  await featureUsage
    .getByRole("link", {
      name: "阶段：需求分析 · 步骤：起草产品需求文档 · 输出：result",
      exact: true,
    })
    .click();
  await expect(page.getByLabel("步骤名称", { exact: true })).toHaveValue(
    "起草产品需求文档",
  );
  await expect(page.getByLabel("所属阶段", { exact: true })).toHaveValue(
    "phase_requirements",
  );
  await expect(
    page.locator('[id="workflow-port:output:result"]'),
  ).toHaveAttribute("open", "");
  await expect(
    page.locator('[id="workflow-port:output:result"] > summary > span'),
  ).toHaveText(["输出：PRD", `类型：PRD v${revisionOf(prd)}`]);
  await page.evaluate(() => {
    document.body.dataset.configReferenceTest = "same-document";
  });
  await page
    .getByRole("link", { name: `查看 PRD · v${revisionOf(prd)}`, exact: true })
    .click();
  await expect(page).toHaveURL(new RegExp(encodeURIComponent(prd)));
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue("PRD");
  await expect(page.locator("body")).toHaveAttribute(
    "data-config-reference-test",
    "same-document",
  );
  await page.goBack();
  await expect(
    page.locator('[id="workflow-port:output:result"]'),
  ).toHaveAttribute("open", "");
  await page.goForward();
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue("PRD");
  await featureUsage
    .getByRole("link", {
      name: "阶段：需求分析 · 步骤：评审需求文档 · 输入：work",
      exact: true,
    })
    .click();
  await expect(page.getByLabel("步骤名称", { exact: true })).toHaveValue(
    "评审需求文档",
  );
  await expect(page.locator('[id="workflow-port:input:work"]')).toHaveAttribute(
    "open",
    "",
  );
  await expect(
    page.locator('[id="workflow-port:input:work"] > summary > span'),
  ).toHaveText(["输入：PRD", `类型：PRD v${revisionOf(prd)}`]);
  await page.getByRole("link", { name: "查看 PRD", exact: true }).click();
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue("PRD");
});

test("Spec 引用可定位到默认评审步骤和 GPT 需求分析能力", async ({ page }) => {
  const scenarios = [
    [
      shipped("software-development.spec-feature-code-review"),
      "Feature Development",
      "评审 Feature 代码",
    ],
    [
      shipped("software-development.spec-task-code-review"),
      "Task Development",
      "独立评审 Task 改动",
    ],
  ];
  const usage = page.getByLabel("被引用情况", { exact: true });
  for (const [spec, workflow, step] of scenarios) {
    await page.goto(
      `/?tab=workflows&config_tab=spec&config_object=${encodeURIComponent(spec)}`,
    );
    await expect(
      usage.getByRole("link", { name: workflow, exact: true }),
    ).toBeVisible();
    await usage
      .locator(":scope > ul > li")
      .filter({
        has: page.getByRole("link", { name: workflow, exact: true }),
      })
      .getByRole("link", { name: new RegExp(`步骤：${step} · 适用规范`) })
      .click();
    await expect(page.getByLabel("步骤名称", { exact: true })).toHaveValue(
      step,
    );
    // Outside an edit only what the step uses is listed, not every Spec there is.
    const chosen = page.getByRole("list", { name: "验收 Spec", exact: true });
    await expect(chosen.getByRole("listitem")).toHaveCount(1);
    await expect(chosen.getByRole("link")).toHaveAttribute(
      "href",
      new RegExp(encodeURIComponent(spec)),
    );
  }
  const before = page.getByRole("list", { name: "前置步骤", exact: true });
  const names = await before.getByRole("listitem").allTextContents();
  expect(names.length).toBeGreaterThan(0);
  await expect(page.getByLabel("前置步骤").locator("option")).toHaveCount(0);

  // Editing offers every option, with the same ones chosen.
  await page.getByRole("button", { name: "编辑流程", exact: true }).click();
  await expect(page.getByRole("button", { name: "保存草稿" })).toBeEnabled();
  await page
    .getByRole("button", { name: "展开阶段：测试驱动开发", exact: true })
    .click();
  await page.getByRole("button", { name: /独立评审 Task 改动/ }).click();
  const specs = page.getByRole("listbox", { name: "验收 Spec", exact: true });
  await expect(specs).toHaveValues([scenarios.at(-1)![0]]);
  expect(await specs.locator("option").count()).toBeGreaterThan(1);
  const steps = page.getByRole("listbox", { name: "前置步骤" });
  await expect(steps.locator("option:checked")).toHaveText(names);
  expect(await steps.locator("option").count()).toBeGreaterThan(names.length);

  await page.goto(
    "/?tab=workflows&config_tab=spec&config_object=software-development.spec-stage-prd%3A6",
  );
  await expect(
    usage.getByRole("link", {
      name: "Requirements Analysis Capability · Codex · GPT-6.2 Sol High",
      exact: true,
    }),
  ).toBeVisible();
  const agents = await rpc(page, "query.configuration_index", {
    kind: "agent",
    limit: 1000,
  });
  const reviewer = agents.records.filter(
    (row: Row) => row.role_ref === "software-development.role-reviewer:2",
  );
  const defaults = await domainDefaults(page);
  expect(reviewer.map((row: Row) => row.id)).toContain(
    defaults.role_agent_bindings["software-development.role-reviewer:2"],
  );
});

test("Spec 检查项默认折叠，编辑与删除保持对应行", async ({ page }) => {
  await page.goto("/?domain=software-development");
  const spec = await command(page, "spec.create", {
    name: "检查项列表验收",
    data: {
      schema_version: 3,
      body: "检查交付物的范围和证据。",
      checks: [
        { key: "scope", name: "范围", instructions: "检查范围。" },
        { key: "evidence", name: "证据", instructions: "检查证据。" },
      ],
    },
  });
  await page.goto(
    `/?tab=workflows&config_tab=spec&config_object=${encodeURIComponent(spec.id)}`,
  );
  const rows = page.locator(".configuration-disclosure-list > details");
  const scope = rows.nth(0);
  const evidence = rows.nth(1);
  await expect(scope.locator("summary > span")).toHaveText(["范围"]);
  await expect(evidence.locator("summary > span")).toHaveText(["证据"]);
  await expect(
    page.getByLabel("检查标识", { exact: true }).first(),
  ).toBeHidden();
  await scope.locator("summary").press("Space");
  await page.getByRole("button", { name: "编辑 Spec", exact: true }).click();
  await scope
    .getByLabel("检查标识", { exact: true })
    .fill("check-scope-and-version");
  await scope.getByLabel("检查名称", { exact: true }).fill("范围与版本");
  await expect(scope.locator("summary > span")).toHaveText(["范围与版本"]);
  const primitive = scope.getByLabel("自动检查原语 1", { exact: true });
  const evidenceCheck = scope.getByRole("checkbox", {
    name: "评审必须提供可定位的冻结输入证据",
    exact: true,
  });
  const deleteCheck = scope.getByRole("button", { name: "删除检查项" });
  const primitiveBox = (await primitive.boundingBox())!;
  const checkboxBox = (await evidenceCheck.boundingBox())!;
  const deleteBox = (await deleteCheck.boundingBox())!;
  const centerY = (box: { y: number; height: number }) =>
    box.y + box.height / 2;
  expect(Math.abs(centerY(primitiveBox) - centerY(checkboxBox))).toBeLessThan(
    1.5,
  );
  expect(Math.abs(centerY(primitiveBox) - centerY(deleteBox))).toBeLessThan(
    1.5,
  );
  expect(Math.abs(primitiveBox.y - deleteBox.y)).toBeLessThan(1.5);
  await deleteCheck.click();
  await expect(rows).toHaveCount(1);
  await expect(rows.first().locator("summary > span")).toHaveText(["证据"]);
  await expect(
    rows.first().getByLabel("检查名称", { exact: true }),
  ).toBeHidden();
  await page.getByRole("button", { name: "添加检查项" }).click();
  const added = rows.last();
  await expect(added.getByLabel("检查名称", { exact: true })).toBeVisible();
  await added.locator("summary").click();
  await page.getByRole("button", { name: "保存 Spec 新版本" }).click();
  await expect(added.getByLabel("检查标识", { exact: true })).toBeFocused();
  await added
    .getByLabel("检查标识", { exact: true })
    .fill("check-acceptance-criteria");
  await added.getByLabel("检查名称", { exact: true }).fill("验收");
  await added.getByRole("button", { name: "检查要求 2", exact: true }).click();
  await added.getByRole("textbox", { name: "检查要求 2" }).fill("检查验收。");
  await page.getByRole("button", { name: "保存 Spec 新版本" }).click();
  await expect(page.getByRole("status")).toHaveText(/新修订已保存/);
});

test("工具参数和子流程集合的 Delivery 引用可以双向定位", async ({ page }) => {
  await page.goto(
    "/?tab=workflows&config_tab=delivery_type&config_object=software-development.delivery-test-design%3A3",
  );
  const usage = page.getByLabel("被引用情况", { exact: true });
  await usage
    .locator(":scope > ul > li")
    .filter({
      has: page.getByRole("link", {
        name: "Task Development",
        exact: true,
      }),
    })
    .getByRole("link", {
      name: "阶段：测试驱动开发 · 步骤：运行 Red 测试 · 工具参数：recipe",
      exact: true,
    })
    .click();
  await expect(page.getByLabel("步骤名称", { exact: true })).toHaveValue(
    "运行 Red 测试",
  );
  const argument = page.locator('[id="workflow-port:argument:recipe"]');
  await expect(argument).toBeInViewport();
  await argument
    .getByRole("link", { name: "查看 Test Design", exact: true })
    .click();
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue(
    "Test Design",
  );
  await page.goto(
    "/?tab=workflows&config_tab=delivery_type&config_object=software-development.delivery-task-creation-report%3A3",
  );
  await usage
    .locator(":scope > ul > li")
    .filter({
      has: page.getByRole("link", {
        name: "Feature Development",
        exact: true,
      }),
    })
    .getByRole("link", {
      name: "阶段：开发与集成 · 步骤：执行全部任务 · 遍历来源",
      exact: true,
    })
    .click();
  await expect(page.getByLabel("步骤名称", { exact: true })).toHaveValue(
    "执行全部任务",
  );
  const collection = page.locator('[id="workflow-port:collection"]');
  await expect(collection).toBeInViewport();
  await collection
    .getByRole("link", { name: "查看 Task Creation Report", exact: true })
    .click();
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue(
    "Task Creation Report",
  );
});

test("Skill、HTTP 工具和原生工具显示 Capability 引用，提交后同步刷新", async ({
  page,
}, info) => {
  await page.goto("/?domain=software-development");
  const source = await command(page, "integration.create", {
    name: "Usage API",
    data: { source: { kind: "http_api", base_url: "https://example.test" } },
  });
  const tool = await command(page, "integration.tool.create", {
    name: "Usage tool",
    data: {
      schema_version: 2,
      qualified_name: "usage_lookup",
      description: "Usage fixture",
      integration_ref: source.id,
      implementation: {
        kind: "http_api",
        method: "GET",
        path: "/items",
        parameters: [],
      },
      input_schema: { type: "object" },
      effect: "read_only",
    },
  });
  const payload = {
    name: "引用演示能力",
    model_ref: "builtin-model-gpt-6-2-sol-high:1",
    harness_ref: "builtin-harness-codex-managed:2",
    skills: [shipped("software-development.skill-software-delivery")],
    tools: ["builtin-tool-codex-native:2", tool.id],
    data: {},
  };
  const capability = await command(page, "capability.create", payload);
  await page.goto(
    "/?tab=components&config_tab=skills&config_object=software-development.skill-software-delivery%3A1",
  );
  await expect(
    page
      .getByLabel("被引用情况")
      .getByRole("link", { name: payload.name, exact: true }),
  ).toBeVisible();
  await page
    .getByLabel("被引用情况")
    .getByRole("link", { name: payload.name, exact: true })
    .click();
  await page
    .getByRole("link", { name: "查看 Software Delivery · v1", exact: true })
    .click();
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue(
    "Software Delivery",
  );
  await page
    .getByLabel("被引用情况")
    .getByRole("link", { name: payload.name, exact: true })
    .click();
  await page
    .getByRole("link", { name: "查看 Codex Native Tools · v2", exact: true })
    .click();
  await expect(
    page.getByRole("tab", { name: "Harness Tools", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  const native = page.locator(".native-tool-group").filter({
    has: page.getByRole("heading", { name: "Codex Native Tools", exact: true }),
  });
  await expect(
    native
      .getByLabel("被引用情况")
      .getByRole("link", { name: payload.name, exact: true }),
  ).toBeVisible();
  await page.screenshot({
    path: info.outputPath("native-capability-references.png"),
    fullPage: true,
  });
  await native
    .getByLabel("被引用情况")
    .getByRole("link", { name: payload.name, exact: true })
    .click();
  await page
    .getByRole("link", { name: "查看 Usage tool · v1", exact: true })
    .click();
  await expect(
    page
      .getByRole("region", { name: "HTTP 动作管理" })
      .getByLabel("工具调用名称", { exact: true }),
  ).toHaveValue("usage_lookup");
  const usage = page
    .getByRole("region", { name: "HTTP 动作管理" })
    .getByLabel("被引用情况");
  await expect(
    usage.getByRole("link", { name: payload.name, exact: true }),
  ).toBeVisible();
  await command(
    page,
    "capability.revise",
    { ...payload, tools: ["builtin-tool-codex-native:2"] },
    capability,
  );
  await expect(
    usage.getByRole("link", { name: payload.name, exact: true }),
  ).toHaveCount(0);
  await expect(usage).toContainText("当前没有配置引用此修订。");
  const lintId = "builtin-tool-spec-lint:3";
  await page.goto(
    `/?tab=components&config_tab=internal&config_object=${encodeURIComponent(lintId)}`,
  );
  const internal = page.getByRole("region", {
    name: "Internal Tools",
    exact: true,
  });
  await expect(
    page.getByRole("tab", { name: "Internal Tools", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  const toolList = internal.locator(".configuration-list");
  const catalog = await rpc(page, "query.configurations", {
    kind: "tool",
    include_history: false,
    limit: 1000,
  });
  const internalTools = catalog.records.filter(
    (row: Row) =>
      row.data.implementation === "platform" ||
      row.data.implementation === "domain",
  );
  expect(internalTools.length).toBeGreaterThan(0);
  // The source filter above the entries has buttons of its own.
  await expect(toolList.locator("button:has(strong)")).toHaveCount(
    internalTools.length,
  );
  const detail = internal.getByRole("article", { name: "内部工具详情" });
  await expect(detail.locator("code").first()).toHaveText("spec.lint");
  const [listBox, detailBox] = await Promise.all([
    toolList.boundingBox(),
    detail.boundingBox(),
  ]);
  expect(listBox!.x + listBox!.width).toBeLessThan(detailBox!.x);
  // Every combination validates its deliveries with this tool, so its users
  // fill more than one page; the rest stay one click away.
  const more = detail.getByRole("button", { name: "加载更多引用" });
  const users = await allUsers(page, { id: lintId });
  const listed = detail.getByLabel("被引用情况").locator(":scope > ul > li");
  await expect(more).toBeVisible();
  expect(await listed.count()).toBeLessThan(
    new Set(users.map((user) => user.reference)).size,
  );
  while (await more.isVisible()) {
    const before = await listed.count();
    await more.click();
    await expect.poll(() => listed.count()).toBeGreaterThan(before);
  }
  await expect(listed).toHaveCount(
    new Set(users.map((user) => user.reference)).size,
  );
  await expect(
    detail.getByLabel("被引用情况").getByRole("link", {
      name: "Independent Review Capability · Codex · GPT-6.2 Sol High",
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    detail.getByLabel("被引用情况").getByRole("link", {
      name: "Team Orchestration Capability · Codex · GPT-6.2 Sol High",
      exact: true,
    }),
  ).toBeVisible();
  await internal.getByRole("button", { name: /Run Independent Tests/ }).click();
  await expect(detail.locator("code").first()).toHaveText("tests.run");
  await expect(detail).toContainText("builtin-sandbox-docker:4");
  const testUsage = detail.getByLabel("被引用情况");
  const taskDevelopmentUsage = testUsage.locator(":scope > ul > li").filter({
    has: page.getByRole("link", { name: "Task Development", exact: true }),
  });
  await expect(taskDevelopmentUsage).toBeVisible();
  const redStep = taskDevelopmentUsage.getByRole("link", {
    name: "阶段：测试驱动开发 · 步骤：运行 Red 测试 · 执行工具",
    exact: true,
  });
  await expect(redStep).toHaveAttribute("href", /workflow_node=step%3Ared/);
  await expect(
    taskDevelopmentUsage.getByRole("link", {
      name: /步骤：运行独立 Green 测试/,
    }),
  ).toBeVisible();
  await detail.getByText("工具输入与输出合同", { exact: true }).click();
  await expect(detail.locator("pre")).toContainText(
    '"expect_assertion_failure"',
  );
  await page.screenshot({
    path: info.outputPath("internal-tools.png"),
    fullPage: true,
  });
  await page.reload();
  await expect(detail.locator("code").first()).toHaveText("tests.run");
  await redStep.click();
  await expect(page.getByLabel("步骤名称", { exact: true })).toHaveValue(
    "运行 Red 测试",
  );
  await page
    .getByRole("link", { name: "查看 Run Independent Tests · v3", exact: true })
    .click();
  await expect(detail.locator("code").first()).toHaveText("tests.run");
  await toolList
    .getByRole("button", { name: /Run Project Regression Tests/ })
    .click();
  await expect(
    testUsage.getByRole("link", { name: "Feature Development", exact: true }),
  ).toBeVisible();
  await expect(
    testUsage.getByRole("link", { name: "Task Development", exact: true }),
  ).toBeVisible();
  for (const identity of [
    "software-development.skill-code-review",
    "software-development.skill-independent-review",
  ]) {
    const skill = await currentRevision(page, "skill", identity);
    await page.goto(
      `/?tab=components&config_tab=skills&config_object=${encodeURIComponent(skill)}`,
    );
    const skillUsage = page.getByLabel("被引用情况", { exact: true });
    await expect(
      skillUsage.getByRole("link", {
        name: "Independent Review Capability · Codex · GPT-6.2 Sol High",
        exact: true,
      }),
    ).toBeVisible();
  }
});
