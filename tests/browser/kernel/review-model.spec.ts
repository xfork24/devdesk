import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { hostBinary } from "../support/artifacts";
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "../support/kernel";

const root = fileURLToPath(new URL("../../../", import.meta.url));
test.use({
  executionProfile: async ({ domainPackages }, use) => {
    const [zip] = domainPackages;
    const file = zip + ".json";
    // The operator's allowlist is independent of the model. Never approve everything a package asks for.
    const grants = [
      "effects:complete",
      "effects:fail",
      "effects:file",
      "quorum:1",
      "effects:interaction",
      "handler:dispatch.prepare.process",
      "interaction:approver",
      "interaction:approver:approve",
      "interaction:approver:reject",
      "interaction:requester",
      "interaction:requester:confirm",
    ];
    const digest = createHash("sha256").update(readFileSync(zip)).digest("hex");
    const preflight = (allowed: string[]) => {
      writeFileSync(
        file,
        JSON.stringify({
          service: "dispatch.prepare",
          version: 1,
          authorized_digests: [digest],
          capability_snapshot: {
            version: 1,
            source: "fixture",
            expires_at: Date.now() + 300000,
            grants: allowed,
          },
        }),
      );
      return execFileSync(
        "node",
        [
          resolve(root, "sdk/domain/cli/devdesk-domain.mjs"),
          "preflight",
          zip,
          "--target",
          file,
          "--host",
          hostBinary,
        ],
        { encoding: "utf8", stdio: "pipe" },
      );
    };
    expect(() => preflight(grants.slice(1))).toThrow(/effects:complete/);
    expect(JSON.parse(preflight(grants))).toMatchObject({
      checked: true,
      digest,
    });
    await use(file);
  },
  domainPackages: async ({ browserName }, use) => {
    const dir = mkdtempSync(resolve(tmpdir(), "review-model-" + browserName));
    try {
      const cli = (...args: string[]) =>
        execFileSync("node", [
          resolve(root, "sdk/domain/cli/devdesk-domain.mjs"),
          ...args,
        ]);
      const source = resolve(dir, "source");
      const zip = resolve(dir, "dispatch.zip");
      cli(
        "compile-model",
        resolve(root, "tests/fixtures/domain-models/dispatch-review.json"),
        "--out",
        source,
      );
      cli("test", source);
      cli("build", source, "--out", zip);
      await use([zip]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
});

test("生成的寄送单补问、取消和重新提交后须等待独立签署", async ({
  page,
  kernel,
}) => {
  const domain_id = "dispatch";
  const active = await kernel.rpc("query.domain.active", { domain_id });
  const project = await kernel.rpc("domain.project.create", {
    domain_id,
    epoch: active.result!.epoch,
    title: "寄送验证",
    command_id: crypto.randomUUID(),
  });
  const project_id = String(project.result!.id);
  const route = `/?domain=dispatch&project_id=${project_id}&view=service:dispatch.prepare@1`;
  async function submit() {
    await page.goto(route);
    await page.getByLabel("sample", { exact: true }).fill("S-12");
    await page.getByRole("button", { name: "提交", exact: true }).click();
    const status = page.getByText(/^已提交 [0-9a-f-]{36}$/);
    await expect(status).toBeVisible();
    const id = (await status.innerText()).split(" ")[1];
    const row = page.getByRole("article").filter({ hasText: id });
    await expect(row).toContainText("请补充收件站点", { timeout: 30000 });
    return { id, row };
  }
  const first = await submit();
  await first.row.getByRole("button", { name: "取消请求" }).click();
  await first.row.getByRole("button", { name: "确认停止本次请求" }).click();
  await expect(first.row).toContainText("已取消");
  const second = await submit();
  expect(second.id).not.toBe(first.id);
  await second.row.getByLabel("收件站点").fill("A-2");
  await second.row.getByRole("button", { name: "确认", exact: true }).click();
  await expect(second.row).toContainText("核对寄送单后决定是否批准", {
    timeout: 30000,
  });
  await expect(second.row).toContainText("A-2");
  await expect(second.row).toContainText("S-12");
  await page.reload();
  await expect(second.row).toContainText("核对寄送单后决定是否批准");
  await expect(first.row).toContainText("已取消");
});
