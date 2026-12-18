// Submit the synthetic request from a new project. No workflow actions are issued by this driver.
import { chromium } from "../../../web/node_modules/playwright/index.mjs";
import { sessionBody } from "../../support/host-session.mjs";
import { readFileSync, writeFileSync, existsSync, statSync } from "node:fs";
import { resolve } from "node:path";
import assert from "node:assert/strict";

const [dir, project] = process.argv.slice(2);
const out = resolve(dir);
assert.match(project, /^[a-f0-9-]{36}$/);
assert(
  ["intake-live", "intake-retest", "intake-web-p5"].some(
    (name) => out === resolve("target/domain-onboarding", name),
  ),
);
assert.equal(statSync(out).mode & 0o077, 0);
assert(!existsSync(resolve(out, "case.json")));
const { url } = JSON.parse(readFileSync(resolve(out, "ready.json")));
assert.match(url, /^http:\/\/127\.0\.0\.1:[1-9]\d*$/);
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1500, height: 1100 } });
page.setDefaultTimeout(50000);
const frame = page.frameLocator("iframe.domain-sandbox-frame");
const rpc = (method, match = () => true) =>
  page.waitForResponse((r) => {
    if (!r.url().endsWith("/rpc")) return false;
    const body = r.request().postDataJSON();
    return body.method === method && match(body.params);
  });
const result = async (p) => {
  const r = await p;
  const body = await r.json();
  assert(!body.error, JSON.stringify(body.error));
  return { request: r.request().postDataJSON().params, receipt: body.result };
};
const stage = (file) => page.screenshot({ path: resolve(out, file + ".png") });
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));
try {
  const login = await page.request.post(url + "/session", {
    headers: { "content-type": "application/json" },
    data: await sessionBody(url),
  });
  assert(login.ok());
  await page.goto(url + "/?domain=domain-onboarding&project_id=" + project);
  await frame.getByLabel("事项名称").fill("试点施工日报");
  await frame.getByLabel("接入目标").selectOption("report");
  await frame.getByLabel("示例业务日").fill("2026-12-14");
  await frame
    .getByLabel("平时怎么做")
    .fill("每天做施工日报。这是我平时用的两张原表和已经做好的日报。");
  for (const [label, name] of [
    ["第一份输入", "工程量.xlsx"],
    ["第二份输入", "人工.xlsx"],
    ["成品样例、图片和说明", "预期日报.xlsx"],
  ]) {
    const committed = rpc("material.commit");
    await frame
      .getByLabel(label, { exact: true })
      .setInputFiles(resolve("target/domain-onboarding/samples/public", name));
    await result(committed);
  }
  await frame.getByRole("button", { name: "检查材料" }).click();
  await frame.getByText("查看识别的内容和位置").first().waitFor();
  await stage("intake-materials");
  const matter = rpc(
    "domain.entity.put",
    (p) => p.type_ref === "domain-onboarding.matter:1",
  );
  const launch = rpc("domain.workflow.start");
  const link = rpc(
    "domain.entity.put",
    (p) => p.type_ref === "domain-onboarding.tracking:1",
  );
  await frame.getByRole("button", { name: "提交给业务分析师" }).click();
  const [entry, start, tracking] = await Promise.all(
    [matter, launch, link].map(result),
  );
  assert.equal(entry.request.project_id, project);
  assert.equal(entry.request.data.materials.length, 2);
  assert.equal(entry.request.data.references.length, 1);
  assert.equal(start.request.entity_id, entry.request.entity_id);
  assert.equal(start.receipt.execution_id, tracking.request.data.execution);
  assert.equal(tracking.request.data.matter, entry.request.entity_id);
  const record = {
    root: start.receipt.execution_id,
    scope: { project_id: project, domain_epoch: entry.request.epoch },
    owner: entry.request.entity_id,
    launch: start.request,
    data: entry.request.data,
  };
  writeFileSync(resolve(out, "case.json"), JSON.stringify(record, null, 2), {
    flag: "wx",
  });
  await stage("intake-submitted");
  assert.deepEqual(errors, []);
  console.log("Submitted through Web", project, record.root);
} catch (e) {
  await stage("intake-error");
  throw e;
} finally {
  await browser.close();
}
