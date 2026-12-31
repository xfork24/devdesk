import { shipped } from "../support/shipped";
import { operationCall } from "../support/service-operation";
import { expect, type Locator } from "@playwright/test";
import { test } from "./fixtures";
import { rpc, workbenchCall } from "../support/domain";
import { currentRevision, revisionOf, sharedCatalog } from "./catalog";
import { useMockCodexCatalog } from "../support/model-catalog";
import { openAgentRoles } from "../support/workbench-nav";

useMockCodexCatalog();

const architect = {
  agent: shipped("software-development.agent-glm-architect"),
  agentName: "Software Architect · DSH · GLM 5.3",
  role: "software-development.role-architect:2",
  capability: shipped("software-development.capability-architect-glm-dsh"),
  capabilityName: "Software Design Capability · DSH · GLM 5.3",
};

test.describe("包内旧链接打开的角色目录", () => {
  test.use({ forceDomainIframe: true });

  test("在项目中保存领域包 Role 的新修订", async ({ page }) => {
    await page.goto("/?domain=software-development");
    const project = await rpc(page, "project.create", {
      command_id: crypto.randomUUID(),
      payload: { title: "包内 Role 编辑项目" },
    });
    const target = "software-development.role-analyst:2";
    await page.goto(
      `/?${new URLSearchParams({
        tab: "actors",
        config_tab: "role",
        project_id: project.id,
      })}`,
    );
    // The roles are on the shared page, scoped to the project the link named.
    await expect(page).toHaveURL(new RegExp(`catalog_project=${project.id}`));
    await page.getByRole("button", { name: /^Requirements Analyst\b/ }).click();
    const name = page.getByLabel("Role 名称", { exact: true });
    await expect(name).toHaveValue("Requirements Analyst");
    await page.getByRole("button", { name: "编辑 Role", exact: true }).click();
    await name.fill("Requirements Analyst browser revision");
    const response = page.waitForResponse(
      (reply) =>
        reply.url().endsWith("/rpc") &&
        operationCall(reply.request())?.method === "role.revise",
    );
    await page
      .getByRole("button", { name: "保存 Role 新版本", exact: true })
      .click();
    const saved = await (await response).json();
    expect(saved.error, JSON.stringify(saved.error)).toBeUndefined();
    const { records } = await rpc(page, "query.configuration_records", {
      project_id: project.id,
      refs: [target, saved.result.id],
    });
    expect(records.map((row: { name: string }) => row.name)).toEqual([
      "Requirements Analyst",
      "Requirements Analyst browser revision",
    ]);
  });
});

test.describe("隔离的 Feature 页面", () => {
  test.use({ forceDomainIframe: true });

  test("可查询当前 Feature 的归档缓存状态", async ({ page }) => {
    await page.goto("/?domain=software-development");
    const project = await rpc(page, "project.create", {
      command_id: crypto.randomUUID(),
      payload: { title: "归档缓存项目" },
    });
    const { epoch } = await rpc(page, "query.domain.active");
    const feature = await rpc(page, "domain.entity.put", {
      epoch,
      project_id: project.id,
      entity_id: crypto.randomUUID(),
      type_ref: "software-development.feature:1",
      command_id: crypto.randomUUID(),
      expected_revision: 0,
      data: { title: "归档缓存 Feature" },
      relations: {},
    });
    const response = page.waitForResponse(
      (reply) =>
        reply.url().endsWith("/rpc") &&
        operationCall(reply.request())?.method === "query.archived_work_cache",
    );
    await page.goto(
      `/?${new URLSearchParams({ project_id: project.id, feature_id: feature.id })}`,
    );
    await expect(page.locator("iframe.domain-sandbox-frame")).toBeVisible();
    const cache = await (await response).json();
    expect(cache.error, JSON.stringify(cache.error)).toBeUndefined();
    expect(cache.result).toEqual({ state: "not_required" });
  });
});

