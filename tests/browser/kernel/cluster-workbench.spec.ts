// What a requester, a reviewer and an administrator find on the cluster page, against a Control
// that answers in the shape of the real one. The cluster itself is accepted in
// tests/entrypoints/runtime_desk.py and domain_runtime.py.
import { expect, test } from "@playwright/test";
import { Control, refuse, stopped } from "./cluster-control";

function question(control: Control) {
  const interaction = {
    interaction_id: "question-1",
    revision: 2,
    role: control.role,
    actions: ["approve", "return"],
    schema: {
      type: "object",
      properties: { reason: { type: "string" } },
      required: [],
    },
    data: { label: "复核计算书", question: "结论是否成立？" },
  };
  control.approvals = [
    {
      kind: "question",
      request_id: "req",
      key: "question-1",
      version: "question-1.2",
      asked_by: "li",
      since: 1,
      expired: false,
      blocked: null,
      decisions: interaction.actions,
      request: {
        request_id: "req",
        status: "waiting_interaction",
        interaction,
        files: [],
        input: { title: "计算书" },
      },
    },
  ];
}

test("an answer that was accepted is not followed by an error", async ({
  page,
}) => {
  const control = new Control(page, "reviewer");
  question(control);
  control.replies["service.respond"] = () => {
    control.approvals = [];
    control.ring();
    // Who was only asked may not read the request any more; the receipt is all there is.
    return { request_id: "req", status: "queued", interaction: null };
  };
  await control.open();
  await expect(page.getByText("结论是否成立？")).toBeVisible();
  await page.getByLabel("审批意见").fill("数据齐全");
  await page.getByRole("button", { name: "确认并签署" }).dblclick();
  await expect(page.getByRole("status")).toContainText("答复已生效");
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(page.getByText("现在没有等您处理的事项")).toBeVisible();
  const [answer, ...others] = control.sent("service.respond");
  expect(others).toEqual([]);
  expect(answer.params).toMatchObject({
    request_id: "req",
    interaction_id: "question-1",
    revision: 2,
    action: "approve",
    answer: { reason: "数据齐全" },
  });
  expect(answer.params.command_id).toBeTruthy();
});

test("a token that is refused is told at the door and forgotten", async ({
  page,
}) => {
  const control = new Control(page, "requester");
  control.denied = true;
  await control.open();
  await expect(page.getByRole("alert")).toContainText("连接被拒绝");
  await expect(page.getByLabel("访问令牌")).toHaveValue("");
  await expect(page.getByLabel("项目")).toHaveValue("demo");
  control.denied = false;
  await control.login();
  await expect(page.getByText("zhang · 请求方")).toBeVisible();
  await page.getByRole("button", { name: "断开连接" }).click();
  await expect(page.getByLabel("访问令牌")).toHaveValue("");
});

function administer(control: Control) {
  control.replies["service.requests"] = (params) => {
    if (params.request_id === "nothing")
      return control.about({ items: [], next_cursor: null });
    const line = { ...stopped().request, message: "逆向操作被拒绝或已过期" };
    return control.about({ items: [line], next_cursor: null });
  };
  control.replies["service.review"] = () => control.about(stopped());
  control.replies["service.archive"] = { pending: true };
  control.replies["service.events"] = (params) =>
    Array.from({ length: 30 - params.cursor }, (_, n) => ({
      revision: params.cursor + n + 1,
      type: "saga.probe",
      time_ms: 1000,
      epoch: 2,
      node: "node-1",
      step: 3,
    }));
}

