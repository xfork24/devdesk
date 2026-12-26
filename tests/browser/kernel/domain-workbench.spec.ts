import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { softwarePackage } from "../support/artifacts";
import { expect, test } from "../support/kernel";
import { sharedEntry } from "../support/workbench-nav";

const repo = fileURLToPath(new URL("../../../", import.meta.url));
test.use({
  forceDomainIframe: true,
  offlineDocker: true,
  domainPackages: async ({ browserName }, use) => {
    const dir = mkdtempSync(
      resolve(tmpdir(), "workspace-" + browserName + "-"),
    );
    try {
      const build = (...args: string[]) =>
        execFileSync(
          "node",
          [resolve(repo, "sdk/domain/cli/devdesk-domain.mjs"), ...args],
          {
            env: {
              ...process.env,
              DEVDESK_PYTHON:
                process.env.DEVDESK_PYTHON ||
                resolve(repo, ".venv/bin/python3"),
            },
          },
        );
      const source = resolve(dir, "production");
      build(
        "compile-model",
        resolve(repo, "tests/fixtures/domain-models/production.json"),
        "--definition",
        resolve(repo, "tests/fixtures/domain-teams/production.json"),
        "--workbench",
        resolve(repo, "tests/fixtures/domain-teams/production-workbench.json"),
        "--out",
        source,
      );
      const declaration = resolve(source, "domain.json");
      const manifest = JSON.parse(readFileSync(declaration, "utf8"));
      manifest.workbench.businesses = [
        { id: "overview", label: "制版", workflows: ["production.print:1"] },
        {
          id: "proof",
          label: "审校登记",
          workflows: ["production.print:1"],
          entry: "ui/web/proof.mjs",
          export: "Proof",
        },
      ];
      writeFileSync(
        resolve(source, "ui/web/proof.mjs"),
        `import {createElement as h} from "/assets/devdesk-ui.mjs";
        export function Proof({businessId,workflowRefs}){return h("label",null,businessId+" / "+workflowRefs.join(", "),h("input",{}));}`,
      );
      writeFileSync(declaration, JSON.stringify(manifest));
      const intake = resolve(dir, "intake.zip");
      execFileSync(
        process.env.DEVDESK_PYTHON || resolve(repo, ".venv/bin/python3"),
        [resolve(repo, "plugins/domain-onboarding/build.py"), intake],
      );
      const pkg = resolve(dir, "production.zip");
      build("build", source, "--out", pkg);
      await use([pkg, intake, softwarePackage]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
});
test("非工程包通过声明装配岗位、项目设置并保留深链", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto("/?domain=production");
  const nav = page.getByRole("navigation", { name: "制版导航" });
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await nav.getByRole("button", { name: "项目设置" }).click();
  await expect(
    frame.getByText("请先创建项目，或从左侧选择项目。"),
  ).toBeVisible();
  await expect(nav.getByRole("button", { name: "角色与代理" })).toHaveCount(0);
  await expect(nav.getByText("Feature")).toHaveCount(0);
  await sharedEntry(page, "角色与代理").click();
  const tab = page.getByRole("tab", { name: "Role", exact: true });
  await tab.click();
  await expect(page.getByText("editor", { exact: true }).first()).toBeVisible();
  await page.reload();
  await expect(tab).toBeVisible();
  await expect(page.getByText("editor", { exact: true }).first()).toBeVisible();
  expect(errors).toEqual([]);
});

test.describe("平台已备齐", () => {
  test.use({ offlineDocker: false, operatorSite: true });

  test("已有包保留业务草稿并从来源项目打开接入申请", async ({
    page,
    kernel,
  }) => {
    page.on("dialog", (d) => void d.accept());
    const active = await kernel.rpc("query.domain.active", {
      domain_id: "production",
    });
    const directory = active.result as {
      domains: { id: string; epoch: number }[];
    };
    const epoch = directory.domains.find((d) => d.id === "production")!.epoch;
    const created = await kernel.rpc("domain.project.create", {
      domain_id: "production",
      epoch,
      title: "原业务",
      command_id: "p21-project",
    });
    const project = (created.result as { id: string }).id;
    await page.goto("/?domain=production&project_id=" + project);
    const frame = page.frameLocator("iframe.domain-sandbox-frame");
    const nav = page.getByRole("navigation", { name: "制版导航" });
    await expect(frame.getByRole("tab", { name: "业务总览" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(frame.getByRole("button", { name: "进入制版" })).toBeVisible();
    await expect(
      frame.getByRole("button", { name: "进入审校登记" }),
    ).toBeVisible();
    await frame.getByRole("tab", { name: "审校登记" }).click();
    const draft = frame.getByLabel("proof / production.print:1");
    await draft.fill("保留的登记草稿");
    await nav.getByRole("button", { name: "项目设置" }).click();
    await expect(
      frame.getByRole("heading", { name: "领域设置" }),
    ).toBeVisible();
    await nav.getByRole("button", { name: "业务总览" }).click();
    await frame.getByRole("tab", { name: "审校登记" }).click();
    await expect(draft).toBeVisible();
    await expect(draft).toHaveValue("保留的登记草稿");
    await expect(page).toHaveURL(/[?&]tab=proof(?:&|$)/);
    // Looking up the roles leaves the package; its draft is still there afterwards.
    await sharedEntry(page, "角色与代理").click();
    await expect(
      page.getByRole("tab", { name: "Role", exact: true }),
    ).toBeVisible();
    await page
      .locator("aside.sidebar")
      .getByRole("button", { name: "production", exact: true })
      .click();
    // For a moment after the frame is shown again, the browser still sends a click on
    // it to the page around it.
    const proof = frame.getByRole("tab", { name: "审校登记" });
    await expect(async () => {
      await proof.click();
      await expect(proof).toHaveAttribute("aria-selected", "true", {
        timeout: 1000,
      });
      await expect(page).toHaveURL(/[?&]tab=proof(?:&|$)/, { timeout: 1000 });
    }).toPass({ timeout: 15000 });
    // Soft, so the rest of the access request is still checked.
    await expect.soft(draft).toHaveValue("保留的登记草稿", { timeout: 5000 });
    await expect(page).toHaveURL(/[?&]tab=proof(?:&|$)/);
    await page.reload();
    await expect(draft).toBeVisible();
    await frame.getByRole("button", { name: "添加新业务" }).click();
    await frame.getByLabel("项目名称").fill("新增业务验收");
    const creation = page.waitForResponse(
      (response) =>
        response.url().endsWith("/rpc") &&
        response.request().postDataJSON()?.method === "domain.project.create",
    );
    await frame.getByRole("button", { name: "新建接入项目" }).click();
    const reply = await (await creation).json();
    expect(reply.error).toBeUndefined();
    await expect(page).toHaveURL(new RegExp("project_id=" + reply.result.id));
    const target = await kernel.rpc("service.target", {
      project_id: reply.result.id,
      service: "domain-onboarding.lifecycle",
      version: 2,
      source: "host",
      target_domain: "production",
      enabled: true,
    });
    expect(target.error).toBeUndefined();
    await expect(frame.getByLabel("接入目标")).toHaveValue("expansion");
    await expect(
      frame.getByText("未取得可信源码来源", { exact: false }),
    ).toBeVisible();
    await expect(
      frame.getByText("审校登记 (proof)", { exact: false }),
    ).toBeVisible();
    await expect(
      frame.getByText("来源项目 " + project, { exact: false }),
    ).toBeVisible();
    await frame.getByLabel("事项名称").fill("打样登记");
    await frame.getByLabel("新增业务标识").fill("printing");
    await frame.getByLabel("仓库方式").selectOption("reuse");
    await frame
      .getByLabel("GitHub 账号或组织 / 仓库名")
      .fill("fixture-operator/existing-production");
    await frame
      .getByLabel("平时怎么做", { exact: false })
      .fill("新增独立的打样登记，复用审批条件");
    await frame.getByRole("button", { name: "提交给业务分析师" }).click();
    await expect(frame.getByText(/^已提交 打样登记/)).toBeVisible();
    await frame.getByRole("button", { name: "返回接入列表" }).click();
    await expect(
      frame.getByText("production · 新增业务 printing", { exact: false }),
    ).toBeVisible();
  });
});

test("软件开发包保留工程导航，启用接入包后也不插入新增业务", async ({
  page,
}) => {
  await page.goto("/?domain=software-development");
  const sidebar = page.locator("aside.sidebar");
  await expect(
    sidebar.getByRole("button", { name: "domain-onboarding", exact: true }),
  ).toBeVisible();
  await expect(
    sidebar.getByRole("navigation", { name: "软件开发导航" }),
  ).toBeVisible();
  await expect(sidebar.getByRole("button", { name: /新增业务/ })).toHaveCount(
    0,
  );
});
