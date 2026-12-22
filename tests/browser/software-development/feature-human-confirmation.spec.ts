import { operationCall } from "../support/service-operation";
import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

async function setup(page: Page) {
  await page.goto("/");
  if (
    (await page.request.get("/capabilities").then((r) => r.json()))
      .setup_required
  ) {
    await page
      .getByLabel("数据目录")
      .fill(mkdtempSync(join(tmpdir(), "devdesk-human-gates-")));
    await page.getByRole("button", { name: "初始化 / 打开数据集" }).click();
    await expect(page.getByLabel("数据目录")).toHaveCount(0);
  }
}

test("待接单委托和本地 Feature 共用工作队列，接单后沿用来源", async ({
  page,
}) => {
  await setup(page);
  const project = {
    id: "queue-project",
    title: "统一工作队列",
    revision: 1,
    workspace_definition: { repository: "fixture/queue", mainline: "main" },
  };
  const type_ref = "software-development.feature:1";
  const record = (id: string, title: string, creation_order: number) => ({
    id,
    type_ref,
    project_id: project.id,
    revision: 1,
    creation_order,
    data: { title },
  });
  const local = record("local-feature", "本地 Feature", 1);
  const delegated = record("delegated-feature", "生成日报", 2);
  const value = {
    id: "delivery-ticket",
    target_owner: delegated.id,
    source: "source-project",
    root: "source-instance",
    request: {
      entry: "sdk.domain-package.v1",
      data: { title: "生成日报", initial_requirement: "核对缺失字段。" },
    },
  };
  let accepted = false;
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result;
    switch (call.method) {
      case "query.workspace":
      case "query.execution_workspace":
        result = {
          active_project: project,
          projects: [project],
          total_projects: 1,
          repository_ready: true,
          configuration_ready: true,
          configurations: [],
          features: [],
          total_features: 0,
        };
        break;
      case "query.domain.entities":
        result = {
          records: accepted ? [local, delegated] : [local],
          next_after: null,
        };
        break;
      case "query.workflow_delegation":
        // The list is polled, and a full record carries its sample files.
        if (call.params.view !== "entries")
          expect(call.params.summary).toBe(true);
        result =
          call.params.view === "entries"
            ? { items: [{ value: { name: value.request.entry, type_ref } }] }
            : {
                items: [
                  {
                    revision: accepted ? 4 : 3,
                    value: {
                      ...value,
                      status: accepted ? "running" : "received",
                    },
                  },
                ],
              };
        break;
      case "workflow.delegation.accept":
        expect(call.params).toMatchObject({
          project_id: project.id,
          delegation_id: value.id,
          expected_revision: 3,
        });
        accepted = true;
        result = {};
        break;
      default:
        return route.fallback();
    }
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(`/?tab=overview&project_id=${project.id}`);
  const queue = page.getByRole("region", { name: /Feature 工作队列/ });
  await expect(
    queue.getByText(local.data.title, { exact: true }),
  ).toBeVisible();
  await expect(queue.getByText("待接单", { exact: true })).toBeVisible();
  await expect(page.getByText("跨项目委托与待办", { exact: true })).toHaveCount(
    0,
  );
  await queue.getByText("查看委托需求", { exact: true }).click();
  await expect(
    queue.getByText("核对缺失字段。", { exact: true }),
  ).toBeVisible();
  await queue.getByRole("button", { name: "接单", exact: true }).click();
  await expect(queue.getByText("待接单", { exact: true })).toHaveCount(0);
  await expect(
    queue.getByText(delegated.data.title, { exact: true }),
  ).toHaveCount(1);
  await expect(
    queue.getByRole("button", { name: "打开委托来源 生成日报" }),
  ).toBeVisible();
});

async function creationFixture(
  page: Page,
  inputs: Record<string, unknown>,
  open = true,
) {
  await setup(page);
  const project = {
    id: "feature-project",
    title: "需求确认项目",
    revision: 1,
    execution_mode: "live",
    workspace_definition: {
      repository: "fixture/requirements",
      mainline: "main",
    },
  };
  let submitted: any;
  await page.route("**/capabilities", (route) =>
    route.fulfill({
      json: { setup_required: false, active_project_id: project.id },
    }),
  );
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    if (
      ["query.workspace", "query.execution_workspace"].includes(call.method)
    ) {
      result = {
        active_project: project,
        projects: [project],
        features: [],
        total_features: 0,
        total_projects: 1,
        repository_ready: true,
        configuration_ready: true,
        configurations: [
          {
            type: "project_configuration",
            id: "selected-config",
            version: 1,
            data: { workflow_ref: "selected-flow:1" },
          },
        ],
        summary: {},
        definitions: [],
        harnesses: [],
        sandboxes: [],
      };
    } else if (call.method === "query.project_configuration") {
      result = {
        configuration: {
          id: "selected-config",
          data: { workflow_ref: "selected-flow:1" },
        },
      };
    } else if (call.method === "query.workflow") {
      expect(call.params.id).toBe("selected-flow:1");
      result = { id: "selected-flow:1", type: "workflow", data: { inputs } };
    } else if (call.method === "domain.entity.put") {
      submitted = call.params;
      // Stop at the command boundary; persistence and frozen Agent input are tested in Rust.
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          error: {
            code: -32000,
            message: "已捕获创建请求",
            data: { code: "fixture_boundary" },
          },
        },
      });
    } else if (call.method === "query.domain.entities") {
      result = { records: [], next_after: null };
    } else return route.fallback();
    return route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto("/?tab=overview");
  if (open)
    await page.getByRole("button", { name: "新 Feature", exact: true }).click();
  return () => submitted;
}

