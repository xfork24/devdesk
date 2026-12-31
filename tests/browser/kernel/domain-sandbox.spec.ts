import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import type { Route } from "@playwright/test";
import type { Row } from "../../../web/src/sdk/rpc-types";
import { operationCall } from "../support/service-operation";
import { intakePackage, softwarePackage } from "../support/artifacts";
import { expect, test } from "../support/kernel";

const catalog = fileURLToPath(
  new URL("../../../plugins/software-development/catalog", import.meta.url),
);
const source = (path: string) =>
  JSON.parse(readFileSync(join(catalog, path), "utf8"));
const defaultAnalyst: string =
  source("defaults.json").role_agent_bindings[
    "software-development.role-analyst:2"
  ];
// The archive preserves revisions for replay. The catalog and new discussions
// offer the newest revision of each definition, independent of file order.
function currentDefinitions(kind: "agents" | "capabilities") {
  const byIdentity = new Map<string, ReturnType<typeof source>>();
  for (const file of readdirSync(join(catalog, kind))) {
    if (!file.endsWith(".json")) continue;
    const row = source(join(kind, file));
    const previous = byIdentity.get(row.identity);
    if (!previous || previous.revision < row.revision) {
      byIdentity.set(row.identity, row);
    }
  }
  return [...byIdentity.values()];
}
const agents = currentDefinitions("agents");
const analysts = agents.filter((agent) =>
  agent.role_ref.startsWith("software-development.role-analyst:"),
);
/** The analyst a user can choose instead of the default, at its newest revision. */
const otherAnalyst = analysts.find(
  (agent) =>
    agent.identity === "software-development.agent-analyst-zcode-glm-5-3-flash",
);

test.use({ domainPackages: [softwarePackage, intakePackage] });

test.describe("强制隔离", () => {
  test.use({ trustedInlinePackages: true, forceDomainIframe: true });

  test("受信内联包仍使用 iframe", async ({ page }) => {
    await page.goto("/?domain=software-development");
    const frame = page.frameLocator("iframe.domain-sandbox-frame");
    await expect(
      frame.getByRole("heading", { name: "功能开发", exact: true }),
    ).toBeVisible();
  });
});

test("隔离工作流链接打开对应的原始事件、冻结输入和外部页面", async ({
  page,
  kernel,
}) => {
  const domain_id = "software-development";
  const active = await kernel.rpc("query.domain.active", { domain_id });
  const created = await kernel.rpc("domain.project.create", {
    domain_id,
    epoch: active.result!.epoch,
    command_id: crypto.randomUUID(),
    title: "链接验收",
  });
  expect(created.error).toBeUndefined();
  const project_id = String(created.result!.id);
  const external = "https://example.test/workflow/evidence";
  await page.context().route(external, (route) =>
    route.fulfill({
      contentType: "text/html; charset=utf-8",
      body: "<h1>外部验收记录</h1>",
    }),
  );
  await page.context().route("**/rpc", async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    const { id, method, params, domain_bridge } = operationCall(
      route.request(),
    );
    const result =
      method === "query.session" && params.event_id === "linked-event"
        ? { event: { content: "原始事件正文" } }
        : method === "query.workflow_executions" &&
            params.execution_id === "linked-execution"
          ? { execution: { inputs: { design: "冻结设计文档正文" } } }
          : undefined;
    if (!result) return route.fallback();
    expect(params.project_id).toBe(project_id);
    expect(domain_bridge).toBeTruthy();
    await route.fulfill({ json: { jsonrpc: "2.0", id, result } });
  });

  await page.goto(`/?domain=${domain_id}&project_id=${project_id}`);
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await expect(
    frame.getByRole("heading", { name: "功能开发", exact: true }),
  ).toBeVisible();
  await frame.locator("body").evaluate(
    (body, { project_id, external }) => {
      const raw = document.createElement("a");
      raw.href = `?read=event&project_id=${project_id}&id=linked-session&event_id=linked-event&asset_token=bootstrap-only`;
      raw.textContent = "原始事件链接";
      raw.target = "_blank";
      const input = document.createElement("a");
      input.href = `?read=input&project_id=${project_id}&execution_id=linked-execution&input_port=design&input_name=Design%20Document`;
      input.textContent = "冻结输入链接";
      const evidence = document.createElement("a");
      evidence.href = external;
      evidence.textContent = "外部验收链接";
      body.prepend(raw, input, evidence);
    },
    { project_id, external },
  );

  const [readingTab] = await Promise.all([
    page.context().waitForEvent("page"),
    frame.getByRole("link", { name: "原始事件链接" }).click(),
  ]);
  await expect(readingTab).toHaveURL(/read=event/);
  expect(new URL(readingTab.url()).searchParams.has("asset_token")).toBe(false);
  await expect(
    readingTab.frameLocator("iframe.domain-sandbox-frame").locator("pre"),
  ).toContainText("原始事件正文");
  await readingTab.close();

  const [evidenceTab] = await Promise.all([
    page.context().waitForEvent("page"),
    frame.getByRole("link", { name: "外部验收链接" }).click(),
  ]);
  await expect(evidenceTab).toHaveURL(external);
  await expect(
    evidenceTab.getByRole("heading", { name: "外部验收记录" }),
  ).toBeVisible();
  expect(await evidenceTab.evaluate(() => window.opener === null)).toBe(true);
  await evidenceTab.close();

  await frame.getByRole("link", { name: "冻结输入链接" }).click();
  await expect(page).toHaveURL(/read=input/);
  await expect(
    frame.getByRole("heading", { name: "Design Document" }),
  ).toBeVisible();
  await expect(frame.getByText("冻结设计文档正文")).toBeVisible();
  await page.goBack();
  await expect(
    frame.getByRole("heading", { name: "功能开发", exact: true }),
  ).toBeVisible();
});

