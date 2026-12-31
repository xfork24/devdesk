import { shipped } from "../support/shipped";
import { operationCall } from "../support/service-operation";
import { expect, Page } from "@playwright/test";
import { test } from "./fixtures";
import { workbenchCall, domainDefaults } from "../support/domain";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { useMockCodexCatalog } from "../support/model-catalog";
import { allUsers } from "./catalog";
useMockCodexCatalog();
async function setup(page: Page) {
  await page.goto("/?domain=software-development");
  if (
    (await page.request.get("/capabilities").then((r) => r.json()))
      .setup_required
  ) {
    await page
      .getByLabel("数据目录")
      .fill(mkdtempSync(join(tmpdir(), "devdesk-config-web-")));
    await page.getByRole("button", { name: "初始化 / 打开数据集" }).click();
    await expect(page.getByLabel("数据目录")).toHaveCount(0);
  }
  await expect(
    page.getByRole("button", { name: "流程与规范", exact: true }),
  ).toBeVisible();
}
async function rpc(page: Page, method: string, params: any = {}) {
  const response = await page.request.post("/rpc", {
    data: await workbenchCall(page, method, params),
  });
  const value = await response.json();
  expect(value.error, JSON.stringify(value)).toBeUndefined();
  return value.result;
}

const nativeToolByHarness: Record<string, string> = {
  "builtin-harness-codex-managed:2": "builtin-tool-codex-native:2",
  "builtin-harness-dsh-multi-provider:3": "builtin-tool-dsh-native:2",
  "builtin-harness-mcode-managed:2": "builtin-tool-mcode-native:2",
  "builtin-harness-opencode-managed:2": "builtin-tool-opencode-native:2",
  "builtin-harness-pi-managed:2": "builtin-tool-pi-native:2",
  "builtin-harness-zcode-managed:3": "builtin-tool-zcode-native:2",
  "builtin-harness-claude-code-managed:1": "builtin-tool-claude-code-native:1",
};

// Only the repository entity's own preflight workflows use these, so the package
// carries them but the editable directory does not list them.
const preflightDeliveries = [
  "software-development.repository-revision:1",
  "software-development.test-configuration:1",
];