test("创建 Feature 接收自然语言需求，未声明输入时隐藏 JSON 和高级选项", async ({
  page,
}) => {
  const submitted = await creationFixture(page, {});
  const dialog = page.getByRole("dialog", { name: "创建 Feature" });
  await expect(dialog.getByLabel("初始需求", { exact: true })).toBeVisible();
  await expect(dialog.getByText("高级选项", { exact: true })).toHaveCount(0);
  await expect(
    dialog.getByLabel("流程输入（JSON）", { exact: true }),
  ).toHaveCount(0);
  await dialog.getByLabel("Feature 名称", { exact: true }).fill("CSV 导出");
  await dialog.getByRole("button", { name: "确认", exact: true }).click();
  expect(submitted()).toBeUndefined();
  const brief = "用户可以把筛选后的结果导出为 CSV；保留已有 JSON 导出。";
  await dialog.getByLabel("初始需求", { exact: true }).fill(brief);
  await dialog.getByRole("button", { name: "确认", exact: true }).click();
  await expect(dialog.getByRole("alert")).toContainText("已捕获创建请求");
  expect(submitted().type_ref).toBe("software-development.feature:1");
  expect(submitted().data.title).toBe("CSV 导出");
  expect(submitted().data.initial_requirement).toBe(brief);
  expect(submitted().expected_revision).toBe(0);
});

test("声明的流程输入放在折叠高级选项中，并与自然语言需求分别提交", async ({
  page,
}) => {
  const submitted = await creationFixture(page, {
    reference: { delivery_ref: "brief-document:1", required: true },
  });
  const dialog = page.getByRole("dialog", { name: "创建 Feature" });
  await expect(
    dialog.getByLabel("流程输入（JSON）", { exact: true }),
  ).toBeHidden();
  await dialog.getByText("高级选项", { exact: true }).click();
  await expect(
    dialog.getByText(/reference（必填，brief-document:1）/),
  ).toBeVisible();
  await dialog
    .getByLabel("流程输入（JSON）", { exact: true })
    .fill('{"reference":"用户提供的业务背景"}');
  await dialog.getByLabel("Feature 名称", { exact: true }).fill("自定义流程");
  await dialog
    .getByLabel("初始需求", { exact: true })
    .fill("基于提供的业务背景梳理导出需求。");
  await dialog.getByRole("button", { name: "确认", exact: true }).click();
  await expect(dialog.getByRole("alert")).toContainText("已捕获创建请求");
  expect(submitted().type_ref).toBe("software-development.feature:1");
  expect(submitted().data.title).toBe("自定义流程");
  expect(submitted().data.initial_requirement).toBe(
    "基于提供的业务背景梳理导出需求。",
  );
  expect(submitted().workflow_inputs).toEqual({
    reference: "用户提供的业务背景",
  });
});

test("Host 保存未执行 Feature 的新字段并拒绝旧修订", async ({ kernel }) => {
  const active = await kernel.rpc("query.domain.active");
  const epoch = active.result?.epoch;
  const project = await kernel.rpc("domain.project.create", {
    epoch,
    title: "Feature 草稿编辑验收",
    command_id: crypto.randomUUID(),
  });
  expect(project.error).toBeUndefined();
  const project_id = project.result?.id;
  const root = {
    epoch,
    project_id,
    type_ref: "software-development.feature:1",
  };
  const predecessor = await kernel.rpc("domain.entity.put", {
    ...root,
    entity_id: crypto.randomUUID(),
    expected_revision: 0,
    command_id: crypto.randomUUID(),
    data: { title: "前序 Feature" },
  });
  expect(predecessor.error).toBeUndefined();
  const entity_id = crypto.randomUUID();
  const draft = await kernel.rpc("domain.entity.put", {
    ...root,
    entity_id,
    expected_revision: 0,
    command_id: crypto.randomUUID(),
    data: {
      title: "原草稿",
      initial_requirement: "原需求",
      summary: "已有摘要",
    },
  });
  expect(draft.error).toBeUndefined();
  const update = {
    ...root,
    entity_id,
    expected_revision: draft.result?.revision,
    command_id: crypto.randomUUID(),
    require_unstarted: true,
    data: {
      title: "已编辑草稿",
      initial_requirement: "新需求",
      summary: "已有摘要",
    },
    relations: { predecessor: [predecessor.result?.id] },
    workflow_inputs: { reference: "业务背景" },
  };
  const saved = await kernel.rpc("domain.entity.put", update);
  expect(saved.error).toBeUndefined();
  const read = await kernel.rpc("query.domain.entity", {
    epoch,
    project_id,
    entity_id,
  });
  expect(read.result).toMatchObject({
    id: entity_id,
    data: update.data,
    relations: update.relations,
    workflow_inputs: update.workflow_inputs,
  });
  expect((await kernel.rpc("domain.entity.put", update)).result).toEqual(
    saved.result,
  );
  expect(
    (
      await kernel.rpc("domain.entity.put", {
        ...update,
        command_id: crypto.randomUUID(),
      })
    ).error,
  ).toMatchObject({ data: { code: "revision_conflict" } });
});

