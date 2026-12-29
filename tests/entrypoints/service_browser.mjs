// Drives only the mock site's HTML in three isolated browser contexts.
import { createRequire } from "node:module";
import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { createInterface } from "node:readline";
import assert from "node:assert/strict";
const { chromium } = createRequire(
  new URL("../../web/package.json", import.meta.url),
)("playwright");
const lines = createInterface({ input: process.stdin })[Symbol.asyncIterator]();
const read = async () => JSON.parse((await lines.next()).value);
const { url, logins, out, material = true } = await read();
const browser = await chromium.launch({ headless: true });
const contexts = {},
  pages = {};
const expected = material
  ? JSON.parse(await readFile(join(out, "samples/expected.json")))
  : { pages: [] };
const samples = !material
  ? []
  : await Promise.all(
      [...expected.pages, { path: "duplicate.png", name: "duplicate.png" }].map(
        async (f) => ({
          name: f.name,
          mimeType: "image/png",
          buffer: await readFile(join(out, "samples", f.path)),
        }),
      ),
    );
const errors = [];
async function pageFor(user, reopen = false) {
  if (!contexts[user]) {
    const c = (contexts[user] = await browser.newContext({
      locale: "zh-CN",
      acceptDownloads: true,
      viewport: { width: 1470, height: 1050 },
    }));
    await c.addCookies([
      {
        name: "demo",
        value: logins[user],
        url,
        httpOnly: true,
        sameSite: "Strict",
      },
    ]);
    await c.route("**/*", (route) => {
      if (
        !route
          .request()
          .url()
          .startsWith(url + "/")
      ) {
        errors.push("external access");
        return route.abort();
      }
      return route.continue();
    });
  }
  if (reopen && pages[user]) await pages[user].close();
  if (!pages[user] || pages[user].isClosed()) {
    const p = (pages[user] = await contexts[user].newPage());
    p.setDefaultTimeout(20000);
    p.on("pageerror", (e) => errors.push(String(e)));
    await p.goto(url, { waitUntil: "domcontentloaded" });
    await p.locator("#input [name]").first().waitFor();
  }
  return pages[user];
}
async function drive(c) {
  const p = await pageFor(c.user ?? "alice", c.reopen);
  if (c.service) {
    if ((await p.locator("#service").inputValue()) !== c.service) {
      const loaded = p.waitForResponse((r) =>
        r.url().includes("/api/describe?"),
      );
      await p.locator("#service").selectOption(c.service);
      await loaded;
    }
    await p.locator("[name=title]").waitFor();
  }
  if (c.op === "submit") {
    if (c.service) {
      await p.locator("[name=title]").fill(c.title);
      if (c.request) await p.locator("[name=request]").fill(c.request);
    } else {
      await p.locator("[name=day]").fill(c.day);
      await p.locator("#files").setInputFiles(samples);
    }
    assert.equal(await p.locator("#interactive").isChecked(), !!c.mandatory);
    if (c.interactive) await p.locator("#interactive").check();
    await p.locator("#submit").click();
    // The page uploads the files one after another before it gets a request id.
    await p.waitForFunction(
      () =>
        document.querySelector("#id").textContent.length > 12 ||
        document.querySelector("#error").textContent,
      undefined,
      { timeout: 20000 + (c.service ? 0 : samples.length * 1000) },
    );
    assert.equal(await p.locator("#error").textContent(), "");
    const id = await p.locator("#id").textContent();
    if (c.cancelAt) {
      await p.waitForFunction(
        (threshold) => {
          const status = document.getElementById("status");
          const progress = status.textContent.match(/(\d+) \/ (\d+)/);
          return (
            status.dataset.state === "running" &&
            progress &&
            Number(progress[1]) >= threshold &&
            Number(progress[1]) < Number(progress[2])
          );
        },
        c.cancelAt,
        { timeout: 150000 },
      );
      await p.screenshot({ path: join(out, "mid-batch.png"), fullPage: true });
      const start = Date.now();
      const answer = await drive({ op: "cancel" });
      const received = Date.now();
      await p.waitForFunction(
        () => document.getElementById("status").dataset.state === "cancelled",
      );
      const shown = Date.now();
      await p.reload({ waitUntil: "domcontentloaded" });
      await drive({ op: "view", id, state: "cancelled", shot: "cancelled" });
      assert.equal(await p.locator(".file[data-kind=final]").count(), 0);
      return { id, answer, start, received, shown };
    }
    if (c.close) await p.close();
    return { id };
  }
  if (c.op === "close") {
    await p.close();
    return {};
  }
  if (c.id && !c.stale) {
    await p.locator("#refresh").click();
    await p
      .locator("#requests button")
      .filter({ hasText: c.id.slice(0, 8) })
      .first()
      .click();
    await p.waitForFunction(
      (id) => document.querySelector("#id").textContent === id,
      c.id,
    );
  }
  if (c.op === "respond" || c.op === "cancel") {
    for (const [cell, value] of Object.entries(c.changes ?? {}))
      await p.locator("[data-cell='" + cell + "']").fill(value);
    if (c.reason) await p.locator("#prompt textarea").fill(c.reason);
    const op = c.op === "cancel" ? "cancel" : "respond";
    const request = p.waitForResponse((resp) =>
      resp.url().includes("/api/" + op + "?"),
    );
    await p
      .getByRole("button", { name: c.action ?? "取消请求", exact: true })
      .click();
    const res = await request;
    const data = await res.json();
    assert.equal(res.ok(), !c.reject, JSON.stringify(data).slice(0, 300));
    if (c.close) await p.close();
    return { status: data.status, error: data.error };
  }
  if (c.state) {
    await p.waitForFunction(
      (state) => document.querySelector("#status").dataset.state === state,
      c.state,
      { timeout: 45000 },
    );
  }
  if (c.files) {
    for (const [fileId, name] of c.files) {
      const download = p.waitForEvent("download");
      await p.locator("[data-id='" + fileId + "'] a").click();
      const file = await download;
      await file.saveAs(join(out, name));
    }
  }
  if (c.final) {
    await p.locator("#evidence table").waitFor();
    assert.equal(await p.locator("#evidence tr").count(), (c.fields ?? 14) + 1);
    await p.waitForFunction(() =>
      document
        .querySelector("#events")
        .textContent.includes("request.completed"),
    );
  }
  if (c.shot)
    await p.screenshot({ path: join(out, c.shot + ".png"), fullPage: true });
  if (c.ack) {
    await p
      .locator(".file[data-kind=final]")
      .first()
      .getByRole("button", { name: "签收" })
      .click();
    await p.getByText("已签收", { exact: false }).first().waitFor();
  }
  return { events: await p.locator("#events").innerText() };
}
try {
  for (;;) {
    const c = await read();
    if (c.op === "exit") break;
    try {
      const result = await drive(c);
      assert.deepEqual(errors, []);
      console.log(JSON.stringify(result));
    } catch (e) {
      await writeFile(join(out, "browser-error.txt"), String(e.stack));
      for (const [k, p] of Object.entries(pages))
        if (!p.isClosed())
          await p.screenshot({
            path: join(out, "error-" + k + ".png"),
            fullPage: true,
          });
      console.log(JSON.stringify({ failure: String(e.stack) }));
    }
  }
} finally {
  await browser.close();
}
process.exit(0);