for (const phase of ["目录", "详情"] as const) {
  test(`切换 Skill 导入时${phase}尚未载入，保留导入草稿并允许手动选择`, async ({
    page,
  }) => {
    let release!: () => void;
    const pending = new Promise<void>((resolve) => (release = resolve));
    let loading = false;
    const method =
      phase === "目录"
        ? "query.configuration_index"
        : "query.configuration_records";
    await page.route("**/rpc", async (route) => {
      if (operationCall(route.request()).method !== method)
        return route.fallback();
      loading = true;
      await pending;
      await route.fallback();
    });
    try {
      await page.goto("/?tab=components&config_tab=skills");
      await expect.poll(() => loading).toBe(true);
      const cancelled =
        phase === "详情"
          ? page.waitForEvent("requestfailed", {
              predicate: (request) =>
                request.url().endsWith("/rpc") &&
                operationCall(request).method === "query.configuration_records",
              timeout: 15000,
            })
          : Promise.resolve();
      await page
        .getByRole("region", { name: "Skill 管理", exact: true })
        .getByRole("button", { name: "导入 Skill 包", exact: true })
        .click();
      const importer = page.getByRole("region", { name: "Skill 包导入" });
      await importer.getByLabel("导入 Skill 名称").fill("保留导入草稿");
      await cancelled;
      release();
      await page.unrouteAll({ behavior: "wait" });
      await expect(importer).toBeVisible();
      await expect(importer.getByLabel("导入 Skill 名称")).toHaveValue(
        "保留导入草稿",
      );
      const entry = page
        .locator(".configuration-list button:has(strong)")
        .first();
      await entry.click();
      await expect(entry).toHaveAttribute("aria-pressed", "true");
      await expect(importer).not.toBeVisible();
    } finally {
      release();
      await page.unrouteAll({ behavior: "wait" });
    }
  });
}

test("旧 Sandbox 详情先于最新目录恢复时保留编辑器和未保存草稿", async ({
  page,
}) => {
  const original = "builtin-sandbox-docker:4";
  await page.goto(
    `/?tab=components&config_tab=sandbox&config_object=${encodeURIComponent(original)}`,
  );
  const editor = page.getByRole("region", {
    name: "Sandbox 管理",
    exact: true,
  });
  const selected = editor.getByLabel("Sandbox", { exact: true });
  await expect(selected).toHaveValue(original);
  await editor
    .getByRole("button", { name: "编辑 Sandbox", exact: true })
    .click();
  await editor.getByLabel("名称", { exact: true }).fill("未保存的旧版本草稿");
  const record = await page.request.post("/rpc", {
    data: await workbenchCall(
      page,
      "query.configuration_records",
      { refs: [original] },
      1,
    ),
  });
  const source = (await record.json()).result.records[0];
  const response = await page.request.post("/rpc", {
    data: await workbenchCall(
      page,
      "sandbox.revise",
      {
        command_id: crypto.randomUUID(),
        target: original,
        expected_revision: source.revision,
        payload: {
          name: "Sandbox 后继目录条目",
          scope: "global",
          data: {
            provider: "docker",
            runtime_version: "1",
            enforcement: "docker-worker/v1",
            platforms: ["linux/x86_64", "linux/aarch64"],
          },
        },
      },
      1,
    ),
  });
  expect((await response.json()).error).toBeUndefined();

  let release!: () => void;
  const pending = new Promise<void>((resolve) => (release = resolve));
  await page.route("**/rpc", async (route) => {
    if (operationCall(route.request()).method !== "query.model_providers")
      return route.fallback();
    await pending;
    await route.fallback();
  });
  let restored;
  try {
    await page.reload();
    await expect(selected).toHaveValue(original);
    restored = await selected.elementHandle();
  } finally {
    release();
  }
  await expect(
    editor.getByRole("button", { name: /Sandbox 后继目录条目/ }),
  ).toBeVisible();
  await expect(selected).toHaveValue(original);
  expect(await restored!.evaluate((node) => node.isConnected)).toBe(true);
  await expect(editor.getByLabel("名称", { exact: true })).toHaveValue(
    "未保存的旧版本草稿",
  );
});

test("目录读取晚于 Role 详情时保留已加载的职责正文", async ({ page }) => {
  await page.addInitScript((architect) => {
    localStorage.setItem(
      "core:devdesk:source-flat-v1:resource:global:agent",
      JSON.stringify({
        version: 2,
        value: {
          selected: architect.agent,
          name: architect.agentName,
          scope: "global",
          data: {
            role_ref: architect.role,
            capability_ref: architect.capability,
          },
        },
      }),
    );
  }, architect);
  let release!: () => void;
  const pending = new Promise<void>((resolve) => (release = resolve));
  await page.route("**/rpc", async (route) => {
    if (operationCall(route.request()).method !== "query.model_providers")
      return route.fallback();
    await pending;
    await route.fallback();
  });
  const role = page.locator(".actor-role-summary");
  try {
    await page.goto(
      `/?tab=actors&config_tab=agent&config_object=${encodeURIComponent(architect.agent)}`,
    );
    await expect(
      role.getByRole("heading", { name: "核心职责", exact: true }),
    ).toBeVisible();
  } finally {
    release();
  }
  await expect(
    page.locator(".configuration-list button:has(strong)").first(),
  ).toBeVisible();
  await expect(
    role.getByRole("heading", { name: "核心职责", exact: true }),
  ).toBeVisible();
});