test("D05 真实 Host 分支队列隔离关联 Task 并拒绝旧游标", async ({
  kernel,
  page,
}) => {
  const epoch = (await kernel.rpc("query.domain.active")).result?.epoch;
  const project = await kernel.rpc("domain.project.create", {
    epoch,
    title: "分页项目",
    command_id: crypto.randomUUID(),
  });
  expect(project.error).toBeUndefined();
  const project_id = project.result?.id;
  const put = async (title: string, parent?: string) => {
    const entity_id = crypto.randomUUID();
    const result = await kernel.rpc("domain.entity.put", {
      project_id,
      epoch,
      entity_id,
      command_id: crypto.randomUUID(),
      expected_revision: 0,
      type_ref: parent
        ? "software-development.task:1"
        : "software-development.feature:1",
      data: parent
        ? {
            key: entity_id,
            title,
            instructions: "验证",
            dependencies: [],
            scope: "test",
          }
        : { title },
      relations: parent ? { feature: [parent] } : {},
    });
    expect(result.error).toBeUndefined();
    return entity_id;
  };
  const other = await put("另一个目标");
  const id = await put("分页目标");
  await put("排除的工作", other);
  const expected: string[] = [];
  for (let n = 0; n < 51; n++) expected.push(await put(`相关工作-${n}`, id));
  const read = (feature_id: string, after?: unknown) =>
    kernel.rpc("query.domain.invoke", {
      project_id,
      epoch,
      handler: "software-development.branches.list",
      input: { feature_id, after },
    });
  const first = await read(id);
  expect(first.error).toBeUndefined();
  const next = first.result?.next_after;
  expect(next).toBeTruthy();
  const second = await read(id, next);
  expect(second.result?.next_after).toBeNull();
  const tasks = [first, second].flatMap(
    (page) => page.result!.tasks as Array<{ id: string; title: string }>,
  );
  expect(tasks.map((t) => t.id).sort()).toEqual(expected.sort());
  expect((await read(other, next)).error).toMatchObject({
    data: { code: "entity_cursor_stale" },
  });
  await page.goto(`/?tab=overview&project_id=${project_id}`);
  const queue = page.getByRole("region", { name: /Feature 工作队列/ });
  await queue.getByRole("button", { name: "展开 分页目标" }).click();
  await queue
    .getByRole("button", { name: "展开 Feature 分支的 Tasks" })
    .click();
  await expect(queue.getByText(/^相关工作-/)).toHaveCount(50);
  await expect(queue.getByText("排除的工作")).toHaveCount(0);
  await queue.getByRole("button", { name: "下一页 Tasks" }).click();
  await expect(queue.getByText(tasks[50].title, { exact: true })).toBeVisible();
  await expect(
    queue.getByRole("button", { name: "下一页 Tasks" }),
  ).toBeDisabled();
  await queue.getByRole("button", { name: "上一页 Tasks" }).click();
  await expect(queue.getByText(/^相关工作-/)).toHaveCount(50);
  await put("新增工作", id);
  expect((await read(id, next)).error).toMatchObject({
    data: { code: "entity_cursor_stale" },
  });
});

