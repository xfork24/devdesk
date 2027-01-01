import { shipped } from "../support/shipped";
import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures";
import { workbenchCall } from "../support/domain";
import { selectWidths } from "../support/select-sizing";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

async function rpc(page: Page, method: string, params: any = {}) {
  const result = await page.request
    .post("/rpc", { data: await workbenchCall(page, method, params) })
    .then((r) => r.json());
  expect(result.error, JSON.stringify(result)).toBeUndefined();
  return result.result;
}

test("四种调度模式逐个保存并在重载后使用精确项目修订", async ({ page }) => {
  await page.goto("/?domain=software-development");
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "调度方式回归", repository: "fixture/modes" },
  });
  await page.goto(
    `/?tab=projects&project_id=${encodeURIComponent(project.id)}`,
  );
  const panel = page.getByRole("region", { name: "项目配置" });
  const mode = panel.getByLabel("默认调度模式", { exact: true });
  const save = panel.getByRole("button", { name: "保存项目配置", exact: true });
  const revisions = new Set<string>();
  for (const selected of ["manual", "rust", "agent-workflow", "agent-auto"]) {
    await mode.selectOption(selected);
    await save.click();
    await expect(save.locator("..").getByRole("status")).toHaveText(
      "项目配置已保存。",
    );
    const { configuration } = await rpc(page, "query.project_configuration", {
      project_id: project.id,
    });
    expect(configuration.data.orchestration).toEqual({ mode: selected });
    revisions.add(configuration.id);
    await page.reload();
    await expect(mode).toHaveValue(selected);
  }
  expect(revisions.size).toBe(4);
});

test("主管单轮协调超时位于编排 Agent 右侧并随项目配置保存", async ({
  page,
}) => {
  await page.goto("/?domain=software-development");
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "主管协调超时", repository: "fixture/manager-timeout" },
  });
  await page.goto(
    `/?tab=projects&project_id=${encodeURIComponent(project.id)}`,
  );
  const panel = page.getByRole("region", { name: "项目配置" });
  const timeout = panel.getByRole("spinbutton", {
    name: "主管单轮协调超时（分钟）",
  });
  const agent = panel.getByLabel("编排 Agent", { exact: true });
  await expect(timeout).toHaveValue("30");
  const agentBox = (await agent.boundingBox())!;
  const timeoutBox = (await timeout.boundingBox())!;
  expect(timeoutBox.y).toBeCloseTo(agentBox.y, 0);
  expect(timeoutBox.x).toBeGreaterThan(agentBox.x + agentBox.width);

  await timeout.fill("45");
  const save = panel.getByRole("button", { name: "保存项目配置", exact: true });
  await save.click();
  await expect(save.locator("..").getByRole("status")).toHaveText(
    "项目配置已保存。",
  );
  const saved = await rpc(page, "query.project_configuration", {
    project_id: project.id,
  });
  expect(saved.configuration.data.manager_turn_timeout_minutes).toBe(45);
  await page.evaluate(() => localStorage.clear());
  await page.reload();
  await expect(timeout).toHaveValue("45");
});

test("没有回归入口的项目写明会跳过回归，保存和重载后一致", async ({ page }) => {
  await page.goto("/?domain=software-development");
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "没有回归入口", repository: "fixture/no-regression" },
  });
  await page.goto(`/?tab=projects&project_id=${project.id}`);
  const panel = page.getByRole("region", { name: "项目配置" });
  const tests = panel.getByRole("group", { name: "项目测试", exact: true });
  const save = panel.getByRole("button", { name: "保存项目配置", exact: true });
  const skipped = "未配置（执行时将自动跳过回归步骤）";
  await expect(tests).toContainText(skipped);
  await save.click();
  await expect(save.locator("..").getByRole("status")).toContainText(
    "项目配置已保存",
  );
  const saved = await rpc(page, "query.project_configuration", {
    project_id: project.id,
  });
  expect(saved.configuration.data.test_configuration).toMatchObject({
    regression: null,
  });
  await page.reload();
  await expect(tests).toContainText(skipped);
});