test("已加载领域包默认收起，点击展开，直达领域包的链接自动展开", async ({
  page,
}) => {
  const manage = page.getByRole("navigation", { name: "工作台管理" });
  const group = manage.getByRole("button", {
    name: "已加载领域包",
    exact: true,
  });
  const software = manage.getByRole("button", {
    name: "software-development",
    exact: true,
  });
  for (const address of ["/", "/?view=packages", "/?view=core"]) {
    await page.goto(address);
    await expect(group).toHaveAttribute("aria-expanded", "false");
    await expect(software).toBeHidden();
  }
  await expect(manage.getByRole("button").filter({ visible: true })).toHaveText(
    ["领域管理", "已加载领域包"],
  );
  await group.click();
  await expect(software).toBeVisible();
  await group.click();
  await expect(software).toBeHidden();

  // Entering a package from the management page shows its menu.
  await page.goto("/?view=packages");
  await group.click();
  await software.click();
  await expect(page).toHaveURL(/domain=software-development/);
  await expect(
    manage.getByRole("navigation", { name: "软件开发导航" }),
  ).toBeVisible();
  await page.goto("/?domain=software-development");
  await expect(group).toHaveAttribute("aria-expanded", "true");
  await expect(software).toBeVisible();
  await group.click();
  await expect(software).toBeHidden();
});

test("领域目录在同一个左栏收起、展开和切换", async ({ page }) => {
  await page.goto("/?domain=software-development");
  const sidebar = page.locator("aside.sidebar");
  const software = sidebar.getByRole("button", {
    name: "software-development",
  });
  const group = sidebar.locator(".domain-sidebar-group").filter({
    has: page.getByRole("button", {
      name: "software-development",
      exact: true,
    }),
  });
  const directory = group.getByRole("navigation", { name: "软件开发导航" });
  const project = group.getByLabel("当前项目");
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  const overview = frame.getByRole("heading", {
    name: "功能开发",
    exact: true,
  });
  await expect(sidebar).toHaveCount(1);
  await expect(overview).toBeVisible();
  await expect(frame.locator("aside.sidebar")).toHaveCount(0);
  await expect(directory).toBeVisible();
  await expect(project).toBeVisible();
  const topNavigation = sidebar.getByRole("navigation", { name: "工作台导航" });
  const destinations = [
    "领域服务",
    "角色讨论",
    "流程与规范",
    "角色与代理",
    "基础组件",
    "历史记录",
    "设置",
  ];
  await expect(topNavigation.getByRole("button")).toHaveText(destinations);
  await expect(sidebar.getByText("领域工作台", { exact: true })).toHaveCount(0);
  const frameUrl = await frame.locator("html").evaluate(() => location.href);
  const duplicateSettings = sidebar.getByRole("button", {
    name: "内核设置",
    exact: true,
  });
  await expect(duplicateSettings).toHaveCount(0);

  await software.click();
  await expect(software).toHaveAttribute("aria-expanded", "false");
  await expect(directory).toBeHidden();
  await expect(project).toBeHidden();
  await expect(overview).toBeVisible();
  await software.click();
  await expect(software).toHaveAttribute("aria-expanded", "true");
  await expect(directory).toBeVisible();
  expect(await frame.locator("html").evaluate(() => location.href)).toBe(
    frameUrl,
  );

  const intake = sidebar.getByRole("button", { name: "intake-register" });
  await intake.click();
  await expect(software).toHaveAttribute("aria-expanded", "false");
  await expect(intake).toHaveAttribute("aria-expanded", "true");
  await expect(
    sidebar
      .locator(".domain-sidebar-group")
      .filter({
        has: page.getByRole("button", {
          name: "intake-register",
          exact: true,
        }),
      })
      .getByRole("navigation", { name: "来件登记导航" }),
  ).toBeVisible();
  await expect(
    frame.getByRole("heading", { name: "来件登记", exact: true }),
  ).toBeVisible();

  await sidebar.getByRole("button", { name: "领域管理" }).click();
  await expect(duplicateSettings).toHaveCount(0);
  await expect(topNavigation.getByRole("button")).toHaveText(destinations);
  await expect(sidebar.getByText("领域工作台", { exact: true })).toHaveCount(0);
  await sidebar.getByRole("button", { name: "设置", exact: true }).click();
  await expect(page.getByRole("heading", { name: "数据与运行" })).toBeVisible();
});

test("切换领域时恢复各自上次选择的项目", async ({ page, kernel }) => {
  const createProject = async (domain_id: string, title: string) => {
    const active = await kernel.rpc("query.domain.active", { domain_id });
    const epoch = active.result!.epoch;
    const created = await kernel.rpc("domain.project.create", {
      domain_id,
      epoch,
      command_id: crypto.randomUUID(),
      title,
    });
    expect(created.error).toBeUndefined();
    return { domain_id, epoch, project_id: String(created.result!.id) };
  };
  const software = await createProject("software-development", "工程项目");
  const intake = await createProject("intake-register", "来件登记");
  // A sole project opens automatically. Use two to test explicit selection and clearing.
  await createProject("intake-register", "其他来件");
  const sidebar = page.locator("aside.sidebar");
  const currentProject = sidebar.getByLabel("当前项目");
  const selectDomain = (domain: string) =>
    sidebar.getByRole("button", { name: domain, exact: true }).click();
  const expectProject = async (project: string | null) => {
    await expect
      .poll(() => new URL(page.url()).searchParams.get("project_id"))
      .toBe(project);
    await expect(currentProject).toHaveValue(project ?? "");
  };

  await page.goto("/?domain=software-development");
  await currentProject.selectOption(software.project_id);
  await expectProject(software.project_id);

  await selectDomain(intake.domain_id);
  await expectProject(null);
  await currentProject.selectOption(intake.project_id);
  await expectProject(intake.project_id);

  await selectDomain(software.domain_id);
  await expectProject(software.project_id);
  await page.reload();
  await selectDomain(intake.domain_id);
  await expectProject(intake.project_id);

  await currentProject.selectOption("");
  await expectProject(null);
  await selectDomain(software.domain_id);
  await expectProject(software.project_id);
  await selectDomain(intake.domain_id);
  await expectProject(null);

  const removed = await kernel.rpc("domain.project.remove", {
    ...software,
    command_id: crypto.randomUUID(),
  });
  expect(removed.error).toBeUndefined();
  await selectDomain(software.domain_id);
  await expect(page).toHaveURL(/domain=software-development/);
  await expectProject(null);
});

