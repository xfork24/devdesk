import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { test, expect } from "../support/kernel";

// Replay only the two operator-facing RPC responses. Actual projection and
// command admission have separate Rust fixtures at the transaction boundary.
test("项目待办绑定原决定版本，冲突保留输入，撤权后不再展示", async ({
  page,
}) => {
  let revision = 2,
    approved = false,
    valid = true;
  const project = "project-1";
  await page.route("**/capabilities", (route) =>
    route.fulfill({ status: 403 }),
  );
  await page.route("**/session/audit?self=1", (route) =>
    route.fulfill(
      valid
        ? {
            json: {
              subject_id: "reviewer",
              grant: { role: "approver", project_id: project, version: 3 },
              actions: [
                "query.project_workflow_summary",
                "workflow.decision.resolve",
              ],
            },
          }
        : { status: 403 },
    ),
  );
  await page.route("**/rpc", (route) => {
    const c = route.request().postDataJSON();
    const reply = (result: unknown) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: c.id, result } });
    if (c.method === "query.project_workflow_summary") {
      expect(c.params.project_id).toBe(project);
      return reply({
        project_id: project,
        tasks: approved
          ? []
          : [
              {
                root_instance_id: "work",
                title: "核对排期",
                pending: 1,
                decisions: [
                  {
                    id: "request",
                    revision,
                    status: "pending",
                    can_decide: true,
                    reason: "场次发生变化",
                    plan_revision_id: "v" + revision,
                    instance_id: "work",
                    operation: "workflow.complete",
                  },
                ],
              },
            ],
      });
    }
    if (c.method === "workflow.decision.resolve") {
      if (c.params.expected_revision === 2) {
        revision++;
        return route.fulfill({
          json: {
            jsonrpc: "2.0",
            id: c.id,
            error: { message: "变化", data: { code: "revision_conflict" } },
          },
        });
      }
      expect(c.params.target).toBe("request");
      expect(c.params.expected_revision).toBe(3);
      expect(c.params.payload.approved).toBe(false);
      expect(c.params.payload.reason).toBe("请重新核对");
      approved = true;
      return reply({ id: "resolved" });
    }
    return route.fallback();
  });
  await page.goto("/?view=operations");
  await page.getByRole("button", { name: "核对排期" }).click();
  const opinion = page.getByLabel("决定理由");
  await opinion.fill("请重新核对");
  await page.getByRole("button", { name: "拒绝" }).click();
  await expect(opinion).toHaveValue("请重新核对");
  await expect(page.getByText(/原决定已变化/)).toBeVisible();
  await expect(page.getByRole("button", { name: "拒绝" })).toBeDisabled();
  await page.getByRole("button", { name: "已核对新版本" }).click();
  await page.getByRole("button", { name: "拒绝" }).click();
  await expect.poll(() => approved).toBe(true);
  valid = false;
  await page.reload();
  await expect(page.getByText("核对排期")).not.toBeVisible();
});

