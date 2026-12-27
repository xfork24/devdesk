// A component-level test against the isolated Control API shape. The Rust
// cluster's distributed acceptance lives in tests/entrypoints/domain_runtime.py.
import { randomUUID } from "node:crypto";
import { fileURLToPath } from "node:url";
import { expect, test, type Page } from "@playwright/test";
const scope = { project_id: "demo", service: "reports", version: 2 };
const base = "https://control.test";
async function connect(page: Page, admin: boolean, reviewer = false) {
  const token = randomUUID();
  const commands: string[] = [];
  let revision = 2;
  let answered = false;
  const item = () => ({
    request_id: "req",
    status: answered ? "completed" : "waiting_interaction",
    revision,
    interaction: answered
      ? null
      : {
          role: reviewer ? "reviewer" : "requester",
          actions: ["确认"],
          revision: 2,
          interaction_id: "question-1",
        },
    files: [
      {
        file_id: "report",
        name: "report.pdf",
        kind: "final",
        size: 55,
        sha256: "a".repeat(64),
      },
    ],
  });
  await page.route(base + "/**", async (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path !== "/rpc") {
      if (!/^\/(cluster\.html|assets\/[\w.-]+)$/.test(path))
        return route.abort();
      return route.fulfill({
        path: fileURLToPath(
          new URL("../../../web/dist/core" + path, import.meta.url),
        ),
      });
    }
    expect(route.request().headers().authorization).toBe("Bearer " + token);
    const { params, method } = route.request().postDataJSON();
    commands.push(method);
    expect(params).toMatchObject(scope);
    let result: unknown;
    // A reviewer sees a request only while it asks them something.
    if (reviewer && answered && method !== "service.respond")
      return route.fulfill({
        status: 403,
        json: { error: { data: { code: "denied" } } },
      });
    switch (method) {
      case "service.get":
        result = item();
        break;
      case "service.events":
        result = [
          {
            time_ms: 123456,
            cursor: params.cursor + 20,
            revision: params.cursor + 1,
            type: "request.started",
            epoch: params.cursor + 1,
            node: "node-" + params.cursor,
            step: params.cursor,
          },
        ];
        break;
      case "service.archive":
        expect(params.metadata_only).toBe(true);
        result = { pending: true };
        break;
      case "service.respond":
        expect(params).toMatchObject({
          request_id: "req",
          action: "确认",
          interaction_id: "question-1",
          revision: 2,
          answer: { approved: true },
        });
        expect(params.command_id).toBeTruthy();
        revision++;
        answered = true;
        result = item();
        break;
      case "service.providers":
        expect(params.step).toBe(3);
        result = {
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
        break;
      case "service.providers.update":
        expect(params).toMatchObject({
          expected_revision: 7,
          policy: {
            concurrency: 3,
            selection: { strategy: "cost", lock: { revision: "v2" } },
          },
        });
        return route.fulfill({
          status: 409,
          json: { error: { data: { code: "stale" } } },
        });
      default:
        throw new Error("Unexpected command " + method);
    }
    return route.fulfill({ json: { result } });
  });
  await page.goto(base + "/cluster.html");
  await page.getByLabel("项目").fill(scope.project_id);
  await page.getByLabel("服务", { exact: true }).fill(scope.service);
  await page.getByLabel("服务版本").fill(String(scope.version));
  await page.getByLabel("访问令牌").fill(token);
  if (admin) await page.getByLabel("视图").selectOption("admin");
  await page.getByText("进入工作台").click();
  await page.getByLabel("调用编号").fill("req");
  await page.getByText("查看调用").click();
  await expect(page.getByText("2 条记录")).toBeVisible();
  await expect(page.getByText("SHA-256 " + "a".repeat(64))).toBeVisible();
  expect(
    await page.evaluate(() => [localStorage.length, sessionStorage.length]),
  ).toEqual([0, 0]);
  expect(page.url()).toBe(base + "/cluster.html");
  return commands;
}
test("owner answers a pinned interaction without reading deployment metadata", async ({
  page,
}) => {
  const commands = await connect(page, false);
  await expect(page.getByText(/node-1/)).toHaveCount(0);
  await page.getByLabel("答复内容", { exact: false }).fill('{"approved":true}');
  await page.getByRole("button", { name: "确认" }).click();
  await expect(page.getByText("已完成")).toBeVisible();
  expect(commands).not.toContain("service.archive");
  await page.getByText("断开连接").click();
  await expect(page.getByLabel("访问令牌")).toHaveValue("");
});
test("an answer that was accepted is not followed by an error", async ({
  page,
}) => {
  await connect(page, false, true);
  await page.getByLabel("答复内容", { exact: false }).fill('{"approved":true}');
  await page.getByRole("button", { name: "确认" }).click();
  await expect(page.getByRole("status")).toContainText("答复已生效");
  await expect(page.getByRole("alert")).toHaveCount(0);
});
test("admin inspects attempts, archive, binding and handles a stale update", async ({
  page,
}) => {
  const commands = await connect(page, true);
  await expect(page.getByText(/node-1/)).toBeVisible();
  await expect(page.getByText(/尚未归档/)).toBeVisible();
  await page.getByLabel("OCR 步骤").fill("3");
  await page.getByText("读取部署策略").click();
  await expect(page.getByText(/已锁定 Fast/)).toBeVisible();
  await expect(page.getByText(/Other/)).toBeVisible();
  await page.getByLabel("项目并发").fill("3");
  await page.getByLabel("锁定版本").fill("v2");
  await page.getByLabel("选择依据").selectOption("cost");
  await page.getByText("保存策略").click();
  await expect(page.getByRole("alert")).toContainText("请刷新");
  expect(commands.filter((x) => x === "service.providers.update")).toHaveLength(
    1,
  );
});