test("隔离软件工作台未选项目时可以读取配置目录", async ({ page }) => {
  // Read the reply on its way through. The browser drops the body of a response
  // whose frame has already moved on. The route stays until the test ends:
  // removing it lets requests in flight continue behind the handler's back.
  const replyFor = (method: string) =>
    new Promise<Row>((resolve, reject) => {
      let seen = false;
      const read = async (route: Route) => {
        if (seen || operationCall(route.request())?.method !== method)
          return route.fallback();
        seen = true;
        const response = await route.fetch();
        resolve(await response.json());
        await route.fulfill({ response });
      };
      page.route("**/rpc", read).catch(reject);
    });
  const outer = page.getByRole("navigation", { name: "工作台导航" });
  const permissionError = page.getByText(/permission_denied/);
  const first = (kind: string) =>
    page
      .getByRole("region", { name: `${kind} 管理` })
      .locator(".configuration-list button:not(.new-resource) strong")
      .first();

  await page.goto("/?domain=software-development");
  const providers = replyFor("query.model_providers");
  await outer.getByRole("button", { name: "基础组件", exact: true }).click();
  expect((await providers).error).toBeUndefined();
  for (const kind of ["Model", "Harness", "Sandbox"]) {
    await page.getByRole("tab", { name: kind, exact: true }).click();
    await expect(first(kind)).toBeVisible();
    await expect(permissionError).toHaveCount(0);
  }

  const permissionResources = replyFor("query.permission_resources");
  await page.getByRole("tab", { name: "Permission", exact: true }).click();
  expect((await permissionResources).error).toBeUndefined();

  const integrations = replyFor("query.integrations");
  await outer.getByRole("button", { name: "角色与代理", exact: true }).click();
  for (const kind of ["Capability", "Agent"]) {
    await page.getByRole("tab", { name: kind, exact: true }).click();
    await expect(first(kind)).toBeVisible();
    await expect(permissionError).toHaveCount(0);
  }
  expect((await integrations).error).toBeUndefined();

  await outer.getByRole("button", { name: "流程与规范", exact: true }).click();
  const standard = replyFor("query.standard");
  await page.getByRole("tab", { name: "Standard", exact: true }).click();
  expect((await standard).error).toBeUndefined();
  await expect(permissionError).toHaveCount(0);
  await page.unrouteAll({ behavior: "ignoreErrors" });
});

test("软件工作台列出全量出厂组合，角色讨论可选非默认 Agent", async ({
  page,
}) => {
  await page.goto("/?view=core&tab=actors&source=software-development");

  await page.getByRole("tab", { name: "Capability", exact: true }).click();
  const capabilities = page.getByRole("region", { name: "Capability 管理" });
  await expect(
    capabilities.locator(".configuration-list button:has(strong)"),
  ).toHaveCount(currentDefinitions("capabilities").length);
  const capability = "Product Project Management · OpenCode · DeepSeek Pro";
  await capabilities.getByRole("button", { name: capability }).click();
  await expect(capabilities.getByLabel("名称", { exact: true })).toHaveValue(
    capability,
  );

  await page.getByRole("tab", { name: "Agent", exact: true }).click();
  const list = page.getByRole("region", { name: "Agent 管理" });
  const groups = list.locator(".configuration-group-toggle");
  await expect(groups).toHaveCount(7);
  await expect
    .poll(async () =>
      (await groups.locator("span").allTextContents()).reduce(
        (total, count) => total + Number(count),
        0,
      ),
    )
    .toBe(agents.length);
  await list.getByRole("button", { name: /^Requirements Analyst\b/ }).click();
  await list.getByRole("button", { name: /^ZCode · GLM 5\.3 Flash/ }).click();
  await expect(
    list.getByLabel("Capability 精确版本", { exact: true }),
  ).toHaveValue(otherAnalyst.capability_ref);

  // The package's own discussion still offers its agents.
  await page.goto(
    "/?domain=software-development&view=software-development.branches&tab=discussion",
  );
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await frame
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-analyst");
  const choice = frame.getByLabel("Agent", { exact: true });
  const options = choice.locator(
    "option[value^='software-development.agent-']",
  );
  await expect
    .poll(() =>
      options.evaluateAll((rows) =>
        rows.map((row) => row.getAttribute("value")).sort(),
      ),
    )
    .toEqual(analysts.map((row) => `${row.identity}:${row.revision}`).sort());
  await choice.selectOption(
    `${otherAnalyst.identity}:${otherAnalyst.revision}`,
  );
});