async function expectUniformRows(container: Locator) {
  const rows = await container.evaluate((node) => {
    const rows: { top: number; bottom: number }[] = [];
    for (const child of Array.from(node.children)) {
      const rect = child.getBoundingClientRect();
      if (!rect.height || !rect.width) continue;
      const row = rows.at(-1);
      if (row && Math.abs(row.top - rect.top) < 1)
        row.bottom = Math.max(row.bottom, rect.bottom);
      else rows.push({ top: rect.top, bottom: rect.bottom });
    }
    return rows;
  });
  expect(rows.length).toBeGreaterThan(1);
  for (let i = 1; i < rows.length; i++)
    expect(Math.abs(rows[i].top - rows[i - 1].bottom - 10)).toBeLessThan(1);
}

test("Role、Capability 与 Agent 的内容区块和段落间距统一为 10px", async ({
  page,
}, info) => {
  for (const width of [1440, 430]) {
    await page.setViewportSize({ width, height: 1000 });
    for (const [kind, reference, name] of [
      ["agent", architect.agent, architect.agentName],
      ["role", architect.role, "Software Architect"],
      ["capability", architect.capability, architect.capabilityName],
    ]) {
      await page.goto(
        `/?tab=actors&config_tab=${kind}&config_object=${encodeURIComponent(reference)}`,
      );
      await expect(
        page.getByLabel(kind === "role" ? "Role 名称" : "名称", {
          exact: true,
        }),
      ).toHaveValue(name);
      const form = page.locator("form.actor-configuration-form");
      if (kind === "capability") {
        await expect(
          form
            .getByLabel("Harness 精确版本", { exact: true })
            .locator("option:checked"),
        ).toHaveText(/^DeepSeek Harness · v\d+$/);
        await expect(
          form
            .getByRole("list", { name: "Tool 精确版本", exact: true })
            .getByRole("listitem")
            .first(),
        ).toHaveText(/^DSH Native Tools · v\d+/);
      }
      if (kind !== "capability")
        await expect(
          form.getByRole("heading", { name: "核心职责", exact: true }),
        ).toBeVisible();
      await expectUniformRows(
        kind === "role" ? form : form.locator(":scope > .form-grid"),
      );
      if (kind !== "role") await expectUniformRows(form);
      for (const preview of await form.locator(".markdown-preview").all())
        await expectUniformRows(preview);
      if (kind === "agent")
        await expectUniformRows(form.locator(".actor-role-summary"));
      await form.evaluate((node) => node.scrollIntoView({ block: "start" }));
      await page.screenshot({
        path: info.outputPath(`${kind}-spacing-${width}.png`),
      });
    }
  }
});

