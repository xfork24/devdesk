import { captureWorkbench } from "../support/execution-pages";
import { operationCall } from "../support/service-operation";
import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures";
import { workbenchCall } from "../support/domain";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// Controlled UI responses; actual execution and publication are verified separately.
async function fixture(
  page: Page,
  failure?: "catalog" | "defaults",
  metadataOnly = false,
  contexts: any[] = [],
  request?: any,
) {
  await page.goto("/?domain=software-development");
  if (
    (await page.request.get("/capabilities").then((r) => r.json()))
      .setup_required
  ) {
    await page
      .getByLabel("数据目录")
      .fill(mkdtempSync(join(tmpdir(), "devdesk-read-ui-")));
    await page.getByRole("button", { name: "初始化 / 打开数据集" }).click();
    await expect(page.getByLabel("数据目录")).toHaveCount(0);
  }
  const original = await page.request
    .post("/rpc", {
      data: await workbenchCall(page, "query.workspace", {}),
    })
    .then((r) => r.json());
  const project = {
    id: "read-project",
    title: "读取隔离项目",
    revision: 1,
    workspace_definition: { repository: "fixture/reads", mainline: "main" },
  };
  const feature = {
    id: "read-feature",
    title: "读取隔离 Feature",
    status: "running",
    revision: 1,
  };
  const document = { stages: [], steps: [] };
  const instance = {
    id: "read-instance",
    type: "workflow_instance",
    name: "读取隔离流程",
    revision: 1,
    data: {
      owner_id: feature.id,
      parent_execution_id: null,
      status: "running",
      paused: false,
      steps: [],
      plan: { document, standard_ref: "standard-current:1" },
      active_plan_revision_id: "plan-current",
      role_agent_bindings: {},
    },
  };
  const history = ["standard-old:1", "standard-current:1"].map(
    (ref, index) => ({
      id: `plan-${index}`,
      data: { standard_ref: ref, reason: `采用记录 ${index + 1}` },
    }),
  );
  await page.route("**/capabilities", (route) =>
    route.fulfill({
      json: {
        setup_required: false,
        active_project_id: project.id,
      },
    }),
  );
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    switch (call.method) {
      case "query.domain.entities":
        if (call.params.project_id !== project.id) return route.fallback();
        result = {
          records: [
            {
              id: feature.id,
              project_id: project.id,
              type_ref: "software-development.feature:1",
              revision: feature.revision,
              data: request ?? { title: feature.title },
              workflow: { active: { id: instance.id, status: "running" } },
            },
          ],
          event_cursor: original.result.event_cursor,
        };
        break;
      case "query.archived_work_cache":
        result = { state: "ready" };
        break;
      case "query.workflow_executions":
        result = { records: [] };
        break;
      case "query.execution_workspace":
      case "query.workspace":
        result = {
          ...original.result,
          active_project: project,
          projects: [project],
          total_projects: 1,
          repository_ready: true,
          configuration_ready: true,
          features: [feature],
          total_features: 1,
          configurations: [
            metadataOnly
              ? {
                  ...instance,
                  work_root: true,
                  metadata_only: true,
                  data: {
                    owner_id: feature.id,
                    root_instance_id: instance.id,
                    parent_execution_id: null,
                    active_plan_revision_id: "plan-current",
                    workflow_ref: "workflow-current:1",
                    status: "running",
                    plan: { standard_ref: "standard-current:1" },
                  },
                }
              : instance,
          ],
          detail: {
            feature,
            tasks: [],
            documents: [],
            snapshots: [],
            contexts,
            totals: {},
          },
        };
        break;
      case "query.workflow_progress":
        result = {
          project_id: project.id,
          record: instance,
          counts: { total: 1, completed: 0, running: 1, waiting: 0, failed: 0 },
          stages: [
            {
              key: "work",
              name: "当前阶段摘要",
              counts: {
                total: 1,
                completed: 0,
                running: 1,
                waiting: 0,
                failed: 0,
              },
            },
          ],
          next_stage_offset: null,
          observed_only: true,
        };
        break;
      case "query.workflow_instance":
      case "query.workflow_management_summary":
        result = {
          record: instance,
          runtime: instance.data,
          plan: document,
          history: [],
          outputs: {},
        };
        break;
      case "query.work_configuration":
        result = { configuration: null, history };
        break;
      case "query.project_configuration":
        result = { configuration: null };
        break;
      case "query.configuration_index":
      case "query.configurations":
        result = { records: [], total: 0 };
        break;
      case "query.standard_catalog":
        result = { records: [] };
        break;
      case "query.workflow_requirements":
        result = { roles: [] };
        break;
      case "query.orchestration":
      case "query.orchestration_summary":
        result = { record: null };
        break;
      case "query.workflow_driver":
      case "query.workflow_driver_summary":
        result = { driver: null };
        break;
      default:
        return route.fallback();
    }
    if (
      (failure === "catalog" && call.method === "query.configuration_index") ||
      (failure === "defaults" && call.method === "query.project_configuration")
    ) {
      await new Promise((resolve) => setTimeout(resolve, 200));
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          error: {
            code: -32000,
            message: "controlled read failure",
            data: { code: "read_failed" },
          },
        },
      });
    }
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  return "/?tab=execution&detail=manager&project_id=read-project&feature_id=read-feature";
}

test("a self-planned run shows only what a person can use, and no raw record", async ({
  page,
}) => {
  const url = await fixture(page, undefined, false, [], {
    title: "点检日报领域包",
    initial_requirement:
      "新建**点检日报**领域包：读取点检照片，生成一份 Excel 日报。",
    objectives:
      "1) 逐格识别 8 个字段；2) 待核对的值标明出来；3) 日报可以下载。",
    scope: "只做识别、汇总和日报，不新增识别引擎。",
    acceptance:
      "三个用例都通过：1) 正例，日报与样例逐格一致；2) 反例，日期无效时整批拒绝；3) 回归，静默模式结果相同。",
    deliverables: "领域包源码与验收记录。",
    constraints: "只给 Agent 看的运行约束",
    model_ref: "sdk.domain-package.v2",
    implementation_context: { environment: { secret_shape: "raw" } },
    origin: {
      kind: "delegated",
      source_project: "aec89e8a-55f6-43ac",
      delegation_id: "7ba70e79a80ffe52",
    },
    request_revision: 2,
    materials: [
      {
        material_id: "material-1",
        project_id: "read-project",
        name: "inspection-sheet-A.png",
        media_type: "image/png",
        purpose: "reference",
        revision: 1,
        sha256:
          "b17f00d02a55757510ebb9eb229a272a1f524884d2baec1d54a3192da206ecff",
        size: 94534,
      },
    ],
  });
  const asked: string[] = [];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    asked.push(call.method);
    let result: any;
    const decided = {
      status: "approved",
      instance_id: "read-instance",
      decided_by: { kind: "delegate", on_behalf_of: "local-owner" },
    };
    if (call.method === "query.orchestration" && call.params.view === "history")
      // Newest first, and without titles: nobody wrote one for a delegated decision.
      result = {
        records: [
          ["merge-decision", "approval", 1798141856748],
          ["design-decision", "design_review", 1798137998756],
        ].map(([id, step, created_at]) => ({
          ...decided,
          id,
          step,
          step_name: step,
          title: null,
          created_at,
        })),
        next_decision_before: null,
      };
    else if (
      call.method === "query.orchestration" &&
      call.params.view === "decision"
    )
      result = {
        id: call.params.id,
        definition_id: "read-instance",
        signed_reason: "评审无阻断缺陷，同意合入。",
        decided_by: decided.decided_by,
        data: {
          status: "approved",
          request: {
            operation: "workflow.step.confirm",
            arguments: { step: "approval", execution_id: "execution-9" },
            interaction: {
              acceptance_opinion: {
                conclusion: "accept",
                reasons: ["代码评审和两份回归均通过"],
                criteria: [
                  {
                    id: "review",
                    title: "独立代码评审",
                    verdict: "passed",
                    evidence: ["逐文件核对"],
                  },
                ],
                blocking: [],
                deferred: [],
              },
            },
          },
        },
      };
    else if (call.method === "query.workflow_management_summary")
      result = {
        record: {
          id: "read-instance",
          name: "点检日报领域包研发",
          revision: 1,
          data: {
            owner_id: "read-feature",
            root_instance_id: "read-instance",
            parent_execution_id: null,
            workflow_ref: "runtime-plan-read-instance:2",
            active_plan_revision_id: "plan-2",
            status: "running",
            paused: false,
            plan: { standard_ref: null },
            role_agent_bindings: {},
            configuration_truncated: true,
          },
        },
        children: [],
        child_slots: [],
        has_history: true,
      };
    else if (call.method === "query.orchestration")
      result = {
        record: {
          id: "controller",
          data: { status: "active", owner_id: "read-feature" },
        },
        decisions: [],
        messages: [],
        admission: {
          id: "workflow-plan-admission:read-instance",
          reason: "需求口径完整，按快照、设计、实现、独立评审和发布五段推进。",
          goal: { acceptance: "原始目标 JSON" },
          actor: { session_id: "planning-session" },
          plan_revision_id: "plan-1",
          proposal_digest: "digest-of-proposal",
          materials_digest: "digest-of-materials",
          revisions: [],
        },
      };
    else if (
      call.method === "query.workflow_instance" &&
      call.params.view === "history"
    )
      result = {
        history: [
          {
            id: "plan-2",
            type: "workflow_plan_revision",
            name: "revision",
            data: {
              parent_revision_id: "plan-1",
              reason: "留验准确率 0.875，低于要求的 0.9，补一轮定点修复。",
            },
          },
          {
            id: "change-1",
            type: "workflow_change",
            name: "change",
            data: {
              status: "applied",
              new_plan_revision_id: "plan-2",
              affected: ["review", "publish"],
              affected_names: ["独立代码评审", "发布"],
            },
          },
          {
            id: "old-1",
            type: "workflow_execution_history",
            name: "implement",
            data: {
              id: "execution-1",
              step: "implement",
              step_name: "实现领域包",
              status: "completed",
              round: 1,
              finished: 1798135972143,
              reason: "首版已交付，留验时有两个字段识别错误。",
            },
          },
          {
            id: "old-2",
            type: "workflow_execution_history",
            name: "publish",
            data: { id: "execution-2", step: "publish", status: "queued" },
          },
          {
            id: "plan-1",
            type: "workflow_plan_revision",
            name: "initial",
            data: { parent_revision_id: null, reason: "initial" },
          },
        ],
        next_history_before: null,
      };
    else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(url);
  const manager = page.getByRole("region", { name: "团队主管", exact: true });
  await expect(manager).toContainText("点检日报领域包研发");
  // There is no Standard and no catalog entry behind this plan, so nothing to choose.
  await expect(
    page.getByRole("region", { name: "流程规范", exact: true }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "读取完整执行配置" }),
  ).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);

  await manager.getByText("计划调整与返工", { exact: true }).click();
  await expect(manager).toContainText("按快照、设计、实现、独立评审和发布五段");
  const told = manager.getByRole("list", { name: "计划调整与返工" });
  await expect(told.getByRole("listitem")).toHaveCount(2);
  await expect(told).toContainText("受影响的步骤：独立代码评审、发布");
  await expect(told).toContainText("实现领域包 · 第 1 次执行 · 已完成");
  await expect(told.getByRole("link", { name: "查看这次执行" })).toHaveCount(1);

  // The oldest record comes first.
  await expect(told.getByRole("listitem").first()).toContainText("实现领域包");
  // Each decision is named by what it settled, and shows only what was recorded.
  await manager.getByText("审批历史", { exact: true }).click();
  const decisions = manager.getByRole("list", { name: "已处理的决定" });
  await expect(decisions.getByRole("button")).toHaveText([
    "评审设计",
    "批准合入主干",
  ]);
  await decisions.getByRole("button", { name: "批准合入主干" }).click();
  const decision = decisions.getByRole("article", { name: "批准合入主干" });
  await expect(decision).toContainText("判据 1/1 通过");
  await expect(decision).toContainText("评审无阻断缺陷，同意合入。");
  await expect(
    decision.getByRole("link", { name: "查看这一步的执行记录与材料" }),
  ).toBeVisible();
  for (const empty of ["需要你做什么", "尚未记录", "暂无已封存材料"])
    await expect(decision).not.toContainText(empty);

  const need = page
    .locator("details")
    .filter({ has: page.locator("summary", { hasText: /^需求/ }) });
  // Once the work runs, its request is on the documents page alone.
  await expect(need).toHaveCount(0);
  const shown = await page.locator("main").innerText();
  for (const raw of [
    "原始目标 JSON",
    "digest-of",
    "planning-session",
    "secret_shape",
    "只给 Agent 看",
    "sdk.domain-package",
    "7ba70e79",
    "b17f00d0",
    "修订",
    "initial",
    "method_not_found",
  ])
    expect(shown).not.toContain(raw);
  expect(asked).not.toContain("query.workflow_requirements");
  await captureWorkbench(page, "engineering-self-planned");
  await page.getByRole("tab", { name: "材料", exact: true }).click();
  await expect(need.locator("summary")).toContainText(
    "由其他项目委托 · 1 份材料",
  );
  await need.locator("summary").click();
  await expect(need.locator("strong", { hasText: "点检日报" })).toBeVisible();
  await expect(need.locator("ol").last().locator("li")).toHaveCount(3);
  await expect(need).toContainText("inspection-sheet-A.png");
});

test("a project data error keeps the Host connected and clears after the read recovers", async ({
  page,
}) => {
  const url = await fixture(page);
  let fail = true;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (!fail || call.method !== "query.execution_workspace")
      return route.fallback();
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        error: {
          code: -32000,
          message: "项目存储正在整理索引",
          data: { code: "storage_busy" },
        },
      },
    });
  });
  await page.goto(url);
  const error = page
    .getByRole("alert")
    .filter({ hasText: "项目存储正在整理索引" });
  await expect(error).toContainText("读取项目数据失败");
  await expect(page.getByText(/当前内核无法连接/)).toHaveCount(0);
  fail = false;
  await expect(error).toHaveCount(0);
  await expect(page).toHaveURL(
    /project_id=read-project&feature_id=read-feature/,
  );
});

test("a manager material link keeps its Feature scope before workspace loading finishes", async ({
  page,
}) => {
  const url = await fixture(page);
  const owners: string[] = [];
  let documentReads = 0;
  let release!: () => void;
  const workspace = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (
      ["query.workspace", "query.execution_workspace"].includes(call.method)
    ) {
      await workspace;
      return route.fallback();
    }
    if (call.method !== "query.workflow_materials") return route.fallback();
    owners.push(call.params.owner_id);
    if (call.params.output_id && ++documentReads === 1) {
      await route.fulfill({ status: 401 });
      return;
    }
    const result = call.params.output_id
      ? {
          record: { delivery_name: "冻结 PRD", round: 1 },
          output: { delivery_ref: "prd:1", value: "本轮需求正文" },
          definitions: {},
        }
      : { records: [], total: 0 };
    return route.fulfill({
      json: { jsonrpc: "2.0", id: call.id, result },
    });
  });
  try {
    await page.goto(
      url.replace("detail=manager", "detail=documents") +
        "&output_id=frozen-prd&execution_id=prd-original",
    );
    await expect(
      page.locator("#material-frozen-prd").getByRole("heading", {
        name: "冻结 PRD",
        exact: true,
      }),
    ).toBeVisible();
    expect(documentReads).toBe(2);
    expect(owners.length).toBeGreaterThan(0);
    expect(owners.every((owner) => owner === "read-feature")).toBe(true);
  } finally {
    release();
  }
});

test("a stalled domain module lets a material deep link recover at the same address", async ({
  page,
}) => {
  const url =
    (await fixture(page)).replace("detail=manager", "detail=documents") +
    "&output_id=design-output";
  let releaseAsset!: () => void;
  const stalledAsset = new Promise<void>((resolve) => {
    releaseAsset = resolve;
  });
  let stall = true;
  await page.route("**/domain-assets/**/workbench.mjs", async (route) => {
    if (stall) await stalledAsset;
    await route.continue();
  });
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method !== "query.workflow_materials") return route.fallback();
    const result = call.params.output_id
      ? {
          record: { delivery_name: "Design Document", round: 1 },
          output: { delivery_ref: "design:1", value: "本轮设计正文" },
          definitions: {},
        }
      : { records: [], total: 0 };
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  try {
    await page.goto(url, { waitUntil: "domcontentloaded" });
    await expect(page.getByText("正在载入领域页面…")).toBeVisible();
    await expect(page.getByRole("alert")).toContainText("加载领域页面模块超时");
    await page
      .locator("html")
      .evaluate((element) =>
        element.setAttribute("data-test-document", "same"),
      );
    stall = false;
    releaseAsset();
    await page.getByRole("button", { name: "重试加载" }).click();
    await expect(page).toHaveURL(/detail=documents.*output_id=design-output/);
    await expect(page.locator("#material-design-output")).toContainText(
      "本轮设计正文",
    );
    await expect(page.locator("html")).toHaveAttribute(
      "data-test-document",
      "same",
    );
  } finally {
    releaseAsset();
  }
});

test("材料目录切换时保留原正文，直到所选材料到达", async ({ page }) => {
  const url = (await fixture(page)).replace(
    "detail=manager",
    "detail=documents",
  );
  const first = { id: "first-output", delivery_name: "需求说明" };
  const second = { id: "second-output", delivery_name: "设计说明" };
  const delivery = (record: typeof first) => ({
    record,
    output: {
      delivery_ref: "test-document:1",
      value: `${record.delivery_name}正文`,
    },
    definitions: {},
  });
  const groups = [first, second].map((record) => ({
    ...record,
    group_id: record.id,
    group_size: 1,
  }));
  let release!: () => void;
  let requested!: () => void;
  const hold = new Promise<void>((resolve) => (release = resolve));
  const nextDetail = new Promise<void>((resolve) => (requested = resolve));
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method !== "query.workflow_materials") return route.fallback();
    if (call.params.output_id === second.id) {
      requested();
      await hold;
    } else if (call.params.selected_output_id === second.id) {
      await hold;
    }
    const result = call.params.output_id
      ? delivery(call.params.output_id === second.id ? second : first)
      : { groups, total: 2, group_count: 2, selected: delivery(first) };
    return route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });

  try {
    await page.goto(url);
    const directory = page.getByRole("navigation", { name: "材料目录" });
    const reader = page.locator('article[aria-label="选中材料正文"]');
    await expect(reader).toContainText("需求说明正文");
    await directory.getByRole("button", { name: "设计说明" }).click();
    await nextDetail;
    await expect(
      directory.getByRole("button", { name: "设计说明" }),
    ).toHaveAttribute("aria-current", "true");
    await expect(
      directory.getByRole("button", { name: "需求说明" }),
    ).toBeVisible();
    await expect(reader).toContainText("需求说明正文");
    await expect(reader).not.toContainText("设计说明正文");
    await expect(
      page.getByText("正在读取所选内容…", { exact: true }),
    ).toBeVisible();
    release();
    await expect(reader).toContainText("设计说明正文");
    await expect(reader).not.toContainText("需求说明正文");
    await expect(
      page.getByText("正在读取所选内容…", { exact: true }),
    ).toHaveCount(0);
  } finally {
    release();
  }
});