test("隔离软件工作台读取所属项目的配置和历史，并链接到内核设置", async ({
  page,
  kernel,
}) => {
  const domain_id = "software-development";
  const active = await kernel.rpc("query.domain.active", { domain_id });
  const project = await kernel.rpc("domain.project.create", {
    domain_id,
    epoch: active.result!.epoch,
    command_id: crypto.randomUUID(),
    title: "工程工作台目录验收",
    connection: {
      repository: "devdesk-browser-fixtures/configuration-reads",
      mainline: "main",
    },
  });
  expect(project.error).toBeUndefined();
  const projectId = project.result!.id;
  const replyFor = (method: string) =>
    page.waitForResponse((response) => {
      if (new URL(response.url()).pathname !== "/rpc") return false;
      const request = operationCall(response.request());
      return (
        request?.method === method && request.params?.project_id === projectId
      );
    });
  const sidebar = page.locator("aside.sidebar");
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  const permissionError = frame.getByText(/permission_denied/);

  await page.goto(`/?domain=${domain_id}&project_id=${projectId}`);
  const tests = replyFor("query.project_test_configuration");
  const bindings = replyFor("query.integration_bindings");
  await sidebar.getByRole("button", { name: "项目设置", exact: true }).click();
  for (const reply of [tests, bindings]) {
    expect((await (await reply).json()).error).toBeUndefined();
  }
  await expect(permissionError).toHaveCount(0);

  await sidebar.getByRole("button", { name: "历史记录", exact: true }).click();
  const history = replyFor("query.history");
  await page.getByLabel("历史范围").selectOption(String(projectId));
  expect((await (await history).json()).error).toBeUndefined();
  await expect(page.getByText(/permission_denied/)).toHaveCount(0);

  await page.goto(`/?domain=${domain_id}&project_id=${projectId}`);
  await sidebar.getByRole("button", { name: "项目设置", exact: true }).click();
  await expect(frame.getByRole("heading", { name: "领域设置" })).toBeVisible();
  await expect(permissionError).toHaveCount(0);
  await frame.getByRole("button", { name: "打开内核设置" }).click();
  await expect(page).toHaveURL(/view=settings/);
  await expect(page.getByRole("heading", { name: "数据与运行" })).toBeVisible();
});

test("隔离软件工作台可创建 Feature 和保存项目流程草稿", async ({
  page,
  kernel,
}) => {
  const domain_id = "software-development";
  const domain_epoch = (await kernel.rpc("query.domain.active", { domain_id }))
    .result!.epoch;
  const creation = await kernel.rpc("domain.project.create", {
    domain_id,
    epoch: domain_epoch,
    command_id: crypto.randomUUID(),
    title: "工作台操作验收",
  });
  expect(creation.error).toBeUndefined();
  const project_id = creation.result!.id;
  const scope = { domain_id, domain_epoch, project_id };
  const project = (await kernel.rpc("query.ui_bootstrap", scope)).result!
    .active_project as { revision: number };
  const defaults = (await kernel.rpc("query.configuration_defaults", scope))
    .result!;
  const saved = await kernel.rpc("project.configuration.update", {
    ...scope,
    target: project_id,
    expected_revision: project.revision,
    command_id: crypto.randomUUID(),
    payload: {
      standard_ref: defaults.standard_ref,
      role_agent_bindings: defaults.role_agent_bindings,
      harness_permission_ref: defaults.harness_permission_ref,
      sandbox_permission_ref: defaults.sandbox_permission_ref,
      orchestration: { mode: "agent-workflow" },
    },
  });
  expect(saved.error).toBeUndefined();

  // Exercise the real bridge and Host for all operations. Emulate only the
  // unrelated repository checkout completion without contacting GitHub.
  await page.route("**/rpc", async (route) => {
    const method = operationCall(route.request())?.method;
    if (!["query.ui_bootstrap", "query.workspace"].includes(method)) {
      return route.fallback();
    }
    const response = await route.fetch();
    const reply = await response.json();
    if (reply.result?.active_project?.id === project_id) {
      reply.result.repository_ready = true;
      reply.result.active_project.workspace_definition = {
        repository: "devdesk-browser-fixtures/actions",
        mainline: "main",
      };
    }
    await route.fulfill({ response, json: reply });
  });
  const replyFor = (method: string) =>
    page.waitForResponse(
      (response) =>
        new URL(response.url()).pathname === "/rpc" &&
        operationCall(response.request())?.method === method,
    );
  const sidebar = page.locator("aside.sidebar");
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await page.goto(`/?domain=${domain_id}&project_id=${project_id}`);

  const workflow = replyFor("query.workflow");
  await frame.getByRole("button", { name: "新 Feature", exact: true }).click();
  expect((await (await workflow).json()).error).toBeUndefined();
  const editor = frame.getByRole("dialog", { name: "创建 Feature" });
  await editor
    .getByLabel("Feature 名称", { exact: true })
    .fill("浏览器验收 Feature");
  await editor
    .getByLabel("初始需求", { exact: true })
    .fill("验证隔离页面可以提交项目草稿。");
  const feature = replyFor("domain.entity.put");
  await editor.getByRole("button", { name: "确认", exact: true }).click();
  expect((await (await feature).json()).error).toBeUndefined();
  await expect(editor).toBeHidden();

  await sidebar
    .getByRole("button", { name: "流程与规范", exact: true })
    .click();
  await page.getByLabel("项目范围").selectOption(String(project_id));
  await page.getByRole("button", { name: "新建流程", exact: true }).click();
  await page.getByLabel("流程名称", { exact: true }).fill("浏览器验收项目流程");
  const draft = replyFor("workflow.create");
  await page.getByRole("button", { name: "保存草稿", exact: true }).click();
  const created = await (await draft).json();
  expect(created.error).toBeUndefined();
  expect(created.result.scope).toBe(`project:${project_id}`);
  await expect(page.getByText(/permission_denied/)).toHaveCount(0);
});