test("Standard 决定入口，项目覆盖保存来源与差异并在重载后恢复", async ({
  page,
}, info) => {
  await page.goto("/?domain=software-development");
  if (
    (await page.request.get("/capabilities").then((r) => r.json()))
      .setup_required
  ) {
    await page
      .getByLabel("数据目录")
      .fill(mkdtempSync(join(tmpdir(), "devdesk-standard-overrides-")));
    await page.getByRole("button", { name: "初始化 / 打开数据集" }).click();
    await expect(page.getByLabel("数据目录")).toHaveCount(0);
  }
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: {
      title: "项目规范覆盖",
      repository: "fixture/standard-overrides",
    },
  });
  const defaults = await rpc(page, "query.configuration_defaults", {
    project_id: project.id,
  });
  const catalog = await rpc(page, "query.configurations", {
    kind: "spec",
    include_history: true,
    limit: 100,
    project_id: project.id,
  });
  const spec = catalog.records.find(
    (r: any) => r.id === shipped("software-development.spec-stage-prd"),
  );
  const generation = await rpc(page, "query.template_catalog");
  const replacement = await rpc(page, "spec.revise", {
    command_id: crypto.randomUUID(),
    target: spec.id,
    expected_revision: spec.revision,
    expected_catalog_generation: generation.generation,
    payload: {
      name: "项目 PRD 定制规范",
      data: { ...spec.data, body: spec.data.body + "\n确认本项目的新增要求。" },
    },
  });
  await page.reload();
  await page.goto(
    `/?tab=projects&project_id=${encodeURIComponent(project.id)}`,
  );
  const panel = page.getByRole("region", { name: "项目配置" });
  await expect(panel.getByLabel("项目 Workflow", { exact: true })).toHaveCount(
    0,
  );
  await expect(panel.getByLabel("基础 Standard", { exact: true })).toHaveValue(
    defaults.standard_ref,
  );
  await expect(panel.getByLabel("默认启动入口")).toHaveCount(0);
  await expect(
    panel.getByText("查看规范审计快照", { exact: true }),
  ).toHaveCount(0);
  const save = panel.getByRole("button", { name: "保存项目配置", exact: true });
  await expect(save).toBeEnabled();
  await expect(
    panel.getByRole("group", { name: "项目测试", exact: true }),
  ).toContainText("未配置（执行时将自动跳过回归步骤）");
  await expect(
    panel.getByLabel("项目测试配置", { exact: true }),
  ).not.toBeVisible();
  await save.click();
  await expect(save.locator("..").getByRole("status")).toContainText(
    "项目配置已保存",
  );
  await expect(
    page.getByText("可恢复领域默认配置", { exact: true }),
  ).toHaveCount(0);
  const statusLine = page.locator(".sd-project-status");
  // A project without a regression entry is complete: the step is skipped.
  await expect(statusLine).toContainText("项目配置：已保存且有效");
  await expect(statusLine).toHaveCSS("margin-top", "0px");
  await expect(statusLine).toHaveCSS("margin-bottom", "0px");
  await expect(panel.getByText(/^当前 Standard：/)).toHaveCount(0);
  const initial = await rpc(page, "query.project_configuration", {
    project_id: project.id,
  });
  expect(initial.configuration.data.standard_ref).toBe(defaults.standard_ref);
  expect(initial.configuration.data.workflow_ref).toBe(defaults.workflow_ref);
  expect(initial.configuration.data.test_configuration.regression).toBeNull();
  expect(initial.configuration.data.test_configuration.independent_runner).toBe(
    "node_test",
  );
  const regression = {
    runner: "node_test",
    files: ["tests/fixture.test.mjs"],
    timeout_seconds: 60,
  };
  await panel.getByText("手动调整测试配置", { exact: true }).click();
  const input = panel.getByRole("textbox", {
    name: "项目测试配置",
    exact: true,
  });
  await input.fill(
    JSON.stringify({
      ...initial.configuration.data.test_configuration,
      regression,
    }),
  );
  await save.click();
  await expect(statusLine).toContainText("项目配置：已保存且有效");
  await expect
    .poll(async () => {
      const { configuration } = await rpc(page, "query.project_configuration", {
        project_id: project.id,
      });
      return configuration.data.test_configuration.regression;
    })
    .toMatchObject(regression);
  const sandbox = await rpc(page, "query.configuration_index", {
    kind: "sandbox",
    project_id: project.id,
    limit: 100,
  });
  expect(sandbox.records.map((row: any) => row.name).sort()).toEqual([
    "Docker Sandbox",
    "Docker Sandbox with Rust",
  ]);

  await expect(panel.getByLabel("编排 Agent", { exact: true })).toBeVisible();
  const orchestration = panel.locator(".project-orchestration-fields select");
  const orchestrationBoxes = await orchestration.evaluateAll((nodes) =>
    nodes.map((node) => {
      const { x, y, width } = node.getBoundingClientRect();
      return { x, y, width };
    }),
  );
  expect(orchestrationBoxes).toHaveLength(5);
  expect(new Set(orchestrationBoxes.slice(0, 4).map((box) => box.y)).size).toBe(
    1,
  );
  expect(new Set(orchestrationBoxes.slice(4).map((box) => box.y)).size).toBe(1);
  expect(orchestrationBoxes[4].y).toBeGreaterThan(orchestrationBoxes[0].y);
  const roles = panel.getByRole("group", { name: "流程所需 Role → Agent" });
  const roleBoxes = await roles.locator("select").evaluateAll((nodes) =>
    nodes.map((node) => {
      const { x, y } = node.getBoundingClientRect();
      return { x, y };
    }),
  );
  expect(roleBoxes.length).toBeGreaterThan(1);
  expect(roleBoxes[0].y).toBe(roleBoxes[1].y);
  expect(roleBoxes[1].x).toBeGreaterThan(roleBoxes[0].x);
  const agentWidths = await Promise.all(
    (await roles.locator("select").all()).map((select) =>
      select.evaluate(selectWidths),
    ),
  );
  for (const agent of agentWidths) {
    expect(agent.width).toBeCloseTo(agent.intrinsic, 0);
  }
  await panel.getByText("项目覆盖（0 项）", { exact: true }).click();
  const kind = panel.getByLabel("规范类型", { exact: true });
  const source = panel.getByLabel("要覆盖的规范项", { exact: true });
  const target = panel.getByLabel("替换为", { exact: true });
  await expect(source).toBeDisabled();
  await expect(source.locator("option")).toHaveCount(1);
  await expect(target.locator("option")).toHaveCount(1);
  const baseline = await rpc(page, "query.standard", {
    id: defaults.standard_ref,
    project_id: project.id,
    limit: 1000,
  });
  for (const type of ["workflow", "delivery_type", "spec"]) {
    await kind.selectOption(type);
    const available = await rpc(page, "query.configuration_index", {
      kind: type,
      local: true,
      include_history: true,
      limit: 1000,
      project_id: project.id,
    });
    await expect(source.locator("option")).toHaveCount(
      baseline.nodes.filter((node: any) => node.kind === type).length + 1,
    );
    await target.focus();
    const expected = [
      "",
      ...available.records.map((item: { id: string }) => item.id),
    ].sort();
    await expect
      .poll(() =>
        target
          .locator("option")
          .evaluateAll((rows) =>
            rows.map((row) => (row as HTMLOptionElement).value).sort(),
          ),
      )
      .toEqual(expected);
  }
  const overrideBoxes = await panel
    .locator("details .sd-project-configuration-row select")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getBoundingClientRect().y),
    );
  expect(overrideBoxes).toHaveLength(3);
  expect(new Set(overrideBoxes).size).toBe(1);
  await source.selectOption(spec.id);
  await target.focus();
  await expect(target.locator(`option[value="${spec.id}"]`)).toHaveCount(0);
  await target.selectOption(replacement.id);
  await panel.getByRole("button", { name: "添加覆盖", exact: true }).click();
  await expect(save).toBeEnabled();
  await expect(
    panel.getByText("保存前查看来源与差异", { exact: true }),
  ).toHaveCount(0);
  await expect(panel.locator(".standard-diff")).toHaveCount(0);
  await save.click();
  await expect(
    page.getByText("项目配置和覆盖项已保存。", { exact: true }),
  ).toBeVisible();
  const selected = await rpc(page, "query.project_configuration", {
    project_id: project.id,
    view: "selection",
  });
  const saved = selected.configuration.data;
  expect(saved.standard_ref).toBe(defaults.standard_ref);
  const overrides = [{ source_ref: spec.id, replacement_ref: replacement.id }];
  expect(saved.standard_provenance.overrides).toEqual(overrides);
  const effective = await rpc(page, "query.project_standard_preview", {
    project_id: project.id,
    standard_ref: saved.standard_ref,
    harness_permission_ref: saved.harness_permission_ref,
    standard_overrides: overrides,
  });
  expect(effective.provenance.base_standard_ref).toBe(defaults.standard_ref);
  expect(effective.provenance.snapshot_digest).toBe(
    saved.standard_provenance.snapshot_digest,
  );
  expect(effective.default_workflow_ref).toBe(saved.workflow_ref);
  expect(effective.provenance.diff.equal).toBe(false);
  const refs = effective.snapshot.nodes.map((node: any) => node.reference);
  expect(refs).toContain(replacement.id);
  expect(refs).not.toContain(spec.id);
  await page.reload();
  await expect(panel.getByLabel("基础 Standard", { exact: true })).toHaveValue(
    defaults.standard_ref,
  );
  await panel.getByText("项目覆盖（1 项）", { exact: true }).click();
  // Each side of the override names its revision and links to it.
  for (const text of [spec.id, `→ ${replacement.id}`])
    await expect(panel.getByText(text).first()).toBeVisible();
  for (const reference of [spec.id, replacement.id])
    await expect(
      panel.getByRole("link", { name: `查看 ${reference}`, exact: true }),
    ).toBeVisible();
  await expect(save).toBeEnabled();
  await expect(panel.getByText(/^当前项目快照：/)).toHaveCount(0);
  await expect(panel.getByLabel("默认启动入口")).toHaveCount(0);
  await expect(
    panel.getByText("查看规范审计快照", { exact: true }),
  ).toHaveCount(0);
  await page.screenshot({
    path: info.outputPath("project-standard-overrides.png"),
    fullPage: true,
  });
  await panel
    .getByRole("button", { name: `移除覆盖 ${spec.id}`, exact: true })
    .click();
  await expect(save).toBeEnabled();
  await save.click();
  await expect(
    page.getByText("项目配置已保存。", { exact: true }),
  ).toBeVisible();
  const reverted = await rpc(page, "query.project_configuration", {
    project_id: project.id,
  });
  const restored = await rpc(page, "query.standard", {
    id: reverted.configuration.data.standard_ref,
    project_id: project.id,
  });
  expect(reverted.configuration.data.standard_ref).toBe(defaults.standard_ref);
  expect(restored.provenance).toBeNull();
  await expect(panel.getByText(/^当前 Standard：/)).toHaveCount(0);
  await kind.selectOption("workflow");
  const workflow = baseline.nodes.find((node: any) => node.kind === "workflow");
  await source.selectOption(workflow.reference);
  await kind.selectOption("");
  await expect(source).toHaveValue("");
  await expect(source).toBeDisabled();
  await expect(source.locator("option")).toHaveCount(1);
  await expect(target).toHaveValue("");
  await expect(target.locator("option")).toHaveCount(1);

  await page.setViewportSize({ width: 600, height: 900 });
  const narrowRoles = await roles.locator("select").evaluateAll((nodes) =>
    nodes.map((node) => {
      const { x, y, right } = node.getBoundingClientRect();
      return { x, y, right };
    }),
  );
  expect(new Set(narrowRoles.map((box) => box.y)).size).toBeGreaterThan(1);
  expect(narrowRoles.every((box) => box.x >= 0 && box.right <= 600)).toBe(true);
  await page.screenshot({
    path: info.outputPath("project-standard-overrides-mobile.png"),
    fullPage: true,
  });
});