test("continuous runtime events refresh the manager without starving or busy polling", async ({
  page,
}) => {
  const url = await fixture(page);
  // Controlled transport, real page/hook/cache: notifications keep arriving
  // faster than the refresh interval, just like an active multi-step root.
  await page.addInitScript(() => {
    Object.defineProperty(window, "SharedWorker", { value: undefined });
    class RuntimeEvents {
      onopen: (() => void) | null = null;
      onmessage: ((event: { data: string }) => void) | null = null;
      onerror = null;
      timer: ReturnType<typeof setInterval>;
      constructor() {
        setTimeout(() => this.onopen?.(), 0);
        this.timer = setInterval(
          () =>
            this.onmessage?.({
              data: JSON.stringify({
                kind: "workflow.runtime",
                project_id: new URL(location.href).searchParams.get(
                  "project_id",
                ),
                detail: JSON.stringify({
                  instance_id: "read-instance",
                  root_instance_id: "read-instance",
                }),
              }),
            }),
          30,
        );
      }
      addEventListener() {}
      close() {
        clearInterval(this.timer);
      }
    }
    Object.defineProperty(window, "EventSource", { value: RuntimeEvents });
  });
  let reads = 0;
  await page.route("**/rpc", async (route) => {
    if (operationCall(route.request()).method === "query.workflow_progress")
      reads++;
    await route.fallback();
  });
  await page.goto(url);
  await expect(
    page.getByRole("button", { name: "刷新管理状态", exact: true }),
  ).toBeVisible();
  const initial = reads;
  await expect
    .poll(() => reads, { timeout: 2000 })
    .toBeGreaterThan(initial + 2);
  expect(reads - initial).toBeLessThan(12);
});

test("clearing the Feature hides every execution view and ignores a late materials response", async ({
  page,
}) => {
  const url = await fixture(page);
  const queries: string[] = [];
  let pending = false;
  let releaseMaterials!: () => void;
  const held = new Promise<void>((resolve) => {
    releaseMaterials = resolve;
  });
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (
      call.method.startsWith("query.workflow_") ||
      call.method === "query.orchestration"
    ) {
      queries.push(call.method);
    }
    if (call.method === "query.workflow_materials") {
      pending = true;
      await held;
      await route
        .fulfill({
          json: {
            jsonrpc: "2.0",
            id: call.id,
            result: { records: [], total: 0 },
          },
        })
        .catch(() => {});
      return;
    }
    await route.fallback();
  });
  await page.goto(url.replace("detail=manager", "detail=documents"));
  await expect.poll(() => pending).toBe(true);
  await page.getByRole("combobox", { name: "当前 Feature" }).selectOption("");
  const priorQueries = queries.length;
  releaseMaterials();
  for (const name of ["团队主管", "工作流程", "执行记录", "材料"]) {
    await page.getByRole("tab", { name, exact: true }).click();
    await expect(
      page.getByRole("status").filter({ hasText: /^请选择 Feature$/ }),
    ).toBeVisible();
    await expect(
      page.getByRole("heading", { name: "读取隔离 Feature" }),
    ).toHaveCount(0);
  }
  await expect(page.getByRole("heading", { name: "材料目录" })).toHaveCount(0);
  expect(queries).toHaveLength(priorQueries);
});

test("another root's events do not reread the current Feature context workspace", async ({
  page,
}) => {
  const url = await fixture(page);
  await page.addInitScript(() => {
    Object.defineProperty(window, "SharedWorker", { value: undefined });
    class ForeignEvents {
      onopen: (() => void) | null = null;
      onmessage: ((event: { data: string }) => void) | null = null;
      onerror = null;
      constructor() {
        Reflect.set(window, "sendForeignWorkflowEvent", () => {
          this.onmessage?.({
            data: JSON.stringify({
              kind: "workflow.runtime",
              project_id: new URL(location.href).searchParams.get("project_id"),
              detail: JSON.stringify({
                instance_id: "another-root",
                root_instance_id: "another-root",
              }),
            }),
          });
        });
        setTimeout(() => this.onopen?.(), 0);
      }
      addEventListener() {}
      close() {}
    }
    Object.defineProperty(window, "EventSource", { value: ForeignEvents });
  });
  let reads = 0;
  await page.route("**/rpc", async (route) => {
    if (
      ["query.workspace", "query.execution_workspace"].includes(
        operationCall(route.request()).method,
      )
    )
      reads++;
    await route.fallback();
  });
  await page.goto(url.replace("detail=manager", "detail=context"));
  await expect(page.getByLabel("当前 Feature", { exact: true })).toHaveValue(
    "read-feature",
  );
  await expect(
    page.getByRole("heading", { name: "读取隔离 Feature" }),
  ).toBeVisible();
  await page.waitForFunction(
    () => typeof Reflect.get(window, "sendForeignWorkflowEvent") === "function",
  );
  const initial = reads;
  await page.evaluate(async () => {
    for (let index = 0; index < 20; index++) {
      Reflect.get(window, "sendForeignWorkflowEvent")();
      await new Promise((resolve) => setTimeout(resolve, 30));
    }
  });
  expect(reads).toBe(initial);
});

test("manager prepares exact materials and review evidence for a human decision", async ({
  page,
}) => {
  const url = await fixture(page);
  let decision: any;
  const reference = {
    label: "本轮 PRD",
    purpose: "请核对需求范围和验收标准",
    owner_id: "read-feature",
    instance_id: "read-instance",
    execution_id: "prd-original",
    output_id: "frozen-prd",
    session_id: "prd-session",
    turn_id: "prd-turn",
  };
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "query.orchestration") {
      await route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            record: {
              id: "controller",
              data: { status: "active", owner_id: "read-feature" },
            },
            decisions: [
              {
                id: "human-request",
                revision: 7,
                data: {
                  status: decision ? "approved" : "pending",
                  request: {
                    operation: "workflow.step.confirm",
                    arguments: { execution_id: "review-original" },
                    interaction: {
                      title: "本轮 PRD",
                      background: "需求文档和独立初审已经完成。",
                      requested_action:
                        "请确认范围与验收标准；如需修改可退回并填写意见。",
                      completed_work:
                        "已安排需求 Agent 编写 PRD，并由独立审核 Agent 完成初审。",
                      review_summary: "初审通过，无阻塞问题，尚待你确认。",
                      materials: [
                        reference,
                        {
                          ...reference,
                          label: "本轮初审报告",
                          output_id: "frozen-review",
                          execution_id: "review-original",
                          session_id: "review-session",
                          turn_id: "review-turn",
                        },
                      ],
                      evidence: [
                        {
                          ...reference,
                          label: "独立初审",
                          output_id: "frozen-review",
                          execution_id: "review-original",
                          session_id: "review-session",
                          turn_id: "review-turn",
                        },
                      ],
                    },
                  },
                },
              },
            ],
            calls: [
              {
                id: "call",
                data: { method: "workflow.inspect", status: "succeeded" },
              },
            ],
          },
        },
      });
    } else if (call.method === "workflow.decision.resolve") {
      decision = call.params;
      await route.fulfill({
        json: { jsonrpc: "2.0", id: call.id, result: { id: "human-request" } },
      });
    } else return route.fallback();
  });
  await page.goto(url);
  const manager = page.getByRole("region", {
    name: "团队主管协作",
    exact: true,
  });
  const card = manager.getByRole("article", { name: "本轮 PRD", exact: true });
  await expect(card).toContainText("需要你做什么");
  await expect(card).toContainText("独立审核 Agent 完成初审");
  await expect(card).toContainText("初审通过");
  await expect(
    card.getByRole("link", { name: "输入：本轮 PRD", exact: true }),
  ).toHaveAttribute("href", /output_id=frozen-prd/);
  await expect(
    card.getByRole("link", { name: "本轮 PRD · 上下文", exact: true }),
  ).toHaveAttribute("href", /session_id=prd-session/);
  await expect(
    card.getByRole("link", { name: "本轮 PRD · 执行记录", exact: true }),
  ).toHaveAttribute("href", /execution_id=prd-original/);
  await card.getByText("执行过程与依据", { exact: true }).click();
  await expect(
    card.getByRole("link", { name: "查看上下文", exact: true }),
  ).toHaveAttribute("href", /session_id=review-session/);
  await expect(
    card.getByRole("link", { name: "输入：独立初审", exact: true }),
  ).toHaveAttribute("href", /output_id=frozen-review/);
  await expect(
    card.getByRole("link", { name: "查看执行记录", exact: true }),
  ).toHaveAttribute("href", /execution_id=review-original/);
  await expect(manager.getByText("查看确切请求", { exact: true })).toHaveCount(
    0,
  );
  await expect(
    manager.getByText("调度与经理管理", { exact: true }),
  ).toHaveCount(0);
  await expect(manager.getByText(/workflow\.inspect/)).toHaveCount(0);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(
    card.getByRole("link", { name: "输入：本轮 PRD", exact: true }),
  ).toBeVisible();
  await card
    .getByLabel("意见或修改要求", { exact: true })
    .fill("确认当前范围，保留初审记录。");
  await card
    .getByRole("button", { name: "确认：本轮 PRD", exact: true })
    .click();
  await expect
    .poll(() => decision?.payload)
    .toEqual({ approved: true, reason: "确认当前范围，保留初审记录。" });
  expect(decision.target).toBe("human-request");
  expect(decision.expected_revision).toBe(7);
  await expect(card).toContainText("你已确认本轮事项");
});

test("经理页刷新只展开当前待处理交互，历史折叠后仍可查看反馈全文", async ({
  page,
}) => {
  const url = await fixture(page);
  const replies = [
    "选择 B：包含最小实际断言。\n保留 **原始格式** 和 <img src=x onerror=alert(1)>。",
    "补充：验证欢迎文字。",
  ];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "query.workflow_driver")
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            driver: { data: { mode: "agent-workflow" } },
            waiting: [
              {
                instance_id: "read-instance",
                execution_id: "clarification-execution",
                status: "waiting_input",
                reason: "请补充页面颜色",
              },
            ],
          },
        },
      });
    if (call.method !== "query.orchestration") return route.fallback();
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: {
          record: {
            id: "feedback-controller",
            data: { status: "active", owner_id: "read-feature" },
          },
          decisions: [
            {
              id: "current-confirmation",
              revision: 1,
              current: true,
              definition_id: "read-instance",
              data: {
                status: "pending",
                request: {
                  operation: "workflow.step.confirm",
                  arguments: { execution_id: "confirmation-execution" },
                  interaction: {
                    title: "确认当前方案",
                    requested_action: "审阅方案",
                    materials: [],
                    evidence: [],
                  },
                },
              },
            },
          ],
          interactions: [
            {
              id: "scope-request",
              data: {
                instance_id: "read-instance",
                interaction: {
                  title: "请明确测试范围",
                  background: "团队主管建议只建立测试骨架。",
                  materials: [],
                  evidence: [{ execution_id: "clarification-execution" }],
                },
              },
              feedback: replies.map((input, index) => ({
                id: `reply-${index}`,
                input,
              })),
            },
            {
              id: "copy-request",
              data: {
                instance_id: "read-instance",
                interaction: {
                  title: "请明确页面文案",
                  materials: [],
                  evidence: [{ execution_id: "clarification-execution" }],
                },
              },
              feedback: [
                { id: "copy-reply", input: "页面使用：欢迎使用 DevDesk。" },
              ],
            },
            {
              id: "unanswered-request",
              data: {
                instance_id: "read-instance",
                interaction: {
                  title: "请明确页面颜色",
                  materials: [],
                  evidence: [{ execution_id: "clarification-execution" }],
                },
              },
            },
          ],
        },
      },
    });
  });
  const scope = page.getByRole("article", {
    name: "请明确测试范围",
    exact: true,
  });
  const copy = page.getByRole("article", {
    name: "请明确页面文案",
    exact: true,
  });
  const unanswered = page.getByRole("article", {
    name: "请明确页面颜色",
    exact: true,
  });
  const current = page.getByRole("article", {
    name: "确认当前方案",
    exact: true,
  });
  async function expectFeedback() {
    const feedback = scope.getByRole("region", {
      name: "用户反馈",
      exact: true,
    });
    await expect(feedback).toBeVisible();
    await expect(feedback.locator("p")).toHaveCount(2);
    for (const [index, reply] of replies.entries())
      await expect(feedback.locator("p").nth(index)).toHaveJSProperty(
        "textContent",
        reply,
      );
    await expect(feedback.locator("p").first()).toHaveCSS(
      "white-space",
      "pre-wrap",
    );
    await expect(feedback.locator("img")).toHaveCount(0);
    await expect(
      copy.getByRole("region", { name: "用户反馈", exact: true }),
    ).toHaveText("用户反馈页面使用：欢迎使用 DevDesk。");
    await expect(copy).not.toContainText(replies[0]);
    await expect(scope).not.toContainText("页面使用：欢迎使用 DevDesk。");
    await expect(
      unanswered.getByRole("region", { name: "用户反馈", exact: true }),
    ).toHaveCount(0);
  }
  async function expectDefaultDisclosure() {
    await expect(
      scope.locator("details.sd-manager-disclosure"),
    ).not.toHaveAttribute("open");
    await expect(
      copy.locator("details.sd-manager-disclosure"),
    ).not.toHaveAttribute("open");
    await expect(
      current.locator("details.sd-manager-disclosure"),
    ).toHaveAttribute("open", "");
    await expect(
      unanswered.locator("details.sd-manager-disclosure"),
    ).toHaveAttribute("open", "");
  }
  async function openFeedback() {
    await scope.locator("summary").first().click();
    await copy.locator("summary").first().click();
    await expectFeedback();
  }
  await page.goto(url);
  await expectDefaultDisclosure();
  await openFeedback();
  const draft = "保留尚未提交的确认意见";
  await current.getByLabel("意见或修改要求", { exact: true }).fill(draft);
  await current.locator("summary").first().click();
  await unanswered.locator("summary").first().click();
  await page.getByRole("button", { name: "刷新管理状态", exact: true }).click();
  await expectDefaultDisclosure();
  await expect(
    current.getByLabel("意见或修改要求", { exact: true }),
  ).toHaveValue(draft);
  await openFeedback();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.reload();
  await expectDefaultDisclosure();
  await openFeedback();
});

