// Exercise the installed report page. Inject no outputs, credentials or recovery decisions.
import { chromium } from "../../../web/node_modules/playwright/index.mjs";
import { sessionBody } from "../../support/host-session.mjs";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [origin, project, dir, day, mode] = process.argv.slice(2);
assert.match(origin, /^http:\/\/127\.0\.0\.1:[1-9]\d*$/);
assert(["interrupt", "next", "repeat", "recovered"].includes(mode));
const save = (name, obj) =>
  writeFileSync(join(dir, name + ".json"), JSON.stringify(obj, null, 2), {
    flag: "wx",
  });
const browser = await chromium.launch();
const page = await browser.newPage({ acceptDownloads: true });
page.setDefaultTimeout(45000);
const frame = page.frameLocator("iframe.domain-sandbox-frame");
const starts = [],
  uploads = [],
  errors = [];
const rpc = (name) =>
  page.waitForResponse(
    (r) =>
      r.url() === origin + "/rpc" && r.request().postDataJSON().method === name,
  );
page.on("request", (r) => {
  if (
    r.url() === origin + "/rpc" &&
    r.postDataJSON().method === "domain.workflow.start"
  )
    starts.push(r.postDataJSON().params);
});
page.on("pageerror", (e) => errors.push(String(e)));
try {
  const login = await page.request.post(origin + "/session", {
    headers: { "content-type": "application/json" },
    data: await sessionBody(origin),
  });
  assert(login.ok());
  await page.goto(origin + "/?domain=construction-daily&project_id=" + project);
  const submit = frame.getByRole("button", { name: "生成报表", exact: true });
  await frame.getByLabel("业务日").fill(day);
  assert.equal(await frame.getByLabel("修订号").inputValue(), "1");
  for (const name of ["工程量", "人工"]) {
    const receipt = rpc("material.commit"),
      file = join(dir, name + ".xlsx");
    await frame.getByLabel("上传 " + name).setInputFiles(file);
    const ref = (await (await receipt).json()).result;
    assert.equal(
      ref.sha256,
      createHash("sha256").update(readFileSync(file)).digest("hex"),
    );
    assert.equal(ref.project_id, project);
    uploads.push(ref);
    if (uploads.length === 1) {
      assert(await submit.isDisabled());
      assert.equal(starts.length, 0);
      save("partial", { day, ref, disabled: true, starts: [] });
    }
  }
  const fresh = mode === "interrupt" || mode === "next";
  const launch = fresh ? rpc("domain.workflow.start") : null;
  save("ready", { day, uploads });
  await submit.dblclick();
  if (fresh) {
    const ack = await (await launch).json();
    assert(!ack.error, JSON.stringify(ack.error));
    assert.equal(starts.length, 1);
    save("started", { request: starts[0], receipt: ack.result });
  }
  if (mode !== "interrupt") {
    await frame
      .getByText("已完成制表和回读。请在下方核对并下载。", { exact: true })
      .waitFor();
    const row = frame
      .getByRole("listitem")
      .filter({ hasText: day + " · 第 1 版" });
    await row.getByText("查看计算依据", { exact: true }).click();
    const download = page.waitForEvent("download"),
      ack = rpc("material.received");
    await row
      .getByRole("button", {
        name: "下载 report-" + day + ".xlsx",
        exact: true,
      })
      .click();
    const receipt = await ack;
    assert(!(await receipt.json()).error);
    const ref = receipt.request().postDataJSON().params.reference;
    const file = join(dir, "rendered.xlsx");
    await (await download).saveAs(file);
    assert.equal(
      ref.sha256,
      createHash("sha256").update(readFileSync(file)).digest("hex"),
    );
    assert.equal(starts.length, fresh ? 1 : 0);
    assert.equal(await row.count(), 1);
    assert.deepEqual(errors, []);
    save("retrieved", {
      day,
      ref,
      uploads,
      starts,
      text: await row.innerText(),
    });
    await row.screenshot({ path: join(dir, "row.png") });
  }
} catch (error) {
  await page.screenshot({ path: join(dir, "failure.png") }).catch(() => {});
  console.error(
    (
      await frame
        .locator("body")
        .innerText({ timeout: 1000 })
        .catch(() => "")
    ).slice(-600),
  );
  throw error;
} finally {
  await browser.close();
}