test("an administrator closes a residue with exactly the amount of the ledger", async ({
  page,
}) => {
  const control = new Control(page, "admin");
  administer(control);
  control.replies["service.resolve"] = () => {
    control.replies["service.review"] = () =>
      control.about({
        ...stopped({ actions: [] }),
        request: { ...stopped().request, status: "failed", revision: 31 },
      });
    control.ring();
    return { status: "failed" };
  };
  await control.open();
  await page.getByRole("button", { name: "request-1" }).click();
  const [first] = control.sent("service.requests");
  expect(first.params.responsible).toEqual([
    "operator",
    "developer",
    "counterparty",
    "compensator",
  ]);
  await expect(page.getByText("业务方核对")).toBeVisible();
  await expect(page.getByText("node-1").first()).toBeVisible();
  await page.getByRole("button", { name: "按残留金额结案…" }).click();
  const dialog = page.getByRole("dialog");
  const confirm = dialog.getByRole("button", { name: "确认残留" });
  await dialog.getByLabel("残留责任人").fill("财务 王");
  await dialog.getByLabel("原因").fill("手续费不退");
  await dialog.getByLabel("数量").fill("700");
  await confirm.click();
  expect(control.sent("service.resolve")).toEqual([]);
  await dialog.getByLabel("数量").fill("600");
  await confirm.click();
  await expect(
    page.getByRole("status").filter({ hasText: "按残留金额结案（收款）" }),
  ).toBeVisible();
  await expect(page.getByText("现在没有您可以执行的动作")).toBeVisible();
  const [command] = control.sent("service.resolve");
  expect(command.params).toMatchObject({
    request_id: "request-1",
    revision: 30,
    action: "accept_residual",
    responsible: "财务 王",
    reason: "手续费不退",
    items: [{ key: "charge-1", units: 600 }],
  });
});

test("a decision about an older state is not sent as if nothing had happened", async ({
  page,
}) => {
  const control = new Control(page, "admin");
  administer(control);
  await control.open();
  await page.getByRole("button", { name: "request-1" }).click();
  await page.getByRole("button", { name: "按残留金额结案…" }).click();
  control.replies["service.review"] = () =>
    control.about(stopped({ request: { ...stopped().request, revision: 31 } }));
  control.ring();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("alert")).toContainText("已经变化");
  await expect(dialog.getByRole("button", { name: "确认残留" })).toBeDisabled();
});

