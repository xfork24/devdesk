import { captureWorkbench } from "../support/execution-pages";
import { execFileSync, spawnSync } from "node:child_process";
import {
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { type Page } from "@playwright/test";
import { python } from "../support/artifacts";
import { expect, test, type Kernel } from "../support/kernel";

const root = fileURLToPath(new URL("../../../", import.meta.url));

/** A service nobody has written a page for: nested object, list of objects, a
 * field required by another, a directory, several files, a question. */
const survey = {
  id: "acme.survey.report",
  version: 1,
  title: "踏勘报告",
  description: "按点位和照片出一份踏勘报告。",
  handler: "acme.survey.report.process",
  modes: ["none", "interactive"],
  min_files: 1,
  max_files: 3,
  slo: [
    { metric: "completion_p95", mode: "none", target: 90, note: "不含排队" },
  ],
  examples: [
    {
      title: "一处点位",
      input: { site: { name: "北区" }, points: [{ label: "甲" }] },
    },
  ],
  input_schema: {
    type: "object",
    required: ["site", "points"],
    additionalProperties: false,
    properties: {
      site: {
        type: "object",
        required: ["name"],
        additionalProperties: false,
        properties: {
          name: { type: "string", minLength: 1 },
          floor: { type: "integer", minimum: 1 },
        },
      },
      points: {
        type: "array",
        minItems: 1,
        items: {
          type: "object",
          required: ["label"],
          additionalProperties: false,
          properties: {
            label: { type: "string", minLength: 1 },
            depth: { type: "number", minimum: 0 },
          },
        },
      },
      archive: { type: "boolean" },
      output_dir: { type: "string", minLength: 1 },
    },
    if: { properties: { archive: { const: true } }, required: ["archive"] },
    then: { required: ["output_dir"] },
  },
  output_schema: {
    type: "object",
    required: ["count"],
    additionalProperties: false,
    properties: { count: { type: "integer" }, remark: { type: "string" } },
  },
  interactions: [
    {
      role: "requester",
      actions: ["confirm"],
      answer_schema: {
        type: "object",
        required: ["remark"],
        additionalProperties: false,
        properties: { remark: { type: "string", minLength: 1 } },
      },
    },
  ],
  ui: {
    fields: {
      output_dir: { label: "归档目录", widget: "directory" },
      "points.depth": { label: "埋深" },
    },
  },
};

const handler = `
const remark = ({ receipt, state }) => receipt?.answer?.remark ?? state?.remark ?? "无";
function process(step) {
  const { mode, input, files, state } = step;
  if (!state && mode === "interactive")
    return { state: { phase: "asked" }, effect: { kind: "interaction", role: "requester", actions: ["confirm"],
      data: { question: "报告里要补充什么说明？" },
      schema: { type: "object", required: ["remark"], additionalProperties: false, properties: { remark: { type: "string", minLength: 1 } } } } };
  if (state?.phase !== "filed")
    return { state: { phase: "filed", remark: remark(step) }, effect: { kind: "file", name: "report.txt",
      content: JSON.stringify({ input, files: files.map((file) => file.name) }) } };
  return { state: null, effect: { kind: "complete", files: [step.receipt.file_id],
    result: { count: input.points.length, remark: state.remark } } };
}
export const handlers = { "acme.survey.report.process": process };
`;

test.use({
  offlineDocker: true,
  domainPackages: async ({ browserName }, use) => {
    const dir = mkdtempSync(resolve(tmpdir(), "survey-" + browserName + "-"));
    try {
      const sdk = (...args: string[]) =>
        execFileSync("node", [
          resolve(root, "sdk/domain/cli/devdesk-domain.mjs"),
          ...args,
        ]);
      const source = resolve(dir, "source");
      sdk("init", "acme.survey", source, "--layout", "v3");
      sdk("add-service", "report", source);
      const service = resolve(source, "services/report");
      writeFileSync(
        resolve(service, "service.json"),
        JSON.stringify(survey, null, 2),
      );
      writeFileSync(resolve(service, "src/handler.mjs"), handler);
      const archive = resolve(dir, "survey.zip");
      sdk("build", source, "--out", archive);
      const onboarding = resolve(dir, "onboarding.zip");
      execFileSync(python, [
        resolve(root, "plugins/domain-onboarding/build.py"),
        onboarding,
      ]);
      await use([archive, onboarding]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
});

const address = "/?view=services&service=acme.survey.report%401";
const tab = (page: Page, name: string) =>
  page
    .getByRole("tablist", { name: "服务页面" })
    .getByRole("tab", { name, exact: true });
const photo = (name: string) => ({
  name,
  mimeType: "text/plain",
  buffer: Buffer.from(name),
});

async function newProject(kernel: Kernel) {
  const domain_id = "acme.survey";
  const active = await kernel.rpc("query.domain.active", { domain_id });
  const project = await kernel.rpc("domain.project.create", {
    domain_id,
    epoch: active.result!.epoch,
    title: "踏勘项目",
    command_id: crypto.randomUUID(),
  });
  return String(project.result!.id);
}

test("分包列出全部服务，规范来自契约，内部服务只读，刷新后停在原处", async ({
  page,
}) => {
  await page.goto("/");
  await page
    .getByRole("navigation", { name: "工作台导航" })
    .getByRole("button", { name: "领域服务", exact: true })
    .click();
  const list = page.getByRole("navigation", { name: "领域服务目录" });
  await expect(list.getByRole("region")).toHaveCount(2);
  await list.getByRole("button", { name: "踏勘报告" }).click();
  await expect(page).toHaveURL(/service=acme\.survey\.report%401/);

  const detail = page.getByRole("region", { name: "服务详情" });
  await expect(detail).toContainText("按点位和照片出一份踏勘报告。");
  const inputs = detail.getByRole("table", { name: "输入字段" });
  await expect(
    inputs.getByRole("row", { name: /^points\[\]\.label/ }),
  ).toContainText("是");
  await expect(inputs.getByRole("row", { name: /^output_dir/ })).toContainText(
    "视条件",
  );
  await expect(
    inputs.getByRole("row", { name: /^points\[\]\.depth/ }),
  ).toContainText("埋深");
  await expect(detail.getByRole("table", { name: "输出字段" })).toContainText(
    "count",
  );
  await expect(detail.getByRole("table", { name: "交互协议" })).toContainText(
    "remark",
  );
  const promised = detail
    .getByRole("table", { name: "服务水平" })
    .getByRole("row", { name: /^直接交付 完成耗时 P95/ });
  await expect(promised).toContainText("1 分 30 秒");
  await expect(promised).toContainText("暂无数据");
  await expect(
    detail
      .getByRole("table", { name: "服务水平" })
      .getByRole("row", { name: /^直接交付 成功率/ }),
  ).toContainText("未声明");

  await tab(page, "调用").click();
  await expect(detail).toContainText("这个领域还没有项目");
  await page.reload();
  await expect(tab(page, "调用")).toHaveAttribute("aria-selected", "true");
  await expect(
    page.getByRole("heading", { name: "踏勘报告", level: 2 }),
  ).toBeVisible();

  await captureWorkbench(page, "domain-services");
  await list.getByText(/^内部服务/).click();
  await list.getByRole("button", { name: /business-clarification@/ }).click();
  await expect(detail).toContainText("内部服务，只供其他服务调用");
  // Nobody calls it from here, but a stopped request can be resumed.
  await expect(tab(page, "调用")).toHaveCount(0);
  await expect(tab(page, "请求记录")).toBeVisible();
  await expect(detail.getByRole("table", { name: "输入字段" })).toBeVisible();

  await list.getByRole("searchbox").fill("点位");
  await expect(list.getByRole("button")).toHaveCount(1);
});

test("没有为它写过页面的服务，可以新建项目、填写、交互作答并下载", async ({
  page,
}) => {
  await page.goto(address + "&tab=call");
  await page.getByLabel("项目名称").fill("首个项目");
  await page.getByRole("button", { name: "新建", exact: true }).click();
  await page.getByRole("button", { name: "填入“一处点位”" }).click();
  await expect(page.locator('[name="input:site.name"]')).toHaveValue("北区");
  await page.locator('[name="input:site.floor"]').fill("3");
  await page.getByRole("button", { name: /^添加/ }).click();
  await page.locator('[name="input:points.1.label"]').fill("乙");
  await page.locator('[name="input:archive"]').selectOption({ label: "是" });
  await page
    .getByLabel("选择文件")
    .setInputFiles([photo("a.txt"), photo("b.txt")]);
  await page.locator('[name="mode"]').selectOption("interactive");
  const submit = page.getByRole("button", { name: "提交", exact: true });
  await submit.click();
  // Required only because the archive was asked for.
  await expect(page.getByRole("alert")).toContainText("output_dir");
  await page.getByLabel("归档目录").fill("/srv/archive");

  // The specification can be read again without losing the form.
  await tab(page, "技术规范").click();
  await tab(page, "调用").click();
  await expect(page.getByLabel("归档目录")).toHaveValue("/srv/archive");
  await submit.click();

  await expect(tab(page, "请求记录")).toHaveAttribute("aria-selected", "true");
  const row = page.getByRole("article");
  await expect(row).toContainText("报告里要补充什么说明？", { timeout: 20000 });
  await row.getByRole("textbox").fill("雨天复测");
  await row.getByRole("button", { name: "确认" }).click();
  await expect(row).toContainText("已交付", { timeout: 20000 });
  await expect(row).toContainText("雨天复测");
  const pending = page.waitForEvent("download");
  await row.getByRole("button", { name: /^下载 .*report\.txt/ }).click();
  const report = JSON.parse(
    readFileSync((await (await pending).path())!, "utf8"),
  );
  expect(report).toEqual({
    input: {
      site: { name: "北区", floor: 3 },
      points: [{ label: "甲" }, { label: "乙" }],
      archive: true,
      output_dir: "/srv/archive",
    },
    files: ["a.txt", "b.txt"],
  });
});

test("页面给出的 Python 脚本能对 Host 跑通，并把交付写进 --out 目录", async ({
  page,
  kernel,
}, info) => {
  const project_id = await newProject(kernel);
  const scope = { project_id, service: survey.id, version: 1 };
  expect((await kernel.rpc("service.publish", scope)).error).toBeUndefined();
  const grant = await kernel.rpc("service.grant", {
    ...scope,
    subject: "script",
    source: "tests",
    role: "requester",
  });
  // The package's only project is chosen without asking.
  await page.goto(address + "&tab=call");
  await page.getByRole("button", { name: "填入“一处点位”" }).click();
  const code = page.getByRole("region", { name: "代码示例" }).locator("pre");
  await expect(code).toContainText("北区");
  const script = info.outputPath("call_service.py");
  writeFileSync(script, (await code.textContent())!);
  const picture = info.outputPath("one.txt");
  writeFileSync(picture, "one");
  const run = (...extra: string[]) =>
    spawnSync(
      python,
      [script, picture, "--out", info.outputPath("out"), ...extra],
      {
        encoding: "utf8",
        timeout: 40000,
        input: 'confirm\n{"remark": "脚本作答"}\n',
        env: {
          ...process.env,
          DEVDESK_SERVICE_TOKEN: String(grant.result!.token),
        },
      },
    );
  const silent = run();
  expect(silent.stderr).toBe("");
  expect(silent.stdout).toContain('"count": 1');
  expect(readdirSync(info.outputPath("out"))).toEqual(["report.txt"]);
  const asked = run("--interactive");
  expect(asked.stderr).toBe("");
  expect(asked.stdout).toContain("脚本作答");
});
