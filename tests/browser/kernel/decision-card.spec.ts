import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { Page } from "@playwright/test";
import { expect, test, type Kernel } from "../support/kernel";
import { decisionAuthor } from "../../../web/src/kit/decision-author";

const root = fileURLToPath(new URL("../../../", import.meta.url));
test.use({
  offlineDocker: true,
  domainPackages: async ({ browserName }, use) => {
    const dir = mkdtempSync(resolve(tmpdir(), "decision-" + browserName + "-"));
    try {
      const build = (...args: string[]) =>
        execFileSync("node", [
          resolve(root, "sdk/domain/cli/devdesk-domain.mjs"),
          ...args,
        ]);
      const source = resolve(dir, "source");
      const archive = resolve(dir, "services.zip");
      build("init", "acme.tools", source, "--layout", "v3");
      build("add-service", "echo", source);
      build("build", source, "--out", archive);
      await use([archive]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
});

type Opinion = Record<string, unknown>;
const opinion = (more: Opinion = {}): Opinion => ({
  schema_version: 1,
  decision_point: "acceptance",
  conclusion: "accept",
  reasons: ["平台凭据 6 项全部通过"],
  criteria: [
    {
      id: "acceptance.build",
      title: "构建与签署绑定",
      verdict: "passed",
      evidence: ["平台回执已核对"],
    },
    {
      id: "B1",
      title: "两份材料合并",
      verdict: "passed",
      evidence: ["独立评审已核对"],
    },
  ],
  blocking: [],
  deferred: [{ item: "正式服务的首单", owner_step: "handover" }],
  ...more,
});

/** A pending signature as the Host serves it; answers are recorded. */
async function pending(
  page: Page,
  kernel: Kernel,
  interaction: Record<string, unknown>,
) {
  const domain_id = "acme.tools";
  const active = await kernel.rpc("query.domain.active", { domain_id });
  const project = await kernel.rpc("domain.project.create", {
    domain_id,
    epoch: active.result!.epoch,
    title: "验收",
    command_id: crypto.randomUUID(),
  });
  expect(project.error).toBeUndefined();
  const answers: Record<string, unknown>[] = [];
  const item = {
    request_id: "request-1",
    status: "waiting_interaction",
    revision: 4,
    created_at: Date.now(),
    files: [
      {
        file_id: "draft",
        name: "approver-acceptance-v1.json",
        kind: "intermediate",
        revision: 1,
      },
    ],
    progress: {
      title: "示例接入",
      stage: "等待H2 业务验收",
      model_revision: 1,
    },
    interaction: {
      interaction_id: "todo",
      revision: 4,
      role: "approver",
      data: {
        label: "H2 业务验收",
        title: "示例接入",
        question: "请核对意见后决定。",
        file_id: "draft",
        sha256: "ab".repeat(32),
      },
      schema: {
        type: "object",
        properties: {
          reason: { type: "string", maxLength: 2000 },
          target: { enum: ["implementation", "model"] },
          retest: { type: "object" },
        },
      },
      ...interaction,
    },
  };
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    const reply = (result: unknown) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    if (call.method === "service.list_requests")
      return reply({ items: [item], next_cursor: null });
    if (call.method === "service.respond") {
      answers.push(call.params);
      return reply(item);
    }
    return route.fallback();
  });
  await page.goto(
    "/?domain=acme.tools&view=service%3Aacme.tools.echo%401&project_id=" +
      String(project.result!.id),
  );
  const todo = page.getByRole("region", { name: "H2 业务验收" });
  await expect(todo).toBeVisible();
  return { todo, answers };
}

function offered(value: Opinion, actions: string[], data = {}) {
  return {
    actions,
    data: {
      label: "H2 业务验收",
      title: "示例接入",
      question: "请核对意见后决定。",
      file_id: "draft",
      sha256: "ab".repeat(32),
      opinion: value,
      ...data,
    },
  };
}

test("意见在最上面，一个按钮接纳，明细收起", async ({ page, kernel }) => {
  const { todo, answers } = await pending(
    page,
    kernel,
    offered(opinion(), ["approve", "return", "explain"], {
      accept_label: "接纳并授权研发",
      grants: "接纳后同时授权默认范围内的研发。",
    }),
  );
  const said = todo.getByRole("region", { name: "验收意见" });
  await expect(said).toContainText("建议接纳");
  await expect(said).toContainText("判据 2/2 通过");
  await expect(said).toContainText("平台凭据 6 项全部通过");
  await expect(said).toContainText("正式服务的首单（handover）");
  await expect(said.getByRole("table")).toBeHidden();
  await said.getByText("逐条判据与依据").click();
  await expect(said.getByRole("row", { name: /构建与签署绑定/ })).toBeVisible();
  await expect(todo).toContainText("接纳后同时授权默认范围内的研发");
  const accept = todo.getByRole("button", {
    name: "接纳并授权研发",
    exact: true,
  });
  const [opinionBox, acceptBox] = await Promise.all([
    said.boundingBox(),
    accept.boundingBox(),
  ]);
  expect(opinionBox!.y).toBeLessThan(acceptBox!.y);
  await expect(todo.getByLabel("审批意见")).toBeHidden();
  await accept.click();
  await expect.poll(() => answers.length).toBe(1);
  expect(answers[0]).toMatchObject({
    interaction_id: "todo",
    revision: 4,
    action: "approve",
    answer: {},
    sha256: "ab".repeat(32),
  });
});

test("退回和要求说明都要写明内容，退回可以选择目标", async ({
  page,
  kernel,
}) => {
  const { todo, answers } = await pending(
    page,
    kernel,
    offered(opinion(), ["approve", "return", "explain"]),
  );
  await todo.getByText("退回或要求说明", { exact: true }).click();
  await expect(
    todo.getByRole("button", { name: "退回修改", exact: true }),
  ).toBeDisabled();
  await todo.getByRole("button", { name: "请主管说明", exact: true }).click();
  await expect(todo.getByRole("alert")).toContainText("请写明需要说明什么");
  expect(answers).toHaveLength(0);
  await todo.getByLabel("审批意见").fill("合计为什么不含第二页？");
  await todo.getByRole("button", { name: "请主管说明", exact: true }).click();
  await expect.poll(() => answers.length).toBe(1);
  expect(answers[0]).toMatchObject({
    action: "explain",
    answer: { reason: "合计为什么不含第二页？" },
  });
  await todo.getByLabel("退回到").selectOption("model");
  await todo.getByRole("button", { name: "退回修改", exact: true }).click();
  await expect.poll(() => answers.length).toBe(2);
  expect(answers[1]).toMatchObject({
    action: "return",
    answer: { reason: "合计为什么不含第二页？", target: "model" },
  });
});

test("需要决定的意见显示问题和答复，没有接纳按钮", async ({ page, kernel }) => {
  const { todo, answers } = await pending(
    page,
    kernel,
    offered(
      opinion({
        conclusion: "needs_decision",
        reasons: ["金额含税还是不含税"],
        deferred: [],
      }),
      ["answer", "return", "explain"],
    ),
  );
  await expect(todo).toContainText("需要你决定");
  await expect(todo).toContainText("金额含税还是不含税");
  await expect(todo.getByRole("button", { name: "接纳" })).toHaveCount(0);
  await todo.getByLabel("审批意见").fill("含税");
  await todo.getByRole("button", { name: "提交答复", exact: true }).click();
  await expect.poll(() => answers.length).toBe(1);
  expect(answers[0]).toMatchObject({
    action: "answer",
    answer: { reason: "含税" },
  });
});

test("受托决定从不显示成人工签署", () => {
  const delegate = { kind: "delegate", on_behalf_of: { subject_id: "keeper" } };
  for (const by of [delegate, { actor: delegate }]) {
    expect(decisionAuthor(by)).toEqual({
      delegate: true,
      label: "主管受托决定",
      detail: "授权人 keeper",
    });
  }
  expect(decisionAuthor({ kind: "human", subject: "p" })).toMatchObject({
    delegate: false,
    label: "人工决定",
  });
  expect(decisionAuthor(undefined)).toBeUndefined();
});