test("公开试用包与工作台共用项目范围，按目标打开规划入口", async ({
  page,
  kernel,
}, info) => {
  const base = fileURLToPath(new URL("../../../", import.meta.url));
  const compile = (...args: string[]) =>
    execFileSync(
      process.execPath,
      ["sdk/domain/cli/devdesk-domain.mjs", ...args],
      { cwd: base },
    );
  const source = info.outputPath("production");
  const zip = info.outputPath("production.zip");
  compile(
    "compile-model",
    "tests/fixtures/domain-models/production.json",
    "--out",
    source,
  );
  compile("build", source, "--out", zip);
  const archive = readFileSync(zip).toString("base64");
  const rpc = async (method: string, params: object = {}) => {
    const result = await kernel.rpc(method, params);
    expect(result.error).toBeUndefined();
    return result.result!;
  };
  const review = await rpc("domain.review", { archive });
  const install = await rpc("domain.install", {
    archive,
    approved_review_digest: review.review_digest,
  });
  const active = await rpc("query.domain.active");
  const { epoch } = await rpc("domain.activate", {
    epoch: active.epoch,
    digest: install.digest,
  });
  const { id } = await rpc("domain.project.create", {
    epoch,
    command_id: randomUUID(),
    title: "试用校核",
  });
  await page.goto(`/?domain=production&project_id=${id}`);
  const home = page.frameLocator('iframe[title="制版校核"]');
  await expect(home.getByRole("tab", { name: "业务总览" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(home.getByRole("tab", { name: "制版校核" })).toBeVisible();
  await expect(home.getByRole("button", { name: "添加新业务" })).toBeDisabled();
  await expect(home.getByLabel("目标与验收条件")).toHaveCount(0);
  await page.goto(`/?view=operations&project_id=${id}`);
  await expect(page.getByText("本页没有匹配的工作。")).toBeVisible();
  await page.getByRole("link", { name: /按目标开始/ }).click();
  await expect(page).toHaveURL(/view=production.goal/);
  const goal = page.frameLocator('iframe[title="制版校核"]');
  await goal
    .getByLabel("目标与验收条件")
    .fill("根据原文核对校样，输出核对结果。");
  await goal.getByRole("button", { name: "生成计划" }).click();
  await expect(goal.getByRole("status")).toContainText("已交给调度员规划");
});

test("会签转交、撤回代理和逾期退回各用当前授权与版本", async ({ page }) => {
  let revision = 4;
  const changed: Record<string, unknown>[] = [];
  await page.route("**/capabilities", (r) => r.fulfill({ status: 403 }));
  await page.route("**/session/audit?self=1", (r) =>
    r.fulfill({
      json: {
        subject_id: "reviewer",
        grant: { role: "approver", project_id: "project", version: 4 },
        actions: [
          "query.project_workflow_summary",
          "workflow.decision.resolve",
        ],
      },
    }),
  );
  await page.route("**/rpc", (route) => {
    const c = route.request().postDataJSON();
    const reply = (result: unknown) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: c.id, result } });
    if (c.method === "query.project_workflow_summary")
      return reply({
        tasks:
          revision > 6
            ? []
            : [
                {
                  root_instance_id: "work",
                  title: "制版校核",
                  pending: 1,
                  decisions: [
                    {
                      id: "decision",
                      revision,
                      status: "pending",
                      reason: "请核对标题",
                      plan_revision_id: "p",
                      operation: "confirm",
                      can_delegate: revision === 4,
                      can_decide: revision !== 5,
                      can_revoke: revision === 5,
                      delegated_by: revision === 5 ? "reviewer" : null,
                      delegated_to: revision === 5 ? "second" : null,
                      delegate_until: changed[0]?.delegate_until,
                      approvals: 1,
                      minimum_approvals: 2,
                      requires_escalation: revision === 6,
                    },
                  ],
                },
              ],
      });
    expect(c.method).toBe("workflow.decision.resolve");
    expect(c.params.expected_revision).toBe(revision++);
    changed.push(c.params.payload);
    return reply({ id: "decision" });
  });
  await page.goto("/?view=operations&root=work");
  await expect(page.getByText(/已签 1 \/ 2/)).toBeVisible();
  const reason = page.getByLabel("决定理由");
  await reason.fill("由替班负责人核对");
  await page.getByText("转交独立审批人").click();
  await page.getByLabel("受托人编号").fill("second");
  const time = new Date(Date.now() + 3600000);
  const local = new Date(time.getTime() - time.getTimezoneOffset() * 60000)
    .toISOString()
    .slice(0, 16);
  await page.getByLabel("代理截止时间").fill(local);
  await page.getByRole("button", { name: "确认转交" }).click();
  await expect(page.getByText(/已转交给 second/)).toBeVisible();
  expect(changed[0]).toEqual({
    delegate_until: new Date(local).getTime(),
    delegate_to: "second",
    reason: "由替班负责人核对",
  });
  await expect(page.getByRole("button", { name: "批准" })).toHaveCount(0);
  await reason.fill("已恢复值班");
  await page.getByRole("button", { name: "撤回代理" }).click();
  await expect(page.getByText(/仅允许退回/)).toBeVisible();
  expect(changed[1]).toEqual({ revoke_delegation: true, reason: "已恢复值班" });
  await expect(page.getByRole("button", { name: "批准" })).toHaveCount(0);
  await reason.fill("已过期限，请重提");
  await page.getByRole("button", { name: "退回" }).click();
  await expect(page.getByText(/工作已处理/)).toBeVisible();
  expect(changed[2]).toEqual({ approved: false, reason: "已过期限，请重提" });
});

