import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { join } from "node:path";

const { chromium } = createRequire(
  new URL("../../web/package.json", import.meta.url),
)("playwright");
let input = "";
for await (const chunk of process.stdin) input += chunk;
const { url, logins, out } = JSON.parse(input);
const browser = await chromium.launch({ channel: "chromium" });
const errors = [];
try {
  const context = await browser.newContext({
    viewport: { width: 1350, height: 960 },
    locale: "zh-CN",
    acceptDownloads: true,
  });
  const login = (user) =>
    context.addCookies([
      {
        name: "demo",
        url,
        value: logins[user],
        httpOnly: true,
        sameSite: "Strict",
      },
    ]);
  await login("alice");
  const page = await context.newPage();
  page.on("pageerror", (error) => errors.push(error.message));
  await page.route("**/*", (route) =>
    new URL(route.request().url()).origin === url
      ? route.continue()
      : route.abort(),
  );
  page.setDefaultTimeout(8000);
  const pick = (selector) => page.locator("#" + selector);
  const rows = page.locator("#journalRows details");
  const method = (name) => rows.filter({ hasText: name }).first();
  const expand = async (name) => {
    const row = method(name);
    await row.locator("summary").click();
    await row.locator("pre").last().waitFor();
    return (await row.locator("pre").allTextContents()).map((v) =>
      JSON.parse(v),
    );
  };
  const shot = async (name) => {
    if (out)
      await pick("journal").screenshot({ path: join(out, name + ".png") });
  };
  await page.goto(url);
  await page.locator('[name="title"]').fill("Sample");
  await pick("files").setInputFiles({
    name: "original.bin",
    mimeType: "application/octet-stream",
    buffer: Buffer.from("UNIQUE-BINARY-CONTENT"),
  });
  await pick("submit").click();
  await page.waitForFunction(() =>
    document.querySelector("#events").textContent.includes("request.completed"),
  );
  assert.equal(await page.locator("#events li").count(), 100);
  const download = page.waitForEvent("download");
  await page.locator("#artifacts a").click();
  assert.equal(await (await download).failure(), null);
  for (const op of ["cancel", "respond"]) {
    const r = await context.request.post(
      url + "/api/" + op + "?service=alpha",
      { data: { request_id: "alpha-request", secret: "private-payload" } },
    );
    assert.equal(r.status(), 403);
    assert(!(await r.text()).includes("Bearer"));
  }
  await pick("journalKind").selectOption("rpc");
  const [request, reply] = await expand("service.submit");
  assert.equal(request.method, "service.submit");
  assert.equal(request.id, reply.id);
  assert.equal(reply.result.request_id, "alpha-request");
  assert.equal(request.params.input.title, "Sample");
  await shot("rpc");
  await pick("journalFold").click();
  await page.waitForFunction(() => !document.querySelector("#journalRows pre"));
  await pick("journalSearch").fill(request.id);
  await page.waitForFunction(
    () => document.querySelectorAll("#journalRows details").length === 1,
  );
  assert((await rows.first().textContent()).includes("service.submit"));
  await pick("journalSearch").fill("");
  await pick("journalKind").selectOption("error");
  const [denied, error] = await expand("service.cancel");
  assert.equal(error.error.data.code, "blocked");
  assert.equal(denied.id, error.id);
  assert(!JSON.stringify([denied, error]).includes("private-"));
  assert((await method("service.cancel").textContent()).includes("400"));
  assert.equal(await rows.count(), 2);
  await pick("journalKind").selectOption("file");
  const [file, metadata] = await expand("GET /service/file");
  assert.equal(file.file_id, "receipt");
  assert.equal(metadata.sha256.length, 64);
  assert.equal(
    await rows.filter({ hasText: "POST /service/chunk" }).count(),
    3,
  );
  await pick("journalKind").selectOption("sse");
  const [stream, event] = await expand("extra.stage");
  assert.equal(stream.request_id, "alpha-request");
  assert.equal(event.id, "164");
  assert.equal(event.data.detail.stage, "164");
  assert.equal(await rows.count(), 30);
  await shot("sse");
  await pick("journalOlder").click();
  await page.waitForFunction(() =>
    document.querySelector("#journalInfo").textContent.includes("第 2 页"),
  );
  assert.equal(await rows.count(), 30);
  assert.equal(await method("extra.stage").count(), 0);
  await pick("journalNewer").click();
  await method("extra.stage").waitFor();
  // Hold a stale response across the service switch.
  let release;
  const held = new Promise((r) => {
    release = r;
  });
  await page.route(
    "**/api/list_requests?service=alpha",
    async (route) => {
      const response = await route.fetch();
      await held;
      await route.fulfill({ response });
    },
    { times: 1 },
  );
  const old = page.waitForRequest((r) =>
    r.url().includes("list_requests?service=alpha"),
  );
  await pick("refresh").click();
  await old;
  await pick("service").selectOption("beta");
  await page.locator("#requests button").filter({ hasText: "beta" }).waitFor();
  release();
  const [other, result] = await expand("service.describe");
  assert.equal(other.params.service, "beta");
  assert.equal(result.result.title, "Task beta");
  assert.equal(await rows.count(), 2);
  assert.equal(await pick("events").textContent(), "");
  assert.equal(await pick("id").textContent(), "");
  assert(!(await page.locator("#requests").textContent()).includes("alpha"));
  await page.setViewportSize({ width: 390, height: 790 });
  await shot("mobile");
  assert(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  );
  await page.close();
  await login("bob");
  const history = await context.request.get(url + "/journal?service=alpha");
  assert.equal((await history.json()).items.length, 0);
  assert.equal(
    (await context.request.get(url + "/journal?service=alpha&seq=1")).status(),
    404,
  );
  assert.equal(
    (await context.request.get(url + "/journal?service=beta")).status(),
    403,
  );
  assert.deepEqual(errors, []);
  console.log(
    "PASS journal filters, envelope IDs, delayed responses, paging, mobile layout",
  );
} finally {
  await browser.close();
}