test("内置 Delivery 全部关联内容标准并可查看确切规范", async ({ page }) => {
  await setup(page);
  const catalog = await rpc(page, "query.configurations", {
    kind: "delivery_type",
    limit: 100,
  });
  const specs = await rpc(page, "query.configurations", {
    kind: "spec",
    include_history: true,
    limit: 100,
  });
  const deliveries = catalog.records.filter(
    (r: any) => r.type === "delivery_type",
  );
  for (const spec of specs.records) {
    const keys = spec.data.checks.map((check: any) => check.key);
    expect(
      keys.every((key: string) => /^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/.test(key)),
    ).toBe(true);
    expect(new Set(keys).size).toBe(keys.length);
  }
  const manifest = JSON.parse(
    readFileSync(
      new URL(
        "../../../plugins/software-development/catalog/manifest.json",
        import.meta.url,
      ),
      "utf8",
    ),
  );
  const active = await rpc(page, "query.domain.active");
  const listedDeliveries = (active.sources ?? []).filter(
    (r: any) => r.type === "delivery_type",
  );
  expect(listedDeliveries.length).toBeGreaterThan(0);
  expect(listedDeliveries.length).toBeLessThanOrEqual(
    manifest.types.delivery_type.length,
  );
  // The installed package retains old references for replay. The catalog
  // exposes one current revision of each public Delivery.
  const latest = new Map<string, number>();
  for (const { id } of listedDeliveries) {
    const [identity, revision] = id.split(":");
    latest.set(identity, Math.max(latest.get(identity) ?? 0, Number(revision)));
  }
  const current = [...latest].map(
    ([identity, revision]) => `${identity}:${revision}`,
  );
  expect(current).toEqual(expect.arrayContaining(preflightDeliveries));
  expect(deliveries.map((row: any) => row.id).sort()).toEqual(
    current.filter((id) => !preflightDeliveries.includes(id)).sort(),
  );
  expect(deliveries.some((r: any) => r.name === "结构化材料")).toBe(false);
  for (const delivery of deliveries) {
    expect(delivery.spec_refs.length).toBeGreaterThan(0);
    for (const id of delivery.spec_refs) {
      const spec = specs.records.find((r: any) => r.id === id);
      expect(spec?.data.body.length).toBeGreaterThan(0);
      expect(spec?.data.checks.length).toBeGreaterThan(0);
    }
  }
  await page.getByRole("button", { name: "流程与规范", exact: true }).click();
  await page.getByRole("tab", { name: "Delivery", exact: true }).click();
  await page.getByRole("button", { name: /^Test Report\s/ }).click();
  const report = deliveries.find((r: any) => r.name === "Test Report");
  await expect(
    page
      .getByRole("list", { name: "内容规范", exact: true })
      .getByRole("listitem"),
  ).toHaveText(
    report.spec_refs.map((ref: string) => {
      const spec = specs.records.find((row: any) => row.id === ref);
      return new RegExp(`^${spec.name} · v${spec.version}`);
    }),
  );
  await page
    .getByLabel("交付内容标准", { exact: true })
    .locator("summary .configuration-summary-title > span")
    .click();
  await expect(page.getByLabel("交付内容标准", { exact: true })).toContainText(
    "Test Report Specification",
  );
});
test("五组导航与默认配置完整，Role 独立编辑且不派生 Agent", async ({
  page,
}) => {
  await setup(page);
  await expect(
    page.getByRole("navigation", { name: "软件开发导航" }).getByRole("button"),
  ).toHaveText(["功能开发", "系统改进", "项目设置"]);
  // The shared pages are listed once, outside every package.
  await expect(
    page.getByRole("navigation", { name: "工作台导航" }).getByRole("button"),
  ).toHaveText([
    "领域服务",
    "角色讨论",
    "流程与规范",
    "角色与代理",
    "基础组件",
    "历史记录",
    "设置",
  ]);
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  await expect(
    page.getByText("默认配置已准备好", { exact: true }),
  ).toBeVisible();
  const defaults = await domainDefaults(page);
  const {
    ["builtin-devdesk-role-administrator:2"]: administrator,
    ["software-development.role-team-manager:2"]: previousManager,
    ...roles
  } = defaults.role_agent_bindings;
  // The retained workflows still name the previous revision of this role.
  // Check its exact binding separately from the seven current roles.
  expect(defaults.orchestrator_role_ref).toBe(
    "software-development.role-team-manager:3",
  );
  expect(previousManager).toBe(
    "software-development.agent-gpt-6-2-sol-team-manager:33",
  );
  const previous = await rpc(page, "query.configuration_records", {
    refs: [previousManager],
  });
  expect(previous.records[0].role_ref).toBe(
    "software-development.role-team-manager:2",
  );
  expect(previous.records[0].capability_ref).toBe(
    "software-development.capability-team-manager-gpt-6-2-sol-codex:30",
  );
  const previousCapability = await rpc(page, "query.configuration_records", {
    refs: [previous.records[0].capability_ref],
  });
  expect(previousCapability.records[0].id).toBe(
    previous.records[0].capability_ref,
  );
  const historicalInspect = "builtin-tool-workflow-inspect:3";
  expect(previousCapability.records[0].tools).toContain(historicalInspect);
  const historicalTool = await rpc(page, "query.configuration_records", {
    refs: [historicalInspect],
  });
  expect(historicalTool.records).toHaveLength(1);
  expect(historicalTool.records[0].id).toBe(historicalInspect);
  expect(roles[defaults.orchestrator_role_ref]).toBe(
    shipped("software-development.agent-gpt-6-2-sol-team-manager"),
  );
  // The package shares the platform's own administrator.
  const platform = JSON.parse(
    readFileSync(
      new URL("../../../kernel/core/defaults.json", import.meta.url),
      "utf8",
    ),
  );
  expect(administrator).toBeTruthy();
  expect(administrator).toBe(
    platform.role_agent_bindings["builtin-devdesk-role-administrator:2"],
  );
  const expectedRoleBindings = Object.keys(roles);
  expect(expectedRoleBindings).toHaveLength(7);
  expect(expectedRoleBindings).toContain(
    "software-development.role-product-project-manager:1",
  );
  // The default capability is a current developer one on the default harness and model.
  const developer = defaults.records.find(
    (row: any) => row.id === defaults.capability_ref,
  );
  expect(developer, defaults.capability_ref).toMatchObject({
    type: "capability",
    harness_ref: defaults.harness_ref,
    model_ref: defaults.model_ref,
  });
  expect(developer.id).toMatch(
    /^software-development\.capability-developer-.+:\d+$/,
  );
  const completeTools = await rpc(page, "query.configuration_records", {
    refs: Object.values(nativeToolByHarness),
  });
  expect(
    completeTools.records.filter(
      (row: any) => row.data.implementation === "harness.native",
    ),
  ).toHaveLength(7);
  const harnessNames: Record<string, string> = {
    "builtin-harness-claude-code-managed:1": "Claude Code",
    "builtin-harness-codex-managed:2": "Codex",
    "builtin-harness-dsh-multi-provider:3": "DSH",
    "builtin-harness-mcode-managed:2": "MCode",
    "builtin-harness-opencode-managed:2": "OpenCode",
    "builtin-harness-pi-managed:2": "Pi",
    "builtin-harness-zcode-managed:3": "ZCode",
  };
  for (const row of defaults.records.filter(
    (row: any) => row.type === "capability",
  )) {
    const expectedNative = nativeToolByHarness[row.harness_ref];
    expect(expectedNative, row.harness_ref).toBeTruthy();
    expect(row.tools).toContain(expectedNative);
    const [role, harness, model, extra] = row.name.split(" · ");
    if (row.data.improvement) {
      const targets: Record<string, string[]> = {
        "Agent Improvement": ["workflow", "skill"],
        "Workflow Improvement": ["workflow"],
        "Test Engineering Improvement": ["skill"],
      };
      expect(row.data.improvement.targets, row.id).toEqual(targets[role]);
    } else {
      expect(role, row.id).toMatch(
        /(?:Capability|Product Project Management)$/,
      );
    }
    expect(harness, row.id).toBe(harnessNames[row.harness_ref]);
    expect(model, row.id).toBe(
      defaults.records.find((r: any) => r.id === row.model_ref).name,
    );
    expect(extra).toBeUndefined();
  }
  for (const agent of defaults.records.filter(
    (row: any) => row.type === "agent",
  )) {
    expect(agent.data).toEqual({});
    expect(agent.capability_ref).toBeTruthy();
    expect(agent.role_ref).toBeTruthy();
    // Current agents may pin older revisions absent from the latest-only index.
    const capability =
      defaults.records.find((row: any) => row.id === agent.capability_ref) ??
      (
        await rpc(page, "query.configuration_records", {
          refs: [agent.capability_ref],
        })
      ).records[0];
    expect(capability?.id, agent.id).toBe(agent.capability_ref);
    const role = defaults.records.find((row: any) => row.id === agent.role_ref);
    const [name, harness, model] = capability.name.split(" · ");
    const duty =
      name === "Workflow Improvement"
        ? " · Workflow Improvement"
        : name === "Test Engineering Improvement"
          ? " · Method Improvement"
          : "";
    const productManager =
      agent.id === roles["software-development.role-product-project-manager:1"];
    if (productManager) {
      expect(role.name).toBe("Project Manager");
      expect(capability.skills).toContain(
        shipped("software-development.skill-product-acceptance"),
      );
    }
    // One combination of this role is named after its product acceptance duty.
    const titles =
      agent.role_ref === "software-development.role-product-project-manager:1"
        ? [role.name, "Product Manager"]
        : [role.name];
    expect(
      titles.map((title) => `${title}${duty} · ${harness} · ${model}`),
      agent.id,
    ).toContain(agent.name);
  }
  const manager = defaults.records.find(
    (r: any) =>
      r.id === defaults.role_agent_bindings[defaults.orchestrator_role_ref],
  );
  const inspectIdentity = "builtin-tool-workflow-inspect";
  const currentInspect = shipped(inspectIdentity);
  expect(currentInspect).toBe(`${inspectIdentity}:4`);
  const managerCapability = defaults.records.find(
    (r: any) => r.id === manager.capability_ref,
  );
  expect(
    managerCapability.tools.filter((ref: string) =>
      ref.startsWith(`${inspectIdentity}:`),
    ),
  ).toEqual([currentInspect]);
  await page.getByRole("button", { name: "基础组件", exact: true }).click();
  await page.getByRole("tab", { name: "Harness Tools", exact: true }).click();
  await expect(page.getByText("AgentID 经验检索", { exact: true })).toHaveCount(
    0,
  );
  await expect(
    page.getByRole("region", { name: "原生工具目录" }),
  ).toBeVisible();
  const before = await rpc(page, "query.configurations", {
    kind: "agent",
    include_history: true,
    limit: 100,
  });
  await page.getByRole("button", { name: "角色与代理", exact: true }).click();
  const role = page.getByRole("region", { name: "角色管理" });
  await role.getByRole("button", { name: "新建 Role", exact: true }).click();
  const name = "安全评审 " + crypto.randomUUID().slice(0, 6);
  await role.getByLabel("Role 名称", { exact: true }).fill(name);
  await role.getByRole("button", { name: "职责说明", exact: true }).click();
  await role
    .getByRole("textbox", { name: "职责说明", exact: true })
    .fill("# Duties\n\nReview evidence and security boundaries.");
  await role.getByRole("button", { name: "创建 Role", exact: true }).click();
  await expect(role.getByRole("status")).toHaveText(/Role 已保存/);
  await expect(
    role.getByRole("heading", { name: "Duties", level: 1 }),
  ).toBeVisible();
  await expect(
    role.getByRole("textbox", { name: "职责说明", exact: true }),
  ).toHaveCount(0);
  await role.getByRole("button", { name: "编辑 Role", exact: true }).click();
  await role.getByLabel("Role 名称", { exact: true }).fill(name + " v2");
  await role
    .getByRole("button", { name: "保存 Role 新版本", exact: true })
    .click();
  await expect(
    role.getByRole("button", { name: new RegExp(name + " v2") }),
  ).toBeVisible();
  const after = await rpc(page, "query.configurations", {
    kind: "agent",
    include_history: true,
    limit: 100,
  });
  expect(after.total).toBe(before.total);
  await role.getByRole("button", { name: "删除 Role", exact: true }).click();
  await expect(
    role.getByRole("button", { name: new RegExp(name + " v2") }),
  ).toHaveCount(0);
});
test("原生工具目录提供独立当前入口且不编辑 Schema", async ({ page }, info) => {
  await setup(page);
  await page.goto(
    "/?tab=components&config_tab=native&config_object=builtin-tool-codex-native:2",
  );
  await expect(
    page.getByRole("region", { name: "原生工具目录" }),
  ).toBeVisible();
  await expect(
    page.getByRole("note", { name: "原生工具组说明" }),
  ).toBeVisible();
  await expect(
    page.getByLabel("输入 JSON Schema", { exact: true }),
  ).toHaveCount(0);
  await expect(
    page.getByLabel("输出 JSON Schema", { exact: true }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "新建 Tool", exact: true }),
  ).toHaveCount(0);
  const native = page.locator(".native-tool-group").filter({
    has: page.getByRole("heading", { name: "Codex Native Tools", exact: true }),
  });
  await expect(native.locator('a[href*="config_tab=harness"]')).toHaveCount(0);
  await native
    .getByRole("heading", { name: "Codex Native Tools", exact: true })
    .click();
  await expect(
    page.getByRole("tab", { name: "Harness Tools", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  const list = page
    .getByRole("region", { name: "原生工具目录" })
    .locator(".configuration-list");
  await expect(list.locator("button strong")).toHaveText([
    "Claude Code Native Tools",
    "Codex Native Tools",
    "DSH Native Tools",
    "MCode Native Tools",
    "OpenCode Native Tools",
    "Pi Native Tools",
    "ZCode Native Tools",
  ]);
  const selected = list.getByRole("button", { name: /Codex Native Tools/ });
  await expect(selected).toHaveAttribute("aria-pressed", "true");
  await expect(native).toContainText("适用 Harness：Codex Harness 0.167.0");
  await expect(native).not.toContainText("Native Codex tool contracts");
  // The catalogue explains the group in prose; the raw contract stays hidden.
  const groups = await rpc(page, "query.configuration_records", {
    refs: ["builtin-tool-codex-native:2", "builtin-tool-dsh-native:2"],
  });
  const describes = (id: string) => {
    const { description } = groups.records.find((r: any) => r.id === id).data;
    expect(description, id).toBeTruthy();
    return description;
  };
  await expect(native.getByLabel("内容预览")).toHaveText(
    describes("builtin-tool-codex-native:2"),
  );
  const listBox = (await list.boundingBox())!;
  const detailBox = (await page
    .getByLabel("原生工具详情", { exact: true })
    .boundingBox())!;
  expect(listBox.x + listBox.width).toBeLessThan(detailBox.x);
  await list.getByRole("button", { name: /DSH Native Tools/ }).click();
  await expect(
    page
      .getByLabel("原生工具详情")
      .getByRole("heading", { name: "DSH Native Tools", exact: true }),
  ).toBeVisible();
  await page.reload();
  await expect(
    list.getByRole("button", { name: /DSH Native Tools/ }),
  ).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByLabel("原生工具详情")).toContainText(
    "适用 Harness：DeepSeek Harness 0.2.2-rc.1",
  );
  await expect(page.getByLabel("原生工具详情")).not.toContainText(
    "DSH native tools",
  );
  await expect(
    page.getByLabel("原生工具详情").getByLabel("内容预览"),
  ).toHaveText(describes("builtin-tool-dsh-native:2"));
  await page.screenshot({
    path: info.outputPath("native-tool-list.png"),
    fullPage: true,
  });
  await page.setViewportSize({ width: 430, height: 932 });
  await expect(page.locator(".app")).toHaveCount(1);
  const mobileList = (await list.boundingBox())!;
  const mobileDetail = (await page
    .getByLabel("原生工具详情", { exact: true })
    .boundingBox())!;
  expect(mobileList.y + mobileList.height).toBeLessThan(mobileDetail.y);
  await page
    .getByRole("region", { name: "原生工具目录", exact: true })
    .evaluate((node) => node.scrollIntoView({ block: "start" }));
  await page.screenshot({
    path: info.outputPath("native-tool-list-mobile.png"),
  });
  await page.goto(
    "/?tab=components&config_tab=native&config_object=builtin-tool-codex-native%3A2",
  );
  await expect(
    list.getByRole("button", { name: /Codex Native Tools/ }),
  ).toHaveAttribute("aria-pressed", "true");
});

test("各原生工具组显示真实 Capability 和项目 Workflow 引用", async ({
  page,
}) => {
  await setup(page);
  const defaults = await domainDefaults(page);
  const managerRole = "software-development.role-team-manager:3";
  const reviewerRole = "software-development.role-reviewer:2";
  const configured = new Map<string, string>();
  for (const [driver, label, harness, model, role] of [
    ["dsh", "DSH", "dsh-multi-provider:3", "deepseek-pro", managerRole],
    ["mcode", "MCode", "mcode-managed:2", "minimax-m3", managerRole],
    [
      "opencode",
      "OpenCode",
      "opencode-managed:2",
      "deepseek-flash",
      managerRole,
    ],
    ["pi", "Pi", "pi-managed:2", "glm-5-3-flash", reviewerRole],
    ["zcode", "ZCode", "zcode-managed:3", "glm-5-3", managerRole],
  ]) {
    const tool = `builtin-tool-${driver}-native:2`;
    const name = `Native link fixture · ${label}`;
    const baseAgent = defaults.records.find(
      (row: { id: string }) => row.id === defaults.role_agent_bindings[role],
    );
    const baseCapability = defaults.records.find(
      (row: { id: string }) => row.id === baseAgent.capability_ref,
    );
    const previous = nativeToolByHarness[baseCapability.harness_ref];
    expect(previous, baseCapability.harness_ref).toBeTruthy();
    expect(baseCapability.tools).toContain(previous);
    const capability = await rpc(page, "capability.create", {
      command_id: crypto.randomUUID(),
      payload: {
        name,
        scope: "global",
        model_ref: `builtin-model-${model}:1`,
        harness_ref: `builtin-harness-${harness}`,
        role_refs: [role],
        skills: baseCapability.skills,
        spec_refs: baseCapability.spec_refs,
        tools: [
          tool,
          ...baseCapability.tools.filter((ref: string) => ref !== previous),
        ],
        data: {},
      },
    });
    const agent = await rpc(page, "agent.create", {
      command_id: crypto.randomUUID(),
      payload: {
        name: `Workflow fixture · ${label}`,
        scope: "global",
        role_ref: role,
        capability_ref: capability.id,
        data: {},
      },
    });
    configured.set(driver, agent.id);

    await page.goto(`/?tab=components&config_tab=native&config_object=${tool}`);
    const detail = page.getByLabel("原生工具详情");
    await expect(
      detail.getByRole("heading", {
        name: `${label} Native Tools`,
        exact: true,
      }),
    ).toBeVisible();
    const { users } = await rpc(page, "query.configuration_usage", {
      id: tool,
    });
    expect(users).toContainEqual(
      expect.objectContaining({
        type: "capability",
        name,
        reference: capability.id,
      }),
    );
    const link = detail.getByRole("link", { name, exact: true });
    await expect(link).toBeVisible();
    const href = new URL((await link.getAttribute("href")) ?? "", page.url());
    expect(href.searchParams.get("config_object")).toBe(capability.id);
  }

  // Without a project the workflow is orchestrated by the package's default agent,
  // so its entry stands under the native tools of that agent's harness.
  const record = (id: string) =>
    defaults.records.find((row: { id: string }) => row.id === id);
  const orchestrator = record(
    record(defaults.role_agent_bindings[managerRole]).capability_ref,
  );
  const orchestratorTool = nativeToolByHarness[orchestrator.harness_ref];
  expect(orchestratorTool, orchestrator.harness_ref).toBeTruthy();
  expect(await allUsers(page, { id: orchestratorTool })).toContainEqual(
    expect.objectContaining({
      reference: defaults.workflow_ref,
      kind: "workflow_agent",
      path: "/data/orchestrator_role_ref",
    }),
  );
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: {
      title: "Native tool reference origin",
      repository: "https://github.com/example/native-tool-references",
      mainline: "main",
    },
  });
  const scope = { project_id: project.id };
  const workspace = await rpc(page, "query.workspace", scope);
  await rpc(page, "project.configuration.update", {
    ...scope,
    target: project.id,
    expected_revision: workspace.active_project.revision,
    command_id: crypto.randomUUID(),
    payload: {
      workflow_ref: defaults.workflow_ref,
      orchestration: { mode: "agent-workflow" },
      role_agent_bindings: {
        ...defaults.role_agent_bindings,
        [managerRole]: configured.get("mcode"),
        [reviewerRole]: configured.get("pi"),
      },
    },
  });
  const manager = await allUsers(page, {
    ...scope,
    id: "builtin-tool-mcode-native:2",
  });
  expect(
    manager.filter((entry: any) => entry.kind === "workflow_agent"),
  ).toEqual([
    expect.objectContaining({
      reference: defaults.workflow_ref,
      path: "/data/orchestrator_role_ref",
    }),
  ]);
  const reviewer = await allUsers(page, {
    ...scope,
    id: "builtin-tool-pi-native:2",
  });
  expect(reviewer).toEqual(
    expect.arrayContaining([
      expect.objectContaining({
        reference: defaults.workflow_ref,
        kind: "workflow_agent",
        step: expect.any(Object),
      }),
      expect.objectContaining({
        reference: defaults.task_workflow_ref,
        kind: "workflow_agent",
        step: expect.any(Object),
      }),
    ]),
  );
  await page.goto(
    `/?tab=components&config_tab=native&config_object=builtin-tool-mcode-native:2&project_id=${project.id}`,
  );
  const detail = page.getByLabel("原生工具详情");
  await expect(
    detail.getByRole("link", { name: "Feature Development", exact: true }),
  ).toHaveAttribute("href", /workflow_id=.*workflow-feature-development/);
  await expect(
    detail.getByText("编排 Agent 使用的原生工具", { exact: true }),
  ).toBeVisible();
});

