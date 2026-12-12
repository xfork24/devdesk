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
