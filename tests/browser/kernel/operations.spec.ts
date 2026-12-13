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
