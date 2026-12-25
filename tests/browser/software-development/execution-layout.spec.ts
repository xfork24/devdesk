import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures";
import { workbenchCall } from "../support/domain";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
async function rpc(page: Page, method: string, params: any = {}) {
  const r = await page.request
    .post("/rpc", { data: await workbenchCall(page, method, params) })
    .then((r) => r.json());
  expect(r.error, JSON.stringify(r)).toBeUndefined();
  return r.result;
}
async function setup(page: Page) {
  await page.goto("/?domain=software-development");
  if (
    (await page.request.get("/capabilities").then((r) => r.json()))
      .setup_required
  ) {
    await page
      .getByLabel("数据目录")
      .fill(mkdtempSync(join(tmpdir(), "devdesk-stage-rows-")));
    await page.getByRole("button", { name: "初始化 / 打开数据集" }).click();
    await expect(page.getByLabel("数据目录")).toHaveCount(0);
  }
}
test.afterEach(async ({ page }) => {
  await page.unrouteAll({ behavior: "ignoreErrors" });
});

test("通用工作流按阶段排列，真实子流程内联展开且折叠可恢复", async ({
  page,
}, info) => {
  await setup(page);
  const context: { project_id?: string } = {};
  const command = (
    method: string,
    payload: any,
    target?: string,
    revision?: number,
  ) =>
    rpc(page, method, {
      ...context,
      command_id: crypto.randomUUID(),
      target,
      expected_revision: revision,
      payload,
    });
  async function publish(name: string, document: any) {
    const draft = await command("workflow.create", { name, document });
    return command("workflow.publish", {}, draft.id, draft.revision);
  }
  const child = await publish("可复用确认", {
    schema_version: 6,
    stages: [{ key: "inside", name: "内部阶段" }],
    steps: [
      {
        key: "inspect",
        name: "检查原始材料",
        stage: "inside",
        executor: { type: "control" },
        confirmation: "human",
      },
    ],
  });
  const parent = await publish("布局流程", {
    schema_version: 6,
    stages: [
      { key: "one", name: "业务阶段一" },
      { key: "two", name: "业务阶段二" },
    ],
    steps: [
      {
        key: "nested",
        name: "处理子流程",
        stage: "one",
        executor: { type: "workflow", workflow_ref: child.id },
      },
      {
        key: "done",
        name: "结束处理",
        stage: "two",
        executor: { type: "control" },
        dependencies: ["nested"],
      },
    ],
  });
  const project = await command("project.create", { title: "布局项目" });
  context.project_id = project.id;
  const started = await command(
    "workflow.start",
    {
      workflow_ref: parent.id,
      role_agent_bindings: {},
      orchestration: { mode: "manual" },
    },
    project.id,
    (await rpc(page, "query.workspace", { project_id: project.id }))
      .active_project.revision,
  );
  const current = await rpc(page, "query.workflow_instance", {
    project_id: project.id,
    id: started.id,
  });
  await rpc(page, "workflow.step.dispatch", {
    project_id: project.id,
    command_id: crypto.randomUUID(),
    target: started.id,
    expected_revision: current.record.revision,
    payload: {
      step: "nested",
      plan_revision_id: current.runtime.active_plan_revision_id,
      control_version: current.runtime.control_version,
    },
  });
  const parentRuntime = await rpc(page, "query.workflow_instance", {
    project_id: project.id,
    id: started.id,
    view: "status",
  });
  const childRuntime = await rpc(page, "query.workflow_instance", {
    project_id: project.id,
    id: parentRuntime.children[0].id,
    view: "status",
  });
  const inspect = childRuntime.runtime.steps[0];
  await command(
    "workflow.step.dispatch",
    {
      execution_id: inspect.id,
      plan_revision_id: childRuntime.runtime.active_plan_revision_id,
      control_version: childRuntime.runtime.control_version,
      expected_step_revision: childRuntime.step_revisions[inspect.id],
    },
    childRuntime.record.id,
    childRuntime.record.revision,
  );
  await page.goto(`/?tab=execution&detail=overview&project_id=${project.id}`);
  await expect(
    page.getByRole("tablist", { name: "执行详情" }).getByRole("tab"),
  ).toHaveText(["团队主管", "工作流程", "材料", "执行记录"]);
  const runtime = page.getByRole("region", { name: "当前工作流", exact: true });
  const progress = runtime.getByRole("list", { name: "执行阶段进度" });
  await expect(progress.getByRole("listitem")).toHaveCount(2);
  await expect(progress.locator(".workflow-stage-arrow")).toHaveCount(1);
  const stageTops = await progress
    .getByRole("listitem")
    .evaluateAll((items) =>
      items.map((item) => item.getBoundingClientRect().top),
    );
  expect(new Set(stageTops).size).toBe(1);
  await expect(
    page.getByRole("button", { name: /(?:展开|收起)步骤与操作/ }),
  ).toHaveCount(0);
  await expect(runtime.locator(".sd-work-standard")).toHaveCount(0);
  await expect(page.getByRole("region", { name: "团队主管协作" })).toHaveCount(
    0,
  );
  // 执行阶段默认展开，步骤详情与子流程按需展开。
  const stageOne = runtime
    .locator(".workflow-stage-toggle")
    .filter({ hasText: "业务阶段一" });
  const stageTwo = runtime
    .locator(".workflow-stage-toggle")
    .filter({ hasText: "业务阶段二" });
  await expect(stageOne).toBeVisible();
  await expect(stageTwo).toBeVisible();
  await expect(stageOne).toHaveAttribute("aria-expanded", "true");
  const stages = await runtime
    .locator(":scope > .workflow-stage-row")
    .first()
    .boundingBox();
  expect(stages).toBeTruthy();
  const nested = runtime.getByRole("article", {
    name: "步骤 · 处理子流程",
    exact: true,
  });
  await nested.locator(".workflow-step-toggle").click();
  const childToggle = runtime.getByRole("button", { name: /子流程 ·.*展开/ });
  await expect(childToggle).toBeVisible();
  await childToggle.click();
  const childRegion = page.getByRole("region", {
    name: "子流程进度",
    exact: true,
  });
  await expect(childRegion).toBeVisible();
  // 子流程实例内的执行阶段同样默认展开。
  await expect(
    childRegion.locator(".workflow-stage-toggle").first(),
  ).toHaveAttribute("aria-expanded", "true");
  const childStep = childRegion.getByRole("article", {
    name: "步骤 · 检查原始材料",
  });
  await expect(childStep.locator(".workflow-step-toggle")).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  await expect(childStep.getByLabel("确认说明")).toBeVisible();
  await expect(
    childStep.getByRole("button", { name: "确认此版本结果", exact: true }),
  ).toBeEnabled();
  await expect(childStep.locator(".workflow-step-body")).toHaveCount(0);
  await expect(childRegion.locator(".sd-work-standard")).toHaveCount(0);
  await page.getByRole("tab", { name: "团队主管", exact: true }).click();
  const manager = page.getByRole("region", { name: "团队主管", exact: true });
  await expect(
    manager.locator(".sd-manager-standard > .sd-work-standard"),
  ).toBeVisible();
  await expect(
    manager.getByRole("region", { name: "团队主管协作" }),
  ).toBeVisible();
  await expect(page.locator(".workflow-stage-row")).toHaveCount(0);
  const childManager = page.locator(".sd-manager-child-flow");
  await expect(
    childManager.locator(".sd-manager-standard > .sd-work-standard"),
  ).toBeVisible();
  await expect(childManager.locator(":scope > summary")).toHaveCount(0);
  await expect(
    childManager.getByRole("region", { name: "团队主管协作", exact: true }),
  ).toBeVisible();
  await page.getByRole("tab", { name: "工作流程", exact: true }).click();
  await expect(
    page.getByRole("button", { name: /检查原始材料/ }),
  ).toBeVisible();
  await stageOne.click();
  await expect(page.getByRole("button", { name: /检查原始材料/ })).toHaveCount(
    0,
  );
  await page.reload();
  await expect(stageOne).toHaveAttribute("aria-expanded", "false");
  await progress
    .getByRole("button", { name: "跳转到阶段：业务阶段一", exact: true })
    .click();
  await expect(stageOne).toHaveAttribute("aria-expanded", "true");
  await expect(stageOne).toBeFocused();
  await expect(stageOne).toBeInViewport();
  await expect(
    page.getByRole("button", { name: /检查原始材料/ }),
  ).toBeVisible();
  const secondStageCard = progress.getByRole("button", {
    name: "跳转到阶段：业务阶段二",
    exact: true,
  });
  await secondStageCard.focus();
  await secondStageCard.press("Enter");
  await expect(stageTwo).toBeFocused();
  await expect(stageTwo).toBeInViewport();
  await page.screenshot({
    path: info.outputPath("workflow-stages.png"),
    fullPage: true,
  });
});

