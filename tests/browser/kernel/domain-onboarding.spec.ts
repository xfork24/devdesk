import { captureWorkbench } from "../support/execution-pages";
import { operationCall } from "../support/service-operation";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { resolve } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import type { Page } from "@playwright/test";
import { expect, test } from "../support/kernel";
import { shipped } from "../support/shipped";
import { openLoadedPackages, sharedEntry } from "../support/workbench-nav";

const repo = fileURLToPath(new URL("../../../", import.meta.url));
const catalog = (path: string) =>
  JSON.parse(
    readFileSync(
      resolve(repo, "plugins/domain-onboarding/catalog", path + ".json"),
      "utf8",
    ),
  );
const defaults = catalog("defaults");
const bindings = defaults.role_agent_bindings;
const analyst = bindings["domain-onboarding.role.analyst:1"];
const materialTool = `Process Project Materials · v${shipped("builtin-tool-material-process").split(":")[1]}`;
const legacyArchive = resolve(
  repo,
  "tests/fixtures/domain-packages/domain-onboarding-legacy-ui.zip",
);
/** The archived package names the driver as it was called before, which the Host refuses. */
const renameDriver = `
import hashlib, json, sys, zipfile
source, target = sys.argv[1:]
with zipfile.ZipFile(source) as old:
    files = {name: old.read(name) for name in old.namelist()}
manifest = json.loads(files["manifest.json"])
for name in ("configurations/defaults.json", "ui/web/workbench.mjs"):
    assert files[name].count(b'"mode": "agent_auto"') == 1, name
    files[name] = files[name].replace(b'"mode": "agent_auto"', b'"mode": "agent-auto"')
    manifest["files"][name] = hashlib.sha256(files[name]).hexdigest()
files["manifest.json"] = json.dumps(manifest, ensure_ascii=False).encode()
with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as out:
    for name, data in files.items():
        out.writestr(name, data)
`;
let files: string;

/** Opens one work's details by its address, as the intake list does. */
async function openWork(page: Page, root: string) {
  const address = new URL(page.url());
  address.searchParams.set("tab", "execution");
  address.searchParams.set("root", root);
  await page.goto(address.href);
}