test("manager scopes child confirmations and tool approvals, with errors beside the relevant card", async ({
  page,
}) => {
  const url = await fixture(page);
  let attempts = 0;
  let approved = false;
  let toolApproved = false;
  let questionAnswered = false;
  let managerStatus = "paused";
  const commands: any[] = [];
  const args = {
    plan_revision_id: "child-plan",
    control_version: 4,
    step: "review",
    execution_id: "child-execution",
    input_digest: "frozen-digest",
    outputs: { result: "frozen-output" },
    accept_result: true,
  };
  const plan = { stages: [], steps: [] };
  const rootRecord = {
    id: "read-instance",
    name: "读取隔离流程",
    revision: 1,
    data: {
      owner_id: "read-feature",
      root_instance_id: "read-instance",
      status: "running",
      steps: [],
      plan: { document: plan },
      active_plan_revision_id: "plan-current",
    },
  };
  const childRecord = {
    id: "child-instance",
    name: "当前Task",
    revision: 8,
    data: {
      owner_id: "read-feature",
      root_instance_id: "read-instance",
      parent_execution_id: "parent-execution",
      status: "running",
      steps: [],
      plan: { document: plan },
      active_plan_revision_id: "child-plan",
    },
  };
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    if (
      ["query.workflow_instance", "query.workflow_management_summary"].includes(
        call.method,
      )
    ) {
      const record =
        call.params.id === "child-instance" ? childRecord : rootRecord;
      result = {
        record,
        runtime: record.data,
        plan,
        history: [],
        children: record.id === rootRecord.id ? [childRecord] : [],
      };
    } else if (call.method === "query.orchestration") {
      result = {
        record: {
          id: "shared-controller",
          revision: 3,
          data: {
            status: managerStatus,
            epoch: 7,
            owner_id: "read-feature",
            session_id: "shared-manager-session",
          },
        },
        decisions: [],
        interactions: [
          {
            id: "root-history",
            data: {
              instance_id: "read-instance",
              interaction: {
                title: "主流程历史交互",
                materials: [],
                evidence: [],
              },
            },
            feedback: [{ id: "root-reply", input: "主流程历史回答" }],
          },
          {
            id: "child-history",
            data: {
              instance_id: "child-instance",
              interaction: {
                title: "子流程历史交互",
                materials: [],
                evidence: [],
              },
            },
            feedback: [{ id: "child-reply", input: "子流程历史回答" }],
          },
        ],
        messages: [
          {
            id: "manager-message",
            session_id: "shared-manager-session",
            turn_id: "manager-turn",
            sequence: 1,
            content_excerpt: "已同步当前流程进度",
            truncated: false,
          },
          {
            id: "manager-message-long",
            session_id: "shared-manager-session",
            turn_id: "manager-turn-long",
            sequence: 2,
            content_excerpt: "正在核对任务交付与后续执行计划",
            truncated: true,
          },
        ],
      };
    } else if (call.method === "orchestration.resume") {
      commands.push(call);
      managerStatus = "active";
      result = { resumed: true };
    } else if (call.method === "query.workflow_driver") {
      result = {
        driver: null,
        waiting: approved
          ? []
          : [
              {
                instance_id: "child-instance",
                owner_id: "read-feature",
                execution_id: "child-execution",
                ancestor_instance_ids: ["read-instance"],
                step: "review",
                step_name: "子流程待确认点",
                status: "waiting_confirmation",
              },
            ],
        approvals: approved
          ? []
          : [
              {
                instance_id: "child-instance",
                owner_id: "read-feature",
                ancestor_instance_ids: ["read-instance"],
                revision: 8,
                operation: "workflow.step.confirm",
                arguments: args,
                interaction: {
                  title: "确认子流程需求",
                  background: "子流程等待确认",
                  requested_action: "确认当前版本后继续",
                  completed_work: "需求已完成",
                  review_summary: "检查通过",
                  materials: [],
                  evidence: [],
                },
              },
            ],
        runtime_approvals: toolApproved
          ? []
          : [
              {
                id: "tool-interaction",
                instance_id: "child-instance",
                ancestor_instance_ids: ["read-instance"],
                revision: 3,
                session_id: "child-session",
                turn_id: "child-turn",
                reason: "执行测试需要工具权限",
                tool: "test.run",
              },
            ],
        runtime_questions: questionAnswered
          ? []
          : [
              {
                id: "child-question",
                instance_id: "child-instance",
                owner_id: "read-feature",
                revision: 5,
                session_id: "child-session",
                turn_id: "child-turn",
                questions: [
                  {
                    id: "scope",
                    question: "选择交付范围",
                    options: ["本地", "共享"],
                  },
                ],
              },
            ],
      };
    } else if (call.method === "workflow.step.confirm") {
      commands.push(call);
      if (++attempts === 1)
        return route.fulfill({
          json: {
            jsonrpc: "2.0",
            id: call.id,
            error: { code: -32000, message: "审批暂不可用，请重试" },
          },
        });
      approved = true;
      result = { confirmed: true };
    } else if (call.method === "interaction.answer") {
      if (call.params.target === "child-question") {
        expect(call.params).toMatchObject({
          expected_revision: 5,
          payload: {
            session_id: "child-session",
            turn_id: "child-turn",
            answer: {
              kind: "user_questions",
              cancelled: false,
              answers: [
                { id: "scope", selected: ["本地"], custom: "仅当前项目" },
              ],
            },
          },
        });
        questionAnswered = true;
      } else {
        commands.push(call);
        toolApproved = true;
      }
      result = { answered: true };
    } else return route.fallback();
    return route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(url);
  const childPanel = page.locator(".sd-manager-child-flow");
  await expect(childPanel).toBeVisible();
  await expect(childPanel.locator(":scope > summary")).toHaveCount(0);
  const mainCollaboration = page
    .locator(".manager-workflow-summary")
    .getByRole("region", { name: "团队主管协作", exact: true });
  const childCollaboration = childPanel.getByRole("region", {
    name: "团队主管协作",
    exact: true,
  });
  const rootHistory = mainCollaboration.getByRole("article", {
    name: "主流程历史交互",
    exact: true,
  });
  const childHistory = childCollaboration.getByRole("article", {
    name: "子流程历史交互",
    exact: true,
  });
  const pending = childCollaboration.getByRole("article", {
    name: "确认子流程需求",
    exact: true,
  });
  const runtime = childCollaboration.getByRole("article", {
    name: "运行时工具审批",
    exact: true,
  });
  await expect(mainCollaboration.getByText("选择交付范围")).toHaveCount(0);
  const question = childCollaboration.getByRole("article", {
    name: "Agent 澄清问题",
    exact: true,
  });
  const choices = question.getByRole("group", { name: "选择交付范围" });
  await choices.getByRole("radio", { name: "本地" }).check();
  await choices
    .getByRole("textbox", { name: "补充说明（可选）" })
    .fill("仅当前项目");
  await question.getByRole("button", { name: "提交回答" }).click();
  await expect(question).toHaveCount(0);
  const draft = "保留子流程未提交意见";
  await pending.getByLabel("意见或修改要求", { exact: true }).fill(draft);
  for (const panel of [page.locator(".manager-workflow-summary"), childPanel]) {
    await rootHistory.locator("summary").first().click();
    await childHistory.locator("summary").first().click();
    await pending.locator("summary").first().click();
    await runtime.locator("summary").first().click();
    await panel
      .getByRole("button", { name: "刷新管理状态", exact: true })
      .click();
    for (const history of [rootHistory, childHistory])
      await expect(
        history.locator("details.sd-manager-disclosure"),
      ).not.toHaveAttribute("open");
    for (const current of [pending, runtime])
      await expect(
        current.locator("details.sd-manager-disclosure"),
      ).toHaveAttribute("open", "");
    await expect(
      pending.getByLabel("意见或修改要求", { exact: true }),
    ).toHaveValue(draft);
  }
  await pending.getByLabel("意见或修改要求", { exact: true }).fill("");
  await expect(
    childCollaboration.getByRole("heading", {
      name: "团队主管协作",
      exact: true,
    }),
  ).toBeVisible();
  // The card above already asks for this confirmation, so the child lists no blocker.
  await expect(
    childCollaboration.getByRole("region", { name: "当前阻塞点", exact: true }),
  ).toHaveCount(0);
  await expect(
    mainCollaboration.getByRole("region", { name: "当前阻塞点", exact: true }),
  ).toContainText("子流程待确认点");
  const continueDiscussion = childCollaboration.getByRole("button", {
    name: "与团队主管继续讨论",
    exact: true,
  });
  await expect(continueDiscussion).toBeEnabled();
  await expect(childPanel.locator(".sd-manager-log")).not.toHaveAttribute(
    "open",
  );
  await childPanel.locator(".sd-manager-log > summary").click();
  await expect(
    childPanel.getByText("已同步当前流程进度", { exact: true }),
  ).toBeVisible();
  const log = childPanel.locator(".sd-manager-log");
  await expect(log.locator(".notice")).toHaveCount(2);
  await expect(log.getByText("正在核对任务交付与后续执行计划…")).toBeVisible();
  const fullLog = log.getByRole("link", { name: "查看完整日志", exact: true });
  await expect(fullLog).toHaveCount(1);
  await expect(fullLog).toHaveAttribute(
    "href",
    /session_id=shared-manager-session/,
  );
  await expect(fullLog).toHaveAttribute("href", /turn_id=manager-turn-long/);
  await childCollaboration
    .getByRole("button", { name: "恢复团队主管", exact: true })
    .click();
  await expect
    .poll(() => commands.at(-1)?.params)
    .toMatchObject({
      target: "shared-controller",
      expected_revision: 3,
      payload: { epoch: 7 },
    });
  await expect(
    mainCollaboration.getByRole("button", { name: "人工接管", exact: true }),
  ).toBeVisible();
  await expect(
    childCollaboration.getByRole("button", { name: "人工接管", exact: true }),
  ).toBeVisible();
  await expect(
    mainCollaboration.getByRole("article", {
      name: "确认子流程需求",
      exact: true,
    }),
  ).toHaveCount(0);
  const card = childCollaboration.getByRole("article", {
    name: "确认子流程需求",
    exact: true,
  });
  await expect(
    card.getByRole("button", { name: "退回并反馈意见", exact: true }),
  ).toBeDisabled();
  await card
    .getByRole("button", { name: "确认：确认子流程需求", exact: true })
    .click();
  await expect(card.getByRole("alert")).toContainText("审批暂不可用，请重试");
  await card
    .getByRole("button", { name: "确认：确认子流程需求", exact: true })
    .click();
  await expect(card).toHaveCount(0);
  expect(commands.at(-1).params).toMatchObject({
    target: "child-instance",
    expected_revision: 8,
    payload: args,
  });
  await expect(
    mainCollaboration.getByRole("article", {
      name: "运行时工具审批",
      exact: true,
    }),
  ).toHaveCount(0);
  const tool = childCollaboration.getByRole("article", {
    name: "运行时工具审批",
    exact: true,
  });
  await tool.getByRole("button", { name: "仅允许本次", exact: true }).click();
  await expect(tool).toHaveCount(0);
  expect(commands.at(-1).params).toMatchObject({
    target: "tool-interaction",
    expected_revision: 3,
    payload: {
      session_id: "child-session",
      turn_id: "child-turn",
      answer: { kind: "tool_approval", outcome: "allowed_once" },
    },
  });
  await continueDiscussion.click();
  await expect(page).toHaveURL(
    (url) =>
      url.searchParams.get("tab") === "discussion" &&
      url.searchParams.get("session_id") === "shared-manager-session" &&
      !url.searchParams.has("task_id"),
  );
});

test("slow controller polling renders its result without overlapping requests and stops on unmount", async ({
  page,
}) => {
  const url = await fixture(page);
  let active = 0,
    maximum = 0,
    calls = 0;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method !== "query.orchestration") return route.fallback();
    calls++;
    active++;
    maximum = Math.max(maximum, active);
    try {
      await new Promise((resolve) => setTimeout(resolve, 4000));
      await route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            record: {
              id: "controller",
              revision: 1,
              data: { status: "active", reason: "slow controller observed" },
            },
            calls: [],
            messages: [],
            decisions: [],
          },
        },
      });
    } finally {
      active--;
    }
  });
  await page.goto(url);
  await expect(
    page
      .getByRole("region", { name: "团队主管协作" })
      .getByText("slow controller observed"),
  ).toBeVisible({ timeout: 6500 });
  expect(maximum).toBe(1);
  await page.getByRole("tab", { name: "工作流程", exact: true }).click();
  const before = calls;
  await page.waitForTimeout(3000);
  expect(calls).toBe(before);
});