test("RSI 预设只填入草稿，保存后平台主管、七个岗位和选定调度保持不变", async ({
  page,
}) => {
  await page.goto("/?domain=software-development");
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "DevDesk RSI", repository: "fixture/rsi" },
  });
  await page.goto(
    `/?tab=projects&project_id=${encodeURIComponent(project.id)}`,
  );
  const panel = page.getByRole("region", { name: "项目配置" });
  const mode = panel.getByLabel("默认调度模式", { exact: true });
  const manager = panel.getByLabel("编排 Agent", { exact: true });
  const astra = shipped(
    "software-development.agent-team-manager-codex-gpt-6-3-astra-high",
  );
  await expect(manager).not.toHaveValue(astra);
  const query = () =>
    rpc(page, "query.project_configuration", { project_id: project.id });
  const before = await query();
  await mode.selectOption("rust");
  await panel.getByRole("button", { name: "填入 RSI 调度和岗位" }).click();
  await expect(mode).toHaveValue("agent-auto");
  await expect(manager).toHaveValue(astra);
  expect((await query()).configuration?.id).toBe(before.configuration?.id);
  const save = panel.getByRole("button", { name: "保存项目配置", exact: true });
  await save.click();
  await expect(save.locator("..").getByRole("status")).toHaveText(
    "项目配置已保存。",
  );
  const data = (await query()).configuration.data;
  expect(data.orchestration.mode).toBe("agent-auto");
  expect(data.manager_turn_timeout_minutes).toBe(30);
  const agents = Object.values(data.role_agent_bindings);
  for (const identity of [
    "gpt-6-2-sol-analyst",
    "gpt-6-2-sol-architect",
    "gpt-6-2-sol-developer",
    "product-project-manager-codex-gpt-6-2-sol-high",
    "gpt-6-2-sol-reviewer",
    "gpt-6-2-sol-tester",
  ])
    expect(agents).toContain(shipped("software-development.agent-" + identity));
  expect(agents).toContain(astra);
  expect(data.role_agent_bindings["builtin-devdesk-role-administrator:2"]).toBe(
    shipped("builtin-devdesk-agent-administrator-codex-gpt-6-3-astra"),
  );
  await page.reload();
  await expect(manager).toHaveValue(astra);
  await expect(mode).toHaveValue("agent-auto");
});