test("项目独立翻页，委托和代理跟随各自主流程，未受理的工作可以处理", async ({
  page,
}) => {
  const projects = Array.from({ length: 7 }, (_, i) => ({
    id: "id" + i,
    title: "项目" + i,
  }));
  const ticket = {
    key: "ticket",
    revision: 3,
    value: {
      source: "id0",
      root: "id0-10",
      target_root: "id1-0",
      status: "accepted",
      id: "ticket",
      request: { request_key: "交付清单", destination: "id1" },
    },
  };
  let accepted = false;
  await page.route("**/session/audit?self=1**", (route) =>
    route.fulfill({ json: { operator: true, subject_id: "operator" } }),
  );
  await page.route("**/rpc", (route) => {
    const { params: p, method, id } = route.request().postDataJSON();
    const ok = (result: unknown) =>
      route.fulfill({ json: { jsonrpc: "2.0", id, result } });
    const project = p.project_id;
    const start = p.offset ?? 0;
    if (method === "query.project_directory")
      return ok({
        projects: projects.slice(p.project_offset, p.project_offset + p.limit),
        total_projects: projects.length,
      });
    if (method === "query.workflow_delegation") {
      if (project === "id0" && p.view === "sent")
        return ok({ items: [ticket] });
      if (project === "id1" && p.view === "received")
        return ok({ items: [ticket] });
      if (project === "id2" && p.view === "received" && !accepted)
        return ok({
          items: [
            {
              key: "pending",
              revision: 1,
              value: {
                id: "pending",
                source: "id1",
                root: "id1-0",
                status: "received",
                request: { request_key: "新委托" },
              },
            },
          ],
        });
      return ok({ items: [] });
    }
    if (method === "workflow.delegation.accept") {
      expect(p.project_id).toBe("id2");
      expect(p.delegation_id).toBe("pending");
      expect(p.expected_revision).toBe(1);
      accepted = true;
      return ok({});
    }
    if (method === "query.project_workflow_summary") {
      if (start) expect(p.snapshot).toBe(33);
      const items = Array.from(
        { length: project === "id0" ? 11 : 1 },
        (_, i) => ({
          root_instance_id: project + "-" + i,
          title: project + " 工作 " + i,
          status: "running",
          cancel_requested: project === "id0" && i === 10,
          revision: 1,
          ...(p.root_instance_id
            ? {
                mode: "manual",
                controllers: [
                  { id: "controller", session_id: "managed", epoch: 1 },
                ],
                actions: Array.from({ length: 11 }, (_, index) => ({
                  id: String(index),
                  operation: "操作记录" + index,
                  actor: "operator",
                  at: Date.now(),
                })),
                steps: Array.from({ length: 11 }, (_, index) => ({
                  id: String(index),
                  step: "流程步骤" + index,
                  status: "completed",
                })),
                usage: {
                  scope_totals: {
                    turn_count: 51,
                    observed_calls: 51,
                    known_tokens: 0,
                    unknown_cost_turns: 0,
                    known_micros_by_currency: {},
                  },
                  turns: [
                    {
                      turn_id: "turn",
                      session_round: 1,
                      interaction_wait_ms: 2500,
                      step_execution_id: "step",
                      workflow_wait_ms: 18001,
                      workflow_waits: [{ reason: "awaiting_acceptance" }],
                      totals: {
                        known_tokens: 1200,
                        input_tokens: 1100,
                        cached_input_tokens: 100,
                        output_tokens: 100,
                        observed_calls: 2,
                      },
                      unknown_reason: "price_unavailable",
                      status: "completed",
                      agent: p.cursor?.after === "50" ? "最后一轮" : "第一轮",
                    },
                  ],
                  next_cursor: p.cursor
                    ? null
                    : { after: "50", through: 1, proof: "test" },
                },
              }
            : {}),
          decisions:
            project === "id1"
              ? [{ delegated_to: "审核人", status: "pending", id: "approval" }]
              : [],
        }),
      );
      return ok({
        tasks: p.root_instance_id
          ? items.filter((item) => item.root_instance_id === p.root_instance_id)
          : items.slice(start, start + p.limit),
        snapshot: 33,
        next_offset: start + p.limit < items.length ? start + p.limit : null,
      });
    }
    return route.fallback();
  });
  await page.goto("/?view=operations");
  const section = (n: number) =>
    page.locator(".work-project").filter({
      has: page
        .locator("summary")
        .filter({ hasText: new RegExp("^项目" + n + "$") }),
    });
  const first = section(0),
    second = section(1);
  await expect(page.locator(".work-project")).toHaveCount(6);
  await expect(page.getByText("跨项目委托与待办")).toHaveCount(0);
  await expect(first.locator(".work-row")).toHaveCount(10);
  await expect(first.locator(".work-ticket")).toHaveCount(0);
  await expect(second.locator(".work-row")).toHaveCount(1);
  await expect(second.locator(".work-ticket > summary")).toContainText(
    "来自 项目0",
  );
  await expect(second.locator(".work-status")).toContainText("代理");
  await first.getByRole("button", { name: "下一页工作" }).click();
  await expect(first.locator('[data-status="取消中"]')).toBeVisible();
  await expect(
    first.getByRole("button", { name: "删除工作 · id0 工作 10" }),
  ).toBeDisabled();
  await expect(first.locator(".work-row")).toHaveCount(1);
  await expect(first.locator(".work-ticket > summary")).toContainText(
    "发往 项目1",
  );
  await first.locator(":scope > summary").click();
  await expect(first.locator(".work-row")).toBeHidden();
  await first.locator(":scope > summary").click();
  await expect(first.locator(".work-ticket > summary")).toBeVisible();
  await expect(second.getByText("id1 工作 0")).toBeVisible();
  await section(2).locator(".work-ticket > summary").click();
  await section(2).getByRole("button", { name: "受理委托" }).click();
  await expect.poll(() => accepted).toBe(true);
  await expect(section(2).locator(".work-ticket")).toHaveCount(0);
  await first.getByRole("button", { name: "id0 工作 10", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "id0 工作 10" }),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: "暂停工作" })).toHaveCount(0);
  await page.reload();
  await expect(page.getByText("Agent 双向通信")).toHaveCount(0);
  await expect(page.getByText("执行与决定记录")).toHaveCount(0);
  await expect(page.getByText("步骤处理与原始交付")).toBeVisible();
  await page.getByText("决定与操作记录", { exact: true }).click();
  await page.getByRole("button", { name: "下一页决定与操作记录" }).click();
  await expect(page.getByText(/操作记录10 ·/)).toBeVisible();
  await page.getByText(/用量与等待/).click();
  const ledger = page.getByRole("table", { name: "逐轮用量与等待" });
  for (const text of [
    "第一轮 · 第 1 轮",
    "1,200",
    "缓存 100",
    "2.5 秒",
    "18.001 秒",
    "等待验收",
    "缺少单价",
  ])
    await expect(ledger).toContainText(text);
  await page.getByRole("button", { name: "下一页用量" }).click();
  await expect(page.getByText(/最后一轮/)).toBeVisible();
  await page.getByRole("button", { name: "上一页用量" }).click();
  await expect(page.getByText(/第一轮/)).toBeVisible();
  await page.getByRole("button", { name: "返回工作列表" }).click();
  await expect(
    first.getByRole("button", { name: "id0 工作 10", exact: true }),
  ).toBeVisible();
  await first.getByRole("button", { name: "上一页工作" }).click();
  await expect(first.locator(".work-row")).toHaveCount(10);
  await page.getByRole("button", { name: "下一页项目" }).click();
  await expect(section(6)).toBeVisible();
  await page.getByRole("button", { name: "上一页项目" }).click();
  await expect(first).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= window.innerWidth,
    ),
  ).toBe(true);
});