test("manager context pins its session through delayed role discovery and accepts manager messages", async ({
  page,
}) => {
  page.on("pageerror", (error) => {
    throw error;
  });
  const url = await fixture(page);
  const manager = {
    id: "manager-agent:1",
    type: "agent",
    definition_id: "manager-agent",
    name: "团队主管",
    version: 1,
    role_ref: "manager-role:1",
    capability_ref: "manager-capability:1",
    data: {},
  };
  const instance = {
    id: "manager-instance:1",
    type: "agent_instance",
    definition_id: "manager-instance",
    name: "团队主管实例",
    scope: "global",
    data: { agent_revision_id: manager.id },
  };
  const binding = {
    installation: { key: { provider: "codex" } },
    agent_configuration: { agent_instance_id: instance.id },
    model: "fixture-model",
  };
  const session = {
    id: "manager-session",
    owner_id: "read-feature",
    agent: manager.id,
    runtime_binding: binding,
    lifecycle: "idle",
  };
  const controller = {
    id: "manager-controller",
    revision: 3,
    data: { epoch: 1, status: "active" },
  };
  const interaction = {
    id: "manager-question",
    revision: 4,
    session_id: session.id,
    turn_id: "manager-turn",
    kind: "agent_question",
    status: "pending",
    questions: [
      {
        id: "storage",
        question: "历史记录保留在哪里？",
        options: ["浏览器", "服务器"],
        option_descriptions: { 浏览器: "同一浏览器可见" },
      },
    ],
  };
  let answerRequest: any;
  let submitted: any;
  let chatApproved = false;
  const lookups: any[] = [];
  const codexToolEvents = [
    {
      id: "codex-list-records",
      tool: "devdesk_project_records_list",
      success: true,
      text: "已读取记录",
    },
    {
      id: "codex-read-artifact",
      tool: "devdesk_project_artifact_read",
      success: false,
      text: "没有权限读取该文件",
    },
  ].flatMap(({ id, tool, success, text }, index) => {
    const request = { id, tool, type: "dynamicToolCall", arguments: {} };
    return [
      { id: `${id}-start`, content: { ...request, status: "inProgress" } },
      {
        id: `${id}-end`,
        content: {
          ...request,
          status: "completed",
          success,
          contentItems: [{ type: "text", text }],
        },
      },
    ].map((event, phase) => ({
      ...event,
      kind: "tool",
      turn_id: "manager-turn",
      sequence: 6 + index * 2 + phase,
      time: 3001 + index * 10 + phase,
      provider_item: id,
      mode: "full",
      content: JSON.stringify(event.content),
    }));
  });
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    switch (call.method) {
      case "query.workflow_contexts":
        result = {
          agents: [
            {
              id: instance.id,
              actor: { name: manager.name, agent_revision_id: manager.id },
              entries: [
                {
                  kind: "controller",
                  instance_id: "read-instance",
                  instance_name: "团队主管编排",
                  owner_id: "read-feature",
                  session_id: session.id,
                  turn_id: "manager-turn",
                  status: "completed",
                  actor: { agent_revision_id: manager.id },
                  historical: false,
                },
              ],
            },
          ],
        };
        break;
      case "query.workflow_executions":
        result = { records: [] };
        break;
      case "query.configuration_index":
      case "query.configurations":
        result = {
          records: [
            {
              ...manager,
              id: "worker:1",
              definition_id: "worker",
              name: "需求分析师",
            },
            manager,
            instance,
            {
              id: "manager-role:1",
              type: "role",
              definition_id: "manager-role",
            },
            { id: "manager-capability:1", type: "capability", data: {} },
          ],
          total: 5,
        };
        break;
      case "query.sessions":
        lookups.push(call.params);
        result = {
          sessions: [{ ...session, id: "newer-manager-session" }, session],
        };
        break;
      case "query.session":
        expect(call.params.id).toBe(session.id);
        await new Promise((resolve) => setTimeout(resolve, 350));
        result = {
          session,
          controller,
          approval_context: chatApproved
            ? []
            : [
                {
                  id: "observed-decision",
                  revision: 7,
                  data: { request: { interaction: { title: "确认本轮PRD" } } },
                },
              ],
          turns: [{ id: "manager-turn", status: "completed" }],
          events: [
            {
              id: "manager-wakeup",
              turn_id: "manager-turn",
              kind: "user",
              content: JSON.stringify({
                renderer_version: "orchestration-task/v2",
                user_messages: ["请继续核对实现"],
                root: { revision: 123, user_request: "内部任务快照" },
              }),
              controller_messages: [
                {
                  id: "controller-input:submitted",
                  text: "请继续核对实现",
                  sender: { kind: "user" },
                  time: 1000,
                },
                {
                  text: "设计报告已完成。",
                  sender: { kind: "agent", name: "设计师 Agent" },
                  session_id: "designer-session",
                  turn_id: "designer-turn",
                },
                {
                  text: "提醒团队主管核对待恢复步骤。",
                  sender: { kind: "host" },
                },
                { text: "早期保存的输入。", sender: null },
              ],
              sequence: 1,
              time: 1500,
            },
            {
              id: "manager-response",
              turn_id: "manager-turn",
              kind: "assistant",
              content: "经理会话已正确加载",
              sequence: 2,
              time: 2000,
            },
            {
              id: "dispatch-native-event",
              turn_id: "manager-turn",
              kind: "tool",
              content: JSON.stringify({
                name: "devdesk_workflow_step_dispatch",
                arguments: {
                  execution_id: "review-execution",
                  debug: "内部执行参数",
                },
              }),
              sequence: 3,
              time: 3000,
            },
            {
              id: "read-workflow-call",
              turn_id: "manager-turn",
              kind: "tool",
              content: JSON.stringify({
                name: "devdesk_workflow_inspect",
                callId: "read-workflow",
              }),
              sequence: 4,
              time: 2800,
            },
            {
              id: "read-workflow-result",
              turn_id: "manager-turn",
              kind: "tool",
              provider_item: "tool/result:read-workflow",
              content: JSON.stringify({
                message: {
                  role: "tool",
                  toolCallId: "read-workflow",
                  isError: false,
                },
              }),
              sequence: 5,
              time: 2900,
            },
            ...codexToolEvents,
            {
              id: "manager-internal-status",
              turn_id: "manager-turn",
              kind: "status",
              content: "内部运行状态",
              sequence: 4,
              time: 4000,
            },
            {
              id: "later-manager-wakeup",
              turn_id: "manager-turn",
              kind: "user",
              content: JSON.stringify({
                renderer_version: "orchestration-task/v2",
              }),
              controller_messages: [
                {
                  id: "controller-input:submitted",
                  text: "请继续核对实现",
                  sender: { kind: "user" },
                  time: 1000,
                },
                {
                  id: "workflow-step-input:reply",
                  text: "选择2，继续",
                  sender: { kind: "user" },
                  time: 1750,
                },
              ],
              sequence: 5,
              time: 5000,
            },
          ],
          next_cursor: 9,
          controller_actions:
            call.params.action_cursor === 0
              ? {
                  events: [
                    {
                      id: "workflow-conversation:dispatch-receipt",
                      kind: "assistant",
                      turn_id: "manager-turn",
                      time: 2500,
                      sequence: 0,
                      content: "请执行「任务计划评审」。",
                      controller_message: {
                        action: "dispatch",
                        recipient: "Reviewer Agent",
                        execution_id: "review-execution",
                        record_id: "dispatch-receipt",
                        owner_id: "read-feature",
                      },
                    },
                  ],
                  next_cursor: 25,
                  more: false,
                }
              : { events: [], next_cursor: 25, more: false },
          controller_replies:
            call.params.reply_cursor === 0
              ? {
                  events: [
                    {
                      id: "workflow-worker-reply:reviewer-turn",
                      kind: "assistant",
                      time: 2700,
                      turn_id: "manager-turn",
                      sequence: 0,
                      content: JSON.stringify({
                        summary: "任务计划评审通过。",
                      }),
                      controller_message: {
                        reply: true,
                        sender: { kind: "agent", name: "Reviewer Agent" },
                        session_id: "reviewer-session",
                        turn_id: "reviewer-turn",
                        event_id: "reviewer-final-event",
                      },
                    },
                  ],
                  next_cursor: 27,
                  more: false,
                }
              : { events: [], next_cursor: 27, more: false },
          interactions: answerRequest
            ? [
                {
                  ...interaction,
                  status: "answered",
                  answered_at: 5500,
                  answer: answerRequest.payload.answer,
                },
              ]
            : [interaction],
          proposals: [],
          executions: [],
          formal_execution: true,
        };
        break;
      case "query.role_experience":
        result = { records: [], total: 0, unavailable: [] };
        break;
      case "interaction.answer":
        answerRequest = call.params;
        result = { answered: true };
        break;
      case "orchestration.input":
        submitted = call.params;
        chatApproved =
          call.params.payload.input === "确认PRD，继续执行后续步骤";
        result = {
          accepted: true,
          ...(chatApproved ? { approval: { status: "approved" } } : {}),
        };
        break;
      default:
        return route.fallback();
    }
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(url.replace("detail=manager", "detail=context"));
  await page.getByRole("link", { name: "查看此轮会话", exact: true }).click();
  const log = page.getByRole("log", { name: "讨论记录" });
  await expect(log).toContainText("经理会话已正确加载");
  await expect(
    log
      .getByRole("article", { name: `${manager.name} → 用户`, exact: true })
      .filter({ hasText: "经理会话已正确加载" }),
  ).toContainText("经理会话已正确加载");
  const dialogue = log.locator(".conversation-bubble");
  await expect(
    dialogue.filter({
      hasText:
        /请继续核对实现|选择2，继续|经理会话已正确加载|请执行「任务计划评审」|任务计划评审通过/,
    }),
  ).toHaveText([
    /请继续核对实现/,
    /选择2，继续/,
    /经理会话已正确加载/,
    /请执行「任务计划评审」/,
    /任务计划评审通过/,
  ]);
  const reviewerDispatch = log.getByRole("article", {
    name: `${manager.name} → Reviewer Agent`,
    exact: true,
  });
  await expect(
    reviewerDispatch.getByRole("link", { name: "原始派发回执 ↗" }),
  ).toHaveAttribute("href", /record_id=dispatch-receipt/);
  await expect(
    log.getByRole("article", { name: `用户 → ${manager.name}`, exact: true }),
  ).toHaveCount(2);
  await expect(
    log
      .getByRole("article", {
        name: `devdesk-host → ${manager.name}`,
        exact: true,
      })
      .filter({ hasText: "提醒团队主管核对待恢复步骤。" }),
  ).toContainText("提醒团队主管核对待恢复步骤。");
  await expect(
    log.getByRole("article", { name: "来源未记录", exact: true }),
  ).toContainText("早期保存的输入。");
  const designAgent = log.getByRole("article", {
    name: `设计师 Agent → ${manager.name}`,
    exact: true,
  });
  await expect(designAgent).toContainText("设计报告已完成。");
  await expect(
    designAgent.getByRole("link", { name: "原始事件 ↗" }),
  ).toHaveAttribute(
    "href",
    /id=designer-session&diagnostic_turn_id=designer-turn/,
  );
  await expect(log).not.toContainText(/内部任务快照|内部运行状态|内部执行参数/);
  const reviewReply = log.getByRole("article", {
    name: `Reviewer Agent → ${manager.name}`,
    exact: true,
  });
  await expect(reviewReply).toContainText("任务计划评审通过。");
  await expect(
    reviewReply.getByRole("link", { name: "原始事件 ↗" }),
  ).toHaveAttribute(
    "href",
    /id=reviewer-session&event_id=reviewer-final-event/,
  );
  await expect(log.getByText("请求派发 Agent 执行。")).toHaveCount(0);
  const platformRequest = log
    .getByRole("article", {
      name: `${manager.name} → devdesk-host`,
      exact: true,
    })
    .filter({ hasText: "请求查看工作流程。" });
  await expect(
    platformRequest.getByRole("link", { name: "原始事件 ↗" }),
  ).toHaveAttribute("href", /event_id=read-workflow-call/);
  const platformReply = log
    .getByRole("article", {
      name: `devdesk-host → ${manager.name}`,
      exact: true,
    })
    .filter({ hasText: "「查看工作流程」已返回。" });
  await expect(
    platformReply.getByRole("link", { name: "原始事件 ↗" }),
  ).toHaveAttribute("href", /event_id=read-workflow-result/);
  const nativeExchange = dialogue.filter({
    hasText: /查找项目记录|读取项目产物/,
  });
  await expect(nativeExchange).toHaveText([
    /团队主管 → devdesk-host.*请求查找项目记录。/s,
    /devdesk-host → 团队主管.*「查找项目记录」已返回。/s,
    /团队主管 → devdesk-host.*请求读取项目产物。/s,
    /devdesk-host → 团队主管.*「读取项目产物」失败。.*没有权限读取该文件/s,
  ]);
  for (const [index, event] of codexToolEvents.entries()) {
    await expect(
      nativeExchange.nth(index).getByRole("link", { name: "原始事件 ↗" }),
    ).toHaveAttribute("href", new RegExp(`event_id=${event.id}$`));
  }
  const choices = page.getByRole("group", { name: "历史记录保留在哪里？" });
  const local = choices.getByRole("radio", { name: "浏览器" });
  await expect(local).toHaveAccessibleDescription("同一浏览器可见");
  await choices.getByRole("radio", { name: "服务器" }).check();
  await local.check();
  await expect(
    choices.getByRole("radio", { name: "服务器" }),
  ).not.toBeChecked();
  await choices
    .getByRole("textbox", { name: "补充说明（可选）" })
    .fill("限同源");
  await page.getByRole("button", { name: "提交回答", exact: true }).click();
  await expect
    .poll(() => answerRequest)
    .toMatchObject({
      target: interaction.id,
      expected_revision: 4,
      payload: {
        session_id: session.id,
        turn_id: "manager-turn",
        answer: {
          kind: "user_questions",
          cancelled: false,
          answers: [{ id: "storage", selected: ["浏览器"], custom: "限同源" }],
        },
      },
    });
  await expect(
    page.getByRole("combobox", { name: "Agent", exact: true }),
  ).toHaveValue(manager.id);
  await expect(page.getByLabel("讨论会话", { exact: true })).toHaveValue(
    session.id,
  );
  await expect(page.getByLabel("讨论轮次", { exact: true })).toHaveValue(
    "manager-turn",
  );
  expect(
    lookups.every((params) => !params.agent && !params.agent_instance_id),
  ).toBe(true);
  await page.getByRole("button", { name: "讨论输入", exact: true }).click();
  await page
    .getByRole("textbox", { name: "讨论输入", exact: true })
    .fill("只导出 ID 和名称。");
  await page.getByRole("button", { name: "发送", exact: true }).click();
  await expect
    .poll(() => submitted)
    .toMatchObject({
      target: controller.id,
      payload: {
        epoch: 1,
        input: "只导出 ID 和名称。",
        message_source: { kind: "user" },
        approval_context: [{ id: "observed-decision", revision: 7 }],
      },
    });
  await expect(
    page.getByText("当前待审批：确认本轮PRD", { exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "讨论输入", exact: true }).click();
  await page
    .getByRole("textbox", { name: "讨论输入", exact: true })
    .fill("确认PRD，继续执行后续步骤");
  await page.getByRole("button", { name: "发送", exact: true }).click();
  await expect
    .poll(() => submitted.payload.input)
    .toBe("确认PRD，继续执行后续步骤");
  await expect(
    page.getByText(
      "已登记人工批准并处理当前结果，后续步骤由流程驱动继续执行。",
      { exact: true },
    ),
  ).toBeVisible();
});

test("manager shows the current blocker without scheduling configuration at desktop and mobile widths", async ({
  page,
}) => {
  const url = await fixture(page);
  const reason = `${"需要导出哪些字段？".repeat(28)}\n最后一项需要确认导出的时间范围。`;
  const driverReason = `${"正在处理经理的调度状态。".repeat(25)}\n请补充原任务信息。`;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    if (call.method === "query.orchestration")
      result = { record: { id: "controller", data: { status: "active" } } };
    else if (call.method === "query.workflow_driver")
      result = {
        driver: {
          revision: 7,
          data: {
            mode: "agent-workflow",
            epoch: 1,
            reason: driverReason.slice(0, 256),
            reason_truncated: true,
          },
        },
        waiting: [
          {
            instance_id: "read-instance",
            execution_id: "requirements-execution",
            revision: 11,
            plan_revision_id: "input-plan",
            control_version: 3,
            step_revision: 5,
            step: "requirements",
            step_name: "澄清需求与PRD",
            status: "waiting_input",
            reason: reason.slice(0, 256),
            reason_truncated: true,
            actions: {},
            waiting_for: [],
          },
        ],
      };
    else if (
      call.method === "query.workflow_instance" &&
      call.params.view === "reason"
    ) {
      expect(call.params.project_id).toBe("read-project");
      expect(call.params.id).toBe("read-instance");
      result = call.params.execution_id
        ? { revision: 5, reason }
        : { revision: 7, reason: driverReason };
    } else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(url);
  const manager = page.getByRole("region", {
    name: "团队主管协作",
    exact: true,
  });
  await expect(
    manager.getByRole("region", { name: "当前阻塞点" }),
  ).toContainText("最后一项需要确认导出的时间范围。");
  await expect(
    manager.getByText("请补充原任务信息。", { exact: false }),
  ).toBeVisible();
  await expect(
    manager
      .getByRole("region", { name: "当前阻塞点" })
      .locator(".workflow-reason-text"),
  ).toHaveText(reason);
  await expect(
    manager.getByText("调度与经理管理", { exact: true }),
  ).toHaveCount(0);
  await expect(manager.getByLabel("切换调度模式", { exact: true })).toHaveCount(
    0,
  );
  await expect(manager.locator(".sd-manager-configuration-row")).toHaveCount(0);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(manager.getByLabel("回复团队主管", { exact: true })).toHaveCount(
    1,
  );
  await expect(
    manager.getByLabel("补充本次任务", { exact: true }),
  ).toBeVisible();
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
});

test("经理页区分平台材料与人工输入，并保留过期的人工回答", async ({ page }) => {
  const url = await fixture(page);
  let revision = 5;
  let fail = true;
  const commands: any[] = [];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    if (call.method === "query.orchestration")
      result = {
        record: {
          id: "manager",
          revision: 1,
          data: { status: "active", owner_id: "read-feature", epoch: 1 },
        },
      };
    else if (call.method === "query.workflow_driver")
      result = {
        driver: { data: { mode: "agent-workflow" } },
        waiting: [
          {
            instance_id: "child-input",
            ancestor_instance_ids: ["read-instance"],
            execution_id: "child-execution",
            step: "repair",
            step_name: "补齐验收材料",
            status: "waiting_input",
            reason: "请补充原失败报告",
            revision: 11,
            plan_revision_id: "child-plan",
            control_version: 3,
            step_revision: revision,
          },
          {
            instance_id: "read-instance",
            execution_id: "design-review",
            step: "design_review",
            status: "waiting_input",
            reason: "请转交冻结源码",
            failure_code: "platform_material_needed",
          },
        ],
      };
    else if (call.method === "workflow.step.input") {
      commands.push(call.params);
      if (fail)
        return route.fulfill({
          json: {
            jsonrpc: "2.0",
            id: call.id,
            error: { code: -32000, message: "temporary failure" },
          },
        });
      result = { status: "queued" };
    } else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(url);
  const blockers = page.getByRole("region", { name: "当前阻塞点" });
  await expect(
    blockers.getByText("design_review · 等待平台材料"),
  ).toBeVisible();
  const input = blockers.getByLabel("补充本次任务", { exact: true });
  await expect(input).toHaveCount(1);
  const raw = "保留原断言。\n核对原报告与修复后的结果。";
  await input.fill(raw);
  revision = 6;
  await page.getByRole("button", { name: "刷新管理状态", exact: true }).click();
  await expect(blockers).toContainText("步骤或计划已变化，原输入已保留");
  await expect(input).toHaveValue(raw);
  await expect(
    blockers.getByRole("button", { name: "提交补充输入", exact: true }),
  ).toBeDisabled();
  expect(commands).toEqual([]);
  await blockers.getByRole("button", { name: "使用当前步骤重新核对" }).click();
  await blockers
    .getByRole("button", { name: "提交补充输入", exact: true })
    .click();
  await expect(blockers.getByRole("alert")).toContainText("temporary failure");
  await expect(input).toHaveValue(raw);
  fail = false;
  await blockers
    .getByRole("button", { name: "提交补充输入", exact: true })
    .click();
  await expect.poll(() => commands.length).toBe(2);
  expect(commands[1]).toEqual(commands[0]);
  expect(commands[0]).toMatchObject({
    target: "child-input",
    expected_revision: 11,
    payload: {
      execution_id: "child-execution",
      step: "repair",
      plan_revision_id: "child-plan",
      control_version: 3,
      expected_step_revision: 6,
      input: raw,
    },
  });
  await expect(input).toHaveValue("");
});

test("Agent 模式在经理页展示步骤人工确认并保留失败结果给经理处理", async ({
  page,
}) => {
  const url = await fixture(page);
  let submitted: any;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    if (call.method === "query.orchestration")
      result = {
        record: { id: "manager", data: { status: "active" } },
        decisions: [
          {
            id: "input-decision",
            revision: 1,
            current: true,
            definition_id: "read-instance",
            data: {
              status: "pending",
              request: {
                operation: "workflow.step.input",
                arguments: {
                  execution_id: "input-execution",
                  input:
                    "原报告：<script>保留原始文本</script>\n不得改写为通过。",
                },
                interaction: {
                  title: "转交原报告",
                  requested_action: "确认原样转交",
                  materials: [],
                  evidence: [],
                },
              },
            },
          },
        ],
      };
    else if (call.method === "query.workflow_driver")
      result = {
        driver: { data: { mode: "agent-workflow" } },
        workflow_approval_pending: true,
        waiting: [
          {
            instance_id: "read-instance",
            execution_id: "failed-green",
            step: "green",
            step_name: "T04 独立 Green",
            status: "awaiting_acceptance",
            reason: "一项断言失败",
            recovery: { status: "needs_manager", human_required: false },
            retry_count: 1,
            retry_limit: 3,
          },
        ],
        approvals: [
          {
            instance_id: "read-instance",
            owner_id: "read-feature",
            revision: 12,
            operation: "workflow.step.confirm",
            human_required: true,
            arguments: {
              execution_id: "human-gate",
              plan_revision_id: "gate-plan",
              control_version: 4,
              expected_step_revision: 7,
              input_digest: "original-input",
              outputs: { result: "sealed-output" },
              accept_result: true,
            },
            interaction: {
              title: "确认本轮验收",
              requested_action: "审阅当前验收材料",
              materials: [],
              evidence: [],
            },
          },
          {
            instance_id: "read-instance",
            operation: "workflow.step.approve",
            human_required: false,
            arguments: { execution_id: "failed-green" },
            interaction: { title: "自动校验失败", materials: [], evidence: [] },
          },
        ],
      };
    else if (call.method === "workflow.step.confirm") {
      submitted = call.params;
      result = { status: "confirmed" };
    } else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(url);
  const card = page.getByRole("article", { name: "确认本轮验收", exact: true });
  await expect(card).toBeVisible();
  const inputCard = page.getByRole("article", {
    name: "转交原报告",
    exact: true,
  });
  await inputCard
    .getByText("拟转交的补充输入（原文）", { exact: true })
    .click();
  await expect(inputCard.locator(".sd-manager-feedback-text")).toHaveText(
    "原报告：<script>保留原始文本</script>\n不得改写为通过。",
  );
  await expect(inputCard.locator("script")).toHaveCount(0);
  await expect(
    page.getByRole("article", { name: "自动校验失败", exact: true }),
  ).toHaveCount(0);
  await expect(page.getByText("T04 独立 Green · 待团队主管恢复")).toBeVisible();
  await expect(page.getByText(/本步骤已重试 1\/3 次/)).toBeVisible();
  await card
    .getByRole("button", { name: /确认|批准/ })
    .first()
    .click();
  await expect
    .poll(() => submitted)
    .toMatchObject({
      target: "read-instance",
      expected_revision: 12,
      payload: {
        execution_id: "human-gate",
        plan_revision_id: "gate-plan",
        control_version: 4,
        expected_step_revision: 7,
        input_digest: "original-input",
        outputs: { result: "sealed-output" },
      },
    });
});

test("协作中的团队主管可回复、可接管，状态刷新恢复后清除超时提示", async ({
  page,
}) => {
  const url = await fixture(page);
  let failRead = false;
  let status = "active";
  const commands: { method: string; params: any }[] = [];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "query.orchestration") {
      if (call.params.view === "runtime")
        return route.fulfill({
          json: { jsonrpc: "2.0", id: call.id, result: { changed: false } },
        });
      expect(call.params.root_instance_id).toBe("read-instance");
      if (failRead)
        return route.fulfill({
          json: {
            jsonrpc: "2.0",
            id: call.id,
            error: { code: -32000, message: "TimeoutError: signal timed out" },
          },
        });
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            record: {
              id: "flow-controller",
              revision: 2,
              data: { status, epoch: 1, owner_id: "read-feature" },
            },
          },
        },
      });
    }
    if (
      [
        "orchestration.input",
        "orchestration.takeover",
        "orchestration.resume",
      ].includes(call.method)
    ) {
      commands.push({ method: call.method, params: call.params });
      if (call.method === "orchestration.takeover") status = "paused";
      if (call.method === "orchestration.resume") status = "active";
      return route.fulfill({
        json: { jsonrpc: "2.0", id: call.id, result: { accepted: true } },
      });
    }
    return route.fallback();
  });
  await page.goto(url);
  const manager = page.getByRole("region", {
    name: "团队主管协作",
    exact: true,
  });
  await expect(manager).toContainText("协作中");
  failRead = true;
  await page.getByRole("button", { name: "刷新管理状态", exact: true }).click();
  await expect(manager).toContainText("暂时无法刷新经理状态");
  failRead = false;
  await page.getByRole("button", { name: "刷新管理状态", exact: true }).click();
  await expect(manager).not.toContainText("暂时无法刷新经理状态");
  await expect(
    manager.getByLabel("回复团队主管", { exact: true }),
  ).toBeVisible();
  await manager.getByRole("button", { name: "人工接管", exact: true }).click();
  await expect(
    manager.getByRole("button", { name: "恢复团队主管", exact: true }),
  ).toBeVisible();
  expect(
    commands.find((command) => command.method === "orchestration.takeover")
      ?.params.target,
  ).toBe("flow-controller");
  await manager
    .getByRole("button", { name: "恢复团队主管", exact: true })
    .click();
  await expect(manager).toContainText("协作中");
});

test("paused root manager shows the changed model before it resumes, without configuration controls", async ({
  page,
}) => {
  const url = await fixture(page);
  let adopted: Record<string, unknown> | undefined;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    if (
      call.method === "query.orchestration" &&
      call.params.view === "runtime"
    ) {
      expect(call.params.id).toBe("controller");
      result = {
        changed: true,
        plan: { plan_revision_id: "plan-a" },
        project_configuration: { id: "configuration:2" },
        roles: [
          {
            role_ref: "manager-role:1",
            role_name: "主管岗",
            orchestrator: true,
            changed: true,
            from: { model_ref: "model-old:1", harness_ref: "harness-old:1" },
            to: { model_ref: "model-new:1", harness_ref: "harness-new:1" },
          },
        ],
        refusals: [],
        waiting_for: [],
        sessions: [],
      };
    } else if (call.method === "query.orchestration") {
      result = {
        record: {
          id: "controller",
          revision: adopted ? 2 : 1,
          data: {
            status: adopted ? "active" : "paused",
            epoch: adopted ? 4 : 3,
            role_ref: "manager-role:1",
            agent_revision_id: "manager-old:1",
            harness_permission_ref: "context-old:1",
          },
        },
        calls: [],
        messages: [],
        decisions: [],
      };
    } else if (call.method === "query.configuration_index") {
      result = {
        records: [
          {
            id: "manager-new:1",
            type: "agent",
            definition_id: "manager-new",
            name: "Selected manager",
            version: 1,
            scope: "global",
            role_ref: "manager-role:1",
            data: {},
          },
          {
            id: "developer-agent:1",
            type: "agent",
            definition_id: "developer-agent",
            name: "Developer cannot manage projects",
            version: 1,
            scope: "global",
            role_ref: "developer-role:1",
            data: {},
          },
          {
            id: "context-new:1",
            type: "permission_profile",
            definition_id: "context-new",
            name: "Selected budget",
            version: 1,
            scope: "global",
            data: { target_kind: "harness" },
          },
        ],
        total: 3,
      };
    } else if (call.method === "orchestration.resume") {
      adopted = call.params.payload;
      result = { id: "controller" };
    } else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(url);
  const panel = page.getByRole("region", { name: "团队主管协作" });
  await expect(panel.getByText("调度与经理管理", { exact: true })).toHaveCount(
    0,
  );
  await expect(
    panel.getByLabel("经理 Agent 精确修订", { exact: true }),
  ).toHaveCount(0);
  await panel
    .getByRole("button", { name: "恢复团队主管", exact: true })
    .click();
  const choice = panel.getByRole("group", { name: "选择恢复后使用的模型" });
  await expect(choice.getByRole("row", { name: /主管岗/ })).toContainText(
    "model-new:1 · harness-new:1",
  );
  expect(adopted).toBeUndefined();
  await expect(
    choice.getByRole("button", { name: "保持原模型恢复", exact: true }),
  ).toBeEnabled();
  await choice
    .getByRole("button", { name: "按项目当前配置恢复", exact: true })
    .click();
  await expect.poll(() => adopted).toEqual({ epoch: 3, runtime: "project" });
  await expect(
    panel.getByRole("button", { name: "人工接管", exact: true }),
  ).toBeVisible();
});

for (const failure of ["catalog", "defaults"] as const) {
  test(`Standard details keep errors visible when ${failure} loading fails`, async ({
    page,
  }) => {
    const url = await fixture(page, failure);
    await page.goto(url);
    const standard = page
      .getByRole("region", { name: "流程规范", exact: true })
      .locator(".sd-work-standard");
    await standard
      .getByRole("button", { name: "采用的规范", exact: true })
      .click();
    await expect(standard.getByRole("alert")).toContainText(
      "controlled read failure",
    );
    await expect(standard.getByText(/规范采用历史/)).toHaveCount(0);
    await expect(
      standard.getByText("与其他工作比较规范", { exact: true }),
    ).toHaveCount(0);
  });
}

test("a timed-out adopted configuration can be read again using its diagnostic ID", async ({
  page,
}) => {
  const url = await fixture(page);
  let trace: string | undefined;
  let reads = 0;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "query.work_configuration" && ++reads === 1) {
      expect(call.params.view).toBe("selection");
      trace = (await route.request().allHeaders())["x-devdesk-trace-id"];
      return;
    }
    return route.fallback();
  });
  await page.goto(url);
  const panel = page
    .getByRole("region", { name: "流程规范", exact: true })
    .locator(".sd-work-standard");
  const open = panel.getByRole("button", { name: "采用的规范", exact: true });
  await expect(open).toBeVisible();
  await page.evaluate(() => {
    const original = AbortSignal.timeout;
    AbortSignal.timeout = (ms) =>
      original.call(AbortSignal, ms === 30000 ? 1200 : ms);
  });
  await open.click();
  const alert = panel.getByRole("alert");
  await expect(alert).toContainText("读取超时");
  expect(trace).toMatch(/^[a-f0-9]{32}$/);
  await expect(alert).toContainText(`query.work_configuration · 请求 ${trace}`);
  await panel.getByRole("button", { name: "重新读取规范与授权" }).click();
  await expect(alert).toHaveCount(0);
  await expect.poll(() => reads).toBe(2);
  await expect(
    panel.getByText("正在读取规范与授权…", { exact: true }),
  ).toHaveCount(0);
});