test("基础组件、Capability 与 Agent 通过精确引用组合，跨 tab 保留草稿", async ({
  page,
}) => {
  const pageErrors: string[] = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  const runtimeRequests: string[] = [];
  page.on("request", (request) => {
    if (request.method() === "POST" && request.url().endsWith("/rpc")) {
      const { method } = operationCall(request);
      if (["session.open", "conversation.send"].includes(method))
        runtimeRequests.push(method);
    }
  });
  await setup(page);
  await page.getByRole("button", { name: "基础组件", exact: true }).click();
  const name = "Browser Model " + crypto.randomUUID().slice(0, 5);
  await page.getByRole("button", { name: "新建 Model", exact: true }).click();
  await page.getByLabel("名称", { exact: true }).fill(name);
  await page
    .getByLabel("模型标识", { exact: true })
    .selectOption("fixture-model");
  await page.getByRole("button", { name: "创建 Model", exact: true }).click();
  await expect(
    page.getByRole("button", { name: new RegExp(name) }),
  ).toBeVisible();
  await page.getByRole("button", { name: "角色与代理", exact: true }).click();
  await page.getByRole("tab", { name: "Capability", exact: true }).click();
  await page
    .getByRole("button", { name: "新建 Capability", exact: true })
    .click();
  await page.getByLabel("名称", { exact: true }).fill("Unfinished capability");
  await page.getByRole("tab", { name: "Agent", exact: true }).click();
  await page.getByRole("tab", { name: "Capability", exact: true }).click();
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue(
    "Unfinished capability",
  );
  await page
    .getByLabel("Model 精确版本", { exact: true })
    .selectOption("builtin-model-gpt-6-2-sol-high:1");
  await page
    .getByLabel("Harness 精确版本", { exact: true })
    .selectOption("builtin-harness-codex-managed:2");
  await page
    .getByLabel("Tool 精确版本", { exact: true })
    .selectOption("builtin-tool-codex-native:2");
  await page
    .getByLabel("适用 Role", { exact: true })
    .selectOption("software-development.role-analyst:2");
  const capName = "Browser capability " + crypto.randomUUID().slice(0, 5);
  await page
    .getByLabel("Spec 精确版本", { exact: true })
    .selectOption(shipped("software-development.spec-stage-prd"));
  await page.getByLabel("名称", { exact: true }).fill(capName);
  await page
    .getByRole("button", { name: "创建 Capability", exact: true })
    .click();
  await expect(
    page.getByRole("button", { name: new RegExp(capName) }),
  ).toBeVisible();
  const catalog = await rpc(page, "query.configuration_index", {
    kind: "capability",
  });
  const entry = catalog.records.find((r: any) => r.name === capName);
  expect(entry).toBeTruthy();
  const {
    records: [cap],
  } = await rpc(page, "query.configuration_records", {
    refs: [entry.id],
  });
  expect(cap.spec_refs).toEqual([
    shipped("software-development.spec-stage-prd"),
  ]);
  expect(cap.role_refs).toEqual(["software-development.role-analyst:2"]);
  expect(cap.data).toEqual({});
  const mismatched = await page.request.post("/rpc", {
    data: await workbenchCall(page, "agent.create", {
      command_id: crypto.randomUUID(),
      payload: {
        name: "Mismatched browser agent",
        scope: "global",
        role_ref: "software-development.role-reviewer:2",
        capability_ref: cap.id,
        data: {},
      },
    }),
  });
  expect((await mismatched.json()).error?.message).toContain(
    "Capability 不适用于所选 Role",
  );
  await page.getByRole("tab", { name: "Agent", exact: true }).click();
  const agentName = "Browser analyst " + crypto.randomUUID().slice(0, 5);
  await page.getByRole("button", { name: "新建 Agent", exact: true }).click();
  await page.getByLabel("名称", { exact: true }).fill(agentName);
  const role = page.getByLabel("Role 精确版本", { exact: true });
  const capabilities = page.getByLabel("Capability 精确版本", { exact: true });
  await expect(capabilities.locator("option")).toHaveCount(1);
  await role.selectOption("software-development.role-analyst:2");
  await capabilities.selectOption(cap.id);
  await role.selectOption("software-development.role-reviewer:2");
  await expect(capabilities).toHaveValue("");
  await capabilities.focus();
  await expect(
    capabilities.locator("option").filter({
      hasText: /Independent Review Capability · Codex · GPT-6.2 Sol High/,
    }),
  ).toHaveCount(1);
  await expect(
    capabilities.locator("option").filter({
      hasText: /General Engineering|Requirements Analysis|Browser capability/,
    }),
  ).toHaveCount(0);
  await role.selectOption("software-development.role-analyst:2");
  await capabilities.selectOption(cap.id);
  await page.getByRole("button", { name: "创建 Agent", exact: true }).click();
  // Agents are listed under their role, which stays closed until it is opened.
  const analysts = page
    .getByRole("region", { name: "Agent 管理" })
    .locator("section.configuration-group")
    .filter({
      has: page.getByRole("button", { name: /^Requirements Analyst\b/ }),
    });
  const analystRole = analysts.getByRole("button", {
    name: /^Requirements Analyst\b/,
  });
  await expect(analystRole).toHaveAttribute("aria-expanded", "false");
  await analystRole.click();
  await expect(
    analysts.getByRole("button", {
      name: new RegExp(`${agentName} v1 · Global Custom$`),
    }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "检查 DSH 容器连接", exact: true }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "实际模型与工具验证", exact: true }),
  ).toHaveCount(0);
  expect(runtimeRequests).toEqual([]);
  expect(pageErrors).toEqual([]);
  await page.getByRole("button", { name: "编辑 Agent", exact: true }).click();
  await page.getByLabel("名称", { exact: true }).fill(agentName + " · 未保存");
  await page.reload();
  await expect(
    page.getByRole("tab", { name: "Agent", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue(
    agentName + " · 未保存",
  );
});
test("Workflow 通用步骤保存发布并恢复草稿，执行确认绑定确切输入", async ({
  page,
}, info) => {
  await setup(page);
  await page.getByRole("button", { name: "流程与规范", exact: true }).click();
  await page.getByRole("button", { name: "新建流程", exact: true }).click();
  const editor = page.getByRole("region", { name: "工作流程管理" });
  const name = "业务确认 " + crypto.randomUUID().slice(0, 6);
  await editor.getByLabel("流程名称", { exact: true }).fill(name);
  const orchestrator = editor.getByLabel("编排角色", { exact: true });
  await orchestrator.selectOption("software-development.role-team-manager:3");
  await expect(
    orchestrator.locator("option[value]:not([value=''])"),
  ).toHaveText([/Team Manager/]);
  await editor.getByRole("button", { name: "添加步骤", exact: true }).click();
  await editor.getByLabel("步骤名称", { exact: true }).fill("确认调查范围");
  await editor.getByLabel("执行方式", { exact: true }).selectOption("control");
  await editor.getByLabel("完成确认", { exact: true }).selectOption("human");
  await expect(editor.getByLabel("标准动作", { exact: true })).toHaveCount(0);
  await editor.getByRole("button", { name: "保存草稿", exact: true }).click();
  await expect(
    editor.getByRole("status").filter({ hasText: /已保存|已发布|校验通过/ }),
  ).toHaveText(/草稿已保存/);
  await editor
    .getByLabel("步骤名称", { exact: true })
    .fill("确认范围 · 本地草稿");
  await page.reload();
  await expect(editor.getByLabel("步骤名称", { exact: true })).toHaveValue(
    "确认范围 · 本地草稿",
  );
  await editor.getByRole("button", { name: "校验流程", exact: true }).click();
  await expect(
    editor.getByRole("status").filter({ hasText: /已保存|已发布|校验通过/ }),
  ).toHaveText(/校验通过/);
  await editor.getByRole("button", { name: "发布流程", exact: true }).click();
  await expect(
    editor.getByRole("status").filter({ hasText: /已保存|已发布|校验通过/ }),
  ).toHaveText(/流程已发布/);
  await page.reload();
  const workflows = await rpc(page, "query.workflows", { limit: 100 });
  const workflow = workflows.records.find(
    (r: any) => r.type === "workflow" && r.name === name,
  );
  expect(workflow.data.schema_version).toBe(6);
  expect(workflow.data.orchestrator_role_ref).toBe(
    "software-development.role-team-manager:3",
  );
  expect(workflow.data.steps[0].executor.type).toBe("control");
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "浏览器执行闭环" },
  });
  const instance = await rpc(page, "workflow.start", {
    project_id: project.id,
    command_id: crypto.randomUUID(),
    target: project.id,
    expected_revision: (
      await rpc(page, "query.workspace", { project_id: project.id })
    ).active_project.revision,
    payload: {
      workflow_ref: workflow.id,
      role_agent_bindings: {},
      orchestration: { mode: "manual" },
    },
  });
  await page.goto(`/?tab=execution&detail=overview&project_id=${project.id}`);
  const executionView = page.getByRole("region", {
    name: "当前工作流",
    exact: true,
  });
  await executionView.locator(".workflow-step-toggle").first().click();
  await expect(
    page.getByRole("button", { name: /确认范围 · 本地草稿/ }).first(),
  ).toBeVisible();
  await executionView
    .getByRole("button", { name: "执行步骤", exact: true })
    .click();
  await expect
    .poll(async () => {
      const result = await rpc(page, "query.workflow_instance", {
        project_id: project.id,
        id: instance.id,
        view: "status",
      });
      return result.runtime.steps[0].status;
    })
    .toBe("waiting_confirmation");
  const { record: row, runtime } = await rpc(page, "query.workflow_instance", {
    project_id: project.id,
    id: instance.id,
  });
  const step = runtime.steps[0];
  await rpc(page, "workflow.step.confirm", {
    project_id: project.id,
    command_id: crypto.randomUUID(),
    target: row.id,
    expected_revision: row.revision,
    payload: {
      plan_revision_id: runtime.active_plan_revision_id,
      control_version: runtime.control_version,
      step: step.step,
      execution_id: step.id,
      input_digest: step.input_digest,
      outputs: step.outputs,
    },
  });
  await page.reload();
  const execution = page.getByRole("region", {
    name: "当前工作流",
    exact: true,
  });
  await execution
    .getByRole("button", { name: "接纳此版本", exact: true })
    .click();
  await execution
    .getByRole("button", { name: "完成流程", exact: true })
    .click();
  await expect
    .poll(async () => {
      const result = await rpc(page, "query.workflow_instance", {
        project_id: project.id,
        id: instance.id,
      });
      return result.record.data.status;
    })
    .toBe("completed");
  await page.screenshot({
    path: info.outputPath("configured-workflow.png"),
    fullPage: true,
  });
});

