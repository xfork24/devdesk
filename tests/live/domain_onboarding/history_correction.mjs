// Correct a single identified historical batch in the generated report page.
// No authority to confirm other actions, start a discussion or release a package.
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "../../../web/node_modules/playwright/index.mjs";
import { sessionBody } from "../../support/host-session.mjs";

const [origin, folder] = process.argv.slice(2);
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
const { domain, project, day, revision, sha256 } = JSON.parse(
  readFileSync(join(folder, "correction.json")),
);
const browser = await chromium.launch();
const page = await browser.newPage({ acceptDownloads: true });
const frame = page.frameLocator("iframe.domain-sandbox-frame");
page.setDefaultTimeout(65000);
const starts = [];
const errors = [];
page.on("response", async (response) => {
  if (!response.url().endsWith("/rpc")) return;
  const req = response.request().postDataJSON();
  const reply = await response.json().catch(() => null);
  if (reply?.error) errors.push([req.method, reply.error.message]);
  if (req.method === "domain.workflow.start")
    starts.push({ command: req.params.command_id, response: reply?.result });
});
try {
  const login = await page.request.post(origin + "/session", {
    headers: { "content-type": "application/json" },
    data: await sessionBody(origin),
  });
  assert(login.ok());
  const query = new URLSearchParams({ domain, project_id: project });
  await page.goto(origin + "/?" + query);
  const old = frame
    .getByRole("listitem")
    .filter({ hasText: sha256.slice(0, 12) });
  await old.getByText("更正本日数据", { exact: true }).click();
  assert.equal(await frame.getByLabel("业务日").inputValue(), day);
  assert.equal(
    await frame.getByLabel("修订号").inputValue(),
    String(revision + 1),
  );
  const submit = frame.getByRole("button", { name: "生成报表", exact: true });
  assert(await submit.isDisabled());
  for (const name of ["工程量", "人工"]) {
    const committed = page.waitForResponse(
      (r) =>
        r.url().endsWith("/rpc") &&
        r.request().postDataJSON()?.method === "material.commit",
    );
    await frame
      .getByLabel("上传 " + name)
      .setInputFiles(join(folder, name + ".xlsx"));
    assert((await (await committed).json()).result);
  }
  await submit.dblclick();
  await old
    .getByText("已由第 " + (revision + 1) + " 版替代。", { exact: false })
    .waitFor();
  const current = frame
    .getByRole("listitem")
    .filter({ hasText: day + " · 第 " + (revision + 1) + " 版" });
  for (const [name, row] of [
    ["rendered", current],
    ["previous", old],
  ]) {
    const ack = page.waitForResponse(
      (r) =>
        r.url().endsWith("/rpc") &&
        r.request().postDataJSON()?.method === "material.received",
    );
    const file = page.waitForEvent("download");
    await row
      .getByRole("button", {
        name: "下载 report-" + day + ".xlsx",
        exact: true,
      })
      .click();
    assert((await (await ack).json()).result);
    await (await file).saveAs(join(folder, name + ".xlsx"));
  }
  assert.equal(starts.length, 1);
  assert.deepEqual(errors, []);
  writeFileSync(join(folder, "starts.json"), JSON.stringify(starts));
  await page.screenshot({ path: join(folder, "history.png"), fullPage: true });
} catch (error) {
  console.error("RPC failures", errors);
  console.error(
    (
      await frame
        .locator("body")
        .innerText({ timeout: 1000 })
        .catch(() => "")
    ).slice(-1200),
  );
  throw error;
} finally {
  await browser.close();
}