test("配置目录按名称排序，Workflow 默认停留在列表", async ({ page }, info) => {
  const tabs = [
    ["components", "model"],
    ["components", "harness"],
    ["components", "sandbox"],
    ["components", "skills"],
    ["components", "native"],
    ["actors", "role"],
    ["actors", "capability"],
    ["actors", "agent"],
    ["workflows", "delivery_type"],
    ["workflows", "spec"],
  ];
  const names = new Intl.Collator("zh-CN", { sensitivity: "base" });
  for (const [pageTab, tab] of tabs) {
    await page.goto(`/?tab=${pageTab}&config_tab=${tab}`);
    const list = page.locator(".configuration-list").first();
    if (tab === "agent") {
      // Agents are listed under their role; every role starts closed.
      const roles = list.locator(".configuration-group-toggle");
      await expect(roles.first()).toBeVisible();
      await expect(list.locator('[aria-expanded="true"]')).toHaveCount(0);
      const roleNames = await roles.locator("strong").allTextContents();
      expect(roleNames).toEqual([...roleNames].sort(names.compare));
    }
    const items =
      tab === "agent"
        ? await openAgentRoles(list)
        : list.locator("button:has(strong)");
    await expect(items.first()).toBeVisible();
    await expect(items.first()).toHaveAttribute("aria-pressed", "true");
    const groups =
      tab === "agent"
        ? await list.locator(".configuration-group").all()
        : [list];
    for (const group of groups) {
      const labels = await items
        .and(group.locator("button"))
        .locator("strong")
        .allTextContents();
      expect(labels.length).toBeGreaterThan(0);
      expect(labels).toEqual([...labels].sort(names.compare));
    }
    if (tab === "native")
      await expect(list.locator(".new-resource")).toHaveCount(0);
    else
      await expect(list.locator(".new-resource")).toHaveAttribute(
        "aria-pressed",
        "false",
      );
    if (["harness", "sandbox"].includes(tab)) {
      const label = tab === "harness" ? "Harness" : "Sandbox";
      const select = page.getByLabel(label, { exact: true });
      await expect(select).not.toHaveValue("");
      await expect(
        select.locator("..").locator(".configuration-field-title a"),
      ).toHaveCount(0);
      await expect(
        page.getByLabel(`${label} 修订`, { exact: true }),
      ).toHaveCount(0);
    }
    if (tab === "model") {
      await expect(items.locator("strong")).toHaveText([
        "Claude Fable 5.2 High",
        "Claude Opus 5.6 High",
        "Claude Sonnet 5.6 High",
        "DeepSeek Flash",
        "DeepSeek Pro",
        "GLM 5.3",
        "GLM 5.3 Flash",
        "GLM 5.4",
        "GPT-6.2 Sol High",
        "GPT-6.3 Astra High",
        "MiniMax M3",
        "MiniMax M3.1 Flash",
        "MiniMax M4",
      ]);
      await page.screenshot({
        path: info.outputPath("model-default-selection.png"),
        fullPage: true,
      });
    }
    if (tab === "harness") {
      await expect(items.locator("strong")).toHaveText([
        "Claude Code Harness",
        "Codex Harness",
        "DeepSeek Harness",
        "MiniMax Code Harness",
        "OpenCode Harness",
        "Pi Harness",
        "ZCode Harness",
      ]);
    }
  }
  await page.goto("/?tab=workflows&config_tab=workflow");
  const workflows = page.locator(".configuration-list button:has(strong)");
  await expect(workflows.first()).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByLabel("流程名称", { exact: true })).toHaveCount(0);
  await expect(page).not.toHaveURL(/workflow_id=/);
  const workflowNames = await workflows.locator("strong").allTextContents();
  expect(workflowNames).toEqual([...workflowNames].sort(names.compare));

  await page.goto("/?tab=workflows&config_tab=standard");
  const select = page.getByLabel("查看 Standard", { exact: true });
  await expect(select).not.toHaveValue("");
  const options = select.locator('option:not([value=""])');
  await expect(select).toHaveValue(
    (await options.first().getAttribute("value"))!,
  );
  const labels = await options.allTextContents();
  expect(labels).toEqual([...labels].sort(names.compare));

  await page.goto("/?tab=components&config_tab=permission");
  const harness = page.getByRole("group", { name: "Harness", exact: true });
  const sandbox = page.getByRole("group", { name: "Sandbox", exact: true });
  const harnessEntries = harness.locator("button:has(strong)");
  await expect(harnessEntries.first()).toHaveAttribute("aria-pressed", "true");
  await expect(harnessEntries.locator("strong")).toHaveText([
    "Harness Full Access",
    "Harness Read-Only",
  ]);
  await expect(sandbox).toHaveJSProperty("open", false);
  await sandbox.getByText("Sandbox", { exact: true }).click();
  const sandboxEntry = sandbox.getByRole("button", {
    name: "Sandbox Full Access v2 · Global",
  });
  await expect(sandbox.locator("button strong")).toHaveText([
    "Sandbox Full Access",
    "Sandbox Read-Only",
  ]);
  await sandboxEntry.click();
  await expect(sandboxEntry).toHaveAttribute("aria-pressed", "true");
  await expect(harnessEntries.first()).toHaveAttribute("aria-pressed", "false");
  const editor = page.getByLabel("统一权限 JSON");
  await expect(editor).toHaveValue(/"target_kind": "sandbox"/);
  const draft = (await editor.inputValue()) + "\n";
  await editor.fill(draft);
  await sandbox.getByText("Sandbox", { exact: true }).click();
  await expect(sandboxEntry).toBeHidden();
  await expect(editor).toHaveValue(draft);
  await sandbox.getByText("Sandbox", { exact: true }).click();
  await expect(sandboxEntry).toHaveAttribute("aria-pressed", "true");
  await sandbox.getByRole("button", { name: "新建 Sandbox 权限" }).click();
  await expect(editor).toHaveValue(/"target_kind": "sandbox"/);
  await expect(sandboxEntry).toHaveAttribute("aria-pressed", "false");
  await expect(
    sandbox.getByRole("button", { name: "新建 Sandbox 权限" }),
  ).toHaveAttribute("aria-pressed", "true");
  expect(new URL(page.url()).searchParams.has("permission_ref")).toBe(false);
  await page.goto("/?tab=components&config_tab=native");
  const native = page
    .getByRole("region", { name: "原生工具目录" })
    .locator(".configuration-list button strong");
  await expect(native.first()).toBeVisible();
  const nativeNames = await native.allTextContents();
  expect(nativeNames).toEqual([...nativeNames].sort(names.compare));
});

