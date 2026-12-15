import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { resolve } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { expect, test } from "../support/kernel";

const repo = fileURLToPath(new URL("../../../", import.meta.url));
let files: string;
test.use({
  forceDomainIframe: true,
  offlineDocker: true,
  domainPackages: async ({ browserName }, use) => {
    const inputs = mkdtempSync(
      resolve(tmpdir(), `devdesk-intake-${browserName}-`),
    );
    try {
      const archive = resolve(inputs, "domain-onboarding.zip");
      files = resolve(inputs, "public");
      const python =
        process.env.DEVDESK_PYTHON || resolve(repo, ".venv/bin/python");
      execFileSync(python, [
        resolve(repo, "plugins/domain-onboarding/build.py"),
        archive,
      ]);
      execFileSync(python, [
        resolve(repo, "scripts/dev/report_samples.py"),
        "--out",
        inputs,
      ]);
      // Preserve the worksheet cells and exceed the old 512 KiB text ceiling.
      execFileSync(python, [
        "-c",
        `
import io, pathlib, sys, zipfile
path = pathlib.Path(sys.argv[1])
with zipfile.ZipFile(io.BytesIO(path.read_bytes())) as source, zipfile.ZipFile(path,"w") as out:
    for name in source.namelist():
        data = source.read(name)
        if name == "xl/worksheets/sheet1.xml":
            data += b"<!--" + b" " * (1024 * 1024) + b"-->"
        out.writestr(name,data)
`,
        resolve(files, "工程量.xlsx"),
      ]);
      await use([archive]);
    } finally {
      rmSync(inputs, { recursive: true, force: true });
    }
  },
});

