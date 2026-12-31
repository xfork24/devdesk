import { operationCall } from "../support/service-operation";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { softwarePackage } from "../support/artifacts";
import { shipped } from "../support/shipped";
import { expect, test } from "../support/kernel";

test.use({ domainPackages: [softwarePackage], forceDomainIframe: true });

test("接单设置登记委托入口，隔离页面分块上传、预览和签收下载", async ({
  page,
  kernel,
}) => {
  const domain_id = "software-development";
  const active = await kernel.rpc("query.domain.active", { domain_id });
  const domain_epoch = active.result!.epoch;
  const workflow_ref = (active.result!.defaults as { workflow_ref: string })
    .workflow_ref;
  expect(workflow_ref).toMatch(
    /^software-development\.workflow-feature-development:\d+$/,
  );
  const project = async (title: string) => {
    const created = await kernel.rpc("domain.project.create", {
      domain_id,
      epoch: domain_epoch,
      command_id: crypto.randomUUID(),
      title,
    });
    expect(created.error).toBeUndefined();
    return String(created.result!.id);
  };
  const project_id = await project("材料收件");
  const source = await project("委托项目");
  page.on("dialog", (d) => void d.accept());
  // Avoid contacting a real Git provider just to expose the Feature form.
  await page.route("**/rpc", async (route) => {
    const req = route.request();
    const call = req.method() === "POST" ? operationCall(req) : undefined;
    if (
      req.method() === "POST" &&
      call?.method === "query.project_configuration"
    ) {
      const response = await route.fetch();
      const json = await response.json();
      if (json.result)
        json.result.configuration = {
          data: {
            workflow_ref,
          },
        };
      return route.fulfill({ response, json });
    }
    if (req.method() !== "POST" || call?.method !== "query.workspace")
      return route.fallback();
    const response = await route.fetch();
    const json = await response.json();
    if (json.result)
      Object.assign(json.result, {
        active_project: {
          ...json.result.active_project,
          id: project_id,
          workspace_definition: {
            repository: "fixture/materials",
            mainline: "main",
          },
        },
        repository_ready: true,
        configuration_ready: true,
      });
    await route.fulfill({ response, json });
  });
  await page.goto("/?view=operations");
  const work = page.getByRole("region", { name: "项目工作" }).filter({
    has: page.getByRole("button", { name: "接单设置" }),
  });
  const board = page
    .locator("section, details, article")
    .filter({ has: page.getByText("材料收件", { exact: true }) })
    .filter({ has: work })
    .last();
  await board.getByRole("button", { name: "接单设置" }).click();
  await expect(board.getByText("接单入口（0）")).toBeVisible();
  await board.getByLabel("入口名称").fill("engineering");
  await board.getByLabel("工作类型引用").fill("software-development.feature:1");
  await board.getByLabel("工作流引用").fill(workflow_ref);
  await board.getByLabel("允许的来源项目 ID").fill(source);
  await board.getByRole("button", { name: "保存入口" }).click();
  await expect(board.getByText("接单入口（1）")).toBeVisible();
  await page.goto(`/?domain=${domain_id}&project_id=${project_id}`);
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  await expect(frame.getByText("系统改进配置").first()).toBeVisible();
  await page.getByRole("button", { name: "系统改进", exact: true }).click();
  const improvements = frame.getByRole("region", {
    name: "系统改进",
    exact: true,
  });
  await expect(improvements.getByText("待 Agent 处理（0）")).toBeVisible();
  await improvements
    .getByRole("button", { name: "执行记录", exact: true })
    .click();
  await expect(improvements.getByText("当前没有匹配的改进执行")).toBeVisible();
  await expect(frame.getByText("委托入口与回报")).toHaveCount(0);
  await page.getByRole("button", { name: "功能开发", exact: true }).click();
  await frame.getByRole("button", { name: "新 Feature", exact: true }).click();
  const bytes = Buffer.alloc(1024 * 1024 + 63, 97);
  const digest = createHash("sha256").update(bytes).digest("hex");
  const name = "材料样例.csv";
  const chunks: string[] = [];
  page.on("request", (req) => {
    const url = new URL(req.url());
    if (
      url.pathname === "/materials/chunk" &&
      req.headers()["x-devdesk-domain-bridge"]
    )
      chunks.push(url.searchParams.get("offset")!);
  });
  const responseFor = (method: string) =>
    page.waitForResponse(
      (r) =>
        new URL(r.url()).pathname === "/rpc" &&
        r.request().method() === "POST" &&
        r.request().postDataJSON().method === method,
    );
  await expect(frame.getByLabel("需求文档、样例或图片")).toBeVisible();
  const commit = responseFor("material.commit");
  await frame
    .getByLabel("需求文档、样例或图片")
    .setInputFiles({ name, mimeType: "text/csv", buffer: bytes });
  const ref = (await (await commit).json()).result;
  expect(ref).toMatchObject({ project_id, name, sha256: digest, revision: 1 });
  expect(chunks).toEqual(["0", "1048576"]);
  const forged = await kernel.rpc("material.received", {
    project_id,
    domain_epoch,
    reference: ref,
    ticket: "9999999999999.fake." + digest,
  });
  expect(forged.error).toBeTruthy();
  const preview = page.waitForResponse(
    (r) => new URL(r.url()).pathname === "/materials/content",
  );
  await frame.getByRole("button", { name: "预览", exact: true }).click();
  const part = await preview;
  expect(part.status()).toBe(206);
  expect(part.headers()["content-range"]).toBe("bytes 0-8191/" + bytes.length);
  expect(part.headers()["x-devdesk-download"]).toBeUndefined();
  await expect(frame.locator(".material-picker pre")).toContainText("aaaaa");
  const [download, received] = await Promise.all([
    page.waitForEvent("download"),
    responseFor("material.received"),
    frame.getByRole("button", { name: "下载 " + name }).click(),
  ]);
  expect(
    createHash("sha256")
      .update(readFileSync(await download.path()))
      .digest("hex"),
  ).toBe(digest);
  expect((await received.json()).result).toMatchObject({
    sha256: digest,
    project_id,
    material_id: ref.material_id,
  });
  const replaced = responseFor("material.commit");
  await frame.getByLabel("换版").setInputFiles({
    name,
    mimeType: "text/csv",
    buffer: Buffer.from("revised"),
  });
  const revision = (await (await replaced).json()).result;
  expect(revision.revision).toBe(2);
  expect(revision.material_id).not.toBe(ref.material_id);
  await frame.getByText("对比上一版").click();
  await expect(frame.getByText("文件内容已变化")).toBeVisible();
});