test("Standard and authorization open independently on one row without comparison or history controls", async ({
  page,
}, info) => {
  const url = await fixture(page);
  const reads: string[] = [];
  page.on("request", (request) => {
    if (request.url().endsWith("/rpc"))
      reads.push(operationCall(request).method);
  });
  await page.goto(url);
  const standard = page
    .getByRole("region", { name: "流程规范", exact: true })
    .locator(".sd-work-standard");
  const adopted = standard.getByRole("button", {
    name: "采用的规范",
    exact: true,
  });
  const authorization = standard.getByRole("button", {
    name: "执行者与授权",
    exact: true,
  });
  await expect(adopted).toHaveAttribute("aria-expanded", "false");
  await expect(authorization).toHaveAttribute("aria-expanded", "false");
  const [left, right] = await Promise.all([
    adopted.boundingBox(),
    authorization.boundingBox(),
  ]);
  expect(Math.abs(left!.y - right!.y)).toBeLessThan(2);
  await authorization.click();
  await expect(
    standard.getByRole("region", { name: "执行者与授权内容", exact: true }),
  ).toBeVisible();
  await expect(
    standard.getByRole("region", { name: "采用的规范内容", exact: true }),
  ).toBeHidden();
  await expect(adopted).toHaveAttribute("aria-expanded", "false");
  await adopted.click();
  await expect(
    standard.getByRole("region", { name: "采用的规范内容", exact: true }),
  ).toBeVisible();
  await expect(authorization).toHaveAttribute("aria-expanded", "true");
  await expect(
    standard.getByRole("button", { name: "保存采用的规范", exact: true }),
  ).toHaveCount(0);
  await expect(
    standard.getByText("与其他工作比较规范", { exact: true }),
  ).toHaveCount(0);
  await expect(standard.getByText(/规范采用历史/)).toHaveCount(0);
  await expect(standard.getByText(/展开查看/)).toHaveCount(0);
  expect(reads).not.toContain("query.work_standard_choices");
  expect(reads).not.toContain("query.work_standard_diff");
  await page.screenshot({
    path: info.outputPath("standard-and-authorization.png"),
    fullPage: true,
  });
  await page.setViewportSize({ width: 390, height: 844 });
  const [narrowLeft, narrowRight] = await Promise.all([
    adopted.boundingBox(),
    authorization.boundingBox(),
  ]);
  expect(Math.abs(narrowLeft!.y - narrowRight!.y)).toBeLessThan(2);
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
});

for (const catalogState of ["pending", "failed"] as const) {
  test(`manager runtime remains visible when configuration catalog is ${catalogState}`, async ({
    page,
  }) => {
    const url = await fixture(page);
    let release!: () => void;
    const blocked = new Promise<void>((resolve) => {
      release = resolve;
    });
    await page.route("**/rpc", async (route) => {
      const call = operationCall(route.request());
      let result: any;
      if (call.method === "query.configuration_index") {
        if (catalogState === "pending") await blocked;
        return route.fulfill({
          json: {
            jsonrpc: "2.0",
            id: call.id,
            error: {
              code: -32000,
              message: "catalog unavailable",
              data: { code: "read_failed" },
            },
          },
        });
      } else if (call.method === "query.orchestration") {
        result = {
          record: {
            id: "controller",
            revision: 1,
            data: {
              status: "active",
              epoch: 5,
              reason: "actual manager is active",
            },
          },
          calls: [],
          messages: [],
          decisions: [],
        };
      } else if (call.method === "query.workflow_driver") {
        result = { driver: { data: { mode: "agent-workflow", epoch: 7 } } };
      } else return route.fallback();
      await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    });
    try {
      await page.goto(url);
      const panel = page.getByRole("region", { name: "团队主管协作" });
      await expect(panel.getByText("协作中", { exact: true })).toBeVisible({
        timeout: 6500,
      });
      await expect(
        panel.getByText("actual manager is active", { exact: true }),
      ).toBeVisible();
      await expect(
        panel.getByRole("button", { name: "人工接管", exact: true }),
      ).toBeEnabled();
      await expect(panel).not.toContainText("当前调度：manual");
      await expect(panel).not.toContainText("发送指令后启动团队主管");
      await expect(
        panel.getByText("调度与经理管理", { exact: true }),
      ).toHaveCount(0);
      await expect(
        panel.getByText("配置选项暂不可用", { exact: false }),
      ).toHaveCount(0);
    } finally {
      release();
    }
  });
}