test("接入页在隔离环境处理工作簿并进入业务讨论", async ({ page }) => {
  const failures: string[] = [];
  let advertised: string[] = [];
  page.on("pageerror", (e) => failures.push(e.message));
  page.on("dialog", (d) => void d.accept());
  page.on("response", async (res) => {
    const req = res.request();
    if (req.method() !== "POST" || new URL(req.url()).pathname !== "/rpc")
      return;
    const json = await res.json().catch(() => null);
    if (
      req.postDataJSON().method === "query.domain.sandbox" &&
      json?.result?.methods
    )
      advertised = json.result.methods;
    if (
      json?.error &&
      json.error.data?.code !== "operator_confirmation_required"
    )
      failures.push(req.postDataJSON().method + " " + json.error.message);
  });
  await page.goto("/?domain=domain-onboarding");
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await frame.getByLabel("项目名称").fill("建筑施工");
  await frame.getByRole("button", { name: "新建接入项目" }).click();
  await frame.getByLabel("事项名称").fill("施工日报");
  const sample = JSON.parse(
    readFileSync(resolve(files, "expected.json"), "utf8"),
  );
  await frame.getByLabel("接入目标").selectOption("report");
  await frame.getByLabel("示例业务日").fill(sample.day);
  await frame
    .getByLabel("平时怎么做")
    .fill(readFileSync(resolve(files, "说明.txt"), "utf8"));
  for (const [label, name] of [
    ["第一份输入", "工程量.xlsx"],
    ["第二份输入", "人工.xlsx"],
    ["空白模板", "空模板.xlsx"],
  ]) {
    await frame.getByLabel(label).setInputFiles(resolve(files, name));
    await expect(
      frame.getByRole("button", { name: "下载 " + name }),
    ).toBeVisible();
  }
  await frame.getByRole("button", { name: "检查材料" }).click();
  await frame.getByText("查看识别的内容和位置").click();
  await expect(frame.locator("pre")).toContainText("工程量.xlsx");
  await frame
    .getByLabel("成品样例、图片和说明")
    .setInputFiles(resolve(files, "口径示例.png"));
  await frame.getByRole("button", { name: "预览", exact: true }).click();
  const image = frame.getByRole("img", { name: "口径示例.png" });
  await expect(image).toBeVisible();
  await image.scrollIntoViewIfNeeded();
  const box = (await image.boundingBox())!;
  await page.mouse.move(box.x + 2, box.y + 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.up();
  await expect(frame.getByText(/原图区域 \(/)).toBeVisible();
  await frame.getByRole("button", { name: "提交给业务分析师" }).click();
  await expect(frame.getByRole("button", { name: "业务讨论" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await expect(frame.getByRole("heading", { name: "施工日报" })).toBeVisible();
  await frame.getByRole("button", { name: "业务说明与样例" }).click();
  await expect(
    frame.getByRole("button", { name: "下载 工程量.xlsx" }),
  ).toBeVisible();
  await expect(frame.getByText(/请核对图片区域/)).toBeVisible();
  const original = readFileSync(resolve(files, "工程量.xlsx"));
  expect(original.byteLength).toBeGreaterThan(1024 * 1024);
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    frame.getByRole("button", { name: "下载 工程量.xlsx" }).click(),
  ]);
  expect(readFileSync(await download.path()).equals(original)).toBe(true);
  await frame.getByRole("button", { name: "开发与验收" }).click();
  await frame.getByText("跨项目委托与待办").click();
  // This tab is scoped to one onboarding root. Project-level reception is
  // exercised separately in materials.spec.ts on the software project.
  await expect(
    frame.getByRole("heading", { name: "发出的委托（0）" }),
  ).toBeVisible();
  await expect(frame.getByText(/^接单入口（/)).toHaveCount(0);
  await expect(frame.getByText(/^收到的委托（/)).toHaveCount(0);
  await frame.getByRole("button", { name: "团队改进" }).click();
  await expect(frame.getByRole("heading", { name: "角色讨论" })).toBeVisible();
  await expect(frame.getByLabel("讨论角色")).toBeEnabled();
  await expect(frame.getByLabel("Agent", { exact: true })).toBeEnabled();
  await expect(
    frame.getByRole("region", { name: "团队改进队列" }),
  ).toBeVisible();
  const improvement = frame.getByRole("region", { name: "项目改进" });
  const left = async (locator: typeof improvement) =>
    (await locator.boundingBox())!.x;
  const edge = await left(frame.getByText("角色经验", { exact: true }));
  for (const label of [
    "项目改进",
    "跨项目经验与新策略默认值",
    "团队改进队列",
    "当前没有改进请求",
    "项目策略 · default",
    "选择或创建策略",
    "配置改进策略",
  ]) {
    const control = improvement.getByText(label, { exact: true });
    await expect(control).toBeVisible();
    expect(Math.abs((await left(control)) - edge), label).toBeLessThanOrEqual(
      1,
    );
  }
  await improvement.getByText("配置改进策略", { exact: true }).click();
  await improvement.getByLabel(/使用内核的流程参数提案/).check();
  const paired = improvement.getByLabel("配对评价与独立评审");
  await expect(paired).toBeChecked();
  await expect(paired).toBeDisabled();
  await expect(improvement.getByLabel("提案流程修订")).toHaveCount(0);
  await expect(improvement.getByLabel("只读评审流程修订")).toHaveCount(0);
  await expect(frame.getByLabel("讨论角色")).toHaveValue(
    "domain-onboarding.role.analyst",
  );
  await expect(frame.getByLabel("Agent", { exact: true })).toHaveValue(
    /^domain-onboarding\.agent\.role\.analyst:\d+$/,
  );
  await expect(
    frame.getByRole("button", { name: "开始 / 续用讨论" }),
  ).toBeEnabled();
  expect(advertised).toEqual(
    expect.arrayContaining([
      "session.open",
      "conversation.send",
      "interaction.answer",
      "session.delete",
      "workflow.improvement.configure",
      "workflow.improvement.decide",
      "workflow.improvement.experience",
      "workflow.improvement.rollback",
    ]),
  );
  await expect(frame.getByRole("alert")).toHaveCount(0);
  await frame.getByRole("button", { name: "业务说明与样例" }).click();
  await expect(
    frame.getByText("分析师提交业务说明后，可在此核对依据和试算。"),
  ).toBeVisible();
  await page.reload();
  await frame.getByRole("button", { name: "继续办理" }).click();
  await expect(frame.getByRole("button", { name: "业务讨论" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await expect(frame.getByRole("region", { name: "全自动规划" })).toBeVisible();
  // Selecting the report entry must leave the project default intact.
  await frame.getByRole("button", { name: "我的接入" }).click();
  await frame.getByLabel("事项名称").fill("第二项业务");
  await frame.getByLabel("平时怎么做").fill("先讨论业务边界，稍后提供附件。");
  await frame.getByRole("button", { name: "提交给业务分析师" }).click();
  await expect(
    frame.getByRole("heading", { name: "第二项业务" }),
  ).toBeVisible();
  await expect(
    frame.getByRole("button", { name: "领域包定义", exact: true }),
  ).toBeEnabled();
  await expect(frame.getByRole("button", { name: "开发与验收" })).toHaveCount(
    0,
  );
  expect(failures).toEqual([]);
});

test.describe("接入工作台", () => {
  // Optional session setup requires a pre-authenticated isolated runtime.
  // Workflow start tests always run offline and cannot dispatch a model.
  test.use({ offlineDocker: process.env.DEVDESK_INTAKE_SESSION !== "1" });
  test("接入包在项目创建前后提供侧栏目录与包内分析师", async ({
    page,
    offlineDocker,
  }) => {
    page.on("dialog", (dialog) => void dialog.accept());
    const errors: string[] = [];
    page.on("pageerror", (e) => errors.push(e.message));
    page.on("response", async (res) => {
      if (new URL(res.url()).pathname !== "/rpc") return;
      const json = await res.json().catch(() => null);
      if (
        json?.error &&
        json.error.data?.code !== "operator_confirmation_required"
      )
        errors.push(
          res.request().postDataJSON().method + " " + json.error.message,
        );
    });
    await page.goto("/?domain=domain-onboarding");
    const frame = page.frameLocator("iframe.domain-sandbox-frame");
    const nav = page.getByRole("navigation", { name: "领域接入导航" });
    const section = async (name: string) =>
      nav.getByRole("button", { name, exact: true }).click();
    const tab = async (name: string) =>
      frame.getByRole("tab", { name, exact: true }).click();
    const shot = async (name: string) => {
      if (process.env.DEVDESK_CAPTURE_INTAKE)
        await page.screenshot({
          path: resolve(repo, "target/intake-review/" + name + ".png"),
        });
    };
    const title = frame.getByLabel("项目名称");
    await title.fill("现场作业记录");
    const button = frame.getByRole("button", { name: "新建接入项目" });
    const inputBox = (await title.boundingBox())!;
    const buttonBox = (await button.boundingBox())!;
    expect(Math.abs(inputBox.y - buttonBox.y)).toBeLessThan(1);
    expect(inputBox.height).toBe(buttonBox.height);
    await shot("project");
    await section("角色与代理");
    await tab("Role");
    await expect(
      frame.getByText("领域业务分析师", { exact: true }).first(),
    ).toBeVisible();
    for (const name of ["Agent", "Capability"]) {
      await tab(name);
      await frame.getByRole("button", { name: /^领域业务分析师 v2/ }).click();
    }
    await expect(
      frame.locator(
        'select option:checked[value="domain-onboarding.skill.analyst:2"]',
      ),
    ).toHaveCount(1);
    await expect(
      frame.locator(
        'select option:checked[value="domain-onboarding.spec.analysis:1"]',
      ),
    ).toHaveCount(1);
    await expect(
      frame.locator(
        'select option:checked[value="builtin-tool-material-process:1"]',
      ),
    ).toHaveCount(1);
    await expect(
      frame
        .getByRole("group", { name: "自我改进" })
        .getByRole("checkbox", { name: "Skill" }),
    ).toBeChecked();
    await shot("analyst");
    await section("流程与规范");
    await expect(
      frame.getByRole("button", { name: /^业务梳理与领域包定义/ }),
    ).toBeVisible();
    await shot("flows");
    for (const name of ["Standard", "Delivery", "Spec"]) await tab(name);
    await section("基础组件");
    for (const name of ["Model", "Harness", "Sandbox"]) {
      await tab(name);
      await expect(
        frame.locator(".configuration-list button:has(strong)").first(),
      ).toBeVisible();
    }
    await tab("Internal Tools");
    await tab("Skills");
    await expect(
      frame.getByText("业务访谈与需求澄清", { exact: true }).first(),
    ).toBeVisible();
    await section("领域接入");
    await title.fill("现场作业记录");
    await button.click();
    await expect(frame.getByLabel("事项名称")).toBeVisible();
    const matter = (await frame.getByLabel("事项名称").boundingBox())!;
    const goal = (await frame.getByLabel("接入目标").boundingBox())!;
    expect(matter.y).toBe(goal.y);
    expect(matter.height).toBe(goal.height);
    expect(Math.abs(matter.width - goal.width)).toBeLessThan(1);
    await shot("intake");
    await frame.getByText("领域包会定义什么？").click();
    await expect(frame.getByText(/谁核对模糊数字/)).toBeVisible();
    await section("项目设置");
    await expect(
      frame.getByRole("heading", { name: "项目设置" }),
    ).toBeVisible();
    await expect(
      nav.getByRole("button", { name: /项目管理|需求与改进/ }),
    ).toHaveCount(0);
    await section("执行与交付");
    await expect(frame.getByLabel("项目工作")).toBeVisible();
    await section("角色讨论");
    await expect(frame.getByLabel("讨论角色")).toHaveValue(
      "domain-onboarding.role.analyst",
    );
    await expect(frame.getByLabel("Agent", { exact: true })).toHaveValue(
      "domain-onboarding.agent.role.analyst:2",
    );
    await expect(frame.getByText(/业务访谈与需求澄清/).first()).toBeVisible();
    await shot("discussion");
    if (!offlineDocker) {
      await frame.getByRole("button", { name: "开始 / 续用讨论" }).click();
      await expect(frame.getByLabel("讨论会话")).not.toHaveValue("");
      await expect(frame.getByLabel("添加讨论材料")).toHaveAttribute(
        "multiple",
        "",
      );
    }
    await frame.getByRole("link", { name: "查看 业务访谈与需求澄清" }).click();
    await expect(
      frame.getByRole("tab", { name: "Skills", exact: true }),
    ).toHaveAttribute("aria-selected", "true");
    await expect(
      frame.getByText("业务访谈与需求澄清", { exact: true }).first(),
    ).toBeVisible();
    expect(errors).toEqual([]);
  });
});

test("通用接入支持多批异构材料、清单回读和窄屏换行", async ({ page }) => {
  page.on("dialog", (d) => void d.accept());
  await page.goto("/?domain=domain-onboarding");
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await page.setViewportSize({ width: 390, height: 844 });
  await frame.getByLabel("项目名称").fill("打桩");
  const fits = async () =>
    expect(
      await frame
        .locator(".intake-page")
        .evaluate((el) => el.scrollWidth - el.clientWidth),
    ).toBeLessThanOrEqual(1);
  await fits();
  await frame.getByRole("button", { name: "新建接入项目" }).click();
  await frame.getByLabel("事项名称").fill("打桩报告");
  await frame
    .getByLabel("平时怎么做")
    .fill("整理手写数据为文本报告，请核对日期和异常。");
  await expect(frame.getByLabel("示例业务日")).toHaveCount(0);
  const picker = frame.getByLabel("业务材料（可选）", { exact: true });
  const raw = Buffer.from([255, 0, 4, 9, 21]);
  await picker.setInputFiles([
    { name: "现场.dwg", mimeType: "application/octet-stream", buffer: raw },
  ]);
  await expect(frame.getByText("已添加 1 份材料")).toBeVisible();
  await frame
    .getByRole("button", { name: "下载 现场.dwg" })
    .scrollIntoViewIfNeeded();
  await fits();
  if (process.env.DEVDESK_CAPTURE_INTAKE)
    await page.screenshot({
      path: resolve(repo, "target/intake-review/narrow.png"),
    });
  await page.setViewportSize({ width: 1440, height: 1000 });
  await picker.setInputFiles(
    Array.from({ length: 35 }, (_, i) => ({
      name: "现场" + i + ".log",
      mimeType: "text/plain",
      buffer: Buffer.from("记录" + i),
    })),
  );
  await expect(frame.getByText("已添加 36 份材料")).toBeVisible({
    timeout: 30000,
  });
  await picker.setInputFiles(resolve(files, "口径示例.png"));
  await expect(frame.getByText("已添加 37 份材料")).toBeVisible();
  if (process.env.DEVDESK_CAPTURE_INTAKE)
    await page.screenshot({
      path: resolve(repo, "target/intake-review/many.png"),
    });
  await frame.getByRole("button", { name: "移除" }).nth(2).click();
  await expect(frame.getByText("已添加 36 份材料")).toBeVisible();
  await frame.getByRole("button", { name: "检查材料" }).click();
  await frame.getByText("查看识别的内容和位置").click();
  await expect(frame.getByText(/已检查 36 份材料/)).toBeVisible();
  await expect(frame.locator("pre")).toContainText("仅保存原件");
  await expect(frame.locator("pre")).toContainText("记录34");
  await frame.getByRole("button", { name: "提交给业务分析师" }).click();
  await expect(frame.getByRole("heading", { name: "打桩报告" })).toBeVisible();
  // An older execution of the same matter can appear further down the list.
  let latest = "";
  await page.route("**/rpc", async (route) => {
    const request = route.request().postDataJSON();
    if (request.method !== "query.domain.entities") return route.continue();
    const response = await route.fetch();
    const json = await response.json();
    const records = json.result.records;
    const link = records.find(
      (r: { type_ref: string }) =>
        r.type_ref === "domain-onboarding.tracking:1",
    );
    if (link) {
      latest = link.data.execution;
      records.push({
        ...link,
        id: "previous",
        creation_order: link.creation_order - 1,
        data: { ...link.data, execution: "previous" },
      });
    }
    await route.fulfill({ response, json });
  });
  await page.reload();
  const release = page.waitForRequest(
    (req) =>
      req.url().endsWith("/rpc") &&
      req.postDataJSON()?.method === "query.workflow_release",
  );
  await frame.getByRole("button", { name: "继续办理" }).click();
  expect((await release).postDataJSON().params.root).toBe(latest);
  expect(latest).toBeTruthy();
  await expect(frame.getByRole("region", { name: "全自动规划" })).toBeVisible();
  await frame.getByRole("button", { name: "领域包定义", exact: true }).click();
  await expect(frame.getByRole("region", { name: "全自动规划" })).toHaveCount(
    0,
  );
  await expect(frame.getByRole("button", { name: /^下载 / })).toHaveCount(36);
  await expect(
    frame.getByRole("button", { name: "下载 现场1.log" }),
  ).toHaveCount(0);
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    frame.getByRole("button", { name: "下载 现场.dwg" }).click(),
  ]);
  expect(readFileSync(await download.path())).toEqual(raw);
  await expect(frame.getByRole("alert")).toHaveCount(0);
});
