import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { resolve } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { expect, test } from "../support/kernel";

const repo = fileURLToPath(new URL("../../../", import.meta.url));
test.use({
  forceDomainIframe: true,
  offlineDocker: true,
  domainPackages: async ({ browserName }, use) => {
    const dir = mkdtempSync(resolve(tmpdir(), "record-" + browserName + "-"));
    try {
      const cli = resolve(repo, "sdk/domain/cli/devdesk-domain.mjs");
      const path = resolve(dir, "source");
      const archive = resolve(dir, "incoming-register.zip");
      execFileSync(process.execPath, [
        cli,
        "compile-model",
        resolve(repo, "tests/fixtures/domain-models/intake-register.json"),
        "--record-workbench",
        "--out",
        path,
      ]);
      execFileSync(process.execPath, [cli, "build", path, "--out", archive]);
      await use([archive]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
});
test("直接装配的登记业务可以提交并按编号回读，不要求日期或文件", async ({
  page,
  kernel,
}) => {
  page.on("dialog", (d) => void d.accept());
  const domain_id = "incoming-register";
  const { epoch, defaults } = (
    await kernel.rpc("query.domain.active", { domain_id })
  ).result as {
    epoch: number;
    defaults: {
      standard_ref: string;
      workflow_ref: string;
      orchestration: { mode: string };
      orchestrator_role_ref?: string;
      role_agent_bindings: Record<string, string>;
    };
  };
  const project_id = (
    await kernel.rpc("domain.project.create", {
      domain_id,
      epoch,
      title: "来件登记",
      command_id: crypto.randomUUID(),
    })
  ).result!.id;
  const scope = { project_id, domain_epoch: epoch };
  const project = (await kernel.rpc("query.workspace", scope)).result!
    .active_project as { revision: number };
  const payload = {
    standard_ref: defaults.standard_ref,
    workflow_ref: defaults.workflow_ref,
    orchestration: defaults.orchestration,
    role_agent_bindings: {},
  };
  expect(
    (
      await kernel.rpc("project.configuration.update", {
        ...scope,
        target: project_id,
        expected_revision: project.revision,
        command_id: crypto.randomUUID(),
        payload,
      })
    ).error,
  ).toBeUndefined();
  await page.goto("/?domain=" + domain_id + "&project_id=" + project_id);
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await frame
    .getByRole("tab", { name: "来件分类登记", exact: true })
    .first()
    .click();
  await frame.getByLabel("title").fill("设备移交");
  await frame.getByLabel("category").fill("申请");
  await frame.getByLabel("confirmed").check();
  await frame.getByRole("button", { name: "提交办理" }).click();
  await expect(frame.getByRole("article")).toContainText("设备移交");
  await expect(frame.getByRole("article")).toContainText("申请");
  const rows = (
    await kernel.rpc("query.domain.entities", {
      project_id,
      epoch,
      types: ["incoming-register.receipt:1"],
    })
  ).result!.records as { id: string; origin: { root_id: string } }[];
  expect(rows).toHaveLength(1);
  const stats = (
    await kernel.rpc("query.project_workflow_summary", {
      ...scope,
      view: "usage",
    })
  ).result as { usage: Record<string, { count: number; latest: number }> };
  expect(stats.usage[defaults.workflow_ref].count).toBe(1);
  expect(stats.usage[defaults.workflow_ref].latest).toBeGreaterThan(0);
  const progress = (
    await kernel.rpc("query.workflow_release", {
      ...scope,
      root: rows[0].origin.root_id,
    })
  ).result!.progress as { status: string; mode: string };
  expect(progress.status).toBe("completed");
  expect(progress.mode).toBe("rust");
  await expect(frame.getByRole("article")).toContainText(rows[0].id);
  await expect(frame.getByRole("status")).toContainText(rows[0].origin.root_id);
});
