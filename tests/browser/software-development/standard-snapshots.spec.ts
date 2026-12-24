import { operationCall } from "../support/service-operation";
import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures";
import { workbenchCall, domainDefaults, domainEpoch } from "../support/domain";
import { execFileSync } from "node:child_process";
import {
  cpSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { useMockCodexCatalog } from "../support/model-catalog";
useMockCodexCatalog();

async function rpc(page: Page, method: string, params: any = {}) {
  const response = await page.request.post("/rpc", {
    data: await workbenchCall(page, method, params),
  });
  const value = await response.json();
  expect(value.error, JSON.stringify(value)).toBeUndefined();
  return value.result;
}
async function setup(page: Page) {
  await page.goto("/?domain=software-development");
  if (
    (await page.request.get("/capabilities").then((r) => r.json()))
      .setup_required
  ) {
    await page
      .getByLabel("数据目录")
      .fill(mkdtempSync(join(tmpdir(), "devdesk-standard-web-")));
    await page.getByRole("button", { name: "初始化 / 打开数据集" }).click();
    await expect(page.getByLabel("数据目录")).toHaveCount(0);
  }
  await expect(
    page.getByRole("button", { name: "流程与规范", exact: true }),
  ).toBeVisible();
}
async function command(
  page: Page,
  method: string,
  project: string | undefined,
  target: string | undefined,
  revision: number | undefined,
  payload: any = {},
) {
  return rpc(page, method, {
    project_id: project,
    command_id: crypto.randomUUID(),
    target,
    expected_revision: revision,
    payload,
  });
}
async function publish(page: Page, document: any) {
  const draft = await command(
    page,
    "workflow.create",
    undefined,
    undefined,
    undefined,
    { name: "快照工作流程 " + crypto.randomUUID().slice(0, 6), document },
  );
  return command(page, "workflow.publish", undefined, draft.id, draft.revision);
}
async function fixtures(page: Page) {
  const spec = await command(
    page,
    "spec.create",
    undefined,
    undefined,
    undefined,
    {
      name: "浏览器材料规范",
      data: {
        schema_version: 3,
        body: "核对测试场景明确声明的字段、预期与真实来源。",
        checks: [
          {
            key: "fixture_record",
            name: "场景材料",
            instructions: "按当前输入核对字段和值，保留来源。",
          },
        ],
      },
    },
  );
  const create = async (type: string) =>
    (
      await command(
        page,
        "delivery_type.create",
        undefined,
        undefined,
        undefined,
        {
          spec_refs: [spec.id],
          name: `Standard browser ${type}`,
          data: { format: "json", content_schema: { type } },
        },
      )
    ).id;
  return {
    material: await create("object"),
    collection: await create("array"),
    spec: spec.id,
  };
}
async function child(page: Page, marker: string, material: string) {
  const spec = await command(
    page,
    "spec.create",
    undefined,
    undefined,
    undefined,
    {
      name: marker + " 规范",
      data: {
        schema_version: 3,
        body: `检查 ${marker} 的实际材料来源。`,
        checks: [],
      },
    },
  );
  const workflow = await publish(page, {
    schema_version: 6,
    stages: [{ key: "work", name: "材料处理" }],
    inputs: { item: { delivery_ref: material } },
    steps: [
      {
        key: "capture",
        name: "封存材料",
        stage: "work",
        spec_refs: [spec.id],
        executor: {
          type: "tool",
          tool_ref: "builtin-tool-materials-capture:2",
          arguments: {
            marker: { type: "constant", value: marker },
            item: { type: "source", source: { step: "$input", port: "item" } },
          },
        },
        outputs: { result: { delivery_ref: material } },
      },
      {
        key: "finish",
        name: "结束核对",
        stage: "work",
        dependencies: ["capture"],
        executor: { type: "control" },
      },
    ],
    outputs: { result: { step: "capture", port: "result" } },
  });
  return { ...workflow, spec: spec.id };
}

async function activateStandardsFixture(
  page: Page,
  packageBytes: (archive: Buffer) => Buffer,
  references: string[],
  parent: string,
) {
  const { records } = await rpc(page, "query.configuration_records", {
    refs: references,
  });
  const mapped = new Map<string, string>(
    references.map((reference, index) => [
      reference,
      `software-development.standard-fixture-${index + 1}:1`,
    ]),
  );
  const rewrite = (source: object) =>
    JSON.parse(
      JSON.stringify(source, (_key, value) =>
        typeof value === "string" ? (mapped.get(value) ?? value) : value,
      ),
    );
  const root = fileURLToPath(new URL("../../..", import.meta.url));
  const temporary = mkdtempSync(join(tmpdir(), "devdesk-standard-package-"));
  try {
    const directory = join(temporary, "software-development");
    cpSync(join(root, "plugins/software-development"), directory, {
      recursive: true,
      filter: (source) => basename(source) !== "web" || source.includes("/ui/"),
    });
    const read = (name: string) =>
      JSON.parse(readFileSync(join(directory, name), "utf8"));
    const write = (name: string, value: object) =>
      writeFileSync(join(directory, name), JSON.stringify(value, null, 2));
    const domain = read("domain.json");
    domain.version += "-standard-fixture";
    write("domain.json", domain);
    const manifest = read("catalog/manifest.json");
    const defaults = read("catalog/defaults.json");
    // This archive exercises Standard selection. Keep the default Agent
    // compositions so it stays within the domain package file budget.
    const selectedAgents = new Set(Object.values(defaults.role_agent_bindings));
    const selectedCapabilities = new Set([defaults.capability_ref]);
    const sourceRef = (source: { identity: string; revision: number }) =>
      `${source.identity}:${source.revision}`;
    const keepSelected = (files: string[], selected: Set<unknown>) =>
      files.filter((file) => {
        const entry = `catalog/${file}`;
        const source = read(entry);
        if (selected.has(sourceRef(source))) return true;
        rmSync(join(directory, entry));
        return false;
      });
    manifest.types.agent = keepSelected(manifest.types.agent, selectedAgents);
    for (const file of manifest.types.agent)
      selectedCapabilities.add(read(`catalog/${file}`).capability_ref);
    manifest.types.capability = keepSelected(
      manifest.types.capability,
      selectedCapabilities,
    );
    for (const row of records) {
      const identity = mapped.get(row.id)!.slice(0, -2);
      const file = `${identity}.json`;
      write(
        `catalog/${file}`,
        rewrite({
          type: row.type,
          identity,
          revision: 1,
          name: row.name,
          scope: "global",
          data: row.data,
          ...(row.spec_refs ? { spec_refs: row.spec_refs } : {}),
        }),
      );
      manifest.types[row.type].push(file);
    }
    write("catalog/manifest.json", manifest);
    const entities = read("entity-types/engineering.json");
    entities["software-development.feature:1"].workflows[mapped.get(parent)!] =
      {
        input: "feature",
        outputs: {},
      };
    write("entity-types/engineering.json", entities);
    const sdk = resolve(root, "sdk/domain");
    const cli = join(sdk, "cli/devdesk-domain.mjs");
    const asset = `${join(root, "target/web/software")}:ui/web`;
    const zip = join(temporary, "standard-fixture.zip");
    execFileSync(process.execPath, [
      cli,
      "check",
      directory,
      "--sdk",
      sdk,
      "--asset",
      asset,
      "--write",
    ]);
    execFileSync(process.execPath, [
      cli,
      "build",
      directory,
      "--sdk",
      sdk,
      "--asset",
      asset,
      "--out",
      zip,
    ]);
    const installed = await rpc(page, "domain.install", {
      archive: packageBytes(readFileSync(zip)).toString("base64"),
    });
    await rpc(page, "domain.activate", {
      digest: installed.digest,
      epoch: await domainEpoch(page),
    });
    await domainEpoch(page, true);
    await page.reload();
    return mapped;
  } finally {
    rmSync(temporary, { recursive: true, force: true });
  }
}
async function control(
  page: Page,
  method: string,
  project: string,
  instance: string,
  payload: any = {},
) {
  const view = await rpc(page, "query.workflow_instance", {
    project_id: project,
    id: instance,
  });
  return command(page, method, project, instance, view.record.revision, {
    plan_revision_id: view.runtime.active_plan_revision_id,
    ...payload,
  });
}
async function captureStep(
  page: Page,
  project: string,
  instance: string,
  step: string,
) {
  await control(page, "workflow.step.dispatch", project, instance, { step });
  await expect
    .poll(
      async () =>
        (
          await rpc(page, "query.workflow_instance", {
            project_id: project,
            id: instance,
          })
        ).runtime.steps.find((s: any) => s.step === step).status,
    )
    .toBe("awaiting_acceptance");
  const view = await rpc(page, "query.workflow_instance", {
    project_id: project,
    id: instance,
  });
  const execution = view.runtime.steps.find((s: any) => s.step === step);
  await control(page, "workflow.step.accept", project, instance, {
    step,
    execution_id: execution.id,
    input_digest: execution.input_digest,
    outputs: execution.outputs,
    reason: "核对实际材料工具回执",
  });
  return { view, execution };
}

test("项目可以读取领域包 Standard v8 的使用位置和比较结果", async ({
  page,
}) => {
  await setup(page);
  const defaults = await domainDefaults(page);
  const standard = defaults.standard_ref;
  const project = await command(
    page,
    "project.create",
    undefined,
    undefined,
    undefined,
    {
      title: "Packaged Standard usage",
      repository: "https://github.com/example/packaged-standard-usage",
    },
  );
  const response = page.waitForResponse((reply) => {
    const request = reply.request();
    if (!reply.url().endsWith("/rpc") || request.method() !== "POST")
      return false;
    const body = operationCall(request);
    return (
      body.method === "query.standard_usage" &&
      body.params.project_id === project.id
    );
  });
  await page.goto(
    `/?tab=workflows&config_tab=standard&standard_id=${encodeURIComponent(standard)}&project_id=${project.id}`,
  );
  await page
    .locator("summary")
    .filter({ hasText: "使用位置 · 当前 Standard：" })
    .click();
  expect(await (await response).json()).toMatchObject({
    result: { total: 0, records: [] },
  });
  const panel = page.getByRole("region", { name: "Standard 规范快照" });
  await expect(panel.getByLabel("查看 Standard", { exact: true })).toHaveValue(
    standard,
  );
  await expect(
    panel.getByText(/使用位置 · 当前 Standard：Engineering Standard/),
  ).toBeVisible();
  await expect(panel.getByRole("alert")).toHaveCount(0);
  const workspace = await rpc(page, "query.workspace", {
    project_id: project.id,
  });
  const adoption = await command(
    page,
    "project.configuration.update",
    project.id,
    project.id,
    workspace.active_project.revision,
    {
      standard_ref: standard,
      workflow_ref: defaults.workflow_ref,
      role_agent_bindings: defaults.role_agent_bindings,
    },
  );
  const usage = await rpc(page, "query.standard_usage", {
    id: standard,
    project_id: project.id,
  });
  expect(usage.records).toContainEqual(
    expect.objectContaining({ id: adoption.id }),
  );
  const diff = await rpc(page, "query.standard_diff", {
    before_ref: standard,
    before_project_id: project.id,
    after_ref: standard,
    after_project_id: project.id,
  });
  expect(diff).toMatchObject({ equal: true, changes: [] });
});

test("Standard 内容相同时，默认启动入口未声明或不同均显示规范定义相同", async ({
  page,
}, info) => {
  await setup(page);
  const defaults = await domainDefaults(page);
  const base = await rpc(page, "query.standard", { id: defaults.standard_ref });
  const alternative = (base.root_workflow_refs as string[]).find(
    (ref) => ref !== defaults.workflow_ref,
  );
  expect(alternative).toBeDefined();
  const copies = [];
  let previous = base.record;
  for (const entry of [null, alternative]) {
    const copy = await command(
      page,
      "standard.capture",
      undefined,
      previous.id,
      previous.revision,
      {
        name: "相同规范的入口元数据 " + crypto.randomUUID().slice(0, 6),
        root_workflow_refs: base.root_workflow_refs,
        default_workflow_ref: entry,
      },
    );
    expect(copy.default_workflow_ref ?? null).toBe(entry);
    copies.push(copy);
    previous = copy;
  }
  await page.getByRole("button", { name: "流程与规范", exact: true }).click();
  await page.getByRole("tab", { name: "Standard", exact: true }).click();
  const panel = page.getByRole("region", { name: "Standard 规范快照" });
  await panel.getByLabel("查看 Standard", { exact: true }).focus();
  await panel
    .getByLabel("查看 Standard", { exact: true })
    .selectOption(defaults.standard_ref);
  for (const copy of copies) {
    await panel.getByLabel("与另一个 Standard 比较", { exact: true }).focus();
    await panel
      .getByLabel("与另一个 Standard 比较", { exact: true })
      .selectOption(copy.id);
    await panel.getByRole("button", { name: "比较规范", exact: true }).click();
    await expect(panel.locator(".standard-diff")).toHaveText("规范定义相同");
  }
  const comparison = panel.getByRole("region", {
    name: "Standard 比较",
    exact: true,
  });
  const select = comparison.getByLabel("与另一个 Standard 比较", {
    exact: true,
  });
  const selectorBox = (await select.boundingBox())!;
  const buttonBox = (await comparison
    .getByRole("button", { name: "比较规范", exact: true })
    .boundingBox())!;
  expect(Math.abs(selectorBox.y - buttonBox.y)).toBeLessThan(2);
  expect(Math.abs(selectorBox.height - buttonBox.height)).toBeLessThan(2);
  const titleCenter = await select.locator("..").evaluate((label) => {
    const range = document.createRange();
    range.selectNodeContents(label.firstChild!);
    const rect = range.getBoundingClientRect();
    return rect.y + rect.height / 2;
  });
  expect(
    Math.abs(titleCenter - selectorBox.y - selectorBox.height / 2),
  ).toBeLessThan(2);
  const editor = (await panel
    .getByRole("region", { name: "生成 Standard 新版本", exact: true })
    .boundingBox())!;
  expect(selectorBox.y).toBeGreaterThan(editor.y + editor.height);
  const usage = panel
    .locator("summary")
    .filter({ hasText: "使用位置 · 当前 Standard：" });
  await expect(usage).toContainText(
    `${base.record.name} · v${base.record.version}`,
  );
  await comparison.screenshot({
    path: info.outputPath("standard-comparison-row.png"),
  });
  await panel.getByLabel("查看 Standard", { exact: true }).focus();
  await panel
    .getByLabel("查看 Standard", { exact: true })
    .selectOption(copies[0].id);
  await expect(usage).toContainText(
    `${copies[0].name} · v${copies[0].version}`,
  );
});

test("Standard 在配置项上替换版本并生成新修订，历史快照仍可查看", async ({
  page,
}, info) => {
  await setup(page);
  const { material } = await fixtures(page);
  const a = await child(page, "规范 A", material);
  const b = await child(page, "规范 B", material);
  const original = await command(
    page,
    "standard.capture",
    undefined,
    undefined,
    undefined,
    {
      name: "可替换的规范",
      root_workflow_refs: [a.id],
    },
  );
  await page.goto(
    `/?tab=workflows&config_tab=standard&standard_id=${encodeURIComponent(original.id)}`,
  );
  const panel = page.getByRole("region", { name: "Standard 规范快照" });
  await expect(
    panel.getByText("从 Workflow 生成快照", { exact: true }),
  ).toHaveCount(0);
  await expect(
    panel.getByRole("button", { name: "归档快照", exact: true }),
  ).toHaveCount(0);
  const baseline = await rpc(page, "query.standard", {
    id: original.id,
    limit: 1000,
  });
  const root = baseline.nodes.find((node: any) => node.reference === a.id);
  const source = panel.getByRole("region", {
    name: `${root.name} · ${a.id}`,
    exact: true,
  });
  await source.locator(":scope > details > summary").click();
  const rowAlignment = await source
    .locator(".standard-source-override > label")
    .evaluate((label) => {
      const title = label
        .querySelector(".configuration-field-title")!
        .getBoundingClientRect();
      const control = label.querySelector("select")!.getBoundingClientRect();
      return Math.abs(
        title.y + title.height / 2 - control.y - control.height / 2,
      );
    });
  expect(rowAlignment).toBeLessThan(2);
  await source.getByRole("combobox").selectOption(b.id);
  await panel.getByLabel("快照名称", { exact: true }).fill("替换后的规范");
  const save = panel.getByRole("button", { name: "生成新版本", exact: true });
  await expect(save).toBeDisabled();
  await panel.getByRole("button", { name: "预览替换", exact: true }).click();
  await expect(save).toBeEnabled();
  await expect(
    panel.locator(".standard-revision-save .standard-diff"),
  ).toContainText("规范变化");
  await page.screenshot({
    path: info.outputPath("standard-override-preview.png"),
    fullPage: true,
  });
  await save.click();
  const selected = panel.getByLabel("查看 Standard", { exact: true });
  await expect(selected).not.toHaveValue(original.id);
  const next = await rpc(page, "query.standard", {
    id: await selected.inputValue(),
    limit: 1000,
  });
  expect(next.record.version).toBe(2);
  expect(next.record.supersedes).toBe(original.id);
  expect(next.record.name).toBe("替换后的规范");
  expect(next.root_workflow_refs).toEqual([b.id]);
  expect(
    (await rpc(page, "query.standard", { id: original.id })).root_workflow_refs,
  ).toEqual([a.id]);
  await panel.getByLabel("与另一个 Standard 比较", { exact: true }).focus();
  await panel
    .getByLabel("与另一个 Standard 比较", { exact: true })
    .selectOption(original.id);
  await panel.getByRole("button", { name: "比较规范", exact: true }).click();
  await expect(panel.locator(".standard-compare .standard-diff")).toContainText(
    "规范变化",
  );
  await command(
    page,
    "standard.archive",
    undefined,
    next.record.id,
    next.record.revision,
    { archived: true },
  );
  await page.goto("/?tab=workflows&config_tab=standard");
  await expect(
    selected.locator(`option[value="${next.record.id}"]`),
  ).toHaveCount(0);
  await panel.getByLabel("显示历史与归档快照", { exact: true }).check();
  await expect(
    selected.locator(`option[value="${next.record.id}"]`),
  ).toHaveCount(1);
  await selected.selectOption(next.record.id);
  await expect(
    panel.getByText("此快照已归档，可查看历史内容或基于它生成新快照。"),
  ).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          document.documentElement.scrollWidth <=
          document.documentElement.clientWidth + 1,
      ),
    )
    .toBe(true);
  await page.screenshot({
    path: info.outputPath("standard-override-mobile.png"),
    fullPage: true,
  });
});