test("规范与基础组件 Markdown 默认预览，源码修改后保存与重载不丢失", async ({
  page,
}) => {
  await setup(page);
  const body =
    '## Markdown 内容\n\n检查 **真实来源** 与 `revision`。\n\n- 保留换行\n- 保留列表\n\n| 字段 | 含义 |\n| --- | --- |\n| SHA | 代码修订 |\n\n```json\n{"source": "actual"}\n```';
  for (const [nav, kind] of [
    ["流程与规范", "Spec"],
    ["基础组件", "Skills"],
  ]) {
    await page.getByRole("button", { name: nav, exact: true }).click();
    await page.getByRole("tab", { name: kind, exact: true }).click();
    const resourceKind = kind === "Skills" ? "Skill" : kind;
    await page
      .getByRole("button", { name: `新建 ${resourceKind}`, exact: true })
      .click();
    const field = page.getByRole("group", {
      name: "正文",
      exact: true,
    });
    await expect(field.getByRole("textbox")).toHaveCount(0);
    await page
      .getByLabel("名称", { exact: true })
      .fill(`${kind} Markdown ` + crypto.randomUUID().slice(0, 6));
    await field.getByRole("button", { name: "正文", exact: true }).click();
    await field.getByRole("textbox", { name: "正文", exact: true }).fill(body);
    await field
      .getByRole("textbox", { name: "正文", exact: true })
      .press("Tab");
    await expect(field.getByRole("textbox")).toHaveCount(0);
    await expect(
      page.getByRole("button", { name: /编辑.*源码|预览正文/ }),
    ).toHaveCount(0);
    await expect(
      field.getByRole("heading", { name: "Markdown 内容", level: 2 }),
    ).toBeVisible();
    await expect(field.locator("strong")).toHaveText("真实来源");
    await expect(field.getByRole("table")).toBeVisible();
    await expect(field.locator("pre code")).toHaveText('{"source": "actual"}');

    await page
      .getByRole("button", { name: `创建 ${resourceKind}`, exact: true })
      .click();
    await expect(page.getByRole("status")).toHaveText(/已保存/);
    await page.reload();
    await expect(
      field.getByRole("heading", { name: "Markdown 内容", level: 2 }),
    ).toBeVisible();
    await expect(field.getByRole("textbox")).toHaveCount(0);
    await page
      .getByRole("button", { name: `编辑 ${resourceKind}`, exact: true })
      .click();
    await field.getByRole("button", { name: "正文", exact: true }).click();
    await expect(
      field.getByRole("textbox", { name: "正文", exact: true }),
    ).toHaveValue(body);
    await page.getByLabel("名称", { exact: true }).click();
    await expect(field.getByRole("textbox")).toHaveCount(0);
    await expect(field.getByRole("table")).toBeVisible();
  }
});