test("新登记的 RSI 项目预填项目名和全自动主管，允许主动改选", async ({
  page,
}) => {
  await page.goto("/?domain=software-development");
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "普通项目", repository: "fixture/ordinary" },
  });
  await page.goto(
    `/?tab=projects&project_id=${encodeURIComponent(project.id)}`,
  );
  await page.getByText("集成新项目", { exact: true }).click();
  await page.getByLabel("GitHub 仓库", { exact: true }).fill("fixture/rsi-new");
  await page.getByLabel("用于 DevDesk RSI 研发").check();
  await page.getByRole("button", { name: "登记项目并配置" }).click();
  const panel = page.getByRole("region", { name: "项目配置" });
  await expect(
    panel.getByRole("heading", { name: "DevDesk RSI · 配置" }),
  ).toBeVisible();
  const mode = panel.getByLabel("默认调度模式", { exact: true });
  const manager = panel.getByLabel("编排 Agent", { exact: true });
  await expect(manager).toHaveValue(
    shipped("software-development.agent-team-manager-codex-gpt-6-3-astra-high"),
  );
  await expect(mode).toHaveValue("agent-auto");
  await mode.selectOption("manual");
  const save = panel.getByRole("button", { name: "保存项目配置", exact: true });
  await save.click();
  await expect(save.locator("..").getByRole("status")).toHaveText(
    "项目配置已保存。",
  );
  await page.reload();
  await expect(mode).toHaveValue("manual");
});