test("真实项目选择独立诊断 Agent，刷新后恢复平台默认，保留业务配置", async ({
  page,
  kernel,
}) => {
  const domain_id = "software-development";
  const domain_epoch = (await kernel.rpc("query.domain.active", { domain_id }))
    .result!.epoch;
  const create = async (title: string) =>
    String(
      (
        await kernel.rpc("domain.project.create", {
          domain_id,
          epoch: domain_epoch,
          command_id: crypto.randomUUID(),
          title,
        })
      ).result!.id,
    );
  const project_id = await create("诊断测试");
  const source = await create("另一个项目");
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
  const selection = async () =>
    (
      await kernel.rpc("query.project_configuration", {
        ...scope,
        view: "selection",
      })
    ).result?.configuration;
  const before = await selection();
  expect(before).toBeTruthy();
  await page.goto(`/?domain=${domain_id}&project_id=${project_id}`);
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await page.getByRole("button", { name: "项目设置", exact: true }).click();
  const selector = frame.getByLabel("问题诊断 Agent", { exact: true });
  const independent = shipped(
    "builtin-devdesk-agent-finding-diagnosis-codex-gpt-6-2-sol",
  );
  const read = async (id: string) =>
    (
      await kernel.rpc("query.workflow_improvement", {
        project_id: id,
        domain_id,
        domain_epoch,
        view: "experience",
      })
    ).result;
  const original = await read(project_id);
  // The project's manager runs on another model; the default does not follow it.
  expect(original).toMatchObject({
    diagnosis: {
      agent_ref: shipped(
        "builtin-devdesk-agent-finding-diagnosis-codex-gpt-6-3-astra",
      ),
    },
  });
  const confirmations: string[] = [];
  page.on("dialog", async (dialog) => {
    const prompt = dialog.message();
    if (
      !prompt.includes("workflow.improvement.experience") ||
      !prompt.includes(project_id)
    ) {
      await dialog.dismiss();
      return;
    }
    confirmations.push(prompt);
    await dialog.accept();
  });
  await expect(selector).toHaveValue("");
  await selector.selectOption(independent);
  await frame.getByRole("button", { name: "保存诊断设置" }).click();
  await expect
    .poll(() => read(project_id))
    .toMatchObject({
      data: { diagnosis_agent_ref: independent },
      diagnosis: { agent_ref: independent, read_only: true },
    });
  await expect
    .poll(() => read(source))
    .not.toMatchObject({ data: { diagnosis_agent_ref: independent } });
  await page.reload();
  await expect(selector).toHaveValue(independent);
  await frame.getByRole("button", { name: "恢复平台默认" }).click();
  await frame.getByRole("button", { name: "保存诊断设置" }).click();
  await expect
    .poll(() => read(project_id))
    .toMatchObject({ data: original!.data, diagnosis: original!.diagnosis });
  await expect(selector).toHaveValue("");
  expect(confirmations).toHaveLength(2);
  expect(confirmations[0]).toContain(independent);
  expect(confirmations[1]).toMatch(/"diagnosis_agent_ref":\s*null/);
  expect(await selection()).toEqual(before);
});