test("委托写明对方领域，原始记录展开后才读取", async ({ page }) => {
  const reads: Record<string, unknown>[] = [];
  await page.route("**/session/audit?self=1**", (route) =>
    route.fulfill({ json: { operator: true, subject_id: "operator" } }),
  );
  await page.route("**/rpc", (route) => {
    const { params: p, method, id } = route.request().postDataJSON();
    const ok = (result: unknown) =>
      route.fulfill({ json: { jsonrpc: "2.0", id, result } });
    if (method === "query.project_directory")
      return ok({
        projects: [{ id: "onboarding", title: "arch-utilities" }],
        total_projects: 1,
      });
    if (method === "query.project_workflow_summary")
      return ok({
        tasks: [
          {
            root_instance_id: "goal",
            title: "目标交付",
            status: "completed",
            decisions: [],
          },
        ],
        snapshot: 1,
        next_offset: null,
      });
    if (method === "query.workflow_delegation") {
      reads.push(p);
      const value = {
        id: "ticket",
        source: "onboarding",
        root: "goal",
        status: "accepted",
        request: { request_key: "arch-utilities", destination: "engineering" },
        peer: {
          project_id: "engineering",
          title: "arch-utilities",
          domain_id: "software-development",
        },
      };
      if (p.delegation_id)
        return ok({
          key: "out:ticket",
          revision: 3,
          value: {
            ...value,
            sample: "A".repeat(100_000),
            finding: "需要逐字核对的结论。".repeat(1_000),
          },
        });
      return ok({
        items:
          p.view === "sent" ? [{ key: "out:ticket", revision: 3, value }] : [],
      });
    }
    return route.fallback();
  });
  await page.goto("/?view=operations");
  const summary = page.locator(".work-ticket > summary").first();
  await expect(summary).toContainText(
    "发往 software-development · arch-utilities",
  );
  await expect(summary).not.toContainText("arch-utilities · arch-utilities");
  expect(reads.every((p) => p.summary === true && !p.delegation_id)).toBe(true);
  await summary.click();
  await page.getByText("原始委托与记录").first().click();
  const record = page.locator(".work-ticket pre").first();
  await expect(record).toContainText("编码内容共 100000 字符");
  // Written findings stay whole: somebody signs for them.
  await expect(record).toContainText("需要逐字核对的结论。".repeat(1_000));
  expect((await record.innerText()).length).toBeLessThan(12_000);
  expect(reads.at(-1)).toMatchObject({ view: "sent", delegation_id: "ticket" });
});

