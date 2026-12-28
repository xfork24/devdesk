import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { Page } from "@playwright/test";
import { expect, test, type Kernel } from "../support/kernel";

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

const domain_id = "domain-onboarding";

/** A new onboarding project with a filled application and nothing authorized yet. */
async function openApplication(kernel: Kernel, page: Page, title: string) {
  const invoke = async (method: string, params: object = {}) => {
    const reply = await kernel.rpc(method, params);
    expect(reply.error).toBeUndefined();
    return reply.result!;
  };
  const { epoch } = await invoke("query.domain.active", { domain_id });
  const { id: project_id } = await invoke("domain.project.create", {
    domain_id,
    epoch,
    title,
    command_id: crypto.randomUUID(),
  });
  /** What the Host finds for this application before it accepts it. */
  const preflight = async (approval_mode?: string) => {
    const receipt = await invoke("domain.preflight", {
      project_id,
      domain_id,
      epoch,
      entity_id: "delegation-check",
      command_id: crypto.randomUUID(),
      service: "domain-onboarding.lifecycle",
      version: 1,
      input: {
        title: "进场汇总",
        request: "按进场时间汇总每日车辆。",
        intent: "create",
        ...(approval_mode && { approval_mode }),
        delivery_modes: ["none"],
        repository_request: {
          mode: "reuse",
          repository: "fixture-operator/existing-package",
          private: true,
        },
      },
    });
    return receipt as { passed: boolean; items: Item[] };
  };

  // The shell asks before a domain page submits a service request.
  page.on("dialog", (dialog) => void dialog.accept());
  await page.goto(`/?domain=${domain_id}&project_id=${project_id}`);
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await frame.getByLabel("事项名称").fill("进场汇总");
  await frame.getByLabel("仓库方式").selectOption("reuse");
  await frame
    .getByLabel("GitHub 账号或组织 / 仓库名")
    .fill("fixture-operator/existing-package");
  await frame.getByLabel("平时怎么做").fill("按进场时间汇总每日车辆。");
  return {
    frame,
    preflight,
    authorize: frame.getByRole("button", { name: "核对并授权研发项目" }),
    submit: async () => {
      await frame.getByRole("button", { name: "提交给业务分析师" }).click();
      await expect(frame.getByText(/^已提交 进场汇总/)).toBeVisible();
    },
  };
}

test("普通 Host 在受理前指出静默审批仅适用于隔离演练", async ({
  kernel,
  page,
}) => {
  const { preflight, frame, authorize } = await openApplication(
    kernel,
    page,
    "正式接入",
  );
  const receipt = await preflight("silent");
  expect(receipt.passed).toBe(false);
  expect(receipt.items).toContainEqual(
    expect.objectContaining({ id: "approval.mode", status: "missing" }),
  );
  await frame.getByLabel("审批方式").selectOption("silent");
  await authorize.click();
  await expect(page.getByRole("region", { name: "其他缺项" })).toContainText(
    "静默审批仅限隔离演练",
  );
});

test.describe("隔离演练", () => {
  test.use({ approvalRehearsal: true });

  test("静默申请在申请页一次授权两个新项目，受理前检查全部通过", async ({
    kernel,
    page,
  }) => {
    const { frame, preflight, authorize, submit } = await openApplication(
      kernel,
      page,
      "静默接入",
    );
    await frame.getByLabel("审批方式").selectOption("silent");
    await authorize.click();

    // The prompt belongs to the main workbench, outside the domain page.
    const prompt = page.getByRole("dialog", { name: "静默申请的研发授权" });
    const needed = prompt.getByRole("region", { name: "需要授权" });
    await expect(needed).toContainText("研发受托入口");
    await expect(prompt.getByLabel("研发项目")).toHaveText("承接研发");
    await expect(prompt.getByRole("region", { name: "其他缺项" })).toHaveCount(
      0,
    );
    await prompt.getByRole("button", { name: "授权并重新检查" }).click();
    await expect(prompt.getByText("受理前检查全部通过。")).toBeVisible();
    await expect(needed).toHaveCount(0);
    await prompt.getByRole("button", { name: "完成" }).click();
    await expect(
      frame.getByText("研发项目已授权，受理前检查全部通过。"),
    ).toBeVisible();

    await submit();
    await expect(prompt).toHaveCount(0);
    const receipt = await preflight("silent");
    expect(receipt.passed).toBe(true);
    expect(receipt.items.filter(({ status }) => status === "missing")).toEqual(
      [],
    );
  });
});

test("交互申请在提交前就能授权研发项目，授权不受后续修改表单影响", async ({
  kernel,
  page,
}) => {
  const { frame, preflight, authorize, submit } = await openApplication(
    kernel,
    page,
    "交互接入",
  );
  const granting = ({ items }: { items: Item[] }) =>
    items
      .filter(({ id }) => ["service.bindings", "delegate.entry"].includes(id))
      .map(({ status }) => status);
  expect(new Set(granting(await preflight()))).toEqual(new Set(["deferred"]));

  // Closing the prompt without an authorization is no failure.
  await authorize.click();
  const prompt = page.getByRole("dialog", { name: "研发授权", exact: true });
  const needed = prompt.getByRole("region", { name: "需要授权" });
  await expect(needed).toContainText("内部服务授权");
  await expect(needed).toContainText("研发受托入口");
  await expect(prompt.getByText("受理前检查全部通过。")).toHaveCount(0);
  await prompt.getByRole("button", { name: "关闭" }).click();
  await expect(frame.getByRole("alert")).toHaveCount(0);
  await expect(frame.getByText(/也可以先提交/)).toBeVisible();

  await authorize.click();
  await expect(prompt.getByLabel("研发项目")).toHaveText("承接研发");
  await prompt.getByRole("button", { name: "授权并重新检查" }).click();
  await expect(prompt.getByText("受理前检查全部通过。")).toBeVisible();
  await expect(needed).toHaveCount(0);
  await prompt.getByRole("button", { name: "完成" }).click();
  await expect(frame.getByText("研发项目已授权。")).toBeVisible();
  await frame.getByLabel("平时怎么做").fill("按进场时间汇总每日车辆和人员。");
  await expect(frame.getByText("研发项目已授权。")).toBeVisible();
  expect(new Set(granting(await preflight()))).toEqual(new Set(["passed"]));

  await submit();
});

test("交互申请不提前授权也能提交", async ({ kernel, page }) => {
  const { submit } = await openApplication(kernel, page, "稍后授权");
  await submit();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});