test("asking the target again meanwhile does not stop a decision", async ({
  page,
}) => {
  const control = new Control(page, "admin");
  administer(control);
  const more = (revision: number, asked: number) =>
    control.about(
      stopped({
        actions: [
          {
            action: "extend_probes",
            method: "service.transaction",
            key: "charge-1",
            revision,
            name: "charge",
            inputs: [
              { name: "limit", type: "integer", min: asked + 1 },
              { name: "until", type: "time", min: 0 },
              { name: "reason", type: "text" },
            ],
          },
        ],
      }),
    );
  control.replies["service.review"] = () => more(7, 100);
  control.replies["service.transaction"] = { op: "ok" };
  await control.open();
  await page.getByRole("button", { name: "request-1" }).click();
  await page.getByRole("button", { name: "增加查询次数…" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("已查询 100 次");
  await dialog.getByLabel("再查询几次").fill("5");
  await dialog.getByLabel("截止时间").fill("2030-01-01T10:00");
  await dialog.getByLabel("原因").fill("银行周一答复");
  control.replies["service.review"] = () => more(9, 102);
  await dialog.getByRole("button", { name: "增加查询" }).click();
  await expect(
    page.getByRole("status").filter({ hasText: "增加查询次数（收款）" }),
  ).toBeVisible();
  const [sent] = control.sent("service.transaction");
  expect(sent.params.action.command).toEqual({
    kind: "extend_probes",
    key: "charge-1",
    revision: 9,
    limit: 107,
    until: new Date("2030-01-01T10:00").getTime(),
    reason: "银行周一答复",
  });
});

test("requests are found by key, state, party and time", async ({ page }) => {
  const control = new Control(page, "admin");
  administer(control);
  await control.open();
  await page.getByRole("button", { name: "调用查询" }).click();
  await page.getByLabel("调用键").fill("order-9");
  await page.getByLabel("状态").selectOption("cancelling");
  await page.getByLabel("等待谁").selectOption("approver");
  await page.getByLabel("受理不早于").fill("2026-12-28T10:00");
  await page.getByRole("button", { name: "查找", exact: true }).click();
  await expect
    .poll(() => control.sent("service.requests").at(-1)?.params)
    .toMatchObject({
      request_key: "order-9",
      status: "cancelling",
      responsible: "approver",
      since: new Date("2026-12-28T10:00").getTime(),
    });
  await page.getByLabel("调用编号").fill("nothing");
  await page.getByRole("button", { name: "查找", exact: true }).click();
  await expect(page.getByText("没有符合条件的调用")).toBeVisible();
});

test("the state of the service explains itself, and a pause keeps its reason", async ({
  page,
}) => {
  const control = new Control(page, "admin");
  administer(control);
  let admission: Record<string, unknown> | null = null;
  control.replies["service.health"] = () => ({
    at: 60_000,
    active: 4,
    alerts: ["node_unusable"],
    limits: { queue_limit: 10 },
    counters: { running: 1 },
    progress: {},
    failing_jobs: [],
    digest: "d".repeat(64),
    admission,
    paused_by_deployment: false,
    runtimes: [
      {
        node: "runtime-7",
        at: 60_000,
        usable: false,
        since: 1,
        code: "docker_daemon_unavailable",
        message: "podman ".repeat(200),
      },
    ],
  });
  control.replies["service.admission"] = (params) => {
    admission = { ...params, revision: 1, actor: "zhang", at: 60_000 };
    return admission;
  };
  await control.open();
  await page.getByRole("button", { name: "服务状态" }).click();
  await expect(page.getByText("容器运行时没有应答")).toBeVisible();
  await expect(page.getByText("有节点不能运行处理器")).toBeVisible();
  await page.getByRole("button", { name: "暂停受理…" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("已受理的 4 个请求继续执行");
  await dialog.getByLabel("原因").fill("银行维护");
  await dialog.getByRole("button", { name: "确认暂停" }).click();
  await expect(page.getByText("原因：银行维护")).toBeVisible();
  expect(control.sent("service.admission")[0].params).toMatchObject({
    paused: true,
    expected_revision: 0,
    reason: "银行维护",
  });
  await expect(page.getByRole("button", { name: "恢复受理…" })).toBeVisible();
});

test("a stale change of the recognition policy is refused", async ({
  page,
}) => {
  const control = new Control(page, "admin");
  administer(control);
  control.replies["service.providers"] = {
    revision: 7,
    running: 1,
    reserved_micros: 200,
    policy: { concurrency: 2, enabled: true, budget_micros: 800 },
    binding: {
      provider: "Fast",
      revision: "v1",
      model: "Model",
      revision_id: 6,
      candidates: [{ index: 0, provider: "Other", reason: "budget" }],
    },
  };
  control.replies["service.providers.update"] = (_, route) =>
    route.fulfill(refuse("stale", 409));
  await control.open();
  await page.getByRole("button", { name: "OCR 部署策略" }).click();
  await page.getByLabel("OCR 步骤").fill("3");
  await page.getByRole("button", { name: "读取部署策略" }).click();
  await expect(page.getByText(/已锁定 Fast/)).toBeVisible();
  await expect(page.getByText(/Other/)).toBeVisible();
  await page.getByLabel("项目并发").fill("3");
  await page.getByLabel("锁定版本").fill("v2");
  await page.getByLabel("选择依据").selectOption("cost");
  await page.getByRole("button", { name: "保存策略" }).click();
  await expect(page.getByRole("alert")).toContainText("请按最新内容重新决定");
  const updates = control.sent("service.providers.update");
  expect(updates).toHaveLength(1);
  expect(updates[0].params).toMatchObject({
    expected_revision: 7,
    policy: {
      concurrency: 3,
      selection: { strategy: "cost", lock: { revision: "v2" } },
    },
  });
});