test("流程、材料、步骤上下文、Agent 讨论和审计定位同一执行与轮次", async ({
  page,
}, info) => {
  const url = await fixture(page, undefined, true);
  const pageErrors: string[] = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  const execution = {
    id: "11111111-2222-4333-8444-555555555555",
    step: "requirements",
    node_id: "77777777-8888-4999-8aaa-bbbbbbbbbbbb",
    round: 1,
    status: "completed",
    reason: "需求已整理",
    session_id: "22222222-3333-4444-8555-666666666666",
    turn_id: "33333333-4444-4555-8666-777777777777",
    plan_revision_id: "55555555-6666-4777-8888-999999999999",
    inputs: {},
    outputs: { result: "44444444-5555-4666-8777-888888888888" },
  };
  const record = {
    ...execution,
    execution_id: execution.id,
    instance_id: "read-instance",
    instance_name: "需求流程",
    owner_id: "read-feature",
    owner_kind: "feature",
    feature_id: "read-feature",
    owner_title: "读取隔离 Feature",
    step_name: "澄清需求",
    stage: "requirements",
    actor: {
      name: "需求分析师",
      agent_instance_id: "66666666-7777-4888-8999-aaaaaaaaaaaa",
    },
    historical: false,
    outputs: [
      {
        id: "44444444-5555-4666-8777-888888888888",
        name: "需求报告",
        port: "report",
        turn_id: "33333333-4444-4555-8666-777777777777",
      },
    ],
  };
  const pendingExecution = {
    ...execution,
    id: "future-execution",
    step: "future",
    node_id: "future-node",
    status: "queued",
    reason: "",
    session_id: null,
    turn_id: null,
    outputs: {},
  };
  const pendingRecord = {
    ...record,
    ...pendingExecution,
    execution_id: pendingExecution.id,
    step_name: "尚未产生的步骤",
    outputs: [],
    context_available: false,
    execution_available: false,
  };
  const plan = {
    stages: [{ key: "requirements", name: "需求阶段" }],
    steps: [
      {
        key: "requirements",
        node_id: "77777777-8888-4999-8aaa-bbbbbbbbbbbb",
        name: "澄清需求",
        stage: "requirements",
        executor: { type: "agent" },
        outputs: {},
      },
      {
        key: "future",
        node_id: "future-node",
        name: "尚未产生的步骤",
        stage: "requirements",
        executor: { type: "agent" },
      },
    ],
  };
  const worker = {
    id: "worker:1",
    type: "agent",
    definition_id: "worker",
    name: "需求分析师",
    version: 1,
    capability_ref: "capability:1",
    data: {},
  };
  const binding = {
    installation: { key: { provider: "codex" } },
    model: "fixture",
    agent_configuration: {
      agent_instance_id: "66666666-7777-4888-8999-aaaaaaaaaaaa",
    },
  };
  const session = {
    id: "22222222-3333-4444-8555-666666666666",
    project_id: "read-project",
    feature_id: "read-feature",
    owner_id: "read-feature",
    agent: worker.id,
    runtime_binding: binding,
    lifecycle: "idle",
  };
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    switch (call.method) {
      case "query.workflow_executions":
        result = call.params.execution_id
          ? {
              record: {
                ...record,
                outputs: [],
                input_materials: [
                  {
                    id: "upstream-request",
                    port: "work",
                    name: "原始需求文档",
                  },
                ],
              },
              execution,
              facts: [
                {
                  id: "decision",
                  type: "workflow_confirmation",
                  name: "人类确认回执",
                  created_at: 1,
                  data: { actor: "human", reason: "核对完成" },
                },
              ],
            }
          : {
              records: [
                record,
                pendingRecord,
                {
                  ...record,
                  id: "previous-execution",
                  execution_id: "previous-execution",
                  step_name: "首轮需求",
                  historical: true,
                  outputs: [],
                },
              ],
            };
        break;
      case "query.workflow_progress":
        result = {
          record: {
            id: "read-instance",
            data: { owner_id: "read-feature", status: "running" },
          },
          counts: { total: 2, completed: 1, running: 0, waiting: 1, failed: 0 },
          stages: [],
          next_stage_offset: null,
          observed_only: true,
        };
        break;
      case "query.workflow_instance": {
        const runtime = {
          owner_id: "read-feature",
          status: "running",
          steps: [execution, pendingExecution],
          plan: { document: plan },
        };
        result = {
          record: { id: "read-instance", name: "需求流程", data: runtime },
          runtime,
          plan,
          children: [],
          history: [],
          actors: { [execution.id]: record.actor },
          output_names: { "44444444-5555-4666-8777-888888888888": "需求报告" },
        };
        break;
      }
      case "query.workflow_materials": {
        const reports = [
          {
            ...record,
            id: "earlier-report",
            delivery_name: "需求报告",
            delivery_ref: "report:1",
            step_name: "首轮需求",
            historical: true,
            created_at: 1720000001000,
          },
          {
            ...record,
            id: "44444444-5555-4666-8777-888888888888",
            delivery_name: "需求报告",
            delivery_ref: "report:2",
            created_at: 1720000002000,
          },
        ];
        const otherGroups = [
          {
            ...record,
            id: "design-review",
            group_id: "design-review",
            group_size: 1,
            step: "design_review",
            step_name: "Review and Approve Design",
            delivery_name: "Review Report",
            delivery_ref: "review:1",
            input_materials: [
              { port: "workspace", name: "Workspace Snapshot" },
              { port: "design", name: "Design Document" },
            ],
          },
          {
            ...record,
            id: "design",
            group_id: "design",
            group_size: 1,
            step_name: "Design Architecture and Interfaces",
            delivery_name: "Design Document",
            delivery_ref: "design:1",
          },
        ];
        const groups = [
          {
            ...reports[0],
            group_id: "requirements-report",
            group_size: reports.length,
            selected_position:
              reports.findIndex(
                (row) => row.id === call.params.selected_output_id,
              ) + 1,
          },
          ...otherGroups,
        ].filter((row) =>
          row.delivery_name
            .toLowerCase()
            .includes(call.params.search?.toLowerCase() || ""),
        );
        result = call.params.output_id
          ? {
              record: { ...record, delivery_name: "需求报告", port: "report" },
              output: {
                delivery_ref: "report:1",
                value: "这份材料来自本轮需求分析",
              },
              definitions: {},
            }
          : call.params.view === "directory"
            ? {
                groups,
                total: groups.reduce((sum, group) => sum + group.group_size, 0),
                group_count: groups.length,
              }
            : call.params.group_id === "requirements-report"
              ? { records: reports, total: reports.length }
              : call.params.execution_id
                ? {
                    records: [
                      {
                        ...record,
                        id: "44444444-5555-4666-8777-888888888888",
                        delivery_name: "需求报告",
                      },
                      {
                        ...record,
                        id: "other-round-output",
                        delivery_name: "其他轮次材料",
                        turn_id: "other-turn",
                      },
                    ],
                    total: 2,
                  }
                : { records: [...reports, ...otherGroups], total: 4 };
        break;
      }
      case "query.workflow_contexts":
        result = {
          executions: [record, pendingRecord],
          agents: [
            {
              id: "66666666-7777-4888-8999-aaaaaaaaaaaa",
              actor: record.actor,
              entries: [{ ...record, task_available: true, kind: "step" }],
            },
          ],
        };
        break;
      case "query.execution_task":
        expect(call.params.turn_id).toBe(
          "33333333-4444-4555-8666-777777777777",
        );
        result = {
          configured: true,
          turn_id: "33333333-4444-4555-8666-777777777777",
          current_feature: { id: "read-feature", title: "更正后的需求名称" },
          input_material_names: { "upstream-request": "原始需求文档" },
          task: {
            task_instructions: "这是此轮实际冻结的需求输入",
            inputs: {
              requirements: "已批准的 PRD 正文",
              design: "实际发给 Agent 的设计正文",
              test_configuration: { independent_runner: "node_test" },
            },
            input_sources: {
              result: { source_output_id: "upstream-request" },
              requirements: {
                source_output_id: "approved-prd",
                source_owner_id: "parent-feature",
              },
              design: {
                binding: { source: { step: "$input", port: "design" } },
              },
              test_configuration: {
                binding: {
                  source: { step: "$input", port: "test_configuration" },
                },
              },
            },
            user_request: {
              feature_id: "read-feature",
              title: "最初的需求名称",
            },
            rendered_input: "最初的需求名称",
          },
        };
        break;
      case "query.configuration_index":
        result = {
          records: [
            worker,
            {
              id: "66666666-7777-4888-8999-aaaaaaaaaaaa",
              type: "agent_instance",
              name: "需求分析师实例",
              data: { agent_revision_id: worker.id },
            },
          ],
          total: 2,
        };
        break;
      case "query.sessions":
        result = { sessions: [session] };
        break;
      case "query.session":
        expect(call.params.id).toBe(session.id);
        result = {
          session,
          workflow_context: {
            instance_id: "read-instance",
            step_instance_id: execution.id,
          },
          formal_execution: true,
          turns: [
            { id: "33333333-4444-4555-8666-777777777777", status: "completed" },
            { id: "other-turn", status: "completed" },
          ],
          events: [
            {
              id: "request",
              turn_id: "33333333-4444-4555-8666-777777777777",
              kind: "user",
              content: JSON.stringify({
                task_instructions: "需求分析",
                source: { execution_id: execution.id },
                inputs: {
                  design: "实际发给 Agent 的设计正文",
                  test_configuration: { independent_runner: "node_test" },
                },
                input_sources: {
                  work: {
                    source_output_id: "upstream-request",
                    binding: { source: { step: "technical-step" } },
                  },
                  requirements: {
                    source_output_id: "approved-prd",
                    source_owner_id: "parent-feature",
                    evidence_source_ref: `execution-input:${execution.id}:requirements`,
                    binding: {
                      source: { step: "$input", port: "requirements" },
                    },
                  },
                  design: {
                    binding: { source: { step: "$input", port: "design" } },
                  },
                  test_configuration: {
                    binding: {
                      source: { step: "$input", port: "test_configuration" },
                    },
                  },
                },
                runtime_context: {
                  repair_history: [
                    {
                      record: {
                        execution_id: "different-attempt",
                        original_execution_id: "unrelated-execution",
                        action: "其他执行的修复动作",
                      },
                    },
                    {
                      record: {
                        execution_id: execution.id,
                        original_execution_id: "previous-execution",
                        source_failure: { code: "agent_interrupted_retryable" },
                        action: "从保留文件继续，去掉多余夹具",
                      },
                    },
                  ],
                },
              }),
              sequence: 0,
            },
            {
              id: "overview",
              turn_id: "33333333-4444-4555-8666-777777777777",
              kind: "assistant",
              content: "先核对输入材料。",
              sequence: 1,
            },
            {
              id: "tool-workflow",
              turn_id: "33333333-4444-4555-8666-777777777777",
              kind: "tool",
              provider_item: "read-approved-prd",
              content: JSON.stringify({
                tool: "devdesk_workflow_outputs_read",
                type: "dynamicToolCall",
                status: "inProgress",
                arguments: {
                  ids: [`execution-input:${execution.id}:requirements`],
                },
              }),
              sequence: 2,
            },
            {
              id: "tool-workflow-result",
              turn_id: "33333333-4444-4555-8666-777777777777",
              kind: "tool",
              provider_item: "read-approved-prd",
              content: JSON.stringify({
                tool: "devdesk_workflow_outputs_read",
                type: "dynamicToolCall",
                status: "completed",
                success: true,
              }),
              sequence: 3,
            },
            {
              id: "response",
              turn_id: "33333333-4444-4555-8666-777777777777",
              kind: "assistant",
              content: "需求分析师的本轮回答",
              sequence: 4,
            },
            {
              id: "other",
              turn_id: "other-turn",
              kind: "assistant",
              content: "另一个轮次的回答",
              sequence: 5,
            },
          ],
          next_cursor: 5,
          interactions: [],
          proposals: [],
          executions: [],
        };
        break;
      case "query.role_experience":
        result = { records: [], total: 0, unavailable: [] };
        break;
      default:
        return route.fallback();
    }
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(
    url.replace("detail=manager", "detail=documents") +
      "&output_id=44444444-5555-4666-8777-888888888888",
  );
  const material = page.getByRole("article", { name: "选中材料正文" });
  await expect(material).toContainText("这份材料来自本轮需求分析");
  const materialDirectory = page.getByRole("navigation", { name: "材料目录" });
  const reports = materialDirectory.getByRole("button", { name: /^需求报告/ });
  await expect(reports).toHaveText([/需求报告.*历史产物/, /^需求报告/]);
  await expect(reports.last()).toHaveAttribute("aria-current", "true");
  await captureWorkbench(page, "engineering-material");
  await expect(reports.first()).not.toContainText("首轮需求");
  await expect(reports.last()).not.toContainText("澄清需求");
  const reportGroup = materialDirectory.locator("details").filter({
    has: page.locator("summary").filter({ hasText: "需求报告" }),
  });
  await expect(reportGroup.locator("summary")).toHaveText("需求报告 2 份");
  await reportGroup.locator("summary").click();
  await expect(reports).toHaveCount(0);
  await reportGroup.locator("summary").click();
  await expect(reports).toHaveCount(2);
  await expect(materialDirectory).not.toContainText("读取隔离 Feature");
  await expect(
    materialDirectory.getByRole("button", {
      name: "Review Report for Design Document",
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    materialDirectory.getByRole("button", {
      name: "Design Document",
      exact: true,
    }),
  ).toBeVisible();
  const materialSearch = page.getByRole("searchbox", {
    name: "搜索工作流产物",
  });
  await expect(
    page.getByRole("button", { name: "搜索产物", exact: true }),
  ).toHaveCount(0);
  await materialSearch.fill("design");
  await expect(materialDirectory.getByRole("status")).toHaveText(
    "共 1 项工作流产物",
  );
  await expect(reportGroup).toHaveCount(0);
  await materialSearch.clear();
  await expect(reports).toHaveCount(2);
  await expect(
    material.getByRole("link", { name: "查看流程步骤", exact: true }),
  ).toHaveAttribute(
    "href",
    /execution_id=11111111-2222-4333-8444-555555555555/,
  );
  await expect(
    material.getByRole("link", { name: "查看执行者上下文", exact: true }),
  ).toHaveCount(0);
  const recordsLink = material.getByRole("link", {
    name: "查看执行记录",
    exact: true,
  });
  const recordsHref = (await recordsLink.getAttribute("href"))!;
  await recordsLink.click();
  await expect(
    page.getByRole("article", { name: "选中执行记录" }),
  ).toBeVisible();
  // Bookmarked links from the former context tab still resolve to the frozen input.
  await page.goto(
    new URL(recordsHref, page.url()).href.replace(
      "detail=records",
      "detail=context",
    ),
  );
  const context = page.getByRole("article", { name: "选中执行记录" });
  await expect(
    page.getByRole("tab", { name: "执行记录", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(
    page.getByRole("tab", { name: "上下文", exact: true }),
  ).toHaveCount(0);
  await expect(context.locator("#frozen-input")).toHaveAttribute("open", "");
  await expect(context).toContainText("这是此轮实际冻结的需求输入");
  await captureWorkbench(page, "engineering-records");
  await expect(
    context
      .locator("#frozen-input")
      .getByRole("link", { name: "输入：原始需求文档", exact: true }),
  ).toHaveAttribute("href", /output_id=upstream-request/);
  await expect(
    context
      .locator("#frozen-input")
      .getByRole("link", { name: "输入：PRD", exact: true }),
  ).toHaveAttribute("href", /feature_id=parent-feature&output_id=approved-prd/);
  await expect(
    context.getByText("更正后的需求名称", { exact: true }),
  ).toBeVisible();
  const originalInput = context.getByText("实际发送的完整输入", {
    exact: true,
  });
  await originalInput.click();
  await expect(
    context.getByText("最初的需求名称", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByLabel("冻结输入会话轮次", { exact: true }),
  ).toHaveValue("33333333-4444-4555-8666-777777777777");
  await expect(
    page.getByRole("navigation", { name: "执行轮次目录" }),
  ).not.toContainText("尚未产生的步骤");
  await expect(
    page.getByRole("navigation", { name: "Agent 实例目录" }),
  ).toHaveCount(0);
  await page.setViewportSize({ width: 390, height: 844 });
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
  await page.setViewportSize({ width: 1440, height: 1000 });
  await context
    .getByRole("link", { name: "查看此轮会话", exact: true })
    .click();
  await expect(page.getByLabel("讨论会话", { exact: true })).toHaveValue(
    "22222222-3333-4444-8555-666666666666",
  );
  await expect(page.getByLabel("讨论轮次", { exact: true })).toHaveValue(
    "33333333-4444-4555-8666-777777777777",
  );
  const log = page.getByRole("log", { name: "讨论记录" });
  await expect(log).toContainText("需求分析师的本轮回答");
  await captureWorkbench(page, "engineering-discussion");
  const chatInput = log.getByRole("link", {
    name: "输入：原始需求文档",
    exact: true,
  });
  await expect(chatInput).toHaveAttribute(
    "href",
    /feature_id=read-feature&output_id=upstream-request/,
  );
  await expect(
    log.getByRole("link", { name: "输入：PRD", exact: true }),
  ).toHaveAttribute("href", /feature_id=parent-feature&output_id=approved-prd/);
  await log.getByText("输入：Design Document", { exact: true }).click();
  await expect(log).toContainText("实际发给 Agent 的设计正文");
  await expect(log).not.toContainText("输入：测试配置");
  const retry = log.getByRole("complementary", { name: "重试要求" });
  await expect(retry).toContainText("从保留文件继续，去掉多余夹具");
  await expect(retry).toContainText("agent_interrupted_retryable");
  await expect(retry).toContainText("previous-execution");
  await expect(log).not.toContainText("其他执行的修复动作");
  await expect(log).not.toContainText("technical-step");
  await expect(log).not.toContainText("另一个轮次的回答");
  const reply = log
    .getByRole("article", { name: worker.name, exact: true })
    .filter({ hasText: "需求分析师的本轮回答" });
  const returnedPrd = log
    .getByRole("article")
    .filter({ hasText: "已返回「PRD」。" });
  const originalPrdLink = log.getByRole("link", {
    name: "输入：PRD",
    exact: true,
  });
  await expect(
    returnedPrd.getByRole("link", { name: "PRD", exact: true }),
  ).toHaveAttribute("href", (await originalPrdLink.getAttribute("href"))!);
  await expect(
    returnedPrd.getByRole("link", { name: "原始事件 ↗" }),
  ).toHaveAttribute("href", /event_id=tool-workflow-result$/);
  await expect(
    log.getByRole("link", { name: "查看上次执行记录" }),
  ).toHaveAttribute("href", /detail=records.*execution_id=previous-execution/);
  await expect(
    reply.getByRole("link", { name: "输出：需求报告" }),
  ).toHaveAttribute("href", /output_id=44444444-5555-4666-8777-888888888888/);
  await expect(log.getByRole("link", { name: "输出：需求报告" })).toHaveCount(
    1,
  );
  await expect(
    log.getByRole("link", { name: "输出：其他轮次材料" }),
  ).toHaveCount(0);
  expect(pageErrors).toEqual([]);
  await page
    .getByRole("region", { name: "会话与流程关联" })
    .getByRole("link", { name: "查看流程步骤", exact: true })
    .click();
  const step = page.getByRole("article", {
    name: "步骤 · 澄清需求",
    exact: true,
  });
  await expect(step).toHaveAttribute("aria-current", "step");
  await captureWorkbench(page, "engineering-overview");
  const future = page.getByRole("article", {
    name: "步骤 · 尚未产生的步骤",
    exact: true,
  });
  await expect(future).toBeVisible();
  await expect(future.locator(".workflow-step-toggle")).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  const futureDiscussion = future.getByRole("button", {
    name: "打开Agent讨论",
    exact: true,
  });
  await expect(futureDiscussion).toBeVisible();
  await expect(futureDiscussion).toBeDisabled();
  await expect(futureDiscussion).toHaveAccessibleDescription(/没有关联/);
  const futureRework = future.getByRole("button", {
    name: "从此步骤返工",
    exact: true,
  });
  await expect(futureRework).toBeVisible();
  await expect(futureRework).toBeDisabled();
  await expect(futureRework).toHaveAccessibleDescription(/等待前置/);
  await expect(
    future.getByRole("link", { name: "查看执行者上下文", exact: true }),
  ).toHaveCount(0);
  await expect(
    step.getByRole("link", { name: "查看执行者上下文", exact: true }),
  ).toHaveCount(0);
  await expect(
    step.getByRole("link", { name: "查看执行记录", exact: true }),
  ).toBeVisible();
  await expect(
    step.getByRole("button", { name: "从此步骤返工", exact: true }),
  ).toBeEnabled();
  await expect(
    step.getByRole("link", { name: "输出：需求报告", exact: true }),
  ).toHaveAttribute("href", /output_id=44444444-5555-4666-8777-888888888888/);
  await expect(
    step.getByRole("link", { name: "输入：PRD", exact: true }),
  ).toHaveAttribute("href", /feature_id=parent-feature&output_id=approved-prd/);
  await expect(
    step.getByRole("link", { name: "输入：Design Document", exact: true }),
  ).toHaveAttribute(
    "href",
    /read=input.*execution_id=11111111-2222-4333-8444-555555555555.*input_port=design/,
  );
  await expect(step).not.toContainText("输入：测试配置");
  await expect(step.getByRole("link", { name: /\bresult\b/ })).toHaveCount(0);
  for (const entrance of [
    step.getByRole("link", { name: "查看此轮会话", exact: true }),
    step.getByRole("button", { name: "打开Agent讨论", exact: true }),
  ]) {
    await entrance.click();
    await expect(page.getByLabel("讨论会话", { exact: true })).toHaveValue(
      execution.session_id,
    );
    await expect(page.getByLabel("讨论轮次", { exact: true })).toHaveValue(
      execution.turn_id,
    );
    await expect(log).toContainText("需求分析师的本轮回答");
    await captureWorkbench(page, "engineering-discussion");
    expect(pageErrors).toEqual([]);
    await page
      .getByRole("region", { name: "会话与流程关联" })
      .getByRole("link", { name: "查看流程步骤", exact: true })
      .click();
    await expect(step).toBeVisible();
  }
  await step.getByRole("link", { name: "查看执行记录", exact: true }).click();
  await expect(
    page.getByRole("checkbox", { name: "显示历史执行" }),
  ).toHaveCount(0);
  await expect(
    page
      .getByRole("navigation", { name: "执行轮次目录" })
      .getByRole("button", { name: /首轮需求/ }),
  ).toBeVisible();
  await expect(
    page
      .getByRole("article", { name: "选中执行记录" })
      .locator("#frozen-input"),
  ).not.toHaveAttribute("open", "");
  await page.getByText("决定与回执", { exact: true }).click();
  await expect(
    page.getByRole("article", { name: "选中执行记录" }),
  ).toContainText("人类确认回执");
  await expect(
    page.getByRole("navigation", { name: "执行轮次目录" }),
  ).not.toContainText("尚未产生的步骤");
  await expect(
    page.getByText("这是此轮实际冻结的需求输入", { exact: true }),
  ).toHaveCount(0);
  await page.getByRole("tab", { name: "团队主管", exact: true }).click();
  await expect(
    page.getByRole("region", { name: "当前工作进度" }),
  ).toContainText("已完成 1 / 2 个步骤");
  await expect(page.getByRole("region", { name: "步骤上下文" })).toHaveCount(0);
  await page.setViewportSize({ width: 390, height: 844 });
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
  await page.screenshot({
    path: info.outputPath("execution-perspectives.png"),
    fullPage: true,
  });
});

test("历史编排轮次链接与冻结输入共用执行目录，分别读取实际记录", async ({
  page,
}, info) => {
  const url = (await fixture(page)).replace("detail=manager", "detail=context");
  const common = {
    instance_id: "read-instance",
    instance_name: "当前开发流程",
    owner_id: "read-feature",
    owner_title: "当前 Feature",
    status: "completed",
    historical: false,
    round: 1,
  };
  const controller = {
    ...common,
    kind: "controller",
    instance_name: "经理编排所在流程",
    execution_id: "controller-record",
    step_name: "编排控制",
    session_id: "manager-session",
    turn_id: "manager-turn",
    started: 300,
    finished: 750,
    task_available: false,
    trigger: {
      source: "human_event",
      events: [
        {
          kind: "decision.changed",
          status: "approved",
          decision_ref: "approved-decision",
        },
      ],
    },
    actions: [
      { method: "workflow.controller.wait", status: "succeeded", count: 1 },
    ],
  };
  const requirements = {
    ...common,
    kind: "step",
    stage: "requirements",
    execution_id: "requirements-execution",
    step_name: "澄清需求",
    attempt: 2,
    session_id: "requirements-session",
    turn_id: "requirements-turn",
    started: 400,
    finished: 825,
    task_available: true,
  };
  const entries = [
    controller,
    {
      ...controller,
      turn_id: "manager-previous-turn",
      started: 100,
      finished: 275,
      historical: true,
      trigger: { bootstrap: true, resumed: true, events: [] },
      actions: [
        { method: "workflow.segment.dispatch", status: "succeeded", count: 2 },
      ],
    },
    requirements,
    {
      ...requirements,
      turn_id: "requirements-previous-turn",
      started: 450,
      finished: 625,
      historical: true,
    },
    {
      ...requirements,
      stage: "design",
      execution_id: "design-execution",
      step_name: "确认设计",
      attempt: 1,
      session_id: "design-session",
      turn_id: "design-turn",
      started: 200,
    },
    {
      ...requirements,
      execution_id: "earlier-requirements-execution",
      attempt: 1,
      session_id: "earlier-requirements-session",
      turn_id: "earlier-requirements-turn",
      started: 50,
      historical: true,
    },
  ];
  const executionReads: string[] = [];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result;
    if (call.method === "query.workflow_contexts") {
      const selected = entries.filter(
        (entry) =>
          (!call.params.kind || entry.kind === call.params.kind) &&
          (!call.params.session_id ||
            entry.session_id === call.params.session_id) &&
          (!call.params.execution_id ||
            entry.execution_id === call.params.execution_id) &&
          (!call.params.turn_id || entry.turn_id === call.params.turn_id),
      );
      result = {
        agents: [
          { id: "contexts", actor: { name: "执行者" }, entries: selected },
        ],
      };
    } else if (call.method === "query.execution_task") {
      result = {
        task: {
          task_instructions: `冻结输入 · ${call.params.turn_id}`,
          source: { plan_revision_id: `plan-${call.params.turn_id}` },
        },
      };
    } else if (call.method === "query.workflow_executions") {
      const records = [entries[2], entries[4], entries[5]].map((entry) => ({
        ...entry,
        id: entry.execution_id,
        actor:
          entry.execution_id === "design-execution"
            ? {
                kind: "agent",
                name: "Independent Reviewer · OpenCode",
                role_id: "role-reviewer",
                role_name: "Independent Reviewer",
              }
            : {
                kind: "agent",
                name: entry.historical
                  ? "需求分析师 · Pi"
                  : "需求分析师 · OpenCode",
                role_id: "role-analyst",
                role_ref: entry.historical
                  ? "role-analyst:1"
                  : "role-analyst:2",
                role_name: "需求分析师",
              },
      }));
      if (call.params.execution_id) {
        executionReads.push(call.params.execution_id);
        const record = records.find(
          (row) => row.id === call.params.execution_id,
        );
        result = {
          record,
          execution: { ...record, input_digest: "latest-input-fingerprint" },
          facts: [],
        };
      } else result = { records };
    } else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(
    url +
      "&execution_id=controller-record&session_id=manager-session&turn_id=manager-previous-turn",
  );
  const directory = page.getByRole("navigation", {
    name: "执行轮次目录",
  });
  const detail = page.getByRole("article", { name: "选中执行记录" });
  await expect(
    page.getByRole("checkbox", { name: "显示历史执行" }),
  ).toHaveCount(0);
  const phases = directory.locator(
    ":is(.wf-execution-stage,.sd-execution-stage) > summary",
  );
  await expect(phases).toHaveText([
    /^编排控制$/,
    /^需求/,
    /^设计/,
    /^任务规划/,
    /^实施/,
    /^Feature 交付/,
  ]);
  const controllerStage = directory.locator(
    ":is(.wf-controller-directory,.sd-controller-directory)",
  );
  const requirementsStage = directory
    .locator(":is(.wf-execution-stage,.sd-execution-stage)")
    .nth(1);
  const designStage = directory
    .locator(":is(.wf-execution-stage,.sd-execution-stage)")
    .nth(2);
  await expect(designStage).not.toHaveAttribute("open", "");
  await phases.nth(1).click();
  const roleGroup = requirementsStage.locator(
    ":is(.wf-execution-role,.sd-execution-role)",
  );
  await expect(roleGroup).not.toHaveAttribute("open", "");
  await expect(roleGroup.locator("summary")).toHaveText(/需求分析师.*2 次执行/);
  await roleGroup.locator("summary").click();
  await expect(roleGroup.getByRole("button")).toHaveText([
    /^澄清需求.*第 1 次尝试/,
    /^澄清需求.*第 2 次尝试/,
  ]);
  await expect(roleGroup).not.toContainText(
    /当前 Feature|当前开发流程|第 1 轮/,
  );
  const latestAttempt = roleGroup.getByRole("button", { name: /第 2 次尝试/ });
  await phases.nth(2).click();
  const reviewer = designStage.locator(
    ":is(.wf-execution-role,.sd-execution-role)",
  );
  await expect(reviewer.locator("summary")).toHaveText(
    /Independent Reviewer.*1 次执行/,
  );
  await expect(reviewer).not.toHaveAttribute("open", "");
  await expect(
    designStage.getByRole("button", { name: /^确认设计/ }),
  ).toBeHidden();
  await reviewer.locator("summary").click();
  await expect(reviewer.getByRole("button", { name: /^确认设计/ })).toHaveCount(
    1,
  );
  await phases.nth(2).click();
  await expect(
    designStage.getByRole("button", { name: /^确认设计/ }),
  ).toBeHidden();
  const controls = page.getByRole("article", { name: "编排控制记录" });
  const manager = controllerStage.locator(
    ":is(.wf-execution-role,.sd-execution-role)",
  );
  const managerToggle = manager.locator("summary");
  await expect(managerToggle).toHaveText(/团队主管.*2 轮/);
  const turns = manager.getByRole("button");
  await expect(turns).toHaveText([
    /^人工决定后自动调度 · 收到人工确认.*处理等待请求 · 成功.*开始 .*\.300$/,
    /^恢复编排.*派发流程步骤 · 成功 2 次.*开始 .*\.100$/,
  ]);
  await expect(turns.last()).toHaveAttribute("aria-current", "true");
  await expect(controls).toContainText("恢复编排");
  await expect(controls).toContainText("派发流程步骤 · 成功 2 次");
  await expect(controls.getByRole("region", { name: /编排轮次/ })).toHaveCount(
    1,
  );
  await managerToggle.click();
  await expect(manager).not.toHaveAttribute("open", "");
  await managerToggle.click();
  await phases.first().click();
  await expect(controllerStage).not.toHaveAttribute("open", "");
  await phases.first().click();
  await turns.first().click();
  await expect(turns.first()).toHaveAttribute("aria-current", "true");
  await expect(controls).toContainText("收到人工确认");
  await expect(controls).toContainText("处理等待请求 · 成功");
  await expect(controls).not.toContainText("派发流程步骤");
  await expect(
    controls.getByRole("link", { name: "查看此轮会话" }),
  ).toHaveAttribute("href", /turn_id=manager-turn/);
  expect(executionReads).toEqual([]);
  await latestAttempt.click();
  await expect(detail.getByRole("heading", { name: /澄清需求/ })).toBeVisible();
  await expect(detail).toContainText("步骤第 1 轮 · 第 2 次尝试");
  await detail.getByText("冻结输入", { exact: true }).click();
  const inputRound = page.getByLabel("冻结输入会话轮次");
  await expect(inputRound.locator("option")).toHaveText([
    /requirements-previous-turn · 开始 .*\.450$/,
    /requirements-turn · 开始 .*\.400$/,
  ]);
  await inputRound.selectOption("requirements-previous-turn");
  await expect(detail).toContainText("冻结输入 · requirements-previous-turn");
  await expect(
    detail.getByRole("link", { name: "查看此轮会话" }),
  ).toHaveAttribute("href", /turn_id=requirements-previous-turn/);
  await page.reload();
  const freeze = detail.locator("#frozen-input");
  const source = freeze
    .locator("details")
    .filter({ has: page.getByText("来源与引用", { exact: true }) });
  await expect(inputRound).toHaveValue("requirements-previous-turn");
  await expect(roleGroup).toHaveAttribute("open", "");
  await expect(latestAttempt).toHaveAttribute("aria-current", "true");
  await expect(source).not.toHaveAttribute("open", "");
  await expect(
    detail.getByText("执行来源与冻结引用", { exact: true }),
  ).toHaveCount(0);
  await source.locator("summary").click();
  await expect(source).toContainText("plan-requirements-previous-turn");
  await expect(source).not.toContainText("latest-input-fingerprint");
  expect(new Set(executionReads)).toEqual(new Set(["requirements-execution"]));
  await page.screenshot({
    path: info.outputPath("context-directory.png"),
    fullPage: true,
  });
  await page.goto(url.replace("detail=context", "detail=records"));
  await expect(managerToggle).toContainText("2 轮");
  await expect(controllerStage).not.toHaveAttribute("open", "");
  await phases.first().click();
  await expect(manager).not.toHaveAttribute("open", "");
});

test("阶段目录分隔子任务，并展开链接指向的子任务和角色", async ({ page }) => {
  const url = (await fixture(page)).replace("detail=manager", "detail=records");
  const root = {
    id: "root-execution",
    instance_id: "root-flow",
    instance_name: "研发流程",
    owner_id: "read-feature",
    owner_title: "当前 Feature",
    stage: "requirements",
    step_name: "确认需求",
    round: 1,
    status: "completed",
    started: 10,
    actor: { kind: "tool", name: "平台" },
  };
  const invocation = {
    ...root,
    id: "implement-all",
    stage: "implementation",
    step_name: "执行任务计划",
    started: 20,
    actor: { kind: "workflow", name: "子流程" },
  };
  const backend = {
    ...root,
    id: "backend-first",
    instance_id: "backend-flow",
    instance_name: "任务子流程 · 1",
    owner_id: "backend-task",
    owner_title: "后端接口",
    parent_execution_id: invocation.id,
    stage: "tests",
    root_stage: "implementation",
    step_name: "编写接口测试",
    started: 30,
    actor: {
      kind: "agent",
      role_id: "tester",
      role_name: "Test Engineer",
      name: "测试 Agent",
    },
  };
  const frontend = {
    ...backend,
    id: "frontend-first",
    instance_id: "frontend-flow",
    instance_name: "任务子流程 · 2",
    owner_id: "frontend-task",
    owner_title: "前端界面",
    step_name: "编写界面测试",
    started: 40,
  };
  const records = [
    root,
    invocation,
    backend,
    frontend,
    {
      ...backend,
      id: "backend-second",
      instance_id: "backend-flow-rerun",
      step_name: "补充接口测试",
      started: 50,
    },
    {
      ...root,
      id: "design-one",
      instance_id: "design-flow-one",
      instance_name: "设计检查 · 1",
      parent_execution_id: "design-invocation",
      root_stage: "design",
    },
    {
      ...root,
      id: "design-two",
      instance_id: "design-flow-two",
      instance_name: "设计检查 · 2",
      parent_execution_id: "design-invocation",
      root_stage: "design",
    },
  ];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "query.workflow_contexts") {
      return route.fulfill({
        json: { jsonrpc: "2.0", id: call.id, result: { agents: [] } },
      });
    }
    if (call.method !== "query.workflow_executions") return route.fallback();
    const record = records.find((row) => row.id === call.params.execution_id);
    const result = record
      ? { record, execution: record, facts: [] }
      : { records };
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(url);
  const directory = page.getByRole("navigation", { name: "执行轮次目录" });
  const phase = (name: RegExp) =>
    directory
      .locator(":is(.wf-execution-stage,.sd-execution-stage)")
      .filter({ has: page.locator("summary").filter({ hasText: name }) });
  const implementation = phase(/^实施/);
  await implementation.locator(":scope > summary").click();
  await expect(implementation.locator(":scope > div > button")).toHaveText(
    /^执行任务计划/,
  );
  const tasks = implementation.locator(
    ":is(.wf-execution-task,.sd-execution-task)",
  );
  await expect(tasks.locator(":scope > summary")).toHaveText([
    /^后端接口.*2 次执行/,
    /^前端界面.*1 次执行/,
  ]);
  await expect(
    implementation.locator(":is(.wf-execution-task,.sd-execution-task)[open]"),
  ).toHaveCount(0);
  const backendGroup = tasks.first();
  const frontendGroup = tasks.last();
  await backendGroup.locator(":scope > summary").click();
  await backendGroup
    .locator(":is(.wf-execution-role,.sd-execution-role) > summary")
    .click();
  await expect(backendGroup.getByRole("button")).toHaveText([
    /^编写接口测试/,
    /^补充接口测试/,
  ]);
  await expect(frontendGroup).not.toHaveAttribute("open", "");
  await expect(frontendGroup.getByRole("button")).toHaveCount(0);

  const design = phase(/^设计/);
  await design.locator(":scope > summary").click();
  await expect(
    design.locator(":is(.wf-execution-task,.sd-execution-task) > summary"),
  ).toHaveText([/^设计检查 · 1/, /^设计检查 · 2/]);

  await page.goto(
    `${url}&instance_id=${frontend.instance_id}&execution_id=${frontend.id}`,
  );
  await expect(frontendGroup).toHaveAttribute("open", "");
  await expect(
    frontendGroup.getByRole("button", { name: /^编写界面测试/ }),
  ).toHaveAttribute("aria-current", "true");
  await expect(backendGroup).not.toHaveAttribute("open", "");
  await expect(
    page.getByRole("article", { name: "选中执行记录" }),
  ).toContainText("前端界面");
});

test("workflow approval keeps its original draft versions and command identity after progress changes", async ({
  page,
}) => {
  const url = (await fixture(page)).replace(
    "detail=manager",
    "detail=overview",
  );
  let revision = 5;
  const submitted: any[] = [];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "workflow.step.approve") {
      submitted.push(call.params);
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          error: {
            code: -32000,
            message: "controlled original-version conflict",
            data: { code: "revision_conflict" },
          },
        },
      });
    }
    if (call.method !== "query.workflow_instance") return route.fallback();
    const plan = {
      stages: [{ key: "work", name: "审阅阶段" }],
      steps: [
        {
          key: "review",
          stage: "work",
          name: "核对版本",
          executor: { type: "control" },
          confirmation: "human",
        },
      ],
    };
    const runtime = {
      owner_id: "read-feature",
      status: "running",
      paused: false,
      control_version: revision === 5 ? 2 : 8,
      active_plan_revision_id: revision === 5 ? "plan-original" : "plan-new",
      steps: [
        {
          id: "review-execution",
          step: "review",
          status: "waiting_confirmation",
          round: 1,
          input_digest: revision === 5 ? "input-original" : "input-new",
          outputs: {
            result: revision === 5 ? "output-original" : "output-new",
          },
        },
      ],
    };
    return route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: {
          record: {
            id: "read-instance",
            name: `流程状态 ${revision}`,
            revision,
            data: runtime,
          },
          runtime,
          plan,
          completion_status: {
            "review-execution": { satisfied: false, human_satisfied: false },
          },
          children: [],
        },
      },
    });
  });
  await page.goto(url);
  const runtime = page.getByRole("region", { name: "当前工作流", exact: true });
  await expect(
    runtime.getByRole("heading", { name: "流程状态 5" }),
  ).toBeVisible();
  await expect(runtime.locator(".workflow-step-toggle")).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  await expect(runtime.locator(".workflow-step-body")).toHaveCount(0);
  const reason = runtime.getByLabel("手动批准理由（必填）");
  await reason.fill("基于最初产物的决定");
  revision = 9;
  await runtime.getByRole("button", { name: "刷新进度", exact: true }).click();
  await expect(
    runtime.getByRole("heading", { name: "流程状态 9" }),
  ).toBeVisible();
  const approve = runtime.getByRole("button", { name: "手动 Approve 此版本" });
  await approve.click();
  await expect(runtime.getByRole("alert")).toContainText("revision_conflict");
  await approve.click();
  await expect.poll(() => submitted.length).toBe(2);
  expect(submitted[0]).toMatchObject({
    expected_revision: 5,
    payload: {
      plan_revision_id: "plan-original",
      control_version: 2,
      execution_id: "review-execution",
      input_digest: "input-original",
      outputs: { result: "output-original" },
      reason: "基于最初产物的决定",
    },
  });
  expect(submitted[1]).toEqual(submitted[0]);
  await expect(reason).toHaveValue("基于最初产物的决定");
  await reason.fill("修改后的理由仍基于原版本");
  await approve.click();
  await expect.poll(() => submitted.length).toBe(3);
  expect(submitted[2].expected_revision).toBe(5);
  expect(submitted[2].command_id).not.toBe(submitted[0].command_id);
});

