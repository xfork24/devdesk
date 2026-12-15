// Internal L3 browser only. The website has its own browser and no Host session.
import assert from "node:assert/strict";
import { readFile, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { join } from "node:path";
import { sessionBody } from "../support/host-session.mjs";
const { chromium, expect } = createRequire(
  new URL("../../web/package.json", import.meta.url),
)("@playwright/test");
let input = "";
for await (const line of process.stdin) input += line;
const { origin, project, out, op, day, id, label } = JSON.parse(input);
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
const browser = await chromium.launch({ headless: true });
const context = await browser.newContext({
  locale: "zh-CN",
  acceptDownloads: true,
  viewport: { width: 1480, height: 1060 },
});
const page = await context.newPage();
const events = [],
  errors = [];
const shot = (name) =>
  page.screenshot({ path: join(out, name + ".png"), fullPage: true });
const frame = page.frameLocator("iframe.domain-sandbox-frame");
const button = (name) => frame.getByRole("button", { name, exact: true });
const requestMethods = new Set([
  "service.respond",
  "service.submit",
  "service.cancel",
]);
page.setDefaultTimeout(22000);
page.on("pageerror", (e) => errors.push(String(e)));
page.on("request", (r) => {
  if (r.url() !== origin + "/rpc" || r.method() !== "POST") return;
  const body = r.postDataJSON();
  if (!body.domain_bridge) return;
  events.push({
    method: body.method,
    operation: body.params?.operation,
    request_id: body.params?.request_id,
  });
  if (
    /^(domain\.entity\.|domain\.workflow\.|workflow\.step\.|material\.process|workflow\.complete)/.test(
      body.method,
    )
  )
    errors.push("Unmediated business RPC: " + body.method);
});
page.on("dialog", async (dialog) => {
  if (
    dialog.type() === "confirm" &&
    dialog.message().includes("service.respond") &&
    dialog.message().includes(id)
  )
    await dialog.accept();
  else {
    errors.push("Unexpected operator prompt");
    await dialog.dismiss();
  }
});
async function invoke(name, action) {
  assert.ok(requestMethods.has(name));
  const pending = page.waitForResponse(
    (r) =>
      r.url() === origin + "/rpc" &&
      r.request().postDataJSON()?.method === name,
  );
  await action.click();
  const response = await pending;
  const reply = await response.json();
  assert.ok(response.ok() && !reply.error, JSON.stringify(reply.error));
  return reply.result;
}
async function download(pattern, name) {
  const pending = page.waitForEvent("download");
  await frame.getByRole("button", { name: pattern }).click();
  await (await pending).saveAs(join(out, name));
}
async function run() {
  const login = await context.request.post(origin + "/session", {
    data: JSON.parse(await sessionBody(origin)),
  });
  assert.ok(login.ok());
  const target = new URL(origin);
  target.search = new URLSearchParams({
    domain: "pile-driving-report",
    view: "pile-driving-report.home",
    project_id: project,
  });
  await page.goto(target.href, { waitUntil: "domcontentloaded" });
  await button("进入打桩日报").click();
  const mode = frame.getByLabel("交付模式");
  await expect(mode).toHaveValue("none", { timeout: 15000 });
  const detail = frame.locator(".report-service-detail");
  if (op === "submit") {
    const expected = JSON.parse(
      await readFile(join(out, "samples/expected.json")),
    );
    const photos = await Promise.all(
      [...expected.pages, { path: "duplicate.png", name: "duplicate.png" }].map(
        async (f) => ({
          name: f.name,
          mimeType: "image/png",
          buffer: await readFile(join(out, "samples", f.path)),
        }),
      ),
    );
    await frame.locator("#report-attribution-day").fill(day);
    await mode.selectOption("interactive");
    await frame.getByLabel("选择记录图片").setInputFiles(photos);
    const receipt = await invoke("service.submit", button("提交日报请求"));
    await expect(detail).toContainText(receipt.request_id);
    assert.equal(events.filter((e) => e.method === "service.submit").length, 1);
    await shot(label);
    return { id: receipt.request_id };
  }
  await frame.getByLabel("项目请求").selectOption(id);
  await expect(detail).toContainText(id);
  if (op === "review") {
    const rows = frame.locator(".mr-row");
    await expect(rows).toHaveCount(7);
    const image = frame.locator(".mr-scroll .mr-source img");
    await expect(image).toBeVisible({ timeout: 15000 });
    const scores = frame.locator(".mr-source .mr-score");
    await expect(scores).toHaveCount(7);
    const initial = await image.boundingBox();
    await button("放大").click({ delay: 300 });
    await expect
      .poll(async () => (await image.boundingBox())?.width)
      .toBeGreaterThan(initial.width);
    await shot(label + "-source");
    await rows.nth(4).locator("input").fill("35.5");
    await rows
      .nth(4)
      .getByRole("button", { name: "确认", exact: true })
      .click();
    await expect(rows.nth(4)).toContainText("已修正");
    await button("下一行").click();
    await expect(rows.first()).toContainText("A3");
    await rows
      .first()
      .getByRole("button", { name: "留空", exact: true })
      .click();
    await expect(rows.first()).toContainText("已留空");
    await shot(label);
    await invoke("service.respond", button("确认全部并生成送审稿"));
  } else if (op === "approve") {
    await download(/下载送审稿 .*xlsx/, label + "-draft.xlsx");
    await frame.getByLabel("审批意见").fill("与网站复核的候选一致");
    await shot(label);
    await invoke("service.respond", button("批准并发布"));
  } else if (op === "result") {
    await expect(detail).toContainText("已签署发布");
    await download(/下载结果 .*xlsx/, label + ".xlsx");
    await download(/下载结果 .*json/, label + ".json");
    await shot(label);
  } else if (op === "cancel") {
    await invoke("service.cancel", button("取消请求"));
    await expect(detail).toContainText("已取消", { timeout: 30000 });
    await shot(label);
  } else throw Error("Unknown browser action");
  assert.equal(events.filter((e) => e.method === "service.submit").length, 0);
  return { id };
}
try {
  const answer = await run();
  assert.deepEqual(errors, []);
  console.log(JSON.stringify(answer));
} catch (e) {
  await shot(label + "-error");
  console.error(await frame.locator("[role=alert]").allTextContents());
  throw e;
} finally {
  await writeFile(
    join(out, label + "-rpc.json"),
    JSON.stringify(events, null, 2),
  );
  await browser.close();
}
