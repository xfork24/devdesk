// One visit is one browser context. No Host session, project API or child
// request is made available to the website, even for the pilot.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
const { chromium } = createRequire(
  new URL("../../web/package.json", import.meta.url),
)("playwright");
let data = "";
for await (const chunk of process.stdin) data += chunk;
const args = JSON.parse(data);
assert.match(args.url, /^http:\/\/127\.0\.0\.1:\d+$/);
const browser = await chromium.launch({ channel: "chromium" });
try {
  const context = await browser.newContext({
    acceptDownloads: true,
    viewport: { width: 1440, height: 1050 },
  });
  await context.addCookies([
    {
      name: "demo",
      url: args.url,
      value: args.session,
      httpOnly: true,
      sameSite: "Strict",
    },
  ]);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.route("**/*", (route) =>
    new URL(route.request().url()).origin === args.url
      ? route.continue()
      : route.abort(),
  );
  const ready = page.waitForResponse((r) =>
    r.url().includes("/api/list_requests?"),
  );
  await page.goto(args.url);
  assert((await ready).ok());
  let receipt;
  const action = async (op, control) => {
    const sent = page.waitForResponse((r) =>
      r.url().includes("/api/" + op + "?"),
    );
    await control.click();
    const r = await sent;
    const body = await r.json();
    assert(r.ok(), JSON.stringify(body));
    return body;
  };
  const field = (k) => page.locator('#input [name="' + k + '"]');
  if (args.input) {
    for (const [k, v] of Object.entries(args.input)) {
      if (k === "target") {
        await field("baseline_ref").selectOption(v.baseline_ref);
        if (args.input.intent === "modify")
          await field("business_id").selectOption(v.business_id);
        else await field("business_id").fill(v.business_id);
      } else if (await field(k).evaluate((n) => n.tagName === "SELECT"))
        await field(k).selectOption(v);
      else await field(k).fill(typeof v === "string" ? v : JSON.stringify(v));
    }
    if (args.files?.length)
      await page.locator("#files").setInputFiles(args.files);
    const send = page.waitForRequest((r) => r.url().includes("/api/submit?"));
    receipt = await action("submit", page.locator("#submit"));
    const submitted = await send;
    const again = await context.request.post(submitted.url(), {
      data: submitted.postDataJSON(),
    });
    assert.deepEqual(await again.json(), receipt);
  } else {
    const row = page
      .locator("#requests button")
      .filter({ hasText: args.id.slice(0, 8) });
    const fetched = page.waitForResponse((r) => r.url().includes("/api/get?"));
    await row.click();
    const snapshot = await (await fetched).json();
    assert.equal(snapshot.request_id, args.id);
    await page.locator("#status[data-state]").waitFor();
    if (args.action === "cancel") {
      const send = page.waitForRequest((r) => r.url().includes("/api/cancel?"));
      receipt = await action(
        "cancel",
        page.getByRole("button", { name: "取消请求" }),
      );
      const submitted = await send;
      const again = await context.request.post(submitted.url(), {
        data: submitted.postDataJSON(),
      });
      assert.deepEqual(await again.json(), receipt);
    } else if (args.action === "download") {
      const downloads = [];
      for (const file of snapshot.files.filter((f) => f.kind === "final")) {
        const event = page.waitForEvent("download");
        await page
          .locator('#artifacts [data-id="' + file.file_id + '"] a')
          .click();
        const download = await event;
        const bytes = await readFile(await download.path());
        assert.equal(
          createHash("sha256").update(bytes).digest("hex"),
          file.sha256,
        );
        downloads.push({
          name: file.name,
          sha256: file.sha256,
          content: bytes.toString("base64"),
        });
      }
      receipt = { downloads };
    } else if (args.action) {
      assert.equal(snapshot.interaction.interaction_id, args.interaction_id);
      assert.equal(snapshot.interaction.role, args.role);
      if (args.sha256) {
        assert.equal(snapshot.interaction.data.sha256, args.sha256);
        const id = snapshot.interaction.data.file_id;
        const event = page.waitForEvent("download");
        await page.locator('#artifacts [data-id="' + id + '"] a').click();
        const download = await event;
        assert.equal(
          createHash("sha256")
            .update(await readFile(await download.path()))
            .digest("hex"),
          args.sha256,
        );
      }
      for (const [key, value] of Object.entries(args.answer)) {
        const choice = page.locator('#prompt [name="' + key + '"]');
        if (await choice.evaluate((n) => n.tagName === "SELECT"))
          await choice.selectOption(value);
        else await choice.fill(value);
      }
      if (args.files?.length)
        await page
          .locator('#prompt input[type="file"]')
          .setInputFiles(args.files);
      const label = {
        answer: "提交答复",
        approve: "签署当前版本",
        return: "退回修改",
      }[args.action];
      receipt = await action(
        "respond",
        page.getByRole("button", { name: label, exact: true }),
      );
    } else receipt = snapshot;
  }
  if (args.screenshot) await page.screenshot({ path: args.screenshot });
  assert.deepEqual(errors, []);
  console.log(JSON.stringify(receipt));
} finally {
  await browser.close();
}