test("隔离工作台可以删除当前项目的流程草稿", async ({ page, kernel }) => {
  const domain_id = "intake-register";
  const active = await kernel.rpc("query.domain.active", { domain_id });
  const domain_epoch = active.result?.epoch;
  const intakeProject = await kernel.rpc("domain.project.create", {
    domain_id,
    epoch: domain_epoch,
    command_id: crypto.randomUUID(),
    title: "草稿删除验收登记",
  });
  expect(intakeProject.error).toBeUndefined();
  const project_id = intakeProject.result!.id;
  const draft = await kernel.rpc("workflow.create", {
    domain_id,
    domain_epoch,
    project_id,
    command_id: crypto.randomUUID(),
    payload: {
      scope: `project:${project_id}`,
      name: "登记项目草稿",
      document: { schema_version: 6, stages: [], steps: [] },
    },
  });
  expect(draft.error).toBeUndefined();

  await page.goto(`/?view=core&tab=workflows&catalog_project=${project_id}`);
  await page.getByRole("button", { name: /^登记项目草稿/ }).click();
  const remove = page.getByRole("button", { name: "删除草稿", exact: true });
  page.once("dialog", (dialog) => dialog.accept());
  await remove.click();
  await expect(page.getByText("流程草稿已删除。")).toBeVisible();
  await expect(page.getByRole("button", { name: /^登记项目草稿/ })).toHaveCount(
    0,
  );
});

test("来件隔离工作台可浏览共享目录并进入内核设置", async ({ page }) => {
  await page.goto("/?domain=intake-register");
  const sidebar = page.locator("aside.sidebar");
  const outer = page.getByRole("navigation", { name: "工作台导航" });
  const first = (kind: string) =>
    page
      .getByRole("region", { name: `${kind} 管理` })
      .locator(".configuration-list button:has(strong)")
      .first();
  await outer.getByRole("button", { name: "角色与代理", exact: true }).click();
  await page.getByRole("tab", { name: "Agent", exact: true }).click();
  await expect(first("Agent")).toBeVisible();
  await outer.getByRole("button", { name: "基础组件", exact: true }).click();
  await expect(first("Model")).toBeVisible();
  await expect(page.getByText(/permission_denied/)).toHaveCount(0);
  await sidebar.getByRole("button", { name: "intake-register" }).click();
  await sidebar.getByRole("button", { name: "来件登记", exact: true }).click();
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  // The page was kept behind the shared ones. Chromium delivers no click to a frame for
  // some 50 ms after it is shown again, so the click is repeated until it arrives.
  await expect(async () => {
    await frame
      .getByRole("button", { name: "打开内核设置" })
      .click({ timeout: 1000 });
    await expect(page).toHaveURL(/view=settings/, { timeout: 1000 });
  }).toPass();
});