test("接单设置说明用途，没有入口时写明不接收委托", async ({ page }) => {
  await page.route("**/session/audit?self=1**", (route) =>
    route.fulfill({ json: { operator: true, subject_id: "operator" } }),
  );
  await page.route("**/rpc", (route) => {
    const { method, id } = route.request().postDataJSON();
    const ok = (result: unknown) =>
      route.fulfill({ json: { jsonrpc: "2.0", id, result } });
    if (method === "query.project_directory")
      return ok({
        projects: [{ id: "alone", title: "单独项目" }],
        total_projects: 1,
      });
    if (method === "query.project_workflow_summary")
      return ok({ tasks: [], snapshot: 1, next_offset: null });
    if (method === "query.workflow_delegation") return ok({ items: [] });
    return route.fallback();
  });
  await page.goto("/?view=operations");
  await page.getByRole("button", { name: "接单设置" }).first().click();
  await expect(
    page.getByText("只有当其他项目要把工作委托给本项目时才需要设置").first(),
  ).toBeVisible();
  await expect(
    page.getByText("本项目不接收其他项目的委托").first(),
  ).toBeVisible();
});

test("业务和诊断分开，首轮失败可追到后续结果、同一问题和来源", async ({
  page,
}) => {
  const project = "project-1";
  const counts = { executions: 2, waiting: 1 };
  const rows = ["second", "first"].map((id, i) => ({
    root_instance_id: id,
    improvement_kind: "diagnosis",
    improvement_request_id: "request-" + id,
    finding_id: "issue",
    finding_status: "classified",
    place: "tool:workflow.start",
    signal: "call_refused",
    form: "修订缺少原请求",
    occurrences: 4,
    attempt: 2 - i,
    status: "completed",
    created_at: 1798250180153 - i,
    origin_root_id: "work",
    origin_title: "功能开发",
    tokens: i ? 108208 : 45878,
    ...(i
      ? { result_status: "invalid_evidence", successor: "second" }
      : { result_status: "finished", category: "platform" }),
  }));
  let receipts = 0;
  let secondReads = 0;
  await page.route("**/session/audit?self=1**", (route) =>
    route.fulfill({ json: { operator: true, subject_id: "operator" } }),
  );
  await page.route("**/rpc", (route) => {
    const { params: p, method, id } = route.request().postDataJSON();
    const reply = (result: unknown) =>
      route.fulfill({ json: { jsonrpc: "2.0", id, result } });
    if (method === "query.project_directory")
      return reply({
        projects: [{ id: project, title: "诊断示例" }],
        total_projects: 1,
      });
    if (method === "query.workflow_delegation") return reply({ items: [] });
    if (method === "query.project_workflow_summary") {
      expect(p.work_kind).toBe("business");
      return reply({ tasks: [], snapshot: 1 });
    }
    if (method !== "query.workflow_improvement") return route.fallback();
    expect(p.project_id).toBe(project);
    switch (p.view) {
      case "work_counts":
        return reply(counts);
      case "executions":
        return reply({
          items: rows.filter(
            (r) => !p.result_status || p.result_status === r.result_status,
          ),
          counts,
        });
      case "execution":
        if (p.root_instance_id === "second" && ++secondReads === 1)
          return route.fulfill({
            json: {
              jsonrpc: "2.0",
              id,
              error: {
                code: -32000,
                message: "等待数据库连接超时",
                data: { code: "storage_busy" },
              },
            },
          });
        return reply({
          ...rows.find((r) => r.root_instance_id === p.root_instance_id),
          steps: [],
        });
      case "finding":
        return reply({
          id: p.id,
          revision: 1,
          data: {
            status: "classified",
            category: "platform",
            place: "tool:workflow.start",
            cause: "修订校验",
            count: 4,
          },
        });
      case "experience":
        return reply({ data: { observe: true, diagnose: true } });
      default:
        receipts++;
        return reply({
          id: p.id,
          data:
            p.id === "request-first"
              ? { reason: "原文不在证据 1" }
              : {
                  diagnosis: {
                    judgement: { cause: "缺少修改示例", proposal: "补充示例" },
                  },
                },
        });
    }
  });
  await page.goto("/?view=operations");
  await expect(
    page.getByText("系统改进 · 待您处理 1 项 · 执行 2 次"),
  ).toBeVisible();
  await page.getByRole("button", { name: "系统改进", exact: true }).click();
  await expect(page.locator(".improvement-run")).toHaveCount(2);
  expect(receipts).toBe(0);
  await page.getByLabel("执行结果").selectOption("invalid_evidence");
  await page.getByRole("button", { name: "执行记录与诊断结果" }).click();
  await expect(page.getByText("原文不在证据 1")).toBeVisible();
  await page.getByText("执行身份与用量").click();
  await expect(page.getByText(/108,208/)).toBeVisible();
  await page.getByRole("button", { name: "查看后续诊断" }).click();
  await expect(page.getByText(/Agent 判断 · 缺少修改示例/)).toBeVisible();
  expect(secondReads).toBe(2);
  if ("category" in rows[0]) rows[0].category = "unknown";
  await page.reload();
  await expect(page.getByText("诊断完成 · 归因待确认")).toBeVisible();
  await expect(page.getByText("建议 · 补充示例")).toBeVisible();
  await page.getByRole("button", { name: "关联问题" }).click();
  await expect(page.getByText("历次诊断")).toBeVisible();
  await expect(page.locator(".improvement-run")).toHaveCount(2);
  await expect(
    page.getByRole("link", { name: "来源工作" }).first(),
  ).toHaveAttribute("href", /root=work/);
  await page.getByRole("button", { name: "执行记录", exact: true }).click();
  await expect(page.getByLabel("执行结果")).toHaveValue("invalid_evidence");
});