test("阶段 Role 可继承，任务指令与子流程调用是独立配置", async ({ page }) => {
  await setup(page);
  const child = await rpc(page, "workflow.create", {
    command_id: crypto.randomUUID(),
    payload: {
      name: "可复用确认 " + crypto.randomUUID().slice(0, 6),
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
  const published = await rpc(page, "workflow.publish", {
    command_id: crypto.randomUUID(),
    target: child.id,
    expected_revision: child.revision,
    payload: {},
  });
  await page.getByRole("button", { name: "流程与规范", exact: true }).click();
  await page.getByRole("button", { name: "新建流程", exact: true }).click();
  const editor = page.getByRole("region", { name: "工作流程管理" });
  const name = "继承与组合 " + crypto.randomUUID().slice(0, 6);
  await editor.getByLabel("流程名称", { exact: true }).fill(name);
  await editor.getByRole("button", { name: "工作", exact: true }).click();
  await editor
    .getByLabel("阶段默认 Role", { exact: true })
    .selectOption("software-development.role-analyst:2");
  await editor.getByRole("button", { name: "添加步骤", exact: true }).click();
  await editor.getByLabel("步骤名称", { exact: true }).fill("调查上下文");
  await editor
    .getByRole("group", { name: "任务指令", exact: true })
    .getByRole("button", { name: "任务指令", exact: true })
    .click();
  await editor
    .getByRole("textbox", { name: "任务指令", exact: true })
    .fill("## 目标\n\n按所加载的 Skill 调查给定材料。");
  await editor.getByLabel("步骤名称", { exact: true }).click();
  await editor
    .getByRole("button", { name: "折叠阶段：工作", exact: true })
    .click();
  await expect(editor.getByRole("button", { name: /^调查上下文/ })).toHaveCount(
    0,
  );
  await editor
    .getByRole("button", { name: "展开阶段：工作", exact: true })
    .click();
  await editor.getByRole("button", { name: /^调查上下文/ }).click();
  await editor
    .getByRole("button", { name: "添加子流程调用", exact: true })
    .click();
  await editor
    .getByLabel("调用子流程", { exact: true })
    .selectOption(published.id);
  await expect(editor.getByLabel("任务指令", { exact: true })).toHaveCount(0);
  await editor.getByRole("button", { name: "发布流程", exact: true }).click();
  await expect(
    editor.getByRole("status").filter({ hasText: /已保存|已发布|校验通过/ }),
  ).toHaveText(/流程已发布/);
  const records = await rpc(page, "query.workflows", { limit: 100 });
  const workflow = records.records.find(
    (r: any) => r.type === "workflow" && r.name === name,
  );
  const preview = await rpc(page, "query.workflow_task_preview", {
    id: workflow.id,
    step: workflow.data.steps[0].key,
  });
  expect(preview.task.task_instructions).toContain("按所加载的 Skill");
  expect(workflow.data.stages[0].default_role_ref).toBe(
    "software-development.role-analyst:2",
  );
  expect(workflow.data.steps[1].executor.workflow_ref).toBe(published.id);
  await page.reload();
  await expect(editor.getByLabel("流程名称", { exact: true })).toHaveValue(
    name,
  );
});

test("项目默认绑定保存后按所选 Standard 冻结 Feature 执行配置", async ({
  page,
}) => {
  await setup(page);
  const p = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "Configuration RPC fixture" },
  });
  let workspace = await rpc(page, "query.workspace", { project_id: p.id });
  expect(workspace.configuration_ready).toBe(false);
  const defaults = await domainDefaults(page);
  const config = await rpc(page, "project.configuration.update", {
    project_id: p.id,
    command_id: crypto.randomUUID(),
    target: p.id,
    expected_revision: workspace.active_project.revision,
    payload: {
      standard_ref: defaults.standard_ref,
      role_agent_bindings: defaults.role_agent_bindings,
      test_configuration: {
        language: "JavaScript protocol fixture",
        independent_runner: "node_test",
        regression: {
          runner: "node_test",
          files: ["tests/fixture.test.mjs"],
          image: "sha256:" + "a".repeat(64),
          timeout_seconds: 30,
        },
      },
    },
  });
  expect(config.data.schema_version).toBe(4);
  expect(config.data.standard_ref).toBe(defaults.standard_ref);
  workspace = await rpc(page, "query.workspace", { project_id: p.id });
  expect(workspace.configuration_ready).toBe(true);
  const active = await rpc(page, "query.domain.active", {});
  const featureId = crypto.randomUUID();
  const f = await rpc(page, "domain.entity.put", {
    epoch: active.epoch,
    project_id: p.id,
    entity_id: featureId,
    type_ref: "software-development.feature:1",
    command_id: crypto.randomUUID(),
    expected_revision: 0,
    data: { title: "Frozen configuration" },
    relations: {},
  });
  const run = await rpc(page, "domain.workflow.start", {
    epoch: active.epoch,
    project_id: p.id,
    entity_id: f.id,
    expected_revision: f.revision,
    workflow_ref: defaults.workflow_ref,
    command_id: crypto.randomUUID(),
    mode: "rust",
    inputs: {},
  });
  const lock = (
    await rpc(page, "query.work_configuration", {
      project_id: p.id,
      owner_id: f.id,
    })
  ).configuration;
  expect(lock.data.schema_version).toBe(1);
  expect(lock.data.role_agent_bindings).toEqual(defaults.role_agent_bindings);
  const full = await rpc(page, "query.workflow_instance", {
    project_id: p.id,
    id: run.execution_id,
  });
  expect(full.record.data.schema_version).toBe(6);
  expect(full.runtime.plan.standard_ref).toBe(defaults.standard_ref);
  expect(full.plan.steps.every((s: any) => s.executor && !s.action)).toBe(true);
  await page.route("**/rpc", async (route) => {
    if (
      !["query.workspace", "query.ui_bootstrap"].includes(
        operationCall(route.request()).method,
      )
    )
      return route.fallback();
    const response = await route.fetch();
    const value = await response.json();
    if (value.result?.active_project?.id === p.id)
      value.result.active_project.workspace_definition = {
        repository: "fixture/layout",
        path: "/tmp/devdesk-layout-fixture",
        mainline: "main",
      };
    await route.fulfill({ response, json: value });
  });
  await page.goto(`/?tab=projects&project_id=${p.id}`);
  const bindings = page.getByRole("group", {
    name: "流程所需 Role → Agent",
    exact: true,
  });
  await expect(bindings.getByRole("combobox")).toHaveCount(6);
  await bindings.screenshot({ path: "/tmp/devdesk-role-binding-rows.png" });
  const geometry = await bindings
    .locator(":scope > label")
    .evaluateAll((rows) =>
      rows.map((row) => {
        const label = row
          .querySelector(".configuration-field-title")!
          .getBoundingClientRect();
        const select = row.querySelector("select")!.getBoundingClientRect();
        return {
          labelLeft: label.x,
          labelBottom: label.bottom,
          selectLeft: select.x,
          top: select.top,
          bottom: select.bottom,
        };
      }),
    );
  for (let i = 0; i < geometry.length; i++) {
    expect(geometry[i].top).toBeGreaterThan(geometry[i].labelBottom);
    expect(
      Math.abs(geometry[i].selectLeft - geometry[i].labelLeft),
    ).toBeLessThan(1);
    if (i && geometry[i].top === geometry[i - 1].top)
      expect(geometry[i].selectLeft).toBeGreaterThan(
        geometry[i - 1].selectLeft,
      );
    else if (i) expect(geometry[i].top).toBeGreaterThan(geometry[i - 1].bottom);
  }
  expect(new Set(geometry.map((row) => row.top)).size).toBeLessThan(
    geometry.length,
  );
  await page.unrouteAll({ behavior: "wait" });
});