test("内核设置通过受信会话加载模型服务商和模板，并发起网页登录", async ({
  page,
}) => {
  let loginRequested = false;
  await page.route("**/rpc", async (route) => {
    const request = route.request().postDataJSON();
    if (request.method !== "codex.auth.start") return route.fallback();
    expect(request.domain_bridge).toBeUndefined();
    loginRequested = true;
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: request.id,
        result: {
          loginId: "browser-fixture",
          authUrl: "https://auth.openai.com/authorize",
        },
      },
    });
  });
  await page
    .context()
    .route("https://auth.openai.com/**", (route) =>
      route.fulfill({ body: "OAuth fixture" }),
    );
  await page.goto("/?domain=software-development");
  await expect(
    page
      .frameLocator("iframe.domain-sandbox-frame")
      .getByRole("heading", { name: "功能开发", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  const openSettings = page
    .frameLocator("iframe.domain-sandbox-frame")
    .getByRole("button", { name: "打开内核设置", exact: true });
  const replyFor = (method: string) =>
    page
      .waitForResponse(
        (response) =>
          new URL(response.url()).pathname === "/rpc" &&
          operationCall(response.request())?.method === method,
      )
      .then(async (response) => {
        expect(response.request().postDataJSON().domain_bridge).toBeUndefined();
        return response.json();
      });
  const catalog = replyFor("query.model_providers");
  const templates = replyFor("query.template_catalog");
  const loginStatus = replyFor("codex.auth.status");
  await openSettings.click();
  for (const reply of await Promise.all([catalog, templates, loginStatus])) {
    expect(reply.error).toBeUndefined();
  }
  await expect(page.getByLabel("模型服务商", { exact: true })).toBeEnabled();
  await expect(
    page.getByRole("heading", { name: "模板定义", exact: true }),
  ).toBeVisible();
  const templatePreview = replyFor("query.template_reset_preview");
  await page.getByRole("button", { name: "重置模板定义", exact: true }).click();
  expect((await templatePreview).error).toBeUndefined();
  const preview = page.getByRole("dialog", { name: "确认重置模板定义" });
  await expect(preview).toBeVisible();
  await preview.press("Escape");

  await page.getByRole("button", { name: "网页登录", exact: true }).click();
  await expect.poll(() => loginRequested).toBe(true);
  await expect(
    page.getByRole("link", { name: "打开官方授权网页" }),
  ).toBeVisible();
});

test.describe("隔离讨论", () => {
  test.use({ offlineDocker: true, forceDomainIframe: true });

  for (const [domain, role] of [
    ["software-development", "software-development.role-analyst"],
    ["intake-register", "intake-register.role.registrar"],
  ]) {
    test(`${domain} 在 iframe 调用会话列表、角色经验和讨论启动`, async ({
      page,
      kernel,
    }) => {
      const replyFor = (method: string) =>
        page.waitForResponse(
          (response) =>
            new URL(response.url()).pathname === "/rpc" &&
            operationCall(response.request())?.method === method,
        );
      const { epoch } = (
        await kernel.rpc("query.domain.active", { domain_id: domain })
      ).result!;
      const created = await kernel.rpc("domain.project.create", {
        domain_id: domain,
        epoch,
        title: "讨论验收",
        command_id: crypto.randomUUID(),
      });
      await page.goto(`/?domain=${domain}&project_id=${created.result!.id}`);
      const frame = page.frameLocator("iframe.domain-sandbox-frame");
      await page
        .locator("aside.sidebar")
        .getByRole("button", { name: "角色讨论", exact: true })
        .click();
      await page
        .getByLabel("讨论范围")
        .selectOption(String(created.result!.id));
      // The list of the scope left behind is cancelled, so its reply has no body.
      const sessions = page.waitForResponse((response) => {
        const call = operationCall(response.request());
        return (
          call?.method === "query.sessions" &&
          call.params?.project_id === created.result!.id
        );
      });
      await frame.getByLabel("讨论角色", { exact: true }).selectOption(role);
      const list = await (await sessions).json();
      expect(list.error).toBeUndefined();
      expect(list.result.sessions).toEqual([]);

      const experience = replyFor("query.role_experience");
      await frame.getByText("角色经验", { exact: true }).click();
      const directory = await (await experience).json();
      expect(directory.error).toBeUndefined();
      expect(directory.result.total).toBe(0);

      const opened = replyFor("session.open");
      const button = frame.getByRole("button", {
        name: "开始 / 续用讨论",
        exact: true,
      });
      await button.click();
      const admission = await (await opened).json();
      expect(admission.error?.data?.code, JSON.stringify(admission)).toBe(
        "docker_daemon_unavailable",
      );
      await expect(button.locator("..").getByRole("alert")).toBeVisible();
    });
  }
});

test("软件开发的隔离页面使用预期的浏览器与 RPC 权限", async ({
  page,
  context,
  kernel,
}) => {
  const response = page.waitForResponse((reply) =>
    new URL(reply.url()).pathname.startsWith("/domain-sandbox/"),
  );
  const capability = page.waitForResponse(
    (reply) =>
      new URL(reply.url()).pathname === "/rpc" &&
      reply.request().postDataJSON()?.method === "query.domain.sandbox",
  );
  const script = page.waitForResponse((reply) => {
    const path = new URL(reply.url()).pathname;
    return (
      path.startsWith("/sandbox-assets/") && path.endsWith("/devdesk-ui.mjs")
    );
  });
  const outer = await page.goto("/?domain=software-development");
  expect(outer?.headers()["content-security-policy"]).toContain(
    "frame-ancestors 'none'",
  );
  expect(outer?.headers()["content-security-policy"]).toContain(
    "connect-src 'self';",
  );
  const frame = page.locator("iframe.domain-sandbox-frame");
  await expect(frame).toHaveAttribute(
    "sandbox",
    "allow-scripts allow-forms allow-modals",
  );
  const headers = (await response).headers();
  expect(headers["content-security-policy"]).toContain("connect-src 'none'");
  expect(headers["content-security-policy"]).toContain("form-action 'none'");
  expect(headers["content-security-policy"]).toContain(
    "frame-ancestors 'self'",
  );
  expect(headers["cache-control"]).toBe("no-store");
  expect(headers["set-cookie"]).toBeUndefined();
  const sessionFlags = (await context.cookies(page.url()))
    .filter(({ name }) => name.startsWith("devdesk_session_"))
    .map(({ httpOnly, sameSite }) => ({ httpOnly, sameSite }));
  expect(sessionFlags).toEqual([{ httpOnly: true, sameSite: "Strict" }]);

  const { methods, bridge_token } = (await (await capability).json()).result;
  expect(methods).toContain("workflow.step.approve");
  const active = await kernel.rpc("query.domain.active");
  const epoch = active.result?.epoch;
  const project = await kernel.rpc("domain.project.create", {
    epoch,
    domain_id: "software-development",
    title: "授权边界测试",
    command_id: crypto.randomUUID(),
  });
  expect(project.result?.id).toBeTruthy();
  const signing = await page.request.post("/rpc", {
    data: {
      jsonrpc: "2.0",
      id: 1,
      method: "workflow.step.approve",
      domain_bridge: bridge_token,
      params: { project_id: project.result?.id },
    },
  });
  expect((await signing.json()).error?.data?.code).toBe("permission_denied");
  const viaService = await page.request.post("/rpc", {
    data: {
      jsonrpc: "2.0",
      id: 2,
      method: "service.command",
      domain_bridge: bridge_token,
      params: {
        project_id: project.result?.id,
        service: "software-development.intake",
        version: 1,
        operation: "feature.execution.step.approve",
        input: {},
      },
    },
  });
  expect((await viaService.json()).error?.data?.code).toBe(
    "operator_confirmation_required",
  );
  expect(methods).toEqual(
    expect.arrayContaining([
      "query.project_directory",
      "query.repository",
      "query.sessions",
      "query.archived_work_cache",
      "query.workflow",
      "query.workflow_driver",
      "query.work_configuration",
      "repository.refresh",
      "repository.reconcile",
      "workflow.create",
      "workflow.draft.update",
      "workflow.publish",
      "interaction.answer",
      "integration.project.bind",
      "orchestration.open",
      "document.revise",
      "context.update",
    ]),
  );
  expect(methods).not.toContain("codex.auth.start");
  expect(methods).not.toContain("configuration.templates.reset");
  expect(methods).not.toContain("models.list");
  expect(methods).not.toContain("settings.update");
  expect(methods).not.toContain("github.configure_auth");
  expect(methods).not.toContain("credentials.configure");
  expect(methods).not.toContain("domain.trust.add");
  expect(methods).not.toContain("extension.external.register");
  const shared = await script;
  expect(shared.ok()).toBe(true);
  expect(shared.headers()["cross-origin-resource-policy"]).toBe("cross-origin");

  const content = frame.contentFrame();
  await expect(
    content.getByRole("heading", { name: "功能开发", exact: true }),
  ).toBeVisible();
  expect(await content.locator("html").evaluate(() => self.origin)).toBe(
    "null",
  );
  await page
    .locator("aside.sidebar")
    .getByRole("button", { name: "角色讨论", exact: true })
    .click();
  await page.getByLabel("讨论范围").selectOption(String(project.result!.id));
  await content
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-analyst");
  await expect(content.getByLabel("Agent", { exact: true })).toHaveValue(
    defaultAnalyst,
  );
  await expect(page).toHaveURL(/tab=discussion/);
});

test(
  "隔离页面启动失败后可在当前项目重试并替换原租约",
  { tag: "@kernel-reliability" },
  async ({ page, kernel }) => {
    const domain = "software-development";
    const active = await kernel.rpc("query.domain.active", {
      domain_id: domain,
    });
    const project = await kernel.rpc("domain.project.create", {
      domain_id: domain,
      epoch: active.result!.epoch,
      command_id: crypto.randomUUID(),
      title: "隔离页面恢复验收",
    });
    expect(project.error).toBeUndefined();
    const url = `/?domain=${domain}&project_id=${project.result!.id}`;
    const iframeDocument = () =>
      page.waitForResponse((reply) =>
        new URL(reply.url()).pathname.startsWith(`/domain-sandbox/${domain}/`),
      );
    const blocked = page.waitForEvent("requestfailed", {
      predicate: (request) =>
        new URL(request.url()).pathname.endsWith("/shared/domain-sandbox.mjs"),
    });
    await page.route(
      "**/sandbox-assets/*/shared/domain-sandbox.mjs",
      (route) => route.abort(),
      {
        times: 1,
      },
    );
    const firstDocument = iframeDocument();
    await page.goto(url);
    const first = await firstDocument;
    expect(first.ok()).toBe(true);
    await blocked;
    await expect(page.getByRole("alert")).toContainText("领域页面载入超时");
    const recoveredDocument = iframeDocument();
    await page.getByRole("button", { name: "重试加载", exact: true }).click();
    const recovered = await recoveredDocument;
    expect(recovered.ok()).toBe(true);
    expect(recovered.url()).not.toBe(first.url());
    await expect
      .poll(async () => (await page.request.get(first.url())).status())
      .toBe(404);
    await expect(
      page.locator("aside.sidebar").getByLabel("当前项目"),
    ).toHaveValue(String(project.result!.id));
    await expect(
      page
        .frameLocator("iframe.domain-sandbox-frame")
        .getByRole("heading", { name: "功能开发", exact: true }),
    ).toBeVisible();
  },
);

test(
  "隔离 RPC 拒绝宿主管理和跨领域项目，原会话仍可读取当前项目",
  { tag: "@kernel-reliability" },
  async ({ page, kernel }) => {
    async function createProject(domain_id: string) {
      const result = await kernel.rpc("query.domain.active", { domain_id });
      const epoch = result.result!.epoch;
      const project = await kernel.rpc("domain.project.create", {
        domain_id,
        epoch,
        command_id: crypto.randomUUID(),
        title: domain_id,
      });
      expect(project.error).toBeUndefined();
      return { epoch, project_id: project.result!.id };
    }
    const domain = "intake-register";
    const intakeProject = await createProject(domain);
    const engineering = await createProject("software-development");
    const capability = page.waitForResponse(
      (reply) =>
        new URL(reply.url()).pathname === "/rpc" &&
        reply.request().postDataJSON()?.method === "query.domain.sandbox",
    );
    await page.goto(
      `/?domain=${domain}&project_id=${intakeProject.project_id}`,
    );
    await expect(
      page
        .frameLocator("iframe.domain-sandbox-frame")
        .getByRole("heading", { name: "来件登记", exact: true }),
    ).toBeVisible();
    const lease = (await (await capability).json()).result;
    const read = async (method: string, params: object) => {
      const reply = await page.request.post("/rpc", {
        data: {
          jsonrpc: "2.0",
          id: crypto.randomUUID(),
          method,
          params,
          domain_bridge: lease.bridge_token,
        },
      });
      return reply.json();
    };
    for (const [method, params] of [
      ["query.domain.installed", {}],
      ["query.project_directory", { project_id: engineering.project_id }],
    ] as const) {
      expect((await read(method, params)).error?.data.code).toBe(
        "permission_denied",
      );
    }
    const allowed = await read("query.project_directory", {
      project_id: intakeProject.project_id,
    });
    expect(allowed.error).toBeUndefined();
    expect(allowed.result.projects.map(({ id }: { id: string }) => id)).toEqual(
      [intakeProject.project_id],
    );
  },
);

test("停用领域后撤回隔离页面的资产访问，其他领域仍可打开", async ({
  page,
  kernel,
}) => {
  const domain = "software-development";
  const asset = page.waitForResponse((reply) => {
    const path = new URL(reply.url()).pathname;
    return (
      path.startsWith("/sandbox-assets/") &&
      path.endsWith("/domain/ui/web/workbench.mjs")
    );
  });
  await page.goto(`/?domain=${domain}`);
  const frame = page.locator(`iframe[src^="/domain-sandbox/${domain}/"]`);
  await expect(frame).toBeVisible();
  const before = await asset;
  expect(before.ok()).toBe(true);

  const status = await kernel.rpc("query.domain.active", { domain_id: domain });
  expect(status.error).toBeUndefined();
  const current = status.result!;
  const stopped = await kernel.rpc("domain.deactivate", {
    digest: (current.active as { digest: string }).digest,
    epoch: current.epoch,
  });
  expect(stopped.error).toBeUndefined();
  await expect(frame).toHaveCount(0);
  const after = await page.request.get(before.url());
  expect(after.status()).toBe(404);

  await page.goto("/?domain=intake-register");
  await expect(
    page
      .frameLocator("iframe.domain-sandbox-frame")
      .getByRole("heading", { name: "来件登记", exact: true }),
  ).toBeVisible();
});

test(
  "来件隔离工作台发起项目执行并跨浏览器会话打开同一执行",
  { tag: "@kernel-reliability" },
  async ({ page, browser, kernel }) => {
    await page.goto("/?domain=intake-register");
    const frame = page.frameLocator("iframe.domain-sandbox-frame");
    const sidebar = page.locator("aside.sidebar");
    await sidebar
      .getByRole("button", { name: "新建登记项目", exact: true })
      .click();
    await frame
      .getByRole("textbox", { name: "登记项目名称" })
      .fill("沙箱验收登记");
    await frame.getByRole("button", { name: "创建", exact: true }).click();
    await page.waitForURL((url) => Boolean(url.searchParams.get("project_id")));
    const project = sidebar.getByLabel("当前项目");
    const projectId = new URL(page.url()).searchParams.get("project_id")!;
    await expect(project).toHaveValue(projectId);
    await project.selectOption("");
    await expect(
      frame.getByRole("heading", { name: "尚未选择登记项目" }),
    ).toBeVisible();
    await project.selectOption(projectId);
    await expect(page).toHaveURL(new RegExp(projectId));
    const observer = await browser.newPage();
    try {
      await kernel.authenticate(observer.context());
      await observer.goto(page.url());
      const other = observer.frameLocator("iframe.domain-sandbox-frame");
      const list = other.getByRole("region", { name: "来件列表" });
      await expect(list).toBeVisible();
      const letter = list.getByRole("button", {
        name: "SANDBOX-LETTER-001",
        exact: true,
      });
      await expect(letter).toHaveCount(0);

      await frame
        .getByRole("heading", { name: "新建来件", exact: true })
        .click();
      await frame
        .getByLabel("来件标题", { exact: true })
        .fill("SANDBOX-LETTER-001");
      await frame
        .getByRole("button", { name: "录入来件", exact: true })
        .click();
      await expect(letter).toBeVisible();
      const starting = page.waitForResponse(
        (reply) =>
          new URL(reply.url()).pathname === "/rpc" &&
          reply.request().postDataJSON()?.method === "domain.workflow.start",
      );
      await frame
        .getByRole("button", { name: "发起登记流程", exact: true })
        .click();
      const started = (await (await starting).json()).result;
      expect(started.project_id).toBe(projectId);
      await letter.click();
      await list.getByRole("button", { name: "登记流程", exact: true }).click();
      await expect
        .poll(() => new URL(observer.url()).searchParams.get("root"))
        .toBe(started.execution_id);
      await expect(
        other
          .getByRole("region", { name: "项目工作" })
          .getByText("核对并登记", { exact: true }),
      ).toBeVisible();
      await expect(other.getByText(/permission_denied/)).toHaveCount(0);
      const selected = await kernel.rpc("query.domain.active", {
        domain_id: "intake-register",
      });
      const execution = await kernel.rpc("query.domain.workflow", {
        epoch: selected.result!.epoch,
        domain_id: "intake-register",
        project_id: projectId,
        execution_id: started.execution_id,
      });
      expect(execution.error).toBeUndefined();
      expect((execution.result?.record as { id: string }).id).toBe(
        started.execution_id,
      );
      page.once("dialog", (dialog) => dialog.accept());
      await frame.getByRole("button", { name: "取消登记" }).click();
      await expect(
        frame.getByRole("button", { name: "发起登记流程" }),
      ).toBeVisible();
      const restart = page.waitForResponse(
        (r) => r.request().postDataJSON()?.method === "domain.workflow.start",
      );
      await frame.getByRole("button", { name: "发起登记流程" }).click();
      const resumed = (await (await restart).json()).result;
      expect(resumed.execution_id).not.toBe(started.execution_id);
    } finally {
      await observer.close();
    }
    await sidebar
      .getByRole("button", { name: "执行与交付", exact: true })
      .click();
    await expect(
      frame.getByRole("heading", { name: "执行与交付", exact: true }),
    ).toBeVisible();
  },
);

test("父桥的事件授权仅适用于租约绑定的项目范围与代次", async ({
  page,
  kernel,
}) => {
  const domain_id = "intake-register";
  const active = await kernel.rpc("query.domain.active", { domain_id });
  const software = await kernel.rpc("query.domain.active", {
    domain_id: "software-development",
  });
  const epoch = Number(active.result?.epoch);
  const a = await kernel.rpc("domain.project.create", {
    domain_id,
    epoch,
    command_id: crypto.randomUUID(),
    title: "父桥授权项目",
  });
  const b = await kernel.rpc("domain.project.create", {
    domain_id: "software-development",
    epoch: software.result?.epoch,
    command_id: crypto.randomUUID(),
    title: "另一领域项目",
  });
  expect(a.error).toBeUndefined();
  expect(b.error).toBeUndefined();
  const digest = (active.result?.active as { digest: string }).digest;
  const lease = await kernel.rpc("query.domain.sandbox", {
    domain_id,
    epoch,
    digest,
    contribution: "intake-register.letters",
  });
  expect(lease.error).toBeUndefined();
  const bridge = String(lease.result?.bridge_token);
  const opened = await page.request.get("/");
  expect(opened.ok()).toBe(true);
  const authorize = (project: unknown, generation: number) =>
    page.request
      .head(`/events?project_id=${project}&domain_epoch=${generation}`, {
        headers: { "x-devdesk-domain-bridge": bridge },
      })
      .then((response) => response.status());

  expect(await authorize(a.result?.id, epoch)).toBe(204);
  expect(await authorize(b.result?.id, epoch)).toBe(403);
  expect(await authorize(a.result?.id, epoch + 10)).toBe(403);
  expect(
    (await kernel.rpc("domain.sandbox.release", { bridge_token: bridge }))
      .result?.released,
  ).toBe(true);
  expect(await authorize(a.result?.id, epoch)).toBe(403);
});