/** The entry a project may have kept when the package moved on to the current one. */
const before = (ref: string, kind: "standard" | "workflow") => {
  const [identity, revision] = ref.split(":");
  const used = catalog("manifest").types[kind].map((file: string) =>
    catalog(file.replace(/\.json$/, "")),
  );
  let n = Number(revision) - 1;
  while (
    used.some(
      (row: { identity: string; revision: number }) =>
        row.identity === identity && row.revision === n,
    )
  )
    n--;
  if (n < 1) throw new Error("No free historical revision");
  return `${identity}:${n}`;
};
const previousEntry = {
  standard_ref: before(defaults.standard_ref, "standard"),
  workflow_ref: before(defaults.workflow_ref, "workflow"),
  role_agent_bindings: bindings,
};
/** Give the synthetic entry its own revision alongside retained real history. */
const addPreviousEntry = `
import hashlib, json, sys, zipfile
path, standard, workflow, old_standard, old_workflow = sys.argv[1:]
current = [standard, workflow]
previous = dict(zip(current, [old_standard, old_workflow]))
with zipfile.ZipFile(path) as source:
    files = {name: source.read(name) for name in source.namelist()}
manifest = json.loads(files["manifest.json"])
def before(ref):
    return previous[ref]
def write(name, value):
    files[name] = json.dumps(value, ensure_ascii=False).encode()
    manifest["files"][name] = hashlib.sha256(files[name]).hexdigest()
workflow = current[1]
index = json.loads(files["configurations/manifest.json"])
for kind, ref in zip(("standard", "workflow"), current):
    identity, revision = ref.split(":")
    name = f"configurations/{kind}/{identity}-v{{}}.json".format
    old_revision = int(before(ref).split(":")[1])
    earlier = name(old_revision)
    assert earlier not in files
    record = json.loads(files[name(revision)])
    record["revision"] = old_revision
    if kind == "standard":
        record["root_workflow_refs"] = [before(workflow)]
        record["default_workflow_ref"] = before(workflow)
    write(earlier, record)
    index["types"][kind].append(earlier.removeprefix("configurations/"))
write("configurations/manifest.json", index)
types = json.loads(files[manifest["entity_types"]])
for entity in types.values():
    flows = entity.get("workflows") or {}
    if workflow in flows:
        flows[before(workflow)] = flows[workflow]
write(manifest["entity_types"], types)
files["manifest.json"] = json.dumps(manifest, ensure_ascii=False).encode()
with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as out:
    for name, data in files.items():
        out.writestr(name, data)
`;
test.use({
  forceDomainIframe: true,
  offlineDocker: true,
  domainPackages: async ({ browserName }, use, testInfo) => {
    const inputs = mkdtempSync(
      resolve(tmpdir(), `devdesk-intake-${browserName}-`),
    );
    try {
      const archive = resolve(inputs, "domain-onboarding.zip");
      files = resolve(inputs, "public");
      const python =
        process.env.DEVDESK_PYTHON || resolve(repo, ".venv/bin/python");
      const legacy = testInfo.tags.includes("@legacy-discovery");
      execFileSync(
        python,
        legacy
          ? ["-c", renameDriver, legacyArchive, archive]
          : [resolve(repo, "plugins/domain-onboarding/build.py"), archive],
      );
      if (testInfo.tags.includes(keptEntry.tag))
        execFileSync(python, [
          "-c",
          addPreviousEntry,
          archive,
          defaults.standard_ref,
          defaults.workflow_ref,
          previousEntry.standard_ref,
          previousEntry.workflow_ref,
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
      await use([
        legacy
          ? archive
          : process.env.DEVDESK_E2E_ONBOARDING_ARCHIVE || archive,
      ]);
    } finally {
      rmSync(inputs, { recursive: true, force: true });
    }
  },
});

const legacyWorkbook = "旧规范接入页在隔离环境处理工作簿并进入补充与确认";
const historical = { tag: "@legacy-discovery" };
const keptEntry = { tag: "@kept-entry" };
test(legacyWorkbook, historical, async ({ page, kernel }) => {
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
  const domain_id = "domain-onboarding";
  const { epoch, defaults } = (
    await kernel.rpc("query.domain.active", { domain_id })
  ).result as {
    epoch: number;
    defaults: {
      standard_ref: string;
      workflow_ref: string;
      orchestration: { mode: string };
      orchestrator_role_ref?: string;
      role_agent_bindings: Record<string, string>;
    };
  };
  const project_id = (
    await kernel.rpc("domain.project.create", {
      domain_id,
      epoch,
      title: "建筑施工",
      command_id: crypto.randomUUID(),
    })
  ).result!.id;
  const scope = { project_id, domain_epoch: epoch };
  const project = (await kernel.rpc("query.workspace", scope)).result!
    .active_project as { revision: number };
  const entry = "domain-onboarding.discovery:2";
  const captured = await kernel.rpc("standard.capture", {
    ...scope,
    command_id: crypto.randomUUID(),
    payload: {
      name: "历史业务访谈",
      scope: "project:" + project_id,
      root_workflow_refs: [entry],
      default_workflow_ref: entry,
    },
  });
  expect(captured.error).toBeUndefined();
  const payload = {
    workflow_ref: entry,
    standard_ref: captured.result!.id,
    orchestration: defaults.orchestration,
    orchestrator_role_ref: defaults.orchestrator_role_ref,
    role_agent_bindings: defaults.role_agent_bindings,
  };
  expect(
    (
      await kernel.rpc("project.configuration.update", {
        ...scope,
        target: project_id,
        expected_revision: project.revision,
        command_id: crypto.randomUUID(),
        payload,
      })
    ).error,
  ).toBeUndefined();
  await page.goto("/?domain=domain-onboarding&project_id=" + project_id);
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await frame.getByLabel("事项名称").fill("施工日报");
  const sample = JSON.parse(
    readFileSync(resolve(files, "expected.json"), "utf8"),
  );
  await frame.getByLabel("接入目标").selectOption("report");
  const day = frame.getByLabel("示例业务日");
  const today = await page.evaluate(() =>
    new Date().toLocaleDateString("sv-SE"),
  );
  await expect(day).toHaveValue(today);
  await day.fill(sample.day);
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
  await expect(frame.locator("form pre")).toContainText("工程量.xlsx");
  await expect(day).toHaveValue(sample.day);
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
  await expect(
    frame.getByRole("button", { name: "补充与确认" }),
  ).toHaveAttribute("aria-pressed", "true");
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
  await expect(frame.getByRole("button", { name: "团队改进" })).toHaveCount(0);
  const nav = page.getByRole("navigation", { name: "领域接入导航" });
  const domainEntry = page
    .locator("aside.sidebar")
    .getByRole("button", { name: domain_id, exact: true });
  await expect(nav.getByRole("button", { name: "角色讨论" })).toHaveCount(0);
  await sharedEntry(page, "角色讨论").click();
  await page.getByLabel("讨论范围").selectOption({ label: "DO · 建筑施工" });
  await expect(frame.getByRole("heading", { name: "角色讨论" })).toBeVisible();
  await expect(frame.getByLabel("讨论角色")).toBeEnabled();
  await expect(frame.getByLabel("Agent", { exact: true })).toBeEnabled();
  await expect(frame.getByLabel("讨论角色")).toHaveValue(
    "domain-onboarding.role.analyst",
  );
  await expect(frame.getByLabel("Agent", { exact: true })).toHaveValue(
    /^domain-onboarding\.agent\.role\.analyst:\d+$/,
  );
  await expect(
    frame.getByRole("button", { name: "开始 / 续用讨论" }),
  ).toBeEnabled();
  // Every package shows its project's improvement in the project settings.
  const improvement = frame.getByRole("region", { name: "项目改进" });
  await expect(improvement).toHaveCount(0);
  await domainEntry.click();
  await nav.getByRole("button", { name: "项目设置" }).click();
  await expect(improvement.getByLabel("自动发现问题")).toBeChecked();
  const left = async (locator: typeof improvement) =>
    (await locator.boundingBox())!.x;
  const edge = await left(
    improvement.getByRole("heading", { name: "项目改进" }),
  );
  for (const label of [
    "等您处理（0）",
    "目前没有需要您处理的问题。",
    "生效中的经验教训（0）",
    "全部问题",
    "高级",
  ]) {
    const control = improvement.getByText(label, { exact: true });
    await expect(control).toBeVisible();
    expect(Math.abs((await left(control)) - edge), label).toBeLessThanOrEqual(
      1,
    );
  }
  // A package page acts on its own project, so it offers no other project to choose.
  await expect(improvement.getByLabel("平台和流程问题交给")).toHaveCount(0);
  await improvement.getByText("高级", { exact: true }).click();
  for (const label of ["跨项目经验", "改进请求与策略冲突", "当前没有改进请求"])
    await expect(
      improvement.getByText(label, { exact: true }),
      label,
    ).toBeVisible();
  await improvement.getByText("配置改进策略", { exact: true }).click();
  await improvement.getByLabel(/使用内核的流程参数提案/).check();
  const paired = improvement.getByLabel("配对评价与独立评审");
  await expect(paired).toBeChecked();
  await expect(paired).toBeDisabled();
  await expect(improvement.getByLabel("提案流程", { exact: true })).toHaveCount(
    0,
  );
  await expect(improvement.getByLabel("只读评审流程")).toHaveCount(0);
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
  const overview = nav.getByRole("button", { name: "领域接入", exact: true });
  await overview.click();
  await expect(overview).toHaveAttribute("aria-current", "page");
  await expect(
    frame.getByRole("button", { name: "业务说明与样例" }),
  ).toHaveCount(0);
  await expect(frame.getByRole("tablist", { name: "执行详情" })).toHaveCount(0);
  await frame.getByRole("button", { name: "继续办理" }).click();
  await frame.getByRole("button", { name: "业务说明与样例" }).click();
  await expect(
    frame.getByText("分析师提交业务说明后，可在此核对依据和试算。"),
  ).toBeVisible();
  await page.reload();
  await frame.getByRole("button", { name: "补充与确认" }).click();
  await expect(
    frame.getByRole("button", { name: "补充与确认" }),
  ).toHaveAttribute("aria-pressed", "true");
  await expect(frame.getByRole("region", { name: "全自动规划" })).toBeVisible();
  // Selecting the report entry must leave the project default intact.
  await page
    .getByRole("navigation", { name: "领域接入导航" })
    .getByRole("button", { name: "领域接入", exact: true })
    .click();
  await frame.getByRole("button", { name: "新建接入", exact: true }).click();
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
  await page
    .getByRole("navigation", { name: "领域接入导航" })
    .getByRole("button", { name: "领域接入", exact: true })
    .click();
  await frame.getByText(/对比新版接入流程/).click();
  await frame.getByRole("button", { name: "仅对新事项采用新版配置" }).click();
  await frame.getByRole("button", { name: "新建接入", exact: true }).click();
  await expect(frame.getByLabel("接入目标").locator("option")).toHaveText([
    "新建领域包 · 梳理业务并定义领域包",
    "向已有领域包新增业务",
    "修改已有业务规则",
  ]);
  await page.reload();
  await frame.getByRole("button", { name: "新建接入", exact: true }).click();
  await expect(frame.getByLabel("接入目标").locator("option")).toHaveText([
    "新建领域包 · 梳理业务并定义领域包",
    "向已有领域包新增业务",
    "修改已有业务规则",
  ]);
  await expect(frame.getByRole("button", { name: "继续办理" })).toHaveCount(2);
  await frame
    .getByText(/第二项业务 · 领域包定义/)
    .getByRole("button", { name: "继续办理" })
    .click();
  await expect(
    frame.getByRole("heading", { name: "第二项业务" }),
  ).toBeVisible();
  await expect(frame.getByRole("button", { name: "开发与验收" })).toHaveCount(
    0,
  );
  // This package is an older one, which still lists its execution page. An offline
  // planner reserves its work ID before publishing any steps.
  await nav.getByRole("button", { name: "执行与交付", exact: true }).click();
  await expect(frame.getByText("当前没有执行记录")).toBeVisible();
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
    // Global usage is a union. The platform can own a built-in revision that
    // the package does not ship. Require a successful platform read of that
    // same revision for every such probe (catalog-request.ts, usage).
    const absentInPackage = new Set<string>();
    const platformReads = new Set<string>();
    page.on("pageerror", (e) => errors.push(e.message));
    page.on("response", async (res) => {
      if (new URL(res.url()).pathname !== "/rpc") return;
      const json = await res.json().catch(() => null);
      const call = res.request().postDataJSON();
      if (
        call?.method === "query.configuration_usage" &&
        !call.params.project_id &&
        /^builtin-devdesk-(spec|skill)-assistant:\d+$/.test(call.params.id)
      ) {
        if (!call.params.domain_id && Array.isArray(json?.result?.users))
          platformReads.add(call.params.id);
        if (
          call.params.domain_id === "domain-onboarding" &&
          json?.error?.data?.code === "not_found"
        ) {
          absentInPackage.add(call.params.id);
          return;
        }
      }
      // Docker is off in this case, so no Harness image is there to list the models of
      // Claude Code. The Model page asks as soon as such a model is shown and says why
      // the list is missing.
      if (
        offlineDocker &&
        call?.method === "models.list" &&
        json?.error?.data?.code === "runtime_image_unavailable"
      )
        return;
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
    // The package keeps its own entries; a shared page is outside it, and going
    // back to the package is through its own entry in the sidebar.
    const section = async (name: string) => {
      if (!(await nav.isVisible())) {
        await openLoadedPackages(page);
        await page
          .locator("aside.sidebar")
          .getByRole("button", { name: "domain-onboarding", exact: true })
          .click();
      }
      await nav.getByRole("button", { name, exact: true }).click();
    };
    const shared = (name: string) => sharedEntry(page, name).click();
    const tab = async (name: string) =>
      page.getByRole("tab", { name, exact: true }).click();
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
    // Work is opened from the intake list. The shared pages are outside the package.
    for (const name of [
      "执行与交付",
      "角色讨论",
      "流程与规范",
      "角色与代理",
      "基础组件",
      "历史记录",
    ])
      await expect(nav.getByRole("button", { name, exact: true })).toHaveCount(
        0,
      );
    await shared("角色讨论");
    await page
      .getByLabel("讨论范围")
      .selectOption({ label: "DO · 不指定项目" });
    await expect(frame.getByLabel("讨论范围")).toHaveValue("global");
    await expect(frame.getByLabel("讨论角色")).toHaveValue(
      "domain-onboarding.role.analyst",
    );
    await expect(frame.getByLabel("Agent", { exact: true })).toHaveValue(
      analyst,
    );
    await shared("角色与代理");
    await tab("Role");
    await expect(
      page.getByText("Domain Business Analyst", { exact: true }).first(),
    ).toBeVisible();
    await tab("Agent");
    const analysts = page.locator("section.configuration-group").filter({
      has: page.getByRole("button", { name: /^Domain Business Analyst\b/ }),
    });
    await analysts
      .getByRole("button", { name: /^Domain Business Analyst\b/ })
      .click();
    await analysts
      .getByRole("button", { name: /^Pi · GLM 5\.3 Flash v\d+ / })
      .click();
    await tab("Capability");
    await page
      .getByRole("button", {
        name: /^Domain Business Analysis Capability · Pi · GLM 5\.3 Flash v\d+ /,
      })
      .click();
    for (const [label, name] of [
      ["Tool 精确版本", materialTool],
      ["Skill 精确版本", "Business Interview & Requirements Clarification"],
      ["Spec 精确版本", "Business Analysis Evidence & Confirmation Boundaries"],
    ])
      await expect(
        page
          .getByRole("list", { name: label })
          .getByRole("listitem")
          .filter({ hasText: name }),
      ).toHaveCount(1);
    await expect(
      page
        .getByRole("group", { name: "可提出的改进方案" })
        .getByRole("checkbox", { name: "Skill" }),
    ).toBeChecked();
    await shot("analyst");
    await shared("流程与规范");
    await expect(
      page.getByRole("button", {
        name: /^Business Clarification/,
      }),
    ).toBeVisible();
    await expect(
      page.getByRole("button", {
        name: /^Domain Service Onboarding & First-Use Handover/,
      }),
    ).toContainText("包默认入口");
    await shot("flows");
    for (const name of ["Standard", "Delivery", "Spec"]) await tab(name);
    await shared("基础组件");
    for (const name of ["Model", "Harness", "Sandbox"]) {
      await tab(name);
      await expect(
        page.locator(".configuration-list button:has(strong)").first(),
      ).toBeVisible();
    }
    await tab("Internal Tools");
    await tab("Skills");
    await expect(
      page
        .getByText("Business Interview & Requirements Clarification", {
          exact: true,
        })
        .first(),
    ).toBeVisible();
    // 未选择项目时，历史记录和项目设置也有默认页面。
    await shared("历史记录");
    await expect(page.getByLabel("历史范围")).toHaveValue("");
    await expect(
      page.getByRole("region", { name: "历史记录", exact: true }),
    ).toBeVisible();
    await section("项目设置");
    await expect(
      frame.getByText("请先创建项目，或从左侧选择项目。"),
    ).toBeVisible();
    await expect(
      frame.getByRole("button", { name: "打开内核设置" }),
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
    const improvement = frame.getByRole("region", { name: "项目改进" });
    await expect(
      improvement.getByRole("heading", { name: "系统改进配置" }),
    ).toBeVisible();
    await expect(improvement.getByLabel("问题诊断 Agent")).toBeVisible();
    await expect(improvement.getByLabel("平台和流程问题交给")).toHaveCount(0);
    await nav.getByRole("button", { name: "系统改进" }).click();
    const daily = frame.getByRole("region", { name: "系统改进", exact: true });
    await expect(daily.getByText("等您处理（0）")).toBeVisible();
    await expect(daily.getByText("待 Agent 处理（0）")).toBeVisible();
    await daily.getByRole("button", { name: "执行记录", exact: true }).click();
    await expect(daily.getByText("当前没有匹配的改进执行")).toBeVisible();
    await daily.getByRole("button", { name: "改进与验证" }).click();
    await expect(daily.getByText("当前没有改进请求")).toBeVisible();
    await expect(daily.getByText("生效中的经验教训（0）")).toBeVisible();
    await expect(daily.getByText("团队改进队列")).toHaveCount(0);
    await nav.getByRole("button", { name: "项目设置" }).click();
    const standard = frame.getByLabel("基础 Standard");
    const workflow = frame.getByLabel("入口 Workflow");
    await expect(standard).toHaveValue(defaults.standard_ref);
    await expect(workflow).toHaveValue(defaults.workflow_ref);
    for (const [label, agent] of [
      ["编排 Agent", bindings["domain-onboarding.plan.coordinator:1"]],
      ...[
        ["Domain Business Analyst", "analyst"],
        ["Domain Architect", "architect"],
        ["Domain Package Engineer", "engineer"],
        ["Deployment & Operations Engineer", "operations"],
        ["Independent Requirements Reviewer", "reviewer"],
        ["Independent Acceptance Engineer", "tester"],
      ].map(([name, role]) => [
        name + " 的 Agent",
        bindings[`domain-onboarding.role.${role}:1`],
      ]),
    ])
      await expect(frame.getByLabel(label, { exact: true })).toHaveValue(agent);
    await shot("project-settings");
    // 换 Standard 会带出它自己的入口和岗位，单独换流程保存为项目覆盖。
    await standard.selectOption(
      (await standard
        .locator("option", { hasText: "Business Consultation Standard" })
        .first()
        .getAttribute("value"))!,
    );
    await expect(workflow).toHaveValue(/^domain-onboarding\.clarification:/);
    await expect(
      frame.getByLabel("Domain Package Engineer 的 Agent"),
    ).toHaveCount(0);
    await standard.selectOption(defaults.standard_ref);
    await expect(workflow).toHaveValue(defaults.workflow_ref);
    const other = await workflow
      .locator("option", { hasText: "Domain Model Review" })
      .first()
      .getAttribute("value");
    await workflow.selectOption(other!);
    await expect(
      frame.getByText("项目用所选流程替换了 Standard 自带的入口"),
    ).toBeVisible();
    const save = frame.getByRole("button", {
      name: "保存项目配置",
      exact: true,
    });
    const done = frame.getByText("项目配置已保存，后续工作将使用此版本。");
    await save.click();
    await expect(done).toBeVisible();
    await section("领域接入");
    await section("项目设置");
    await expect(standard).toHaveValue(defaults.standard_ref);
    await expect(workflow).toHaveValue(other!);
    await workflow.selectOption(defaults.workflow_ref);
    await frame
      .getByRole("button", { name: "保存项目配置", exact: true })
      .click();
    await expect(
      frame.getByText("项目配置已保存，后续工作将使用此版本。"),
    ).toBeVisible();
    await expect(frame.getByRole("alert")).toHaveCount(0);
    await expect(
      nav.getByRole("button", { name: /项目管理|需求与改进/ }),
    ).toHaveCount(0);
    await shared("角色讨论");
    await page
      .getByLabel("讨论范围")
      .selectOption({ label: "DO · 现场作业记录" });
    await expect(frame.getByLabel("讨论角色")).toHaveValue(
      "domain-onboarding.role.analyst",
    );
    await expect(frame.getByLabel("Agent", { exact: true })).toHaveValue(
      bindings["domain-onboarding.role.analyst:1"],
    );
    await expect(
      frame
        .getByText(/Business Interview & Requirements Clarification/)
        .first(),
    ).toBeVisible();
    await shot("discussion");
    if (!offlineDocker) {
      await frame.getByRole("button", { name: "开始 / 续用讨论" }).click();
      await expect(frame.getByLabel("讨论会话")).not.toHaveValue("");
      await expect(frame.getByLabel("添加讨论材料")).toHaveAttribute(
        "multiple",
        "",
      );
    }
    await frame
      .getByRole("link", {
        name: "查看 Business Interview & Requirements Clarification",
      })
      .click();
    await expect(
      page.getByRole("tab", { name: "Skills", exact: true }),
    ).toHaveAttribute("aria-selected", "true");
    await expect(
      page
        .getByText("Business Interview & Requirements Clarification", {
          exact: true,
        })
        .first(),
    ).toBeVisible();
    expect([...absentInPackage].filter((id) => !platformReads.has(id))).toEqual(
      [],
    );
    expect(errors).toEqual([]);
  });
});

test.describe("平台已备齐", () => {
  test.use({ offlineDocker: false, operatorSite: true });

  test.describe("窄屏", () => {
    // Growing the window during a test leaves its new rows without clicks into
    // the page's frame, so this one starts narrow.
    test.use({ viewport: { width: 390, height: 844 } });

    test("通用接入支持多批异构材料、清单回读和窄屏换行", async ({
      page,
      kernel,
    }) => {
      page.on("dialog", (d) => void d.accept());
      await page.goto("/?domain=domain-onboarding");
      const frame = page.frameLocator("iframe.domain-sandbox-frame");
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
      await frame.getByLabel("仓库方式").selectOption("create");
      await frame
        .getByLabel("GitHub 账号或组织 / 仓库名")
        .fill("fixture-operator/new-domain-package");
      await expect(frame.getByLabel("创建私有仓库")).toBeChecked();
      await expect(frame.getByLabel("接入目标").locator("option")).toHaveText([
        "新建领域包 · 梳理业务并定义领域包",
        "向已有领域包新增业务",
        "修改已有业务规则",
      ]);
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
      const submitted = page.waitForResponse(
        (res) =>
          res.url().endsWith("/rpc") &&
          res.request().postDataJSON()?.method === "service.submit",
      );
      await frame.getByRole("button", { name: "提交给业务分析师" }).click();
      const receipt = await submitted;
      const { project_id, service, version, input } = receipt
        .request()
        .postDataJSON().params;
      const { request_id } = (await receipt.json()).result;
      expect(service).toBe("domain-onboarding.lifecycle");
      expect(input.repository_request).toEqual({
        mode: "create",
        repository: "fixture-operator/new-domain-package",
        private: true,
      });
      await expect(
        frame.getByRole("region", { name: "办理状态" }),
      ).toContainText("已提交 打桩报告");
      await frame.locator("summary", { hasText: "办理记录" }).click();
      await expect(frame.getByText("请求编号 " + request_id)).toBeVisible();
      await expect
        .poll(async () => {
          const view = (
            await kernel.rpc("service.get", {
              project_id,
              service,
              version,
              request_id,
            })
          ).result;
          return (
            view?.status !== "failed" &&
            !!(view?.progress as { workflow_status?: string })?.workflow_status
          );
        })
        .toBe(true);
      const active = await kernel.rpc("query.domain.active", {
        domain_id: "domain-onboarding",
      });
      const current = await kernel.rpc("query.project_configuration", {
        project_id,
        domain_epoch: active.result!.epoch,
        view: "selection",
      });
      expect(current.error).toBeUndefined();
      expect(current.result?.configuration).toMatchObject({
        data: { workflow_ref: defaults.workflow_ref },
      });
      // An older execution of the same matter can appear further down the list.
      let latest = "";
      await page.route("**/rpc", async (route) => {
        const request = route.request().postDataJSON();
        if (
          request.method !== "service.query" ||
          request.params.operation !== "matter.list"
        )
          return route.continue();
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
      await page
        .getByRole("navigation", { name: "领域接入导航" })
        .getByRole("button", { name: "领域接入", exact: true })
        .click();
      await expect(
        frame.getByRole("button", { name: "继续办理" }),
      ).toBeVisible();
      await page.reload();
      const release = page.waitForRequest(
        (req) =>
          req.url().endsWith("/rpc") &&
          req.postDataJSON()?.method === "service.query" &&
          req.postDataJSON()?.params.operation === "matter.execution.release",
      );
      await frame.getByRole("button", { name: "继续办理" }).click();
      expect((await release).postDataJSON().params.input.root).toBe(latest);
      expect(latest).toBeTruthy();
      await expect(
        frame.getByRole("heading", { name: "打桩报告" }),
      ).toBeVisible();
      await expect(
        frame.getByRole("region", { name: "接入进度" }).locator("li"),
      ).toHaveCount(4);
      await expect(
        frame.getByRole("region", { name: "接入进度" }),
      ).toContainText("实现与工程交付");
      // Nothing is released yet, so the page does not mention a release.
      await expect(frame.locator("summary", { hasText: /^上线/ })).toHaveCount(
        0,
      );
      await expect(
        frame.getByRole("region", { name: "全自动规划" }),
      ).toBeVisible();
      // Still being planned, so there is no documents page to read what was submitted on.
      await frame.locator("summary", { hasText: "业务原文与材料" }).click();
      await expect(
        frame
          .getByRole("heading", { name: /^原始材料 · 36 份/ })
          .locator("..")
          .getByRole("button", { name: /^下载 / }),
      ).toHaveCount(36);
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
  });

  test(
    "接入服务沿用项目显式选择的服务入口和规范",
    keptEntry,
    async ({ page, kernel }) => {
      const domain_id = "domain-onboarding";
      const { epoch, defaults } = (
        await kernel.rpc("query.domain.active", { domain_id })
      ).result as {
        epoch: number;
        defaults: Record<string, unknown>;
      };
      const project_id = (
        await kernel.rpc("domain.project.create", {
          domain_id,
          epoch,
          title: "显式选择项目",
          command_id: crypto.randomUUID(),
        })
      ).result!.id;
      const scope = { project_id, domain_epoch: epoch };
      const project = (await kernel.rpc("query.workspace", scope)).result!
        .active_project as { revision: number };
      const payload = {
        ...previousEntry,
        orchestration: defaults.orchestration,
        orchestrator_role_ref: defaults.orchestrator_role_ref,
      };
      const configured = await kernel.rpc("project.configuration.update", {
        ...scope,
        target: project_id,
        expected_revision: project.revision,
        command_id: crypto.randomUUID(),
        payload,
      });
      expect(configured.error).toBeUndefined();
      const current = async () =>
        (
          await kernel.rpc("query.project_configuration", {
            ...scope,
            view: "selection",
          })
        ).result?.configuration;
      const before = await current();
      expect(before).toMatchObject({
        data: {
          workflow_ref: payload.workflow_ref,
          standard_ref: payload.standard_ref,
        },
      });
      const changes: string[] = [];
      page.on("request", (req) => {
        if (!req.url().endsWith("/rpc")) return;
        const { method } = operationCall(req);
        if (
          [
            "project.configuration.update",
            "service.bind",
            "service.target",
            "service.grant",
            "service.publish",
          ].includes(method)
        )
          changes.push(method);
      });
      await page.goto("/?domain=domain-onboarding&project_id=" + project_id);
      const frame = page.frameLocator("iframe.domain-sandbox-frame");
      await expect(
        frame.getByRole("button", { name: "新事项采用新版" }),
      ).toBeVisible();
      const newer = frame.getByRole("region", { name: "新版接入流程" });
      await newer.getByText(/^查看变化/).click();
      await expect(newer.getByRole("row", { name: /^接入流程/ })).toContainText(
        /第 \d+ 版/,
      );
      // The identifiers stay in the tooltips: the table is written for people.
      await expect(newer).not.toContainText(payload.workflow_ref);
      await captureWorkbench(page, "newer-flow");
      await frame.getByLabel("事项名称").fill("入口核对");
      await frame.getByLabel("仓库方式").selectOption("reuse");
      await frame
        .getByLabel("GitHub 账号或组织 / 仓库名")
        .fill("fixture-operator/existing-package");
      await frame.getByLabel("平时怎么做").fill("收集一份业务说明。");
      await frame.getByRole("button", { name: "提交给业务分析师" }).click();
      await expect(frame.getByText(/^已提交 入口核对/)).toBeVisible();
      expect(await current()).toEqual(before);
      expect(changes).toEqual([]);
    },
  );
});

for (const missing of [true, false])
  test(
    missing
      ? "归档步骤缺少会话时，仍可分页查阅材料和执行记录"
      : "领域接入从步骤定位 Agent 会话、轮次及交付正文",
    async ({ page }) => {
      await page.goto("/?domain=domain-onboarding");
      const frame = page.frameLocator("iframe.domain-sandbox-frame");
      await frame.getByLabel("项目名称").fill("交付查阅");
      await frame.getByRole("button", { name: "新建接入项目" }).click();
      await expect(frame.getByLabel("事项名称")).toBeVisible();
      const shot = async (name: string) =>
        !missing && captureWorkbench(page, name);
      const root = crypto.randomUUID(),
        owner = crypto.randomUUID(),
        execution = crypto.randomUUID();
      const received = page.waitForResponse(
        (res) =>
          res.url().endsWith("/rpc") &&
          res.request().postDataJSON()?.method === "material.commit",
      );
      const original = Buffer.from("原件编号 007");
      const supplement = Buffer.from("补录日期 2026-01-15");
      const extra = {
        name: "补录说明.txt",
        file_id: crypto.randomUUID(),
        kind: "input",
        revision: 1,
        sha256: createHash("sha256").update(supplement).digest("hex"),
        media_type: "text/plain",
        size: supplement.length,
      };
      await frame
        .getByLabel("业务材料（可选）", { exact: true })
        .setInputFiles({
          name: "业务原件.txt",
          mimeType: "text/plain",
          buffer: original,
        });
      const material = (await (await received).json()).result;
      expect(material.material_id).toBeTruthy();
      await page.route("**/service/file?**", (route) => {
        const url = new URL(route.request().url());
        expect(url.searchParams.get("request_id")).toBe(owner);
        expect(url.searchParams.get("file_id")).toBe(extra.file_id);
        return route.fulfill({
          headers: { ETag: '"' + extra.sha256 + '"' },
          body: supplement,
        });
      });
      const record = {
        id: root,
        name: "归档访谈",
        revision: 3,
        data: { owner_id: owner, status: "completed" },
      };
      const counts = {
        total: 1,
        completed: 1,
        running: 0,
        waiting: 0,
        failed: 0,
      };
      const stage = { key: "start", name: "访谈", counts };
      const input = crypto.randomUUID(),
        output = crypto.randomUUID();
      let taskReads = 0;
      let offPage = false;
      const started = Date.UTC(2026, 11, 16, 0, 19, 3, 422);
      let remaining = 0;
      const step = {
        id: execution,
        instance_id: root,
        step_name: "访谈与材料核对",
        stage: "start",
        round: 5,
        attempt: 2,
        historical: true,
        started,
        finished: started + 1500,
        status: "completed",
        session_id: "old-session",
        turn_id: "old-turn",
        actor: { kind: "agent", name: "分析师", session_missing: missing },
      };
      await page.context().route("**/rpc", (route) => {
        const { id, method, params: p } = operationCall(route.request());
        const ok = (result: unknown) =>
          route.fulfill({ json: { jsonrpc: "2.0", id, result } });
        if (
          method === "query.project_workflow_summary" &&
          p.view === "execution"
        )
          return ok({ records: offPage ? [] : [record], total: 1 });
        if (method === "query.domain.entity") {
          expect(p.entity_id).toBe(owner);
          return ok({
            id: owner,
            project_id: p.project_id,
            type_ref: "domain-onboarding.onboarding:11",
            data: { request: "核对现场编号和补录日期", materials: [material] },
          });
        }
        if (method === "query.domain.workflow")
          return ok({
            record: { id: root },
            runtime: {
              status: "completed",
              steps: [
                { status: "completed", outputs: { result: "package-output" } },
              ],
            },
            outputs: {
              "package-output": {
                value: {
                  archive: {
                    ...material,
                    purpose: "package",
                    material_id: "package-file",
                    name: "package.zip",
                  },
                },
              },
            },
          });
        if (method === "service.files") {
          expect(p.service).toBe("domain-onboarding.lifecycle");
          expect(p.request_id).toBe(owner);
          return ok({
            items: [
              { kind: "input", file_id: material.material_id },
              extra,
              { ...extra, kind: "result", file_id: "hidden", name: "中间稿" },
            ],
            next_cursor: null,
          });
        }
        if (method === "query.workflow_progress")
          return ok({
            record,
            project_id: p.project_id,
            counts,
            stages: [stage],
          });
        if (method === "query.workflow_instance")
          return ok({
            record,
            completion_status: {
              [execution]: {
                recovery: {
                  status: "exhausted",
                  kind: "technical_failure",
                  remaining,
                },
              },
            },
            plan: {
              stages: [stage],
              steps: [
                {
                  key: "ask",
                  stage: "start",
                  name: "访谈与材料核对",
                  executor: { type: "agent" },
                },
              ],
            },
            runtime: {
              ...record.data,
              steps: [
                {
                  id: execution,
                  step: "ask",
                  round: 5,
                  status:
                    record.data.status === "completed" ? "completed" : "failed",
                  turn_id: "old-turn",
                  session_id: "old-session",
                  outputs: { result: output },
                },
              ],
            },
            actors: {
              [execution]: {
                kind: "agent",
                name: "分析师",
                session_missing: missing,
              },
            },
            output_names: { [output]: "访谈结论" },
          });
        const session = {
          id: "old-session",
          owner_id: owner,
          project_id: p.project_id,
          agent: "test-agent:1",
          runtime_binding: { installation: { key: { provider: "codex" } } },
          revision: 1,
          lifecycle: "idle",
        };
        if (method === "query.session")
          return ok({
            session,
            events: [
              {
                id: "message",
                time: started + 960,
                sequence: 1,
                kind: "assistant",
                mode: "full",
                turn_id: "old-turn",
                content: "本轮确认的访谈结论",
              },
            ],
            turns: [
              {
                id: "old-turn",
                status: "completed",
                started,
                finished: started + 1500,
              },
            ],
            interactions: [],
            executions: [],
            formal_execution: true,
            workflow_context: {
              instance_id: root,
              step_instance_id: execution,
              step: "ask",
            },
            next_cursor: 1,
          });
        if (method === "query.sessions") return ok({ sessions: [session] });
        if (method === "query.agent_revision")
          return ok({ name: "分析师", id: "test-agent:1", type: "agent" });
        if (method === "query.execution_task") {
          taskReads++;
          return ok({});
        }
        if (method === "query.workflow_release")
          return ok({
            progress: {
              status: record.data.status,
              mode: "按工作流调度",
              coordinator: "团队主管",
              stages: Array.from({ length: 4 }, () => ({
                done: record.data.status === "completed",
              })),
            },
          });
        if (method === "service.get" && p.request_id === owner)
          return ok({
            request_id: owner,
            status: "completed",
            input: { title: "归档访谈" },
            progress: { title: "归档访谈", stage: "首单已核验" },
            result: { evidence_files: ["handover"] },
            files: [
              { ...extra, kind: "input" },
              {
                ...extra,
                kind: "final",
                file_id: "handover",
                name: "handover.json",
              },
            ],
          });
        if (method === "query.workflow_contexts") {
          expect(p.owner_id).toBe(owner);
          return ok({
            agents: missing
              ? []
              : [{ entries: [{ ...step, started, owner_id: owner }] }],
          });
        }
        if (method === "query.workflow_executions" && !p.execution_id)
          return ok({ records: [step] });
        if (method === "query.workflow_executions")
          return ok({
            record: {
              ...step,
              outputs: [
                {
                  id: output,
                  port: "result",
                  name: "访谈结论",
                  turn_id: "old-turn",
                },
              ],
              input_materials: [
                { id: input, port: "source", name: "原始记录" },
              ],
            },
          });
        if (method === "query.workflow_materials") {
          const materialRow = (id: string) => ({
            id,
            delivery_name: id === input ? "原始记录" : "访谈结论",
            owner_title: "归档访谈",
            step_name: "访谈与材料核对",
            round: 5,
            created_at: started,
            status: "completed",
            group_id: id,
            group_size: 1,
            execution_id: execution,
            instance_id: root,
          });
          if (!p.output_id) {
            const rows = [materialRow(p.offset ? input : output)];
            if (p.view !== "directory")
              return ok({ records: rows, total: rows.length });
            const groups = p.search
              ? [materialRow(input), materialRow(output)].filter((row) =>
                  row.delivery_name.includes(p.search),
                )
              : rows;
            return ok({
              groups,
              total: p.search ? groups.length : p.limit + 1,
              group_count: p.search ? groups.length : p.limit + 1,
            });
          }
          expect(p.owner_id).toBe(owner);
          expect([input, output]).toContain(p.output_id);
          return ok({
            record: materialRow(p.output_id),
            output: {
              value: {
                summary:
                  p.output_id === input ? "原始样例正文" : "已核实的访谈正文",
              },
            },
            definitions: {},
          });
        }
        return route.fallback();
      });
      await openWork(page, root);
      const tab = (name: string) =>
        frame.getByRole("tab", { name, exact: true });
      const panel = (name: string) =>
        frame.getByRole("tabpanel", { name, exact: true });
      await expect(tab("工作流程")).toBeVisible();
      await expect(tab("角色讨论")).toHaveCount(0);
      const legacy = process.env.DEVDESK_E2E_FROZEN_WORKBENCH === "1";
      if (!legacy) {
        await expect(tab("团队主管")).toHaveAttribute("aria-selected", "true");
        await expect(
          frame.getByRole("region", { name: "接入进度" }),
        ).toBeVisible();
        await shot("manager");
        // Opened from its service request, the page keeps to what happened. The receipt for
        // the requesting system and what was submitted are with the other documents.
        const plain = page.url();
        const served = new URL(plain);
        served.searchParams.set("service_id", "domain-onboarding.lifecycle");
        served.searchParams.set("service_request", owner);
        await page.goto(served.href);
        await expect(
          frame.locator("summary", { hasText: "办理记录" }),
        ).toBeVisible();
        await expect(frame.getByText("请求编号 " + owner)).toBeHidden();
        await expect(
          frame.getByRole("button", { name: /handover\.json/ }),
        ).toHaveCount(0);
        await shot("manager-delivered");
        await tab("材料").click();
        const products = frame.locator("details.wf-original-group", {
          has: frame.locator("summary", { hasText: "输出产物" }),
        });
        await products.locator("summary").click();
        await expect(
          products.getByRole("button", { name: "下载 package.zip" }),
        ).toHaveText("下载");
        await frame.locator("summary", { hasText: "交接回执" }).click();
        await expect(
          frame.getByRole("button", { name: /^下载 .*handover\.json/ }),
        ).toBeVisible();
        await shot("documents-delivered");
        await page.goto(plain);
      }
      await tab("工作流程").click();
      await expect(tab("工作流程")).toHaveAttribute("aria-selected", "true");
      await expect(
        frame.getByRole("tablist", { name: "执行详情" }).getByRole("tab"),
      ).toHaveCount(legacy ? 3 : 4);
      await frame.locator(".workflow-step-toggle").click();
      const open = frame.getByRole("button", { name: "打开Agent讨论" });
      await expect(open).toBeVisible();
      await expect(panel("工作流程")).toContainText("步骤第 5 轮");
      await expect(panel("工作流程")).not.toContainText("重试剩余");
      await expect(frame.locator(".workflow-step-toggle")).toContainText(
        "已完成",
      );
      await shot("overview");
      if (missing) {
        await expect(frame.getByText(/未保留此轮会话/)).toBeVisible();
        await expect(open).toBeDisabled();
        await expect(
          frame.getByRole("link", { name: "查看此轮会话" }),
        ).toHaveCount(0);
      } else {
        await expect(
          frame.getByRole("link", { name: "查看此轮会话" }),
        ).toHaveAttribute("href", /tab=discussion/);
        for (const entry of [
          open,
          frame.getByRole("link", { name: "查看此轮会话" }),
        ]) {
          await entry.click();
          await expect(page).toHaveURL(/tab=discussion/);
          // A step's session stays part of the matter, not of the shared
          // discussion (docs/plans/shared-catalog-navigation §3.6).
          await expect(sharedEntry(page, "角色讨论")).not.toHaveAttribute(
            "aria-current",
            "page",
          );
          await expect(
            frame.getByRole("tab", { name: "角色讨论" }),
          ).toHaveCount(0);
          const chat = frame.getByRole("region", { name: "流程会话" });
          await expect(panel("工作流程")).toHaveCount(0);
          await expect(chat.getByRole("log")).toContainText(
            "本轮确认的访谈结论",
          );
          // Soft, so the rest of the step's reading is still checked.
          await expect
            .soft(
              page
                .getByRole("navigation", { name: "领域接入导航" })
                .getByRole("button", { name: "领域接入", exact: true }),
            )
            .toHaveAttribute("aria-current", "page", { timeout: 5000 });
          await expect(
            chat.getByLabel("讨论会话", { exact: true }),
          ).toHaveValue("old-session");
          await expect(
            chat.getByLabel("讨论轮次", { exact: true }),
          ).toHaveValue("old-turn");
          await expect(chat.getByRole("button", { name: "发送" })).toHaveCount(
            0,
          );
          await shot("discussion");
          const picker = chat.getByLabel("讨论轮次", { exact: true });
          await picker.selectOption("");
          await expect(picker).toHaveValue("");
          await chat
            .getByRole("link", { name: /^输出：/ })
            .first()
            .click();
          await expect(panel("材料")).toContainText("已核实的访谈正文");
          await page.goBack();
          await expect(chat.getByRole("log")).toBeVisible();
          await page.goForward();
          await expect(panel("材料")).toContainText("已核实的访谈正文");
          await page.goBack();
          await expect(picker).toHaveValue("");
          await frame.getByRole("button", { name: "返回执行与交付" }).click();
        }
      }
      await expect(page).toHaveURL(new RegExp("root=" + root));
      const url = page.url();
      await frame.getByRole("link", { name: /^输出：/ }).click();
      const preview = frame.getByRole("article", { name: "选中材料正文" });
      await expect(preview).toContainText("已核实的访谈正文");
      await shot("material");
      const [reader] = await Promise.all([
        page.context().waitForEvent("page"),
        preview.getByRole("link", { name: /^查看原始 JSON/ }).click(),
      ]);
      await expect(
        reader
          .frameLocator("iframe.domain-sandbox-frame")
          .locator(".raw-reader pre"),
      ).toContainText("已核实的访谈正文");
      await reader.close();
      await tab("工作流程").click();
      await frame.getByRole("link", { name: "查看执行记录" }).click();
      const detail = panel("执行记录");
      await expect(detail.getByText("执行身份与结果")).toBeVisible();
      await expect(detail).toContainText("历史记录 · 已完成 · 本轮第 2 次尝试");
      await shot("records");
      if (missing) await expect(detail).toContainText("未保留此轮会话");
      await expect(page).toHaveURL(new RegExp("execution_id=" + execution));
      const rounds = detail.getByRole("navigation", { name: "执行轮次目录" });
      await expect(rounds).toBeVisible();
      await rounds.getByRole("button", { name: /访谈与材料核对/ }).click();
      await detail.getByRole("link", { name: /^输入：/ }).click();
      await expect(preview).toContainText("原始样例正文");
      await expect(preview).not.toContainText("已核实的访谈正文");
      const directory = panel("材料").getByRole("navigation", {
        name: "材料目录",
      });
      await expect(directory).toBeVisible();
      const search = panel("材料").getByRole("searchbox", {
        name: "搜索工作流产物",
      });
      await search.fill("访谈");
      await expect(directory.getByRole("status")).toContainText("共 1 项");
      await search.clear();
      await expect(preview).toContainText("已核实的访谈正文");
      await panel("材料").getByText("原始材料与补件", { exact: true }).click();
      const originals = frame.getByRole("region", { name: "原始材料" });
      await expect(
        originals.getByRole("button", { name: /^下载 / }),
      ).toHaveCount(2);
      for (const [name, bytes] of [
        ["业务原件.txt", original],
        ["补录说明.txt", supplement],
      ] as const) {
        const [download] = await Promise.all([
          page.waitForEvent("download"),
          originals.getByRole("button", { name: "下载 " + name }).click(),
        ]);
        expect(readFileSync(await download.path())).toEqual(bytes);
      }
      await shot("directory");
      await directory.getByRole("button", { name: "下一页" }).click();
      const sourceEntry = directory.getByRole("button", { name: /原始记录/ });
      await sourceEntry.click();
      await expect(preview).toContainText("原始样例正文");
      await tab("执行记录").click();
      await expect(detail.getByText("执行身份与结果")).toBeVisible();
      await tab("材料").click();
      await expect(preview).toContainText("原始样例正文");
      await expect(page).toHaveURL(/evidence_page=1/);
      await expect(tab("角色讨论")).toHaveCount(0);
      await expect(frame.getByLabel("当前事项", { exact: true })).toHaveValue(
        root,
      );
      await tab("工作流程").click();
      await expect(page).toHaveURL(url);
      await expect(frame.getByRole("alert")).toHaveCount(0);
      await tab("材料").click();
      await expect(page).toHaveURL(new RegExp("output_id=" + input));
      offPage = true;
      await page.reload();
      await expect(preview).toContainText("原始样例正文");
      await expect(directory).toBeVisible();
      await expect(sourceEntry).toBeVisible();
      offPage = false;
      await frame.getByRole("button", { name: "刷新进度" }).click();
      await frame.getByRole("button", { name: "返回工作列表" }).click();
      await expect(page).not.toHaveURL(
        /root=|evidence_page=|detail=|output_id=|turn_id=/,
      );
      await expect(
        frame.getByRole("heading", { name: /^接入请求/ }),
      ).toBeVisible();
      if (missing) expect(taskReads).toBe(0);
      else {
        record.data.status = "running";
        remaining = 2;
        await openWork(page, root);
        await tab("工作流程").click();
        await expect(panel("工作流程")).toContainText(
          "自动恢复已停止，技术重试剩余 2 次",
        );
        await expect(frame.locator(".workflow-step-toggle")).toContainText(
          "失败",
        );
        remaining = 0;
        await frame.getByRole("button", { name: "刷新进度" }).click();
        await expect(panel("工作流程")).toContainText("自动技术重试剩余 0 次");
        await tab("工作流程").press("ArrowRight");
        await expect(tab("材料")).toHaveAttribute("aria-selected", "true");
        await tab("材料").press("End");
        await expect(tab("执行记录")).toHaveAttribute("aria-selected", "true");
        await tab("执行记录").press("Home");
        await expect(
          frame
            .getByRole("tablist", { name: "执行详情" })
            .getByRole("tab")
            .first(),
        ).toHaveAttribute("aria-selected", "true");
      }
    },
  );

test("接入首页合并服务与旧事项的核心结论，不逐项读详情或展示办理控件", async ({
  page,
}) => {
  await page.goto("/?domain=domain-onboarding");
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await frame.getByLabel("项目名称").fill("接入请求总览");
  const service = "domain-onboarding.lifecycle";
  const subjects = [
    ["现场日报", "completed"],
    ["编号归一", "waiting_confirmation"],
    ["天气指引", "failed"],
    ["用量报表", "completed"],
    ["旧版账单", "cancelled"],
  ];
  const records = subjects.map(([title], i) => ({
    id: crypto.randomUUID(),
    root: crypto.randomUUID(),
    type_ref:
      i === 3
        ? "domain-onboarding.onboarding:3"
        : "domain-onboarding.application:1",
    data: { title },
  }));
  const hits: string[] = [];
  await page.context().route("**/rpc", (route) => {
    const { method, params: p, id } = operationCall(route.request());
    const ok = (result: unknown) =>
      route.fulfill({ json: { jsonrpc: "2.0", id, result } });
    if (method === "query.domain.entities")
      return ok({
        records: records.flatMap((item) => [
          item,
          {
            type_ref: "domain-onboarding.tracking:1",
            data: { matter: item.id, execution: item.root },
          },
        ]),
      });
    if (method === "query.project_workflow_summary" && p.view === "execution") {
      hits.push("summary");
      return ok({
        records: records.map((row, i) => ({
          id: row.root,
          data: { owner_id: row.id, status: subjects[i][1] },
        })),
        total: records.length,
        execution_info: { [records[0].root]: { completion_id: "valid" } },
      });
    }
    if (method === "service.list_requests") {
      hits.push(p.service);
      return ok({
        items:
          p.service !== service
            ? []
            : [
                {
                  service,
                  request_id: records[3].id,
                  input: { title: "用量报表" },
                  created_at: 400,
                  status: "completed",
                  result: {
                    business_id: "usage",
                    package_version: "1.0.0",
                    first_use_ref: "ok",
                    deployment_ref: "active",
                  },
                },
                {
                  service,
                  request_id: crypto.randomUUID(),
                  input: { title: "周报统计" },
                  created_at: 300,
                  status: "waiting_interaction",
                  interaction: { data: { title: "等待业务签署" } },
                },
              ],
      });
    }
    if (
      [
        "query.workflow_release",
        "service.get",
        "query.workflow_materials",
        "query.workflow_instance",
      ].includes(method)
    )
      hits.push("detail");
    return route.fallback();
  });
  await frame.getByRole("button", { name: "新建接入项目" }).click();
  await expect(
    frame.getByRole("heading", { name: "接入请求 · 6" }),
  ).toBeVisible();
  const list = frame.locator(".intake-summary");
  await expect(list).toHaveCount(6);
  await expect(list.getByRole("button", { name: "查看详情" })).toHaveCount(3);
  await expect(list.getByRole("button", { name: "继续办理" })).toHaveCount(3);
  for (const [title, conclusion] of [
    ["现场日报", "已验收"],
    ["编号归一", "待确认"],
    ["天气指引", "执行失败"],
    ["用量报表", "首单已核验，交接完成"],
    ["周报统计", "等待业务签署"],
    ["旧版账单", "已取消"],
  ]) {
    await expect(list.filter({ hasText: title })).toContainText(conclusion);
  }
  await expect(frame.getByRole("button", { name: "补充与确认" })).toHaveCount(
    0,
  );
  await expect(frame.getByLabel("事项名称")).not.toBeVisible();
  expect(hits).not.toContain("detail");
  expect(hits).toContain(service);
  expect(hits.filter((h) => h === "summary")).toHaveLength(1);
  await captureWorkbench(page, "intake");
});

test("确认定义后卡片留在待办里，并由页面自己发出研发授权", async ({ page }) => {
  await page.goto("/?domain=domain-onboarding");
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await frame.getByLabel("项目名称").fill("定义签署");
  await frame.getByRole("button", { name: "新建接入项目" }).click();
  await expect(frame.getByLabel("事项名称")).toBeVisible();
  const [root, owner, execution, confirmation] = Array.from({ length: 4 }, () =>
    crypto.randomUUID(),
  );
  const team = crypto.randomUUID();
  const record = {
    id: root,
    name: "点检日报接入",
    revision: 3,
    data: { owner_id: owner, status: "running" },
  };
  const counts = { total: 4, completed: 1, running: 0, waiting: 1, failed: 0 };
  let signed = false;
  let finished = false;
  const grants: any[] = [];
  const list = ["一项"];
  await page.context().route("**/rpc", (route) => {
    const { id, method, params: p } = operationCall(route.request());
    const ok = (result: unknown) =>
      route.fulfill({ json: { jsonrpc: "2.0", id, result } });
    if (method === "query.project_workflow_summary" && p.view === "execution")
      return ok({ records: [record], total: 1 });
    if (method === "query.domain.entity")
      return ok({
        id: owner,
        project_id: p.project_id,
        type_ref: "domain-onboarding.onboarding:11",
        data: { title: "点检日报接入", request: "生成日报", materials: [] },
      });
    if (method === "query.workflow_progress")
      return ok({ record, project_id: p.project_id, counts, stages: [] });
    if (method === "query.orchestration" && p.root_instance_id === root)
      return ok({
        record: { id: "controller", revision: 1, data: { status: "active" } },
        messages: ["已验收", "已委托研发"].map((content_excerpt, index) => ({
          id: `message-${index}`,
          session_id: "session",
          turn_id: `turn-${index}`,
          content_excerpt,
        })),
      });
    if (method === "workflow.step.confirm") {
      signed = true;
      return ok({ id: confirmation });
    }
    if (method === "domain.entity.put") {
      grants.push(p);
      return ok({ id: p.entity_id, revision: 1 });
    }
    if (method === "query.workflow_release")
      return ok({
        progress: {
          status: finished ? "completed" : "running",
          mode: "按工作流调度",
          coordinator: "团队主管",
          // The plan a manager composes has this one stage, whatever the work.
          stages: [{ name: "目标交付", done: finished, current: !finished }],
          current: finished
            ? null
            : { operation: "implement", role: "role:1", status: "running" },
          steps: [
            ["definition", "onboarding_definition:9", true],
            ["implement", "onboarding_implementation:3", finished],
            ["build", "candidate:1", finished],
            ["handover", "first_review:4", finished],
          ].map(([name, delivery, done]) => ({
            name,
            status: done ? "completed" : "queued",
            delivers: [`domain-onboarding.${delivery}`],
          })),
        },
        // The same package built twice is one product.
        builds: finished
          ? ["first", "second"].map((build_id) => ({
              value: {
                build_id,
                domain: "daily-report",
                manifest: {
                  archive_sha256: "same",
                  domain: { id: "daily-report", version: "1.0.0" },
                },
                baseline: { active: null, projects: [], impacts: [] },
                trial: { cases: [] },
                sample: { material_id: "sample", name: "sample.json" },
                archive: { material_id: "archive", name: "package.zip" },
              },
            }))
          : [],
        decisions: [
          {
            name: "领域包定义",
            kind: "definition",
            unified: true,
            output: "definition-output",
            outputs: { result: "definition-output" },
            instance_id: root,
            execution_id: execution,
            step: "definition",
            revision: 3,
            input_digest: "digest",
            accept_result: true,
            status: signed ? "completed" : "waiting_confirmation",
            signed,
            confirmation_id: signed ? confirmation : null,
            audit: { ready: true },
            authorization: grants.length
              ? { destination: team, environment: "managed" }
              : null,
            data: {
              summary: "一个服务，一张日报",
              delivery_route: "delegated",
              objects: list,
              roles: list,
              workflows: list,
              capabilities: list,
              deliveries: list,
              acceptance: list,
            },
          },
          ...(finished
            ? [
                {
                  name: "上线决定",
                  kind: "release",
                  output: "release-output",
                  instance_id: root,
                  execution_id: "release-execution",
                  status: "completed",
                  signed: true,
                  confirmation_id: "release-confirmation",
                  decided_by: { kind: "delegate", on_behalf_of: "local-owner" },
                  at: 1_766_600_000_000,
                  data: { summary: "可以上线" },
                },
              ]
            : []),
        ],
        items: finished
          ? [
              {
                revision: 1,
                value: {
                  state: "handed_over",
                  project: "target",
                  first: { verified_at: 1_766_700_000_000 },
                  candidate: {
                    domain: "daily-report",
                    title: "点检日报",
                    plan: { kind: "service" },
                    archive: { sha256: "a" },
                  },
                },
              },
            ]
          : [],
        approval_grant: finished
          ? {
              granted_by: { subject_id: "local-owner" },
              granted_at: 1_766_500_000_000,
            }
          : null,
      });
    return route.fallback();
  });
  await openWork(page, root);
  const todo = frame.getByRole("region", { name: "需要您处理" });
  await todo.getByLabel("研发项目编号").fill(team);
  await todo.getByRole("button", { name: "接纳并授权研发" }).click();
  await expect.poll(() => grants.length).toBe(1);
  expect(grants[0]).toMatchObject({
    entity_id: confirmation,
    type_ref: "domain-onboarding.authorization:1",
    data: {
      destination: team,
      environment: "managed",
      scope: "synthetic_only",
    },
  });
  // Granted, nothing is left to do about it.
  await expect(
    frame.locator("summary", { hasText: "确认领域包定义" }),
  ).toBeVisible();
  await expect(todo).toHaveCount(0);
  const phases = frame.getByRole("region", { name: "接入进度" });
  await expect(phases.getByRole("heading")).toHaveText(
    "实现与工程交付 · 执行中",
  );
  await expect(phases.locator("li small")).toHaveText([
    "已完成",
    "当前阶段",
    "未开始",
    "未开始",
  ]);
  finished = true;
  await page.reload();
  await expect(phases.getByRole("heading")).toHaveText("接入已完成");
  await expect(phases.locator("li small")).toHaveText(
    Array.from({ length: 4 }, () => "已完成"),
  );
  await expect(phases).not.toContainText("目标交付");
  // Finished work offers its product on the documents page, and tells here what was done.
  await expect(frame.locator("summary", { hasText: "试装成品" })).toHaveCount(
    0,
  );
  await expect(frame.locator(".manager-section > summary > strong")).toHaveText(
    [
      "静默审批授权",
      "确认领域包定义",
      "跨项目委托与待办",
      "批准上线",
      "上线与首单",
      "团队主管最近回复",
    ],
  );
  const replies = frame.locator("details.manager-section", {
    hasText: "团队主管最近回复",
  });
  await expect(replies.locator("summary")).toContainText("2 条");
  await expect(replies).not.toHaveAttribute("open");
  await replies.locator("summary").click();
  await expect(replies.locator(".notice")).toHaveText(["已委托研发", "已验收"]);
  await replies.locator("summary").click();
  const settled = frame.locator(".manager-section", {
    hasText: "确认领域包定义",
  });
  await settled.locator("summary").first().click();
  await expect(settled).toContainText("一个服务，一张日报");
  await expect(settled).toContainText("业务范围、规则和验收样例");
  await expect(
    settled.getByRole("link", { name: "在材料页查看全文与依据" }),
  ).toBeVisible();
  await expect(settled.locator("pre")).toHaveCount(0);
  await captureWorkbench(page, "onboarding-timeline");
  for (const [link, tab] of [
    ["查看工作流程", "工作流程"],
    ["查看全部材料", "材料"],
  ]) {
    await phases.getByRole("button", { name: link, exact: true }).click();
    await expect(
      frame.getByRole("tab", { name: tab, exact: true }),
    ).toHaveAttribute("aria-selected", "true");
    await frame.getByRole("tab", { name: "团队主管", exact: true }).click();
  }
  await phases.getByRole("button", { name: "刷新管理状态" }).click();
  await expect(phases.getByRole("heading")).toHaveText("接入已完成");
});