test("配置页面保持 Tab 顺序，当前链接定位且 Tools 调用记录位于历史", async ({
  page,
}, info) => {
  await setup(page);
  const sidebar = page.getByRole("navigation");
  await expect(
    sidebar.getByRole("button", { name: "工作流程", exact: true }),
  ).toHaveCount(0);
  await expect(
    sidebar.getByRole("button", { name: "规范", exact: true }),
  ).toHaveCount(0);
  await expect(
    sidebar.getByRole("button", { name: "工具与技能接入", exact: true }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "流程与规范", exact: true }).click();
  await expect(
    page.getByRole("tablist", { name: "配置类别" }).getByRole("tab"),
  ).toHaveText(["Workflow", "Delivery", "Spec", "Standard"]);
  await page.getByRole("tab", { name: "Workflow", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "新建流程", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "基础组件", exact: true }).click();
  await expect(
    page.getByRole("tablist", { name: "配置类别" }).getByRole("tab"),
  ).toHaveText([
    "Model",
    "Harness",
    "Sandbox",
    "Permission",
    "MCP",
    "Skills",
    "Tools",
    "Harness Tools",
    "Internal Tools",
    "Extended Tools",
  ]);
  await page.getByRole("tab", { name: "Tools", exact: true }).click();
  await expect(
    page.getByRole("region", { name: "HTTP API 接入管理", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("tab", { name: "调用记录", exact: true }),
  ).toHaveCount(0);
  await page.screenshot({
    path: info.outputPath("combined-foundations.png"),
    fullPage: true,
  });
  await page.goto("/?tab=workflows&config_tab=standard");
  await expect(
    page.getByRole("tab", { name: "Standard", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(page).toHaveURL(/tab=workflows/);
  await page.goto("/?tab=components&config_tab=mcp");
  await expect(
    page.getByRole("tab", { name: "MCP", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(page).toHaveURL(/tab=components/);
  const { id: projectId } = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "历史链接项目" },
  });
  // An older link opens the shared page on the project it names.
  await page.goto(
    `/?tab=history&history_scope=tools&project_id=${encodeURIComponent(projectId)}`,
  );
  const historyScope = page.getByLabel("历史范围", { exact: true });
  await expect(page).toHaveURL(/view=history/);
  await expect(historyScope).toHaveValue(projectId);
  await expect(historyScope.locator("option")).toHaveText([
    "Global",
    "SD · 历史链接项目",
  ]);
  await expect(page.getByLabel("调用记录归属", { exact: true })).toHaveCount(0);
  await historyScope.selectOption({ label: "Global" });
  await expect(page.getByRole("region", { name: "历史记录" })).toBeVisible();
  await expect(page).not.toHaveURL(/history_project=/);
  await page.reload();
  await expect(historyScope.locator("option")).toHaveCount(2);
  await expect(historyScope).toHaveValue("");
  await expect(
    page
      .getByRole("region", { name: "历史记录", exact: true })
      .getByRole("heading", { name: "历史记录", exact: true }),
  ).toBeVisible();
});

test("Delivery 定义和输入输出端口保存后保留精确修订", async ({
  page,
}, info) => {
  await setup(page);
  await page.getByRole("button", { name: "流程与规范", exact: true }).click();
  await page.getByRole("tab", { name: "Delivery", exact: true }).click();
  const name = "风险材料 " + crypto.randomUUID().slice(0, 6);
  await page
    .getByRole("button", { name: "新建 Delivery", exact: true })
    .click();
  await page.getByLabel("名称", { exact: true }).fill(name);
  const specification = await rpc(page, "spec.create", {
    command_id: crypto.randomUUID(),
    payload: {
      name: name + " 规范",
      data: {
        schema_version: 3,
        body: "风险材料和真实来源。",
        checks: [
          {
            key: "source",
            name: "来源",
            instructions: "核对风险材料和真实来源。",
          },
        ],
      },
    },
  });
  await page.reload();
  await page.getByLabel("名称", { exact: true }).fill(name);
  await page
    .getByLabel("内容规范", { exact: true })
    .selectOption([specification.id]);
  await page.getByLabel("交付物格式", { exact: true }).selectOption("json");
  await page.getByLabel("校验结构化内容", { exact: true }).check();
  await expect(page.getByLabel("内容 JSON Schema")).toHaveValue(/"object"/);
  const sample = page.getByText("检查内容样本", { exact: true });
  await sample.click();
  await page.getByLabel("自检内容编码", { exact: true }).selectOption("json");
  const sampleContent = page.getByLabel("待检查内容", { exact: true });
  const runSample = page.getByRole("button", { name: "运行结构自检" });
  await sampleContent.fill("[]");
  await runSample.click();
  await expect(page.getByRole("status")).toContainText("结构检查未通过");
  await sampleContent.fill("{}");
  await runSample.click();
  await expect(page.getByRole("status")).toContainText("结构检查通过");
  await sample.click();
  await page
    .getByRole("button", { name: "创建 Delivery", exact: true })
    .click();
  await expect(page.getByRole("status")).toHaveText(/新修订已保存/);
  const types = await rpc(page, "query.configurations", {
    kind: "delivery_type",
    limit: 100,
  });
  const delivery = types.records.find((r: any) => r.name === name);
  expect(delivery.spec_refs).toEqual([specification.id]);
  expect(delivery.data.body).toBeUndefined();
  expect(delivery.data.content_schema).toEqual({ type: "object" });
  await page.getByRole("tab", { name: "Workflow", exact: true }).click();
  await page.getByRole("button", { name: "新建流程", exact: true }).click();
  const editor = page.getByRole("region", { name: "工作流程管理" });
  await editor.getByLabel("流程名称", { exact: true }).fill(name + " 流程");
  await editor.getByRole("button", { name: "添加步骤", exact: true }).click();
  await editor.getByLabel("步骤名称", { exact: true }).fill("产生材料");
  await editor
    .getByLabel("执行 Role（留空继承阶段）", { exact: true })
    .selectOption("software-development.role-analyst:2");
  await editor
    .getByRole("group", { name: "任务指令", exact: true })
    .getByRole("button", { name: "任务指令", exact: true })
    .click();
  await editor
    .getByRole("textbox", { name: "任务指令", exact: true })
    .fill("提交输入材料中的风险。");
  await editor.getByLabel("步骤名称", { exact: true }).click();
  await editor.getByRole("button", { name: "添加输出", exact: true }).click();
  await editor.getByLabel("输出名称", { exact: true }).fill("risks");
  await editor.getByLabel("步骤名称", { exact: true }).click();
  await editor
    .getByLabel("交付类型 · risks", { exact: true })
    .selectOption(delivery.id);
  await expect(
    editor.locator('[id="workflow-port:output:risks"] > summary > span'),
  ).toHaveText([`输出：${name}`, `类型：${name} v1`]);
  await editor.getByRole("button", { name: "添加步骤", exact: true }).click();
  await editor.getByLabel("步骤名称", { exact: true }).fill("确认材料");
  await editor.getByLabel("执行方式", { exact: true }).selectOption("control");
  await editor.getByRole("button", { name: "添加输入", exact: true }).click();
  const option = await editor
    .getByLabel("材料来源 · input_1", { exact: true })
    .locator("option")
    .last()
    .getAttribute("value");
  await editor
    .getByLabel("材料来源 · input_1", { exact: true })
    .selectOption(option!);
  const inputRow = editor.locator('[id="workflow-port:input:input_1"]');
  await expect(inputRow.locator("summary > span")).toHaveText([
    `输入：${name}`,
    `类型：${name} v1`,
  ]);
  await editor.getByRole("button", { name: "发布流程", exact: true }).click();
  await expect(
    editor.getByRole("status").filter({ hasText: /已保存|已发布|校验通过/ }),
  ).toHaveText(/流程已发布/);
  const catalog = await rpc(page, "query.workflows", { limit: 100 });
  const saved = catalog.records.find(
    (r: any) => r.type === "workflow" && r.name === name + " 流程",
  );
  const [producer, consumer] = saved.data.steps;
  expect(producer.outputs.risks.delivery_ref).toBe(delivery.id);
  expect(consumer.inputs.input_1.source).toEqual({
    step: producer.key,
    port: "risks",
    pointer: "",
  });
  expect(consumer.dependencies).toContain(producer.key);
  await rpc(page, "delivery_type.revise", {
    command_id: crypto.randomUUID(),
    target: delivery.id,
    expected_revision: delivery.revision,
    payload: {
      name: `${name} 更新版`,
      spec_refs: delivery.spec_refs,
      data: delivery.data,
    },
  });
  await page.reload();
  await editor
    .getByRole("button", { name: "展开阶段：工作", exact: true })
    .click();
  await editor.getByRole("button", { name: /^产生材料/ }).click();
  const outputRow = editor.locator('[id="workflow-port:output:risks"]');
  await expect(outputRow.locator("summary > span")).toHaveText([
    `输出：${name}`,
    `类型：${name} v1`,
  ]);
  await expect(outputRow.getByLabel("输出名称", { exact: true })).toBeHidden();
  await editor.getByRole("button", { name: /^确认材料/ }).click();
  await expect(inputRow.locator("summary > span")).toHaveText([
    `输入：${name}`,
    `类型：${name} v1`,
  ]);
  await expect(
    inputRow.getByLabel("材料来源 · input_1", { exact: true }),
  ).toBeHidden();
  await inputRow.locator("summary").press("Enter");
  await expect(
    inputRow.getByLabel("材料来源 · input_1", { exact: true }),
  ).toHaveValue(`${producer.key}:risks`);
  await page.screenshot({
    path: info.outputPath("delivery-reference.png"),
    fullPage: true,
  });
});

test("配置选择器可主动采用未选过的历史中间修订", async ({ page }) => {
  await setup(page);
  const identity = "history-skill-" + crypto.randomUUID();
  for (let revision = 1; revision <= 3; revision++) {
    const source = {
      type: "skill",
      identity,
      revision,
      name: "History skill",
      scope: "global",
      data: { body: `method ${revision}`, rules: [] },
    };
    const changeset = {
      operations: [
        revision === 1
          ? { type: "create", source }
          : {
              type: "revise",
              base_ref: `${identity}:${revision - 1}`,
              expected_revision: 1,
              source,
            },
      ],
    };
    const preview = await rpc(page, "configuration.change.preview", {
      changeset,
    });
    await rpc(page, "configuration.change.apply", {
      command_id: crypto.randomUUID(),
      payload: { changeset, preview_hash: preview.preview_hash },
    });
  }
  await page.getByRole("button", { name: "角色与代理", exact: true }).click();
  await page.getByRole("tab", { name: "Capability", exact: true }).click();
  await page
    .getByRole("button", { name: "编辑 Capability", exact: true })
    .click();
  const skills = page.getByLabel("Skill 精确版本", { exact: true });
  await skills.focus();
  await expect(skills.locator(`option[value^="${identity}:"]`)).toHaveCount(3);
  await skills.selectOption(`${identity}:2`);
  await expect(skills).toHaveValues([`${identity}:2`]);
});