test("审计员只读改进，审批身份无改进读取，伪造链接不能切换项目", async ({
  page,
}) => {
  const project = "granted";
  let auditor = true;
  const queries: string[] = [];
  await page.route("**/capabilities", (route) =>
    route.fulfill({ status: 403 }),
  );
  await page.route("**/session/audit?self=1**", (route) =>
    route.fulfill({
      json: {
        subject_id: "reader",
        grant: {
          project_id: project,
          role: auditor ? "auditor" : "approver",
          version: 1,
        },
        actions: [
          "query.project_workflow_summary",
          ...(auditor ? ["query.workflow_improvement"] : []),
        ],
      },
    }),
  );
  await page.route("**/rpc", (route) => {
    const { params, method, id } = route.request().postDataJSON();
    const reply = (result: unknown) =>
      route.fulfill({ json: { jsonrpc: "2.0", id, result } });
    if (method === "query.project_workflow_summary")
      return reply({ tasks: [] });
    if (method !== "query.workflow_improvement") return route.fallback();
    queries.push(params.project_id);
    if (params.view === "experience")
      return reply({ data: { observe: true, diagnose: true } });
    if (params.view === "work_counts")
      return reply({ waiting: 1, executions: 0 });
    return reply({
      items:
        params.status === "human"
          ? [
              {
                id: "issue",
                revision: 1,
                data: {
                  cause: "审计示例",
                  status: "classified",
                  category: "agent",
                  disposition: "repair",
                  place: "step:review",
                  count: 2,
                },
              },
            ]
          : [],
    });
  });
  await page.goto(
    "/?view=operations&project_id=foreign&work_kind=improvement&rsi_page=findings",
  );
  await expect(page.getByText(/审计示例/)).toBeVisible();
  await expect(page.getByRole("button", { name: "写成经验教训" })).toHaveCount(
    0,
  );
  await expect(page.getByRole("button", { name: "诊断历史" })).toBeVisible();
  expect([...new Set(queries)]).toEqual([project]);
  const before = queries.length;
  auditor = false;
  await page.reload();
  await expect(page.getByRole("region", { name: "项目工作" })).toBeVisible();
  await expect(
    page.getByRole("button", { name: "系统改进", exact: true }),
  ).toHaveCount(0);
  expect(queries).toHaveLength(before);
});
