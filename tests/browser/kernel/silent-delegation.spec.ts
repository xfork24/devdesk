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
    const output = mkdtempSync(resolve(tmpdir(), `silent-${browserName}-`));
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

type Item = { id: string; status: string };

test("静默申请在申请页一次授权两个新项目，受理前检查全部通过", async ({
  kernel,
  page,
}) => {
  const invoke = async (method: string, params: object = {}) => {
    const reply = await kernel.rpc(method, params);
    expect(reply.error).toBeUndefined();
    return reply.result!;
  };
  const { epoch } = await invoke("query.domain.active", {
    domain_id: "domain-onboarding",
  });
  const { id: project_id } = await invoke("domain.project.create", {
    domain_id: "domain-onboarding",
    epoch,
    title: "静默接入",
    command_id: crypto.randomUUID(),
  });

  // The shell asks before a domain page submits a service request.
  page.on("dialog", (dialog) => void dialog.accept());
  await page.goto("/?domain=domain-onboarding&project_id=" + project_id);
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await frame.getByLabel("事项名称").fill("进场汇总");
  await frame.getByLabel("仓库方式").selectOption("reuse");
  await frame
    .getByLabel("GitHub 账号或组织 / 仓库名")
    .fill("fixture-operator/existing-package");
  await frame.getByLabel("平时怎么做").fill("按进场时间汇总每日车辆。");
  const authorize = frame.getByRole("button", { name: "核对并授权研发项目" });
  await expect(authorize).toHaveCount(0);
  await frame.getByLabel("审批方式").selectOption("silent");
  await authorize.click();

  // The prompt belongs to the main workbench, outside the domain page.
  const prompt = page.getByRole("dialog", { name: "静默申请的研发授权" });
  const needed = prompt.getByRole("region", { name: "需要授权" });
  await expect(needed).toContainText("研发受托入口");
  await expect(prompt.getByLabel("研发项目")).toHaveText("承接研发");
  await expect(prompt.getByRole("region", { name: "其他缺项" })).toHaveCount(0);
  await prompt.getByRole("button", { name: "授权并重新检查" }).click();
  await expect(prompt.getByText("受理前检查全部通过。")).toBeVisible();
  await expect(needed).toHaveCount(0);
  await prompt.getByRole("button", { name: "完成" }).click();
  await expect(
    frame.getByText("研发项目已授权，受理前检查全部通过。"),
  ).toBeVisible();

  await frame.getByRole("button", { name: "提交给业务分析师" }).click();
  await expect(frame.getByText(/^已提交 进场汇总/)).toBeVisible();
  await expect(prompt).toHaveCount(0);
  const receipt = await invoke("domain.preflight", {
    project_id,
    domain_id: "domain-onboarding",
    epoch,
    entity_id: "silent-delegation-check",
    command_id: crypto.randomUUID(),
    service: "domain-onboarding.lifecycle",
    version: 1,
    input: {
      title: "进场汇总",
      request: "按进场时间汇总每日车辆。",
      intent: "create",
      approval_mode: "silent",
      delivery_modes: ["none"],
      repository_request: {
        mode: "reuse",
        repository: "fixture-operator/existing-package",
        private: true,
      },
    },
  });
  expect(receipt.passed).toBe(true);
  expect(
    (receipt.items as Item[]).filter(({ status }) => status === "missing"),
  ).toEqual([]);
});
