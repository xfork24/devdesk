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
  expect(failures).toEqual([]);
});
