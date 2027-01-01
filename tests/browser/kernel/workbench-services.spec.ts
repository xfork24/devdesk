import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "../support/kernel";

const root = fileURLToPath(new URL("../../../", import.meta.url));
test.use({
  forceDomainIframe: true,
  operatorSite: true,
  domainPackages: async ({ browserName }, use) => {
    const output = mkdtempSync(
      resolve(tmpdir(), "services-" + browserName + "-"),
    );
    try {
      const archive = resolve(output, "domain-onboarding.zip");
      execFileSync(
        process.env.DEVDESK_PYTHON || resolve(root, ".venv/bin/python"),
        [resolve(root, "plugins/domain-onboarding/build.py"), archive],
      );
      await use([archive]);
    } finally {
      rmSync(output, { recursive: true, force: true });
    }
  },
});

test("外部接入申请由隔离工作台接续，受理后可从外部取消", async ({
  kernel,
  page,
}) => {
  const invoke = async (method: string, params: object = {}) => {
    const result = await kernel.rpc(method, params);
    expect(result.error).toBeUndefined();
    return result.result!;
  };
  const { epoch, defaults } = await invoke("query.domain.active", {
    domain_id: "domain-onboarding",
  });
  const project_id = (
    await invoke("domain.project.create", {
      domain_id: "domain-onboarding",
      epoch,
      title: "接入服务",
      command_id: crypto.randomUUID(),
    })
  ).id;
  const project = await invoke("query.workspace", {
    project_id,
    domain_epoch: epoch,
  });
  const selection = defaults as Record<string, unknown>;
  await invoke("project.configuration.update", {
    project_id,
    domain_epoch: epoch,
    target: project_id,
    command_id: crypto.randomUUID(),
    expected_revision: (project.active_project as { revision: number })
      .revision,
    payload: {
      workflow_ref: selection.workflow_ref,
      standard_ref: selection.standard_ref,
      role_agent_bindings: selection.role_agent_bindings,
      orchestration: { mode: "manual" },
    },
  });
  const scope = { project_id, service: "domain-onboarding.intake", version: 1 };
  await invoke("service.publish", scope);
  const { token } = await invoke("service.grant", {
    ...scope,
    subject: "outside-user",
    source: "outside",
    role: "requester",
  });
  async function external(method: string, params: object) {
    const res = await fetch(kernel.origin + "/rpc", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        authorization: "Bearer " + token,
      },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: crypto.randomUUID(),
        method,
        params: { ...scope, ...params },
      }),
    });
    const reply = await res.json();
    expect(reply.error).toBeUndefined();
    return reply.result;
  }
  const { request_id } = await external("service.submit", {
    request_key: crypto.randomUUID(),
    interaction_mode: "interactive",
    input: { title: "多工区归集", request: "导入同一业务日的现场说明" },
  });
  await expect
    .poll(
      async () =>
        (await external("service.get", { request_id })).progress?.awaiting,
      { timeout: 30000 },
    )
    .toEqual({
      from: "reviewer",
      question: "请说明输入来源、产物、授权边界和独立验收方法。",
      answer_at: "request",
    });
  const wire: string[] = [];
  const failures: string[] = [];
  page.on("response", async (res) => {
    if (!res.url().endsWith("/rpc") || res.request().method() !== "POST")
      return;
    const body = res.request().postDataJSON();
    if (!body.domain_bridge) return;
    wire.push(body.params.operation ?? body.method);
    const value = await res.json().catch(() => null);
    if (value?.error) failures.push(body.method + " " + value.error.message);
  });
  await page.goto("/?domain=domain-onboarding&project_id=" + project_id);
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  const summary = frame
    .locator(".intake-summary")
    .filter({ hasText: "多工区归集" });
  await summary.getByRole("button", { name: "继续办理" }).click();
  await expect(page).toHaveURL(/tab=execution/);
  await expect(page).toHaveURL(new RegExp("service_request=" + request_id));
  const request = frame.getByRole("region", { name: "需要您处理" });
  await expect(request).toContainText("导入同一业务日的现场说明");
  await request
    .getByLabel(/请说明输入来源/)
    .fill("以业务编号去重，检查每日合计。");
  await request.getByRole("button", { name: "确认受理并启动" }).click();
  await expect
    .poll(
      async () =>
        (await external("service.get", { request_id })).progress
          ?.workflow_status,
      { timeout: 30000 },
    )
    .toBe("queued");
  await expect(
    frame.getByRole("button", { name: "查看办理记录" }),
  ).toBeVisible();
  expect(
    (await external("service.get", { request_id })).progress.awaiting,
  ).toBeUndefined();
  // No model runs here, so the question that the team would ask is added to the reply.
  const waiting = frame.getByRole("status", { name: "待答复的问题" });
  await expect(waiting).toHaveCount(0);
  await page.route("**/rpc", async (route) => {
    const response = await route.fetch();
    const body = await response.json().catch(() => null);
    for (const item of [body?.result, ...(body?.result?.items ?? [])])
      if (item?.request_id === request_id && item.progress)
        item.progress.awaiting = {
          from: "requester",
          question: "以哪张盘点表为准？",
          answer_at: "team",
          where: "领域接入团队的主管页",
        };
    await route.fulfill({ response, json: body });
  });
  await page.reload();
  await expect(waiting).toContainText("正在等申请人答复");
  await expect(waiting).toContainText("领域接入团队的主管页");
  await expect(waiting).toContainText("以哪张盘点表为准？");
  await page.unroute("**/rpc");
  expect(wire).toContain("matter.list");
  expect(wire).toContain("service.respond");
  expect(wire).not.toContain("query.domain.entities");
  await external("service.cancel", {
    request_id,
    command_id: crypto.randomUUID(),
  });
  await expect
    .poll(async () => (await external("service.get", { request_id })).status)
    .toBe("cancelled");
  await expect(frame.getByRole("region", { name: "办理状态" })).toContainText(
    "已取消",
  );
  await frame.getByRole("button", { name: "返回接入列表" }).click();
  await expect(summary.getByText(/已取消/)).toBeVisible();
  await expect(summary.getByRole("button", { name: "查看详情" })).toBeVisible();
  expect(failures).toEqual([]);
});