test("a passing Red baseline shows manager recovery without approval controls", async ({
  page,
}) => {
  const url = (await fixture(page)).replace(
    "detail=manager",
    "detail=overview",
  );
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method !== "query.workflow_instance") return route.fallback();
    const runtime = {
      owner_id: "read-feature",
      status: "running",
      steps: [
        {
          id: "red-execution",
          step: "red",
          status: "awaiting_acceptance",
          round: 1,
          outputs: { result: "red-report" },
        },
      ],
    };
    const recovery = {
      status: "needs_manager",
      kind: "red_coverage",
      reason: "独立测试在基线上全部通过。",
    };
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: {
          record: {
            id: "read-instance",
            name: "Task3 流程",
            revision: 1,
            data: runtime,
          },
          runtime,
          plan: {
            stages: [{ key: "test", name: "独立测试" }],
            steps: [
              {
                key: "red",
                stage: "test",
                name: "T02 执行真实 Red",
                executor: { type: "tool" },
                confirmation: "automatic",
              },
            ],
          },
          completion_status: {
            "red-execution": {
              satisfied: false,
              human_satisfied: true,
              ...(call.params.view === "qualification" ? { recovery } : {}),
            },
          },
          children: [],
        },
      },
    });
  });
  await page.goto(url);
  const step = page.getByRole("article", { name: "步骤 · T02 执行真实 Red" });
  const rework = step.getByRole("button", {
    name: "从此步骤返工",
    exact: true,
  });
  await expect(rework).toBeVisible();
  await expect(rework).toBeDisabled();
  await expect(rework).toHaveAccessibleDescription("该步骤仍在恢复流程中。");
  await expect(step.getByRole("group", { name: "步骤审批" })).toHaveCount(0);
  await step.getByRole("button", { name: /T02 执行真实 Red/ }).click();
  await expect(step.getByText("待团队主管恢复")).toBeVisible();
  await expect(step.getByText(/独立测试在基线上全部通过/)).toBeVisible();
  await expect(rework).toBeDisabled();
  await expect(rework).toHaveAccessibleDescription("该步骤仍在恢复流程中。");
  await expect(
    step.getByRole("button", { name: /接纳此版本|手动 Approve/ }),
  ).toHaveCount(0);
});

test("parallel supplemental inputs retain separate drafts and original control versions", async ({
  page,
}) => {
  const url = (await fixture(page)).replace(
    "detail=manager",
    "detail=overview",
  );
  let revision = 5;
  const submitted: any[] = [];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "workflow.step.input") {
      submitted.push(call.params);
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          error: {
            code: -32000,
            message: "controlled original-version conflict",
            data: { code: "revision_conflict" },
          },
        },
      });
    }
    if (call.method !== "query.workflow_instance") return route.fallback();
    const runtime = {
      owner_id: "read-feature",
      status: "running",
      paused: false,
      active_plan_revision_id: "plan-original",
      control_version: 5,
      steps: ["first", "second"].map((step) => ({
        id: `${step}-execution`,
        step,
        status: "waiting_input",
        round: 1,
        outputs: {},
      })),
    };
    return route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: {
          record: {
            id: "read-instance",
            name: `输入状态 ${revision}`,
            revision,
          },
          step_revisions: { "first-execution": 2, "second-execution": 2 },
          runtime,
          plan: {
            stages: [{ key: "work", name: "并行输入" }],
            steps: ["first", "second"].map((key) => ({
              key,
              name: key,
              stage: "work",
              executor: { type: "control" },
            })),
          },
          children: [],
        },
      },
    });
  });
  await page.goto(url);
  const runtime = page.getByRole("region", { name: "当前工作流", exact: true });
  await expect(
    runtime.getByRole("heading", { name: "输入状态 5" }),
  ).toBeVisible();
  const first = runtime.getByRole("article", { name: "步骤 · first" });
  const second = runtime.getByRole("article", { name: "步骤 · second" });
  await first.locator(".workflow-step-toggle").click();
  await second.locator(".workflow-step-toggle").click();
  await first.getByLabel("补充本次任务").fill("第一步输入");
  await expect(second.getByLabel("补充本次任务")).toHaveValue("");
  await second.getByLabel("补充本次任务").fill("第二步输入");
  revision = 9;
  await runtime.getByRole("button", { name: "刷新进度", exact: true }).click();
  await expect(
    runtime.getByRole("heading", { name: "输入状态 9" }),
  ).toBeVisible();
  await first.getByRole("button", { name: "提交补充输入" }).click();
  await expect(first.getByRole("alert")).toContainText("revision_conflict");
  await first.getByRole("button", { name: "提交补充输入" }).click();
  await second.getByRole("button", { name: "提交补充输入" }).click();
  await expect.poll(() => submitted.length).toBe(3);
  expect(submitted[1]).toEqual(submitted[0]);
  expect(submitted[0]).toMatchObject({
    expected_revision: 5,
    payload: { step: "first", input: "第一步输入", control_version: 5 },
  });
  expect(submitted[2]).toMatchObject({
    expected_revision: 5,
    payload: { step: "second", input: "第二步输入", control_version: 5 },
  });
  await expect(first.getByLabel("补充本次任务")).toHaveValue("第一步输入");
  await expect(second.getByLabel("补充本次任务")).toHaveValue("第二步输入");
});

test("folded work configuration is lazy and Standard apply keeps its original revision", async ({
  page,
}) => {
  const url = await fixture(page);
  let workReads = 0;
  let fullReads = 0;
  let revision = 1;
  const submissions: any[] = [];
  let releaseDefaults!: () => void;
  const defaults = new Promise<void>((resolve) => (releaseDefaults = resolve));
  let defaultsLoading = false;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    if (call.method === "query.project_configuration") {
      defaultsLoading = true;
      await defaults;
      return route.fallback();
    } else if (call.method === "query.work_configuration") {
      workReads++;
      return route.fallback();
    } else if (call.method === "query.workflow_instance") {
      fullReads++;
      return route.fallback();
    } else if (call.method === "query.workflow_management_summary") {
      result = {
        record: {
          id: "read-instance",
          name: "读取隔离流程",
          revision,
          data: {
            owner_id: "read-feature",
            status: "running",
            active_plan_revision_id: "plan-current",
            workflow_ref: "workflow-current:1",
            role_agent_bindings: {},
            plan: { standard_ref: "standard-current:1" },
          },
        },
      };
    } else if (call.method === "query.configuration_index") {
      result = {
        records: [
          {
            id: "standard-current:1",
            type: "standard",
            name: "Current Standard",
            data: { default_workflow_ref: "workflow-current:1" },
            workflow_refs: ["workflow-current:1"],
          },
          {
            id: "standard-next:1",
            type: "standard",
            name: "Next Standard",
            root_workflow_refs: ["workflow-next:1"],
          },
          {
            id: "workflow-current:1",
            type: "workflow",
            name: "Current Workflow",
          },
          { id: "workflow-next:1", type: "workflow", name: "Next Workflow" },
        ],
        total: 4,
      };
    } else if (call.method === "query.workflow_change_preview") {
      result = {
        changeset: call.params.changeset,
        preview_hash: "original-preview",
        affected: [],
        standard_diff: { equal: true, changes: [] },
      };
    } else if (call.method === "workflow.change.apply") {
      submissions.push(call.params);
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          error: {
            code: -32000,
            message: "original revision has changed",
            data: { code: "revision_conflict" },
          },
        },
      });
    } else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(url);
  const manager = page.getByRole("region", { name: "团队主管", exact: true });
  await expect(
    manager.getByRole("button", { name: "刷新管理状态" }),
  ).toBeVisible();
  expect(workReads).toBe(0);
  expect(fullReads).toBe(0);
  const standard = manager.locator(".sd-work-standard").first();
  await standard
    .getByRole("button", { name: "采用的规范", exact: true })
    .click();
  await expect.poll(() => workReads).toBe(1);
  try {
    await expect.poll(() => defaultsLoading).toBe(true);
    await expect(
      standard.getByLabel("采用 Standard", { exact: true }),
    ).toBeDisabled();
  } finally {
    releaseDefaults();
  }
  await expect(
    standard.getByLabel("采用的入口 Workflow", { exact: true }),
  ).toHaveValue("workflow-current:1");
  await standard
    .getByLabel("采用 Standard", { exact: true })
    .selectOption("standard-next:1");
  await expect(
    standard.getByLabel("采用的入口 Workflow", { exact: true }),
  ).toHaveValue("workflow-next:1");
  await standard
    .getByLabel("采用 Standard", { exact: true })
    .selectOption("standard-current:1");
  await expect(
    standard.getByLabel("采用的入口 Workflow", { exact: true }),
  ).toHaveValue("workflow-current:1");
  await standard
    .getByLabel("规范切换原因", { exact: true })
    .fill("keep original baseline");
  revision = 2;
  await manager
    .getByRole("button", { name: "刷新管理状态", exact: true })
    .click();
  await standard
    .getByRole("button", { name: "采用的规范", exact: true })
    .click();
  await standard
    .getByRole("button", { name: "采用的规范", exact: true })
    .click();
  await expect(
    standard.getByLabel("规范切换原因", { exact: true }),
  ).toHaveValue("keep original baseline");
  await standard
    .getByRole("button", { name: "预演规范切换", exact: true })
    .click();
  await standard
    .getByRole("button", { name: "应用规范切换", exact: true })
    .click();
  await expect(standard.getByRole("alert")).toContainText("revision_conflict");
  await standard
    .getByRole("button", { name: "应用规范切换", exact: true })
    .click();
  await expect.poll(() => submissions.length).toBe(2);
  expect(submissions[0].expected_revision).toBe(1);
  expect(submissions[1]).toEqual(submissions[0]);
  expect(fullReads).toBe(0);
  expect(workReads).toBe(1);
  await expect(
    standard.getByLabel("规范切换原因", { exact: true }),
  ).toHaveValue("keep original baseline");
});

test("阶段卡片跨页加载并展开对应步骤后滚动定位", async ({ page }) => {
  const url = (await fixture(page)).replace(
    "detail=manager",
    "detail=overview",
  );
  const stages = [
    { key: "first", name: "前置阶段" },
    { key: "last", name: "交付阶段" },
  ];
  const definitions = Array.from({ length: 1001 }, (_, index) => ({
    key: `step-${index}`,
    name: index === 1000 ? "交付验收步骤" : `准备步骤 ${index + 1}`,
    stage: index === 1000 ? "last" : "first",
    executor: { type: "control" },
  }));
  const statusReads: any[] = [];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result;
    if (call.method === "query.workflow_executions") {
      result = { records: [] };
    } else if (call.method === "query.workflow_progress") {
      const counts = (total: number) => ({
        total,
        completed: 0,
        running: 0,
        waiting: 0,
        failed: 0,
      });
      result = {
        project_id: "read-project",
        record: { id: "read-instance" },
        counts: counts(1001),
        next_stage_offset: null,
        stages: stages.map((stage, index) => ({
          ...stage,
          counts: counts(index ? 1 : 1000),
        })),
      };
    } else if (call.method === "query.workflow_instance") {
      statusReads.push(call.params);
      const offset = call.params.step_offset || 0;
      const steps = definitions.slice(
        offset,
        offset + (call.params.step_limit || 100),
      );
      const plan = { stages, steps };
      const runtime = {
        owner_id: "read-feature",
        status: "running",
        plan: { document: plan },
        steps: steps.map((step) => ({
          id: `execution-${step.key}`,
          step: step.key,
          round: 1,
          status: "queued",
          outputs: {},
        })),
      };
      result = {
        record: {
          id: "read-instance",
          name: "分页流程",
          revision: 1,
          data: runtime,
        },
        runtime,
        plan,
        children: [],
        step_total: definitions.length,
        step_offset: offset,
        next_step_offset:
          offset + steps.length < definitions.length
            ? offset + steps.length
            : null,
      };
    } else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(url);
  const runtime = page.getByRole("region", { name: "当前工作流", exact: true });
  const progress = runtime.getByRole("list", { name: "执行阶段进度" });
  const lastStage = runtime
    .locator(".workflow-stage-toggle")
    .filter({ hasText: "交付阶段" });
  await lastStage.click();
  await expect(lastStage).toHaveAttribute("aria-expanded", "false");
  await progress
    .getByRole("button", { name: "跳转到阶段：交付阶段", exact: true })
    .click();
  const delivery = runtime.getByRole("article", {
    name: "步骤 · 交付验收步骤",
    exact: true,
  });
  await expect(delivery).toBeInViewport();
  await expect(lastStage).toHaveAttribute("aria-expanded", "true");
  await expect(lastStage).toBeFocused();
  expect(statusReads.some((read) => read.step_offset === 1000)).toBe(true);
  expect(statusReads.every((read) => read.view === "status")).toBe(true);
  await progress
    .getByRole("button", { name: "跳转到阶段：前置阶段", exact: true })
    .click();
  const firstStage = runtime
    .locator(".workflow-stage-toggle")
    .filter({ hasText: "前置阶段" });
  await expect(firstStage).toBeFocused();
  await expect(firstStage).toBeInViewport();
  await expect(
    runtime.getByRole("article", { name: "步骤 · 准备步骤 1", exact: true }),
  ).toBeInViewport();
  await expect(delivery).toHaveCount(0);
});