test("同一 Feature 的 Task 实际采用不同 Standard 且切换保留执行依据", async ({
  page,
  kernel,
}) => {
  await setup(page);
  const { material, collection, spec } = await fixtures(page);
  const first = await child(page, "A", material),
    second = await child(page, "B", material);
  const draft = await publish(page, {
    schema_version: 6,
    stages: [{ key: "work", name: "工作" }],
    inputs: { feature: { delivery_ref: material } },
    steps: [
      {
        key: "create",
        name: "创建两项工作",
        stage: "work",
        executor: {
          type: "tool",
          tool_ref: "builtin-tool-entities-create:1",
          arguments: {
            type_ref: {
              type: "constant",
              value: "software-development.task:1",
            },
            relations: { type: "constant", value: { feature: ["$owner"] } },
            items: {
              type: "constant",
              value: [
                {
                  key: "a",
                  title: "Task A",
                  instructions: "按当前规范处理材料",
                  dependencies: [],
                  scope: "封存 A 材料",
                },
                {
                  key: "b",
                  title: "Task B",
                  instructions: "按当前规范处理材料",
                  dependencies: [],
                  scope: "封存 B 材料",
                },
              ],
            },
          },
        },
        outputs: { result: { delivery_ref: material } },
      },
      {
        key: "call",
        name: "逐工作采用规范",
        stage: "work",
        dependencies: ["create"],
        executor: {
          type: "workflow",
          workflow_ref: first.id,
          work_binding: { input: "item", pointer: "/work_ref" },
          foreach: {
            source: { step: "create", port: "result", pointer: "/created" },
            item_input: "item",
            max_concurrency: 2,
            min_items: 2,
          },
        },
        outputs: { result: { delivery_ref: collection } },
      },
    ],
  });
  const mapped = await activateStandardsFixture(
    page,
    kernel.packageBytes,
    [
      spec,
      material,
      collection,
      first.spec,
      second.spec,
      first.id,
      second.id,
      draft.id,
    ],
    draft.id,
  );
  const parent = mapped.get(draft.id)!;
  const a = mapped.get(first.id)!;
  const b = mapped.get(second.id)!;
  const sa = await command(
    page,
    "standard.capture",
    undefined,
    undefined,
    undefined,
    {
      name: "共同规范 A",
      root_workflow_refs: [parent, a],
      default_workflow_ref: parent,
    },
  );
  const sb = await command(
    page,
    "standard.capture",
    undefined,
    undefined,
    undefined,
    { name: "材料规范 B", root_workflow_refs: [b] },
  );
  const project = await command(
    page,
    "project.create",
    undefined,
    undefined,
    undefined,
    { title: "Standard 浏览器验收" },
  );
  const workspace = await rpc(page, "query.workspace", {
    project_id: project.id,
  });
  const projectSelection = await command(
    page,
    "project.configuration.update",
    project.id,
    project.id,
    workspace.active_project.revision,
    {
      workflow_ref: parent,
      standard_ref: sa.id,
      role_agent_bindings: {},
      orchestration: { mode: "manual" },
    },
  );
  const active = await rpc(page, "query.domain.active", {});
  const featureId = crypto.randomUUID();
  const feature = await rpc(page, "domain.entity.put", {
    epoch: active.epoch,
    project_id: project.id,
    entity_id: featureId,
    type_ref: "software-development.feature:1",
    command_id: crypto.randomUUID(),
    expected_revision: 0,
    data: { title: "两项工作分别采用规范" },
    relations: {},
  });
  const started = await rpc(page, "domain.workflow.start", {
    epoch: active.epoch,
    project_id: project.id,
    entity_id: feature.id,
    expected_revision: feature.revision,
    workflow_ref: parent,
    command_id: crypto.randomUUID(),
    mode: "manual",
    inputs: {},
  });
  let root = await rpc(page, "query.workflow_instance", {
    project_id: project.id,
    id: started.execution_id,
  });
  await captureStep(page, project.id, root.record.id, "create");
  const tasks = await rpc(page, "query.domain.entities", {
    epoch: active.epoch,
    project_id: project.id,
    types: ["software-development.task:1"],
  });
  const tb = tasks.records.find((task: any) => task.data.title === "Task B");
  expect(tb.relations.feature).toEqual([feature.id]);
  await page.goto(
    `/?tab=execution&detail=manager&project_id=${project.id}&feature_id=${feature.id}`,
  );
  await expect(
    page.getByRole("region", { name: "团队主管协作", exact: true }),
  ).toBeVisible();
  const card = page
    .locator(".sd-task-grid article")
    .filter({ has: page.getByText("Task B", { exact: true }) });
  await page.getByText("待启动任务的规范配置", { exact: true }).click();
  await card.getByRole("button", { name: "采用的规范", exact: true }).click();
  await expect(
    card.getByRole("button", { name: "保存采用的规范", exact: true }),
  ).toHaveCount(0);
  await expect(
    card.getByLabel("采用 Standard", { exact: true }),
  ).toBeDisabled();
  await command(
    page,
    "work.configuration.update",
    project.id,
    tb.id,
    tb.revision,
    {
      standard_ref: sb.id,
      workflow_ref: b,
      role_agent_bindings: {},
    },
  );
  await expect
    .poll(
      async () =>
        (
          await rpc(page, "query.work_configuration", {
            project_id: project.id,
            owner_id: tb.id,
          })
        ).configuration.data.standard_ref,
    )
    .toBe(sb.id);
  await control(page, "workflow.step.dispatch", project.id, root.record.id, {
    step: "call",
  });
  await expect
    .poll(
      async () =>
        (
          await rpc(page, "query.workflow_instance", {
            project_id: project.id,
            id: started.execution_id,
          })
        ).children.length,
    )
    .toBe(2);
  root = await rpc(page, "query.workflow_instance", {
    project_id: project.id,
    id: started.execution_id,
  });
  const childB = root.children.find((r: any) => r.data.owner_id === tb.id);
  const old = await captureStep(page, project.id, childB.id, "capture");
  expect(old.view.runtime.plan.standard_ref).toBe(sb.id);
  const oldPlan = old.view.runtime.active_plan_revision_id;
  const oldOutput = old.view.outputs[old.execution.outputs.result];
  expect(oldOutput.value.inputs.marker).toBe("B");
  const entitiesAfterReload = page.waitForResponse((response) => {
    if (!response.url().endsWith("/rpc")) return false;
    const request = operationCall(response.request());
    return (
      request?.method === "query.domain.entities" &&
      request.params.project_id === project.id
    );
  });
  await page.reload();
  const listing = await (await entitiesAfterReload).json();
  expect(listing.error, JSON.stringify(listing)).toBeUndefined();
  expect(listing.result.records.map((row: any) => row.id)).toContain(
    feature.id,
  );
  const task = await rpc(page, "query.domain.entity", {
    epoch: await domainEpoch(page),
    project_id: project.id,
    entity_id: tb.id,
  });
  expect(task.revision).toBe(tb.revision + 1);
  await expect(page.locator(".sd-task-grid article")).toHaveCount(0);
  const updatedCard = page.locator(
    `.sd-manager-child-flow[data-instance-id="${childB.id}"]`,
  );
  await updatedCard
    .getByRole("button", { name: "采用的规范", exact: true })
    .click();
  await expect(
    updatedCard.getByText("与其他工作比较规范", { exact: true }),
  ).toHaveCount(0);
  await expect(updatedCard.getByText(/规范采用历史/)).toHaveCount(0);
  await updatedCard
    .getByLabel("采用 Standard", { exact: true })
    .selectOption(sa.id);
  await updatedCard.getByLabel("采用的入口 Workflow", { exact: true }).focus();
  await updatedCard
    .getByLabel("采用的入口 Workflow", { exact: true })
    .selectOption(a);
  await updatedCard
    .getByLabel("规范切换原因", { exact: true })
    .fill("本次修改显式采用 A 规范，保留 B 的原始依据");
  await updatedCard
    .getByRole("button", { name: "预演规范切换", exact: true })
    .click();
  await expect(
    updatedCard.getByRole("button", { name: "应用规范切换", exact: true }),
  ).toBeVisible();
  await updatedCard
    .getByRole("button", { name: "应用规范切换", exact: true })
    .click();
  await expect
    .poll(
      async () =>
        (
          await rpc(page, "query.workflow_instance", {
            project_id: project.id,
            id: childB.id,
          })
        ).runtime.plan.standard_ref,
    )
    .toBe(sa.id);
  const history = await rpc(page, "query.work_configuration", {
    project_id: project.id,
    owner_id: tb.id,
  });
  expect(
    history.history.find((r: any) => r.id === oldPlan).data.standard_ref,
  ).toBe(sb.id);
  const output = await rpc(page, "workflow.outputs.read", {
    project_id: project.id,
    id: childB.id,
    ids: [old.execution.outputs.result],
  });
  expect(JSON.stringify(output)).toContain('"marker":"B"');
  root = await rpc(page, "query.workflow_instance", {
    project_id: project.id,
    id: root.record.id,
  });
  expect(root.runtime.plan.standard_ref).toBe(
    projectSelection.data.standard_ref,
  );
});