test("明确链接保留指定条目，新建草稿在切换 Tab 和重载后保留", async ({
  page,
}) => {
  await page.goto(
    "/?tab=components&config_tab=model&config_object=builtin-model-minimax-m3-1-flash%3A1",
  );
  const list = page.locator(".configuration-list").first();
  await expect(list.locator('button[aria-pressed="true"] strong')).toHaveText(
    "MiniMax M3.1 Flash",
  );
  await list.getByRole("button", { name: "新建 Model", exact: true }).click();
  const name = page.getByLabel("名称", { exact: true });
  await name.fill("未保存的 Model 草稿");
  await page.getByRole("tab", { name: "Harness", exact: true }).click();
  await page.getByRole("tab", { name: "Model", exact: true }).click();
  await expect(name).toHaveValue("未保存的 Model 草稿");
  await expect(list.locator(".new-resource")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await page.reload();
  await expect(name).toHaveValue("未保存的 Model 草稿");
  await expect(list.locator(".new-resource")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
});

test("Model 管理停用未绑定的模型并保留确切修订", async ({ page }) => {
  await page.goto("/?domain=software-development");
  const created = await page.request.post("/rpc", {
    data: await workbenchCall(
      page,
      "project.create",
      {
        command_id: crypto.randomUUID(),
        payload: { title: "Model retirement", repository: "fixture/model" },
      },
      1,
    ),
  });
  const { result: project, error } = await created.json();
  expect(error).toBeUndefined();
  const { result: unbound, error: createError } = await (
    await page.request.post("/rpc", {
      data: await workbenchCall(
        page,
        "model.create",
        {
          command_id: crypto.randomUUID(),
          payload: {
            name: "Unbound model",
            scope: "global",
            data: {
              provider: "openai",
              model: "fixture-unbound-model",
              capabilities: ["structured-output", "tool-calling"],
              parameters: {},
            },
          },
        },
        1,
      ),
    })
  ).json();
  expect(createError).toBeUndefined();
  const model = unbound.id;
  const route = `/?tab=components&config_tab=model&project_id=${project.id}`;
  await page.goto(`${route}&config_object=${encodeURIComponent(model)}`);
  const manager = page.getByRole("region", { name: "Model 管理", exact: true });
  const entry = manager.getByRole("button", { name: /^Unbound model/ });
  await expect(entry).toBeVisible();
  await expect(manager.getByLabel("名称", { exact: true })).toHaveValue(
    "Unbound model",
  );
  await manager
    .getByRole("button", { name: "删除 Model", exact: true })
    .click();
  await expect(manager.getByText("已停用；历史保留。")).toBeVisible();
  await expect(entry).toHaveCount(0);
  await page.goto(route);
  await expect(
    manager.getByRole("button", { name: /^GPT-6\.2 Sol High/ }),
  ).toBeVisible();
  await expect(entry).toHaveCount(0);

  const exact = await page.request.post("/rpc", {
    data: await workbenchCall(
      page,
      "query.configuration_records",
      { refs: [model] },
      1,
    ),
  });
  expect((await exact.json()).result.records[0].id).toBe(model);
});

test("MCP 与 HTTP 的接入源、绑定和动作共用排序与首项选择", async ({ page }) => {
  const sources = ["http_api", "mcp"].flatMap((kind) =>
    ["Zeta", "Alpha", "beta"].map((name, index) => ({
      id: `fixture-${kind}-${index}`,
      definition_id: `fixture-${kind}-${index}`,
      type: "integration",
      name,
      version: 1,
      revision: 1,
      scope: "global",
      data: {
        source: {
          kind,
          base_url: "https://example.test",
          transport: "stdio",
          command: ["node", "/work/fixture.mjs"],
        },
      },
    })),
  );
  const bindings = sources.flatMap((source) =>
    ["Zeta", "Alpha", "beta"].map((name, index) => ({
      id: `${source.id}-binding-${index}`,
      definition_id: `${source.id}-binding-${index}`,
      type: "integration_binding",
      name,
      version: 1,
      revision: 1,
      scope: "global",
      data: {
        integration_ref: source.id,
        harness_ref: "builtin-harness-codex-managed:2",
        sandbox_ref: "builtin-sandbox-docker:4",
        auth: { kind: "none" },
        allowed_origins: ["https://example.test"],
        allowed_tools: [],
        allow_private_network: false,
        timeout_ms: 30000,
        max_result_bytes: 1048576,
      },
    })),
  );
  const tools = sources
    .filter((source) => source.data.source.kind === "http_api")
    .flatMap((source) =>
      ["Zeta", "Alpha", "beta"].map((name, index) => ({
        id: `${source.id}-tool-${index}`,
        definition_id: `${source.id}-tool-${index}`,
        type: "tool",
        name,
        version: 1,
        revision: 1,
        scope: "global",
        data: {
          integration_ref: source.id,
          qualified_name: name,
          description: "",
          input_schema: { type: "object" },
          effect: "read_only",
          implementation: { kind: "http", method: "GET", path: "/" },
        },
      })),
    );
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "query.integrations") {
      await route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            records: [...sources, ...bindings],
            total: sources.length + bindings.length,
          },
        },
      });
    } else if (call.method === "query.configuration_index") {
      const response = await route.fetch();
      const body = await response.json();
      body.result.records.push(...tools);
      body.result.total += tools.length;
      await route.fulfill({ json: body });
    } else await route.fallback();
  });
  for (const tab of ["http", "mcp"]) {
    await page.goto(`/?tab=components&config_tab=${tab}`);
    const lists = page.locator(".configuration-list");
    await expect(lists).toHaveCount(tab === "http" ? 3 : 2);
    for (const list of await lists.all()) {
      const items = list.locator("button:has(strong)");
      await expect(items.locator("strong")).toHaveText([
        "Alpha",
        "beta",
        "Zeta",
      ]);
      await expect(items.first()).toHaveAttribute("aria-pressed", "true");
    }
  }
});