test("在工作总览展开分支并选择 Feature，在执行工作台显式启动", async ({
  page,
}) => {
  await setup(page);
  const project = {
    id: "start-project",
    title: "显式启动项目",
    revision: 1,
    workspace_definition: { repository: "fixture/start", mainline: "main" },
  };
  const feature = {
    id: "start-feature",
    project_id: project.id,
    title: "待启动的 Feature",
    status: "draft",
    revision: 3,
  };
  const delivered = {
    ...feature,
    id: "delivered-feature",
    title: "已交付的 Feature",
    status: "completed",
  };
  const configuration = {
    id: "saved-work:1",
    type: "work_configuration",
    definition_id: feature.id,
    version: 1,
    data: {
      workflow_ref: "saved-flow:1",
      standard_ref: "saved-standard:1",
      role_agent_bindings: {},
    },
  };
  const projectConfiguration = {
    id: "project-configuration:1",
    type: "project_configuration",
    version: 1,
    data: {
      workflow_ref: "software-development.workflow-feature-development:21",
      orchestration: { mode: "manual" },
    },
  };
  let submitted: any;
  let workflowStarted = false;
  let removal: unknown;
  const branchReads: any[] = [];
  await page.route("**/capabilities", (route) =>
    route.fulfill({
      json: { setup_required: false, active_project_id: project.id },
    }),
  );
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    switch (call.method) {
      case "query.execution_workspace":
      case "query.workspace":
        result = {
          active_project: project,
          projects: [project],
          features: removal ? [feature] : [feature, delivered],
          total_features: removal ? 1 : 2,
          total_projects: 1,
          repository_ready: true,
          configuration_ready: true,
          configurations: [],
          summary: {},
          definitions: [],
          harnesses: [],
          sandboxes: [],
          detail: {
            feature:
              call.params.feature_id === delivered.id ? delivered : feature,
            tasks: [],
            documents: [],
            snapshots: [],
            contexts: [],
            totals: {},
          },
        };
        break;
      case "query.domain.invoke":
        if (call.params.handler !== "software-development.branches.list")
          return route.fallback();
        branchReads.push(call.params);
        result = {
          feature_branch: `devdesk/features/${call.params.input.feature_id}`,
          candidate:
            call.params.input.feature_id === delivered.id
              ? {
                  branch: "devdesk/candidates/published",
                  status: "completed",
                  pull_request_number: 31,
                  pull_request_url: "https://github.com/fixture/start/pull/31",
                  revision: "a".repeat(40),
                }
              : null,
          tasks:
            call.params.input.feature_id === delivered.id
              ? [
                  {
                    id: "published-task",
                    title: "实现交付功能",
                    branch: "devdesk/tasks/recovered-source",
                    status: "completed",
                  },
                ]
              : [],
          next_after: null,
        };
        break;
      case "query.domain.entities":
        if (!workflowStarted) return route.fallback();
        result = {
          records: [
            {
              id: feature.id,
              project_id: project.id,
              type_ref: "software-development.feature:1",
              revision: feature.revision,
              data: { title: feature.title },
              workflow: {
                active: true,
                last: { id: "feature-root", status: "running" },
              },
            },
          ],
          next_after: null,
        };
        break;
      case "query.work_configuration":
        result = {
          configuration:
            call.params.view === "start" ? projectConfiguration : configuration,
          history: [],
        };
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
      case "domain.workflow.start":
        submitted = call.params;
        return route.fulfill({
          json: {
            jsonrpc: "2.0",
            id: call.id,
            error: {
              code: -32000,
              message: "已捕获启动请求",
              data: { code: "fixture_boundary" },
            },
          },
        });
      case "domain.entity.purge":
        removal = call.params;
        result = { id: delivered.id, deleted: true };
        break;
      default:
        return route.fallback();
    }
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(`/?tab=overview&project_id=${project.id}`);
  await expect(
    page.getByRole("button", { name: "新 Feature", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "启动 Feature", exact: true }),
  ).toHaveCount(0);
  const queue = page.getByRole("region", { name: /Feature 工作队列/ });
  await expect(queue.getByText("main", { exact: true })).toBeVisible();
  const enter = queue.getByRole("button", { name: "进入执行工作台" });
  await expect(enter).toHaveCount(0);
  expect(branchReads).toHaveLength(0);
  await queue.getByRole("button", { name: `展开 ${delivered.title}` }).click();
  await expect(queue.getByText("devdesk/candidates/published")).toBeVisible();
  await expect(queue.getByRole("link", { name: "PR #31" })).toHaveAttribute(
    "href",
    "https://github.com/fixture/start/pull/31",
  );
  expect(branchReads[0]).toMatchObject({
    project_id: project.id,
    input: { feature_id: delivered.id, after: null },
  });
  await expect(queue.getByText("实现交付功能")).toHaveCount(0);
  await queue
    .getByRole("button", { name: "展开 Feature 分支的 Tasks" })
    .click();
  await expect(queue.getByText("devdesk/tasks/recovered-source")).toBeVisible();
  await expect(queue.getByText("已完成", { exact: true })).toHaveCount(4);
  await queue
    .getByRole("button", { name: "折叠 Feature 分支的 Tasks" })
    .click();
  await expect(queue.getByText("实现交付功能")).toHaveCount(0);
  await expect(enter).toHaveCount(0);
  await queue
    .getByRole("button", { name: delivered.title, exact: true })
    .click();
  const remove = queue.getByRole("button", {
    name: "删除",
    exact: true,
  });
  await expect(remove).toBeEnabled();
  const edit = queue.getByRole("button", { name: "编辑", exact: true });
  await expect(edit).toHaveCount(0);
  expect((await remove.boundingBox())!.x).toBeLessThan(
    (await enter.boundingBox())!.x,
  );
  let confirmations = 0;
  const cancelSecond = async (dialog: import("@playwright/test").Dialog) => {
    expect(dialog.message()).toContain(delivered.title);
    if (++confirmations === 1) await dialog.accept();
    else await dialog.dismiss();
  };
  page.on("dialog", cancelSecond);
  await remove.click();
  page.off("dialog", cancelSecond);
  expect(confirmations).toBe(2);
  expect(removal).toBeUndefined();
  const acceptBoth = (dialog: import("@playwright/test").Dialog) =>
    dialog.accept();
  page.on("dialog", acceptBoth);
  await remove.click();
  page.off("dialog", acceptBoth);
  await expect(
    queue.getByRole("button", { name: delivered.title, exact: true }),
  ).toHaveCount(0);
  expect(removal).toMatchObject({
    project_id: project.id,
    entity_id: delivered.id,
    expected_revision: delivered.revision,
    child_relation: "feature",
  });
  const draft = queue.getByRole("button", { name: feature.title, exact: true });
  await draft.click();
  await expect(draft).toHaveAttribute("aria-pressed", "true");
  await expect(queue.getByText("尚无分支记录")).toBeVisible();
  await expect(
    queue.getByText("工作中", { exact: true }).first(),
  ).toBeVisible();
  await expect(page.getByText("SELECTED FEATURE")).toHaveCount(0);
  expect(submitted).toBeUndefined();
  await expect(edit).toBeEnabled();
  expect((await edit.boundingBox())!.x).toBeGreaterThan(
    (await remove.boundingBox())!.x,
  );
  let edited: any;
  const editRouting: Parameters<Page["route"]>[1] = async (route) => {
    const call = operationCall(route.request());
    if (call.method === "query.domain.entities") {
      await route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: {
            records: [
              {
                id: feature.id,
                project_id: project.id,
                type_ref: "software-development.feature:1",
                revision: feature.revision,
                data: {
                  title: feature.title,
                  initial_requirement: "原来的需求",
                  summary: "保留已有摘要",
                },
                relations: {},
                workflow: { active: false, last: null },
              },
            ],
          },
        },
      });
    } else if (call.method === "query.workflow") {
      await route.fulfill({
        json: { jsonrpc: "2.0", id: call.id, result: { data: { inputs: {} } } },
      });
    } else if (call.method === "domain.entity.put") {
      edited = call.params;
      await route.fulfill({
        json: { jsonrpc: "2.0", id: call.id, result: { id: feature.id } },
      });
    } else return route.fallback();
  };
  await page.route("**/rpc", editRouting);
  await edit.click();
  const editor = page.getByRole("dialog", { name: "编辑 Feature" });
  await expect(editor.getByLabel("Feature 名称")).toHaveValue(feature.title);
  await expect(editor.getByLabel("初始需求")).toHaveValue("原来的需求");
  await expect(
    editor.getByLabel("关联前序 Feature（可选）").locator("option"),
  ).toHaveCount(1);
  await editor.getByLabel("初始需求").fill("更新后的需求");
  await editor.getByRole("button", { name: "确认", exact: true }).click();
  await expect(editor).toHaveCount(0);
  expect(edited).toMatchObject({
    entity_id: feature.id,
    expected_revision: feature.revision,
    require_unstarted: true,
    data: {
      title: feature.title,
      initial_requirement: "更新后的需求",
      summary: "保留已有摘要",
    },
    relations: {},
  });
  await page.unroute("**/rpc", editRouting);
  await enter.click();
  await expect
    .poll(() => Object.fromEntries(new URL(page.url()).searchParams))
    .toMatchObject({
      tab: "execution",
      project_id: project.id,
      feature_id: feature.id,
    });
  await expect(
    page.getByRole("button", { name: "新 Feature", exact: true }),
  ).toHaveCount(0);
  const start = page.getByRole("region", { name: "启动 Feature", exact: true });
  await expect(
    start.getByText("Feature 尚未启动", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("tab", { name: "团队主管", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(
    page.getByRole("tablist", { name: "执行详情" }).getByRole("tab"),
  ).toHaveText(["团队主管", "工作流程", "材料", "执行记录"]);
  await expect(page.locator(".sd-work-standard")).toBeVisible();
  expect(submitted).toBeUndefined();
  await page.getByRole("tab", { name: "工作流程", exact: true }).click();
  await expect(start).toHaveCount(0);
  await expect(page.locator(".sd-work-standard")).toHaveCount(0);
  await page.getByRole("button", { name: "工作总览", exact: true }).click();
  await page.getByRole("button", { name: "执行与交付", exact: true }).click();
  await expect(
    page.getByRole("tab", { name: "团队主管", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(start).toBeVisible();
  const executionUrl = `/?tab=execution&project_id=${project.id}&feature_id=${feature.id}`;
  await page.goto(executionUrl);
  await expect(
    page.getByRole("tab", { name: "团队主管", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(start).toBeVisible();
  await page.reload();
  await expect(start).toBeVisible();
  await page.goto(`${executionUrl}&detail=overview`);
  await expect(
    page.getByRole("tab", { name: "工作流程", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(start).toHaveCount(0);
  await page.getByRole("tab", { name: "团队主管", exact: true }).click();
  await expect(start).toBeVisible();
  await page.goBack();
  await expect(
    page.getByRole("tab", { name: "工作流程", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(start).toHaveCount(0);
  await page.goForward();
  await expect(start).toBeVisible();
  await start
    .getByRole("button", { name: "启动 Feature", exact: true })
    .click();
  await expect
    .poll(() => submitted)
    .toMatchObject({
      project_id: project.id,
      entity_id: feature.id,
      expected_revision: feature.revision,
    });
  expect(submitted).not.toHaveProperty("workflow_ref");
  expect(submitted).not.toHaveProperty("mode");
  expect(submitted.work_configuration_ref).toBe(projectConfiguration.id);
  const mode = start.getByLabel("本次调度方式");
  await expect(mode.locator("option:checked")).toHaveText(
    "沿用项目配置（人工控制）",
  );
  for (const explicit of ["agent_auto", "agent", "rust", "manual"]) {
    await mode.selectOption(explicit);
    await start
      .getByRole("button", { name: "启动 Feature", exact: true })
      .click();
    await expect
      .poll(() => submitted)
      .toMatchObject({
        mode: explicit,
        work_configuration_ref: projectConfiguration.id,
      });
  }
  await expect(start.getByText(/已捕获启动请求/)).toBeVisible();
  workflowStarted = true;
  await page.reload();
  await expect(page.getByText("运行中", { exact: true })).toBeVisible();
  await expect(start).toHaveCount(0);
  await expect(
    page.locator(".manager-feature-view .sd-work-standard"),
  ).toHaveCount(0);
});

test("工作总览在分页前按 Feature 创建顺序从新到旧排列", async ({ page }) => {
  await setup(page);
  const project = {
    id: "feature-order-project",
    title: "Feature 排序项目",
    revision: 1,
    workspace_definition: { repository: "fixture/order", mainline: "main" },
  };
  const records = Array.from({ length: 103 }, (_, index) => ({
    id: `feature-${index}`,
    project_id: project.id,
    type_ref: "software-development.feature:1",
    data: { title: `Feature ${index}` },
    revision: index === 0 ? 8 : 1,
    creation_order: index + 1,
  }));
  await page.route("**/capabilities", (route) =>
    route.fulfill({ json: { setup_required: false } }),
  );
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result;
    if (call.method === "query.domain.entities") {
      result = call.params.after
        ? { records: records.slice(100), next_after: null }
        : { records: records.slice(0, 100), next_after: records[99].id };
    } else if (
      ["query.workspace", "query.execution_workspace"].includes(call.method)
    ) {
      result = {
        active_project: project,
        projects: [project],
        total_projects: 1,
        repository_ready: true,
        configuration_ready: true,
        configurations: [],
        features: [],
        total_features: 0,
      };
    } else return route.fallback();
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });

  await page.goto(`/?tab=overview&project_id=${project.id}`);
  const queue = page.getByRole("region", { name: /Feature 工作队列/ });
  const titles = queue.locator(".sd-queue-feature-select");
  await expect(titles).toHaveText(
    Array.from({ length: 50 }, (_, index) => `Feature ${102 - index}`),
  );
  await queue.getByRole("button", { name: "下一页", exact: true }).click();
  await expect(titles).toHaveText(
    Array.from({ length: 50 }, (_, index) => `Feature ${52 - index}`),
  );
  await queue.getByRole("button", { name: "下一页", exact: true }).click();
  await expect(titles).toHaveText(["Feature 2", "Feature 1", "Feature 0"]);
});

test("总览统计重置筛选并直接打开匹配的 Feature", async ({ page }, info) => {
  await setup(page);
  const project = {
    id: "metrics-project",
    title: "状态统计项目",
    revision: 1,
    workspace_definition: { repository: "fixture/metrics", mainline: "main" },
  };
  const features = ["recent", "review", "blocked"].map((id) => ({
    id,
    project_id: project.id,
    title: `Feature ${id}`,
    revision: 1,
    status: "running",
  }));
  const matches: Record<string, typeof features> = {
    running: [features[0], features[1]],
    waiting_confirmation: [features[1]],
    blocked: [features[2]],
  };
  const shortcuts: {
    project_id: string;
    types: string[];
    limit: number;
  }[] = [];
  await page.route("**/capabilities", (route) =>
    route.fulfill({ json: { setup_required: false } }),
  );
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method === "query.domain.entities") {
      const { after, filter, limit, types } = call.params;
      const window = filter?.window;
      if (!window && types.length === 1) shortcuts.push(call.params);
      const matching = matches[window?.activity] ?? features;
      const rows = window
        ? matching.slice(window.offset, window.offset + limit)
        : after
          ? features.slice(2)
          : features.slice(0, 2);
      const records = rows.map((feature) => ({
        id: feature.id,
        project_id: project.id,
        type_ref: "software-development.feature:1",
        data: { title: feature.title },
        revision: feature.revision,
        workflow: {
          active: matches.running.includes(feature),
          last: {
            status: "running",
            waiting_confirmation:
              matches.waiting_confirmation.includes(feature),
            blocked: matches.blocked.includes(feature),
          },
        },
      }));
      return route.fulfill({
        json: {
          jsonrpc: "2.0",
          id: call.id,
          result: window
            ? {
                records,
                event_cursor: 1,
                summary: {
                  total: features.length,
                  matching: matching.length,
                  running: matches.running.length,
                  waiting_confirmation: matches.waiting_confirmation.length,
                  blocked: matches.blocked.length,
                },
              }
            : { records, next_after: after ? null : features[1].id },
        },
      });
    }
    if (!["query.workspace", "query.execution_workspace"].includes(call.method))
      return route.fallback();
    const { work_filter, feature_id, limit } = call.params;
    const rows = matches[work_filter] ?? features;
    const active = features.find((feature) => feature.id === feature_id);
    await route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: {
          active_project: project,
          projects: [project],
          total_projects: 1,
          repository_ready: true,
          configuration_ready: true,
          configurations: [],
          summary: {
            features: 3,
            running: 2,
            waiting_confirmation: 1,
            blocked: 1,
          },
          total_features: rows.length,
          features: rows.slice(0, limit),
          detail: active ? { feature: active, tasks: [] } : null,
        },
      },
    });
  });
  const overview = `?tab=overview&project_id=${project.id}`;
  await page.goto(
    `${overview}&filter=running&feature_id=recent&task_id=old-task&output_id=old-output&config_tab=workflow`,
  );
  const metrics = page.getByRole("complementary", { name: "项目统计" });
  const queue = page.getByRole("region", { name: /Feature 工作队列/ });
  await expect(
    queue.getByRole("button", { name: "Feature blocked", exact: true }),
  ).toHaveCount(0);
  await expect(metrics.getByRole("button")).toHaveCount(4);
  await expect(
    page.getByRole("heading", { name: "当前工作流程", exact: true }),
  ).toHaveCount(0);
  await metrics.getByRole("button", { name: /项目 Features/ }).click();
  await expect
    .poll(() => new URL(page.url()).searchParams.toString())
    .toBe(
      new URLSearchParams({
        tab: "overview",
        view: "software-development.branches",
        project_id: project.id,
      }).toString(),
    );
  await expect(
    queue.getByRole("button", { name: "Feature blocked", exact: true }),
  ).toBeVisible();
  await expect(
    queue.getByRole("button", { name: "进入执行工作台" }),
  ).toHaveCount(0);
  const queueBox = (await queue.boundingBox())!;
  for (const button of await metrics.getByRole("button").all()) {
    const box = (await button.boundingBox())!;
    expect(box.x).toBeGreaterThan(queueBox.x + queueBox.width);
    expect(Math.abs(box.width - box.height)).toBeLessThan(1);
  }
  await page.screenshot({ path: info.outputPath("overview-statistics.png") });

  for (const [label, id] of [
    ["等待人确认", "review"],
    ["运行中", "recent"],
    ["需要处理", "blocked"],
  ]) {
    await metrics.getByRole("button", { name: new RegExp(label) }).click();
    await expect
      .poll(() => Object.fromEntries(new URL(page.url()).searchParams))
      .toEqual({
        tab: "execution",
        feature_id: id,
        detail: "manager",
        view: "software-development.branches",
        project_id: project.id,
      });
    await expect(page.getByLabel("当前 Feature")).toHaveValue(id);
    await expect(
      page.getByRole("heading", { name: "Feature 工作队列", exact: true }),
    ).toHaveCount(0);
    expect(shortcuts.at(-1)).toMatchObject({
      project_id: project.id,
      types: ["software-development.feature:1"],
      limit: 100,
      after: "review",
    });
    await page.goBack();
    await expect(metrics).toBeVisible();
  }

  matches.blocked = [];
  await metrics.getByRole("button", { name: /需要处理/ }).click();
  await expect(metrics.getByRole("status")).toHaveText(
    "当前没有符合此状态的 Feature。",
  );
  await expect
    .poll(() => Object.fromEntries(new URL(page.url()).searchParams))
    .toEqual({
      tab: "overview",
      view: "software-development.branches",
      project_id: project.id,
    });
});

async function confirmationFixture(
  page: Page,
  delivery = false,
  failedManager = false,
  managerRuntime: Record<string, unknown> = { changed: false },
) {
  const gate = delivery ? "approval" : "requirements_review";
  const name = delivery ? "正式交付审批" : "PRD 验收与人工确认";
  await setup(page);
  const project = {
    id: "confirmation-project",
    title: "人工确认项目",
    revision: 1,
    execution_mode: "live",
    workspace_definition: {
      repository: "fixture/repository",
      mainline: "main",
    },
  };
  const feature = {
    id: "confirmation-feature",
    project_id: project.id,
    title: "CSV 导出",
    status: "running",
    revision: 1,
  };
  const plan = {
    stages: [{ key: "requirements", name: "需求" }],
    steps: [
      {
        key: "requirements",
        name: "澄清需求与 PRD",
        stage: "requirements",
        executor: { type: "agent" },
        outputs: { result: {} },
      },
      {
        key: gate,
        name,
        stage: "requirements",
        executor: { type: "agent" },
        confirmation: "human",
        inputs: {
          work: {
            type: "source",
            source: { step: "requirements", port: "result" },
          },
        },
        outputs: { result: {} },
      },
    ],
  };
  const execution = {
    id: "review-execution",
    step: gate,
    status: "waiting_confirmation",
    round: 1,
    input_digest: "frozen-input-digest",
    outputs: { result: "spec-review-report" },
    reason: "Spec 各项检查通过。",
  };
  const instance = {
    id: "confirmation-root",
    type: "workflow_instance",
    name: "Feature 流程",
    revision: 7,
    data: {
      owner_id: feature.id,
      project_id: project.id,
      active_plan_revision_id: "current-plan",
      control_version: 1,
      status: "running",
      paused: false,
      steps: [
        {
          id: "prd-execution",
          step: "requirements",
          status: "completed",
          round: 1,
          outputs: { result: "current-prd" },
        },
        execution,
      ],
      plan: { document: plan },
      role_agent_bindings: {},
      parent_execution_id: null,
    },
  };
  let confirmation: any = failedManager
    ? {
        actor: { kind: "human" },
        input_digest: execution.input_digest,
        outputs: execution.outputs,
      }
    : null;
  let resumed: any = null;
  let submitted: any = null;
  await page.route("**/capabilities", (route) =>
    route.fulfill({
      json: { setup_required: false, active_project_id: project.id },
    }),
  );
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    let result: any;
    switch (call.method) {
      case "query.execution_workspace":
      case "query.workspace":
        result = {
          active_project: project,
          active_project_id: project.id,
          projects: [project],
          features: [feature],
          total_features: 1,
          total_projects: 1,
          summary: {},
          configurations: [instance],
          repository_ready: true,
          configuration_ready: true,
          definitions: [],
          harnesses: [],
          sandboxes: [],
          detail: {
            feature,
            tasks: [],
            documents: [],
            snapshots: [],
            contexts: [],
            sessions: [],
            totals: {},
          },
        };
        break;
      case "query.workflow_instance":
      case "query.workflow_management_summary":
        result = {
          record: instance,
          runtime: instance.data,
          plan,
          history: [],
          outputs: {},
          output_names: {
            "current-prd": "PRD",
            "spec-review-report": "Review Report",
          },
          children: [],
          completion_status: {
            [execution.id]: {
              satisfied: true,
              confirmation,
              human_satisfied: !!confirmation,
              human_can_accept: failedManager ? false : undefined,
            },
          },
        };
        break;
      case "query.workflow_materials": {
        if (
          !delivery ||
          call.params.output_id !== execution.outputs.result ||
          call.params.owner_id !== feature.id ||
          call.params.project_id !== project.id
        )
          return route.fallback();
        const receipt = (candidate: string) => ({
          candidate,
          operation_id: candidate,
          status: "succeeded",
          writer_revoked: true,
          exit_code: 0,
          expected_failure: false,
          assertion_failed: false,
          origin: "external",
          counts: { tests: 2, passed: 2, failed: 0 },
          container_id: "fixture",
          image_digest: "fixture",
          recipe: { image: "fixture" },
          execution: {
            exit_code: 0,
            recipe_digest: "d".repeat(64),
            termination: {
              writer_revoked: true,
              timed_out: false,
              cancelled: false,
            },
          },
        });
        result = {
          record: { id: execution.outputs.result },
          output: {
            value: {
              inputs: {
                publication: {
                  source_revision: "source",
                  revision: "candidate",
                },
                source_regression: receipt("source"),
                merge_regression: receipt("candidate"),
                review: { approve: true },
                product_acceptance: {
                  recommendation: "needs_attention",
                  open_issues: ["A", "B"],
                },
              },
            },
          },
        };
        break;
      }
      case "query.workflow_executions":
        if (call.params.view !== "material_references") return route.fallback();
        result = {
          record: {
            input_materials: [
              { id: "original-prd", name: "PRD", port: "work" },
            ],
          },
        };
        break;
      case "query.work_configuration":
        result = { configuration: null, history: [] };
        break;
      case "query.standard_catalog":
      case "query.configuration_index":
      case "query.configurations":
        result = { records: [] };
        break;
      case "query.orchestration":
        if (failedManager && call.params.view === "runtime") {
          result = managerRuntime;
          break;
        }
        if (!failedManager || call.params.root_instance_id !== instance.id)
          return route.fallback();
        result = {
          record: {
            id: "manager",
            revision: 11,
            data: {
              epoch: 2,
              root_instance_id: instance.id,
              status: resumed ? "active" : "failed",
            },
          },
        };
        break;
      case "orchestration.resume":
        resumed = call.params;
        result = { id: "manager" };
        break;
      case "query.orchestration_summary":
        result = { record: null, decisions: [], calls: [] };
        break;
      case "query.workflow_driver":
      case "query.workflow_driver_summary":
        result = { driver: null };
        break;
      case "workflow.step.confirm":
        submitted = call.params;
        confirmation = {
          actor: { kind: "human" },
          input_digest: execution.input_digest,
          outputs: execution.outputs,
        };
        result = { id: instance.id };
        break;
      default:
        return route.fallback();
    }
    return route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
  });
  await page.goto(
    `/?tab=execution&detail=overview&project_id=${project.id}&feature_id=${feature.id}`,
  );
  const review = page.getByRole("article", { name: `步骤 · ${name}` });
  return {
    review,
    execution,
    submitted: () => submitted,
    resumed: () => resumed,
  };
}

test("人工确认后主管中断可单独重试主管，不会再签署步骤", async ({ page }) => {
  const { review, submitted, resumed } = await confirmationFixture(
    page,
    false,
    true,
  );
  await expect(
    review.getByText("已确认，待接纳", { exact: true }),
  ).toBeVisible();
  await review.getByRole("button", { name: /PRD 验收与人工确认/ }).click();
  await expect(review.getByRole("group", { name: "步骤审批" })).toHaveCount(0);
  await review.getByRole("button", { name: "重试团队主管" }).click();
  await expect(
    review.getByText("已提交确认，等待团队主管接纳。"),
  ).toBeVisible();
  expect(submitted()).toBeNull();
  expect(resumed()).toMatchObject({
    target: "manager",
    expected_revision: 11,
    payload: { epoch: 2, runtime: "project" },
  });
});

test("项目改了模型后，恢复主管前先列出差异并由人选择", async ({ page }) => {
  const runtime = (model: string, harness: string) => ({
    model_ref: `${model}:1`,
    model_name: model,
    harness_ref: `${harness}:1`,
    harness_name: harness,
  });
  const { review, resumed } = await confirmationFixture(page, false, true, {
    changed: true,
    plan: { plan_revision_id: "plan-a", configuration_ref: "configuration:1" },
    project_configuration: { id: "configuration:2" },
    roles: [
      {
        role_ref: "manager:1",
        role_name: "主管岗",
        orchestrator: true,
        changed: true,
        from: runtime("模型甲", "工具甲"),
        to: runtime("模型乙", "工具乙"),
      },
      {
        role_ref: "writer:1",
        role_name: "撰写岗",
        changed: false,
        from: runtime("模型甲", "工具甲"),
        to: runtime("模型甲", "工具甲"),
      },
    ],
    refusals: [],
    waiting_for: [{ kind: "step", name: "整理材料", reason: "步骤正在执行" }],
    sessions: [],
  });
  await review.getByRole("button", { name: /PRD 验收与人工确认/ }).click();
  await review.getByRole("button", { name: "重试团队主管" }).click();
  const choice = review.getByRole("group", { name: "选择恢复后使用的模型" });
  await expect(choice.getByRole("row", { name: /主管岗/ })).toContainText(
    "模型乙 · 工具乙",
  );
  await expect(choice.getByRole("row", { name: /撰写岗/ })).toHaveCount(0);
  await expect(choice).toContainText("整理材料：步骤正在执行");
  expect(resumed()).toBeNull();
  await expect(
    choice.getByRole("button", { name: "按项目当前配置恢复" }),
  ).toBeEnabled();
  await choice.getByRole("button", { name: "保持原模型恢复" }).click();
  await expect(choice).toHaveCount(0);
  expect(resumed()).toMatchObject({
    target: "manager",
    payload: { epoch: 2, runtime: "frozen" },
  });
});

test("Spec 验收后展示待确认产物，人工确认绑定当前执行和输入输出", async ({
  page,
}, info) => {
  const {
    review,
    execution,
    submitted: receipt,
  } = await confirmationFixture(page);
  const toggle = review.locator(".workflow-step-toggle");
  const confirm = review.getByRole("button", {
    name: "确认此版本结果",
    exact: true,
  });
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(review.locator(".workflow-step-body")).toHaveCount(0);
  const reason = review.getByLabel("确认说明");
  await reason.fill("已核对需求与评审报告");
  await expect(confirm).toBeEnabled();
  await toggle.click();
  await expect(review.getByText(/后续步骤将等待你的确认/)).toBeVisible();
  await expect(
    review.getByRole("button", { name: "接纳此版本", exact: true }),
  ).toBeDisabled();
  await expect(
    review.getByRole("link", { name: "输入：PRD", exact: true }),
  ).toHaveAttribute("href", /output_id=original-prd/);
  await expect(
    review.getByRole("link", { name: "输出：Review Report", exact: true }),
  ).toHaveAttribute("href", /output_id=spec-review-report/);
  await page.screenshot({
    path: info.outputPath("prd-human-confirmation.png"),
    fullPage: true,
  });
  await toggle.click();
  await expect(reason).toHaveValue("已核对需求与评审报告");
  await confirm.click();
  await toggle.click();
  await expect(review.getByText("已人工确认", { exact: true })).toBeVisible();
  await expect(review.getByRole("group", { name: "步骤审批" })).toHaveCount(0);
  await expect(
    review.getByText("已确认，待接纳", { exact: true }),
  ).toBeVisible();
  await expect(
    review.getByRole("button", { name: "接纳此版本", exact: true }),
  ).toBeEnabled();
  const submitted = receipt();
  expect(submitted.expected_revision).toBe(7);
  expect(submitted.payload).toMatchObject({
    plan_revision_id: "current-plan",
    step: execution.step,
    execution_id: execution.id,
    input_digest: execution.input_digest,
    outputs: execution.outputs,
    reason: "已核对需求与评审报告",
  });
});

test("D09 流程页逐风险签署原版本，缺一项不能提交普通确认", async ({ page }) => {
  const { review, execution, submitted } = await confirmationFixture(
    page,
    true,
  );
  const confirm = review.getByRole("button", {
    name: "确认此版本结果",
    exact: true,
  });
  await expect(review.getByText("本次交付核对")).toBeVisible();
  await review.getByLabel("确认说明").fill("本次候选仅部署到测试环境");
  await expect(confirm).toBeDisabled();
  await review.getByLabel("风险 1 的接受理由").fill("不影响隔离数据");
  await expect(confirm).toBeDisabled();
  expect(submitted()).toBeNull();
  await review.getByLabel("风险 2 的接受理由").fill("只对测试团队可见");
  await expect(confirm).toBeEnabled();
  await confirm.click();
  await expect.poll(submitted).toMatchObject({
    expected_revision: 7,
    payload: {
      step: "approval",
      execution_id: execution.id,
      input_digest: execution.input_digest,
      outputs: execution.outputs,
      reason: "本次候选仅部署到测试环境",
      acknowledgements: [
        {
          issue: "A",
          candidate: "candidate",
          decision: "accept_risk",
          reason: "不影响隔离数据",
        },
        {
          issue: "B",
          candidate: "candidate",
          decision: "accept_risk",
          reason: "只对测试团队可见",
        },
      ],
    },
  });
});

test("平台需求只预填目标项目的本地 Feature，确认前不提交", async ({ page }) => {
  const submitted = await creationFixture(page, {}, false);
  await page.getByText("从接入项目导入平台需求").click();
  const draft = {
    kind: "platform-feature/1",
    intake: "source",
    domain: "receiving",
    revision: 3,
    base: "abc123",
    destination: "feature-project",
    repository: "fixture/requirements",
    confirmation: "signature-123",
    items: [
      { id: "D06.pdf", title: "受控 PDF 读取", acceptance: "仅输出申请的页码" },
    ],
  };
  const text = page.getByLabel("平台 Feature 草案");
  await text.fill(
    JSON.stringify({ ...draft, destination: "different-project" }),
  );
  await page.getByRole("button", { name: "预填新 Feature" }).click();
  await expect(
    page.getByText(/请核对草案中的目标项目编号/).first(),
  ).toBeVisible();
  await text.fill(JSON.stringify(draft));
  await page.getByRole("button", { name: "预填新 Feature" }).click();
  const dialog = page.getByRole("dialog", { name: "创建 Feature" });
  await expect(dialog.getByLabel("初始需求", { exact: true })).toHaveValue(
    /D06.pdf/,
  );
  expect(submitted()).toBeUndefined();
  await dialog.getByRole("button", { name: "确认", exact: true }).click();
  await expect(dialog.getByRole("alert")).toContainText("已捕获创建请求");
  expect(submitted().data.initial_requirement).toContain("signature-123");
  expect(submitted().data.origin?.kind).not.toBe("delegated");
});