async function verifyWorkflowReconciliation(page: Page, cancelled: boolean) {
  const url = (await fixture(page)).replace(
    "detail=manager",
    "detail=overview",
  );
  const stageDescription = `${"请核对实际运行结果。".repeat(24)}最后确认阶段说明。`;
  const reason = `${"需要核对原始执行结果。".repeat(55)}\n保留原执行尾部的说明。`;
  const reconciliationMessage = `Git diff 输出超过 1 MiB；${"需使用有界差异读取。".repeat(210)}\n核对错误的最后一项。`;
  let reasonReads = 0;
  let reconciled = false;
  const action = "workflow.step.retry";
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === action) {
      expect(call.params.payload.resolution).toBeUndefined();
      if (cancelled) expect(call.params.payload.reason).toContain("停止");
      expect(call.params.payload).toMatchObject({
        execution_id: "snapshot-execution",
        expected_step_revision: 2,
        plan_revision_id: "plan-current",
        control_version: 1,
      });
      reconciled = true;
      return route.fulfill({
        json: { jsonrpc: "2.0", id: call.id, result: { accepted: true } },
      });
    }
    if (call.method !== "query.workflow_instance") return route.fallback();
    if (call.params.view === "qualification") {
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            completion_status: reconciled
              ? {
                  "snapshot-execution": {
                    recovery: { status: "external_blocked" },
                  },
                }
              : {},
          },
        },
      });
    }
    if (call.params.view === "reason") {
      expect(call.params).toMatchObject({
        project_id: "read-project",
        id: "read-instance",
        execution_id: "snapshot-execution",
      });
      reasonReads += 1;
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            revision: 2,
            reason,
            reconciliation_revision: reconciled ? 3 : null,
            reconciliation_message: reconciled ? reconciliationMessage : null,
          },
        },
      });
    }
    const plan = {
      stages: [{ key: "work", name: "实施", description: stageDescription }],
      steps: [
        {
          key: "snapshot",
          name: "保存代码快照",
          stage: "work",
          executor: { type: "tool" },
        },
      ],
    };
    const runtime = {
      owner_id: "read-feature",
      status: "needs_reconciliation",
      paused: false,
      cancel_requested: cancelled,
      control_version: 1,
      active_plan_revision_id: "plan-current",
      steps: [
        {
          id: "snapshot-execution",
          step: "snapshot",
          session_id: "existing-session",
          round: 2,
          status: "needs_reconciliation",
          reason: reason.slice(0, 512),
          reason_truncated: true,
          reconciliation: reconciled
            ? {
                id: "reconciliation",
                revision: 3,
                status: "unresolved",
                error: {
                  code: "git_output_limit",
                  message: reconciliationMessage.slice(0, 2048),
                  message_truncated: true,
                },
              }
            : undefined,
        },
      ],
    };
    return route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: {
          record: {
            id: "read-instance",
            name: "核对流程",
            revision: 4,
            data: runtime,
          },
          runtime,
          plan,
          children: [],
          step_revisions: { "snapshot-execution": 2 },
        },
      },
    });
  });
  await page.goto(url);
  const execution = page.getByRole("article", {
    name: "步骤 · 保存代码快照",
    exact: true,
  });
  await expect(
    page.getByText("最后确认阶段说明。", { exact: false }),
  ).toBeVisible();
  expect(reasonReads).toBe(0);
  await execution.locator(".workflow-step-toggle").click();
  await expect(
    execution.getByText("保留原执行尾部的说明。", { exact: false }),
  ).toBeVisible();
  const retry = execution.getByRole("button", {
    name: "重试此步骤",
    exact: true,
  });
  const inspect = execution.getByRole("button", {
    name: "重试停止",
    exact: true,
  });
  if (cancelled) {
    await expect(retry).toBeDisabled();
    await expect(
      execution.getByRole("button", { name: "从此步骤返工" }),
    ).toBeDisabled();
    await expect(
      page.getByRole("button", { name: "暂停流程", exact: true }),
    ).toHaveCount(0);
    await inspect.click();
  } else {
    await expect(inspect).toHaveCount(0);
    await retry.click();
  }
  await expect(
    execution.getByRole("button", { name: "接纳此版本", exact: true }),
  ).toHaveCount(0);
  await expect(execution).not.toContainText("等待结果核对");
  const prefix = cancelled ? "停止未完成，" : "重试未启动，";
  const reconciliationAlert = execution
    .getByRole("alert")
    .filter({ hasText: prefix });
  await expect(reconciliationAlert).toContainText(
    prefix + "Git diff 输出超过 1 MiB",
  );
  await expect(reconciliationAlert).toContainText("核对错误的最后一项。");
  await expect(reconciliationAlert).toContainText("git_output_limit");
  await expect(
    execution.getByRole("button", { name: "打开Agent讨论", exact: true }),
  ).toBeVisible();
}

test("reconciliation shows its asynchronous failure beside the original execution", async ({
  page,
}) => {
  await verifyWorkflowReconciliation(page, false);
});

test("a cancelled workflow can retry stopping without restarting the step", async ({
  page,
}) => {
  await verifyWorkflowReconciliation(page, true);
});

test("workflow overview opens stage progress and bounded step actions together", async ({
  page,
}, info) => {
  const url = (await fixture(page)).replace(
    "detail=manager",
    "detail=overview",
  );
  await page.goto("about:blank");
  const calls: { method: string; params: any }[] = [];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    calls.push(call);
    if (call.method === "query.workflow_executions") {
      return route.fulfill({
        json: { jsonrpc: "2.0", id: call.id, result: { records: [] } },
      });
    }
    if (call.method === "query.workflow_progress") {
      const counts = (total: number, completed: number) => ({
        total,
        completed,
        running: 0,
        waiting: 0,
        failed: 0,
      });
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            project_id: "read-project",
            record: { id: "read-instance" },
            counts: counts(22, 8),
            next_stage_offset: null,
            stages: [
              ["需求", 2, 2],
              ["设计", 4, 4],
              ["任务规划", 3, 2],
              ["实施", 1, 0],
              ["整体验证", 4, 0],
              ["交付整理", 2, 0],
              ["接纳发布", 6, 0],
            ].map(([name, total, completed], index) => ({
              key: `stage-${index}`,
              name,
              counts: counts(Number(total), Number(completed)),
            })),
          },
        },
      });
    }
    await route.fallback();
  });
  await page.goto(url);
  await expect(
    page.getByRole("region", { name: "当前工作流", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("region", { name: "工作流进度摘要" }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("region", { name: "阶段进度", exact: true }),
  ).toContainText("2 / 2 已完成");
  await expect(
    page.getByRole("button", { name: /(?:展开|收起)步骤与操作/ }),
  ).toHaveCount(0);
  const methods = calls.map((call) => call.method);
  expect(methods).toContain("query.execution_workspace");
  expect(methods).not.toContain("query.workspace");
  expect(methods).toContain("query.workflow_progress");
  const statusReads = calls.filter(
    (call) => call.method === "query.workflow_instance",
  );
  expect(statusReads.length).toBeGreaterThan(0);
  for (const call of statusReads) {
    expect(call.params).toMatchObject({
      view: "status",
      child_offset: 0,
      step_offset: 0,
    });
  }
  const progress = page.getByRole("list", { name: "执行阶段进度" });
  await expect(progress.getByRole("listitem")).toHaveCount(7);
  await expect(progress.locator(".workflow-stage-arrow")).toHaveCount(6);
  await expect(page.getByRole("alert")).toHaveCount(0);
  const tops = await progress
    .getByRole("listitem")
    .evaluateAll((items) =>
      items.map((item) => item.getBoundingClientRect().top),
    );
  expect(new Set(tops).size).toBe(1);
  await page.screenshot({
    path: info.outputPath("stage-progress-desktop.png"),
    fullPage: true,
  });
  await page.setViewportSize({ width: 390, height: 844 });
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
  expect(
    await progress.evaluate(
      (element) => element.scrollWidth > element.clientWidth,
    ),
  ).toBe(true);
  await page.screenshot({
    path: info.outputPath("stage-progress-mobile.png"),
    fullPage: true,
  });
});

test("manual background bodies load only for the selected disclosure", async ({
  page,
}) => {
  const contexts = Array.from({ length: 25 }, (_, index) => ({
    id: `background-${index}`,
    owner_id: "read-feature",
    revision: 1,
    metadata_only: true,
  }));
  const url = await fixture(page, undefined, false, contexts);
  const bodies: string[] = [];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method !== "query.workflow_contexts") return route.fallback();
    if (call.params.context_id) bodies.push(call.params.context_id);
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: call.params.context_id
          ? {
              context: {
                ...contexts[3],
                content: "Only the selected original background",
              },
            }
          : { agents: [], executions: [] },
      },
    });
  });
  await page.goto(url.replace("detail=manager", "detail=context"));
  await page
    .getByText("共享工作背景 · 手工维护（不代表当轮已发送）", { exact: true })
    .click();
  await expect(page.locator("[data-context-id]")).toHaveCount(25);
  expect(bodies).toEqual([]);
  const selected = page.locator('[data-context-id="background-3"]');
  await selected.locator("summary").click();
  await expect(selected).toContainText("Only the selected original background");
  expect(bodies).toEqual(["background-3"]);
  await expect(
    selected.getByRole("button", { name: "编辑上下文", exact: true }),
  ).toBeVisible();
  await expect(selected.locator("a.raw-json-link")).toHaveAttribute(
    "href",
    /context_id=background-3/,
  );
});

test("经理待接纳产物与真正的人工确认分别展示", async ({ page }) => {
  const url = await fixture(page);
  let pendingHuman = false;
  const accepted: any[] = [];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    if (call.method === "workflow.step.accept") {
      accepted.push(call.params);
      result = { accepted: true };
    } else if (call.method === "query.orchestration") {
      result = {
        record: {
          id: "manager",
          revision: 1,
          data: { status: "active", owner_id: "read-feature", epoch: 1 },
        },
        decisions: pendingHuman
          ? [
              {
                id: "exact-decision",
                revision: 1,
                current: true,
                data: {
                  status: "pending",
                  request: {
                    instance_id: "read-instance",
                    operation: "workflow.step.confirm",
                    arguments: { execution_id: "implementation-2" },
                    interaction: {
                      title: "请确认本轮实施产物",
                      requested_action: "确认或拒绝本轮产物",
                      materials: [],
                      evidence: [],
                    },
                  },
                },
              },
            ]
          : [],
        interactions: [],
        messages: [],
        calls: [],
      };
    } else if (call.method === "query.workflow_driver") {
      result = {
        driver: { id: "driver", data: { mode: "agent-workflow" } },
        waiting: [
          {
            instance_id: "read-instance",
            execution_id: "implementation-2",
            path: "/implementation/0/implementation",
            status: "awaiting_acceptance",
            step: "implementation",
            step_name: "本轮实施产物",
            revision: 9,
            step_revision: 4,
            plan_revision_id: "plan-current",
            control_version: 2,
            input_digest: "original-input",
            outputs: { result: "original-output" },
            reason: "独立评审完成，三项检查全部通过。",
            materials: [
              {
                label: "实施交付报告",
                purpose: "由「实施」第 2 轮产出，用作本次审批的待确认产物。",
                output_id: "original-output",
                instance_id: "read-instance",
                execution_id: "implementation-2",
              },
            ],
            actions: { accept: { allowed: true } },
          },
        ],
      };
    } else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(url);
  await expect(
    page.getByText(
      "产物已完成，团队主管可自动接纳；你也可以在此核对并人工接纳。",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(page.getByText(/待经理研判/)).toBeVisible();
  await expect(
    page.getByText("请确认本轮实施产物", { exact: true }),
  ).toHaveCount(0);
  const acceptance = page.getByRole("article", {
    name: "人工接纳：本轮实施产物",
    exact: true,
  });
  await expect(acceptance).toBeVisible();
  await expect(
    acceptance
      .getByRole("heading", { name: "初审与验证结果" })
      .locator("xpath=following-sibling::*[1]"),
  ).toHaveText("独立评审完成，三项检查全部通过。");
  await expect(
    acceptance.getByRole("heading", { name: "团队主管已做的工作" }),
  ).toHaveCount(0);
  await expect(
    acceptance.getByRole("link", { name: "输出：实施交付报告", exact: true }),
  ).toHaveAttribute("href", /output_id=original-output/);
  await expect(acceptance).toContainText("由「实施」第 2 轮产出");
  await expect(
    acceptance.getByRole("link", { name: "result", exact: true }),
  ).toHaveCount(0);
  await acceptance
    .getByRole("button", { name: "确认：人工接纳：本轮实施产物", exact: true })
    .click();
  expect(accepted).toHaveLength(1);
  expect(accepted[0]).toMatchObject({
    target: "read-instance",
    expected_revision: 9,
    payload: {
      execution_id: "implementation-2",
      expected_step_revision: 4,
      plan_revision_id: "plan-current",
      control_version: 2,
      input_digest: "original-input",
      outputs: { result: "original-output" },
    },
  });
  pendingHuman = true;
  await page.reload();
  await expect(
    page.getByText("请确认本轮实施产物", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByText(
      "产物已完成，团队主管可自动接纳；你也可以在此核对并人工接纳。",
      { exact: true },
    ),
  ).toHaveCount(0);
});

async function managerReviewLinks(page: Page, review: string) {
  const url = await fixture(page);
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method !== "query.orchestration") return route.fallback();
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: {
          record: {
            id: "link-manager",
            revision: 1,
            data: { status: "active", owner_id: "read-feature", epoch: 1 },
          },
          decisions: [
            {
              id: "link-decision",
              revision: 1,
              current: true,
              data: {
                status: "pending",
                request: {
                  instance_id: "read-instance",
                  operation: "workflow.step.confirm",
                  arguments: { execution_id: "publication" },
                  interaction: {
                    title: "确认 PR 与确切版本",
                    requested_action: "请查看 PR 和版本后确认",
                    review_summary: review,
                    materials: [],
                    evidence: [],
                  },
                },
              },
            },
          ],
          interactions: [],
          messages: [],
          calls: [],
        },
      },
    });
  });
  await page.goto(url);
  const card = page.getByRole("article", {
    name: "确认 PR 与确切版本",
    exact: true,
  });
  await expect(card).toBeVisible();
  return card;
}

test("经理 PR 摘要仅链接 PR 和三个提交，中文说明保持正文且点击到达确切地址", async ({
  page,
}) => {
  const repository = "https://github.com/xfork24/devdesk-project-2";
  const pr = `${repository}/pull/2`;
  const revisions = [
    "8d2d450bd71b75180697bef09d5a8d6a15fb2e07",
    "f1eaa0d11add3772c9c31ba25beb2a98b1677a12",
    "5b9989797e96c1280335d9516a5b038169cebd39",
  ];
  const review = `PR ${pr}；源版本${revisions[0]}，目标main基线${revisions[1]}，待合入候选${revisions[2]}。改动为欢迎页、独立测试及验证材料，评审未发现阻塞问题。`;
  const card = await managerReviewLinks(page, review);
  const summary = card
    .locator(".markdown-preview")
    .filter({ hasText: "改动为欢迎页" });
  await expect(summary).toHaveText(review);
  await expect(summary.getByRole("link")).toHaveCount(4);
  const destinations = [
    pr,
    ...revisions.map((sha) => `${repository}/commit/${sha}`),
  ];
  for (const [index, href] of destinations.entries())
    await expect(summary.getByRole("link").nth(index)).toHaveAttribute(
      "href",
      href,
    );
  await expect(
    summary.getByRole("link").filter({ hasText: "改动为" }),
  ).toHaveCount(0);
  await page.context().route("https://github.com/**", (route) =>
    route.fulfill({
      contentType: "text/html",
      body: "<p>GitHub link destination</p>",
    }),
  );
  for (const [index, href] of destinations.entries()) {
    await summary.getByRole("link").nth(index).click();
    await expect(page).toHaveURL(href);
    await page.goBack();
    await expect(summary).toHaveText(review);
  }
});

test("经理版本链接保留显式中文地址、行内代码和代码块", async ({ page }) => {
  const repository = "https://github.com/owner/repository";
  const source = "a".repeat(40);
  const target = "b".repeat(40);
  const codeCommit = "c".repeat(40);
  const chineseUrl = "https://example.com/中文/路径?说明=版本，基线";
  const codeUrl = `${repository}/pull/2；这是代码`;
  const review =
    `PR [查看 PR](${repository}/pull/2)；源版本 \`${source}\`，目标基线${target}。\n\n[中文地址](${chineseUrl})\n\n\`${codeUrl}\`\n\n\`\`\`text\n${codeCommit}\n${codeUrl}\n\`\`\`\n\n完整摘要 ${"d".repeat(64)}`.replaceAll(
      "\\n",
      "\n",
    );
  const card = await managerReviewLinks(page, review);
  await expect(
    card.getByRole("link", { name: "查看 PR", exact: true }),
  ).toHaveAttribute("href", `${repository}/pull/2`);
  await expect(
    card.getByRole("link", { name: source, exact: true }),
  ).toHaveAttribute("href", `${repository}/commit/${source}`);
  await expect(
    card.getByRole("link", { name: target, exact: true }),
  ).toHaveAttribute("href", `${repository}/commit/${target}`);
  expect(
    decodeURI(
      (await card
        .getByRole("link", { name: "中文地址", exact: true })
        .getAttribute("href"))!,
    ),
  ).toBe(chineseUrl);
  await expect(card.locator("pre code")).toHaveText(
    `${codeCommit}\n${codeUrl}\n`,
  );
  await expect(card.locator("pre a")).toHaveCount(0);
  await expect(
    card.getByRole("link", { name: codeUrl, exact: true }),
  ).toHaveCount(0);
  await expect(
    card.getByRole("link", { name: "d".repeat(64), exact: true }),
  ).toHaveCount(0);
});

test("经理摘要包含多个仓库时保留各 PR 地址并避免猜测提交所属仓库", async ({
  page,
}) => {
  const sha = "a".repeat(40);
  const card = await managerReviewLinks(
    page,
    `PR https://github.com/owner/first/pull/1；参照 https://github.com/owner/second/pull/2；源版本${sha}。`,
  );
  await expect(card.getByRole("link")).toHaveCount(2);
  await expect(card.getByRole("link").nth(0)).toHaveAttribute(
    "href",
    "https://github.com/owner/first/pull/1",
  );
  await expect(card.getByRole("link").nth(1)).toHaveAttribute(
    "href",
    "https://github.com/owner/second/pull/2",
  );
  await expect(card.getByRole("link", { name: sha, exact: true })).toHaveCount(
    0,
  );
});
