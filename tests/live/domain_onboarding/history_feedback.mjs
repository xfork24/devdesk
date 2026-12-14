// Submit one specific workbook feedback through the generated report UI.
import assert from "node:assert/strict";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "../../../web/node_modules/playwright/index.mjs";
import { sessionBody } from "../../support/host-session.mjs";

const [origin, out] = process.argv.slice(2);
assert.match(origin, /^http:\/\/127\.0\.0\.1:[1-9]\d*$/);
const spec = JSON.parse(readFileSync(join(out, "feedback.json")));
assert(["rule", "defect", "method"].includes(spec.category));
assert.match(spec.sha256, /^[a-f0-9]{64}$/);
assert(!existsSync(join(out, "command.json")));
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1480, height: 1160 } });
page.setDefaultTimeout(spec.category === "method" ? 130000 : 40000);
const frame = page.frameLocator("iframe.domain-sandbox-frame");
const target = "workflow.release.feedback";
const save = (name, obj) =>
  writeFileSync(join(out, name + ".json"), JSON.stringify(obj, null, 2), {
    flag: "wx",
    mode: 0o600,
  });
let sent = 0;
let pending;
let authorized = false;
try {
  const login = await page.request.post(origin + "/session", {
    headers: { "content-type": "application/json" },
    data: await sessionBody(origin),
  });
  assert(login.ok());
  const query = new URLSearchParams({
    domain: spec.domain,
    project_id: spec.project_id,
  });
  await page.goto(origin + "/?" + query);
  const row = frame
    .getByRole("listitem")
    .filter({ hasText: spec.sha256.slice(0, 12) })
    .filter({ hasText: spec.day + " · 第 " + spec.revision + " 版" });
  await row.getByText("查看计算依据", { exact: true }).click();
  await row.getByText("执行编号 " + spec.execution, { exact: true }).waitFor();
  await row.getByText("反馈给原接入团队", { exact: true }).click();
  await row.getByLabel("问题类别").selectOption(spec.category);
  await row.getByLabel("问题说明").fill(spec.description);
  const button =
    spec.category === "method" ? "向原分析师发起改进讨论" : "创建关联修订草稿";
  await page.route("**/rpc", async (route) => {
    const body = route.request().postDataJSON();
    if (body?.method !== target) return route.continue();
    const cmd = body.params;
    if (
      ![
        "project_id",
        "domain_epoch",
        "workbook_id",
        "sha256",
        "category",
        "description",
      ].every((k) => spec[k] === cmd[k]) ||
      Object.keys(cmd).length !== 7
    ) {
      return route.abort();
    }
    if (!pending && !body.operator_confirmed) {
      pending = cmd;
      save("command", cmd);
    } else if (
      authorized &&
      body.operator_confirmed &&
      sent === 0 &&
      JSON.stringify(pending) === JSON.stringify(cmd)
    ) {
      sent++;
    } else {
      return route.abort();
    }
    return route.continue();
  });
  page.on("dialog", async (dialog) => {
    const expected =
      "授权领域操作\n\n" + target + "\n" + JSON.stringify(pending, null, 2);
    if (
      !authorized &&
      pending &&
      dialog.type() === "confirm" &&
      dialog.message() === expected
    ) {
      authorized = true;
      await dialog.accept();
    } else {
      await dialog.dismiss();
    }
  });
  const feedback = page.waitForResponse(
    (resp) =>
      resp.url() === origin + "/rpc" &&
      resp.request().postDataJSON()?.method === target &&
      resp.request().postDataJSON().operator_confirmed === true,
  );
  await row.getByRole("button", { name: button, exact: true }).click();
  const body = await (await feedback).json();
  assert(!body.error, JSON.stringify(body.error));
  const result = body.result;
  save("web-response", result);
  assert(sent === 1 && result.category === spec.category);
  assert.equal(result.source_project, spec.intake);
  await row
    .getByText(result.session_id ?? result.matter, { exact: false })
    .waitFor();
  await row.screenshot({ path: join(out, "feedback.png") });
  console.log(
    "Confirmed one feedback from the selected report",
    spec.category,
    result.state,
  );
} catch (error) {
  await page
    .screenshot({ path: join(out, "feedback-error.png") })
    .catch(() => {});
  throw error;
} finally {
  await browser.close();
}