test("按接入请求确认删除，取消确认不改数据，刷新后保留同名的另一单", async ({
  page,
  kernel,
}) => {
  const invoke = async (method: string, params: object = {}) => {
    const reply = await kernel.rpc(method, params);
    expect(reply.error).toBeUndefined();
    return reply.result!;
  };
  const domain_id = "domain-onboarding";
  const { epoch } = await invoke("query.domain.active", { domain_id });
  const { id: project_id } = await invoke("domain.project.create", {
    domain_id,
    epoch,
    title: "test-services",
    command_id: crypto.randomUUID(),
  });
  const scope = { project_id, service: "domain-onboarding.intake", version: 1 };
  const create = async () =>
    (
      await invoke("service.submit", {
        ...scope,
        request_key: crypto.randomUUID(),
        interaction_mode: "interactive",
        input: { title: "同名事项", request: "核对一份登记表" },
      })
    ).request_id;
  const keep = await create();
  const remove = await create();
  const list = async () =>
    (await invoke("service.list_requests", scope)).items as {
      request_id: string;
      status: string;
    }[];
  await expect
    .poll(
      async () =>
        (await list()).filter((item) => item.status === "waiting_interaction")
          .length,
    )
    .toBe(2);
  await page.goto("/?domain=" + domain_id + "&project_id=" + project_id);
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  const rows = frame.locator(".intake-summary");
  await expect(rows).toHaveCount(2);
  await expect(
    page.getByLabel("当前项目").locator("option:checked"),
  ).toHaveText("test-services");
  const button = rows
    .first()
    .getByRole("button", { name: "删除", exact: true });
  const confirm = async (accept: boolean) => {
    const question = page.waitForEvent("dialog");
    const click = button.click();
    const dialog = await question;
    const message = dialog.message();
    if (accept) await dialog.accept();
    else await dialog.dismiss();
    await click;
    expect(message).toContain("无法撤销");
    expect(message).toContain(String(remove));
  };
  await confirm(false);
  await expect(button).toBeEnabled();
  expect(await list()).toHaveLength(2);
  await confirm(true);
  await expect(rows).toHaveCount(1, { timeout: 30000 });
  await page.reload();
  await expect(rows).toHaveCount(1);
  expect((await list()).map((item) => item.request_id)).toEqual([keep]);
  await expect(
    frame.getByRole("heading", { name: "接入请求 · 1" }),
  ).toBeVisible();
});