test("移动端团队主管保留可展开的执行历史", async ({ page }, info) => {
  await setup(page);
  const command = async (method: string, payload: any, target?: string) => {
    const revision = target
      ? (
          await rpc(page, "query.workflow_instance", { id: target }).catch(
            () => undefined,
          )
        )?.record.revision
      : undefined;
    return rpc(page, method, {
      command_id: crypto.randomUUID(),
      target,
      expected_revision: revision,
      payload,
    });
  };
  const draft = await command("workflow.create", {
    name: "可查阅历史的流程",
    document: {
      schema_version: 6,
      stages: [
        { key: "first", name: "材料处理" },
        { key: "optional", name: "可选复核" },
      ],
      steps: [
        {
          key: "collect",
          name: "整理材料",
          stage: "first",
          executor: { type: "control" },
        },
        {
          key: "review",
          name: "可选检查",
          stage: "optional",
          executor: { type: "control" },
          dependencies: ["collect"],
        },
      ],
    },
  });
  const published = await rpc(page, "workflow.publish", {
    command_id: crypto.randomUUID(),
    target: draft.id,
    expected_revision: draft.revision,
    payload: {},
  });
  const project = await command("project.create", { title: "运行计划验收" });
  const workspace = await rpc(page, "query.workspace", {
    project_id: project.id,
  });
  const started = await rpc(page, "workflow.start", {
    project_id: project.id,
    command_id: crypto.randomUUID(),
    target: project.id,
    expected_revision: workspace.active_project.revision,
    payload: {
      workflow_ref: published.id,
      role_agent_bindings: {},
      orchestration: { mode: "manual" },
    },
  });
  await page.goto(`/?tab=execution&project_id=${project.id}`);
  const runtime = page.getByRole("region", { name: "当前工作流", exact: true });
  await expect(
    page.getByRole("tab", { name: "团队主管", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  const manager = page.getByRole("region", { name: "团队主管", exact: true });
  await expect(
    manager.getByRole("region", { name: "团队主管协作" }),
  ).toBeVisible();
  await page.getByRole("tab", { name: "工作流程", exact: true }).click();
  const collect = runtime.getByRole("article", {
    name: "步骤 · 整理材料",
    exact: true,
  });
  await collect.locator(".workflow-step-toggle").click();
  await collect.getByRole("button", { name: "执行步骤", exact: true }).click();
  await collect
    .getByRole("button", { name: "接纳此版本", exact: true })
    .click();
  await expect
    .poll(
      async () =>
        (
          await rpc(page, "query.workflow_instance", {
            project_id: project.id,
            id: started.id,
          })
        ).runtime.steps[0].status,
    )
    .toBe("completed");
  const before = await rpc(page, "query.workflow_instance", {
    project_id: project.id,
    id: started.id,
  });
  await collect.locator(".workflow-step-toggle").click();
  await expect(collect.locator(".workflow-step-toggle")).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  await expect(
    collect.getByRole("button", { name: "打开Agent讨论", exact: true }),
  ).toHaveCount(0);
  const rework = collect.getByRole("button", {
    name: "从此步骤返工",
    exact: true,
  });
  await expect(rework).toBeVisible();
  await rework.click();
  await expect
    .poll(async () => {
      const state = await rpc(page, "query.workflow_instance", {
        project_id: project.id,
        id: started.id,
      });
      return state.history.some(
        (entry: any) => entry.data.id === before.runtime.steps[0].id,
      );
    })
    .toBe(true);
  await runtime.getByRole("button", { name: "刷新进度", exact: true }).click();
  await collect.locator(".workflow-step-toggle").click();
  await collect.getByRole("button", { name: "执行步骤", exact: true }).click();
  await collect
    .getByRole("button", { name: "接纳此版本", exact: true })
    .click();
  const review = runtime.getByRole("article", {
    name: "步骤 · 可选检查",
    exact: true,
  });
  await review.locator(".workflow-step-toggle").click();
  await review.getByRole("button", { name: "执行步骤", exact: true }).click();
  await review.locator(".workflow-step-toggle").click();
  await expect(review.locator(".workflow-step-body")).toHaveCount(0);
  await review.getByLabel("接纳说明").fill("已核对检查结果");
  await review
    .getByRole("button", { name: "接纳此版本结果", exact: true })
    .click();
  await runtime.getByRole("button", { name: "完成流程", exact: true }).click();
  await expect
    .poll(
      async () =>
        (
          await rpc(page, "query.workflow_instance", {
            project_id: project.id,
            id: started.id,
          })
        ).runtime.status,
    )
    .toBe("completed");
  const after = await rpc(page, "query.workflow_instance", {
    project_id: project.id,
    id: started.id,
  });
  expect(after.runtime.status).toBe("completed");
  expect(after.runtime.active_plan_revision_id).toBe(
    before.runtime.active_plan_revision_id,
  );
  expect(after.history.length).toBeGreaterThan(before.history.length);
  await page.getByRole("tab", { name: "团队主管", exact: true }).click();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.reload();
  await expect(
    page.getByRole("tab", { name: "团队主管", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  const reloaded = await rpc(page, "query.workflow_instance", {
    project_id: project.id,
    id: started.id,
  });
  expect(reloaded.history).toEqual(after.history);
  await expect(
    manager.getByText("调整当前运行计划", { exact: true }),
  ).toHaveCount(0);
  const history = manager.locator(".sd-manager-history");
  await expect(history).not.toHaveClass(/panel/);
  await history.locator("summary").click();
  // Only results that were replaced are told, by step name and never as records.
  const replaced = reloaded.history.filter(
    (entry: any) =>
      entry.type === "workflow_execution_history" &&
      entry.data.status !== "queued",
  );
  expect(replaced.length).toBeGreaterThan(0);
  const told = history.getByRole("list", { name: "计划调整与返工" });
  await expect(told.getByRole("listitem")).toHaveCount(replaced.length);
  for (const entry of replaced)
    await expect(
      told.getByText(
        `${entry.data.step_name} · 第 ${entry.data.round} 次执行`,
        {
          exact: false,
        },
      ),
    ).not.toHaveCount(0);
  await expect(
    told.getByRole("link", { name: "查看这次执行" }).first(),
  ).toBeVisible();
  await expect(history.getByText("initial", { exact: true })).toHaveCount(0);
  await page.screenshot({
    path: info.outputPath("harness-plan-mobile.png"),
    fullPage: true,
  });
});