test("Agent 与 Capability 列表展示岗位、改进职责和模型，未修改的旧修订本地草稿自动更新到最新版本", async ({
  page,
}) => {
  await page.goto("/?tab=actors&config_tab=agent");
  const list = page.locator(".configuration-list button:has(strong)");
  const tree = page.locator(".configuration-list");
  const agents = await openAgentRoles(tree);
  await expect(agents).toHaveCount((await sharedCatalog(page, "agent")).length);
  // An agent reads as its role, then its harness and model; its own name is the hint.
  const platform = "DevDesk Manager · Platform Improvement";
  const agentNames: string[] = [];
  for (const group of await tree.locator(".configuration-group").all()) {
    const role = await group
      .locator(".configuration-group-toggle strong")
      .innerText();
    for (const agent of await agents.and(group.locator("button")).all()) {
      const name = (await agent.getAttribute("title"))!;
      agentNames.push(name);
      const label = agent.locator("strong");
      const combination =
        name === platform
          ? "Codex · GPT-6.2 Sol High"
          : name
              .split(" · ")
              .slice(-2)
              .join(" · ")
              .replace(/^mcode/i, "MiniMax Code");
      await expect(label).toContainText(combination);
      // An agent named after another role shows its whole name.
      if (!name.startsWith(`${role} · `))
        await expect(label).toContainText(name);
    }
  }
  // The platform's own agents and the dedicated improvement agents also name the work
  // they improve.
  const improvers = [
    "Claude Code · Claude Fable 5.2 High",
    "Claude Code · Claude Opus 5.6 High",
    "Claude Code · Claude Sonnet 5.6 High",
    "Codex · GPT-6.3 Astra High",
  ];
  expect(agentNames.some((name) => name.startsWith(platform))).toBe(true);
  expect(
    agentNames.filter(
      (name) => !name.startsWith(platform) && name.split(" · ").length !== 3,
    ),
  ).toEqual([
    ...improvers.map((by) => `Team Manager · Workflow Improvement · ${by}`),
    ...improvers.map((by) => `Test Engineer · Method Improvement · ${by}`),
  ]);

  // Revise the agent once, then seed an unmodified stale localStorage draft
  // pointing to the superseded revision to verify automatic head advancement.
  const reviewer = await currentRevision(
    page,
    "agent",
    "software-development.agent-gpt-6-2-sol-reviewer",
  );
  const current = (
    await (
      await page.request.post("/rpc", {
        data: await workbenchCall(
          page,
          "query.configuration_records",
          { refs: [reviewer] },
          1,
        ),
      })
    ).json()
  ).result.records[0];
  const revisedName =
    "Independent Reviewer · Codex · GPT-6.2 Sol High (revised)";
  const revised = await page.request.post("/rpc", {
    data: await workbenchCall(
      page,
      "agent.revise",
      {
        command_id: crypto.randomUUID(),
        target: current.id,
        expected_revision: current.revision,
        payload: {
          name: revisedName,
          scope: "global",
          role_ref: current.role_ref,
          capability_ref: current.capability_ref,
          data: {},
        },
      },
      2,
    ),
  });
  expect((await revised.json()).error).toBeUndefined();
  const revisedId = (await revised.json()).result.id;
  await page.evaluate((old) => {
    const key = "core:devdesk:source-flat-v1:resource:global:agent";
    const stale = {
      selected: old.id,
      name: old.name,
      scope: "global",
      data: {
        role_ref: old.role_ref,
        capability_ref: old.capability_ref,
      },
    };
    localStorage.setItem(
      key,
      JSON.stringify({
        version: 3,
        value: stale,
        drafts: { [stale.selected]: stale },
      }),
    );
  }, current);
  await page.goto("/?tab=actors&config_tab=agent");
  await expect(page).toHaveURL(
    new RegExp(`config_object=${encodeURIComponent(revisedId)}`),
  );
  await expect(page.getByLabel("名称", { exact: true })).toHaveValue(
    revisedName,
  );
  const selected = (await openAgentRoles(tree)).and(
    page.locator("[aria-pressed='true']"),
  );
  await expect(selected).toHaveCount(1);
  await expect(selected).toHaveAttribute("title", revisedName);
  await expect(selected.locator("strong")).toHaveText(
    "Codex · GPT-6.2 Sol High",
  );

  await page.getByRole("tab", { name: "Capability", exact: true }).click();
  await expect(list).toHaveCount(
    (await sharedCatalog(page, "capability")).length,
  );
  const capabilityNames = await list.locator("strong").allTextContents();
  expect(capabilityNames.some((name) => name.startsWith(platform))).toBe(true);
  expect(
    capabilityNames.filter(
      (name) => !name.startsWith(platform) && name.split(" · ").length !== 3,
    ),
  ).toEqual([]);

  await page.goto("/?tab=components&config_tab=harness");
  const backend = page.getByLabel("运行时后端", { exact: true });
  await expect(backend.locator('option[value="codex"]')).toHaveText("Codex");
  await expect(backend.locator('option[value="dsh"]')).toHaveText("DSH");
  await expect(backend.locator('option[value="mcode"]')).toHaveText("MCode");

  // Seed a stale localStorage draft referencing deleted Role/Agent revisions
  // and verify no 固定历史修订 placeholder or not_found alert is rendered.
  await page.evaluate(() => {
    const key = "core:devdesk:source-flat-v1:resource:global:agent";
    const broken = {
      selected: "",
      name: "",
      scope: "global",
      data: {
        role_ref: "software-development.role-mixed-tester:1",
        capability_ref: "",
      },
    };
    localStorage.setItem(
      key,
      JSON.stringify({
        version: 3,
        value: broken,
        drafts: { "": broken },
      }),
    );
  });
  await page.goto("/?tab=actors&config_tab=agent");
  await expect(
    page.getByLabel("Role 精确版本", { exact: true }).locator("option"),
  ).not.toContainText(["固定历史修订"]);
  await expect(
    page.getByLabel("Role 精确版本", { exact: true }),
  ).not.toHaveValue("software-development.role-mixed-tester:1");
  await expect(page.getByRole("alert")).toHaveCount(0);

  await page.evaluate(() => {
    const key = "core:devdesk:source-flat-v1:resource:global:agent";
    const brokenSelected = {
      selected: "software-development.agent-mixed-tester:1",
      name: "Deleted Agent",
      scope: "global",
      data: {
        role_ref: "software-development.role-mixed-tester:1",
        capability_ref: "software-development.capability-mixed-tester:1",
      },
    };
    localStorage.setItem(
      key,
      JSON.stringify({
        version: 3,
        value: brokenSelected,
        drafts: { [brokenSelected.selected]: brokenSelected },
      }),
    );
  });
  await page.goto("/?tab=actors&config_tab=agent");
  await expect(
    page.getByLabel("Role 精确版本", { exact: true }).locator("option"),
  ).not.toContainText(["固定历史修订"]);
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(page.getByLabel("名称", { exact: true })).not.toHaveValue(
    "Deleted Agent",
  );
});

test("15 个配置列表均在新建按钮上方提供实时搜索过滤框", async ({
  page,
}, info) => {
  const cases: {
    url: string;
    region?: string;
    hasNewButton: boolean;
    query: string;
    expected: string;
  }[] = [
    {
      url: "/?tab=workflows&config_tab=workflow",
      hasNewButton: true,
      query: "Task",
      expected: "Task Development",
    },
    {
      url: "/?tab=workflows&config_tab=delivery_type",
      hasNewButton: true,
      query: "PRD",
      expected: "PRD",
    },
    {
      url: "/?tab=workflows&config_tab=spec",
      hasNewButton: true,
      query: "Diff",
      expected: "Diff Specification",
    },
    {
      url: "/?tab=actors&config_tab=role",
      hasNewButton: true,
      query: "Architect",
      expected: "Software Architect",
    },
    {
      url: "/?tab=actors&config_tab=capability",
      hasNewButton: true,
      query: "dsh glm 5.3",
      expected: "Software Design Capability · DSH · GLM 5.3",
    },
    {
      url: "/?tab=actors&config_tab=agent",
      hasNewButton: true,
      query: "project manager pi glm 5.3 flash",
      expected: "Project Manager · Pi · GLM 5.3 Flash",
    },
    {
      url: "/?tab=components&config_tab=model",
      hasNewButton: true,
      query: "GLM 5.3 Flash",
      expected: "GLM 5.3 Flash",
    },
    {
      url: "/?tab=components&config_tab=harness",
      hasNewButton: true,
      query: "ZCode",
      expected: "ZCode Harness",
    },
    {
      url: "/?tab=components&config_tab=sandbox",
      hasNewButton: true,
      query: "Docker",
      expected: "Docker Sandbox",
    },
    {
      url: "/?tab=components&config_tab=permission",
      region: "Harness",
      hasNewButton: true,
      query: "Full",
      expected: "Full Access",
    },
    {
      url: "/?tab=components&config_tab=mcp",
      region: "MCP 接入管理",
      hasNewButton: true,
      query: "nonexistent-mcp",
      expected: "",
    },
    {
      url: "/?tab=components&config_tab=skills",
      hasNewButton: true,
      query: "Code Review",
      expected: "Code Review",
    },
    {
      url: "/?tab=components&config_tab=http",
      region: "HTTP API 接入管理",
      hasNewButton: true,
      query: "nonexistent-http",
      expected: "",
    },
    {
      url: "/?tab=components&config_tab=native",
      hasNewButton: false,
      query: "ZCode",
      expected: "ZCode Native Tools",
    },
    {
      url: "/?tab=components&config_tab=internal",
      hasNewButton: false,
      query: "Validate",
      expected: "Validate Specification",
    },
  ];

  for (const item of cases) {
    await page.goto(item.url);
    const scope = item.region
      ? item.url.includes("permission")
        ? page
            .locator("details.configuration-disclosure")
            .filter({ hasText: item.region })
            .first()
        : page.getByRole("region", { name: item.region, exact: true })
      : page;
    const list = scope.locator(".configuration-list").first();
    const search = list.getByRole("searchbox", { name: "搜索列表" });
    await expect(search).toBeVisible();
    if (item.hasNewButton) {
      const newButton = list.locator("button.new-resource").first();
      await expect(newButton).toBeVisible();
      // Both edges are read in one call: the page heading may still grow by a line.
      const [searchBottom, newTop] = await list.evaluate((element) => [
        element.querySelector('input[type="search"]')!.getBoundingClientRect()
          .bottom,
        element.querySelector("button.new-resource")!.getBoundingClientRect()
          .top,
      ]);
      expect(searchBottom).toBeLessThanOrEqual(newTop + 1);
    }
    if (item.expected) {
      await search.fill(item.query);
      const filtered = list.locator("button:has(strong)");
      await expect(
        filtered.filter({ hasText: item.expected }).first(),
      ).toBeVisible();
      if (item.url.includes("config_tab=agent")) {
        // A search opens the role that holds the matches. The original
        // project-manager agent and the Pi-specific agent have distinct
        // identities but the same display name, so each label carries it.
        const role = list.locator(".configuration-group-toggle");
        await expect(role).toHaveAttribute("aria-expanded", "true");
        const label = `Pi · GLM 5.3 Flash · ${item.expected}`;
        await expect(filtered.locator("strong")).toHaveText([
          "Project Manager",
          label,
          label,
        ]);
        const versions = [];
        for (const identity of [
          "software-development.agent-product-project-manager",
          "software-development.agent-product-project-manager-pi-glm-5-3-flash",
        ])
          versions.push(
            revisionOf(await currentRevision(page, "agent", identity)),
          );
        expect(new Set(versions).size).toBe(2);
        for (const version of versions)
          await expect(
            filtered.filter({ hasText: `v${version} · Global` }),
          ).toHaveCount(1);
        await page.screenshot({
          path: info.outputPath("agent-search-filter.png"),
          fullPage: false,
        });
      }
      await search.fill("__no_matching_entry__");
      await expect(filtered).toHaveCount(0);
      await expect(list.getByText("没有匹配的配置项。")).toBeVisible();
      await search.fill("");
      // Clearing the search closes the roles it opened.
      if (item.url.includes("config_tab=agent")) {
        await expect(filtered.first()).toBeVisible();
        await expect(list.locator('[aria-expanded="true"]')).toHaveCount(0);
      }
    }
  }
});
